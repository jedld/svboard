//! An embedded OS terminal (VS Code "integrated terminal") with tab support.
//!
//! Each [`TermTab`] runs a real login shell inside a pseudo-terminal
//! ([`portable_pty`]) and renders it into an egui surface. Raw output bytes
//! are pumped from a reader thread through an [`vte::Parser`] into a
//! [`Screen`] — a grid of styled cells with a cursor — which the UI paints as
//! monospace text. Typed characters and editor-style key chords are encoded
//! back into PTY bytes.
//!
//! The emulator is a pragmatic, genuinely interactive ANSI/VT subset: it
//! covers what a shell, `ls --color`, `git`, `less`/`top` (alternate screen +
//! cursor addressing) and readline line-editing need. Pure pieces ([`Screen`],
//! key encoding, the SGR color map) are unit-tested apart from the PTY plumbing.

use eframe::egui::{self, Color32, FontId, Key, Modifiers, Pos2, Rect, Stroke, Vec2};
use portable_pty::{CommandBuilder, PtySize, native_pty_system};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};
use vte::{Params, Parser, Perform};

use crate::theme::Theme;

/// A single terminal cell: one grapheme plus resolved colors and attributes.
#[derive(Clone, Copy, PartialEq)]
pub struct Cell {
    pub ch: char,
    pub fg: Color32,
    pub bg: Color32,
    pub bold: bool,
    pub inverse: bool,
    pub underline: bool,
}

/// Default (SGR-reset) foreground / background.
pub const DEFAULT_FG: Color32 = Color32::from_rgb(0xd4, 0xd4, 0xd4);
pub const DEFAULT_BG: Color32 = Color32::from_rgb(0x1e, 0x1e, 0x1e);

impl Cell {
    fn blank() -> Cell {
        Cell {
            ch: ' ',
            fg: DEFAULT_FG,
            bg: DEFAULT_BG,
            bold: false,
            inverse: false,
            underline: false,
        }
    }
}

/// Map an ANSI color index (0..=255: 16 base + 6×6×6 cube + grey ramp) to an
/// egui color. `bright` picks the +8 variants for the first 8 indices.
pub fn ansi_color(idx: u8, bright: bool) -> Color32 {
    let base: [[u8; 3]; 8] = [
        [0x00, 0x00, 0x00],
        [0xcd, 0x31, 0x31],
        [0x0e, 0x8b, 0x3e],
        [0xd0, 0x8b, 0x00],
        [0x1e, 0x6c, 0xe0],
        [0xb0, 0x2b, 0xb0],
        [0x1f, 0x9e, 0xa8],
        [0xd3, 0xd3, 0xd3],
    ];
    if idx < 8 {
        let c = base[idx as usize];
        if bright {
            Color32::from_rgb(c[0].max(0x7f), c[1].max(0x7f), c[2].max(0x7f))
        } else {
            Color32::from_rgb(c[0], c[1], c[2])
        }
    } else if idx < 16 {
        let c = base[(idx - 8) as usize];
        Color32::from_rgb(c[0].max(0x80), c[1].max(0x80), c[2].max(0x80))
    } else if idx < 232 {
        let i = idx - 16;
        let conv = |v: u8| if v == 0 { 0u8 } else { 55 + v * 40 };
        Color32::from_rgb(conv((i / 36) % 6), conv((i / 6) % 6), conv(i % 6))
    } else {
        let v = 8 + (idx - 232) * 10;
        Color32::from_rgb(v, v, v)
    }
}

/// A resizable text screen driven by the [`vte`] parser: the emulator state.
pub struct Screen {
    pub rows: usize,
    pub cols: usize,
    grid: Vec<Vec<Cell>>,
    pub cr: usize, // cursor row (0-based)
    pub cc: usize, // cursor column
    saved: (usize, usize),
    top: usize, // scroll-region top (inclusive)
    bot: usize, // scroll-region bottom (inclusive)
    // current pen attributes
    fg: Color32,
    bg: Color32,
    bold: bool,
    inverse: bool,
    underline: bool,
    alt: bool,
    main_backup: Option<Vec<Vec<Cell>>>,
    pub title: Option<String>,
}

impl Screen {
    pub fn new(rows: u16, cols: u16) -> Screen {
        let rows = rows.max(1) as usize;
        let cols = cols.max(1) as usize;
        Screen {
            rows,
            cols,
            grid: vec![vec![Cell::blank(); cols]; rows],
            cr: 0,
            cc: 0,
            saved: (0, 0),
            top: 0,
            bot: rows - 1,
            fg: DEFAULT_FG,
            bg: DEFAULT_BG,
            bold: false,
            inverse: false,
            underline: false,
            alt: false,
            main_backup: None,
            title: None,
        }
    }

