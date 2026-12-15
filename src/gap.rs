//! The gap scoreboard: one small design per language construct, each judged against
//! Icarus, each with a *claimed* class that the suite ratchets.
//!
//! This is M0 of `SIMULATION_PARITY_PLAN.md`. It fixes nothing. It answers, every run, the
//! question the rest of that plan depends on: for a given construct, does svboard model it,
//! say it cannot, or say nothing and print a number anyway? Only the last of those is fatal,
//! and until now it was not knowable — the README's claim that svboard is narrower than
//! Icarus was true but unfalsifiable, and a construct could be quietly wrong for months.
//!
//! Each probe in `tests/gap/` is a self-contained design that prints the lines it wants
//! compared, each starting with `GAP`. Both engines are handed the same file. `gap.json`
//! records, per probe, the construct under test, the class svboard is *claimed* to be in,
//! how many parse errors that claim allows, and a note saying what is really going on.
//!
//! The claim is the ratchet. Measured better than claimed means the manifest is stale and
//! says so; measured worse is a regression and fails the required run. `--bless` rewrites
//! the claims from a measurement, so an improvement lands as a reviewable diff to the
//! manifest rather than as a silent change of behaviour.
//!
//! Probes are deliberately clock-free. Agreement on *timing* is what `tests/parity/`
//! measures, with both engines driven by the same generated testbench; a gap probe asks what
//! happens to one construct at time zero, which both engines can answer in sequence.

use crate::parity_harness::{self, run_indexed_parallel};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

/// The prefix every line a probe wants compared starts with.
pub const MARK: &str = "GAP";

/// How much of a construct svboard faces, ordered from most to least trustworthy.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Class {
    /// Same lines as Icarus, and nothing said.
    Modelled,
    /// Same lines as Icarus, with a note on the way — harmless, but worth knowing.
    Noted,
    /// Declined, with the construct named where it is written.
    Refused,
    /// Something was said, and the answer is still different from Icarus.
    Approximated,
    /// The engine crashed on the design. Loud, and a bug, but not an answer.
    Crashed,
    /// A different answer and nothing said: the board renders it as if it were understood.
    Quietly,
    /// Icarus could not compile or run the probe, so nothing is known either way.
    NoOracle,
}

