// Python testbench bridge: runs a user script as a child process and serves its
// requests (get/set/step/...) against the live simulation.
//
// Wire protocol (UTF-8 lines, tab separated, '\\' escapes for \n \t \\ in text):
//   script -> svboard   "<id>\t<op>\t<arg>..."     id 0 = notification (no reply)
//   svboard -> script   "<id>\tok\t<field>..."  or  "<id>\terr\t<message>"
use crate::App;
use crate::BottomSel;
use crate::diag::{self, Diag};
use crate::editor;
use crate::logic4::Bit;
use crate::sim::{Loc, Val};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError, channel};
use std::time::{Duration, Instant};

pub const SDK: &str = include_str!("../python/svboard.py");

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Out,
    Err,
    Info,
    Good,
    Bad,
}

pub enum Msg {
    Out(String),
    Err(String),
    OutEof,
    ErrEof,
}

pub struct PyRun {
    child: Child,
    stdin: Option<ChildStdin>,
    rx: Receiver<Msg>,
    out_eof: bool,
    err_eof: bool,
    pending: Option<(u64, u64)>, // request id, half-cycles left
    passed: u32,
    failed: u32,
    started: Instant,
    pub script: String,
}

fn esc(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('\n', "\\n")
        .replace('\t', "\\t")
}

fn unesc(s: &str) -> String {
    let mut out = String::new();
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c == '\\' {
            match it.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some(o) => out.push(o),
                None => {}
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Hex for the Python bridge. X/Z read as 0, matching the bridge's documented
/// two-state value interface (the SDK has no four-state encoding yet).
fn bits_to_hex(bits: &[Bit]) -> String {
    let mut digits = Vec::new();
    for chunk in bits.chunks(4) {
        let mut d = 0u8;
        for (i, b) in chunk.iter().enumerate() {
            if *b == Bit::One {
                d |= 1 << i;
            }
        }
        digits.push(std::char::from_digit(d as u32, 16).unwrap());
    }
    while digits.len() > 1 && *digits.last().unwrap() == '0' {
        digits.pop();
    }
    digits.iter().rev().collect()
}

fn hex_to_val(h: &str, w: usize) -> Option<Val> {
    let mut bits = vec![Bit::Zero; w.max(1)];
    for (i, c) in h.trim().chars().rev().enumerate() {
        let d = c.to_digit(16)?;
        for k in 0..4 {
            let pos = i * 4 + k;
            if (d >> k) & 1 == 1 && pos < bits.len() {
                bits[pos] = Bit::One;
            }
        }
    }
    Some(Val {
        bits: bits.into(),
        signed: false,
    })
}

fn spawn_reader<R: Read + Send + 'static>(r: R, tx: std::sync::mpsc::Sender<Msg>, is_err: bool) {
    std::thread::spawn(move || {
        let mut rd = BufReader::new(r);
        let mut buf = Vec::new();
        loop {
            buf.clear();
            match rd.read_until(b'\n', &mut buf) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    let s = String::from_utf8_lossy(&buf)
                        .trim_end_matches(['\n', '\r'])
                        .to_string();
                    let m = if is_err { Msg::Err(s) } else { Msg::Out(s) };
                    if tx.send(m).is_err() {
                        return;
                    }
                }
            }
        }
        let _ = tx.send(if is_err { Msg::ErrEof } else { Msg::OutEof });
    });
}

fn sdk_dir() -> std::io::Result<std::path::PathBuf> {
    let dir = std::env::temp_dir().join(format!(
        "svboard-sdk-{}",
        std::env::var("USER").unwrap_or_default()
    ));
    std::fs::create_dir_all(&dir)?;
    let f = dir.join("svboard.py");
    if std::fs::read_to_string(&f)
        .map(|t| t != SDK)
        .unwrap_or(true)
    {
        std::fs::write(&f, SDK)?;
    }
    Ok(dir)
}

pub fn template(top: &str, ports: &[(String, String, usize)]) -> String {
    let mut s = String::new();
    s.push_str("\"\"\"svboard testbench - press Run (or Ctrl+R) to execute against the loaded design.\"\"\"\n");
    s.push_str("import svboard as sb\n\ndut = sb.dut  # top module\n");
    s.push_str(&format!("\n# Top module: {}\n# Ports:\n", top));
    for (n, d, w) in ports.iter().take(24) {
        s.push_str(&format!(
            "#   {:<7} {:<18} [{} bit{}]\n",
            d,
            n,
            w,
            if *w == 1 { "" } else { "s" }
        ));
    }
    s.push_str(
        "\nsb.apply_reset()          # holds every detected reset pin for two cycles\n\
         \n\
         # dut.some_input.value = 1    # drive an input\n\
         sb.step(10)                    # run 10 clock cycles\n\
         # sb.expect(dut.some_output, 0)   # check an output\n\
         # dut.child_instance.signal.watch() # add to the waveform panel\n\
         \n\
         sb.log(\"done at cycle\", sb.cycle())\n",
    );
    s
}

