//! Headless measurement of the three things that dominate the cost of running
//! and *looking at* a design: elaboration, simulation, and board rendering.
//!
//! The parity and capstone suites compare behaviour; this command measures size
//! and speed, so a change that makes the engine or the schematic slower — or
//! that makes a board stop drawing — is visible rather than assumed.  Numbers
//! are measured, never estimated, and each stage is timed separately.
//!
//! ```text
//! svboard --stats design.sv                        # elaborate, 200 cycles, render
//! svboard --stats design.sv --cycles 5000
//! svboard --stats core.v top.v --top soc_top       # multi-file design
//! svboard --stats design.f                         # a `.f` file list
//! ```

use crate::{ast::Design, gates, lexer, parser, preproc, sim::Sim};
use std::path::{Path, PathBuf};
use std::time::Instant;

/// A [`gates::Canvas`] that only counts, so the cost of drawing a board is
/// measured through the same trait the GUI and the SVG exporter use, without
/// producing a file or opening a window.
#[derive(Default)]
struct CountingCanvas {
    lines: usize,
    polys: usize,
    circles: usize,
    texts: usize,
}

impl gates::Canvas for CountingCanvas {
    fn line(&mut self, _pts: &[(f32, f32)], _width: f32, _color: eframe::egui::Color32) {
        self.lines += 1;
    }
    fn poly(
        &mut self,
        _pts: &[(f32, f32)],
        _fill: Option<eframe::egui::Color32>,
        _stroke: Option<(f32, eframe::egui::Color32)>,
    ) {
        self.polys += 1;
    }
    fn circle(
        &mut self,
        _p: (f32, f32),
        _r: f32,
        _fill: Option<eframe::egui::Color32>,
        _stroke: Option<(f32, eframe::egui::Color32)>,
    ) {
        self.circles += 1;
    }
    fn text(
        &mut self,
        _p: (f32, f32),
        _s: &str,
        _size: f32,
        _color: eframe::egui::Color32,
        _anchor: gates::Anchor,
    ) {
        self.texts += 1;
    }
}

#[derive(Debug, Default)]
pub struct Stats {
    pub file: String,
    pub top: String,
    /// Which scope the schematic numbers describe: the top by default, or the
    /// instance named by `--scope` (a module instantiated inside the design).
    pub scope: String,
    pub scopes: usize,
    pub signals: usize,
    pub sig_bits: usize,
    pub cycles: u64,
    pub elaboration_ms: u128,
    pub sim_ms: u128,
    pub net_nodes: usize,
    pub net_wires: usize,
    pub net_summarized: bool,
    pub schematic_ms: u128,
    pub draw_ms: u128,
    pub draw_ops: usize,
    /// The waveform panel's recorder attached to the same stepper, measured as a
    /// second pass so `sim_ms` stays the pure-stepper number and the difference
    /// is attributable to recording.
    pub watch_signals: usize,
    pub wave_events: usize,
    pub wave_dropped: usize,
    /// The newest event time recorded, in femtoseconds: proof that the panel's
    /// events carry the design's own time and not a sample index.
    pub wave_last_fs: i64,
    pub wave_ms: u128,
    pub peak_rss_kb: Option<u64>,
}

