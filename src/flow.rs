//! One-click compile & deploy: run a board's toolchain commands as child
//! processes and stream their output into the console panel.
//!
//! A [`FlowRun`] owns one command chain (e.g. `apio build` then `apio upload`)
//! executed sequentially in the project folder. Output lines arrive on a
//! channel from reader threads (same pattern as `pytb.rs`) and are pumped from
//! the UI with a small time budget so the interface stays responsive.

use crate::App;
use crate::BottomSel;
use crate::pytb::Kind;
use std::io::{BufRead, BufReader, Read};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

enum Item {
    Line { stderr: bool, text: String },
    Step { index: usize, cmd: Vec<String> },
}

/// A running build/deploy job (kept after completion so the Board panel can
/// show the last result).
pub struct FlowRun {
    tx: Sender<Item>,
    rx: Receiver<Item>,
    child: Option<Child>,
    steps: Vec<Vec<String>>,
    step: usize,
    dir: PathBuf,
    label: String,
    started: Instant,
    running: bool,
    ok: Option<bool>,
    /// When set, this chain is a *setup* job: on success the App re-runs
    /// `board_run(mode)` so the real build happens with toolchain paths that
    /// only exist after setup (e.g. the fresh `.venv/bin/apio`).
    after_ok: Option<String>,
}

impl FlowRun {
    /// Spawn the first command of `steps` in `dir`; later steps run as each
    /// previous command exits successfully.
    pub fn start(label: &str, dir: PathBuf, steps: Vec<Vec<String>>) -> Result<FlowRun, String> {
        if steps.is_empty() || steps.iter().any(|c| c.is_empty()) {
            return Err("board toolchain defines no runnable steps".into());
        }
        let (tx, rx) = channel();
        let mut run = FlowRun {
            tx,
            rx,
            child: None,
            steps,
            step: 0,
            dir,
            label: label.to_string(),
            started: Instant::now(),
            running: true,
            ok: None,
            after_ok: None,
        };
        run.spawn()?;
        Ok(run)
    }

    /// On successful completion, start `board_run(mode)` again (used to chain
    /// toolchain setup ahead of a build/deploy that needed it).
    pub fn then_board_run(mut self, mode: &str) -> Self {
        self.after_ok = Some(mode.to_string());
        self
    }

    fn spawn(&mut self) -> Result<(), String> {
        let cmd = self.steps[self.step].clone();
        let (prog, args) = (cmd[0].clone(), cmd[1..].to_vec());
        let mut c = Command::new(&prog);
        c.args(&args)
            .current_dir(&self.dir)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        match c.spawn() {
            Ok(mut child) => {
                spawn_reader(child.stdout.take(), self.tx.clone(), false);
                spawn_reader(child.stderr.take(), self.tx.clone(), true);
                let _ = self.tx.send(Item::Step {
                    index: self.step,
                    cmd,
                });
                self.child = Some(child);
                Ok(())
            }
            Err(e) => Err(format!("cannot run '{prog}': {e}")),
        }
    }