    pub fn cell(&self, r: usize, c: usize) -> Cell {
        self.grid[r.min(self.rows - 1)][c.min(self.cols - 1)]
    }

    /// Snapshot a visible row's text, right-trimmed (used by tests + future
    /// copy-selection).
    #[cfg(test)]
    pub fn row_text(&self, r: usize) -> String {
        self.grid[r.min(self.rows - 1)]
            .iter()
            .map(|c| c.ch)
            .collect::<String>()
            .trim_end()
            .to_string()
    }

    /// Apply a raw output chunk from the PTY through the vte parser.
    pub fn feed(&mut self, parser: &mut Parser, bytes: &[u8]) {
        for b in bytes {
            parser.advance(self, &[*b]);
        }
    }

    fn resize(&mut self, rows: u16, cols: u16) {
        let (nr, nc) = (rows.max(1) as usize, cols.max(1) as usize);
        let mut g = vec![vec![Cell::blank(); nc]; nr];
        for (gr, sr) in g.iter_mut().zip(self.grid.iter()) {
            for (gcell, scell) in gr.iter_mut().zip(sr.iter()) {
                *gcell = *scell;
            }
        }
        self.grid = g;
        self.rows = nr;
        self.cols = nc;
        self.top = 0;
        self.bot = nr - 1;
        self.cr = self.cr.min(nr - 1);
        self.cc = self.cc.min(nc - 1);
    }

    fn clamp_cursor(&mut self) {
        self.cr = self.cr.clamp(0, self.rows - 1);
        self.cc = self.cc.clamp(0, self.cols - 1);
    }

    fn scroll_up(&mut self, n: usize) {
        let (t, b) = (self.top, self.bot);
        for _ in 0..n.min(b - t + 1) {
            self.grid.remove(t);
            self.grid.insert(b, vec![Cell::blank(); self.cols]);
        }
    }

    fn scroll_down(&mut self, n: usize) {
        let (t, b) = (self.top, self.bot);
        for _ in 0..n.min(b - t + 1) {
            self.grid.remove(b);
            self.grid.insert(t, vec![Cell::blank(); self.cols]);
        }
    }

    fn linefeed(&mut self) {
        if self.cr == self.bot {
            self.scroll_up(1);
        } else {
            self.cr += 1;
        }
    }

    fn put(&mut self, c: char) {
        if self.cc >= self.cols {
            self.cc = 0;
            self.linefeed();
        }
        self.grid[self.cr][self.cc] = Cell {
            ch: c,
            fg: self.fg,
            bg: self.bg,
            bold: self.bold,
            inverse: self.inverse,
            underline: self.underline,
        };
        self.cc += 1;
    }

    fn erase_display(&mut self, mode: u16) {
        match mode {
            0 => {
                for c in self.cc..self.cols {
                    self.grid[self.cr][c] = Cell::blank();
                }
                for r in self.cr + 1..self.rows {
                    self.grid[r] = vec![Cell::blank(); self.cols];
                }
            }
            1 => {
                for r in 0..self.cr {
                    self.grid[r] = vec![Cell::blank(); self.cols];
                }
                for c in 0..=self.cc.min(self.cols - 1) {
                    self.grid[self.cr][c] = Cell::blank();
                }
            }
            _ => self.grid = vec![vec![Cell::blank(); self.cols]; self.rows],
        }
    }

    fn erase_line(&mut self, mode: u16) {
        match mode {
            0 => self.grid[self.cr][self.cc..].fill(Cell::blank()),
            1 => {
                let end = self.cc.min(self.cols - 1);
                self.grid[self.cr][..=end].fill(Cell::blank());
            }
            _ => self.grid[self.cr].fill(Cell::blank()),
        }
    }

    fn enter_alt(&mut self) {
        if self.alt {
            return;
        }
        self.main_backup = Some(std::mem::replace(
            &mut self.grid,
            vec![vec![Cell::blank(); self.cols]; self.rows],
        ));
        self.alt = true;
        // xterm: switching to the alt screen also homes the cursor.
        self.cr = 0;
        self.cc = 0;
    }

    fn leave_alt(&mut self) {
        if let Some(main) = self.main_backup.take() {
            self.grid = main;
        }
        self.alt = false;
    }