/// Peak resident set of this process in kB (`None` where unavailable).
/// On Linux `VmHWM` is the high-water mark, so it is the peak rather than the
/// current value, which is what a regression check wants. macOS has no
/// `/proc`; its equivalent is `getrusage(RUSAGE_SELF)`'s `ru_maxrss`, which
/// is the same high-water mark but reported in **bytes**, so it divides by
/// 1024 on the way to the kB every caller prints.
pub fn peak_rss_kb() -> Option<u64> {
    #[cfg(target_os = "linux")]
    {
        let text = std::fs::read_to_string("/proc/self/status").ok()?;
        for line in text.lines() {
            if let Some(rest) = line.strip_prefix("VmHWM:") {
                return rest.trim().trim_end_matches(" kB").trim().parse().ok();
            }
        }
        None
    }
    #[cfg(target_os = "macos")]
    {
        let mut usage = libc::rusage {
            ru_utime: libc::timeval {
                tv_sec: 0,
                tv_usec: 0,
            },
            ru_stime: libc::timeval {
                tv_sec: 0,
                tv_usec: 0,
            },
            ru_maxrss: 0,
            ru_ixrss: 0,
            ru_idrss: 0,
            ru_isrss: 0,
            ru_minflt: 0,
            ru_majflt: 0,
            ru_nswap: 0,
            ru_inblock: 0,
            ru_oublock: 0,
            ru_msgsnd: 0,
            ru_msgrcv: 0,
            ru_nsignals: 0,
            ru_nvcsw: 0,
            ru_nivcsw: 0,
        };
        // SAFETY: RUSAGE_SELF with a writable pointer to a plain struct; the
        // call only fills it in.
        if unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) } == 0 {
            let bytes = usage.ru_maxrss.max(0) as u64;
            Some(bytes / 1024)
        } else {
            None
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        None
    }
}

/// Expand a `.f` file list into source paths, resolved against the list's own
/// directory; anything else is a single source file.
pub(crate) fn expand(path: &str) -> Vec<String> {
    let p = Path::new(path);
    if p.extension().and_then(|s| s.to_str()) != Some("f") {
        return vec![path.to_string()];
    }
    let Ok(text) = std::fs::read_to_string(p) else {
        return vec![path.to_string()];
    };
    let dir = p.parent().unwrap_or(Path::new("."));
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let cand = PathBuf::from(line);
        let cand = if cand.is_absolute() {
            cand
        } else {
            dir.join(cand)
        };
        out.push(cand.to_string_lossy().into_owned());
    }
    if out.is_empty() {
        out.push(path.to_string());
    }
    out
}

/// Read and parse a set of sources into one design, resolving `` `include ``
/// against each file's own directory (the same rule the capstone front end
/// uses), so a multi-file design measures as one model.
pub(crate) fn read_design(files: &[String]) -> Result<Design, String> {
    let mut design = Design {
        modules: vec![],
        packages: vec![],
        typedefs: vec![],
    };
    let mut pp = preproc::Preproc::new();
    for file in files {
        let path = PathBuf::from(file);
        let text = std::fs::read_to_string(&path).map_err(|e| format!("{file}: {e}"))?;
        let dir = path.parent().unwrap_or(Path::new(".")).to_path_buf();
        pp.add_include_dir(&dir);
        let processed = pp.run(&text, &dir);
        let mut p = parser::Parser::new(lexer::tokenize(&processed), file);
        let parsed = p.parse_design();
        if !p.errors.is_empty() {
            return Err(format!("{file}: parse errors: {:?}", p.errors));
        }
        for m in parsed.modules {
            if !design.modules.iter().any(|x| x.name == m.name) {
                design.modules.push(m);
            }
        }
        for pkg in parsed.packages {
            if !design.packages.iter().any(|x| x.name == pkg.name) {
                design.packages.push(pkg);
            }
        }
        // A type declared at file scope (a shared header) has to reach every
        // module in the design, so it travels with the merged design; the last
        // definition of a name wins, which keeps a doubly-included header from
        // leaving two entries under one name.
        for (n, t) in parsed.typedefs {
            match design.typedefs.iter_mut().find(|(e, _)| *e == n) {
                Some(existing) => existing.1 = t,
                None => design.typedefs.push((n, t)),
            }
        }
    }
    if design.modules.is_empty() {
        return Err(format!("no modules found in {}", files.join(", ")));
    }
    Ok(design)
}