impl Class {
    pub fn label(self) -> &'static str {
        match self {
            Class::Modelled => "modelled",
            Class::Noted => "modelled+note",
            Class::Refused => "refused",
            Class::Approximated => "approximated",
            Class::Crashed => "CRASHED",
            Class::Quietly => "ACCEPTED QUIETLY",
            Class::NoOracle => "no oracle",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Probe {
    /// File under `tests/gap/`, as written in the manifest.
    pub file: String,
    /// What is under test, in the words a person would search for.
    pub construct: String,
    /// The class svboard claims for this construct today.
    pub claim: Class,
    /// How many parse errors the claim allows: more than this means the refusal cascaded.
    pub max_errors: usize,
    /// What is actually going on, for whoever reads this in a year.
    pub note: String,
}

#[derive(Clone, Debug, Default)]
pub struct Manifest {
    pub probes: Vec<Probe>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Verdict {
    /// Measured exactly as claimed.
    AsClaimed,
    /// Measured better than claimed: the manifest is stale, in the good direction.
    Improved,
    /// Measured worse than claimed, or a refusal that turned into a cascade.
    Regressed,
}

/// What one probe says about one engine.
#[derive(Clone, Debug, Default)]
pub struct Side {
    pub lines: Vec<String>,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
    /// The engine crashed on this design rather than answering it.
    pub crashed: bool,
}

/// One probe's measurement, before it is compared with the claim.
#[derive(Clone, Debug)]
pub struct Measured {
    pub mine: Side,
    pub oracle: Option<Side>,
    /// Why there is no oracle, when there is not one.
    pub oracle_note: String,
    pub class: Class,
}

/// The whole measurement for one probe, with the claim alongside it.
#[derive(Clone, Debug)]
pub struct Report {
    pub probe: Probe,
    pub got: Measured,
    pub verdict: Verdict,
    /// Parse errors over what the claim allowed.
    pub too_many_errors: usize,
}

/// The class svboard is in, given what it printed, what it said, and what Icarus printed.
///
/// Pure, and the reason this suite can be tested without Icarus: the interesting failures
/// are disagreements about *classification*, not about Verilog.
pub fn classify(mine: &Side, oracle: Option<&Side>) -> Class {
    let oracle = match oracle {
        Some(o) => o,
        None => return Class::NoOracle,
    };
    if mine.crashed {
        return Class::Crashed;
    }
    if mine.lines == oracle.lines {
        if mine.errors.is_empty() && mine.warnings.is_empty() {
            Class::Modelled
        } else {
            Class::Noted
        }
    } else if !mine.errors.is_empty() {
        // It would be nicer to call this honest, and mostly it is: a hard error at the
        // construct is exactly what an unsupported construct should produce. But an error
        // can also be a parse failure that never got to the construct at all, which is why
        // the manifest caps the error count per probe.
        Class::Refused
    } else if !mine.warnings.is_empty() {
        Class::Approximated
    } else {
        Class::Quietly
    }
}

pub fn verdict(claim: Class, got: Class, errors: usize, max_errors: usize) -> (Verdict, usize) {
    let too_many = errors.saturating_sub(max_errors);
    let v = if got == Class::NoOracle || claim == Class::NoOracle {
        Verdict::AsClaimed
    } else if got > claim || too_many > 0 {
        Verdict::Regressed
    } else if got < claim {
        Verdict::Improved
    } else {
        Verdict::AsClaimed
    };
    (v, too_many)
}

/// Only the lines a probe asked to be compared, in the order they were printed. A print can
/// carry several lines, so this splits before filtering.
pub fn marked(text: &[String]) -> Vec<String> {
    text.iter()
        .flat_map(|t| t.lines())
        .filter(|l| l.starts_with(MARK))
        .map(|l| l.to_string())
        .collect()
}

fn manifest_path(dir: &Path) -> PathBuf {
    dir.join("gap.json")
}

impl Class {
    /// The word used for this class in `gap.json`.
    pub fn key(self) -> &'static str {
        match self {
            Class::Modelled => "modelled",
            Class::Noted => "modelled+note",
            Class::Refused => "refused",
            Class::Approximated => "approximated",
            Class::Crashed => "crashed",
            Class::Quietly => "quietly-accepted",
            Class::NoOracle => "no-oracle",
        }
    }
}

fn class_of(word: &str) -> Option<Class> {
    [
        Class::Modelled,
        Class::Noted,
        Class::Refused,
        Class::Approximated,
        Class::Crashed,
        Class::Quietly,
        Class::NoOracle,
    ]
    .into_iter()
    .find(|c| c.key() == word)
}

/// The manifest is JSON written by hand rather than derived: it is a document a person
/// reviews in a diff, and the order of its keys is part of that review.
pub fn manifest_text(m: &Manifest) -> String {
    let mut out = String::from("{\n  \"probes\": [\n");
    for (i, p) in m.probes.iter().enumerate() {
        out.push_str("    {\n");
        out.push_str(&format!("      \"file\": {},\n", json_str(&p.file)));
        out.push_str(&format!(
            "      \"construct\": {},\n",
            json_str(&p.construct)
        ));
        out.push_str(&format!("      \"claim\": \"{}\",\n", p.claim.key()));
        out.push_str(&format!("      \"max_errors\": {},\n", p.max_errors));
        out.push_str(&format!("      \"note\": {}\n", json_str(&p.note)));
        out.push_str(if i + 1 == m.probes.len() {
            "    }\n"
        } else {
            "    },\n"
        });
    }
    out.push_str("  ]\n}\n");
    out
}

fn json_str(s: &str) -> String {
    format!("{:?}", s)
}

pub fn parse_manifest(text: &str) -> Result<Manifest, String> {
    let v: serde_json::Value =
        serde_json::from_str(text).map_err(|e| format!("malformed manifest: {e}"))?;
    let list = v
        .get("probes")
        .and_then(|p| p.as_array())
        .ok_or("manifest has no \"probes\" array")?;
    let mut probes = Vec::new();
    for (i, e) in list.iter().enumerate() {
        let get = |k: &str| e.get(k).and_then(|x| x.as_str()).unwrap_or("");
        let claim = class_of(get("claim"))
            .ok_or_else(|| format!("probe {i}: unknown claim {:?}", get("claim")))?;
        probes.push(Probe {
            file: get("file").to_string(),
            construct: get("construct").to_string(),
            claim,
            max_errors: e.get("max_errors").and_then(|x| x.as_u64()).unwrap_or(0) as usize,
            note: get("note").to_string(),
        });
    }
    Ok(Manifest { probes })
}

pub fn read_manifest(dir: &Path) -> Result<Manifest, String> {
    let p = manifest_path(dir);
    let text = std::fs::read_to_string(&p)
        .map_err(|e| format!("{}: cannot read manifest: {e}", p.display()))?;
    let m = parse_manifest(&text).map_err(|e| format!("{}: {e}", p.display()))?;
    if m.probes.is_empty() {
        return Err(format!("{}: no probes listed", p.display()));
    }
    Ok(m)
}

pub fn write_manifest(dir: &Path, m: &Manifest) -> Result<(), String> {
    let mut out = m.clone();
    out.probes.sort_by(|a, b| a.file.cmp(&b.file));
    std::fs::write(manifest_path(dir), manifest_text(&out)).map_err(|e| e.to_string())?;
    Ok(())
}

/// Run one probe through svboard, in this process. The App path is the one a person takes:
/// the same load, the same diagnostics, the same prints, the same settle.
///
/// A panic in the engine is itself a finding — a design shape that crashes the board is a bug
/// worth reporting — so it is caught, recorded, and the sweep carries on to the next probe
/// instead of losing the rest of the matrix with it.
fn run_svboard(path: &Path) -> Side {
    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run_svboard_inner(path)));
    match caught {
        Ok(side) => side,
        Err(_) => Side {
            lines: Vec::new(),
            errors: vec!["svboard PANICKED while loading this design".to_string()],
            warnings: Vec::new(),
            crashed: true,
        },
    }
}