    /// SGR (colors/bold/inverse/underline) handling for a CSI `m` sequence.
    fn sgr(&mut self, params: &Params) {
        let flat: Vec<u16> = params.iter().flat_map(|s| s.iter().copied()).collect();
        let flat = if flat.is_empty() { vec![0] } else { flat };
        let mut i = 0;
        while i < flat.len() {
            match flat[i] {
                0 => {
                    self.fg = DEFAULT_FG;
                    self.bg = DEFAULT_BG;
                    self.bold = false;
                    self.inverse = false;
                    self.underline = false;
                }
                1 => self.bold = true,
                4 => self.underline = true,
                7 => self.inverse = true,
                22 => self.bold = false,
                24 => self.underline = false,
                27 => self.inverse = false,
                n @ 30..=37 => self.fg = ansi_color((n - 30) as u8, false),
                n @ 90..=97 => self.fg = ansi_color((n - 90) as u8, true),
                n @ 40..=47 => self.bg = ansi_color((n - 40) as u8, false),
                n @ 100..=107 => self.bg = ansi_color((n - 100) as u8, true),
                38 => {
                    if let Some(c) = extended(&flat, i) {
                        self.fg = c;
                    }
                    i = color_skip(&flat, i);
                }
                48 => {
                    if let Some(c) = extended(&flat, i) {
                        self.bg = c;
                    }
                    i = color_skip(&flat, i);
                }
                _ => {}
            }
            i += 1;
        }
    }
}

/// Parse the color following `params[i]==38/48`: `;5;n` or `;2;r;g;b`.
fn extended(params: &[u16], i: usize) -> Option<Color32> {
    match *params.get(i + 1)? {
        5 => params.get(i + 2).map(|&n| ansi_color(n as u8, false)),
        2 => Some(Color32::from_rgb(
            *params.get(i + 2)? as u8,
            *params.get(i + 3)? as u8,
            *params.get(i + 4)? as u8,
        )),
        _ => None,
    }
}

fn color_skip(params: &[u16], i: usize) -> usize {
    match params.get(i + 1) {
        Some(5) => i + 2,
        Some(2) => i + 4,
        _ => i,
    }
}

impl Perform for Screen {
    fn print(&mut self, c: char) {
        self.put(c);
    }

    fn execute(&mut self, byte: u8) {
        match byte {
            0x08 => self.cc = self.cc.saturating_sub(1), // backspace
            0x09 => {
                let next = (self.cc / 8 + 1) * 8; // tab stop
                self.cc = next.min(self.cols - 1);
            }
            0x0a..=0x0c => self.linefeed(), // LF/VT/FF
            0x0d => self.cc = 0,            // CR
            0x07 => {}                      // BEL
            _ => {}
        }
    }

    fn csi_dispatch(&mut self, params: &Params, intermediates: &[u8], _ignore: bool, action: char) {
        // 1-based positional helper; default 1.
        let p = |i: usize| {
            params
                .iter()
                .nth(i)
                .and_then(|s| s.first())
                .copied()
                .unwrap_or(1)
                .max(1) as usize
        };
        // raw first param (default 0) for erase modes / flags.
        let raw0 = params
            .iter()
            .next()
            .and_then(|s| s.first())
            .copied()
            .unwrap_or(0);
        let private = intermediates.first() == Some(&b'?');
        match action {
            'A' => self.cr = self.cr.saturating_sub(p(0)),
            'B' => self.cr = (self.cr + p(0)).min(self.rows - 1),
            'C' => self.cc = (self.cc + p(0)).min(self.cols - 1),
            'D' => self.cc = self.cc.saturating_sub(p(0)),
            'E' => {
                self.cc = 0;
                self.cr = (self.cr + p(0)).min(self.rows - 1);
            }
            'F' => {
                self.cc = 0;
                self.cr = self.cr.saturating_sub(p(0));
            }
            'G' | '`' => self.cc = (p(0) - 1).min(self.cols - 1),
            'd' => self.cr = (p(0) - 1).min(self.rows - 1),
            'H' | 'f' => {
                self.cr = (p(0) - 1).min(self.rows - 1);
                self.cc = (p(1) - 1).min(self.cols - 1);
            }
            'J' => self.erase_display(raw0),
            'K' => self.erase_line(raw0),
            'L' => {
                for _ in 0..p(0) {
                    self.grid.remove(self.cr);
                    self.grid.insert(self.bot, vec![Cell::blank(); self.cols]);
                }
            }
            'M' => {
                for _ in 0..p(0) {
                    self.grid.remove(self.bot);
                    self.grid.insert(self.cr, vec![Cell::blank(); self.cols]);
                }
            }
            'P' => {
                // delete chars at cursor
                let n = p(0);
                let row = &mut self.grid[self.cr];
                for c in self.cc..self.cols {
                    row[c] = row.get(c + n).copied().unwrap_or(Cell::blank());
                }
            }
            '@' => {
                // insert blank chars at cursor
                let n = p(0);
                let row = &mut self.grid[self.cr];
                for c in (self.cc..self.cols).rev() {
                    row[c] = row
                        .get(c.saturating_sub(n))
                        .copied()
                        .unwrap_or(Cell::blank());
                }
            }
            'S' => self.scroll_up(p(0)),
            'T' => self.scroll_down(p(0)),
            'r' => {
                let t = p(0) - 1;
                let b = params
                    .iter()
                    .nth(1)
                    .and_then(|s| s.first())
                    .copied()
                    .unwrap_or(self.rows as u16) as usize
                    - 1;
                self.top = t.min(self.rows - 1);
                self.bot = b.min(self.rows - 1);
                self.cr = 0;
                self.cc = 0;
            }
            'm' => self.sgr(params),
            'h' if private => {
                if matches!(raw0, 1049 | 47 | 1047) {
                    self.enter_alt();
                }
            }
            'l' if private => {
                if matches!(raw0, 1049 | 47 | 1047) {
                    self.leave_alt();
                }
            }
            _ => {}
        }
    }