/// As [`measure_files`], but drawing the schematic of one instance (`scope`
/// empty selects the top).  A core inside a harness is where the renderer is
/// actually stressed, so which scope was measured has to be reported.
fn measure_files_scoped(
    files: &[String],
    top: &str,
    scope: &str,
    cycles: usize,
) -> Result<Stats, String> {
    let label = files.join(" ");
    let t0 = Instant::now();
    let design = read_design(files)?;
    let top = if top.is_empty() {
        crate::pick_top(&design)
    } else {
        top.to_string()
    };
    if !design.modules.iter().any(|m| m.name == top) {
        return Err(format!("{label}: no module named {top:?}"));
    }
    let mut sim = Sim::new(design);
    sim.build(&top);
    sim.reset();
    let mut st = Stats {
        file: label,
        top: top.clone(),
        scope: String::new(),
        scopes: sim.scopes.len(),
        signals: sim.sigs.len(),
        sig_bits: sim.sigs.iter().map(|s| s.w).sum(),
        elaboration_ms: t0.elapsed().as_millis(),
        ..Default::default()
    };

    if sim.clk_sig == usize::MAX {
        // Nothing for the engine's own stepper to clock: report the model and
        // the schematic, and say plainly that no cycles were run.
        st.sim_ms = 0;
        st.cycles = 0;
    } else {
        let t1 = Instant::now();
        for _ in 0..cycles {
            // `step_half` reports true on a rising edge and false on the
            // falling one; a full cycle is both halves.
            sim.step_half();
            sim.step_half();
        }
        st.sim_ms = t1.elapsed().as_millis();
        st.cycles = sim.cycles;
    }

    if st.cycles > 0 {
        // The panel's own recorder, on the same stepper, for the same number of
        // cycles, over every signal the top scope declares. `--stats` is where a
        // cost claim gets measured instead of asserted: `wave_events` is what
        // bounds a user's history depth, and `wave_ms - sim_ms` is what
        // recording costs on a real design.
        let mut traces = crate::waves::watch_scope(&sim, sim.top);
        let t = Instant::now();
        for _ in 0..cycles {
            sim.step_half();
            crate::waves::record_all(&sim, &mut traces, sim.time_ns());
            sim.step_half();
            crate::waves::record_all(&sim, &mut traces, sim.time_ns());
        }
        st.wave_ms = t.elapsed().as_millis();
        st.watch_signals = traces.len();
        st.wave_events = traces.iter().map(|x| x.ev.len()).sum();
        st.wave_dropped = traces.iter().map(|x| x.dropped).sum();
        st.wave_last_fs = traces.iter().filter_map(|x| x.last_t()).max().unwrap_or(0);
    }

    let sid = if scope.is_empty() {
        sim.top
    } else {
        (0..sim.scopes.len())
            .find(|&i| {
                let sc = &sim.scopes[i];
                sc.name == scope || sc.path == scope || sc.module == scope
            })
            .ok_or_else(|| {
                let names: Vec<&str> = sim.scopes.iter().map(|s| s.path.as_str()).collect();
                format!("no instance named {scope:?} in {}", names.join(", "))
            })?
    };
    st.scope = sim.scopes[sid].path.clone();
    let t2 = Instant::now();
    let net = gates::from_scope(&sim, sid, true, 0.0);
    st.schematic_ms = t2.elapsed().as_millis();
    if let Some(net) = &net {
        st.net_nodes = net.nodes.len();
        st.net_wires = net.wires.len();
        st.net_summarized = net.is_summarized();
        let th = crate::theme::Theme::by_name(false);
        let mut c = CountingCanvas::default();
        let t3 = Instant::now();
        let live = |_: usize| None;
        let labels = gates::place_labels(net, &live);
        gates::draw(net, &mut c, &th, th.box_leaf, &live, &labels);
        st.draw_ms = t3.elapsed().as_millis();
        st.draw_ops = c.lines + c.polys + c.circles + c.texts;
    }
    st.peak_rss_kb = peak_rss_kb();
    Ok(st)
}

