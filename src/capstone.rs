//! CPU capstone harness: runs a pinned real-world RISC-V core through the
//! same differential machinery as `parity_harness`, and reports two distinct
//! results per fixture:
//!
//!   1. **rtl-parity** — the pinned RTL, elaboration parameters, initial
//!      memory image and stimulus are identical in both engines; every
//!      declared observation (request/commit handshakes, addresses, write
//!      data, byte strobes, trace port, halt, trap) is compared cycle by
//!      cycle in the same pre-edge / post-NBA phases as the parity suite,
//!      followed by a final memory-signature window.
//!   2. **oracle** — an independently authored RV32I ISS
//!      (`tests/capstone/harness/riscv_iss.py`) runs the same program image;
//!      its ordered bus-commit stream, RAM window and completion are compared
//!      with *each* engine's commit stream, and reported separately.
//!
//! A third, supplementary software check (`verify_image.py`) validates the
//! program image and the ISS decoder against external tools; it is reported
//! on its own line.
//!
//! A passing Icarus run is not svboard parity; a passing ISS comparison is
//! not RTL parity. See `SVBOARD_PARITY_TEST_PLAN.md` (Milestone 4) and
//! `tests/capstone/README.md` for provenance and licences.

use crate::{
    about,
    ast::Design,
    lexer,
    logic4::Bit,
    parity_harness::{self as ph, Obs, Scratch, Status},
    parser, preproc,
    sim::{Loc, Sim, Val},
};
use serde_json::Value;
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::Instant,
};

pub const CAP_SCHEMA: &str = "svboard-capstone/1";
pub const CAP_FIXTURE_DIR: &str = "tests/capstone/fixtures";

// ---------------------------------------------------------------- fixture

#[derive(Debug, Clone)]
pub struct Observation {
    pub name: String,
    pub width: usize,
    /// Path inside the elaborated DUT; defaults to `name`. Dotted paths reach
    /// below the top scope (e.g. `core.mem_addr`).
    pub path: String,
    /// True when the name is a port of the top module (connected in the
    /// generated bench); false when it is an internal signal (aliased with a
    /// hierarchical reference).
    pub port: bool,
}

#[derive(Debug, Clone)]
pub struct MemSig {
    pub scope: String,
    pub signal: String,
    pub first: usize,
    pub last: usize,
    pub width: usize,
}

impl MemSig {
    fn elem_name(&self, k: usize) -> String {
        format!("{}[{}]", self.signal, k)
    }
}

#[derive(Debug, Clone)]
pub struct Oracle {
    pub tool: String,
    pub script: String,
    pub image: String,
}

#[derive(Debug, Clone)]
pub struct CapFixture {
    pub path: PathBuf,
    pub id: String,
    pub top: String,
    pub files: Vec<String>,
    pub include_dirs: Vec<String>,
    pub params: Vec<(String, String)>,
    pub high_ns: f64,
    pub low_ns: f64,
    pub clock_port: String,
    pub reset_port: String,
    pub reset_cycles: usize,
    /// Observations are only recorded from this cycle on. Reset and
    /// initialization are not "observed": the profile requires deterministic
    /// reset before any required observation, and both engines differ in what
    /// "before reset" means (Icarus regs are X, svboard zero-initializes).
    /// The excluded region is reported, never hidden.
    pub observe_from_cycle: usize,
    pub timeout_cycles: usize,
    /// Extra reset pulses asserted during the run: (start cycle, length).  The
    /// cycle numbers index the same counter that indexes observations, so both
    /// engines see the pulse on exactly the same run cycles.
    pub reset_pulses: Vec<(usize, usize)>,
    /// Levels driven onto declared inputs during the run (the reset port is not
    /// one of them: reset has its own, always-present mechanism).
    pub input_pulses: Vec<InputPulse>,
    /// Commits the program asserts must appear, in order, in each engine's stream.
    pub expect_commits: Vec<CommitAssert>,
    /// Commits that must never appear (the program's failure markers).
    pub forbid_commits: Vec<CommitAssert>,
    pub halt_signal: String,
    pub inputs: Vec<(String, usize)>,
    pub observations: Vec<Observation>,
    pub memsig: Option<MemSig>,
    pub oracle: Option<Oracle>,
    /// Set instead of `oracle` when the architectural layer genuinely does not
    /// apply (e.g. a mid-run reset, which a single uninterrupted ISS run cannot
    /// model).  The reason is printed, so an absent oracle is never a silent gap.
    pub oracle_skip: Option<String>,
    pub tier: String,
    pub tags: Vec<String>,
    // Declared by the fixture manifest; the fixture-parsing test checks it.
    #[allow(dead_code)]
    pub profile: Vec<String>,
    pub expected_warnings: Vec<String>,
    pub parser_errors: Vec<String>,
    pub allow_unknown: Vec<UnknownExclusion>,
    pub expected_fail: Option<String>,
}

/// A commit the program itself decides, asserted against each engine's own commit
/// stream.  This is a third layer, deliberately not merged with the other two: it
/// is not an architectural oracle (nothing outside the program decided these
/// values), and it is not RTL parity (parity would pass just as happily if both
/// engines agreed on taking the *wrong* branch).  A self-checking program branches
/// to a failure marker when its own comparison disagrees, so its commit stream
/// carries its verdict, and this makes reading that verdict part of the gate rather
/// than part of the analysis that happens afterwards.
#[derive(Debug, Clone)]
pub struct CommitAssert {
    pub data: u64,
    pub addr: Option<u64>,
    // The fixture author's explanation, parsed with the assertion.
    #[allow(dead_code)]
    pub note: Option<String>,
}

/// A level driven onto a declared top-level input for a window of run cycles.
/// The window indexes the same cycle counter as the observations, so the Rust
/// stepper and the generated Icarus bench assert the level on the same cycles -
/// which matters most for stimulus the core reacts to *and consumes*: an
/// interrupt request that one engine saw and the other did not would be a
/// difference in what the machine was told, not in how it was modelled.
#[derive(Debug, Clone)]
pub struct InputPulse {
    pub signal: String,
    pub start: usize,
    pub cycles: usize,
    pub value: u64,
}

/// An explicitly declared unknown-value exclusion: `signal` may read X/Z at
/// or below `until_cycle`, and only with a written justification. Outside
/// that window an unknown value is always a hard failure.
#[derive(Debug, Clone)]
pub struct UnknownExclusion {
    pub signal: String,
    /// Lower bound of the exclusion window, inclusive.  Without it the window
    /// opens at the first observed cycle.  A mid-run reset re-initializes
    /// pipeline registers to X in a four-state simulator, so the unknown region
    /// is no longer a single prefix: several narrow windows beat one wide one,
    /// because everything between the windows is still compared.
    pub from_cycle: Option<usize>,
    pub until_cycle: Option<usize>,
    pub note: String,
}

/// Does this declaration cover the sample at `cycle`?  Several declarations may
/// name the same signal; a sample is excused if any one of them covers it.
fn exclusion_covers(ex: &UnknownExclusion, cycle: u64) -> bool {
    ex.from_cycle.map_or(true, |c| cycle >= c as u64)
        && ex.until_cycle.map_or(true, |c| cycle <= c as u64)
}

/// Human-readable summary of the windows declared for a signal, used in the
/// audit errors so a reviewer can see which window the offending sample fell
/// between.
fn declared_windows(f: &CapFixture, signal: &str) -> String {
    let windows: Vec<String> = f
        .allow_unknown
        .iter()
        .filter(|e| e.signal == signal)
        .map(|e| match (e.from_cycle, e.until_cycle) {
            (Some(a), Some(b)) => format!("{a}..={b}"),
            (Some(a), None) => format!("{a}..end"),
            (None, Some(b)) => format!("start..={b}"),
            (None, None) => "whole run".to_string(),
        })
        .collect();
    if windows.is_empty() {
        "no declaration".to_string()
    } else {
        windows.join(", ")
    }
}

impl CapFixture {
    /// Is the reset port asserted on this run cycle?  The initial reset and any
    /// declared mid-run pulses are part of the stimulus both engines must see
    /// identically, so both the Rust stepper and the generated Verilog bench ask
    /// this one question.
    pub fn reset_active(&self, cycle: usize) -> bool {
        cycle < self.reset_cycles
            || self
                .reset_pulses
                .iter()
                .any(|(start, len)| cycle >= *start && cycle < start + len)
    }

    /// The same condition as Verilog, for the generated testbench.
    /// The level a declared input carries on `cycle`: the reset port keeps its own
    /// mechanism, a pulsed input takes the pulse value inside its (half-open) window
    /// and 0 outside, and any other declared input is simply held at 0.
    pub fn input_level(&self, name: &str, cycle: usize) -> u64 {
        if name == self.reset_port {
            return u64::from(self.reset_active(cycle));
        }
        for p in &self.input_pulses {
            if p.signal == name && cycle >= p.start && cycle < p.start + p.cycles {
                return p.value;
            }
        }
        0
    }

    /// The same schedule as an expression for the generated Icarus bench, built from
    /// the same `input_pulses`/`reset_pulses` data the Rust stepper reads.  Both
    /// engines therefore stimulus from one definition; a fixture cannot drive one
    /// simulator earlier or later than the other by editing a string.
    pub fn input_drive_verilog(&self, name: &str, width: usize) -> String {
        if name == self.reset_port {
            return format!(
                "{} ? {width}'d1 : {width}'d0",
                self.reset_condition_verilog("c")
            );
        }
        let idle = format!("{width}'d0");
        let mut expr = idle.clone();
        for p in self.input_pulses.iter().rev().filter(|p| p.signal == name) {
            // Parenthesise the nested conditional instead of leaning on Verilog's
            // right-associative `?:`, so the generated line reads like the fixture.
            let nested = if expr == idle {
                idle.clone()
            } else {
                format!("({expr})")
            };
            expr = format!(
                "((c >= {}) && (c < {})) ? {width}'d{} : {nested}",
                p.start,
                p.start + p.cycles,
                p.value
            );
        }
        expr
    }

    fn reset_condition_verilog(&self, var: &str) -> String {
        let mut parts = vec![format!("({var} < {})", self.reset_cycles)];
        for (start, len) in &self.reset_pulses {
            parts.push(format!("(({var} >= {start}) && ({var} < {}))", start + len));
        }
        parts.join(" || ")
    }

    pub fn period_ns(&self) -> f64 {
        self.high_ns + self.low_ns
    }
    pub fn required() -> bool {
        std::env::var("SVBOARD_CAPSTONE_REQUIRED").is_ok_and(|v| v == "1")
            || std::env::var("SVBOARD_PARITY_REQUIRED").is_ok_and(|v| v == "1")
    }
}