    fn esc_dispatch(&mut self, intermediates: &[u8], _ignore: bool, byte: u8) {
        match (intermediates.first(), byte) {
            (None, b'7') => self.saved = (self.cr, self.cc),
            (None, b'8') => {
                self.cr = self.saved.0;
                self.cc = self.saved.1;
                self.clamp_cursor();
            }
            (None, b'M') => {
                // reverse index: at top scroll down, else cursor up
                if self.cr == self.top {
                    self.scroll_down(1);
                } else {
                    self.cr = self.cr.saturating_sub(1);
                }
            }
            (None, b'D') => self.linefeed(), // index
            _ => {}
        }
    }

    fn osc_dispatch(&mut self, params: &[&[u8]], _bell: bool) {
        // OSC 0/1/2 set a title surfaced on the tab.
        if params.len() == 2 && matches!(params[0], b"0" | b"1" | b"2") {
            self.title = Some(String::from_utf8_lossy(params[1]).to_string());
        }
    }
}

// ---------------------------------------------------------------------------
// Keyboard: turn egui input into PTY bytes.
// ---------------------------------------------------------------------------

/// Translate a non-text key press into the bytes a terminal would send.
/// `None` ⇒ the key has no terminal meaning here (text keys arrive separately).
pub fn key_bytes(key: Key, m: Modifiers) -> Option<Vec<u8>> {
    // Ctrl is the signal on every platform (Linux/Windows mirror it into
    // `command`; Mac Cmd sets only `command`, so Ctrl combos never hit this).
    if m.ctrl {
        let c = match key {
            Key::Space => 0x00,
            Key::A => 0x01,
            Key::B => 0x02,
            Key::C => 0x03,
            Key::D => 0x04,
            Key::E => 0x05,
            Key::F => 0x06,
            Key::G => 0x07,
            Key::H => 0x08,
            Key::I => 0x09,
            Key::J => 0x0a,
            Key::K => 0x0b,
            Key::L => 0x0c,
            Key::M => 0x0d,
            Key::N => 0x0e,
            Key::O => 0x0f,
            Key::P => 0x10,
            Key::Q => 0x11,
            Key::R => 0x12,
            Key::S => 0x13,
            Key::T => 0x14,
            Key::U => 0x15,
            Key::V => 0x16,
            Key::W => 0x17,
            Key::X => 0x18,
            Key::Y => 0x19,
            Key::Z => 0x1a,
            Key::OpenBracket => 0x1b,
            _ => return None,
        };
        return Some(vec![c]);
    }
    let esc = |s: &str| Some(s.as_bytes().to_vec());
    match key {
        Key::Enter => Some(vec![0x0d]),
        Key::Backspace => Some(vec![0x7f]),
        Key::Tab => Some(vec![0x09]),
        Key::Escape => Some(vec![0x1b]),
        Key::ArrowUp => esc("\x1b[A"),
        Key::ArrowDown => esc("\x1b[B"),
        Key::ArrowRight => esc("\x1b[C"),
        Key::ArrowLeft => esc("\x1b[D"),
        Key::Home => esc("\x1b[H"),
        Key::End => esc("\x1b[F"),
        Key::Insert => esc("\x1b[2~"),
        Key::Delete => esc("\x1b[3~"),
        Key::PageUp => esc("\x1b[5~"),
        Key::PageDown => esc("\x1b[6~"),
        _ => None,
    }
}

/// The shell to spawn: `$SHELL`, else `/bin/sh`.
pub fn default_shell() -> String {
    std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into())
}

// ---------------------------------------------------------------------------
// PTY-backed tab
// ---------------------------------------------------------------------------

/// One terminal tab: a shell in a PTY plus its emulator screen.
pub struct TermTab {
    pub title: String,
    cwd: PathBuf,
    writer: Box<dyn Write + Send>,
    rx: Receiver<Vec<u8>>,
    child: Box<dyn portable_pty::Child + Send + Sync>,
    killer: Box<dyn portable_pty::ChildKiller + Send + Sync>,
    master: Box<dyn portable_pty::MasterPty + Send>,
    parser: Parser,
    pub screen: Screen,
    pub dead: bool,
    rows: u16,
    cols: u16,
}