impl Stats {
    pub fn print(&self) {
        println!("stats: {} top={}", self.file, self.top);
        println!(
            "  model      scopes={} signals={} signal_bits={}",
            self.scopes, self.signals, self.sig_bits
        );
        println!("  elaborate  {} ms", self.elaboration_ms);
        if self.sim_ms == 0 && self.cycles == 0 {
            println!("  simulate   no clock port for the engine stepper; no cycles run");
        } else {
            let rate = if self.sim_ms > 0 {
                self.cycles as f64 * 1000.0 / self.sim_ms as f64
            } else {
                0.0
            };
            println!(
                "  simulate   cycles={} in {} ms ({rate:.0} cycles/s, four-state engine)",
                self.cycles, self.sim_ms
            );
        }
        if self.watch_signals > 0 {
            let per_cycle = if self.cycles > 0 {
                self.wave_events as f64 / self.cycles as f64
            } else {
                0.0
            };
            println!(
                "  waveforms  traces={} (every top-scope signal) · events={} ({per_cycle:.1}/cycle) \
                 to {} · sim+record pass {} ms (sim alone {} ms) · older dropped={}",
                self.watch_signals,
                self.wave_events,
                crate::waves::fmt_t(self.wave_last_fs),
                self.wave_ms,
                self.sim_ms,
                self.wave_dropped
            );
        }
        if self.net_nodes > 0 {
            println!(
                "  schematic  scope={} nodes={} wires={} summarized={} built in {} ms; \
                 draw ops={} in {} ms",
                self.scope,
                self.net_nodes,
                self.net_wires,
                self.net_summarized,
                self.schematic_ms,
                self.draw_ops,
                self.draw_ms
            );
        } else {
            println!("  schematic  no drawable logic (nothing driven)");
        }
        match self.peak_rss_kb {
            Some(kb) => println!(
                "  memory     peak RSS {kb} kB ({:.0} MiB)",
                kb as f64 / 1024.0
            ),
            None => println!("  memory     peak RSS not reported on this platform"),
        }
    }
}

