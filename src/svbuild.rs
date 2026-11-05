//! Project-local "build & run" for SystemVerilog/Verilog, a thin wrapper around
//! Icarus Verilog (`iverilog` + `vvp`).
//!
//! Unlike the FPGA board flow in [`crate::flow`] (which is board-toolchain
//! driven), this is a plain simulation flow: it *discovers* design sources in a
//! project directory (preferring a `.f` file list), compiles them with
//! `iverilog -g2012`, and runs the resulting `vvp` binary — streaming both
//! tools' output as colored lines that the caller shows in the Output panel.
//!
//! The [`Run`] job mirrors the [`crate::flow::FlowRun`] pattern (reader threads
//! → mpsc channel → bounded pump) but keeps `SvRun` fully decoupled from `App`:
//! `pump_into` writes into a `Vec<(Kind, String)>` the caller owns. Source
//! discovery and command construction are pure functions so they can be unit
//! tested without spawning anything.

use crate::App;
use crate::pytb::Kind;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

enum Item {
    Line { stderr: bool, text: String },
    Step { cmd: Vec<String> },
}

/// How to locate the design sources for a compile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Sources {
    /// A named file list (iverilog `-f`), used verbatim.
    Filelist(PathBuf),
    /// An explicit list of HDL source files.
    Files(Vec<PathBuf>),
}

/// The job's current phase: which command produced the next lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Build,
    Run,
}

/// Which sources were selected (for status text); `None` = nothing runnable.
pub fn discover(dir: &Path) -> Option<Sources> {
    let rd = std::fs::read_dir(dir).ok()?;
    let mut filelists: Vec<PathBuf> = Vec::new();
    let mut srcs: Vec<PathBuf> = Vec::new();
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            continue;
        }
        let ext = p.extension().and_then(|x| x.to_str()).unwrap_or("");
        match ext {
            "f" | "vf" => filelists.push(p),
            "sv" | "v" | "svh" | "vh" => srcs.push(p),
            _ => {}
        }
    }
    // A file list is the authoritative, human-maintained source set, so it wins
    // over loose per-file collection (matches the project Makefiles' `-f acc.f`).
    if let Some(f) = filelists
        .into_iter()
        .min_by_key(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
    {
        return Some(Sources::Filelist(f));
    }
    if !srcs.is_empty() {
        srcs.sort();
        return Some(Sources::Files(srcs));
    }
    None
}

/// Build the `iverilog` command that compiles `sources` into `out`.
pub fn build_cmd(sources: &Sources, out: &Path) -> Vec<String> {
    let mut cmd = vec![
        "iverilog".to_string(),
        "-g2012".to_string(),
        "-o".to_string(),
        out.to_string_lossy().into_owned(),
    ];
    match sources {
        Sources::Filelist(f) => {
            cmd.push("-f".to_string());
            cmd.push(f.to_string_lossy().into_owned());
        }
        Sources::Files(fs) => cmd.extend(fs.iter().map(|p| p.to_string_lossy().into_owned())),
    }
    cmd
}

/// Build the `vvp` command that runs the compiled `out` binary.
pub fn run_cmd(out: &Path) -> Vec<String> {
    vec!["vvp".to_string(), out.to_string_lossy().into_owned()]
}

/// Spawn one command, streaming its stdout/stderr onto `tx`.
fn spawn(cmd: &[String], dir: &Path, tx: &Sender<Item>) -> Result<Child, String> {
    let (prog, args) = (cmd[0].clone(), cmd[1..].to_vec());
    let mut c = Command::new(&prog);
    c.args(&args)
        .current_dir(dir)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    match c.spawn() {
        Ok(mut child) => {
            let out: Option<Box<dyn Read + Send>> = child
                .stdout
                .take()
                .map(|x| Box::new(x) as Box<dyn Read + Send>);
            let err: Option<Box<dyn Read + Send>> = child
                .stderr
                .take()
                .map(|x| Box::new(x) as Box<dyn Read + Send>);
            reader(out, tx.clone(), false);
            reader(err, tx.clone(), true);
            let _ = tx.send(Item::Step { cmd: cmd.to_vec() });
            Ok(child)
        }
        Err(e) => Err(format!("cannot run '{prog}': {e}")),
    }
}