fn run_svboard_inner(path: &Path) -> Side {
    let mut app = crate::App::blank();
    let name = path.to_string_lossy().into_owned();
    app.files = vec![name.clone()];
    app.load_file(&name);
    // A probe with no clock is stepped by nobody: asking for a cycle would add a warning
    // that belongs to the harness, not to the design.
    if app.sim.clk_sig != usize::MAX {
        for _ in 0..2 {
            app.sim.full_cycle();
        }
    }
    let mut warnings = app.sim.warnings.clone();
    warnings.sort();
    warnings.dedup();
    Side {
        lines: marked(
            &app.sim
                .take_prints()
                .into_iter()
                .map(|p| p.text)
                .collect::<Vec<_>>(),
        ),
        errors: app
            .load_diags
            .iter()
            .map(|(_, d)| d.msg.clone())
            .collect::<Vec<_>>(),
        warnings,
        crashed: false,
    }
}

/// Whether a tool is present at all. Whether it accepts `--version` is a different question:
/// `vvp` answers with a non-zero status and still works, and a scoreboard that reports a
/// working oracle as missing is worse than one that says nothing.
fn which(tool: &str) -> bool {
    Command::new(tool).arg("--version").output().is_ok()
}

/// How long an oracle is allowed to run. A probe whose simulation never ends (a clock
/// generated with `forever`, and no `$finish`) is a legitimate thing to probe, so the
/// scoreboard cannot simply wait for it.
const ORACLE_SECONDS: u64 = 10;

