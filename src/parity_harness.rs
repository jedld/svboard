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
    time::Instant,
};

pub const SCHEMA: &str = "svboard-parity/1";
pub const FIXTURE_DIR: &str = "tests/parity/fixtures";
pub const SCHEDULED_DIR: &str = "tests/parity/scheduled";
const TIERS: [&str; 3] = ["fast", "extended", "scheduled"];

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
        return Err(format!("value {text:?} for a {width}-bit signal must be an explicit bit pattern"));
    }
    let (prefix, digits) = match text.find('\'') {
        Some(i) => (text[..i].to_ascii_lowercase(), text[i + 1..].to_string()),
        None => (String::new(), text.to_string()),
    };
    // A numeric width prefix (8'hFB) must agree with the declared signal width.
    if !prefix.is_empty() && prefix != "0" && prefix != "0x" && prefix != "0b" {
        let declared: usize = prefix.parse().map_err(|_| format!("bad width prefix in {text:?}"))?;
        if declared != width {
            return Err(format!("width prefix {declared} in {text:?} disagrees with signal width {width}"));
        }
    }
    let (bits, icarus) = if digits.starts_with('b') && !digits.starts_with("0b") {
        let raw: String = digits[1..].chars().filter(|c| *c != '_').collect();
        if raw.len() != width {
            return Err(format!("bit pattern {text:?} has {} bits, expected {width}", raw.len()));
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
            return Err(format!("hex literal {text:?} exceeds 127 bits; use a bit pattern"));
        }
        let hex = digits.trim_start_matches('h').trim_start_matches("0x").replace('_', "");
        if hex.is_empty() || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(format!("invalid hex literal {text:?}"));
        }
        let v = u128::from_str_radix(&hex, 16).map_err(|_| format!("hex literal {text:?} out of range"))?;
        if v >= (1u128 << width) {
            return Err(format!("hex literal {text:?} does not fit {width} bits"));
        }
        let bits = (0..width).map(|i| if (v >> i) & 1 == 1 { Bit::One } else { Bit::Zero }).collect();
        (bits, format!("{width}'h{hex}"))
    } else {
        if width >= 128 {
            return Err(format!("decimal literal {text:?} exceeds 127 bits; use a bit pattern"));
        }
        if text.starts_with('-') {
            return Err(format!("negative decimal {text:?} is ambiguous; use hex or a bit pattern"));
        }
        if !digits.bytes().all(|b| b.is_ascii_digit()) {
            return Err(format!("invalid value {text:?}"));
        }
        let v: u128 = digits.parse().map_err(|_| format!("value {text:?} out of range"))?;
        if v >= (1u128 << width) {
            return Err(format!("value {text:?} does not fit {width} bits"));
        }
        let bits = (0..width).map(|i| if (v >> i) & 1 == 1 { Bit::One } else { Bit::Zero }).collect();
        (bits, format!("{width}'d{digits}"))
    };
    Ok(ValueSpec { width, bits, icarus })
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
            .map(|v| v.as_str().map(str::to_string).ok_or_else(|| format!("{key} entries must be strings")))
            .collect(),
        Some(_) => Err(format!("{key} must be an array")),
    }
}