fn reader(r: Option<Box<dyn Read + Send>>, tx: Sender<Item>, stderr: bool) {
    if let Some(mut h) = r {
        std::thread::spawn(move || {
            let mut buf = BufReader::new(&mut h);
            let mut line = String::new();
            loop {
                line.clear();
                match buf.read_line(&mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        let _ = tx.send(Item::Line {
                            stderr,
                            text: line.trim_end_matches(['\r', '\n']).to_string(),
                        });
                    }
                }
            }
        });
    }
}

/// A running build (and optionally run) job. Kept after completion so the UI
/// can show the last exit status.
pub struct SvRun {
    tx: Sender<Item>,
    rx: Receiver<Item>,
    child: Option<Child>,
    step: usize,
    steps: Vec<Vec<String>>,
    dir: PathBuf,
    phase: Phase,
    started: Instant,
    running: bool,
    ok: Option<bool>,
    /// When set, after a successful Build step start a Run step (Build & Run).
    then_run: Option<Vec<String>>,
}

impl SvRun {
    /// Start a build-only job: `steps` are iverilog command(s) run in `dir`.
    pub fn build(label: &str, dir: PathBuf, steps: Vec<Vec<String>>) -> Result<SvRun, String> {
        Self::new(label, dir, steps, Phase::Build)
    }

    /// Start a run-only job (single `vvp` command).
    pub fn run(dir: PathBuf, cmd: Vec<String>) -> Result<SvRun, String> {
        Self::new("run", dir, vec![cmd], Phase::Run)
    }

    fn new(
        _label: &str,
        dir: PathBuf,
        steps: Vec<Vec<String>>,
        phase: Phase,
    ) -> Result<SvRun, String> {
        if steps.is_empty() || steps.iter().any(|c| c.is_empty()) {
            return Err("nothing to run".into());
        }
        let (tx, rx) = channel();
        let mut r = SvRun {
            tx,
            rx,
            child: None,
            step: 0,
            steps,
            dir,
            phase,
            started: Instant::now(),
            running: true,
            ok: None,
            then_run: None,
        };
        r.spawn()?;
        Ok(r)
    }

    /// After this build succeeds, append `run_cmd` as the next step.
    pub fn then_run(mut self, run_cmd: Vec<String>) -> Self {
        self.then_run = Some(run_cmd);
        self
    }

    fn spawn(&mut self) -> Result<(), String> {
        let cmd = self.steps[self.step].clone();
        match spawn(&cmd, &self.dir, &self.tx) {
            Ok(child) => {
                self.child = Some(child);
                Ok(())
            }
            Err(e) => Err(e),
        }
    }

