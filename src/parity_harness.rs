//! Differential parity harness: compares the svboard simulator against
//! Icarus Verilog (see `SVBOARD_PARITY_TEST_PLAN.md`).
//!
//! A *fixture* is a small JSON manifest (`tests/parity/fixtures/*.json`)
//! naming the DUT sources, an explicit top, the input/output observation
//! lists, and a deterministic stimulus sequence. The same manifest drives:
//!
//! * an independently generated race-free Icarus testbench, and
//! * the svboard adapter, whose operations map onto the same phases.
//!
//! Timing contract for clocked fixtures (period `P = low_ns + high_ns`):
//! inputs are driven at cycle start `c·P`; the pre-edge sample happens
//! 1 ps before the rising edge at `c·P + low_ns`; nonblocking updates and
//! combinational settle are sampled 1 ps after the edge; the falling edge
//! returns the clock low before the next cycle's stimulus. The svboard
//! adapter runs the identical phase sequence: drive → pre sample →
//! rising edge (step_half, settles NBAs) → post sample → falling edge.
//!
//! Both sides emit normalized `TRACE <cycle> <phase> <signal> <width>
//! <bits>` records; the comparator rejects malformed, missing, mistimed or
//! width-mismatched records and reports the *first* divergence with a
//! replay command. Mismatch, tool failure, timeout, unexpected warning or
//! a required X/Z observation is always a nonzero result — never a silent
//! pass. Skips are visible and, when `SVBOARD_PARITY_REQUIRED=1` (CI),
//! become failures. `expected_fail` fixtures track known gaps separately:
//! they never count toward acceptance, and an unexpected pass is reported.
//!
//! This establishes parity only for the documented profile of each fixture;
//! it is not IEEE 1800 compliance. See `tests/parity/FEATURE_MATRIX.md`.

use crate::{
    about,
    ast::Design,
    lexer,
    logic4::Bit,
    parser, preproc,
    sim::{Loc, Sim, Val},
};
use serde_json::Value;
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Instant,
};

pub const SCHEMA: &str = "svboard-parity/1";
pub const FIXTURE_DIR: &str = "tests/parity/fixtures";
pub const SCHEDULED_DIR: &str = "tests/parity/scheduled";
/// Fixture tiers.  `random` is the tier of *generated* differential fixtures:
/// they are not discovered from the checked-in fixture tree (they live under
/// `target/random/` with their seed in the name), and no ordinary tier filter
/// accepts them, so a generated run is always explicit and always prints the
/// seeds it used.
const TIERS: [&str; 4] = ["fast", "extended", "scheduled", "random"];

// ---------------------------------------------------------------- values

/// One stimulus value from the manifest. Accepted forms: decimal
/// (`250`, optionally prefixed with the width like `8'd250`), hex (`0xFB`,
/// `8'hFB`) and a bit pattern (`8'b1010_01x1`, digits 0/1/x/z). Negatives
/// are rejected: use hex or a bit pattern.
#[derive(Debug, PartialEq, Clone)]
pub struct ValueSpec {
    pub width: usize,
    pub bits: Vec<Bit>,
    /// Literal text emitted into the generated Icarus testbench.
    pub icarus: String,
}

pub fn parse_value(text: &str, width: usize) -> Result<ValueSpec, String> {
    let text = text.trim();
    if text.is_empty() || width == 0 {
        return Err(format!("invalid value or width {width} for {text:?}"));
    }
    // decimal and hex literals are parsed through u128, so they cap at 127
    // bits; wider declared signals are drivable only via bit patterns.
    if width > 127 && !text.contains('\'') {
        return Err(format!(
            "value {text:?} for a {width}-bit signal must be an explicit bit pattern"
        ));
    }
    let (prefix, digits) = match text.find('\'') {
        Some(i) => (text[..i].to_ascii_lowercase(), text[i + 1..].to_string()),
        None => (String::new(), text.to_string()),
    };
    // A numeric width prefix (8'hFB) must agree with the declared signal width.
    if !prefix.is_empty() && prefix != "0" && prefix != "0x" && prefix != "0b" {
        let declared: usize = prefix
            .parse()
            .map_err(|_| format!("bad width prefix in {text:?}"))?;
        if declared != width {
            return Err(format!(
                "width prefix {declared} in {text:?} disagrees with signal width {width}"
            ));
        }
    }
    let (bits, icarus) = if digits.starts_with('b') && !digits.starts_with("0b") {
        let raw: String = digits[1..].chars().filter(|c| *c != '_').collect();
        if raw.len() != width {
            return Err(format!(
                "bit pattern {text:?} has {} bits, expected {width}",
                raw.len()
            ));
        }
        let bits: Result<Vec<Bit>, String> = raw
            .chars()
            .rev()
            .map(|c| match c {
                '0' => Ok(Bit::Zero),
                '1' => Ok(Bit::One),
                'x' | 'X' => Ok(Bit::X),
                'z' | 'Z' => Ok(Bit::Z),
                _ => Err(format!("invalid bit {c:?} in {text:?}")),
            })
            .collect();
        let bits = bits?;
        let shown: String = bits.iter().rev().map(|b| b.as_char()).collect();
        (bits, format!("{width}'b{shown}"))
    } else if digits.starts_with("0b") {
        let raw = digits[2..].replace('_', "");
        let spec = parse_value(&format!("{width}'b{raw}"), width)?;
        (spec.bits, spec.icarus)
    } else if digits.starts_with('h') || digits.starts_with("0x") {
        if width >= 128 {
            return Err(format!(
                "hex literal {text:?} exceeds 127 bits; use a bit pattern"
            ));
        }
        let hex = digits
            .trim_start_matches('h')
            .trim_start_matches("0x")
            .replace('_', "");
        if hex.is_empty() || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(format!("invalid hex literal {text:?}"));
        }
        let v = u128::from_str_radix(&hex, 16)
            .map_err(|_| format!("hex literal {text:?} out of range"))?;
        if v >= (1u128 << width) {
            return Err(format!("hex literal {text:?} does not fit {width} bits"));
        }
        let bits = (0..width)
            .map(|i| {
                if (v >> i) & 1 == 1 {
                    Bit::One
                } else {
                    Bit::Zero
                }
            })
            .collect();
        (bits, format!("{width}'h{hex}"))
    } else {
        if width >= 128 {
            return Err(format!(
                "decimal literal {text:?} exceeds 127 bits; use a bit pattern"
            ));
        }
        if text.starts_with('-') {
            return Err(format!(
                "negative decimal {text:?} is ambiguous; use hex or a bit pattern"
            ));
        }
        if !digits.bytes().all(|b| b.is_ascii_digit()) {
            return Err(format!("invalid value {text:?}"));
        }
        let v: u128 = digits
            .parse()
            .map_err(|_| format!("value {text:?} out of range"))?;
        if v >= (1u128 << width) {
            return Err(format!("value {text:?} does not fit {width} bits"));
        }
        let bits = (0..width)
            .map(|i| {
                if (v >> i) & 1 == 1 {
                    Bit::One
                } else {
                    Bit::Zero
                }
            })
            .collect();
        (bits, format!("{width}'d{digits}"))
    };
    Ok(ValueSpec {
        width,
        bits,
        icarus,
    })
}

// ---------------------------------------------------------------- fixtures

#[derive(Debug, Clone)]
pub struct SigDecl {
    pub name: String,
    pub width: usize,
}

#[derive(Debug, Clone)]
pub struct Vector {
    pub drive: Vec<ValueSpec>,
    /// False entries omit that output from this cycle's observations
    /// (declared exclusions; they can never hide a required value).
    pub observe: Vec<bool>,
}

#[derive(Debug, Clone)]
pub struct Fixture {
    pub path: PathBuf,
    pub id: String,
    pub top: String,
    pub files: Vec<String>,
    pub clocked: bool,
    pub clock_port: String,
    pub high_ns: f64,
    pub low_ns: f64,
    pub inputs: Vec<SigDecl>,
    pub outputs: Vec<SigDecl>,
    pub vectors: Vec<Vector>,
    pub timeout_cycles: usize,
    pub tier: String,
    /// Top-level parameter overrides: name -> literal/expression text.
    /// The identical text is passed to the svboard elaborator and into the
    /// generated Icarus instantiation (elaboration-tier fixtures).
    pub params: Vec<(String, String)>,
    pub tags: Vec<String>,
    pub profile: Vec<String>,
    pub expected_warnings: Vec<String>,
    pub parser_errors: Vec<String>,
    pub allow_unknown: Vec<String>,
    /// "reject" (the default) refuses an unknown value in a required observation
    /// unless the fixture declares that signal in `allow_unknown`.  "compare" says
    /// something different: unknowns in this fixture are the thing under test, so
    /// they are compared value-for-value against Icarus instead of being excused.
    /// A four-state fixture that declared its x's away would assert nothing.
    pub unknown_policy: String,
    pub expected_fail: Option<String>,
}

impl Fixture {
    pub fn period_ns(&self) -> f64 {
        self.high_ns + self.low_ns
    }
}

fn req_str(obj: &Value, key: &str) -> Result<String, String> {
    obj.get(key)
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| format!("missing string field {key:?}"))
}

fn str_list(obj: &Value, key: &str, default: Vec<String>) -> Result<Vec<String>, String> {
    match obj.get(key) {
        None => Ok(default),
        Some(Value::Array(items)) => items
            .iter()
            .map(|v| {
                v.as_str()
                    .map(str::to_string)
                    .ok_or_else(|| format!("{key} entries must be strings"))
            })
            .collect(),
        Some(_) => Err(format!("{key} must be an array")),
    }
}