/// Load and validate one fixture manifest. All validation errors are hard
/// errors: a malformed fixture can never count toward acceptance.
pub fn load_fixture(path: &Path) -> Result<Fixture, String> {
    let text = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let doc: Value = serde_json::from_str(&text).map_err(|e| format!("{}: invalid JSON: {e}", path.display()))?;
    if doc.get("schema").and_then(Value::as_str) != Some(SCHEMA) {
        return Err(format!("{}: unsupported schema {:?}", path.display(), doc.get("schema")));
    }
    let id = req_str(&doc, "id")?;
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_string();
    if id != stem {
        return Err(format!("fixture id {id:?} does not match file stem {stem:?}"));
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
                .ok_or_else(|| format!("{id}: {key} entry needs a width"))? as usize;
            if width == 0 || width > 1024 {
                return Err(format!("{id}: {key} {name:?} width {width} out of range 1..=1024"));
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
                parse_value(text, sig.width).map_err(|e| format!("{id}: vector {i} input {:?}: {e}", sig.name))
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
                    .map(|f| f.as_bool().ok_or_else(|| format!("{id}: vector {i} observe entries must be bool")))
                    .collect::<Result<_, _>>()?
            }
            Some(_) => return Err(format!("{id}: vector {i} observe must be an array")),
        };
        vectors.push(Vector { drive: drive?, observe });
    }
    let clocked = match doc.get("clocked") {
        None => true,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err(format!("{id}: clocked must be a boolean")),
    };
    let clock = doc.get("clock");
    let high_ns = clock.and_then(|c| c.get("high_ns")).and_then(Value::as_f64).unwrap_or(5.0);
    let low_ns = clock.and_then(|c| c.get("low_ns")).and_then(Value::as_f64).unwrap_or(5.0);
    if clocked {
        for (what, v) in [("high_ns", high_ns), ("low_ns", low_ns)] {
            let ticks = (v * 1000.0).round();
            if ticks < 2.0 || (v * 1000.0 - ticks).abs() > 1e-6 {
                return Err(format!("{id}: clock {what} must be a multiple of 1 ps and at least 2 ps (got {v})"));
            }
        }
    }
    let declared_timeout = doc.get("timeout_cycles").and_then(Value::as_u64).unwrap_or(0) as usize;
    let timeout_cycles = if declared_timeout == 0 { vectors.len().max(32) } else { declared_timeout };
    if timeout_cycles < vectors.len() {
        return Err(format!(
            "{id}: timeout_cycles ({timeout_cycles}) is below the {} vector count",
            vectors.len()
        ));
    }
    let tier = doc.get("tier").and_then(Value::as_str).unwrap_or("fast").to_string();
    if !TIERS.contains(&tier.as_str()) {
        return Err(format!("{id}: unknown tier {tier:?} (expected fast|extended|scheduled)"));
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
    Ok(Fixture {
        path: path.to_path_buf(),
        id,
        top,
        files,
        clocked,
        clock_port: doc.get("clock_port").and_then(Value::as_str).unwrap_or("clk").to_string(),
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
        expected_fail: doc.get("expected_fail").and_then(Value::as_str).map(str::to_string),
    })
}

/// All valid fixture manifests in the accepted tiers, sorted by id. A
/// malformed manifest is returned as an invalid placeholder so the runner
/// reports it as a hard failure instead of silently dropping it.
pub fn discover(root: &Path, tier_filter: &str) -> Vec<Fixture> {
    let mut fixtures = Vec::new();
    for dir in [FIXTURE_DIR, SCHEDULED_DIR] {
        let dir = root.join(dir);
        let Ok(entries) = fs::read_dir(&dir) else { continue };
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
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("manifest").to_string();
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
    format!("TRACE {} {} {} {} {}", o.cycle, o.phase, o.signal, o.width, o.bits)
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
        if width == 0 || bits.len() != width || !bits.bytes().all(|b| matches!(b, b'0' | b'1' | b'x' | b'z')) {
            return Err(format!("invalid {}-bit value {:?} at line {}", width, fields[5], n + 1));
        }
        trace.push(Obs { cycle, phase: fields[2].into(), signal: fields[3].into(), width, bits });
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
                        expected.get(j).map(format_obs).unwrap_or_else(|| "<missing>".into()),
                        actual.get(j).map(format_obs).unwrap_or_else(|| "<missing>".into())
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
    let mut notes = Vec::new();
    for o in icarus {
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
                    .ok_or_else(|| format!("no child scope {name:?} in {:?}", sim.scopes[scope].name))?;
            }
            (parts[n - 1], scope)
        }
    };
    let sig = *sim
        .scopes[scope]
        .signals
        .get(signal_name)
        .ok_or_else(|| format!("signal {path:?} not found in elaborated design"))?;
    Ok(Loc { sig, path: vec![], lo: 0, w: sim.sigs[sig].w })
}