    /// Drain up to `budget` of output, tagged with the phase each line belongs
    /// to (so the caller can route Build vs Run lines to different tabs).
    /// Returns the lines emitted this slice; the caller keeps the running job.
    pub fn pump(&mut self, budget: Duration) -> Vec<(Phase, Kind, String)> {
        let mut out: Vec<(Phase, Kind, String)> = Vec::new();
        if !self.running {
            return out;
        }
        let t0 = Instant::now();
        loop {
            let item = match self.rx.try_recv() {
                Ok(m) => m,
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    match self.rx.recv_timeout(Duration::from_millis(2)) {
                        Ok(m) => m,
                        Err(_) => break,
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => break,
            };
            match item {
                Item::Line { stderr, text } => {
                    out.push((self.phase, if stderr { Kind::Err } else { Kind::Out }, text))
                }
                Item::Step { cmd } => {
                    out.push((self.phase, Kind::Info, format!("▶ {}", cmd.join(" "))))
                }
            }
            if t0.elapsed() > budget {
                break;
            }
        }
        // advance on process exit
        if self.running {
            match self.child.as_mut().map(|c| c.try_wait()) {
                Some(Ok(Some(status))) => {
                    let ok = status.success();
                    let _ = self.child.take();
                    if ok {
                        self.step += 1;
                        if self.step < self.steps.len() {
                            if let Err(e) = self.spawn() {
                                out.push((self.phase, Kind::Bad, e));
                                self.finish(&mut out, false);
                            }
                        } else if let Some(run) = self.then_run.take() {
                            // Build succeeded → start the chained Run step.
                            self.steps.push(run);
                            self.phase = Phase::Run;
                            if let Err(e) = self.spawn() {
                                out.push((Phase::Run, Kind::Bad, e));
                                self.finish(&mut out, false);
                            }
                        } else {
                            self.finish(&mut out, true);
                        }
                    } else {
                        out.push((
                            self.phase,
                            Kind::Bad,
                            format!("'{}' exited with an error", self.steps[self.step].join(" ")),
                        ));
                        self.finish(&mut out, false);
                    }
                }
                Some(Ok(None)) => {}
                Some(Err(e)) => {
                    out.push((
                        self.phase,
                        Kind::Bad,
                        format!("cannot wait for process: {e}"),
                    ));
                    self.finish(&mut out, false);
                }
                None => self.finish(&mut out, false),
            }
        }
        out
    }

    fn finish(&mut self, out: &mut Vec<(Phase, Kind, String)>, ok: bool) {
        self.running = false;
        self.ok = Some(ok);
        let secs = self.started.elapsed().as_secs_f64();
        if ok {
            out.push((self.phase, Kind::Good, format!("✔ finished in {secs:.1}s")));
        } else {
            out.push((self.phase, Kind::Bad, format!("✘ failed after {secs:.1}s")));
        }
    }

    pub fn is_running(&self) -> bool {
        self.running
    }

    pub fn ok(&self) -> Option<bool> {
        self.ok
    }

    /// Kill the running child (used by the Stop button).
    pub fn stop(&mut self) {
        self.running = false;
        self.ok = Some(false);
        if let Some(c) = self.child.as_mut() {
            let _ = c.kill();
            let _ = c.wait();
        }
        self.child = None;
    }
}

impl App {
    /// Directory to build in: the active file's folder when it is an HDL/Python
    /// source (so a lab subfolder like `ME04/` becomes the build unit), else the
    /// opened project root. Returns `None` if nothing suitable is open.
    pub fn sv_project_dir(&self) -> Option<PathBuf> {
        if let Some(t) = &self.active_tab {
            let ext = Path::new(t)
                .extension()
                .and_then(|x| x.to_str())
                .unwrap_or("");
            if matches!(ext, "sv" | "v" | "svh" | "vh" | "py") {
                if let Some(d) = Path::new(t).parent() {
                    if d.is_dir() {
                        return Some(d.to_path_buf());
                    }
                }
            }
        }
        self.project_root.clone()
    }

    /// The compiled vvp binary path for `dir` (shared by Build and Run).
    fn sv_out(dir: &Path) -> PathBuf {
        dir.join("svbuild.vvp")
    }

    /// Compile the design in the current project dir with iverilog (Build).
    pub fn sv_build(&mut self) {
        let Some(dir) = self.sv_project_dir() else {
            self.status = "open a file or folder to build".into();
            return;
        };
        match discover(&dir) {
            Some(src) => {
                let out = Self::sv_out(&dir);
                let cmd = build_cmd(&src, &out);
                self.start_sv(svbuild_start_build(&dir, cmd));
            }
            None => self.status = format!("no .sv/.v/.f sources found in {}", dir.display()),
        }
    }

    /// Run the compiled vvp binary (Run). Requires a prior Build.
    pub fn sv_run(&mut self) {
        let Some(dir) = self.sv_project_dir() else {
            self.status = "open a file or folder to run".into();
            return;
        };
        let out = Self::sv_out(&dir);
        if !out.exists() {
            self.status = "no compiled binary — build first (Ctrl+Shift+B)".into();
            return;
        }
        self.start_sv(SvRun::run(dir, run_cmd(&out)));
    }

    /// Compile then run (Build & Run).
    pub fn sv_build_run(&mut self) {
        let Some(dir) = self.sv_project_dir() else {
            self.status = "open a file or folder to build".into();
            return;
        };
        match discover(&dir) {
            Some(src) => {
                let out = Self::sv_out(&dir);
                let cmd = build_cmd(&src, &out);
                let run = run_cmd(&out);
                match svbuild_start_build(&dir, cmd).map(|r| r.then_run(run)) {
                    Ok(r) => self.start_sv(Ok(r)),
                    Err(e) => self.status = e,
                }
            }
            None => self.status = format!("no .sv/.v/.f sources found in {}", dir.display()),
        }
    }