/// Load and validate one fixture manifest. All validation errors are hard
/// errors: a malformed fixture can never count toward acceptance.
pub fn load_fixture(path: &Path) -> Result<Fixture, String> {
    let text = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let doc: Value = serde_json::from_str(&text)
        .map_err(|e| format!("{}: invalid JSON: {e}", path.display()))?;
    if doc.get("schema").and_then(Value::as_str) != Some(SCHEMA) {
        return Err(format!(
            "{}: unsupported schema {:?}",
            path.display(),
            doc.get("schema")
        ));
    }
    let id = req_str(&doc, "id")?;
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_string();
    if id != stem {
        return Err(format!(
            "fixture id {id:?} does not match file stem {stem:?}"
        ));
    }
    let top = req_str(&doc, "top")?;
    let files = str_list(&doc, "files", vec![])?;
    if files.is_empty() {
        return Err(format!("{id}: files must not be empty"));
    }
    let sigs = |key: &str| -> Result<Vec<SigDecl>, String> {
        let items = doc
            .get(key)
            .and_then(Value::as_array)
            .ok_or_else(|| format!("{id}: {key} must be an array"))?;
        let mut out = Vec::new();
        for item in items {
            let name = item
                .get("name")
                .and_then(Value::as_str)
                .ok_or_else(|| format!("{id}: {key} entry needs a name"))?
                .to_string();
            let width = item
                .get("width")
                .and_then(Value::as_u64)
                .ok_or_else(|| format!("{id}: {key} entry needs a width"))?
                as usize;
            if width == 0 || width > 1024 {
                return Err(format!(
                    "{id}: {key} {name:?} width {width} out of range 1..=1024"
                ));
            }
            if out.iter().any(|s: &SigDecl| s.name == name) {
                return Err(format!("{id}: duplicate {key} signal {name:?}"));
            }
            out.push(SigDecl { name, width });
        }
        Ok(out)
    };
    let inputs = sigs("inputs")?;
    let outputs = sigs("outputs")?;
    if inputs.is_empty() && outputs.is_empty() {
        return Err(format!("{id}: nothing to observe"));
    }
    let vectors_json = doc
        .get("vectors")
        .and_then(Value::as_array)
        .ok_or_else(|| format!("{id}: vectors must be a non-empty array"))?;
    if vectors_json.is_empty() {
        return Err(format!("{id}: vectors must not be empty"));
    }
    let mut vectors = Vec::new();
    for (i, v) in vectors_json.iter().enumerate() {
        let drive_json = v
            .get("drive")
            .and_then(Value::as_array)
            .ok_or_else(|| format!("{id}: vector {i} needs a drive array"))?;
        if drive_json.len() != inputs.len() {
            return Err(format!(
                "{id}: vector {i} has {} drive values, expected {}",
                drive_json.len(),
                inputs.len()
            ));
        }
        let drive: Result<Vec<ValueSpec>, String> = drive_json
            .iter()
            .zip(&inputs)
            .map(|(val, sig)| {
                let text = val
                    .as_str()
                    .ok_or_else(|| format!("{id}: vector {i} drive values must be strings"))?;
                parse_value(text, sig.width)
                    .map_err(|e| format!("{id}: vector {i} input {:?}: {e}", sig.name))
            })
            .collect();
        let observe = match v.get("observe") {
            None => vec![true; outputs.len()],
            Some(Value::Array(flags)) => {
                if flags.len() != outputs.len() {
                    return Err(format!(
                        "{id}: vector {i} observe list has {} entries, expected {}",
                        flags.len(),
                        outputs.len()
                    ));
                }
                flags
                    .iter()
                    .map(|f| {
                        f.as_bool()
                            .ok_or_else(|| format!("{id}: vector {i} observe entries must be bool"))
                    })
                    .collect::<Result<_, _>>()?
            }
            Some(_) => return Err(format!("{id}: vector {i} observe must be an array")),
        };
        vectors.push(Vector {
            drive: drive?,
            observe,
        });
    }
    let clocked = match doc.get("clocked") {
        None => true,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err(format!("{id}: clocked must be a boolean")),
    };
    let clock = doc.get("clock");
    let high_ns = clock
        .and_then(|c| c.get("high_ns"))
        .and_then(Value::as_f64)
        .unwrap_or(5.0);
    let low_ns = clock
        .and_then(|c| c.get("low_ns"))
        .and_then(Value::as_f64)
        .unwrap_or(5.0);
    if clocked {
        for (what, v) in [("high_ns", high_ns), ("low_ns", low_ns)] {
            let ticks = (v * 1000.0).round();
            if ticks < 2.0 || (v * 1000.0 - ticks).abs() > 1e-6 {
                return Err(format!(
                    "{id}: clock {what} must be a multiple of 1 ps and at least 2 ps (got {v})"
                ));
            }
        }
    }
    let declared_timeout = doc
        .get("timeout_cycles")
        .and_then(Value::as_u64)
        .unwrap_or(0) as usize;
    let timeout_cycles = if declared_timeout == 0 {
        vectors.len().max(32)
    } else {
        declared_timeout
    };
    if timeout_cycles < vectors.len() {
        return Err(format!(
            "{id}: timeout_cycles ({timeout_cycles}) is below the {} vector count",
            vectors.len()
        ));
    }
    let tier = doc
        .get("tier")
        .and_then(Value::as_str)
        .unwrap_or("fast")
        .to_string();
    if !TIERS.contains(&tier.as_str()) {
        return Err(format!(
            "{id}: unknown tier {tier:?} (expected fast|extended|scheduled|random)"
        ));
    }
    let params = match doc.get("params") {
        None => vec![],
        Some(Value::Object(map)) => {
            let mut out = Vec::new();
            for (name, v) in map {
                let text = match v {
                    Value::String(s) => s.clone(),
                    Value::Number(n) => n.to_string(),
                    _ => return Err(format!("{id}: params.{name} must be a string or number")),
                };
                if name.is_empty() || text.trim().is_empty() {
                    return Err(format!("{id}: empty parameter name or value"));
                }
                out.push((name.clone(), text.trim().to_string()));
            }
            out.sort();
            out
        }
        Some(_) => return Err(format!("{id}: params must be an object")),
    };
    let unknown_policy = {
        let p = doc
            .get("unknown_policy")
            .and_then(Value::as_str)
            .unwrap_or("reject")
            .to_string();
        if p != "reject" && p != "compare" {
            return Err(format!(
                "{id}: unknown_policy {p:?} is not a recognised policy; use \"reject\" (the default) or \"compare\""
            ));
        }
        p
    };
    Ok(Fixture {
        path: path.to_path_buf(),
        id,
        top,
        files,
        clocked,
        clock_port: doc
            .get("clock_port")
            .and_then(Value::as_str)
            .unwrap_or("clk")
            .to_string(),
        high_ns,
        low_ns,
        inputs,
        outputs,
        vectors,
        timeout_cycles,
        tier,
        params,
        tags: str_list(&doc, "tags", vec![])?,
        profile: str_list(&doc, "profile", vec![])?,
        expected_warnings: {
            let mut w = str_list(&doc, "expected_warnings", vec![])?;
            w.sort();
            w
        },
        parser_errors: {
            let mut e = str_list(&doc, "parser_errors", vec![])?;
            e.sort();
            e
        },
        allow_unknown: str_list(&doc, "allow_unknown", vec![])?,
        unknown_policy,
        expected_fail: doc
            .get("expected_fail")
            .and_then(Value::as_str)
            .map(str::to_string),
    })
}

/// All valid fixture manifests in the accepted tiers, sorted by id. A
/// malformed manifest is returned as an invalid placeholder so the runner
/// reports it as a hard failure instead of silently dropping it.
pub fn discover(root: &Path, tier_filter: &str) -> Vec<Fixture> {
    let mut fixtures = Vec::new();
    for dir in [FIXTURE_DIR, SCHEDULED_DIR] {
        let dir = root.join(dir);
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        let mut paths: Vec<_> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "json"))
            .collect();
        paths.sort();
        for path in paths {
            match load_fixture(&path) {
                Ok(f) if tier_accepted(&f.tier, tier_filter) => fixtures.push(f),
                Ok(_) => {}
                Err(e) => {
                    eprintln!("ERROR {path:?}: {e}");
                    fixtures.push(invalid_placeholder(path));
                }
            }
        }
    }
    fixtures.sort_by(|a, b| a.id.cmp(&b.id));
    fixtures
}

fn invalid_placeholder(path: PathBuf) -> Fixture {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("manifest")
        .to_string();
    Fixture {
        path,
        id: format!("INVALID:{stem}"), // checked by run_fixture: always a hard failure
        top: String::new(),
        files: vec![],
        clocked: false,
        clock_port: String::new(),
        high_ns: 5.0,
        low_ns: 5.0,
        inputs: vec![],
        outputs: vec![],
        vectors: vec![],
        timeout_cycles: 0,
        tier: "fast".into(),
        params: vec![],
        tags: vec![],
        profile: vec![],
        expected_warnings: vec![],
        parser_errors: vec![],
        allow_unknown: vec![],
        unknown_policy: "reject".into(),
        expected_fail: None,
    }
}

fn tier_accepted(tier: &str, filter: &str) -> bool {
    match filter {
        "all" => true,
        "extended" => matches!(tier, "fast" | "extended"),
        _ => tier == "fast",
    }
}

// ---------------------------------------------------------------- traces

/// One normalized observation shared by both engines.
#[derive(Debug, PartialEq, Eq, Clone)]
pub struct Obs {
    pub cycle: u64,
    pub phase: String, // "pre" | "post"
    pub signal: String,
    pub width: usize,
    pub bits: String, // lowercase, exactly `width` chars of 0/1/x/z
}

pub fn format_obs(o: &Obs) -> String {
    format!(
        "TRACE {} {} {} {} {}",
        o.cycle, o.phase, o.signal, o.width, o.bits
    )
}

/// Parse an engine's stdout into normalized records. Every line must be a
/// well-formed TRACE record: partial output, stray logs or malformed fields
/// are errors, never silently ignored.
pub fn parse_trace(stdout: &str) -> Result<Vec<Obs>, String> {
    let mut trace = Vec::new();
    for (n, line) in stdout.lines().enumerate() {
        let line = line.trim_end();
        if line.is_empty() {
            continue;
        }
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() == 2 && fields[0] == "TRACE" && fields[1] == "TIMEOUT" {
            return Err("simulator hit the fixture timeout watchdog".into());
        }
        if fields.len() != 6 || fields[0] != "TRACE" {
            return Err(format!("invalid trace record at line {}: {line:?}", n + 1));
        }
        let cycle: u64 = fields[1]
            .parse()
            .map_err(|_| format!("invalid cycle {:?} at line {}", fields[1], n + 1))?;
        if !matches!(fields[2], "pre" | "post") {
            return Err(format!("invalid phase {:?} at line {}", fields[2], n + 1));
        }
        let width: usize = fields[4]
            .parse()
            .map_err(|_| format!("invalid width {:?} at line {}", fields[4], n + 1))?;
        let bits = fields[5].to_ascii_lowercase();
        if width == 0
            || bits.len() != width
            || !bits.bytes().all(|b| matches!(b, b'0' | b'1' | b'x' | b'z'))
        {
            return Err(format!(
                "invalid {}-bit value {:?} at line {}",
                width,
                fields[5],
                n + 1
            ));
        }
        trace.push(Obs {
            cycle,
            phase: fields[2].into(),
            signal: fields[3].into(),
            width,
            bits,
        });
    }
    if trace.is_empty() {
        return Err("empty trace".into());
    }
    Ok(trace)
}

/// Compare two normalized traces and report the first divergence with the
/// surrounding observations, so failures are triageable from the report.
pub fn compare_traces(expected: &[Obs], actual: &[Obs]) -> Result<(), String> {
    if expected.is_empty() || actual.is_empty() {
        return Err("empty trace".into());
    }
    let common = expected.len().min(actual.len());
    for i in 0..common {
        if expected[i] != actual[i] {
            let lo = i.saturating_sub(1);
            let context: Vec<String> = (lo..=i)
                .map(|j| {
                    format!(
                        "  [{j}] expected {} | svboard {}",
                        expected
                            .get(j)
                            .map(format_obs)
                            .unwrap_or_else(|| "<missing>".into()),
                        actual
                            .get(j)
                            .map(format_obs)
                            .unwrap_or_else(|| "<missing>".into())
                    )
                })
                .collect();
            return Err(format!(
                "first divergence at observation {i} of {} (Icarus {} records, svboard {}):\n{}",
                expected.len(),
                expected.len(),
                actual.len(),
                context.join("\n")
            ));
        }
    }
    if expected.len() != actual.len() {
        let (side, missing) = if expected.len() > actual.len() {
            ("svboard", &expected[common..])
        } else {
            ("Icarus", &actual[common..])
        };
        return Err(format!(
            "observation count mismatch: Icarus {}, svboard {}; {side} is missing {} records, first missing: {}",
            expected.len(),
            actual.len(),
            missing.len(),
            format_obs(&missing[0])
        ));
    }
    Ok(())
}