impl TermTab {
    /// Spawn `shell` (or the default) in `cwd` inside a 24×80 PTY.
    pub fn new(cwd: PathBuf, shell: Option<&str>) -> Result<TermTab, String> {
        let pair = native_pty_system()
            .openpty(PtySize {
                rows: 24,
                cols: 80,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| format!("cannot open pty: {e}"))?;
        let program = shell.map(|s| s.to_string()).unwrap_or_else(default_shell);
        let mut cmd = CommandBuilder::new(&program);
        cmd.cwd(&cwd);
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        cmd.env(
            "LANG",
            std::env::var("LANG").unwrap_or_else(|_| "C.UTF-8".into()),
        );
        // Login shell (loads PS1/aliases) like VS Code, for POSIX shells.
        if std::path::Path::new(&program)
            .file_name()
            .is_some_and(|f| f.to_string_lossy().ends_with("sh"))
        {
            cmd.arg("-l");
        }
        let child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|e| format!("cannot spawn {program}: {e}"))?;
        let killer = child.clone_killer();
        let mut reader = pair
            .master
            .try_clone_reader()
            .map_err(|e| format!("reader: {e}"))?;
        let writer = pair
            .master
            .take_writer()
            .map_err(|e| format!("writer: {e}"))?;
        let (tx, rx) = channel::<Vec<u8>>();
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 || tx.send(buf[..n].to_vec()).is_err() {
                    break;
                }
            }
        });
        Ok(TermTab {
            title: shell
                .map(|s| s.to_string())
                .unwrap_or_else(|| short_shell(&program)),
            cwd,
            writer,
            rx,
            child,
            killer,
            master: pair.master,
            parser: Parser::new(),
            screen: Screen::new(24, 80),
            dead: false,
            rows: 24,
            cols: 80,
        })
    }

    pub fn cwd(&self) -> &PathBuf {
        &self.cwd
    }

    /// Drain the reader thread into the emulator (bounded by `max_chunks`).
    pub fn pump(&mut self, max_chunks: usize) {
        for _ in 0..max_chunks {
            match self.rx.try_recv() {
                Ok(b) => self.screen.feed(&mut self.parser, &b),
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.dead = true;
                    break;
                }
            }
        }
        if !self.dead
            && let Ok(Some(_)) = self.child.try_wait()
        {
            self.dead = true;
        }
    }

    pub fn send_bytes(&mut self, b: &[u8]) {
        if self.dead {
            return;
        }
        let _ = self.writer.write_all(b);
        let _ = self.writer.flush();
    }

    /// Resize the PTY (and screen) to match the painted area.
    pub fn resize(&mut self, rows: u16, cols: u16) {
        let (rows, cols) = (rows.max(1), cols.max(1));
        if rows == self.rows && cols == self.cols {
            return;
        }
        self.rows = rows;
        self.cols = cols;
        let _ = self.master.resize(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        });
        self.screen.resize(rows, cols);
    }

    pub fn kill(&mut self) {
        let _ = self.killer.kill();
    }
}

fn short_shell(prog: &str) -> String {
    std::path::Path::new(prog)
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| prog.to_string())
}

// ---------------------------------------------------------------------------
// Tab book: the collection of terminal tabs (VS Code terminal group).
// ---------------------------------------------------------------------------

/// The set of open terminal tabs plus the active index, mirroring VS Code's
/// terminal tab strip.
pub struct Book {
    pub tabs: Vec<TermTab>,
    pub active: usize,
    seq: u32,
}

impl Book {
    pub fn new() -> Book {
        Book {
            tabs: Vec::new(),
            active: 0,
            seq: 0,
        }
    }

    /// Spawn a new tab in `cwd`, make it active, and return a handle to it.
    pub fn open(&mut self, cwd: std::path::PathBuf, shell: Option<&str>) -> Result<usize, String> {
        let t = TermTab::new(cwd, shell)?;
        self.seq += 1;
        self.tabs.push(t);
        self.active = self.tabs.len() - 1;
        Ok(self.active)
    }

    pub fn close(&mut self, i: usize) {
        if i < self.tabs.len() {
            self.tabs[i].kill();
            self.tabs.remove(i);
            self.active = self.active.min(self.tabs.len().saturating_sub(1));
        }
    }

    /// Pump every tab (bounded), so background tabs keep ingesting output.
    pub fn pump(&mut self, budget: usize) -> bool {
        let mut busy = false;
        for t in &mut self.tabs {
            if !t.dead {
                t.pump(budget);
                busy = true;
            }
        }
        busy
    }

    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }
}

// ---------------------------------------------------------------------------
// Painting + interaction (the egui surface)
// ---------------------------------------------------------------------------