/// Wait for a child, and end it if it outstays its welcome. The child's output goes to files
/// rather than pipes: a piped child can block on a full pipe while this loop is polling,
/// which is a hang wearing a timeout costume.
fn wait_capped(
    child: &mut std::process::Child,
    deadline: std::time::Instant,
) -> Result<std::process::ExitStatus, String> {
    loop {
        if let Some(st) = child.try_wait().map_err(|e| e.to_string())? {
            return Ok(st);
        }
        if std::time::Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err("timed out".to_string());
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// Run the same file through Icarus, from the probe's own folder so that a probe may carry a
/// data file next to it.
fn run_icarus(dir: &Path, file: &Path, image: &Path) -> Result<Side, String> {
    let log = image.with_extension("log");
    let build = Command::new("iverilog")
        .args(["-g2012", "-o"])
        .arg(image)
        .arg(file)
        .current_dir(dir)
        .output()
        .map_err(|e| format!("iverilog: {e}"))?;
    if !build.status.success() {
        let err = String::from_utf8_lossy(&build.stderr);
        let first = err
            .lines()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("")
            .to_string();
        return Err(format!("iverilog: {first}"));
    }
    let out = std::fs::File::create(&log).map_err(|e| e.to_string())?;
    let err = std::fs::File::create(image.with_extension("err")).map_err(|e| e.to_string())?;
    let mut child = Command::new("vvp")
        .arg(image)
        .current_dir(dir)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::from(out))
        .stderr(std::process::Stdio::from(err))
        .spawn()
        .map_err(|e| format!("vvp: {e}"))?;
    let status = wait_capped(
        &mut child,
        std::time::Instant::now() + std::time::Duration::from_secs(ORACLE_SECONDS),
    );
    let text = std::fs::read_to_string(&log).unwrap_or_default();
    let stderr_text = std::fs::read_to_string(image.with_extension("err")).unwrap_or_default();
    let _ = std::fs::remove_file(&log);
    let _ = std::fs::remove_file(image.with_extension("err"));
    match status {
        Err(e) => Err(format!(
            "vvp {e} (no probe may run the oracle for longer than {ORACLE_SECONDS}s)"
        )),
        Ok(st) if !st.success() => {
            let first = stderr_text
                .lines()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("vvp failed")
                .to_string();
            Err(format!("vvp: {first}"))
        }
        Ok(_) => Ok(Side {
            lines: marked(&text.lines().map(|l| l.to_string()).collect::<Vec<_>>()),
            errors: Vec::new(),
            warnings: Vec::new(),
            crashed: false,
        }),
    }
}

fn measure(probe: &Probe, dir: &Path, image: &Path) -> Measured {
    let file = dir.join(&probe.file);
    let mine = run_svboard(&file);
    let (oracle, oracle_note) = match run_icarus(dir, &file, image) {
        Ok(o) => (Some(o), String::new()),
        Err(e) => (None, e),
    };
    let class = classify(&mine, oracle.as_ref());
    Measured {
        mine,
        oracle,
        oracle_note,
        class,
    }
}

/// `svboard --gap`: print the matrix, and say which cells the plan still owes.
pub fn cli(args: &[String]) -> i32 {
    let mut dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/gap");
    let mut bless = false;
    let mut add_missing = false;
    let mut only: Option<String> = None;
    let mut i = 2;
    while i < args.len() {
        match args[i].as_str() {
            "--gap-dir" => {
                if let Some(v) = args.get(i + 1) {
                    dir = PathBuf::from(v);
                    i += 1;
                }
            }
            "--only" => {
                if let Some(v) = args.get(i + 1) {
                    only = Some(v.to_lowercase());
                    i += 1;
                }
            }
            "--bless" => bless = true,
            "--add-missing" => add_missing = true,
            other => {
                eprintln!("gap: unknown argument {other}");
                return 2;
            }
        }
        i += 1;
    }

    let mut manifest = match read_manifest(&dir) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("{e}");
            return 2;
        }
    };

    // A probe file that is not in the manifest is a construct nobody has judged.
    let mut unjudged: Vec<String> = Vec::new();
    if let Ok(rd) = std::fs::read_dir(&dir) {
        let listed: Vec<&str> = manifest.probes.iter().map(|p| p.file.as_str()).collect();
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if name.ends_with(".sv") && !listed.iter().any(|l| *l == name) {
                unjudged.push(name);
            }
        }
    }
    unjudged.sort();

    if add_missing {
        for f in unjudged.clone() {
            manifest.probes.push(Probe {
                file: f.clone(),
                // The file name is the starting point for a construct name, not the final
                // word: the manifest is where a person writes what the probe is really about.
                construct: f.trim_end_matches(".sv").replace('_', " "),
                claim: Class::Modelled,
                max_errors: 0,
                note: String::new(),
            });
        }
        manifest.probes.sort_by(|a, b| a.file.cmp(&b.file));
        unjudged.clear();
    }

    static GAP_SCRATCH_SEQ: AtomicUsize = AtomicUsize::new(0);
    let scratch = std::env::temp_dir().join(format!(
        "svboard-gap-{}-{}",
        std::process::id(),
        GAP_SCRATCH_SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::create_dir_all(&scratch);
    let missing_tools = !which("iverilog") || !which("vvp");

    struct GapJob {
        probe: Probe,
        image: PathBuf,
    }

    let mut jobs_list: Vec<GapJob> = Vec::new();
    let mut missing: Vec<String> = Vec::new();
    for probe in &manifest.probes {
        if let Some(o) = &only {
            if !probe.file.to_lowercase().contains(o) && !probe.construct.to_lowercase().contains(o)
            {
                continue;
            }
        }
        if !dir.join(&probe.file).is_file() {
            missing.push(probe.file.clone());
            continue;
        }
        let image = scratch.join(format!(
            "{}-{}.vvp",
            probe.file.trim_end_matches(".sv").replace('/', "_"),
            jobs_list.len()
        ));
        jobs_list.push(GapJob {
            probe: probe.clone(),
            image,
        });
    }

    let jobs = parity_harness::fixture_jobs();
    let measured: Vec<Measured> = if jobs <= 1 {
        jobs_list
            .iter()
            .map(|j| {
                eprintln!("gap: probing {}", j.probe.construct);
                measure(&j.probe, &dir, &j.image)
            })
            .collect()
    } else {
        let dir = &dir;
        run_indexed_parallel(jobs_list.len(), jobs, |i| {
            let j = &jobs_list[i];
            measure(&j.probe, dir, &j.image)
        })
    };

    let mut reports: Vec<Report> = Vec::with_capacity(jobs_list.len());
    for (j, got) in jobs_list.iter().zip(measured) {
        let (verdict, too_many) = verdict(
            j.probe.claim,
            got.class,
            got.mine.errors.len(),
            j.probe.max_errors,
        );
        reports.push(Report {
            probe: j.probe.clone(),
            got,
            verdict,
            too_many_errors: too_many,
        });
    }
    let _ = std::fs::remove_dir_all(&scratch);

    // The matrix.
    let width = reports
        .iter()
        .map(|r| r.probe.construct.chars().count())
        .max()
        .unwrap_or(20)
        .min(46);
    println!(
        "{:<width$}  {:17} {:17} {:>6}  verdict",
        "construct",
        "measured",
        "claimed",
        "errs",
        width = width
    );
    for r in &reports {
        println!(
            "{:<width$}  {:17} {:17} {:>6}  {}",
            r.probe.construct,
            r.got.class.label(),
            r.probe.claim.label(),
            r.got.mine.errors.len(),
            match r.verdict {
                Verdict::AsClaimed => if r.too_many_errors > 0 {
                    "cascaded"
                } else {
                    ""
                }
                .to_string(),
                Verdict::Improved => "improved: re-bless".to_string(),
                Verdict::Regressed => "REGRESSED".to_string(),
            },
            width = width
        );
    }

    let mut counts: std::collections::BTreeMap<Class, usize> = Default::default();
    for r in &reports {
        *counts.entry(r.got.class).or_default() += 1;
    }
    println!("\n{} probe(s):", reports.len());
    for class in [
        Class::Modelled,
        Class::Noted,
        Class::Refused,
        Class::Approximated,
        Class::Crashed,
        Class::Quietly,
        Class::NoOracle,
    ] {
        if let Some(n) = counts.get(&class) {
            println!("  {:17} {n}", class.label());
        }
    }

    let quiet: Vec<&Report> = reports
        .iter()
        .filter(|r| r.got.class == Class::Quietly)
        .collect();
    if !quiet.is_empty() {
        println!("\naccepted with nothing said, and answered differently from Icarus:");
        for r in &quiet {
            println!("  {}", r.probe.construct);
            let mine = r.got.mine.lines.join(" | ");
            let theirs = r
                .got
                .oracle
                .as_ref()
                .map(|o| o.lines.join(" | "))
                .unwrap_or_default();
            println!("    svboard: {mine}");
            println!("    Icarus:  {theirs}");
            if !r.probe.note.is_empty() {
                println!("    note:    {}", r.probe.note);
            }
        }
    }

    let orphan: Vec<&Report> = reports
        .iter()
        .filter(|r| r.got.class == Class::NoOracle)
        .collect();
    if !orphan.is_empty() {
        println!("\nnothing could be judged in these — the reference tool did not run the probe:");
        for r in &orphan {
            println!("  {}: {}", r.probe.construct, r.got.oracle_note);
            if !r.probe.note.is_empty() {
                println!("    note: {}", r.probe.note);
            }
        }
    }

    let cascaded: Vec<&Report> = reports.iter().filter(|r| r.too_many_errors > 0).collect();
    if !cascaded.is_empty() {
        println!(
            "\nrefusals that turned into more than one error (one note at the construct is the standard):"
        );
        for r in &cascaded {
            println!(
                "  {}: {} errors, allowed {}",
                r.probe.construct,
                r.got.mine.errors.len(),
                r.probe.max_errors
            );
            for e in r.got.mine.errors.iter().take(4) {
                println!("    {e}");
            }
        }
    }

    let regressed: Vec<&Report> = reports
        .iter()
        .filter(|r| r.verdict == Verdict::Regressed)
        .collect();
    if !regressed.is_empty() {
        println!("\nmeasured worse than claimed:");
        for r in &regressed {
            println!(
                "  {}: claimed {}, measured {}",
                r.probe.construct,
                r.probe.claim.label(),
                r.got.class.label()
            );
        }
    }

    let improved: Vec<&Report> = reports
        .iter()
        .filter(|r| r.verdict == Verdict::Improved)
        .collect();
    if !improved.is_empty() {
        println!("\nmeasured better than claimed — the manifest is understating what works:");
        for r in &improved {
            println!(
                "  {}: claimed {}, measured {}",
                r.probe.construct,
                r.probe.claim.label(),
                r.got.class.label()
            );
        }
    }

    if !unjudged.is_empty() {
        println!("\nprobe files with no manifest entry (a construct nobody has judged):");
        for f in &unjudged {
            println!("  {f}");
        }
    }
    if !missing.is_empty() {
        println!("\nmanifest entries with no probe file:");
        for f in &missing {
            println!("  {f}");
        }
    }
    if missing_tools {
        println!(
            "\niverilog/vvp not found: every probe is 'no oracle', which is not evidence of anything."
        );
    }

    if bless {
        for r in &reports {
            if let Some(p) = manifest.probes.iter_mut().find(|p| p.file == r.probe.file) {
                p.claim = r.got.class;
                p.max_errors = r.got.mine.errors.len();
            }
        }
        for p in manifest.probes.iter_mut() {
            if p.note.is_empty() {
                p.note = suggested_note(p);
            }
        }
        if let Err(e) = write_manifest(&dir, &manifest) {
            eprintln!("gap: cannot write manifest: {e}");
            return 2;
        }
        println!(
            "\nclaims rewritten from this measurement: {}",
            dir.join("gap.json").display()
        );
        return 0;
    }

    let required = std::env::var_os("SVBOARD_GAP_REQUIRED").is_some();
    if missing_tools && required {
        eprintln!("gap: SVBOARD_GAP_REQUIRED is set but iverilog/vvp are missing");
        return 1;
    }
    let crashed: Vec<&Report> = reports
        .iter()
        .filter(|r| r.got.class == Class::Crashed)
        .collect();
    if !crashed.is_empty() {
        println!("\nthe engine crashed on these designs (a crash is a bug, not a gap):");
        for r in &crashed {
            println!("  {}", r.probe.construct);
        }
    }
    if !missing_tools
        && (!regressed.is_empty()
            || !quiet.is_empty()
            || !crashed.is_empty()
            || !cascaded.is_empty()
            || !missing.is_empty()
            || !unjudged.is_empty()
            // A claim that understates the engine is drift in the other direction: the matrix
            // is only worth reading if it says what the engine does, and leaving `modelled`
            // written as `quietly-accepted` is how a fixed defect keeps being reported as one.
            || !improved.is_empty())
    {
        if required {
            // The gate M0 promised: once nothing is answered in silence, a run that lets a
            // cell go quiet again — or a claim that no longer matches the engine — is a
            // failure rather than a table a person is expected to read carefully.
            eprintln!(
                "gap: required, and the matrix is not clean: {} regressed, {} answered quietly, \
                 {} crashed, {} refused in cascades, {} manifest/probe mismatch(es), {} probe(s) \
                 with no claim, {} claim(s) understating what the engine now does \
                 (`make gap-bless` rewrites them from a measurement)",
                regressed.len(),
                quiet.len(),
                crashed.len(),
                cascaded.len(),
                missing.len(),
                unjudged.len(),
                improved.len()
            );
            return 1;
        }
        println!(
            "\nnot required by this run: `make gap-check` (SVBOARD_GAP_REQUIRED=1) turns the \
             regressions, quietly-accepted cells, crashes, cascading refusals and manifest drift \
             above into a failure."
        );
    }
    0
}

/// A note for a probe that has none. Not clever — a starting point a person is expected to
/// overwrite with the real explanation.
fn suggested_note(p: &Probe) -> String {
    format!(
        "measured against Icarus; {} as of this run",
        p.claim.label()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn side(lines: &[&str], errors: &[&str], warnings: &[&str]) -> Side {
        Side {
            lines: lines.iter().map(|s| s.to_string()).collect(),
            errors: errors.iter().map(|s| s.to_string()).collect(),
            warnings: warnings.iter().map(|s| s.to_string()).collect(),
            crashed: false,
        }
    }

    /// The cell that matters most: a different answer and nothing said about it.
    #[test]
    fn a_different_answer_with_nothing_said_is_the_worst_class() {
        let mine = side(&["GAP y=3"], &[], &[]);
        let oracle = side(&["GAP y=1"], &[], &[]);
        assert_eq!(classify(&mine, Some(&oracle)), Class::Quietly);
    }

    /// Agreement, but earned with a note, is still agreement — and it is a different cell so
    /// that the note cannot hide a wrong value behind it later.
    #[test]
    fn agreement_with_a_note_is_modelled_but_marked() {
        let mine = side(&["GAP y=1"], &[], &["procedural delays are ignored"]);
        let oracle = side(&["GAP y=1"], &[], &[]);
        assert_eq!(classify(&mine, Some(&oracle)), Class::Noted);
    }

    /// An error names a refusal even when the value is also wrong; that is the honest half.
    #[test]
    fn a_refusal_beats_an_approximation() {
        let mine = side(&["GAP y=x"], &["queues are not modelled"], &[]);
        let oracle = side(&["GAP y=7"], &[], &[]);
        assert_eq!(classify(&mine, Some(&oracle)), Class::Refused);
        assert!(
            Class::Refused < Class::Approximated,
            "the ordering is the ratchet"
        );
        assert!(Class::Approximated < Class::Quietly);
    }

    #[test]
    fn no_oracle_is_not_evidence() {
        let mine = side(&["GAP y=1"], &[], &[]);
        assert_eq!(classify(&mine, None), Class::NoOracle);
    }

    /// A refusal that shredded the rest of the file is not a clean refusal.
    #[test]
    fn a_refusal_that_cascades_counts_as_a_regression() {
        let (v, extra) = verdict(Class::Refused, Class::Refused, 4, 1);
        assert_eq!(v, Verdict::Regressed);
        assert_eq!(extra, 3, "three errors more than the claim allowed");
    }

    #[test]
    fn a_claim_that_understates_work_is_flagged_for_rewriting() {
        let (v, _) = verdict(Class::Refused, Class::Modelled, 0, 0);
        assert_eq!(v, Verdict::Improved);
        let (v, _) = verdict(Class::Modelled, Class::Refused, 1, 0);
        assert_eq!(v, Verdict::Regressed);
        let (v, _) = verdict(Class::Modelled, Class::Modelled, 0, 0);
        assert_eq!(v, Verdict::AsClaimed);
    }

    #[test]
    fn only_the_marked_lines_are_compared_in_order() {
        let got = marked(&[
            "warning noise".to_string(),
            format!("{MARK} one"),
            format!("{MARK} two\nunrelated"),
        ]);
        assert_eq!(got, vec![format!("{MARK} one"), format!("{MARK} two")]);
    }

    /// The manifest is the ratchet, so it has to survive a write and a read unchanged — a
    /// round trip that loses a note would quietly delete the explanation.
    #[test]
    fn a_manifest_round_trips_with_its_notes() {
        let dir = std::env::temp_dir().join(format!("svboard-gap-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let m = Manifest {
            probes: vec![
                Probe {
                    file: "z.sv".into(),
                    construct: "queues".into(),
                    claim: Class::Quietly,
                    max_errors: 0,
                    note: "dropped without a word".into(),
                },
                Probe {
                    file: "a.sv".into(),
                    construct: "casez".into(),
                    claim: Class::Refused,
                    max_errors: 1,
                    note: String::new(),
                },
            ],
        };
        write_manifest(&dir, &m).unwrap();
        let back = read_manifest(&dir).unwrap();
        assert_eq!(
            back.probes[0].file, "a.sv",
            "sorted so a diff reads as a change"
        );
        assert_eq!(back.probes[1].note, "dropped without a word");
        assert_eq!(back.probes[0].claim, Class::Refused);
        assert_eq!(back.probes[0].max_errors, 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_committed_manifest_names_every_probe_it_lists() {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/gap");
        let m = read_manifest(&dir).expect("the committed manifest reads");
        assert!(m.probes.len() >= 40, "the first sweep lists them all");
        for p in &m.probes {
            assert!(
                dir.join(&p.file).is_file(),
                "{} is listed but missing",
                p.file
            );
            assert!(!p.construct.is_empty(), "{} needs a construct name", p.file);
        }
        let mut names: Vec<&str> = m.probes.iter().map(|p| p.file.as_str()).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), m.probes.len(), "no probe listed twice");
    }
}