/// A required observation may not rest on X/Z unless the fixture explicitly
/// declares that signal in `allow_unknown` (and then the exclusion is
/// reported, never hidden).
pub fn check_unknowns(f: &Fixture, icarus: &[Obs]) -> Result<Vec<String>, String> {
    let compare = f.unknown_policy == "compare";
    let mut notes = Vec::new();
    let mut counted: Vec<(String, usize, usize)> = Vec::new(); // signal, samples, first cycle
    for o in icarus {
        if compare && (o.bits.contains('x') || o.bits.contains('z')) {
            match counted.iter_mut().find(|e| e.0 == o.signal) {
                Some(e) => e.1 += 1,
                None => counted.push((o.signal.clone(), 1, o.cycle as usize)),
            }
            continue;
        }
        if o.bits.contains('x') || o.bits.contains('z') {
            if !f.allow_unknown.contains(&o.signal) {
                return Err(format!(
                    "unknown value in required observation: cycle {} {} {} = {}",
                    o.cycle, o.phase, o.signal, o.bits
                ));
            }
            let note = format!(
                "cycle {} {} {} carries {} (declared allow_unknown)",
                o.cycle, o.phase, o.signal, o.bits
            );
            if !notes.contains(&note) {
                notes.push(note);
            }
        }
    }
    if !counted.is_empty() {
        let samples: usize = counted.iter().map(|e| e.1).sum();
        notes.push(format!(
            "unknown_policy=compare: {} signal(s) carry x/z in {} sample(s) and are compared as values rather than excused (first: {} at cycle {})",
            counted.len(),
            samples,
            counted[0].0,
            counted[0].2
        ));
    }
    Ok(notes)
}

// ---------------------------------------------------------------- svboard

fn resolve_top_path(sim: &Sim, path: &str) -> Result<Loc, String> {
    let parts: Vec<&str> = path.split('.').collect();
    let (signal_name, scope) = match parts.len() {
        1 => (parts[0], sim.top),
        n => {
            let mut scope = sim.top;
            for name in &parts[..n - 1] {
                scope = *sim.scopes[scope]
                    .children
                    .iter()
                    .find(|c| sim.scopes[**c].name == *name)
                    .ok_or_else(|| {
                        format!("no child scope {name:?} in {:?}", sim.scopes[scope].name)
                    })?;
            }
            (parts[n - 1], scope)
        }
    };
    let sig = *sim.scopes[scope]
        .signals
        .get(signal_name)
        .ok_or_else(|| format!("signal {path:?} not found in elaborated design"))?;
    Ok(Loc {
        sig,
        path: vec![],
        lo: 0,
        w: sim.sigs[sig].w,
    })
}

/// Drive the svboard engine from the fixture and emit its normalized trace.
pub fn run_svboard(f: &Fixture) -> Result<(Vec<Obs>, Vec<String>), String> {
    let root = crate_root();
    let mut design = Design {
        modules: vec![],
        packages: vec![],
        typedefs: Vec::new(),
    };
    let mut preproc = preproc::Preproc::new();
    for file in &f.files {
        let path = root.join(file);
        let source = fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let dir = path.parent().unwrap_or(&root);
        preproc.add_include_dir(dir);
        let processed = preproc.run(&source, dir);
        let mut p = parser::Parser::new(lexer::tokenize(&processed), file);
        let parsed = p.parse_design();
        let mut errors = p.errors.clone();
        errors.sort();
        if errors != f.parser_errors {
            return Err(format!(
                "{}: parser diagnostics mismatch: {:?}, fixture expects {:?}",
                f.id, errors, f.parser_errors
            ));
        }
        for module in parsed.modules {
            if !design.modules.iter().any(|m| m.name == module.name) {
                design.modules.push(module);
            }
        }
        design.packages.extend(parsed.packages);
        // File-scope typedefs travel with the design: a type declared in a
        // shared header has to be visible to every module that includes it.
        // A header pulled in by two files must not leave two entries under one
        // name, so the last definition wins.
        for (n, t) in parsed.typedefs {
            match design.typedefs.iter_mut().find(|(e, _)| *e == n) {
                Some(existing) => existing.1 = t,
                None => design.typedefs.push((n, t)),
            }
        }
    }
    let mut sim = Sim::new(design);
    if f.params.is_empty() {
        sim.build(&f.top);
    } else {
        let mut ovr = Vec::new();
        for (name, text) in &f.params {
            let mut p = parser::Parser::new(lexer::tokenize(text), "param");
            let e = p.parse_expr();
            if !p.errors.is_empty() {
                return Err(format!(
                    "{}: cannot parse parameter {name} = {text:?}: {:?}",
                    f.id, p.errors
                ));
            }
            ovr.push((name.clone(), e));
        }
        sim.build_params(&f.top, &ovr);
    }
    let mut warnings = sim.warnings.clone();
    warnings.sort();
    if warnings != f.expected_warnings {
        return Err(format!(
            "{}: elaboration warnings mismatch: {:?}, fixture expects {:?}",
            f.id, warnings, f.expected_warnings
        ));
    }
    // Elaboration metadata (top, ports, widths) is compared before values.
    for sig in f.inputs.iter().chain(&f.outputs) {
        let loc = resolve_top_path(&sim, &sig.name)?;
        if sim.sigs[loc.sig].w != sig.width {
            return Err(format!(
                "{}: metadata mismatch for {}/{:?}: elaborated width {}, fixture declares {}",
                f.id, f.top, sig.name, sim.sigs[loc.sig].w, sig.width
            ));
        }
    }
    if f.clocked {
        if !sim.scopes[sim.top].signals.contains_key(&f.clock_port) {
            return Err(format!(
                "{}: clock port {:?} is not a top-level signal",
                f.id, f.clock_port
            ));
        }
        sim.set_clock_rate_mhz(1000.0 / f.period_ns())
            .map_err(|e| format!("{}: clock rate: {e}", f.id))?;
    }
    sim.reset();
    let in_locs: Result<Vec<Loc>, String> = f
        .inputs
        .iter()
        .map(|s| resolve_top_path(&sim, &s.name))
        .collect();
    let out_locs: Result<Vec<Loc>, String> = f
        .outputs
        .iter()
        .map(|s| resolve_top_path(&sim, &s.name))
        .collect();
    let in_locs = in_locs?;
    let out_locs = out_locs?;
    if f.vectors.len() > f.timeout_cycles {
        return Err(format!(
            "{}: {} vectors exceed timeout_cycles {}",
            f.id,
            f.vectors.len(),
            f.timeout_cycles
        ));
    }
    let mut trace = Vec::new();
    for (cycle, v) in f.vectors.iter().enumerate() {
        for (spec, loc) in v.drive.iter().zip(&in_locs) {
            sim.set_val(
                loc,
                Val {
                    bits: spec.bits.clone().into(),
                    signed: false,
                },
            );
        }
        for oi in 0..f.outputs.len() {
            if v.observe[oi] {
                let o = &f.outputs[oi];
                trace.push(Obs {
                    cycle: cycle as u64,
                    phase: "pre".into(),
                    signal: o.name.clone(),
                    width: o.width,
                    bits: sim.read(&out_locs[oi]).binary(),
                });
            }
        }
        if f.clocked {
            if !sim.step_half() {
                return Err(format!(
                    "{}: rising edge {} was not detected",
                    f.id,
                    cycle + 1
                ));
            }
            for oi in 0..f.outputs.len() {
                if v.observe[oi] {
                    let o = &f.outputs[oi];
                    trace.push(Obs {
                        cycle: cycle as u64,
                        phase: "post".into(),
                        signal: o.name.clone(),
                        width: o.width,
                        bits: sim.read(&out_locs[oi]).binary(),
                    });
                }
            }
            sim.step_half(); // falling edge before the next stimulus
        }
    }
    Ok((trace, warnings))
}

// ---------------------------------------------------------------- fixture pool

/// How many fixtures the parity, capstone and gap suites run at once. Override with
/// `SVBOARD_JOBS` (default: machine parallelism).
pub fn fixture_jobs() -> usize {
    std::env::var("SVBOARD_JOBS")
        .ok()
        .and_then(|s| s.parse().ok())
        .filter(|&n| n > 0)
        .unwrap_or_else(|| {
            std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(1)
        })
}

/// Run `count` indexed jobs on up to `jobs` threads; results are in index order.
pub fn run_indexed_parallel<T, F>(count: usize, jobs: usize, f: F) -> Vec<T>
where
    T: Send,
    F: Fn(usize) -> T + Send + Sync,
{
    if count == 0 {
        return Vec::new();
    }
    let jobs = jobs.max(1).min(count);
    let slots: Vec<Mutex<Option<T>>> = (0..count).map(|_| Mutex::new(None)).collect();
    let next = AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..jobs {
            s.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    if i >= count {
                        break;
                    }
                    let r = f(i);
                    *slots[i].lock().unwrap() = Some(r);
                }
            });
        }
    });
    slots
        .into_iter()
        .map(|m| m.into_inner().unwrap().expect("every indexed job ran"))
        .collect()
}

// ---------------------------------------------------------------- icarus

static SCRATCH_SEQ: AtomicUsize = AtomicUsize::new(0);

pub struct Scratch(pub PathBuf);

