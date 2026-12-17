//! Headless testbench runs: `svboard --sim design.f [--top T] [--cycles N] …`
//!
//! The cycle engine already runs a design's `always_ff` processes; what it lacked was a
//! way to run one *headlessly to a verdict* — elaborate, clock N cycles (or until the
//! testbench says `$finish`), stream the testbench's `$display` output as it happens,
//! and exit with the verdict the testbench printed. This is the entry point a batch
//! script or a coding agent calls: one command, one exit code, the design's own words
//! on stdout.
//!
//! Exit codes:
//!   0  the run finished and the output says PASS (or finished cleanly with no verdict)
//!   1  the output says FAIL, or the design raised `$error`/`$fatal`, or it would not elaborate
//!   2  usage error: bad arguments, no top module, no clock
//!   3  the cycle budget ran out before the testbench said `$finish`

use crate::sim::{Level, Sim};
use crate::{lexer, parser, stats};
use std::time::Instant;

pub fn cli(args: &[String]) -> i32 {
    let mut design_file: Option<String> = None;
    let mut top = String::new();
    let mut cycles: u64 = 1_000_000;
    let mut clock: Option<String> = None;
    let mut clock_mhz: Option<f64> = None;
    let mut params: Vec<(String, String)> = Vec::new();
    let mut plusargs: Vec<String> = Vec::new();
    let mut i = 2;
    while i < args.len() {
        match args[i].as_str() {
            "--top" => {
                i += 1;
                top = args.get(i).cloned().unwrap_or_default();
            }
            "--cycles" => {
                i += 1;
                cycles = args.get(i).and_then(|s| s.parse().ok()).unwrap_or(cycles);
            }
            "--clock" => {
                i += 1;
                clock = args.get(i).cloned();
            }
            "--clock-mhz" => {
                i += 1;
                clock_mhz = args.get(i).and_then(|s| s.parse().ok());
            }
            "--param" => {
                i += 1;
                if let Some(kv) = args.get(i) {
                    match kv.split_once('=') {
                        Some((k, v)) => params.push((k.to_string(), v.to_string())),
                        None => {
                            eprintln!("--param wants K=V, got {kv:?}");
                            return 2;
                        }
                    }
                }
            }
            "--plusarg" => {
                i += 1;
                if let Some(p) = args.get(i) {
                    plusargs.push(p.clone());
                }
            }
            // Consumed by parse_probe_args above; the main loop only steps over them.
            "--probe" | "--probe-every" | "--probe-window" => {
                i += 1;
            }
            other => {
                if design_file.is_none() {
                    design_file = Some(other.to_string());
                } else {
                    eprintln!("unexpected argument {other:?}");
                    return 2;
                }
            }
        }
        i += 1;
    }
    let Some(design_file) = design_file else {
        eprintln!(
            "usage: svboard --sim <design.f|.sv> [--top T] [--cycles N] [--clock NAME] \
             [--clock-mhz F] [--param K=V]... [--plusarg +k=v]... \
             [--probe NAME[:h|d|b]]... [--probe-every N] [--probe-window START:END]"
        );
        return 2;
    };
    // Live-state probes: named signals sampled as the run clocks (see
    // introspect.rs). Parsed with the design arguments so a bad probe spec
    // fails before a long elaboration.
    let (probe_specs, probe_every, probe_window) = match crate::introspect::parse_probe_args(args) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("✘ {e}");
            return 2;
        }
    };

    // The same loaders --vcd and --stats use: a .f list expands against its own
    // directory, `include resolves against each file, several sources become one model.
    let mut srcs: Vec<String> = Vec::new();
    for f in stats::expand(&design_file) {
        srcs.push(f);
    }
    let design = match stats::read_design(&srcs) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("✘ {e}");
            return 1;
        }
    };
    let top_name = if top.is_empty() {
        crate::pick_top(&design)
    } else {
        top.clone()
    };
    if !design.modules.iter().any(|m| m.name == top_name) {
        eprintln!("✘ no module named {top_name:?}");
        return 2;
    }
    let mut sim = Sim::new(design);
    // Names the design itself gives — a $readmemh file — resolve next to the design.
    sim.note_source_files(&srcs);
    sim.plusargs = plusargs;
    if params.is_empty() {
        sim.build(&top_name);
    } else {
        let mut ovr = Vec::new();
        let mut bad = None;
        for (name, text) in &params {
            let mut p = parser::Parser::new(lexer::tokenize(text), "param");
            let e = p.parse_expr();
            if !p.errors.is_empty() {
                bad = Some(format!("{name} = {text:?}: {:?}", p.errors));
                break;
            }
            ovr.push((name.clone(), e));
        }
        if let Some(b) = bad {
            eprintln!("✘ cannot parse parameter {b}");
            return 2;
        }
        sim.build_params(&top_name, &ovr);
    }
    if sim.top == usize::MAX || sim.top >= sim.scopes.len() {
        eprintln!("✘ cannot elaborate top module {top_name:?}");
        return 1;
    }
    // A `// svboard: clk <name>` comment in the design's own sources names
    // the clock for its module — a design whose clock is called `tick` says
    // so once in the file instead of on every command line. `--clock` below
    // still overrides it, because the shell outranks the comment.
    {
        let mut clk: std::collections::HashMap<String, String> = Default::default();
        for f in &srcs {
            if let Ok(t) = std::fs::read_to_string(f) {
                for (m, name) in crate::layout::clk_directives(&t) {
                    clk.entry(m).or_insert(name);
                }
            }
        }
        if let Some(name) = clk.get(&top_name)
            && !sim.set_clock(name)
        {
            sim.warnings.push(format!(
                "the `svboard: clk` comment names '{name}', which top module {top_name} has no signal for"
            ));
        }
    }
    for w in &sim.warnings {
        println!("warn: {w}");
    }
    if let Some(name) = &clock {
        if !sim.set_clock(name) {
            eprintln!(
                "✘ no signal named {name:?} in top scope {:?}",
                sim.scopes[sim.top].path
            );
            return 2;
        }
    }
    if let Some(mhz) = clock_mhz {
        if let Err(e) = sim.set_clock_rate_mhz(mhz) {
            eprintln!("✘ {e}");
            return 2;
        }
    }
    if sim.clk_sig == usize::MAX {
        eprintln!("✘ no clock signal found; name one with --clock NAME");
        return 2;
    }
    // Probes resolve against the elaborated design; a name that does not
    // resolve is a typo, and the error names the spellings that do work.
    let probes = match crate::introspect::resolve_probes(&sim, &probe_specs) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("✘ {e}");
            return 2;
        }
    };

    // reset runs the initial blocks — the testbench's $readmemh and its startup
    // messages included — and clears whatever elaboration left in storage.
    let t0 = Instant::now();
    sim.reset();
    drain(&mut sim);

    // The state at cycle 0 — what the design woke up on — is as worth seeing
    // as any later sample, so the first probe line comes before the first edge.
    let mut last_probe_cyc = u64::MAX;
    if !probes.is_empty() {
        last_probe_cyc = sim.cycles;
        println!(
            "{}",
            crate::introspect::sample_probes(&sim, &probes, sim.cycles)
        );
    }

    let mut saw_fail = false;
    let mut saw_pass = false;
    let mut saw_error = false;
    let mut half = 0u64;
    let mut warnings_shown = sim.warnings.len();
    let progress_every = std::env::var("SVBOARD_SIM_PROGRESS")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);
    let mut step_wall = std::time::Duration::ZERO;
    while sim.cycles < cycles && !sim.finished {
        let t_step = Instant::now();
        sim.step_half();
        step_wall += t_step.elapsed();
        half += 1;
        // Probe sampling happens once per clock cycle, at the boundary the
        // step just crossed, after the edge's updates have settled: what the
        // sample shows is what the next edge will see.
        if !probes.is_empty() && sim.cycles != last_probe_cyc {
            last_probe_cyc = sim.cycles;
            let in_window = probe_window
                .map(|(a, b)| sim.cycles >= a && sim.cycles <= b)
                .unwrap_or(true);
            if in_window && sim.cycles % probe_every == 0 {
                println!(
                    "{}",
                    crate::introspect::sample_probes(&sim, &probes, sim.cycles)
                );
            }
        }
        // Drain often: the print queue is bounded, and a long run that only reports
        // at the end would drop its own progress lines.
        if half % 64 == 0 || sim.finished {
            for line in drain(&mut sim) {
                report(&line, &mut saw_fail, &mut saw_pass, &mut saw_error);
            }
        }
        // A long run says where it is, on stderr, so a stall is visible as a stalling
        // counter rather than as silence. Warnings the run raises itself (a settle that
        // gave up, say) join them — they belong to this run, not to elaboration.
        if progress_every > 0 && sim.cycles % progress_every == 0 {
            eprintln!(
                "--sim: … {} cycles  {:.1}s  ({:.0} cycles/s)  settles/cyc={:.1} comb_runs={}",
                sim.cycles,
                t0.elapsed().as_secs_f64(),
                sim.cycles as f64 / t0.elapsed().as_secs_f64().max(1e-9),
                sim.settle_passes as f64 / sim.cycles.max(1) as f64,
                sim.comb_runs
            );
        }
        if sim.warnings.len() > warnings_shown {
            for w in &sim.warnings[warnings_shown..] {
                eprintln!("warn: {w}");
            }
            warnings_shown = sim.warnings.len();
        }
    }
    for line in drain(&mut sim) {
        report(&line, &mut saw_fail, &mut saw_pass, &mut saw_error);
    }
    // The state at the moment of $finish is the state the verdict talks about,
    // so a finished run says what the design ended on.
    if !probes.is_empty() && sim.finished {
        println!(
            "PROBE-FINAL cyc={} {}",
            sim.cycles,
            crate::introspect::probe_values(&sim, &probes).join(" ")
        );
    }
    let wall = t0.elapsed().as_secs_f64();
    let ran = sim.cycles;
    let rate = if wall > 0.0 { ran as f64 / wall } else { 0.0 };
    println!(
        "--sim: top={} cycles={} time={}ns wall={:.3}s rate={:.0} cycles/s \
         settles={} passes/cyc={:.2} comb_runs={} considered={} \
         assign_evals/cyc={:.0} settle_calls/cyc={:.1} ff_snap/cyc={:.1} ff_scan/cyc={:.0} ff_run/cyc={:.1} finished={}",
        top_name,
        ran,
        sim.time_fs / 1_000_000,
        wall,
        rate,
        sim.settle_passes,
        sim.settle_passes as f64 / ran.max(1) as f64,
        sim.comb_runs,
        sim.comb_considered,
        sim.assign_evals as f64 / ran.max(1) as f64,
        sim.settle_calls as f64 / ran.max(1) as f64,
        sim.ff_snapshots as f64 / ran.max(1) as f64,
        sim.ff_scans as f64 / ran.max(1) as f64,
        sim.ff_bodies_run as f64 / ran.max(1) as f64,
        sim.finished
    );

    if sim.full_array_writes > 0 {
        eprintln!(
            "--sim: {} whole-array write(s), {} cell writes total, first on '{}'",
            sim.full_array_writes,
            sim.full_array_cells,
            sim.full_array_who.as_deref().unwrap_or("?")
        );
    }

    if sim.prof {
        let c = ran.max(1) as f64;
        let step_us = step_wall.as_secs_f64() * 1e6 / c;
        // Internal timers accumulate across *every* call (including the
        // settle_combinational runs inside the edge loop), so their sum is the
        // real accounted work; whatever step_total has beyond it is unmeasured.
        let accounted = (sim.prof_assigns_ns
            + sim.prof_conns_ns
            + sim.prof_combs_ns
            + sim.prof_fixedpoint_ns
            + sim.prof_snapshot_ns
            + sim.prof_ffscan_ns
            + sim.prof_ffexec_ns) as f64
            / 1000.0
            / c;
        let swu_us = sim.prof_swu_ns as f64 / 1000.0 / c;
        println!(
            "--sim prof (us/cycle): step_total={:.1} settle_with_updates={:.1} around={:.1} \
             accounted={:.1} unaccounted={:.1} loop_iters/cyc={:.1} | \
             settle_total={:.1} [assigns={:.1} conns={:.1} combs={:.1} fixedpoint={:.1}] \
             snapshot={:.1} ffscan={:.1} ffexec={:.1}",
            step_us,
            swu_us,
            step_us - swu_us,
            accounted,
            step_us - accounted,
            sim.settle_loop_iters as f64 / c,
            sim.prof_settle_ns as f64 / 1000.0 / c,
            sim.prof_assigns_ns as f64 / 1000.0 / c,
            sim.prof_conns_ns as f64 / 1000.0 / c,
            sim.prof_combs_ns as f64 / 1000.0 / c,
            sim.prof_fixedpoint_ns as f64 / 1000.0 / c,
            sim.prof_snapshot_ns as f64 / 1000.0 / c,
            sim.prof_ffscan_ns as f64 / 1000.0 / c,
            sim.prof_ffexec_ns as f64 / 1000.0 / c,
        );
    }

    if saw_fail || saw_error {
        1
    } else if !sim.finished {
        // The budget ran out: the testbench never said $finish, so no verdict exists.
        3
    } else if saw_pass {
        0
    } else {
        // Finished cleanly but printed no PASS/FAIL line: the run itself is the result.
        0
    }
}

/// Take the design's printed lines and put them on stdout as they happen.
fn drain(sim: &mut Sim) -> Vec<String> {
    let prints = sim.take_prints();
    let mut lines = Vec::with_capacity(prints.len());
    for p in prints {
        let line = match p.level {
            Level::Out => p.text,
            Level::Info => p.text,
            Level::Warn => format!("WARNING: {}", p.text),
            Level::Error => format!("ERROR: {}", p.text),
        };
        println!("{line}");
        lines.push(line);
    }
    lines
}

/// Watch one line of design output for the verdict vocabulary: a bare PASS or FAIL
/// token (the convention testbenches use), or an ERROR/FATAL the engine itself stamped.
fn report(line: &str, fail: &mut bool, pass: &mut bool, error: &mut bool) {
    if line.starts_with("ERROR:") || line.starts_with("FATAL:") {
        *error = true;
    }
    for w in line.split_whitespace() {
        let w = w.trim_end_matches([':', ',', ';', '.', '!']);
        if w == "FAIL" {
            *fail = true;
        } else if w == "PASS" {
            *pass = true;
        }
    }
}