fn str_list(doc: &Value, key: &str, default: Vec<String>) -> Result<Vec<String>, String> {
    match doc.get(key) {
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

fn sorted_unique(mut v: Vec<String>) -> Vec<String> {
    v.sort();
    v.dedup();
    v
}

/// Load and validate one capstone manifest. Malformed manifests are hard
/// failures; a fixture also records the engine diagnostics that are expected,
/// so it doubles as the gap inventory for the pinned RTL.
pub fn load_cap_fixture(path: &Path) -> Result<CapFixture, String> {
    let text = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let doc: Value = serde_json::from_str(&text)
        .map_err(|e| format!("{}: invalid JSON: {e}", path.display()))?;
    if doc.get("schema").and_then(Value::as_str) != Some(CAP_SCHEMA) {
        return Err(format!(
            "{}: unsupported schema {:?}",
            path.display(),
            doc.get("schema")
        ));
    }
    let id = doc
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("{}: missing id", path.display()))?
        .to_string();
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
    let top = doc
        .get("top")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("{id}: missing top"))?
        .to_string();
    let files = str_list(&doc, "files", vec![])?;
    if files.is_empty() {
        return Err(format!("{id}: files must not be empty"));
    }
    let include_dirs = str_list(&doc, "include_dirs", vec![])?;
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
    let clock = doc.get("clock");
    let high_ns = clock
        .and_then(|c| c.get("high_ns"))
        .and_then(Value::as_f64)
        .unwrap_or(5.0);
    let low_ns = clock
        .and_then(|c| c.get("low_ns"))
        .and_then(Value::as_f64)
        .unwrap_or(5.0);
    for (what, v) in [("high_ns", high_ns), ("low_ns", low_ns)] {
        let ticks = (v * 1000.0).round();
        if ticks < 2.0 || (v * 1000.0 - ticks).abs() > 1e-6 {
            return Err(format!(
                "{id}: clock {what} must be a multiple of 1 ps and at least 2 ps (got {v})"
            ));
        }
    }
    let reset_cycles = doc.get("reset_cycles").and_then(Value::as_u64).unwrap_or(1) as usize;
    if reset_cycles == 0 {
        return Err(format!("{id}: reset_cycles must be at least 1"));
    }
    let timeout_cycles = doc
        .get("timeout_cycles")
        .and_then(Value::as_u64)
        .unwrap_or(0) as usize;
    // Reset pulses during the run: (start, length).  Validated to be ordered,
    // disjoint, inside the run window, and clear of the initial reset.
    let mut reset_pulses: Vec<(usize, usize)> = Vec::new();
    match doc.get("reset_pulses") {
        None => {}
        Some(Value::Array(list)) => {
            for p in list {
                let (start, len) = if let Some(o) = p.as_object() {
                    (
                        o.get("start_cycle").and_then(Value::as_u64).unwrap_or(0) as usize,
                        o.get("cycles").and_then(Value::as_u64).unwrap_or(0) as usize,
                    )
                } else if let Some(a) = p.as_array() {
                    (
                        a.first().and_then(Value::as_u64).unwrap_or(0) as usize,
                        a.get(1).and_then(Value::as_u64).unwrap_or(0) as usize,
                    )
                } else {
                    return Err(format!(
                        "{id}: reset_pulses entries must be objects or [start, length]"
                    ));
                };
                if len == 0 {
                    return Err(format!(
                        "{id}: reset_pulses entry at cycle {start} has a zero length"
                    ));
                }
                if start < reset_cycles {
                    return Err(format!(
                        "{id}: reset_pulses entry at cycle {start} falls inside the initial reset ({reset_cycles} cycles)"
                    ));
                }
                if start + len > timeout_cycles {
                    return Err(format!(
                        "{id}: reset_pulses entry at cycle {start} runs past timeout_cycles ({timeout_cycles})"
                    ));
                }
                reset_pulses.push((start, len));
            }
            reset_pulses.sort();
            for w in reset_pulses.windows(2) {
                if w[0].0 + w[0].1 > w[1].0 {
                    return Err(format!(
                        "{id}: reset_pulses at cycles {} and {} overlap",
                        w[0].0, w[1].0
                    ));
                }
            }
        }
        Some(_) => return Err(format!("{id}: reset_pulses must be an array")),
    }

    let oracle_skip = match doc.get("oracle_skip") {
        None => None,
        Some(Value::String(t)) if !t.trim().is_empty() => Some(t.trim().to_string()),
        Some(Value::String(_)) => {
            return Err(format!("{id}: oracle_skip needs a non-empty reason"));
        }
        Some(_) => return Err(format!("{id}: oracle_skip must be a string")),
    };

    // Declaring both an oracle and a non-applicable oracle is ambiguous: the
    // reader cannot tell which layer was meant to run.
    if oracle_skip.is_some() && doc.get("oracle").is_some() {
        return Err(format!(
            "{id}: a fixture may declare either oracle or oracle_skip, not both"
        ));
    }

    if timeout_cycles <= reset_cycles {
        return Err(format!("{id}: timeout_cycles must exceed reset_cycles"));
    }
    let width_seen = |name: &str, width: usize, key: &str| -> Result<(), String> {
        if width == 0 || width > 1024 {
            return Err(format!(
                "{id}: {key} {name:?} width {width} out of range 1..=1024"
            ));
        }
        Ok(())
    };
    let inputs = {
        let items = doc
            .get("inputs")
            .and_then(Value::as_array)
            .ok_or_else(|| format!("{id}: inputs must be an array"))?;
        let mut out: Vec<(String, usize)> = Vec::new();
        for item in items {
            let name = item
                .get("name")
                .and_then(Value::as_str)
                .ok_or_else(|| format!("{id}: inputs entry needs a name"))?
                .to_string();
            let width = item
                .get("width")
                .and_then(Value::as_u64)
                .ok_or_else(|| format!("{id}: inputs entry needs a width"))?
                as usize;
            width_seen(&name, width, "inputs")?;
            if out.iter().any(|s| s.0 == name) {
                return Err(format!("{id}: duplicate inputs entry {name:?}"));
            }
            out.push((name, width));
        }
        out
    };
    let observations = {
        let items = doc
            .get("observations")
            .and_then(Value::as_array)
            .ok_or_else(|| format!("{id}: observations must be an array"))?;
        let mut out: Vec<Observation> = Vec::new();
        for item in items {
            let name = item
                .get("name")
                .and_then(Value::as_str)
                .ok_or_else(|| format!("{id}: observation entry needs a name"))?
                .to_string();
            let width = item
                .get("width")
                .and_then(Value::as_u64)
                .ok_or_else(|| format!("{id}: observation entry needs a width"))?
                as usize;
            width_seen(&name, width, "observations")?;
            let has_path = item.get("path").and_then(Value::as_str).is_some();
            let path = item
                .get("path")
                .and_then(Value::as_str)
                .unwrap_or(&name)
                .to_string();
            // `port` defaults to true only for an observation that names no path at all -
            // that is what a top-level port looks like.  The moment a fixture writes a
            // path, it must also say whether that path is a port or an internal signal:
            // a dotted path silently inheriting `port: true` ends up in the generated
            // bench's port list, where the only symptom is an Icarus elaboration error
            // ("port `c_pcpi_timeout` is not a port of u_dut") rather than a word about
            // the fixture that caused it.
            let port = match item.get("port").and_then(Value::as_bool) {
                Some(v) => v,
                None if has_path => {
                    return Err(format!(
                        "{id}: observation {name:?} gives a path {path:?} but does not say whether it is a port; add \"port\": true for a top-level port or false for a signal inside the design"
                    ));
                }
                None => true,
            };
            if out.iter().any(|o| o.name == name) {
                return Err(format!("{id}: duplicate observation {name:?}"));
            }
            out.push(Observation {
                name,
                width,
                path,
                port,
            });
        }
        if out.is_empty() {
            return Err(format!("{id}: nothing to observe"));
        }
        out
    };
    let halt_signal = doc
        .get("halt_signal")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("{id}: missing halt_signal"))?
        .to_string();
    if !observations.iter().any(|o| o.name == halt_signal) {
        return Err(format!(
            "{id}: halt_signal {halt_signal:?} is not an observation"
        ));
    }
    let commit_asserts = |key: &str| -> Result<Vec<CommitAssert>, String> {
        let empty = Value::Array(Vec::new());
        let list = doc.get(key).unwrap_or(&empty);
        if list.is_null() {
            return Ok(Vec::new());
        }
        let arr = list
            .as_array()
            .ok_or_else(|| format!("{id}: {key} must be an array"))?;
        let parse = |v: &Value| -> Option<u64> {
            match v {
                // A number is fine, but a hex string is the form that survives a
                // diff review: the marker is something a person has to read.
                Value::String(t) => {
                    let t = t.replace('_', "");
                    let t = t.trim();
                    let digits = t
                        .strip_prefix("0x")
                        .or_else(|| t.strip_prefix("0X"))
                        .unwrap_or(t);
                    u64::from_str_radix(digits, 16).ok()
                }
                Value::Number(n) => n.as_u64(),
                _ => None,
            }
        };
        let mut out = Vec::new();
        for e in arr {
            let obj = e
                .as_object()
                .ok_or_else(|| format!("{id}: {key} entries must be objects"))?;
            let data = parse(obj.get("data").unwrap_or(&Value::Null))
                .ok_or_else(|| format!("{id}: {key} entry needs a hex `data` value"))?;
            let addr = match obj.get("addr") {
                Some(v) => Some(
                    parse(v)
                        .ok_or_else(|| format!("{id}: {key} entry has an unparseable `addr`"))?,
                ),
                None => None,
            };
            out.push(CommitAssert {
                data,
                addr,
                note: obj.get("note").and_then(Value::as_str).map(str::to_string),
            });
        }
        Ok(out)
    };
    let expect_commits = commit_asserts("expect_commits")?;
    let forbid_commits = commit_asserts("forbid_commits")?;
    if (doc.get("expect_commits").is_some() || doc.get("forbid_commits").is_some())
        && expect_commits.is_empty()
        && forbid_commits.is_empty()
    {
        return Err(format!(
            "{id}: expect_commits/forbid_commits were declared but carry no assertions; drop the keys or say what the program must commit"
        ));
    }
    let input_pulses = {
        // A level driven onto a declared input for a window of run cycles.  The
        // declared `inputs` list is what makes this meaningful: it is how both
        // engines know the signal exists and how wide it is, so a pulse cannot be
        // aimed at a signal one engine has and the other does not.
        let reset_port = doc
            .get("reset_port")
            .and_then(Value::as_str)
            .unwrap_or("rst")
            .to_string();
        let empty = Value::Array(Vec::new());
        let list = doc.get("input_pulses").unwrap_or(&empty);
        let arr = list
            .as_array()
            .ok_or_else(|| format!("{id}: input_pulses must be an array"))?;
        let mut v: Vec<InputPulse> = Vec::new();
        for e in arr {
            let obj = e
                .as_object()
                .ok_or_else(|| format!("{id}: input_pulses entries must be objects"))?;
            let getf = |k: &str| obj.get(k).and_then(Value::as_str).map(|x| x.to_string());
            let getu = |k: &str| obj.get(k).and_then(Value::as_u64);
            let signal =
                getf("signal").ok_or_else(|| format!("{id}: input_pulses entry needs a signal"))?;
            let start = getu("start_cycle")
                .ok_or_else(|| format!("{id}: input_pulses entry needs a start_cycle"))?
                as usize;
            let cycles = getu("cycles")
                .ok_or_else(|| format!("{id}: input_pulses entry needs a cycle count"))?
                as usize;
            let value = getu("value").unwrap_or(1);
            let width = match inputs.iter().find(|(n, _)| *n == signal) {
                Some((_, w)) => *w,
                None => {
                    return Err(format!(
                        "{id}: input_pulses drives {signal:?} which is not a declared input; declare it in `inputs` first"
                    ));
                }
            };
            if signal == reset_port {
                return Err(format!(
                    "{id}: {signal:?} is the reset port; reset is driven by reset_cycles/reset_pulses, not input_pulses"
                ));
            }
            if cycles == 0 {
                return Err(format!(
                    "{id}: input_pulses entry for {signal:?} at cycle {start} has a zero length"
                ));
            }
            if width >= 64 || value >= (1u64 << width) {
                return Err(format!(
                    "{id}: input_pulses value {value} for {signal:?} does not fit {width} bit(s)"
                ));
            }
            if start < reset_cycles {
                return Err(format!(
                    "{id}: input_pulses entry for {signal:?} at cycle {start} falls inside the initial reset ({reset_cycles} cycles)"
                ));
            }
            if start + cycles > timeout_cycles {
                return Err(format!(
                    "{id}: input_pulses entry for {signal:?} at cycle {start} runs past timeout_cycles ({timeout_cycles})"
                ));
            }
            v.push(InputPulse {
                signal,
                start,
                cycles,
                value,
            });
        }
        v.sort_by_key(|p| (p.signal.clone(), p.start));
        for w in v.windows(2) {
            if w[0].signal == w[1].signal && w[1].start < w[0].start + w[0].cycles {
                return Err(format!(
                    "{id}: input_pulses for {} overlap at cycles {} and {}",
                    w[0].signal, w[0].start, w[1].start
                ));
            }
        }
        v
    };
    if inputs
        .iter()
        .any(|(n, _)| observations.iter().any(|o| &o.name == n))
    {
        return Err(format!(
            "{id}: a signal cannot be both an input and an observation"
        ));
    }
    let memsig = match doc.get("memory_signature") {
        None => None,
        Some(v) => Some(MemSig {
            scope: v
                .get("scope_path")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            signal: v
                .get("signal")
                .and_then(Value::as_str)
                .ok_or_else(|| format!("{id}: memory_signature needs a signal"))?
                .to_string(),
            first: v.get("first_word").and_then(Value::as_u64).unwrap_or(0) as usize,
            last: v.get("last_word").and_then(Value::as_u64).unwrap_or(0) as usize,
            width: v.get("width").and_then(Value::as_u64).unwrap_or(32) as usize,
        }),
    };
    if let Some(m) = &memsig {
        if m.last < m.first {
            return Err(format!(
                "{id}: memory_signature window {}..{} is empty or reversed",
                m.first, m.last
            ));
        }
        if m.last - m.first >= 4096 {
            return Err(format!(
                "{id}: memory_signature window is too large ({} words)",
                m.last - m.first + 1
            ));
        }
    }
    let oracle = match doc.get("oracle") {
        None => None,
        Some(v) => Some(Oracle {
            tool: v
                .get("tool")
                .and_then(Value::as_str)
                .unwrap_or("python3")
                .to_string(),
            script: v
                .get("script")
                .and_then(Value::as_str)
                .ok_or_else(|| format!("{id}: oracle needs a script"))?
                .to_string(),
            image: v
                .get("image")
                .and_then(Value::as_str)
                .ok_or_else(|| format!("{id}: oracle needs an image"))?
                .to_string(),
        }),
    };
    let allow_unknown = {
        match doc.get("allow_unknown") {
            None => vec![],
            Some(Value::Array(items)) => {
                let mut out = Vec::new();
                for item in items {
                    let signal = item
                        .get("signal")
                        .and_then(Value::as_str)
                        .ok_or_else(|| format!("{id}: allow_unknown entry needs a signal"))?
                        .to_string();
                    let until_cycle = match item.get("until_cycle") {
                        None => None,
                        Some(v) => Some(v.as_u64().ok_or_else(|| {
                            format!("{id}: allow_unknown.until_cycle must be a number")
                        })? as usize),
                    };
                    let from_cycle = match item.get("from_cycle") {
                        None => None,
                        Some(v) => Some(v.as_u64().ok_or_else(|| {
                            format!("{id}: allow_unknown.from_cycle must be a number")
                        })? as usize),
                    };
                    if let (Some(a), Some(b)) = (from_cycle, until_cycle) {
                        if a > b {
                            return Err(format!(
                                "{id}: allow_unknown {signal:?} window {a}..={b} is empty (from_cycle after until_cycle)"
                            ));
                        }
                    }
                    let note = item
                        .get("note")
                        .and_then(Value::as_str)
                        .ok_or_else(|| format!("{id}: allow_unknown entry {signal:?} needs a note (exclusions are never silent)"))?
                        .to_string();
                    if !observations.iter().any(|o| o.name == signal) {
                        return Err(format!(
                            "{id}: allow_unknown {signal:?} is not an observed signal"
                        ));
                    }
                    out.push(UnknownExclusion {
                        signal,
                        from_cycle,
                        until_cycle,
                        note,
                    });
                }
                out
            }
            Some(_) => return Err(format!("{id}: allow_unknown must be an array of objects")),
        }
    };
    let tier = doc
        .get("tier")
        .and_then(Value::as_str)
        .unwrap_or("extended")
        .to_string();
    if !matches!(tier.as_str(), "fast" | "extended" | "scheduled") {
        return Err(format!(
            "{id}: unknown tier {tier:?} (expected fast|extended|scheduled)"
        ));
    }
    let observe_from_cycle = doc
        .get("observe_from_cycle")
        .and_then(Value::as_u64)
        .unwrap_or(0) as usize;
    if observe_from_cycle >= timeout_cycles {
        return Err(format!(
            "{id}: observe_from_cycle ({observe_from_cycle}) must be below timeout_cycles ({timeout_cycles})"
        ));
    }
    Ok(CapFixture {
        path: path.to_path_buf(),
        id,
        top,
        files,
        include_dirs,
        params,
        high_ns,
        low_ns,
        clock_port: doc
            .get("clock_port")
            .and_then(Value::as_str)
            .unwrap_or("clk")
            .to_string(),
        reset_port: doc
            .get("reset_port")
            .and_then(Value::as_str)
            .unwrap_or("rst")
            .to_string(),
        observe_from_cycle,
        reset_cycles,
        timeout_cycles,
        halt_signal,
        input_pulses,
        expect_commits,
        forbid_commits,
        inputs,
        observations,
        memsig,
        oracle,
        oracle_skip,
        reset_pulses,
        tier,
        tags: str_list(&doc, "tags", vec![])?,
        profile: str_list(&doc, "profile", vec![])?,
        expected_warnings: sorted_unique(str_list(&doc, "expected_warnings", vec![])?),
        parser_errors: sorted_unique(str_list(&doc, "parser_errors", vec![])?),
        allow_unknown,
        expected_fail: doc
            .get("expected_fail")
            .and_then(Value::as_str)
            .map(str::to_string),
    })
}