    /// Drain output into the console and advance the chain for up to `budget`.
    /// Returns true while the job is still active.
    pub fn pump(&mut self, app: &mut App, budget: Duration) -> bool {
        if !self.running {
            return false;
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
                    app.console_push(if stderr { Kind::Err } else { Kind::Out }, text)
                }
                Item::Step { index, cmd } => app.console_push(
                    Kind::Info,
                    format!(
                        "▶ [{}] step {}/{}: {}",
                        self.label,
                        index + 1,
                        self.steps.len(),
                        cmd.join(" ")
                    ),
                ),
            }
            if t0.elapsed() > budget {
                break;
            }
        }
        // advance when the current process has exited
        if self.running {
            match self.child.as_mut().map(|c| c.try_wait()) {
                Some(Ok(Some(status))) => {
                    let ok = status.success();
                    let _ = self.child.take();
                    if ok {
                        self.step += 1;
                        if self.step < self.steps.len() {
                            if let Err(e) = self.spawn() {
                                app.console_push(Kind::Bad, e);
                                self.finish(app, false);
                            }
                        } else {
                            self.finish(app, true);
                        }
                    } else {
                        app.console_push(
                            Kind::Bad,
                            format!(
                                "step '{}' exited with an error",
                                self.steps[self.step].join(" ")
                            ),
                        );
                        self.finish(app, false);
                    }
                }
                Some(Ok(None)) => {} // still running
                Some(Err(e)) => {
                    app.console_push(Kind::Bad, format!("cannot wait for process: {e}"));
                    self.finish(app, false);
                }
                None => self.finish(app, false),
            }
        }
        self.running
    }

    fn finish(&mut self, app: &mut App, ok: bool) {
        self.running = false;
        self.ok = Some(ok);
        let secs = self.started.elapsed().as_secs_f64();
        if ok {
            app.console_push(
                Kind::Good,
                format!("✔ {} finished in {secs:.1}s", self.label),
            );
        } else {
            app.console_push(
                Kind::Bad,
                format!("✘ {} failed after {secs:.1}s", self.label),
            );
        }
        if ok {
            if let Some(mode) = self.after_ok.take() {
                app.console_push(Kind::Info, format!("⚙ toolchain ready — resuming '{mode}'"));
                app.pending_board_run = Some(mode);
            }
        }
        app.board_job_done(&self.label, ok);
    }

    pub fn is_running(&self) -> bool {
        self.running
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    pub fn elapsed(&self) -> f64 {
        self.started.elapsed().as_secs_f64()
    }

    /// Last outcome: None = never run / still running.
    pub fn last_ok(&self) -> Option<bool> {
        self.ok
    }

    /// Kill the active child and stop the chain.
    pub fn kill(&mut self) {
        self.running = false;
        self.ok = Some(false);
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

fn spawn_reader<R: Read + Send + 'static>(r: Option<R>, tx: Sender<Item>, is_err: bool) {
    let Some(r) = r else { return };
    std::thread::spawn(move || {
        let mut rd = BufReader::new(r);
        let mut buf = Vec::new();
        loop {
            buf.clear();
            match rd.read_until(b'\n', &mut buf) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    let text = String::from_utf8_lossy(&buf)
                        .trim_end_matches(['\n', '\r'])
                        .to_string();
                    if text.is_empty() {
                        continue;
                    }
                    if tx
                        .send(Item::Line {
                            stderr: is_err,
                            text,
                        })
                        .is_err()
                    {
                        return;
                    }
                }
            }
        }
    });
}

impl App {
    /// Start a board toolchain job: `"build"`, `"deploy"`, `"build+deploy"` or
    /// `"setup"` (install the toolchain). When a build/deploy is requested but
    /// the flow's toolchain is not installed (e.g. apio missing), the board's
    /// one-time **setup** steps run first and the requested job resumes
    /// automatically afterwards — setup commands come from the board JSON
    /// (`"setup": [[...], ...]`) or, for built-in flows, sensible defaults.
    pub fn board_run(&mut self, mode: &str) {
        let Some(root) = self.project_root.clone() else {
            self.status = "open a project folder first".into();
            return;
        };
        let Some(board) = self.board.clone() else {
            self.status = "no board selected — pick one in the Board panel".into();
            self.show_board = true;
            return;
        };
        if self.flow.as_ref().is_some_and(|f| f.is_running()) {
            self.status = "a board job is already running".into();
            return;
        }
        self.save_all();
        self.show_console = true;
        self.bottom_sel = BottomSel::Console;
        // auto-setup: toolchain missing → run its install steps first. The
        // resumed job (after a setup chain) sets no_auto_setup once, so a
        // setup that "succeeded" without the toolchain becoming findable
        // cannot loop forever.
        let suppress_setup = std::mem::take(&mut self.no_auto_setup);
        if mode != "setup" && !suppress_setup && board.toolchain.needs_setup(&root) {
            let setup = board.toolchain.setup_cmds(&root);
            if !setup.is_empty() {
                self.console_push(
                    Kind::Info,
                    format!(
                        "⚙ {} toolchain not found for board '{}' — running one-time setup, then resuming '{mode}'",
                        board.toolchain.name, board.id
                    ),
                );
                match FlowRun::start("setup", root, setup).map(|r| r.then_board_run(mode)) {
                    Ok(run) => {
                        self.status =
                            format!("setup: installing {} toolchain…", board.toolchain.name);
                        self.flow = Some(run);
                    }
                    Err(e) => {
                        self.console_push(Kind::Bad, e);
                        self.status = "setup failed to start".into();
                    }
                }
                return;
            }
            self.console_push(
                Kind::Bad,
                format!(
                    "{} toolchain not found for board '{}' and this flow has no setup steps. Install it manually, or add \"setup\" command arrays to the board JSON.",
                    board.toolchain.name, board.id
                ),
            );
            return;
        }
        let mut steps = if mode == "setup" {
            board.toolchain.setup_cmds(&root)
        } else {
            board.toolchain.build_cmds(&root)
        };
        if mode != "build" && mode != "setup" {
            match board.toolchain.upload_cmd(&root) {
                Some(u) => steps.push(u),
                None if mode == "deploy" => {
                    self.console_push(
                        Kind::Bad,
                        format!("board '{}' defines no deploy command", board.id),
                    );
                    return;
                }
                None => {}
            }
        }
        let label = match mode {
            "build" => "build",
            "deploy" => "deploy",
            "setup" => "setup",
            _ => "build+deploy",
        };
        match FlowRun::start(label, root, steps) {
            Ok(mut run) => {
                self.console_push(
                    Kind::Info,
                    format!(
                        "▶ {label} using board '{}' ({})",
                        board.id,
                        board.toolchain.describe()
                    ),
                );
                self.status = format!("{label}: running {}…", board.name);
                run.running = true;
                self.flow = Some(run);
            }
            Err(e) => {
                self.console_push(Kind::Bad, e);
                self.status = format!("{label} failed to start");
            }
        }
    }