/// Measure monospace cell size, matching the editor's font metrics: layout a
/// 10-glyph sample, then divide its width by 10 and take its height as the row.
fn cell_metrics(ctx: &egui::Context, size: f32) -> Vec2 {
    let job = {
        let mut j = egui::text::LayoutJob::default();
        j.append(
            "MMMMMMMMMM",
            0.0,
            egui::text::TextFormat::simple(FontId::monospace(size), Color32::WHITE),
        );
        j
    };
    let galley = ctx.fonts_mut(|f| f.layout_job(job));
    Vec2::new((galley.size().x / 10.0).max(1.0), galley.size().y.max(1.0))
}

/// Paint the screen grid and handle keyboard input. Returns true if the
/// terminal holds keyboard focus.
pub fn paint(ui: &mut egui::Ui, th: &Theme, tab: &mut TermTab, font_size: f32) -> bool {
    let cell = cell_metrics(ui.ctx(), font_size);
    let avail_w = ui.available_width();
    let avail_h = ui.available_height();
    let cols = ((avail_w / cell.x).floor() as u16).max(1);
    let rows = ((avail_h / cell.y).floor() as u16).max(1);
    tab.resize(rows, cols);

    // Allocate the drawing surface; a click focuses the terminal.
    let want = Vec2::new(avail_w, (cell.y * rows as f32).max(cell.y));
    let (resp, p) = ui.allocate_painter(want, egui::Sense::click());
    if resp.clicked() {
        resp.request_focus();
    }
    let focused = ui.ctx().memory(|m| m.has_focus(resp.id));

    let origin = resp.rect.min;
    let bg = th.editor;
    p.rect_filled(resp.rect, 0.0, bg);

    let font = FontId::monospace(font_size);
    for r in 0..tab.screen.rows {
        let y = origin.y + r as f32 * cell.y;
        for c in 0..tab.screen.cols {
            let cl = tab.screen.cell(r, c);
            let x = origin.x + c as f32 * cell.x;
            let cell_rect = Rect::from_min_size(Pos2::new(x, y), cell);
            if cl.inverse {
                p.rect_filled(cell_rect, 0.0, cl.fg);
            } else if cl.bg != DEFAULT_BG {
                p.rect_filled(cell_rect, 0.0, cl.bg);
            }
            if cl.ch != ' ' {
                let fg = if cl.inverse { bg } else { cl.fg };
                p.text(
                    Pos2::new(x, y),
                    egui::Align2::LEFT_TOP,
                    cl.ch,
                    font.clone(),
                    fg,
                );
            }
        }
    }
    // underline pass
    for r in 0..tab.screen.rows {
        let y = origin.y + r as f32 * cell.y + cell.y - 1.5;
        let mut c = 0;
        while c < tab.screen.cols {
            if tab.screen.cell(r, c).underline {
                let x0 = origin.x + c as f32 * cell.x;
                while c < tab.screen.cols && tab.screen.cell(r, c).underline {
                    c += 1;
                }
                p.line_segment(
                    [Pos2::new(x0, y), Pos2::new(origin.x + c as f32 * cell.x, y)],
                    Stroke::new(1.0, th.text),
                );
            } else {
                c += 1;
            }
        }
    }
    // cursor
    if !tab.dead {
        let cpos = Pos2::new(
            origin.x + tab.screen.cc as f32 * cell.x,
            origin.y + tab.screen.cr as f32 * cell.y,
        );
        let cell_rect = Rect::from_min_size(cpos, cell);
        if !focused {
            // A steady hollow box: the cursor is *there*, but this is not where keys go.
            p.rect_stroke(
                cell_rect,
                0.0,
                Stroke::new(1.0, th.accent),
                egui::StrokeKind::Middle,
            );
        } else if cursor_shown(ui.input(|i| i.time)) {
            // A blinking block, and the character under it re-drawn in the paper colour so
            // a cursor sitting on a letter does not swallow it.
            p.rect_filled(cell_rect, 0.0, th.accent);
            let cl = tab.screen.cell(
                tab.screen.cr.min(tab.screen.rows - 1),
                tab.screen.cc.min(tab.screen.cols - 1),
            );
            if cl.ch != ' ' {
                p.text(cpos, egui::Align2::LEFT_TOP, cl.ch, font.clone(), bg);
            }
        }
    }

    if focused {
        // egui decides what Tab, the arrows and Escape mean for focus *before* the
        // app sees the events (it latches the move in its own `begin_pass`, and no
        // amount of consuming inside `capture_keys` undoes it): Tab would walk focus
        // to the next widget, Escape would surrender it, and the arrows would move
        // it spatially — so the shell never gets Tab for completion or ArrowUp for
        // history. A focused terminal must state that it owns those keys.
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(
                resp.id,
                egui::EventFilter {
                    tab: true,
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    escape: true,
                },
            )
        });
        capture_keys(ui.ctx(), tab);
    }
    focused
}