/// Drive the svboard engine from the fixture and emit its normalized trace.
pub fn run_svboard(f: &Fixture) -> Result<(Vec<Obs>, Vec<String>), String> {
    let root = crate_root();
    let mut design = Design { modules: vec![], packages: vec![] };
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
                return Err(format!("{}: cannot parse parameter {name} = {text:?}: {:?}", f.id, p.errors));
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
            return Err(format!("{}: clock port {:?} is not a top-level signal", f.id, f.clock_port));
        }
        sim.set_clock_rate_mhz(1000.0 / f.period_ns())
            .map_err(|e| format!("{}: clock rate: {e}", f.id))?;
    }
    sim.reset();
    let in_locs: Result<Vec<Loc>, String> = f.inputs.iter().map(|s| resolve_top_path(&sim, &s.name)).collect();
    let out_locs: Result<Vec<Loc>, String> = f.outputs.iter().map(|s| resolve_top_path(&sim, &s.name)).collect();
    let in_locs = in_locs?;
    let out_locs = out_locs?;
    if f.vectors.len() > f.timeout_cycles {
        return Err(format!("{}: {} vectors exceed timeout_cycles {}", f.id, f.vectors.len(), f.timeout_cycles));
    }
    let mut trace = Vec::new();
    for (cycle, v) in f.vectors.iter().enumerate() {
        for (spec, loc) in v.drive.iter().zip(&in_locs) {
            sim.set_val(loc, Val { bits: spec.bits.clone(), signed: false });
        }
        for oi in 0..f.outputs.len() {
            if v.observe[oi] {
                let o = &f.outputs[oi];
                trace.push(Obs { cycle: cycle as u64, phase: "pre".into(), signal: o.name.clone(), width: o.width, bits: sim.read(&out_locs[oi]).binary() });
            }
        }
        if f.clocked {
            if !sim.step_half() {
                return Err(format!("{}: rising edge {} was not detected", f.id, cycle + 1));
            }
            for oi in 0..f.outputs.len() {
                if v.observe[oi] {
                    let o = &f.outputs[oi];
                    trace.push(Obs { cycle: cycle as u64, phase: "post".into(), signal: o.name.clone(), width: o.width, bits: sim.read(&out_locs[oi]).binary() });
                }
            }
            sim.step_half(); // falling edge before the next stimulus
        }
    }
    Ok((trace, warnings))
}

// ---------------------------------------------------------------- icarus

struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Scratch {
        let path = std::env::temp_dir().join(format!("svboard-parity-{}-{}", tag, std::process::id()));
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
    Command::new(name).arg("-V").output().is_ok().then(|| PathBuf::from(name))
}

pub fn tool_version(name: &str) -> String {
    match tool(name) {
        Some(p) => Command::new(&p)
            .arg("-V")
            .output()
            .ok()
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .and_then(|s| s.lines().next().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string))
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
            f.params.iter().map(|(n, e)| format!(".{n}({e})")).collect::<Vec<_>>().join(", ")
        )
    };
    tb.push_str(&format!("  {}{pfx} u_dut({});\n", f.top, conns.join(", ")));
    let watchdog =
        if f.clocked { (f.timeout_cycles as f64 + 1.0) * f.period_ns() } else { f.timeout_cycles as f64 + 1.0 };
    // $finish(0): suppress Icarus's exit banner so stdout stays parseable.
    tb.push_str(&format!("  initial begin #{watchdog}; $display(\"TRACE TIMEOUT\"); $finish(0); end\n"));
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
    compile.args(["-g2012", "-s", "parity_tb", "-o"]).arg(&image).arg(&bench);
    for file in &f.files {
        let path = root.join(file);
        compile.arg("-I").arg(path.parent().unwrap_or(&root)).arg(&path);
    }
    let out = compile.output().map_err(|e| format!("cannot run iverilog: {e}"))?;
    write_best_effort(
        &scratch.join("icarus-compile.log"),
        &format!("status: {}\nstderr:\n{}", out.status, String::from_utf8_lossy(&out.stderr)),
    );
    if !out.status.success() {
        return Err(format!("Icarus compile failed: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    let run = Command::new(&vvp).arg(&image).output().map_err(|e| format!("cannot run vvp: {e}"))?;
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
        return Err(format!("vvp exited {}: stderr: {}", run.status, String::from_utf8_lossy(&run.stderr).trim()));
    }
    let stderr = String::from_utf8_lossy(&run.stderr).trim().to_string();
    if !stderr.is_empty() {
        return Err(format!("vvp emitted diagnostics (refused as unexpected): {stderr}"));
    }
    let stdout = String::from_utf8_lossy(&run.stdout).to_string();
    parse_trace(&stdout).map_err(|e| {
        format!("Icarus trace invalid: {e}\nstdout was:\n{}", stdout.trim())
    })
}

fn write_best_effort(path: &Path, content: &str) {
    let _ = fs::File::create(path).and_then(|mut f| f.write_all(content.as_bytes()));
}

// ---------------------------------------------------------------- runner

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Status {
    Pass,
    Fail,
    Skip,
    ExpectedFail,
    UnexpectedPass,
}

#[derive(Debug)]
pub struct Report {
    pub id: String,
    pub tier: String,
    pub status: Status,
    pub detail: Option<String>,
    pub observations: usize,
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
    let mut report = |status, detail: Option<String>, observations, artifact| Report {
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
        return report(Status::Fail, Some("malformed fixture manifest (see stderr)".into()), 0, None);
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
            let status = if f.expected_fail.is_some() { Status::ExpectedFail } else { Status::Fail };
            let art = if status == Status::Fail { Some(keep_artifacts(f, &scratch)) } else { None };
            return report(status, Some(e), 0, art);
        }
    };
    let unknown_notes = match check_unknowns(f, &icarus_trace) {
        Ok(notes) => notes,
        Err(e) => return report(Status::Fail, Some(e), icarus_trace.len(), Some(keep_artifacts(f, &scratch))),
    };
    let mut r = match compare_traces(&icarus_trace, &svb_trace) {
        Ok(()) => {
            if let Some(reason) = &f.expected_fail {
                report(
                    Status::UnexpectedPass,
                    Some(format!("fixture declared expected_fail ({reason}) but the engines match")),
                    icarus_trace.len(),
                    None,
                )
            } else {
                report(Status::Pass, None, icarus_trace.len(), None)
            }
        }
        Err(e) => {
            if f.expected_fail.is_some() {
                report(Status::ExpectedFail, Some(e), icarus_trace.len(), None)
            } else {
                report(Status::Fail, Some(e), icarus_trace.len(), Some(keep_artifacts(f, &scratch)))
            }
        }
    };
    r.unknown_notes = unknown_notes;
    r
}