    /// Stop the running board job.
    pub fn board_stop(&mut self) {
        if let Some(f) = self.flow.as_mut() {
            f.kill();
            self.console_push(Kind::Info, "■ board job stopped".into());
            self.status = "board job stopped".into();
        }
    }

    /// Called by the flow runner when a command chain ends.
    pub fn board_job_done(&mut self, label: &str, ok: bool) {
        self.status = format!("{label} {}", if ok { "succeeded ✔" } else { "FAILED ✘" });
    }

    /// Pump the board job from the UI loop; returns true while it is active.
    pub fn pump_flow(&mut self) -> bool {
        let Some(mut run) = self.flow.take() else {
            return false;
        };
        let active = run.pump(self, Duration::from_millis(6));
        if let Some(mode) = self.pending_board_run.take() {
            // a setup chain finished OK: drop it and start the resumed job,
            // which re-resolves toolchain paths (the fresh venv now exists).
            // no_auto_setup guards the resumed run against re-entering setup.
            self.no_auto_setup = true;
            self.board_run(&mode);
            return self.flow.as_ref().is_some_and(|f| f.is_running());
        }
        self.flow = Some(run);
        active
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn start_rejects_empty_steps() {
        assert!(FlowRun::start("build", Path::new(".").to_path_buf(), vec![]).is_err());
        assert!(FlowRun::start("build", Path::new(".").to_path_buf(), vec![vec![]]).is_err());
    }

    #[test]
    fn unknown_binary_reports_error() {
        let r = FlowRun::start(
            "build",
            Path::new(".").to_path_buf(),
            vec![vec!["definitely-not-a-tool-xyz".into()]],
        );
        assert!(r.is_err());
    }

    /// A setup chain that succeeds hands off the original mode to the App so
    /// the real build can re-resolve toolchain paths; a failed chain does not.
    #[test]
    fn setup_chain_hands_off_on_success_only() {
        let dir = std::env::temp_dir().join(format!("svboard-chain-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = crate::App::blank();
        let mut ok_run = FlowRun::start("setup", dir.clone(), vec![vec!["true".into()]])
            .unwrap()
            .then_board_run("build");
        for _ in 0..200 {
            if !ok_run.pump(&mut app, Duration::from_millis(50)) {
                break;
            }
        }
        assert_eq!(ok_run.last_ok(), Some(true));
        assert_eq!(
            app.pending_board_run.as_deref(),
            Some("build"),
            "resumed mode must be queued"
        );

        app.pending_board_run = None;
        let mut bad_run = FlowRun::start("setup", dir.clone(), vec![vec!["false".into()]])
            .unwrap()
            .then_board_run("build");
        for _ in 0..200 {
            if !bad_run.pump(&mut app, Duration::from_millis(50)) {
                break;
            }
        }
        assert_eq!(bad_run.last_ok(), Some(false));
        assert_eq!(
            app.pending_board_run, None,
            "no resume after a failed setup"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sequential_steps_run_in_order_then_finish() {
        let dir = std::env::temp_dir().join(format!("svboard-flow-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut run = FlowRun::start(
            "build",
            dir.clone(),
            vec![vec!["true".into()], vec!["true".into()]],
        )
        .unwrap();
        // pump until finished (each command exits near-instantly)
        let mut app = crate::App::blank();
        for _ in 0..200 {
            if !run.pump(&mut app, Duration::from_millis(50)) {
                break;
            }
        }
        assert!(!run.is_running());
        assert_eq!(run.last_ok(), Some(true));
        assert_eq!(run.step, 2, "both steps should have executed");
        // failing step stops the chain
        let mut run2 = FlowRun::start(
            "deploy",
            dir.clone(),
            vec![vec!["false".into()], vec!["true".into()]],
        )
        .unwrap();
        for _ in 0..200 {
            if !run2.pump(&mut app, Duration::from_millis(50)) {
                break;
            }
        }
        assert_eq!(run2.last_ok(), Some(false));
        assert_eq!(run2.step, 0, "chain must stop at the failed step");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