/// Whether the terminal cursor is up at this instant. A shell cursor blinks — that
/// pulse is what says "type here" — and a steady block reads as a selection instead.
/// The cadence is VS Code's: about half a second on, half off.
pub fn cursor_shown(now: f64) -> bool {
    let period = 1.06;
    (now.rem_euclid(period)) < period / 2.0
}

/// Consume keyboard events from egui and forward them to the PTY so a focused
/// terminal wins keys before shortcuts / the code editor can grab them.
fn capture_keys(ctx: &egui::Context, tab: &mut TermTab) {
    let mut out: Vec<u8> = Vec::new();
    ctx.input_mut(|i| {
        for ev in &mut i.events {
            match ev {
                egui::Event::Text(t) => {
                    out.extend(t.bytes());
                    *ev = egui::Event::Text(String::new());
                }
                egui::Event::Paste(s) => {
                    out.extend(std::mem::take(s).bytes());
                    *ev = egui::Event::Paste(String::new());
                }
                egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } => {
                    if let Some(b) = key_bytes(*key, *modifiers) {
                        out.extend(b);
                        *ev = egui::Event::Key {
                            key: *key,
                            physical_key: None,
                            pressed: false,
                            repeat: false,
                            modifiers: *modifiers,
                        };
                    }
                }
                _ => {}
            }
        }
    });
    if !out.is_empty() {
        tab.send_bytes(&out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(s: &mut Screen, b: &str) {
        let mut p = Parser::new();
        s.feed(&mut p, b.as_bytes());
    }

    #[test]
    fn prints_text() {
        let mut s = Screen::new(3, 10);
        feed(&mut s, "hello");
        assert_eq!(s.row_text(0), "hello");
        assert_eq!(s.cc, 5);
    }

    #[test]
    fn crlf_wraps_and_newlines() {
        let mut s = Screen::new(3, 5);
        feed(&mut s, "abcde");
        feed(&mut s, "f");
        assert_eq!(s.row_text(0), "abcde");
        assert_eq!(s.row_text(1), "f");
    }

    #[test]
    fn erase_line_at_position() {
        let mut s = Screen::new(3, 6);
        feed(&mut s, "abc\ndef");
        feed(&mut s, "\x1b[1;2H\x1b[K"); // row0 col1, erase to EOL
        assert_eq!(s.row_text(0), "a");
    }

    #[test]
    fn cursor_positioning() {
        let mut s = Screen::new(4, 8);
        feed(&mut s, "\x1b[3;4H");
        assert_eq!((s.cr, s.cc), (2, 3));
        feed(&mut s, "\x1b[A\x1b[C");
        assert_eq!((s.cr, s.cc), (1, 4));
        feed(&mut s, "\x1b[H");
        assert_eq!((s.cr, s.cc), (0, 0));
    }

    #[test]
    fn sgr_colors_and_bold() {
        let mut s = Screen::new(2, 8);
        feed(&mut s, "\x1b[1;31mR\x1b[0m plain");
        let c0 = s.cell(0, 0);
        assert!(c0.bold);
        assert_eq!(c0.fg, ansi_color(1, false));
        assert!(!s.cell(0, 3).bold); // ' p' after reset, col 3
    }

    #[test]
    fn truecolor_sgr() {
        let mut s = Screen::new(1, 4);
        feed(&mut s, "\x1b[38;2;10;20;30mX");
        assert_eq!(s.cell(0, 0).fg, Color32::from_rgb(10, 20, 30));
    }

    #[test]
    fn alternate_screen_swaps_back() {
        let mut s = Screen::new(3, 5);
        feed(&mut s, "main");
        feed(&mut s, "\x1b[?1049h");
        feed(&mut s, "alt!");
        assert_eq!(s.row_text(0), "alt!");
        feed(&mut s, "\x1b[?1049l");
        assert_eq!(s.row_text(0), "main");
    }

    #[test]
    fn osc_title() {
        let mut s = Screen::new(2, 8);
        feed(&mut s, "\x1b]2;my title\x07");
        assert_eq!(s.title.as_deref(), Some("my title"));
    }

    #[test]
    fn ansi_palette_distinct() {
        assert_ne!(ansi_color(1, false), ansi_color(2, false));
        assert_ne!(ansi_color(1, false), ansi_color(1, true));
        assert_ne!(ansi_color(40, false), ansi_color(232, false));
    }

    #[test]
    fn key_encoding_matches_vt100() {
        assert_eq!(key_bytes(Key::Enter, Modifiers::NONE), Some(vec![0x0d]));
        assert_eq!(
            key_bytes(Key::ArrowUp, Modifiers::NONE),
            Some(b"\x1b[A".to_vec())
        );
        assert_eq!(key_bytes(Key::C, Modifiers::COMMAND), None);
        assert_eq!(key_bytes(Key::C, Modifiers::CTRL), Some(vec![3]));
        assert_eq!(key_bytes(Key::Space, Modifiers::NONE), None); // text event
    }

    #[test]
    fn resize_preserves_content() {
        let mut s = Screen::new(3, 5);
        feed(&mut s, "abc");
        s.resize(4, 6);
        assert_eq!(s.row_text(0), "abc");
        assert_eq!(s.rows, 4);
    }

    #[test]
    fn shell_spawns_and_echoes() {
        let cwd = std::env::temp_dir();
        let mut t = TermTab::new(cwd.clone(), Some("/bin/sh")).expect("spawn sh");
        // give the login shell a moment, then drive it.
        std::thread::sleep(std::time::Duration::from_millis(400));
        t.pump(200);
        t.send_bytes(b"printf 'svb-%s\\n' ok\n");
        // poll for the marker in the rendered screen.
        let mut found = false;
        for _ in 0..40 {
            std::thread::sleep(std::time::Duration::from_millis(80));
            t.pump(400);
            let all: String = (0..t.screen.rows).map(|r| t.screen.row_text(r)).collect();
            if all.contains("svb-ok") {
                found = true;
                break;
            }
        }
        t.kill();
        assert!(found, "echo output not observed in terminal screen");
    }

    /// A terminal cursor pulses: it is the one moving thing that says "your keys land
    /// here". A block that never goes away reads as a selected character, which is how
    /// this cursor looked — a blue box, steady, indistinguishable from a highlight.
    #[test]
    fn the_cursor_of_a_focused_terminal_blinks() {
        let mut on = 0;
        let mut off = 0;
        let mut t = 0.0;
        while t < 4.3 {
            if cursor_shown(t) {
                on += 1;
            } else {
                off += 1;
            }
            t += 0.1;
        }
        assert!(
            on > 0 && off > 0,
            "the cursor is up and down, not one or the other"
        );
        // ...and it changes on a human scale, not per frame: a 100 ms sample of a second
        // sees both halves of the pulse.
        let secs = [0.0, 0.3, 0.6, 0.9, 1.2, 1.5];
        let seen: Vec<bool> = secs.iter().map(|s| cursor_shown(*s)).collect();
        assert!(
            seen.windows(2).any(|w| w[0] != w[1]),
            "sampling every 0.3 s of a blink should cross an edge: {seen:?}"
        );
    }

    /// egui moves keyboard focus on Tab (and arrows/Escape) and latches that
    /// decision in its own `begin_pass`, before `capture_keys` can see the event —
    /// consuming it later does not undo it. So the shell never saw the Tab that
    /// means completion: the panel just lost focus and the next keystrokes went
    /// elsewhere. A focused terminal has to state, up front, that it owns those
    /// keys (`set_focus_lock_filter`), and this test is the whole reason it does.
    #[test]
    fn a_focused_terminal_keeps_tab_arrows_and_escape() {
        use egui::{Context, Event, PointerButton, RawInput};
        let cwd = std::env::temp_dir();
        let mut tab = TermTab::new(cwd, Some("/bin/sh")).expect("spawn sh");
        let ctx = Context::default();
        let th = Theme::dark();
        // One frame of the real panel, with a second focusable widget above it:
        // without somewhere else to go, egui's focus-walk hides itself.
        let mut frame = |events: Vec<Event>| {
            let mut out = ctx.run_ui(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(640.0, 300.0))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    let _ = ui.button("somewhere else for focus to go");
                    super::paint(ui, &th, &mut tab, 12.0);
                },
            );
            out.textures_delta.clear();
        };
        let press = |p: Pos2, down: bool| Event::PointerButton {
            pos: p,
            button: PointerButton::Primary,
            pressed: down,
            modifiers: Modifiers::NONE,
        };
        let key = |k: Key| Event::Key {
            key: k,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        let spot = Pos2::new(320.0, 200.0); // inside the terminal, below the button
        frame(vec![]);
        frame(vec![Event::PointerMoved(spot), press(spot, true)]);
        frame(vec![Event::PointerMoved(spot), press(spot, false)]);
        // Let the window settle: egui applies a focus request the next frame, and
        // the lock filter is only claimed once the terminal has *held* focus for a
        // frame — a real click leaves a second of idle frames here, and this test
        // is about the steady state, not about a key pressed 16 ms after the click.
        frame(vec![]);
        frame(vec![]);
        frame(vec![]);
        let held = ctx
            .memory(|m| m.focused())
            .expect("the click focused the terminal");
        for k in [Key::Tab, Key::ArrowUp, Key::Escape] {
            frame(vec![key(k)]);
            frame(vec![]);
            assert_eq!(
                ctx.memory(|m| m.focused()),
                Some(held),
                "keys like {k:?} belong to the shell, not to egui's focus walk"
            );
        }
        tab.kill();
    }
}