/// `svboard --stats <file…|.f> [--top NAME] [--cycles N]`
pub fn cli(args: &[String]) -> i32 {
    let mut cycles = 200usize;
    let mut top = String::new();
    let mut scope = String::new();
    let mut files: Vec<String> = Vec::new();
    let mut i = 2;
    while i < args.len() {
        match args[i].as_str() {
            "--cycles" => {
                cycles = args
                    .get(i + 1)
                    .and_then(|s| s.parse().ok())
                    .filter(|n: &usize| *n > 0)
                    .unwrap_or(200);
                i += 2;
            }
            "--scope" => {
                scope = args.get(i + 1).cloned().unwrap_or_default();
                i += 2;
            }
            "--top" => {
                top = args.get(i + 1).cloned().unwrap_or_default();
                i += 2;
            }
            other => {
                files.push(other.to_string());
                i += 1;
            }
        }
    }
    if files.is_empty() {
        eprintln!(
            "usage: svboard --stats <design file|file list>… [--top NAME] [--scope INSTANCE] [--cycles N]"
        );
        return 2;
    }
    let mut expanded: Vec<String> = Vec::new();
    for f in &files {
        expanded.extend(expand(f));
    }
    match measure_files_scoped(&expanded, &top, &scope, cycles) {
        Ok(st) => {
            st.print();
            0
        }
        Err(e) => {
            eprintln!("stats: {e}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/stats")
            .join(name);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn stats_measures_model_simulation_and_schematic() {
        let d = dir("dut");
        let file = d.join("dut.sv");
        std::fs::write(
            &file,
            "module dut(clk, rst, a, b, y);\n  input clk, rst;\n  input [7:0] a, b;\n\
             output reg [7:0] y;\n  reg [3:0] mem [0:15];\n\
             always @(posedge clk) begin\n    if (rst) y <= 8'h0;\n    else y <= a ^ b;\n\
             end\n  initial mem[0] = 4'h1;\nendmodule\n",
        )
        .unwrap();
        let st = measure_files_scoped(&[file.to_str().unwrap().to_string()], "", "", 20)
            .expect("measured");
        assert_eq!(st.top, "dut");
        assert!(st.scopes >= 1 && st.signals >= 5);
        assert!(st.sig_bits >= 25);
        assert_eq!(st.cycles, 20, "the engine counted the cycles asked for");
        assert!(st.sim_ms < 5_000);
        assert!(st.net_nodes > 0, "a driven design has a schematic");
        assert!(!st.net_summarized, "a small design is drawn in full");
        assert!(st.draw_ops > 0, "the board is actually drawn");
    }

    #[test]
    fn stats_measures_what_the_waveform_recorder_costs() {
        // the same design, watched at every top-scope signal: the event count is
        // what bounds history, and it must not be one entry per cycle
        let d = dir("wavecost");
        let file = d.join("cnt.sv");
        std::fs::write(
            &file,
            "module cnt(input clk, output reg [7:0] q);\n\
             always @(posedge clk) q <= q + 8'd1;\nendmodule\n",
        )
        .unwrap();
        let st = measure_files_scoped(&[file.to_str().unwrap().to_string()], "", "", 20)
            .expect("measured");
        assert_eq!(st.cycles, 20);
        assert!(st.watch_signals >= 2, "clk and q at least");
        assert!(
            st.wave_events <= 2 * (st.cycles as usize + 1),
            "an 8-bit counter changes once a cycle and the clock twice, got {}",
            st.wave_events
        );
        assert_eq!(st.wave_dropped, 0, "nothing near the cap here");
        assert!(st.wave_ms < 5_000, "recording must not swamp the run");
    }

    #[test]
    fn a_multi_file_design_measures_as_one_model() {
        // The capstone's two sources: pinned core plus the authored harness,
        // which loads its program from an `initial` block.
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let st = measure_files_scoped(
            &[
                root.join("tests/capstone/picorv32/picorv32.v")
                    .to_string_lossy()
                    .into_owned(),
                root.join("tests/capstone/harness/cpu_top.v")
                    .to_string_lossy()
                    .into_owned(),
            ],
            "picorv32_ez_top",
            "",
            50,
        )
        .expect("the capstone design measures");
        assert!(st.scopes >= 2, "the core instantiates inside the harness");
        assert_eq!(st.cycles, 50);
        assert!(
            st.net_nodes > 0,
            "the top-level board renders (summarized: {})",
            st.net_summarized
        );
    }

    #[test]
    fn a_top_without_any_driven_logic_reports_no_schematic_rather_than_failing() {
        let d = dir("blank");
        let file = d.join("blank.sv");
        std::fs::write(&file, "module blank; endmodule\n").unwrap();
        let st = measure_files_scoped(&[file.to_str().unwrap().to_string()], "", "", 5)
            .expect("measured");
        assert_eq!(st.net_nodes, 0);
        st.print();
    }

    #[test]
    fn peak_rss_kb_reports_a_real_high_water_mark() {
        // Both supported platforms have a peak-RSS source: /proc VmHWM on
        // Linux, getrusage ru_maxrss on macOS. A process that has already
        // elaborated a design is resident by definition, so the number is
        // some positive value, and kB puts it in the range a live process can
        // actually be — bytes (the macOS unit) would be 1024× too big.
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            let kb = peak_rss_kb().expect("a peak RSS on a supported platform");
            assert!(kb > 0, "the process is resident, so the peak is nonzero");
            assert!(
                kb < 100 * 1024 * 1024,
                "{kb} kB is not a plausible RSS — the unit is kB, not bytes"
            );
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        assert!(peak_rss_kb().is_none());
    }

    #[test]
    fn an_unknown_top_is_named_in_the_error() {
        let d = dir("badtop");
        let file = d.join("m.sv");
        std::fs::write(&file, "module m(input clk); endmodule\n").unwrap();
        let e =
            measure_files_scoped(&[file.to_str().unwrap().to_string()], "nope", "", 1).unwrap_err();
        assert!(e.contains("no module named"), "{e}");
    }
}