/// Which Python testbench belongs to a design, and where a missing one goes.
///
/// `dirs` are searched in order (the design's own folder first, then the project
/// root): first the exact `names`, then any `.py` whose name mentions the top
/// module, shortest name first — so an existing bench with a project's own
/// spelling is found instead of being duplicated. With nothing to run, the
/// answer is the path a template should be written to. Pure, so the choice is
/// testable without a window.
pub fn find_testbench(dirs: &[PathBuf], names: &[String], top: &str) -> Option<PathBuf> {
    let live: Vec<&PathBuf> = dirs.iter().filter(|d| d.is_dir()).collect();
    for d in &live {
        for n in names {
            let p = d.join(n);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    // a folder with one .py in it is using that as its bench; with several, the
    // one naming the top module wins, and a tie goes to the shortest name
    let mut named: Vec<PathBuf> = Vec::new();
    for d in &live {
        let Ok(rd) = std::fs::read_dir(d) else {
            continue;
        };
        let mut pys: Vec<PathBuf> = rd
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.is_file() && p.extension().is_some_and(|e| e == "py"))
            .collect();
        pys.sort();
        for p in pys {
            let stem = p
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if stem.contains(&top.to_ascii_lowercase()) {
                named.push(p.clone());
            }
        }
    }
    named.sort_by_key(|p| {
        (
            p.file_stem().map(|s| s.len()).unwrap_or(0),
            p.file_name().map(|s| s.to_string_lossy().to_string()),
        )
    });
    if let Some(p) = named.into_iter().next() {
        return Some(p);
    }
    // nothing to run: the new bench belongs beside the design it drives
    let d = live.first()?;
    Some(d.join(format!("{top}_tb.py")))
}

impl App {
    pub fn export_sdk(&mut self, dir: &std::path::Path) {
        match std::fs::write(dir.join("svboard.py"), SDK) {
            Ok(_) => self.console_push(
                Kind::Info,
                format!("SDK written to {}", dir.join("svboard.py").display()),
            ),
            Err(e) => self.console_push(Kind::Bad, format!("cannot write SDK: {e}")),
        }
    }

    pub fn console_push(&mut self, kind: Kind, text: String) {
        self.console.push((kind, text));
        if self.console.len() > 5000 {
            self.console.drain(..1000);
        }
    }

    pub fn script_running(&self) -> bool {
        self.py.is_some()
    }

    /// Run the Python testbench of the **loaded design** — the Explorer/Console
    /// Run button runs whichever `.py` tab is open, which is not the same
    /// question. If the design has no bench yet, one is written beside the
    /// design from the template for its top module (`<top>_tb.py`), opened in
    /// the editor, and run: the command always has something to run, and the
    /// file it ran is visible.
    pub fn run_design_testbench(&mut self) {
        if !self.loaded {
            self.status = "load a design before running a testbench".into();
            return;
        }
        let top = self.sim.scopes[self.sim.top].name.clone();
        // the design's own folder first, then the project root
        let mut dirs: Vec<std::path::PathBuf> = Vec::new();
        if let Some(d) = self
            .files
            .first()
            .and_then(|f| std::path::Path::new(f).parent())
        {
            dirs.push(d.to_path_buf());
        }
        if let Some(r) = self
            .project_root
            .clone()
            .filter(|r| !dirs.iter().any(|d| d == r))
        {
            dirs.push(r);
        }
        let names = vec![
            format!("{top}_tb.py"),
            format!("{top}_testbench.py"),
            format!("tb_{top}.py"),
            format!("test_{top}.py"),
        ];
        let Some(path) = find_testbench(&dirs, &names, &top) else {
            self.status = "open a design folder to hold the testbench".into();
            return;
        };
        if !path.is_file() {
            let Some(dir) = path.parent() else {
                self.status = "cannot tell where to write the testbench".into();
                return;
            };
            let Some(os) = path.file_name() else {
                self.status = "cannot tell what to name the testbench".into();
                return;
            };
            let name = os.to_string_lossy().to_string();
            let ps = path.to_string_lossy().to_string();
            match crate::files::create_file(dir, &name, &self.py_template()) {
                Ok(_) => {
                    self.open_file_tab(&ps);
                    self.center_on_code();
                    self.console_push(
                        Kind::Info,
                        format!("no testbench for {top} — wrote {name} from its template"),
                    );
                }
                Err(e) => {
                    self.status = format!("cannot create {name}: {e}");
                    return;
                }
            }
        }
        self.run_script(&path.to_string_lossy());
    }

    pub fn run_script(&mut self, path: &str) {
        self.stop_script();
        if !self.loaded {
            self.status = "load a design before running a testbench".into();
            self.console_push(
                Kind::Bad,
                "no design loaded — open a .f/.sv design first".into(),
            );
            self.show_console = true;
            return;
        }
        if self.dirty.contains(path) {
            self.save_file(path);
        }
        self.show_console = true;
        self.bottom_sel = BottomSel::Console;
        // Do not move the circuit board in front of the script the person is holding.
        // Running a testbench used to switch the centre view over to the board — "watch
        // the circuit while the script runs" — which reads as the editor being taken away
        // mid-edit. The console, which is where the script's output actually goes, still
        // comes up; the board is Alt+B away whenever watching it is what you want.
        let sdk = match sdk_dir() {
            Ok(d) => d,
            Err(e) => {
                self.console_push(Kind::Bad, format!("cannot prepare SDK: {e}"));
                return;
            }
        };
        if self.reset_before_run {
            self.reset_sim();
        }
        self.running = false;
        let python = std::env::var("SVBOARD_PYTHON").unwrap_or_else(|_| "python3".into());
        let mut pp = sdk.into_os_string();
        if let Some(old) = std::env::var_os("PYTHONPATH") {
            pp.push(":");
            pp.push(old);
        }
        // Run the script from its own folder (so it can open sibling files by
        // bare name) but pass an absolute script path: with a relative path,
        // changing the child's cwd would resolve it inside that folder twice.
        let script_path = std::path::Path::new(path);
        let script_abs = script_path.canonicalize().unwrap_or_else(|_| {
            std::env::current_dir()
                .unwrap_or_default()
                .join(script_path)
        });
        let mut cmd = Command::new(&python);
        cmd.arg("-u")
            .arg(&script_abs)
            .env("PYTHONPATH", pp)
            .env("SVBOARD_RPC", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(d) = script_abs.parent().filter(|d| d.is_dir()) {
            cmd.current_dir(d);
        }
        match cmd.spawn() {
            Ok(mut child) => {
                let (tx, rx) = channel();
                spawn_reader(child.stdout.take().unwrap(), tx.clone(), false);
                spawn_reader(child.stderr.take().unwrap(), tx, true);
                let stdin = child.stdin.take();
                self.console_push(
                    Kind::Info,
                    format!("▶ running {}", path.rsplit('/').next().unwrap_or(path)),
                );
                self.status = format!("running {path}");
                self.py = Some(PyRun {
                    child,
                    stdin,
                    rx,
                    out_eof: false,
                    err_eof: false,
                    pending: None,
                    passed: 0,
                    failed: 0,
                    started: Instant::now(),
                    script: path.to_string(),
                });
                self.last_run_ok = None;
            }
            Err(e) => {
                self.console_push(
                    Kind::Bad,
                    format!("cannot start '{python}': {e} (set SVBOARD_PYTHON to override)"),
                );
                self.last_run_ok = Some(false);
            }
        }
    }

    pub fn stop_script(&mut self) {
        if let Some(mut run) = self.py.take() {
            let _ = run.child.kill();
            let _ = run.child.wait();
            self.console_push(Kind::Info, "■ script stopped".into());
            self.status = "script stopped".into();
            self.last_run_ok = Some(false);
        }
    }

    fn half_step(&mut self) {
        self.sim.step_half();
        self.sample_all();
    }

    // Serve script requests for a bounded time slice. Returns true while a script is active.
    pub fn pump_script(&mut self) -> bool {
        let Some(mut run) = self.py.take() else {
            return false;
        };
        let t0 = Instant::now();
        let budget = Duration::from_millis(8);
        'outer: loop {
            if let Some((id, mut left)) = run.pending {
                while left > 0 {
                    self.half_step();
                    left -= 1;
                    if left % 64 == 0 && t0.elapsed() > budget {
                        break;
                    }
                }
                if left == 0 {
                    run.pending = None;
                    reply(&mut run, id, Ok(vec![]));
                } else {
                    run.pending = Some((id, left));
                    break 'outer;
                }
                continue;
            }
            if t0.elapsed() > budget {
                break;
            }
            let msg = match run.rx.try_recv() {
                Ok(m) => m,
                Err(TryRecvError::Empty) => match run.rx.recv_timeout(Duration::from_millis(2)) {
                    Ok(m) => m,
                    Err(RecvTimeoutError::Timeout) => break,
                    Err(RecvTimeoutError::Disconnected) => {
                        run.out_eof = true;
                        run.err_eof = true;
                        break;
                    }
                },
                Err(TryRecvError::Disconnected) => {
                    run.out_eof = true;
                    run.err_eof = true;
                    break;
                }
            };
            match msg {
                Msg::OutEof => run.out_eof = true,
                Msg::ErrEof => run.err_eof = true,
                Msg::Err(l) => self.console_push(Kind::Err, l),
                Msg::Out(l) => self.handle_line(&mut run, &l),
            }
        }
        if run.out_eof && run.err_eof {
            self.finish_run(run);
        } else {
            self.py = Some(run);
        }
        true
    }

    fn finish_run(&mut self, mut run: PyRun) {
        let code = run.child.wait().ok().and_then(|s| s.code()).unwrap_or(-1);
        let ok = code == 0 && run.failed == 0;
        let secs = run.started.elapsed().as_secs_f32();
        let summary = if run.passed + run.failed > 0 {
            format!(" — {} passed, {} failed", run.passed, run.failed)
        } else {
            String::new()
        };
        let msg = format!(
            "{} {} (exit {code}, {secs:.1}s, cycle {}){summary}",
            if ok { "✔ finished" } else { "✘ FAILED" },
            run.script.rsplit('/').next().unwrap_or(&run.script),
            self.sim.cycles
        );
        self.status = msg.clone();
        self.console_push(if ok { Kind::Good } else { Kind::Bad }, msg);
        self.last_run_ok = Some(ok);
    }

    fn handle_line(&mut self, run: &mut PyRun, line: &str) {
        let mut parts = line.splitn(3, '\t');
        let (Some(id), Some(op)) = (parts.next(), parts.next()) else {
            self.console_push(Kind::Out, line.to_string());
            return;
        };
        let Ok(id) = id.parse::<u64>() else {
            self.console_push(Kind::Out, line.to_string());
            return;
        };
        let args: Vec<&str> = parts
            .next()
            .map(|r| r.split('\t').collect())
            .unwrap_or_default();
        if id == 0 {
            match op {
                "print" => self.console_push(Kind::Out, unesc(args.first().copied().unwrap_or(""))),
                "printerr" => {
                    self.console_push(Kind::Err, unesc(args.first().copied().unwrap_or("")))
                }
                "result" => {
                    run.passed = args.first().and_then(|s| s.parse().ok()).unwrap_or(0);
                    run.failed = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(0);
                }
                _ => {}
            }
            return;
        }
        let r = self.serve(run, id, op, &args);
        if let Some(r) = r {
            reply(run, id, r);
        }
    }

    // None = reply deferred (long-running step handled by pump_script)
    fn serve(
        &mut self,
        run: &mut PyRun,
        id: u64,
        op: &str,
        a: &[&str],
    ) -> Option<Result<Vec<String>, String>> {
        let arg = |i: usize| {
            a.get(i)
                .copied()
                .ok_or_else(|| format!("'{op}' is missing argument {}", i + 1))
        };
        Some((|| -> Result<Vec<String>, String> {
            match op {
                "get" => {
                    let loc = self.resolve_sig(&unesc(arg(0)?))?;
                    let v = self.sim.read(&loc);
                    let signed = v.signed;
                    Ok(vec![
                        bits_to_hex(&v.bits),
                        loc.w.to_string(),
                        (signed as u8).to_string(),
                    ])
                }
                "set" => {
                    let loc = self.resolve_sig(&unesc(arg(0)?))?;
                    let v = hex_to_val(arg(1)?, loc.w).ok_or("bad hex value")?;
                    self.sim.set_val(&loc, v);
                    Ok(vec![])
                }
                "step" | "half" => {
                    let n: u64 = arg(0)?.parse().map_err(|_| "bad count".to_string())?;
                    let halves = if op == "step" {
                        n.checked_mul(2).ok_or("step count is too large")?
                    } else {
                        n
                    };
                    if halves > 0 {
                        self.sim.set_clock_rate_mhz(self.rate_mhz)?;
                        if self.sim.clk_sig == usize::MAX {
                            return Err("no clock signal found on top module: name one with a ``// svboard: clk <port>` comment above the module header".into());
                        }
                        run.pending = Some((id, halves));
                        return Err("\u{0}deferred".into());
                    }
                    Ok(vec![])
                }
                "time" => Ok(vec![
                    self.sim.cycles.to_string(),
                    format!("{:.3}", self.sim.time_ns()),
                ]),
                "reset" => {
                    self.reset_sim();
                    self.running = false;
                    Ok(vec![])
                }
                // Which pins read as a reset, and the level each is held at. A script asks
                // the app instead of keeping its own list of plausible names: two lists of
                // "what counts as a reset" drift apart, and then the button and the script
                // drive different pins in the same design.
                "reset_pins" => Ok(self
                    .sim
                    .reset_pins()
                    .iter()
                    .map(|p| format!("{}:{}", p.name, if p.active_low { "low" } else { "high" }))
                    .collect()),
                "watch" => {
                    let name = unesc(arg(0)?);
                    let loc = self.resolve_sig(&name)?;
                    let full = format!("{}.{}", self.sim.scopes[self.sim.top].name, name);
                    self.add_watch(loc, full);
                    Ok(vec![])
                }
                "unwatch" => {
                    let name = unesc(arg(0)?);
                    let loc = self.resolve_sig(&name)?;
                    let key = format!("{}:{:?}:{}:{}", loc.sig, loc.path, loc.lo, loc.w);
                    let before = self.watches.len();
                    self.watches.retain(|w| {
                        format!("{}:{:?}:{}:{}", w.loc.sig, w.loc.path, w.loc.lo, w.loc.w) != key
                    });
                    if self.watches.len() == before {
                        return Err(format!("'{name}' is not on the waveform panel"));
                    }
                    Ok(vec![])
                }
                // Put a contact in the Inspector the way a board click would.
                "select" => {
                    let name = unesc(arg(0)?);
                    let loc = self.resolve_sig(&name)?;
                    self.selected = Some(loc);
                    self.sel_name = name;
                    self.edit_buf.clear();
                    Ok(vec![])
                }
                // Centre view: board / source / both (side-by-side with the script).
                "view" => {
                    let mode = arg(0)?.to_ascii_lowercase();
                    self.board_detached = false;
                    match mode.as_str() {
                        "board" => self.center = crate::Center::Board,
                        "source" => self.center = crate::Center::Source,
                        "both" => {
                            self.center = crate::Center::Both;
                            let script = run.script.clone();
                            if !script.is_empty() {
                                self.open_file_tab(&script);
                            }
                        }
                        _ => {
                            return Err("view expects 'board', 'source', or 'both'".into());
                        }
                    }
                    Ok(vec![])
                }
                // Pop the circuit board into its own window (script stays in the centre).
                "board_window" => {
                    let on = match arg(0)?.to_ascii_lowercase().as_str() {
                        "1" | "true" | "on" | "yes" => true,
                        "0" | "false" | "off" | "no" => false,
                        _ => {
                            return Err("board_window expects true/false".into());
                        }
                    };
                    self.board_detached = on;
                    if on {
                        if self.center == crate::Center::Board {
                            self.center = crate::Center::Source;
                        }
                        let script = run.script.clone();
                        if !script.is_empty() {
                            self.open_file_tab(&script);
                        }
                    }
                    Ok(vec![])
                }
                // Free-run the clock at the panel rate; the UI advances between RPCs.
                "run" => {
                    self.sim.set_clock_rate_mhz(self.rate_mhz)?;
                    if self.sim.clk_sig == usize::MAX {
                        return Err("no clock signal found on top module: name one with a ``// svboard: clk <port>` comment above the module header".into());
                    }
                    self.running = true;
                    Ok(vec![])
                }
                "pause" => {
                    self.running = false;
                    self.run_to_fs = None;
                    Ok(vec![])
                }
                "rate" => {
                    let mhz: f64 = arg(0)?
                        .parse()
                        .map_err(|_| "rate expects a number in MHz".to_string())?;
                    self.sim.set_clock_rate_mhz(mhz)?;
                    self.rate_mhz = mhz;
                    Ok(vec![mhz.to_string()])
                }
                // Advance until simulation time reaches the stamp (ns if bare).
                "run_to" => {
                    let text = unesc(arg(0)?);
                    let target = crate::waves::parse_time(&text)
                        .ok_or_else(|| format!("not a time: {text}"))?;
                    self.sim.set_clock_rate_mhz(self.rate_mhz)?;
                    if self.sim.clk_sig == usize::MAX {
                        return Err("no clock signal found on top module: name one with a ``// svboard: clk <port>` comment above the module header".into());
                    }
                    let now = self.sim.time_fs_i64();
                    if target <= now {
                        return Ok(vec![]);
                    }
                    let half = (self.sim.clk_period_fs / 2).max(1);
                    let halves = ((i128::from(target - now) + half - 1) / half) as u64;
                    if halves > 0 {
                        run.pending = Some((id, halves));
                        return Err("\u{0}deferred".into());
                    }
                    Ok(vec![])
                }
                "state_get" => {
                    let doc = crate::state::capture(&self.sim);
                    let text = serde_json::to_string(&doc)
                        .map_err(|e| format!("could not capture state: {e}"))?;
                    Ok(vec![esc(&text)])
                }
                "state_set" => {
                    // The owning script may restore while it drives the design —
                    // that is the point of a checkpoint mid-bench. The UI refuses
                    // the same thing from a menu so a free-run does not stamp over it.
                    let text = unesc(arg(0)?);
                    let doc: serde_json::Value = serde_json::from_str(&text)
                        .map_err(|e| format!("not a state document: {e}"))?;
                    let was_running = self.running;
                    self.running = false;
                    match crate::state::apply(&mut self.sim, &doc) {
                        Ok(rep) => {
                            self.state_landed(rep, "python");
                            self.running = was_running;
                            Ok(vec![])
                        }
                        Err(e) => {
                            self.running = was_running;
                            Err(e)
                        }
                    }
                }
                "state_save" => {
                    let path = unesc(arg(0)?);
                    let doc = crate::state::capture(&self.sim);
                    crate::state::write_file(std::path::Path::new(&path), &doc)?;
                    Ok(vec![])
                }
                "state_load" => {
                    let path = unesc(arg(0)?);
                    let doc = crate::state::read_file(std::path::Path::new(&path))?;
                    let was_running = self.running;
                    self.running = false;
                    match crate::state::apply(&mut self.sim, &doc) {
                        Ok(rep) => {
                            self.state_landed(rep, &path);
                            self.running = was_running;
                            Ok(vec![])
                        }
                        Err(e) => {
                            self.running = was_running;
                            Err(e)
                        }
                    }
                }
                "list" => Ok(self.signal_list()),
                _ => Err(format!("unknown operation '{op}'")),
            }
        })())
        .and_then(|r| match r {
            Err(e) if e == "\u{0}deferred" => None,
            o => Some(o),
        })
    }

    fn rel_path(&self, sid: usize) -> String {
        let top = &self.sim.scopes[self.sim.top].path;
        let p = &self.sim.scopes[sid].path;
        p.strip_prefix(top.as_str())
            .unwrap_or(p)
            .trim_start_matches('.')
            .to_string()
    }

    fn signal_list(&self) -> Vec<String> {
        let mut out = Vec::new();
        for sid in 0..self.sim.scopes.len() {
            let rel = self.rel_path(sid);
            out.push(format!("S|{rel}"));
            for &sg in &self.sim.scopes[sid].sig_order {
                let s = &self.sim.sigs[sg];
                if s.name.is_empty() {
                    continue;
                }
                let dir = self.sim.scopes[sid]
                    .ports
                    .iter()
                    .find(|(_, id, _)| *id == sg)
                    .map(|(_, _, d)| d.as_str())
                    .unwrap_or("-");
                let full = if rel.is_empty() {
                    s.name.clone()
                } else {
                    format!("{rel}.{}", s.name)
                };
                out.push(format!(
                    "N|{full}|{}|{}|{dir}|{}",
                    s.w,
                    s.signed as u8,
                    s.children.len()
                ));
            }
        }
        out
    }

    pub fn resolve_sig(&self, name: &str) -> Result<Loc, String> {
        let top = self.sim.top;
        let tname = self.sim.scopes[top].name.clone();
        let mut parts: Vec<&str> = name.split('.').collect();
        if parts.len() > 1
            && parts[0] == tname
            && !self.sim.scopes[top].signals.contains_key(parts[0])
        {
            parts.remove(0);
        }
        if parts.is_empty() {
            return Err("empty signal name".into());
        }
        let mut sc = top;
        for p in &parts[..parts.len() - 1] {
            sc = self.sim.scopes[sc]
                .children
                .iter()
                .copied()
                .find(|&c| self.sim.scopes[c].name == *p)
                .ok_or_else(|| format!("no instance '{p}' in '{}'", self.rel_path(sc)))?;
        }
        let last = parts[parts.len() - 1];
        // Prefer an exact signal name (covers generate-style identifiers that
        // happen to end in `[n]`), then peel trailing bit/part/unpacked selects.
        let (base, sels) = if self.sim.scopes[sc].signals.contains_key(last) {
            (last.to_string(), Vec::new())
        } else {
            peel_selects(last)?
        };
        let sg = *self.sim.scopes[sc]
            .signals
            .get(base.as_str())
            .ok_or_else(|| format!("no signal '{base}' in '{}'", self.rel_path(sc)))?;
        let mut loc = Loc {
            sig: sg,
            path: vec![],
            lo: 0,
            w: self.sim.sigs[sg].w,
        };
        for sel in sels {
            loc = self.apply_select(loc, sel)?;
        }
        Ok(loc)
    }

    /// Apply one `[i]` or `[hi:lo]` to a location: unpacked cell, packed element
    /// path, or a bit/part-select of a vector — the same rules `Sim::try_resolve`
    /// uses for `Expr::Index` / `Expr::Range`.
    fn apply_select(&self, mut l: Loc, sel: Select) -> Result<Loc, String> {
        let leaf = {
            let mut s = l.sig;
            for &i in &l.path {
                let sig = &self.sim.sigs[s];
                if !sig.children.is_empty() {
                    s = *sig
                        .children
                        .get(i)
                        .ok_or_else(|| format!("select [{i}] is out of range"))?;
                }
            }
            s
        };
        match sel {
            Select::Index(i) => {
                let sig = &self.sim.sigs[leaf];
                if !sig.children.is_empty() {
                    let c = *sig
                        .children
                        .get(i)
                        .ok_or_else(|| format!("'{i}' is past the end of the array"))?;
                    return Ok(Loc {
                        sig: c,
                        path: vec![],
                        lo: 0,
                        w: self.sim.sigs[c].w,
                    });
                }
                if !sig.dims.is_empty() {
                    if l.path.len() < sig.dims.len() && i < sig.dims[l.path.len()] {
                        l.path.push(i);
                        l.lo = 0;
                        l.w = sig.elem_w;
                        return Ok(l);
                    }
                    return Err(format!("bit select [{i}] is out of range"));
                }
                if i < l.w {
                    l.lo += i;
                    l.w = 1;
                    return Ok(l);
                }
                Err(format!("bit select [{i}] is out of range"))
            }
            Select::Range(a, b) => {
                let (hi, lo) = if a >= b { (a, b) } else { (b, a) };
                let w = hi - lo + 1;
                if lo + w > l.w {
                    return Err(format!("part select [{hi}:{lo}] is out of range"));
                }
                l.lo += lo;
                l.w = w;
                Ok(l)
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Select {
    Index(usize),
    Range(usize, usize),
}

/// Peel trailing `[i]` / `[hi:lo]` selects off a leaf name. Generate-block
/// instance names that include brackets are handled by the exact-match path
/// in `resolve_sig` before this runs.
fn peel_selects(last: &str) -> Result<(String, Vec<Select>), String> {
    let mut s = last.to_string();
    let mut sels = Vec::new();
    while s.ends_with(']') {
        let Some(open) = s.rfind('[') else {
            break;
        };
        let inside = &s[open + 1..s.len() - 1];
        let sel = if let Some((a, b)) = inside.split_once(':') {
            let hi: usize = a
                .trim()
                .parse()
                .map_err(|_| format!("bad part select '[{inside}]'"))?;
            let lo: usize = b
                .trim()
                .parse()
                .map_err(|_| format!("bad part select '[{inside}]'"))?;
            Select::Range(hi, lo)
        } else {
            let i: usize = inside
                .trim()
                .parse()
                .map_err(|_| format!("bad select '[{inside}]'"))?;
            Select::Index(i)
        };
        s.truncate(open);
        sels.push(sel);
    }
    if s.is_empty() {
        return Err("empty signal name".into());
    }
    sels.reverse();
    Ok((s, sels))
}

fn reply(run: &mut PyRun, id: u64, r: Result<Vec<String>, String>) {
    let line = match r {
        Ok(f) => format!("{id}\tok\t{}\n", f.join("\t")),
        Err(e) => format!("{id}\terr\t{}\n", esc(&e)),
    };
    if let Some(w) = run.stdin.as_mut() {
        if w.write_all(line.as_bytes())
            .and_then(|_| w.flush())
            .is_err()
        {
            run.stdin = None;
        }
    }
}

// ---------------------------------------------------- Python syntax checking
//
// svboard has no Python grammar: a testbench runs in whatever real interpreter
// `python3` is, and its traceback is the authority on anything subtle. What is
// worth doing in-process, while the script is still being typed, is catching the
// mistakes that make a file unrunnable and are invisible in a flat-text editor —
// a bracket that never closes, a quote that runs away, a block header that lost
// its colon. This is a `diag::Checker`, so the editor squiggles the line and the
// circuit board can list it like any other diagnostic; `diag::checker` is where
// it is registered, and it is the example a new language (Tcl, .FDC, TOML)
// would follow.

/// The checker registered for `.py` buffers.
pub struct SyntaxChecker;

impl diag::Checker for SyntaxChecker {
    fn language(&self) -> &'static str {
        "python"
    }

    fn check(&self, _path: &str, text: &str) -> Vec<Diag> {
        syntax(text)
    }
}

/// Words that open a block, so a `:` must appear before their suite starts.
/// `match` and `case` are left out on purpose: they are soft keywords, and a line
/// that merely *starts* with `match` is likelier an assignment target.
const BLOCK_KW: &[&str] = &[
    "async", "class", "def", "elif", "else", "except", "finally", "for", "if", "try", "while",
    "with",
];

/// Structural syntax problems in a Python file, by 1-based line, oldest first.
pub fn syntax(text: &str) -> Vec<Diag> {
    let b: Vec<char> = text.chars().collect();
    let n = b.len();
    let starts = diag::line_starts(text);
    let line_of = |off: usize| -> usize {
        match starts.binary_search(&off) {
            Ok(i) => i + 1,
            Err(i) => i.max(1),
        }
    };
    let toks = editor::tokenize(text, editor::Lang::Python);

    // Strings and comments are text, not code: their brackets and colons mean
    // nothing to the grammar, and `tb.get("out[3:0]")` reads fine only once the
    // bracket inside the string is ignored.
    let mut code = vec![true; n];
    for t in &toks {
        if matches!(t.kind, editor::Kind::Str | editor::Kind::Comment) && t.end <= n {
            for c in code[t.start..t.end].iter_mut() {
                *c = false;
            }
        }
    }

    let mut out: Vec<Diag> = Vec::new();
    // A quoted run the tokenizer never saw close is an unterminated one. Prefix
    // letters (f"", r'', b'') sit before the opening quote, so find the quote.
    for t in &toks {
        if t.kind != editor::Kind::Str {
            continue;
        }
        let s: String = b[t.start..t.end].iter().collect();
        let q = match s.chars().find(|c| *c == '"' || *c == '\'') {
            Some(q) => q,
            None => continue,
        };
        let body: String = s.chars().skip_while(|c| *c != q).collect();
        let triple = body.starts_with(&format!("{q}{q}{q}"));
        let closer: String = if triple {
            std::iter::repeat_n(q, 3).collect()
        } else {
            q.to_string()
        };
        let closed = body.len() >= closer.len() * 2 && body.ends_with(&closer);
        if !closed {
            out.push(Diag {
                line: line_of(t.start),
                msg: "unterminated string — this quote is never closed".to_string(),
            });
        }
    }

    // Brackets, colons and the leading word of each statement, in one pass over
    // the code characters. A statement in Python is a *logical* line — it may run
    // over several physical ones inside brackets or after `\` — so the colon a
    // block header needs can be on any of them.
    let mut open: Vec<(usize, char)> = Vec::new();
    let mut logical: Option<(usize, String, bool)> = None; // start line, first word, colon seen
    for (li, ls) in starts.iter().enumerate() {
        let le = *starts.get(li + 1).unwrap_or(&n);
        let mut word = String::new();
        let mut word_done = false;
        let mut colon = false;
        let mut tail: Option<char> = None;
        for k in *ls..le {
            let c = b[k];
            if !code[k] {
                continue;
            }
            match c {
                '(' | '[' | '{' => open.push((li + 1, c)),
                ')' | ']' | '}' => {
                    let want = match c {
                        ')' => '(',
                        ']' => '[',
                        _ => '{',
                    };
                    match open.pop() {
                        Some((_, o)) if o != want => out.push(Diag {
                            line: line_of(k),
                            msg: format!("'{o}' is closed by '{c}'"),
                        }),
                        None => out.push(Diag {
                            line: line_of(k),
                            msg: format!("'{c}' has nothing open to close"),
                        }),
                        _ => {}
                    }
                }
                ':' if open.is_empty() => colon = true,
                _ => {}
            }
            if !word_done {
                if word.is_empty() {
                    if c == ' ' || c == '\t' {
                        // indentation: the first word has not started yet
                    } else if c.is_alphanumeric() || c == '_' {
                        word.push(c);
                    } else {
                        word_done = true; // the line starts with punctuation
                    }
                } else if c.is_alphanumeric() || c == '_' {
                    word.push(c);
                } else {
                    word_done = true;
                }
            }
            if !c.is_whitespace() {
                tail = Some(c);
            }
        }
        if let Some((_, w, c)) = logical.as_mut() {
            *c |= colon;
            if w.is_empty() {
                *w = word.clone();
            }
        } else if !word.is_empty() {
            logical = Some((li + 1, word.clone(), colon));
        }
        // brackets still open, or `\` at the end: the statement keeps going
        if !open.is_empty() || tail == Some('\\') {
            continue;
        }
        match logical.take() {
            Some((sl, w, c)) if BLOCK_KW.contains(&w.as_str()) && !c => out.push(Diag {
                line: sl,
                msg: format!("'{w}' expects ':' before the end of the line"),
            }),
            _ => {}
        }
    }
    for (ln, o) in &open {
        out.push(Diag {
            line: *ln,
            msg: format!("'{o}' opened here is never closed"),
        });
    }
    diag::normalize(&mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{lexer, parser, sim::Sim};

    /// A design's bench: found by name if the project has one, and only written
    /// beside the design when it does not.
    #[test]
    fn a_designs_testbench_is_found_before_one_is_written() {
        let d = std::env::temp_dir().join(format!("svtb_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let design_dir = d.join("rtl");
        std::fs::create_dir_all(&design_dir).unwrap();
        let dirs = vec![design_dir.clone(), d.clone()];
        let names = vec!["counter_tb.py".to_string(), "tb_counter.py".to_string()];

        // nothing to run: the new bench belongs beside the design, not in the root
        assert_eq!(
            find_testbench(&dirs, &names, "counter").unwrap(),
            design_dir.join("counter_tb.py")
        );

        // an exact name in the design's own folder beats the project root's
        std::fs::write(d.join("tb_counter.py"), "").unwrap();
        assert_eq!(
            find_testbench(&dirs, &names, "counter").unwrap(),
            d.join("tb_counter.py")
        );
        std::fs::write(design_dir.join("counter_tb.py"), "").unwrap();
        assert_eq!(
            find_testbench(&dirs, &names, "counter").unwrap(),
            design_dir.join("counter_tb.py")
        );

        // a bench spelled the project's own way is still found, and a tie between
        // two that both mention the top goes to the shorter name
        std::fs::remove_dir_all(&d).ok();
        std::fs::create_dir_all(&design_dir).unwrap();
        std::fs::write(design_dir.join("counter_test.py"), "").unwrap();
        std::fs::write(design_dir.join("sim_counter_harness.py"), "").unwrap();
        assert_eq!(
            find_testbench(&dirs, &names, "counter").unwrap(),
            design_dir.join("counter_test.py")
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn no_folder_means_no_testbench_to_choose() {
        let gone = std::env::temp_dir().join(format!("svtb_gone_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&gone);
        assert_eq!(
            find_testbench(&[gone.clone()], &[format!("x_tb.py")], "x"),
            None
        );
    }

    #[test]
    fn clock_time_python_requests_use_same_edge_accounting() {
        let design = parser::Parser::new(
            lexer::tokenize("module top(input clk); endmodule"),
            "clock.sv",
        )
        .parse_design();
        let mut app = App::blank();
        app.sim = Sim::new(design);
        app.sim.build("top");
        app.rate_mhz = 100.0;
        let (_tx, rx) = channel();
        let mut run = PyRun {
            child: Command::new("true").spawn().unwrap(),
            stdin: None,
            rx,
            out_eof: false,
            err_eof: false,
            pending: None,
            passed: 0,
            failed: 0,
            started: Instant::now(),
            script: String::new(),
        };
        assert!(app.serve(&mut run, 1, "half", &["1"]).is_none());
        assert_eq!(run.pending, Some((1, 1)));
        app.half_step();
        assert_eq!(
            app.serve(&mut run, 2, "time", &[]).unwrap().unwrap(),
            vec!["1", "5.000"]
        );
        app.half_step();
        assert_eq!(
            app.serve(&mut run, 3, "time", &[]).unwrap().unwrap(),
            vec!["1", "10.000"]
        );
        assert!(
            app.serve(&mut run, 4, "step", &[&u64::MAX.to_string()])
                .unwrap()
                .is_err()
        );
        app.rate_mhz = 0.0;
        assert!(app.serve(&mut run, 5, "step", &["1"]).unwrap().is_err());
        app.serve(&mut run, 6, "reset", &[]).unwrap().unwrap();
        assert_eq!(
            app.serve(&mut run, 7, "time", &[]).unwrap().unwrap(),
            vec!["0", "0.000"]
        );
        run.child.wait().unwrap();
    }

    /// A script asks the app which pins are resets rather than keeping its own list of
    /// plausible names: two such lists drift, and then the Reset button and the testbench
    /// drive different pins in the same design.
    #[test]
    fn resolve_sig_names_bits_and_parts_of_a_vector() {
        let design = parser::Parser::new(
            lexer::tokenize(
                "module top(input clk, output [7:0] q);\n\
                 reg [7:0] q;\n\
                 reg [3:0] mem [0:3];\n\
                 endmodule",
            ),
            "sel.sv",
        )
        .parse_design();
        let mut app = App::blank();
        app.sim = Sim::new(design);
        app.sim.build("top");
        let whole = app.resolve_sig("q").unwrap();
        assert_eq!(whole.w, 8);
        let bit = app.resolve_sig("q[3]").unwrap();
        assert_eq!(bit.w, 1, "bit select collapses width");
        let part = app.resolve_sig("q[7:4]").unwrap();
        assert_eq!((part.lo, part.w), (4, 4), "part select [7:4]");
        let cell = app.resolve_sig("mem[2]").unwrap();
        assert_eq!(cell.w, 4, "unpacked element keeps element width");
        assert!(app.resolve_sig("q[9]").is_err());
        assert!(app.resolve_sig("q[7:0]").is_ok());
    }

    #[test]
    fn python_view_and_state_ops_drive_the_app() {
        let design = parser::Parser::new(
            lexer::tokenize("module top(input clk, output reg [3:0] q); endmodule"),
            "ui.sv",
        )
        .parse_design();
        let mut app = App::blank();
        app.sim = Sim::new(design);
        app.sim.build("top");
        app.loaded = true;
        app.rate_mhz = 50.0;
        let (_tx, rx) = channel();
        let mut run = PyRun {
            child: Command::new("true").spawn().unwrap(),
            stdin: None,
            rx,
            out_eof: false,
            err_eof: false,
            pending: None,
            passed: 0,
            failed: 0,
            started: Instant::now(),
            script: String::new(),
        };
        app.serve(&mut run, 1, "view", &["both"]).unwrap().unwrap();
        assert_eq!(app.center, crate::Center::Both);
        assert!(!app.board_detached);
        app.serve(&mut run, 2, "board_window", &["true"])
            .unwrap()
            .unwrap();
        assert!(app.board_detached);
        app.serve(&mut run, 3, "board_window", &["false"])
            .unwrap()
            .unwrap();
        assert!(!app.board_detached);
        app.serve(&mut run, 4, "rate", &["25"]).unwrap().unwrap();
        assert!((app.rate_mhz - 25.0).abs() < 1e-9);
        app.serve(&mut run, 5, "run", &[]).unwrap().unwrap();
        assert!(app.running);
        app.serve(&mut run, 6, "pause", &[]).unwrap().unwrap();
        assert!(!app.running);
        let snap = app.serve(&mut run, 7, "state_get", &[]).unwrap().unwrap();
        assert_eq!(snap.len(), 1);
        assert!(snap[0].contains("signals"), "{}", snap[0]);
        app.serve(&mut run, 8, "state_set", &[&snap[0]])
            .unwrap()
            .unwrap();
        app.serve(&mut run, 9, "select", &["q[1]"])
            .unwrap()
            .unwrap();
        assert_eq!(app.sel_name, "q[1]");
        assert!(app.selected.as_ref().is_some_and(|l| l.w == 1));
        // run_to defers like step: pending half-cycles cover the remaining time
        assert!(app.serve(&mut run, 10, "run_to", &["20ns"]).is_none());
        assert!(run.pending.is_some_and(|(_, n)| n > 0));
        run.pending = None;
        run.child.wait().unwrap();
    }

    #[test]
    fn a_script_asks_the_app_which_pins_are_resets() {
        let design = parser::Parser::new(
            lexer::tokenize(
                "module top(input clk, input nrst, input por_rst_n, input burst_mode); endmodule",
            ),
            "rst.sv",
        )
        .parse_design();
        let mut app = App::blank();
        app.sim = Sim::new(design);
        app.sim.build("top");
        let (_tx, rx) = channel();
        let mut run = PyRun {
            child: Command::new("true").spawn().unwrap(),
            stdin: None,
            rx,
            out_eof: false,
            err_eof: false,
            pending: None,
            passed: 0,
            failed: 0,
            started: Instant::now(),
            script: String::new(),
        };
        assert_eq!(
            app.serve(&mut run, 1, "reset_pins", &[]).unwrap().unwrap(),
            vec!["nrst:low", "por_rst_n:low"],
            "`burst_mode` contains the letters, and is not a reset"
        );
        run.child.wait().unwrap();
    }

    // --- structural Python syntax checking (the diag::Checker example) ------

    #[test]
    fn python_syntax_finds_the_three_mistakes_a_editor_hides() {
        let d = syntax("def wait(clk)\n  pass\n");
        assert!(
            d.iter().any(|x| x.line == 1 && x.msg.contains("':'")),
            "block header without a colon: {d:?}"
        );
        let d = syntax("x = foo(a, b\n");
        assert!(
            d.iter().any(|x| x.line == 1 && x.msg.contains('(')),
            "bracket never closed: {d:?}"
        );
        let d = syntax("msg = 'run it\n");
        assert!(
            d.iter().any(|x| x.line == 1 && x.msg.contains("string")),
            "quote never closed: {d:?}"
        );
    }

    #[test]
    fn python_syntax_blames_the_line_that_can_be_fixed() {
        // an opener three lines up is where the user types the missing ')'
        let d = syntax("tb.set(\n  \"a\",\n  1,\n");
        assert_eq!(d.len(), 1, "{d:?}");
        assert_eq!(d[0].line, 1, "{d:?}");
        // a bracket closed by the wrong partner names both, on the line that did
        // it — and leaves the outer bracket to report itself as unclosed
        let d = syntax("x = foo(a, [b, c)\n");
        assert!(
            d.iter()
                .any(|x| x.line == 1 && x.msg.contains('[') && x.msg.contains(')')),
            "{d:?}"
        );
        // a stray closer, with nothing open
        let d = syntax("x = 1)\n");
        assert!(
            d.iter()
                .any(|x| x.msg.contains('\'') && x.msg.contains("nothing")),
            "{d:?}"
        );
        // a colon missing from a header whose arguments span lines: the header line
        let d = syntax("def f(a,\n  b)\n  pass\n");
        assert_eq!(d[0].line, 1, "{d:?}");
    }

    #[test]
    fn python_syntax_stays_quiet_on_a_testbench_that_is_fine() {
        let src = "\
from svboard import TB

tb = TB()

@tb.task
def drive(a, b):
    \"\"\"Set inputs and step. Usage: run it ( with a stray quote ' inside.\"\"\"
    tb.set(\"a\", a)
    tb.step(2)
    return tb.get(\"out[3:0]\")  # a colon and brackets in a comment and a string

if tb.top == \"dut\":
    for i in range(
        3,
    ):
        print({\"i\": i, \"s\": \"text with ) } brackets\"})
value = (1 if drive(1, 2)
         else 0)
total = 1 + \\
        2
";
        assert_eq!(syntax(src), vec![], "{:#?}", syntax(src));
    }

    #[test]
    fn python_syntax_reports_at_most_one_problem_per_line() {
        let d = syntax("def a()\ndef b()\n");
        assert_eq!(d.len(), 2, "{d:?}");
    }
}