impl Scratch {
    pub fn new(tag: &str) -> Scratch {
        let path = std::env::temp_dir().join(format!(
            "svboard-parity-{}-{}-{}",
            tag,
            std::process::id(),
            SCRATCH_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("temp dir");
        Scratch(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub fn tool(name: &str) -> Option<PathBuf> {
    let override_var = format!("SVBOARD_PARITY_{}", name.to_uppercase());
    if let Ok(v) = std::env::var(&override_var) {
        let p = PathBuf::from(v);
        return if p.exists() { Some(p) } else { None };
    }
    Command::new(name)
        .arg("-V")
        .output()
        .is_ok()
        .then(|| PathBuf::from(name))
}

pub fn tool_version(name: &str) -> String {
    match tool(name) {
        Some(p) => Command::new(&p)
            .arg("-V")
            .output()
            .ok()
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .and_then(|s| {
                s.lines()
                    .next()
                    .map(str::trim)
                    .filter(|l| !l.is_empty())
                    .map(str::to_string)
            })
            .unwrap_or_else(|| format!("{name}: version unknown")),
        None => format!("{name}: MISSING"),
    }
}

/// Generate the race-free Icarus testbench for a fixture from the same
/// manifest data that drives svboard (identical stimulus, ordering and
/// observation points). Clocked schedule: stimulus at cycle start `c·P`,
/// pre sample 1 ps before the rising edge at `c·P + low_ns`, post sample
/// 1 ps after the edge, falling edge one tick later, then the rest of the
/// low half before the next cycle's stimulus.
pub fn gen_testbench(f: &Fixture) -> String {
    let mut tb = String::from("`timescale 1ns/1ps\nmodule parity_tb;\n");
    if f.clocked {
        tb.push_str("  reg clk = 1'b0;\n");
    }
    for s in &f.inputs {
        tb.push_str(&format!("  reg [{}:0] {};\n", s.width - 1, s.name));
    }
    for s in &f.outputs {
        tb.push_str(&format!("  wire [{}:0] {};\n", s.width - 1, s.name));
    }
    let mut conns: Vec<String> = f
        .inputs
        .iter()
        .chain(&f.outputs)
        .map(|s| format!(".{}({})", s.name, s.name))
        .collect();
    if f.clocked {
        conns.push(format!(".{}(clk)", f.clock_port));
    }
    let pfx = if f.params.is_empty() {
        String::new()
    } else {
        format!(
            " #({})",
            f.params
                .iter()
                .map(|(n, e)| format!(".{n}({e})"))
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    tb.push_str(&format!("  {}{pfx} u_dut({});\n", f.top, conns.join(", ")));
    let watchdog = if f.clocked {
        (f.timeout_cycles as f64 + 1.0) * f.period_ns()
    } else {
        f.timeout_cycles as f64 + 1.0
    };
    // $finish(0): suppress Icarus's exit banner so stdout stays parseable.
    tb.push_str(&format!(
        "  initial begin #{watchdog}; $display(\"TRACE TIMEOUT\"); $finish(0); end\n"
    ));
    tb.push_str("  initial begin\n");
    for s in f.inputs.iter() {
        tb.push_str(&format!("    {} = {}'d0;\n", s.name, s.width));
    }
    for (cycle, v) in f.vectors.iter().enumerate() {
        for (spec, s) in v.drive.iter().zip(&f.inputs) {
            tb.push_str(&format!("    {} = {};\n", s.name, spec.icarus));
        }
        if f.clocked {
            tb.push_str(&format!("    #{};\n", f.low_ns - 0.001));
        } else {
            tb.push_str("    #1;\n");
        }
        for (oi, o) in f.outputs.iter().enumerate() {
            if v.observe[oi] {
                tb.push_str(&format!(
                    "    $display(\"TRACE {cycle} pre {} {} %b\", {});\n",
                    o.name, o.width, o.name
                ));
            }
        }
        if f.clocked {
            tb.push_str("    clk = 1'b1;\n    #0.001;\n");
            for (oi, o) in f.outputs.iter().enumerate() {
                if v.observe[oi] {
                    tb.push_str(&format!(
                        "    $display(\"TRACE {cycle} post {} {} %b\", {});\n",
                        o.name, o.width, o.name
                    ));
                }
            }
            tb.push_str("    clk = 1'b0;\n");
            tb.push_str(&format!("    #{};\n", f.high_ns - 0.001));
        }
    }
    tb.push_str("    $finish(0);\n  end\nendmodule\n");
    tb
}

/// Compile and run the generated testbench under Icarus. Every failure
/// (missing tool, compile error, nonzero exit, stderr diagnostics,
/// malformed/empty/timeout trace) is a hard error with captured details.
pub fn run_icarus(f: &Fixture, scratch: &Path) -> Result<Vec<Obs>, String> {
    let (Some(iverilog), Some(vvp)) = (tool("iverilog"), tool("vvp")) else {
        return Err("TOOLS-MISSING: iverilog and vvp are required for differential runs".into());
    };
    let root = crate_root();
    let bench = scratch.join("bench.sv");
    let generated = gen_testbench(f);
    fs::write(&bench, &generated).map_err(|e| format!("write bench: {e}"))?;
    let image = scratch.join("sim.vvp");
    let mut compile = Command::new(&iverilog);
    // Every `-I` goes before the first source file: Icarus 13 forwards argv
    // after the first source to the preprocessor verbatim, where a trailing
    // `-I <dir>` reads as a file literally named `-I` and the compile fails
    // ("-I: No such file or directory"). Icarus 12 — the build the recorded
    // replays came from — tolerated the flag anywhere; flags-before-operands
    // is the spelling every version accepts.
    compile.args(["-g2012", "-s", "parity_tb"]);
    for file in &f.files {
        let path = root.join(file);
        compile.arg("-I").arg(path.parent().unwrap_or(&root));
    }
    compile.arg("-o").arg(&image).arg(&bench);
    for file in &f.files {
        compile.arg(root.join(file));
    }
    let out = compile
        .output()
        .map_err(|e| format!("cannot run iverilog: {e}"))?;
    write_best_effort(
        &scratch.join("icarus-compile.log"),
        &format!(
            "status: {}\nstderr:\n{}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        ),
    );
    if !out.status.success() {
        return Err(format!(
            "Icarus compile failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let run = Command::new(&vvp)
        .arg(&image)
        .output()
        .map_err(|e| format!("cannot run vvp: {e}"))?;
    write_best_effort(
        &scratch.join("icarus-run.log"),
        &format!(
            "status: {}\nstdout:\n{}\nstderr:\n{}",
            run.status,
            String::from_utf8_lossy(&run.stdout),
            String::from_utf8_lossy(&run.stderr)
        ),
    );
    if !run.status.success() {
        return Err(format!(
            "vvp exited {}: stderr: {}",
            run.status,
            String::from_utf8_lossy(&run.stderr).trim()
        ));
    }
    let stderr = String::from_utf8_lossy(&run.stderr).trim().to_string();
    if !stderr.is_empty() {
        return Err(format!(
            "vvp emitted diagnostics (refused as unexpected): {stderr}"
        ));
    }
    let stdout = String::from_utf8_lossy(&run.stdout).to_string();
    parse_trace(&stdout)
        .map_err(|e| format!("Icarus trace invalid: {e}\nstdout was:\n{}", stdout.trim()))
}

pub fn write_best_effort(path: &Path, content: &str) {
    let _ = fs::File::create(path).and_then(|mut f| f.write_all(content.as_bytes()));
}

// ---------------------------------------------------------------- runner

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Status {
    Pass,
    Fail,
    /// A required layer that does not apply to this fixture.  Distinct from
    /// `Skip` (which means "could not run", and is an error in a required job):
    /// `NotApplicable` must be declared by the fixture with a reason, and is
    /// printed so it can never be mistaken for a pass or hidden as an absence.
    NotApplicable,
    Skip,
    ExpectedFail,
    UnexpectedPass,
}

#[derive(Debug)]
pub struct Report {
    pub id: String,
    // Recorded with the verdict for the run log; `line()` prints the summary.
    #[allow(dead_code)]
    pub tier: String,
    pub status: Status,
    pub detail: Option<String>,
    // Same: counted and timed for the record, summarised away in `line()`.
    #[allow(dead_code)]
    pub observations: usize,
    #[allow(dead_code)]
    pub elapsed_ms: u128,
    pub unknown_notes: Vec<String>,
    pub artifact: Option<PathBuf>,
}

impl Report {
    pub fn line(&self) -> String {
        let status = match self.status {
            Status::Pass => "PASS",
            Status::Fail => "FAIL",
            Status::Skip => "SKIP",
            Status::NotApplicable => "n/a",
            Status::ExpectedFail => "XFAIL",
            Status::UnexpectedPass => "XPASS",
        };
        let mut line = format!("{status} {}", self.id);
        if let Some(d) = &self.detail {
            if let Some(first) = d.lines().next() {
                line.push_str(&format!(" :: {first}"));
            }
        }
        line
    }
}

pub fn crate_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn failure_dir(id: &str) -> PathBuf {
    crate_root().join("target/parity-failures").join(id)
}

/// Run one fixture end to end: Icarus reference, svboard, comparison.
/// Never downgrades a mismatch into a pass; honors `expected_fail`.
pub fn run_fixture(f: &Fixture) -> Report {
    let start = Instant::now();
    let report = |status, detail: Option<String>, observations, artifact| Report {
        id: f.id.clone(),
        tier: f.tier.clone(),
        status,
        detail,
        observations,
        elapsed_ms: start.elapsed().as_millis(),
        unknown_notes: vec![],
        artifact,
    };
    if f.id.starts_with("INVALID:") {
        return report(
            Status::Fail,
            Some("malformed fixture manifest (see stderr)".into()),
            0,
            None,
        );
    }
    let required = std::env::var("SVBOARD_PARITY_REQUIRED").is_ok_and(|v| v == "1");
    if tool("iverilog").is_none() || tool("vvp").is_none() {
        let reason = "iverilog/vvp not installed".to_string();
        return report(
            if required { Status::Fail } else { Status::Skip },
            Some(format!("tools unavailable: {reason}")),
            0,
            None,
        );
    }
    let scratch = Scratch::new(&f.id);
    let icarus = run_icarus(f, &scratch.0);
    let svb = run_svboard(f);
    let (icarus_trace, svb_trace) = match (icarus, svb) {
        (Ok(a), Ok(b)) => (a, b.0),
        (Err(e), Ok(_)) | (Ok(_), Err(e)) | (Err(e), Err(_)) => {
            let status = if f.expected_fail.is_some() {
                Status::ExpectedFail
            } else {
                Status::Fail
            };
            let art = if status == Status::Fail {
                Some(keep_artifacts(f, &scratch, None))
            } else {
                None
            };
            return report(status, Some(e), 0, art);
        }
    };
    let unknown_notes = match check_unknowns(f, &icarus_trace) {
        Ok(notes) => notes,
        Err(e) => {
            return report(
                Status::Fail,
                Some(e),
                icarus_trace.len(),
                Some(keep_artifacts(
                    f,
                    &scratch,
                    Some((&icarus_trace, &svb_trace)),
                )),
            );
        }
    };
    let mut r = match compare_traces(&icarus_trace, &svb_trace) {
        Ok(()) => {
            if let Some(reason) = &f.expected_fail {
                report(
                    Status::UnexpectedPass,
                    Some(format!(
                        "fixture declared expected_fail ({reason}) but the engines match"
                    )),
                    icarus_trace.len(),
                    None,
                )
            } else {
                report(Status::Pass, None, icarus_trace.len(), None)
            }
        }
        Err(e) => {
            let art = Some(keep_artifacts(
                f,
                &scratch,
                Some((&icarus_trace, &svb_trace)),
            ));
            if f.expected_fail.is_some() {
                report(Status::ExpectedFail, Some(e), icarus_trace.len(), art)
            } else {
                report(Status::Fail, Some(e), icarus_trace.len(), art)
            }
        }
    };
    r.unknown_notes = unknown_notes;
    r
}

/// On failure, retain the exact inputs needed to replay: manifest, generated
/// bench, Icarus logs, both normalized traces and the reproduction command.
/// The traces are what make a mismatch reviewable without re-running either
/// engine, and they are kept for expected-fail fixtures too, so a documented
/// deviation keeps its evidence next to its reason.
fn keep_artifacts(f: &Fixture, scratch: &Scratch, traces: Option<(&[Obs], &[Obs])>) -> PathBuf {
    let dir = failure_dir(&f.id);
    let _ = fs::create_dir_all(&dir);
    for name in ["bench.sv", "icarus-compile.log", "icarus-run.log"] {
        let _ = fs::copy(scratch.0.join(name), dir.join(name));
    }
    let _ = fs::copy(&f.path, dir.join(f.path.file_name().unwrap_or_default()));
    let root = crate_root();
    let fixture_rel = f.path.strip_prefix(&root).unwrap_or(&f.path).display();
    let source_args = f
        .files
        .iter()
        .map(|x| {
            let p = root.join(x);
            format!("-I {} {x}", p.parent().unwrap_or(&root).display())
        })
        .collect::<Vec<_>>()
        .join(" ");
    let replay = format!(
        "# svboard parity replay — fixture {}\n\
         # svboard source revision: {}\n\
         # 1) Icarus reference (retained generated testbench + original DUT sources):\n\
         cd {root} && iverilog -g2012 -s parity_tb -o /tmp/parity-replay.vvp target/parity-failures/{id}/bench.sv {source_args}\n\
         cd {root} && vvp /tmp/parity-replay.vvp\n\
         # 2) svboard engine on the same manifest:\n\
         cd {root} && cargo run --release -- --parity {fixture_rel}\n         # 3) the two normalized traces, if both engines ran, are alongside\n         #    this file (icarus-trace.txt, svboard-trace.txt).\n",
        f.id,
        about::BUILD.revision(),
        root = root.display(),
        id = f.id,
    );
    write_best_effort(&dir.join("REPLAY.txt"), &replay);
    if let Some((icarus, svboard)) = traces {
        write_best_effort(
            &dir.join("icarus-trace.txt"),
            &icarus.iter().map(format_obs).collect::<Vec<_>>().join("\n"),
        );
        write_best_effort(
            &dir.join("svboard-trace.txt"),
            &svboard
                .iter()
                .map(format_obs)
                .collect::<Vec<_>>()
                .join("\n"),
        );
    }
    dir
}

// ------------------------------------------------- seeded random fixtures

/// Deterministic, dependency-free random source: SplitMix64.  Same seed, same
/// fixture, on every platform and every run — which is the whole point of a
/// generated differential test: a failure is reproducible by re-passing the
/// seed, not by capturing luck.
#[derive(Clone, Copy, Debug)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed.wrapping_add(0x9E37_79B9_7F4A_7C15))
    }
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    pub fn below(&mut self, n: u64) -> u64 {
        if n == 0 { 0 } else { self.next_u64() % n }
    }
    pub fn chance(&mut self, percent: u64) -> bool {
        self.below(100) < percent
    }
    pub fn pick<'a>(&mut self, opts: &[&'a str]) -> &'a str {
        opts[self.below(opts.len() as u64) as usize]
    }
    pub fn value(&mut self, width: usize) -> u64 {
        if width >= 64 {
            self.next_u64()
        } else {
            self.next_u64() & ((1u64 << width) - 1)
        }
    }
}

/// Where generated fixtures and their manifests live.  They are *not* part of
/// the checked-in fixture tree: a generated case is evidence tied to a seed,
/// and the seed is printed, so nothing needs to be committed to replay it.
pub const RANDOM_DIR: &str = "target/random";

#[derive(Debug, Clone)]
pub struct Generated {
    pub seed: u64,
    pub id: String,
    pub source_path: PathBuf,
    pub manifest_path: PathBuf,
}

/// One random expression.  `w` is the signal width the result is assigned
/// into; the expression's own width is whatever Verilog computes, which is
/// exactly the point — truncation, extension and signedness of intermediates
/// are the classes that historically diverged.
fn rand_expr(rng: &mut Rng, depth: u32, w: usize) -> String {
    let leaf = |rng: &mut Rng| -> String {
        match rng.below(9) {
            0 => "a".to_string(),
            1 => "b".to_string(),
            2 => "sh".to_string(),
            3 => "sel".to_string(),
            4 => "widx".to_string(),
            5 => "en".to_string(),
            6 => "one".to_string(),
            7 => format!("{w}'h{:x}", rng.value(w)),
            _ => format!("4'h{:x}", rng.value(4)),
        }
    };
    if depth == 0 {
        let t = leaf(rng);
        return if rng.chance(25) {
            format!("{}({t})", rng.pick(&["$signed", "$unsigned"]))
        } else {
            t
        };
    }
    let inner = |rng: &mut Rng| rand_expr(rng, depth - 1, w);
    match rng.below(15) {
        0 => {
            // mixed-width arithmetic: the result width is the max of the
            // operand widths, then the assignment truncates it
            format!(
                "({} {} {})",
                inner(rng),
                rng.pick(&["+", "-", "*", "+", "-"]),
                inner(rng)
            )
        }
        1 => format!(
            "({} {} {})",
            inner(rng),
            rng.pick(&["&", "|", "^", "&", "|"]),
            inner(rng)
        ),
        2 => {
            // variable and over-wide shift amounts are allowed
            format!(
                "({} {} {})",
                inner(rng),
                rng.pick(&["<<", ">>", ">>>", "<<"]),
                inner(rng)
            )
        }
        3 => format!(
            "({} {} {})",
            inner(rng),
            rng.pick(&["<", ">", "<=", ">=", "==", "!="]),
            inner(rng)
        ),
        4 => format!("({} ? {} : {})", inner(rng), inner(rng), inner(rng)),
        5 => format!(
            "({}{} )",
            rng.pick(&["~", "!", "-", "|", "&", "^"]),
            inner(rng)
        ),
        6 => format!("({} && {})", inner(rng), inner(rng)),
        7 => format!("({} || {})", inner(rng), inner(rng)),
        8 => {
            // concatenation of sized pieces: a different width again
            let hi = w.saturating_sub(1);
            let lo = rng.below(hi as u64) as usize;
            format!("{{ a[{hi}:{lo}], b[{lo}:0] }}")
        }
        9 => {
            // part select inside a wider expression, bounds always legal
            let len = 1 + rng.below(w as u64 / 2 + 1) as usize;
            let lo = rng.below((w - len + 1) as u64) as usize;
            // A part select has to sit on a declared variable: Verilog-2001
            // does not allow selecting bits of a function-call result, so
            // `$signed(a)[7:4]` is not legal text for either engine.
            format!("{}[{}:{}]", rng.pick(&["a", "b"]), lo + len - 1, lo)
        }
        11 => {
            // Replication inside a concatenation: `{ {N{bit}}, vector }` is how
            // a soft core builds a sign-extended field, and a replication whose
            // element is an expression rather than a plain wire bit exercises
            // the same width arithmetic from the other side.
            let n = 1 + rng.below(4) as usize;
            let bit = rng.pick(&["a", "b"]);
            let i = rng.below(w as u64) as usize;
            let elem = "{".to_string() + &n.to_string() + "{" + bit + "[" + &i.to_string() + "]}}";
            // `{ {3{b[11]}}, b }`: an outer concatenation whose first element
            // is itself a replication. Built by concatenation rather than format
            // escapes, because four nested brace levels in a format string are an
            // easy way to write a bug.
            "{".to_owned() + &elem + ", " + bit + " }"
        }
        12 => {
            // A narrow *signed* source whose sign has to reach every bit of
            // whatever it is assigned to. Zero-filling instead of sign-filling
            // is what turned a -20 jump offset in the pinned core into a large
            // positive address.
            let len = 1 + rng.below((w / 2).max(1) as u64) as usize;
            let lo = rng.below((w - len) as u64 + 1) as usize;
            let bit = rng.pick(&["a", "b"]);
            format!("$signed( {{ {bit}[{}:{lo}], 1'b0 }} )", lo + len - 1)
        }
        13 => {
            // A part select of a signed value: the select itself is unsigned,
            // so whether the surrounding expression sees a negative number
            // depends on where the signedness came from.
            let len = 2 + rng.below((w / 2).max(1) as u64) as usize;
            let lo = rng.below((w - len) as u64 + 1) as usize;
            format!(
                "$signed( {}[{}:{lo}] )",
                rng.pick(&["a", "b"]),
                lo + len - 1
            )
        }
        10 => format!("mem[{}]", rng.pick(&["widx", "sel", "widx"])),
        _ => {
            // signed and unsigned operands mixed in one expression
            format!(
                "($signed({}) {} $unsigned({}))",
                inner(rng),
                rng.pick(&["+", "-", "^", "|", ">>", ">>>"]),
                inner(rng)
            )
        }
    }
}

/// Generate one seeded fixture.  The RTL shape is drawn from the same families
/// that exposed real engine defects — mixed signedness arithmetic, wide and
/// truncated results, variable shifts, concatenations and part selects,
/// multi-bit predicates, indexed memory writes, and lvalue-concatenation
/// scatter — and every output is a required observation on every cycle after
/// reset, with no unknown-value allowances at all.
pub fn generate_random(
    root: &Path,
    seed: u64,
    vectors: usize,
) -> Result<(Generated, Fixture), String> {
    if vectors < 3 {
        return Err(
            "random fixtures need at least three vectors (reset, then two observed)".into(),
        );
    }
    let mut rng = Rng::new(seed);
    let id = format!("rnd_{seed}");
    let w = [4usize, 8, 12, 16][rng.below(4) as usize];
    let sh = 4usize;

    // Partitions of `scat` covering every bit exactly once, in scrambled order
    // (never in source-bit order): the lvalue-concatenation family.
    let partitions: &[&[&str]] = match w {
        4 => &[
            &["scat[1:0]", "scat[3:2]"],
            &["scat[0]", "scat[2:1]", "scat[3]"],
        ],
        8 => &[
            &["scat[3:0]", "scat[7:4]"],
            &["scat[1:0]", "scat[5:2]", "scat[7:6]"],
        ],
        12 => &[
            &["scat[5:0]", "scat[11:6]"],
            &["scat[3:0]", "scat[9:4]", "scat[11:10]"],
        ],
        _ => &[
            &["scat[7:0]", "scat[15:8]"],
            &["scat[3:0]", "scat[11:4]", "scat[15:12]"],
        ],
    };
    let scat_pieces = partitions[rng.below(partitions.len() as u64) as usize];
    let scat_lhs = format!("{{ {} }}", scat_pieces.join(", "));

    // Style choices are made before the source is emitted: the port
    // declarations have to match the statements that drive them.
    let mq_registered = rng.chance(50);
    let mem_write = rng.chance(70);
    let y_comb = rand_expr(&mut rng, 3, w);
    let y_mix = rand_expr(&mut rng, 3, w);
    let q_reg_d = rand_expr(&mut rng, 3, w);
    let q_en_d = rand_expr(&mut rng, 3, w);
    let scat_d = rand_expr(&mut rng, 2, w);
    // A second scatter whose source is deliberately narrower than the
    // concatenation and signed: every bit of `js` is covered exactly once, so
    // the sign of the source has to reach the highest piece. This is the
    // general shape of a RISC-V jump-offset rebuild, and the defect it exposes
    // (zero-filling a signed source) is why the pinned-core long program first
    // failed.
    let js_parts = partitions[rng.below(partitions.len() as u64) as usize];
    // The partitions are written in terms of `scat`; renaming the pieces to the
    // `js` register matters: leaving them naming `scat` would give one register
    // two drivers and leave `js` undriven (which is exactly what it looked like
    // in a trace full of X).
    let mut js_pieces: Vec<String> = js_parts.iter().map(|p| p.replace("scat", "js")).collect();
    js_pieces.reverse();
    let js_lhs = format!("{{ {} }}", js_pieces.join(", "));
    // The clocked copy scatters into the *register* js_q, so its piece names
    // must name js_q: reusing the combinational piece list would give `js` two
    // drivers (a blocking always @* and a nonblocking clocked one) and leave
    // js_q only ever written by the reset branch.
    let js_pieces_q: Vec<String> = js_pieces
        .iter()
        .map(|p| p.replace("js[", "js_q["))
        .collect();
    let js_lhs_q = format!("{{ {} }}", js_pieces_q.join(", "));
    let src_len = (w / 2).max(2);
    let src_lo = rng.below((w - src_len + 1) as u64) as usize;
    let js_src_c = format!(
        "$signed( {{ a[{}:{src_lo}], 1'b0 }} )",
        src_lo + src_len - 1
    );
    let js_src_q = format!("$signed( {{ b[{}:{src_lo}], one }} )", src_lo + src_len - 1);
    let mem_d = rand_expr(&mut rng, 2, w);
    let mem_read_index = rng.pick(&["sel[1:0]", "widx", "sel[1:0]"]);
    // Indexed part select `x[base +: len]` with a *variable* base: a soft core
    // uses these for byte-lane work, and a wrong base or select width shifts the
    // whole field.  `widx` is 0..3, so the highest bit touched is 3 + len - 1,
    // which the length below keeps inside every generated width.
    let ip_len = 1 + (w / 8) * 2;
    let ip_hi = ip_len - 1;
    // Two continuous drivers on one net, only ever one of them active - the
    // other is high impedance.  This is what a multiplexed driver reduces to, and
    // it is the only thing that exercises the engine's net-resolution path in
    // generated code.  Deliberately non-conflicting: conflicting drivers
    // resolve to x, and four-state resolution is a separate open item rather
    // than something to paper over here.
    let drv_hi = rand_expr(&mut rng, 2, w);
    let drv_lo = rand_expr(&mut rng, 2, w);
    let zvec = format!("{{ {w}{{1'bz}} }}", w = w);

    let mut src = String::new();
    src.push_str(&format!(
        "// Generated by `svboard --parity --random`: seed {seed}, width {w}. Do not edit,\n\
         // do not commit: regenerate with the same seed to reproduce this exact file.\n\
         module {id}(clk, rst, en, a, b, sh, sel, widx, one, y_comb, y_mix, q_reg, q_en, mq, scat, js_c, js_q, ipc, ipq, mrd, mdo);\n\
         \x20 input clk, rst, en, one;\n\
         \x20 input [{w_minus1}:0] a, b;\n\
         \x20 input [{sh_minus1}:0] sh;\n\
         \x20 input [1:0] sel, widx;\n\
         \x20 output [{w_minus1}:0] y_comb;\n\
         \x20 output [{w_minus1}:0] y_mix;\n\
         \x20 output reg [{w_minus1}:0] q_reg, q_en;\n\
         \x20 output {mq_decl};\n\
         \x20 output reg [{w_minus1}:0] scat;\n\
         \x20 output [{w_minus1}:0] js_c;\n\
         \x20 output reg [{w_minus1}:0] js_q;\n\
         \x20 output [{ip_hi}:0] ipc;\n\
         \x20 output reg [{ip_hi}:0] ipq;\n\
         \x20 output reg [3:0] mrd;\n\
         \x20 output [{w_minus1}:0] mdo;\n\
         \x20 reg [{w_minus1}:0] js;\n\
         \x20 reg [3:0] mem [0:3];\n\
         \x20 reg [3:0] mm [0:3];\n\
         \x20 wire [{w_minus1}:0] md;\n\n",
        w_minus1 = w - 1,
        sh_minus1 = sh - 1,
        ip_hi = ip_hi,
        mq_decl = if mq_registered {
            format!("reg [3:0] mq")
        } else {
            "[3:0] mq".to_string()
        },
    ));
    src.push_str(&format!(
        "  assign y_comb = ({y_comb});\n  assign y_mix = ({y_mix});\n"
    ));
    src.push_str(&format!(
        "  assign ipc = a[widx +: {ip_len}];\n  assign mdo = md;\n  assign md = en ? ({drv_hi}) : {zvec};\n  assign md = en ? {zvec} : ({drv_lo});\n"
    ));
    // A blocking write followed by a read of the same element inside one
    // combinational process: whether the read sees what the same process just
    // wrote is ordering semantics.  `mrd` has to be declared `output reg`: a
    // procedural assignment to a net is illegal, which is what Icarus said when
    // it was a plain output.  The write is unconditional on purpose: an element
    // that was never written reads x in Icarus and zero in svboard (the known
    // storage-model deviation) and that would swamp what write-then-read
    // ordering is here to test.  Generated fixtures carry no unknown-value
    // allowances at all, so a shape that can reach x does not belong in the
    // random corpus.  The clocked process above already covers the
    // non-blocking case, where the read must see the *old* value.
    src.push_str(&format!(
        "  always @* begin\n    mm[widx] = ({mem_d});\n    mrd = mm[widx];\n  end\n"
    ));
    src.push_str(&format!(
        "  always @* {js_lhs} = {js_src_c};\n  assign js_c = js;\n"
    ));
    if !mq_registered {
        src.push_str(&format!("  assign mq = mem[{mem_read_index}];\n"));
    }
    src.push_str("  always @(posedge clk) begin\n    if (rst) begin\n");
    src.push_str(&format!("      q_reg <= {w}'h0;\n      q_en <= {w}'h0;\n      scat <= {w}'h0;\n      js_q <= {w}'h0;\n      ipq <= {ip_len}'h0;\n"));
    src.push_str("      mem[0] <= 4'h3; mem[1] <= 4'h6; mem[2] <= 4'hC; mem[3] <= 4'h9;\n");
    if mq_registered {
        src.push_str("      mq <= 4'h0;\n");
    }
    src.push_str("    end else begin\n");
    src.push_str(&format!(
        "      q_reg <= ({q_reg_d});\n      if (one) q_en <= ({q_en_d});\n"
    ));
    src.push_str(&format!("      {scat_lhs} <= ({scat_d});\n      {js_lhs_q} <= {js_src_q};\n      ipq <= b[widx +: {ip_len}];\n"));
    if mem_write {
        src.push_str(&format!("      if (en) mem[widx] <= ({mem_d});\n"));
    }
    if mq_registered {
        src.push_str(&format!("      mq <= mem[{mem_read_index}];\n"));
    }
    src.push_str("    end\n  end\nendmodule\n");

    // Deterministic stimulus: vector 0 holds reset (not observed, because
    // pre-reset state is exactly where the two engines legitimately differ),
    // every later cycle drives fresh operand values and observes everything.
    let inputs = vec![
        ("rst", 1),
        ("en", 1),
        ("a", w),
        ("b", w),
        ("sh", sh),
        ("sel", 2),
        ("widx", 2),
        ("one", 1),
    ];
    let outputs = vec![
        ("y_comb", w),
        ("y_mix", w),
        ("q_reg", w),
        ("q_en", w),
        ("mq", 4),
        ("scat", w),
        ("js_c", w),
        ("js_q", w),
        ("ipc", ip_len),
        ("ipq", ip_len),
        ("mrd", 4),
        ("mdo", w),
    ];
    let mut vec_json = Vec::new();
    for i in 0..vectors {
        let reset = i == 0;
        let mut drive = Vec::new();
        let mut stimulus = Rng::new(seed.wrapping_mul(1_000_003).wrapping_add(i as u64));
        for (name, width) in &inputs {
            let v = if *name == "rst" {
                if reset { 1 } else { 0 }
            } else if *name == "one" {
                1
            } else if *name == "en" {
                stimulus.below(2)
            } else if *name == "widx" || *name == "sel" {
                stimulus.below(4)
            } else {
                stimulus.value(*width)
            };
            drive.push(format!("{width}'h{v:x}"));
        }
        let mut observe: Vec<bool> = if reset {
            vec![false; outputs.len()]
        } else {
            vec![true; outputs.len()]
        };
        // `js_c` is driven only by a combinational scatter, so in the first
        // observed cycle Icarus has not necessarily propagated it since the
        // inputs changed: it is sampled from the second observed vector on.
        // Nothing is silently dropped - the flag is part of the manifest, and
        // the same expression is compared non-blocking every cycle.
        if i <= 1 {
            if let Some(k) = outputs.iter().position(|(n, _)| *n == "js_c") {
                observe[k] = false;
            }
        }
        vec_json.push(serde_json::json!({ "drive": drive, "observe": observe }));
    }

    let dir = root.join(RANDOM_DIR);
    fs::create_dir_all(&dir).map_err(|e| format!("{RANDOM_DIR}: {e}"))?;
    let source_path = dir.join(format!("{id}.sv"));
    let manifest_path = dir.join(format!("{id}.json"));
    let manifest = serde_json::json!({
        "schema": SCHEMA,
        "id": id,
        "top": id,
        "files": [format!("{RANDOM_DIR}/{id}.sv")],
        "clocked": true,
        "tier": "random",
        "seed": seed,
        "tags": ["generated", "random", "signed", "width", "concat", "part-select", "indexed-part-select", "multi-driver-net", "memory", "write-then-read", "lvalue-concat"],
        "profile": ["two-state", "single-clock", "sync-reset", "verilog-2001-subset"],
        "inputs": inputs.iter().map(|(n, wd)| serde_json::json!({"name": n, "width": wd})).collect::<Vec<_>>(),
        "outputs": outputs.iter().map(|(n, wd)| serde_json::json!({"name": n, "width": wd})).collect::<Vec<_>>(),
        "vectors": vec_json,
        "timeout_cycles": vectors + 4,
    });
    fs::write(&source_path, &src).map_err(|e| format!("{}: {e}", source_path.display()))?;
    fs::write(
        &manifest_path,
        serde_json::to_string_pretty(&manifest).map_err(|e| e.to_string())?,
    )
    .map_err(|e| format!("{}: {e}", manifest_path.display()))?;
    // Loading it back through the ordinary loader is part of the check: the
    // generated case must satisfy the same contract as a hand-written one.
    let fixture = load_fixture(&manifest_path)?;
    Ok((
        Generated {
            seed,
            id,
            source_path,
            manifest_path,
        },
        fixture,
    ))
}

// ---------------------------------------------------------------- cli

/// Headless `--parity` entry point shared by local runs and CI.
pub fn cli(args: &[String]) -> i32 {
    let mut tier = "fast";
    let mut list = false;
    let mut explicit: Vec<PathBuf> = vec![];
    let mut random: Option<usize> = None;
    let mut seed: u64 = 20_261_107;
    let mut vectors = 12usize;
    let mut i = 2;
    let mut load_error = false;
    while i < args.len() {
        match args[i].as_str() {
            "--tier" => {
                tier = args.get(i + 1).map(String::as_str).unwrap_or("fast");
                i += 2;
            }
            "--random" => {
                random = Some(
                    args.get(i + 1)
                        .and_then(|s| s.parse().ok())
                        .filter(|n: &usize| *n > 0)
                        .unwrap_or(8),
                );
                i += 2;
            }
            "--seed" => {
                seed = args.get(i + 1).and_then(|s| s.parse().ok()).unwrap_or(seed);
                i += 2;
            }
            "--vectors" => {
                vectors = args
                    .get(i + 1)
                    .and_then(|s| s.parse().ok())
                    .filter(|n: &usize| *n >= 3)
                    .unwrap_or(vectors);
                i += 2;
            }
            "--list" => {
                list = true;
                i += 1;
            }
            other => {
                explicit.push(PathBuf::from(other));
                i += 1;
            }
        }
    }
    let root = crate_root();
    // Seeded generation: the seed is printed with the run and carried in the
    // fixture id, so a failure replays with one flag (`--random 1 --seed N`)
    // or by pointing the runner at the retained manifest.
    let mut generated: Vec<Generated> = Vec::new();
    let fixtures: Vec<Fixture> = if let Some(n) = random {
        let mut out = Vec::new();
        for k in 0..n as u64 {
            match generate_random(&root, seed + k, vectors) {
                Ok((g, f)) => {
                    generated.push(g);
                    out.push(f);
                }
                Err(e) => {
                    eprintln!("ERROR random seed {}: {e}", seed + k);
                    load_error = true;
                }
            }
        }
        out
    } else if explicit.is_empty() {
        discover(&root, tier)
    } else {
        let mut out = Vec::new();
        for p in &explicit {
            match load_fixture(p) {
                Ok(f) => out.push(f),
                Err(e) => {
                    eprintln!("ERROR {p:?}: {e}");
                    load_error = true;
                }
            }
        }
        out
    };
    if list {
        for f in &fixtures {
            println!(
                "{}  tier={}  tags=[{}]  profile=[{}]  vectors={}  expected_fail={}",
                f.id,
                f.tier,
                f.tags.join(","),
                f.profile.join(","),
                f.vectors.len(),
                f.expected_fail.clone().unwrap_or_default()
            );
        }
        return if load_error { 1 } else { 0 };
    }
    if let Some(n) = random {
        println!(
            "parity: {} generated fixture(s), base seed {seed} ({}..{}), {} vectors each",
            fixtures.len(),
            seed,
            seed + n.saturating_sub(1) as u64,
            vectors
        );
        println!(
            "  generated sources and manifests: {} (replay a failure with --parity <manifest> or --random 1 --seed <seed>)",
            RANDOM_DIR
        );
    } else {
        println!(
            "parity: {} fixture(s), tier filter {tier:?}",
            fixtures.len()
        );
    }
    println!(
        "tools: {} | {} | svboard {}",
        tool_version("iverilog"),
        tool_version("vvp"),
        about::BUILD.revision()
    );
    let mut counts = [0u32; 5]; // pass fail skip xfail xpass
    let mut failed = load_error;
    let jobs = fixture_jobs();
    let reports: Vec<Report> = if jobs <= 1 {
        fixtures.iter().map(run_fixture).collect()
    } else {
        run_indexed_parallel(fixtures.len(), jobs, |i| run_fixture(&fixtures[i]))
    };
    for (f, r) in fixtures.iter().zip(reports) {
        let r = r;
        println!("{}", r.line());
        if let Some(d) = &r.detail {
            for line in d.lines().skip(1) {
                println!("  | {line}");
            }
            if r.status == Status::Fail {
                if let Some(a) = &r.artifact {
                    if let Some(g) = generated.iter().find(|g| g.id == f.id) {
                        let _ = fs::copy(&g.source_path, a.join(format!("{}.sv", g.id)));
                        println!(
                            "  | generated seed {}: {}",
                            g.seed,
                            a.join(format!("{}.sv", g.id)).display()
                        );
                        println!("  | manifest: {}", g.manifest_path.display());
                        println!(
                            "  | reproduce: cargo run --release -- --parity --random 1 --seed {}",
                            g.seed
                        );
                        println!(
                            "  |            cargo run --release -- --parity {}",
                            g.manifest_path.display()
                        );
                    }
                    println!("  | replay: {}", a.join("REPLAY.txt").display());
                }
            }
        }
        for note in &r.unknown_notes {
            println!("  ! unknown-observation note: {note}");
        }
        match r.status {
            Status::Pass => counts[0] += 1,
            Status::Fail => {
                counts[1] += 1;
                failed = true;
            }
            Status::Skip => counts[2] += 1,
            // A differential parity fixture has no layer that "does not apply":
            // both engines either run or the suite is skipped.  Reaching this
            // arm would be a harness bug, so it is red, not quiet.
            Status::NotApplicable => {
                counts[1] += 1;
                failed = true;
            }
            Status::ExpectedFail => counts[3] += 1,
            Status::UnexpectedPass => {
                counts[4] += 1;
                failed = true;
            }
        }
    }
    println!(
        "summary: pass={} fail={} skip={} expected_fail={} unexpected_pass={}",
        counts[0], counts[1], counts[2], counts[3], counts[4]
    );
    // A required parity job must fail on any skip too, not just on missing
    // tools (run_fixture already converts skips to fails under REQUIRED;
    // this also catches skips from any other source).
    let required = std::env::var("SVBOARD_PARITY_REQUIRED").is_ok();
    if required && counts[2] > 0 {
        println!(
            "required parity job: {} skipped fixture(s) are a hard failure",
            counts[2]
        );
        failed = true;
    }
    if failed { 1 } else { 0 }
}

// ---------------------------------------------------------------- tests

#[cfg(test)]
mod tests {
    #[test]
    fn generated_sources_declare_each_name_once_and_drive_state_from_one_process() {
        // Two generator defects once produced a name declared twice (an output
        // wire and a reg with the same identifier) and a register driven by two
        // processes (a blocking `always @*` and a nonblocking clocked one).
        // Both compile, and both make a differential result meaningless: the
        // value is whatever the last process to run happened to leave, which is
        // scheduling, not semantics.  The check is structural, so it costs no
        // simulation time and runs over many seeds.
        let dir = std::env::temp_dir().join(format!("svboard-rnd-struct-{}", std::process::id()));
        for seed in 0..120u64 {
            let (g, _f) = generate_random(&dir, seed, 5).expect("generation");
            let src = std::fs::read_to_string(&g.source_path).unwrap();

            // (a) each declared identifier is declared once
            let mut declared: Vec<String> = Vec::new();
            for line in src.lines() {
                let t = line.trim();
                if !(t.starts_with("input ")
                    || t.starts_with("output ")
                    || t.starts_with("reg ")
                    || t.starts_with("wire "))
                {
                    continue;
                }
                let rest = t.trim_end_matches(';');
                // the identifiers follow the last bracket group of the declaration
                let tail = match rest.rfind(']') {
                    Some(k) => &rest[k + 1..],
                    None => rest.split_whitespace().last().map(|_| rest).unwrap_or(rest),
                };
                for n in tail.split(',') {
                    let n = n.trim().trim_start_matches("reg ").trim().to_string();
                    if !n.is_empty() && n.chars().all(|c| c.is_alphanumeric() || c == '_') {
                        declared.push(n);
                    }
                }
            }
            let before = declared.len();
            declared.sort();
            declared.dedup();
            assert_eq!(
                before,
                declared.len(),
                "seed {seed}: a name is declared twice\n{src}"
            );

            // (b) the two scatters must aim at different registers: a blocking
            // `always @*` and a nonblocking clocked process driving the same
            // register is scheduling-dependent, not semantic.
            let js_blocking = src
                .lines()
                .any(|l| l.contains("{ js[") && l.trim_end().ends_with(';') && l.contains(" = "));
            let js_q_clocked = src
                .lines()
                .any(|l| l.contains("{ js_q[") && l.contains(" <= "));
            assert!(
                js_blocking && js_q_clocked,
                "seed {seed}: the two scatter processes are not driving distinct registers\n{src}"
            );
            assert!(
                !src.lines()
                    .any(|l| l.contains("{ js[") && l.contains(" <= ")),
                "seed {seed}: `js` is also driven non-blocking, so two processes drive it\n{src}"
            );

            // (c) the multi-driver net really does have two drivers, and each of
            // them goes to high impedance in the half of the cycle where the
            // other one drives.  A generator slip that emitted one driver would
            // quietly turn the "net resolution" coverage into nothing.
            let md_drivers: Vec<&str> = src
                .lines()
                .filter(|l| l.trim().starts_with("assign md ="))
                .collect();
            assert_eq!(
                md_drivers.len(),
                2,
                "seed {seed}: `md` should have exactly two continuous drivers\n{src}"
            );
            assert!(
                md_drivers.iter().all(|l| l.contains("1'bz")),
                "seed {seed}: each `md` driver must go to high impedance part of the cycle\n{src}"
            );
            // One driver is active when `en` is set, the other when it is clear:
            // generated as `en ? (value) : z` and `en ? z : (value)`.  If a
            // generator slip made both active they would resolve against each
            // other, which is four-state territory this corpus deliberately does
            // not enter.
            let a_when_set = md_drivers.iter().filter(|l| l.contains("en ? (")).count();
            let a_when_clear = md_drivers.iter().filter(|l| l.contains("en ? {")).count();
            assert_eq!(
                (a_when_set, a_when_clear),
                (1, 1),
                "seed {seed}: the two `md` drivers must be active in complementary halves of the cycle\n{src}"
            );

            // (d) the write has to precede the read inside the process: the
            // ordering is the thing under test, and emitting the read first would
            // test the opposite semantics.
            let wpos = src.find("mm[widx] =");
            let rpos = src.find("mrd = mm[widx]");
            assert!(
                wpos.is_some() && rpos.is_some() && wpos < rpos,
                "seed {seed}: the blocking write must precede the read in the same process\n{src}"
            );
            // `mm` is written only by that one combinational process.  A
            // statement-initial `mm[...]` is a write, so what matters is the
            // operator right after the select's `]`: `=` blocking, `<` starting a
            // non-blocking one.  Testing the whole line would false-positive,
            // because the right hand side of the write routinely contains a
            // comparison of its own.
            let mm_nonblocking = src
                .lines()
                .filter(|l| l.trim().starts_with("mm["))
                .any(|l| {
                    let t = l.trim();
                    match t.find(']') {
                        Some(k) => t[k + 1..].trim_start().starts_with('<'),
                        None => false,
                    }
                });
            assert!(
                !mm_nonblocking,
                "seed {seed}: `mm` is also written non-blocking, so two processes drive it\n{src}"
            );

            assert!(
                src.lines()
                    .any(|l| l.contains("a[widx +: ") || l.contains("b[widx +: ")),
                "seed {seed}: no indexed part select was generated\n{src}"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    use super::*;

    fn obs(cycle: u64, phase: &str, signal: &str, width: usize, bits: &str) -> Obs {
        Obs {
            cycle,
            phase: phase.into(),
            signal: signal.into(),
            width,
            bits: bits.into(),
        }
    }

    fn fixture(clocked: bool) -> Fixture {
        Fixture {
            path: PathBuf::from("x.json"),
            id: "x".into(),
            top: "dut".into(),
            files: vec!["dut.sv".into()],
            clocked,
            clock_port: "clk".into(),
            high_ns: 5.0,
            low_ns: 5.0,
            inputs: vec![SigDecl {
                name: "d".into(),
                width: if clocked { 1 } else { 4 },
            }],
            outputs: vec![SigDecl {
                name: "q".into(),
                width: if clocked { 1 } else { 4 },
            }],
            vectors: vec![Vector {
                drive: vec![
                    parse_value(
                        if clocked { "1" } else { "0xa" },
                        if clocked { 1 } else { 4 },
                    )
                    .unwrap(),
                ],
                observe: vec![true],
            }],
            timeout_cycles: 8,
            tier: "fast".into(),
            params: vec![],
            tags: vec![],
            profile: vec![],
            expected_warnings: vec![],
            parser_errors: vec![],
            allow_unknown: vec![],
            unknown_policy: "reject".into(),
            expected_fail: None,
        }
    }

    fn minimal_manifest(extra: &str) -> String {
        format!(
            r#"{{"schema":"{SCHEMA}","id":"m","top":"dut","files":["x.sv"],"inputs":[{{"name":"a","width":4}}],"outputs":[{{"name":"y","width":4}}],"vectors":[{{"drive":["0"]}}]{extra}}}"#
        )
    }

    fn load_text(text: &str) -> Result<Fixture, String> {
        let dir =
            std::env::temp_dir().join(format!("svboard-parity-loader-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("m.json");
        fs::write(&path, text).unwrap();
        let r = load_fixture(&path);
        let _ = fs::remove_dir_all(&dir);
        r
    }

    #[test]
    fn value_parsing_normalizes_all_forms() {
        let dec = parse_value("250", 8).unwrap();
        assert_eq!(dec.icarus, "8'd250");
        assert_eq!(
            dec.bits
                .iter()
                .rev()
                .map(|b| b.as_char())
                .collect::<String>(),
            "11111010"
        );
        let hex = parse_value("0xfb", 16).unwrap();
        assert_eq!(hex.icarus, "16'hfb");
        assert_eq!(
            hex.bits
                .iter()
                .rev()
                .map(|b| b.as_char())
                .collect::<String>(),
            "0000000011111011"
        );
        let sized = parse_value("4'hF", 4).unwrap();
        assert_eq!(sized.icarus, "4'hF");
        let pat = parse_value("8'b1010_01x1", 8).unwrap();
        assert_eq!(pat.icarus, "8'b101001x1");
        assert_eq!(pat.bits[1], Bit::X);
        let bin = parse_value("0b101", 3).unwrap();
        assert_eq!(bin.icarus, "3'b101");
        // width prefixes must agree with the declared width
        assert!(parse_value("8'hf", 4).is_err());
        assert_eq!(parse_value("4'hf", 4).unwrap().icarus, "4'hf");
        // forms must fit the width; negatives and junk are rejected
        assert!(parse_value("8'b10", 8).is_err());
        assert!(parse_value("0x100", 8).is_err());
        assert_eq!(parse_value("0x0ff", 8).unwrap().icarus, "8'h0ff");
        assert!(parse_value("256", 8).is_err());
        assert!(parse_value("2147483648", 127).is_ok());
        assert!(parse_value("170141183460469231731687303715884105728", 127).is_err());
        assert!(parse_value("-1", 8).is_err());
        assert!(parse_value("0b2", 2).is_err());
        assert!(parse_value("", 4).is_err());
        assert!(parse_value("1", 0).is_err());
    }

    #[test]
    fn fixture_loader_rejects_bad_manifests() {
        assert!(load_text(&minimal_manifest("")).is_ok());
        for bad in [
            minimal_manifest("").replace(SCHEMA, "bogus/0"),
            minimal_manifest("").replace("\"id\":\"m\"", "\"id\":\"other\""),
            minimal_manifest("").replace("\"vectors\":[{\"drive\":[\"0\"]}]", "\"vectors\":[]"),
            minimal_manifest("").replace("\"drive\":[\"0\"]", "\"drive\":[\"0\",\"1\"]"),
            minimal_manifest("").replace("\"width\":4}],\"outputs\"", "\"width\":0}],\"outputs\""),
            minimal_manifest("").replace("\"files\":[\"x.sv\"]", "\"files\":[]"),
            minimal_manifest("").replace("\"drive\":[\"0\"]", "\"drive\":[\"40\"]"),
            minimal_manifest("").replace(
                "{\"drive\":[\"0\"]}",
                "{\"drive\":[\"0\"],\"observe\":[true,false,true]}",
            ),
            minimal_manifest(",\"tier\":\"nope\""),
            minimal_manifest(",\"clock\":{\"high_ns\":5.0001}"),
            minimal_manifest(",\"clock\":{\"low_ns\":0.0005}"),
        ] {
            let result = load_text(&bad);
            assert!(result.is_err(), "should reject: {bad}");
        }
        // vectors exceeding the declared timeout are rejected at load
        assert!(load_text(
            r#"{"schema":"svboard-parity/1","id":"m","top":"dut","files":["x.sv"],"inputs":[{"name":"a","width":4}],"outputs":[{"name":"y","width":4}],"vectors":[{"drive":["0"]},{"drive":["1"]}],"timeout_cycles":1}"#
        )
        .is_err());
    }

    #[test]
    fn trace_parser_rejects_malformed_and_partial_output() {
        assert!(parse_trace("").is_err());
        assert!(parse_trace("not a trace").is_err());
        assert!(parse_trace("TRACE 1 pre y 4 0010 extra").is_err());
        assert!(parse_trace("TRACE x pre y 4 0010").is_err());
        assert!(parse_trace("TRACE 1 mid y 4 0010").is_err());
        assert!(parse_trace("TRACE 1 pre y 3 0010").is_err());
        assert!(parse_trace("TRACE 1 pre y 4 00q0").is_err());
        assert!(parse_trace("TRACE 1 pre y 4 0010\nwarning from tool").is_err());
        assert_eq!(
            parse_trace("TRACE 1 post y 4 01xZ").unwrap()[0].bits,
            "01xz"
        );
        assert!(
            parse_trace("TRACE TIMEOUT")
                .unwrap_err()
                .contains("timeout")
        );
    }

    #[test]
    fn comparator_detects_every_divergence_class() {
        let base = || {
            vec![
                obs(0, "pre", "y", 4, "0010"),
                obs(0, "post", "y", 4, "0011"),
                obs(1, "post", "y", 4, "0100"),
            ]
        };
        assert!(compare_traces(&base(), &base()).is_ok());
        // value
        let mut v = base();
        v[1].bits = "0010".into();
        assert!(
            compare_traces(&base(), &v)
                .unwrap_err()
                .contains("first divergence at observation 1")
        );
        // width rendering
        let mut w = base();
        w[2].bits = "100".into();
        w[2].width = 3;
        assert!(compare_traces(&base(), &w).is_err());
        // timing (cycle/phase)
        let mut t = base();
        t[2].cycle = 2;
        assert!(
            compare_traces(&base(), &t)
                .unwrap_err()
                .contains("observation 2")
        );
        let mut p = base();
        p[1].phase = "pre".into();
        assert!(compare_traces(&base(), &p).is_err());
        // missing observation on either side
        let short = base()[..2].to_vec();
        let err = compare_traces(&base(), &short).unwrap_err();
        assert!(
            err.contains("svboard is missing 1 records") && err.contains("TRACE 1 post y 4 0100"),
            "{err}"
        );
        let err = compare_traces(&short, &base()).unwrap_err();
        assert!(err.contains("Icarus is missing"), "{err}");
    }

    #[test]
    fn unknowns_in_required_observations_fail_unless_declared() {
        let f = fixture(true);
        let with_x = vec![obs(0, "pre", "q", 1, "0"), obs(0, "post", "q", 1, "x")];
        assert_eq!(
            check_unknowns(&f, &with_x)
                .unwrap_err()
                .contains("unknown value in required observation"),
            true
        );
        let relaxed = Fixture {
            allow_unknown: vec!["q".into()],
            ..f.clone()
        };
        let notes = check_unknowns(&relaxed, &with_x).unwrap();
        assert_eq!(
            notes.len(),
            1,
            "declared exclusion must be reported, not hidden"
        );
        assert!(check_unknowns(&relaxed, &[obs(0, "post", "q", 1, "1")]).is_ok());
    }

    #[test]
    fn harness_negative_missing_tools_skip_or_required_fail() {
        // Edition 2024 makes env mutation unsafe; the shared lock also keeps
        // the other harness tests that probe the real tools from racing.
        static NEG_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _g = NEG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let f = fixture(false);
        unsafe {
            std::env::set_var("SVBOARD_PARITY_IVERILOG", "/nonexistent/iverilog-binary");
            std::env::remove_var("SVBOARD_PARITY_REQUIRED");
        }
        assert_eq!(run_fixture(&f).status, Status::Skip);
        unsafe { std::env::set_var("SVBOARD_PARITY_REQUIRED", "1") };
        let r = run_fixture(&f);
        assert_eq!(
            r.status,
            Status::Fail,
            "required CI must fail when tools are absent"
        );
        unsafe {
            std::env::remove_var("SVBOARD_PARITY_REQUIRED");
            std::env::remove_var("SVBOARD_PARITY_IVERILOG");
        }
    }

    #[test]
    fn harness_negative_compile_failure_is_reported_when_tools_exist() {
        static NEG_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _g = NEG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        if tool("iverilog").is_none() || tool("vvp").is_none() {
            return; // runs without Icarus explicitly skip this check
        }
        let f = Fixture {
            files: vec!["tests/parity/fixtures/../fixtures/nonexistent_dut_missing.sv".into()],
            ..fixture(false)
        };
        let r = run_fixture(&f);
        assert_eq!(r.status, Status::Fail, "{:?}", r.detail);
        let err = r.detail.unwrap();
        assert!(
            err.contains("compile failed") || err.contains("not found in elaborated"),
            "{err}"
        );
    }

    #[test]
    fn harness_negative_svboard_width_mismatch_is_a_hard_error() {
        static NEG_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _g = NEG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // Fixture declares an 8-bit output, DUT elaborates 4 bits: the
        // adapter must fail before comparing any values.
        let root = crate_root();
        let dir = root.join("target/parity-selftest");
        fs::create_dir_all(&dir).unwrap();
        let dut = dir.join("width_mismatch.sv");
        fs::write(
            &dut,
            "module wdm(input [3:0] a, output [3:0] y); assign y = a; endmodule\n",
        )
        .unwrap();
        let manifest = dir.join("wdm.json");
        fs::write(
            &manifest,
            r#"{"schema":"svboard-parity/1","id":"wdm","top":"wdm","files":["target/parity-selftest/width_mismatch.sv"],"clocked":false,"inputs":[{"name":"a","width":8}],"outputs":[{"name":"y","width":8}],"vectors":[{"drive":["1"]}]}"#,
        )
        .unwrap();
        let f = load_fixture(&manifest).unwrap();
        // svboard path rejects the width disagreement explicitly
        let err = run_svboard(&f).unwrap_err();
        assert!(err.contains("metadata mismatch"), "{err}");
        // and the full fixture run fails (not skips) for it when tools exist
        if tool("iverilog").is_some() {
            assert_eq!(run_fixture(&f).status, Status::Fail);
        }
    }

    #[test]
    fn pre_edge_and_post_nba_phases_are_distinct_observations() {
        // The generated Icarus bench samples pre one tick before the rising
        // edge and post one tick after nonblocking updates settle: the two
        // display blocks must sit on different timestamps around `clk = 1`.
        let f = fixture(true);
        let tb = gen_testbench(&f);
        let pre = tb.find("TRACE 0 pre q").unwrap();
        let edge = tb.find("clk = 1'b1;").unwrap();
        let post = tb.find("TRACE 0 post q").unwrap();
        assert!(
            pre < edge && edge < post,
            "pre sample before the edge, post sample after it:\n{tb}"
        );
        // sampling happens exactly one tick (1 ps) from the edge; the
        // trailing low half completes the period before the next drive.
        assert!(tb.contains("#4.999;") && tb.contains("#0.001;"), "{tb}");
        assert!(
            tb.contains("    d = 1'd1;\n    #4.999;"),
            "stimulus driven at cycle start, before the edge:\n{tb}"
        );
        assert!(
            tb.contains("clk = 1'b0;\n    #4.999;"),
            "falling edge closes the half period:\n{tb}"
        );
        assert!(tb.contains("TRACE TIMEOUT"), "watchdog present");
    }

    #[test]
    fn combinational_testbench_omits_clock() {
        let f = fixture(false);
        let tb = gen_testbench(&f);
        assert!(
            !tb.contains("clk"),
            "clock must be absent for combinational fixtures:\n{tb}"
        );
        assert!(tb.contains("$display(\"TRACE 0 pre q 4 %b\", q);"), "{tb}");
        assert!(tb.contains("d = 4'ha;"), "{tb}");
    }

    #[test]
    fn every_bundled_fast_fixture_is_valid() {
        let root = crate_root();
        let mut checked = 0;
        for dir in [FIXTURE_DIR, SCHEDULED_DIR] {
            let dir = root.join(dir);
            let Ok(entries) = fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().is_some_and(|x| x == "json") {
                    load_fixture(&path)
                        .unwrap_or_else(|e| panic!("invalid fixture {}: {e}", path.display()));
                    checked += 1;
                }
            }
        }
        assert!(
            checked >= 1,
            "fixture directories must not be empty once populated"
        );
    }
}