    /// Begin a job: open the panel, clear old output, activate the right tab.
    fn start_sv(&mut self, res: Result<SvRun, String>) {
        match res {
            Ok(r) => {
                self.svrun = Some(r);
                self.show_output = true;
                self.sv_out_build.clear();
                self.sv_out_run.clear();
                self.sv_active = "Build".to_string();
                self.status = "sv build started…".into();
            }
            Err(e) => self.status = e,
        }
    }

    /// Stop the running build/run job.
    pub fn stop_sv(&mut self) {
        if let Some(mut r) = self.svrun.take() {
            r.stop();
            self.status = "sv job stopped".into();
        }
    }

    /// Pump the job, routing each line to the Build or Run buffer. Returns true
    /// while the job is active (so the UI can keep repainting).
    pub fn pump_sv(&mut self) -> bool {
        let Some(mut r) = self.svrun.take() else {
            return false;
        };
        let lines = r.pump(Duration::from_millis(6));
        let running = r.is_running();
        for (phase, kind, text) in lines {
            match phase {
                Phase::Build => self.sv_out_build.push((kind, text)),
                Phase::Run => self.sv_out_run.push((kind, text)),
            }
        }
        // Follow the active job phase so the user sees the live stream, unless
        // they manually picked the other tab (active tab not touched here).
        if running {
            self.svrun = Some(r);
            true
        } else {
            let ok = r.ok();
            self.status = match ok {
                Some(true) => "sv build/run succeeded ✔".into(),
                Some(false) => "sv build/run failed ✘".into(),
                None => "sv build/run stopped".into(),
            };
            false
        }
    }
}

/// Start a iverilog build job whose first step is `cmd`.
fn svbuild_start_build(dir: &Path, cmd: Vec<String>) -> Result<SvRun, String> {
    SvRun::build("build", dir.to_path_buf(), vec![cmd])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefers_filelist_over_loose_sources() {
        let dir = std::env::temp_dir().join(format!("svb_disc_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        std::fs::write(dir.join("a.sv"), "").unwrap();
        std::fs::write(dir.join("b.v"), "").unwrap();
        std::fs::write(dir.join("acc.f"), "a.sv\n").unwrap();
        let got = discover(&dir).unwrap();
        assert_eq!(got, Sources::Filelist(dir.join("acc.f")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn falls_back_to_sorted_files_without_filelist() {
        let dir = std::env::temp_dir().join(format!("svb_disc2_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        std::fs::write(dir.join("b.sv"), "").unwrap();
        std::fs::write(dir.join("a.v"), "").unwrap();
        std::fs::write(dir.join("notes.txt"), "").unwrap();
        let got = discover(&dir).unwrap();
        assert!(matches!(got, Sources::Files(_)));
        if let Sources::Files(fs) = got {
            assert_eq!(fs.len(), 2);
            assert!(fs[0].file_name().unwrap() == "a.v");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn build_cmd_uses_g2012_and_filelist_or_files() {
        let out = Path::new("/tmp/x.vvp");
        let fl = build_cmd(&Sources::Filelist(PathBuf::from("acc.f")), out);
        assert_eq!(
            fl,
            vec!["iverilog", "-g2012", "-o", "/tmp/x.vvp", "-f", "acc.f"]
        );
        let fs = build_cmd(
            &Sources::Files(vec![PathBuf::from("a.sv"), PathBuf::from("b.sv")]),
            out,
        );
        assert_eq!(
            fs,
            vec!["iverilog", "-g2012", "-o", "/tmp/x.vvp", "a.sv", "b.sv"]
        );
    }

    #[test]
    fn run_cmd_invokes_vvp() {
        let r = run_cmd(Path::new("/tmp/x.vvp"));
        assert_eq!(r, vec!["vvp", "/tmp/x.vvp"]);
    }
}