pub fn discover_cap(root: &Path, tier_filter: &str) -> Vec<CapFixture> {
    let dir = root.join(CAP_FIXTURE_DIR);
    let mut out = Vec::new();
    let Ok(entries) = fs::read_dir(&dir) else {
        return out;
    };
    let mut paths: Vec<_> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .collect();
    paths.sort();
    for p in paths {
        match load_cap_fixture(&p) {
            Ok(f) if tier_accepted(&f.tier, tier_filter) => out.push(f),
            Ok(_) => {}
            Err(e) => {
                eprintln!("ERROR {p:?}: {e}");
                let stem = p
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("manifest")
                    .to_string();
                let mut f = blank_fixture();
                f.id = format!("INVALID:{stem}");
                f.path = p;
                out.push(f);
            }
        }
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

fn tier_accepted(tier: &str, filter: &str) -> bool {
    match filter {
        "all" => true,
        "extended" => matches!(tier, "fast" | "extended"),
        _ => tier == "fast",
    }
}

fn blank_fixture() -> CapFixture {
    CapFixture {
        path: PathBuf::new(),
        id: String::new(),
        top: String::new(),
        files: vec![],
        include_dirs: vec![],
        params: vec![],
        high_ns: 5.0,
        low_ns: 5.0,
        clock_port: "clk".into(),
        reset_port: "rst".into(),
        reset_cycles: 1,
        observe_from_cycle: 0,
        timeout_cycles: 0,
        halt_signal: "o_done".into(),
        inputs: vec![],
        observations: vec![],
        memsig: None,
        oracle: None,
        oracle_skip: None,
        reset_pulses: vec![],
        input_pulses: vec![],
        expect_commits: vec![],
        forbid_commits: vec![],
        tier: "extended".into(),
        tags: vec![],
        profile: vec![],
        expected_warnings: vec![],
        parser_errors: vec![],
        allow_unknown: vec![],
        expected_fail: None,
    }
}

// ---------------------------------------------------------------- front end

/// Elaborate the pinned RTL for svboard, asserting the recorded parser and
/// elaboration diagnostics exactly: svboard's gaps in the pinned RTL are
/// named by the fixture rather than silently swallowed.
pub fn elaborate(f: &CapFixture) -> Result<Sim, String> {
    let root = ph::crate_root();
    let mut design = Design {
        modules: vec![],
        packages: vec![],
        typedefs: Vec::new(),
    };
    let mut pp = preproc::Preproc::new();
    for extra in &f.include_dirs {
        pp.add_include_dir(&root.join(extra));
    }
    for file in &f.files {
        let path = root.join(file);
        let source = fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let dir = path.parent().unwrap_or(&root);
        pp.add_include_dir(dir);
        let processed = pp.run(&source, dir);
        let mut p = parser::Parser::new(lexer::tokenize(&processed), file);
        let parsed = p.parse_design();
        let got = sorted_unique(p.errors.clone());
        if got != f.parser_errors {
            return Err(format!(
                "{}: parser diagnostics mismatch: engine says {:?}, fixture records {:?}",
                f.id, got, f.parser_errors
            ));
        }
        for m in parsed.modules {
            if !design.modules.iter().any(|x| x.name == m.name) {
                design.modules.push(m);
            }
        }
        design.packages.extend(parsed.packages);
        // File-scope typedefs travel with the design (see the parity harness):
        // the last definition of a name wins, so a header included by two files
        // cannot leave two entries under one name.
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
    if sim.top == usize::MAX {
        return Err(format!(
            "{}: top module {:?} did not elaborate",
            f.id, f.top
        ));
    }
    let got = sorted_unique(sim.warnings.clone());
    if got != f.expected_warnings {
        return Err(format!(
            "{}: elaboration warnings mismatch: engine says {:?}, fixture records {:?}",
            f.id, got, f.expected_warnings
        ));
    }
    Ok(sim)
}

/// Resolve a (possibly dotted) scope path to a whole signal.
/// Resolve a (possibly dotted) scope path to a whole signal. A trailing
/// `[n]` selects one element of an unpacked array, so `core.cpuregs[2]` is a
/// legal probe path in both engines (Icarus binds the same text).
fn resolve(sim: &Sim, path: &str) -> Result<Loc, String> {
    let (base, index) = match (path.rfind('['), path.strip_suffix(']')) {
        (Some(p), Some(_)) => {
            let text = &path[p + 1..path.len() - 1];
            let n = text
                .parse::<usize>()
                .map_err(|_| format!("{path:?}: {text:?} is not an array index"))?;
            (&path[..p], Some(n))
        }
        _ => (path, None),
    };
    let loc = resolve_scope(sim, &base)?;
    let Some(n) = index else { return Ok(loc) };
    let children = &sim.sigs[loc.sig].children;
    if children.is_empty() {
        return Err(format!(
            "{path} is not an unpacked array in the elaborated design"
        ));
    }
    let elem = *children.get(n).ok_or_else(|| {
        format!(
            "{path} is out of range (array has {} elements)",
            children.len()
        )
    })?;
    Ok(Loc {
        sig: elem,
        path: vec![],
        lo: 0,
        w: sim.sigs[elem].w,
    })
}

fn resolve_scope(sim: &Sim, path: &str) -> Result<Loc, String> {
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
        .ok_or_else(|| format!("signal {path:?} not found in the elaborated design"))?;
    Ok(Loc {
        sig,
        path: vec![],
        lo: 0,
        w: sim.sigs[sig].w,
    })
}

/// One element of an unpacked memory, e.g. `mem[7]` in the top scope.
fn resolve_mem(sim: &Sim, scope_path: &str, signal: &str, index: usize) -> Result<Loc, String> {
    let path = if scope_path.is_empty() {
        signal.to_string()
    } else {
        format!("{scope_path}.{signal}")
    };
    resolve(sim, &format!("{path}[{index}]"))
}

// ---------------------------------------------------------------- svboard

/// Run the pinned program on the svboard engine and emit normalized records.
/// Run the pinned program on the svboard engine and emit normalized records.
/// The boolean says whether the fixture's halt signal was seen; a run that
/// never halts still returns its (truncated) trace so the caller can compare
/// it against Icarus and say *where* the engines part company, instead of
/// only reporting that svboard never finished.
pub fn run_cap_svboard(f: &CapFixture) -> Result<(Vec<Obs>, bool), String> {
    let mut sim = elaborate(f)?;
    // Metadata before values: every observed signal must exist, with the
    // declared width, at the declared elaboration path.
    let mut locs = Vec::new();
    for o in &f.observations {
        let loc = resolve(&sim, &o.path)?;
        if sim.sigs[loc.sig].w != o.width {
            return Err(format!(
                "{}: metadata mismatch for {}/{:?}: elaborated width {}, fixture declares {}",
                f.id, f.top, o.name, sim.sigs[loc.sig].w, o.width
            ));
        }
        locs.push(loc);
    }
    let mut in_locs = Vec::new();
    for (name, width) in &f.inputs {
        let loc = resolve(&sim, name)?;
        if sim.sigs[loc.sig].w != *width {
            return Err(format!(
                "{}: input {name:?} elaborated width {}, fixture declares {}",
                f.id, sim.sigs[loc.sig].w, width
            ));
        }
        in_locs.push(loc);
    }
    if !sim.scopes[sim.top].signals.contains_key(&f.clock_port) {
        return Err(format!(
            "{}: clock port {:?} is not a top-level signal",
            f.id, f.clock_port
        ));
    }
    sim.set_clock_rate_mhz(1000.0 / f.period_ns())
        .map_err(|e| format!("{}: clock rate: {e}", f.id))?;
    sim.reset();
    let halt_idx = f
        .observations
        .iter()
        .position(|o| o.name == f.halt_signal)
        .ok_or_else(|| format!("{}: halt signal is not observed", f.id))?;
    let nobs = f.observations.len();
    let mut trace = Vec::new();
    let mut halted_at = None;
    for cycle in 0..f.timeout_cycles {
        for (loc, (name, width)) in in_locs.iter().zip(&f.inputs) {
            // The stimulus schedule comes from the fixture (reset windows plus any
            // declared input pulses), and the same schedule generates the Icarus
            // bench, so a level is asserted on the same run cycles in both engines.
            let level = f.input_level(name, cycle);
            let bits: Vec<_> = (0..*width)
                .map(|i| {
                    if (level >> i) & 1 == 1 {
                        Bit::One
                    } else {
                        Bit::Zero
                    }
                })
                .collect();
            sim.set_val(
                loc,
                Val {
                    bits: bits.into(),
                    signed: false,
                },
            );
        }
        let observed = cycle >= f.observe_from_cycle;
        for (i, o) in f.observations.iter().enumerate() {
            if !observed {
                continue;
            }
            trace.push(Obs {
                cycle: cycle as u64,
                phase: "pre".into(),
                signal: o.name.clone(),
                width: o.width,
                bits: sim.read(&locs[i]).binary(),
            });
        }
        if !sim.step_half() {
            return Err(format!(
                "{}: rising edge {} was not detected",
                f.id,
                cycle + 1
            ));
        }
        for (i, o) in f.observations.iter().enumerate() {
            if !observed {
                continue;
            }
            trace.push(Obs {
                cycle: cycle as u64,
                phase: "post".into(),
                signal: o.name.clone(),
                width: o.width,
                bits: sim.read(&locs[i]).binary(),
            });
        }
        // The halt flag is read on every cycle, including inside the
        // unobserved reset window; only the compared trace respects the window.
        let halt_bits = if observed {
            trace[trace.len() - nobs + halt_idx].bits.clone()
        } else {
            sim.read(&locs[halt_idx]).binary()
        };
        if all_ones(&halt_bits) {
            halted_at = Some(cycle);
            break;
        }
        sim.step_half(); // falling edge before the next stimulus
    }
    let halted = halted_at.is_some();
    if let Some(cycle) = halted_at {
        push_mem_sig_svboard(f, &sim, cycle, &mut trace)?;
    }
    Ok((trace, halted))
}

fn push_mem_sig_svboard(
    f: &CapFixture,
    sim: &Sim,
    cycle: usize,
    trace: &mut Vec<Obs>,
) -> Result<(), String> {
    let Some(m) = &f.memsig else { return Ok(()) };
    for k in m.first..=m.last {
        let loc = resolve_mem(sim, &m.scope, &m.signal, k)?;
        if sim.sigs[loc.sig].w != m.width {
            return Err(format!(
                "{}: memory element {}/{}/{}[{}] has width {}, fixture declares {}",
                f.id, f.top, f.top, m.signal, k, sim.sigs[loc.sig].w, m.width
            ));
        }
        trace.push(Obs {
            cycle: cycle as u64,
            phase: "post".into(),
            signal: m.elem_name(k),
            width: m.width,
            bits: sim.read(&loc).binary(),
        });
    }
    Ok(())
}

fn all_ones(bits: &str) -> bool {
    !bits.is_empty() && bits.chars().all(|c| c == '1')
}

// ---------------------------------------------------------------- icarus

/// Generate the race-free Icarus bench from the same manifest that drives
/// svboard: identical reset sequence, identical phases, identical observation
/// list and identical final memory window.
pub fn gen_cap_bench(f: &CapFixture) -> String {
    let mut tb = format!(
        "`timescale 1ns/1ps\nmodule cap_tb;\n  reg {} = 1'b0;\n",
        f.clock_port
    );
    for (name, width) in &f.inputs {
        tb.push_str(&format!("  reg [{}:0] {name} = 1'b0;\n", width - 1));
    }
    for o in &f.observations {
        tb.push_str(&format!("  wire [{}:0] {};\n", o.width - 1, o.name));
    }
    for o in &f.observations {
        if !o.port {
            tb.push_str(&format!("  assign {} = u_dut.{};\n", o.name, o.path));
        }
    }
    let mut conns: Vec<String> = vec![format!(".{}({})", f.clock_port, f.clock_port)];
    conns.extend(f.inputs.iter().map(|(n, _)| format!(".{n}({n})")));
    conns.extend(
        f.observations
            .iter()
            .filter(|o| o.port)
            .map(|o| format!(".{}({})", o.name, o.name)),
    );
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
    // Verilog-2001 strict mode forbids declarations inside unnamed blocks, so
    // loop variables live at module scope.
    tb.push_str("  integer c;\n");
    if f.memsig.is_some() {
        tb.push_str("  integer k;\n");
    }
    let period = f.period_ns();
    let watchdog = (f.timeout_cycles as f64 + 1.0) * period;
    tb.push_str(&format!(
        "  initial begin #{watchdog}; $display(\"TRACE TIMEOUT\"); $finish(0); end\n"
    ));
    tb.push_str(&format!(
        "  initial begin\n    for (c = 0; c < {}; c = c + 1) begin\n",
        f.timeout_cycles
    ));
    for (name, width) in &f.inputs {
        tb.push_str(&format!(
            "      {name} = {};\n",
            f.input_drive_verilog(name, *width)
        ));
    }
    tb.push_str(&format!("      #{};\n", f.low_ns - 0.001));
    // The clock edge is unconditional: the observation window must never
    // change the schedule, only what gets recorded.
    let open_win = |tb: &mut String| {
        if f.observe_from_cycle > 0 {
            tb.push_str(&format!("      if (c >= {}) begin\n", f.observe_from_cycle));
        }
    };
    let close_win = |tb: &mut String| {
        if f.observe_from_cycle > 0 {
            tb.push_str("      end\n");
        }
    };
    open_win(&mut tb);
    for o in &f.observations {
        tb.push_str(&format!(
            "        $display(\"TRACE %0d pre {} {} %b\", c, {});\n",
            o.name, o.width, o.name
        ));
    }
    close_win(&mut tb);
    tb.push_str("      clk = 1'b1;\n      #0.001;\n");
    open_win(&mut tb);
    for o in &f.observations {
        tb.push_str(&format!(
            "        $display(\"TRACE %0d post {} {} %b\", c, {});\n",
            o.name, o.width, o.name
        ));
    }
    close_win(&mut tb);
    tb.push_str(&format!("      if ({}) begin\n", f.halt_signal));
    if let Some(m) = &f.memsig {
        let hier = if m.scope.is_empty() {
            m.signal.clone()
        } else {
            format!("{}.{}", m.scope, m.signal)
        };
        tb.push_str(&format!(
            "        for (k = {}; k <= {}; k = k + 1) begin\n          $display(\"TRACE %0d post {}[%0d] {} %0{}b\", c, k, u_dut.{hier}[k]);\n        end\n",
            m.first, m.last, m.signal, m.width, m.width
        ));
    }
    tb.push_str("        $finish(0);\n      end\n");
    tb.push_str("      clk = 1'b0;\n");
    tb.push_str(&format!("      #{};\n    end\n", f.high_ns - 0.001));
    tb.push_str("    $display(\"TRACE TIMEOUT\");\n    $finish(0);\n  end\nendmodule\n");
    tb
}

pub fn run_cap_icarus(f: &CapFixture, scratch: &Path) -> Result<Vec<Obs>, String> {
    let (Some(iverilog), Some(vvp)) = (ph::tool("iverilog"), ph::tool("vvp")) else {
        return Err("TOOLS-MISSING: iverilog and vvp are required for differential runs".into());
    };
    let root = ph::crate_root();
    let bench = scratch.join("bench.v");
    fs::write(&bench, gen_cap_bench(f)).map_err(|e| format!("write bench: {e}"))?;
    let image = scratch.join("cap.vvp");
    let mut compile = Command::new(&iverilog);
    // `-I` before the sources — see parity_harness::run_icarus: Icarus 13
    // reads a `-I` that follows a source file as the preprocessor's own
    // argument, where it names a file called `-I` and fails.
    compile.args(["-g2005", "-s", "cap_tb"]);
    for file in &f.files {
        let path = root.join(file);
        compile.arg("-I").arg(path.parent().unwrap_or(&root));
    }
    for dir in &f.include_dirs {
        compile.arg("-I").arg(root.join(dir));
    }
    compile.arg("-o").arg(&image).arg(&bench);
    for file in &f.files {
        compile.arg(root.join(file));
    }
    let out = compile
        .output()
        .map_err(|e| format!("cannot run iverilog: {e}"))?;
    ph::write_best_effort(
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
    let cwarn = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if !cwarn.is_empty() {
        return Err(format!(
            "Icarus emitted compile diagnostics (refused as unexpected): {cwarn}"
        ));
    }
    let run = Command::new(&vvp)
        .arg(&image)
        .output()
        .map_err(|e| format!("cannot run vvp: {e}"))?;
    ph::write_best_effort(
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
    ph::parse_trace(&stdout)
        .map_err(|e| format!("Icarus trace invalid: {e}\nstdout was:\n{}", stdout.trim()))
}

// ---------------------------------------------------------------- oracle

#[derive(Debug, PartialEq, Eq, Clone)]
pub struct Commit {
    pub addr: u64,
    pub data: u64,
    pub strb: u32,
}

/// Ordered commit stream (one entry per observed store pulse) of one engine.
pub fn commits_from_trace(f: &CapFixture, trace: &[Obs]) -> Result<Vec<Commit>, String> {
    const NEED: [&str; 4] = ["o_store", "o_waddr", "o_wdata", "o_wstrb"];
    for w in NEED {
        if !f.observations.iter().any(|o| o.name == w) {
            return Err(format!(
                "{}: commit extraction needs observation {w:?}",
                f.id
            ));
        }
    }
    let mut grouped: Vec<(u64, [Option<&Obs>; 4])> = Vec::new();
    for o in trace
        .iter()
        .filter(|o| o.phase == "post" && NEED.contains(&o.signal.as_str()))
    {
        let idx = NEED.iter().position(|w| *w == o.signal).unwrap();
        match grouped.last_mut() {
            Some((c, slots)) if *c == o.cycle => slots[idx] = Some(o),
            _ => {
                let mut slots: [Option<&Obs>; 4] = [None, None, None, None];
                slots[idx] = Some(o);
                grouped.push((o.cycle, slots));
            }
        }
    }
    let mut out = Vec::new();
    for (cycle, slots) in grouped {
        let pick = |i: usize| -> Result<&Obs, String> {
            slots[i].ok_or_else(|| format!("cycle {cycle} is missing the {} record", NEED[i]))
        };
        let (store, addr, data, strb) = (pick(0)?, pick(1)?, pick(2)?, pick(3)?);
        if store.width != 1 || store.bits.len() != 1 {
            return Err(format!(
                "o_store at cycle {cycle} is {} bits, expected 1",
                store.bits.len()
            ));
        }
        if store.bits.contains('x') || store.bits.contains('z') {
            return Err(format!(
                "o_store at cycle {cycle} is unknown ({})",
                store.bits
            ));
        }
        if all_ones(&store.bits) {
            for s in [addr, data, strb] {
                if s.bits.contains('x') || s.bits.contains('z') {
                    return Err(format!(
                        "{} at cycle {cycle} is unknown ({}) on a committed store",
                        s.signal, s.bits
                    ));
                }
            }
            out.push(Commit {
                addr: bits_to_u64(&addr.bits),
                data: bits_to_u64(&data.bits),
                strb: bits_to_u32(&strb.bits),
            });
        }
    }
    Ok(out)
}

fn bits_to_u64(bits: &str) -> u64 {
    bits.chars()
        .fold(0u64, |acc, c| (acc << 1) | u64::from(c == '1'))
}
fn bits_to_u32(bits: &str) -> u32 {
    bits.chars()
        .fold(0u32, |acc, c| (acc << 1) | u32::from(c == '1'))
}

#[derive(Debug, Default)]
pub struct OracleReport {
    pub commits: Vec<Commit>,
    pub ram: Vec<(usize, u64)>,
    pub halted: bool,
    pub steps: u64,
    pub signature: String,
    pub trap: Option<String>,
}

/// Run the independently authored ISS on the same program image.
pub fn run_oracle(f: &CapFixture) -> Result<OracleReport, String> {
    if let Some(reason) = &f.oracle_skip {
        return Err(format!("oracle not applicable: {reason}"));
    }
    let Some(oracle) = &f.oracle else {
        return Err("no architectural oracle declared in the fixture".into());
    };
    let root = ph::crate_root();
    let script = root.join(&oracle.script);
    let image = root.join(&oracle.image);
    if ph::tool(&oracle.tool).is_none() {
        return Err(format!("ORACLE-MISSING: {} is not installed", oracle.tool));
    }
    if !script.exists() || !image.exists() {
        return Err(format!(
            "oracle inputs missing: {} or {}",
            script.display(),
            image.display()
        ));
    }
    let mut args = vec![
        script.to_string_lossy().to_string(),
        image.to_string_lossy().to_string(),
    ];
    if let Some(m) = &f.memsig {
        args.push(format!("--ram-window={}:{}", m.first, m.last - m.first + 1));
    }
    let out = Command::new(&oracle.tool)
        .args(&args)
        .current_dir(&root)
        .output()
        .map_err(|e| format!("cannot run {}: {e}", oracle.tool))?;
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    let mut rep = OracleReport::default();
    for line in stdout.lines() {
        let mut it = line.split_whitespace();
        match it.next().unwrap_or("") {
            "COMMIT" => {
                let field = |it: &mut std::str::SplitWhitespace<'_>,
                             what: &str|
                 -> Result<u64, String> {
                    let v = it
                        .next()
                        .ok_or_else(|| format!("COMMIT line is truncated: {line}"))?;
                    u64::from_str_radix(v, 16).map_err(|e| format!("bad COMMIT {what} {v:?}: {e}"))
                };
                rep.commits.push(Commit {
                    addr: field(&mut it, "address")?,
                    data: field(&mut it, "data")?,
                    strb: field(&mut it, "strobe")? as u32,
                });
            }
            "RAM" => {
                let a = it.next().ok_or("RAM line is truncated")?;
                let v = it.next().ok_or("RAM line is truncated")?;
                let a = u64::from_str_radix(a, 16)
                    .map_err(|e| format!("bad RAM address {a:?}: {e}"))?;
                let v =
                    u64::from_str_radix(v, 16).map_err(|e| format!("bad RAM value {v:?}: {e}"))?;
                rep.ram.push(((a / 4) as usize, v));
            }
            "HALTED" => {
                rep.halted = it.next().map(str::to_string).unwrap_or_default() == "1";
                rep.steps = it
                    .find(|s| s.starts_with("steps="))
                    .and_then(|s| s.trim_start_matches("steps=").parse().ok())
                    .unwrap_or(0);
                rep.signature = it
                    .find(|s| s.starts_with("signature="))
                    .map(|s| s.trim_start_matches("signature=").to_string())
                    .unwrap_or_default();
            }
            "TRAP" => rep.trap = Some(line.to_string()),
            _ => {}
        }
    }
    if out.status.code() != Some(0) {
        return Err(format!(
            "{} exited {}: {}",
            oracle.tool,
            out.status,
            stderr.trim().lines().next().unwrap_or("(no stderr)")
        ));
    }
    if let Some(t) = &rep.trap {
        return Err(format!("oracle trapped: {t}"));
    }
    Ok(rep)
}

/// Program-level self-assertions against one engine's commit stream.  Expected
/// commits must appear in order (not necessarily next to each other: the halt store
/// and other commits sit between them), and a forbidden commit may not appear at
/// all.  Applied to each engine separately, so both have to reach the program's
/// stated verdict.
fn check_commit_asserts(who: &str, f: &CapFixture, commits: &[Commit]) -> Result<(), String> {
    let show = |c: &CommitAssert| match c.addr {
        Some(a) => format!("{:08x} at {:08x}", c.data, a),
        None => format!("{:08x}", c.data),
    };
    let mut at = 0usize;
    for want in &f.expect_commits {
        let found = commits[at..]
            .iter()
            .position(|c| c.data == want.data && want.addr.map_or(true, |a| c.addr == a));
        let Some(off) = found else {
            let seen: Vec<String> = commits
                .iter()
                .take(10)
                .map(|c| format!("{:08x}", c.data))
                .collect();
            return Err(format!(
                "{}: expected commit {} never appeared after {} earlier commit(s); the program committed [{}]",
                who,
                show(want),
                at,
                seen.join(" ")
            ));
        };
        at += off + 1;
    }
    for bad in &f.forbid_commits {
        if let Some(c) = commits
            .iter()
            .find(|c| c.data == bad.data && bad.addr.map_or(true, |a| c.addr == a))
        {
            return Err(format!(
                "{}: forbidden commit {} appeared (address {:08x}, data {:08x}) - the fixture declares this commit must never happen",
                who,
                show(bad),
                c.addr,
                c.data
            ));
        }
    }
    Ok(())
}

fn compare_commits(who: &str, expected: &[Commit], actual: &[Commit]) -> Result<usize, String> {
    if expected.len() != actual.len() {
        return Err(format!(
            "{who}: commit count differs (oracle {}, engine {})",
            expected.len(),
            actual.len()
        ));
    }
    for (i, (e, a)) in expected.iter().zip(actual).enumerate() {
        // Address and strobe are compared exactly. The data is compared only
        // on the enabled byte lanes: the pinned core replicates a sub-word
        // value across the word, while the oracle places each byte in its own
        // lane, and masking compares the written content without preferring
        // either layout.
        let mut lane_mask = 0u64;
        for b in 0..4u32 {
            if a.strb & (1 << b) != 0 {
                lane_mask |= 0xFFu64 << (8 * b);
            }
        }
        let same =
            e.addr == a.addr && e.strb == a.strb && (e.data & lane_mask) == (a.data & lane_mask);
        if !same {
            return Err(format!(
                "{who}: commit {i}: oracle wrote {:#010x} <= {:#010x} strobe {:04b}, engine wrote {:#010x} <= {:#010x} strobe {:04b}",
                e.addr, e.data, e.strb, a.addr, a.data, a.strb
            ));
        }
    }
    Ok(expected.len())
}

/// RAM words of the signature window, as observed in an engine trace.
fn ram_window_from_trace(m: &MemSig, trace: &[Obs]) -> Vec<(usize, u64)> {
    let mut out = Vec::new();
    for o in trace {
        if let Some(rest) = o.signal.strip_prefix(&format!("{}[", m.signal)) {
            if let Some(idx) = rest.strip_suffix(']') {
                if let Ok(k) = idx.parse::<usize>() {
                    out.push((k, bits_to_u64(&o.bits)));
                }
            }
        }
    }
    out.sort();
    out
}

fn compare_ram(observed: &[(usize, u64)], oracle: &[(usize, u64)]) -> (Option<String>, Vec<usize>) {
    let mut missing = Vec::new();
    for (k, v) in oracle {
        match observed.iter().find(|(kk, _)| kk == k) {
            Some((_, vv)) => {
                if vv != v {
                    return (
                        Some(format!(
                            "RAM[{k}] (byte {:#x}): engine {}, oracle {:#010x}",
                            k * 4,
                            vv,
                            v
                        )),
                        vec![],
                    );
                }
            }
            None => missing.push(*k),
        }
    }
    (None, missing)
}

// ---------------------------------------------------------------- runner

#[derive(Debug)]
pub struct CapReport {
    pub id: String,
    // Recorded with the verdict for the run log; `line()` prints the summary.
    #[allow(dead_code)]
    pub tier: String,
    pub parity: Status,
    pub parity_detail: Option<String>,
    pub oracle: Status,
    pub oracle_detail: Option<String>,
    /// Program-level self-assertions; None when the fixture declares none.
    pub selfcheck: Option<Status>,
    pub selfcheck_detail: Option<String>,
    pub observations: usize,
    pub cycles: u64,
    pub commits: usize,
    pub unknown_notes: Vec<String>,
    pub elapsed_ms: u128,
    pub artifact: Option<PathBuf>,
    /// Top-level parameter overrides, rendered so the run log states which
    /// configuration produced these numbers (the same overrides go to both
    /// engines, but a reader has to be able to see it).
    pub config: String,
}

impl CapReport {
    fn line(&self) -> String {
        let sc = match self.selfcheck {
            Some(st) => format!(" selfcheck={}", status_word(st)),
            None => String::new(),
        };
        format!(
            "{} rtl-parity={} oracle={}{} cycles={} observations={} commits={}",
            self.id,
            status_word(self.parity),
            status_word(self.oracle),
            sc,
            self.cycles,
            self.observations,
            self.commits
        )
    }
}

fn status_word(s: Status) -> &'static str {
    match s {
        Status::Pass => "PASS",
        Status::Fail => "FAIL",
        Status::Skip => "SKIP",
        Status::NotApplicable => "n/a",
        Status::ExpectedFail => "XFAIL",
        Status::UnexpectedPass => "XPASS",
    }
}

/// Run one capstone fixture end to end. Parity and the architectural oracle
/// are evaluated and reported independently.
pub fn run_cap_fixture(f: &CapFixture) -> CapReport {
    let start = Instant::now();
    let required = CapFixture::required();
    let mut rep = CapReport {
        id: f.id.clone(),
        tier: f.tier.clone(),
        parity: Status::Fail,
        parity_detail: None,
        oracle: Status::Skip,
        oracle_detail: None,
        selfcheck: None,
        selfcheck_detail: None,
        observations: 0,
        cycles: 0,
        commits: 0,
        unknown_notes: vec![],
        elapsed_ms: 0,
        artifact: None,
        config: if f.params.is_empty() {
            String::new()
        } else {
            format!(
                "{} params: {}",
                f.top,
                f.params
                    .iter()
                    .map(|(n, v)| format!("{n}={v}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        },
    };
    if f.id.starts_with("INVALID:") {
        rep.parity_detail = Some("malformed capstone fixture manifest (see stderr)".into());
        rep.elapsed_ms = start.elapsed().as_millis();
        return rep;
    }
    if ph::tool("iverilog").is_none() || ph::tool("vvp").is_none() {
        rep.parity = if required { Status::Fail } else { Status::Skip };
        rep.oracle = rep.parity;
        rep.parity_detail = Some("iverilog/vvp not installed".into());
        rep.elapsed_ms = start.elapsed().as_millis();
        return rep;
    }
    let scratch = Scratch::new(&f.id);
    let icarus = run_cap_icarus(f, &scratch.0);
    let svboard = run_cap_svboard(f);
    let (ica, (svt, sv_halted)) = match (icarus, svboard) {
        (Ok(a), Ok(b)) => (a, b),
        (Err(e), Ok(_)) | (Ok(_), Err(e)) | (Err(e), Err(_)) => {
            rep.parity = if f.expected_fail.is_some() {
                Status::ExpectedFail
            } else {
                Status::Fail
            };
            rep.parity_detail = Some(e);
            if rep.parity == Status::Fail {
                rep.artifact = Some(keep_cap_artifacts(f, &scratch));
            }
            rep.elapsed_ms = start.elapsed().as_millis();
            return rep;
        }
    };
    rep.observations = ica.len();
    rep.cycles = ica.iter().map(|o| o.cycle).max().unwrap_or(0) + 1;
    let outcome = (|| -> Result<Vec<String>, String> {
        // Unknown values are audited the same way on both engines: each one is
        // either covered by a declared exclusion (counted and reported) or is a
        // failure. Neither engine is given a pass because it produced, or did
        // not produce, an X.
        let (mut notes, mut errs) = audit_unknowns(f, "Icarus", &ica);
        let (n2, e2) = audit_unknowns(f, "svboard", &svt);
        notes.extend(n2);
        errs.extend(e2);
        if !errs.is_empty() {
            let shown = errs.iter().take(3).cloned().collect::<Vec<_>>().join(" | ");
            let more = if errs.len() > 3 {
                format!(" (+{} more)", errs.len() - 3)
            } else {
                String::new()
            };
            return Err(format!(
                "{who}: {n} unknown value(s) not covered by a declared exclusion: {shown}{more}",
                who = f.id,
                n = errs.len()
            ));
        }
        // Samples the exclusions cover are dropped from *both* traces before
        // the record-by-record comparison, so what remains is only samples
        // with a logic value on both sides. Nothing disappears silently:
        // unknown_required() above audited every dropped sample, and the
        // notes it returned are printed with the result.
        let (ica2, sv2) = blank_unknowns(f, &ica, &svt);
        let incomplete = if sv_halted {
            String::new()
        } else {
            format!(
                " [{} never asserted within {} cycles on svboard: the svboard trace is truncated at the timeout]",
                f.halt_signal, f.timeout_cycles
            )
        };
        if let Err(e) = ph::compare_traces(&ica2, &sv2) {
            return Err(format!("{e}{incomplete}"));
        }
        if !sv_halted {
            return Err(format!(
                "{}: traces match up to the timeout, but {} never asserted within {} cycles on svboard",
                f.id, f.halt_signal, f.timeout_cycles
            ));
        }
        Ok(notes)
    })();
    match outcome {
        Ok(notes) => {
            rep.unknown_notes = notes;
            rep.parity = if f.expected_fail.is_some() {
                Status::UnexpectedPass
            } else {
                Status::Pass
            };
            if rep.parity == Status::UnexpectedPass {
                rep.parity_detail = Some(format!(
                    "fixture declares expected_fail ({}) but the engines match",
                    f.expected_fail.clone().unwrap_or_default()
                ));
            }
        }
        Err(e) => {
            rep.parity = if f.expected_fail.is_some() {
                Status::ExpectedFail
            } else {
                Status::Fail
            };
            rep.parity_detail = Some(e);
        }
    }
    // Program-level layer, separate from both of the others: a fixture can declare
    // commits the program must (or must not) produce, and each engine has to reach
    // that verdict on its own.  It runs whether or not an oracle does.
    if !(f.expect_commits.is_empty() && f.forbid_commits.is_empty()) {
        let outcome = (|| -> Result<String, String> {
            let ci = commits_from_trace(f, &ica)?;
            let cs = commits_from_trace(f, &svt)?;
            check_commit_asserts("Icarus", f, &ci)?;
            check_commit_asserts("svboard", f, &cs)?;
            Ok(format!(
                "{} expected and {} forbidden commit assertion(s) hold in both engines ({} commit(s) per engine)",
                f.expect_commits.len(),
                f.forbid_commits.len(),
                ci.len()
            ))
        })();
        match outcome {
            Ok(info) => {
                rep.selfcheck = Some(Status::Pass);
                rep.selfcheck_detail = Some(info);
            }
            Err(e) => {
                rep.selfcheck = Some(Status::Fail);
                rep.selfcheck_detail = Some(e);
            }
        }
    }
    // Architectural layer, reported separately from RTL parity.  A fixture that
    // genuinely has no applicable oracle says so with a reason; that is printed
    // as `n/a` and is not counted as a pass, a skip, or a failure.
    if let Some(reason) = &f.oracle_skip {
        rep.oracle = Status::NotApplicable;
        rep.oracle_detail = Some(format!("not applicable: {reason}"));
        // The engine commit streams still exist, so report how many there were
        // rather than leaving the count at zero and looking like nothing ran.
        if let Ok(c) = commits_from_trace(f, &ica) {
            rep.commits = c.len();
        }
    }
    match run_oracle(f) {
        Ok(o) => {
            rep.commits = o.commits.len();
            let detail = (|| -> Result<String, String> {
                let n_icarus =
                    compare_commits("Icarus", &o.commits, &commits_from_trace(f, &ica)?)?;
                let n_svb = compare_commits("svboard", &o.commits, &commits_from_trace(f, &svt)?)?;
                if n_icarus != n_svb {
                    return Err("commit counts disagree between engines".into());
                }
                if !o.halted {
                    return Err("oracle did not halt".into());
                }
                if let Some(m) = &f.memsig {
                    let observed = ram_window_from_trace(m, &ica);
                    let (bad, missing) = compare_ram(&observed, &o.ram);
                    if let Some(e) = bad {
                        return Err(e);
                    }
                    if !missing.is_empty() {
                        return Err(format!(
                            "the engine traces carry no value for {:?} of the signature window",
                            &missing[..missing.len().min(6)]
                        ));
                    }
                }
                Ok(format!(
                    "{} commits match the ISS on both engines; RAM window matches; {} steps, signature {}",
                    n_icarus, o.steps, o.signature
                ))
            })();
            match detail {
                Ok(info) => {
                    rep.oracle = Status::Pass;
                    rep.oracle_detail = Some(info);
                }
                Err(e) => {
                    rep.oracle = Status::Fail;
                    rep.oracle_detail = Some(e);
                }
            }
        }
        Err(e) => {
            if f.oracle_skip.is_some() {
                // The marker returned by run_oracle for a declared
                // not-applicable oracle; the reason was already recorded above,
                // so nothing is overwritten and nothing is hidden.
            } else {
                rep.oracle = if e.starts_with("ORACLE-MISSING") && !required {
                    Status::Skip
                } else {
                    Status::Fail
                };
                rep.oracle_detail = Some(e);
            }
        }
    }
    if rep.parity == Status::Fail || rep.oracle == Status::Fail {
        let dir = keep_cap_artifacts(f, &scratch);
        write_cap_traces(&dir, &ica, &svt);
        rep.artifact = Some(dir);
    }
    rep.elapsed_ms = start.elapsed().as_millis();
    rep
}

/// Drop the samples an `allow_unknown` entry covers, from both traces, so the
/// record comparison only sees samples that have a logic value in both
/// engines. An exclusion never drops a sample that both engines resolve.
fn blank_unknowns(f: &CapFixture, a: &[Obs], b: &[Obs]) -> (Vec<Obs>, Vec<Obs>) {
    let key = |o: &Obs| (o.cycle, o.phase.clone(), o.signal.clone());
    let mut drop: HashSet<(u64, String, String)> = HashSet::new();
    for o in a.iter().chain(b.iter()) {
        if !(o.bits.contains('x') || o.bits.contains('z')) {
            continue;
        }
        if let Some(ex) = f
            .allow_unknown
            .iter()
            .find(|e| e.signal == o.signal && exclusion_covers(e, o.cycle))
        {
            let _ = ex; // the covering entry is what justifies dropping the sample
            drop.insert(key(o));
        }
    }
    let keep = |t: &[Obs]| {
        t.iter()
            .filter(|o| !drop.contains(&key(o)))
            .cloned()
            .collect()
    };
    (keep(a), keep(b))
}

/// Audit every X/Z sample in one engine's trace against the fixture's declared
/// exclusions.  Returns (audit notes, errors): an unknown that is not covered
/// by a declaration, or that appears after the declaration's cycle window, is
/// an error.  Both engines are audited with the same rules, so neither side
/// passes by producing or not producing unknowns.
fn audit_unknowns(f: &CapFixture, who: &str, trace: &[Obs]) -> (Vec<String>, Vec<String>) {
    let mut notes = Vec::new();
    let mut errs = Vec::new();
    let mut counts: Vec<((String, String), usize, u64, u64, String)> = Vec::new();
    let mut totals: std::collections::HashMap<(String, String), usize> = Default::default();
    for o in trace {
        *totals
            .entry((who.to_string(), o.signal.clone()))
            .or_insert(0) += 1;
        if !(o.bits.contains('x') || o.bits.contains('z')) {
            continue;
        }
        // A sample is excused only by a declaration that names its signal *and*
        // covers its cycle.  Anything else is an error, and the message says
        // which windows were declared so the gap is visible.
        let Some(ex) = f
            .allow_unknown
            .iter()
            .find(|e| e.signal == o.signal && exclusion_covers(e, o.cycle))
        else {
            errs.push(format!(
                "{who}: unknown value for {} at cycle {} is outside every declared window (declared: {}) = {}",
                o.signal,
                o.cycle,
                declared_windows(f, &o.signal),
                o.bits
            ));
            continue;
        };
        let key = (who.to_string(), o.signal.clone());
        match counts.iter_mut().find(|(k, ..)| *k == key) {
            Some((_, n, lo, hi, ex_note)) => {
                *n += 1;
                *lo = (*lo).min(o.cycle);
                *hi = (*hi).max(o.cycle);
                *ex_note = ex.note.clone();
            }
            None => counts.push((key, 1, o.cycle, o.cycle, ex.note.clone())),
        }
    }
    // One aggregate line per (engine, signal): exclusions are reported with
    // their sample counts and cycle span, never hidden and never one line per
    // sample (which would bury the result under thousands of notes).
    counts.sort();
    for ((who, signal), n, lo, hi, note) in counts {
        let full = note.chars().count();
        let note: String = note.chars().take(96).collect();
        let ellipsis = if full > 96 { "…" } else { "" };
        let total = totals
            .get(&(who.clone(), signal.clone()))
            .copied()
            .unwrap_or(n);
        notes.push(format!(
            "{who}: {n} of {total} sample(s) of {signal} had no logic value (cycles {lo}..={hi}), \
             excluded by declaration; {} sample(s) of {signal} are still compared. Reason: {note}{ellipsis}",
            total - n
        ));
    }
    (notes, errs)
}

/// Write both normalized traces next to the Icarus logs so a divergence can
/// be diffed without re-running either engine.
fn write_cap_traces(dir: &Path, a: &[Obs], b: &[Obs]) {
    for (name, t) in [("icarus-trace.txt", a), ("svboard-trace.txt", b)] {
        let body: String = t
            .iter()
            .map(|o| {
                format!(
                    "TRACE {} {} {} {} {}",
                    o.cycle, o.phase, o.signal, o.width, o.bits
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        let _ = fs::write(dir.join(name), body + "\n");
    }
}

fn keep_cap_artifacts(f: &CapFixture, scratch: &Scratch) -> PathBuf {
    let dir = ph::crate_root()
        .join("target/capstone-failures")
        .join(&f.id);
    let _ = fs::create_dir_all(&dir);
    for name in ["bench.v", "icarus-compile.log", "icarus-run.log"] {
        let _ = fs::copy(scratch.0.join(name), dir.join(name));
    }
    let _ = fs::copy(&f.path, dir.join(f.path.file_name().unwrap_or_default()));
    let root = ph::crate_root();
    let src = f
        .files
        .iter()
        .map(|x| {
            let p = root.join(x);
            format!("-I {} {x}", p.parent().unwrap_or(&root).display())
        })
        .collect::<Vec<_>>()
        .join(" ");
    let inc = f
        .include_dirs
        .iter()
        .map(|d| format!("-I {}", root.join(d).display()))
        .collect::<Vec<_>>()
        .join(" ");
    let oracle = f.oracle.clone().unwrap_or(Oracle {
        tool: "python3".into(),
        script: String::new(),
        image: String::new(),
    });
    let replay = format!(
        "# svboard capstone replay - fixture {}\n\
         # svboard source revision: {}\n\
         # tools: {} | {}\n\
         # 1) Icarus reference (generated bench + pinned RTL):\n\
         cd {root} && iverilog -g2005 -s cap_tb -o /tmp/cap-replay.vvp target/capstone-failures/{id}/bench.v {src} {inc}\n\
         cd {root} && vvp /tmp/cap-replay.vvp\n\
         # 2) svboard engine on the same manifest:\n\
         cd {root} && cargo run --release -- --capstone {fixture}\n\
         # 3) architectural oracle (independent of both simulators):\n\
         cd {root} && {tool} {script} {image}\n\
         # 4) supplementary image oracle:\n\
         cd {root} && python3 tests/capstone/harness/verify_image.py\n",
        f.id,
        about::BUILD.revision(),
        ph::tool_version("iverilog"),
        ph::tool_version("vvp"),
        root = root.display(),
        id = f.id,
        src = src,
        inc = inc,
        fixture = f.path.strip_prefix(&root).unwrap_or(&f.path).display(),
        tool = oracle.tool,
        script = oracle.script,
        image = oracle.image,
    );
    ph::write_best_effort(&dir.join("REPLAY.txt"), &replay);
    dir
}

// ---------------------------------------------------------------- cli

pub fn cap_cli(args: &[String]) -> i32 {
    let mut tier = "extended";
    let mut list = false;
    let mut image_check = false;
    let mut explicit: Vec<PathBuf> = vec![];
    let mut i = 2;
    let mut load_error = false;
    while i < args.len() {
        match args[i].as_str() {
            "--tier" => {
                tier = args.get(i + 1).map(String::as_str).unwrap_or("extended");
                i += 2;
            }
            "--list" => {
                list = true;
                i += 1;
            }
            "--image-oracle" => {
                image_check = true;
                i += 1;
            }
            other => {
                explicit.push(PathBuf::from(other));
                i += 1;
            }
        }
    }
    let root = ph::crate_root();
    let fixtures: Vec<CapFixture> = if explicit.is_empty() {
        discover_cap(&root, tier)
    } else {
        let mut out = Vec::new();
        for p in &explicit {
            match load_cap_fixture(p) {
                Ok(f) => out.push(f),
                Err(e) => {
                    eprintln!("ERROR {p:?}: {e}");
                    load_error = true;
                }
            }
        }
        out
    };
    println!(
        "capstone: {} fixture(s), tier filter {tier:?}",
        fixtures.len()
    );
    println!(
        "tools: {} | {} | svboard {}",
        ph::tool_version("iverilog"),
        ph::tool_version("vvp"),
        about::BUILD.revision()
    );
    println!("pinned RTL: tests/capstone/picorv32/ (ISC, unmodified; see PROVENANCE.md)");
    if list {
        let mut missing = 0usize;
        for f in &fixtures {
            println!(
                "{}  tier={}  top={}  observations={}  timeout_cycles={}  tags=[{}]",
                f.id,
                f.tier,
                f.top,
                f.observations.len(),
                f.timeout_cycles,
                f.tags.join(",")
            );
            println!("  manifest: {}", f.path.display());
            for file in &f.files {
                let p = root.join(file);
                let ok = p.is_file();
                if !ok {
                    missing += 1;
                }
                println!(
                    "  source: {} [{}]",
                    file,
                    if ok { "present" } else { "MISSING" }
                );
            }
            if !f.reset_pulses.is_empty() {
                println!(
                    "  reset pulses: {}",
                    f.reset_pulses
                        .iter()
                        .map(|(s, l)| format!("cycles {}..{} ({l} cycle(s))", s, s + l))
                        .collect::<Vec<_>>()
                        .join(", ")
                );
            }
            if let Some(r) = &f.oracle_skip {
                println!("  oracle: not applicable - {r}");
            }
            if !f.expect_commits.is_empty() || !f.forbid_commits.is_empty() {
                println!(
                    "  commit assertions: expect [{}] forbid [{}]",
                    f.expect_commits
                        .iter()
                        .map(|c| format!("{:08x}", c.data))
                        .collect::<Vec<_>>()
                        .join(" "),
                    f.forbid_commits
                        .iter()
                        .map(|c| format!("{:08x}", c.data))
                        .collect::<Vec<_>>()
                        .join(" ")
                );
            }
            if !f.params.is_empty() {
                println!(
                    "  params: {}",
                    f.params
                        .iter()
                        .map(|(n, v)| format!("{n}={v}"))
                        .collect::<Vec<_>>()
                        .join(", ")
                );
            }
            println!(
                "  clock: port={} period={} ns reset_cycles={} observe_from_cycle={}",
                f.clock_port,
                f.period_ns(),
                f.reset_cycles,
                f.observe_from_cycle
            );
            println!(
                "  halt: {}  memory window: {}  unknown exclusions: {}",
                if f.halt_signal.is_empty() {
                    "none".into()
                } else {
                    f.halt_signal.clone()
                },
                f.memsig
                    .as_ref()
                    .map(|m| format!("{}.{}[{}:{}]", m.scope, m.signal, m.first, m.last))
                    .unwrap_or_else(|| "none".into()),
                f.allow_unknown.len()
            );
            let bounded = f
                .allow_unknown
                .iter()
                .filter(|u| u.until_cycle.is_some())
                .count();
            println!(
                "    ({} bounded to a cycle window, {} for the whole run; the run fails on any other unknown)",
                bounded,
                f.allow_unknown.len() - bounded
            );
            for u in &f.allow_unknown {
                let note: String = u.note.chars().take(88).collect();
                println!(
                    "    {} until_cycle={} :: {}{}",
                    u.signal,
                    u.until_cycle
                        .map(|c| c.to_string())
                        .unwrap_or_else(|| "always".into()),
                    note,
                    if u.note.chars().count() > 88 {
                        "…"
                    } else {
                        ""
                    }
                );
            }
            match &f.oracle {
                Some(o) => println!(
                    "  oracle: {} (script={} image={})",
                    o.tool, o.script, o.image
                ),
                None => println!("  oracle: none (RTL parity only)"),
            }
            if let Some(why) = &f.expected_fail {
                println!("  expected-fail: {why}");
            }
        }
        // Provenance records for pinned third-party RTL: the capstone must say
        // where the source came from, and the manifest must point at real files.
        let pinned_dir = root.join("tests/capstone");
        if pinned_dir.is_dir() {
            let mut provs: Vec<PathBuf> = Vec::new();
            let mut walk = vec![pinned_dir];
            while let Some(dir) = walk.pop() {
                if let Ok(rd) = fs::read_dir(&dir) {
                    for ent in rd.flatten() {
                        let p = ent.path();
                        if p.is_dir() {
                            walk.push(p);
                        } else if p.file_name().map(|n| n == "PROVENANCE.md").unwrap_or(false) {
                            provs.push(p);
                        }
                    }
                }
            }
            provs.sort();
            for p in provs {
                println!("provenance: {}", p.display());
                if let Ok(text) = fs::read_to_string(&p) {
                    for line in text.lines().filter(|l| {
                        l.trim_start().starts_with("- ") && l.to_lowercase().contains("license")
                            || l.to_lowercase().contains("commit")
                            || l.to_lowercase().contains("upstream")
                    }) {
                        println!("  {}", line.trim());
                    }
                }
            }
        }
        if missing > 0 {
            eprintln!("{missing} referenced source file(s) are missing");
            return 1;
        }
        return if load_error { 1 } else { 0 };
    }
    let required = CapFixture::required();
    let mut bad = load_error;
    let jobs = ph::fixture_jobs();
    let reports: Vec<CapReport> = if jobs <= 1 {
        fixtures.iter().map(run_cap_fixture).collect()
    } else {
        ph::run_indexed_parallel(fixtures.len(), jobs, |i| run_cap_fixture(&fixtures[i]))
    };
    for r in reports {
        println!("{}", r.line());
        if !r.config.is_empty() {
            println!("  config | {r} (identical in both engines)", r = r.config);
        }
        if !r.unknown_notes.is_empty() {
            // The unknown-value audit trail: every sample that was excluded
            // because it had no logic value in one engine is counted here.
            println!(
                "  unknowns | {} signal(s) carried samples with no logic value, each covered by a declared window:",
                r.unknown_notes.len()
            );
            for n in &r.unknown_notes {
                println!("  unknowns | {n}");
            }
        }
        let mut layers = vec![
            ("rtl-parity", r.parity, &r.parity_detail),
            ("oracle", r.oracle, &r.oracle_detail),
        ];
        if let Some(st) = r.selfcheck {
            // Only a fixture that declared commit assertions gets this row: an
            // undeclared layer is not the same as a layer that does not apply.
            layers.push(("self-check", st, &r.selfcheck_detail));
        }
        for (label, st, d) in layers {
            if let Some(d) = d {
                for line in d.lines() {
                    println!("  {label} | {line}");
                }
            }
            if matches!(st, Status::Fail | Status::UnexpectedPass) {
                bad = true;
            }
            if st == Status::Skip {
                if required {
                    println!("  {label} | a skip in a required job is a hard failure");
                    bad = true;
                } else {
                    println!("  {label} | skipped: not counted as a pass");
                }
            }
        }
        if let Some(a) = &r.artifact {
            println!("  replay: {}", a.join("REPLAY.txt").display());
        }
        println!("  elapsed: {} ms", r.elapsed_ms);
    }
    if image_check {
        let (st, detail) = run_image_oracle(&root);
        println!("image-oracle {}", status_word(st));
        if let Some(d) = detail {
            for line in d.lines() {
                println!("  image | {line}");
            }
        }
        if st == Status::Fail {
            bad = true;
        } else if st == Status::Skip && required {
            println!("  image | a skip in a required job is a hard failure");
            bad = true;
        }
    }
    if bad { 1 } else { 0 }
}

/// Supplementary software check: program image and ISS decoder versus
/// external tools. Reported separately; never counted as parity.
pub fn run_image_oracle(root: &Path) -> (Status, Option<String>) {
    let script = root.join("tests/capstone/harness/verify_image.py");
    if ph::tool("python3").is_none() || !script.exists() {
        return (
            Status::Skip,
            Some("python3 or tests/capstone/harness/verify_image.py unavailable".into()),
        );
    }
    match Command::new("python3")
        .arg(&script)
        .current_dir(script.parent().unwrap())
        .output()
    {
        Ok(o) if o.status.code() == Some(0) => (
            Status::Pass,
            Some(String::from_utf8_lossy(&o.stdout).trim().to_string()),
        ),
        Ok(o) if o.status.code() == Some(3) => (Status::Skip, Some(harness_output(&o))),
        Ok(o) => (Status::Fail, Some(harness_output(&o))),
        Err(e) => (
            Status::Fail,
            Some(format!("cannot run verify_image.py: {e}")),
        ),
    }
}

/// Everything a harness run printed, both channels. The CI failure that
/// started this showed an exit code and nothing else: a Python traceback
/// goes to **stderr**, and the old detail kept only stdout — a red job
/// with no log is the one failure mode you cannot debug.
fn harness_output(o: &std::process::Output) -> String {
    let out = String::from_utf8_lossy(&o.stdout).trim().to_string();
    let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
    let exit = o.status;
    let mut s = format!("exit {exit}");
    if !out.is_empty() {
        s.push_str("\nstdout:\n");
        s.push_str(&out);
    }
    if !err.is_empty() {
        s.push_str("\nstderr:\n");
        s.push_str(&err);
    }
    if out.is_empty() && err.is_empty() {
        s.push_str(" — the harness printed nothing on either channel");
    }
    s
}

// ---------------------------------------------------------------- tests

#[cfg(test)]
mod tests {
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

    fn hex32(v: u32) -> String {
        (0..32)
            .map(|i| if (v >> (31 - i)) & 1 == 1 { '1' } else { '0' })
            .collect()
    }

    fn fixture() -> CapFixture {
        let mut f = blank_fixture();
        f.id = "t".into();
        f.top = "t_top".into();
        f.reset_cycles = 2;
        f.timeout_cycles = 500;
        f.inputs = vec![("rst".into(), 1)];
        f.observations = [
            ("o_store", 1, true),
            ("o_waddr", 32, true),
            ("o_wdata", 32, true),
            ("o_wstrb", 4, true),
            ("o_done", 1, true),
            ("mem_valid", 1, false),
        ]
        .iter()
        .map(|(n, w, p)| Observation {
            name: (*n).into(),
            width: *w,
            path: (*n).into(),
            port: *p,
        })
        .collect();
        f.memsig = Some(MemSig {
            scope: "".into(),
            signal: "mem".into(),
            first: 0,
            last: 1,
            width: 32,
        });
        f
    }

    #[test]
    fn commit_stream_extraction_is_exact_in_order_data_and_strobes() {
        let f = fixture();
        let trace = vec![
            obs(0, "post", "o_store", 1, "0"),
            obs(0, "post", "o_waddr", 32, &hex32(0x4000_0000)),
            obs(0, "post", "o_wdata", 32, &hex32(1)),
            obs(0, "post", "o_wstrb", 4, "1111"),
            obs(1, "post", "o_store", 1, "1"),
            obs(1, "post", "o_waddr", 32, &hex32(0x0802)),
            obs(1, "post", "o_wdata", 32, &hex32(0xFFFF_FFFF)),
            obs(1, "post", "o_wstrb", 4, "0100"),
        ];
        let c = commits_from_trace(&f, &trace).unwrap();
        assert_eq!(
            c.len(),
            1,
            "exactly one commit: only one cycle pulsed o_store"
        );
        assert_eq!(
            c[0],
            Commit {
                addr: 0x802,
                data: 0xFFFF_FFFF,
                strb: 0b0100
            }
        );
        // and a second pulse in a later cycle is appended in trace order
        let mut twice = trace.clone();
        twice.extend_from_slice(&[
            obs(2, "post", "o_store", 1, "1"),
            obs(2, "post", "o_waddr", 32, &hex32(0x0802)),
            obs(2, "post", "o_wdata", 32, &hex32(0xFFFF_FFFF)),
            obs(2, "post", "o_wstrb", 4, "0100"),
        ]);
        let c2 = commits_from_trace(&f, &twice).unwrap();
        assert_eq!(c2.len(), 2, "one entry per store pulse, in cycle order");
        assert_eq!(c2[0], c[0]);
        assert_eq!(c2[1], c[0]);
    }

    #[test]
    fn commit_extraction_refuses_unknowns_and_incomplete_observation_sets() {
        let f = fixture();
        let base = vec![
            obs(1, "post", "o_store", 1, "1"),
            obs(1, "post", "o_waddr", 32, &hex32(0)),
            obs(1, "post", "o_wdata", 32, &hex32(0x0F0F_0F0F)),
            obs(1, "post", "o_wstrb", 4, "1111"),
        ];
        assert_eq!(commits_from_trace(&f, &base).unwrap().len(), 1);
        let mut unknown_data = base.clone();
        unknown_data[2].bits = "00000000xxxx00000000000000000000".into();
        assert!(
            commits_from_trace(&f, &unknown_data)
                .unwrap_err()
                .contains("o_wdata at cycle 1 is unknown")
        );
        let mut unknown_store = base.clone();
        unknown_store[0].bits = "x".into();
        assert!(
            commits_from_trace(&f, &unknown_store)
                .unwrap_err()
                .contains("o_store at cycle 1 is unknown")
        );
        let mut missing = base.clone();
        missing.remove(3);
        assert!(
            commits_from_trace(&f, &missing)
                .unwrap_err()
                .contains("missing the o_wstrb record")
        );
        let mut g = fixture();
        g.observations.retain(|o| o.name != "o_wstrb");
        assert!(
            commits_from_trace(&g, &base)
                .unwrap_err()
                .contains("needs observation \"o_wstrb\"")
        );
    }

    #[test]
    fn oracle_comparison_catches_values_order_and_counts() {
        // Bus-convention commits: word-aligned address, byte lanes expressed
        // by the strobe, each written byte sitting in its own lane.
        let c1 = vec![
            Commit {
                addr: 0x4000_0000,
                data: 0x1234_5678,
                strb: 0xF,
            },
            Commit {
                addr: 0x0800,
                data: 0x0002_0000,
                strb: 4,
            },
        ];
        assert_eq!(compare_commits("engine", &c1, &c1.clone()).unwrap(), 2);
        let mut swapped = c1.clone();
        swapped.reverse();
        assert!(
            compare_commits("engine", &c1, &swapped)
                .unwrap_err()
                .contains("commit 0")
        );
        let mut wrong_strobe = c1.clone();
        wrong_strobe[1].strb = 8;
        assert!(
            compare_commits("engine", &c1, &wrong_strobe)
                .unwrap_err()
                .contains("strobe")
        );
        let mut wrong_addr = c1.clone();
        wrong_addr[1].addr = 0x0802;
        assert!(
            compare_commits("engine", &c1, &wrong_addr)
                .unwrap_err()
                .contains("commit 1")
        );
        // Data is compared on the enabled byte lanes only: the pinned core
        // replicates a sub-word value across the word, so the masked-off lanes
        // carry no information and must not create a false mismatch.
        let replicated = vec![
            Commit {
                addr: 0x4000_0000,
                data: 0x1234_5678,
                strb: 0xF,
            },
            Commit {
                addr: 0x0800,
                data: 0x0202_0202,
                strb: 4,
            },
        ];
        assert_eq!(compare_commits("engine", &c1, &replicated).unwrap(), 2);
        let mut wrong_data = c1.clone();
        wrong_data[1].data = 0x0003_0000; // lane 2 is enabled: a real difference
        assert!(
            compare_commits("engine", &c1, &wrong_data)
                .unwrap_err()
                .contains("<=")
        );
        let short = vec![c1[0].clone()];
        assert!(
            compare_commits("engine", &c1, &short)
                .unwrap_err()
                .contains("commit count differs")
        );
    }

    #[test]
    fn ram_window_comparison_reports_mismatches_and_gaps() {
        let observed = vec![(512usize, 0x1234u64), (513, 7)];
        let (e, miss) = compare_ram(&observed, &[(512, 0x1234), (513, 7)]);
        assert!(e.is_none() && miss.is_empty());
        let (e, _) = compare_ram(&observed, &[(512, 0x1235)]);
        assert!(e.unwrap().contains("RAM[512]"));
        let (e, miss) = compare_ram(&observed, &[(600, 1)]);
        assert!(e.is_none() && miss == vec![600]);
        let m = MemSig {
            scope: "".into(),
            signal: "mem".into(),
            first: 0,
            last: 9,
            width: 32,
        };
        let trace = vec![obs(3, "post", "mem[4]", 32, &hex32(0xABCD_1234))];
        assert_eq!(ram_window_from_trace(&m, &trace), vec![(4, 0xABCD_1234)]);
    }

    #[test]
    fn manifest_validation_rejects_ambiguous_or_broken_fixtures() {
        let dir = std::env::temp_dir().join(format!("svboard-cap-loader-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let base = r#"{"schema":"svboard-capstone/1","id":"m","top":"t","files":["a.v"],
            "inputs":[{"name":"rst","width":1}],
            "observations":[{"name":"o_done","width":1}],
            "halt_signal":"o_done","reset_cycles":2,"timeout_cycles":50}"#;
        let load = |text: &str| -> Result<CapFixture, String> {
            let p = dir.join("m.json");
            fs::write(&p, text).unwrap();
            load_cap_fixture(&p)
        };
        assert!(load(base).is_ok());
        for bad in [
            base.replace(CAP_SCHEMA, "bogus/1"),
            base.replace("\"id\":\"m\"", "\"id\":\"other\""),
            base.replace("\"halt_signal\":\"o_done\"", "\"halt_signal\":\"o_missing\""),
            base.replace("\"inputs\":[{\"name\":\"rst\",\"width\":1}]", "\"inputs\":[{\"name\":\"o_done\",\"width\":1}]"),
            base.replace("\"timeout_cycles\":50", "\"timeout_cycles\":2"),
            base.replace("\"reset_cycles\":2", "\"reset_cycles\":0"),
            base.replace("\"observations\":[{\"name\":\"o_done\",\"width\":1}]", "\"observations\":[]"),
            base.replace(",\"timeout_cycles\":50", ",\"memory_signature\":{\"signal\":\"mem\",\"first_word\":9,\"last_word\":3,\"width\":32}"),
            base.replace("\"top\":\"t\"", "\"topx\":\"t\""),
            base.replace(",\"timeout_cycles\":50", ",\"tier\":\"whenever\""),
            base.replace("{\"name\":\"o_done\",\"width\":1}", "{\"name\":\"o_done\",\"width\":4096}"),
        ] {
            assert!(load(&bad).is_err(), "should reject: {bad}");
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn reset_pulses_are_validated_and_drive_both_engines_from_one_definition() {
        let dir = std::env::temp_dir().join(format!("svboard-cap-pulses-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let base = r#"{"schema":"svboard-capstone/1","id":"m","top":"t","files":["a.v"],
            "inputs":[{"name":"rst","width":1}],
            "observations":[{"name":"o_done","width":1}],
            "halt_signal":"o_done","reset_cycles":2,"timeout_cycles":50}"#;
        let load = |text: &str| -> Result<CapFixture, String> {
            let p = dir.join("m.json");
            fs::write(&p, text).unwrap();
            load_cap_fixture(&p)
        };

        let with = |tail: &str| {
            base.replace(
                "\"timeout_cycles\":50",
                &format!("\"timeout_cycles\":50,{tail}"),
            )
        };
        let ok = load(&with(
            r#""reset_pulses":[{"start_cycle":10,"cycles":2},{"start_cycle":30,"cycles":4}]"#,
        ))
        .expect("ordered, disjoint pulses should load");
        assert_eq!(ok.reset_pulses, vec![(10, 2), (30, 4)]);
        // One definition answers for both engines: the Rust stepper and the
        // generated bench ask the same question, in the same cycle numbering
        // that indexes the observations.
        assert!(ok.reset_active(0) && ok.reset_active(1), "initial reset");
        assert!(!ok.reset_active(2) && !ok.reset_active(9));
        assert!(ok.reset_active(10) && ok.reset_active(11));
        assert!(
            !ok.reset_active(12),
            "a pulse must end when its length says so"
        );
        assert!(ok.reset_active(30) && ok.reset_active(33));
        assert!(!ok.reset_active(34));
        assert_eq!(
            ok.reset_condition_verilog("c"),
            "(c < 2) || ((c >= 10) && (c < 12)) || ((c >= 30) && (c < 34))"
        );
        let tb = gen_cap_bench(&ok);
        assert!(
            tb.contains(
                "rst = (c < 2) || ((c >= 10) && (c < 12)) || ((c >= 30) && (c < 34)) ? 1'd1 : 1'd0;"
            ),
            "the bench must drive reset from the same definition:\n{tb}"
        );

        for bad in [
            with(r#""reset_pulses":[{"start_cycle":10,"cycles":0}]"#),
            with(r#""reset_pulses":[{"start_cycle":10,"cycles":5},{"start_cycle":12,"cycles":2}]"#),
            with(r#""reset_pulses":[{"start_cycle":1,"cycles":2}]"#),
            with(r#""reset_pulses":[{"start_cycle":48,"cycles":5}]"#),
            with(r#""reset_pulses":"10..12""#),
        ] {
            assert!(load(&bad).is_err(), "should reject: {bad}");
        }
        let _ = fs::remove_dir_all(&dir);
    }

    fn ca(data: u64, addr: Option<u64>) -> CommitAssert {
        CommitAssert {
            data,
            addr,
            note: None,
        }
    }

    #[test]
    fn commit_assertions_catch_value_order_address_and_forbidden_markers() {
        let c = |addr: u64, data: u64| Commit {
            addr,
            data,
            strb: 0xF,
        };
        // What the PCPI program commits: a before-wait marker, the program's own
        // verdict, the last device result, then the halt store.
        let stream = vec![
            c(0x4000_0000, 0x11),
            c(0x4000_0000, 0x5a),
            c(0x4000_0000, 0x3f),
            c(0x8000_0000, 0),
        ];
        let mut f = blank_fixture();
        // In order, not necessarily next to each other: other commits sit between.
        f.expect_commits = vec![ca(0x11, None), ca(0x5a, None), ca(0x3f, None)];
        f.forbid_commits = vec![ca(0xa5, None)];
        assert!(check_commit_asserts("engine", &f, &stream).is_ok());

        // The order is the assertion: the verdict marker only means "the checks
        // agreed" if it appears where the program says it should.
        f.expect_commits = vec![ca(0x3f, None), ca(0x11, None)];
        assert!(
            check_commit_asserts("engine", &f, &stream)
                .unwrap_err()
                .contains("never appeared")
        );

        // An address turns a value match into a specific-commit match: data 0 does
        // appear, but only at the halt port.
        f.expect_commits = vec![ca(0, Some(0x4000_0000))];
        assert!(check_commit_asserts("engine", &f, &stream).is_err());
        f.expect_commits = vec![ca(0, Some(0x8000_0000))];
        assert!(check_commit_asserts("engine", &f, &stream).is_ok());

        // The failure marker must never be seen at all.
        f.expect_commits = vec![];
        f.forbid_commits = vec![ca(0x11, None)];
        assert!(
            check_commit_asserts("engine", &f, &stream)
                .unwrap_err()
                .contains("forbidden commit")
        );
    }

    #[test]
    fn commit_assertions_are_parsed_as_hex_and_an_empty_declaration_is_refused() {
        let dir = std::env::temp_dir().join(format!("svboard-cap-assert-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let load = |tail: &str| -> Result<CapFixture, String> {
            let text = format!(
                r#"{{"schema":"svboard-capstone/1","id":"m","top":"t","files":["a.v"],
                   "inputs":[{{"name":"rst","width":1}}],
                   "observations":[{{"name":"o_done","width":1}}],
                   "halt_signal":"o_done","reset_cycles":1,"timeout_cycles":50{}}}"#,
                tail
            );
            let p = dir.join("m.json");
            fs::write(&p, &text).unwrap();
            load_cap_fixture(&p)
        };
        let f = load(r#","expect_commits":[{"data":"0x5a","addr":"0x4000_0000","note":"verdict"},{"data":"0x3f"}],"forbid_commits":[{"data":"0xa5"}]"#)
            .expect("hex-string assertions should load");
        assert_eq!(f.expect_commits.len(), 2);
        assert_eq!(f.expect_commits[0].data, 0x5a);
        assert_eq!(f.expect_commits[0].addr, Some(0x4000_0000));
        assert_eq!(
            f.expect_commits[1].addr, None,
            "unqualified means any address"
        );
        assert_eq!(f.forbid_commits[0].data, 0xa5);
        // Declaring the layer with nothing in it is a manifest mistake: it would
        // otherwise read as if the fixture asserted something.
        assert!(load(r#","expect_commits":[],"forbid_commits":[]"#).is_err());
        assert!(load(r#","expect_commits":"0x5a""#).is_err());
        assert!(load(r#","expect_commits":[{"addr":"0x1"}]"#).is_err());
        assert!(load(r#","expect_commits":[{"data":"not hex"}]"#).is_err());
        assert!(load(r#","forbid_commits":[{"data":"0xa5","addr":"nope"}]"#).is_err());
        // And a fixture that declares neither keeps the old two-layer behaviour.
        let plain = load("").expect("no assertions should load");
        assert!(plain.expect_commits.is_empty() && plain.forbid_commits.is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_probe_or_input_whose_declared_width_lies_about_elaboration_is_refused() {
        // The queue-register fixture hit this for real: ENABLE_IRQ_QREGS makes
        // regindex_bits 6, so core.latched_rd really is six bits wide, and a fixture
        // that still declares five is describing a different design from the one both
        // engines built.  Metadata is checked before values on purpose - otherwise a
        // wrong width arrives as a wall of unrelated bit-width mismatches in a trace
        // diff, which reads like a simulation bug instead of a manifest bug.
        let dir = std::env::temp_dir().join(format!("svboard-cap-width-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let dut = dir.join("dut.v");
        fs::write(
            &dut,
            "module t(input clk, input rst, output reg [7:0] q);\n  \
             reg [3:0] nib;\n  \
             always @(posedge clk) q <= rst ? 8'd0 : q + 8'd1;\nendmodule\n",
        )
        .unwrap();
        let load = |obs: &str, ins: &str| -> CapFixture {
            let text = format!(
                r#"{{"schema":"svboard-capstone/1","id":"w","top":"t","files":["{}"],
                   "inputs":[{}],"observations":[{}],"halt_signal":"q",
                   "reset_cycles":1,"timeout_cycles":20}}"#,
                dut.display(),
                ins,
                obs
            );
            let p = dir.join("w.json");
            fs::write(&p, &text).unwrap();
            load_cap_fixture(&p).expect("fixture should parse")
        };
        let good = load(
            r#"{"name":"q","width":8},{"name":"nib_p","path":"nib","width":4,"port":false}"#,
            r#"{"name":"clk","width":1},{"name":"rst","width":1}"#,
        );
        assert!(run_cap_svboard(&good).is_ok(), "honest widths should run");

        let wrong_probe = load(
            r#"{"name":"q","width":8},{"name":"nib_p","path":"nib","width":3,"port":false}"#,
            r#"{"name":"clk","width":1},{"name":"rst","width":1}"#,
        );
        let e = run_cap_svboard(&wrong_probe)
            .expect_err("a six-bit signal declared as five must not pass");
        assert!(
            e.contains("metadata mismatch") && e.contains("elaborated width 4, fixture declares 3"),
            "{e}"
        );

        let wrong_input = load(
            r#"{"name":"q","width":8}"#,
            r#"{"name":"clk","width":1},{"name":"rst","width":2}"#,
        );
        let e =
            run_cap_svboard(&wrong_input).expect_err("an input wider than the port must not pass");
        assert!(e.contains("elaborated width 1, fixture declares 2"), "{e}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_observation_with_a_path_must_say_whether_it_is_a_port() {
        // Writing `"path": "core.pcpi_timeout"` and leaving out `port` used to default
        // to port-true, and the only symptom was an Icarus elaboration error about a
        // port that does not exist.  The fixture author meant an internal signal; the
        // manifest should say so instead of the simulator noticing first.
        let dir = std::env::temp_dir().join(format!("svboard-cap-portflag-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let dut = dir.join("dut.v");
        fs::write(
            &dut,
            "module t(input clk, input rst, output reg [7:0] q);\n  \
             reg [3:0] nib;\n  \
             always @(posedge clk) q <= rst ? 8'd0 : q + 8'd1;\nendmodule\n",
        )
        .unwrap();
        let load = |obs: &str| -> Result<CapFixture, String> {
            let text = format!(
                r#"{{"schema":"svboard-capstone/1","id":"p","top":"t","files":["{}"],
                   "inputs":[{{"name":"clk","width":1}},{{"name":"rst","width":1}}],
                   "observations":[{}],"halt_signal":"q",
                   "reset_cycles":1,"timeout_cycles":20}}"#,
                dut.display(),
                obs
            );
            let p = dir.join("p.json");
            fs::write(&p, &text).unwrap();
            load_cap_fixture(&p)
        };
        load(r#"{"name":"q","width":8}"#).expect("a bare top-level port observation is fine");
        load(r#"{"name":"q","width":8},{"name":"nib_p","path":"nib","width":4,"port":false}"#)
            .expect("an explicit internal probe is fine");
        let e = load(r#"{"name":"q","width":8},{"name":"nib_p","path":"nib","width":4}"#)
            .expect_err("a path with no port flag must be refused, not defaulted");
        assert!(
            e.contains("nib_p") && e.contains("does not say whether it is a port"),
            "{e}"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn input_pulses_drive_both_engines_from_one_definition() {
        let dir = std::env::temp_dir().join(format!("svboard-cap-inpulses-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let base = r#"{"schema":"svboard-capstone/1","id":"m","top":"t","files":["a.v"],
            "inputs":[{"name":"rst","width":1},{"name":"irq_i","width":32}],
            "observations":[{"name":"o_done","width":1}],
            "halt_signal":"o_done","reset_cycles":2,"timeout_cycles":50}"#;
        let load = |text: &str| -> Result<CapFixture, String> {
            let p = dir.join("m.json");
            fs::write(&p, text).unwrap();
            load_cap_fixture(&p)
        };
        let with = |tail: &str| {
            base.replace(
                "\"timeout_cycles\":50",
                &format!("\"timeout_cycles\":50,{tail}"),
            )
        };

        let f = load(&with(
            r#""input_pulses":[{"signal":"irq_i","start_cycle":10,"cycles":4,"value":1},
                              {"signal":"irq_i","start_cycle":30,"cycles":2,"value":5}]"#,
        ))
        .expect("two disjoint pulses on one declared input should load");
        // Windows are half-open, in the same cycle numbering that indexes the
        // observations, so "asserted for 4 cycles" means exactly four run cycles.
        assert_eq!(f.input_level("irq_i", 9), 0);
        assert_eq!(
            (10..14)
                .map(|c| f.input_level("irq_i", c))
                .collect::<Vec<_>>(),
            vec![1; 4]
        );
        assert_eq!(
            f.input_level("irq_i", 14),
            0,
            "a pulse ends when its length says so"
        );
        assert_eq!(f.input_level("irq_i", 30), 5);
        assert_eq!(f.input_level("irq_i", 31), 5);
        assert_eq!(f.input_level("irq_i", 32), 0);
        assert_eq!(f.input_level("irq_i", 49), 0);
        // An input the fixture declares but never pulses stays at 0, and the reset
        // port is still reset's own business.
        assert_eq!(f.input_level("rst", 0), 1);
        assert_eq!(f.input_level("rst", 2), 0);
        let tb = gen_cap_bench(&f);
        assert!(
            tb.contains("irq_i = ((c >= 10) && (c < 14)) ? 32'd1 : (((c >= 30) && (c < 32)) ? 32'd5 : 32'd0);"),
            "the bench must drive the pulse schedule from the same definition:\n{tb}"
        );
        assert!(
            tb.contains("rst = (c < 2) ? 1'd1 : 1'd0;"),
            "reset keeps its own shared definition:\n{tb}"
        );

        // Two different signals may overlap; the same signal may not.
        assert!(
            load(&with(
                r#""input_pulses":[{"signal":"irq_i","start_cycle":10,"cycles":4},
                              {"signal":"irq_i","start_cycle":12,"cycles":2}]"#
            ))
            .is_err()
        );

        for bad in [
            // not a declared input
            with(r#""input_pulses":[{"signal":"irq","start_cycle":10,"cycles":4}]"#),
            // the reset port has its own mechanism
            with(r#""input_pulses":[{"signal":"rst","start_cycle":10,"cycles":4}]"#),
            // zero length
            with(r#""input_pulses":[{"signal":"irq_i","start_cycle":10,"cycles":0}]"#),
            // value wider than the declared input (32 bits here: 1<<32 does not fit)
            with(
                r#""input_pulses":[{"signal":"irq_i","start_cycle":10,"cycles":2,"value":4294967296}]"#,
            ),
            // inside the initial reset window
            with(r#""input_pulses":[{"signal":"irq_i","start_cycle":1,"cycles":4}]"#),
            // past the run window
            with(r#""input_pulses":[{"signal":"irq_i","start_cycle":48,"cycles":4}]"#),
            // malformed
            with(r#""input_pulses":"10..12""#),
            with(r#""input_pulses":[{"start_cycle":10,"cycles":4}]"#),
        ] {
            assert!(load(&bad).is_err(), "should reject: {bad}");
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_fixture_with_no_applicable_oracle_says_so_with_a_reason() {
        let dir =
            std::env::temp_dir().join(format!("svboard-cap-oracleskip-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let base = r#"{"schema":"svboard-capstone/1","id":"m","top":"t","files":["a.v"],
            "inputs":[{"name":"rst","width":1}],
            "observations":[{"name":"o_done","width":1}],
            "halt_signal":"o_done","reset_cycles":2,"timeout_cycles":50}"#;
        let load = |text: &str| -> Result<CapFixture, String> {
            let p = dir.join("m.json");
            fs::write(&p, text).unwrap();
            load_cap_fixture(&p)
        };
        let with = |tail: &str| {
            base.replace(
                "\"timeout_cycles\":50",
                &format!("\"timeout_cycles\":50,{tail}"),
            )
        };

        let f = load(&with(
            r#""oracle_skip":"the ISS models one uninterrupted run""#,
        ))
        .expect("a declared non-applicable oracle should load");
        assert_eq!(
            f.oracle_skip.as_deref(),
            Some("the ISS models one uninterrupted run")
        );
        // The marker keeps run_cap_fixture from treating it as a missing oracle.
        assert_eq!(
            run_oracle(&f).unwrap_err(),
            "oracle not applicable: the ISS models one uninterrupted run"
        );

        for bad in [
            with(r#""oracle":{"script":"x.py","image":"y.hex"},"oracle_skip":"both at once""#),
            with(r#""oracle_skip":""#),
            with(r#""oracle_skip":42"#),
        ] {
            assert!(load(&bad).is_err(), "should reject: {bad}");
        }
        // A fixture that declares neither still says why the oracle is missing.
        let plain = load(base).unwrap();
        assert!(
            run_oracle(&plain)
                .unwrap_err()
                .contains("no architectural oracle declared")
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn unknown_windows_excuse_only_their_own_cycles_and_never_a_resolved_sample() {
        let mut f = fixture();
        f.allow_unknown = vec![
            UnknownExclusion {
                signal: "o_wdata".into(),
                from_cycle: Some(10),
                until_cycle: Some(20),
                note: "before the core drives the bus".into(),
            },
            UnknownExclusion {
                signal: "o_wdata".into(),
                from_cycle: Some(40),
                until_cycle: Some(45),
                note: "again after the mid-run reset pulse".into(),
            },
        ];
        let resolved = hex32(7);
        let unknown = "x".repeat(32);
        let sample = |cycle: u64, bits: &str| obs(cycle, "post", "o_wdata", 32, bits);

        let (notes, errs) = audit_unknowns(
            &f,
            "Icarus",
            &[
                sample(12, &unknown),
                sample(30, &unknown),
                sample(42, &resolved),
            ],
        );
        assert_eq!(
            errs.len(),
            1,
            "only the sample between the windows is unexcused: {errs:?}"
        );
        assert!(
            errs[0].contains("cycle 30") && errs[0].contains("10..=20, 40..=45"),
            "the error must name the offending cycle and the windows that missed it: {}",
            &errs[0]
        );
        assert_eq!(
            notes.len(),
            1,
            "one aggregate line for the covered window: {notes:?}"
        );

        let (ka, kb) = blank_unknowns(
            &f,
            &[
                sample(12, &unknown),
                sample(15, &resolved),
                sample(42, &resolved),
            ],
            &[
                sample(12, &resolved),
                sample(15, &resolved),
                sample(42, &resolved),
            ],
        );
        assert_eq!(
            ka.len(),
            2,
            "the unknown sample inside a window is dropped: {ka:?}"
        );
        // The paired sample at the same cycle is dropped from the other engine
        // too - a comparison would otherwise be comparing a resolved value
        // against nothing - but a sample both engines resolve is never dropped,
        // even when its cycle sits inside a window.
        assert_eq!(
            kb.len(),
            2,
            "the paired unknown is dropped from the other side too: {kb:?}"
        );
        for t in [&ka, &kb] {
            assert!(
                t.iter().any(|o| o.cycle == 15) && t.iter().any(|o| o.cycle == 42),
                "resolved samples inside a window survive: {t:?}"
            );
        }
    }

    #[test]
    fn generated_bench_keeps_the_phase_and_observation_contract() {
        let f = fixture();
        let tb = gen_cap_bench(&f);
        assert!(tb.contains("t_top u_dut("), "{tb}");
        assert!(tb.contains("assign mem_valid = u_dut.mem_valid;"), "{tb}");
        assert!(
            !tb.contains(".mem_valid(mem_valid)"),
            "internal signals must be aliased, not connected as ports:\n{tb}"
        );
        assert!(tb.contains("TRACE %0d post o_store 1 %b"), "{tb}");
        assert!(
            tb.contains("$display(\"TRACE %0d post o_store 1 %b\", c, o_store);"),
            "every record must pass the cycle as an argument: {tb}"
        );
        assert!(tb.contains("#4.999"), "{tb}");
        assert!(tb.contains("clk = 1'b1;\n      #0.001;"), "{tb}");
        // the clock edge is never inside the observation window: skipping
        // observations must never skip an edge
        assert!(
            tb.contains("\n      clk = 1'b1;\n"),
            "clock edge must be unconditional:\n{tb}"
        );
        assert!(
            tb.contains("\n      clk = 1'b0;\n"),
            "falling edge must be unconditional:\n{tb}"
        );
        assert!(tb.contains("mem[%0d] 32 %032b"), "{tb}");
        assert!(tb.contains("c < 2) ? 1'd1 : 1'd0"), "{tb}");
        for name in [
            "o_store",
            "o_waddr",
            "o_wdata",
            "o_wstrb",
            "o_done",
            "mem_valid",
        ] {
            assert_eq!(
                tb.matches(&format!("TRACE %0d pre {name} ")).count(),
                1,
                "{name} pre once"
            );
            assert_eq!(
                tb.matches(&format!("TRACE %0d post {name} ")).count(),
                1,
                "{name} post once"
            );
        }
    }

    #[test]
    fn discovered_pinned_fixture_is_declared_and_parses() {
        let root = ph::crate_root();
        let all = discover_cap(&root, "all");
        assert!(
            all.iter().any(|f| f.id == "cpu_rv32i"),
            "the pinned CPU fixture must exist"
        );
        let f = all.iter().find(|f| f.id == "cpu_rv32i").unwrap();
        assert_eq!(f.top, "picorv32_ez_top");
        assert!(
            f.files.iter().any(|p| p.ends_with("picorv32/picorv32.v")),
            "the pinned RTL is used unmodified"
        );
        assert!(
            f.files.iter().all(|p| root.join(p).exists()),
            "every referenced source must exist"
        );
        assert!(
            f.observations
                .iter()
                .any(|o| o.name == "mem_valid" && !o.port)
        );
        assert!(!f.profile.is_empty() && !f.tags.is_empty());
    }
}