/// On failure, retain the exact inputs needed to replay: manifest,
/// generated bench, Icarus logs, and the reproduction command.
fn keep_artifacts(f: &Fixture, scratch: &Scratch) -> PathBuf {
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
         cd {root} && cargo run --release -- --parity {fixture_rel}\n",
        f.id,
        about::BUILD.revision(),
        root = root.display(),
        id = f.id,
    );
    write_best_effort(&dir.join("REPLAY.txt"), &replay);
    dir
}

// ---------------------------------------------------------------- cli

/// Headless `--parity` entry point shared by local runs and CI.
pub fn cli(args: &[String]) -> i32 {
    let mut tier = "fast";
    let mut list = false;
    let mut explicit: Vec<PathBuf> = vec![];
    let mut i = 2;
    let mut load_error = false;
    while i < args.len() {
        match args[i].as_str() {
            "--tier" => {
                tier = args.get(i + 1).map(String::as_str).unwrap_or("fast");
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
    let fixtures: Vec<Fixture> = if explicit.is_empty() {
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
    println!("parity: {} fixture(s), tier filter {tier:?}", fixtures.len());
    println!("tools: {} | {} | svboard {}", tool_version("iverilog"), tool_version("vvp"), about::BUILD.revision());
    let mut counts = [0u32; 5]; // pass fail skip xfail xpass
    let mut failed = load_error;
    for f in &fixtures {
        let r = run_fixture(f);
        println!("{}", r.line());
        if let Some(d) = &r.detail {
            for line in d.lines().skip(1) {
                println!("  | {line}");
            }
            if r.status == Status::Fail {
                if let Some(a) = &r.artifact {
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
    use super::*;

    fn obs(cycle: u64, phase: &str, signal: &str, width: usize, bits: &str) -> Obs {
        Obs { cycle, phase: phase.into(), signal: signal.into(), width, bits: bits.into() }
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
            inputs: vec![SigDecl { name: "d".into(), width: if clocked { 1 } else { 4 } }],
            outputs: vec![SigDecl { name: "q".into(), width: if clocked { 1 } else { 4 } }],
            vectors: vec![Vector {
                drive: vec![parse_value(if clocked { "1" } else { "0xa" }, if clocked { 1 } else { 4 }).unwrap()],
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
            expected_fail: None,
        }
    }

    fn minimal_manifest(extra: &str) -> String {
        format!(
            r#"{{"schema":"{SCHEMA}","id":"m","top":"dut","files":["x.sv"],"inputs":[{{"name":"a","width":4}}],"outputs":[{{"name":"y","width":4}}],"vectors":[{{"drive":["0"]}}]{extra}}}"#
        )
    }

    fn load_text(text: &str) -> Result<Fixture, String> {
        let dir = std::env::temp_dir().join(format!("svboard-parity-loader-{}", std::process::id()));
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
        assert_eq!(dec.bits.iter().rev().map(|b| b.as_char()).collect::<String>(), "11111010");
        let hex = parse_value("0xfb", 16).unwrap();
        assert_eq!(hex.icarus, "16'hfb");
        assert_eq!(hex.bits.iter().rev().map(|b| b.as_char()).collect::<String>(), "0000000011111011");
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
            minimal_manifest("").replace("{\"drive\":[\"0\"]}", "{\"drive\":[\"0\"],\"observe\":[true,false,true]}"),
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
        assert_eq!(parse_trace("TRACE 1 post y 4 01xZ").unwrap()[0].bits, "01xz");
        assert!(parse_trace("TRACE TIMEOUT").unwrap_err().contains("timeout"));
    }

    #[test]
    fn comparator_detects_every_divergence_class() {
        let base = || vec![obs(0, "pre", "y", 4, "0010"), obs(0, "post", "y", 4, "0011"), obs(1, "post", "y", 4, "0100")];
        assert!(compare_traces(&base(), &base()).is_ok());
        // value
        let mut v = base();
        v[1].bits = "0010".into();
        assert!(compare_traces(&base(), &v).unwrap_err().contains("first divergence at observation 1"));
        // width rendering
        let mut w = base();
        w[2].bits = "100".into();
        w[2].width = 3;
        assert!(compare_traces(&base(), &w).is_err());
        // timing (cycle/phase)
        let mut t = base();
        t[2].cycle = 2;
        assert!(compare_traces(&base(), &t).unwrap_err().contains("observation 2"));
        let mut p = base();
        p[1].phase = "pre".into();
        assert!(compare_traces(&base(), &p).is_err());
        // missing observation on either side
        let short = base()[..2].to_vec();
        let err = compare_traces(&base(), &short).unwrap_err();
        assert!(err.contains("svboard is missing 1 records") && err.contains("TRACE 1 post y 4 0100"), "{err}");
        let err = compare_traces(&short, &base()).unwrap_err();
        assert!(err.contains("Icarus is missing"), "{err}");
    }

    #[test]
    fn unknowns_in_required_observations_fail_unless_declared() {
        let f = fixture(true);
        let with_x = vec![obs(0, "pre", "q", 1, "0"), obs(0, "post", "q", 1, "x")];
        assert_eq!(check_unknowns(&f, &with_x).unwrap_err().contains("unknown value in required observation"), true);
        let relaxed = Fixture { allow_unknown: vec!["q".into()], ..f.clone() };
        let notes = check_unknowns(&relaxed, &with_x).unwrap();
        assert_eq!(notes.len(), 1, "declared exclusion must be reported, not hidden");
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
        assert_eq!(r.status, Status::Fail, "required CI must fail when tools are absent");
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
        let f = Fixture { files: vec!["tests/parity/fixtures/../fixtures/nonexistent_dut_missing.sv".into()], ..fixture(false) };
        let r = run_fixture(&f);
        assert_eq!(r.status, Status::Fail, "{:?}", r.detail);
        let err = r.detail.unwrap();
        assert!(err.contains("compile failed") || err.contains("not found in elaborated"), "{err}");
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
        fs::write(&dut, "module wdm(input [3:0] a, output [3:0] y); assign y = a; endmodule\n").unwrap();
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
        assert!(pre < edge && edge < post, "pre sample before the edge, post sample after it:\n{tb}");
        // sampling happens exactly one tick (1 ps) from the edge; the
        // trailing low half completes the period before the next drive.
        assert!(tb.contains("#4.999;") && tb.contains("#0.001;"), "{tb}");
        assert!(tb.contains("    d = 1'd1;\n    #4.999;"), "stimulus driven at cycle start, before the edge:\n{tb}");
        assert!(tb.contains("clk = 1'b0;\n    #4.999;"), "falling edge closes the half period:\n{tb}");
        assert!(tb.contains("TRACE TIMEOUT"), "watchdog present");
    }

    #[test]
    fn combinational_testbench_omits_clock() {
        let f = fixture(false);
        let tb = gen_testbench(&f);
        assert!(!tb.contains("clk"), "clock must be absent for combinational fixtures:\n{tb}");
        assert!(tb.contains("$display(\"TRACE 0 pre q 4 %b\", q);"), "{tb}");
        assert!(tb.contains("d = 4'ha;"), "{tb}");
    }

    #[test]
    fn every_bundled_fast_fixture_is_valid() {
        let root = crate_root();
        let mut checked = 0;
        for dir in [FIXTURE_DIR, SCHEDULED_DIR] {
            let dir = root.join(dir);
            let Ok(entries) = fs::read_dir(&dir) else { continue };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().is_some_and(|x| x == "json") {
                    load_fixture(&path).unwrap_or_else(|e| panic!("invalid fixture {}: {e}", path.display()));
                    checked += 1;
                }
            }
        }
        assert!(checked >= 1, "fixture directories must not be empty once populated");
    }
}
