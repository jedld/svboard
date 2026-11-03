//! One-click compile & deploy: run a board's toolchain commands as child
//! processes and stream their output into the console panel.
//!
//! A [`FlowRun`] owns one command chain (e.g. `apio build` then `apio upload`)
//! executed sequentially in the project folder. Output lines arrive on a
//! channel from reader threads (same pattern as `pytb.rs`) and are pumped from
//! the UI with a small time budget so the interface stays responsive.

use crate::pytb::Kind;
use crate::App;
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
        };
        run.spawn()?;
        Ok(run)
    }

    fn spawn(&mut self) -> Result<(), String> {
        let cmd = self.steps[self.step].clone();
        let (prog, args) = (cmd[0].clone(), cmd[1..].to_vec());
        let mut c = Command::new(&prog);
        c.args(&args).current_dir(&self.dir).stdout(Stdio::piped()).stderr(Stdio::piped());
        match c.spawn() {
            Ok(mut child) => {
                spawn_reader(child.stdout.take(), self.tx.clone(), false);
                spawn_reader(child.stderr.take(), self.tx.clone(), true);
                let _ = self.tx.send(Item::Step { index: self.step, cmd });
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
                Err(std::sync::mpsc::TryRecvError::Empty) => match self.rx.recv_timeout(Duration::from_millis(2)) {
                    Ok(m) => m,
                    Err(_) => break,
                },
                Err(std::sync::mpsc::TryRecvError::Disconnected) => break,
            };
            match item {
                Item::Line { stderr, text } => app.console_push(if stderr { Kind::Err } else { Kind::Out }, text),
                Item::Step { index, cmd } => app.console_push(
                    Kind::Info,
                    format!("▶ [{}] step {}/{}: {}", self.label, index + 1, self.steps.len(), cmd.join(" ")),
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
                        app.console_push(Kind::Bad, format!("step '{}' exited with an error", self.steps[self.step].join(" ")));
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
            app.console_push(Kind::Good, format!("✔ {} finished in {secs:.1}s", self.label));
        } else {
            app.console_push(Kind::Bad, format!("✘ {} failed after {secs:.1}s", self.label));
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
                    let text = String::from_utf8_lossy(&buf).trim_end_matches(['\n', '\r']).to_string();
                    if text.is_empty() {
                        continue;
                    }
                    if tx.send(Item::Line { stderr: is_err, text }).is_err() {
                        return;
                    }
                }
            }
        }
    });
}

impl App {
    /// Start a board toolchain job: `"build"`, `"deploy"` or `"build+deploy"`.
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
        let mut steps = board.toolchain.build_cmds(&root);
        if mode != "build" {
            match board.toolchain.upload_cmd(&root) {
                Some(u) => steps.push(u),
                None if mode == "deploy" => {
                    self.console_push(Kind::Bad, format!("board '{}' defines no deploy command", board.id));
                    return;
                }
                None => {}
            }
        }
        let label = match mode {
            "build" => "build",
            "deploy" => "deploy",
            _ => "build+deploy",
        };
        match FlowRun::start(label, root, steps) {
            Ok(mut run) => {
                self.console_push(
                    Kind::Info,
                    format!("▶ {label} using board '{}' ({})", board.id, board.toolchain.describe()),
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
        let Some(mut run) = self.flow.take() else { return false };
        let active = run.pump(self, Duration::from_millis(6));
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
        let r = FlowRun::start("build", Path::new(".").to_path_buf(), vec![vec!["definitely-not-a-tool-xyz".into()]]);
        assert!(r.is_err());
    }

    #[test]
    fn sequential_steps_run_in_order_then_finish() {
        let dir = std::env::temp_dir().join(format!("svboard-flow-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut run = FlowRun::start("build", dir.clone(), vec![vec!["true".into()], vec!["true".into()]]).unwrap();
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
        let mut run2 = FlowRun::start("deploy", dir.clone(), vec![vec!["false".into()], vec!["true".into()]]).unwrap();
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
