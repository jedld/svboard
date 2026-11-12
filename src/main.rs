// svboard — interactive SystemVerilog circuit-board visualizer & simulator.
mod about;
mod ast;
mod board;
mod capstone;
mod config;
mod diag;
mod dialogs;
mod editor;
#[cfg(test)]
mod example_parity;
mod export;
mod extensions;
mod files;
mod flow;
mod fold;
mod gap;
mod gates;
mod git;
mod index;
mod layout;
mod lexer;
mod logic4;
mod parity_harness;
mod parser;
mod preproc;
mod pytb;
mod search;
mod session;
mod sim;
mod source_resolve;
mod state;
mod stats;
mod svbuild;
mod term;
mod theme;
mod values;
mod vcd;
mod waves;

use eframe::egui;
use egui::{Color32, Context, Pos2, Rect, Sense, Stroke, Vec2};
use layout::{Layout, PALETTE, Params};
use logic4::Bit;
use sim::{Loc, Sim, Val};
use std::path::{Path, PathBuf};
use std::time::Instant;
use theme::{
    Icon, Theme, activity_button, header, icon_button, list_row_draggable, list_row_scroll,
};

/// Inline Explorer prompt: what the typed name will be used for.
#[derive(Clone, PartialEq)]
enum Entry {
    NewFile,
    NewFolder,
    Rename(std::path::PathBuf),
}

/// Direction a split divides its parent's space.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SplitDir {
    /// Side-by-side panes (VS Code "editorGroup.splitRight").
    Columns,
    /// Stacked panes (VS Code "editorGroup.splitDown").
    Rows,
}

/// A leaf pane: one editor group with its own tabs + editor state.
/// What the centre of the window holds. `Both` is the pair a person edits
/// together — the source and the picture the simulator draws of it — without
/// flipping between them to check an edit took.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
enum Center {
    /// the circuit board only
    #[default]
    Board,
    /// the editor panes only
    Source,
    /// editors on one side, the circuit board on the other, divider draggable
    Both,
}

impl Center {
    /// Are the editors on screen? (For the keyboard paths and session files that
    /// only ever had two states: source is up unless the board is the only thing
    /// shown.)
    fn shows_source(self) -> bool {
        !matches!(self, Center::Board)
    }

    /// The name a session file writes for this view.
    fn as_str(self) -> &'static str {
        match self {
            Center::Board => "board",
            Center::Source => "source",
            Center::Both => "both",
        }
    }

    /// ...and reads back.
    fn from_name(s: &str) -> Option<Center> {
        match s {
            "board" => Some(Center::Board),
            "source" => Some(Center::Source),
            "both" => Some(Center::Both),
            _ => None,
        }
    }

    /// The session's `viewSource` flag: the two-state view this enum came from.
    fn from_view_source(view_source: bool) -> Center {
        if view_source {
            Center::Source
        } else {
            Center::Board
        }
    }
}

struct Leaf {
    id: u32,
    tabs: Vec<String>,
    active_tab: Option<String>,
    editor: editor::EditorState,
}

impl Leaf {
    fn new(id: u32) -> Leaf {
        Leaf {
            id,
            tabs: Vec::new(),
            active_tab: None,
            editor: Default::default(),
        }
    }
}

/// A split container dividing its space between two child panes.
struct Group {
    id: u32,
    dir: SplitDir,
    /// Fraction (0..1) of the parent's cross-axis taken by `first`.
    split: f32,
    first: Box<Pane>,
    second: Box<Pane>,
}

/// A node in the editor-pane tree (VS Code "editor group").
enum Pane {
    Group(Group),
    Leaf(Leaf),
}

impl Pane {
    fn leaf(id: u32) -> Pane {
        Pane::Leaf(Leaf::new(id))
    }
    fn id(&self) -> u32 {
        match self {
            Pane::Group(g) => g.id,
            Pane::Leaf(l) => l.id,
        }
    }
    /// Leaf ids in VS Code order (leftmost/topmost first = depth-first, first-before-second).
    fn leaf_ids(&self, out: &mut Vec<u32>) {
        match self {
            Pane::Group(g) => {
                g.first.leaf_ids(out);
                g.second.leaf_ids(out);
            }
            Pane::Leaf(l) => out.push(l.id),
        }
    }
    fn find_leaf(&self, id: u32) -> Option<&Leaf> {
        match self {
            Pane::Leaf(l) if l.id == id => Some(l),
            Pane::Group(g) => g.first.find_leaf(id).or_else(|| g.second.find_leaf(id)),
            _ => None,
        }
    }
    /// id of the first leaf whose tabs contain `path` (any tab, active or not).
    fn leaf_id_for_tab(&self, path: &str) -> Option<u32> {
        match self {
            Pane::Leaf(l) => {
                if l.tabs.iter().any(|f| f == path) {
                    Some(l.id)
                } else {
                    None
                }
            }
            Pane::Group(g) => g
                .first
                .leaf_id_for_tab(path)
                .or_else(|| g.second.leaf_id_for_tab(path)),
        }
    }
    fn find_leaf_mut(&mut self, id: u32) -> Option<&mut Leaf> {
        match self {
            Pane::Leaf(l) if l.id == id => Some(l),
            Pane::Group(g) => g
                .first
                .find_leaf_mut(id)
                .or_else(|| g.second.find_leaf_mut(id)),
            _ => None,
        }
    }
    fn is_empty_leaf(&self) -> bool {
        matches!(self, Pane::Leaf(l) if l.tabs.is_empty())
    }
    fn for_each_leaf_mut(&mut self, f: &mut impl FnMut(&mut Leaf)) {
        match self {
            Pane::Group(g) => {
                g.first.for_each_leaf_mut(f);
                g.second.for_each_leaf_mut(f);
            }
            Pane::Leaf(l) => f(l),
        }
    }
    /// Width/height reserved for a draggable divider between panes.
    const DIV: f32 = 6.0;
    /// Recursively split `rect` into leaf rectangles and divider bands.
    fn collect_rects(
        &self,
        rect: Rect,
        leaves: &mut Vec<(u32, Rect)>,
        divs: &mut Vec<(u32, SplitDir, f32, f32, f32)>, // (group, dir, axis_start, axis_end, divider_center)
    ) {
        match self {
            Pane::Leaf(l) => leaves.push((l.id, rect)),
            Pane::Group(g) => {
                let f = g.split.clamp(0.12, 0.88);
                match g.dir {
                    SplitDir::Columns => {
                        let usable = (rect.width() - Pane::DIV).max(0.0);
                        let fx = rect.min.x + f * usable;
                        let r1 = Rect::from_min_max(rect.min, Pos2::new(fx, rect.max.y));
                        let r2 =
                            Rect::from_min_max(Pos2::new(fx + Pane::DIV, rect.min.y), rect.max);
                        g.first.collect_rects(r1, leaves, divs);
                        g.second.collect_rects(r2, leaves, divs);
                        divs.push((g.id, g.dir, rect.min.x, rect.max.x, fx + Pane::DIV * 0.5));
                    }
                    SplitDir::Rows => {
                        let usable = (rect.height() - Pane::DIV).max(0.0);
                        let fy = rect.min.y + f * usable;
                        let r1 = Rect::from_min_max(rect.min, Pos2::new(rect.max.x, fy));
                        let r2 =
                            Rect::from_min_max(Pos2::new(rect.min.x, fy + Pane::DIV), rect.max);
                        g.first.collect_rects(r1, leaves, divs);
                        g.second.collect_rects(r2, leaves, divs);
                        divs.push((g.id, g.dir, rect.min.y, rect.max.y, fy + Pane::DIV * 0.5));
                    }
                }
            }
        }
    }
    /// Set the split fraction of the group with `id`, in place.
    fn adjust_split(&mut self, id: u32, f: f32) {
        match self {
            Pane::Group(g) if g.id == id => g.split = f,
            Pane::Group(g) => {
                g.first.adjust_split(id, f);
                g.second.adjust_split(id, f);
            }
            Pane::Leaf(_) => {}
        }
    }
    /// Collapse empty groups so a pane tree never keeps a group whose children
    /// are all empty leaves.
    fn prune(&mut self) {
        if let Pane::Group(g) = self {
            g.first.prune();
            g.second.prune();
            let fe = g.first.is_empty_leaf();
            let se = g.second.is_empty_leaf();
            // Hoist the *actual surviving child* (preserving its tabs + editor
            // state), instead of recreating an empty leaf — otherwise closing
            // one pane's last tab would wipe the other pane too.
            let placeholder = || Box::new(Pane::Leaf(Leaf::new(0)));
            if fe && se {
                let first = std::mem::replace(&mut g.first, placeholder());
                *self = *first;
            } else if fe {
                let second = std::mem::replace(&mut g.second, placeholder());
                *self = *second;
            } else if se {
                let first = std::mem::replace(&mut g.first, placeholder());
                *self = *first;
            }
        }
    }
}

/// A design's independent simulation state. The foreground design lives in
/// `App`'s own fields; every other design is parked in one of these and keeps
/// stepping on its own clock while it is running.
struct SimSlot {
    key: String,
    stamp: Option<Vec<(std::path::PathBuf, std::time::SystemTime, u64)>>,
    sim: Sim,
    lay: Layout,
    files: Vec<String>,
    running: bool,
    rate_mhz: f64,
    acc: f64,
    selected: Option<Loc>,
    sel_name: String,
    watches: Vec<waves::Trace>,
    /// The panel of this tab was reading this VCD rather than the tab's own
    /// design; parked with the tab so a tab switch does not silently turn a
    /// file view back into a live one, or leave a file label over other rows.
    wave_file: Option<String>,
    wave_live: Vec<waves::Trace>,
    node_val: std::collections::HashMap<(usize, usize), String>,
    node_blink: std::collections::HashMap<(usize, usize), Instant>,
    focus: usize,
    path_chain: Vec<usize>,
    cam: Vec2,
    zoom: f32,
}

impl SimSlot {
    fn sample(&mut self) {
        waves::record_all(&self.sim, &mut self.watches, self.sim.time_ns());
    }

    /// Advance a background simulation by `dt` seconds of wall time.
    fn tick(&mut self, dt: f64) {
        if !self.running {
            return;
        }
        if let Err(message) = self.sim.set_clock_rate_mhz(self.rate_mhz) {
            self.sim.warnings.push(message);
            self.running = false;
            return;
        }
        self.acc += dt;
        let half = 0.5 / self.rate_mhz;
        let mut steps = 0;
        while self.acc >= half && steps < 50 {
            self.acc -= half;
            steps += 1;
            self.sim.step_half();
            self.sample();
        }
    }

    fn reset(&mut self) {
        self.sim.reset();
        self.running = false;
        self.acc = 0.0;
        for w in &mut self.watches {
            w.clear();
        }
        self.node_val.clear();
        self.node_blink.clear();
    }
}

/// Append an event to every watched signal whose value moved since the last
/// commit, and to no other. Two callers used to keep their own copy of this
/// loop (`App::sample_all` and `SimSlot::sample`), which is how a parked tab's
/// traces could drift away from what the panel assumes; both now go through
/// here, and neither stores anything for a value that did not change.
/// Probe every D flip-flop symbol on the drawn schematics and stamp the instant
/// its stored value last changed (counters, registers, blinky FFs). The canvas
/// flashes a ring around those symbols from that instant, so the blink always
/// coincides with the value changing instead of pulsing on a free-running clock.
fn detect_ff_changes(
    sim: &Sim,
    lay: &Layout,
    node_val: &mut std::collections::HashMap<(usize, usize), String>,
    node_blink: &mut std::collections::HashMap<(usize, usize), Instant>,
) {
    let mut changed: Vec<(usize, usize)> = Vec::new();
    for (&sid, net) in &lay.gates {
        for (ni, n) in net.nodes.iter().enumerate() {
            if n.kind != gates::Kind::Dff {
                continue;
            }
            let Some(lv) = gates::live_value(sim, sid, n) else {
                continue;
            };
            let key = (sid, ni);
            let prev = node_val.insert(key, lv.text.clone());
            if prev.is_some_and(|p| p != lv.text) {
                changed.push(key);
            }
        }
    }
    if changed.is_empty() {
        return;
    }
    let now = Instant::now();
    for k in changed {
        node_blink.insert(k, now);
    }
}

/// Staged edits for the "Edit values" modal: signal id -> (value when first
/// shown, edited text). A row is "changed" while the two differ.
#[derive(Default)]
struct EditModal {
    scope: usize,
    /// What base the rows are written in. The same choice the Inspector's base
    /// row offers, because a group being driven usually wants one base for the
    /// whole group: masks in hex, counters in decimal, flags in binary.
    fmt: waves::Fmt,
    filter: String,
    rows: std::collections::HashMap<usize, (String, String)>,
    errs: std::collections::HashMap<usize, String>,
    only_changed: bool,
}

/// Parse a value of any width: `0x..`, `0b..`, `0o..`, `W'h..` / `'b..` / `'d..`,
/// or (possibly negative) decimal. `_` separators are ignored. The result is
/// truncated / zero-extended to `w` bits.
fn parse_wide(s: &str, w: usize) -> Result<Vec<bool>, String> {
    let s: String = s
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '_')
        .collect();
    if s.is_empty() {
        return Err("empty value".into());
    }
    let (neg, body) = match s.strip_prefix('-') {
        Some(r) => (true, r.to_string()),
        None => (false, s.clone()),
    };
    let lower = body.to_lowercase();
    let (radix, digits): (u32, String) = if let Some(i) = lower.find('\'') {
        let rest = &lower[i + 1..];
        let rest = rest.strip_prefix('s').unwrap_or(rest);
        match rest.chars().next() {
            Some('h') => (16, rest[1..].to_string()),
            Some('b') => (2, rest[1..].to_string()),
            Some('o') => (8, rest[1..].to_string()),
            Some('d') => (10, rest[1..].to_string()),
            _ => return Err("bad base (use h, b, o or d)".into()),
        }
    } else if let Some(h) = lower.strip_prefix("0x") {
        (16, h.to_string())
    } else if let Some(b) = lower.strip_prefix("0b") {
        (2, b.to_string())
    } else if let Some(o) = lower.strip_prefix("0o") {
        (8, o.to_string())
    } else {
        (10, lower)
    };
    if digits.is_empty() {
        return Err("no digits".into());
    }
    let mut bits: Vec<bool> = Vec::new();
    if radix == 10 {
        let mut limbs: Vec<u32> = vec![0];
        for c in digits.chars() {
            let d = c
                .to_digit(10)
                .ok_or_else(|| format!("invalid digit '{c}'"))?;
            let mut carry = d as u64;
            for l in limbs.iter_mut() {
                let v = *l as u64 * 10 + carry;
                *l = v as u32;
                carry = v >> 32;
            }
            if carry > 0 {
                limbs.push(carry as u32);
            }
        }
        for l in &limbs {
            for k in 0..32 {
                bits.push((l >> k) & 1 == 1);
            }
        }
    } else {
        let per = match radix {
            16 => 4,
            8 => 3,
            _ => 1,
        };
        for c in digits.chars().rev() {
            let d = c
                .to_digit(radix)
                .ok_or_else(|| format!("invalid digit '{c}'"))?;
            for k in 0..per {
                bits.push((d >> k) & 1 == 1);
            }
        }
    }
    bits.resize(w.max(1), false);
    if neg {
        let mut carry = true;
        for b in bits.iter_mut() {
            let inv = !*b;
            *b = inv ^ carry;
            carry = inv && carry;
        }
    }
    Ok(bits)
}

enum SimAct {
    Focus(usize),
    Toggle(usize),
    Reset(usize),
    Close(usize),
    ToggleFg,
    ResetFg,
    PauseAll,
    RunAll,
}

/// What the Reset button was asked to do. Chosen while its menu is open and applied once
/// the menu has closed, because driving pins and walking clock cycles changes the very
/// design state the menu is listing.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ResetAct {
    /// Time and values back to where the design started; the pins are left alone.
    Plain,
    /// Back to the start, then the reset pin to its active level for the configured
    /// number of clock cycles, then released. What a board does at power-up.
    Pulse,
    /// Drive the pin to its active level and leave it there: hold the design in reset.
    Assert,
    /// Drive the pin to its inactive level, letting the design run.
    Release,
}

/// What a plain click on the Reset button means: a pin pulse when the design names a
/// reset pin, an ordinary reset when it does not. The second case still has to say what
/// it looked for, or a person hunting an uninitialised register is left wondering whether
/// the button saw the pin and did nothing, or never looked.
fn reset_click(pins: &[sim::ResetPin]) -> ResetAct {
    if pins.is_empty() {
        ResetAct::Plain
    } else {
        ResetAct::Pulse
    }
}

/// How detected reset pins read out loud, each with the level that holds the design still.
fn pin_list(pins: &[sim::ResetPin]) -> String {
    pins.iter()
        .map(|p| {
            format!(
                "{} ({})",
                p.name,
                if p.active_low {
                    "active low"
                } else {
                    "active high"
                }
            )
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn design_stamp(p: &str) -> Option<Vec<(std::path::PathBuf, std::time::SystemTime, u64)>> {
    let path = std::path::Path::new(p);
    let mut paths = vec![path.to_path_buf()];
    if matches!(path.extension().and_then(|s| s.to_str()), Some("sv" | "v")) {
        let dir = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| std::path::Path::new("."));
        paths.clear();
        for entry in std::fs::read_dir(dir).ok()? {
            let entry = entry.ok()?;
            let candidate = entry.path();
            if n_is_verilog(&candidate) && candidate.is_file() {
                paths.push(candidate);
            }
        }
    }
    paths.sort();
    paths
        .into_iter()
        .map(|path| {
            let meta = std::fs::metadata(&path).ok()?;
            Some((path, meta.modified().ok()?, meta.len()))
        })
        .collect()
}

struct GateDetail {
    scope: usize,
    title: String,
    net: gates::Net,
    zoom: f32,
}

struct App {
    sim: Sim,
    /// Path of the design currently in the foreground fields below.
    cur_key: Option<String>,
    cur_stamp: Option<Vec<(std::path::PathBuf, std::time::SystemTime, u64)>>,
    /// Other designs' simulations, each independently runnable.
    parked: Vec<SimSlot>,
    show_sims: bool,
    // cross-file source index for editor navigation (go-to-definition) and the
    // per-declaration list used to draw simulation value hints.
    index: index::ProjectIndex,
    /// The underline list for "Ctrl makes this name followable": path -> (buffer
    /// text hash, index stamp, the names). Computed only while the key is held, and
    /// cached so holding it down costs nothing per frame. The index stamp is in the
    /// key because indexing a *different* file can add an answer here: `counter`
    /// stops being unknown the moment counter.sv is indexed.
    follow_cache: std::collections::HashMap<String, (u64, u64, Vec<index::Follow>)>,
    /// Which on-disk files the index is warm for, with the mtime and size their text
    /// was read at. This is what lets a declaration in a file that was never opened
    /// be followed; the guard keeps it to a few `stat` calls per load or save.
    disk_indexed: std::collections::HashMap<String, (std::time::SystemTime, u64)>,
    /// When that disk index last ran (app time). Reset to 0 by opening a folder,
    /// loading a design or saving, so the next frame does it again.
    hdl_index_at: f64,
    // per-path git gutter cache: path -> (text hash, computed markers). The
    // pristine baseline is re-fetched only when the file is (re)opened or saved;
    // the line diff is recomputed only when the buffer text changes.
    gutter_cache: std::collections::HashMap<String, (u64, Option<git::Gutter>)>,
    /// Syntax diagnostics per open buffer: (text hash, when computed, diags).
    /// The editor squiggles these; see `diag::check`.
    diag_cache: std::collections::HashMap<String, (u64, f64, Vec<diag::Diag>)>,
    /// Syntax diagnostics of the *loaded design's* source files, so the circuit
    /// board can list what the front end could not parse (file, line, message).
    load_diags: Vec<(String, diag::Diag)>,
    // pristine git baseline per path (None = untracked / not a repo)
    git_baseline: std::collections::HashMap<String, Option<String>>,
    lay: Layout,
    gate_detail: Option<GateDetail>,
    cam: Vec2,
    zoom: f32,
    files: Vec<String>,
    status: String,
    /// The last design the front end refused to elaborate, plus its message. A
    /// failed load leaves the previous board on the canvas (a running design is
    /// not thrown away because one tab has a typo), so the canvas has to say so.
    load_error: Option<(String, String)>,
    running: bool,
    rate_mhz: f64,
    acc: f64,
    /// "Run to Time…": the prompt window, what was typed into it, and the time
    /// being walked up to — in femtoseconds, the unit the waveform ruler, its
    /// marker and `waves::parse_time` all speak.
    run_to_open: bool,
    run_to_text: String,
    run_to_focus: bool,
    run_to_fs: Option<i64>,
    selected: Option<Loc>,
    sel_name: String,
    watches: Vec<waves::Trace>,
    /// When this is `Some`, the rows in `watches` were read out of that VCD and
    /// the panel is not looking at the running design. The engine-backed rows
    /// are kept in `wave_live` so going back keeps everything they had already
    /// recorded. A row keeps its own type either way, which is the point: the
    /// ruler, the marker, edge search and the value column treat a row from a
    /// file exactly like a row the panel recorded itself.
    wave_file: Option<String>,
    wave_live: Vec<waves::Trace>,
    /// row height, scroll and marker. Kept on `App`, not on a `Watch`, because
    /// it belongs to the panel rather than to any signal.
    wview: waves::View,
    /// The panel's rect and newest recorded time, from the last frame: the key
    /// scope and the follow/now buttons need them outside the panel closure.
    wave_hot: egui::Rect,
    wave_now_fs: i64,
    wave_px_per_fs: f64,
    wave_plot_w: f32,
    /// The "go to time" box in the waveform header, kept on `App` so typing a
    /// time survives the frame it was typed in.
    wave_goto: String,
    /// The value-search box in the waveform header.
    wave_search: String,
    /// A row whose short label is being typed (`Some(index)`), and the text box.
    wave_alias_for: Option<usize>,
    wave_alias_buf: String,
    /// Last sampled drawn value of every gate symbol on the canvas, keyed by
    /// (scope, node) — used to notice when a symbol's value just changed.
    node_val: std::collections::HashMap<(usize, usize), String>,
    /// (scope, node) → when a state element's stored value last changed;
    /// drives the ring that flashes around state components (D flip-flops such
    /// as a counter's FF) right after they update. The timestamp is the moment
    /// of the change itself, so the flash always coincides with the value.
    node_blink: std::collections::HashMap<(usize, usize), Instant>,
    focus: usize,
    path_chain: Vec<usize>,
    hover_port: Option<usize>,
    hover_net: Option<usize>,
    /// A value clicked on the circuit board, and the moment it was clicked. The Inspector
    /// reads this to list the scope that owns the value, scroll its row into view and ring
    /// it for a moment, so the eye can follow the click from the picture to the panel.
    insp_jump: Option<(Loc, f64)>,
    /// What the Explorer knows about each file it has judged: the stamp of the contents
    /// the answer was taken from, and the flag. Filled lazily as rows are painted, a few
    /// files per frame, so a big folder cannot stall a repaint.
    file_flags: std::collections::HashMap<String, (u64, diag::Flag)>,
    /// Files the Explorer may still read for their flag this frame.
    probe_left: usize,
    /// The pills as laid out, with the signature of everything that decides their places.
    /// A frame that only moves the camera, or ticks a value whose digits are the same
    /// length, asks the same question and gets the same answer.
    pill_cache: Option<(u64, Vec<PortPill>)>,
    hover_gate_wire: Option<(usize, usize)>,
    /// Canvas hover targets for the kind-of-component tooltip: a gate symbol
    /// (scope, node index) or a module/gen box (scope).
    hover_gate: Option<(usize, usize)>,
    hover_box: Option<usize>,
    /// The chip on the circuit board that a Ctrl+Click would follow, with the source
    /// declaration it points at: `(scope, target)`. Worked out once per paint, before
    /// anything is drawn, so the underline on the chip, the hover text and the click
    /// itself are all about the same chip — an underline that jumps nowhere is worse
    /// than no underline at all.
    board_follow: Option<(usize, index::GotoTarget)>,
    warnings_open: bool,
    settings_open: bool,
    help: about::HelpWindow,
    logo: Option<egui::TextureHandle>,
    th: Theme,
    edit_buf: String,
    // inspector "signals in scope" filter box (VS Code-style virtualized list)
    sig_filter: String,
    loaded: bool,
    avail: Vec2,
    // IDE-style project browser
    project_root: Option<std::path::PathBuf>,
    open_files: Vec<String>,
    src_cache: std::collections::HashMap<String, String>,
    // per-path set of folded region header lines (1-based real lines).
    fold_cache: std::collections::HashMap<String, std::collections::BTreeSet<usize>>,
    // The remembered project folders, newest first. Read once at start-up and
    // rewritten whenever one is added or the list is cleared — the File menu used to
    // call `session::recent()` while drawing its label, which read `recent.json`
    // from disk on every frame of the repaint loop.
    recents: Vec<session::Recent>,
    // VS Code-style extension framework: registry + custom editors + services
    ext: extensions::Host,
    show_extensions: bool,
    // editor panes (VS Code editor groups): split tree + focus bookkeeping
    root: Pane,
    active_pane: u32,
    next_pane_id: u32,
    active_tab: Option<String>,
    browser_path: String,
    /// Folders expanded in the Explorer tree, and the filter / reveal state.
    expanded: std::collections::HashSet<std::path::PathBuf>,
    /// The row of the Explorer tree most recently clicked. `browser_path` says
    /// which folder operations are aimed *at*; this says which row the person is
    /// *holding* — what Ctrl+X / Ctrl+C acts on, and what the status bar names
    /// when a paste has nothing to say for itself.
    tree_sel: Option<std::path::PathBuf>,
    /// The other rows the person has selected alongside `tree_sel`, by Ctrl+click,
    /// Shift+click or Ctrl+A. `tree_sel` stays the anchor — the row the range of a
    /// Shift+click is measured from — so the single-selection code keeps working.
    tree_more: Vec<std::path::PathBuf>,
    /// Every row the tree painted last frame, top to bottom, which is the order a
    /// Shift+click has to range over. The click is handled while the rows are being
    /// drawn, so a range is measured against the previous complete frame rather than
    /// a half-filled list.
    tree_rows: Vec<std::path::PathBuf>,
    tree_rows_now: Vec<std::path::PathBuf>,
    /// What the Explorer's Cut / Copy put down for a Paste: svboard's own
    /// clipboard rather than the system's (see `files::Clip`).
    file_clip: Option<files::Clip>,
    /// The tree is painted from `read_dir` at the top of a frame, and a move or a copy
    /// happens later in that same frame — so the rows it just moved are still on screen
    /// until another frame runs. A pointer that has stopped moving asks for none, which is
    /// why a drop asks for one.
    needs_repaint: bool,
    tree_filter: String,
    /// Which view the left dock is showing: the tree, or the search panel.
    side_view: SideView,
    search_query: search::Query,
    search_scope: SearchScope,
    /// The results of the newest finished (or partial) pass. Empty while nothing has
    /// been asked for.
    search_report: search::Report,
    /// What the board matched, in the order its callout boxes are drawn.
    search_board: Vec<search::BoardHit>,
    /// Board matches the list cap left off, so the board can say "and 118 more".
    search_board_more: bool,
    /// The board is searched with the same query as the files — one box, two answers.
    search_board_on: bool,
    search_job: Option<SearchJob>,
    search_gen: u64,
    /// How many files the current pass was asked to read, for the "searching…" line.
    search_files: usize,
    /// When a search was asked for but not started yet: typing a query should not kick
    /// off a filesystem walk per keystroke.
    search_due: f64,
    search_filters_open: bool,
    /// Ask for keyboard focus in the query field next frame.
    search_focus: bool,
    /// Which file groups the result list has folded up.
    search_collapsed: std::collections::HashSet<String>,
    /// The current match as a flat index over file hits then board hits — what Enter
    /// steps through, what the board counter shows, and what the board highlights.
    search_at: usize,
    /// File-name patterns that were typed but could not be understood, counted so the
    /// panel can say the search covers less than it looks like it does.
    search_ignored: usize,
    /// The Explorer's filter box is hidden until the search button asks for it.
    tree_filter_open: bool,
    filter_focus: bool,
    revealed: Option<String>,
    path_entry: String,
    entry: Option<Entry>,
    entry_name: String,
    entry_focus: bool,
    /// The folder an inline New file / New folder prompt will create in: the
    /// folder that was right-clicked, or the one being browsed. Travels with
    /// `entry`.
    entry_dir: Option<std::path::PathBuf>,
    pending_delete: Vec<std::path::PathBuf>,
    center: Center,
    /// Which view each open file was last left in. The middle area shows one thing at a
    /// time, but what it shows belongs to the file in front of you: switching files in the
    /// tree or clicking another tab used to leave you in whatever view the last button
    /// press had put up, so the board you had opened vanished when you looked something up.
    view_modes: std::collections::HashMap<String, Center>,
    /// The file whose view `center` currently is.
    view_tab: Option<String>,
    /// In the split view, is the board on the right (vs below)?
    board_right: bool,
    /// The single view to come back to when a split view is turned off.
    was_center: Center,
    show_browser: bool,
    /// The bar along the bottom, off from the Panels menu.
    show_status: bool,
    /// What base the Inspector shows and types values in (`inspector.numberBase`).
    insp_fmt: waves::Fmt,
    /// How the text editor indents and what it draws to make column alignment visible
    /// (`editor.tabSize`, `editor.insertSpaces`, `editor.renderWhitespace`,
    /// `editor.rulers`).
    editor_opts: editor::Opts,
    need_fit: bool,
    params: Params,
    origin: Vec2,
    // python testbench + editor
    py: Option<pytb::PyRun>,
    console: Vec<(pytb::Kind, String)>,
    show_console: bool,
    reset_before_run: bool,
    dirty: std::collections::HashSet<String>,
    /// Paths whose unsaved edits have been acknowledged for closing. Set when a
    /// close (single tab or batch) is gated; the same close repeating clears it
    /// and discards the edits.
    confirm_close: Option<std::collections::HashSet<String>>,
    /// A workspace switch that was gated on unsaved edits: the folder that was asked for, and the
    /// files that were dirty when the warning was given. Asking for the same folder with the same
    /// files still dirty is the acknowledgement to discard them — the same two-step the tab menu's
    /// Close All uses.
    confirm_switch: Option<(std::path::PathBuf, Vec<String>)>,
    last_run_ok: Option<bool>,
    console_follow: bool,
    // VS Code–style JSON settings (user + workspace scopes)
    cfg: config::Config,
    // FPGA board support: registry of board definitions, the active board,
    // the running build/deploy job, and the Board panel visibility.
    board_reg: board::Registry,
    board: Option<board::Board>,
    flow: Option<flow::FlowRun>,
    /// Project-local iverilog build/run job (Output panel Build/Run tabs).
    svrun: Option<svbuild::SvRun>,
    /// Lines shown in the Output panel, split per job phase.
    sv_out_build: Vec<(pytb::Kind, String)>,
    sv_out_run: Vec<(pytb::Kind, String)>,
    /// Which Output tab is active ("Build" | "Run").
    sv_active: String,
    /// Output panel visibility.
    show_output: bool,
    /// Set by a completed *setup* chain: the board_run mode to resume next.
    pending_board_run: Option<String>,
    /// Suppresses the auto-setup branch for the single resumed job, so a setup
    /// that "succeeded" without making the toolchain findable cannot loop.
    no_auto_setup: bool,
    show_board: bool,
    /// Resource rows currently shown in the Board panel (recomputed on load).
    board_maps: Vec<board::PortMap>,
    /// Hotkeys assigned in the Board panel: resource name -> key. Buttons are
    /// pressed while held; switches/LEDs flip on each press.
    io_hotkeys: Vec<(String, egui::Key)>,
    /// Resource name currently waiting for a hotkey key capture.
    io_hotkey_assign: Option<String>,
    /// Hotkey names whose key was held down last frame (edge detection).
    io_hotkey_down: Vec<String>,
    settings_scope_user: bool,
    settings_query: String,
    settings_json_tab: bool,
    settings_json: String,
    settings_json_msg: Option<String>,
    settings_json_stale: bool,
    show_inspector: bool,
    edit_modal: Option<EditModal>,
    /// What the design on screen looked like the last time it was checkpointed:
    /// the same document `Save Simulation State…` writes, held in memory. This is
    /// the quick way back — the program has no rewind, so a checkpoint is the
    /// only way to return a run to where it was.
    checkpoint: Option<serde_json::Value>,
    show_waves: bool,
    /// The waveform panel's last address: docked along the bottom, or in its own
    /// window. The panel is one body drawn in either place (`waves_panel_body`);
    /// this only says which panel carries it this frame.
    waves_detached: bool,
    pref_light: bool,
    theme_dirty: bool,
    // embedded OS terminal (VS Code integrated terminal) with tab support
    term: term::Book,
    show_term: bool,
    term_font: f32,
    term_focused: bool,
    /// Which tab the one bottom dock is showing: the Python testbench console or a
    /// shell. The two used to be separate panels, which meant two headers, two
    /// drag-handles and no way to get from script output to a shell in one click.
    bottom_sel: BottomSel,
    // project session (.svboard/session.json) + global recent folders
    last_session_saved: f64,
    // autosave bookkeeping
    dirty_since: std::collections::HashMap<String, f64>,
    last_tab: Option<String>,
    last_focused: bool,
    /// Native file / folder dialogs, kept off the UI thread (see `dialogs.rs`):
    /// blocking in `rfd` freezes the event loop and the desktop environment
    /// then reports the window as "not responding".
    dlg: dialogs::Runner,
    /// Status bar text to put back if a dialog is cancelled — the "waiting
    /// for…" note is only meaningful while the dialog is actually open.
    dlg_prev_status: Option<String>,
}

/// What asking for a folder as the workspace means, given what is open right now.
///
/// A workspace switch closes the tabs of the folder being left and opens the tabs of the folder
/// being entered, so the decision lives in one function that can be asked questions without a
/// window: is this folder already the project, does leaving it throw away unsaved edits, or may it
/// go ahead.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Switch {
    /// Already the project folder: nothing to do, and nothing of the current work to lose.
    Same,
    /// Files in the folder being left hold unsaved edits — say how many, and the switch waits for
    /// the same request again, or for the edits to be saved.
    Blocked(usize),
    /// Close this workspace and put the folder's session back.
    Go,
}

/// `dirty` are the paths with unsaved edits in the workspace being left; `confirmed` is the folder
/// and the dirty set the previous attempt warned about. Both have to match for the second request
/// to count as the acknowledgement, so saving one file re-arms the warning rather than letting the
/// rest be discarded by accident. Same rule as the tab menu's batch close.
fn workspace_switch(
    cur: Option<&std::path::Path>,
    want: &std::path::Path,
    dirty: &[String],
    confirmed: Option<&(std::path::PathBuf, Vec<String>)>,
) -> Switch {
    if cur == Some(want) {
        return Switch::Same;
    }
    if !dirty.is_empty()
        && !confirmed.is_some_and(|(p, d)| p == want && d == dirty)
    {
        return Switch::Blocked(dirty.len());
    }
    Switch::Go
}

impl App {
    fn blank() -> App {
        App {
            sim: Sim::new(ast::Design {
                modules: vec![],
                packages: vec![],
                typedefs: Vec::new(),
            }),
            cur_key: None,
            cur_stamp: None,
            parked: Vec::new(),
            show_sims: false,
            index: index::ProjectIndex::default(),
            follow_cache: Default::default(),
            disk_indexed: Default::default(),
            hdl_index_at: 0.0,
            lay: Layout::default(),
            gate_detail: None,
            gutter_cache: Default::default(),
            diag_cache: Default::default(),
            load_diags: Vec::new(),
            git_baseline: Default::default(),
            cam: Vec2::new(20.0, 20.0),
            zoom: 1.0,
            files: Vec::new(),
            status: String::new(),
            load_error: None,
            running: false,
            rate_mhz: 1.0,
            acc: 0.0,
            run_to_open: false,
            run_to_text: String::new(),
            run_to_focus: false,
            run_to_fs: None,
            selected: None,
            sel_name: String::new(),
            watches: Vec::new(),
            wave_file: None,
            wave_live: Vec::new(),
            wview: waves::View::default(),
            wave_hot: egui::Rect::NOTHING,
            wave_now_fs: 0,
            wave_px_per_fs: 0.0,
            wave_plot_w: 0.0,
            wave_goto: String::new(),
            wave_search: String::new(),
            wave_alias_for: None,
            wave_alias_buf: String::new(),
            focus: usize::MAX,
            path_chain: Vec::new(),
            hover_port: None,
            hover_net: None,
            insp_jump: None,
            file_flags: Default::default(),
            probe_left: 0,
            pill_cache: None,
            hover_gate_wire: None,
            hover_gate: None,
            hover_box: None,
            board_follow: None,
            node_val: Default::default(),
            node_blink: Default::default(),
            warnings_open: false,
            settings_open: false,
            help: about::HelpWindow::None,
            logo: None,
            th: Theme::dark(),
            edit_buf: String::new(),
            sig_filter: String::new(),
            loaded: false,
            avail: Vec2::new(900.0, 600.0),
            project_root: None,
            open_files: Vec::new(),
            src_cache: Default::default(),
            fold_cache: Default::default(),
            recents: Vec::new(),
            ext: extensions::Host::load(None),
            show_extensions: false,
            root: Pane::leaf(0),
            active_pane: 0,
            next_pane_id: 1,
            active_tab: None,
            browser_path: String::new(),
            expanded: Default::default(),
            tree_sel: None,
            tree_more: Vec::new(),
            tree_rows: Vec::new(),
            tree_rows_now: Vec::new(),
            file_clip: None,
            needs_repaint: false,
            tree_filter: String::new(),
            side_view: SideView::Files,
            search_query: search::Query::default(),
            search_scope: SearchScope::Project,
            search_report: search::Report::default(),
            search_board: Vec::new(),
            search_board_more: false,
            search_board_on: true,
            search_job: None,
            search_gen: 0,
            search_files: 0,
            search_due: 0.0,
            search_filters_open: false,
            search_focus: false,
            search_collapsed: Default::default(),
            search_at: 0,
            search_ignored: 0,
            tree_filter_open: false,
            filter_focus: false,
            revealed: None,
            path_entry: String::new(),
            entry: None,
            entry_name: String::new(),
            entry_focus: false,
            entry_dir: None,
            pending_delete: Vec::new(),
            center: Center::Board,
            view_modes: std::collections::HashMap::new(),
            view_tab: None,
            board_right: true,
            was_center: Center::Board,
            show_browser: true,
            show_status: true,
            insp_fmt: waves::Fmt::Auto,
            editor_opts: editor::Opts::default(),
            need_fit: true,
            params: Params::default(),
            origin: Vec2::ZERO,
            py: None,
            console: Vec::new(),
            show_console: false,
            reset_before_run: true,
            dirty: Default::default(),
            confirm_close: None,
            confirm_switch: None,
            last_run_ok: None,
            console_follow: true,
            term: term::Book::new(),
            show_term: false,
            bottom_sel: BottomSel::Console,
            term_font: 13.0,
            term_focused: false,
            last_session_saved: 0.0,
            cfg: config::Config::load(None),
            board_reg: board::Registry::load(None),
            board: None,
            flow: None,
            svrun: None,
            sv_out_build: Vec::new(),
            sv_out_run: Vec::new(),
            sv_active: "Build".to_string(),
            show_output: false,
            show_board: false,
            pending_board_run: None,
            no_auto_setup: false,
            board_maps: Vec::new(),
            io_hotkeys: Vec::new(),
            io_hotkey_assign: None,
            io_hotkey_down: Vec::new(),
            settings_scope_user: true,
            settings_query: String::new(),
            settings_json_tab: false,
            settings_json: String::new(),
            settings_json_msg: None,
            settings_json_stale: true,
            show_inspector: true,
            edit_modal: None,
            checkpoint: None,
            show_waves: true,
            waves_detached: false,
            pref_light: false,
            theme_dirty: false,
            dirty_since: Default::default(),
            last_tab: None,
            last_focused: true,
            dlg: dialogs::Runner::default(),
            dlg_prev_status: None,
        }
    }
}

/// Stable identity of one signal location, for de-duplicating the watch list:
/// two names can address the same bits, and one name can address different bits
/// in different scopes.
fn loc_key(l: &Loc) -> String {
    format!("{}:{:?}:{}:{}", l.sig, l.path, l.lo, l.w)
}

/// One action chosen from a waveform row's menu. Collected during painting and
/// applied afterwards, because the menu is drawn from a closure holding the
/// watch list immutably while the action has to change it.
enum WaveAct {
    Fmt(usize, waves::Fmt),
    Invert(usize),
    Copy(usize),
    Remove(usize),
    Color(usize, Option<usize>),
    Move(usize, isize),
    Label(usize),
}

/// Do the waveform keys belong to this frame? The pointer has to be over the
/// panel: `,`, `.` and `m` are ordinary characters to a terminal or a form, so
/// a global binding would steal them from wherever the user is typing.
fn wave_key_hot(panel: egui::Rect, pointer: Option<egui::Pos2>) -> bool {
    pointer.is_some_and(|p| panel.contains(p))
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let mut a = App::blank();
        a.recents = session::recent();
        a.status = "open a design (.f filelist or .sv), or a folder, to begin".into();
        a.show_browser = true;
        a.need_fit = true;
        a.pref_light = Theme::load_pref();
        a.cfg = config::Config::load(None);
        a.apply_settings();
        a.board_reg = board::Registry::load(a.project_root.as_deref());
        a.resync_board();
        a.th.apply(&cc.egui_ctx);
        let argv: Vec<String> = std::env::args().collect();
        a.open_cli_args(&argv);
        // Nothing opened leaves the window empty on purpose, and the middle then
        // shows the welcome card (`welcome_card`). It used to reach for
        // `examples/python/counter.sv` when the working directory happened to be the
        // source tree, so a fresh window came up explaining some `counter8` nobody
        // asked for — and an installed binary, which has no such folder, came up
        // blank anyway. The same example is one button away on the card, found
        // wherever it actually lives (`bundled_example`).
        // board support: (re)scan definitions for the opened project
        a.board_reg = board::Registry::load(a.project_root.as_deref());
        a.resync_board();
        a
    }

    fn load_file(&mut self, path: &str) {
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) => {
                let e = format!("cannot read {}: {}", path, e);
                self.status = e.clone();
                self.load_error = Some((path.to_string(), e));
                return;
            }
        };
        let mut files = vec![path.to_string()];
        if path.ends_with(".f") {
            files = Vec::new();
            let base = std::path::Path::new(path)
                .parent()
                .map(|p| p.to_path_buf())
                .unwrap_or_default();
            for line in text.lines() {
                let l = line.trim();
                if l.is_empty() || l.starts_with('#') || l.starts_with('+') {
                    continue;
                }
                let p = base.join(l);
                let p = p.to_string_lossy().to_string();
                if p.ends_with(".sv") || p.ends_with(".v") {
                    files.push(p);
                }
            }
        }
        self.load_files(&files, path);
    }

    /// The dotted path of the scope the board is inside (`top.u_core`), which is
    /// how a drill-in position is remembered across a rebuild: ids die with the
    /// model, paths do not.
    fn scope_path(&self, id: usize) -> Option<String> {
        self.sim.scopes.get(id).map(|s| s.path.clone())
    }

    /// Resolve a display name (`scope.path.sig`) against the design on screen.
    /// Names are what a rebuild can carry over; `Loc`s and scope ids are not.
    fn loc_by_name(&self, name: &str) -> Option<Loc> {
        let (scope, sig) = match name.rsplit_once('.') {
            Some((sc, g)) => (sc, g),
            None => (
                self.sim
                    .scopes
                    .get(self.sim.top)
                    .map(|x| x.path.as_str())
                    .unwrap_or(""),
                name,
            ),
        };
        let sc = self.sim.scopes.iter().find(|x| x.path == scope)?;
        let &sid = sc.signals.get(sig)?;
        Some(Loc {
            sig: sid,
            path: vec![],
            lo: 0,
            w: self.sim.sigs[sid].w,
        })
    }

    /// Parse + elaborate; a panic in the front end becomes an error so a bad
    /// file never takes the app down or clobbers the current design. True when
    /// the design on screen is the new one — false means the old board is still
    /// there, with the failure in `load_error`.
    fn load_files(&mut self, files_in: &[String], path: &str) -> bool {
        // the design's source list just changed: re-index next frame
        self.hdl_index_at = 0.0;
        let files: Vec<String> = files_in.to_vec();
        let built = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            Self::build_design(&files, path)
        }));
        match built {
            Ok(Ok((sim, top))) => {
                self.load_error = None;
                self.install_design(sim, top, &files, path);
                true
            }
            Ok(Err(e)) => {
                self.status = e.clone();
                self.load_error = Some((path.to_string(), e));
                self.load_diags = Self::diagnose(&files);
                false
            }
            Err(_) => {
                let e = format!("cannot elaborate {}: invalid or unsupported source", path);
                self.status = e.clone();
                self.load_error = Some((path.to_string(), e));
                self.load_diags = Self::diagnose(&files);
                false
            }
        }
    }

    fn build_design(files: &[String], path: &str) -> Result<(Sim, String), String> {
        if files.len() == 1 && files[0] == path && (path.ends_with(".sv") || path.ends_with(".v")) {
            let (design, top) = source_resolve::resolve(std::path::Path::new(path))?;
            let mut sim = Sim::new(design);
            // Names the design itself gives — a `$readmemh` file — resolve next to the design,
            // not next to whatever directory svboard happened to be started from.
            sim.note_source_files(files);
            sim.build(&top);
            if sim.top == usize::MAX || sim.top >= sim.scopes.len() {
                return Err(format!("cannot elaborate top module in {}", path));
            }
            return Ok((sim, top));
        }
        let mut design = ast::Design {
            modules: Vec::new(),
            packages: Vec::new(),
            typedefs: Vec::new(),
        };
        let mut pp = preproc::Preproc::new();
        for f in files {
            let dir = std::path::Path::new(f)
                .parent()
                .map(|p| p.to_path_buf())
                .unwrap_or_default();
            pp.add_include_dir(&dir);
            let t = std::fs::read_to_string(f).map_err(|e| format!("cannot read {}: {}", f, e))?;
            let t = pp.run(&t, &dir);
            let toks = lexer::tokenize(&t);
            let mut p = parser::Parser::new(toks, f);
            let d2 = p.parse_design();
            for m in d2.modules {
                if !design.modules.iter().any(|x| x.name == m.name) {
                    design.modules.push(m);
                }
            }
            for pk in d2.packages {
                design.packages.push(pk);
            }
            // Types declared at file scope belong to the compilation unit, so a
            // design assembled from several files keeps the typedefs each file
            // declared; a repeated header must not leave two entries under one
            // name, so the last definition wins.
            for (n, t) in d2.typedefs {
                match design.typedefs.iter_mut().find(|(e, _)| *e == n) {
                    Some(existing) => existing.1 = t,
                    None => design.typedefs.push((n, t)),
                }
            }
        }
        if design.modules.is_empty() {
            return Err(format!("no modules found in {}", path));
        }
        let top = pick_top(&design);
        let mut sim = Sim::new(design);
        sim.note_source_files(files);
        sim.build(&top);
        if sim.top == usize::MAX || sim.top >= sim.scopes.len() {
            return Err(format!("cannot elaborate top module in {}", path));
        }
        Ok((sim, top))
    }

    fn blank_sim() -> Sim {
        Sim::new(ast::Design {
            modules: vec![],
            packages: vec![],
            typedefs: vec![],
        })
    }

    /// Move the foreground simulation out into a slot (None if nothing loaded).
    fn take_slot(&mut self) -> Option<SimSlot> {
        if !self.loaded {
            return None;
        }
        let key = self.cur_key.take()?;
        self.gate_detail = None;
        if self.py.is_some() {
            // a script drives the foreground sim and cannot follow it into the background
            self.stop_script();
        }
        self.loaded = false;
        Some(SimSlot {
            stamp: self.cur_stamp.take(),
            key,
            sim: std::mem::replace(&mut self.sim, Self::blank_sim()),
            lay: std::mem::take(&mut self.lay),
            files: std::mem::take(&mut self.files),
            running: std::mem::replace(&mut self.running, false),
            rate_mhz: self.rate_mhz,
            acc: std::mem::take(&mut self.acc),
            selected: self.selected.take(),
            sel_name: std::mem::take(&mut self.sel_name),
            watches: std::mem::take(&mut self.watches),
            wave_file: self.wave_file.take(),
            wave_live: std::mem::take(&mut self.wave_live),
            node_val: std::mem::take(&mut self.node_val),
            node_blink: std::mem::take(&mut self.node_blink),
            focus: std::mem::replace(&mut self.focus, usize::MAX),
            path_chain: std::mem::take(&mut self.path_chain),
            cam: self.cam,
            zoom: self.zoom,
        })
    }

    fn put_slot(&mut self, s: SimSlot) {
        self.gate_detail = None;
        self.cur_key = Some(s.key);
        self.cur_stamp = s.stamp;
        self.sim = s.sim;
        self.lay = s.lay;
        self.files = s.files;
        self.running = s.running;
        self.rate_mhz = s.rate_mhz;
        self.acc = s.acc;
        self.selected = s.selected;
        self.sel_name = s.sel_name;
        self.watches = s.watches;
        self.wave_file = s.wave_file;
        self.wave_live = s.wave_live;
        // a design that stepped while parked kept changing behind the canvas, so
        // its remembered flip-flop values are stale: re-priming the trackers
        // makes the ring flash on the *next* real change, not on a long-past one
        self.node_val.clear();
        self.node_blink.clear();
        self.focus = s.focus;
        self.path_chain = s.path_chain;
        self.cam = s.cam;
        self.zoom = s.zoom;
        self.loaded = true;
        self.refresh_board_maps();
    }

    /// Bring `path`'s simulation to the foreground, keeping the previous one
    /// alive in the background. Reuses a parked sim unless the file changed.
    fn switch_design(&mut self, path: &str) {
        if self.loaded && self.cur_key.as_deref() == Some(path) {
            return;
        }
        if let Some(i) = self.parked.iter().position(|s| s.key == path) {
            if self.parked[i].stamp.is_some() && self.parked[i].stamp == design_stamp(path) {
                let s = self.parked.remove(i);
                if let Some(prev) = self.take_slot() {
                    self.parked.push(prev);
                }
                self.put_slot(s);
                self.status = format!("switched to {}", short_name(path));
                return;
            }
        }
        self.load_file(path);
    }

    fn focus_parked(&mut self, i: usize) {
        if i >= self.parked.len() {
            return;
        }
        let s = self.parked.remove(i);
        if let Some(prev) = self.take_slot() {
            self.parked.push(prev);
        }
        let key = s.key.clone();
        self.put_slot(s);
        self.open_file_tab(&key);
        self.center = Center::Board;
    }

    /// Syntax diagnostics of a design's own source files, read from disk (that
    /// is what the elaboration used). The circuit-board overlay lists these so a
    /// file the parser could not read is visible where the circuit is shown.
    /// Languages are asked through `diag::checker`, so a file svboard has no
    /// checker for simply contributes nothing.
    fn diagnose(files: &[String]) -> Vec<(String, diag::Diag)> {
        let mut out = Vec::new();
        for f in files {
            if diag::checker(editor::lang_of(f)).is_none() {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(f) else {
                continue;
            };
            for d in diag::check(f, &text) {
                out.push((f.clone(), d));
            }
        }
        out
    }

    fn install_design(&mut self, sim: Sim, top: String, files: &[String], path: &str) {
        let l = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            layout::build_layout(&sim, &self.params)
        })) {
            Ok(l) => l,
            Err(_) => {
                let e = format!("cannot lay out {}", path);
                self.status = e.clone();
                self.load_error = Some((path.to_string(), e));
                return;
            }
        };
        self.parked.retain(|s| s.key != path);
        self.load_diags = Self::diagnose(files);
        if self.cur_key.as_deref() != Some(path) {
            if let Some(prev) = self.take_slot() {
                self.parked.push(prev);
            }
        }
        self.cur_key = Some(path.to_string());
        self.cur_stamp = design_stamp(path);
        self.files = if path.ends_with(".f") {
            vec![path.to_string()]
        } else {
            files.to_vec()
        };
        self.sim = sim;
        if std::env::var("SVBOARD_TREE").is_ok() {
            println!(
                "[tree] top={} scopes={}",
                self.sim.top,
                self.sim.scopes.len()
            );
            for (i, s) in self.sim.scopes.iter().enumerate() {
                println!(
                    "[tree] {} parent={} mod={} name={} children={:?}",
                    i, s.parent, s.module, s.name, s.children
                );
            }
        }
        self.lay = l;
        self.gate_detail = None;
        self.focus = self.sim.top;
        self.path_chain = vec![self.sim.top];
        self.status = format!(
            "loaded: {} — top: {}",
            files
                .iter()
                .map(|f| f.rsplit('/').next().unwrap_or(f))
                .collect::<Vec<_>>()
                .join(", "),
            top
        );
        self.loaded = true;
        // A design change throws away every engine-backed row: their Locs name
        // signals that no longer exist. Rows read out of a VCD are not affected -
        // a file does not care what is on the canvas - so those stay, and so does
        // the file's name in the header, but the stashed rows of the old design
        // go, because putting them back would be putting stale Locs back.
        if self.wave_file.is_none() {
            self.watches.clear();
        }
        self.wave_live.clear();
        // A fresh design gets a window sized in clock periods, not in the old
        // fixed 3 px per half-cycle sample: the same zoom now means the same
        // thing whatever the clock rate slider is doing to simulation time.
        self.wview.px_per_fs = waves::PX_PER_CYCLE / self.sim.clk_period_ns().max(1e-9);
        self.wview.t_right_fs = 0;
        self.wview.marker_fs = None;
        self.wview.ref_fs = None;
        self.wview.hits.clear();
        self.wview.follow = true;
        self.selected = None;
        self.reset_sim();
        self.need_fit = true;
        self.refresh_board_maps();
    }

    /// Recompute the Board panel's port mapping for the loaded design.
    fn refresh_board_maps(&mut self) {
        self.board_maps = match &self.board {
            Some(b) if self.loaded => board::map_ports(b, &self.sim),
            _ => Vec::new(),
        };
    }

    fn relayout(&mut self) {
        if !self.loaded {
            return;
        }
        self.lay = layout::build_layout(&self.sim, &self.params);
        // (scope, node) keys track the old layout's symbols; forget them so a
        // change ring can't be stamped onto the wrong symbol after a rebuild
        self.node_val.clear();
        self.node_blink.clear();
        if self.focus != usize::MAX
            && self.focus != self.sim.top
            && self.focus < self.sim.scopes.len()
        {
            let f = self.focus;
            self.zoom_to(f);
        } else {
            self.need_fit = true;
        }
    }

    /// What the Reset button does with the design on screen.
    ///
    /// The reset pin — if the top level has one — is driven the way its name says, held
    /// for the configured number of clock cycles, then released. That sequence is what a
    /// board performs coming out of power-up, and skipping it is the usual reason a
    /// design "does not seem to reset": an undriven `nrst` reads `x`, `!nrst` matches
    /// neither branch of the `always`, and a register that starts unknown never gets a
    /// chance to stop being unknown.
    fn apply_reset(&mut self, act: ResetAct) {
        let pins = if self.loaded {
            self.sim.reset_pins()
        } else {
            Vec::new()
        };
        // the two that only move the pin level, and do not touch time or values
        if matches!(act, ResetAct::Assert | ResetAct::Release) {
            if pins.is_empty() {
                self.status = "no reset pin at the top level to hold or release".into();
                return;
            }
            let hold = matches!(act, ResetAct::Assert);
            for p in &pins {
                self.sim.force_input(p.sig, hold != p.active_low);
            }
            self.sample_all();
            self.status = format!(
                "reset: {} held {}",
                pin_list(&pins),
                if hold { "asserted — the design stays in reset" } else { "released" }
            );
            return;
        }
        self.reset_sim();
        if pins.is_empty() {
            self.status = "design reset — no reset pin at the top level (a one-bit input                            named rst, reset, areset, rst_n, nrst, resetn … would be driven)"
                .into();
            return;
        }
        if act == ResetAct::Plain {
            self.status = "design reset — the reset pin was left alone".into();
            return;
        }
        let cycles = self.cfg.merged.reset_hold_cycles;
        // assert: the active level of each pin, whatever its polarity is spelled as
        for p in &pins {
            self.sim.force_input(p.sig, !p.active_low);
        }
        self.sample_all();
        for _ in 0..cycles {
            self.step_cycle();
        }
        for p in &pins {
            self.sim.force_input(p.sig, p.active_low);
        }
        self.sample_all();
        let held = pins
            .iter()
            .map(|p| format!("{} {}", p.name, if p.active_low { "low" } else { "high" }))
            .collect::<Vec<_>>()
            .join(", ");
        self.status = format!(
            "reset: {held} held for {}, then released",
            match cycles {
                0 => "no clock cycle".to_string(),
                1 => "1 clock cycle".to_string(),
                n => format!("{n} clock cycles"),
            }
        );
    }

    /// The Reset button's menu: which pins were found and what level they are held at,
    /// the four things the button can do with them, and how long a pulse is held. The act
    /// is returned rather than performed, so the driving happens once the menu has closed
    /// and is not changing the design the menu is describing.
    fn reset_menu(
        &mut self,
        ui: &mut egui::Ui,
        pins: &[sim::ResetPin],
        th: &Theme,
    ) -> Option<ResetAct> {
        let mut act: Option<ResetAct> = None;
        if pins.is_empty() {
            // Two short lines rather than one long one: a menu sizes
            // itself to the longest thing in it, and a wide menu over
            // the toolbar covers half the board.
            ui.label(
                egui::RichText::new("no reset pin at the top level")
                    .small()
                    .color(th.dim),
            );
            ui.label(
                egui::RichText::new("a 1-bit input named rst, reset,\nareset, rst_n, nrst, resetn …")
                    .small()
                    .color(th.dim),
            );
        } else {
            ui.label(
                egui::RichText::new(format!("reset pins: {}", pin_list(pins)))
                    .small(),
            );
        }
        ui.separator();
        let has = !pins.is_empty();
        if ui
            .add_enabled(has, egui::Button::new("Reset + pulse"))
            .on_hover_text("back to the start, then the pin to its active level, held, released")
            .clicked()
        {
            act = Some(ResetAct::Pulse);
            ui.close();
        }
        if ui.button("Reset only").clicked() {
            act = Some(ResetAct::Plain);
            ui.close();
        }
        ui.separator();
        if ui
            .add_enabled(has, egui::Button::new("Hold in reset"))
            .on_hover_text("drive the pin to its active level and leave it there")
            .clicked()
        {
            act = Some(ResetAct::Assert);
            ui.close();
        }
        if ui
            .add_enabled(has, egui::Button::new("Release reset"))
            .on_hover_text("drive the pin to its inactive level so the design runs")
            .clicked()
        {
            act = Some(ResetAct::Release);
            ui.close();
        }
        ui.separator();
        // The hold length, picked rather than typed: a menu is a poor place
        // to drag a number around in, and four choices cover what a board
        // does (one cycle), what a slow board does (a few), and what a
        // level-only assert needs (none between).
        ui.label(
            egui::RichText::new("hold the pulse for")
                .small()
                .color(th.dim),
        );
        ui.horizontal(|ui| {
            for n in [0usize, 1, 2, 5, 10] {
                let on = self.cfg.merged.reset_hold_cycles == n;
                let label = if on {
                    format!("• {n}")
                } else {
                    format!("{n}")
                };
                if ui
                    .small_button(label)
                    .on_hover_text(format!("sim.resetHoldCycles = {n}"))
                    .clicked()
                {
                    self.cfg.set(
                        self.settings_scope_user,
                        "sim.resetHoldCycles",
                        Some(serde_json::json!(n)),
                    );
                }
            }
        });
        act
    }

    fn reset_sim(&mut self) {
        self.sim.reset();
        self.running = false;
        self.acc = 0.0;
        for w in &mut self.watches {
            w.clear();
        }
        self.wview.t_right_fs = 0;
        self.wview.marker_fs = None;
        self.wview.ref_fs = None;
        self.wview.hits.clear();
        self.node_val.clear();
        self.node_blink.clear();
    }

    // ---------- the state of the design: take it, and come back to it ----------

    /// Where the state of the design on screen belongs: beside the source it was
    /// elaborated from, named after the top module, so `counter.sv` suggests
    /// `counter.state.json`. A run's state sitting next to the code it belongs to
    /// is what makes it findable a week later.
    fn state_suggestion(&self, ext: &str) -> String {
        let top = self.sim.scopes[self.sim.top].module.clone();
        let dir = self
            .files
            .first()
            .and_then(|f| Path::new(f).parent())
            .map(|d| d.to_path_buf())
            .or_else(|| self.project_root.clone())
            .unwrap_or_default();
        dir.join(format!("{top}.{ext}")).display().to_string()
    }

    /// Remember the design exactly as it stands: every register, the top's input
    /// ports, and where the clock has got to. In memory, not on disk — the disk
    /// route is `Save Simulation State…`.
    fn take_checkpoint(&mut self) {
        if !self.loaded {
            self.status = "there is no design on screen to remember".into();
            return;
        }
        let doc = state::capture(&self.sim);
        let n = doc["signals"].as_array().map_or(0, |a| a.len());
        let top = self.sim.scopes[self.sim.top].module.clone();
        self.checkpoint = Some(doc);
        self.status = format!(
            "checkpoint of {top}: {n} storage elements at {}",
            waves::fmt_t(self.sim.time_fs_i64())
        );
    }

    /// Put the remembered state back.
    fn restore_checkpoint(&mut self) {
        let Some(doc) = self.checkpoint.clone() else {
            self.status = "no checkpoint has been taken since this design was loaded".into();
            return;
        };
        if self.driving_refused("restoring saved state") {
            return;
        }
        match state::apply(&mut self.sim, &doc) {
            Ok(rep) => self.state_landed(rep, "the checkpoint"),
            Err(e) => self.state_failed(&e),
        }
    }

    /// True — and said out loud — while something else owns the design. A run or
    /// a testbench keeps driving, so state written underneath it is stamped on
    /// its way past: the same reason a save does not redraw the board mid-run.
    fn driving_refused(&mut self, what: &str) -> bool {
        if !self.running && !self.script_running() {
            return false;
        }
        self.status = format!(
            "{what} would be driven straight past by the run — pause the clock (Space) or stop the testbench first"
        );
        true
    }

    /// Where a loaded state ended up: the status bar and the console carry the
    /// count and every entry that could not be applied; the board drops its
    /// cached values so it re-reads them; and the waveform rows forget what
    /// happened after the instant the design arrived at, because it did not.
    fn state_landed(&mut self, rep: state::Report, source: &str) {
        let line = state::summary(&rep, source);
        self.console_push(pytb::Kind::Good, line.clone());
        self.status = line;
        if !rep.skipped.is_empty() {
            let shown = rep.skipped.len().min(6);
            for sk in &rep.skipped[..shown] {
                self.console_push(pytb::Kind::Info, format!("state: {sk}"));
            }
            if rep.skipped.len() > shown {
                self.console_push(
                    pytb::Kind::Info,
                    format!("state: …and {} more not applied", rep.skipped.len() - shown),
                );
            }
        }
        // The clock's half-cycle carry-over belongs to the position being left.
        self.acc = 0.0;
        self.node_val.clear();
        self.node_blink.clear();
        for w in &mut self.watches {
            w.rewind_to(rep.time_fs);
        }
    }

    fn state_failed(&mut self, e: &str) {
        self.console_push(pytb::Kind::Bad, format!("state: {e}"));
        self.status = e.to_string();
    }

    fn save_state_dialog(&mut self) {
        let (suggest, root) = (
            self.state_suggestion("state.json"),
            self.project_root.clone(),
        );
        self.start_dialog(dialogs::Kind::SaveState, move || {
            let mut dlg = rfd::FileDialog::new()
                .set_title("Save the state of the design")
                .set_file_name(&suggest)
                .add_filter("svboard state", &["json"]);
            if let Some(r) = &root {
                dlg = dlg.set_directory(r);
            }
            dialogs::picked(dlg.save_file())
        });
    }

    fn load_state_dialog(&mut self) {
        let root = self.project_root.clone();
        self.start_dialog(dialogs::Kind::OpenState, move || {
            let mut dlg = rfd::FileDialog::new()
                .set_title("Load a saved state into the design on screen")
                .add_filter("svboard state", &["json"])
                .add_filter("All files", &["*"]);
            if let Some(r) = &root {
                dlg = dlg.set_directory(r);
            }
            dialogs::picked(dlg.pick_file())
        });
    }

    /// A waveform file used as a starting state rather than as something to read.
    /// Offered in the same place the waveform picker is, with the difference said
    /// in the title: this one writes into the design.
    fn load_state_vcd_dialog(&mut self) {
        let root = self.project_root.clone();
        self.start_dialog(dialogs::Kind::StateVcd, move || {
            let mut dlg = rfd::FileDialog::new()
                .set_title("Drive the design from a waveform file")
                .add_filter("VCD", &["vcd"])
                .add_filter("All files", &["*"]);
            if let Some(r) = &root {
                dlg = dlg.set_directory(r);
            }
            dialogs::picked(dlg.pick_file())
        });
    }

    fn save_state_to(&mut self, p: &std::path::Path) {
        if !self.loaded {
            self.status = "there is no design on screen to save".into();
            return;
        }
        let doc = state::capture(&self.sim);
        let n = doc["signals"].as_array().map_or(0, |a| a.len());
        let top = self.sim.scopes[self.sim.top].module.clone();
        match state::write_file(p, &doc) {
            Ok(()) => {
                let t = waves::fmt_t(self.sim.time_fs_i64());
                self.status = format!("saved {n} values of {top} at {t} to {}", p.display());
                self.console_push(pytb::Kind::Good, self.status.clone());
            }
            Err(e) => self.state_failed(&e),
        }
    }

    fn load_state_path(&mut self, p: &std::path::Path) {
        if !self.loaded {
            self.status = "load a design before loading state into one".into();
            return;
        }
        if self.driving_refused("loading saved state") {
            return;
        }
        let doc = match state::read_file(p) {
            Ok(d) => d,
            Err(e) => {
                self.state_failed(&e);
                return;
            }
        };
        let name = p
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| p.display().to_string());
        match state::apply(&mut self.sim, &doc) {
            Ok(rep) => self.state_landed(rep, &name),
            Err(e) => self.state_failed(&e),
        }
    }

    /// Drive the design from a VCD at one instant: the marker if one is set,
    /// otherwise the end of the file. This is the standards-based way in — every
    /// simulator writes VCD, including the Icarus this program is measured
    /// against — and it is limited by the same thing: only what a file dumped can
    /// be loaded, which the report says rather than hides.
    fn load_state_vcd(&mut self, p: &std::path::Path) {
        if !self.loaded {
            self.status = "load a design before loading a waveform file into it".into();
            return;
        }
        if self.driving_refused("loading state from a waveform file") {
            return;
        }
        let path = p.to_string_lossy().to_string();
        let file = match vcd::read(&path) {
            Ok(f) => f,
            Err(e) => {
                self.status = format!("cannot read {path}: {e}");
                return;
            }
        };
        let at = self.wview.marker_fs.unwrap_or(file.t1_fs);
        let rep = state::from_vcd(&mut self.sim, &file, at);
        self.state_landed(rep, &format!("{path} at {}", waves::fmt_t(at)));
    }

    fn step_cycle(&mut self) {
        if let Err(message) = self.sim.set_clock_rate_mhz(self.rate_mhz) {
            self.status = message;
            return;
        }
        // Step and sample in halves, not once per cycle: the clock is only high
        // between the two halves, so a single sample at the end of a cycle left a
        // watched clock looking like a flat line whenever the user stepped by hand,
        // even though the same design run at speed showed edges. The panel should
        // record the same trace whatever way the cycles were walked.
        self.sim.step_half();
        self.sample_all();
        self.sim.step_half();
        self.sample_all();
    }

    /// Advance to the next clock edge only, and sample there. The point of
    /// stepping by halves is the same as stepping by whole cycles in two
    /// samples: a watched signal is recorded at the edge it changed on, so a
    /// hand-stepped trace matches what the design showed at speed — and a
    /// negedge-triggered register can be seen settling between the edges.
    fn step_half_cycle(&mut self) {
        if let Err(message) = self.sim.set_clock_rate_mhz(self.rate_mhz) {
            self.status = message;
            return;
        }
        self.sim.step_half();
        self.sample_all();
    }

    fn tick_simulation(&mut self, dt: f64) {
        if !self.running || !self.loaded {
            return;
        }
        if let Err(message) = self.sim.set_clock_rate_mhz(self.rate_mhz) {
            self.status = message;
            self.running = false;
            return;
        }
        self.acc += dt;
        let half = 0.5 / self.rate_mhz;
        let mut steps = 0;
        while self.acc >= half && self.running && steps < 50 {
            self.acc -= half;
            steps += 1;
            self.sim.step_half();
            self.sample_all();
        }
    }

    fn sample_all(&mut self) {
        waves::record_all(&self.sim, &mut self.watches, self.sim.time_ns());
        self.detect_state_changes();
    }

    /// "Run to Time…": open the prompt, started off with where the clock is now.
    fn start_run_to_time(&mut self) {
        if !self.loaded {
            self.status = "load a design before running it to a time".into();
            return;
        }
        self.run_to_text = waves::fmt_t(self.sim.time_fs_i64());
        self.run_to_open = true;
        self.run_to_focus = true;
    }

    /// Walk the clock to `fs` (femtoseconds) instead of jumping there: there is
    /// no rewind, so a time the design has already passed is refused rather than
    /// left to spin forever reaching nothing.
    fn run_to_time(&mut self, fs: i64) {
        if !self.loaded {
            self.status = "load a design before running it to a time".into();
            return;
        }
        let now = self.sim.time_fs_i64();
        if fs <= now {
            self.status = format!(
                "the design is already at {} — Reset first",
                waves::fmt_t(now)
            );
            return;
        }
        self.running = false;
        self.run_to_fs = Some(fs);
        self.run_to_open = false;
        self.status = format!("running to {}…", waves::fmt_t(fs));
    }

    /// Walk the requested time a frame at a time, as fast as the engine can
    /// rather than at the panel's clock rate: the pump pattern the other long
    /// jobs use, so the window keeps moving and the waveforms fill as it goes.
    /// True while there is more to do, so the caller asks for another frame.
    fn run_to_tick(&mut self) -> bool {
        let Some(target) = self.run_to_fs else {
            return false;
        };
        if !self.loaded {
            self.run_to_fs = None;
            return false;
        }
        if let Err(message) = self.sim.set_clock_rate_mhz(self.rate_mhz) {
            self.status = message;
            self.run_to_fs = None;
            return false;
        }
        let from = self.sim.time_ns();
        for _ in 0..20_000 {
            if self.sim.time_fs_i64() >= target {
                break;
            }
            self.sim.step_half();
            self.sample_all();
        }
        if self.sim.time_ns() <= from {
            self.run_to_fs = None;
            self.status = "the clock stopped advancing".into();
            return false;
        }
        if self.sim.time_fs_i64() >= target {
            self.run_to_fs = None;
            self.status = format!("ran to {}", waves::fmt_t(target));
            false
        } else {
            true
        }
    }

    /// Notice when a state component (D flip-flop symbol, e.g. the FF driving
    /// a counter) changes value, so the canvas can flash an indicator on it.
    fn detect_state_changes(&mut self) {
        detect_ff_changes(
            &self.sim,
            &self.lay,
            &mut self.node_val,
            &mut self.node_blink,
        );
    }

    fn add_watch(&mut self, loc: Loc, name: String) {
        if self.refuse_while_reading_file("watch a signal") {
            return;
        }
        if self
            .watches
            .iter()
            .any(|w| loc_key(&w.loc) == loc_key(&loc))
        {
            return;
        }
        let v = self.sim.read(&loc);
        let t = self.sim.time_fs_i64();
        let tr = waves::Trace::new(loc, name, &v, t);
        let now = tr.current().map(|s| tr.show(s)).unwrap_or_default();
        self.status = format!("watching {} = {now}", tr.name);
        self.watches.push(tr);
    }

    /// The signals the inspector's list would offer for `scope` under `filter`:
    /// sorted by name, narrowed case-insensitively. Kept out of the widget so the
    /// list and the bulk actions cannot disagree about what "shown" means, and so
    /// a test can ask what a filter matches.
    fn shown_signals(&self, scope: usize, filter: &str) -> Vec<(String, usize)> {
        let mut rows: Vec<(String, usize)> = self.sim.scopes[scope]
            .sig_order
            .iter()
            .map(|&sid| (self.sim.sigs[sid].name.clone(), sid))
            .collect();
        rows.sort();
        let q = filter.trim().to_lowercase();
        if q.is_empty() {
            rows
        } else {
            rows.into_iter()
                .filter(|(n, _)| n.to_lowercase().contains(&q))
                .collect()
        }
    }

    /// A signal can be a waveform row only if it is one packed value: an unpacked
    /// array or a struct is several locations, and a row holds one.
    fn watchable(&self, sid: usize) -> bool {
        let s = &self.sim.sigs[sid];
        s.w > 0 && s.children.is_empty()
    }

    fn is_watched(&self, sid: usize) -> bool {
        self.watches
            .iter()
            .any(|w| w.loc.sig == sid && w.loc.path.is_empty())
    }

    fn unwatch_signal(&mut self, sid: usize) {
        self.watches
            .retain(|w| !(w.loc.sig == sid && w.loc.path.is_empty()));
    }

    /// Watch every shown signal that is not already watched. The status reports
    /// how many landed: a bulk action that silently skipped half its list would
    /// look like a broken button rather than a filter that matched arrays.
    fn add_many(&mut self, scope: usize, rows: &[(String, usize)]) {
        if self.refuse_while_reading_file("watching signals") {
            return;
        }
        let path = self.sim.scopes[scope].path.clone();
        let mut added = 0;
        for (n, sid) in rows {
            if !self.watchable(*sid) || self.is_watched(*sid) {
                continue;
            }
            let w = self.sim.sigs[*sid].w;
            let loc = Loc {
                sig: *sid,
                path: vec![],
                lo: 0,
                w,
            };
            let v = self.sim.read(&loc);
            let t = self.sim.time_fs_i64();
            self.watches
                .push(waves::Trace::new(loc, format!("{path}.{n}"), &v, t));
            added += 1;
        }
        self.status = if added == 0 {
            format!(
                "nothing new to watch: {} shown, already watched or not one packed value",
                rows.len()
            )
        } else {
            format!(
                "watching {added} more; {} traces in the panel",
                self.watches.len()
            )
        };
    }

    fn remove_many(&mut self, rows: &[(String, usize)]) {
        let before = self.watches.len();
        self.watches.retain(|w| {
            !rows
                .iter()
                .any(|(_, sid)| w.loc.sig == *sid && w.loc.path.is_empty())
        });
        let gone = before - self.watches.len();
        self.status = if gone == 0 {
            "none of the shown signals were watched".into()
        } else {
            format!(
                "removed {gone} watch(es); {} traces left",
                self.watches.len()
            )
        };
    }

    fn remove_watch(&mut self, i: usize) {
        if i < self.watches.len() {
            let name = self.watches[i].name.clone();
            self.watches.remove(i);
            self.status = format!("removed {name} from waveforms");
        }
    }

    fn to_screen(&self, p: Pos2) -> Pos2 {
        Pos2::new(
            p.x * self.zoom + self.cam.x + self.origin.x,
            p.y * self.zoom + self.cam.y + self.origin.y,
        )
    }
    fn to_world(&self, p: Pos2) -> Pos2 {
        Pos2::new(
            (p.x - self.cam.x - self.origin.x) / self.zoom,
            (p.y - self.cam.y - self.origin.y) / self.zoom,
        )
    }

    fn fit_view(&mut self) {
        let b = self.lay.bounds();
        if b[2] <= 0.0 || b[3] <= 0.0 {
            return;
        }
        let a = self.avail;
        let zx = (a.x - 40.0) / b[2];
        let zy = (a.y - 40.0) / b[3];
        self.zoom = zx.min(zy).min(1.6).max(0.05);
        self.cam = Vec2::new(
            (a.x - b[2] * self.zoom) * 0.5,
            (a.y - b[3] * self.zoom) * 0.5,
        );
    }

    fn zoom_to(&mut self, scope: usize) {
        let Some(r) = self.lay.scope_rect(scope) else {
            return;
        };
        let a = self.avail;
        let w = r[2] - r[0];
        let h = r[3] - r[1];
        self.zoom = ((a.x - 60.0) / w).min((a.y - 60.0) / h).min(2.2).max(0.05);
        self.cam = Vec2::new(
            (a.x - w * self.zoom) * 0.5 - r[0] * self.zoom,
            (a.y - h * self.zoom) * 0.5 - r[1] * self.zoom,
        );
        self.focus = scope;
        if self.path_chain.last() != Some(&scope) {
            self.path_chain.push(scope);
        }
    }

    fn set_chain(&mut self, scope: usize) {
        let mut chain = vec![scope];
        let mut s = scope;
        while self.sim.scopes[s].parent != usize::MAX {
            s = self.sim.scopes[s].parent;
            chain.push(s);
        }
        self.path_chain = chain.into_iter().rev().collect();
        self.focus = scope;
    }

    fn find_port_for(&self, loc: &Loc) -> Option<usize> {
        self.lay.ports.iter().position(|p| {
            p.dir != "output"
                && p.loc.sig == loc.sig
                && p.loc.w == loc.w
                && p.loc.lo == loc.lo
                && p.loc.path == loc.path
        })
    }

    // ---- search ----

    /// Where a search looks, and what the panel should call that place.
    fn search_place(&self) -> (Option<std::path::PathBuf>, Vec<String>, String) {
        match self.search_scope {
            SearchScope::Project => (
                self.project_root.clone(),
                Vec::new(),
                "the project".to_string(),
            ),
            SearchScope::Folder => {
                // the folder the Explorer is looking at, which may be deeper than the
                // project or above it — either way, that folder is what was asked for
                let cur = std::path::PathBuf::from(&self.browser_path);
                let r = if cur.is_dir() {
                    cur
                } else {
                    self.explorer_root()
                };
                (Some(r.clone()), Vec::new(), r.to_string_lossy().to_string())
            }
            SearchScope::Design => (
                self.project_root.clone(),
                self.files.clone(),
                "the design's own sources".to_string(),
            ),
            SearchScope::Open => (
                self.project_root.clone(),
                self.open_files.clone(),
                "the open tabs".to_string(),
            ),
        }
    }

    /// The unsaved text, keyed the way the editor keys it. A search that ignored it
    /// would hide the one thing the person is most likely looking at.
    fn dirty_text(&self) -> std::collections::BTreeMap<String, String> {
        self.dirty
            .iter()
            .filter_map(|p| self.src_cache.get(p).map(|t| (p.clone(), t.clone())))
            .collect()
    }

    fn search_sources(&self) -> (Vec<search::Source>, bool, String) {
        let lim = search::Limits::default();
        let (root, explicit, label) = self.search_place();
        let dirty = self.dirty_text();
        if !explicit.is_empty() {
            let inc =
                search::Globs::parse(&self.search_query.include, self.search_query.case_sensitive);
            let exc =
                search::Globs::parse(&self.search_query.exclude, self.search_query.case_sensitive);
            let mut srcs = search::sources_for(root.as_deref(), &explicit, &dirty);
            srcs.retain(|s| (inc.empty() || inc.matches(&s.rel)) && !exc.matches(&s.rel));
            return (srcs, false, label);
        }
        match root {
            Some(r) => {
                let (srcs, more) = search::sources_in(&r, &self.search_query, &lim, &dirty);
                (srcs, more, label)
            }
            None => (Vec::new(), false, label),
        }
    }

    /// Ask for a search: the pattern is compiled here, on the UI thread, because a bad
    /// regex is the one failure that has to show up in the same frame it was typed.
    /// The board answer is computed here too — it is in memory already. The file walk is
    /// what goes to a worker.
    fn run_search(&mut self) {
        self.search_due = 0.0;
        self.search_gen += 1;
        let want_gen = self.search_gen;
        if let Some(job) = self.search_job.take() {
            job.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        self.search_report = search::Report::default();
        self.search_board.clear();
        self.search_board_more = false;
        self.search_at = 0;
        self.search_files = 0;
        if self.search_query.blank() {
            return;
        }
        let m = match search::Matcher::build(&self.search_query) {
            Ok(m) => m,
            Err(e) => {
                self.search_report = search::Report {
                    error: Some(e),
                    ..search::Report::default()
                };
                return;
            }
        };
        // What the box actually turned into, and how many of the file patterns were
        // thrown away: searching more, or less, than was asked for has to be sayable.
        self.search_ignored =
            search::Globs::parse(&self.search_query.include, self.search_query.case_sensitive)
                .dropped(&self.search_query.include)
                + search::Globs::parse(
                    &self.search_query.exclude,
                    self.search_query.case_sensitive,
                )
                .dropped(&self.search_query.exclude);
        if self.search_board_on && !self.lay.boxes.is_empty() {
            let all = search::board_hits(&self.lay, &m, search::MAX_BOARD_HITS);
            self.search_board_more = all.len() >= search::MAX_BOARD_HITS;
            self.search_board = all;
        }
        let (srcs, more, label) = self.search_sources();
        self.search_files = srcs.len();
        // what the box turned into, so a whole-word or regex query can be checked
        // against what is on screen rather than deduced from the result count
        self.status = format!("searching {label} for {}", m.source());
        if srcs.is_empty() {
            self.search_report = search::Report {
                more_files: more,
                ..search::Report::default()
            };
            self.status = format!("nothing to search in {label}");
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop_thread = stop.clone();
        std::thread::spawn(move || {
            let mut acc = search::Report {
                more_files: more,
                ..search::Report::default()
            };
            // chunks, so a walk through thousands of files can be abandoned between
            // them; each chunk's cumulative report is sent, so results arrive as they
            // are found instead of all at the end
            for chunk in srcs.chunks(32) {
                acc.merge(search::search(&m, chunk, &search::Limits::default()));
                if stop_thread.load(std::sync::atomic::Ordering::Relaxed) {
                    return;
                }
                if tx.send(acc.clone()).is_err() {
                    return;
                }
            }
        });
        self.search_job = Some(SearchJob {
            wanted: want_gen,
            rx,
            stop,
        });
    }

    /// Take whatever the worker has produced. Results that belong to an older query are
    /// dropped: the box on screen is the one that was asked for.
    fn poll_search(&mut self) -> bool {
        let Some(job) = self.search_job.take() else {
            return false;
        };
        let mut latest: Option<search::Report> = None;
        let mut done = false;
        loop {
            match job.rx.try_recv() {
                Ok(rep) => latest = Some(rep),
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    done = true;
                    break;
                }
            }
        }
        if job.wanted == self.search_gen {
            if let Some(rep) = latest.clone() {
                self.search_report = rep;
            }
        }
        if done {
            if job.wanted == self.search_gen {
                let n = self.search_report.total;
                self.status = if n == 0 {
                    format!("search: {}", self.search_report.summary())
                } else {
                    self.search_report.summary()
                };
            }
            self.search_job = None;
            return true;
        }
        self.search_job = Some(job);
        latest.is_some()
    }

    /// The search box is dismissed, so everything it was showing goes away with it:
    /// the file list, the board's callout boxes, and the highlight on the parts.
    fn clear_search(&mut self) {
        if let Some(job) = self.search_job.take() {
            job.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        self.search_query.text.clear();
        self.search_report = search::Report::default();
        self.search_board.clear();
        self.search_board_more = false;
        self.search_at = 0;
        self.search_due = 0.0;
    }

    /// The total number of steps Enter can take: the file matches and the board ones.
    fn search_steps(&self) -> usize {
        self.search_report.total + self.search_board.len()
    }

    /// Open a result: the file goes into a tab, the caret and selection land on the
    /// match, and the editor scrolls to it. An unsaved file's row is opened the same
    /// way — its text is already in the buffer, and the offsets are the buffer's.
    fn open_search_hit(&mut self, ctx: &Context, file: usize, hit: usize) {
        // copied out first: the rest of this reaches into `self` while the report is
        // still being read, and egui's panes need `&mut self` to move a tab
        let (path, h, in_this_file) = match (
            self.search_report.files.get(file),
            self.search_report
                .files
                .get(file)
                .and_then(|f| f.hits.get(hit)),
        ) {
            (Some(f), Some(h)) => (f.path.clone(), h.clone(), f.hits.len()),
            _ => return,
        };
        if !self.file_open_anywhere(&path) {
            self.open_file_tab(&path);
        }
        let pane = self.root.leaf_id_for_tab(&path).unwrap_or(self.active_pane);
        let Some(leaf) = self.root.find_leaf_mut(pane) else {
            return;
        };
        leaf.active_tab = Some(path.clone());
        let id = leaf.id;
        let text = self.src_cache.get(&path).cloned().unwrap_or_default();
        let (a, b) = search::hit_range(&text, &h);
        editor::jump(ctx, &mut leaf.editor, &path, id, a, b);
        // In plain mode the query is literal, so the editor can mark every other
        // occurrence too. In regex mode it cannot — its find box treats the text as
        // text, and marking what the pattern did not match would be a lie.
        if self.search_query.mode == search::Mode::Plain && !self.search_query.blank() {
            leaf.editor.query = self.search_query.text.clone();
            leaf.editor.case_sensitive = self.search_query.case_sensitive;
        }
        self.active_pane = pane;
        self.status = format!(
            "{}:{}:{} — {} {} in this file",
            short_name(&path),
            h.line,
            h.col,
            in_this_file,
            if in_this_file == 1 {
                "match"
            } else {
                "matches"
            }
        );
    }

    /// Bring a world-space box to the middle of the board, and make sure it is big
    /// enough to see what it is: a pin four levels down at 8% zoom is a dot.
    fn center_world(&mut self, rect: [f32; 4]) {
        self.need_fit = false;
        let w = (rect[2] - rect[0]).max(1.0);
        let hgt = (rect[3] - rect[1]).max(1.0);
        // the chip the part lives in should read at a legible size, if it has one
        let frame = self
            .lay
            .boxes
            .iter()
            .filter(|b| {
                b.rect[0] <= (rect[0] + rect[2]) * 0.5
                    && (rect[0] + rect[2]) * 0.5 <= b.rect[2]
                    && b.rect[1] <= (rect[1] + rect[3]) * 0.5
                    && (rect[1] + rect[3]) * 0.5 <= b.rect[3]
            })
            .map(|b| ((b.rect[2] - b.rect[0]).max(b.rect[3] - b.rect[1]), b.depth))
            .max_by_key(|(_, d)| *d)
            .map(|(bw, _)| bw)
            .unwrap_or(w.max(hgt));
        let want = (self.avail.x.min(self.avail.y) * 0.55 / frame.max(24.0)).clamp(0.2, 2.2);
        if self.zoom < want {
            self.zoom = want;
        }
        let cx = (rect[0] + rect[2]) * 0.5;
        let cy = (rect[1] + rect[3]) * 0.5;
        self.cam = Vec2::new(
            self.avail.x * 0.5 - cx * self.zoom,
            self.avail.y * 0.5 - cy * self.zoom,
        );
    }

    /// The board's own way of selecting what a result names: a chip is entered, a pin
    /// or a net is selected for the Inspector, and a block of logic is opened or its
    /// signal is put in the Inspector. It is the same thing a click on the board would
    /// have done — a search result should not be a second, weaker kind of handle.
    fn select_board_hit(&mut self, h: &search::BoardHit) {
        match h.kind {
            search::BoardKind::Chip => {
                self.set_chain(h.scope);
                self.zoom_to(h.scope);
            }
            search::BoardKind::Port => {
                if let Some(p) = h.index.and_then(|i| self.lay.ports.get(i)) {
                    let p = p.clone();
                    self.selected = Some(p.loc.clone());
                    self.sel_name = format!("{}.{}", self.sim.scopes[p.scope].path, p.name);
                    self.edit_buf.clear();
                }
            }
            search::BoardKind::Net => {
                if let Some(w) = h.index.and_then(|i| self.lay.wires.get(i)) {
                    let w = w.clone();
                    self.selected = Some(w.loc.clone());
                    self.sel_name = w.label.clone();
                    self.edit_buf.clear();
                }
            }
            search::BoardKind::Gate => {
                let which = match h.index {
                    Some(i) => i,
                    None => return,
                };
                let node = self
                    .lay
                    .gates
                    .get(&h.scope)
                    .and_then(|net| net.nodes.get(which))
                    .cloned();
                let Some(node) = node else { return };
                if node.summary_target.is_some() {
                    self.open_gate_detail(h.scope, which);
                    return;
                }
                // the block itself has no address; the signal it drives does
                if let Some(name) = node.sig.as_deref() {
                    if let Some(sig) = self.sim.scopes[h.scope].signals.get(name).copied() {
                        let w = self.sim.sigs[sig].w;
                        self.selected = Some(Loc {
                            sig,
                            path: Vec::new(),
                            lo: 0,
                            w,
                        });
                        self.sel_name = format!("{}.{}", self.sim.scopes[h.scope].path, name);
                        self.edit_buf.clear();
                    }
                }
            }
        }
    }

    /// Jump to board result `i`: the camera goes to it, and it is selected the way a
    /// click would have selected it.
    fn goto_board_hit(&mut self, i: usize) {
        let Some(h) = self.search_board.get(i).cloned() else {
            return;
        };
        self.select_board_hit(&h);
        if h.kind != search::BoardKind::Chip {
            self.center_world(h.rect);
        }
        self.status = format!("{} — {}", h.name, h.detail);
    }

    /// The search view of the left dock: the box, what it means, what it covers, then
    /// the answers — the files, and the parts of the circuit board the same words
    /// named. The board's results are drawn on the board as well (see
    /// `paint_search_callouts`); this list is the part that does not fit there, and the
    /// way to a match that is off screen.
    fn search_panel(&mut self, ui: &mut egui::Ui, ctx: &Context) {
        let th = self.th;
        let mut changed = false;
        // The rows only record what was picked; opening a tab or moving the camera
        // happens once the list has finished drawing, so nothing in the app is mutated
        // while its own results are on screen mid-list.
        let mut open: Option<(usize, usize)> = None;
        let mut fold: Option<String> = None;
        let mut board_pick: Option<usize> = None;
        let mut step: Option<bool> = None;

        ui.push_id("search-panel", |ui| {
            ui.spacing_mut().item_spacing.y = 5.0;
            // ---- the box ----
            let clear_it = !self.search_query.text.is_empty();
            ui.horizontal(|ui| {
                let want = (ui.available_width() - if clear_it { 24.0 } else { 0.0 }).max(60.0);
                let r = ui.add(
                    egui::TextEdit::singleline(&mut self.search_query.text)
                        .hint_text("find in files")
                        .desired_width(want)
                        .id(search_box_id()),
                );
                if self.search_focus {
                    r.request_focus();
                    self.search_focus = false;
                }
                changed |= r.changed();
                if clear_it
                    && icon_button(
                        ui,
                        &th,
                        Icon::Close,
                        "dismiss the search: the list and the boxes on the board go away",
                        20.0,
                        None,
                    )
                    .clicked()
                {
                    self.clear_search();
                }
                // Enter steps through the matches (Shift+Enter backwards) and keeps the
                // focus, so typing again narrows instead of reaching for the mouse.
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if enter {
                    step = Some(ui.input(|i| i.modifiers.shift));
                    r.request_focus();
                }
                if r.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    self.clear_search();
                }
            });
            // ---- what the box means ----
            ui.horizontal(|ui| {
                if ui
                    .selectable_label(self.search_query.case_sensitive, "Aa")
                    .on_hover_text(search_toggle_hint('A'))
                    .clicked()
                {
                    self.search_query.case_sensitive = !self.search_query.case_sensitive;
                    changed = true;
                }
                if ui
                    .selectable_label(self.search_query.whole_word, "ab|")
                    .on_hover_text(search_toggle_hint('W'))
                    .clicked()
                {
                    self.search_query.whole_word = !self.search_query.whole_word;
                    changed = true;
                }
                let regex_now = self.search_query.mode == search::Mode::Regex;
                if ui
                    .selectable_label(regex_now, ".*")
                    .on_hover_text(search_toggle_hint('R'))
                    .clicked()
                {
                    self.search_query.mode = if regex_now {
                        search::Mode::Plain
                    } else {
                        search::Mode::Regex
                    };
                    changed = true;
                }
                if ui
                    .selectable_label(self.search_board_on, "board")
                    .on_hover_text(
                        "search the circuit board view too: chips, pins, nets, and the logic blocks",
                    )
                    .clicked()
                {
                    self.search_board_on = !self.search_board_on;
                    changed = true;
                }
            });
            // ---- what it covers ----
            ui.horizontal(|ui| {
                egui::ComboBox::from_id_salt("search-scope")
                    .selected_text(format!("in {}", self.search_scope.name()))
                    .show_ui(ui, |ui| {
                        for sc in [
                            SearchScope::Project,
                            SearchScope::Folder,
                            SearchScope::Design,
                            SearchScope::Open,
                        ] {
                            if ui
                                .selectable_value(&mut self.search_scope, sc, sc.name())
                                .on_hover_text(sc.hint())
                                .changed()
                            {
                                changed = true;
                            }
                        }
                    });
                if ui
                    .small_button(if self.search_filters_open {
                        "files ▾"
                    } else {
                        "files ▸"
                    })
                    .on_hover_text("limit the search by name: `*.sv`, `rtl/`, or `target/` to leave out")
                    .clicked()
                {
                    self.search_filters_open = !self.search_filters_open;
                }
            });
            if self.search_filters_open {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("include").color(th.dim).size(11.0));
                    changed |= ui
                        .add(
                            egui::TextEdit::singleline(&mut self.search_query.include)
                                .hint_text("*.sv, rtl/")
                                .desired_width(ui.available_width() - 4.0),
                        )
                        .changed();
                });
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("exclude").color(th.dim).size(11.0));
                    changed |= ui
                        .add(
                            egui::TextEdit::singleline(&mut self.search_query.exclude)
                                .hint_text("target/, *.vcd")
                                .desired_width(ui.available_width() - 4.0),
                        )
                        .changed();
                });
            }
            // ---- the answer ----
            let running = self.search_job.is_some();
            ui.add_space(3.0);
            if let Some(e) = &self.search_report.error {
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(format!("bad pattern: {e}"))
                            .color(th.bad)
                            .size(11.5),
                    );
                    if self.search_query.mode == search::Mode::Regex
                        && ui
                            .small_button("as text")
                            .on_hover_text("stop reading the box as a pattern")
                            .clicked()
                    {
                        self.search_query.mode = search::Mode::Plain;
                        changed = true;
                    }
                });
            } else if running {
                ui.label(
                    egui::RichText::new(format!("searching {} files…", self.search_files))
                        .color(th.dim)
                        .size(11.5),
                );
            } else if self.search_query.blank() {
                let mut hint = "type to search".to_string();
                if let Some(root) = self.project_root.as_ref() {
                    hint = format!(
                        "type to search — {}",
                        root.file_name()
                            .map(|s| s.to_string_lossy().to_string())
                            .unwrap_or_else(|| root.to_string_lossy().to_string())
                    );
                }
                ui.label(egui::RichText::new(hint).color(th.dim).size(11.5));
            } else {
                ui.label(
                    egui::RichText::new(self.search_report.summary())
                        .color(th.text)
                        .size(11.5),
                );
            }
            if self.search_ignored > 0 {
                ui.label(
                    egui::RichText::new(format!(
                        "{} file pattern{} ignored — they did not compile",
                        self.search_ignored,
                        if self.search_ignored == 1 { "" } else { "s" }
                    ))
                    .color(th.warn)
                    .size(11.0),
                );
            }
            let steps = self.search_steps();
            if steps > 0 {
                ui.label(
                    egui::RichText::new(format!(
                        "{} on the board · {}/{} · Enter steps, Shift+Enter goes back",
                        self.search_board.len(),
                        self.search_at.min(steps),
                        steps
                    ))
                    .color(th.dim)
                    .size(10.5),
                );
            }
            // ---- the file results ----
            let rows = search_rows(&self.search_report, &self.search_collapsed);
            egui::ScrollArea::vertical()
                .id_salt("search-results")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let order = self.search_report.order();
                    for row in &rows {
                        match row {
                            SearchRow::File {
                                file,
                                hits,
                                unsaved,
                                collapsed,
                            } => {
                                let f = &self.search_report.files[*file];
                                let name = Path::new(&f.path)
                                    .file_name()
                                    .map(|s| s.to_string_lossy().to_string())
                                    .unwrap_or_else(|| f.rel.clone());
                                let dir = f.rel.rsplit_once('/').map(|(d, _)| d.to_string());
                                if search_file_row(ui, &th, &name, dir.as_deref(), *hits, *collapsed, *unsaved)
                                    .clicked()
                                {
                                    fold = Some(f.rel.clone());
                                }
                            }
                            SearchRow::Hit { file, hit } => {
                                let h = &self.search_report.files[*file].hits[*hit];
                                let flat = order.iter().position(|(f, i)| f == file && i == hit);
                                let here = flat.is_some_and(|p| p == self.search_at);
                                if search_hit_row(ui, &th, h, here).clicked() {
                                    if let Some(p) = flat {
                                        self.search_at = p;
                                    }
                                    open = Some((*file, *hit));
                                }
                            }
                        }
                    }
                    // ---- the board's results ----
                    if self.search_board_on && !self.search_board.is_empty() {
                        ui.add_space(6.0);
                        ui.label(
                            egui::RichText::new(format!(
                                "on the board — {}{}",
                                self.search_board.len(),
                                if self.search_board_more { " (more)" } else { "" }
                            ))
                            .color(th.dim)
                            .size(11.0),
                        );
                        for (i, h) in self.search_board.iter().enumerate() {
                            let off = self.search_report.total;
                            let here = off + i == self.search_at;
                            if search_board_row(ui, &th, h, here).clicked() {
                                self.search_at = off + i;
                                board_pick = Some(i);
                            }
                        }
                    }
                });
        });

        if changed {
            // Debounced: a walk of a thousand files per keystroke is not what typing a
            // word means. The pause is short enough that it reads as instant.
            let now = ctx.input(|i| i.time);
            self.search_due = now + 0.12;
        }
        if let Some(rel) = fold {
            if !self.search_collapsed.remove(&rel) {
                self.search_collapsed.insert(rel);
            }
        }
        if let Some(back) = step {
            let n = self.search_steps();
            self.search_at = cycle(self.search_at, n, back);
            self.walk_current(ctx);
            // Opening the match gave the caret to the editor. The box asks for it back,
            // so Enter can be held down to walk the list instead of losing the second
            // press to the editor's own keys.
            ctx.memory_mut(|m| m.request_focus(search_box_id()));
        }
        if let Some((f, h)) = open {
            self.open_search_hit(ctx, f, h);
        }
        if let Some(i) = board_pick {
            self.goto_board_hit(i);
        }
    }

    /// Move to the match `search_at` is pointing at, opening the file or taking the
    /// camera to the board part as appropriate.
    fn walk_current(&mut self, ctx: &Context) {
        let files = self.search_report.total;
        if self.search_at < files {
            if let Some((f, h)) = self.search_report.order().get(self.search_at).copied() {
                self.open_search_hit(ctx, f, h);
            }
        } else {
            self.goto_board_hit(self.search_at - files);
        }
    }

    /// Point the search at one folder and show the search view: what the Explorer's
    /// "Find in Folder…" asks for. Browsing the tree to a folder and searching it are
    /// the same gesture, so they should end in the same place.
    fn search_folder(&mut self, dir: Option<std::path::PathBuf>) {
        self.search_scope = SearchScope::Folder;
        if let Some(d) = dir {
            self.browser_path = d.to_string_lossy().to_string();
        }
        self.show_browser = true;
        self.side_view = SideView::Search;
        self.search_focus = true;
        // search_due < 0 means "run it as soon as this frame is done"
        self.search_due = -1.0;
        self.run_search();
    }

    /// Ctrl+Shift+F: open the search view, with the word under the caret already in the
    /// box if something is selected in the editor. Starting a search by typing the whole
    /// word again is the friction that makes people not search.
    fn open_search_from_selection(&mut self, ctx: &Context) {
        self.show_browser = true;
        self.side_view = SideView::Search;
        self.search_focus = true;
        let Some(path) = self.active_tab.clone() else {
            return;
        };
        let pane = self.root.leaf_id_for_tab(&path).unwrap_or(self.active_pane);
        let id = editor::widget_id(&path, pane);
        let Some(text) = self.src_cache.get(&path).cloned() else {
            return;
        };
        let range = ctx_selection(ctx, id);
        let Some((a, b)) = range else { return };
        if b <= a || b - a > 120 {
            return;
        }
        let sel: String = text.chars().skip(a).take(b - a).collect();
        if sel.chars().any(|c| c == '\n' || c == '\t') {
            return;
        }
        self.search_query.text = sel;
        self.search_due = -1.0;
    }
    // ---- project / tabs ----
    fn open_file_tab(&mut self, path: &str) {
        if !self.dirty.contains(path) && !self.ext.handles(path) {
            if let Ok(t) = std::fs::read_to_string(path) {
                self.src_cache.insert(path.to_string(), t);
            }
            // refresh the git baseline on (re)open so external commits/stashes
            // made elsewhere are reflected in the gutter.
            self.gutter_cache.remove(path);
            self.git_baseline.remove(path);
        }
        if !self.open_files.iter().any(|f| f == path) {
            self.open_files.push(path.to_string());
        }
        if let Some(leaf) = self.root.find_leaf_mut(self.active_pane) {
            if !leaf.tabs.iter().any(|f| f == path) {
                leaf.tabs.push(path.to_string());
            }
            leaf.active_tab = Some(path.to_string());
        }
        self.active_tab = Some(path.to_string());
        self.sync_view_mode();
    }

    /// Split the focused pane along `dir` into two leaves (VS Code Ctrl+\ or
    /// the split buttons). The new pane starts empty, like a fresh group.
    fn split_active(&mut self, dir: SplitDir) {
        let id = self.active_pane;
        let new_id = self.next_pane_id;
        self.next_pane_id += 1;
        // VS Code duplicates the current editor into the new group: seed the
        // new leaf with the focused leaf's open tabs and active tab.
        let seed = match self.root.find_leaf(id) {
            Some(l) => {
                let tabs = l.tabs.clone();
                let active = l.active_tab.clone();
                (tabs, active)
            }
            None => return,
        };
        fn go(
            p: &mut Pane,
            id: u32,
            dir: SplitDir,
            new_id: u32,
            seed: &(Vec<String>, Option<String>),
        ) -> bool {
            match p {
                Pane::Leaf(l) if l.id == id => {
                    let old = std::mem::replace(l, Leaf::new(u32::MAX));
                    let first = Box::new(Pane::Leaf(old));
                    let mut new_leaf = Leaf::new(new_id);
                    new_leaf.tabs = seed.0.clone();
                    new_leaf.active_tab = seed.1.clone();
                    let second = Box::new(Pane::Leaf(new_leaf));
                    *p = Pane::Group(Group {
                        id,
                        dir,
                        split: 0.5,
                        first,
                        second,
                    });
                    true
                }
                Pane::Group(g) => {
                    go(&mut g.first, id, dir, new_id, seed)
                        || go(&mut g.second, id, dir, new_id, seed)
                }
                _ => false,
            }
        }
        if go(&mut self.root, id, dir, new_id, &seed) {
            self.active_pane = new_id;
            self.sync_active_tab();
        }
    }

    /// Focus the n-th leaf (1-based) in VS Code order.
    fn focus_group(&mut self, n: usize) {
        let mut ids = Vec::new();
        self.root.leaf_ids(&mut ids);
        if let Some(&id) = ids.get(n.wrapping_sub(1)) {
            self.active_pane = id;
            self.sync_active_tab();
        }
    }

    /// Reorder one tab, and move it between panes if it was dropped in another
    /// one. `at` is an index into the strip as it was drawn — the caret position —
    /// so when the tab lands in the pane it came from, taking it out first shifts
    /// every index after it left by one, and the target has to follow. Without
    /// that adjustment a tab dragged one place right ends up two places right.
    fn move_tab(&mut self, from: u32, path: &str, to: u32, at: usize) {
        let idx = match self.root.find_leaf(from) {
            Some(l) => l.tabs.iter().position(|f| f == path),
            None => None,
        };
        let Some(idx) = idx else {
            // the tab closed under the drag: nothing to put down
            return;
        };
        let in_dest = self
            .root
            .find_leaf(to)
            .is_some_and(|l| l.tabs.iter().any(|f| f == path));
        if from != to {
            if let Some(l) = self.root.find_leaf_mut(from) {
                l.tabs.remove(idx);
                if l.active_tab.as_deref() == Some(path) {
                    // the pane being left keeps a tab open: its neighbour, not the
                    // one being carried away
                    l.active_tab = if l.tabs.is_empty() {
                        None
                    } else {
                        Some(l.tabs[idx.min(l.tabs.len() - 1)].clone())
                    };
                }
            }
            if let Some(l) = self.root.find_leaf_mut(to) {
                if !in_dest {
                    let at = at.min(l.tabs.len());
                    l.tabs.insert(at, path.to_string());
                }
                l.active_tab = Some(path.to_string());
            }
        } else {
            let mut at = at;
            if at > idx {
                at -= 1;
            }
            if let Some(l) = self.root.find_leaf_mut(from) {
                l.tabs.remove(idx);
                let at = at.min(l.tabs.len());
                l.tabs.insert(at, path.to_string());
                l.active_tab = Some(path.to_string());
            }
        }
        // the pane the tab was dropped into is the one being worked in
        self.active_pane = to;
        self.root.prune();
        let mut ids = Vec::new();
        self.root.leaf_ids(&mut ids);
        if !ids.contains(&self.active_pane) {
            self.active_pane = ids.first().copied().unwrap_or(self.root.id());
        }
        self.sync_active_tab();
        self.sync_open_files();
    }

    /// Make the flat list of open files follow the order the strips actually draw.
    /// The session saves that list, not the pane tree (panes are rebuilt lazily), so
    /// it is the only tab order that outlives a restart — and a tab dragged to a new
    /// place should come back in the place it was left.
    fn sync_open_files(&mut self) {
        let mut ids = Vec::new();
        self.root.leaf_ids(&mut ids);
        let mut order: Vec<String> = Vec::new();
        for id in ids {
            if let Some(l) = self.root.find_leaf(id) {
                for t in &l.tabs {
                    if !order.iter().any(|f| f == t) {
                        order.push(t.clone());
                    }
                }
            }
        }
        // a file the app holds open without a tab for it is not dropped
        for f in std::mem::take(&mut self.open_files) {
            if !order.iter().any(|g| g == &f) {
                order.push(f);
            }
        }
        self.open_files = order;
    }

    /// Copy the focused leaf's active tab into the global mirror field.
    fn sync_active_tab(&mut self) {
        self.active_tab = self
            .root
            .find_leaf(self.active_pane)
            .and_then(|l| l.active_tab.clone());
        self.sync_view_mode();
    }

    /// The middle area keeps the view of the file in front of you. Leaving a tab writes
    /// down what was on screen for it; coming back puts that back — so the circuit board
    /// you opened does not disappear because you looked at another file in the tree, and a
    /// file you had open in code does not turn into a board on its own. A file seen for the
    /// first time keeps whatever view is already up, which is what makes opening something
    /// a lookup rather than a change of scenery.
    fn sync_view_mode(&mut self) {
        if self.view_tab != self.active_tab {
            if let Some(prev) = self.view_tab.take() {
                // `center` is still the view of the file being left
                self.view_modes.insert(prev, self.center);
            }
            if let Some(&seen) = self
                .active_tab
                .as_ref()
                .and_then(|t| self.view_modes.get(t))
            {
                self.set_center(seen);
            }
            self.view_tab = self.active_tab.clone();
        } else if let Some(t) = self.active_tab.clone() {
            // same file: keep the note current, so a session saved without a tab change in
            // between still records the view that is up
            self.view_modes.insert(t, self.center);
        }
    }

    /// Put a view on screen, keeping the "back to the single view I was using" memory of a
    /// split view sensible.
    fn set_center(&mut self, c: Center) {
        if c == Center::Both && self.center != Center::Both {
            self.was_center = self.center;
        }
        self.center = c;
    }

    /// Draw the editor-pane tree (one tab bar + editor per leaf) inside the
    /// available area, with draggable dividers between split panes.
    fn render_panes(&mut self, ui: &mut egui::Ui, ctx: &Context) {
        let th = self.th;

        // Phase 1: geometry. Compute each leaf's rect and every divider band.
        let area = ui.available_rect_before_wrap();
        let mut leaves: Vec<(u32, Rect)> = Vec::new();
        let mut divs: Vec<(u32, SplitDir, f32, f32, f32)> = Vec::new();
        self.root.collect_rects(area, &mut leaves, &mut divs);

        // Phase 2: draw + interact, with disjoint mutable borrows of App fields.
        let mut to_close: Vec<(u32, String)> = Vec::new();
        // Tab context-menu actions (Close All / Others / Right / Saved / Copy).
        let mut to_ops: Vec<(u32, TabOp)> = Vec::new();
        // Ctrl+Click go-to-definition requests: (path, char offset) collected
        // from each pane this frame, resolved once after drawing.
        let mut goto_requests: Vec<(String, usize)> = Vec::new();
        {
            let Self {
                root,
                src_cache,
                dirty,
                dirty_since,
                confirm_close,
                active_pane,
                ext,
                gutter_cache,
                git_baseline,
                sim,
                index,
                loaded,
                fold_cache,
                diag_cache,
                follow_cache,
                ..
            } = self;
            for &(id, r) in &leaves {
                let mut rui = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(r)
                        .id_salt(("pane", id))
                        .layout(egui::Layout::top_down(egui::Align::Min)),
                );
                rui.spacing_mut().item_spacing = Vec2::ZERO;
                let leaf = match root.find_leaf_mut(id) {
                    Some(l) => l,
                    None => continue,
                };
                let pane_active = id == *active_pane;
                let want_focus = draw_leaf(
                    &mut rui,
                    &th,
                    leaf,
                    src_cache,
                    dirty,
                    dirty_since,
                    confirm_close,
                    ext,
                    ctx,
                    pane_active,
                    &mut to_close,
                    &mut to_ops,
                    gutter_cache,
                    git_baseline,
                    sim,
                    index,
                    *loaded,
                    &mut goto_requests,
                    fold_cache,
                    diag_cache,
                    follow_cache,
                    &self.editor_opts,
                );
                // click-to-focus, and keyboard focus follows the focused editor
                if want_focus
                    || leaf
                        .active_tab
                        .as_deref()
                        .is_some_and(|t| editor::has_focus(ctx, t, id))
                {
                    *active_pane = id;
                }
            }
            // Draggable dividers: adjust each group's split fraction.
            for &(gid, dir, axis0, axis1, c) in &divs {
                let (strip, horiz) = match dir {
                    SplitDir::Columns => (
                        Rect::from_min_max(
                            Pos2::new(c - Pane::DIV * 0.5, area.min.y),
                            Pos2::new(c + Pane::DIV * 0.5, area.max.y),
                        ),
                        true,
                    ),
                    SplitDir::Rows => (
                        Rect::from_min_max(
                            Pos2::new(area.min.x, c - Pane::DIV * 0.5),
                            Pos2::new(area.max.x, c + Pane::DIV * 0.5),
                        ),
                        false,
                    ),
                };
                let resp = ui.interact(strip, ui.id().with(("svdiv", gid)), Sense::drag());
                let hot = resp.hovered() || resp.dragged();
                ui.painter().rect_filled(
                    Rect::from_min_max(
                        strip.min
                            + Vec2::new(
                                if horiz { 2.0 } else { 0.0 },
                                if horiz { 0.0 } else { 2.0 },
                            ),
                        strip.max
                            - Vec2::new(
                                if horiz { 2.0 } else { 0.0 },
                                if horiz { 0.0 } else { 2.0 },
                            ),
                    ),
                    0.0,
                    if hot {
                        th.accent.gamma_multiply(0.6)
                    } else {
                        th.border.gamma_multiply(0.6)
                    },
                );
                if resp.hovered() {
                    ctx.set_cursor_icon(if horiz {
                        egui::CursorIcon::ResizeHorizontal
                    } else {
                        egui::CursorIcon::ResizeVertical
                    });
                }
                if resp.dragged() {
                    let usable = (axis1 - axis0 - Pane::DIV).max(1.0);
                    let p = resp.interact_pointer_pos().unwrap_or(Pos2::ZERO);
                    let newf = (if horiz { p.x - axis0 } else { p.y - axis0 }) / usable;
                    root.adjust_split(gid, newf.clamp(0.1, 0.9));
                }
            }
            // Active-pane border on top of the child UIs.
            if let Some(&(_, r)) = leaves.iter().find(|(id, _)| *id == *active_pane) {
                ui.painter().rect_stroke(
                    r,
                    0.0,
                    Stroke::new(1.0, th.accent),
                    egui::StrokeKind::Middle,
                );
            }
        }

        // Phase 3: apply deferred tab closes + context-menu ops (full App
        // methods).
        for (pane, f) in to_close {
            self.close_tab_in(pane, &f);
        }
        for (pane, op) in to_ops {
            self.tab_op(ctx, pane, op);
        }
        self.root.prune();
        // Ctrl+Click go-to-definition: resolve each request, open the target
        // file and jump its editor to the definition.
        if !goto_requests.is_empty() {
            for (path, off) in goto_requests {
                self.goto_definition(ctx, &path, off);
            }
        }
        self.sync_active_tab();
    }

    /// Resolve the identifier at `off` in `path` to its definition and open/jump
    /// to it (Ctrl+Click / F12). Reports the result in the status bar.
    fn goto_definition(&mut self, ctx: &Context, path: &str, off: usize) {
        let Some(text) = self.src_cache.get(path).cloned() else {
            return;
        };
        let targets = self.index.goto(path, off, &text);
        let Some(t) = targets.into_iter().next() else {
            self.status = "no definition found".into();
            return;
        };
        self.reveal(ctx, &t.path, &t.def);
    }

    /// Show a declaration to the person: open the file that holds it if it is not on
    /// screen, move the pane showing it to that file, put the caret on the name, and
    /// say where the jump landed. Ctrl+Click in the editor, F12, and Ctrl+Click on a
    /// circuit-board chip all end up here, so a jump behaves the same wherever it
    /// started and the target file never needs to have been opened before.
    fn reveal(&mut self, ctx: &Context, path: &str, def: &index::Def) {
        if !self.file_open_anywhere(path) {
            self.open_file_tab(path);
        }
        let pane = self.root.leaf_id_for_tab(path).unwrap_or(self.active_pane);
        if let Some(leaf) = self.root.find_leaf_mut(pane) {
            leaf.active_tab = Some(path.to_string());
            let id = leaf.id;
            editor::jump(ctx, &mut leaf.editor, path, id, def.start, def.end);
        }
        self.active_pane = pane;
        self.status = format!(
            "→ {}:{} ({} {})",
            short_name(path),
            def.line,
            def_kind_word(def.kind),
            def.name
        );
    }

    /// The module chip a click on the canvas would act on: the deepest one under a
    /// world point, ignoring generate-block outlines, which are not instances. The
    /// double-click dive and the Ctrl+Click follow share this so the chip the board
    /// underlines is the chip the board opens.
    fn box_at(&self, wp: Pos2) -> Option<usize> {
        let mut best: Option<(usize, usize)> = None; // (scope, depth)
        for b in self.lay.boxes.iter().filter(|b| !b.is_gen) {
            let r = Rect::from_min_max(
                Pos2::new(b.rect[0], b.rect[1]),
                Pos2::new(b.rect[2], b.rect[3]),
            );
            if r.contains(wp) && best.map(|(_, d)| b.depth > d).unwrap_or(true) {
                best = Some((b.scope, b.depth));
            }
        }
        best.map(|(s, _)| s)
    }

    /// Ctrl+Click on a circuit-board chip: go out to the source that declares the
    /// module the chip instantiates — the other direction from a double-click, which
    /// dives into the instance. The board knows a chip's module *type*, so this asks
    /// the index by name rather than by a name written in a buffer. When nothing
    /// declares that module the status bar says so instead of doing nothing: the
    /// declaration may live in a file outside the project folder, never indexed.
    fn follow_module(&mut self, ctx: &Context, sid: usize) {
        let Some((_, t)) = self.board_follow.clone().filter(|(s, _)| *s == sid) else {
            return;
        };
        // The board is not thrown away to show the code: a jump from a chip keeps the
        // board on screen and opens the source beside it.
        if self.center == Center::Board {
            self.center = Center::Both;
        }
        self.reveal(ctx, &t.path, &t.def);
    }

    /// Say which chip under the pointer can be followed out to its source, and put
    /// that answer where the drawing, the hover text and the click can all use it.
    fn board_follow_at(&mut self, pp: Option<Pos2>) {
        self.board_follow = None;
        let Some(sid) = pp.map(|p| self.box_at(self.to_world(p))).flatten() else {
            return;
        };
        let Some(sc) = self.sim.scopes.get(sid) else {
            return;
        };
        if sc.is_gen || sid == self.sim.top {
            return;
        }
        // The module type, not the instance name, is what a declaration is filed
        // under; an instance of an unnamed (anonymous) module has nothing to follow.
        if sc.module.is_empty() {
            return;
        }
        if let Some(t) = self.index.find_module(&sc.module, None) {
            self.board_follow = Some((sid, t));
        }
    }

    /// Close a tab in the *given* pane only (VS Code: each group has its own
    /// open editors). Global state is dropped once no pane still shows `path`.
    fn close_tab_in(&mut self, pane: u32, path: &str) {
        if self.dirty.contains(path)
            && !self
                .confirm_close
                .as_ref()
                .is_some_and(|s| s.contains(path))
        {
            self.confirm_close = Some(std::collections::HashSet::from([path.to_string()]));
            self.status = format!(
                "{} has unsaved changes — Ctrl+S to save, or close again to discard",
                short_name(path)
            );
            return;
        }
        self.confirm_close = None;
        self.discard_tab_in(pane, path);
    }

    /// Remove one tab from `pane` with no unsaved-changes gate: `close_tab_in`
    /// calls this after confirming a single dirty file, and `tab_op` calls it
    /// for every file in a batch once the whole batch is acknowledged.
    fn discard_tab_in(&mut self, pane: u32, path: &str) {
        // remove the tab only from the clicked pane
        if let Some(leaf) = self.root.find_leaf_mut(pane) {
            let was_active = leaf.active_tab.as_deref() == Some(path);
            leaf.tabs.retain(|f| f != path);
            if was_active {
                leaf.active_tab = leaf.tabs.last().cloned();
            }
        }
        self.root.prune();
        // keep active_pane valid after pruning
        let mut ids = Vec::new();
        self.root.leaf_ids(&mut ids);
        if !ids.contains(&self.active_pane) {
            self.active_pane = ids.first().copied().unwrap_or(self.root.id());
        }
        // only discard global state if no pane still has this file open
        if !self.file_open_anywhere(path) {
            self.dirty.remove(path);
            self.dirty_since.remove(path);
            self.open_files.retain(|f| f != path);
            self.src_cache.remove(path);
            self.ext.close(path);
        }
        self.sync_active_tab();
    }

    /// Apply a tab context-menu action to one pane: Close, Close All, Close
    /// Saved, Close Others, Close to the Right, or Copy Path. Close variants
    /// gate on unsaved edits — the first attempt names how many files would be
    /// discarded, and repeating the action (nothing changed in between) closes
    /// the whole batch, like VS Code.
    fn tab_op(&mut self, ctx: &Context, pane: u32, op: TabOp) {
        let tabs = match self.root.find_leaf(pane) {
            Some(l) => l.tabs.clone(),
            None => return,
        };
        match op {
            TabOp::CopyPath(p) => {
                ctx.copy_text(p.clone());
                self.status = "copied absolute path".into();
                return;
            }
            TabOp::MoveTab { from, path, to, at } => {
                self.move_tab(from, &path, to, at);
                return;
            }
            _ => {}
        }
        // Index of the tab the menu was opened on (menu is stale if it's gone).
        let anchor = match &op {
            TabOp::Close(p) | TabOp::CloseOthers(p) | TabOp::CloseToRight(p) => {
                tabs.iter().position(|f| f == p)
            }
            _ => None,
        };
        let targets: Vec<String> = match (&op, anchor) {
            (TabOp::Close(_), Some(i)) => vec![tabs[i].clone()],
            (TabOp::CloseAll, _) => tabs.clone(),
            (TabOp::CloseSaved, _) => tabs
                .iter()
                .filter(|f| !self.dirty.contains(f.as_str()))
                .cloned()
                .collect(),
            (TabOp::CloseOthers(_), Some(i)) => tabs
                .iter()
                .enumerate()
                .filter(|(j, _)| *j != i)
                .map(|(_, f)| f.clone())
                .collect(),
            (TabOp::CloseToRight(_), Some(i)) if i + 1 < tabs.len() => tabs[i + 1..].to_vec(),
            _ => return,
        };
        if targets.is_empty() {
            return;
        }
        // One confirmation covers the entire batch of dirty files.
        let dirty: std::collections::HashSet<String> = targets
            .iter()
            .filter(|f| self.dirty.contains(f.as_str()))
            .cloned()
            .collect();
        if !dirty.is_empty() && self.confirm_close.as_ref() != Some(&dirty) {
            let n = dirty.len();
            self.confirm_close = Some(dirty);
            self.status = if targets.len() == 1 {
                format!(
                    "{} has unsaved changes — Ctrl+S to save, or close again to discard",
                    short_name(&targets[0])
                )
            } else {
                format!(
                    "{} open files have unsaved changes — Ctrl+S to save, or close again to discard",
                    n
                )
            };
            return;
        }
        self.confirm_close = None;
        for f in targets {
            self.discard_tab_in(pane, &f);
        }
    }

    /// True if any leaf still lists `path` among its open tabs.
    fn file_open_anywhere(&self, path: &str) -> bool {
        fn go(p: &Pane, path: &str) -> bool {
            match p {
                Pane::Leaf(l) => l.tabs.iter().any(|f| f == path),
                Pane::Group(g) => go(&g.first, path) || go(&g.second, path),
            }
        }
        go(&self.root, path)
    }

    fn close_tab(&mut self, path: &str) {
        if self.dirty.contains(path)
            && !self
                .confirm_close
                .as_ref()
                .is_some_and(|s| s.contains(path))
        {
            self.confirm_close = Some(std::collections::HashSet::from([path.to_string()]));
            self.status = format!(
                "{} has unsaved changes — Ctrl+S to save, or close again to discard",
                short_name(path)
            );
            return;
        }
        self.confirm_close = None;
        self.dirty.remove(path);
        self.dirty_since.remove(path);
        self.open_files.retain(|f| f != path);
        self.src_cache.remove(path);
        self.ext.close(path);
        // remove the tab from every leaf that shows it and fix each leaf's active tab
        fn drop(p: &mut Pane, path: &str) {
            match p {
                Pane::Leaf(l) => {
                    let was_active = l.active_tab.as_deref() == Some(path);
                    l.tabs.retain(|f| f != path);
                    if was_active {
                        l.active_tab = l.tabs.last().cloned();
                    }
                }
                Pane::Group(g) => {
                    drop(&mut g.first, path);
                    drop(&mut g.second, path);
                }
            }
        }
        drop(&mut self.root, path);
        self.root.prune();
        // keep active_pane valid after pruning
        let mut ids = Vec::new();
        self.root.leaf_ids(&mut ids);
        if !ids.contains(&self.active_pane) {
            self.active_pane = ids.first().copied().unwrap_or(self.root.id());
        }
        self.sync_active_tab();
    }

    /// The middle of the window: the editors, the circuit board, or the two of
    /// them sharing the space. Split out of `ui` because a headless test can
    /// check that a split really gives the board a half instead of the whole.
    /// The card an empty window shows instead of a blank canvas. It answers the
    /// three questions a first run asks — what do I open, where is everything, how do
    /// I make it move — and then gets out of the way: as soon as a design or a file is
    /// on screen, `welcome_wanted` is false and the card is gone.
    fn welcome(&mut self, ui: &mut egui::Ui) {
        let th = self.th;
        let busy = self.dlg.pending();
        let recents = std::mem::take(&mut self.recents);
        let example = bundled_example();
        let chose = welcome_card(
            ui,
            &th,
            &about::BUILD.version_line(),
            &recents,
            example.as_deref(),
            busy,
        );
        self.recents = recents;
        match chose {
            Welcome::Nothing => {}
            Welcome::OpenFolder => self.open_folder_dialog(),
            Welcome::OpenDesign => self.open_design_dialog(),
            Welcome::NewDesign => self.new_design_dialog(),
            Welcome::Recent(p) => self.open_folder(p),
            Welcome::Demo(f) => {
                self.load_file(&f);
                if let Some(dir) = std::path::Path::new(&f).parent() {
                    self.set_root(dir.to_path_buf());
                }
                self.center_on_board();
                self.status = format!("loaded {f} — press Space to run, → to step");
            }
        }
    }

    fn center_view(&mut self, ui: &mut egui::Ui, ctx: &Context) {
        if welcome_wanted(
            !self.loaded && self.lay.boxes.is_empty(),
            self.open_files.len(),
        ) {
            self.welcome(ui);
            return;
        }
        match self.center {
            Center::Source => self.render_panes(ui, ctx),
            Center::Board => self.board_area(ui, ctx),
            Center::Both => {
                // The board goes in a panel inside the centre, so each half gets
                // its own clip rect (neither paints over the other) and the panel
                // brings its own divider: it drags, and the fraction is remembered.
                if self.board_right {
                    egui::Panel::right("svboard-half-board-right")
                        .resizable(true)
                        .min_size(200.0)
                        .default_size((ui.available_width() * 0.52).max(300.0))
                        .show_inside(ui, |ui| self.board_area(ui, ctx));
                } else {
                    egui::Panel::bottom("svboard-half-board-bottom")
                        .resizable(true)
                        .min_size(150.0)
                        .default_size((ui.available_height() * 0.52).max(240.0))
                        .show_inside(ui, |ui| self.board_area(ui, ctx));
                }
                self.render_panes(ui, ctx);
            }
        }
    }

    /// The circuit board canvas: the painter, the minimap and the diagnostics
    /// overlay over it. Drawn into the centre, or into a panel beside the editors
    /// in the split view — which is why it takes the `ui` rather than assuming the
    /// whole middle of the window.
    fn board_area(&mut self, ui: &mut egui::Ui, ctx: &Context) {
        let th = self.th;
        self.avail = ui.available_size();
        if self.need_fit {
            self.fit_view();
        }
        let (resp, painter) = ui.allocate_painter(self.avail, Sense::click_and_drag());
        let rect = resp.rect;
        self.origin = rect.min.to_vec2();
        painter.rect_filled(rect, 0.0, th.board);
        // Navigation minimap (bottom-right overlay): allocated after the
        // canvas so it sits above it in the hover stack — pressing on it
        // drags its viewport, not the board underneath.
        let mm = self.minimap_rect(rect);
        let mresp = mm.map(|m| ui.allocate_rect(m, Sense::click_and_drag()));
        // The diagnostics overlay sits above the canvas in the hover
        // stack as well: hovering a problem does not hover a net under it,
        // clicking one opens its line instead of probing a port, and
        // right-clicking one copies it. That is why its rows are allocated
        // here and only painted after the board (see `notice_alloc`).
        let nl = self.notice_alloc(ui, &painter, rect);
        self.paint_board(&resp, &painter, rect, ctx);
        self.notice_layer(nl, &painter, ctx);
        if let (Some(m), Some(mr)) = (mm, mresp) {
            let hot = mr.hovered() || mr.dragged();
            if hot {
                ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            self.minimap_navigate(&mr, m, ctx);
            self.paint_minimap(&painter, rect, m, hot);
        }
    }

    /// Put the code on screen — but never undo a split view the person asked
    /// for: opening a file in a split leaves the split alone.
    fn center_on_code(&mut self) {
        if self.center == Center::Board {
            self.center = Center::Source;
        }
    }

    /// Put the circuit board on screen, again leaving a split view as it was.
    fn center_on_board(&mut self) {
        if self.center == Center::Source {
            self.center = Center::Board;
        }
    }

    /// The source and its circuit render in one window. Turning it off goes back
    /// to whichever single view was up before, not to a fixed one.
    fn toggle_split_view(&mut self) {
        match self.center {
            Center::Both => self.center = self.was_center,
            other => {
                self.was_center = other;
                self.center = Center::Both;
            }
        }
    }

    /// Move the board to the other side of the split (right ↔ below), which is
    /// the adjustment a narrow-tall window and a wide-short one need different
    /// — and open the split if it is not open yet.
    fn flip_board_side(&mut self) {
        self.board_right = !self.board_right;
        if self.center != Center::Both {
            self.toggle_split_view();
        }
    }

    fn save_file(&mut self, path: &str) {
        self.hdl_index_at = 0.0;
        let Some(text) = self.src_cache.get(path) else {
            return;
        };
        match std::fs::write(path, text) {
            Ok(_) => {
                self.dirty.remove(path);
                self.dirty_since.remove(path);
                self.gutter_cache.remove(path);
                self.git_baseline.remove(path);
                self.status = format!("saved {}", short_name(path));
                self.ext.note_saved(path);
                if self.cfg.is_settings_path(path) {
                    self.cfg.reload();
                    self.apply_settings();
                    self.settings_json_stale = true;
                    self.settings_json_msg = Some(format!("saved — {}", short_name(path)));
                }
                // The board is a picture of this code, so saving the code redraws
                // the picture: no ⟲ Reload to remember, no stale wires.
                let mut dirty: Vec<String> = self.dirty.iter().cloned().collect();
                dirty.sort();
                let busy = self.running || self.script_running();
                match save_refresh(
                    self.loaded,
                    busy,
                    self.cur_key.as_deref(),
                    &self.files.clone(),
                    &dirty,
                    path,
                ) {
                    OnSave::Ignore => {}
                    OnSave::Unsaved(n) => {
                        self.status = format!(
                            "saved {} — {} source(s) of this design still unsaved, so the board was left alone (⟲ Reload to build from disk)",
                            short_name(path),
                            n
                        );
                    }
                    OnSave::Busy => {
                        self.status = format!(
                            "saved {} — board not rebuilt while the design is running (⟲ Reload to apply)",
                            short_name(path)
                        );
                    }
                    OnSave::Rebuild | OnSave::Filelist => {
                        // a design that no longer elaborates keeps the board it
                        // had, and `load_files` has said what is wrong with the
                        // source that does not parse
                        if self.refresh_board_render() {
                            self.status = format!("saved {} — board rebuilt", short_name(path));
                        }
                    }
                }
            }
            Err(e) => self.status = format!("cannot save {path}: {e}"),
        }
    }

    /// Re-elaborate the design the board is showing, so the render matches the
    /// source that is now on disk, and put back everything the person had
    /// arranged. Names and numbers survive a rebuild — scope ids, `Loc`s and
    /// recorded samples do not, so time and values restart at reset and the
    /// Console/status say which design the new one is.
    fn refresh_board_render(&mut self) -> bool {
        let Some(key) = self.cur_key.clone() else {
            return false;
        };
        // what the board looked like, in terms a new model can answer
        let drill = self.scope_path(self.focus);
        let sel = (!self.sel_name.is_empty()).then(|| self.sel_name.clone());
        let views = self.remembered_wave_views();
        // the rows of a VCD being read are not this design's, and the live rows
        // stashed behind them are: keep both by name
        let file = self.wave_file.clone();
        let live: Vec<session::WaveView> = if file.is_some() {
            self.wave_live
                .iter()
                .map(|w| session::WaveView {
                    name: w.name.clone(),
                    base: None,
                    invert: false,
                    alias: w.alias.clone(),
                    color: w.color,
                })
                .collect()
        } else {
            Vec::new()
        };
        let (zoom, cam, running, rate) = (self.zoom, self.cam, self.running, self.rate_mhz);
        let sources = self.files.clone();

        let rebuilt = if key.ends_with(".f") {
            // a filelist may name different files now, so it is read again
            self.load_file(&key);
            self.cur_stamp.is_some() && self.cur_key.as_deref() == Some(key.as_str())
        } else {
            self.load_files(&sources, &key)
        };
        if !rebuilt {
            return false;
        }
        // the framing they set, not a fresh fit-to-window
        self.need_fit = false;
        self.zoom = zoom;
        self.cam = cam;
        // drill back into the scope they were inside, if it is still there
        if let Some(want) = drill
            && let Some(sc) = self.sim.scopes.iter().position(|s| s.path == want)
        {
            let mut chain = vec![sc];
            let mut cur = self.sim.scopes[sc].parent;
            while cur != usize::MAX && cur != self.sim.top {
                chain.push(cur);
                cur = self.sim.scopes[cur].parent;
            }
            chain.push(self.sim.top);
            chain.reverse();
            self.path_chain = chain;
            self.focus = sc;
        }
        if let Some(name) = sel
            && let Some(loc) = self.loc_by_name(&name)
        {
            self.selected = Some(loc);
            self.sel_name = name;
        }
        // the flip-flop blink trackers still hold the old model's values, which
        // would flash a ring for a change that happened in a design no longer here
        self.node_val.clear();
        self.node_blink.clear();
        if file.is_some() {
            self.restore_waveforms(&live);
        } else {
            self.restore_waveforms(&views);
        }
        // a design that was stepping keeps stepping: the edit is now part of the
        // run the person is watching
        self.rate_mhz = rate;
        self.running = running;
        true
    }

    fn save_all(&mut self) {
        for f in self.dirty.clone() {
            self.save_file(&f);
        }
    }

    fn load_active_tab(&mut self) {
        if let Some(t) = self.active_tab.clone() {
            if t.ends_with(".sv") || t.ends_with(".v") || t.ends_with(".f") {
                self.save_all();
                self.load_file(&t);
            }
        }
    }

    /// Switching to a Verilog tab makes it the design automatically; failures
    /// only update the status line and keep the previous design running.
    ///
    /// A tab that is already one of the sources of the design on screen is not a new design: it
    /// is a piece of the one that is there. Re-loading it alone would throw the rest of the
    /// hierarchy away — the session restore hit exactly that, coming back with `top.sv` +
    /// `part.sv` open and `part.sv` active, which turned a two-module board into a one-module
    /// board and re-resolved every waveform row against the smaller model. Reading a sibling
    /// source is what drilling into a child on the board is for.
    fn auto_load_active_tab(&mut self) {
        let Some(t) = self.active_tab.clone() else {
            return;
        };
        let is_hdl = t.ends_with(".sv") || t.ends_with(".v");
        if !is_hdl
            || (self.loaded && self.cur_key.as_deref() == Some(t.as_str()))
            || self.files.iter().any(|f| f == &t)
        {
            return;
        }
        if self.dirty.contains(&t) {
            self.save_file(&t);
        }
        self.switch_design(&t);
    }

    fn open_edit_modal(&mut self) {
        if !self.loaded || self.focus == usize::MAX {
            return;
        }
        self.edit_modal = Some(EditModal {
            scope: self.focus,
            fmt: self.insp_fmt,
            ..Default::default()
        });
    }

    /// Validate every staged edit, then write them all and settle the design
    /// once so combinational logic and the waveforms reflect the new state.
    fn apply_edit_modal(&mut self, m: &mut EditModal) -> usize {
        m.errs.clear();
        let mut writes: Vec<(usize, Vec<bool>)> = Vec::new();
        for (&sid, (orig, text)) in &m.rows {
            if orig == text {
                continue;
            }
            match parse_wide(text, self.sim.sigs[sid].w) {
                Ok(bits) => writes.push((sid, bits)),
                Err(e) => {
                    m.errs.insert(sid, e);
                }
            }
        }
        if !m.errs.is_empty() {
            self.status = format!("{} invalid value(s); nothing applied", m.errs.len());
            return 0;
        }
        let n = writes.len();
        for (sid, bits) in writes {
            let w = self.sim.sigs[sid].w;
            let signed = self.sim.sigs[sid].signed;
            // GUI value entry only accepts fully known values, so all bits
            // are Zero/One; map them into the four-state value model.
            let bits: Vec<Bit> = bits
                .into_iter()
                .map(|b| if b { Bit::One } else { Bit::Zero })
                .collect();
            self.sim.write_loc(
                &Loc {
                    sig: sid,
                    path: vec![],
                    lo: 0,
                    w,
                },
                Val { bits, signed },
            );
        }
        self.sim.settle();
        self.sample_all();
        for (&sid, row) in m.rows.iter_mut() {
            if row.0 != row.1 {
                let w = self.sim.sigs[sid].w;
                let txt = self
                    .sim
                    .read(&Loc {
                        sig: sid,
                        path: vec![],
                        lo: 0,
                        w,
                    })
                    .fmt_hex();
                *row = (txt.clone(), txt);
            }
        }
        self.status = format!("applied {n} value change(s)");
        n
    }

    /// Move every row of an open group editor to another base, converting what is
    /// written in it. Returns what the new text could not say — a number that does
    /// not fit its signal, spelled out per signal — for the status bar.
    fn rebase_edit_rows(&mut self, m: &mut EditModal, fmt: waves::Fmt) -> Option<String> {
        m.fmt = fmt;
        let mut notes = Vec::new();
        let want: Vec<(usize, usize, bool, String)> = m
            .rows
            .keys()
            .map(|sid| {
                let sg = &self.sim.sigs[*sid];
                (*sid, sg.w, sg.signed, sg.name.clone())
            })
            .collect();
        for (sid, w, signed, name) in want {
            if let Some(entry) = m.rows.get_mut(&sid) {
                // A row nobody has typed in is simply drawn again in the new base —
                // that is what switching base means for it, and it covers a value
                // that is `x`, which no base can be asked to convert. A row someone
                // *has* typed in is converted, because the number they wrote is
                // theirs, not the one on the wire.
                let clean = entry.0 == entry.1;
                let text = if clean {
                    let v = self.sim.read(&Loc {
                        sig: sid,
                        path: vec![],
                        lo: 0,
                        w,
                    });
                    values::edit_text(fmt, w, signed, &v.bits)
                } else {
                    let r = values::rewrite(&entry.1, w, signed, fmt);
                    if let Some(n) = r.note {
                        notes.push(format!("{name}: {n}"));
                    }
                    r.text
                };
                if clean {
                    // a row nobody typed in is not an edit just because its base
                    // changed: both halves of the pair move together, so it is
                    // still "unchanged" for Apply, for the filter, and for Revert
                    entry.0 = text.clone();
                }
                entry.1 = text;
            }
        }
        if notes.is_empty() {
            None
        } else {
            Some(notes.join(" · "))
        }
    }

    fn edit_modal_window(&mut self, ctx: &Context) {
        let Some(mut m) = self.edit_modal.take() else {
            return;
        };
        if m.scope >= self.sim.scopes.len() {
            return;
        }
        let th = self.th;
        let mut open = true;
        let mut do_apply = false;
        let mut close_after = false;
        let mut revert_all = false;
        let scope_name = self.sim.scopes[m.scope].name.clone();
        let q = m.filter.trim().to_lowercase();
        let mut sids: Vec<(String, usize)> = self.sim.scopes[m.scope]
            .sig_order
            .iter()
            .map(|&sid| (self.sim.sigs[sid].name.clone(), self.sim.sigs[sid].w, sid))
            .filter(|(n, w, sid)| {
                *w > 0
                    && (q.is_empty() || n.to_lowercase().contains(&q))
                    && (!m.only_changed || m.rows.get(sid).is_some_and(|(o, t)| o != t))
            })
            .map(|(n, _, sid)| (n, sid))
            .collect();
        sids.sort();
        let changed = m.rows.values().filter(|(o, t)| o != t).count();
        egui::Window::new(format!("Edit values — {scope_name}"))
            .open(&mut open)
            .resizable(true)
            .collapsible(false)
            .default_size([720.0, 480.0])
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Filter:");
                    ui.add(
                        egui::TextEdit::singleline(&mut m.filter)
                            .hint_text("signal name…")
                            .desired_width(220.0),
                    );
                    ui.checkbox(&mut m.only_changed, "only changed");
                    ui.label(
                        egui::RichText::new(format!("{changed} pending · {} shown", sids.len()))
                            .color(th.dim),
                    );
                });
                // The same base buttons as the Inspector, for the whole group at
                // once: switching base re-writes every row that is on screen, so a
                // group half-typed in decimal can be read in hex without retyping.
                ui.horizontal_wrapped(|ui| {
                    ui.label(egui::RichText::new("base:").small().color(th.dim));
                    // no ascii here: every button in a value *editor* has to be a
                    // base the edited text can be read back from
                    for f in values::TYPEABLE {
                        if ui
                            .selectable_label(m.fmt == f, f.label())
                            .on_hover_text(format!(
                                "show and type every row in {}; converts what is written",
                                f.label()
                            ))
                            .clicked()
                        {
                            if let Some(n) = self.rebase_edit_rows(&mut m, f) {
                                self.status = n;
                            }
                        }
                    }
                });
                ui.label(
                    egui::RichText::new(
                        "Edit any number of values, then Apply. Formats: 0x.., 0b.., W'h.., decimal.",
                    )
                    .small()
                    .color(th.dim),
                );
                ui.separator();
                let list_h = (ui.available_height() - 40.0).max(80.0);
                egui::ScrollArea::both()
                    .id_salt("edit-modal-rows")
                    .max_height(list_h)
                    .auto_shrink([false, false])
                    .show_rows(ui, 26.0, sids.len(), |ui, range| {
                        for (name, sid) in &sids[range] {
                            let sid = *sid;
                            let w = self.sim.sigs[sid].w;
                            let entry = m.rows.entry(sid).or_insert_with(|| {
                                let v = self.sim.read(&Loc {
                                    sig: sid,
                                    path: vec![],
                                    lo: 0,
                                    w,
                                });
                                let t = values::edit_text(
                                    m.fmt,
                                    w,
                                    self.sim.sigs[sid].signed,
                                    &v.bits,
                                );
                                (t.clone(), t)
                            });
                            let dirty = entry.0 != entry.1;
                            let err = m.errs.get(&sid).cloned();
                            let mut revert = false;
                            ui.horizontal(|ui| {
                                let mut nm = egui::RichText::new(name.as_str()).strong();
                                if dirty {
                                    nm = nm.color(th.info);
                                }
                                ui.add_sized([170.0, 22.0], egui::Label::new(nm).truncate())
                                    .on_hover_text(name.as_str());
                                ui.add_sized(
                                    [52.0, 22.0],
                                    egui::Label::new(
                                        egui::RichText::new(format!("{w} b")).small().color(th.dim),
                                    ),
                                );
                                let chars = entry.1.chars().count();
                                let mut te = egui::TextEdit::singleline(&mut entry.1)
                                    .font(egui::TextStyle::Monospace)
                                    .desired_width((chars as f32 * 8.0 + 24.0).max(320.0));
                                if err.is_some() {
                                    te = te.text_color(th.bad);
                                }
                                let r = ui.add(te);
                                if let Some(e) = &err {
                                    r.on_hover_text(e);
                                }
                                if dirty
                                    && icon_button(ui, &th, Icon::Reset, "Revert", 20.0, None)
                                        .clicked()
                                {
                                    revert = true;
                                }
                            });
                            if revert {
                                entry.1 = entry.0.clone();
                                m.errs.remove(&sid);
                            }
                        }
                    });
                ui.separator();
                ui.horizontal(|ui| {
                    if ui.add_enabled(changed > 0, egui::Button::new("Apply")).clicked() {
                        do_apply = true;
                    }
                    if ui
                        .add_enabled(changed > 0, egui::Button::new("Apply & close"))
                        .clicked()
                    {
                        do_apply = true;
                        close_after = true;
                    }
                    if ui.add_enabled(changed > 0, egui::Button::new("Revert all")).clicked() {
                        revert_all = true;
                    }
                    if ui.button("Close").clicked() {
                        close_after = true;
                    }
                    if !m.errs.is_empty() {
                        ui.label(
                            egui::RichText::new(format!("{} invalid", m.errs.len())).color(th.bad),
                        );
                    }
                });
            });
        if revert_all {
            for (o, t) in m.rows.values_mut() {
                *t = o.clone();
            }
            m.errs.clear();
        }
        if do_apply {
            self.apply_edit_modal(&mut m);
            if !m.errs.is_empty() {
                close_after = false;
            }
        }
        if open && !close_after {
            self.edit_modal = Some(m);
        }
    }

    fn sims_window(&mut self, ctx: &Context) {
        let th = self.th;
        let mut open = true;
        let mut act: Option<SimAct> = None;
        egui::Window::new("Simulations")
            .open(&mut open)
            .resizable(true)
            .default_pos([160.0, 90.0])
            .default_width(460.0)
            .show(ctx, |ui| {
                let total = self.parked.len() + self.loaded as usize;
                let running = self.parked.iter().filter(|s| s.running).count()
                    + (self.loaded && self.running) as usize;
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(format!("{running} running / {total} loaded"))
                            .color(th.dim),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Pause all").clicked() {
                            act = Some(SimAct::PauseAll);
                        }
                        if ui.button("Run all").clicked() {
                            act = Some(SimAct::RunAll);
                        }
                    });
                });
                ui.separator();
                if total == 0 {
                    ui.label("No simulations. Open a .sv/.v file to create one.");
                }
                egui::ScrollArea::vertical()
                    .max_height(360.0)
                    .show(ui, |ui| {
                        let mut row =
                            |ui: &mut egui::Ui,
                             key: &str,
                             fg: bool,
                             running: bool,
                             cycles: u64,
                             time_ns: f64,
                             rate: &mut f64,
                             idx: usize,
                             act: &mut Option<SimAct>| {
                                ui.horizontal(|ui| {
                                    let (ic, tip, col) = if running {
                                        (Icon::Pause, "Pause", th.good)
                                    } else {
                                        (Icon::Play, "Run", th.dim)
                                    };
                                    if icon_button(ui, &th, ic, tip, 22.0, Some(col)).clicked() {
                                        *act = Some(if fg {
                                            SimAct::ToggleFg
                                        } else {
                                            SimAct::Toggle(idx)
                                        });
                                    }
                                    if icon_button(ui, &th, Icon::Reset, "Reset", 22.0, None)
                                        .clicked()
                                    {
                                        *act = Some(if fg {
                                            SimAct::ResetFg
                                        } else {
                                            SimAct::Reset(idx)
                                        });
                                    }
                                    let name = egui::RichText::new(short_name(key)).strong();
                                    let name = if fg { name.color(th.text) } else { name };
                                    if ui
                                        .add(egui::Label::new(name).sense(Sense::click()))
                                        .on_hover_text(key)
                                        .clicked()
                                        && !fg
                                    {
                                        *act = Some(SimAct::Focus(idx));
                                    }
                                    if fg {
                                        ui.label(
                                            egui::RichText::new("(active)").small().color(th.dim),
                                        );
                                    }
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if !fg
                                                && icon_button(
                                                    ui,
                                                    &th,
                                                    Icon::Close,
                                                    "Close simulation",
                                                    22.0,
                                                    None,
                                                )
                                                .clicked()
                                            {
                                                *act = Some(SimAct::Close(idx));
                                            }
                                            ui.add(
                                                egui::DragValue::new(rate)
                                                    .range(0.001..=500.0)
                                                    .speed(0.05)
                                                    .suffix(" MHz"),
                                            );
                                            ui.label(
                                                egui::RichText::new(format!(
                                                    "cycle {cycles} · {time_ns:.0} ns"
                                                ))
                                                .small()
                                                .color(th.dim),
                                            );
                                        },
                                    );
                                });
                            };
                        if let (true, Some(k)) = (self.loaded, self.cur_key.clone()) {
                            row(
                                ui,
                                &k,
                                true,
                                self.running,
                                self.sim.cycles,
                                self.sim.time_ns(),
                                &mut self.rate_mhz,
                                0,
                                &mut act,
                            );
                        }
                        for (i, s) in self.parked.iter_mut().enumerate() {
                            row(
                                ui,
                                &s.key,
                                false,
                                s.running,
                                s.sim.cycles,
                                s.sim.time_ns(),
                                &mut s.rate_mhz,
                                i,
                                &mut act,
                            );
                        }
                    });
            });
        self.show_sims = open;
        match act {
            Some(SimAct::Focus(i)) => self.focus_parked(i),
            Some(SimAct::Toggle(i)) => {
                if let Some(s) = self.parked.get_mut(i) {
                    s.running = !s.running;
                }
            }
            Some(SimAct::Reset(i)) => {
                if let Some(s) = self.parked.get_mut(i) {
                    s.reset();
                }
            }
            Some(SimAct::Close(i)) => {
                if i < self.parked.len() {
                    self.parked.remove(i);
                }
            }
            Some(SimAct::ToggleFg) => self.running = !self.running,
            Some(SimAct::ResetFg) => self.reset_sim(),
            Some(SimAct::PauseAll) => {
                self.running = false;
                self.parked.iter_mut().for_each(|s| s.running = false);
            }
            Some(SimAct::RunAll) => {
                self.running = self.loaded;
                self.parked.iter_mut().for_each(|s| s.running = true);
            }
            None => {}
        }
    }

    /// Queue a native dialog on the dialog thread and say so in the status bar.
    /// The answer is applied by `apply_dialog` from the per-frame pump, so the
    /// UI thread is never parked inside `rfd` (see `dialogs.rs`).
    fn start_dialog(
        &mut self,
        kind: dialogs::Kind,
        open: impl FnOnce() -> dialogs::Outcome + Send + 'static,
    ) {
        if !self.dlg.start(kind, open) {
            self.status = "a file dialog is already open".into();
            return;
        }
        self.dlg_prev_status = Some(std::mem::take(&mut self.status));
        self.status = match kind {
            dialogs::Kind::Design => "waiting for design file…",
            dialogs::Kind::Folder => "waiting for project folder…",
            dialogs::Kind::NewDesign => "waiting for a place to write the new design…",
            dialogs::Kind::Export => "waiting for export target…",
            dialogs::Kind::Wave => "waiting for waveform file…",
            dialogs::Kind::SaveState => "waiting for a place to write the state…",
            dialogs::Kind::OpenState => "waiting for a state file…",
            dialogs::Kind::StateVcd => "waiting for a waveform file to load from…",
        }
        .to_string();
    }

    /// Apply whatever the last finished dialog returned, on the UI thread.
    fn apply_dialog(&mut self, kind: dialogs::Kind, out: dialogs::Outcome) {
        if out == dialogs::Outcome::Cancelled
            && let Some(prev) = self.dlg_prev_status.take()
        {
            self.status = prev;
        }
        let path = match out {
            dialogs::Outcome::Picked(p) => Some(p),
            dialogs::Outcome::Cancelled => None,
            dialogs::Outcome::Failed(e) => {
                self.status = format!("file dialog failed: {e}");
                None
            }
        };
        match (kind, path) {
            (dialogs::Kind::Design, Some(p)) => self.open_design_path(&p),
            // the same switch Open Recent and a dropped folder make: this folder's session comes
            // back, and the previous project's tabs and board go away with it
            (dialogs::Kind::Folder, Some(p)) => self.open_workspace(&p, true),
            (dialogs::Kind::Export, Some(p)) => {
                self.status = match self.export_to(&p) {
                    Ok(()) => format!("exported {}", p.display()),
                    Err(e) => format!("export failed: {e}"),
                };
            }
            (dialogs::Kind::NewDesign, Some(p)) => self.new_design_at(&p),
            (dialogs::Kind::Wave, Some(p)) => self.load_waves_vcd(&p),
            (dialogs::Kind::SaveState, Some(p)) => self.save_state_to(&p),
            (dialogs::Kind::OpenState, Some(p)) => self.load_state_path(&p),
            (dialogs::Kind::StateVcd, Some(p)) => self.load_state_vcd(&p),
            // cancelled (or failed): leave the workspace as it was
            _ => {}
        }
    }

    fn open_design_dialog(&mut self) {
        let root = self.project_root.clone();
        self.start_dialog(dialogs::Kind::Design, move || {
            let mut dlg = rfd::FileDialog::new()
                .set_title("Open design")
                .add_filter("SystemVerilog / filelist", &["f", "sv", "v", "svh", "vh"])
                .add_filter("All files", &["*"]);
            if let Some(r) = &root {
                dlg = dlg.set_directory(r);
            }
            dialogs::picked(dlg.pick_file())
        });
    }

    fn open_design_path(&mut self, p: &std::path::Path) {
        let ps = canon(&p.to_string_lossy());
        let p = std::path::Path::new(&ps);
        if let Some(dir) = p.parent() {
            self.set_root(dir.to_path_buf());
        }
        self.open_file_tab(&ps);
        // .py testbenches and custom-editor files (images, PDFs…) are only
        // opened as tabs; they never become the loaded design.
        if ps.ends_with(".py") || self.ext.handles(&ps) {
            self.center_on_code();
            if let Some(r) = self.project_root.clone() {
                session::push_recent(&r, &self.files.clone());
                self.refresh_recents();
            }
            return;
        }
        self.load_file(&ps);
        self.center_on_board();
        if let Some(r) = self.project_root.clone() {
            session::push_recent(&r, &self.files.clone());
            self.refresh_recents();
        }
    }

    /// Ask where to write a brand-new design. Offered by the File menu and by the
    /// card a fresh window shows, so "start a project" is one click from an empty
    /// window rather than something the person has to infer.
    fn new_design_dialog(&mut self) {
        self.start_dialog(dialogs::Kind::NewDesign, move || {
            dialogs::picked(
                rfd::FileDialog::new()
                    .set_title("New design")
                    .set_file_name("top.sv")
                    .add_filter("SystemVerilog", &["sv", "v"])
                    .save_file(),
            )
        });
    }

    /// Write the starter module the chosen name implies, then make its folder the
    /// project and show it: a new design arrives as a project, because that is how
    /// everything else in svboard (Explorer, sessions, board definitions, builds)
    /// is reached.
    fn new_design_at(&mut self, p: &std::path::Path) {
        let name = match self.write_new_design(p) {
            Ok(name) => name,
            Err(e) => {
                self.status = e;
                return;
            }
        };
        if let Some(dir) = p.parent() {
            self.set_root(dir.to_path_buf());
        }
        self.open_file_tab(&name);
        self.load_file(&name);
        self.center_on_board();
        if let Some(r) = self.project_root.clone() {
            session::push_recent(&r, &self.files.clone());
            self.refresh_recents();
        }
        self.status = format!(
            "created {} — a module with clk, rst and a counter: press Space to run it",
            short_name(&name)
        );
    }

    /// Write the starter module itself. Split from the opening so the question
    /// "does this refuse to overwrite what is already there?" is answerable in a test
    /// without dragging a project root, a tab and the recent-folders file along with
    /// it — a test writing that file would edit the developer's own list.
    fn write_new_design(&mut self, p: &std::path::Path) -> Result<String, String> {
        if p.exists() {
            return Err(format!(
                "not written, something is already there: {}",
                p.display()
            ));
        }
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let text = files::template_for(&p.to_string_lossy(), "");
        std::fs::write(p, text).map_err(|e| format!("cannot write {}: {e}", p.display()))?;
        Ok(p.to_string_lossy().to_string())
    }

    fn open_folder_dialog(&mut self) {
        let root = self.project_root.clone();
        self.start_dialog(dialogs::Kind::Folder, move || {
            let mut dlg = rfd::FileDialog::new().set_title("Open project folder");
            if let Some(r) = &root {
                dlg = dlg.set_directory(r);
            }
            dialogs::picked(dlg.pick_folder())
        });
    }

    /// Open what the command line named, in the order it named it.
    ///
    /// The first non-script path is the thing a person meant to work in: a design, in which
    /// case its folder becomes the project, or a folder, in which case that project's session
    /// is restored. `.py` arguments open as testbench scripts, and any *further* files named
    /// are loaded as designs.
    ///
    /// The list of further files is taken before anything is opened, which is not a detail:
    /// loading a design writes its source list into `self.files`, and looping over that meant a
    /// folder opened from the shell had its design re-elaborated a frame after it appeared —
    /// throwing away the waveform rows the session had just restored, since their addresses
    /// belong to the design that was just replaced. A restored session's panel came up empty
    /// for no reason a person could see.
    fn open_cli_args(&mut self, argv: &[String]) {
        self.files = argv
            .iter()
            .skip(2)
            .filter(|f| !f.ends_with(".py"))
            .map(|f| canon(f))
            .collect();
        let extra = self.files.clone();
        if let Some(f) = argv.get(1).filter(|f| !f.ends_with(".py")) {
            let f = canon(f);
            self.open_startup_arg(&f);
        }
        for sc in argv.iter().skip(1).filter(|f| f.ends_with(".py")) {
            let sc = canon(sc);
            self.open_file_tab(&sc);
            self.center = Center::Source;
            if self.project_root.is_none() {
                if let Some(d) = PathBuf::from(&sc).parent() {
                    self.set_root(d.to_path_buf());
                }
            }
        }
        if !extra.is_empty() {
            for f in extra {
                self.load_file(&f);
            }
        }
    }

    /// What a path given on the command line means, as something to open.
    ///
    /// A folder becomes the workspace — the way `code some/dir` opens a folder — which means
    /// its saved session comes back with it: the design it had loaded, the tabs that were
    /// open, the view each file was left in, the waveform rows, the panels. Until now a
    /// folder argument did nothing at all, and restoring a session meant reaching for the
    /// Open Folder dialog even though the shell already knew which folder was meant.
    ///
    /// A source or filelist is one design: open and load it, take its folder as the project
    /// root, and adopt from that project's session the *view* this file was last left in —
    /// someone who typed `svboard top.sv` after working on the board should get the board,
    /// not have to press Alt+B again every time they start.
    fn open_startup_arg(&mut self, arg: &str) {
        let p = PathBuf::from(arg);
        if p.is_dir() {
            self.open_workspace(&p, true);
            return;
        }
        if !p.is_file() {
            return;
        }
        self.open_file_tab(arg);
        if arg.ends_with(".sv") || arg.ends_with(".v") || arg.ends_with(".f") {
            self.load_file(arg);
            if let Some(r) = p.parent() {
                self.set_root(r.to_path_buf());
            }
            self.restore_file_view(arg);
        }
    }

    /// One file's remembered middle view, for a design opened straight from the command
    /// line rather than through the workspace. Only the view is taken from the session —
    /// someone who asked for one file did not ask for the six other tabs they had open.
    fn restore_file_view(&mut self, file: &str) {
        let Some(root) = self.project_root.clone() else {
            return;
        };
        let Some(s) = session::Session::load(&root) else {
            return;
        };
        self.view_modes = s
            .view_modes
            .iter()
            .filter_map(|(k, v)| Center::from_name(v).map(|c| (k.clone(), c)))
            .collect();
        self.view_tab = None;
        let want = self.view_modes.get(file).copied();
        if let Some(c) = want {
            self.set_center(c);
        }
    }

    /// The nine one-bit inputs of the scope currently on screen, in the order the board
    /// lists them, are `1`–`9`. Same rule as clicking a pin: an output is never switched, a
    /// bus is not a switch, and while the design is running the clock owns those nets.
    ///
    /// Returns whether anything changed, so the caller can say which pin it moved.
    fn switch_input(&mut self, n: usize) -> bool {
        if self.running || !self.loaded || self.sim.top == usize::MAX {
            return false;
        }
        let Some(p) = self
            .lay
            .ports
            .iter()
            .filter(|p| p.dir != "output" && p.loc.w == 1)
            .nth(n)
            .cloned()
        else {
            return false;
        };
        let cur = self.sim.read(&p.loc);
        let nv = Val::from_i128((cur.as_u64() ^ 1) as i128, p.loc.w.max(1));
        let shown = nv.as_u64();
        self.sim.set_val(&p.loc, nv);
        self.sample_all();
        self.selected = Some(p.loc.clone());
        self.sel_name = format!("{}.{}", self.sim.scopes[p.scope].path, p.name);
        self.status = format!(
            "{} = {}  ({} — the pins of the scope on screen are 1 to 9 in order)",
            self.sel_name,
            shown,
            p.name
        );
        true
    }

    /// Open a project folder as the workspace root and restore its saved
    /// session (tabs, design, board, waveforms, panels, terminals). Used by
    /// Open Folder / Open Recent / drag-drop / a folder typed in the path box, so reopening a
    /// project feels like VS Code restoring the last session — and, just as importantly, leaving
    /// one project closes the tabs it had open.
    fn open_folder(&mut self, p: std::path::PathBuf) {
        self.open_workspace(&p, true);
    }

    /// Make `p` the workspace and put its session back. `remember` adds the folder to Open
    /// Recent — a gesture a person made from the interface should be remembered, and one a
    /// test made should not be written into someone's recent list. The session restore is the
    /// same either way, which is the point of splitting it here.
    ///
    /// This is a *switch*, not a root change: the outgoing project's session is snapshotted first,
    /// then everything it owned is closed — its tabs, its design, its waveform rows, its shells —
    /// so the new folder opens with the tabs it was left with rather than with those of the last
    /// folder stacked underneath them. A folder with no saved session opens empty for the same
    /// reason: the board on screen belongs to the project that is gone.
    ///
    /// Unsaved edits gate the switch rather than being silently dropped, and the gate is the one
    /// the tab menu already uses: the first request names how many files would be lost, and the
    /// same request again — with the same files still dirty — is the acknowledgement.
    fn open_workspace(&mut self, p: &Path, remember: bool) {
        let want = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        let mut dirty: Vec<String> = self.dirty.iter().cloned().collect();
        dirty.sort();
        let confirmed = self.confirm_switch.clone();
        self.confirm_switch = None;
        match workspace_switch(self.project_root.as_deref(), &want, &dirty, confirmed.as_ref()) {
            Switch::Same => {
                self.status = format!("{} is already the project folder", want.display());
                return;
            }
            Switch::Blocked(n) => {
                self.confirm_switch = Some((want.clone(), dirty));
                self.status = format!(
                    "{} open files have unsaved changes — Ctrl+S to save, or open the folder                      again to switch projects and discard them",
                    n
                );
                return;
            }
            Switch::Go => {}
        }
        self.save_session(); // snapshot outgoing project first
        self.clear_workspace(); // ...then close what it owned
        self.set_root(want.clone());
        let restored = self.restore_session(&want);
        if remember {
            // recorded after the restore, so the design stored with the folder is the one the
            // folder actually has rather than whatever the previous project had loaded
            session::push_recent(&want, &self.files.clone());
            self.refresh_recents();
        }
        if !restored {
            self.show_browser = true;
            self.status = format!(
                "opened {} — no saved session here, so nothing was restored",
                want.display()
            );
        }
    }

    /// Close everything the current workspace owns: every editor tab in every pane, the design and
    /// what was drawn from it, the waveform rows, the shells and the console output. A project
    /// switch starts from here, so the tabs of the folder a person came from do not end up open on
    /// top of the tabs of the folder they opened.
    ///
    /// The tabs go through `discard_tab_in` rather than a reset of the pane tree, so the same
    /// bookkeeping happens as closing a tab by hand: per-pane active tab, pruning of an empty
    /// split, cached text, extension handles, and the unsaved marker.
    fn clear_workspace(&mut self) {
        let mut panes = Vec::new();
        self.root.leaf_ids(&mut panes);
        for pane in panes {
            let tabs = self
                .root
                .find_leaf(pane)
                .map(|l| l.tabs.clone())
                .unwrap_or_default();
            for f in tabs {
                self.discard_tab_in(pane, &f);
            }
        }
        // the tabs above already clear per-file state; these are the workspace's own lists
        self.open_files.clear();
        self.active_tab = None;
        self.last_tab = None;
        self.dirty.clear();
        self.dirty_since.clear();
        self.confirm_close = None;
        self.src_cache.clear();
        // the design, and everything derived from it
        self.files.clear();
        self.loaded = false;
        self.load_error = None;
        self.load_diags.clear();
        self.sim = Self::blank_sim();
        self.lay = Layout::default();
        self.gate_detail = None;
        self.cur_key = None;
        self.cur_stamp = None;
        self.checkpoint = None;
        self.need_fit = true;
        self.selected = None;
        self.sel_name.clear();
        self.board_maps.clear();
        // waveform rows: this project's, resolved against this project's signals
        self.watches.clear();
        self.wave_live.clear();
        self.wave_file = None;
        // shells and script output belong to the folder that was open; the session of that folder
        // recorded their working directories, so they come back with it
        self.term = term::Book::new();
        self.bottom_sel = BottomSel::Console;
        self.console.clear();
        // and which view each file was left in — that map is per project, not global
        self.view_modes.clear();
        self.view_tab = None;
    }

    /// Re-read the remembered folders after the list changed on disk.
    fn refresh_recents(&mut self) {
        self.recents = session::recent();
    }

    /// Capture the current workspace into a `.svboard/session.json` document.
    fn snapshot_session(&self) -> session::Session {
        session::Session {
            design: self.files.clone(),
            open_files: self.open_files.clone(),
            active_file: self.active_tab.clone(),
            view_source: matches!(self.center, Center::Source),
            split_view: self.center == Center::Both,
            board_right: self.board_right,
            view_modes: self
                .view_modes
                .iter()
                .map(|(k, v)| (k.clone(), v.as_str().to_string()))
                .collect(),
            active_pane: self.active_pane,
            show_browser: self.show_browser,
            show_console: self.show_console,
            show_waves: self.show_waves,
            waves_detached: self.waves_detached,
            show_inspector: self.show_inspector,
            show_board: self.show_board,
            show_extensions: self.show_extensions,
            board_id: self.board.as_ref().map(|b| b.id.clone()),
            // the rows to remember are the design's own: while a VCD is being
            // read, `watches` holds that file's rows, and those are not signals
            // of this design to restore later
            waveforms: self.remembered_wave_views(),
            terminals: self
                .term
                .tabs
                .iter()
                .map(|t| t.cwd().to_string_lossy().into_owned())
                .collect(),
            rate_mhz: Some(self.rate_mhz),
        }
    }

    /// Write the current session to disk (no-op with no project root).
    fn save_session(&mut self) {
        self.sync_view_mode();
        if let Some(r) = self.project_root.clone() {
            let snap = self.snapshot_session();
            let _ = session::Session::save(&r, &snap);
        }
    }

    /// Load and apply a project's stored session (if any). False means the folder has no session
    /// document — the caller says so rather than leaving a person to wonder why the window came up
    /// with nothing in it.
    fn restore_session(&mut self, root: &Path) -> bool {
        let Some(s) = session::Session::load(root) else {
            return false;
        };
        // Panels.
        self.show_browser = s.show_browser;
        self.show_console = s.show_console;
        self.show_waves = s.show_waves;
        self.waves_detached = s.waves_detached;
        self.show_inspector = s.show_inspector;
        self.show_board = s.show_board;
        self.show_extensions = s.show_extensions;
        self.center = if s.split_view {
            Center::Both
        } else {
            Center::from_view_source(s.view_source)
        };
        self.was_center = Center::from_view_source(s.view_source);
        self.board_right = s.board_right;
        // Per-file views, installed before the tabs reopen so the active file's own view
        // wins over the global one above.
        self.view_modes = s
            .view_modes
            .iter()
            .filter_map(|(k, v)| Center::from_name(v).map(|c| (k.clone(), c)))
            .collect();
        self.view_tab = None;
        if let Some(r) = s.rate_mhz {
            self.rate_mhz = r;
        }
        // Board selection.
        if let Some(id) = &s.board_id {
            self.cfg.set(true, "board.id", Some(serde_json::json!(id)));
            self.resync_board();
        }
        // Design + editor tabs (open non-extension files through the normal path).
        if !s.design.is_empty() {
            let files = s.design.clone();
            let path = files[0].clone();
            self.load_files(&files, &path);
        }
        for f in &s.open_files {
            self.open_file_tab(f);
        }
        if let Some(a) = &s.active_file {
            if self.open_files.iter().any(|f| f == a) {
                self.active_tab = Some(a.clone());
            }
        }
        // Waveforms by name, resolved against the freshly loaded design.
        self.restore_waveforms(&s.waveforms);
        // Terminal tabs.
        self.term = term::Book::new();
        if !s.terminals.is_empty() {
            self.show_term = true;
            for cwd in &s.terminals {
                self.term.open(PathBuf::from(cwd), None).ok();
            }
            if let Some(i) = self.term.tabs.len().checked_sub(1) {
                self.bottom_sel = BottomSel::Term(i);
            }
        }
        true
    }

    /// The session's waveform entries: each remembered row's name plus the base
    /// and invert it was displayed with. `Auto` is stored as nothing rather than
    /// as the word "auto", so a session does not fossilise a default that the
    /// panel would have chosen anyway.
    fn remembered_wave_views(&self) -> Vec<session::WaveView> {
        self.remembered_watches()
            .iter()
            .map(|w| session::WaveView {
                name: w.name.clone(),
                base: if w.fmt == waves::Fmt::Auto {
                    None
                } else {
                    Some(w.fmt.label().to_string())
                },
                invert: w.invert,
                alias: w.alias.clone(),
                color: w.color,
            })
            .collect()
    }

    /// The rows a session should remember: the running design's watches, whether
    /// or not the panel is currently displaying a file's rows instead.
    fn remembered_watches(&self) -> &[waves::Trace] {
        if self.wave_file.is_some() {
            &self.wave_live
        } else {
            &self.watches
        }
    }

    /// Add waveform watches for named signals (`scope.path.name`) that still
    /// exist in the current simulation, each with the base and invert it was
    /// displayed with. A row the user set to hex or inverted came back as a
    /// generic one before, which meant re-setting every view after every reload.
    fn restore_waveforms(&mut self, saved: &[session::WaveView]) {
        for view in saved {
            let name = view.name.clone();
            if let Some(loc) = self.loc_by_name(&name) {
                self.add_watch(loc, name.clone());
                // the settings belong to the row add_watch just put in place
                if let Some(w) = self.watches.iter_mut().find(|w| w.name == name) {
                    w.fmt = view
                        .base
                        .as_deref()
                        .map(waves::Fmt::from_label)
                        .unwrap_or(waves::Fmt::Auto);
                    w.invert = view.invert;
                    w.alias = view
                        .alias
                        .clone()
                        .filter(|a| !a.trim().is_empty() && a != &name);
                    w.color = view.color;
                }
            }
        }
    }

    /// Open a new terminal tab in the project root (or home dir).
    fn new_terminal(&mut self) {
        let cwd = self
            .project_root
            .clone()
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
        if let Err(e) = self.term.open(cwd, None) {
            self.status = format!("terminal: {e}");
        }
        self.show_term = true;
        // ...and show it: a new shell nobody can see is the same problem as a testbench
        // that opens a panel behind another panel.
        if let Some(i) = self.term.tabs.len().checked_sub(1) {
            self.term.active = i;
            self.bottom_sel = BottomSel::Term(i);
        }
    }

    /// Which tab the bottom dock actually draws. `bottom_sel` can name a shell that has
    /// since closed or a console that has been hidden; the dock falls back to whatever is
    /// really there rather than drawing a body with nothing in it.
    fn bottom_choice(&self) -> BottomSel {
        let shell = |i: usize| self.show_term && i < self.term.tabs.len();
        match self.bottom_sel {
            BottomSel::Console if self.show_console => BottomSel::Console,
            BottomSel::Term(i) if shell(i) => BottomSel::Term(i),
            _ => {
                if self.show_console {
                    BottomSel::Console
                } else if self.show_term && !self.term.tabs.is_empty() {
                    BottomSel::Term(self.term.active.min(self.term.tabs.len() - 1))
                } else {
                    BottomSel::Console
                }
            }
        }
    }

    /// The bottom dock: the testbench console and every shell, as tabs of one panel.
    fn bottom_dock(&mut self, ui: &mut egui::Ui, ctx: &Context, th: &Theme) {
        // The strip walks `self.term.tabs`, so everything it answers is applied after it
        // is drawn: killing a shell reshuffles the list being walked, and picking a tab
        // changes which controls the very same row is showing.
        let mut shown = self.bottom_choice();
        let mut pick: Option<BottomSel> = None;
        let mut kill: Option<usize> = None;
        let mut hide_console = false;
        let mut hide_shells = false;
        let mut open_shell = false;
        ui.horizontal(|ui| {
            if self.show_console {
                let (r, xc) = theme::tab(
                    ui,
                    th,
                    Icon::Console,
                    None,
                    "Testbench Console",
                    shown == BottomSel::Console,
                    false,
                );
                if r.clicked() {
                    pick = Some(BottomSel::Console);
                }
                if xc {
                    hide_console = true;
                }
            }
            if self.show_term {
                for (i, t) in self.term.tabs.iter().enumerate() {
                    let name = t.title.clone();
                    let dead = t.dead;
                    let (r, xc) = theme::tab(
                        ui,
                        th,
                        Icon::Terminal,
                        None,
                        &name,
                        shown == BottomSel::Term(i),
                        dead,
                    );
                    if r.clicked() {
                        pick = Some(BottomSel::Term(i));
                    }
                    // The ✕ on a shell tab kills that shell, as it always did: a tab you
                    // cannot get rid of is how terminals pile up.
                    if xc {
                        kill = Some(i);
                    }
                }
            }
            ui.with_layout(
                egui::Layout::right_to_left(egui::Align::Center),
                |ui| match shown {
                    BottomSel::Console => {
                        if icon_button(ui, th, Icon::Close, "Hide the console", 22.0, None)
                            .clicked()
                        {
                            hide_console = true;
                        }
                        if icon_button(ui, th, Icon::Trash, "Clear console", 22.0, None).clicked() {
                            self.console.clear();
                        }
                        if icon_button(
                            ui,
                            th,
                            Icon::Save,
                            "Export svboard.py next to your scripts (editor completion)",
                            22.0,
                            None,
                        )
                        .clicked()
                        {
                            let dir = self
                                .project_root
                                .clone()
                                .unwrap_or_else(|| std::path::PathBuf::from("."));
                            self.export_sdk(&dir);
                        }
                        ui.checkbox(&mut self.reset_before_run, "reset before run");
                        if self.script_running() {
                            if icon_button(ui, th, Icon::Stop, "Stop script", 22.0, Some(th.bad))
                                .clicked()
                            {
                                self.stop_script();
                            }
                        } else if let Some(t) =
                            self.active_tab.clone().filter(|t| t.ends_with(".py"))
                        {
                            if icon_button(
                                ui,
                                th,
                                Icon::Play,
                                "Run script (Ctrl+R)",
                                22.0,
                                Some(th.good),
                            )
                            .clicked()
                            {
                                self.run_script(&t);
                            }
                        }
                    }
                    BottomSel::Term(_) => {
                        if icon_button(ui, th, Icon::Close, "Hide the terminal", 22.0, None)
                            .clicked()
                        {
                            hide_shells = true;
                        }
                        if icon_button(ui, th, Icon::NewFile, "New terminal", 22.0, None).clicked()
                        {
                            open_shell = true;
                        }
                    }
                },
            );
        });
        if let Some(p) = pick {
            self.bottom_sel = p;
        }
        if let Some(i) = kill {
            self.term.close(i);
        }
        if hide_console {
            self.show_console = false;
        }
        if hide_shells {
            self.show_term = false;
        }
        if open_shell {
            self.new_terminal();
        }
        let shown = self.bottom_choice();
        if let BottomSel::Term(i) = shown {
            self.term.active = i;
        }
        ui.add_space(2.0);
        match shown {
            BottomSel::Console => {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .stick_to_bottom(true)
                    .show(ui, |ui| {
                        for (k, t) in &self.console {
                            let col = match k {
                                pytb::Kind::Out => th.text,
                                pytb::Kind::Err | pytb::Kind::Bad => th.bad,
                                pytb::Kind::Info => th.info,
                                pytb::Kind::Good => th.good,
                            };
                            ui.label(egui::RichText::new(t).monospace().color(col));
                        }
                    });
            }
            BottomSel::Term(_) => {
                if self.term.is_empty() {
                    if ui.button("Open a terminal").clicked() {
                        self.new_terminal();
                    }
                } else {
                    let a = self.term.active.min(self.term.tabs.len() - 1);
                    let focused = term::paint(ui, th, &mut self.term.tabs[a], self.term_font);
                    self.term_focused = focused;
                    if focused || self.term.tabs[a].dead {
                        ctx.request_repaint();
                    }
                }
            }
        }
    }

    /// Keep the declaration index warm for the design's sources and the project's
    /// own HDL files, so Ctrl+Click can follow a module whose file was never opened.
    /// Nothing here re-reads the tree every frame: a file is read only when its mtime
    /// or size changed since the last pass, and the walk itself skips build output,
    /// dependencies and hidden folders (`files::hdls_under`), stopping at a cap so a
    /// vendor checkout cannot stall the app.
    fn index_project_files(&mut self) {
        let mut paths: Vec<String> = Vec::new();
        for f in &self.files {
            if files::is_hdl(f) && !paths.iter().any(|q| q == f) {
                paths.push(f.clone());
            }
        }
        if let Some(root) = self.project_root.as_ref() {
            for p in files::hdls_under(root, 400) {
                if let Some(s) = p.to_str()
                    && !paths.iter().any(|q| q == s)
                {
                    paths.push(s.to_string());
                }
            }
        }
        for p in paths {
            let Ok(md) = std::fs::metadata(&p) else {
                self.disk_indexed.remove(&p);
                continue;
            };
            // a 1 MiB generated or vendored file is not what a person is trying to
            // jump to, and reading hundreds of them is not free
            if md.len() > 1 << 20 {
                continue;
            }
            let mtime = md.modified().unwrap_or(std::time::SystemTime::UNIX_EPOCH);
            if self.index.knows(&p) && self.disk_indexed.get(&p) == Some(&(mtime, md.len())) {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&p) else {
                continue;
            };
            self.index.set(&p, &text, editor::lang_of(&p));
            self.disk_indexed.insert(p.clone(), (mtime, md.len()));
        }
        // a file that has left the project (deleted, moved out of the folder) leaves
        // the index with it, so a follow cannot offer a jump to a path that is gone
        let dead: Vec<String> = self
            .disk_indexed
            .keys()
            .filter(|p| !std::path::Path::new(p).exists())
            .cloned()
            .collect();
        for p in dead {
            self.index.remove(&p);
            self.disk_indexed.remove(&p);
        }
    }

    fn set_root(&mut self, p: std::path::PathBuf) {
        self.hdl_index_at = 0.0;
        let p = if p.as_os_str().is_empty() {
            std::path::PathBuf::from(".")
        } else {
            p
        };
        let p = std::fs::canonicalize(&p).unwrap_or(p);
        self.project_root = Some(p.clone());
        self.cfg.set_ws(&p);
        self.apply_settings();
        self.board_reg = board::Registry::load(Some(&p));
        self.ext.rescan(Some(&p));
        self.resync_board();
        self.browser_path = self
            .project_root
            .as_ref()
            .map(|r| r.to_string_lossy().to_string())
            .unwrap_or_default();
    }

    /// Re-resolve the active board from settings + the open project.
    fn resync_board(&mut self) {
        let id = self.cfg.merged.board_id.clone();
        let sel = if id.is_empty() {
            None
        } else {
            Some(id.as_str())
        };
        self.board = self
            .board_reg
            .detect(self.project_root.as_deref(), sel)
            .cloned();
        self.refresh_board_maps();
    }

    // Recursively load every .sv/.v under the project root as a filelist.
    fn load_project(&mut self) {
        let Some(root) = self.project_root.clone() else {
            return;
        };
        let mut files: Vec<String> = Vec::new();
        collect_verilog(&root, &mut files, 0);
        files.sort();
        if files.is_empty() {
            self.status = format!("no .sv/.v files under {}", root.display());
            return;
        }
        self.load_files(&files, &root.to_string_lossy());
    }

    /// Folder new files are created in: the folder being browsed, else the project root.
    /// The folder the Explorer tree is drawn from. Usually the project root —
    /// but once the browse position steps *above* it, looking for a sibling
    /// project or asking what this folder sits among, the tree follows, so "up
    /// one level" is somewhere a person can stand rather than a wall.
    fn explorer_root(&self) -> std::path::PathBuf {
        let cur = std::path::PathBuf::from(&self.browser_path);
        match self.project_root.as_ref() {
            Some(r) if cur.is_dir() && r.starts_with(&cur) => cur,
            Some(r) => r.clone(),
            None => std::path::PathBuf::from("."),
        }
    }

    /// Walk the Explorer's browse position up one folder. The folder being left
    /// is left open in the tree, so the project stays visible on the way up and
    /// the way back down is one click.
    fn tree_up(&mut self) {
        let root = match self.project_root.clone() {
            Some(r) => r,
            None => {
                self.status = "open a folder first".into();
                return;
            }
        };
        let cur = std::path::PathBuf::from(&self.browser_path);
        let cur = if cur.is_dir() { cur } else { root.clone() };
        let Some(up) = cur.parent().map(|p| p.to_path_buf()) else {
            self.status = format!("{} is the top of the tree", cur.display());
            return;
        };
        self.expanded.insert(cur);
        self.browser_path = up.to_string_lossy().to_string();
        self.tree_sel = None;
        self.status = if up == root {
            format!("project folder: {}", short_name(&self.browser_path))
        } else {
            format!(
                "browsing {}, above the project folder",
                short_name(&self.browser_path)
            )
        };
    }

    /// Jump the browse position back to the project folder, from wherever in the
    /// tree it had got to.
    fn tree_to_project(&mut self) {
        let Some(r) = self.project_root.clone() else {
            self.status = "open a folder first".into();
            return;
        };
        self.browser_path = r.to_string_lossy().to_string();
        self.tree_sel = None;
        self.status = format!("project folder: {}", short_name(&r.to_string_lossy()));
    }

    /// Is this row one of the ones the Explorer is holding?
    fn row_selected(&self, p: &std::path::Path) -> bool {
        self.tree_sel.as_deref() == Some(p)
            || self.tree_more.iter().any(|q| q.as_path() == p)
    }

    /// Everything the Explorer is holding, in the order the tree shows it rather than
    /// the order the rows were clicked in. A folder above its own contents sorts first,
    /// which is what makes a move of the pair succeed instead of the child being moved
    /// into a folder that has just been carried away.
    fn sel_rows(&self) -> Vec<std::path::PathBuf> {
        let mut all: Vec<std::path::PathBuf> = Vec::new();
        for p in self.tree_sel.iter().chain(self.tree_more.iter()) {
            if !all.iter().any(|q| q == p) {
                all.push(p.clone());
            }
        }
        if all
            .iter()
            .all(|p| self.tree_rows.iter().any(|r| r.as_path() == p))
        {
            all.sort_by_key(|p| {
                self.tree_rows
                    .iter()
                    .position(|r| r.as_path() == p)
                    .unwrap_or(usize::MAX)
            });
        }
        all
    }

    /// Let go of every selected row.
    fn clear_sel(&mut self) {
        self.tree_sel = None;
        self.tree_more.clear();
    }

    /// A row was clicked. Plain, Ctrl and Shift do different things to the selection,
    /// and the difference is worth spelling out because it is what a person expects
    /// from every other file list they have used:
    ///
    /// - plain: this row, alone, becomes the selection and the anchor
    /// - Ctrl: this row joins the group, or leaves it; it also becomes the anchor, so a
    ///   Shift+click afterwards ranges from here
    /// - Shift: the anchor holds its place and every row between it and this one — in
    ///   the order the tree showed them, folders and their contents included — joins
    fn pick_row(&mut self, path: &std::path::Path, ctrl: bool, shift: bool) {
        let here = path.to_path_buf();
        if shift {
            let Some(anchor) = self.tree_sel.clone() else {
                self.tree_sel = Some(here);
                return;
            };
            // The range is measured over the rows on screen, so it covers what a
            // collapsed folder hides or a filter removes exactly once: never.
            let rows = [&self.tree_rows, &self.tree_rows_now]
                .into_iter()
                .find(|rs| {
                    rs.iter().any(|r| r.as_path() == anchor.as_path())
                        && rs.iter().any(|r| r.as_path() == here.as_path())
                });
            let Some(rows) = rows else {
                // Nothing on screen both started and ended the range — the tree changed
                // under the pointer between frames. Take this row rather than select a
                // range the person cannot see.
                self.tree_more.clear();
                self.tree_sel = Some(here);
                return;
            };
            let ai = rows.iter().position(|r| r.as_path() == anchor.as_path()).unwrap();
            let bi = rows.iter().position(|r| r.as_path() == here.as_path()).unwrap();
            let (lo, hi) = if ai <= bi { (ai, bi) } else { (bi, ai) };
            self.tree_more = rows[lo..=hi]
                .iter()
                .filter(|p| p.as_path() != anchor.as_path())
                .cloned()
                .collect();
            return;
        }
        if ctrl {
            if self.tree_sel.as_deref() == Some(here.as_path()) {
                // the anchor is being dropped: hand the anchor role to another row
                // that is still held, or let go of the selection entirely
                match self.tree_more.pop() {
                    Some(next) => self.tree_sel = Some(next),
                    None => self.tree_sel = None,
                }
                return;
            }
            if self.tree_more.iter().any(|p| p.as_path() == here.as_path()) {
                self.tree_more.retain(|p| p.as_path() != here.as_path());
                return;
            }
            if let Some(old) = self.tree_sel.replace(here.clone()) {
                self.tree_more.push(old);
            }
            self.tree_more.retain(|p| p.as_path() != here.as_path());
            return;
        }
        self.tree_more.clear();
        self.tree_sel = Some(here);
    }

    /// What a menu opened on this row acts on: the whole group if the row is part of a
    /// group, the row alone otherwise. Right-clicking a row that is not in the group
    /// collapses the group to it first, which is what makes the menu, the keyboard and
    /// the status bar all talk about the same thing.
    fn menu_group(&self, path: &std::path::Path) -> Vec<std::path::PathBuf> {
        if self.row_selected(path) {
            self.sel_rows()
        } else {
            vec![path.to_path_buf()]
        }
    }

    /// Put files or folders on the Explorer's clipboard, cut or copied.
    fn set_clip(&mut self, paths: Vec<std::path::PathBuf>, cut: bool) {
        if paths.is_empty() {
            return;
        }
        let what = if cut { "cut" } else { "copied" };
        let named = if paths.len() == 1 {
            short_name(&paths[0].to_string_lossy())
        } else {
            format!("{} items", paths.len())
        };
        self.file_clip = Some(files::Clip { paths, cut });
        self.status = format!("{what} {named} — Ctrl+V pastes it where the tree is");
    }

    /// Paste what the Explorer is holding into `dest` (default: the folder the
    /// tree is browsing). A move re-targets everything that remembers the old
    /// path, which is the difference between moving a source file and moving a
    /// source file *away from its open tab*.
    fn paste_files(&mut self, dest: Option<std::path::PathBuf>) {
        let Some(clip) = self.file_clip.clone() else {
            self.status = "nothing to paste".into();
            return;
        };
        let Some(dest) = dest.filter(|d| d.is_dir()).or_else(|| self.target_dir()) else {
            self.status = "open a folder first".into();
            return;
        };
        let rep = files::paste(&clip, &dest);
        // Only a move has to rewrite the paths of everything that had the old
        // name. A copy leaves the original exactly where it was, so re-targeting
        // its tab to the copy would be exactly wrong: the buffer being edited,
        // its dirty marker and its diff baseline belong to the original.
        if clip.cut {
            for (from, to) in &rep.done {
                self.retarget(&from.to_string_lossy(), &to.to_string_lossy());
            }
        }
        if clip.cut && !rep.done.is_empty() {
            // a cut that landed is spent; one that did not is still in hand
            self.file_clip = None;
        }
        self.said_paste(if clip.cut { "moved" } else { "copied" }, &dest, &rep);
    }

    /// Carry rows to a folder by dragging them there — the same operation as Cut and
    /// Paste, with the same collision rules (a taken name steps aside rather than
    /// overwriting), the same cross-device fallback and the same rewriting of every
    /// path the app remembers; reached by dragging instead of by two keystrokes. It
    /// deliberately does not touch the clipboard: a drag that has landed should not
    /// leave those rows still sitting cut, so a later Ctrl+V moves something else.
    ///
    /// Ctrl held on the drop means copy, the way every file manager reads it: the same
    /// gesture, with a modifier asking for the other one of the two answers.
    fn move_rows(
        &mut self,
        paths: &[std::path::PathBuf],
        dest: &std::path::Path,
        copy: bool,
    ) {
        if paths.is_empty() {
            return;
        }
        if paths.iter().all(|p| p.as_path() == dest) {
            self.status = "dropping a folder onto itself moves nothing".into();
            return;
        }
        let clip = files::Clip {
            paths: paths.to_vec(),
            cut: !copy,
        };
        let rep = files::paste(&clip, dest);
        if clip.cut {
            for (from, to) in &rep.done {
                self.retarget(&from.to_string_lossy(), &to.to_string_lossy());
            }
            if !rep.done.is_empty() {
                // what was carried is not here any more: the rows it was made from are
                // gone, and a selection left pointing at them is a selection of ghosts
                self.clear_sel();
            }
        }
        self.said_paste(if copy { "copied" } else { "moved" }, dest, &rep);
    }
    /// What a move or a copy that has been asked for says back: how many landed, where
    /// they went, and which were refused and why. Refusals are not swallowed — moving a
    /// folder into itself, or onto the folder it is already in, is the kind of thing a
    /// person wants named rather than watching a list quietly unchanged.
    ///
    /// It also asks for another frame: the rows were painted *before* the move ran, in the
    /// same frame as the drop, so a list that is not redrawn goes on showing files that are
    /// no longer there — and a pointer that has stopped moving asks for no frame of its own.
    fn said_paste(&mut self, verb: &str, dest: &std::path::Path, rep: &files::Paste) {
        self.needs_repaint = true;
        let into = match &self.project_root {
            Some(r) => short_path(dest, r),
            None => dest.display().to_string(),
        };
        let head = match rep.done.len() {
            0 => format!("nothing {verb}"),
            1 => format!(
                "{verb} {} into {}",
                short_name(&rep.done[0].1.to_string_lossy()),
                into
            ),
            n => format!("{verb} {} items into {}", n, into),
        };
        self.status = if rep.skipped.is_empty() {
            head
        } else {
            format!("{head} — not applied: {}", rep.skipped.join("; "))
        };
    }

    /// A file, or a folder with everything inside it, changed name on disk:
    /// rewrite every path the app remembers. Tabs, dirty buffers, the editor's
    /// text and undo state, the Explorer's expansion, and the design's own
    /// source list all key off the path, so a rename that updates only the row
    /// that was clicked leaves an open tab pointing at a file that is gone.
    fn retarget(&mut self, old: &str, new: &str) {
        if old == new {
            return;
        }
        // per-file state the extension host keeps, then the app's own maps
        let touched: Vec<String> = self
            .open_files
            .iter()
            .filter(|p| files::moved_to(p, old, new).is_some())
            .cloned()
            .collect();
        for from in touched {
            if let Some(to) = files::moved_to(&from, old, new) {
                self.ext.rename(&from, &to);
            }
        }
        remap_map(&mut self.src_cache, old, new);
        remap_map(&mut self.dirty_since, old, new);
        remap_map(&mut self.gutter_cache, old, new);
        remap_map(&mut self.git_baseline, old, new);
        remap_map(&mut self.diag_cache, old, new);
        remap_map(&mut self.fold_cache, old, new);
        remap_set(&mut self.dirty, old, new);
        if let Some(set) = self.confirm_close.as_mut() {
            remap_set(set, old, new);
        }
        for list in [&mut self.open_files, &mut self.files] {
            for f in list.iter_mut() {
                if let Some(to) = files::moved_to(f, old, new) {
                    *f = to;
                }
            }
        }
        // Tree expansion follows, or a moved folder comes back collapsed and the
        // person has to open their way back into it.
        let moved_dirs: Vec<std::path::PathBuf> = self
            .expanded
            .iter()
            .filter_map(|d| {
                files::moved_to(&d.to_string_lossy(), old, new).map(std::path::PathBuf::from)
            })
            .collect();
        self.expanded
            .retain(|d| files::moved_to(&d.to_string_lossy(), old, new).is_none());
        self.expanded.extend(moved_dirs);
        // Tabs in every pane, and whichever tab each pane had open.
        fn go(p: &mut Pane, old: &str, new: &str) {
            match p {
                Pane::Leaf(l) => {
                    for f in l.tabs.iter_mut() {
                        if let Some(to) = files::moved_to(f, old, new) {
                            *f = to;
                        }
                    }
                    if let Some(a) = l.active_tab.clone()
                        && let Some(to) = files::moved_to(&a, old, new)
                    {
                        l.active_tab = Some(to);
                    }
                }
                Pane::Group(g) => {
                    go(&mut g.first, old, new);
                    go(&mut g.second, old, new);
                }
            }
        }
        go(&mut self.root, old, new);
        // the single paths the app holds on to
        if let Some(a) = self.active_tab.clone()
            && let Some(to) = files::moved_to(&a, old, new)
        {
            self.active_tab = Some(to);
        }
        if let Some(t) = self.tree_sel.clone()
            && let Some(to) = files::moved_to(&t.to_string_lossy(), old, new)
        {
            self.tree_sel = Some(std::path::PathBuf::from(to));
        }
        for p in self.tree_more.iter_mut() {
            if let Some(to) = files::moved_to(&p.to_string_lossy(), old, new) {
                *p = std::path::PathBuf::from(to);
            }
        }
        for p in self.tree_rows.iter_mut().chain(self.tree_rows_now.iter_mut()) {
            if let Some(to) = files::moved_to(&p.to_string_lossy(), old, new) {
                *p = std::path::PathBuf::from(to);
            }
        }
        for p in self.pending_delete.iter_mut() {
            if let Some(to) = files::moved_to(&p.to_string_lossy(), old, new) {
                *p = std::path::PathBuf::from(to);
            }
        }
        if let Some(to) = files::moved_to(&self.browser_path, old, new) {
            self.browser_path = to;
        }
        if let Some(e) = self.entry.clone()
            && let Entry::Rename(opath) = &e
            && let Some(to) = files::moved_to(&opath.to_string_lossy(), old, new)
        {
            self.entry = Some(Entry::Rename(std::path::PathBuf::from(to)));
        }
        self.sync_active_tab();
    }

    fn target_dir(&self) -> Option<std::path::PathBuf> {
        let cur = std::path::PathBuf::from(&self.browser_path);
        if cur.is_dir() {
            Some(cur)
        } else {
            self.project_root.clone()
        }
    }

    /// Where the open prompt will create: the folder it was started from (a
    /// right-clicked folder in the tree), as long as it is still a folder.
    fn entry_target(&self) -> Option<std::path::PathBuf> {
        self.entry_dir
            .clone()
            .filter(|d| d.is_dir())
            .or_else(|| self.target_dir())
    }

    /// Open the inline Explorer prompt. `dir` is the folder a new file or
    /// folder goes into; `None` means the folder currently being browsed.
    fn start_entry(&mut self, kind: Entry, name: &str, dir: Option<std::path::PathBuf>) {
        let Some(dir) = dir.filter(|d| d.is_dir()).or_else(|| self.target_dir()) else {
            self.status = "open a folder first".into();
            return;
        };
        self.entry = Some(kind);
        self.entry_name = name.to_string();
        self.entry_dir = Some(dir);
        self.entry_focus = true;
        // The box is drawn inside the tree, so open the tree down to where it
        // lives — a collapsed folder would otherwise swallow the prompt.
        if let Some(host) = self.entry_host() {
            let mut p: Option<&std::path::Path> = Some(&host);
            let top = self.explorer_root();
            while let Some(d) = p {
                if self.project_root.as_deref() == Some(d) || *d == top {
                    break;
                }
                self.expanded.insert(d.to_path_buf());
                p = d.parent();
            }
        }
    }

    /// Python testbench template for the loaded design (or a placeholder).
    fn py_template(&self) -> String {
        let (top, ports) = if self.loaded {
            let sc = &self.sim.scopes[self.sim.top];
            let ports = sc
                .ports
                .iter()
                .map(|(n, sid, d)| (n.clone(), d.clone(), self.sim.sigs[*sid].w))
                .collect::<Vec<_>>();
            (sc.name.clone(), ports)
        } else {
            ("<load a design>".to_string(), Vec::new())
        };
        pytb::template(&top, &ports)
    }

    /// The name the prompt will use: checked as typed, so an empty box says
    /// "enter a name" instead of creating a file called `.sv`, and with `.sv`
    /// added for a new file that gave no extension.
    fn entry_named(&self, kind: &Entry) -> Result<String, String> {
        let name = self.entry_name.trim();
        files::validate_name(name)?;
        if matches!(kind, Entry::NewFile) {
            Ok(files::with_default_ext(name))
        } else {
            Ok(name.to_string())
        }
    }

    fn commit_entry(&mut self) {
        let Some(kind) = self.entry.clone() else {
            return;
        };
        let named = self.entry_named(&kind);
        let res: Result<std::path::PathBuf, String> = match (named, &kind) {
            (Err(e), _) => Err(e),
            (Ok(name), Entry::NewFile) => match self.entry_target() {
                Some(dir) => {
                    let content = files::template_for(&name, &self.py_template());
                    files::create_file(&dir, &name, &content)
                }
                None => Err("open a folder first".into()),
            },
            (Ok(name), Entry::NewFolder) => self
                .entry_target()
                .ok_or_else(|| "open a folder first".to_string())
                .and_then(|d| files::create_dir(&d, &name)),
            (Ok(name), Entry::Rename(p)) => files::rename(p, &name),
        };
        match res {
            Ok(path) => {
                self.entry = None;
                self.entry_dir = None;
                let ps = path.to_string_lossy().to_string();
                match kind {
                    Entry::NewFile => {
                        self.open_file_tab(&ps);
                        self.center_on_code();
                        self.status = format!("created {}", path.display());
                    }
                    Entry::NewFolder => {
                        // the new folder should be visible where it was made
                        self.expanded.insert(path.clone());
                        self.browser_path = ps;
                        self.status = format!("created folder {}", path.display());
                    }
                    Entry::Rename(old) => {
                        self.retarget(&old.to_string_lossy(), &ps);
                        self.status = format!("renamed to {}", path.display());
                    }
                }
            }
            Err(e) => {
                self.status = e;
                self.entry_focus = true;
            }
        }
    }

    fn delete_path(&mut self, path: &std::path::Path) -> bool {
        let ps = path.to_string_lossy().to_string();
        match files::delete(path) {
            Ok(()) => {
                let prefix = format!("{ps}/");
                let gone: Vec<String> = self
                    .open_files
                    .iter()
                    .filter(|f| **f == ps || f.starts_with(&prefix))
                    .cloned()
                    .collect();
                for f in gone {
                    self.dirty.remove(&f);
                    self.confirm_close = None;
                    self.close_tab(&f);
                    self.ext.close(&f);
                }
                self.status = format!("deleted {}", short_name(&ps));
                true
            }
            Err(e) => {
                self.status = format!("cannot delete: {e}");
                false
            }
        }
    }

    fn row_menu(&mut self, r: &egui::Response, path: &std::path::Path, name: &str) {
        // Right-clicking a row that is not in the group collapses the group onto it. The
        // menu, the keyboard and a drag all act on the selection, so a menu opened over
        // one row must not be about a different set of rows to the one under the pointer.
        if r.secondary_clicked() && !self.row_selected(path) {
            self.pick_row(path, false, false);
        }
        let group = self.menu_group(path);
        let many = group.len();
        r.context_menu(|ui| {
            if many > 1 {
                // the menu is about all of them: say so, before the first button
                ui.label(
                    egui::RichText::new(format!("{many} rows selected"))
                        .small()
                        .weak(),
                );
            }
            // A folder is a place to put things, so this is where "make
            // something here" belongs for anything but the root. The prompt is
            // aimed at this folder, not at whatever the tree is browsing.
            if path.is_dir() {
                if ui.button("New File…").clicked() {
                    self.start_entry(Entry::NewFile, "", Some(path.to_path_buf()));
                    ui.close();
                }
                if ui.button("New Folder…").clicked() {
                    self.start_entry(Entry::NewFolder, "", Some(path.to_path_buf()));
                    ui.close();
                }
                ui.separator();
            }
            if ui
                .button("Cut")
                .on_hover_text(if many > 1 {
                    "pick up these rows; Paste puts them somewhere else and they are gone from here"
                } else {
                    "pick this up; Paste puts it somewhere else and it is gone from here"
                })
                .clicked()
            {
                self.set_clip(group.clone(), true);
                ui.close();
            }
            if ui
                .button("Copy")
                .on_hover_text(if many > 1 {
                    "duplicate these rows; Paste puts another copy somewhere else"
                } else {
                    "duplicate this; Paste puts another copy somewhere else"
                })
                .clicked()
            {
                self.set_clip(group.clone(), false);
                ui.close();
            }
            if path.is_dir()
                && let Some(clip) = self.file_clip.clone()
            {
                let what = if clip.paths.len() == 1 {
                    short_name(&clip.paths[0].to_string_lossy())
                } else {
                    format!("{} items", clip.paths.len())
                };
                if ui
                    .button(format!("Paste Into ({what})"))
                    .on_hover_text("a taken name becomes `name (2)` rather than overwriting")
                    .clicked()
                {
                    self.paste_files(Some(path.to_path_buf()));
                    ui.close();
                }
            }
            ui.separator();
            // searching the folder a person is already looking at, without typing its name
            if ui.button("Find in Folder…").clicked() {
                let dir = if path.is_dir() {
                    path.to_path_buf()
                } else {
                    path.parent()
                        .map(|p| p.to_path_buf())
                        .unwrap_or_else(|| path.to_path_buf())
                };
                self.search_folder(Some(dir));
                ui.close();
            }
            if ui.button("Reveal in File Manager").clicked() {
                if let Err(e) = reveal_in_file_manager(path) {
                    self.status = format!("cannot open file manager: {e}");
                }
                ui.close();
            }
            ui.separator();
            if ui.button("Copy Path").clicked() {
                ui.ctx().copy_text(path.to_string_lossy().to_string());
                self.status = "copied absolute path".into();
                ui.close();
            }
            if ui.button("Copy Relative Path").clicked() {
                let rel = match &self.project_root {
                    Some(root) => short_path(path, root),
                    None => path.to_string_lossy().to_string(),
                };
                ui.ctx().copy_text(rel);
                self.status = "copied relative path".into();
                ui.close();
            }
            ui.separator();
            let ren = ui
                .add_enabled(many == 1, egui::Button::new("Rename…"))
                .on_hover_text(if many > 1 {
                    "one row at a time: a name is typed into the row itself"
                } else {
                    "the row is edited where it stands, in the tree itself"
                });
            if ren.clicked() {
                self.start_entry(Entry::Rename(path.to_path_buf()), name, None);
                ui.close();
            }
            if ui
                .button(if many > 1 { "Delete All" } else { "Delete" })
                .on_hover_text(if many > 1 {
                    "every selected row, and everything inside the selected folders"
                } else {
                    "this row, and everything inside it if it is a folder"
                })
                .clicked()
            {
                self.pending_delete = group.clone();
                ui.close();
            }
        });
    }

    /// The folder the inline name box lives in: the folder a new file or folder
    /// is being made in, or the folder holding the thing being renamed. Its
    /// ancestors stay open, or the box could be collapsed out of existence.
    fn entry_host(&self) -> Option<std::path::PathBuf> {
        match &self.entry {
            Some(Entry::NewFile) | Some(Entry::NewFolder) => self.entry_target(),
            Some(Entry::Rename(p)) => p.parent().map(|p| p.to_path_buf()),
            None => None,
        }
    }

    /// The name box drawn **in the tree**: on the row that is being renamed, or
    /// as one more row at the end of the folder a new file/folder is being
    /// created in. VS Code puts the box where the thing goes, so there is no
    /// second place to look; Enter creates and Esc cancels, and for a new file
    /// the type picker sits at the end of the box — picking a type rewrites the
    /// extension of whatever name has been typed, and a typed extension names
    /// the type back.
    fn name_row(
        &mut self,
        ui: &mut egui::Ui,
        th: &Theme,
        kind: &Entry,
        icon: Icon,
        icol: Option<Color32>,
    ) {
        let new_file = matches!(kind, Entry::NewFile);
        let renaming = matches!(kind, Entry::Rename(_));
        let hint = if new_file {
            "name (e.g. adder.sv, tb.py)"
        } else if renaming {
            "new name"
        } else {
            "folder name"
        };
        let mut pick: Option<&'static str> = None;
        let mut ok = false;
        let mut cancel = false;
        egui::Frame::new()
            .fill(th.select)
            .corner_radius(2.0)
            .inner_margin(egui::Margin::symmetric(4, 2))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    // the icon slot is what lines the box up with its row
                    let (ir, _) = ui.allocate_exact_size(Vec2::new(15.0, 15.0), Sense::hover());
                    theme::paint_icon(ui.painter(), ir, icon, icol.unwrap_or(th.dim), th.sidebar);
                    // right-to-left, so the box takes whatever width is left
                    // over the type picker instead of a guessed width
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if new_file {
                            let typed = files::kind_of_name(&self.entry_name);
                            let label = typed
                                .map(|k| format!(".{}", k.ext))
                                .unwrap_or_else(|| "type…".into());
                            ui.menu_button(label, |ui| {
                                for k in files::KINDS {
                                    let what = if k.ext.is_empty() {
                                        k.label.to_string()
                                    } else {
                                        format!("{}   .{}", k.label, k.ext)
                                    };
                                    if ui.button(what).on_hover_text(k.note).clicked() {
                                        pick = Some(k.ext);
                                        ui.close();
                                    }
                                }
                            });
                        }
                        let r = ui.add(
                            egui::TextEdit::singleline(&mut self.entry_name)
                                .hint_text(hint)
                                .font(egui::FontId::proportional(13.0))
                                .desired_width(ui.available_width()),
                        );
                        let r = r.on_hover_text("Enter: create · Esc: cancel");
                        if self.entry_focus {
                            r.request_focus();
                            r.scroll_to_me(Some(egui::Align::Center));
                            self.entry_focus = false;
                            if renaming {
                                // a rename starts on the stem, not on the
                                // extension, so typing replaces the name only
                                let n = self.entry_name.clone();
                                let end =
                                    n.rfind('.').filter(|i| *i > 0).unwrap_or(n.chars().count());
                                if let Some(mut st) = egui::TextEdit::load_state(ui.ctx(), r.id) {
                                    st.cursor.set_char_range(Some(egui::text::CCursorRange::two(
                                        egui::text::CCursor::new(0),
                                        egui::text::CCursor::new(end),
                                    )));
                                    st.store(ui.ctx(), r.id);
                                }
                            }
                        }
                        ok |= r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        // Escape cancels the name, but not while the type list
                        // is the thing holding the keyboard — then it closes it.
                        let esc = ui.input(|i| i.key_pressed(egui::Key::Escape));
                        cancel |= esc && r.has_focus();
                    });
                });
            });
        if let Some(ext) = pick {
            // Choosing a type is not choosing to create: the name stays in the
            // box and the box keeps the caret.
            self.entry_name = files::set_ext(&self.entry_name, ext);
            self.entry_focus = true;
        } else if ok {
            self.commit_entry();
        } else if cancel {
            self.entry = None;
            self.entry_dir = None;
        }
    }

    fn file_browser(&mut self, ui: &mut egui::Ui, ctx: &Context) {
        let th = self.th;
        ui.horizontal(|ui| {
            if icon_button(ui, &th, Icon::FolderOpen, "Open folder…", 26.0, None).clicked() {
                self.open_folder_dialog();
            }
            if icon_button(ui, &th, Icon::FileOpen, "Open design file…", 26.0, None).clicked() {
                self.open_design_dialog();
            }
            if icon_button(
                ui,
                &th,
                Icon::NewFile,
                "New file…  (.sv, .v, .py, …)",
                26.0,
                Some(new_file_color()),
            )
            .clicked()
            {
                self.start_entry(Entry::NewFile, "", None);
            }
            if icon_button(ui, &th, Icon::Folder, "New folder…", 26.0, Some(th.warn)).clicked() {
                self.start_entry(Entry::NewFolder, "", None);
            }
            if self.project_root.is_some()
                && icon_button(
                    ui,
                    &th,
                    Icon::Play,
                    "Load project (all .sv/.v)",
                    26.0,
                    Some(th.good),
                )
                .clicked()
            {
                self.load_project();
            }
        });
        ui.horizontal(|ui| {
            let resp = ui.add(
                egui::TextEdit::singleline(&mut self.path_entry)
                    .hint_text("or paste a path…")
                    .desired_width(ui.available_width() - 40.0),
            );
            let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if ui.button("Go").clicked() || enter {
                let p = std::path::PathBuf::from(self.path_entry.trim());
                if p.is_dir() {
                    self.open_workspace(&p, true);
                } else if p.is_file() {
                    self.open_design_path(&p);
                } else if !self.path_entry.trim().is_empty() {
                    self.status = format!("not found: {}", self.path_entry);
                }
            }
        });
        ui.add_space(2.0);
        if let Some(root) = self.project_root.clone() {
            let cur = std::path::PathBuf::from(&self.browser_path);
            let cur = if cur.is_dir() { cur } else { root.clone() };
            // The tree is drawn from here, not always from the project root: step
            // above the project and the tree follows, which is what makes "up one
            // level" a place to stand while looking for a sibling project or
            // another folder this one sits among.
            let tree_from = self.explorer_root();
            let above = !cur.starts_with(&root);
            // path breadcrumb / up
            ui.horizontal(|ui| {
                if cur.parent().is_some() {
                    let tip = if above {
                        "Go up one more level (Alt+Up)"
                    } else {
                        "Go up one level (Alt+Up): the tree follows above the project folder, so you can browse beside it — nothing about the project changes"
                    };
                    if icon_button(
                        ui,
                        &th,
                        Icon::Up,
                        tip,
                        22.0,
                        if above { Some(th.accent) } else { None },
                    )
                    .clicked()
                    {
                        self.tree_up();
                    }
                }
                let (label, tip) = if above {
                    (
                        cur.display().to_string(),
                        format!(
                            "above the project folder — the project is inside this folder, and everything still belongs to {}",
                            short_name(&root.to_string_lossy())
                        ),
                    )
                } else if cur == root {
                    (
                        root.display().to_string(),
                        "the project folder".to_string(),
                    )
                } else {
                    (
                        short_path(&cur, &root),
                        cur.display().to_string(),
                    )
                };
                ui.label(egui::RichText::new(label).small().weak()).on_hover_text(tip);
                if above
                    && ui
                        .small_button("Project")
                        .on_hover_text(
                            "Back down to the project folder, wherever the tree has got to",
                        )
                        .clicked()
                {
                    self.tree_to_project();
                }
                if above
                    && ui
                        .small_button("Open here")
                        .on_hover_text(format!(
                            "Make {} the project folder instead — browsing above the project changes nothing about it; this button does",
                            cur.display()
                        ))
                        .clicked()
                {
                    self.set_root(cur.clone());
                }
            });
            if !self.pending_delete.is_empty() {
                let going = self.pending_delete.clone();
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        egui::RichText::new(match going.len() {
                            1 => format!("Delete {}?", short_name(&going[0].to_string_lossy())),
                            n => format!(
                                "Delete {n} rows, and what is inside the folders among them?"
                            ),
                        })
                        .color(th.bad),
                    );
                    if ui.small_button("Delete").clicked() {
                        let mut gone = 0;
                        for p in &going {
                            if self.delete_path(p) {
                                gone += 1;
                            }
                        }
                        if going.len() > 1 {
                            self.status = if gone == going.len() {
                                format!("deleted {gone} rows")
                            } else {
                                format!("deleted {gone} of {} rows", going.len())
                            };
                        }
                        self.pending_delete.clear();
                        self.clear_sel();
                    }
                    if ui.small_button("Cancel").clicked() {
                        self.pending_delete.clear();
                    }
                });
            }
            // The filter box stays out of the way until asked for, the way VS
            // Code's "Find in Explorer" does, so the row is mostly the tree
            // controls. Hiding it clears it: a filter that cannot be seen must
            // not keep hiding files. Escape in the box does the same.
            ui.horizontal(|ui| {
                let searching = self.tree_filter_open;
                let tip = if searching {
                    "Hide file filter"
                } else {
                    "Filter files… (show only names containing this text)"
                };
                if icon_button(
                    ui,
                    &th,
                    Icon::Search,
                    tip,
                    22.0,
                    if searching { Some(th.accent) } else { None },
                )
                .clicked()
                {
                    self.tree_filter_open = !searching;
                    if self.tree_filter_open {
                        self.filter_focus = true;
                    } else {
                        self.tree_filter.clear();
                    }
                }
                if searching {
                    let r = ui.add(
                        egui::TextEdit::singleline(&mut self.tree_filter)
                            .hint_text("filter files…")
                            .desired_width((ui.available_width() - 56.0).max(60.0)),
                    );
                    if self.filter_focus {
                        r.request_focus();
                        self.filter_focus = false;
                    }
                    if r.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        self.tree_filter.clear();
                        self.tree_filter_open = false;
                    }
                }
                if ui
                    .small_button("⊟")
                    .on_hover_text("Collapse all folders")
                    .clicked()
                {
                    self.expanded.clear();
                }
                if ui
                    .small_button("⊞")
                    .on_hover_text("Expand all folders")
                    .clicked()
                {
                    let mut all = Vec::new();
                    collect_dirs(&self.explorer_root(), &mut all, 0);
                    self.expanded.extend(all);
                }
            });
            // reveal the active file by expanding its ancestors (once per change)
            if self.revealed != self.active_tab {
                if let Some(t) = &self.active_tab {
                    let mut p = std::path::Path::new(t).parent();
                    while let Some(d) = p {
                        let top = self.explorer_root();
                        if *d == top || !d.starts_with(&top) {
                            break;
                        }
                        self.expanded.insert(d.to_path_buf());
                        p = d.parent();
                    }
                }
                self.revealed = self.active_tab.clone();
            }
            // Ctrl+X / Ctrl+C / Ctrl+V belong to the Explorer row that is being
            // held. The gate is that nothing else has the keyboard, because those
            // same three keys are copy/paste in the editor and typing in a box —
            // stealing them from an editor with the caret in it would be worse
            // than a tree with no clipboard.
            if self.tree_sel.is_some() && ctx.memory(|m| m.focused().is_none()) {
                let (cut, copy, paste, all, del) = ctx.input_mut(|i| {
                    (
                        i.consume_key(egui::Modifiers::COMMAND, egui::Key::X),
                        i.consume_key(egui::Modifiers::COMMAND, egui::Key::C),
                        i.consume_key(egui::Modifiers::COMMAND, egui::Key::V),
                        i.consume_key(egui::Modifiers::COMMAND, egui::Key::A),
                        i.key_pressed(egui::Key::Delete),
                    )
                });
                if all {
                    // Ctrl+A takes every row the tree is showing — collapsed folders
                    // included, because what you cannot see you did not ask for.
                    let rows = self.tree_rows.clone();
                    if !rows.is_empty() {
                        self.tree_sel = Some(rows[0].clone());
                        self.tree_more = rows[1..].to_vec();
                        self.status = format!(
                            "{} rows selected — Ctrl+X picks them up, Delete asks before removing them",
                            rows.len()
                        );
                    }
                } else if cut || copy {
                    let rows = self.sel_rows();
                    if !rows.is_empty() {
                        self.set_clip(rows, cut);
                    }
                } else if paste {
                    self.paste_files(None);
                } else if del {
                    // Nothing is deleted here: this arms the confirmation line, which is
                    // the same line a single row's Delete goes through.
                    self.pending_delete = self.sel_rows();
                }
            }
            let q = self.tree_filter.trim().to_lowercase();
            let here = if above {
                cur.display().to_string()
            } else {
                short_path(&cur, &root)
            };
            // Right-clicking empty space in the tree is where "make something
            // here" comes from. The blank rect is allocated inside the scroll
            // area *after* the rows, so it covers only the space left below
            // them and a right-click that lands on a row still belongs to that
            // row's own menu.
            let mut blank: Option<egui::Response> = None;
            // The tree scrolls sideways too: a row is as wide as the visible
            // panel, but a name longer than that keeps its length, so it can be
            // scrolled to and read in full instead of being cut with an ellipsis.
            let view_w = ui.available_width();
            // A Shift+click ranges over the rows on screen, and it is handled while they
            // are being drawn — so the list of rows it measures against is the previous
            // frame's complete one, not the half-filled list of this one.
            self.tree_rows = std::mem::take(&mut self.tree_rows_now);
            egui::ScrollArea::both()
                .id_salt("explorer-tree")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let view = (view_w, ui.cursor().min.x);
                    self.probe_left = MAX_PROBE_PER_FRAME;
                    if !self.tree_dir(ui, &tree_from, &q, 0, view) {
                        ui.label(egui::RichText::new("nothing to show").small().weak());
                    }
                    blank = Some(ui.interact(
                        ui.available_rect_before_wrap(),
                        egui::Id::new("explorer-blank"),
                        egui::Sense::click(),
                    ));
                });
            if let Some(blank) = blank {
                // Dropping rows in the empty space below the tree means "here", the folder
                // the tree is browsing — the same answer the blank context menu gives.
                self.take_drop(&blank, &cur, ui.painter(), ctx, Some(th.accent));
                blank.context_menu(|ui| {
                    ui.label(egui::RichText::new(format!("in {here}")).small().weak());
                    if ui.button("Find in This Folder…").clicked() {
                        self.search_folder(Some(cur.clone()));
                        ui.close();
                    }
                    if ui.button("New File…").clicked() {
                        self.start_entry(Entry::NewFile, "", Some(cur.clone()));
                        ui.close();
                    }
                    if ui.button("New Folder…").clicked() {
                        self.start_entry(Entry::NewFolder, "", Some(cur.clone()));
                        ui.close();
                    }
                    if let Some(clip) = self.file_clip.clone() {
                        let what = if clip.paths.len() == 1 {
                            short_name(&clip.paths[0].to_string_lossy())
                        } else {
                            format!("{} items", clip.paths.len())
                        };
                        let verb = if clip.cut { "Move" } else { "Copy" };
                        if ui
                            .button(format!("{verb} {what} here"))
                            .on_hover_text(if clip.cut {
                                "the original moves here; copies keep what they are named and step aside if the name is taken"
                            } else {
                                "duplicates stay; a taken name becomes `name (2)` rather than overwriting"
                            })
                            .clicked()
                        {
                            self.paste_files(Some(cur.clone()));
                            ui.close();
                        }
                    }
                    ui.separator();
                    if ui.button("Open Containing Folder").clicked() {
                        if let Err(e) = reveal_in_file_manager(&cur) {
                            self.status = format!("cannot open file manager: {e}");
                        }
                        ui.close();
                    }
                });
            }
        } else {
            ui.label("No folder open.\nUse “Open folder…” or “Open file…”, or drop a file/folder onto the window.");
        }
    }

    /// Render one folder's children as an expandable tree. Returns whether
    /// anything was shown (used to hide folders with no filter matches).
    /// What the Explorer paints for a file: red for a syntax error, amber for something
    /// svboard read but could not give behaviour to.
    ///
    /// Answers come from what has already been looked at — the open editors and the
    /// loaded design — and otherwise the file is read and judged here, as its row comes
    /// into view and a few files per frame at most. A tree of two thousand sources must
    /// not turn a repaint into two thousand parses; the flag shows up a moment later, the
    /// same way a linter's marks do.
    fn file_flag(&mut self, path: &std::path::Path) -> diag::Flag {
        let key = path.to_string_lossy().to_string();
        // No checker for this language: nothing is known, and nothing is guessed.
        if diag::checker(editor::lang_of(&key)).is_none() {
            return diag::Flag::Clean;
        }
        // A file open under the cursor with unsaved text is the editor's business: it
        // checks what is typed, not what is on disk, and its answer is already on
        // record. Reading the disk here would paint a stale verdict on live work.
        if self.dirty.contains(&key) {
            return match self.diag_cache.get(&key) {
                Some((_, _, d)) if !d.is_empty() => diag::Flag::Bad,
                _ => diag::Flag::Clean,
            };
        }
        let md = match std::fs::metadata(path) {
            Ok(m) => m,
            Err(_) => return diag::Flag::Clean,
        };
        if md.len() > MAX_PROBE_BYTES {
            // a generated or vendored megasource is not worth reading to colour a row
            return diag::Flag::Clean;
        }
        let stamp = probe_stamp(&md);
        if let Some((h, f)) = self.file_flags.get(&key) {
            if *h == stamp {
                return *f;
            }
        }
        if self.probe_left == 0 {
            // the answer on record is stale, but it is truer than calling it clean
            return self
                .file_flags
                .get(&key)
                .map(|(_, f)| *f)
                .unwrap_or(diag::Flag::Clean);
        }
        self.probe_left -= 1;
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(_) => return diag::Flag::Clean,
        };
        let flag = diag::flag_of(&diag::report(&key, &text));
        self.file_flags.insert(key, (stamp, flag));
        flag
    }

    /// What the pointer is holding, modifier-wise, when a row is clicked. `command`
    /// counts as Ctrl, because on a Mac that is the key a Cmd+click arrives with.
    fn mod_keys(ctx: &Context) -> (bool, bool) {
        ctx.input(|i| (
            i.modifiers.ctrl || i.modifiers.command,
            i.modifiers.shift,
        ))
    }

    /// The rows currently in the air, dragged out of the tree, if any.
    fn carried_rows(ctx: &Context) -> Vec<std::path::PathBuf> {
        egui::DragAndDrop::payload::<TreeDrag>(ctx)
            .map(|d| d.paths.clone())
            .unwrap_or_default()
    }

    /// A row being dragged: what goes into the air, and what is painted under the pointer
    /// while it is there. The group rule is the same one the context menu uses — a row
    /// that is part of a selection carries the selection, a row that is not carries only
    /// itself, so dragging one row out of a group of six does not quietly move six.
    fn carry_row(&mut self, r: &egui::Response, path: &std::path::Path, ctx: &Context) {
        if !r.dragged() {
            return;
        }
        let group = self.menu_group(path);
        let n = group.len();
        egui::DragAndDrop::set_payload(ctx, TreeDrag { paths: group });
        let Some(pp) = ctx.input(|i| i.pointer.hover_pos()) else {
            return;
        };
        let label = if n == 1 {
            short_name(&path.to_string_lossy())
        } else {
            format!("{n} rows")
        };
        let col = Color32::from_gray(235);
        let at = pp + egui::vec2(12.0, 14.0);
        let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, r.id));
        let gal = p.layout_no_wrap(label, egui::FontId::proportional(12.0), col);
        let rect = egui::Rect::from_min_size(at, gal.size() + egui::vec2(10.0, 6.0));
        p.rect_filled(rect, 3.0, Color32::from_black_alpha(210));
        p.galley(at + egui::vec2(5.0, 3.0), gal, col);
    }

    /// A place rows can be dropped: outline it while something is over it, and on release
    /// put them there. Ctrl held at the moment of the drop asks for a copy instead of a
    /// move, which is how every file manager reads the same gesture.
    fn take_drop(
        &mut self,
        r: &egui::Response,
        dir: &std::path::Path,
        painter: &egui::Painter,
        ctx: &Context,
        ring: Option<Color32>,
    ) {
        if !egui::DragAndDrop::has_payload_of_type::<TreeDrag>(ctx) {
            return;
        }
        if r.contains_pointer() {
            painter.rect_stroke(
                r.rect,
                2.0,
                egui::Stroke::new(1.5, ring.unwrap_or(self.th.accent)),
                egui::StrokeKind::Middle,
            );
        }
        if let Some(d) = r.dnd_release_payload::<TreeDrag>() {
            let copy = ctx.input(|i| i.modifiers.ctrl || i.modifiers.command);
            self.move_rows(&d.paths, dir, copy);
        }
    }

    /// Is this row one of the ones being carried? Those rows are painted dimmed, the way a
    /// file manager marks what is in the air.
    fn row_in_the_air(&self, p: &std::path::Path, air: &[std::path::PathBuf]) -> bool {
        !air.is_empty() && air.iter().any(|q| q.as_path() == p)
    }

    fn tree_dir(
        &mut self,
        ui: &mut egui::Ui,
        dir: &std::path::Path,
        q: &str,
        depth: usize,
        view: (f32, f32),
    ) -> bool {
        let th = self.th;
        let Ok(rd) = std::fs::read_dir(dir) else {
            ui.label(
                egui::RichText::new("cannot read directory")
                    .small()
                    .color(th.bad),
            );
            return true;
        };
        let mut entries: Vec<_> = rd.filter_map(|e| e.ok()).collect();
        entries.sort_by_key(|e| {
            (
                !e.path().is_dir(),
                e.file_name().to_string_lossy().to_lowercase(),
            )
        });
        let mut shown = false;
        // A row spans the visible tree, so hover and selection reach the panel
        // edge; `view` is (visible width, left edge of the tree), which lets a
        // row subtract the indentation it sits at. The horizontal scrollbar then
        // appears only for names too long to fit, never for nesting.
        let fill = (view.0 - (ui.cursor().min.x - view.1)).max(60.0);
        // The inline name box belongs to one place in this folder: the row being
        // renamed, or one more row at the end for a new file/folder.
        let kind = self.entry.clone();
        let host = self.entry_host();
        for e in entries {
            let path = e.path();
            let name = e.file_name().to_string_lossy().to_string();
            // a rename edits the row itself, filter or no filter
            let renaming = matches!(&kind, Some(Entry::Rename(old)) if *old == path);
            if renaming {
                shown = true;
                let (ic, icol) = if path.is_dir() {
                    (Icon::Folder, Some(th.warn))
                } else {
                    self.ext
                        .reg
                        .icon_for(&name)
                        .unwrap_or_else(|| file_icon(&name))
                };
                // `kind` is the rename this row is editing: that is why we are here
                if let Some(k) = kind.as_ref() {
                    self.name_row(ui, &th, k, ic, icol);
                }
                continue;
            }
            if path.is_dir() {
                // The box lives inside a folder, so that folder and every folder
                // above it stay open: collapsing one must not hide the box.
                let hosting = host.as_ref().is_some_and(|h| h.starts_with(&path));
                let open = !q.is_empty() || hosting || self.expanded.contains(&path);
                if !q.is_empty() && !hosting && (depth > 12 || !dir_has_match(&path, q, 0)) {
                    continue;
                }
                shown = true;
                self.tree_rows_now.push(path.clone());
                let ic = if open { Icon::FolderOpen } else { Icon::Folder };
                let air = Self::carried_rows(ui.ctx());
                let sel = self.browser_path == path.to_string_lossy()
                    || self.row_selected(&path);
                let carrying = self.row_in_the_air(&path, &air);
                let r = list_row_draggable(
                    ui,
                    &th,
                    &theme::RowSpec {
                        icon: ic,
                        icon_col: Some(th.warn),
                        label: &name,
                        min_w: fill,
                        selected: sel,
                        tint: None,
                    },
                    carrying,
                )
                .on_hover_text(
                    "click: expand/collapse · ctrl+click: add to the selection · shift+click: this row and the rows between it · drag: move these into a folder · right-click: new file / cut / copy / rename / delete",
                );
                if r.clicked() {
                    let (ctrl, shift) = Self::mod_keys(ui.ctx());
                    self.pick_row(&path, ctrl, shift);
                    // Only a plain click changes which folder is being browsed and folds
                    // this one away: a Ctrl or Shift click is about the selection, and the
                    // rows being selected have to stay on screen to be seen being selected.
                    if !ctrl && !shift {
                        self.browser_path = path.to_string_lossy().to_string();
                        if hosting {
                            self.expanded.insert(path.clone());
                        } else if self.expanded.contains(&path) {
                            self.expanded.remove(&path);
                        } else {
                            self.expanded.insert(path.clone());
                        }
                    }
                }
                self.carry_row(&r, &path, ui.ctx());
                // A folder row takes what is being dragged: drop `rtl` onto `doc` and that
                // is where it lands.
                self.take_drop(&r, &path, ui.painter(), ui.ctx(), Some(th.warn));
                self.row_menu(&r, &path, &name);
                if open && depth < 32 {
                    ui.indent(("tree", &path), |ui| {
                        self.tree_dir(ui, &path, q, depth + 1, view);
                    });
                }
            } else {
                if !q.is_empty() && !name.to_lowercase().contains(q) {
                    continue;
                }
                shown = true;
                self.tree_rows_now.push(path.clone());
                let selected = self.active_tab.as_deref() == Some(path.to_string_lossy().as_ref())
                    || self.row_selected(&path);
                let (ic, icol) = self
                    .ext
                    .reg
                    .icon_for(&name)
                    .unwrap_or_else(|| file_icon(&name));
                // A file that will not parse, or that svboard had to approximate
                // something in, is reddened or ambered here: the place a broken file has
                // to be visible is the list you are still looking through, not only the
                // editor it opens into.
                let flag = self.file_flag(&path);
                let air = Self::carried_rows(ui.ctx());
                let carrying = self.row_in_the_air(&path, &air);
                let r = list_row_draggable(
                    ui,
                    &th,
                    &theme::RowSpec {
                        icon: ic,
                        icon_col: icol,
                        label: &name,
                        min_w: fill,
                        selected,
                        tint: theme::flag_tint(&th, flag),
                    },
                    carrying,
                )
                .on_hover_text("click: open in editor · ctrl+click: add to the selection · shift+click: this row and the rows between it · drag: move into a folder · double-click: load as design (.sv/.f) · right-click: cut / copy / rename / delete");
                let design = [".sv", ".v", ".vh", ".svh", ".f"]
                    .iter()
                    .any(|e| name.ends_with(e));
                if r.double_clicked() && design {
                    self.open_design_path(&path);
                } else if r.clicked() {
                    let (ctrl, shift) = Self::mod_keys(ui.ctx());
                    self.pick_row(&path, ctrl, shift);
                    // Ctrl and Shift are about the group, not about what is on screen: a
                    // file being added to a selection is not opened in an editor.
                    if !ctrl && !shift {
                        if let Some(p) = path.parent() {
                            self.browser_path = p.to_string_lossy().to_string();
                        }
                        self.open_file_tab(&path.to_string_lossy());
                    }
                }
                self.carry_row(&r, &path, ui.ctx());
                // A file row is not a folder, but the folder it stands in is: dropping onto
                // a sibling puts the carried rows beside it, which is what someone aiming
                // at the folder, a few pixels off, means.
                if let Some(par) = path.parent() {
                    let par = par.to_path_buf();
                    self.take_drop(&r, &par, ui.painter(), ui.ctx(), Some(th.accent));
                }
                self.row_menu(&r, &path, &name);
            }
        }
        // The new file/folder box is the last row of the folder it creates in,
        // which is where the thing will be once it exists.
        if let (Some(k), Some(h)) = (&kind, &host) {
            if matches!(k, Entry::NewFile | Entry::NewFolder) && h.as_path() == dir {
                shown = true;
                let (ic, icol) = match k {
                    Entry::NewFolder => (Icon::Folder, Some(th.warn)),
                    _ => (Icon::NewFile, Some(new_file_color())),
                };
                self.name_row(ui, &th, k, ic, icol);
            }
        }
        shown || depth > 0
    }

    fn browse_for_root(&mut self, _ctx: &Context) {
        // Lightweight folder chooser: read the current path box value if set via
        // a follow-up text entry (handled in the panel). No-op placeholder; the
        // browser also offers a direct-path entry below the tree.
    }
}

fn canon(p: &str) -> String {
    std::fs::canonicalize(p)
        .map(|x| x.to_string_lossy().to_string())
        .unwrap_or_else(|_| p.to_string())
}

/// What saving a file means for the circuit board on screen.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum OnSave {
    /// nothing to refresh: no design is loaded, or this file is not one of the
    /// sources it was built from
    Ignore,
    /// re-elaborate the sources the design on screen came from
    Rebuild,
    /// the design on screen came from a filelist: re-read it (the save may have
    /// changed *which* files the design is) and rebuild from that
    Filelist,
    /// the design on screen would need `n` buffers that are not on disk yet, so a
    /// rebuild now would draw a mix of saved and unsaved code
    Unsaved(usize),
    /// something is driving the design (it is running, or a testbench owns it), so
    /// re-elaborating would throw away a run the person started
    Busy,
}

/// Does `p` live under one of the folders the design was built from? `include`
/// and `ifdef` headers are found beside the file that names them, so an `.svh`
/// next to the design changes the design even when no filelist names it.
fn under_design_tree(p: &str, files: &[String]) -> bool {
    let Some(dir) = std::path::Path::new(p).parent() else {
        return false;
    };
    files.iter().any(|f| {
        std::path::Path::new(f)
            .parent()
            .is_some_and(|base| dir.starts_with(base))
    })
}

/// True for the source files a design is made of — modules and the headers they
/// include — as opposed to a testbench, a constraints file or a README.
fn is_hdl_source(p: &str) -> bool {
    p.ends_with(".sv") || p.ends_with(".v") || p.ends_with(".svh") || p.ends_with(".vh")
}

/// Decide what a save does to the board render. Pure, because this is the part
/// worth arguing about in a test: which files count as this design's sources, and
/// when a rebuild would be built from a mix of saved and unsaved code, or would
/// stomp on a run in progress. `path` is the file just written (its buffer is
/// clean by then); `dirty` is every buffer that still has unsaved edits.
fn save_refresh(
    loaded: bool,
    busy: bool,
    key: Option<&str>,
    files: &[String],
    dirty: &[String],
    path: &str,
) -> OnSave {
    if !loaded {
        return OnSave::Ignore;
    }
    // the filelist itself, or a member of it: svboard keeps only the filelist in
    // `files`, so the filelist is what has to be read again
    let named = key == Some(path) || files.iter().any(|f| f == path);
    let what = if named && path.ends_with(".f") {
        OnSave::Filelist
    } else if named {
        OnSave::Rebuild
    } else if path.ends_with(".f") || (is_hdl_source(path) && under_design_tree(path, files)) {
        // a filelist somewhere else, or a header/include the design pulls in
        OnSave::Rebuild
    } else {
        return OnSave::Ignore;
    };
    if busy {
        return OnSave::Busy;
    }
    // Only what belongs to this design counts: an unsaved README elsewhere in the
    // project is nobody's business here.
    let n = dirty
        .iter()
        .filter(|d| d.as_str() != path && (is_hdl_source(d) || d.ends_with(".f")))
        .filter(|d| {
            key == Some(d.as_str()) || files.iter().any(|f| f == *d) || under_design_tree(d, files)
        })
        .count();
    if n > 0 { OnSave::Unsaved(n) } else { what }
}

/// Rewrite every key of a path-keyed cache that the move covers (`old` → `new`,
/// including the whole subtree under it) in one pass. Each of these maps is
/// something the app remembers *about a file* — its text, whether it is dirty,
/// its git gutter, its diagnostics — and none of them survive a rename on their
/// own: the buffer comes back from disk and the unsaved edits are gone.
fn remap_map<V>(m: &mut std::collections::HashMap<String, V>, old: &str, new: &str) {
    let hits: Vec<(String, String)> = m
        .keys()
        .filter_map(|k| files::moved_to(k, old, new).map(|to| (k.clone(), to)))
        .collect();
    for (from, to) in hits {
        if let Some(v) = m.remove(&from) {
            m.insert(to, v);
        }
    }
}

/// The same for a set of paths (`dirty`, the acknowledged close list).
fn remap_set(m: &mut std::collections::HashSet<String>, old: &str, new: &str) {
    let to: Vec<String> = m
        .iter()
        .filter_map(|k| files::moved_to(k, old, new))
        .collect();
    m.retain(|k| files::moved_to(k, old, new).is_none());
    m.extend(to);
}

fn short_name(p: &str) -> String {
    p.rsplit('/').next().unwrap_or(p).to_string()
}

fn short_path(p: &std::path::Path, root: &std::path::Path) -> String {
    match p.strip_prefix(root) {
        Ok(r) if r.as_os_str().is_empty() => ".".into(),
        Ok(r) => r.to_string_lossy().to_string(),
        Err(_) => p.to_string_lossy().to_string(),
    }
}

/// Show `path` in the OS file manager (selected where the platform supports
/// it, otherwise its containing folder is opened).
fn reveal_in_file_manager(path: &std::path::Path) -> std::io::Result<()> {
    use std::process::{Command, Stdio};
    let mut cmd;
    #[cfg(target_os = "macos")]
    {
        cmd = Command::new("open");
        cmd.arg("-R").arg(path);
    }
    #[cfg(target_os = "windows")]
    {
        cmd = Command::new("explorer");
        cmd.arg(format!("/select,{}", path.display()));
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let dir = path.parent().unwrap_or(path);
        cmd = Command::new("xdg-open");
        cmd.arg(dir);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
}

fn skip_dir(n: &str) -> bool {
    n == "target" || n == "node_modules" || n.starts_with('.')
}

fn collect_dirs(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>, depth: usize) {
    if depth > 8 {
        return;
    }
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.filter_map(|e| e.ok()) {
            let p = e.path();
            if p.is_dir() && !skip_dir(&e.file_name().to_string_lossy().to_lowercase()) {
                out.push(p.clone());
                collect_dirs(&p, out, depth + 1);
            }
        }
    }
}

/// Does any file under `dir` have a name containing `q` (lowercase)?
fn dir_has_match(dir: &std::path::Path, q: &str, depth: usize) -> bool {
    if depth > 8 {
        return false;
    }
    let Ok(rd) = std::fs::read_dir(dir) else {
        return false;
    };
    rd.filter_map(|e| e.ok()).any(|e| {
        let n = e.file_name().to_string_lossy().to_lowercase();
        let p = e.path();
        if p.is_dir() {
            !skip_dir(&n) && dir_has_match(&p, q, depth + 1)
        } else {
            n.contains(q)
        }
    })
}

fn collect_verilog(dir: &std::path::Path, out: &mut Vec<String>, depth: usize) {
    if depth > 8 {
        return;
    }
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.filter_map(|e| e.ok()) {
            let p = e.path();
            if p.is_dir() {
                let n = e.file_name().to_string_lossy().to_lowercase();
                if n == "target" || n.starts_with('.') || n == "node_modules" {
                    continue;
                }
                collect_verilog(&p, out, depth + 1);
            } else if n_is_verilog(&p) {
                out.push(p.to_string_lossy().to_string());
            }
        }
    }
}

fn n_is_verilog(p: &std::path::Path) -> bool {
    match p.extension().and_then(|e| e.to_str()) {
        Some("sv") | Some("v") | Some("svh") | Some("vh") => true,
        _ => false,
    }
}

fn pick_top(design: &ast::Design) -> String {
    let mut instantiated = std::collections::HashSet::new();
    for m in &design.modules {
        let mut children = Vec::new();
        source_resolve::instances(&m.items, &mut children);
        instantiated.extend(children);
    }
    let roots: Vec<&ast::ModuleDef> = design
        .modules
        .iter()
        .filter(|m| !instantiated.contains(&m.name))
        .collect();
    if let Some(tb) = roots.iter().find(|m| m.name.starts_with("tb_")) {
        return tb.name.clone();
    }
    if let Some(t) = roots.iter().find(|m| m.name.contains("top")) {
        return t.name.clone();
    }
    roots
        .iter()
        .map(|m| (m.name.clone(), count_items(&m.items)))
        .max_by_key(|(_, c)| *c)
        .map(|(n, _)| n)
        .or_else(|| design.modules.first().map(|m| m.name.clone()))
        .unwrap_or_default()
}

fn count_items(items: &[ast::GenItem]) -> usize {
    items
        .iter()
        .map(|i| match i {
            // gate primitives (`not n1 (o, i);`) are wired, not built: they say
            // nothing about how much of a hierarchy a module heads
            ast::GenItem::Inst { module, .. } => {
                usize::from(!source_resolve::is_primitive_gate(module))
            }
            ast::GenItem::ForGen { items, .. } => 1 + count_items(items),
            ast::GenItem::IfGen { t, e, .. } => count_items(t) + count_items(e),
            _ => 0,
        })
        .sum()
}

/// Human word for a definition kind, for the goto status line.
/// Should the middle of the window be the welcome card? Not simply "no design": a
/// person may have text open in a tab with nothing elaborated, and then the code is
/// what they are looking at, not a help screen. `nothing_shown` folds "nothing
/// elaborated" and "nothing drawn on the board" together, so a design that failed to
/// parse still gets a board (with its squiggles) rather than the card.
fn welcome_wanted(nothing_shown: bool, tabs: usize) -> bool {
    nothing_shown && tabs == 0
}

/// Where the fresh-window card asks to go next; the caller does the work.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Welcome {
    Nothing,
    OpenFolder,
    OpenDesign,
    NewDesign,
    /// the bundled counter example, at this path
    Demo(String),
    Recent(PathBuf),
}

/// Where the bundled counter example lives, if this run can see one: a source
/// checkout, the folder above it, or the data directory `make install` fills. A binary
/// installed without those sources simply loses that one button.
fn bundled_example() -> Option<String> {
    let mut tries: Vec<PathBuf> = vec![
        "examples/python/counter.sv".into(),
        "svboard/examples/python/counter.sv".into(),
        "../examples/python/counter.sv".into(),
    ];
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            tries.push(dir.join("../share/svboard/examples/python/counter.sv"));
            tries.push(dir.join("../examples/python/counter.sv"));
            tries.push(dir.join("examples/python/counter.sv"));
        }
    }
    tries
        .into_iter()
        .find(|p| p.is_file())
        .map(|p| p.to_string_lossy().to_string())
}

/// Draw the welcome card and report what was chosen. Split out from `App::welcome` so
/// a headless test can click it, and so its buttons *are* the File menu's actions
/// rather than a parallel copy of that logic.
///
/// The actions column and the "where is everything" column go side by side in a wide
/// middle of the window and stack in a narrow one. Stacking them always made the card
/// taller than a short window — with a couple of recent projects in it, the last lines
/// fell behind a scrollbar nobody was told about.
/// How wide the card's content is allowed to be, and the air it keeps from the left
/// and right of the middle. Nothing may sit flush against the panel's border — a
/// button whose edge is the panel's edge is not read as a button — and on a wide
/// screen the card stays a card rather than stretching across the window.
fn welcome_block(width: f32) -> (f32, f32) {
    const MIN_PAD: f32 = 18.0;
    const MAX_CARD: f32 = 1_040.0;
    let content = (width - 2.0 * MIN_PAD).max(240.0).min(MAX_CARD);
    let pad = ((width - content) * 0.5).max(MIN_PAD);
    (content, pad)
}

fn welcome_card(
    ui: &mut egui::Ui,
    th: &Theme,
    version: &str,
    recents: &[session::Recent],
    example: Option<&str>,
    busy: bool,
) -> Welcome {
    let mut chose = Welcome::Nothing;
    let avail = ui.available_size();
    let (content, pad) = welcome_block(avail.x);
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .max_width(avail.x)
        .show(ui, |ui| {
            ui.push_id("welcome-card", |ui| {
                // The card is set back from the edges of the middle rather than filling
                // it. Flush is not a layout: a button that ends where the panel ends is
                // not read as a button, and the words beside it look clipped.
                ui.horizontal(|ui| {
                    ui.add_space(pad);
                    ui.vertical(|ui| {
                        ui.set_max_width(content);
                        let width = ui.available_width();
                        ui.add_space((avail.y * 0.04).clamp(6.0, 28.0));
                        ui.horizontal(|ui| {
                            let (r, _) =
                                ui.allocate_exact_size(Vec2::splat(34.0), Sense::hover());
                            theme::paint_icon(
                                ui.painter(),
                                r,
                                theme::Icon::Chip,
                                th.accent,
                                th.board,
                            );
                            ui.add_space(8.0);
                            ui.vertical(|ui| {
                                ui.label(
                                    egui::RichText::new("svboard").size(24.0).color(th.text),
                                );
                                ui.label(egui::RichText::new(version).size(12.0).color(th.dim));
                            });
                        });
                        ui.add_space(4.0);
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(
                                    "an interactive circuit board: open a folder, read the design, drive it",
                                )
                                .color(th.text),
                            )
                            .wrap(),
                        );
                        ui.add_space(14.0);
                        let (two_columns, row_w) = welcome_layout(width);
                        if two_columns {
                            ui.with_layout(
                                egui::Layout::left_to_right(egui::Align::TOP),
                                |ui| {
                                    ui.vertical(|ui| {
                                        ui.set_width(row_w);
                                        chose =
                                            welcome_actions(ui, th, row_w, recents, example, busy);
                                    });
                                    ui.add_space(28.0);
                                    ui.vertical(|ui| {
                                        welcome_areas(ui, th, ui.available_width());
                                    });
                                },
                            );
                        } else {
                            // The column is centred by indenting it inside a horizontal
                            // row — `vertical_centered_justified` is deliberately not used
                            // anywhere in this card: its justify flag stretches whatever it
                            // is given to the full width, so a row that asked for 460 px got
                            // the whole panel.
                            let row_pad = ((width - row_w) * 0.5).max(0.0);
                            ui.horizontal(|ui| {
                                ui.add_space(row_pad);
                                ui.vertical(|ui| {
                                    ui.set_width(row_w);
                                    chose =
                                        welcome_actions(ui, th, row_w, recents, example, busy);
                                });
                            });
                            ui.add_space(10.0);
                            welcome_areas(ui, th, width);
                        }
                        ui.add_space(pad * 0.5);
                    });
                });
            });
        });
    chose
}

/// How the card arranges itself in the space it was given: two columns once the middle
/// of the window is wide enough for the actions and the "where is everything" text to
/// sit side by side, one column below that. In both cases the action rows have a
/// bounded width — a button 900 px wide is not friendlier than one 460 px wide.
fn welcome_layout(width: f32) -> (bool, f32) {
    if width >= 700.0 {
        (true, (width * 0.5).clamp(320.0, 470.0))
    } else {
        (false, (width - 24.0).clamp(240.0, 460.0))
    }
}

/// The four ways in, and the recent projects. Each row says what it is *for*, because
/// this is the screen where the vocabulary has not been learned yet.
fn welcome_actions(
    ui: &mut egui::Ui,
    th: &Theme,
    w: f32,
    recents: &[session::Recent],
    example: Option<&str>,
    busy: bool,
) -> Welcome {
    let mut chose = Welcome::Nothing;
    ui.push_id("welcome-actions", |ui| {
        ui.spacing_mut().item_spacing.y = 6.0;
        ui.set_width(w);
        let pick = |ui: &mut egui::Ui, icon: theme::Icon, label: &str, note: &str| -> bool {
            theme::action_row(ui, th, icon, label, note, w, busy).clicked()
        };
        if pick(
            ui,
            theme::Icon::FolderOpen,
            "Open project folder…",
            "a folder is a project: Explorer, tabs, sessions, board definitions",
        ) {
            chose = Welcome::OpenFolder;
        }
        if pick(
            ui,
            theme::Icon::FileOpen,
            "Open design file…",
            "one .sv / .v source, or a .f filelist",
        ) {
            chose = Welcome::OpenDesign;
        }
        if pick(
            ui,
            theme::Icon::NewFile,
            "New design…",
            "a starter module in a folder you choose",
        ) {
            chose = Welcome::NewDesign;
        }
        if let Some(f) = example {
            let name = Path::new(f)
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| f.to_string());
            if pick(
                ui,
                theme::Icon::Chip,
                &format!("Load the bundled counter ({name})"),
                "an 8-bit counter to look at straight away",
            ) {
                chose = Welcome::Demo(f.to_string());
            }
        }
        if !recents.is_empty() {
            ui.add_space(12.0);
            ui.label(egui::RichText::new("recent projects").color(th.dim));
            // three, not the whole list: the rest are in File → Open Recent, and the
            // card has to stay short enough to read without discovering the scrollbar
            for r in recents.iter().take(3) {
                let name = Path::new(&r.root)
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_else(|| r.root.clone());
                if pick(ui, theme::Icon::Folder, &name, &r.root) {
                    chose = Welcome::Recent(PathBuf::from(&r.root));
                }
            }
        }
    });
    chose
}

/// Where the three areas of the window are, in short lines, and a couple of keys.
/// Every line is wrapped on purpose: an earlier version let one run past the panel and
/// lose a word mid-sentence, which is the wrong first impression of a help screen.
fn welcome_areas(ui: &mut egui::Ui, th: &Theme, w: f32) {
    ui.push_id("welcome-hints", |ui| {
        ui.set_max_width(w.max(220.0));
        ui.spacing_mut().item_spacing.y = 5.0;
        let lines = [
            (
                "left",
                "the Explorer — right-click a folder to add files and folders",
            ),
            (
                "middle",
                "the board — drag to pan, scroll to zoom, double-click a chip to dive in",
            ),
            (
                "right",
                "the Inspector — click any port or net to read it and drive it",
            ),
        ];
        for (where_, what) in lines {
            ui.horizontal_wrapped(|ui| {
                ui.label(egui::RichText::new(where_).color(th.accent).strong());
                ui.add(egui::Label::new(egui::RichText::new(what).color(th.dim)).wrap());
            });
        }
        ui.add_space(4.0);
        ui.add(
            egui::Label::new(
                egui::RichText::new("Space runs the clock · → steps one cycle").color(th.dim),
            )
            .wrap(),
        );
        ui.add(
            egui::Label::new(
                egui::RichText::new(
                    "Ctrl+Click a name to follow it · the Help menu lists every key",
                )
                .color(th.dim),
            )
            .wrap(),
        );
    });
}

/// Which of the sidebar's two views is up. Explorer and Search share one dock because
/// they are questions about the same files, and a second sidebar would leave a strip of
/// window for the board itself to shrink into.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SideView {
    Files,
    Search,
}

/// Which tab the one bottom dock is showing. The testbench console and the shells sit in
/// the same dock for the same reason the sidebar's two views do: they are read together —
/// a script's output and the command that ran it — and two stacked panels each with their
/// own header and drag handle leave less room for the design than one dock with tabs.
/// The index is a position in `term.tabs`, so it goes stale when a shell is closed;
/// [`App::bottom_choice`] is what the dock actually draws, and it falls back rather than
/// showing an empty body.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BottomSel {
    Console,
    Term(usize),
}

/// What a search covers. The place is a button rather than a glob, because "search the
/// folder I am looking at" is the question that comes up while browsing; the globs stay
/// as a filter on top of it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SearchScope {
    /// Everything under the project folder.
    Project,
    /// The folder the Explorer is currently looking at — which may be above the project
    /// folder, which is exactly when "what else is in here" matters.
    Folder,
    /// The files the loaded design was elaborated from.
    Design,
    /// The open tabs, unsaved text included.
    Open,
}

impl SearchScope {
    fn name(&self) -> &'static str {
        match self {
            SearchScope::Project => "project",
            SearchScope::Folder => "this folder",
            SearchScope::Design => "design sources",
            SearchScope::Open => "open tabs",
        }
    }

    fn hint(&self) -> &'static str {
        match self {
            SearchScope::Project => "every text file under the project folder",
            SearchScope::Folder => "the folder the Explorer is on, whatever it is",
            SearchScope::Design => "only the files this board was built from",
            SearchScope::Open => "only what is open in the tabs, unsaved text included",
        }
    }
}

/// A file search running on a worker thread.
///
/// A walk over a big project is the one part of typing in a search box that can take
/// long enough to feel like a freeze, so it happens off the UI thread in chunks the
/// worker is asked to abandon. `gen` says which request the answer belongs to: the
/// person keeps typing, and an answer that arrives late for an older query must be
/// thrown away rather than replacing the one on screen.
struct SearchJob {
    /// Which query this job was started for; a late answer for an older one is dropped.
    wanted: u64,
    rx: std::sync::mpsc::Receiver<search::Report>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

/// Where a search's marks go on the circuit board for the camera as it stands now.
/// Worked out before the board handles its clicks — a click on a callout box must not
/// also be a click on the wire the box happens to float over — and drawn after the board
/// itself, so the boxes sit on top.
#[derive(Clone, Default)]
struct SearchMarks {
    /// Callout box, and which board result it names.
    callouts: Vec<(Rect, usize)>,
    /// Every match's own box on screen, in result order.
    targets: Vec<(Rect, usize)>,
    /// Results the picture had no room for; they stay in the panel's list.
    more: usize,
    /// The “N on the board ✕” chip that dismisses the marks.
    dismiss: Option<Rect>,
}

/// One row of the result list, decided apart from the widget that draws it so the
/// list's structure — folded files, the flat order Enter walks — is testable.
#[derive(Clone, Debug, PartialEq)]
enum SearchRow {
    File {
        file: usize,
        hits: usize,
        unsaved: bool,
        collapsed: bool,
    },
    Hit {
        file: usize,
        hit: usize,
    },
}

/// The rows the panel would show, in order, given which files are folded up.
fn search_rows(
    report: &search::Report,
    collapsed: &std::collections::HashSet<String>,
) -> Vec<SearchRow> {
    let mut out = Vec::new();
    for (fi, f) in report.files.iter().enumerate() {
        out.push(SearchRow::File {
            file: fi,
            hits: f.hits.len(),
            unsaved: f.unsaved,
            collapsed: collapsed.contains(&f.rel),
        });
        if !collapsed.contains(&f.rel) {
            for hi in 0..f.hits.len() {
                out.push(SearchRow::Hit { file: fi, hit: hi });
            }
        }
    }
    out
}

/// Stepping through matches with Enter: wraps at either end, and says nothing has
/// changed when there is nothing to step through.
fn cycle(cur: usize, n: usize, back: bool) -> usize {
    if n == 0 {
        return 0;
    }
    if back {
        if cur == 0 { n - 1 } else { cur - 1 }
    } else {
        (cur + 1) % n
    }
}

/// The search box's id, fixed rather than per-frame: the box wants the caret back after
/// opening a match steals it, which is what makes Enter walk the list.
fn search_box_id() -> egui::Id {
    #[allow(deprecated)]
    egui::Id::new("svb-search-box")
}

/// The selection in the text widget `id`, as character indices — what Ctrl+Shift+F
/// reads so a search can start from the word a person has already highlighted.
fn ctx_selection(ctx: &Context, id: egui::Id) -> Option<(usize, usize)> {
    let st = egui::text_edit::TextEditState::load(ctx, id)?;
    let r = st.cursor.char_range()?;
    let a: usize = r.primary.index.into();
    let b: usize = r.secondary.index.into();
    if a == b {
        None
    } else {
        Some((a.min(b), a.max(b)))
    }
}

/// A file header in the result list: the name, the folder it is in, how many matches,
/// and whether it is folded. Clicking it folds or unfolds that file.
fn search_file_row(
    ui: &mut egui::Ui,
    th: &Theme,
    name: &str,
    dir: Option<&str>,
    hits: usize,
    collapsed: bool,
    unsaved: bool,
) -> egui::Response {
    let mut job = egui::text::LayoutJob::default();
    job.append(
        if collapsed { "▸ " } else { "▾ " },
        0.0,
        egui::TextFormat::simple(egui::FontId::proportional(11.5), th.dim),
    );
    job.append(
        name,
        0.0,
        egui::TextFormat::simple(egui::FontId::proportional(12.0), th.text),
    );
    if let Some(d) = dir {
        job.append(
            &format!("  {d}"),
            0.0,
            egui::TextFormat::simple(egui::FontId::proportional(10.5), th.dim),
        );
    }
    if unsaved {
        job.append(
            " ●",
            0.0,
            egui::TextFormat::simple(egui::FontId::proportional(10.0), th.warn),
        );
    }
    job.append(
        &format!("  {hits}"),
        0.0,
        egui::TextFormat::simple(egui::FontId::proportional(10.5), th.accent),
    );
    let gal = ui.painter().layout_job(job);
    let (r, resp) = ui.allocate_exact_size(
        egui::Vec2::new(ui.available_width().max(gal.rect.width() + 8.0), 19.0),
        egui::Sense::click(),
    );
    if resp.hovered() {
        ui.painter().rect_filled(r, 2.0, th.hover);
    }
    ui.painter()
        .galley(r.min + egui::Vec2::new(4.0, 1.0), gal, th.text);
    resp
}

/// One match: its line and column, then the line of text with the matched part marked.
/// Allocated rather than built from labels, because the row is one string with one part
/// coloured and it has to be one thing to click.
fn search_hit_row(ui: &mut egui::Ui, th: &Theme, h: &search::Hit, current: bool) -> egui::Response {
    let mut job = egui::text::LayoutJob::default();
    job.append(
        &format!("{:>4}:{:<2}  ", h.line, h.col),
        0.0,
        egui::TextFormat::simple(egui::FontId::monospace(11.0), th.dim),
    );
    let chars: Vec<char> = h.preview.chars().collect();
    let (a, b) = (h.hl.0.min(chars.len()), h.hl.1.min(chars.len()));
    let plain = egui::TextFormat::simple(egui::FontId::monospace(11.5), th.text);
    let mut marked = plain.clone();
    marked.color = th.text;
    marked.background = if current { th.accent } else { th.select };
    job.append(&chars[..a].iter().collect::<String>(), 0.0, plain.clone());
    job.append(&chars[a..b].iter().collect::<String>(), 0.0, marked);
    job.append(&chars[b..].iter().collect::<String>(), 0.0, plain);
    let gal = ui.painter().layout_job(job);
    let (r, resp) = ui.allocate_exact_size(
        egui::Vec2::new(ui.available_width().max(gal.rect.width() + 8.0), 18.0),
        egui::Sense::click(),
    );
    if current {
        ui.painter()
            .rect_filled(r, 2.0, th.select.gamma_multiply(0.6));
    } else if resp.hovered() {
        ui.painter().rect_filled(r, 2.0, th.hover);
    }
    ui.painter()
        .galley(r.min + egui::Vec2::new(2.0, 1.0), gal, th.text);
    resp.on_hover_text(format!("line {} — click to open it here", h.line))
}

/// One board match: what kind of thing it is, its name, and where it lives. Clicking
/// the row does what clicking the part on the board would have done.
fn search_board_row(
    ui: &mut egui::Ui,
    th: &Theme,
    h: &search::BoardHit,
    current: bool,
) -> egui::Response {
    let mut job = egui::text::LayoutJob::default();
    job.append(
        h.kind.name(),
        0.0,
        egui::TextFormat::simple(egui::FontId::proportional(10.0), th.dim),
    );
    job.append(
        "  ",
        0.0,
        egui::TextFormat::simple(egui::FontId::proportional(11.5), th.text),
    );
    job.append(
        &h.name,
        0.0,
        egui::TextFormat::simple(egui::FontId::monospace(11.5), th.text),
    );
    job.append(
        &format!("  {}", h.detail),
        0.0,
        egui::TextFormat::simple(egui::FontId::proportional(10.5), th.dim),
    );
    let gal = ui.painter().layout_job(job);
    let (r, resp) = ui.allocate_exact_size(
        egui::Vec2::new(ui.available_width().max(gal.rect.width() + 8.0), 18.0),
        egui::Sense::click(),
    );
    if current {
        ui.painter()
            .rect_filled(r, 2.0, th.select.gamma_multiply(0.6));
    } else if resp.hovered() {
        ui.painter().rect_filled(r, 2.0, th.hover);
    }
    ui.painter()
        .galley(r.min + egui::Vec2::new(2.0, 1.0), gal, th.text);
    resp
}

/// The search box has three toggles; a button with a two-character label needs to say
/// what it does or nobody presses it.
fn search_toggle_hint(which: char) -> &'static str {
    match which {
        'A' => "match case: Aa means `Cnt` and `cnt` are different names",
        'W' => "whole word: `cnt` no longer matches inside `acntp`",
        _ => r"regular expression: `(a|b)`, `\w+_r`, `[3:0]` — the pattern language of grep",
    }
}

/// What the Open Recent submenu decided, if anything. Returned rather than acted on
/// so the caller stays in charge of the app state (and so the widget can be tested
/// without a whole application).
#[derive(Clone, Debug, PartialEq, Eq)]
enum RecentAction {
    Open(PathBuf),
    Clear,
}

/// File → Open Recent: one entry per remembered project folder, newest first, and a
/// way to forget them all. A `menu_button`, not a `button`: egui opens a submenu when
/// the pointer hovers its parent entry, which is the only way the list can exist
/// before the pointer has to hit something inside it. A plain button that builds its
/// list after itself gets clicked once, draws the list for a frame, and answers nothing.
fn recent_menu(ui: &mut egui::Ui, busy: bool, entries: &[session::Recent]) -> Option<RecentAction> {
    let label = if entries.is_empty() {
        "Open Recent".to_string()
    } else {
        format!("Open Recent  ({})", entries.len())
    };
    let why = if entries.is_empty() {
        "no project folders remembered yet"
    } else if busy {
        "wait for the picker to finish"
    } else {
        ""
    };
    let mut out = None;
    let group = ui.add_enabled_ui(!entries.is_empty() && !busy, |ui| {
        ui.menu_button(label, |ui| {
            for r in entries {
                let name = Path::new(&r.root)
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_else(|| r.root.clone());
                let mut b = ui.button(format!("{name}   ·   {}", r.root));
                if !r.design.is_empty() {
                    let shown = if r.design.len() == 1 {
                        r.design[0].clone()
                    } else {
                        format!("{} design files", r.design.len())
                    };
                    b = b.on_hover_text(format!("the design last opened there: {shown}"));
                }
                if b.clicked() {
                    out = Some(RecentAction::Open(PathBuf::from(&r.root)));
                    ui.close();
                }
            }
            ui.separator();
            if ui.button("Clear Recently Opened").clicked() {
                out = Some(RecentAction::Clear);
                ui.close();
            }
        })
    });
    if !why.is_empty() {
        // the menu button's own response, not the enabled-group's: a greyed entry
        // still has to say why it is grey
        group.inner.response.on_hover_text(why);
    }
    out
}

fn def_kind_word(k: index::Kind) -> &'static str {
    match k {
        index::Kind::Module => "module",
        index::Kind::Function => "function",
        index::Kind::Task => "task",
        index::Kind::Class => "class",
        index::Kind::Port => "port",
        index::Kind::Signal => "signal",
        index::Kind::Param => "parameter",
        index::Kind::Variable => "variable",
        index::Kind::Unknown => "symbol",
    }
}

/// Inline value hints for a buffer: when a design is loaded, match the file to
/// its module scope in the simulator and annotate each port/net/parameter
/// declaration line with its current value (`name = 0x…`), VS Code debug-hover
/// style. Wide or unresolvable signals are skipped to keep hints short.
fn build_value_hints(
    sim: &sim::Sim,
    index: &index::ProjectIndex,
    path: &str,
    loaded: bool,
) -> Vec<(usize, String)> {
    if !loaded {
        return Vec::new();
    }
    // File basename without extension == the module it declares.
    let base = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let stem = base.rsplit_once('.').map(|(s, _)| s).unwrap_or(base);
    // Prefer the top scope when it matches; otherwise any instantiated scope.
    let Some(sc) = sim
        .scopes
        .iter()
        .find(|s| s.module == stem)
        .or_else(|| sim.scopes.iter().find(|s| s.name == stem))
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for d in index.decls(path) {
        if !matches!(
            d.kind,
            index::Kind::Port | index::Kind::Signal | index::Kind::Param
        ) {
            continue;
        }
        // Resolve the declaration against this scope's signals.
        let Some(&sid) = sc.signals.get(&d.name) else {
            continue;
        };
        let w = sim.sigs[sid].w;
        if w == 0 || w > 64 {
            continue;
        }
        let loc = sim::Loc {
            sig: sid,
            path: vec![],
            lo: 0,
            w,
        };
        let val = sim.read(&loc).fmt_auto();
        if val.len() > 24 {
            continue;
        }
        out.push((d.line, format!("= {val}")));
    }
    out
}

/// A tab context-menu action, deferred to the end of the frame (like
/// `to_close`) so it runs with full `App` access.
/// What a dragged editor tab carries. egui's drag-and-drop payload has to be a
/// typed `Any`, and a tab needs both halves: the file it stands for, and the
/// pane it came out of, so a drop into a *different* pane can take it from there.
#[derive(Clone, Debug, PartialEq)]
struct TabDrag {
    pane: u32,
    path: String,
}

/// What rows dragged out of the Explorer tree carry. A list rather than one path
/// because dragging a row that is part of a selection carries the whole selection,
/// which is what makes "pick up six files and drop them on a folder" one gesture.
#[derive(Clone, Debug, PartialEq)]
struct TreeDrag {
    paths: Vec<std::path::PathBuf>,
}

enum TabOp {
    /// A tab was dropped at index `at` of pane `to`, having been picked up in
    /// pane `from`. `at` counts the strip as it was painted, with the dragged tab
    /// still in it — that is what the caret the person aimed at means.
    MoveTab {
        from: u32,
        path: String,
        to: u32,
        at: usize,
    },
    Close(String),
    CloseAll,
    CloseSaved,
    CloseOthers(String),
    CloseToRight(String),
    CopyPath(String),
}

/// What clicking a row of the board diagnostics overlay does.
#[derive(Clone, PartialEq)]
enum NoticeJump {
    /// open this file at this line in the source view
    Line(String, usize),
    /// open the elaboration notes & warnings window
    Notes,
}

/// How a row of that overlay is painted: the headline of a failed load or a
/// count of problems, a quiet line of explanation, or an ordinary entry.
#[derive(Clone, Copy, PartialEq)]
enum NoticeStyle {
    Fail,
    Dim,
    Item,
}

/// One line of the overlay as text, before any layout (see `notice_lines`).
/// `copy` says what the clipboard gets instead of the line itself: the row that
/// only counts notes copies the notes. `None` means the row copies its own line.
#[derive(Clone)]
struct NoticeLine {
    text: String,
    style: NoticeStyle,
    jump: Option<NoticeJump>,
    copy: Option<String>,
}

/// One laid-out line of that overlay. `gal` is what the board paints and may be
/// shortened with an ellipsis; `text` keeps the whole line so copying a row
/// copies what it says, not what fit in the panel.
struct NoticeRow {
    rect: Rect,
    gal: std::sync::Arc<egui::Galley>,
    color: Color32,
    jump: Option<NoticeJump>,
    text: String,
    copy: Option<String>,
}

/// The overlay's rows and the responses allocated for them. `notice_alloc` makes
/// them before the board is painted, `notice_layer` paints them and reads the
/// clicks after — see the note on hover-stack ordering in `App::ui`.
struct NoticeLayer {
    panel: Rect,
    rows: Vec<NoticeRow>,
    hits: Vec<egui::Response>,
}

/// What the clipboard gets for one overlay row: its own copy text when it has
/// one (the notes row copies every note), otherwise the line as written.
fn notice_clip(rows: &[NoticeRow], i: usize) -> String {
    rows[i].copy.clone().unwrap_or_else(|| rows[i].text.clone())
}

/// Enough of a row to label a context menu with the row that was right-clicked,
/// without the menu growing as wide as the longest note.
fn elide_for_menu(s: &str) -> String {
    let t = s.trim();
    let n = t.chars().count();
    if n <= 70 {
        return t.to_string();
    }
    t.chars().take(70).collect::<String>() + "\u{2026}"
}

/// What the clipboard gets for the whole overlay as shown: one block that can be
/// pasted into a report, an issue, or a terminal next to the design it came from.
fn notice_clip_all(rows: &[NoticeRow]) -> String {
    let mut out = String::new();
    for i in 0..rows.len() {
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&notice_clip(rows, i));
    }
    out
}

/// Draw one leaf pane: its tab strip and the editor for its active tab.
/// Returns `true` when the user clicked/typed inside it (focus this pane).
#[allow(clippy::too_many_arguments)]
fn draw_leaf(
    ui: &mut egui::Ui,
    th: &Theme,
    leaf: &mut Leaf,
    src_cache: &mut std::collections::HashMap<String, String>,
    dirty: &mut std::collections::HashSet<String>,
    dirty_since: &mut std::collections::HashMap<String, f64>,
    confirm_close: &mut Option<std::collections::HashSet<String>>,
    ext: &mut extensions::Host,
    ctx: &Context,
    pane_active: bool,
    to_close: &mut Vec<(u32, String)>,
    to_ops: &mut Vec<(u32, TabOp)>,
    gutter_cache: &mut std::collections::HashMap<String, (u64, Option<git::Gutter>)>,
    git_baseline: &mut std::collections::HashMap<String, Option<String>>,
    sim: &sim::Sim,
    index: &mut index::ProjectIndex,
    loaded: bool,
    goto_requests: &mut Vec<(String, usize)>,
    fold_cache: &mut std::collections::HashMap<String, std::collections::BTreeSet<usize>>,
    diag_cache: &mut std::collections::HashMap<String, (u64, f64, Vec<diag::Diag>)>,
    follow_cache: &mut std::collections::HashMap<String, (u64, u64, Vec<index::Follow>)>,
    editor_opts: &editor::Opts,
) -> bool {
    let mut focus = false;
    if !leaf.tabs.is_empty() {
        // tab strip for this pane
        let tabs = leaf.tabs.clone();
        egui::Frame::new().fill(th.tab_bar).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            ui.horizontal(|ui| {
                egui::ScrollArea::horizontal()
                    .id_salt(("pane-tabs", leaf.id))
                    .max_width(f32::INFINITY)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let (lid, n) = (leaf.id, tabs.len());
                            // Is a tab of this window being dragged? While one is,
                            // the strip shows where it would land.
                            let carrying =
                                egui::DragAndDrop::has_payload_of_type::<TabDrag>(ui.ctx());
                            let ppos =
                                ui.ctx()
                                    .input(|i| i.pointer.hover_pos().or_else(|| i.pointer.interact_pos()));
                            let mut caret = false;
                            for (i, f) in tabs.iter().enumerate() {
                                let name = f.rsplit('/').next().unwrap_or(f).to_string();
                                let active = leaf.active_tab.as_deref() == Some(f.as_str());
                                let (ic, icol) =
                                    ext.reg.icon_for(f.as_str()).unwrap_or_else(|| file_icon(f));
                                let unsaved = dirty.contains(f.as_str());
                                // A tab gets clicked, right-clicked, closed from its ✕ and
                                // dragged — all over the same rectangle. So the rectangle is
                                // allocated first with a sense for clicks *and* drags, and the
                                // tab is painted into it. egui's own `dnd_drag_source` cannot
                                // be used here: its response senses drags only, and because it
                                // is made after the tab's own widgets it takes their clicks —
                                // the right-click menu stopped opening and the ✕ stopped
                                // answering. A child made afterwards (the ✕) keeps its clicks,
                                // and egui tells a click from a drag by whether the pointer
                                // moved before the release.
                                let size = theme::tab_size(ui, &name);
                                let (r, dnd) = ui.allocate_exact_size(size, Sense::click_and_drag());
                                let face = theme::TabFace {
                                    icon: ic,
                                    icon_col: icol,
                                    name: &name,
                                    active,
                                    dirty: unsaved,
                                };
                                let close = theme::tab_at(ui, th, r, &dnd, &face);
                                let dnd = dnd
                                    .on_hover_cursor(egui::CursorIcon::Grab)
                                    .on_hover_text(
                                        "click: show this file · drag: reorder, or drop it in another split · right-click: close / copy path",
                                    );
                                if close {
                                    to_close.push((lid, f.clone()));
                                } else if dnd.clicked() {
                                    leaf.active_tab = Some(f.clone());
                                    focus = true;
                                }
                                // While a tab is in the air it is painted again under the
                                // pointer: the strip shows the gap it will land in, and the
                                // ghost shows what is being carried.
                                if dnd.dragged() {
                                    egui::DragAndDrop::set_payload(
                                        ui.ctx(),
                                        TabDrag {
                                            pane: lid,
                                            path: f.clone(),
                                        },
                                    );
                                    if let Some(pp) = ppos {
                                        let p = egui::Painter::new(
                                            ui.ctx().clone(),
                                            egui::LayerId::new(egui::Order::Tooltip, dnd.id),
                                            ui.clip_rect(),
                                        );
                                        // the tab as it was, painted where the pointer is
                                        let ghost = theme::TabFace {
                                            icon: ic,
                                            icon_col: icol,
                                            name: &name,
                                            active: true,
                                            dirty: unsaved,
                                        };
                                        theme::paint_tab(
                                            &p,
                                            th,
                                            Rect::from_center_size(pp, size),
                                            &ghost,
                                            false,
                                            false,
                                        );
                                    }
                                }
                                // Which side of this tab a dragged tab would land on is
                                // decided by the pointer, not by the tab: the caret has to be
                                // where the release will put it.
                                let over = carrying && dnd.contains_pointer();
                                let before =
                                    over && ppos.is_some_and(|pp| pp.x < dnd.rect.center().x);
                                if over && !caret {
                                    caret = true;
                                    let x = if before {
                                        dnd.rect.min.x
                                    } else {
                                        dnd.rect.max.x
                                    };
                                    ui.painter().rect_filled(
                                        egui::Rect::from_min_max(
                                            egui::pos2(x - 1.5, dnd.rect.min.y + 4.0),
                                            egui::pos2(x + 1.5, dnd.rect.max.y - 4.0),
                                        ),
                                        1.0,
                                        th.accent,
                                    );
                                }
                                if let Some(d) = dnd.dnd_release_payload::<TabDrag>() {
                                    to_ops.push((
                                        lid,
                                        TabOp::MoveTab {
                                            from: d.pane,
                                            path: d.path.clone(),
                                            to: lid,
                                            at: if before { i } else { i + 1 },
                                        },
                                    ));
                                }
                                // VS Code-style tab context menu (deferred).
                                dnd.context_menu(|ui| {
                                    if ui.button("Close").clicked() {
                                        to_ops.push((lid, TabOp::Close(f.clone())));
                                        ui.close();
                                    }
                                    if ui.button("Close Saved").clicked() {
                                        to_ops.push((lid, TabOp::CloseSaved));
                                        ui.close();
                                    }
                                    if ui.button("Close All").clicked() {
                                        to_ops.push((lid, TabOp::CloseAll));
                                        ui.close();
                                    }
                                    if ui.button("Close Others").clicked() {
                                        to_ops.push((lid, TabOp::CloseOthers(f.clone())));
                                        ui.close();
                                    }
                                    if i + 1 < n && ui.button("Close to the Right").clicked() {
                                        to_ops.push((lid, TabOp::CloseToRight(f.clone())));
                                        ui.close();
                                    }
                                    ui.separator();
                                    if ui.button("Copy Path").clicked() {
                                        to_ops.push((lid, TabOp::CopyPath(f.clone())));
                                        ui.close();
                                    }
                                });
                            }
                            // The rest of the row, past the last tab, is "put it
                            // last" — otherwise a strip that is full of tabs has no
                            // way to send one to the end.
                            let tail = ui.interact(
                                ui.available_rect_before_wrap(),
                                egui::Id::new(("tab-tail", lid)),
                                Sense::hover(),
                            );
                            if carrying && tail.contains_pointer() && !caret {
                                ui.painter().rect_filled(
                                    egui::Rect::from_min_max(
                                        egui::pos2(tail.rect.min.x + 1.0, tail.rect.min.y + 4.0),
                                        egui::pos2(tail.rect.min.x + 4.0, tail.rect.max.y - 4.0),
                                    ),
                                    1.0,
                                    th.accent,
                                );
                            }
                            if let Some(d) = tail.dnd_release_payload::<TabDrag>() {
                                to_ops.push((
                                    lid,
                                    TabOp::MoveTab {
                                        from: d.pane,
                                        path: d.path.clone(),
                                        to: lid,
                                        at: tabs.len(),
                                    },
                                ));
                            }
                        });
                    });
                let y = ui.cursor().min.y;
                ui.painter().line_segment(
                    [
                        Pos2::new(ui.min_rect().min.x, y),
                        Pos2::new(ui.max_rect().max.x, y),
                    ],
                    Stroke::new(1.0, th.border),
                );
            });
        });
    }
    // A pane with no tabs in it does not last: `root.prune()` removes an empty half
    // of a split as soon as it is empty, which is also why a dragged tab is aimed at
    // a *tab* in the other pane rather than at an empty pane's body.
    let Some(t) = leaf.active_tab.clone() else {
        ui.add_space(20.0);
        ui.vertical_centered(|ui| {
            ui.label(egui::RichText::new("Select a file in the Explorer").color(th.dim))
        });
        return focus;
    };
    // custom-editor extensions (VS Code "customEditors") take over the pane
    if ext.handles(&t)
        && let Some(want) = ext.render(&t, ui, th, ctx)
    {
        return want;
    }
    if !src_cache.contains_key(&t) {
        let text = std::fs::read_to_string(&t).unwrap_or_else(|e| format!("‹cannot read: {e}›"));
        src_cache.insert(t.clone(), text);
    }
    let text = src_cache.get_mut(&t).unwrap();
    // VS Code-style git gutter: recompute markers only when the buffer text
    // changed; re-fetch the pristine baseline only when (re)opened or saved.
    let h = {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for b in text.as_bytes() {
            h ^= *b as u64;
            h = h.wrapping_mul(0x100_0000_01b3);
        }
        h
    };
    if let Some((ch, _)) = gutter_cache.get(&t)
        && *ch == h
    {
        // markers already up to date; just borrow the cached gutter
    } else {
        // (re)compute baseline + diff for this text
        let base = if let Some(b) = git_baseline.get(&t) {
            b.clone()
        } else {
            let b = git::baseline(Path::new(&t));
            git_baseline.insert(t.clone(), b.clone());
            b
        };
        let g = base.map(|b| git::gutter(&b, text));
        gutter_cache.insert(t.clone(), (h, g));
    }
    let gptr = gutter_cache.get(&t).and_then(|(_, g)| g.as_ref());

    // Keep the cross-file index current for this buffer (hash-guarded inside),
    // then derive inline value hints for declaration lines of the focused scope.
    let lang = editor::lang_of(&t);
    index.set(&t, text, lang);
    let hints = build_value_hints(sim, index, &t, loaded);

    // Syntax diagnostics of the buffer on screen. The front end is re-run when
    // the text changed *and* the last edit was a moment ago, so typing on a big
    // file stays smooth while the squiggles still follow the edits (a short,
    // slightly stale set is far better than none).
    let now = ctx.input(|i| i.time);
    if diag::checker(lang).is_some()
        && match diag_cache.get(&t) {
            Some((ch, at, _)) => *ch != h && now - *at >= 0.35,
            None => true,
        }
    {
        let d = diag::check(&t, text);
        diag_cache.insert(t.clone(), (h, now, d));
    }
    let diags = diag_cache
        .get(&t)
        .map(|(_, _, d)| d.clone())
        .unwrap_or_default();

    // The underline for "Ctrl makes this name followable" is computed only while the
    // key is actually held — nothing else asks for it — and cached against the buffer
    // text and the index stamp, so holding the key down costs nothing per frame.
    let follow: Vec<index::Follow> = if ctx.input(|i| i.modifiers.ctrl || i.modifiers.command) {
        let stamp = index.generation();
        match follow_cache.get(&t) {
            Some((ch, g, list)) if *ch == h && *g == stamp => list.clone(),
            _ => {
                let list = index.followable(&t);
                follow_cache.insert(t.clone(), (h, stamp, list.clone()));
                list
            }
        }
    } else {
        Vec::new()
    };

    // Fold regions for this buffer and its per-path set of collapsed headers.
    let regions = fold::fold_regions(text, lang);
    let folded = fold_cache.entry(t.clone()).or_default();

    let mut goto_off: Option<usize> = None;
    let changed = editor::show(
        ui,
        th,
        &mut leaf.editor,
        &t,
        text,
        leaf.id,
        pane_active,
        gptr,
        &hints,
        &diags,
        &follow,
        &mut goto_off,
        &regions,
        folded,
        editor_opts,
    );
    if let Some(off) = goto_off {
        goto_requests.push((t.clone(), off));
    }
    if changed {
        // restart the afterDelay timer on every edit (like VS Code)
        dirty_since.insert(t.clone(), ctx.input(|i| i.time));
        dirty.insert(t.clone());
        *confirm_close = None;
    }
    if editor::has_focus(ctx, &t, leaf.id) {
        focus = true;
    }
    focus
}

// ---- standard schematic symbols for the board I/O widgets ----

/// Compact display name for a hotkey (Key::Num1 -> "1", Key::A -> "A").
fn key_label(k: egui::Key) -> String {
    let s = format!("{k:?}");
    match s.strip_prefix("Num") {
        Some(rest) if !rest.is_empty() => rest.to_string(),
        _ => s,
    }
}

/// IEC light-emitting diode: anode→cathode triangle against the cathode bar,
/// with emission arrows when lit. `rgb` (from the board definition) tints the
/// lit state; unlit shows the dim outline. Clickable.
fn symbol_led(
    ui: &mut egui::Ui,
    th: &Theme,
    lit: bool,
    rgb: Option<(u8, u8, u8)>,
) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(Vec2::new(32.0, 20.0), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(r, 3.0, th.hover);
    }
    let c = r.center();
    let col = match (lit, rgb) {
        (true, Some((rr, gg, bb))) => Color32::from_rgb(rr, gg, bb),
        (true, None) => th.good,
        (false, _) => th.dim,
    };
    let st = Stroke::new(1.3, col);
    let p = ui.painter();
    if lit {
        // glow halo behind the symbol
        p.circle_filled(c, 11.0, col.gamma_multiply(0.18));
    }
    // leads
    p.line_segment(
        [Pos2::new(r.min.x + 1.0, c.y), Pos2::new(c.x - 5.0, c.y)],
        st,
    );
    p.line_segment(
        [Pos2::new(c.x + 2.0, c.y), Pos2::new(r.max.x - 1.0, c.y)],
        st,
    );
    // triangle (anode) pointing into the cathode bar; filled when lit
    let tri = vec![
        Pos2::new(c.x - 5.0, c.y - 5.0),
        Pos2::new(c.x - 5.0, c.y + 5.0),
        Pos2::new(c.x + 2.0, c.y),
    ];
    if lit {
        p.add(egui::Shape::convex_polygon(
            tri,
            col.gamma_multiply(0.55),
            st,
        ));
    } else {
        p.add(egui::Shape::closed_line(tri, st));
    }
    p.line_segment(
        [
            Pos2::new(c.x + 2.0, c.y - 5.0),
            Pos2::new(c.x + 2.0, c.y + 5.0),
        ],
        st,
    );
    if lit {
        // two emission arrows off the cathode bar, up-right
        for k in 0..2 {
            let x = c.x - 3.0 + k as f32 * 4.0;
            let a = Pos2::new(x, c.y - 6.5);
            let b = Pos2::new(x + 4.0, c.y - 10.5);
            p.line_segment([a, b], st);
            // arrowhead
            p.line_segment([b, Pos2::new(b.x - 2.4, b.y + 0.2)], st);
            p.line_segment([b, Pos2::new(b.x - 0.2, b.y + 2.4)], st);
        }
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(if lit {
            "LED ON — click to toggle the port driving it"
        } else {
            "LED OFF — click to toggle the port driving it"
        })
}

/// IEC pushbutton (make contact): two terminal dots joined by a hinged bar —
/// closed (horizontal) while pressed, open (hinged up) when released.
fn symbol_button(ui: &mut egui::Ui, th: &Theme, pressed: bool) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(Vec2::new(32.0, 20.0), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(r, 3.0, th.hover);
    }
    let c = r.center();
    let col = if pressed { th.info } else { th.dim };
    let st = Stroke::new(1.3, col);
    let p = ui.painter();
    let (x0, x1) = (c.x - 7.0, c.x + 7.0);
    // terminal dots + short leads
    p.line_segment([Pos2::new(r.min.x + 1.0, c.y), Pos2::new(x0, c.y)], st);
    p.line_segment([Pos2::new(x1, c.y), Pos2::new(r.max.x - 1.0, c.y)], st);
    p.circle_filled(Pos2::new(x0, c.y), 1.6, col);
    p.circle_filled(Pos2::new(x1, c.y), 1.6, col);
    if pressed {
        // make contact: bar sits flat across the terminals
        p.line_segment(
            [Pos2::new(x0, c.y), Pos2::new(x1, c.y)],
            Stroke::new(1.8, col),
        );
    } else {
        // normally open: bar hinged at the left terminal, raised over the right
        p.line_segment([Pos2::new(x0, c.y), Pos2::new(x1 - 1.5, c.y - 6.5)], st);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text("pushbutton (normally open) — click to press/release")
}

/// IEC changeover switch (SPDT): wiper on the left, two fixed contacts on the
/// right; the lever throws to the lower contact when on, upper when off.
fn symbol_switch(ui: &mut egui::Ui, th: &Theme, on: bool) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(Vec2::new(32.0, 20.0), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(r, 3.0, th.hover);
    }
    let c = r.center();
    let col = if on { th.info } else { th.dim };
    let st = Stroke::new(1.3, col);
    let p = ui.painter();
    let (x0, x1) = (c.x - 7.0, c.x + 7.0);
    let (y_on, y_off) = (c.y + 4.0, c.y - 4.0);
    // wiper lead from the left
    p.line_segment([Pos2::new(r.min.x + 1.0, c.y), Pos2::new(x0, c.y)], st);
    // two fixed contacts on the right, each leading out
    for y in [y_off, y_on] {
        p.circle_filled(Pos2::new(x1, y), 1.6, col);
        p.line_segment([Pos2::new(x1, y), Pos2::new(r.max.x - 1.0, y)], st);
    }
    // lever: wiper dot to the thrown contact
    p.circle_filled(Pos2::new(x0, c.y), 1.6, col);
    let tip = if on {
        Pos2::new(x1, y_on)
    } else {
        Pos2::new(x1, y_off)
    };
    p.line_segment([Pos2::new(x0, c.y), tip], Stroke::new(1.8, col));
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text("switch (SPDT) — click to flip")
}

/// The accent the Explorer puts on its "new file" affordances.
fn new_file_color() -> Color32 {
    Color32::from_rgb(0x4b, 0x8b, 0xbe)
}

fn file_icon(path: &str) -> (Icon, Option<Color32>) {
    if path.ends_with(".py") {
        (Icon::Python, None)
    } else if path.ends_with(".f") {
        (Icon::Files, None)
    } else if [".sv", ".v", ".svh", ".vh"]
        .iter()
        .any(|e| path.ends_with(e))
    {
        (Icon::Hdl, Some(Color32::from_rgb(0x4f, 0xa8, 0xe0)))
    } else {
        (Icon::File, None)
    }
}

impl App {
    fn set_theme(&mut self, light: bool, ctx: &Context) {
        self.pref_light = light;
        self.th = Theme::by_name(light);
        self.th.apply(ctx);
        Theme::save_pref(light);
        self.cfg.set(
            true,
            "window.theme",
            Some(serde_json::json!(if light { "light" } else { "dark" })),
        );
    }

    /// Copy the merged settings document into live app state.
    fn apply_settings(&mut self) {
        let s = self.cfg.merged.clone();
        if s.show_board != self.show_board {
            self.show_board = s.show_board;
        }
        if s.board_id
            != self
                .board
                .as_ref()
                .map(|b| b.id.clone())
                .unwrap_or_default()
            || self.board.is_none()
        {
            self.resync_board();
        }
        let has = |k: &str| config::get_flat(&self.cfg.doc, k).is_some();
        if let Some(t) = config::get_flat(&self.cfg.doc, "window.theme").and_then(|v| v.as_str()) {
            self.pref_light = t == "light";
        }
        self.th = Theme::by_name(self.pref_light);
        self.theme_dirty = true;
        self.show_browser = s.show_browser;
        self.show_console = s.show_console;
        self.show_inspector = s.show_inspector;
        self.show_waves = s.show_waves;
        self.show_status = s.show_status;
        self.insp_fmt = waves::Fmt::from_label(&s.inspector_base);
        self.editor_opts = editor::Opts {
            tab_size: s.tab_size,
            insert_spaces: s.insert_spaces,
            whitespace: editor::Whitespace::parse(&s.render_whitespace),
            rulers: s.rulers.clone(),
        };
        if has("editor.fontSize") {
            let fs = s.font_size as f32;
            self.root
                .for_each_leaf_mut(&mut |l| l.editor.font_size = fs);
        }
        if has("simulation.clockRateMHz") {
            self.rate_mhz = s.clock_mhz;
        }
        if has("simulation.resetBeforeRun") {
            self.reset_before_run = s.reset_before_run;
        }
        let layout_set = [
            "layout.componentGap",
            "layout.pinSpacing",
            "layout.wireSpacing",
            "layout.foldCaseMuxes",
            "layout.innerMargin",
            "layout.innerPad",
            "layout.showLogicGates",
        ]
        .iter()
        .any(|k| has(k));
        if layout_set {
            let p = Params {
                gap: s.gap,
                port_pitch: s.port_pitch,
                lane_pitch: s.lane_pitch,
                logic: s.logic_gates,
                fold_mux: s.fold_case_mux,
                inner_margin: s.inner_margin,
                inner_pad: s.inner_pad,
            };
            if p != self.params {
                self.params = p;
                self.relayout();
            }
        }
    }

    /// Autosave: `afterDelay` sweep. Returns seconds until the next due save.
    fn autosave_tick(&mut self, now: f64) -> Option<f64> {
        let s = self.cfg.merged.clone();
        if s.auto_save != config::AutoSave::AfterDelay {
            return None;
        }
        let delay = (s.auto_save_delay_ms / 1000.0).max(0.0);
        let mut next: Option<f64> = None;
        let due: Vec<String> = self
            .dirty
            .iter()
            .filter(|f| match self.dirty_since.get(*f) {
                Some(t) if now - *t >= delay => true,
                Some(t) => {
                    let r = delay - (now - *t);
                    next = Some(next.map_or(r, |n: f64| n.min(r)));
                    false
                }
                None => true,
            })
            .cloned()
            .collect();
        for f in due {
            self.save_file(&f);
        }
        next
    }

    /// Open the user or workspace settings file in the editor for direct JSON editing.
    fn open_settings_file(&mut self) {
        let path = if self.settings_scope_user {
            let p = self.cfg.user_path.clone();
            if !p.exists() {
                config::write_starter(&p, &config::defaults_json());
            }
            p
        } else {
            match self.project_root.clone() {
                Some(r) => {
                    let p = r.join(config::WS_FILE);
                    if !p.exists() {
                        config::write_starter(&p, &config::defaults_json());
                    }
                    p
                }
                None => {
                    self.status = "open a folder first to edit workspace settings".into();
                    return;
                }
            }
        };
        let ps = canon(&path.to_string_lossy());
        self.open_file_tab(&ps);
        self.center = Center::Source;
        self.status = "editing settings JSON — Ctrl+S to apply".into();
    }

    /// VS Code–style settings UI: scope tabs (User / Workspace), a search
    /// box, grouped setting rows with per-row reset, plus an editable JSON
    /// tab for direct `settings.json` authoring.
    fn settings_window(&mut self, ctx: &Context, th: Theme) {
        let mut open = true;
        egui::Window::new("Settings")
            .open(&mut open)
            .resizable(true)
            .default_pos([150.0, 80.0])
            .default_size([820.0, 560.0])
            .show(ctx, |ui| {
                // ---- top tabs ----
                ui.horizontal(|ui| {
                    if ui
                        .selectable_label(!self.settings_json_tab, "⚙ Settings")
                        .clicked()
                    {
                        self.settings_json_tab = false;
                        self.settings_json_stale = true;
                    }
                    if ui
                        .selectable_label(self.settings_json_tab, "{ } Settings (JSON)")
                        .clicked()
                    {
                        self.settings_json_tab = true;
                        self.settings_json_stale = true;
                    }
                });
                if !self.settings_json_tab {
                    // ---- scope + search ----
                    ui.horizontal(|ui| {
                        if ui
                            .selectable_label(self.settings_scope_user, "User")
                            .clicked()
                        {
                            self.settings_scope_user = true;
                        }
                        let ws_on = !self.settings_scope_user && self.project_root.is_some();
                        let ws = ui.selectable_label(ws_on, "Workspace");
                        if ws.clicked() {
                            if self.project_root.is_some() {
                                self.settings_scope_user = false;
                            } else {
                                self.status =
                                    "open a folder first to use workspace settings".into();
                            }
                        }
                        if !self.project_root.is_some() {
                            ui.label(
                                egui::RichText::new("(no folder open)")
                                    .small()
                                    .color(th.dim),
                            );
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .button("Reset all")
                                .on_hover_text("remove every setting in this scope")
                                .clicked()
                            {
                                for d in config::DEFS {
                                    self.cfg.set(self.settings_scope_user, d.key, None);
                                }
                                self.apply_settings();
                            }
                            ui.label(egui::RichText::new("Search").color(th.dim));
                            ui.add(
                                egui::TextEdit::singleline(&mut self.settings_query)
                                    .hint_text("search settings")
                                    .desired_width(180.0),
                            );
                        });
                    });
                    let scope_path = if self.settings_scope_user {
                        self.cfg.user_path.to_string_lossy().to_string()
                    } else {
                        self.cfg
                            .ws_path
                            .as_ref()
                            .map(|p| p.to_string_lossy().to_string())
                            .unwrap_or_default()
                    };
                    ui.label(
                        egui::RichText::new(format!(
                            "{} (edited settings are written here)",
                            scope_path
                        ))
                        .small()
                        .color(th.dim),
                    );
                    if let Some(e) = &self.cfg.error {
                        ui.colored_label(th.bad, format!("settings file problem: {e}"));
                    }
                    ui.add_space(4.0);
                    // ---- grouped rows ----
                    let q = self.settings_query.trim().to_lowercase();
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .stick_to_bottom(false)
                        .show(ui, |ui| {
                            let mut cats: Vec<(&'static str, bool)> = Vec::new();
                            for d in config::DEFS {
                                if !cats.iter().any(|(c, _)| *c == d.category) {
                                    cats.push((d.category, false));
                                }
                            }
                            for (cat, shown_any) in &mut cats {
                                let matches: Vec<&config::Def> = config::DEFS
                                    .iter()
                                    .filter(|d| {
                                        d.category == *cat
                                            && (q.is_empty()
                                                || d.key.to_lowercase().contains(&q)
                                                || d.label.to_lowercase().contains(&q)
                                                || d.desc.to_lowercase().contains(&q))
                                    })
                                    .collect();
                                if matches.is_empty() {
                                    continue;
                                }
                                *shown_any = true;
                                header(ui, &th, cat);
                                for d in matches {
                                    if let Some(a) = config::row(ui, &th, d, &self.cfg.doc) {
                                        match a {
                                            config::Action::Set(v) => self.cfg.set(
                                                self.settings_scope_user,
                                                d.key,
                                                Some(v),
                                            ),
                                            config::Action::Reset => {
                                                self.cfg.set(self.settings_scope_user, d.key, None)
                                            }
                                        }
                                        self.apply_settings();
                                    }
                                }
                            }
                            if cats.iter().all(|(_, s)| !s) {
                                ui.label(egui::RichText::new("no settings match").color(th.dim));
                            }
                        });
                    ui.separator();
                    ui.horizontal(|ui| {
                        if ui
                            .button("Open Settings (JSON)…")
                            .on_hover_text("edit the settings file in the source editor")
                            .clicked()
                        {
                            self.settings_scope_user = true;
                            self.open_settings_file();
                        }
                        if ui.button("Open Workspace Settings (JSON)…").clicked() {
                            self.settings_scope_user = false;
                            self.open_settings_file();
                        }
                    });
                } else {
                    // ---- JSON tab ----
                    ui.horizontal(|ui| {
                        if ui
                            .selectable_label(self.settings_scope_user, "User")
                            .clicked()
                        {
                            self.settings_scope_user = true;
                            self.settings_json_stale = true;
                        }
                        if ui
                            .selectable_label(!self.settings_scope_user, "Workspace")
                            .clicked()
                        {
                            if self.project_root.is_some() {
                                self.settings_scope_user = false;
                                self.settings_json_stale = true;
                            } else {
                                self.status =
                                    "open a folder first to use workspace settings".into();
                            }
                        }
                        if self.settings_json_msg.is_some() {
                            ui.label(
                                egui::RichText::new(self.settings_json_msg.as_ref().unwrap())
                                    .small(),
                            );
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .button("Revert")
                                .on_hover_text("reload the editor text from disk")
                                .clicked()
                            {
                                self.settings_json_stale = true;
                            }
                            if ui
                                .button("Apply")
                                .on_hover_text("parse and write this scope's settings file")
                                .clicked()
                            {
                                match serde_json::from_str::<serde_json::Value>(&self.settings_json)
                                {
                                    Ok(v) => {
                                        let scope = self.settings_scope_user;
                                        let r = self.cfg.set_doc(scope, v);
                                        self.apply_settings();
                                        self.settings_json_msg = Some(match r {
                                            Ok(()) => "✔ applied".to_string(),
                                            Err(e) => format!("✘ {e}"),
                                        });
                                    }
                                    Err(e) => {
                                        self.settings_json_msg =
                                            Some(format!("✘ invalid JSON: {e}"))
                                    }
                                }
                            }
                        });
                    });
                    if self.settings_json_stale {
                        self.settings_json = self.cfg.doc_text(self.settings_scope_user);
                        self.settings_json_stale = false;
                    }
                    ui.add(
                        egui::TextEdit::multiline(&mut self.settings_json)
                            .font(egui::FontId::monospace(13.0))
                            .desired_rows(20)
                            .desired_width(f32::INFINITY),
                    );
                }
            });
        self.settings_open = open;
    }

    /// Pick the base the Inspector shows and types values in, and convert what is
    /// already in the edit box to it. With the box empty it is seeded with the
    /// value the signal has right now, so switching base is also a way to begin an
    /// edit from the current value rather than from nothing. The choice is kept in
    /// `inspector.numberBase`, because the base you work in is a habit held for a
    /// session, not a per-click accident.
    fn set_inspector_base(&mut self, fmt: waves::Fmt, w: usize, signed: bool) {
        self.insp_fmt = fmt;
        self.cfg.set(
            true,
            "inspector.numberBase",
            Some(serde_json::json!(fmt.label())),
        );
        if fmt == waves::Fmt::Ascii {
            // Characters are a way to read a value, never a way to write one, so
            // the read-out changes and the box keeps whatever is in it.
            self.status =
                "ascii reads the value: keep typing hex, binary or decimal to change it".into();
            return;
        }
        let (text, note) = if self.edit_buf.trim().is_empty() {
            match self.selected.clone().map(|l| self.sim.read(&l)) {
                // An unknown value has nothing to convert, and putting `x` in the
                // box only sets the person up for an error when they next press
                // Tab: this box takes values a signal can be *driven with*.
                Some(v) if !v.has_unknown() => (values::edit_text(fmt, w, signed, &v.bits), None),
                Some(_) => (
                    String::new(),
                    Some("the value is unknown (x or z): type a value to drive it".into()),
                ),
                None => (String::new(), None),
            }
        } else {
            let r = values::rewrite(&self.edit_buf, w, signed, fmt);
            (r.text, r.note)
        };
        self.edit_buf = text;
        if let Some(n) = note {
            self.status = format!("{n} ({})", fmt.label());
        }
    }

    /// Write what was typed in the Inspector's edit box into `loc`. The number is
    /// truncated to the signal's width the way an assignment truncates it — but
    /// what fell off the top is said, because a 300 that quietly became 44 is how
    /// an afternoon goes wrong.
    fn commit_inspector_edit(&mut self, loc: &Loc, txt: &str) {
        match parse_wide(txt, loc.w) {
            Ok(bits) => {
                let bits: Vec<Bit> = bits
                    .into_iter()
                    .map(|b| if b { Bit::One } else { Bit::Zero })
                    .collect();
                // what the write means, in the base being worked in, is said
                // before the bits move into the signal
                let wrote =
                    values::edit_text(self.insp_fmt, loc.w, self.sim.sigs[loc.sig].signed, &bits);
                self.sim.set_val(
                    loc,
                    Val {
                        bits,
                        signed: false,
                    },
                );
                self.running = false;
                self.sample_all();
                self.edit_buf.clear();
                let name = self.sel_name.clone();
                self.status = match values::truncation(txt, loc.w) {
                    Some(n) => n,
                    None => format!("set {name} to {wrote}"),
                };
            }
            Err(e) => self.status = format!("invalid value: {e}"),
        }
    }

    fn inspector(&mut self, ui: &mut egui::Ui) {
        let th = self.th;
        // A value clicked on the circuit board asked to be brought here. The ring fades on
        // its own, so the panel keeps repainting while it is up.
        let now = ui.ctx().input(|i| i.time);
        if self
            .insp_jump
            .as_ref()
            .is_some_and(|(_, t)| now - *t > INSPECTOR_JUMP_SECONDS)
        {
            self.insp_jump = None;
        }
        let jump_age = self.insp_jump.as_ref().map(|(_, t)| now - *t);
        let jumping = jump_age.is_some();
        if jumping {
            ui.ctx().request_repaint();
        }
        let ring = |age: f64| {
            1.0f32 - (age as f32 / INSPECTOR_JUMP_SECONDS as f32).clamp(0.0, 0.85)
        };
        let block_top = ui.cursor().min;
        if let Some(loc) = self.selected.clone() {
            let v = self.sim.read(&loc);
            let signed = self.sim.sigs[loc.sig].signed;
            ui.label(egui::RichText::new(&self.sel_name).strong());
            ui.label(
                egui::RichText::new(format!(
                    "{} bit{}",
                    loc.w,
                    if loc.w == 1 { "" } else { "s" }
                ))
                .color(th.dim),
            );
            // Which base is useful depends on what is being looked at: a mask reads
            // in hex, a counter in decimal, a shifter in binary, a flag in 0/1. So
            // the base is a control on the panel, not a guess baked into the code —
            // and picking one re-writes whatever is in the edit box below, instead
            // of leaving a hex number under a binary label. They wrap, because seven
            // of them do not fit in a narrow Inspector.
            ui.horizontal_wrapped(|ui| {
                for f in values::EDITABLE {
                    if ui
                        .selectable_label(self.insp_fmt == f, f.label())
                        .on_hover_text(format!(
                            "show and type values in {}; converts what is in the box",
                            f.label()
                        ))
                        .clicked()
                    {
                        self.set_inspector_base(f, loc.w, signed);
                    }
                }
            });
            ui.label("value:");
            egui::ScrollArea::horizontal()
                .id_salt("insp-value")
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(values::edit_text(
                                self.insp_fmt,
                                loc.w,
                                signed,
                                &v.bits,
                            ))
                            .monospace(),
                        )
                        .extend(),
                    );
                });
            ui.horizontal(|ui| {
                ui.label("set:");
                if ui.button("0").clicked() {
                    self.sim.set_val(&loc, Val::zero(loc.w));
                    self.running = false;
                    self.sample_all();
                }
                if ui.button("1").clicked() {
                    self.sim.set_val(&loc, Val::from_i128(1, loc.w));
                    self.running = false;
                    self.sample_all();
                }
            });
            let txt = &mut self.edit_buf;
            if ui.text_edit_singleline(txt).lost_focus() && !txt.trim().is_empty() {
                let txt = self.edit_buf.clone();
                self.commit_inspector_edit(&loc, &txt);
            }
            ui.label(
                egui::RichText::new("hex (0x..), binary (0b..), W'h.. or decimal")
                    .small()
                    .color(th.dim),
            );
            ui.add_space(4.0);
            if ui
                .button("Edit values…")
                .on_hover_text("Edit many signals at once")
                .clicked()
            {
                self.open_edit_modal();
            }
            if ui.button("+ Add to waveforms").clicked() {
                self.add_watch(loc.clone(), self.sel_name.clone());
            }
            if jumping {
                let rect = Rect::from_min_max(
                    block_top,
                    Pos2::new(ui.max_rect().max.x - 4.0, ui.cursor().min.y),
                );
                ui.painter().rect_stroke(
                    rect.expand(3.0),
                    6.0,
                    Stroke::new(1.5, th.accent.gamma_multiply(ring(jump_age.unwrap_or(0.0)))),
                    egui::StrokeKind::Middle,
                );
            }
        } else {
            ui.label(
                egui::RichText::new("Click a port or wire to inspect.\n\n• click a port = toggle its value\n• drag = pan, scroll = zoom\n• double-click a chip = zoom in\n• minimap (bottom-right) = click/drag to jump\n• space = run/pause, → = step")
                    .color(th.dim),
            );
        }
        ui.add_space(6.0);
        if self.loaded && self.focus != usize::MAX {
            let sc = self.focus;
            // Build the sorted (name, sid) list once, then narrow by the filter
            // box. For large scopes (e.g. a testbench top with thousands of
            // unpacked-array signals) the list is virtualized with show_rows so
            // only the visible slice is built and laid out per frame.
            let vis = self.shown_signals(sc, &self.sig_filter);
            let total = self.sim.scopes[sc].sig_order.len();
            let shown = vis.len();

            // header + scope chooser + count. The chooser matters because the
            // board's breadcrumb only reaches ancestors: in a design like the
            // pinned core the signals worth watching live *below* wherever the
            // canvas happens to be zoomed.
            ui.horizontal(|ui| {
                header(ui, &th, "SIGNALS IN SCOPE");
                if self.sim.scopes.len() > 1 {
                    let scopes: Vec<(usize, String)> = {
                        let mut v: Vec<(usize, String)> = (0..self.sim.scopes.len())
                            .map(|i| (i, self.sim.scopes[i].path.clone()))
                            .collect();
                        v.sort_by(|a, b| a.1.cmp(&b.1));
                        v
                    };
                    let here = self.sim.scopes[sc].path.clone();
                    egui::ComboBox::from_id_salt("scope-chooser")
                        .selected_text(egui::RichText::new(here).small())
                        .show_ui(ui, |ui| {
                            for (i, path) in scopes {
                                if ui.selectable_value(&mut self.focus, i, path).changed() {
                                    // keep the breadcrumb honest about the dive
                                    self.set_chain(self.focus);
                                }
                            }
                        });
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        egui::RichText::new(format!("{shown}/{total}"))
                            .small()
                            .color(th.dim),
                    );
                });
            });
            if total > 40 || !self.sig_filter.is_empty() {
                let f = &mut self.sig_filter;
                egui::TextEdit::singleline(f)
                    .hint_text("filter signals…")
                    .desired_width(ui.available_width())
                    .font(egui::FontId::proportional(12.0))
                    .show(ui);
                if !self.sig_filter.is_empty()
                    && icon_button(ui, &th, Icon::Close, "clear filter", 18.0, None).clicked()
                {
                    self.sig_filter.clear();
                }
                ui.horizontal(|ui| {
                    if icon_button(
                        ui,
                        &th,
                        Icon::Wave,
                        "watch every shown signal (double-click a row to toggle one)",
                        20.0,
                        None,
                    )
                    .clicked()
                    {
                        self.add_many(sc, &vis);
                    }
                    if icon_button(
                        ui,
                        &th,
                        Icon::Trash,
                        "stop watching every shown signal",
                        20.0,
                        None,
                    )
                    .clicked()
                    {
                        self.remove_many(&vis);
                    }
                    ui.label(
                        egui::RichText::new("double-click a row = watch / unwatch")
                            .small()
                            .color(th.dim),
                    );
                });
            }
            if total == 0 {
                ui.label(egui::RichText::new("no signals").small().color(th.dim));
                return;
            }
            if shown == 0 {
                ui.label(egui::RichText::new("no matches").small().color(th.dim));
                return;
            }

            // virtualized rows (row height = 22.0, matches theme::list_row);
            // scrolls both ways so wide values can be read in full
            let view_w = ui.available_width();
            // The row the board clicked for, if this scope list has it. Rows are
            // virtualized, so an off-screen row is brought in by its own offset rather
            // than by laying out everything above it.
            let jump_row = self
                .insp_jump
                .as_ref()
                .filter(|(l, _)| l.path.is_empty())
                .and_then(|(l, _)| vis.iter().position(|&(_, sid)| sid == l.sig));
            let view_h = ui.available_height();
            let mut list = egui::ScrollArea::both()
                .id_salt(("signals-list", sc))
                .auto_shrink([false, false]);
            if let (Some(row), true) = (jump_row, jumping) {
                let want = (row as f32 * 22.0 - view_h * 0.5 + 11.0).max(0.0);
                list = list.scroll_offset(egui::Vec2::new(0.0, want));
            }
            list.show_rows(ui, 22.0, shown, |ui, range| {
                    let scpath = self.sim.scopes[sc].path.clone();
                    let base = range.start;
                    for (k, &(ref n, sid)) in vis[range.clone()].iter().enumerate() {
                        let row = base + k;
                        let w = self.sim.sigs[sid].w;
                        let v = self.sim.read(&Loc {
                            sig: sid,
                            path: vec![],
                            lo: 0,
                            w,
                        });
                        let cur = self
                            .selected
                            .as_ref()
                            .is_some_and(|l| l.sig == sid && l.path.is_empty());
                        let watched = self.is_watched(sid);
                        let r = list_row_scroll(
                            ui,
                            &th,
                            if watched { Icon::Wave } else { Icon::Hdl },
                            if watched {
                                Some(th.warn)
                            } else {
                                Some(th.in_body)
                            },
                            &format!("{n} = {}", v.fmt_auto()),
                            view_w,
                            cur,
                        );
                        if r.double_clicked() && self.loaded {
                            if watched {
                                self.unwatch_signal(sid);
                                self.status = format!("stopped watching {scpath}.{n}");
                            } else if self.watchable(sid) {
                                self.add_watch(
                                    Loc {
                                        sig: sid,
                                        path: vec![],
                                        lo: 0,
                                        w,
                                    },
                                    format!("{scpath}.{n}"),
                                );
                            } else {
                                self.status = format!(
                                    "{scpath}.{n} is not one packed value; pick an element"
                                );
                            }
                        }
                        if r.clicked() {
                            self.selected = Some(Loc {
                                sig: sid,
                                path: vec![],
                                lo: 0,
                                w,
                            });
                            self.sel_name = format!("{scpath}.{n}");
                            self.edit_buf.clear();
                        }
                        // the row the board clicked for keeps a ring while the click is
                        // still fresh, so the eye can find it in a list of hundreds
                        if jump_row == Some(row) && jumping {
                            ui.painter_at(r.rect).rect_stroke(
                                r.rect.expand(2.0),
                                4.0,
                                Stroke::new(
                                    1.6,
                                    th.accent.gamma_multiply(ring(jump_age.unwrap_or(0.0))),
                                ),
                                egui::StrokeKind::Middle,
                            );
                        }
                    }
                });
        } else {
            header(ui, &th, "SIGNALS IN SCOPE");
        }
    }

    // ---- FPGA board panel ----

    /// Write the `board.id` setting (workspace scope when a folder is open).
    fn set_board_setting(&mut self, id: Option<&str>) {
        let ws_scope = self.project_root.is_some();
        self.cfg.set(
            !ws_scope,
            "board.id",
            Some(serde_json::json!(id.unwrap_or(""))),
        );
        self.resync_board();
    }

    /// Create a starter `apio.ini` for the active board + loaded top module.
    fn board_write_apio_ini(&mut self) {
        let (Some(root), Some(b)) = (self.project_root.clone(), self.board.clone()) else {
            return;
        };
        let top = if self.loaded && self.sim.top != usize::MAX {
            self.sim.scopes[self.sim.top].name.clone()
        } else {
            "main".to_string()
        };
        let path = root.join("apio.ini");
        match std::fs::write(&path, b.generate_apio_ini(&top)) {
            Ok(()) => {
                self.status = format!("created {}", short_name(&path.to_string_lossy()));
                self.board_reg = board::Registry::load(Some(&root));
                self.resync_board();
            }
            Err(e) => self.status = format!("cannot write apio.ini: {e}"),
        }
    }

    /// Write the board's pin constraints for the loaded design as `<board-id>.xdc`.
    fn board_write_xdc(&mut self) {
        let (Some(root), Some(b)) = (self.project_root.clone(), self.board.clone()) else {
            return;
        };
        if self.sim.top == usize::MAX {
            self.status = "load a design first".into();
            return;
        }
        self.save_all();
        let sc = &self.sim.scopes[self.sim.top];
        let ports: Vec<(String, String, usize)> = sc
            .ports
            .iter()
            .map(|(n, sid, d)| (n.clone(), d.clone(), self.sim.sigs[*sid].w))
            .collect();
        let text = b.generate_xdc(&ports);
        let pins = text.matches("set_property").count();
        let path = root.join(format!("{}.xdc", b.id));
        match std::fs::write(&path, text) {
            Ok(()) => {
                self.status = format!(
                    "wrote {} ({} pin constraints)",
                    short_name(&path.to_string_lossy()),
                    pins
                )
            }
            Err(e) => self.status = format!("cannot write constraints: {e}"),
        }
    }

    /// Drive a board resource's mapped port with `v`.
    fn set_map(&mut self, m: &board::PortMap, v: i128) {
        if let Some(l) = board::loc_of(&self.sim, m) {
            self.sim.set_val(&l, Val::from_i128(v, l.w));
            self.sample_all();
        }
    }

    /// Small chip showing a resource's assigned hotkey; click to re-assign
    /// (the next key press is captured), × to clear.
    fn hotkey_chip(&mut self, ui: &mut egui::Ui, th: &Theme, name: &str) {
        let assigned = self
            .io_hotkeys
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, k)| *k);
        let assigning = self.io_hotkey_assign.as_deref() == Some(name);
        let label = if assigning {
            "…"
        } else if let Some(k) = assigned {
            &key_label(k)
        } else {
            "key"
        };
        let tip = if assigning {
            "press any key to bind it (Esc cancels)"
        } else {
            "bind a hotkey to press/toggle this resource from anywhere"
        };
        if ui.small_button(label).on_hover_text(tip).clicked() {
            self.io_hotkey_assign = if assigning {
                None
            } else {
                Some(name.to_string())
            };
        }
        if assigned.is_some() && !assigning {
            if ui.small_button("×").on_hover_text("clear hotkey").clicked() {
                self.io_hotkeys.retain(|(n, _)| n != name);
            }
        }
        let _ = th;
    }

    fn board_panel(&mut self, ui: &mut egui::Ui) {
        let th = self.th;
        // ---- board picker ----
        let ids: Vec<(String, String)> = self
            .board_reg
            .boards
            .iter()
            .map(|b| (b.id.clone(), b.name.clone()))
            .collect();
        let cur = self.board.as_ref().map(|b| b.id.clone());
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("board-select")
                .selected_text(cur.clone().unwrap_or_else(|| "(auto-detect)".into()))
                .width(ui.available_width() - 40.0)
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_label(cur.is_none(), "(auto-detect)")
                        .clicked()
                    {
                        self.set_board_setting(None);
                    }
                    for (id, name) in &ids {
                        if ui
                            .selectable_label(
                                cur.as_deref() == Some(id.as_str()),
                                format!("{id} — {name}"),
                            )
                            .clicked()
                        {
                            self.set_board_setting(Some(id));
                        }
                    }
                });
            if icon_button(
                ui,
                &th,
                Icon::Reload,
                "Re-scan board definitions (~/.config/svboard/boards and <project>/boards)",
                24.0,
                None,
            )
            .clicked()
            {
                let root = self.project_root.clone();
                self.board_reg = board::Registry::load(root.as_deref());
                self.resync_board();
            }
        });
        let Some(b) = self.board.clone() else {
            ui.add_space(6.0);
            ui.label(egui::RichText::new("No board selected or detected.").color(th.dim));
            ui.label(
                egui::RichText::new(
                    "Pick a board above, or add support by dropping a JSON file\ninto <project>/boards/ or ~/.config/svboard/boards/.\n\nA board declares:\n• part + on-board resources (clk, LEDs, buttons, GPIO) with FPGA pins\n• a toolchain flow for one-click build/deploy (apio, openFPGA, custom commands)",
                )
                .small()
                .color(th.dim),
            );
            if self.project_root.is_some() {
                if ui.button("Create boards/ + sample board JSON").clicked() {
                    let root = self.project_root.clone().unwrap();
                    let dir = root.join("boards");
                    let _ = std::fs::create_dir_all(&dir);
                    let path = dir.join("_template.json");
                    if !path.exists() {
                        let _ = std::fs::write(&path, include_str!("../boards/_template.json"));
                    }
                    self.status = format!("edit {}", path.display());
                    let r = self.project_root.clone();
                    self.board_reg = board::Registry::load(r.as_deref());
                }
            }
            return;
        };
        // ---- board info ----
        ui.label(
            egui::RichText::new(format!(
                "{} · {}",
                b.name,
                if b.fpga.is_empty() { "—" } else { &b.fpga }
            ))
            .strong(),
        );
        ui.label(
            egui::RichText::new(format!(
                "flow: {} · definition: {}",
                b.toolchain.describe(),
                b.source
            ))
            .small()
            .color(th.dim),
        );
        // ---- one-click build / deploy (with auto toolchain setup) ----
        ui.add_space(6.0);
        let running = self.flow.as_ref().is_some_and(|f| f.is_running());
        ui.horizontal(|ui| {
            if ui
                .add_enabled(
                    !running,
                    egui::Button::new(egui::RichText::new("Build").small()),
                )
                .on_hover_text("compile the design for the board")
                .clicked()
            {
                self.board_run("build");
            }
            if ui
                .add_enabled(
                    !running,
                    egui::Button::new(egui::RichText::new("Deploy").small()),
                )
                .on_hover_text("program the board")
                .clicked()
            {
                self.board_run("deploy");
            }
            if ui
                .add_enabled(
                    !running,
                    egui::Button::new(egui::RichText::new("Build + Deploy").small()),
                )
                .on_hover_text("compile then program the board")
                .clicked()
            {
                self.board_run("build+deploy");
            }
        });
        // Toolchain status for this flow. The Board panel shows either:
        //  - "⚠ <tool> not found" + ⚙ Setup when the toolchain is missing
        //    (apio auto-installs into .venv; other flows use the board JSON's
        //    "setup" steps); Build/Deploy also auto-run setup then resume.
        //  - "✓ apio ready" + ⚙ Setup (to refresh packages) for a working apio.
        //  - a bare ⚙ Setup for any board that declares "setup" steps, so
        //    board-specific toolchain bootstrap is always reachable.
        if let Some(root) = self.project_root.clone() {
            let has_setup = !b.toolchain.setup_cmds(&root).is_empty();
            if b.toolchain.needs_setup(&root) {
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(format!("⚠ {} not found", b.toolchain.name))
                            .small()
                            .color(th.bad),
                    );
                    if has_setup
                        && ui
                            .add_enabled(!running, egui::Button::new(egui::RichText::new("⚙ Setup").small()))
                            .on_hover_text(
                                "install the toolchain for this board (venv + packages; steps come from the board JSON)",
                            )
                            .clicked()
                    {
                        self.board_run("setup");
                    }
                });
            } else if b.toolchain.name == "apio" {
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(format!(
                            "✓ apio ready ({})",
                            board::apio_binary(&root, b.toolchain.venv.as_deref())
                        ))
                        .small()
                        .color(th.good),
                    );
                    if ui
                        .add_enabled(
                            !running,
                            egui::Button::new(egui::RichText::new("⚙ Setup").small()),
                        )
                        .on_hover_text(
                            "re-check / refresh the apio tool packages (apio packages install)",
                        )
                        .clicked()
                    {
                        self.board_run("setup");
                    }
                });
            } else if has_setup {
                if ui
                    .add_enabled(
                        !running,
                        egui::Button::new(egui::RichText::new("⚙ Setup toolchain").small()),
                    )
                    .on_hover_text(
                        "run this board's one-time toolchain setup steps (board JSON \"setup\")",
                    )
                    .clicked()
                {
                    self.board_run("setup");
                }
            }
        }
        if running {
            let (label, el) = self
                .flow
                .as_ref()
                .map(|f| (f.label().to_string(), f.elapsed()))
                .unwrap_or_default();
            ui.label(egui::RichText::new(format!("{label} running… {el:.0}s")).color(th.info));
            if ui.button("■ Stop").clicked() {
                self.board_stop();
            }
        } else if let Some(last) = self.flow.as_ref().and_then(|f| f.last_ok()) {
            ui.label(
                egui::RichText::new(if last {
                    "✔ last job succeeded"
                } else {
                    "✘ last job failed (see console)"
                })
                .small()
                .color(if last { th.good } else { th.bad }),
            );
        }
        // ---- project scaffolding for the flow ----
        if let Some(root) = self.project_root.clone() {
            let has_ini = root.join("apio.ini").exists();
            let xdc = std::fs::read_dir(&root)
                .ok()
                .into_iter()
                .flatten()
                .filter_map(|e| e.ok())
                .find(|e| e.path().extension().and_then(|x| x.to_str()) == Some("xdc"))
                .map(|e| e.file_name().to_string_lossy().to_string());
            ui.horizontal(|ui| {
                if b.toolchain.name == "apio" {
                    if has_ini {
                        ui.label(egui::RichText::new("✓ apio.ini").small().color(th.good));
                    } else if ui
                        .button("+ apio.ini")
                        .on_hover_text("create a project file for this board (apio flow)")
                        .clicked()
                    {
                        self.board_write_apio_ini();
                    }
                }
                if let Some(x) = &xdc {
                    ui.label(egui::RichText::new(format!("✓ {x}")).small().color(th.good));
                }
            });
            if xdc.is_none() && b.constraint_format == "xdc" {
                if ui
                    .small_button(format!("write {}.xdc", b.id))
                    .on_hover_text("generate pin constraints from the loaded design's ports and this board's pins")
                    .clicked()
                {
                    self.board_write_xdc();
                }
            }
        }
        // ---- on-board I/O simulator ----
        // Every sim-capable resource on the board gets its own row so the
        // board's LEDs/buttons/clocks/etc. are always visible; rows whose
        // resource has no matching top-level port show as dim "unmapped"
        // placeholders.
        ui.add_space(6.0);
        header(ui, &th, "ON-BOARD I/O");
        if !self.loaded {
            ui.label(
                egui::RichText::new("load a design to connect board pins to top-level ports")
                    .small()
                    .color(th.dim),
            );
        } else if self.board_maps.is_empty() {
            ui.label(
                egui::RichText::new("no ports match this board's resources.\nname ports after the board aliases (clk, led/leds, btn…) or edit the board JSON.")
                    .small()
                    .color(th.dim),
            );
        }
        let resources: Vec<board::Resource> = b.sim_resources().cloned().collect();
        let maps = self.board_maps.clone();
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for r in &resources {
                    // this resource's mapped port (if any); a bus resource maps to
                    // one element row per PortMap entry
                    let rows: Vec<Option<&board::PortMap>> = match maps
                        .iter()
                        .filter(|m| m.res.name == r.name)
                        .collect::<Vec<_>>()
                        .as_slice()
                    {
                        [] => vec![None],
                        ms => ms.iter().map(|m| Some(*m)).collect(),
                    };
                    for m in rows {
                        let mapped = m.is_some();
                        let m = m.cloned();
                        let loc = m.as_ref().and_then(|m| board::loc_of(&self.sim, m));
                        let high = loc
                            .as_ref()
                            .map(|l| self.sim.read(l).top())
                            .unwrap_or(false);
                        let w = loc.as_ref().map(|l| l.w).unwrap_or(1);
                        ui.horizontal(|ui| {
                            match r.kind.as_str() {
                                "led" => {
                                    let lit = mapped && (if r.active_low { !high } else { high });
                                    // IEC LED symbol: anode→cathode triangle + bar,
                                    // light arrows when emitting. Click to toggle.
                                    let rgb = r.rgb();
                                    let sym = symbol_led(ui, &th, lit, rgb);
                                    if mapped && sym.clicked() {
                                        if let Some(m) = &m {
                                            self.set_map(m, if high { 0 } else { 1 });
                                        }
                                    }
                                    ui.label(egui::RichText::new(&r.name).color(if lit {
                                        th.text
                                    } else {
                                        th.dim
                                    }));
                                    // explicit ON/OFF indication, tinted with the
                                    // color configured on the board definition
                                    let oncol = match rgb {
                                        Some((rr, gg, bb)) => Color32::from_rgb(rr, gg, bb),
                                        None => th.good,
                                    };
                                    let state = if !mapped {
                                        "unmapped"
                                    } else if lit {
                                        "ON"
                                    } else {
                                        "OFF"
                                    };
                                    ui.label(
                                        egui::RichText::new(state).strong().small().color(if lit {
                                            oncol
                                        } else {
                                            th.dim
                                        }),
                                    );
                                    if mapped && r.active_low {
                                        ui.label(
                                            egui::RichText::new("(active-low)")
                                                .small()
                                                .color(th.dim),
                                        );
                                    }
                                    if mapped {
                                        if ui.small_button("toggle").clicked() {
                                            if let Some(m) = &m {
                                                self.set_map(m, if high { 0 } else { 1 });
                                            }
                                        }
                                        self.hotkey_chip(ui, &th, &r.name);
                                    }
                                }
                                "button" | "switch" | "dip" => {
                                    let active_lvl = if r.active_low { 0 } else { 1 };
                                    let pressed = mapped && high == (active_lvl == 1);
                                    // IEC make-contact symbol: normally-open pushbutton
                                    // (hinged bar) or SPDT switch. Click = press/release;
                                    // a bound hotkey presses (button) or flips (switch).
                                    let sym = if r.kind == "switch" || r.kind == "dip" {
                                        symbol_switch(ui, &th, pressed)
                                    } else {
                                        symbol_button(ui, &th, pressed)
                                    };
                                    if mapped && sym.clicked() {
                                        if let Some(m) = &m {
                                            self.set_map(
                                                m,
                                                if pressed { 1 - active_lvl } else { active_lvl },
                                            );
                                        }
                                    }
                                    ui.label(egui::RichText::new(&r.name).color(if mapped {
                                        th.text
                                    } else {
                                        th.dim
                                    }));
                                    let state = if !mapped {
                                        "unmapped"
                                    } else if pressed {
                                        "pressed"
                                    } else {
                                        "released"
                                    };
                                    ui.label(
                                        egui::RichText::new(state).small().color(if pressed {
                                            th.info
                                        } else {
                                            th.dim
                                        }),
                                    );
                                    if mapped {
                                        if ui
                                            .small_button(if pressed { "release" } else { "press" })
                                            .clicked()
                                        {
                                            if let Some(m) = &m {
                                                self.set_map(
                                                    m,
                                                    if pressed {
                                                        1 - active_lvl
                                                    } else {
                                                        active_lvl
                                                    },
                                                );
                                            }
                                        }
                                        self.hotkey_chip(ui, &th, &r.name);
                                    }
                                }
                                "clock" => {
                                    ui.label(egui::RichText::new(&r.name).color(if mapped {
                                        th.text
                                    } else {
                                        th.dim
                                    }));
                                    ui.label(
                                        egui::RichText::new(format!(
                                            "{} MHz (Space/→ run clock)",
                                            self.rate_mhz
                                        ))
                                        .small()
                                        .color(th.dim),
                                    );
                                }
                                _ => {
                                    ui.label(
                                        egui::RichText::new(format!("{} [{}]", r.name, w))
                                            .color(if mapped { th.text } else { th.dim }),
                                    );
                                    if mapped {
                                        if ui.small_button("0").clicked() {
                                            if let Some(m) = &m {
                                                self.set_map(m, 0);
                                            }
                                        }
                                        if ui.small_button("1").clicked() {
                                            if let Some(m) = &m {
                                                self.set_map(m, 1);
                                            }
                                        }
                                    } else {
                                        ui.label(
                                            egui::RichText::new("unmapped").small().color(th.dim),
                                        );
                                    }
                                }
                            }
                            if let Some(l) = loc.clone() {
                                if ui
                                    .small_button("⌁")
                                    .on_hover_text("add this signal to the waveform panel")
                                    .clicked()
                                {
                                    let sc_path = self.sim.scopes[self.sim.top].path.clone();
                                    self.add_watch(l, format!("{sc_path}.{}", m.unwrap().port));
                                }
                            }
                        });
                    }
                }
            });
    }
}

fn parse_val(s: &str) -> Option<Val> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    if let Some(h) = s.strip_prefix("0x").or(s.strip_prefix("x")) {
        let v = u128::from_str_radix(h, 16).ok()?;
        return Some(Val::from_i128(v as i128, 64));
    }
    if let Some(b) = s.strip_prefix("0b") {
        let v = u128::from_str_radix(b, 2).ok()?;
        return Some(Val::from_i128(v as i128, 64));
    }
    if s.starts_with('\'') {
        let rest = &s[1..];
        let (radix, digits) = match rest.chars().next() {
            Some('h') => (16u32, &rest[1..]),
            Some('b') => (2, &rest[1..]),
            Some('d') => (10, &rest[1..]),
            Some('o') => (8, &rest[1..]),
            _ => (10, rest),
        };
        let mut v: u128 = 0;
        for c in digits.chars() {
            v = v * radix as u128 + u128::from(c.to_digit(radix)?);
        }
        return Some(Val::from_i128(v as i128, 64));
    }
    let v: i128 = s.parse().ok()?;
    Some(Val::from_i128(v, 64))
}

fn pal_rgb(i: usize) -> Color32 {
    let h = PALETTE[i % PALETTE.len()];
    Color32::from_rgb(hex_r(h), hex_g(h), hex_b(h))
}

/// How long the Inspector keeps ringing at a value that was clicked on the circuit board.
/// Long enough to catch with the eye, short enough that it is gone before the next click.
const INSPECTOR_JUMP_SECONDS: f64 = 1.2;

/// The plain digit keys, in order: `1` is the first one-bit input of the scope on screen.
const PIN_HOTKEYS: [egui::Key; 9] = [
    egui::Key::Num1,
    egui::Key::Num2,
    egui::Key::Num3,
    egui::Key::Num4,
    egui::Key::Num5,
    egui::Key::Num6,
    egui::Key::Num7,
    egui::Key::Num8,
    egui::Key::Num9,
];

/// How much of a source file the Explorer will read in order to tint its row. Past this
/// the file is treated as generated or vendored, and a row is not worth a megabyte.
const MAX_PROBE_BYTES: u64 = 512 * 1024;

/// Files the Explorer may read for their flag in one painted frame. The tree is painted
/// every frame; two thousand sources cannot be parsed every frame. The tint arrives a
/// moment later, the way a linter's marks do.
const MAX_PROBE_PER_FRAME: usize = 24;

/// What a file's contents were when the Explorer judged them: modified time and length,
/// mixed. A file nobody has touched is not worth reading again to colour its row.
fn probe_stamp(md: &std::fs::Metadata) -> u64 {
    let since = md
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok());
    let secs = since.map(|d| d.as_secs()).unwrap_or(0);
    let nanos = since.map(|d| d.subsec_nanos() as u64).unwrap_or(0);
    secs.rotate_left(21) ^ nanos ^ md.len().wrapping_mul(0x9e37_79b9_7f4a_7c15)
}

/// One port's written name and value: the laid-out lines, what an ellipsis left out, and
/// both rectangles it covers (screen for drawing, world for the click).
#[derive(Clone)]
struct PortPill {
    port: usize,
    galleys: Vec<std::sync::Arc<egui::Galley>>,
    hidden: Option<String>,
    rect: Rect,
    world: [f32; 4],
    is_out: bool,
}

impl eframe::App for App {
    /// Persist the project session (tabs, design, board, waveforms, terminals,
    /// panels) on shutdown and every auto-save interval.
    fn save(&mut self, _storage: &mut dyn eframe::Storage) {
        self.save_session();
    }

    fn auto_save_interval(&self) -> std::time::Duration {
        std::time::Duration::from_secs(4)
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        // Reset per-frame focus flag until the terminal panel repaints it.
        self.term_focused = false;
        if self.needs_repaint {
            // something moved on disk this frame: the list has to be looked at again
            self.needs_repaint = false;
            ctx.request_repaint();
        }
        if self.pump_script() {
            ctx.request_repaint();
        }
        if self.pump_flow() {
            ctx.request_repaint();
        }
        if self.pump_sv() {
            ctx.request_repaint();
        }
        // What the design printed is the design talking: `$display` from a testbench,
        // `$error` from a range guard. It goes to the console, in the colour of whoever
        // said it, and a `$finish` stops the clock rather than carrying on clocking past
        // the point where the design said it was done.
        if !self.sim.prints.is_empty() {
            for p in self.sim.take_prints() {
                let k = match p.level {
                    sim::Level::Out => pytb::Kind::Out,
                    sim::Level::Info => pytb::Kind::Info,
                    sim::Level::Warn => pytb::Kind::Err,
                    sim::Level::Error => pytb::Kind::Bad,
                };
                self.console_push(k, p.text);
            }
            ctx.request_repaint();
        }
        if self.sim.finished && self.running {
            self.running = false;
            self.status = "the design ended the run ($finish)".into();
            ctx.request_repaint();
        }
        if self.run_to_tick() {
            ctx.request_repaint();
        }
        if self.term.pump(600) {
            ctx.request_repaint();
        }
        // native file / folder dialogs answer on their own thread; apply the
        // result here, and keep ticking (cheaply) while one is open
        if let Some((kind, out)) = self.dlg.pump() {
            self.apply_dialog(kind, out);
            ctx.request_repaint();
        } else if self.dlg.pending() {
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }

        // ---- search: the walk answers on its thread, and a due keystroke starts one ----
        if self.poll_search() {
            ctx.request_repaint();
        }
        let search_now = ctx.input(|i| i.time);
        if self.search_due > 0.0 && search_now >= self.search_due {
            self.search_due = 0.0;
            self.run_search();
        }

        // ---- autosave: focus / window / delay triggers ----
        let now = ctx.input(|i| i.time);

        // ---- the declaration index behind follow-a-declaration (Ctrl+Click) ----
        // The design's sources and the project's own HDL files stay indexed, so a
        // module declared in a file that was never opened is still followable. Twice
        // a second is plenty, and the pass is guarded by mtime/size, so it also picks
        // up edits made in another editor without re-reading an unchanged tree.
        if now - self.hdl_index_at > 2.0 {
            self.hdl_index_at = now;
            self.index_project_files();
        }

        // ---- extension services (file watcher, …): poll once per frame ----
        {
            let mut cx = extensions::FrameCtx {
                now,
                egui: &ctx,
                open_files: &self.open_files,
                dirty: &self.dirty,
                src_cache: &mut self.src_cache,
                status: &mut self.status,
            };
            self.ext.poll_services(&mut cx);
        }
        let focused = ctx.input(|i| i.focused);
        let mode = self.cfg.merged.auto_save;
        if mode != config::AutoSave::Off {
            // onFocusChange: save the tab whose editor lost focus
            if mode == config::AutoSave::OnFocusChange && self.last_tab != self.active_tab {
                if let Some(old) = &self.last_tab {
                    if self.dirty.contains(old) {
                        let old = old.clone();
                        self.save_file(&old);
                    }
                }
            }
            // onWindowChange: save everything when the window loses focus
            if mode == config::AutoSave::OnWindowChange && self.last_focused && !focused {
                self.save_all();
            }
        }
        if self.last_tab != self.active_tab {
            self.auto_load_active_tab();
        }
        self.last_tab = self.active_tab.clone();
        self.last_focused = focused;
        // afterDelay: sweep dirty files whose delay elapsed
        if let Some(wait) = self.autosave_tick(now) {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(wait.min(30.0)));
        }
        if self.theme_dirty {
            self.th.apply(&ctx);
            self.theme_dirty = false;
        }
        {
            let dt = ctx.input(|i| i.stable_dt) as f64;
            let mut bg = false;
            for s in &mut self.parked {
                s.tick(dt);
                bg |= s.running;
            }
            if bg {
                ctx.request_repaint();
            }
        }
        if self.running && self.loaded {
            let dt = ctx.input(|i| i.stable_dt) as f64;
            self.tick_simulation(dt);
            ctx.request_repaint();
        }

        let th = self.th;
        let fr = |fill: Color32, mx: i8, my: i8| {
            egui::Frame::new()
                .fill(fill)
                .inner_margin(egui::Margin::symmetric(mx, my))
        };

        // ---- menu bar ----
        egui::Panel::top("menubar")
            .frame(fr(th.tab_bar, 6, 2))
            .show_inside(ui, |ui| {
                egui::containers::menu::MenuBar::new().ui(ui, |ui| {
                    let dlg_busy = self.dlg.pending();
                    ui.menu_button("File", |ui| {
                        if ui
                            .add_enabled_ui(!dlg_busy, |ui| ui.button("Open Design…"))
                            .inner
                            .clicked()
                        {
                            self.open_design_dialog();
                            ui.close();
                        }
                        if ui
                            .add_enabled_ui(!dlg_busy, |ui| ui.button("Open Folder…"))
                            .inner
                            .clicked()
                        {
                            self.open_folder_dialog();
                            ui.close();
                        }
                        if ui
                            .add_enabled_ui(!dlg_busy, |ui| ui.button("New design…"))
                            .inner
                            .on_hover_text(
                                "write a starter module where you choose, and open its folder as the project",
                            )
                            .clicked()
                        {
                            self.new_design_dialog();
                            ui.close();
                        }
                        // A **submenu**, so the list exists before the pointer reaches
                        // it and hovering opens it. This used to be a plain button that
                        // built its list inside the frame *after* the click: the entries
                        // existed for one frame, so nothing was ever clickable and the
                        // count in the label looked like a broken menu.
                        match recent_menu(ui, dlg_busy, &self.recents) {
                            Some(RecentAction::Open(p)) => self.open_folder(p),
                            Some(RecentAction::Clear) => {
                                session::clear_recent();
                                self.recents.clear();
                                self.status = "cleared the recently opened folders".into();
                            }
                            None => {}
                        }
                        ui.separator();
                        if ui
                            .add_enabled_ui(!dlg_busy, |ui| {
                                ui.button("Export circuit as SVG / PNG…")
                            })
                            .inner
                            .clicked()
                        {
                            self.export_dialog();
                            ui.close();
                        }
                        ui.separator();
                        // The design's own state, and the one format every
                        // simulator agrees on for getting it in from somewhere
                        // else. All three need a design on screen: a state file
                        // is meaningless without the design it names.
                        let has_design = self.loaded;
                        if ui
                            .add_enabled_ui(!dlg_busy && has_design, |ui| {
                                ui.button("Save Simulation State…")
                            })
                            .inner
                            .on_hover_text("write what every register, memory and driven input port holds right now, plus where the clock stands, to a text file next to the design")
                            .clicked()
                        {
                            self.save_state_dialog();
                            ui.close();
                        }
                        if ui
                            .add_enabled_ui(!dlg_busy && has_design, |ui| {
                                ui.button("Load Simulation State…")
                            })
                            .inner
                            .on_hover_text("put those values back into the design on screen; the state file names its top module, so a file from a different design is refused rather than half-applied")
                            .clicked()
                        {
                            self.load_state_dialog();
                            ui.close();
                        }
                        if ui
                            .add_enabled_ui(!dlg_busy && has_design, |ui| {
                                ui.button("Load State from VCD…")
                            })
                            .inner
                            .on_hover_text("drive the design from a waveform file at the marker, or at its end if there is no marker: the values a run wrote over time become the starting state here")
                            .clicked()
                        {
                            self.load_state_vcd_dialog();
                            ui.close();
                        }
                        if ui.button("Quit").clicked() {
                            self.save_session();
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                    });
                    ui.menu_button("View", |ui| {
                        if ui.button("Fit design to view").clicked() {
                            self.fit_view();
                            ui.close();
                        }
                        if ui.button("Settings (Ctrl+,)").clicked() {
                            self.settings_open = true;
                            self.settings_json_tab = false;
                            ui.close();
                        }
                        if ui.button("Open Settings (JSON)…").clicked() {
                            self.settings_scope_user = true;
                            self.open_settings_file();
                            ui.close();
                        }
                        if self.project_root.is_some()
                            && ui.button("Open Workspace Settings (JSON)…").clicked()
                        {
                            self.settings_scope_user = false;
                            self.open_settings_file();
                            ui.close();
                        }
                        if ui.button("Extensions…").clicked() {
                            self.show_extensions = true;
                            ui.close();
                        }
                        ui.separator();
                        if ui.button("Split right  (Ctrl+\\)").clicked() {
                            self.center_on_code();
                            self.split_active(SplitDir::Columns);
                            ui.close();
                        }
                        if ui.button("Split down  (Ctrl+Alt+\\)").clicked() {
                            self.center_on_code();
                            self.split_active(SplitDir::Rows);
                            ui.close();
                        }
                        ui.separator();
                        // The source and the render of it together — not two editor
                        // tabs, but the code and the board the simulator draws.
                        {
                            let both = self.center == Center::Both;
                            let side = if self.board_right { "right" } else { "bottom" };
                            let lbl = if both {
                                "✓ Code & Board — board on the "
                            } else {
                                "  Code & Board — board on the "
                            };
                            if ui
                                .button(format!("{lbl}{side}  (Alt+B)"))
                                .on_hover_text(
                                    "the editor and this design's circuit board at once, with a divider you can drag",
                                )
                                .clicked()
                            {
                                self.toggle_split_view();
                                ui.close();
                            }
                            if ui
                                .button(if self.board_right {
                                    "  Board at the bottom  (Alt+Shift+B)"
                                } else {
                                    "  Board on the right  (Alt+Shift+B)"
                                })
                                .on_hover_text("which side the board gets in the split view")
                                .clicked()
                            {
                                self.flip_board_side();
                                ui.close();
                            }
                        }
                        ui.separator();
                        // Word-wrap toggle for the focused editor (mirrors the
                        // Alt+Z shortcut; ✓ marks the currently-on state).
                        {
                            let wrap_on = self
                                .root
                                .find_leaf(self.active_pane)
                                .is_some_and(|l| l.editor.word_wrap);
                            let lbl = if wrap_on {
                                "✓ Word Wrap  (Alt+Z)"
                            } else {
                                "  Word Wrap  (Alt+Z)"
                            };
                            if ui
                                .button(lbl)
                                .on_hover_text("Toggle line word wrapping")
                                .clicked()
                            {
                                if let Some(l) = self.root.find_leaf_mut(self.active_pane) {
                                    l.editor.word_wrap = !wrap_on;
                                }
                                ui.close();
                            }
                        }
                        if ui
                            .button(if th.light {
                                "Switch to Dark+"
                            } else {
                                "Switch to Light+"
                            })
                            .clicked()
                        {
                            self.set_theme(!th.light, &ctx);
                            ui.close();
                        }
                    });
                    // ---- Panels: what is on screen at all ----
                    // Every panel's show/hide in one place. The activity bar on
                    // the far left does the same for the panels it carries, and
                    // where a panel has a setting, both write that setting.
                    ui.menu_button("Panels", |ui| {
                        let mut close = false;
                        if ui
                            .button("Search in files")
                            .on_hover_text(
                                "Ctrl+Shift+F · the whole project, or one folder, or the open tabs — with regex, case, whole word, and the circuit board",
                            )
                            .clicked()
                        {
                            self.open_search_from_selection(&ctx);
                            close = true;
                        }
                        if self.panel_toggle(
                            ui,
                            "Explorer",
                            self.show_browser,
                            "the project file tree",
                            "window.showExplorer",
                        ) {
                            self.show_browser = !self.show_browser;
                            close = true;
                        }
                        if self.panel_toggle(
                            ui,
                            "Inspector",
                            self.show_inspector,
                            "the design controls: clock rate, selection, watches",
                            "window.showInspector",
                        ) {
                            self.show_inspector = !self.show_inspector;
                            close = true;
                        }
                        if self.panel_toggle(
                            ui,
                            "Testbench Console",
                            self.show_console,
                            "the Python testbench console",
                            "window.showConsole",
                        ) {
                            self.show_console = !self.show_console;
                            if self.show_console {
                                self.bottom_sel = BottomSel::Console;
                            }
                            close = true;
                        }
                        if self.panel_toggle(
                            ui,
                            "Terminal",
                            self.show_term,
                            "the integrated OS terminal",
                            "",
                        ) {
                            self.show_term = !self.show_term;
                            if self.show_term && self.term.is_empty() {
                                self.new_terminal();
                            } else if self.show_term {
                                self.bottom_sel =
                                    BottomSel::Term(self.term.active.min(self.term.tabs.len() - 1));
                            }
                            close = true;
                        }
                        if self.panel_toggle(
                            ui,
                            "Waveforms",
                            self.show_waves,
                            "the waveform panel",
                            "window.showWaveforms",
                        ) {
                            self.show_waves = !self.show_waves;
                            close = true;
                        }
                        if self.panel_toggle(
                            ui,
                            "Output",
                            self.show_output,
                            "the build/run output panel",
                            "",
                        ) {
                            self.show_output = !self.show_output;
                            close = true;
                        }
                        if self.panel_toggle(
                            ui,
                            "Simulations",
                            self.show_sims,
                            "manage the designs that are simulating at once",
                            "",
                        ) {
                            self.show_sims = !self.show_sims;
                            close = true;
                        }
                        ui.separator();
                        if self.panel_toggle(
                            ui,
                            "Status Bar",
                            self.show_status,
                            "the bar along the bottom of the window",
                            "window.showStatusBar",
                        ) {
                            self.show_status = !self.show_status;
                            close = true;
                        }
                        if close {
                            ui.close();
                        }
                    });
                    // ---- Simulate: this design's own run commands ----
                    // The toolbar icons do the same things; the menu puts the
                    // testbench beside them because they belong together, and
                    // says what each one is measured in.
                    ui.menu_button("Simulate", |ui| {
                        let loaded = self.loaded;
                        if ui
                            .add_enabled_ui(loaded, |ui| {
                                ui.button("Run Testbench").on_hover_text(
                                    "run the Python testbench of the loaded design (the Console's Run, and Ctrl+R, run whichever .py tab is open); when the design has no bench yet, one is written beside it from its top module's template and run",
                                )
                            })
                            .inner
                            .clicked()
                        {
                            self.run_design_testbench();
                            ui.close();
                        }
                        ui.separator();
                        if ui
                            .add_enabled_ui(loaded, |ui| {
                                ui.button(if self.running {
                                    "⏸ Pause Simulation"
                                } else {
                                    "▶ Simulate"
                                })
                                .on_hover_text("run / pause the design at the clock rate in the Inspector (Space)")
                            })
                            .inner
                            .clicked()
                        {
                            self.running = !self.running;
                            ctx.request_repaint();
                            ui.close();
                        }
                        if ui
                            .button("Step")
                            .on_hover_text("advance exactly one full clock cycle (→)")
                            .clicked()
                        {
                            self.step_cycle();
                            ui.close();
                        }
                        if ui
                            .button("Step Half Cycle")
                            .on_hover_text(
                                "advance to the next clock edge only, rising or falling (Shift+→)",
                            )
                            .clicked()
                        {
                            self.step_half_cycle();
                            ui.close();
                        }
                        if ui
                            .button("Run to Time…")
                            .on_hover_text("advance the design to a time, e.g. 2us or 800ns")
                            .clicked()
                        {
                            self.start_run_to_time();
                            ui.close();
                        }
                        if ui
                            .button("Reset")
                            .on_hover_text("put the design back at cycle 0 and clear the waveforms")
                            .clicked()
                        {
                            self.reset_sim();
                            ui.close();
                        }
                        ui.separator();
                        // No rewind: the clock only goes forward here, so a
                        // checkpoint is the only way back to a previous state of
                        // the run. It is worth saying on the button.
                        let ck_at = self
                            .checkpoint
                            .as_ref()
                            .and_then(|d| d.get("time_fs"))
                            .and_then(|v| v.as_i64());
                        if ui
                            .button("Take Checkpoint")
                            .on_hover_text("remember every register, memory cell and driven input, and where the clock stands; this is the only way back — there is no rewind")
                            .clicked()
                        {
                            self.take_checkpoint();
                            ui.close();
                        }
                        let restore_lbl = match ck_at {
                            Some(fs) => format!("  Restore Checkpoint — {}", waves::fmt_t(fs)),
                            None => "  Restore Checkpoint (none taken)".to_string(),
                        };
                        if ui
                            .add_enabled_ui(self.checkpoint.is_some(), |ui| ui.button(restore_lbl))
                            .inner
                            .on_hover_text("put the design back to the checkpoint: values, clock time and cycle count. The waveforms forget what was recorded after it, because that did not happen")
                            .clicked()
                        {
                            self.restore_checkpoint();
                            ui.close();
                        }
                        ui.separator();
                        let waves_lbl = if self.show_waves {
                            "✓ Waveform Viewer"
                        } else {
                            "  Waveform Viewer"
                        };
                        if ui
                            .button(waves_lbl)
                            .on_hover_text("show / hide the waveform panel")
                            .clicked()
                        {
                            self.show_waves = !self.show_waves;
                            self.cfg.set(
                                true,
                                "window.showWaveforms",
                                Some(serde_json::json!(self.show_waves)),
                            );
                            ui.close();
                        }
                    });
                    ui.menu_button("Help", |ui| {
                        if ui.button("About svboard").clicked() {
                            self.help = about::HelpWindow::About;
                            ui.close();
                        }
                        if ui.button("Keyboard & mouse shortcuts").clicked() {
                            self.help = about::HelpWindow::Shortcuts;
                            ui.close();
                        }
                        ui.separator();
                        ui.hyperlink_to(
                            "User guide (README)",
                            format!("{}#readme", about::BUILD.repository),
                        );
                        ui.hyperlink_to(
                            "Report an issue",
                            format!("{}/issues", about::BUILD.repository),
                        );
                        ui.hyperlink_to(
                            "Source & version history",
                            format!("{}/commits", about::BUILD.repository),
                        );
                        ui.separator();
                        if ui.button("Copy build info").clicked() {
                            ctx.copy_text(about::BUILD.report());
                            ui.close();
                        }
                        ui.label(
                            egui::RichText::new(about::BUILD.short())
                                .small()
                                .color(th.dim),
                        );
                    });
                });
            });

        // ---- toolbar ----
        egui::Panel::top("top")
            .frame(fr(th.tab_bar, 8, 4))
            .show_inside(ui, |ui| {
                ui.horizontal(|ui| {
                    let (ic, tip) = if self.running {
                        (Icon::Pause, "Pause (Space)")
                    } else {
                        (Icon::Play, "Run simulation (Space)")
                    };
                    if icon_button(ui, &th, ic, tip, 28.0, Some(th.good)).clicked() {
                        self.running = !self.running;
                        ctx.request_repaint();
                    }
                    if icon_button(
                        ui,
                        &th,
                        Icon::Step,
                        "Step one clock cycle (→)",
                        28.0,
                        Some(th.info),
                    )
                    .clicked()
                    {
                        self.step_cycle();
                    }
                    if icon_button(
                        ui,
                        &th,
                        Icon::StepHalf,
                        "Step half a clock cycle — one edge (Shift+→)",
                        28.0,
                        Some(th.info),
                    )
                    .clicked()
                    {
                        self.step_half_cycle();
                    }
                    // A reset pin the design names is driven the way the name says and
                    // held for a configured number of cycles, which is the sequence a
                    // board performs at power-up. Right-click says what was found and
                    // offers the plain reset, the hold, the release and the cycle count.
                    let pins = if self.loaded {
                        self.sim.reset_pins()
                    } else {
                        Vec::new()
                    };
                    let hold = self.cfg.merged.reset_hold_cycles;
                    let tip = if pins.is_empty() {
                        "Reset the design".to_string()
                    } else {
                        format!(
                            "Reset the design, holding {} for {hold} cycle(s) \u{b7} right-click: options",
                            pin_list(&pins)
                        )
                    };
                    let r = icon_button(ui, &th, Icon::Reset, &tip, 28.0, Some(th.warn));
                    let mut act: Option<ResetAct> = None;
                    if r.clicked() {
                        act = Some(reset_click(&pins));
                    }
                    r.context_menu(|ui| {
                        if let Some(a) = self.reset_menu(ui, &pins, &th) {
                            act = Some(a);
                        }
                    });
                    if let Some(a) = act {
                        self.apply_reset(a);
                    }
                    if icon_button(ui, &th, Icon::Reload, "Reload design from disk", 28.0, None)
                        .clicked()
                    {
                        if let Some(f) = self.files.first().cloned() {
                            self.src_cache.clear();
                            self.load_file(&f);
                        }
                    }
                    // one-click FPGA compile / deploy for the selected board
                    let flow_running = self.flow.as_ref().is_some_and(|f| f.is_running());
                    let bcol = if self.board.is_some() && !flow_running {
                        th.good
                    } else {
                        th.dim
                    };
                    if icon_button(
                        ui,
                        &th,
                        Icon::Build,
                        "Compile design for the selected board",
                        28.0,
                        Some(bcol),
                    )
                    .clicked()
                    {
                        self.board_run("build");
                    }
                    if icon_button(
                        ui,
                        &th,
                        Icon::Upload,
                        "Program the selected board",
                        28.0,
                        Some(bcol),
                    )
                    .clicked()
                    {
                        self.board_run("deploy");
                    }
                    if flow_running {
                        let lbl = self
                            .flow
                            .as_ref()
                            .map(|f| f.label().to_string())
                            .unwrap_or_default();
                        let el = self.flow.as_ref().map(|f| f.elapsed()).unwrap_or(0.0);
                        ui.label(
                            egui::RichText::new(format!("{lbl} running… {el:.0}s")).color(th.info),
                        );
                        if icon_button(ui, &th, Icon::Stop, "Stop board job", 28.0, Some(th.bad))
                            .clicked()
                        {
                            self.board_stop();
                        }
                    }
                    ui.separator();
                    ui.label(egui::RichText::new("Clock").color(th.dim));
                    ui.add(
                        egui::Slider::new(&mut self.rate_mhz, 0.001..=500.0)
                            .logarithmic(true)
                            .suffix(" MHz"),
                    );
                    ui.label(
                        egui::RichText::new(format!("{:.1} ns", 1000.0 / self.rate_mhz))
                            .color(th.dim),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if self.loaded {
                            ui.label(
                                egui::RichText::new(format!("t = {:.1} ns", self.sim.time_ns()))
                                    .monospace(),
                            );
                        }
                        ui.label(
                            egui::RichText::new(format!("cycle {}", self.sim.cycles)).monospace(),
                        );
                    });
                });
                ui.horizontal(|ui| {
                    let chain = self.path_chain.clone();
                    for (i, s) in chain.iter().enumerate() {
                        if i > 0 {
                            ui.label(egui::RichText::new("›").color(th.dim));
                        }
                        let name = self.sim.scopes[*s].name.clone();
                        let cur = self.focus == *s;
                        let t = egui::RichText::new(name).color(if cur { th.text } else { th.dim });
                        if ui
                            .add(
                                egui::Button::new(t)
                                    .fill(Color32::TRANSPARENT)
                                    .stroke(Stroke::NONE),
                            )
                            .clicked()
                        {
                            self.set_chain(*s);
                            self.zoom_to(*s);
                        }
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if icon_button(
                            ui,
                            &th,
                            Icon::Export,
                            "Export circuit as SVG / PNG",
                            24.0,
                            None,
                        )
                        .clicked()
                        {
                            self.export_dialog();
                        }
                        if icon_button(
                            ui,
                            &th,
                            Icon::Sliders,
                            "Layout spacing & settings",
                            24.0,
                            None,
                        )
                        .clicked()
                        {
                            self.settings_open = !self.settings_open;
                        }
                        if icon_button(ui, &th, Icon::ZoomOut, "Zoom out", 24.0, None).clicked() {
                            self.zoom = (self.zoom / 1.25).max(0.08);
                        }
                        if icon_button(ui, &th, Icon::ZoomIn, "Zoom in", 24.0, None).clicked() {
                            self.zoom = (self.zoom * 1.25).min(4.0);
                        }
                        if icon_button(ui, &th, Icon::Fit, "Fit design to view", 24.0, None)
                            .clicked()
                        {
                            self.fit_view();
                        }
                    });
                });
            });

        // ---- status bar ----
        if self.show_status {
            egui::Panel::bottom("status")
                .frame(fr(th.accent, 10, 2))
                .show_inside(ui, |ui| {
                    ui.horizontal(|ui| {
                        let white = Color32::WHITE;
                        ui.add(
                            egui::Label::new(egui::RichText::new(&self.status).color(white).size(12.0))
                                .truncate(),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(
                                egui::RichText::new(if th.light { "Light+" } else { "Dark+" })
                                    .color(white)
                                    .size(12.0),
                            );
                            if self.center.shows_source() {
                                if let Some(t) = &self.active_tab {
                                    let lang = match editor::lang_of(t) {
                                        editor::Lang::Python => "Python",
                                        editor::Lang::Verilog => "SystemVerilog",
                                        editor::Lang::Plain => "Plain Text",
                                    };
                                    ui.label(egui::RichText::new(lang).color(white).size(12.0));
                                    if let Some(l) = self.root.find_leaf(self.active_pane) {
                                        let (lc, c) = l.editor.caret;
                                        let sel = if l.editor.selected_chars > 0 {
                                            format!(" ({} selected)", l.editor.selected_chars)
                                        } else {
                                            String::new()
                                        };
                                        ui.label(
                                            egui::RichText::new(format!("Ln {lc}, Col {c}{sel}"))
                                                .color(white)
                                                .size(12.0),
                                        );
                                    }
                                }
                            }
                            // Syntax problems in the buffer on screen: the editor
                            // squiggles the lines and ticks the overview rail, this
                            // counts them and lists them on hover. When the language
                            // has no parser it says so plainly — no mark does not
                            // mean no error, it means nothing looked.
                            let cur = self
                                .root
                                .find_leaf(self.active_pane)
                                .and_then(|l| l.active_tab.clone());
                            let diags: Vec<&diag::Diag> = cur
                                .as_deref()
                                .and_then(|p| self.diag_cache.get(p))
                                .map(|(_, _, d)| d.iter().collect())
                                .unwrap_or_default();
                            if !diags.is_empty() {
                                ui.label(
                                    egui::RichText::new(format!("\u{2715} {} syntax", diags.len()))
                                        .color(self.th.bad)
                                        .size(12.0),
                                )
                                .on_hover_ui(|ui| {
                                    for d in diags.iter().take(10) {
                                        ui.label(format!("line {}: {}", d.line, d.msg));
                                    }
                                    if diags.len() > 10 {
                                        ui.label(format!("\u{2026} +{} more", diags.len() - 10));
                                    }
                                });
                            } else if cur
                                .as_deref()
                                .is_some_and(|p| diag::checker(editor::lang_of(p)).is_none())
                            {
                                ui.label(
                                    egui::RichText::new("syntax not checked")
                                        .color(self.th.dim)
                                        .size(12.0),
                                )
                                .on_hover_text(format!(
                                    "svboard reports syntax problems for {}; this file's language has no parser here, so a clean file and an unchecked one look the same",
                                    diag::supported().join(", ")
                                ));
                            }
                            if let Some(b) = &self.board {
                                ui.label(
                                    egui::RichText::new(format!("board: {}", b.id))
                                        .color(white)
                                        .size(12.0),
                                );
                            }
                            let notes = ui.label(
                                egui::RichText::new(format!("\u{26a0} {}", self.sim.warnings.len()))
                                    .color(white)
                                    .size(12.0),
                            );
                            // the count is where the note is noticed, so it is also
                            // the shortest way to the list of them
                            if notes.on_hover_text("elaboration notes & warnings: click to read").clicked()
                            {
                                self.warnings_open = !self.warnings_open;
                            }
                            if let Some(ok) = self.last_run_ok {
                                ui.label(
                                    egui::RichText::new(if ok {
                                        "✔ testbench passed"
                                    } else {
                                        "✘ testbench failed"
                                    })
                                    .color(white)
                                    .size(12.0),
                                );
                            }
                        });
                    });
                });
        }

        // drag & drop a file or folder to open it
        let dropped: Vec<std::path::PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .collect()
        });
        if let Some(p) = dropped.first() {
            if p.is_dir() {
                self.open_workspace(p, true);
            } else {
                self.open_design_path(p);
            }
        }

        // ---- activity bar ----
        egui::Panel::left("activity")
            .frame(fr(th.activity, 0, 0))
            .resizable(false)
            .exact_size(44.0)
            .show_inside(ui, |ui| {
                ui.spacing_mut().item_spacing = Vec2::ZERO;
                ui.add_space(4.0);
                let files_on = self.show_browser && self.side_view == SideView::Files;
                if activity_button(ui, &th, Icon::Files, "Explorer", files_on, 0).clicked() {
                    self.show_browser = !files_on;
                    self.side_view = SideView::Files;
                    self.cfg.set(
                        true,
                        "window.showExplorer",
                        Some(serde_json::json!(self.show_browser)),
                    );
                }
                let search_on = self.show_browser && self.side_view == SideView::Search;
                if activity_button(
                    ui,
                    &th,
                    Icon::Search,
                    "Search in files  (Ctrl+Shift+F)",
                    search_on,
                    self.search_report.total,
                )
                .clicked()
                {
                    self.show_browser = !search_on;
                    self.side_view = SideView::Search;
                    self.search_focus = !search_on;
                    self.cfg.set(
                        true,
                        "window.showExplorer",
                        Some(serde_json::json!(self.show_browser)),
                    );
                }
                if activity_button(ui, &th, Icon::Wave, "Waveforms", self.show_waves, 0).clicked() {
                    self.show_waves = !self.show_waves;
                    self.cfg.set(
                        true,
                        "window.showWaveforms",
                        Some(serde_json::json!(self.show_waves)),
                    );
                }
                if activity_button(ui, &th, Icon::Sliders, "Inspector", self.show_inspector, 0)
                    .clicked()
                {
                    self.show_inspector = !self.show_inspector;
                    self.cfg.set(
                        true,
                        "window.showInspector",
                        Some(serde_json::json!(self.show_inspector)),
                    );
                }
                if activity_button(
                    ui,
                    &th,
                    Icon::Terminal,
                    "Testbench console",
                    self.show_console,
                    0,
                )
                .clicked()
                {
                    self.show_console = !self.show_console;
                    if self.show_console {
                        self.bottom_sel = BottomSel::Console;
                    }
                }
                if activity_button(
                    ui,
                    &th,
                    Icon::Console,
                    "Terminal (Ctrl+`)",
                    self.show_term,
                    0,
                )
                .clicked()
                {
                    self.show_term = !self.show_term;
                    if self.show_term && self.term.is_empty() {
                        self.new_terminal();
                    } else if self.show_term {
                        self.bottom_sel =
                            BottomSel::Term(self.term.active.min(self.term.tabs.len() - 1));
                    }
                }
                if activity_button(
                    ui,
                    &th,
                    Icon::Warn,
                    "Elaboration warnings",
                    self.warnings_open,
                    self.sim.warnings.len(),
                )
                .clicked()
                {
                    self.warnings_open = !self.warnings_open;
                }
                if activity_button(
                    ui,
                    &th,
                    Icon::Chip,
                    "FPGA board: one-click build/deploy + I/O simulator",
                    self.show_board,
                    0,
                )
                .clicked()
                {
                    self.show_board = !self.show_board;
                    self.cfg.set(
                        true,
                        "window.showBoard",
                        Some(serde_json::json!(self.show_board)),
                    );
                }
                if activity_button(
                    ui,
                    &th,
                    Icon::Puzzle,
                    "Extensions (custom editors, services)",
                    self.show_extensions,
                    0,
                )
                .clicked()
                {
                    self.show_extensions = !self.show_extensions;
                }
                ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                    ui.add_space(4.0);
                    if activity_button(
                        ui,
                        &th,
                        Icon::Gear,
                        "Settings (Ctrl+,)",
                        self.settings_open,
                        0,
                    )
                    .clicked()
                    {
                        self.settings_open = !self.settings_open;
                        self.settings_json_tab = false;
                    }
                    let (ic, tip) = if th.light {
                        (Icon::Moon, "Switch to dark theme")
                    } else {
                        (Icon::Sun, "Switch to light theme")
                    };
                    if activity_button(ui, &th, ic, tip, false, 0).clicked() {
                        self.set_theme(!th.light, &ctx);
                    }
                });
            });

        // ---- explorer ----
        if self.show_browser {
            egui::Panel::left("proj")
                .frame(fr(th.sidebar, 8, 6).stroke(Stroke::new(1.0, th.border)))
                // wide enough for the tree controls (search, collapse, expand)
                // beside a file name, and room to drag for the names themselves
                .default_size(286.0)
                .size_range(170.0..=460.0)
                .show_inside(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.add_space(4.0);
                        let title = match self.side_view {
                            SideView::Files => "EXPLORER",
                            SideView::Search => "SEARCH",
                        };
                        ui.label(egui::RichText::new(title).size(11.0).strong().color(th.dim));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if icon_button(ui, &th, Icon::Close, "Hide Explorer", 20.0, None)
                                .clicked()
                            {
                                self.show_browser = false;
                                self.cfg.set(
                                    true,
                                    "window.showExplorer",
                                    Some(serde_json::json!(false)),
                                );
                            }
                            // one dock, two views of it — the tree and the search, the way
                            // VS Code shares its side bar between them
                            let search_on = self.side_view == SideView::Search;
                            if icon_button(
                                ui,
                                &th,
                                Icon::Search,
                                "Search in files  (Ctrl+Shift+F)",
                                20.0,
                                Some(if search_on { th.accent } else { th.dim }),
                            )
                            .clicked()
                            {
                                self.side_view = if search_on {
                                    SideView::Files
                                } else {
                                    SideView::Search
                                };
                                self.search_focus = !search_on;
                            }
                            if icon_button(
                                ui,
                                &th,
                                Icon::Files,
                                "Explorer — the project's files",
                                20.0,
                                Some(if search_on { th.dim } else { th.accent }),
                            )
                            .clicked()
                            {
                                self.side_view = SideView::Files;
                            }
                        });
                    });
                    ui.add_space(2.0);
                    match self.side_view {
                        SideView::Files => self.file_browser(ui, &ctx),
                        SideView::Search => self.search_panel(ui, &ctx),
                    }
                });
        }

        // ---- the bottom dock: the testbench console and the shells, as tabs --
        // One panel, not two stacked ones. A testbench and the shell that ran it belong
        // together, and a dock with tabs keeps one header, one drag handle and one
        // height to fight over.
        if self.show_console || self.show_term {
            egui::Panel::bottom("bottomdock")
                .frame(fr(th.editor, 8, 4).stroke(Stroke::new(1.0, th.border)))
                .resizable(true)
                .default_size(190.0)
                .show_inside(ui, |ui| self.bottom_dock(ui, &ctx, &th));
        }

        // ---- Output panel (project iverilog build/run) --------------------
        // A tabbed bottom panel that mirrors the terminal panel's structure
        // (header + tab strip + colored log lines), reusing the same pytb::Kind
        // coloring as the python console. "Build" shows iverilog output, "Run"
        // shows vvp output.
        if self.show_output {
            egui::Panel::bottom("output")
                .frame(fr(th.editor, 8, 4).stroke(Stroke::new(1.0, th.border)))
                .resizable(true)
                .default_size(180.0)
                .show_inside(ui, |ui| {
                    let running = self.svrun.as_ref().is_some_and(|r| r.is_running());
                    ui.horizontal(|ui| {
                        header(ui, &th, "OUTPUT");
                        // actions on the right (VS Code-like: build/run/clear/close)
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if icon_button(ui, &th, Icon::Close, "Hide Output", 22.0, None)
                                .clicked()
                            {
                                self.show_output = false;
                            }
                            if icon_button(ui, &th, Icon::Trash, "Clear output", 22.0, None)
                                .clicked()
                            {
                                self.sv_out_build.clear();
                                self.sv_out_run.clear();
                            }
                            if running {
                                if icon_button(ui, &th, Icon::Stop, "Stop job", 22.0, Some(th.bad))
                                    .clicked()
                                {
                                    self.stop_sv();
                                }
                            } else {
                                if icon_button(
                                    ui,
                                    &th,
                                    Icon::Build,
                                    "Build & Run (Ctrl+B)",
                                    22.0,
                                    Some(th.good),
                                )
                                .clicked()
                                {
                                    self.sv_build_run();
                                }
                                if icon_button(
                                    ui,
                                    &th,
                                    Icon::Play,
                                    "Run (Ctrl+F5)",
                                    22.0,
                                    Some(th.good),
                                )
                                .clicked()
                                {
                                    self.sv_run();
                                }
                                if icon_button(
                                    ui,
                                    &th,
                                    Icon::Build,
                                    "Build (Ctrl+Shift+B)",
                                    22.0,
                                    Some(th.info),
                                )
                                .clicked()
                                {
                                    self.sv_build();
                                }
                            }
                        });
                        // Build / Run tabs
                        let build = self.sv_active == "Build";
                        let (rb, _) = theme::tab(ui, &th, Icon::Build, None, "Build", build, false);
                        if rb.clicked() {
                            self.sv_active = "Build".to_string();
                        }
                        let run_tab = self.sv_active == "Run";
                        let (rr, _) = theme::tab(ui, &th, Icon::Play, None, "Run", run_tab, false);
                        if rr.clicked() {
                            self.sv_active = "Run".to_string();
                        }
                        ui.separator();
                        // status badge: which job phase, running or last result
                        match &self.svrun {
                            Some(r) if r.is_running() => {
                                ui.label(
                                    egui::RichText::new("● running").size(11.0).color(th.info),
                                );
                            }
                            Some(r) => match r.ok() {
                                Some(true) => {
                                    ui.label(egui::RichText::new("✔ ok").size(11.0).color(th.good));
                                }
                                Some(false) => {
                                    ui.label(
                                        egui::RichText::new("✘ failed").size(11.0).color(th.bad),
                                    );
                                }
                                None => {}
                            },
                            None => {
                                if ui.button("Build").clicked() {
                                    self.sv_build();
                                }
                            }
                        }
                    });
                    ui.separator();
                    let lines: &Vec<(pytb::Kind, String)> = if self.sv_active == "Run" {
                        &self.sv_out_run
                    } else {
                        &self.sv_out_build
                    };
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .stick_to_bottom(true)
                        .show(ui, |ui| {
                            if lines.is_empty() {
                                ui.label(
                                    egui::RichText::new(if self.sv_active == "Run" {
                                        "no run output yet — build first (Ctrl+B)"
                                    } else {
                                        "no build output yet — press Build (Ctrl+Shift+B)"
                                    })
                                    .italics()
                                    .color(th.dim),
                                );
                            }
                            for (k, t) in lines {
                                let col = match k {
                                    pytb::Kind::Out => th.text,
                                    pytb::Kind::Err | pytb::Kind::Bad => th.bad,
                                    pytb::Kind::Info => th.info,
                                    pytb::Kind::Good => th.good,
                                };
                                ui.label(egui::RichText::new(t).monospace().color(col));
                            }
                        });
                });
        }

        // ---- waveform panel (drag its top edge to resize; `detach` sends the
        // same panel — header, tools, keys and all — into a window of its own) ----
        if self.show_waves && !self.waves_detached {
            egui::Panel::bottom("waves")
                .frame(fr(th.editor, 8, 4).stroke(Stroke::new(1.0, th.border)))
                .resizable(true)
                .default_size(180.0)
                .size_range(60.0..=900.0)
                .show_inside(ui, |ui| self.waves_panel_body(ui));
        }
        if self.show_waves && self.waves_detached {
            let b = egui::ViewportBuilder::default()
                .with_title("Waveforms")
                .with_inner_size([860.0, 320.0])
                .with_min_inner_size([360.0, 160.0]);
            let dock_back = ctx.show_viewport_immediate(
                egui::ViewportId::from_hash_of("svboard.waveforms"),
                b,
                |ui, _class| {
                    let closed = ui.input(|i| i.viewport().close_requested());
                    self.waves_panel_body(ui);
                    // watching traces and stepping the clock are one job: the keys
                    // belong to whichever window the reader is working in.
                    self.clock_hotkeys(ui.ctx());
                    closed
                },
            );
            if dock_back {
                // the window frame's close sends the panel back to the bottom dock;
                // hiding a panel altogether stays the header's own ✕
                self.waves_detached = false;
                self.save_session();
            }
        }

        // ---- the row-label editor, opened from a row's menu ----
        if let Some(ti) = self.wave_alias_for {
            let real = self.watches.get(ti).map(|w| w.name.clone());
            if real.is_none() {
                // the row went away (removed, or a design was reloaded) while the
                // box was open: close it rather than label a row that is not there
                self.wave_alias_for = None;
            } else if let Some(real) = real {
                let mut open = true;
                egui::Window::new("Shorten this row's label")
                    .id(egui::Id::new(("wave-alias", ti)))
                    .open(&mut open)
                    .collapsible(false)
                    .resizable(false)
                    .show(&ctx, |ui| {
                        ui.label(egui::RichText::new(real).small().monospace().color(th.dim));
                        let re = ui.add_sized(
                            [230.0, 20.0],
                            egui::TextEdit::singleline(&mut self.wave_alias_buf)
                                .hint_text("awaddr")
                                .desired_width(230.0),
                        );
                        let enter =
                            re.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        ui.horizontal(|ui| {
                            if ui.button("apply").clicked() || enter {
                                let a = self.wave_alias_buf.clone();
                                self.set_row_alias(ti, Some(&a));
                                self.wave_alias_for = None;
                            }
                            if ui.button("clear").clicked() {
                                self.set_row_alias(ti, None);
                                self.wave_alias_for = None;
                            }
                            if ui.button("cancel").clicked() {
                                self.wave_alias_for = None;
                            }
                        });
                        ui.label(
                            egui::RichText::new(
                                "The gutter shows this instead of the truncated path. Hover, \n\
                                 copy and a VCD export still use the signal's real name.",
                            )
                            .small()
                            .color(th.dim),
                        );
                    });
                if !open {
                    self.wave_alias_for = None;
                }
            }
        }

        // ---- FPGA board panel (rightmost) ----
        if self.show_board {
            egui::Panel::right("board")
                .frame(fr(th.sidebar, 8, 6).stroke(Stroke::new(1.0, th.border)))
                .default_size(300.0)
                .size_range(230.0..=440.0)
                .show_inside(ui, |ui| {
                    header(ui, &th, "FPGA BOARD");
                    self.board_panel(ui);
                });
        }

        // ---- inspector ----
        if self.show_inspector {
            egui::Panel::right("insp")
                .frame(fr(th.sidebar, 8, 6).stroke(Stroke::new(1.0, th.border)))
                .default_size(300.0)
                .size_range(200.0..=1800.0)
                .show_inside(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.add_space(4.0);
                        ui.label(
                            egui::RichText::new("INSPECTOR")
                                .size(11.0)
                                .strong()
                                .color(th.dim),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if icon_button(ui, &th, Icon::Close, "Hide Inspector", 20.0, None)
                                .clicked()
                            {
                                self.show_inspector = false;
                                self.cfg.set(
                                    true,
                                    "window.showInspector",
                                    Some(serde_json::json!(false)),
                                );
                            }
                        });
                    });
                    ui.add_space(2.0);
                    self.inspector(ui);
                });
        }

        // ---- central area: action strip + pane tree / board ----
        egui::CentralPanel::default()
            .frame(fr(th.editor, 0, 0))
            .show_inside(ui, |ui| {
                if self.center.shows_source() || !self.open_files.is_empty() {
                    egui::Frame::new().fill(th.tab_bar).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.spacing_mut().item_spacing = Vec2::ZERO;
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new("").small());
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.spacing_mut().item_spacing = Vec2::new(2.0, 0.0);
                                    let center = self.center;
                                    let src = center.shows_source();
                                    let both = center == Center::Both;
                                    if src {
                                        // split the focused pane (VS Code Ctrl+\ variants)
                                        if icon_button(
                                            ui,
                                            &th,
                                            Icon::SplitCols,
                                            "Split right  (Ctrl+\\)",
                                            26.0,
                                            Some(th.dim),
                                        )
                                        .clicked()
                                        {
                                            self.split_active(SplitDir::Columns);
                                        }
                                        if icon_button(
                                            ui,
                                            &th,
                                            Icon::SplitRows,
                                            "Split down  (Ctrl+Alt+\\)",
                                            26.0,
                                            Some(th.dim),
                                        )
                                        .clicked()
                                        {
                                            self.split_active(SplitDir::Rows);
                                        }
                                    }
                                    if icon_button(
                                        ui,
                                        &th,
                                        Icon::Code,
                                        "Source editor only",
                                        26.0,
                                        Some(if center == Center::Source {
                                            th.accent
                                        } else {
                                            th.dim
                                        }),
                                    )
                                    .clicked()
                                    {
                                        self.center = Center::Source;
                                    }
                                    // the two views together: the edit and the render it
                                    // produces, both on screen, divider draggable
                                    let side = if self.board_right { "right" } else { "below" };
                                    if icon_button(
                                        ui,
                                        &th,
                                        Icon::CodeBoard,
                                        if both {
                                            "Close the split: code and circuit board"
                                        } else {
                                            "Code beside the circuit board (board on the right; Alt+B)"
                                        },
                                        26.0,
                                        Some(if both { th.accent } else { th.dim }),
                                    )
                                    .on_hover_text(format!(
                                        "Alt+B toggles it; the divider drags, and the board goes {side}"
                                    ))
                                    .clicked()
                                    {
                                        self.toggle_split_view();
                                    }
                                    if icon_button(
                                        ui,
                                        &th,
                                        Icon::Board,
                                        "Circuit board only",
                                        26.0,
                                        Some(if center == Center::Board {
                                            th.accent
                                        } else {
                                            th.dim
                                        }),
                                    )
                                    .clicked()
                                    {
                                        self.center = Center::Board;
                                    }
                                    if src {
                                        let t = self.active_tab.clone().unwrap_or_default();
                                        if icon_button(
                                            ui,
                                            &th,
                                            Icon::Save,
                                            "Save (Ctrl+S)",
                                            26.0,
                                            Some(if self.dirty.contains(&t) {
                                                th.text
                                            } else {
                                                th.dim
                                            }),
                                        )
                                        .clicked()
                                        {
                                            self.save_file(&t);
                                        }
                                        if t.ends_with(".py") {
                                            if self.script_running() {
                                                if icon_button(
                                                    ui,
                                                    &th,
                                                    Icon::Stop,
                                                    "Stop script",
                                                    26.0,
                                                    Some(th.bad),
                                                )
                                                .clicked()
                                                {
                                                    self.stop_script();
                                                }
                                            } else if icon_button(
                                                ui,
                                                &th,
                                                Icon::Play,
                                                "Run script (Ctrl+R)",
                                                26.0,
                                                Some(th.good),
                                            )
                                            .clicked()
                                            {
                                                self.run_script(&t);
                                            }
                                        } else if icon_button(
                                            ui,
                                            &th,
                                            Icon::Reload,
                                            "Load this file as the design",
                                            26.0,
                                            Some(th.good),
                                        )
                                        .clicked()
                                        {
                                            self.load_active_tab();
                                        }
                                    }
                                },
                            );
                        });
                    });
                    let y = ui.cursor().min.y;
                    ui.painter().line_segment(
                        [
                            Pos2::new(ui.min_rect().min.x, y),
                            Pos2::new(ui.max_rect().max.x, y),
                        ],
                        Stroke::new(1.0, th.border),
                    );
                }

                self.center_view(ui, &ctx);
            });

        self.gate_detail_window(&ctx);

        match self.help {
            about::HelpWindow::About => {
                let logo = self
                    .logo
                    .get_or_insert_with(|| {
                        let img = egui::ColorImage::from_rgba_unmultiplied(
                            [256, 256],
                            include_bytes!("../assets/icon.rgba"),
                        );
                        ctx.load_texture("svboard-logo", img, egui::TextureOptions::LINEAR)
                    })
                    .clone();
                if !about::about_window(&ctx, &logo, th.info, th.dim) {
                    self.help = about::HelpWindow::None;
                }
            }
            about::HelpWindow::Shortcuts => {
                if !about::shortcuts_window(&ctx, th.dim) {
                    self.help = about::HelpWindow::None;
                }
            }
            about::HelpWindow::None => {}
        }

        if self.settings_open {
            self.settings_window(&ctx, th);
        }

        if self.show_extensions {
            let mut eopen = true;
            egui::Window::new("Extensions")
                .open(&mut eopen)
                .resizable(true)
                .default_pos([160.0, 110.0])
                .default_size([620.0, 360.0])
                .show(&ctx, |ui| {
                    ui.label(
                        "Enable/disable installed extensions here. A manifest can reconfigure any\n\
                         extension: ~/.config/svboard/extensions/<id>/extension.json (user) or\n\
                         <root>/.svboard/extensions/<id>/extension.json (workspace).\n\
                         Keys: id, name, description, selector (glob), enabled, icon_color.",
                    );
                    ui.separator();
                    self.ext.panel(ui, &th);
                });
            if !eopen {
                self.show_extensions = false;
            }
        }

        if self.show_sims {
            self.sims_window(&ctx);
        }
        if self.edit_modal.is_some() {
            self.edit_modal_window(&ctx);
        }

        if self.warnings_open {
            self.notes_window(&ctx);
        }
        self.run_to_window(&ctx);

        // A second shell, VS Code's Ctrl+Shift+` — asked for before the plain
        // Ctrl+`, so the toggle cannot swallow the chord that means "another one".
        if !self.term_focused
            && ctx.input_mut(|i| {
                i.consume_key(
                    egui::Modifiers::CTRL | egui::Modifiers::SHIFT,
                    egui::Key::Backtick,
                )
            })
        {
            self.new_terminal();
        }

        // Terminal toggle: Ctrl+` (only when the terminal itself isn't focused,
        // so a focused terminal sends the backtick to the shell instead).
        if !self.term_focused
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, egui::Key::Backtick))
        {
            self.show_term = !self.show_term;
            if self.show_term && self.term.is_empty() {
                self.new_terminal();
            } else if self.show_term {
                self.bottom_sel = BottomSel::Term(self.term.active.min(self.term.tabs.len() - 1));
            }
        }

        // Search: VS Code's Ctrl+Shift+F. A selection in the editor goes into the box,
        // so a word already highlighted is a search rather than a retyping job.
        if ctx.input_mut(|i| {
            i.consume_key(
                egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                egui::Key::F,
            )
        }) {
            self.open_search_from_selection(&ctx);
        }

        // Pane splitting / group focus: VS Code Ctrl+\ and Ctrl+1/2/3.
        let (split_cols, split_rows, flip_board, split_board, focus_group) = ctx.input_mut(|i| {
            let cols = i.consume_key(egui::Modifiers::COMMAND, egui::Key::Backslash);
            let rows = i.consume_key(
                egui::Modifiers::ALT | egui::Modifiers::COMMAND,
                egui::Key::Backslash,
            );
            // Alt+B: the code and its circuit board in one window. The flip is
            // checked first so Shift is not swallowed by the plain toggle.
            let flip = i.consume_key(egui::Modifiers::ALT | egui::Modifiers::SHIFT, egui::Key::B);
            let split_board = i.consume_key(egui::Modifiers::ALT, egui::Key::B);
            let fg = if i.consume_key(egui::Modifiers::COMMAND, egui::Key::Num1) {
                1
            } else if i.consume_key(egui::Modifiers::COMMAND, egui::Key::Num2) {
                2
            } else if i.consume_key(egui::Modifiers::COMMAND, egui::Key::Num3) {
                3
            } else if i.consume_key(egui::Modifiers::COMMAND, egui::Key::Num4) {
                4
            } else {
                0
            };
            (cols, rows, flip, split_board, fg)
        });
        if split_cols {
            self.center_on_code();
            self.split_active(SplitDir::Columns);
        }
        if split_rows {
            self.center_on_code();
            self.split_active(SplitDir::Rows);
        }
        if flip_board {
            self.flip_board_side();
        }
        if split_board {
            self.toggle_split_view();
        }
        if focus_group != 0 {
            self.focus_group(focus_group);
        }

        // Explorer browsing by keyboard: Alt+Up one level (the tree follows, even
        // above the project folder), Alt+Down back to the project folder. The
        // editor owns these two keys when it has the keyboard — Alt+Up/Down is
        // "move line" there — and its pass consumes them before this pump runs, so
        // the gate is only for the case where nothing has focus at all.
        let (tree_up, tree_home) =
            if self.project_root.is_some() && ctx.memory(|m| m.focused().is_none()) {
                ctx.input_mut(|i| {
                    (
                        i.consume_key(egui::Modifiers::ALT, egui::Key::ArrowUp),
                        i.consume_key(egui::Modifiers::ALT, egui::Key::ArrowDown),
                    )
                })
            } else {
                (false, false)
            };
        if tree_up {
            self.tree_up();
        }
        if tree_home {
            self.tree_to_project();
        }

        let (save, run, prefs) = ctx.input(|i| {
            (
                i.modifiers.command && i.key_pressed(egui::Key::S),
                i.modifiers.command && i.key_pressed(egui::Key::R),
                i.modifiers.command && i.key_pressed(egui::Key::Comma),
            )
        });
        if prefs {
            self.settings_open = !self.settings_open;
            self.settings_json_tab = false;
        }
        if save {
            self.save_all();
        }
        if run {
            if let Some(t) = self.active_tab.clone().filter(|t| t.ends_with(".py")) {
                self.run_script(&t);
            }
        }
        // ---- iverilog build/run shortcuts (project-local simulation flow) ----
        // Ctrl+B = Build & Run, Ctrl+Shift+B = Build only, Ctrl+F5 = Run only.
        {
            let (br, b, r) = ctx.input_mut(|i| {
                (
                    i.consume_key(egui::Modifiers::COMMAND, egui::Key::B),
                    i.consume_key(
                        egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                        egui::Key::B,
                    ),
                    i.consume_key(egui::Modifiers::COMMAND, egui::Key::F5),
                )
            });
            if b {
                self.sv_build();
            } else if br {
                self.sv_build_run();
            } else if r {
                self.sv_run();
            }
        }
        // ---- board I/O hotkeys ----
        // A key bound in the Board panel drives that resource from anywhere:
        // pushbuttons press while the key is held (released on key-up);
        // switches/LEDs/GPIO toggle on each press. While assigning a hotkey
        // the next Key event is captured (Esc cancels) and never reaches the
        // design or the clock controls.
        if let Some(name) = self.io_hotkey_assign.clone() {
            let mut assigned: Option<egui::Key> = None;
            ctx.input_mut(|i| {
                i.events.retain(|ev| {
                    if let egui::Event::Key {
                        key, pressed: true, ..
                    } = ev
                    {
                        if *key != egui::Key::Escape {
                            assigned = Some(*key);
                        }
                        false
                    } else {
                        true
                    }
                });
            });
            if let Some(k) = assigned {
                self.io_hotkeys.retain(|(n, _)| n != &name);
                self.io_hotkeys.push((name.clone(), k));
                self.io_hotkey_assign = None;
                // if the key is still physically held after binding, mark it
                // already-down so binding doesn't count as pressing the input
                if ctx.input(|i| i.key_down(k)) {
                    self.io_hotkey_down.push(name);
                }
            } else if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                self.io_hotkey_assign = None;
            }
        } else if self.loaded && !self.board_maps.is_empty() {
            let hks = self.io_hotkeys.clone();
            let down_now: Vec<(String, egui::Key, bool)> = ctx.input(|i| {
                hks.iter()
                    .map(|(n, k)| (n.clone(), *k, i.key_down(*k)))
                    .collect()
            });
            for (name, _key, down) in down_now.iter() {
                let was_down = self.io_hotkey_down.iter().any(|n| n == name);
                if *down && !was_down {
                    // press edge
                    let rows: Vec<board::PortMap> = self
                        .board_maps
                        .iter()
                        .filter(|m| m.res.name == *name)
                        .cloned()
                        .collect();
                    for m in rows {
                        let kind = m.res.kind.clone();
                        let al = m.res.active_low;
                        if kind == "button" {
                            self.set_map(&m, if al { 0 } else { 1 });
                        } else if let Some(l) = board::loc_of(&self.sim, &m) {
                            let high = self.sim.read(&l).top();
                            self.set_map(&m, if high { 0 } else { 1 });
                        }
                    }
                } else if !down && was_down {
                    // release edge: buttons spring back to idle
                    let rows: Vec<board::PortMap> = self
                        .board_maps
                        .iter()
                        .filter(|m| m.res.name == *name)
                        .cloned()
                        .collect();
                    for m in rows {
                        if m.res.kind == "button" {
                            self.set_map(&m, if m.res.active_low { 1 } else { 0 });
                        }
                    }
                }
            }
            // remember which hotkeys are currently held for edge detection
            self.io_hotkey_down = down_now
                .iter()
                .filter(|(_, _, d)| *d)
                .map(|(n, _, _)| n.clone())
                .collect();
        }

        self.clock_hotkeys(&ctx);
    }
}

impl App {
    fn open_gate_detail(&mut self, sid: usize, node: usize) {
        let Some(net) = self.lay.gates.get(&sid) else {
            self.status = "Cannot open summary: schematic no longer exists".into();
            return;
        };
        let Some(detail) = gates::summary_detail(net, node) else {
            self.status = "Cannot open summary: detailed logic is unavailable".into();
            return;
        };
        let name = &net.nodes[node];
        let title = format!(
            "{} / {}",
            self.sim.scopes[sid].path,
            name.sig.as_deref().unwrap_or(&name.label)
        );
        self.gate_detail = Some(GateDetail {
            scope: sid,
            title,
            net: detail,
            zoom: 1.0,
        });
    }

    fn gate_detail_window(&mut self, ctx: &Context) {
        let Some(detail) = &mut self.gate_detail else {
            return;
        };
        let mut open = true;
        let th = self.th;
        let sim = &self.sim;
        egui::Window::new("Logic detail")
            .open(&mut open)
            .resizable(true)
            .default_size([850.0, 600.0])
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(&detail.title);
                    ui.add(egui::Slider::new(&mut detail.zoom, 0.2..=2.0).text("Zoom"));
                    if ui.button("100%").clicked() {
                        detail.zoom = 1.0;
                    }
                });
                ui.label(
                    egui::RichText::new("Named signals are shown as inputs; scroll to explore.")
                        .color(th.dim),
                );
                egui::ScrollArea::both()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        gate_detail_canvas(ui, &detail.net, sim, detail.scope, detail.zoom, &th);
                    });
            });
        if !open {
            self.gate_detail = None;
        }
    }

    /// Lay out `text` as one line, dropping characters until it fits `max_w`.
    /// Each pass strictly shrinks the string, so this always terminates.
    fn elide(
        painter: &egui::Painter,
        text: &str,
        max_w: f32,
        font: &egui::FontId,
        color: Color32,
    ) -> std::sync::Arc<egui::Galley> {
        let mut s = text.to_string();
        let mut gal = painter.layout_no_wrap(s.clone(), font.clone(), color);
        while gal.rect.width() > max_w {
            let n = s.chars().count();
            if n <= 12 {
                break;
            }
            s = s.chars().take(n - 8).collect::<String>() + "…";
            gal = painter.layout_no_wrap(s.clone(), font.clone(), color);
        }
        gal
    }

    /// The overlay's lines as text, with no painting and no layout in sight: what
    /// the panel says, and what copying it gives. `diag_notice` lays these out and
    /// `notice_clip*` turn them into clipboard text, so the two can never drift
    /// apart and the wording is testable without a window.
    fn notice_lines(&self) -> Vec<NoticeLine> {
        let mut lines: Vec<NoticeLine> = Vec::new();

        // A file that fails to elaborate does not throw the running design away:
        // the canvas keeps the board it already had, so say which file failed and
        // what is actually on screen — otherwise a broken tab looks like it drew
        // somebody else's circuit.
        if let Some((p, e)) = self.load_error.as_ref() {
            let shown = self
                .cur_key
                .as_deref()
                .map(short_name)
                .unwrap_or_else(|| "no design".to_string());
            lines.push(NoticeLine {
                text: format!("\u{26a0} {} did not elaborate: {}", short_name(p), e),
                style: NoticeStyle::Fail,
                jump: None,
                copy: None,
            });
            lines.push(NoticeLine {
                text: format!("the board on screen still belongs to {shown}"),
                style: NoticeStyle::Dim,
                jump: None,
                copy: None,
            });
        }
        // Syntax problems in the files this design was built from: one row each,
        // each opening that line in the source view.
        if !self.load_diags.is_empty() {
            let n = self.load_diags.len();
            lines.push(NoticeLine {
                text: format!("\u{2715} {n} syntax problem(s) in the loaded design"),
                style: NoticeStyle::Fail,
                jump: None,
                copy: None,
            });
            for (file, d) in self.load_diags.iter().take(6) {
                lines.push(NoticeLine {
                    text: format!("  {}:{}  {}", short_name(file), d.line, d.msg),
                    style: NoticeStyle::Item,
                    jump: Some(NoticeJump::Line(file.clone(), d.line)),
                    copy: None,
                });
            }
            if n > 6 {
                lines.push(NoticeLine {
                    text: format!("  \u{2026} +{} more", n - 6),
                    style: NoticeStyle::Dim,
                    jump: None,
                    copy: None,
                });
            }
        }
        // Elaboration notes: they do not stop the design, but they say parts of
        // it were dropped or assumed — reachable from the board too.
        if !self.sim.warnings.is_empty() {
            lines.push(NoticeLine {
                text: format!(
                    "\u{2691} {} elaboration note(s) \u{2014} click to read, right-click to copy",
                    self.sim.warnings.len()
                ),
                style: NoticeStyle::Dim,
                jump: Some(NoticeJump::Notes),
                // the notes themselves: the row is only a count, and the panel
                // would elide it anyway, so copying it must give what was asked
                // for, in full.
                copy: Some(self.sim.warnings.join("\n")),
            });
        }
        lines
    }

    /// Lay the lines out for this much room: one row each, elided to fit, with the
    /// panel they sit on. A clean design has no rows and no panel.
    fn diag_notice(&self, painter: &egui::Painter, rect: Rect) -> (Rect, Vec<NoticeRow>) {
        let th = self.th;
        let head = egui::FontId::proportional(12.5);
        let sub = egui::FontId::proportional(11.0);
        let max_w = (rect.width() - 44.0).max(180.0);
        let lines = self.notice_lines();
        if lines.is_empty() {
            return (Rect::NOTHING, Vec::new());
        }
        let mut rows: Vec<NoticeRow> = Vec::new();
        for line in lines {
            let (color, font) = match line.style {
                NoticeStyle::Fail => (th.warn, head.clone()),
                NoticeStyle::Dim => (th.dim, sub.clone()),
                NoticeStyle::Item => (th.text, sub.clone()),
            };
            let text = line.text;
            rows.push(NoticeRow {
                rect: Rect::NOTHING,
                gal: Self::elide(painter, &text, max_w, &font, color),
                color,
                jump: line.jump,
                copy: line.copy,
                text,
            });
        }
        let w = rows.iter().fold(0.0f32, |a, r| a.max(r.gal.rect.width()));
        let h = rows.iter().fold(0.0f32, |a, r| a + r.gal.rect.height());
        let panel = Rect::from_min_size(
            rect.min + Vec2::new(12.0, 10.0),
            Vec2::new(w, h) + Vec2::new(20.0, 16.0),
        );
        let mut y = panel.min.y + 8.0;
        for r in &mut rows {
            r.rect = Rect::from_min_max(
                Pos2::new(panel.min.x, y),
                Pos2::new(panel.max.x, y + r.gal.rect.height()),
            );
            y += r.gal.rect.height();
        }
        (panel, rows)
    }

    /// Paint the diagnostics overlay; see `diag_notice`.
    fn paint_diag_notice(&self, painter: &egui::Painter, panel: Rect, rows: &[NoticeRow]) {
        if rows.is_empty() {
            return;
        }
        let th = self.th;
        let border = if self.load_error.is_some() {
            th.bad
        } else {
            th.warn
        };
        painter.rect_filled(panel, 6.0, th.pill);
        painter.rect_stroke(
            panel,
            6.0,
            Stroke::new(1.2, border),
            egui::StrokeKind::Middle,
        );
        for r in rows {
            painter.galley(
                Pos2::new(r.rect.min.x + 10.0, r.rect.min.y),
                r.gal.clone(),
                r.color,
            );
        }
    }

    /// Allocate every overlay row, clickable or not, so each one can also be
    /// right-clicked to copy it. Must run before `paint_board`: egui resolves
    /// overlapping widgets top-down by allocation order, which is what keeps a
    /// press on the panel from panning the board or probing the port underneath
    /// (the same ordering the minimap relies on).
    fn notice_alloc(&self, ui: &mut egui::Ui, painter: &egui::Painter, rect: Rect) -> NoticeLayer {
        let (panel, rows) = self.diag_notice(painter, rect);
        let hits = rows
            .iter()
            .enumerate()
            .map(|(i, r)| {
                // `Id::unique` would be a different id every frame, and a context
                // menu is remembered by id: open it on one frame, act on it the
                // next. So each row is named by what it says instead.
                let id = egui::Id::new(("svboard-notice", i, r.text.clone()));
                ui.interact(r.rect, id, Sense::click())
            })
            .collect();
        NoticeLayer { panel, rows, hits }
    }

    /// Paint the overlay over the finished board, then act on what happened to
    /// its rows: hover marks the rows that lead somewhere, a left click follows
    /// them, and a right click on any row offers its text to the clipboard —
    /// including for the rows that lead nowhere, and for the note list the row
    /// only counts.
    fn notice_layer(&mut self, l: NoticeLayer, painter: &egui::Painter, ctx: &egui::Context) {
        let NoticeLayer { panel, rows, hits } = l;
        self.paint_diag_notice(painter, panel, &rows);
        let mut jump: Option<NoticeJump> = None;
        for (i, rr) in hits.into_iter().enumerate() {
            let row = &rows[i];
            if rr.hovered() && row.jump.is_some() {
                ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                painter.line_segment(
                    [
                        Pos2::new(row.rect.min.x + 3.5, row.rect.min.y + 1.0),
                        Pos2::new(row.rect.min.x + 3.5, row.rect.max.y - 1.0),
                    ],
                    Stroke::new(2.0, self.th.warn),
                );
            }
            // Registered on every frame, not only the one that was right-clicked:
            // egui remembers the open menu by id and redraws it from here, so
            // calling this only on the click would open it for a single frame and
            // never let the hand reach it.
            rr.context_menu(|ui| {
                ui.label(egui::RichText::new(elide_for_menu(&row.text)).small().weak());
                if ui
                    .button("copy this line")
                    .on_hover_text("one line whole: a syntax problem, or every note when the row only counts them")
                    .clicked()
                {
                    ui.ctx().copy_text(notice_clip(&rows, i));
                    ui.close();
                }
                if ui
                    .button(format!("copy all {} line(s)", rows.len()))
                    .on_hover_text("the whole panel, as one block")
                    .clicked()
                {
                    ui.ctx().copy_text(notice_clip_all(&rows));
                    ui.close();
                }
            });
            if rr.clicked() {
                jump = row.jump.clone();
            }
        }
        match jump {
            Some(NoticeJump::Line(p, line)) => self.open_diag_line(ctx, &p, line),
            Some(NoticeJump::Notes) => self.warnings_open = true,
            None => {}
        }
    }

    /// The elaboration notes as a window: every note in full, wrapped to the
    /// window instead of running off it, drag-selectable like any other text, and
    /// one button away from the clipboard whole. Opened from the activity bar, the
    /// status bar and the board's own overlay row.
    /// One entry of the Panels menu: a check mark on what is on screen, and a
    /// click that flips the panel and writes the same setting the activity bar
    /// writes, so the choice outlives the window either way. `key` is empty for
    /// panels that are not a setting (yet). True when the entry was clicked.
    fn panel_toggle(
        &mut self,
        ui: &mut egui::Ui,
        label: &str,
        on: bool,
        tip: &str,
        key: &str,
    ) -> bool {
        let r = ui
            .button(if on {
                format!("✓ {label}")
            } else {
                format!("  {label}")
            })
            .on_hover_text(tip);
        if !r.clicked() {
            return false;
        }
        if !key.is_empty() {
            self.cfg.set(true, key, Some(serde_json::json!(!on)));
        }
        true
    }

    /// The prompt "Run to Time…" opens: one box for a time, read the way the
    /// waveform ruler reads one, and a line saying where the clock is so a bare
    /// number can be judged against it. Enter runs; Esc closes.
    fn run_to_window(&mut self, ctx: &Context) {
        if !self.run_to_open {
            return;
        }
        let mut open = true;
        let mut go: Option<i64> = None;
        let now = waves::fmt_t(self.sim.time_fs_i64());
        egui::Window::new("Run to time")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_TOP, Vec2::new(0.0, 48.0))
            .show(ctx, |ui| {
                let r = ui.add(
                    egui::TextEdit::singleline(&mut self.run_to_text)
                        .hint_text("e.g. 2us, 800ns, 30")
                        .desired_width(220.0),
                );
                if self.run_to_focus {
                    r.request_focus();
                    self.run_to_focus = false;
                }
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                ui.label(
                    egui::RichText::new(format!(
                        "a bare number is nanoseconds · the design is at {now}"
                    ))
                    .small()
                    .weak(),
                );
                if ui.button("Run").clicked() || enter {
                    match waves::parse_time(&self.run_to_text) {
                        Some(fs) => go = Some(fs),
                        None => self.status = "not a time: try 2us, 800 ns, or 30".into(),
                    }
                }
            });
        self.run_to_open = open;
        if let Some(fs) = go {
            self.run_to_time(fs);
        }
    }

    fn notes_window(&mut self, ctx: &egui::Context) {
        let mut wopen = true;
        let th = self.th;
        egui::Window::new("Elaboration notes & warnings")
            .open(&mut wopen)
            .resizable(true)
            // a width to wrap at: without one the window is as wide as its
            // longest note, which for an elaboration note is a line no one reads
            .default_width(560.0)
            .default_pos([140.0, 70.0])
            .show(ctx, |ui| {
                let n = self.sim.warnings.len();
                ui.horizontal(|ui| {
                    if ui
                        .button(format!("copy all {n}"))
                        .on_hover_text("put every note on the clipboard, one per line")
                        .clicked()
                    {
                        ctx.copy_text(self.sim.warnings.join("\n"));
                    }
                    ui.label(
                        egui::RichText::new("drag over a note to select it, right-click for Copy")
                            .small()
                            .color(th.dim),
                    );
                });
                ui.separator();
                egui::ScrollArea::vertical()
                    .max_height(420.0)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        if self.sim.warnings.is_empty() {
                            ui.label("none");
                        }
                        for w in &self.sim.warnings {
                            // A painted board row is elided to fit the panel; here
                            // the note is shown whole, and selectable(true) is what
                            // makes dragging over it copy a word rather than pan a
                            // view.
                            ui.add(
                                egui::Label::new(egui::RichText::new(w).color(th.text))
                                    .selectable(true)
                                    .wrap(),
                            );
                        }
                    });
            });
        self.warnings_open = wopen;
    }

    /// Jump from a board diagnostic to the offending line: open the file, switch
    /// to the source view, and scroll its editor to that line.
    fn open_diag_line(&mut self, ctx: &Context, path: &str, line: usize) {
        if !self.src_cache.contains_key(path) {
            let text = std::fs::read_to_string(path).unwrap_or_default();
            self.src_cache.insert(path.to_string(), text);
        }
        let text = self.src_cache.get(path).cloned().unwrap_or_default();
        let (start, end) = diag::line_range(&text, line);
        if !self.file_open_anywhere(path) {
            self.open_file_tab(path);
        }
        let pane = self.root.leaf_id_for_tab(path).unwrap_or(self.active_pane);
        if let Some(leaf) = self.root.find_leaf_mut(pane) {
            leaf.active_tab = Some(path.to_string());
            let id = leaf.id;
            editor::jump(ctx, &mut leaf.editor, path, id, start, end);
        }
        self.active_pane = pane;
        self.center_on_code();
        self.status = format!("\u{2192} {}:{} (syntax)", short_name(path), line);
    }

    /// Where the board's search marks go for the camera as it stands now: the parts that
    /// matched, and the callout boxes with their leader lines. Computed before the
    /// board's click handling so that clicking a box is not also a click on whatever the
    /// box happens to be floating over.
    fn search_marks(&self, rect: Rect) -> SearchMarks {
        let mut m = SearchMarks::default();
        if !self.search_board_on || self.search_board.is_empty() || rect.width() < 40.0 {
            return m;
        }
        // world box -> screen box
        let mut targets: Vec<(Rect, usize)> = Vec::new();
        for (i, h) in self.search_board.iter().enumerate() {
            let a = self.to_screen(Pos2::new(h.rect[0], h.rect[1]));
            let b = self.to_screen(Pos2::new(h.rect[2], h.rect[3]));
            targets.push((Rect::from_min_max(a, b), i));
        }
        // The box has to carry a name and what kind of thing it is, so its width comes
        // from the longest name on show — capped, because a 40-character net label
        // belongs in the panel, not across the picture.
        let mut widest = 0.0f32;
        for h in &self.search_board {
            let w = (h.name.chars().count() + h.kind.name().chars().count() + 6) as f32 * 6.6;
            widest = widest.max(w);
        }
        let want = [widest.clamp(110.0, 230.0), 21.0];
        let view = [rect.min.x, rect.min.y, rect.max.x, rect.max.y];
        let only: Vec<[f32; 4]> = targets
            .iter()
            .map(|(r, _)| [r.min.x, r.min.y, r.max.x, r.max.y])
            .collect();
        // The minimap is a picture of the whole design, and a box laid over it hides the
        // one thing on the canvas that says where you are. So it counts as something a
        // callout must not sit on, exactly like a matched part.
        let mut clear = Vec::new();
        if let Some(mm) = self.minimap_rect(rect) {
            clear.push([mm.min.x, mm.min.y, mm.max.x, mm.max.y]);
        }
        // Two caps, and the smaller of them wins: `callout_capacity` is what the picture
        // has room for at this zoom and window size, `MAX_BOARD_CALLOUTS` is what a
        // picture should carry at all — a wall of boxes stops being a picture of results.
        let cap = search::callout_capacity(view, want, 6.0).min(search::MAX_BOARD_CALLOUTS);
        let only = &only[..only.len().min(cap.max(1))];
        let spots = search::place_callouts(view, only, &clear, want, 6.0);
        m.callouts = spots
            .iter()
            .zip(targets.iter())
            .map(|(p, (_, i))| {
                (
                    Rect::from_min_max(
                        Pos2::new(p[0], p[1]),
                        Pos2::new(p[0] + want[0], p[1] + want[1]),
                    ),
                    *i,
                )
            })
            .collect();
        m.targets = targets;
        if self.search_board.len() > m.callouts.len() {
            m.more = self.search_board.len() - m.callouts.len();
        }
        // The chip that says what is on the board and gets rid of it again, pinned to the
        // bottom left — the one corner of the canvas the minimap does not take.
        if !m.callouts.is_empty() {
            let label = format!("{} on the board   ✕", self.search_board.len());
            let w = 16.0 + label.chars().count() as f32 * 6.4;
            let y = rect.max.y - 10.0 - 20.0;
            m.dismiss = Some(Rect::from_min_size(
                Pos2::new(rect.min.x + 10.0, y),
                Vec2::new(w, 20.0),
            ));
        }
        m
    }

    /// The chip naming how many marks are on the board, and the ✕ that dismisses them.
    fn paint_search_dismiss(&self, painter: &egui::Painter, r: Rect) {
        let th = self.th;
        let label = format!("{} on the board   ✕", self.search_board.len());
        painter.rect_filled(r, 4.0, th.pill.gamma_multiply(0.92));
        painter.rect_stroke(
            r,
            4.0,
            Stroke::new(1.0, th.accent.gamma_multiply(0.6)),
            egui::StrokeKind::Middle,
        );
        let gal = painter.layout_no_wrap(label, egui::FontId::proportional(10.5), th.text);
        painter.galley(
            r.min + Vec2::new(6.0, (r.height() - gal.rect.height()) * 0.5),
            gal,
            th.text,
        );
    }

    /// Draw the marks: the matched parts ringed, a leader line from each box to the part
    /// it names, and the box itself with the name and what kind of thing it is. A box is
    /// kept off the component it points at, which is why the lines exist.
    fn paint_search_marks(
        &self,
        painter: &egui::Painter,
        rect: Rect,
        marks: &SearchMarks,
        hover: Option<usize>,
    ) {
        let th = self.th;
        let zoom = self.zoom;
        // 1. the parts themselves
        for (r, i) in &marks.targets {
            let h = &self.search_board[*i];
            let now = self.search_at == self.search_report.total + *i;
            let col = if now {
                th.accent
            } else if hover == Some(*i) {
                th.accent.gamma_multiply(0.85)
            } else {
                th.accent.gamma_multiply(0.5)
            };
            match h.kind {
                search::BoardKind::Port => {
                    let a = self.to_screen(Pos2::new(h.anchor[0], h.anchor[1]));
                    painter.circle_stroke(a, if now { 9.0 } else { 7.5 }, Stroke::new(2.0, col));
                }
                search::BoardKind::Net => {
                    // stroke the routing, not just the label's box: a net is the wire
                    if let Some(first) = h.index.and_then(|i| self.lay.wires.get(i)) {
                        let sig = first.net_sig;
                        for w in &self.lay.wires {
                            if w.net_sig != sig || w.label != h.name {
                                continue;
                            }
                            let pts: Vec<Pos2> = w
                                .pts
                                .iter()
                                .map(|q| self.to_screen(Pos2::new(q.x, q.y)))
                                .collect();
                            painter.add(egui::Shape::line(
                                pts,
                                Stroke::new(if now { 3.0 } else { 2.2 }, col),
                            ));
                        }
                    }
                }
                search::BoardKind::Gate => {
                    let pad = 3.0 / zoom.max(0.05);
                    let a = self.to_screen(Pos2::new(h.rect[0] - pad, h.rect[1] - pad));
                    let b = self.to_screen(Pos2::new(h.rect[2] + pad, h.rect[3] + pad));
                    painter.rect_stroke(
                        Rect::from_min_max(a, b),
                        3.0,
                        Stroke::new(if now { 2.2 } else { 1.6 }, col),
                        egui::StrokeKind::Middle,
                    );
                }
                search::BoardKind::Chip => {
                    painter.rect_stroke(
                        *r,
                        6.0,
                        Stroke::new(if now { 2.4 } else { 1.6 }, col),
                        egui::StrokeKind::Middle,
                    );
                }
            }
        }
        // 2. the boxes, and the lines back to what they name
        for (cr, i) in &marks.callouts {
            let h = &self.search_board[*i];
            let tr = marks
                .targets
                .iter()
                .find(|(_, j)| j == i)
                .map(|(r, _)| *r)
                .unwrap_or(*cr);
            // aim at the middle of the part, pulled inside the canvas so the line does
            // not run off the picture when the part has been scrolled out of view
            let aim = Pos2::new(
                tr.center().x.clamp(rect.min.x + 2.0, rect.max.x - 2.0),
                tr.center().y.clamp(rect.min.y + 2.0, rect.max.y - 2.0),
            );
            let on = hover == Some(*i) || self.search_at == self.search_report.total + *i;
            let line = search::leader([cr.min.x, cr.min.y, cr.max.x, cr.max.y], [aim.x, aim.y]);
            for pair in line.windows(2) {
                painter.line_segment(
                    [
                        Pos2::new(pair[0][0], pair[0][1]),
                        Pos2::new(pair[1][0], pair[1][1]),
                    ],
                    Stroke::new(
                        if on { 1.6 } else { 1.0 },
                        th.accent.gamma_multiply(if on { 1.0 } else { 0.65 }),
                    ),
                );
            }
            painter.circle_filled(aim, if on { 3.4 } else { 2.6 }, th.accent);
            let fill = if on {
                th.accent.gamma_multiply(0.28)
            } else {
                th.pill.gamma_multiply(0.92)
            };
            painter.rect_filled(*cr, 4.0, fill);
            painter.rect_stroke(
                *cr,
                4.0,
                Stroke::new(1.0, th.accent.gamma_multiply(if on { 1.0 } else { 0.6 })),
                egui::StrokeKind::Middle,
            );
            let mut job = egui::text::LayoutJob::default();
            job.append(
                &h.name,
                0.0,
                egui::TextFormat::simple(egui::FontId::monospace(11.0), th.text),
            );
            job.append(
                &format!("  {}", h.kind.name()),
                0.0,
                egui::TextFormat::simple(egui::FontId::proportional(9.5), th.dim),
            );
            let gal = painter.layout_job(job);
            let box_r = Rect::from_min_size(
                cr.min + Vec2::new(5.0, (cr.height() - gal.rect.height()) * 0.5),
                gal.rect.size(),
            );
            painter.galley(box_r.min, gal, th.text);
        }
        // 3. what is not on the picture, said plainly
        if marks.more > 0 {
            if let Some((cr, _)) = marks.callouts.last() {
                let txt = format!("{} more in the search panel", marks.more);
                let gal = painter.layout_no_wrap(txt, egui::FontId::proportional(10.5), th.dim);
                painter.galley(cr.min + Vec2::new(2.0, cr.height() + 4.0), gal, th.dim);
            }
        }
        // 4. what the box under the pointer actually is: the box itself only has room for
        // the name, so the rest of the sentence goes underneath it
        if let Some(i) = hover {
            if let Some((cr, _)) = marks.callouts.iter().find(|(_, j)| *j == i) {
                let h = &self.search_board[i];
                let gal = painter.layout_no_wrap(
                    format!("{} · click to go there", h.detail),
                    egui::FontId::proportional(10.5),
                    th.text,
                );
                let r = Rect::from_min_size(cr.min + Vec2::new(0.0, cr.height() + 3.0), gal.size())
                    .expand(3.0);
                painter.rect_filled(r, 3.0, th.pill.gamma_multiply(0.95));
                painter.galley(r.min + Vec2::new(3.0, 3.0), gal, th.text);
            }
        }
    }

    /// What the written name and value of each port say, and the rectangle they cover.
    ///
    /// Worked out once per frame, before anything is drawn or clicked. The pill — the text
    /// along the chip's edge, not just the four pixel dot of the pin — is the thing a person
    /// aims at, the chip's title has to leave room for it, and the drawing has to say exactly
    /// what the click test measured. Three places, one layout.
    fn port_pills(&mut self, painter: &egui::Painter, zoom: f32) -> Vec<PortPill> {
        let th = self.th;
        let cols = self.cfg.merged.board_value_cols;
        let lines = self.cfg.merged.board_value_lines;
        let font = egui::FontId::monospace(10.0 * zoom);

        // What each pill says, and where its pin is -- before anywhere to put it.
        struct Written {
            port: usize,
            scope: usize,
            rows: Vec<String>,
            galleys: Vec<std::sync::Arc<egui::Galley>>,
            hidden: Option<String>,
            wide: f32,
            tall: f32,
            is_out: bool,
            pin: layout::Pos,
        }
        let mut written: Vec<Written> = Vec::new();
        for (i, p) in self.lay.ports.iter().enumerate() {
            let v = self.sim.read(&p.loc);
            let is_out = p.dir == "output";
            // A single bit has no number to write: the pin itself is the value. Anything
            // wider is a bus, and a bus is written as its name and then the value across as
            // few lines as its column budget asks for.
            let vt = layout::value_text(&v, cols, lines);
            let mut rows: Vec<String> = Vec::new();
            if p.loc.w <= 1 {
                rows.push(if v.top() {
                    format!("{} \u{25cf}", p.name)
                } else {
                    p.name.clone()
                });
            } else if vt.lines.len() == 1 {
                rows.push(format!("{} {}", p.name, vt.lines[0]));
            } else {
                rows.push(p.name.clone());
                rows.extend(vt.lines.iter().cloned());
            }
            written.push(Written {
                port: i,
                scope: p.scope,
                rows,
                galleys: Vec::new(),
                hidden: vt.hidden,
                wide: 0.0,
                tall: 0.0,
                is_out,
                pin: p.pos,
            });
        }

        // What decides where a pill goes: what it says, where its pin is, how big the board
        // is drawn, and which build of the board this is. A leaf's schematic is several
        // hundred symbols to score a place against, so the answer is kept until one of
        // those moves -- panning the view, or a value keeping the same number of digits,
        // then costs nothing.
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.lay.id().hash(&mut h);
        zoom.to_bits().hash(&mut h);
        cols.hash(&mut h);
        lines.hash(&mut h);
        // the cached rectangles are screen rectangles: a pan moves every one of them
        for v in [self.cam.x, self.cam.y, self.origin.x, self.origin.y] {
            v.to_bits().hash(&mut h);
        }
        for w in &written {
            w.port.hash(&mut h);
            w.pin.x.to_bits().hash(&mut h);
            w.pin.y.to_bits().hash(&mut h);
            w.is_out.hash(&mut h);
            for r in &w.rows {
                r.hash(&mut h);
            }
        }
        let sig = h.finish();
        if let Some((was, pills)) = &self.pill_cache {
            if *was == sig {
                return pills.clone();
            }
        }

        // The text is laid out in screen pixels: that is what gets painted, and what the
        // click has to have been measured against.
        for w in &mut written {
            w.galleys = w
                .rows
                .iter()
                .map(|l| painter.layout_no_wrap(l.clone(), font.clone(), th.text))
                .collect();
            w.wide = w.galleys.iter().map(|g| g.rect.width()).fold(0.0f32, f32::max);
            w.tall = w.galleys.iter().map(|g| g.rect.height()).sum::<f32>()
                + (w.galleys.len().saturating_sub(1) as f32) * 1.0;
        }

        // Everything a written label must not lie on. The layout keeps this to hand: the
        // copper of every trace on the board and inside the schematics, and the boxes and
        // symbols underneath, each trace carrying the box it fits in.
        let field = self.lay.label_field();

        // The pills of one chip are placed together, against that chip: they belong to
        // each other's edges, and one that has slid onto the chip next door is read as that
        // chip's port, which is a lie about the design.
        let mut out: Vec<PortPill> = Vec::new();
        let mut scopes: Vec<usize> = written.iter().map(|w| w.scope).collect();
        scopes.sort_unstable();
        scopes.dedup();
        for sc in scopes {
            let group: Vec<&Written> = written.iter().filter(|w| w.scope == sc).collect();
            let Some(b) = self.lay.box_for(sc) else {
                continue;
            };
            let sheet = b.rect;
            let specs: Vec<layout::PillSpec> = group
                .iter()
                .map(|w| layout::PillSpec {
                    pin: w.pin,
                    w: w.wide / zoom,
                    h: w.tall / zoom,
                    inward: if w.is_out { -1 } else { 1 },
                })
                .collect();
            let at = layout::place_pills(&specs, field, sheet);
            for (w, q) in group.iter().zip(at) {
                let min = self.to_screen(Pos2::new(q.x, q.y));
                let r = Rect::from_min_size(min, Vec2::new(w.wide, w.tall));
                let w0 = self.to_world(r.min);
                let w1 = self.to_world(r.max);
                out.push(PortPill {
                    port: w.port,
                    galleys: w.galleys.clone(),
                    hidden: w.hidden.clone(),
                    rect: r,
                    world: [w0.x, w0.y, w1.x, w1.y],
                    is_out: w.is_out,
                });
            }
        }
        out.sort_by_key(|pl| pl.port);
        self.pill_cache = Some((sig, out.clone()));
        out
    }

    /// The scope whose signal list owns a signal id, for a click on a wire: a port knows
    /// its own scope, a net only knows its signal.
    fn scope_of_sig(&self, sig: usize) -> Option<usize> {
        (0..self.sim.scopes.len()).find(|&sc| {
            self.sim.scopes[sc]
                .sig_order
                .iter()
                .any(|&s| s == sig || self.sim.sigs[s].children.contains(&sig))
        })
    }

    /// A value clicked on the board asks the Inspector to bring it forward: the scope that
    /// owns it is the one listed, its row scrolled to and ringed. With the Inspector hidden
    /// the click still selects; the panel is never forced open by somebody else's click.
    fn insp_jump_to(&mut self, loc: &Loc, scope: Option<usize>, now: f64) {
        if !self.show_inspector {
            return;
        }
        if let Some(sc) = scope.filter(|sc| *sc != self.focus && *sc != usize::MAX) {
            self.focus = sc;
            // the breadcrumb stays honest about where the list is looking
            self.set_chain(sc);
            // and a filter left over from an earlier hunt would hide the row just clicked for
            self.sig_filter.clear();
        }
        self.insp_jump = Some((loc.clone(), now));
    }

    fn paint_board(
        &mut self,
        resp: &egui::Response,
        painter: &egui::Painter,
        rect: Rect,
        ctx: &Context,
    ) {
        let zoom = self.zoom;
        let th = self.th;
        if resp.dragged() {
            self.need_fit = false;
            self.cam += resp.drag_delta();
        }
        if let Some(sd) = ctx.input(|i| Some(i.smooth_scroll_delta)) {
            if sd.y != 0.0 && resp.hovered() {
                self.need_fit = false;
            }
            if sd.y != 0.0 {
                if let Some(mouse) = resp.hover_pos() {
                    let before = self.to_world(mouse);
                    let factor = (1.0 + sd.y * 0.0016).max(0.5).min(2.0);
                    self.zoom = (self.zoom * factor).clamp(0.05, 4.0);
                    let after = self.to_world(mouse);
                    self.cam += (after - before) * self.zoom;
                }
            }
        }

        // The written port values, laid out once for this frame. Everything below reads
        // this: where a click lands, how much clear space a chip's title has left, and what
        // the pill actually says.
        let pills = if zoom > 0.45 {
            self.port_pills(painter, zoom)
        } else {
            Vec::new()
        };
        let pill_boxes: Vec<(usize, [f32; 4])> = pills.iter().map(|pl| (pl.port, pl.world)).collect();

        // hover: ports, wires, gate symbols and module boxes — drives the
        // highlight plus the "what kind of thing is this" tooltip
        self.hover_port = None;
        self.hover_net = None;
        self.hover_gate_wire = None;
        self.hover_gate = None;
        self.hover_box = None;
        if let Some(mp) = resp.hover_pos() {
            let wp = self.to_world(mp);
            let hit = 9.0 / zoom;
            self.hover_port = nearest_port(&self.lay.ports, wp, hit)
                .or_else(|| layout::pill_at(&pill_boxes, layout::Pos { x: wp.x, y: wp.y }));
            if self.hover_port.is_none() {
                self.hover_net = nearest_wire(&self.lay.wires, wp, hit);
            }
            // gate symbols are the innermost thing under the pointer (deepest
            // scope wins when nested modules overlap)
            if zoom > 0.3 {
                let mut best: Option<(usize, usize, usize)> = None; // (scope, node, depth)
                for b in &self.lay.boxes {
                    let (Some(net), Some(o)) = (
                        self.lay.gates.get(&b.scope),
                        self.lay.gate_origin.get(&b.scope),
                    ) else {
                        continue;
                    };
                    let ox = wp.x - o[0];
                    let oy = wp.y - o[1];
                    if ox < -2.0 || oy < -2.0 || ox > net.w + 2.0 || oy > net.h + 2.0 {
                        continue;
                    }
                    for (ni, n) in net.nodes.iter().enumerate() {
                        if n.kind == gates::Kind::Dummy {
                            continue;
                        }
                        if ox >= n.x - 3.0
                            && ox <= n.x + n.w + 3.0
                            && oy >= n.y - 3.0
                            && oy <= n.y + n.h + 3.0
                        {
                            if best.map(|(_, _, d)| b.depth > d).unwrap_or(true) {
                                best = Some((b.scope, ni, b.depth));
                            }
                            break;
                        }
                    }
                }
                if let Some((sid, ni, _)) = best {
                    self.hover_gate = Some((sid, ni));
                }
                if self.hover_port.is_none()
                    && self.hover_net.is_none()
                    && self.hover_gate.is_none()
                {
                    let mut closest = hit;
                    for b in &self.lay.boxes {
                        let (Some(net), Some(o)) = (
                            self.lay.gates.get(&b.scope),
                            self.lay.gate_origin.get(&b.scope),
                        ) else {
                            continue;
                        };
                        let local = Pos2::new(wp.x - o[0], wp.y - o[1]);
                        if local.x < -hit
                            || local.y < -hit
                            || local.x > net.w + hit
                            || local.y > net.h + hit
                        {
                            continue;
                        }
                        for w in &net.wires {
                            for pair in w.pts.windows(2) {
                                let distance = seg_distance(
                                    Pos2::new(pair[0].0, pair[0].1),
                                    Pos2::new(pair[1].0, pair[1].1),
                                    local,
                                );
                                if distance < closest {
                                    closest = distance;
                                    self.hover_gate_wire = Some((b.scope, w.src));
                                }
                            }
                        }
                    }
                }
            }
            // module / generate box: fallback when nothing more specific is
            // under the pointer; the shallowest (outermost) box wins
            if self.hover_port.is_none()
                && self.hover_net.is_none()
                && self.hover_gate.is_none()
                && self.hover_gate_wire.is_none()
            {
                let mut best: Option<(usize, usize)> = None; // (scope, depth)
                for b in &self.lay.boxes {
                    if b.rect[0] <= wp.x
                        && wp.x <= b.rect[2]
                        && b.rect[1] <= wp.y
                        && wp.y <= b.rect[3]
                    {
                        if best.map(|(_, d)| b.depth < d).unwrap_or(true) {
                            best = Some((b.scope, b.depth));
                        }
                    }
                }
                self.hover_box = best.map(|(s, _)| s);
            }
        }
        if self.hover_net.is_some()
            || self.hover_port.is_some()
            || self.hover_gate.is_some()
            || self.hover_gate_wire.is_some()
            || self.hover_box.is_some()
        {
            ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
        }

        // Which chip (if any) a Ctrl+Click can follow out to its module declaration.
        // Decided here, once, before anything is drawn: the chip's underline, its
        // hover text and the click all read this, so an underline is always a jump.
        let pointer = resp.hover_pos().or_else(|| resp.interact_pointer_pos());
        self.board_follow_at(pointer);
        let follow_key = ctx.input(|i| i.modifiers.ctrl || i.modifiers.command);
        let click_chip = self.board_follow.as_ref().map(|(s, _)| *s);
        let followed = follow_key && resp.clicked() && click_chip.is_some();
        if let (true, Some(sid)) = (followed, click_chip) {
            self.follow_module(ctx, sid);
        }

        // The search's marks on the schematic, worked out before anything is clicked:
        // a callout box is a button floating over the design, so clicking one goes to the
        // part it names and does not poke the wire underneath it.
        let mut marks = self.search_marks(rect);
        let over_mark = pointer.and_then(|p| {
            marks
                .callouts
                .iter()
                .find(|(r, _)| r.contains(p))
                .map(|(_, i)| *i)
                .or_else(|| marks.dismiss.filter(|r| r.contains(p)).map(|_| usize::MAX))
        });
        let mut search_spoke = false;
        if resp.clicked() {
            if let Some(which) = over_mark {
                search_spoke = true;
                if which == usize::MAX {
                    self.clear_search();
                    // the marks were placed for results that no longer exist: drawing
                    // them over the board would name parts nothing asked for
                    marks = SearchMarks::default();
                } else {
                    self.goto_board_hit(which);
                }
            }
        }

        // A summary takes precedence over crossing board wires.
        let hovered_summary = if self.hover_port.is_none() {
            self.hover_gate.filter(|&(sid, ni)| {
                self.lay
                    .gates
                    .get(&sid)
                    .and_then(|net| net.nodes.get(ni))
                    .is_some_and(|node| node.summary_target.is_some())
            })
        } else {
            None
        };
        if hovered_summary.is_some() {
            self.hover_net = None;
        }
        if resp.clicked() && !search_spoke {
            if let Some((sid, ni)) = hovered_summary {
                self.open_gate_detail(sid, ni);
            }
        }

        // click — unless the Ctrl that came with it followed a chip instead, or a search
        // callout took the click
        if let Some(pp) = resp
            .interact_pointer_pos()
            .filter(|_| hovered_summary.is_none() && !followed && !search_spoke)
        {
            let wp = self.to_world(pp);
            let hit = 9.0 / zoom;
            let on_pin = nearest_port(&self.lay.ports, wp, hit);
            // The pill of written text counts as the port it names: aiming at a value and
            // missing the pin dot by three pixels, to select nothing, was the usual complaint.
            let hit_port =
                on_pin.or_else(|| layout::pill_at(&pill_boxes, layout::Pos { x: wp.x, y: wp.y }));
            let now = ctx.input(|i| i.time);
            if let Some(pi) = hit_port {
                let p = self.lay.ports[pi].clone();
                // The pin dot is the switch. The written value is not: clicking a number
                // should read it, not change it.
                if on_pin.is_some() && p.dir != "output" && !self.running {
                    let cur = self.sim.read(&p.loc);
                    let nv = Val::from_i128((cur.as_u64() ^ 1) as i128, p.loc.w.max(1));
                    self.sim.set_val(&p.loc, nv);
                    self.sample_all();
                }
                self.selected = Some(p.loc.clone());
                self.sel_name = format!("{}.{}", self.sim.scopes[p.scope].path, p.name);
                self.edit_buf.clear();
                self.insp_jump_to(&p.loc, Some(p.scope), now);
            } else {
                let hit_wire = nearest_wire(&self.lay.wires, wp, hit);
                if let Some(wi) = hit_wire {
                    let w = self.lay.wires[wi].clone();
                    let sc = self.scope_of_sig(w.loc.sig);
                    self.selected = Some(w.loc.clone());
                    self.sel_name = w.label.clone();
                    self.edit_buf.clear();
                    self.insp_jump_to(&w.loc, sc, now);
                }
            }
        }

        // double-click to dive into a chip — but a chip being followed to its source
        // (Ctrl held) is not also a chip to dive into
        if resp.double_clicked() && hovered_summary.is_none() && !follow_key && !search_spoke {
            if let Some(wp) = pointer.map(|p| self.to_world(p)) {
                if let Some(s) = self.box_at(wp) {
                    self.set_chain(s);
                    self.zoom_to(s);
                }
            }
        }

        // boxes: deepest on top
        let vis_min = self.to_world(rect.min);
        let vis_max = self.to_world(rect.max);
        let world_vis = Rect::from_min_max(vis_min, vis_max).expand(8.0);
        let mut boxes: Vec<&layout::BoxNode> = self.lay.boxes.iter().collect();
        boxes.sort_by_key(|b| b.depth as i64);
        for b in boxes {
            let r = Rect::from_min_max(
                self.to_screen(Pos2::new(b.rect[0], b.rect[1])),
                self.to_screen(Pos2::new(b.rect[2], b.rect[3])),
            );
            if r.max.x < rect.min.x
                || r.min.x > rect.max.x
                || r.max.y < rect.min.y
                || r.min.y > rect.max.y
            {
                continue;
            }
            if b.is_gen {
                painter.rect_stroke(
                    r,
                    4.0,
                    Stroke::new(1.0, th.gen_stroke),
                    egui::StrokeKind::Middle,
                );
                if zoom > 0.3 {
                    painter.text(
                        r.min + Vec2::new(6.0, 11.0),
                        egui::Align2::LEFT_TOP,
                        &b.label,
                        egui::FontId::proportional(11.0 * zoom),
                        th.dim,
                    );
                }
                continue;
            }
            let dim = zoom < 0.12;
            let fill = if b.leaf { th.box_leaf } else { th.box_node };
            painter.rect_filled(r, 6.0, if dim { fill.gamma_multiply(0.5) } else { fill });
            painter.rect_stroke(
                r,
                6.0,
                Stroke::new(1.4, th.box_stroke),
                egui::StrokeKind::Middle,
            );
            if zoom > 0.12 {
                // The chip title lives on the header band, but so does the
                // first port pin on each side edge — its name/value pill is
                // drawn *inside* the border, so a left-aligned title used to
                // be obscured by e.g. the clk pill. Center the title and
                // elide it to the clear space actually left by the pills.
                let mut clear_l = 0.0f32;
                let mut clear_r = 0.0f32;
                // The pills, measured once for the frame: the title has to get out of the
                // way of the widest line of each one, which is what the click test used too.
                for pl in pills.iter().filter(|pl| self.lay.ports[pl.port].scope == b.scope) {
                    // how far the label reaches in from each side edge, measured from the
                    // pill the board actually placed -- it may have slid deeper than the
                    // stand-off to get clear of a trace or a symbol
                    let reach = if pl.is_out {
                        r.max.x - pl.rect.min.x
                    } else {
                        pl.rect.max.x - r.min.x
                    }
                    .min(r.width() * 0.42);
                    if pl.is_out {
                        clear_r = clear_r.max(reach);
                    } else {
                        clear_l = clear_l.max(reach);
                    }
                }
                let font = egui::FontId::proportional(12.5 * zoom);
                let mut title = format!("{} : {}", b.label, b.module);
                let max_w = (r.width() - clear_l - clear_r - 16.0).max(24.0);
                let mut gal = painter.layout_no_wrap(title.clone(), font.clone(), th.box_label);
                // Elide the title to fit the chip's clear space. Drop one source
                // character per pass so each iteration strictly shrinks the
                // string (and its laid-out width) — the loop always terminates.
                // (The previous `take(n-1)+"…"` form kept the character count
                // constant, reaching a fixed point that never got narrower than
                // max_w, which spun forever and froze the whole UI.)
                let chars: Vec<char> = title.chars().collect();
                let mut budget = chars.len();
                while gal.rect.width() > max_w && budget > 1 {
                    budget -= 1;
                    let head: String = chars[..budget].iter().collect();
                    title = format!("{head}…");
                    gal = painter.layout_no_wrap(title.clone(), font.clone(), th.box_label);
                }
                let tr = egui::Align2::CENTER_TOP
                    .anchor_size(
                        Pos2::new(r.center().x, r.min.y + 8.0 * zoom),
                        gal.rect.size(),
                    )
                    .expand2(Vec2::new(4.0, 1.0));
                let (gw, gh) = (gal.rect.width(), gal.rect.height());
                painter.rect_filled(tr, 3.0, th.pill);
                painter.galley(tr.min + Vec2::new(4.0, 1.0), gal, th.box_label);
                // The same thin accent rule the editor draws under a followable
                // name, so "this jumps" means one thing across the whole app. Only
                // while Ctrl is held, and only on the chip a click would act on.
                if follow_key
                    && self
                        .board_follow
                        .as_ref()
                        .is_some_and(|(s, _)| *s == b.scope)
                {
                    painter.rect_filled(
                        Rect::from_min_max(
                            Pos2::new(tr.min.x + 4.0, tr.min.y + gh + 2.0),
                            Pos2::new(tr.min.x + 4.0 + gw, tr.min.y + gh + 3.0),
                        ),
                        0.0,
                        th.accent.gamma_multiply(0.72),
                    );
                }
            }
        }

        // internal logic of modules (standard gate symbols)
        if zoom > 0.3 {
            let scopes: Vec<usize> = self.lay.gates.keys().copied().collect();
            for sid in scopes {
                let (Some(net), Some(o)) =
                    (self.lay.gates.get(&sid), self.lay.gate_origin.get(&sid))
                else {
                    continue;
                };
                let r = Rect::from_min_max(
                    self.to_screen(Pos2::new(o[0], o[1])),
                    self.to_screen(Pos2::new(o[0] + net.w, o[1] + net.h)),
                );
                if !r.intersects(rect) {
                    continue;
                }
                let sim = &self.sim;
                let bg = if self.lay.gate_on_leaf(sid) {
                    th.box_leaf
                } else {
                    th.box_node
                };
                let mut canvas = EguiCanvas {
                    painter,
                    origin: r.min,
                    k: zoom,
                };
                gates::draw(net, &mut canvas, &th, bg, &|i| {
                    gates::live_value(sim, sid, &net.nodes[i])
                });
                // change flash: a ring around state symbols (FFs) that lights
                // at full brightness the instant their stored value changes and
                // fades out over the next sim cycle. No free-running
                // oscillation to slip phase: the ring's lifetime is anchored to
                // the change itself, so the flash and the new value always
                // appear together on the same frame.
                let dur = (1.0f32 / self.rate_mhz.max(0.001) as f32).clamp(0.15, 1.0);
                for (ni, n) in net.nodes.iter().enumerate() {
                    if n.kind != gates::Kind::Dff {
                        continue;
                    }
                    let Some(t0) = self.node_blink.get(&(sid, ni)).copied() else {
                        continue;
                    };
                    let age = t0.elapsed().as_secs_f32();
                    if age > dur {
                        continue;
                    }
                    // fast attack (instant), slow decay — brightness peaks at age 0
                    let a = (1.0 - age / dur).powf(1.6);
                    let col = th.good.gamma_multiply(0.25 + 0.75 * a);
                    let rr = Rect::from_min_max(
                        self.to_screen(Pos2::new(o[0] + n.x - 4.0, o[1] + n.y - 4.0)),
                        self.to_screen(Pos2::new(o[0] + n.x + n.w + 4.0, o[1] + n.y + n.h + 4.0)),
                    );
                    let wdt = 1.5 + 1.5 * a;
                    painter.rect_stroke(rr, 4.0, Stroke::new(wdt, col), egui::StrokeKind::Middle);
                    // keep animating the fade until the flash expires
                    ctx.request_repaint();
                }
            }
        }

        // Wires and connected pins are highlighted as one net, above other traces.
        let highlight = self.lay.highlight(self.hover_net, self.hover_port);
        let sel_key = self.selected.as_ref().map(|l| loc_key(l));
        for (i, w) in self.lay.wires.iter().enumerate() {
            if !polyline_visible(&w.pts, world_vis) {
                continue;
            }
            let col = th.wire(pal_rgb(w.color));
            let hot = sel_key.as_deref() == Some(loc_key(&w.loc).as_str());
            let pts: Vec<Pos2> = w
                .pts
                .iter()
                .map(|p| self.to_screen(Pos2::new(p.x, p.y)))
                .collect();
            if pts.len() >= 2 {
                painter.add(egui::Shape::line(
                    pts,
                    Stroke::new(
                        if hot {
                            2.8
                        } else if w.bold {
                            2.4
                        } else {
                            1.2
                        },
                        col,
                    ),
                ));
            }
        }
        for (_, w) in self
            .lay
            .wires
            .iter()
            .enumerate()
            .filter(|(i, _)| highlight.wires[*i])
        {
            if !polyline_visible(&w.pts, world_vis) || w.pts.len() < 2 {
                continue;
            }
            let pts: Vec<Pos2> = w
                .pts
                .iter()
                .map(|p| self.to_screen(Pos2::new(p.x, p.y)))
                .collect();
            painter.add(egui::Shape::line(pts.clone(), Stroke::new(6.0, th.board)));
            painter.add(egui::Shape::line(pts, Stroke::new(3.2, th.accent)));
        }
        if self.hover_net.is_some() || self.hover_port.is_some() {
            let endpoints: std::collections::HashSet<_> = self
                .lay
                .wires
                .iter()
                .zip(&highlight.wires)
                .filter(|(_, hot)| **hot)
                .flat_map(|(w, _)| w.pts.first().into_iter().chain(w.pts.last()))
                .map(|p| (p.x.to_bits(), p.y.to_bits()))
                .collect();
            for (&sid, net) in &self.lay.gates {
                let Some(origin) = self.lay.gate_origin.get(&sid) else {
                    continue;
                };
                for n in &net.nodes {
                    let x = match n.kind {
                        gates::Kind::Input => n.x,
                        gates::Kind::Output => n.x + n.w,
                        _ => continue,
                    };
                    let anchor = (origin[0] + x, origin[1] + n.y + n.h / 2.0);
                    if endpoints.contains(&(anchor.0.to_bits(), anchor.1.to_bits())) {
                        let r = Rect::from_min_max(
                            self.to_screen(Pos2::new(origin[0] + n.x - 2.5, origin[1] + n.y - 2.5)),
                            self.to_screen(Pos2::new(
                                origin[0] + n.x + n.w + 2.5,
                                origin[1] + n.y + n.h + 2.5,
                            )),
                        );
                        painter.rect_stroke(
                            r,
                            3.0,
                            Stroke::new(1.5, th.accent),
                            egui::StrokeKind::Middle,
                        );
                    }
                }
            }
        }
        if let Some((sid, src)) = self.hover_gate_wire {
            if let (Some(net), Some(origin)) =
                (self.lay.gates.get(&sid), self.lay.gate_origin.get(&sid))
            {
                let canvas = EguiCanvas {
                    painter,
                    origin: self.to_screen(Pos2::new(origin[0], origin[1])),
                    k: zoom,
                };
                draw_gate_wire_highlight(&canvas, net, src, th.board, th.accent);
            }
        }
        // Bus widths, in the notation digital diagrams actually use: a tick across the
        // trace and the bit count. A bus drawn as one plain line claims a single signal;
        // a bus drawn as eight claims eight. One tick per net says it once.
        if zoom > 0.35 {
            for w in self.lay.wires.iter().filter(|w| w.bus_mark && w.width >= 2) {
                if !polyline_visible(&w.pts, world_vis) {
                    continue;
                }
                let col = th.wire(pal_rgb(w.color));
                if let Some((a, b)) = longest_trace(&w.pts) {
                    let (sa, sb) = (
                        self.to_screen(Pos2::new(a.x, a.y)),
                        self.to_screen(Pos2::new(b.x, b.y)),
                    );
                    let span = sb - sa;
                    if span.length() < 26.0 {
                        continue;
                    }
                    let dir = span / span.length().max(1e-3);
                    let mid = Pos2::new((sa.x + sb.x) * 0.5, (sa.y + sb.y) * 0.5);
                    let nrm = egui::vec2(-dir.y, dir.x);
                    painter.line_segment(
                        [mid + nrm * 5.5 - dir * 2.5, mid - nrm * 5.5 + dir * 2.5],
                        Stroke::new(1.3, col),
                    );
                    let n = w.width.to_string();
                    if nrm.y < 0.0 {
                        painter.text(
                            mid + nrm * 7.5,
                            egui::Align2::CENTER_BOTTOM,
                            &n,
                            egui::FontId::monospace(11.0),
                            col,
                        );
                    } else {
                        painter.text(
                            mid + nrm * 7.5,
                            egui::Align2::CENTER_TOP,
                            &n,
                            egui::FontId::monospace(11.0),
                            col,
                        );
                    }
                }
            }
        }
        for (i, d) in self.lay.dots.iter().enumerate() {
            if !world_vis.contains(Pos2::new(d.pos.x, d.pos.y)) {
                continue;
            }
            let p = self.to_screen(Pos2::new(d.pos.x, d.pos.y));
            painter.circle_filled(
                p,
                if highlight.dots[i] { 4.0 } else { 2.6 },
                if highlight.dots[i] {
                    th.accent
                } else {
                    th.wire(pal_rgb(d.color))
                },
            );
        }

        // ports with live values
        for (i, p) in self.lay.ports.iter().enumerate() {
            if !world_vis.contains(Pos2::new(p.pos.x, p.pos.y)) {
                continue;
            }
            let sp = self.to_screen(Pos2::new(p.pos.x, p.pos.y));
            let hot = self.hover_port == Some(i) || highlight.ports[i];
            let is_out = p.dir == "output";
            let v = self.sim.read(&p.loc);
            if hot {
                painter.circle_filled(sp, 7.0, th.board);
                painter.circle_stroke(sp, 6.0, Stroke::new(2.0, th.accent));
            }
            if p.loc.w == 1 {
                let bc = if v.top() { th.pin_on } else { th.pin_off };
                painter.circle_filled(sp, if hot { 4.6 } else { 3.4 }, bc);
            } else {
                let body = if is_out { th.out_body } else { th.in_body };
                painter.circle_filled(
                    sp,
                    if hot { 4.6 } else { 3.4 },
                    if hot { th.text } else { body },
                );
            }
            if let Some(pl) = pills.iter().find(|pl| pl.port == i) {
                // The lines were laid out for the frame, and the rectangle they occupy is
                // the same one a click was tested against.
                let col = if hot {
                    th.text
                } else if is_out {
                    th.out_text
                } else {
                    th.in_text
                };
                let mut y = pl.rect.min.y;
                for g in &pl.galleys {
                    let gx = if pl.is_out {
                        pl.rect.max.x - g.rect.width()
                    } else {
                        pl.rect.min.x
                    };
                    let row = Rect::from_min_size(Pos2::new(gx, y), g.rect.size());
                    painter.rect_filled(row.expand(1.5), 2.0, th.pill);
                    painter.galley(row.min, g.clone(), col);
                    y += g.rect.height() + 1.0;
                }
            }
        }

        // hover identification: outline the hovered gate symbol so it is
        // clear which element the tooltip describes
        if let Some((sid, ni)) = self.hover_gate {
            if let (Some(net), Some(o)) = (self.lay.gates.get(&sid), self.lay.gate_origin.get(&sid))
            {
                let n = &net.nodes[ni];
                let r = Rect::from_min_max(
                    self.to_screen(Pos2::new(o[0] + n.x - 2.5, o[1] + n.y - 2.5)),
                    self.to_screen(Pos2::new(o[0] + n.x + n.w + 2.5, o[1] + n.y + n.h + 2.5)),
                );
                painter.rect_stroke(
                    r,
                    3.0,
                    Stroke::new(1.2, th.accent),
                    egui::StrokeKind::Middle,
                );
            }
        }
        // The search's answer on the picture: what it named, and the boxes that say so.
        if !marks.targets.is_empty() {
            self.paint_search_marks(
                painter,
                rect,
                &marks,
                over_mark.filter(|m| *m != usize::MAX),
            );
            if let Some(d) = marks.dismiss {
                self.paint_search_dismiss(painter, d);
            }
        }
        // An ellipsis over a value is a promise the pointer can keep: while that pill is
        // hovered, the tooltip says the whole number.
        let hover_hidden = self
            .hover_port
            .and_then(|pi| pills.iter().find(|pl| pl.port == pi).and_then(|pl| pl.hidden.clone()));
        if let Some(hp) = resp.hover_pos() {
            if over_mark.is_some() {
                ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
            } else {
                self.canvas_tooltip(ctx, hp, hover_hidden.as_deref());
            }
        }
    }

    /// The minimap panel's rect: a whole-design overview pinned to the bottom
    /// right of the canvas, sized ~26% of the view but never over 240×170 px,
    /// keeping a 10 px margin from the edges. `None` when there is nothing laid
    /// out yet or the view is too small to be worth one.
    fn minimap_rect(&self, area: Rect) -> Option<Rect> {
        let b = self.lay.bounds();
        if b[2] <= 0.0 || b[3] <= 0.0 {
            return None;
        }
        let max_w = (area.width() * 0.26).min(240.0);
        let max_h = (area.height() * 0.30).min(170.0);
        if max_w < 90.0 || max_h < 60.0 {
            return None;
        }
        let k = (max_w / b[2]).min(max_h / b[3]).min(2.0);
        let size = Vec2::new(b[2] * k, b[3] * k);
        Some(Rect::from_min_size(
            area.max - size - Vec2::splat(10.0),
            size,
        ))
    }

    /// Draw the minimap: a flat overview of the whole layout (net routes,
    /// module fills, port pins — no gate internals, no text) plus the current
    /// viewport as an accent rectangle. This is what makes long-distance
    /// navigation possible while zoomed in.
    fn paint_minimap(&self, painter: &egui::Painter, canvas: Rect, mm: Rect, hot: bool) {
        let th = self.th;
        let b = self.lay.bounds();
        let k = mm.width() / b[2].max(1e-3);
        let m2p = |p: Pos2| Pos2::new(mm.min.x + (p.x - b[0]) * k, mm.min.y + (p.y - b[1]) * k);

        // panel behind the overview, slightly translucent over the board
        painter.rect_filled(mm, 4.0, th.tab_bar.gamma_multiply(0.88));

        // wires first, under the chips: one polyline per net, same colors
        for w in &self.lay.wires {
            if w.pts.len() < 2 {
                continue;
            }
            let pts: Vec<Pos2> = w.pts.iter().map(|p| m2p(Pos2::new(p.x, p.y))).collect();
            painter.add(egui::Shape::line(
                pts,
                Stroke::new(1.0, th.wire(pal_rgb(w.color)).gamma_multiply(0.55)),
            ));
        }
        // module boxes over the wiring
        for bx in &self.lay.boxes {
            if bx.is_gen {
                continue;
            }
            let r = Rect::from_min_max(
                m2p(Pos2::new(bx.rect[0], bx.rect[1])),
                m2p(Pos2::new(bx.rect[2], bx.rect[3])),
            );
            let fill = if bx.leaf { th.box_leaf } else { th.box_node };
            painter.rect_filled(r, 1.0, fill.gamma_multiply(0.85));
        }
        // port pins as tiny dots
        for p in &self.lay.ports {
            let col = if p.dir == "output" {
                th.out_body
            } else {
                th.in_body
            };
            painter.circle_filled(m2p(Pos2::new(p.pos.x, p.pos.y)), 1.2, col);
        }

        // viewport: the world rect the canvas currently shows, clipped to the
        // design bounds so the marker stays inside the panel
        let wr =
            Rect::from_min_max(self.to_world(canvas.min), self.to_world(canvas.max)).intersect(
                Rect::from_min_max(Pos2::new(b[0], b[1]), Pos2::new(b[2], b[3])),
            );
        if wr.min.x <= wr.max.x && wr.min.y <= wr.max.y {
            let vr = Rect::from_min_max(m2p(wr.min), m2p(wr.max));
            if vr.width() > 1.0 && vr.height() > 1.0 {
                painter.rect_filled(vr, 1.0, th.accent.gamma_multiply(0.12));
            }
            painter.rect_stroke(
                vr,
                1.0,
                Stroke::new(
                    if hot { 1.6 } else { 1.2 },
                    th.accent.gamma_multiply(if hot { 1.0 } else { 0.7 }),
                ),
                egui::StrokeKind::Middle,
            );
        }

        // frame + quiet label (the label only brightens while hovered)
        painter.rect_stroke(
            mm,
            4.0,
            Stroke::new(1.0, th.border),
            egui::StrokeKind::Middle,
        );
        painter.text(
            mm.min + Vec2::new(5.0, 4.0),
            egui::Align2::LEFT_TOP,
            "minimap",
            egui::FontId::proportional(9.0),
            th.dim.gamma_multiply(if hot { 1.4 } else { 0.9 }),
        );
    }

    /// Handle the minimap's input: click or drag recenters the viewport on the
    /// pressed point (VS Code's minimap gesture), and the wheel zooms in place
    /// while hovering it. Drag keeps following even if the pointer leaves the
    /// panel, because egui holds the drag on this widget until release.
    fn minimap_navigate(&mut self, resp: &egui::Response, mm: Rect, ctx: &Context) {
        let b = self.lay.bounds();
        let k = mm.width() / b[2].max(1e-3);
        let inv = |sp: Pos2| {
            Pos2::new(
                (b[0] + (sp.x - mm.min.x) / k).clamp(b[0], b[2]),
                (b[1] + (sp.y - mm.min.y) / k).clamp(b[1], b[3]),
            )
        };
        if resp.dragged() || resp.drag_started() || resp.clicked() {
            if let Some(pp) = resp.interact_pointer_pos().or_else(|| resp.hover_pos()) {
                self.need_fit = false;
                // center the canvas view on the clicked minimap point
                let wc = inv(pp);
                self.cam = Vec2::new(
                    self.avail.x * 0.5 - wc.x * self.zoom,
                    self.avail.y * 0.5 - wc.y * self.zoom,
                );
            }
        }
        if let Some(sd) = ctx.input(|i| Some(i.smooth_scroll_delta)) {
            if sd.y != 0.0 && resp.hovered() {
                self.need_fit = false;
                let factor = (1.0 + sd.y * 0.0016).max(0.5).min(2.0);
                self.zoom = (self.zoom * factor).clamp(0.05, 4.0);
            }
        }
    }

    /// Floating tooltip naming the kind of thing the pointer is over on the
    /// canvas: a logic-gate symbol (with its current live value), a module
    /// instance, a generate block, or the top module.
    /// The "what is under the pointer" note. `hidden` is the whole value a port's pill had
    /// to shorten, which is exactly what the pointer came to ask for.
    fn canvas_tooltip(&self, ctx: &Context, at: Pos2, hidden: Option<&str>) {
        let th = self.th;
        let mut lines: Vec<(String, String)> = Vec::new();
        if self.hover_port.is_some() || self.hover_net.is_some() {
            let highlight = self.lay.highlight(self.hover_net, self.hover_port);
            let endpoints: Vec<String> = self
                .lay
                .ports
                .iter()
                .zip(&highlight.ports)
                .filter(|(_, connected)| **connected)
                .map(|(p, _)| format!("{}.{}", self.sim.scopes[p.scope].path, p.name))
                .collect();
            let shown = endpoints
                .iter()
                .take(6)
                .cloned()
                .collect::<Vec<_>>()
                .join(", ");
            let suffix = if endpoints.len() > 6 {
                format!(" +{} more", endpoints.len() - 6)
            } else {
                String::new()
            };
            let title = if let Some(pi) = self.hover_port {
                let p = &self.lay.ports[pi];
                // The pill on the board had to shorten this value; the pointer is here to
                // unshorten it, so the tooltip writes it whole, in groups of four.
                let whole = hidden.map(|h| layout::group_value(h, 4)).unwrap_or_else(|| {
                    self.sim.read(&p.loc).fmt_compact()
                });
                format!(
                    "{} — {}.{} · {}",
                    p.dir,
                    self.sim.scopes[p.scope].path,
                    p.name,
                    whole
                )
            } else {
                {
                    let w = &self.lay.wires[self.hover_net.unwrap()];
                    let hi = w.loc.lo + w.loc.w.saturating_sub(1);
                    match w.width {
                        0 | 1 => format!("net — {}", w.label),
                        n => format!(
                            "net — {} [{}:{}] · {} bits",
                            w.label,
                            hi,
                            w.loc.lo,
                            n.to_string()
                        ),
                    }
                }
            };
            lines.push((
                title,
                if endpoints.is_empty() {
                    "click to inspect".into()
                } else {
                    format!("Connected: {shown}{suffix}")
                },
            ));
        } else if let Some((sid, src)) = self.hover_gate_wire {
            let net = &self.lay.gates[&sid];
            let node = &net.nodes[src];
            let name = node
                .sig
                .as_deref()
                .filter(|s| !s.is_empty())
                .unwrap_or(&node.label);
            lines.push((
                format!("logic trace — {name}"),
                format!("{} connected symbol(s)", gate_wire_nodes(net, src).len()),
            ));
        } else if let Some((sid, ni)) = self.hover_gate {
            let Some(net) = self.lay.gates.get(&sid) else {
                return;
            };
            let Some(n) = net.nodes.get(ni) else { return };
            let (what, why) = n.kind.describe();
            // A summary box is named for the signal it drives, so the hover text
            // is where "12 gates and 3 registers hide inside it" still gets said.
            let note = net.summary_note(ni);
            let mut title = match n.kind {
                gates::Kind::Input | gates::Kind::Output | gates::Kind::Tap => {
                    format!(
                        "{} — {}",
                        what,
                        if n.label.is_empty() { "?" } else { &n.label }
                    )
                }
                _ if note.is_some() => n.label.clone(),
                _ => what.to_string(),
            };
            if n.bits > 1 {
                title = format!("{title} [{}-bit]", n.bits);
            }
            let mut detail = match &note {
                Some(note) => note.clone(),
                None => why.to_string(),
            };
            if n.summary_target.is_some() && note.is_none() {
                detail = "Click to inspect the detailed logic".to_string();
            }
            if let Some(lv) = gates::live_value(&self.sim, sid, n) {
                if !lv.text.is_empty() {
                    detail = format!("{detail} · value {}", lv.text);
                }
            }
            lines.push((title, detail));
        } else if let Some(sid) = self.hover_box {
            if sid >= self.sim.scopes.len() {
                return;
            }
            let sc = &self.sim.scopes[sid];
            if sid == self.sim.top {
                lines.push((
                    format!("top module — {}", sc.name),
                    format!(
                        "{} port(s) · {} instance(s) · double-click a chip to dive in",
                        sc.ports.len(),
                        sc.children.len()
                    ),
                ));
            } else if sc.is_gen {
                lines.push((
                    format!("generate block — {}", sc.name),
                    "instances created by a generate loop".to_string(),
                ));
            } else if sc.children.is_empty() {
                lines.push((
                    format!(
                        "module instance — {}",
                        if sc.module == sc.name {
                            sc.module.clone()
                        } else {
                            format!("{}.{}", sc.name, sc.module)
                        }
                    ),
                    format!("{} port(s) · double-click to dive in", sc.ports.len()),
                ));
            } else {
                lines.push((
                    format!("module instance — {}.{}", sc.name, sc.module),
                    format!(
                        "contains {} sub-instance(s) · double-click to dive in",
                        sc.children.len()
                    ),
                ));
            }
            // The other way out of a chip: Ctrl+Click opens the source that declares
            // the module it instantiates. Only said of the chip a click would act on,
            // and only when a declaration was actually found.
            if let Some((_, t)) = self.board_follow.as_ref().filter(|(s, _)| *s == sid) {
                if let Some(last) = lines.last_mut() {
                    last.1 = format!(
                        "{} · Ctrl+Click: the module's own source, {}:{} (module {})",
                        last.1,
                        short_name(&t.path),
                        t.def.line,
                        t.def.name
                    );
                }
            }
        }
        if lines.is_empty() {
            return;
        }
        egui::Area::new(egui::Id::new("svboard-canvas-tip"))
            .fixed_pos(at + Vec2::new(14.0, 12.0))
            .order(egui::Order::Tooltip)
            .constrain(true)
            .show(ctx, |ui| {
                egui::Frame::new()
                    .fill(th.sidebar)
                    .stroke(Stroke::new(1.0, th.border))
                    .corner_radius(egui::CornerRadius::same(6))
                    .inner_margin(egui::Margin::symmetric(10, 7))
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(0.0, 2.0);
                        // A whole 128-bit value is longer than any chip it came off; the
                        // note has to be allowed to be wide, and to break the line.
                        ui.set_max_width(520.0);
                        for (t, d) in lines {
                            ui.label(egui::RichText::new(t).strong().color(th.text));
                            if !d.is_empty() {
                                ui.label(egui::RichText::new(d).small().color(th.dim));
                            }
                        }
                    });
            });
    }

    /// The waveform panel: the header row of tools, the traces, and the keys
    /// the panel owns. One body drawn in two places — the bottom dock and the
    /// detached window (`waves_detached`) — so detaching cannot lose a button,
    /// a hover or a keystroke.
    fn waves_panel_body(&mut self, ui: &mut egui::Ui) {
        let th = self.th;
        ui.horizontal(|ui| {
            header(ui, &th, "WAVEFORMS");
            if !self.watches.is_empty() {
                let ev: usize = self.watches.iter().map(|w| w.ev.len()).sum();
                ui.label(
                    egui::RichText::new(format!(
                        "{} traces · {} recorded changes",
                        self.watches.len(),
                        ev
                    ))
                    .small()
                    .color(th.dim),
                );
                let dropped: usize = self.watches.iter().map(|w| w.dropped).sum();
                if dropped > 0 {
                    ui.label(
                        egui::RichText::new(format!("{dropped} older changes dropped"))
                            .small()
                            .color(th.warn),
                    )
                    .on_hover_text(
                        "The panel keeps a fixed number of changes per trace and \
                         discards the oldest ones. It says so rather than quietly \
                         showing a shorter history: clear signals you are not using, \
                         or export what you have (Export VCD) and re-run.",
                    );
                }
            }
            if let Some(p) = self.wave_file.clone() {
                // say what is on screen: a panel showing someone
                // else's file must not look like a live capture
                ui.label(
                    egui::RichText::new(format!(
                        "reading {}",
                        p.rsplit('/').next().unwrap_or(&p)
                    ))
                    .small()
                    .color(th.warn),
                )
                .on_hover_text(
                    "These rows were read out of a file. They zoom, mark, search and \n\
                     print like rows the panel recorded itself, but they are not \n\
                     wired to the running design: watching a signal, exporting, or \n\
                     re-reading the file from the design's rows waits until live.",
                );
                if ui
                    .small_button("live")
                    .on_hover_text(
                        "go back to the running design's rows (they are kept, with \n\
                         everything already recorded in them)",
                    )
                    .clicked()
                {
                    self.waves_back_to_live();
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if icon_button(ui, &th, Icon::Close, "Hide Waveforms", 22.0, None)
                    .clicked()
                {
                    self.show_waves = false;
                    self.cfg.set(
                        true,
                        "window.showWaveforms",
                        Some(serde_json::json!(false)),
                    );
                }
                // one panel, two addresses: the header carries it between the
                // bottom dock and its own window without losing a row or a mark
                if icon_button(
                    ui,
                    &th,
                    Icon::Detach,
                    if self.waves_detached {
                        "put the waveform panel back at the bottom of the window"
                    } else {
                        "detach the waveform panel into a window of its own"
                    },
                    22.0,
                    None,
                )
                .clicked()
                {
                    self.waves_detached = !self.waves_detached;
                    self.save_session();
                }
                if ui
                    .small_button("clear")
                    .on_hover_text("remove every signal from the waveform panel")
                    .clicked()
                {
                    self.watches.clear();
                    self.wview.marker_fs = None;
                    self.wview.ref_fs = None;
                    self.wview.hits.clear();
                    self.status = "waveforms cleared".into();
                }
                if let Some(m) = self.wview.marker_fs {
                    let now = self.sim.time_fs_i64();
                    ui.label(
                        egui::RichText::new(format!(
                            "marker {} (Δ {})",
                            waves::fmt_t(m),
                            waves::fmt_t(m - now)
                        ))
                        .small()
                        .color(th.warn),
                    )
                    .on_hover_text(
                        "Right-click the waves to drop a marker; it snaps to the \
                         nearest transition of the trace you clicked. The value \
                         column then reads every trace at the marker. Click clear, \
                         or add a marker far to the right, to get rid of it.",
                    );
                }
                if ui
                    .small_button("follow")
                    .on_hover_text(
                        "keep the newest edge of every trace at the right edge",
                    )
                    .clicked()
                {
                    let now = self.wave_now_fs;
                    self.wview.follow_now(now);
                }
                if ui
                    .small_button("now")
                    .on_hover_text(
                        "jump the window to the newest time the panel is showing",
                    )
                    .clicked()
                {
                    let now = self.wave_now_fs;
                    self.wview.jump_to(now);
                }
                if ui
                    .small_button("fit")
                    .on_hover_text(
                        "zoom so the whole recorded history of every trace fits",
                    )
                    .clicked()
                {
                    let w = ui.available_width();
                    self.wview.fit(&self.watches, w.max(200.0));
                }
                if icon_button(
                    ui,
                    &th,
                    Icon::EdgePrev,
                    "park the marker on the earlier change of any watch (,)",
                    22.0,
                    None,
                )
                .clicked()
                {
                    self.jump_edge(true);
                }
                if icon_button(
                    ui,
                    &th,
                    Icon::EdgeNext,
                    "park the marker on the next change of any watch (.)",
                    22.0,
                    None,
                )
                .clicked()
                {
                    self.jump_edge(false);
                }
                let marker = self.wview.marker_fs.is_some();
                if icon_button(
                    ui,
                    &th,
                    Icon::Marker,
                    "put a marker at the right edge of the window, or clear it (m)",
                    22.0,
                    if marker { Some(th.warn) } else { None },
                )
                .clicked()
                {
                    self.toggle_marker();
                }
                if let Some(r) = self.wview.ref_fs {
                    // the duration the two bars enclose, spelled out
                    let (txt, tip) = match self.wview.marker_fs {
                        Some(m) => (
                            format!("\u{394} {}", waves::fmt_t(m - r)),
                            "Shift+right-click the waves to put a second, quieter bar down: \n\
                             the marker then measures from there to here, and the panel \n\
                             writes the duration between the two."
                                .to_string(),
                        ),
                        None => (
                            format!("measuring from {}", waves::fmt_t(r)),
                            "No marker yet: put one (m or right-click) to read the \n\
                             duration from this bar to the marker.".to_string(),
                        ),
                    };
                    ui.label(egui::RichText::new(txt).small().color(th.warn))
                        .on_hover_text(tip);
                    if ui
                        .small_button("\u{394}\u{00d7}")
                        .on_hover_text("clear the measure-from bar")
                        .clicked()
                    {
                        self.wview.ref_fs = None;
                    }
                }
                let te = ui.add_sized(
                    [78.0, 18.0],
                    egui::TextEdit::singleline(&mut self.wave_goto)
                        .hint_text("time\u{2026}")
                        .font(egui::TextStyle::Monospace),
                );
                let enter = te.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if enter || ui.small_button("go").clicked() {
                    self.goto_wave_time();
                }
                if !self.wview.hits.is_empty() {
                    let n = self.wview.hits.len();
                    ui.label(
                        egui::RichText::new(format!("{n} marks"))
                            .small()
                            .color(th.warn),
                    )
                    .on_hover_text(
                        "Places where a watched row became the searched value, \n\
                         ticked along the bottom of the axis. The arrows step \n\
                         through them; clear them to search one at a time.",
                    );
                    if ui
                        .small_button("marks\u{00d7}")
                        .on_hover_text("clear the marks")
                        .clicked()
                    {
                        self.wview.hits.clear();
                        self.status = "marks cleared".into();
                    }
                }
                let se = ui.add_sized(
                    [72.0, 18.0],
                    egui::TextEdit::singleline(&mut self.wave_search)
                        .hint_text("value\u{2026}")
                        .font(egui::TextStyle::Monospace),
                );
                let sent =
                    se.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let marks = !self.wview.hits.is_empty();
                if ui
                    .small_button("\u{25c0}")
                    .on_hover_text(if marks {
                        "previous marked place"
                    } else {
                        "previous place a watched row became this value"
                    })
                    .clicked()
                {
                    if marks {
                        self.jump_wave_hit(true);
                    } else {
                        self.search_wave(true);
                    }
                }
                if ui
                    .small_button("\u{25b6}")
                    .on_hover_text(if marks {
                        "next marked place"
                    } else {
                        "next place a watched row became this value"
                    })
                    .clicked()
                {
                    if marks {
                        self.jump_wave_hit(false);
                    } else {
                        self.search_wave(false);
                    }
                }
                if sent
                    || ui
                        .small_button("mark")
                        .on_hover_text(
                            "tick every place a watched row became this value. \n\
                             A value is matched however the row is printed, so \n\
                             0c, 8'h0c and 12 all find the same row, and x / z \n\
                             find the undefined ones.",
                        )
                        .clicked()
                {
                    self.mark_wave_hits();
                }
                if icon_button(
                    ui,
                    &th,
                    Icon::FileOpen,
                    "open a VCD into the panel (one this program wrote, or another tool's)",
                    22.0,
                    if self.reading_file() { Some(th.warn) } else { None },
                )
                .clicked()
                {
                    self.open_waves_dialog();
                }
                if self.wave_file.is_none()
                    && icon_button(
                        ui,
                        &th,
                        Icon::Export,
                        "write these traces out as a VCD (next to the design)",
                        22.0,
                        None,
                    )
                    .clicked()
                {
                    self.export_waves_vcd();
                }
                if icon_button(ui, &th, Icon::ZoomIn, "Zoom in (Ctrl+wheel)", 22.0, None)
                    .clicked()
                {
                    self.wview.zoom_by(2.0);
                }
                if icon_button(
                    ui,
                    &th,
                    Icon::ZoomOut,
                    "Zoom out (Ctrl+wheel)",
                    22.0,
                    None,
                )
                .clicked()
                {
                    self.wview.zoom_by(0.5);
                }
                if ui
                    .small_button("row −")
                    .on_hover_text("shorter rows (more traces visible)")
                    .clicked()
                {
                    let h = self.wview.row_h;
                    self.wview.set_row_h(h - 2.0);
                }
                if ui
                    .small_button("row +")
                    .on_hover_text("taller rows (easier to read)")
                    .clicked()
                {
                    let h = self.wview.row_h;
                    self.wview.set_row_h(h + 2.0);
                }
            });
        });
        // The panel is a real interaction target now: the wheel
        // scrolls time, Ctrl+wheel zooms, dragging pans, and the
        // name gutter opens each row's menu.
        let (resp, painter) = ui.allocate_painter(
            Vec2::new(ui.available_width(), ui.available_height().max(40.0)),
            Sense::click_and_drag(),
        );
        let geo = self.paint_waves(&resp, &painter);
        self.wave_hot = resp.rect;
        self.wave_px_per_fs = geo.px_per_fs;
        self.wave_plot_w = geo.plot.width();
        self.wave_now_fs = self
            .watches
            .iter()
            .filter_map(|w| w.last_t())
            .max()
            .unwrap_or(0);
        self.wave_navigate(&resp, &geo);
        self.wave_row_controls(&resp, &geo, ui.ctx());
        self.wave_hotkeys(ui);
    }

    /// The clock keys: `Space` runs and pauses, `1`–`9` throw the switches the
    /// board shows, `→` steps a cycle (Shift the half step). They work from
    /// wherever the keys land — including the detached waveform window, where
    /// the reader watches traces while still driving the clock.
    fn clock_hotkeys(&mut self, ctx: &Context) {
        if ctx.egui_wants_keyboard_input() {
            return;
        }
        ctx.input(|i| {
            if i.key_pressed(egui::Key::Space) {
                self.running = !self.running;
            }
            // 1–9 throw the switches the board shows, in the order it lists them. The
            // layout has advertised this since the beginning; until now the mouse was the
            // only way that worked, which made walking a design through a few states a
            // matter of hunting a two-pixel pin dot with the pointer.
            for (n, k) in PIN_HOTKEYS.iter().enumerate() {
                if i.key_pressed(*k) {
                    self.switch_input(n);
                    break;
                }
            }
            if i.key_pressed(egui::Key::ArrowRight) {
                // Shift takes the half step: → is a full cycle, so the
                // chord has to be read first or it would also step whole.
                if i.modifiers.shift {
                    self.step_half_cycle();
                } else {
                    self.step_cycle();
                }
            }
        });
    }

    /// The GTKWave-style keys that belong to the waveform panel: `,` and `.` park
    /// the marker on the previous / next change, `m` drops or clears one, `Home`
    /// follows the newest edge. They stay scoped to the pointer being over the
    /// panel — `,`, `.` and `m` are ordinary characters to a terminal or a form —
    /// and they travel with the panel into a detached window: the hot rect and
    /// the pointer are both in whichever window drew the panel this frame.
    fn wave_hotkeys(&mut self, ui: &egui::Ui) {
        let ctx = ui.ctx();
        if ctx.egui_wants_keyboard_input() {
            return;
        }
        ctx.input(|i| {
            if wave_key_hot(self.wave_hot, i.pointer.hover_pos()) {
                if i.key_pressed(egui::Key::Comma) {
                    self.jump_edge(true);
                }
                if i.key_pressed(egui::Key::Period) {
                    self.jump_edge(false);
                }
                if i.key_pressed(egui::Key::M) {
                    self.toggle_marker();
                }
                if i.key_pressed(egui::Key::Home) {
                    self.wview.follow_now(self.wave_now_fs);
                    self.status = format!("following {}", waves::fmt_t(self.wave_now_fs));
                }
            }
        });
    }

    /// Paint the waveform panel and hand back the geometry it used, so the row
    /// overlays and the hit tests below cannot drift from what was drawn. The
    /// old panel computed the row arithmetic twice — once here and once in
    /// `wave_row_controls` — which is how the remove buttons ended up off their
    /// rows in the first place.
    fn paint_waves(&mut self, resp: &egui::Response, painter: &egui::Painter) -> waves::Geo {
        let now = self.sim.time_fs_i64();
        if self.wview.follow {
            self.wview.t_right_fs = now;
        }
        waves::paint(
            painter,
            resp.rect,
            &self.watches,
            &self.wview,
            &self.th,
            now,
        )
    }

    /// Time scroll, Ctrl+wheel zoom, drag to pan, row scroll. No keys: `Space`
    /// and `→` drive the simulation from anywhere in the app, and the panel is
    /// not a text focus, so a bare `,` or `.` here would be a guess about where
    /// the user meant it. The waveform keys GTKWave-style arrive with the
    /// marker and edge search, which need a focus target of their own.
    fn wave_navigate(&mut self, resp: &egui::Response, geo: &waves::Geo) {
        if self.watches.is_empty() || geo.px_per_fs <= 0.0 {
            return;
        }
        let name_w = self.wview.name_w;
        let ptr = resp.interact_pointer_pos();
        let over_plot = ptr.is_some_and(|p| p.x >= resp.rect.min.x + name_w);
        if resp.hovered() {
            let (zoom, sc, shift) = resp.ctx.input(|i| {
                (
                    i.zoom_delta(),
                    i.smooth_scroll_delta,
                    i.modifiers.shift || i.modifiers.command,
                )
            });
            if zoom != 1.0 {
                match ptr {
                    Some(p) => {
                        self.wview
                            .zoom_about(zoom as f64, p.x, geo.plot.max.x, geo.px_per_fs)
                    }
                    None => self.wview.zoom_by(zoom as f64),
                }
            } else if sc.y != 0.0 {
                if over_plot && !shift {
                    // Wheel over the waves scrolls time: scrolling down moves
                    // the window towards the past, so the traces slide right,
                    // the same direction a page scrolls.
                    self.wview.pan_px(-sc.y, geo.px_per_fs);
                } else {
                    let h = self.watches.len() as f32 * (self.wview.row_h + 1.0);
                    let s = self.wview.scroll + sc.y;
                    self.wview.set_scroll(s, h, geo.plot.height());
                }
            }
            if sc.x != 0.0 && over_plot {
                self.wview.pan_px(sc.x, geo.px_per_fs);
            }
        }
        if resp.dragged() {
            let d = resp.drag_delta();
            if d.x != 0.0 {
                self.wview.pan_px(d.x, geo.px_per_fs);
            }
            if d.y != 0.0 {
                let h = self.watches.len() as f32 * (self.wview.row_h + 1.0);
                let s = self.wview.scroll + d.y;
                self.wview.set_scroll(s, h, geo.plot.height());
            }
        }
        if resp.secondary_clicked() && ptr.is_some_and(|p| p.x >= resp.rect.min.x + name_w) {
            // Right-click on the waves drops the marker. If the click landed on
            // a trace, the marker snaps to that trace's nearest transition:
            // a marker a few pixels off an edge prints a value that looks
            // wrong and is technically correct, which is the worst outcome.
            if let Some(p) = ptr {
                let t = geo.t_of(p.x);
                let snapped = match geo.row_at(p.y) {
                    Some(ti) => self.watches.get(ti).and_then(|w| w.nearest_edge(t)),
                    None => None,
                };
                let shift = resp.ctx.input(|i| i.modifiers.shift);
                if shift {
                    // Shift+right-click: the point a duration is measured from.
                    // It snaps like the marker, because a pair of bars that are
                    // each a few pixels off an edge measures a wrong-looking
                    // duration that is technically correct.
                    self.wview.ref_fs = Some(snapped.unwrap_or(t));
                } else {
                    self.wview.marker_fs = Some(snapped.unwrap_or(t));
                }
            }
        }
    }

    /// True while the panel's rows came from a VCD rather than from the running
    /// design. Everything that would put an engine row on screen asks this.
    fn reading_file(&self) -> bool {
        self.wave_file.is_some()
    }

    /// While a file is on screen, an action that would add an engine row is
    /// refused out loud. A row of the running design dropped into the middle of
    /// a capture someone is reading is worse than a no-op: it reads as if the
    /// file contained it.
    fn refuse_while_reading_file(&mut self, what: &str) -> bool {
        let Some(p) = self.wave_file.clone() else {
            return false;
        };
        self.status = format!(
            "the panel is reading {p}; click live first, so {what} is not done to a file's rows"
        );
        true
    }

    fn open_waves_dialog(&mut self) {
        let root = self.project_root.clone();
        self.start_dialog(dialogs::Kind::Wave, move || {
            let mut dlg = rfd::FileDialog::new()
                .set_title("Open waveform file")
                .add_filter("VCD", &["vcd"])
                .add_filter("All files", &["*"]);
            if let Some(r) = &root {
                dlg = dlg.set_directory(r);
            }
            dialogs::picked(dlg.pick_file())
        });
    }

    /// Read a VCD into the panel. The engine rows are stashed rather than
    /// dropped: `live` puts them back with everything already recorded intact,
    /// which is the one thing a re-simulation could not give back.
    fn load_waves_vcd(&mut self, p: &std::path::Path) {
        let path = p.to_string_lossy().to_string();
        let f = match vcd::read(&path) {
            Ok(f) => f,
            Err(e) => {
                self.status = format!("cannot read {path}: {e}");
                return;
            }
        };
        let (rows, ev, t0, t1) = (f.traces.len(), f.events(), f.t0_fs, f.t1_fs);
        let notes = f.notes.clone();
        if self.wave_file.is_none() {
            self.wave_live = std::mem::take(&mut self.watches);
        }
        self.watches = f.traces;
        self.wave_file = Some(path.clone());
        self.wview.marker_fs = None;
        self.wview.ref_fs = None;
        self.wview.hits.clear();
        let w = self.wave_plot_w.max(200.0);
        self.wview.fit(&self.watches, w);
        self.show_waves = true;
        let note = if notes.is_empty() {
            String::new()
        } else {
            format!("; {}", notes.join("; "))
        };
        self.status = format!(
            "reading {path}: {} row(s), {} change(s), {} to {}{note}",
            rows,
            ev,
            waves::fmt_t(t0),
            waves::fmt_t(t1)
        );
    }

    /// Put the engine rows back and stop reading a file. The file's rows are
    /// dropped: reopening the file is one click, whereas the panel's own
    /// recording cannot be recreated once it is gone.
    fn waves_back_to_live(&mut self) {
        if self.wave_file.is_none() {
            return;
        }
        self.wave_file = None;
        self.watches = std::mem::take(&mut self.wave_live);
        self.wview.marker_fs = None;
        self.wview.ref_fs = None;
        self.wview.hits.clear();
        let now = self.sim.time_fs_i64();
        self.wview.follow_now(now);
        self.status = format!("back to the running design: {} row(s)", self.watches.len());
    }

    /// Write the panel's recording out as a VCD.
    ///
    /// The file lands next to the design and the status says where, because the
    /// useful question after "exported" is "which file". It is the capture the
    /// panel drew, not a fresh run of the design, so it begins where the recording
    /// began.
    fn export_waves_vcd(&mut self) {
        if self.reading_file() {
            self.status = format!(
                "these rows came from {} already; export writes what this run recorded",
                self.wave_file.clone().unwrap_or_default()
            );
            return;
        }
        if self.watches.is_empty() {
            self.status = "nothing to export: the panel has no traces".into();
            return;
        }
        let root = self
            .project_root
            .clone()
            .unwrap_or_else(|| std::path::PathBuf::from("."));
        let stem: String = self
            .cur_key
            .clone()
            .unwrap_or_else(|| "waves".into())
            .chars()
            .map(|c| {
                if c.is_alphanumeric() || c == '_' || c == '-' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let path = root.join(format!("{stem}.waves.vcd"));
        let file = match std::fs::File::create(&path) {
            Ok(f) => f,
            Err(e) => {
                self.status = format!("cannot write {}: {e}", path.display());
                return;
            }
        };
        match vcd::write_traces(std::io::BufWriter::new(file), &self.sim, &self.watches) {
            Ok(r) => {
                let skipped = if r.skipped.is_empty() {
                    String::new()
                } else {
                    format!("; not exportable: {}", r.skipped.join(", "))
                };
                self.status = format!(
                    "wrote {} signal(s), {} change(s) to {}{skipped}",
                    r.rows,
                    r.changes,
                    path.display()
                );
            }
            Err(e) => self.status = format!("cannot write {}: {e}", path.display()),
        }
    }

    /// Move the marker to the next/previous change of *any* watched trace.
    ///
    /// Edge search runs over the whole watch list rather than one row: the
    /// transition worth stopping at is usually on a different signal than the
    /// one under the cursor, and the marker is shared.
    fn jump_edge(&mut self, back: bool) {
        let from = self.wview.marker_fs.unwrap_or(self.wview.t_right_fs);
        let to = if back {
            self.watches.iter().filter_map(|w| w.prev_edge(from)).max()
        } else {
            self.watches.iter().filter_map(|w| w.next_edge(from)).min()
        };
        match to {
            Some(t) => {
                self.wview.follow = false;
                self.wview.marker_fs = Some(t);
                self.wview
                    .ensure_visible(t, self.wave_px_per_fs, self.wave_plot_w);
                self.status = format!(
                    "{} edge at {}",
                    if back { "previous" } else { "next" },
                    waves::fmt_t(t)
                );
            }
            None => {
                self.status = format!(
                    "no {} edge after {}",
                    if back { "earlier" } else { "later" },
                    waves::fmt_t(from)
                )
            }
        }
    }

    /// Drop the marker at the right edge of the window, or clear it if one is
    /// already parked there.
    fn toggle_marker(&mut self) {
        match self.wview.marker_fs {
            Some(t) if (t - self.wview.t_right_fs).abs() < 2 => {
                self.wview.marker_fs = None;
                self.status = "marker cleared".into();
            }
            _ => {
                let t = self.wview.t_right_fs;
                self.wview.marker_fs = Some(t);
                self.status = format!("marker at {}", waves::fmt_t(t));
            }
        }
    }

    /// Give a row a colour of its own. `None` returns it to the palette slot its
    /// position earns, which is what makes this reversible rather than sticky.
    fn set_row_color(&mut self, i: usize, c: Option<usize>) {
        let Some(w) = self.watches.get_mut(i) else {
            return;
        };
        w.color = c;
        self.status = format!(
            "{}: {}",
            w.name,
            c.map(|k| format!("palette slot {}", k + 1))
                .unwrap_or_else(|| "auto colour".into())
        );
    }

    /// Move a row up/down in the panel. Order is part of a view: a bus grouped
    /// with its strobe reads as one thing, and the order is what the session
    /// restores, so arranging rows once should not have to happen again tomorrow.
    fn move_row(&mut self, i: usize, delta: isize) {
        let n = self.watches.len();
        if i >= n {
            return;
        }
        let j = if delta < 0 {
            i as isize - delta.abs() as isize
        } else {
            i as isize + delta
        };
        if j < 0 || j as usize >= n {
            return;
        }
        let item = self.watches.remove(i);
        self.watches.insert(j as usize, item);
        self.status = format!("moved {} to row {}", self.watches[j as usize].name, j + 1);
    }

    /// Name a row. An empty label clears it back to the shortened hierarchical
    /// name; the real name is never touched, because it is what the inspector,
    /// the copy action and a VCD export use.
    fn set_row_alias(&mut self, i: usize, alias: Option<&str>) {
        let Some(w) = self.watches.get_mut(i) else {
            return;
        };
        let clean = alias
            .map(|a| a.trim().to_string())
            .filter(|a| !a.is_empty());
        match clean {
            Some(a) => {
                w.alias = Some(a.clone());
                self.status = format!("row labeled {a} ({})", w.name);
            }
            None => {
                w.alias = None;
                self.status = format!("row label cleared ({})", w.name);
            }
        }
    }

    /// Search every watched row for the next/previous moment it *became* the
    /// typed value, and park the marker there. Searching across all watches, like
    /// edge search: the transition worth stopping at is rarely on the row the
    /// cursor happens to be over.
    fn search_wave(&mut self, back: bool) {
        let want = self.wave_search.trim().to_string();
        if want.is_empty() {
            self.status = "type what to search for: 1, 0c, 8'h0c, 12, x, z".into();
            return;
        }
        let from = self.wview.marker_fs.unwrap_or(self.wview.t_right_fs);
        let best = self
            .watches
            .iter()
            .filter_map(|w| w.find_value(from, &want, back).map(|t| (t, w.name.clone())))
            .reduce(|a, b| {
                if back {
                    if b.0 > a.0 { b } else { a }
                } else if b.0 < a.0 {
                    b
                } else {
                    a
                }
            });
        match best {
            Some((t, name)) => {
                self.wview.follow = false;
                self.wview.marker_fs = Some(t);
                self.wview
                    .ensure_visible(t, self.wave_px_per_fs, self.wave_plot_w);
                self.status = format!(
                    "{} \u{201c}{want}\u{201d} on {name} at {}",
                    if back { "previous" } else { "next" },
                    waves::fmt_t(t)
                );
            }
            None => {
                self.status = format!(
                    "no watched row became \u{201c}{want}\u{201d} {} the marker",
                    if back { "before" } else { "after" }
                )
            }
        }
    }

    /// Mark *every* time any watched row became the typed value, as ticks along
    /// the axis. One-at-a-time search answers "where is the next one"; this
    /// answers "how often, and where", which is what makes a burst, a stall or a
    /// glitch pattern visible without clicking through it.
    fn mark_wave_hits(&mut self) {
        let want = self.wave_search.trim().to_string();
        if want.is_empty() {
            self.status = "type what to mark: 1, 0c, 8'h0c, 12, x, z".into();
            return;
        }
        let mut hits: Vec<i64> = self
            .watches
            .iter()
            .flat_map(|w| w.hits_for(&want))
            .collect();
        hits.sort_unstable();
        hits.dedup();
        let n = hits.len();
        self.wview.hits = hits;
        self.status = if n == 0 {
            format!("nothing watched ever became \u{201c}{want}\u{201d}")
        } else {
            format!("marked {n} place(s) where a watched row became \u{201c}{want}\u{201d}")
        };
    }

    /// Step the marker between the marked places.
    fn jump_wave_hit(&mut self, back: bool) {
        let from = self.wview.marker_fs.unwrap_or(self.wview.t_right_fs);
        let hits = self.wview.hits.clone();
        let to = if back {
            hits.iter().rev().find(|t| **t < from).copied()
        } else {
            hits.iter().find(|t| **t > from).copied()
        };
        match to {
            Some(t) => {
                self.wview.follow = false;
                self.wview.marker_fs = Some(t);
                self.wview
                    .ensure_visible(t, self.wave_px_per_fs, self.wave_plot_w);
                self.status = format!("mark at {}", waves::fmt_t(t));
            }
            None => self.status = "no more marks that way".into(),
        }
    }

    /// Park the marker on a typed time (`287ns`, `1.5 us`, `30ps`, or a bare
    /// `287` in ns) and pan the window if it was off screen. This is how a user
    /// gets to the moment another tool named: the log says 1432 ns and the panel
    /// is showing 300–400 ns.
    fn goto_wave_time(&mut self) {
        let raw = self.wave_goto.trim().to_string();
        if raw.is_empty() {
            self.status = "type a time to go to: 287ns, 1.5us, 30ps (a bare number is ns)".into();
            return;
        }
        match waves::parse_time(&raw) {
            Some(t) => {
                self.wview.marker_fs = Some(t);
                self.wview
                    .ensure_visible(t, self.wave_px_per_fs, self.wave_plot_w);
                self.status = format!("marker at {}", waves::fmt_t(t));
            }
            None => {
                self.status =
                    format!("{raw:?} is not a time: try 287ns, 1.5us, 30ps, or 287 for ns")
            }
        }
    }

    /// The row overlays: a `×` remove button and a right-click menu on the name
    /// gutter (base, invert, copy name, remove). These are real egui widgets on
    /// a hover-order layer, because the panel body itself is a painter.
    fn wave_row_controls(&mut self, resp: &egui::Response, geo: &waves::Geo, ctx: &Context) {
        if self.watches.is_empty() {
            return;
        }
        let th = self.th;
        let r = resp.rect;
        let name_w = self.wview.name_w;
        let watches = &self.watches;
        let mut act: Option<WaveAct> = None;
        egui::Area::new(egui::Id::new("svboard-wave-rows"))
            .fixed_pos(r.min)
            .order(egui::Order::Middle)
            .show(ctx, |ui| {
                for (i, row) in geo.rows.iter().enumerate() {
                    let ti = geo.first + i;
                    if ti >= watches.len() {
                        break;
                    }
                    let cell = Rect::from_min_max(
                        Pos2::new(r.min.x + 2.0, row.min.y),
                        Pos2::new(r.min.x + name_w - 18.0, row.max.y),
                    );
                    let cr = ui
                        .interact(cell, ui.id().with(("wave-row", ti)), Sense::click())
                        .on_hover_text(format!(
                            "{}{}\nright-click: base, invert, colour, label, order, remove",
                            watches[ti].name,
                            watches[ti]
                                .alias
                                .as_ref()
                                .map(|a| format!("  (shown as \u{201c}{a}\u{201d})"))
                                .unwrap_or_default()
                        ))
                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                    let cur = watches[ti].fmt;
                    let inv = watches[ti].invert;
                    cr.context_menu(|ui| {
                        ui.label(egui::RichText::new("value base").small().color(th.dim));
                        ui.horizontal(|ui| {
                            for f in waves::Fmt::ALL {
                                if ui
                                    .selectable_label(cur == f, f.label())
                                    .on_hover_text(format!(
                                        "show {} in {}",
                                        watches[ti].name,
                                        f.label()
                                    ))
                                    .clicked()
                                {
                                    act = Some(WaveAct::Fmt(ti, f));
                                    ui.close();
                                }
                            }
                        });
                        if ui
                            .button(format!("invert: {}", if inv { "on" } else { "off" }))
                            .on_hover_text("draw and print the complement of this trace")
                            .clicked()
                        {
                            act = Some(WaveAct::Invert(ti));
                            ui.close();
                        }
                        if ui.button("copy full name").clicked() {
                            act = Some(WaveAct::Copy(ti));
                            ui.close();
                        }
                        ui.separator();
                        ui.label(egui::RichText::new("this row").small().color(th.dim));
                        ui.horizontal(|ui| {
                            // the palette the schematic already uses, so a row
                            // coloured here matches the same wire on the board
                            if ui
                                .selectable_label(watches[ti].color.is_none(), "auto")
                                .on_hover_text("colour by position in the panel, as now")
                                .clicked()
                            {
                                act = Some(WaveAct::Color(ti, None));
                                ui.close();
                            }
                            for k in 0..PALETTE.len() {
                                let on = watches[ti].color == Some(k);
                                let sb = ui
                                    .add(
                                        egui::Button::new("")
                                            .min_size(Vec2::splat(13.0))
                                            .fill(pal_rgb(k)),
                                    )
                                    .on_hover_text(format!(
                                        "draw this row in palette slot {}{}",
                                        k + 1,
                                        if on { " (now)" } else { "" }
                                    ));
                                if on {
                                    ui.painter().rect_stroke(
                                        sb.rect.expand(1.5),
                                        2.0,
                                        egui::Stroke::new(1.5, th.warn),
                                        egui::StrokeKind::Outside,
                                    );
                                }
                                if sb.clicked() {
                                    act = Some(WaveAct::Color(ti, Some(k)));
                                    ui.close();
                                }
                            }
                        });
                        if ui
                            .button(format!(
                                "label: {}",
                                watches[ti]
                                    .alias
                                    .clone()
                                    .unwrap_or_else(|| "none".to_string())
                            ))
                            .on_hover_text(
                                "give this row a shorter name in the gutter. The real \n\
                                 hierarchical name is unchanged: hover, copy and export \n\
                                 still use it.",
                            )
                            .clicked()
                        {
                            act = Some(WaveAct::Label(ti));
                            ui.close();
                        }
                        ui.horizontal(|ui| {
                            if ui
                                .button("\u{2191}")
                                .on_hover_text("move this row up")
                                .clicked()
                            {
                                act = Some(WaveAct::Move(ti, -1));
                                ui.close();
                            }
                            if ui
                                .button("\u{2193}")
                                .on_hover_text("move this row down")
                                .clicked()
                            {
                                act = Some(WaveAct::Move(ti, 1));
                                ui.close();
                            }
                        });
                        ui.separator();
                        if ui.button("remove").clicked() {
                            act = Some(WaveAct::Remove(ti));
                            ui.close();
                        }
                    });
                    let rect = Rect::from_center_size(
                        Pos2::new(r.min.x + name_w - 10.0, row.center().y),
                        Vec2::splat(13.0),
                    );
                    let xr = ui
                        .put(
                            rect,
                            egui::Button::new(egui::RichText::new("×").small()).frame(false),
                        )
                        .on_hover_text(format!(
                            "remove {} from the waveform panel",
                            watches[ti].name
                        ));
                    if xr.hovered() {
                        ui.painter().circle_filled(rect.center(), 7.5, th.pill);
                    }
                    if xr.clicked() {
                        act = Some(WaveAct::Remove(ti));
                    }
                }
            });
        match act {
            Some(WaveAct::Fmt(i, f)) => {
                if i < self.watches.len() {
                    self.watches[i].fmt = f;
                    self.status = format!("{}: {} base", self.watches[i].name, f.label());
                }
            }
            Some(WaveAct::Invert(i)) => {
                if i < self.watches.len() {
                    self.watches[i].invert = !self.watches[i].invert;
                    self.status = format!(
                        "{}: invert {}",
                        self.watches[i].name,
                        if self.watches[i].invert { "on" } else { "off" }
                    );
                }
            }
            Some(WaveAct::Copy(i)) => {
                if let Some(w) = self.watches.get(i) {
                    let n = w.name.clone();
                    ctx.copy_text(n);
                    self.status = "copied signal name".into();
                }
            }
            Some(WaveAct::Remove(i)) => self.remove_watch(i),
            Some(WaveAct::Color(i, c)) => self.set_row_color(i, c),
            Some(WaveAct::Move(i, d)) => self.move_row(i, d),
            Some(WaveAct::Label(i)) => {
                self.wave_alias_for = Some(i);
                self.wave_alias_buf = self
                    .watches
                    .get(i)
                    .and_then(|w| w.alias.clone())
                    .unwrap_or_default();
            }
            None => {}
        }
    }
}

/// [`gates::Canvas`] backed by an egui painter; `origin`/`k` map schematic units to screen.
struct EguiCanvas<'a> {
    painter: &'a egui::Painter,
    origin: Pos2,
    k: f32,
}

impl EguiCanvas<'_> {
    fn p(&self, q: (f32, f32)) -> Pos2 {
        self.origin + Vec2::new(q.0, q.1) * self.k
    }
}

impl gates::Canvas for EguiCanvas<'_> {
    fn line(&mut self, pts: &[(f32, f32)], width: f32, color: Color32) {
        let v: Vec<Pos2> = pts.iter().map(|&q| self.p(q)).collect();
        self.painter.add(egui::Shape::line(
            v,
            Stroke::new((width * self.k).max(0.8), color),
        ));
    }
    fn poly(&mut self, pts: &[(f32, f32)], fill: Option<Color32>, stroke: Option<(f32, Color32)>) {
        let v: Vec<Pos2> = pts.iter().map(|&q| self.p(q)).collect();
        let st = stroke
            .map(|(w, c)| Stroke::new((w * self.k).max(0.8), c))
            .unwrap_or(Stroke::NONE);
        match fill {
            Some(f) => self.painter.add(egui::Shape::convex_polygon(v, f, st)),
            None => self.painter.add(egui::Shape::closed_line(v, st)),
        };
    }
    fn circle(
        &mut self,
        c: (f32, f32),
        r: f32,
        fill: Option<Color32>,
        stroke: Option<(f32, Color32)>,
    ) {
        let st = stroke
            .map(|(w, col)| Stroke::new((w * self.k).max(0.8), col))
            .unwrap_or(Stroke::NONE);
        self.painter.add(egui::epaint::CircleShape {
            center: self.p(c),
            radius: r * self.k,
            fill: fill.unwrap_or(Color32::TRANSPARENT),
            stroke: st,
        });
    }
    fn text(&mut self, p: (f32, f32), s: &str, size: f32, color: Color32, anchor: gates::Anchor) {
        let px = size * self.k;
        if px < 4.0 {
            return;
        }
        let al = match anchor {
            gates::Anchor::Left => egui::Align2::LEFT_CENTER,
            gates::Anchor::Center => egui::Align2::CENTER_CENTER,
            gates::Anchor::Right => egui::Align2::RIGHT_CENTER,
        };
        self.painter
            .text(self.p(p), al, s, egui::FontId::monospace(px), color);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DetailHover {
    Trace(usize),
    Node(usize),
}

fn gate_detail_hit(net: &gates::Net, point: Pos2, tolerance: f32) -> Option<DetailHover> {
    if let Some((i, node)) = net.nodes.iter().enumerate().find(|(_, n)| {
        n.kind != gates::Kind::Dummy
            && point.x >= n.x
            && point.x <= n.x + n.w
            && point.y >= n.y
            && point.y <= n.y + n.h
    }) {
        if matches!(node.kind, gates::Kind::Input | gates::Kind::Output) {
            let source = if node.kind == gates::Kind::Input {
                Some(i)
            } else {
                node.ins
                    .first()
                    .and_then(|&input| gate_real_source(net, input))
            };
            if let Some(src) = source.filter(|&src| net.wires.iter().any(|w| w.src == src)) {
                return Some(DetailHover::Trace(src));
            }
        }
        return Some(DetailHover::Node(i));
    }
    net.wires
        .iter()
        .filter_map(|wire| {
            let distance = wire
                .pts
                .windows(2)
                .map(|p| seg_distance(Pos2::new(p[0].0, p[0].1), Pos2::new(p[1].0, p[1].1), point))
                .fold(f32::INFINITY, f32::min);
            (distance <= tolerance).then_some((wire.src, distance))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(src, _)| DetailHover::Trace(src))
}

fn gate_detail_canvas(
    ui: &mut egui::Ui,
    net: &gates::Net,
    sim: &Sim,
    scope: usize,
    zoom: f32,
    th: &Theme,
) -> Option<DetailHover> {
    let pad = 24.0;
    let size = Vec2::new((net.w + 2.0 * pad) * zoom, (net.h + 2.0 * pad) * zoom);
    let (resp, painter) = ui.allocate_painter(size, Sense::hover());
    painter.rect_filled(resp.rect, 0.0, th.box_leaf);
    let mut canvas = EguiCanvas {
        painter: &painter,
        origin: resp.rect.min + Vec2::splat(pad * zoom),
        k: zoom,
    };
    gates::draw(net, &mut canvas, th, th.box_leaf, &|i| {
        gates::live_value(sim, scope, &net.nodes[i])
    });
    let hover = resp
        .hover_pos()
        .filter(|pos| ui.clip_rect().contains(*pos))
        .and_then(|pos| {
            let local = (pos - canvas.origin) / zoom;
            gate_detail_hit(net, Pos2::new(local.x, local.y), 9.0 / zoom)
        });
    match hover {
        Some(DetailHover::Trace(src)) => {
            draw_gate_wire_highlight(&canvas, net, src, th.box_leaf, th.accent);
            let node = &net.nodes[src];
            let name = node
                .sig
                .as_deref()
                .filter(|s| !s.is_empty())
                .unwrap_or(&node.label);
            let endpoints = gate_wire_nodes(net, src)
                .into_iter()
                .map(|i| {
                    let n = &net.nodes[i];
                    let (kind, _) = n.kind.describe();
                    if n.label.is_empty() {
                        kind.to_string()
                    } else {
                        format!("{kind} — {}", n.label)
                    }
                })
                .collect::<Vec<_>>();
            let suffix = if endpoints.len() > 6 {
                format!(" +{} more", endpoints.len() - 6)
            } else {
                String::new()
            };
            resp.on_hover_text(format!(
                "logic trace — {name}\nConnected: {}{suffix}",
                endpoints
                    .iter()
                    .take(6)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        Some(DetailHover::Node(i)) => {
            let node = &net.nodes[i];
            let (name, description) = node.kind.describe();
            let value = gates::live_value(sim, scope, node);
            resp.on_hover_text(format!(
                "{}{}\n{}{}",
                name,
                if node.label.is_empty() {
                    String::new()
                } else {
                    format!(" — {}", node.label)
                },
                description,
                value.map_or_else(String::new, |v| format!("\nValue: {}", v.text))
            ));
        }
        None => {}
    }
    hover
}

fn draw_gate_wire_highlight(
    canvas: &EguiCanvas<'_>,
    net: &gates::Net,
    src: usize,
    background: Color32,
    accent: Color32,
) {
    for wire in net
        .wires
        .iter()
        .filter(|wire| wire.src == src && wire.pts.len() >= 2)
    {
        let pts: Vec<Pos2> = wire.pts.iter().map(|&point| canvas.p(point)).collect();
        canvas
            .painter
            .add(egui::Shape::line(pts.clone(), Stroke::new(6.0, background)));
        canvas
            .painter
            .add(egui::Shape::line(pts, Stroke::new(3.2, accent)));
    }
    for i in gate_wire_nodes(net, src) {
        let node = &net.nodes[i];
        let rect = Rect::from_min_max(
            canvas.p((node.x - 2.5, node.y - 2.5)),
            canvas.p((node.x + node.w + 2.5, node.y + node.h + 2.5)),
        );
        canvas.painter.rect_stroke(
            rect,
            3.0,
            Stroke::new(1.5, accent),
            egui::StrokeKind::Middle,
        );
    }
}

/// The longest straight run of a trace, which is where a bus mark belongs.
fn longest_trace(pts: &[layout::Pos]) -> Option<(layout::Pos, layout::Pos)> {
    let mut best: Option<(f32, layout::Pos, layout::Pos)> = None;
    for w in pts.windows(2) {
        let len = (w[1].x - w[0].x).abs() + (w[1].y - w[0].y).abs();
        if best.is_none_or(|(bl, _, _)| len > bl) {
            best = Some((len, w[0], w[1]));
        }
    }
    best.map(|(_, a, b)| (a, b))
}

fn polyline_visible(pts: &[layout::Pos], vis: Rect) -> bool {
    let mut lo = Pos2::new(f32::MAX, f32::MAX);
    let mut hi = Pos2::new(f32::MIN, f32::MIN);
    for p in pts {
        lo.x = lo.x.min(p.x);
        lo.y = lo.y.min(p.y);
        hi.x = hi.x.max(p.x);
        hi.y = hi.y.max(p.y);
    }
    Rect::from_min_max(lo, hi).intersects(vis)
}

fn gate_wire_nodes(net: &gates::Net, src: usize) -> Vec<usize> {
    let mut result = vec![src];
    for (i, node) in net.nodes.iter().enumerate() {
        if node.kind == gates::Kind::Dummy || i == src {
            continue;
        }
        if node
            .ins
            .iter()
            .any(|&input| gate_real_source(net, input) == Some(src))
        {
            result.push(i);
        }
    }
    result
}

fn gate_real_source(net: &gates::Net, mut node: usize) -> Option<usize> {
    for _ in 0..net.nodes.len() {
        let current = net.nodes.get(node)?;
        if current.kind != gates::Kind::Dummy {
            return Some(node);
        }
        node = *current.ins.first()?;
    }
    None
}

fn polyline_near(pts: &[layout::Pos], p: Pos2, tol: f32) -> bool {
    for w in pts.windows(2) {
        let a = Pos2::new(w[0].x, w[0].y);
        let b = Pos2::new(w[1].x, w[1].y);
        if seg_near(a, b, p, tol) {
            return true;
        }
    }
    false
}

fn nearest_wire(wires: &[layout::WireNode], p: Pos2, tol: f32) -> Option<usize> {
    wires
        .iter()
        .enumerate()
        .filter_map(|(i, wire)| {
            let distance = wire
                .pts
                .windows(2)
                .map(|pair| {
                    seg_distance(
                        Pos2::new(pair[0].x, pair[0].y),
                        Pos2::new(pair[1].x, pair[1].y),
                        p,
                    )
                })
                .fold(f32::INFINITY, f32::min);
            (distance <= tol).then_some((i, distance))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(i, _)| i)
}

fn nearest_port(ports: &[layout::PortNode], p: Pos2, tol: f32) -> Option<usize> {
    ports
        .iter()
        .enumerate()
        .filter_map(|(i, port)| {
            let dx = port.pos.x - p.x;
            let dy = port.pos.y - p.y;
            (dx.abs() < tol && dy.abs() < tol).then_some((i, dx * dx + dy * dy))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(i, _)| i)
}

fn seg_near(a: Pos2, b: Pos2, p: Pos2, tol: f32) -> bool {
    seg_distance(a, b, p) <= tol
}

fn seg_distance(a: Pos2, b: Pos2, p: Pos2) -> f32 {
    let ab = b - a;
    let len2 = ab.length_sq();
    if len2 < 1e-6 {
        return p.distance(a);
    }
    let tt = ((p - a).x * ab.x + (p - a).y * ab.y).clamp(0.0, len2) / len2;
    let proj = a + ab * tt;
    p.distance(proj)
}

fn hex_r(h: &str) -> u8 {
    u8::from_str_radix(&h[1..3], 16).unwrap_or(200)
}
fn hex_g(h: &str) -> u8 {
    u8::from_str_radix(&h[3..5], 16).unwrap_or(200)
}
fn hex_b(h: &str) -> u8 {
    u8::from_str_radix(&h[5..7], 16).unwrap_or(200)
}

/// What a headless `--check` run means: an exit code, and the line to print when it failed.
///
/// A run that could not read the file it was named for, or that failed to elaborate anything,
/// checked *nothing* — and it used to say so in a report of an empty design and still exit 0,
/// which is how a typo in a CI path goes green (`--check exampls/example.f` printed
/// `scopes: 0 sigs: 0 boxes: 0 wires: 0` and passed). The report is still printed in full; the
/// run just stops claiming success.
///
/// Diagnostics and notes in a design that *did* load stay exit 0 deliberately: the bundled
/// example set carries notes on purpose, the report prints every one of them, and a gate that
/// fails on a note would be a gate people learn to ignore.
fn check_exit(
    path: &str,
    load_error: Option<&(String, String)>,
    elaborated: bool,
) -> (i32, Option<String>) {
    if let Some((_, msg)) = load_error {
        return (1, Some(format!("error: {msg}")));
    }
    if !elaborated {
        return (
            1,
            Some(format!(
                "error: {path} elaborated no design: there is no module here to check"
            )),
        );
    }
    (0, None)
}

fn default_design() -> String {
    for c in [
        "examples/python/counter.sv",
        "svboard/examples/python/counter.sv",
    ] {
        if std::path::Path::new(c).exists() {
            return c.to_string();
        }
    }
    "examples/python/counter.sv".into()
}

fn main() -> eframe::Result {
    let args: Vec<String> = std::env::args().collect();
    if args.len() > 1 && args[1] == "--check" {
        let file = args.get(2).cloned().unwrap_or_else(default_design);
        let mut a = App::blank();
        a.files = vec![file.clone()];
        a.load_file(&file);
        println!("status: {}", a.status);
        println!("top: {}", a.sim.top);
        for (i, s) in a.sim.scopes.iter().enumerate().take(40) {
            println!(
                "scope {} parent={} mod={} name={} children={:?}",
                i, s.parent, s.module, s.name, s.children
            );
        }
        println!(
            "scopes: {}  sigs: {}  boxes: {}  wires: {}",
            a.sim.scopes.len(),
            a.sim.sigs.len(),
            a.lay.boxes.len(),
            a.lay.wires.len()
        );
        for w in &a.sim.warnings {
            println!("warn: {}", w);
        }
        // What the design printed itself, in the order it printed it.
        for p in a.sim.take_prints() {
            let tag = match p.level {
                sim::Level::Out => "out",
                sim::Level::Info => "info",
                sim::Level::Warn => "warn",
                sim::Level::Error => "error",
            };
            println!("{tag}: {}", p.text);
        }
        // Syntax diagnostics with the line they belong to — the same report the
        // editor squiggles, so a headless run says what a squiggle says.
        for (f, d) in &a.load_diags {
            println!("diag: {}:{}: {}", short_name(f), d.line, d.msg);
        }
        for _ in 0..20 {
            a.sim.full_cycle();
        }
        println!("after 20 cycles, top scope signals:");
        if a.sim.top != usize::MAX && a.sim.top < a.sim.scopes.len() {
            for &sid in &a.sim.scopes[a.sim.top].sig_order {
                let v = a.sim.read(&Loc {
                    sig: sid,
                    path: vec![],
                    lo: 0,
                    w: a.sim.sigs[sid].w,
                });
                println!("  {:<24} = {}", a.sim.sigs[sid].name, v.fmt_auto());
            }
        }
        println!("cycles={}", a.sim.cycles);
        let (code, why) = check_exit(
            &file,
            a.load_error.as_ref(),
            a.sim.top != usize::MAX && !a.sim.scopes.is_empty(),
        );
        if let Some(why) = why {
            println!("{why}");
        }
        std::process::exit(code);
    }
    if args.len() > 1 && args[1] == "--capstone" {
        // pinned-CPU differential capstone (see capstone.rs and
        // tests/capstone/README.md): RTL parity and the architectural oracle
        // are reported as separate results.
        std::process::exit(capstone::cap_cli(&args));
    }
    if args.len() > 1 && args[1] == "--stats" {
        // headless measurement of elaboration, simulation and board rendering
        // (see stats.rs): size and speed of both the engine and the schematic.
        std::process::exit(stats::cli(&args));
    }
    if args.len() > 1 && args[1] == "--read-vcd" {
        // headless summary of a VCD written anywhere (see vcd::read_cli)
        std::process::exit(vcd::read_cli(&args));
    }
    if args.len() > 1 && args[1] == "--vcd" {
        // headless VCD export of an engine run (see vcd.rs): the interchange the
        // built-in iverilog/vvp flow already produces and svboard could not write
        std::process::exit(vcd::cli(&args));
    }
    if args.len() > 1 && args[1] == "--gap" {
        // headless gap scoreboard (see gap.rs): one construct per probe, each judged
        // against Icarus, with the claimed class ratcheted by the suite itself.
        std::process::exit(gap::cli(&args));
    }
    if args.len() > 1 && args[1] == "--parity" {
        // headless Icarus-differential parity suite (see parity_harness.rs);
        // nonzero exit when any required check fails.
        std::process::exit(parity_harness::cli(&args));
    }
    if args.len() > 1 && matches!(args[1].as_str(), "--version" | "-V") {
        print!("{}", about::BUILD.report());
        return Ok(());
    }
    if args.len() > 1 && matches!(args[1].as_str(), "--extensions" | "-X") {
        // headless: list every known extension and the scope that defines it
        let ws = args.get(2).map(std::path::PathBuf::from);
        let reg = extensions::Registry::load(ws.as_deref());
        for x in &reg.exts {
            let src = match x.source {
                extensions::Source::Builtin => "built-in",
                extensions::Source::User => "user",
                extensions::Source::Workspace => "workspace",
            };
            let sel = x.selector.as_deref().unwrap_or("-");
            let state = if x.enabled { "on" } else { "off" };
            let impl_ = if x.unimplemented {
                " (no implementation)"
            } else {
                ""
            };
            println!(
                "{:<22} {:<10} {:<10} sel={:<18} {state}{impl_}",
                x.id, src, x.name, sel
            );
        }
        return Ok(());
    }
    if args.len() > 1 && args[1] == "--export" {
        // svboard --export out.svg|out.png design.f [--light]
        let (Some(out), Some(design)) = (args.get(2), args.get(3)) else {
            eprintln!("usage: svboard --export <out.svg|out.png> <design.f|.sv> [--light]");
            std::process::exit(2);
        };
        let mut a = App::blank();
        a.th = Theme::by_name(args.iter().any(|x| x == "--light"));
        a.load_file(design);
        if !a.loaded {
            eprintln!("{}", a.status);
            std::process::exit(2);
        }
        match a.export_to(std::path::Path::new(out)) {
            Ok(()) => println!("wrote {out}"),
            Err(e) => {
                eprintln!("export failed: {e}");
                std::process::exit(1);
            }
        }
        std::process::exit(0);
    }
    if args.len() > 1 && args[1] == "--run" {
        // headless testbench: svboard --run script.py design.f
        let (Some(script), Some(design)) = (args.get(2), args.get(3)) else {
            eprintln!("usage: svboard --run <script.py> <design.f|.sv>");
            std::process::exit(2);
        };
        let mut a = App::blank();
        a.load_file(design);
        if !a.loaded {
            eprintln!("{}", a.status);
            std::process::exit(2);
        }
        a.run_script(script);
        let mut printed = 0;
        while a.script_running() || printed < a.console.len() {
            // the design's own `$display` lines join the console, so the same loop that
            // shows the script's output shows the design's
            for p in a.sim.take_prints() {
                let k = match p.level {
                    sim::Level::Out => pytb::Kind::Out,
                    sim::Level::Info => pytb::Kind::Info,
                    sim::Level::Warn => pytb::Kind::Err,
                    sim::Level::Error => pytb::Kind::Bad,
                };
                a.console_push(k, p.text);
            }
            a.pump_script();
            while printed < a.console.len() {
                let (k, t) = &a.console[printed];
                match k {
                    pytb::Kind::Err | pytb::Kind::Bad => eprintln!("{t}"),
                    _ => println!("{t}"),
                }
                printed += 1;
            }
        }
        std::process::exit(if a.last_run_ok == Some(true) { 0 } else { 1 });
    }
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1280.0, 760.0])
            .with_title("svboard — SystemVerilog circuit-board simulator")
            .with_app_id("svboard")
            .with_icon(egui::IconData {
                rgba: include_bytes!("../assets/icon.rgba").to_vec(),
                width: 256,
                height: 256,
            }),
        ..Default::default()
    };
    eframe::run_native("svboard", opts, Box::new(|cc| Ok(Box::new(App::new(cc)))))
}

#[cfg(test)]
mod gate_detail_tests {
    use super::*;

    #[test]
    fn a_headless_check_that_never_saw_a_design_does_not_report_success() {
        // The CI gate is `svboard --check examples/examples.f`. When that path was typo'd the run
        // printed `scopes: 0 sigs: 0 boxes: 0 wires: 0` and exited 0: a green gate that had looked
        // at nothing.
        let path = std::env::temp_dir()
            .join(format!("svboard-check-missing-{}.sv", std::process::id()))
            .to_string_lossy()
            .to_string();
        let mut app = App::blank();
        app.load_file(&path);
        assert!(!app.load_error.as_ref().map(|(_, m)| m.clone()).unwrap_or_default().is_empty(),
            "loading a file that is not there has to leave a reason behind");
        let elaborated = app.sim.top != usize::MAX && !app.sim.scopes.is_empty();
        assert!(!elaborated, "a file that is not there cannot elaborate a design");
        let (code, why) = check_exit(&path, app.load_error.as_ref(), elaborated);
        assert_eq!(code, 1, "a check that read nothing did not check anything");
        let why = why.expect("a nonzero code comes with a line to print");
        assert!(why.contains(&path), "{why} should name the path it could not read");
        assert!(
            !why.contains("no module"),
            "{why} blames the elaboration, but the file was never read"
        );
    }

    #[test]
    fn a_headless_check_of_a_source_with_no_module_in_it_fails_as_well() {
        // Distinct failure, same outcome: the file read fine, there was simply nothing to check.
        let (code, why) = check_exit("blank.sv", None, false);
        assert_eq!(code, 1);
        let why = why.expect("a nonzero code comes with a line to print");
        assert!(why.contains("no module"), "{why} should say what was missing");
        assert!(why.contains("blank.sv"), "{why} should say which file said it");
    }

    #[test]
    fn a_design_that_loaded_passes_a_headless_check_however_many_notes_it_carries() {
        // The bundled example set is full of notes and diagnostics on purpose; a gate that failed
        // on those is a gate that would be ignored. Only a run that looked at nothing fails.
        let (code, why) = check_exit("examples/examples.f", None, true);
        assert_eq!(code, 0);
        assert!(why.is_none(), "a design that loaded means a check that ran");
    }

    #[test]
    fn clock_time_manual_and_background_steps_follow_rate() {
        let source =
            "module top(input clk, output reg q); always @(posedge clk) q <= ~q; endmodule";
        let design = parser::Parser::new(lexer::tokenize(source), "clock.sv").parse_design();
        let mut app = App::blank();
        app.sim = Sim::new(design);
        app.sim.build("top");
        app.loaded = true;
        app.cur_key = Some("clock".into());
        app.rate_mhz = 100.0;
        app.step_cycle();
        assert_eq!((app.sim.cycles, app.sim.time_ns()), (1, 10.0));
        app.running = true;
        app.tick_simulation(0.005);
        assert_eq!((app.sim.cycles, app.sim.time_ns()), (2, 15.0));
        app.running = false;
        app.tick_simulation(1.0);
        assert_eq!(app.sim.time_ns(), 15.0);
        app.running = true;
        let mut slot = app.take_slot().unwrap();
        slot.tick(0.005);
        assert_eq!((slot.sim.cycles, slot.sim.time_ns()), (2, 20.0));
        slot.tick(0.005);
        assert_eq!((slot.sim.cycles, slot.sim.time_ns()), (3, 25.0));
        slot.running = false;
        slot.tick(1.0);
        assert_eq!(slot.sim.time_ns(), 25.0);
        slot.reset();
        assert_eq!((slot.sim.cycles, slot.sim.time_ns(), slot.acc), (0, 0.0, 0.0));
        app.put_slot(slot);
        app.acc = 0.2;
        app.reset_sim();
        assert_eq!(app.acc, 0.0);
        app.rate_mhz = 0.0;
        app.step_cycle();
        assert!(app.status.contains("invalid clock rate"));
        assert_eq!(app.sim.time_ns(), 0.0);
    }

    #[test]
    fn detail_hover_highlights_wires_and_terminals_when_zoomed_and_scrolled() {
        let mut sv = String::from("module top(input a, input b);\n");
        for i in 0..80 {
            sv.push_str(&format!("wire y{i}; assign y{i} = (a & b) | a;\n"));
        }
        sv.push_str("endmodule");
        let design = parser::Parser::new(lexer::tokenize(&sv), "test.sv").parse_design();
        let mut sim = Sim::new(design);
        sim.build("top");
        let summary = gates::from_scope(&sim, sim.top, true).unwrap();
        let index = summary
            .nodes
            .iter()
            .position(|node| node.summary_target.is_some())
            .unwrap();
        let net = gates::summary_detail(&summary, index).unwrap();
        let input = net
            .nodes
            .iter()
            .enumerate()
            .find(|(i, node)| {
                node.kind == gates::Kind::Input
                    && net.wires.iter().filter(|w| w.src == *i).count() >= 2
            })
            .map(|(i, _)| i)
            .unwrap();
        let output = net
            .nodes
            .iter()
            .position(|node| node.kind == gates::Kind::Output)
            .unwrap();
        let output_src = gate_real_source(&net, net.nodes[output].ins[0]).unwrap();
        let connector_point = |i: usize| {
            let n = &net.nodes[i];
            Pos2::new(n.x + n.w / 2.0, n.y + n.h / 2.0)
        };
        let (src, trace_point) = net
            .wires
            .iter()
            .find_map(|wire| {
                wire.pts.windows(2).find_map(|pair| {
                    let p = Pos2::new((pair[0].0 + pair[1].0) / 2.0, (pair[0].1 + pair[1].1) / 2.0);
                    (gate_detail_hit(&net, p, 0.1) == Some(DetailHover::Trace(wire.src)))
                        .then_some((wire.src, p))
                })
            })
            .expect("detail has a clear trace");
        assert!(
            gate_wire_nodes(&net, input).len() >= 3,
            "fan-out includes source and consumers"
        );
        let th = Theme::dark();
        for zoom in [0.5_f32, 2.0] {
            let ctx = Context::default();
            let mut observed_scroll = false;
            let frame = |pointer: Option<Pos2>, offset: Vec2| {
                let mut canvas_origin = Pos2::ZERO;
                let mut hit = None;
                let mut actual_offset = Vec2::ZERO;
                let input = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 700.0))),
                    events: pointer
                        .map(|p| vec![egui::Event::PointerMoved(p)])
                        .unwrap_or_default(),
                    ..Default::default()
                };
                let output = ctx.run_ui(input, |ui| {
                    let scroll = egui::ScrollArea::both()
                        .id_salt(("detail-test", zoom.to_bits()))
                        .max_width(500.0)
                        .max_height(350.0)
                        .scroll_offset(offset)
                        .show(ui, |ui| {
                            canvas_origin = ui.cursor().min + Vec2::splat(24.0 * zoom);
                            hit = gate_detail_canvas(ui, &net, &sim, sim.top, zoom, &th);
                        });
                    actual_offset = scroll.state.offset();
                });
                (output, canvas_origin, hit, actual_offset)
            };
            for (p, expected) in [
                (trace_point, src),
                (connector_point(input), input),
                (connector_point(output), output_src),
            ] {
                let offset =
                    Vec2::new((p.x * zoom - 180.0).max(0.0), (p.y * zoom - 120.0).max(0.0));
                let (mut first, origin, _, actual_offset) = frame(None, offset);
                observed_scroll |= actual_offset.x > 0.0 || actual_offset.y > 0.0;
                first.textures_delta.clear();
                let screen = origin + p.to_vec2() * zoom;
                let (mut result, _, hit, _) = frame(Some(screen), offset);
                result.textures_delta.clear();
                assert_eq!(hit, Some(DetailHover::Trace(expected)), "zoom {zoom}");
                let highlighted = result
                    .shapes
                    .iter()
                    .filter(|shape| {
                        matches!(
                            &shape.shape, egui::Shape::Path(path) if path.stroke.width == 3.2
                        )
                    })
                    .count();
                assert_eq!(
                    highlighted,
                    net.wires
                        .iter()
                        .filter(|w| w.src == expected && w.pts.len() >= 2)
                        .count()
                );
                let outlined = result.shapes.iter().filter(|shape| matches!(
                    &shape.shape, egui::Shape::Rect(rect) if rect.stroke.width == 1.5 && rect.stroke.color == th.accent
                )).count();
                assert_eq!(outlined, gate_wire_nodes(&net, expected).len());
            }
            if zoom == 2.0 {
                assert!(observed_scroll, "zoomed fixture must actually scroll");
            }
            let (_, _, hit, _) = frame(Some(Pos2::new(900.0, 600.0)), Vec2::ZERO);
            assert_eq!(hit, None, "leaving the canvas clears hover");
        }
    }

    #[test]
    fn hover_wire_and_connector_updates_connected_highlight() {
        let sv = "module child(input a, output y); assign y = a; endmodule
                  module top(input a, output y); child u(.a(a), .y(y)); endmodule";
        let design = parser::Parser::new(lexer::tokenize(sv), "test.sv").parse_design();
        let mut app = App::blank();
        app.sim = Sim::new(design);
        app.sim.build("top");
        app.params.logic = false;
        app.lay = layout::build_layout(&app.sim, &app.params);
        app.zoom = 1.0;
        let (wi, target) = app
            .lay
            .wires
            .iter()
            .enumerate()
            .find_map(|(i, w)| {
                w.pts.windows(2).find_map(|pair| {
                    let a = Pos2::new(pair[0].x, pair[0].y);
                    let b = Pos2::new(pair[1].x, pair[1].y);
                    let mid = a + (b - a) * 0.5;
                    ((a.distance(b) > 25.0)
                        && app
                            .lay
                            .ports
                            .iter()
                            .all(|p| mid.distance(Pos2::new(p.pos.x, p.pos.y)) > 12.0)
                        && nearest_wire(&app.lay.wires, mid, 9.0) == Some(i))
                    .then_some((i, mid))
                })
            })
            .expect("fixture has a hittable wire");
        let port = app
            .lay
            .highlight(Some(wi), None)
            .ports
            .iter()
            .position(|v| *v)
            .unwrap();
        let port_pos = app.lay.ports[port].pos;
        let ctx = Context::default();
        let screen_target = Pos2::new(300.0, 250.0);
        app.cam = screen_target.to_vec2() - target.to_vec2();
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0))),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            let (resp, painter) =
                ui.allocate_painter(Vec2::new(800.0, 600.0), Sense::click_and_drag());
            app.origin = resp.rect.min.to_vec2();
            app.paint_board(&resp, &painter, resp.rect, &ctx);
        });
        output.textures_delta.clear();
        for (world, expected_wire, expected_port) in [
            (target, Some(wi), None),
            (Pos2::new(port_pos.x, port_pos.y), None, Some(port)),
            (Pos2::new(-1000.0, -1000.0), None, None),
        ] {
            let screen = app.to_screen(world);
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0))),
                events: vec![egui::Event::PointerMoved(screen)],
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                let (resp, painter) =
                    ui.allocate_painter(Vec2::new(800.0, 600.0), Sense::click_and_drag());
                app.origin = resp.rect.min.to_vec2();
                app.paint_board(&resp, &painter, resp.rect, &ctx);
            });
            output.textures_delta.clear();
            assert_eq!(app.hover_net, expected_wire);
            assert_eq!(app.hover_port, expected_port);
            if expected_wire.is_some() || expected_port.is_some() {
                let active = app.lay.highlight(app.hover_net, app.hover_port);
                assert!(active.wires[wi]);
                assert!(active.ports[port]);
            }
        }
    }

    #[test]
    fn closest_trace_wins_when_hit_areas_overlap() {
        let wire = |y| layout::WireNode {
            pts: vec![layout::Pos { x: 0.0, y }, layout::Pos { x: 30.0, y }],
            loc: Loc {
                sig: 0,
                path: vec![],
                lo: 0,
                w: 1,
            },
            color: 0,
            label: String::new(),
            net_sig: 0,
            bold: false,
            width: 1,
            bus_mark: false,
        };
        assert_eq!(
            nearest_wire(&[wire(0.0), wire(5.0)], Pos2::new(15.0, 4.0), 9.0),
            Some(1)
        );
    }

    #[test]
    fn hovering_logic_trace_highlights_source_and_consumers() {
        let sv =
            "module top(input a, input b, input c, output y); assign y = (a & b) | c; endmodule";
        let design = parser::Parser::new(lexer::tokenize(sv), "test.sv").parse_design();
        let mut app = App::blank();
        app.sim = Sim::new(design);
        app.sim.build("top");
        app.lay = layout::build_layout(&app.sim, &app.params);
        app.zoom = 1.0;
        let sid = app.sim.top;
        let net = &app.lay.gates[&sid];
        let origin = app.lay.gate_origin[&sid];
        let (src, point) = net
            .wires
            .iter()
            .find_map(|wire| {
                wire.pts.windows(2).find_map(|pair| {
                    let local =
                        Pos2::new((pair[0].0 + pair[1].0) / 2.0, (pair[0].1 + pair[1].1) / 2.0);
                    let world = local + Vec2::new(origin[0], origin[1]);
                    let clear = net.nodes.iter().all(|n| {
                        n.kind == gates::Kind::Dummy
                            || local.x < n.x - 3.0
                            || local.x > n.x + n.w + 3.0
                            || local.y < n.y - 3.0
                            || local.y > n.y + n.h + 3.0
                    });
                    let distinct = net.wires.iter().filter(|w| w.src != wire.src).all(|w| {
                        w.pts.windows(2).all(|p| {
                            seg_distance(
                                Pos2::new(p[0].0, p[0].1),
                                Pos2::new(p[1].0, p[1].1),
                                local,
                            ) > 1.0
                        })
                    });
                    (clear
                        && distinct
                        && nearest_wire(&app.lay.wires, world, 9.0).is_none()
                        && app
                            .lay
                            .ports
                            .iter()
                            .all(|p| world.distance(Pos2::new(p.pos.x, p.pos.y)) > 12.0))
                    .then_some((wire.src, world))
                })
            })
            .expect("fixture has a clear internal wire");
        let nodes = gate_wire_nodes(net, src);
        assert!(nodes.len() >= 2);
        assert_eq!(nodes[0], src);
        app.cam = Vec2::new(350.0 - point.x, 250.0 - point.y);
        let ctx = Context::default();
        for move_pointer in [false, true] {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0))),
                events: if move_pointer {
                    vec![egui::Event::PointerMoved(app.to_screen(point))]
                } else {
                    vec![]
                },
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                let (resp, painter) =
                    ui.allocate_painter(Vec2::new(800.0, 600.0), Sense::click_and_drag());
                app.origin = resp.rect.min.to_vec2();
                app.paint_board(&resp, &painter, resp.rect, &ctx);
            });
            output.textures_delta.clear();
        }
        assert_eq!(app.hover_gate_wire, Some((sid, src)));
    }

    #[test]
    fn clicking_summary_opens_detail_and_design_switch_clears_it() {
        let mut sv = String::from("module top(input a, input b);\n");
        for i in 0..80 {
            sv.push_str(&format!("wire y{i}; assign y{i} = a + b;\n"));
        }
        sv.push_str("endmodule");
        let design = parser::Parser::new(lexer::tokenize(&sv), "test.sv").parse_design();
        let mut app = App::blank();
        app.sim = Sim::new(design);
        app.sim.build("top");
        app.lay = layout::build_layout(&app.sim, &app.params);
        app.loaded = true;
        app.cur_key = Some("test.sv".into());
        app.zoom = 1.0;
        let sid = app.sim.top;
        let net = &app.lay.gates[&sid];
        let node = net
            .nodes
            .iter()
            .find(|n| n.summary_target.is_some())
            .unwrap();
        let origin = app.lay.gate_origin[&sid];
        let target = Pos2::new(400.0, 300.0);
        app.cam = target.to_vec2()
            - Vec2::new(
                origin[0] + node.x + node.w / 2.0,
                origin[1] + node.y + node.h / 2.0,
            );
        let ctx = Context::default();
        for events in [
            vec![egui::Event::PointerMoved(target)],
            vec![
                egui::Event::PointerMoved(target),
                egui::Event::PointerButton {
                    pos: target,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            vec![
                egui::Event::PointerMoved(target),
                egui::Event::PointerButton {
                    pos: target,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        ] {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0))),
                events,
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                let (resp, painter) =
                    ui.allocate_painter(Vec2::new(800.0, 600.0), Sense::click_and_drag());
                app.origin = resp.rect.min.to_vec2();
                app.paint_board(&resp, &painter, resp.rect, &ctx);
            });
            output.textures_delta.clear();
        }
        let detail = app.gate_detail.as_ref().expect("click opens detail");
        assert_eq!(detail.scope, sid);
        assert!(
            detail
                .net
                .nodes
                .iter()
                .any(|n| n.kind == gates::Kind::Block && n.label == "+")
        );
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0))),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |_| app.gate_detail_window(&ctx));
        output.textures_delta.clear();
        assert!(app.gate_detail.is_some());
        assert!(app.take_slot().is_some());
        assert!(app.gate_detail.is_none());
    }

    // --- Explorer: tree menus, the inline name box, the filter -------------

    /// Drives the Explorer panel a frame at a time. `app` stays reachable
    /// between frames, so a test can check what a click did to it.
    struct Explorer<'a> {
        app: &'a mut App,
        ctx: Context,
    }

    impl Explorer<'_> {
        fn new(app: &mut App) -> Explorer<'_> {
            Explorer {
                app,
                ctx: Context::default(),
            }
        }

        fn run(&mut self, events: Vec<egui::Event>) -> egui::FullOutput {
            // Every frame starts with the keys let go, because egui holds the modifier
            // state across frames and a test that pressed Ctrl two frames ago is still
            // "holding" it. A frame that wants a modifier announces its own.
            let mut events = events;
            events.insert(
                0,
                egui::Event::ModifiersChanged(egui::Modifiers::default()),
            );
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(420.0, 520.0))),
                events,
                ..Default::default()
            };
            let Self { app, ctx } = self;
            let mut out = ctx.run_ui(input, |ui| {
                app.file_browser(ui, ctx);
            });
            out.textures_delta.clear();
            out
        }

        /// The centre of the leftmost clickable widget crossing the line `y`.
        /// An icon button draws no text, so this is how a test clicks one.
        fn leftmost_on(&self, y: f32) -> Pos2 {
            let mut best: Option<Pos2> = None;
            self.ctx.viewport(|vp| {
                for w in vp
                    .prev_pass
                    .widgets
                    .layers()
                    .flat_map(|(_, list)| list.iter())
                {
                    if !w.enabled || !w.sense.senses_click() || !w.rect.y_range().contains(y) {
                        continue;
                    }
                    let c = w.rect.center();
                    if best.is_none_or(|b: Pos2| c.x < b.x) {
                        best = Some(c);
                    }
                }
            });
            best.expect("a clickable widget crosses that line")
        }
    }

    /// Every string a frame drew, with where it was drawn and how big.
    fn spots(out: &egui::FullOutput) -> Vec<(String, Pos2, f32, f32)> {
        out.shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some((
                    t.galley.text().to_string(),
                    t.pos,
                    t.galley.rect.width(),
                    t.galley.rect.height(),
                )),
                _ => None,
            })
            .collect()
    }

    fn words(out: &egui::FullOutput) -> Vec<String> {
        spots(out).into_iter().map(|(t, ..)| t).collect()
    }

    /// The middle of a drawn string, so that row, entry or button can be
    /// clicked. `nth` picks among several draws of the same text.
    fn spot(out: &egui::FullOutput, what: &str) -> Option<Pos2> {
        spots(out)
            .into_iter()
            .find(|(t, ..)| t == what)
            .map(|(_, p, w, h)| p + Vec2::new(w * 0.5, h * 0.5))
    }

    /// Every place a string was drawn, for a name that should appear once.
    fn draws(out: &egui::FullOutput, what: &str) -> Vec<Pos2> {
        spots(out)
            .into_iter()
            .filter(|(t, ..)| t == what)
            .map(|(_, p, w, h)| p + Vec2::new(w * 0.5, h * 0.5))
            .collect()
    }

    /// Same as `spot`, for an item whose text starts with `what` (a file type
    /// row is "Python testbench   .py").
    fn spot_starting(out: &egui::FullOutput, what: &str) -> Option<Pos2> {
        spots(out)
            .into_iter()
            .find(|(t, ..)| t.starts_with(what))
            .map(|(_, p, w, h)| p + Vec2::new(w * 0.5, h * 0.5))
    }

    fn click_with(p: Pos2, button: egui::PointerButton) -> Vec<egui::Event> {
        let m = egui::Modifiers::default();
        vec![
            egui::Event::PointerMoved(p),
            egui::Event::PointerButton {
                pos: p,
                button,
                pressed: true,
                modifiers: m,
            },
            egui::Event::PointerButton {
                pos: p,
                button,
                pressed: false,
                modifiers: m,
            },
        ]
    }

    fn right_click(p: Pos2) -> Vec<egui::Event> {
        click_with(p, egui::PointerButton::Secondary)
    }

    fn left_click(p: Pos2) -> Vec<egui::Event> {
        click_with(p, egui::PointerButton::Primary)
    }

    /// A click with modifiers, which is how a multi-selection is made: Ctrl adds a row to
    /// the group, Shift takes the rows between.
    ///
    /// The modifiers are announced with their own event rather than only written into the
    /// pointer events, because that is how a backend reports them: egui keeps the modifier
    /// state, and the widget asks the input state what is held rather than reading it off
    /// the click.
    fn click_mods(
        p: Pos2,
        button: egui::PointerButton,
        mods: egui::Modifiers,
    ) -> Vec<egui::Event> {
        vec![
            egui::Event::ModifiersChanged(mods),
            egui::Event::PointerMoved(p),
            egui::Event::PointerButton {
                pos: p,
                button,
                pressed: true,
                modifiers: mods,
            },
            egui::Event::PointerButton {
                pos: p,
                button,
                pressed: false,
                modifiers: mods,
            },
        ]
    }

    fn shift_click(p: Pos2) -> Vec<egui::Event> {
        click_mods(
            p,
            egui::PointerButton::Primary,
            egui::Modifiers { shift: true, ..Default::default() },
        )
    }

    fn ctrl_click(p: Pos2) -> Vec<egui::Event> {
        click_mods(
            p,
            egui::PointerButton::Primary,
            egui::Modifiers {
                ctrl: true,
                ..Default::default()
            },
        )
    }

    /// Press on `from`, carry the pointer to `to`, and let go there — as separate frames,
    /// which is not fussiness but how a drag actually happens: egui only calls the row
    /// `dragged` once the pointer has moved off the point it was pressed at, and the folder
    /// being dropped on only sees the payload on a frame after the payload was set. One
    /// frame per step, so a test that feeds these back gets a real drag and not a press and
    /// release that happen to be far apart.
    fn drag_frames(
        from: Pos2,
        to: Pos2,
        mods: egui::Modifiers,
    ) -> Vec<Vec<egui::Event>> {
        let mut frames = vec![vec![
            egui::Event::ModifiersChanged(mods),
            egui::Event::PointerButton {
                pos: from,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: mods,
            },
        ]];
        for k in 1..=4 {
            let p = from + (to - from) * (k as f32 / 4.0);
            frames.push(vec![egui::Event::PointerMoved(p)]);
        }
        frames.push(vec![
            // announced again, because each frame starts with the keys let go and the
            // folder being dropped on asks what is held at the moment of the release
            egui::Event::ModifiersChanged(mods),
            egui::Event::PointerButton {
                pos: to,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: mods,
            },
        ]);
        frames
    }

    /// Press and release one key, for the box that holds the caret.
    fn key(k: egui::Key) -> Vec<egui::Event> {
        let ev = |pressed: bool| egui::Event::Key {
            key: k,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::default(),
        };
        vec![ev(true), ev(false)]
    }

    /// A temp project: a folder with a file in it, and a file beside it.
    fn tree_project(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("svexplorer_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
    /// A search walks the project on a thread, so a test that wants the answers has to
    /// pump them back the way the frame loop does.
    fn drain_search(app: &mut App) {
        for _ in 0..600 {
            app.poll_search();
            if app.search_job.is_none() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        panic!("the search never finished");
    }

    /// The search view of the left dock, driven headlessly the way the Explorer harness
    /// drives the tree.
    struct SearchPanel<'a> {
        app: &'a mut App,
        ctx: Context,
    }

    impl SearchPanel<'_> {
        fn new(app: &mut App) -> SearchPanel<'_> {
            SearchPanel {
                app,
                ctx: Context::default(),
            }
        }

        fn run(&mut self, events: Vec<egui::Event>) -> egui::FullOutput {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(380.0, 620.0))),
                events,
                ..Default::default()
            };
            let Self { app, ctx } = self;
            let mut out = ctx.run_ui(input, |ui| {
                app.search_panel(ui, ctx);
            });
            out.textures_delta.clear();
            out
        }

        /// The text box at the top of the panel. A TextEdit draws no label of its own to
        /// spot, so this takes the topmost wide clickable widget.
        fn box_spot(&self) -> Pos2 {
            let mut best: Option<(f32, Pos2)> = None;
            self.ctx.viewport(|vp| {
                for w in vp
                    .prev_pass
                    .widgets
                    .layers()
                    .flat_map(|(_, list)| list.iter())
                {
                    if !w.sense.senses_click() || w.rect.width() < 60.0 {
                        continue;
                    }
                    let c = w.rect.center();
                    if best.is_none_or(|(y, _)| c.y < y) {
                        best = Some((c.y, c));
                    }
                }
            });
            best.expect("the search panel has a text box at its top").1
        }
    }

    #[test]
    fn the_search_panel_lists_every_hit_and_a_click_lands_on_the_line() {
        let dir = tree_project("panel");
        let rtl = dir.join("rtl");
        std::fs::create_dir_all(&rtl).unwrap();
        std::fs::write(
            rtl.join("dut.v"),
            "module dut;\n  reg [3:0] counter;\n  wire counter_done;\nendmodule\n",
        )
        .unwrap();
        std::fs::write(dir.join("notes.md"), "the counter lives in rtl\n").unwrap();
        let mut app = App::blank();
        app.set_root(dir.clone());
        app.search_query.text = "counter".into();
        app.run_search();
        drain_search(&mut app);
        assert_eq!(
            app.search_report.total,
            3,
            "two in the verilog, one in the notes: {}",
            app.search_report.summary()
        );

        let mut sp = SearchPanel::new(&mut app);
        let out = sp.run(vec![]);
        let txt = words(&out);
        for want in ["▾ dut.v", "▾ notes.md"] {
            assert!(
                txt.iter().any(|s| s.starts_with(want)),
                "the file heads its own rows: {txt:?}"
            );
        }
        assert!(
            txt.iter().any(|s| s.starts_with("3 matches in 2 files")),
            "the header says what was found: {txt:?}"
        );
        assert!(
            txt.iter()
                .any(|s| s.contains("reg [3:0] counter") && s.contains("2:")),
            "a row shows the line with the match in it: {txt:?}"
        );

        // clicking a row opens the file and puts the caret on the match itself
        let row = spot_starting(&out, "   2:").expect("the row for line 2 shows its number");
        sp.run(left_click(row));
        sp.run(vec![]);
        let want = rtl.join("dut.v").to_string_lossy().to_string();
        assert_eq!(
            app.active_tab.as_deref(),
            Some(want.as_str()),
            "the hit opens in a tab"
        );
        let leaf = app
            .root
            .find_leaf_mut(app.active_pane)
            .expect("a pane shows it");
        let at = leaf
            .editor
            .pending_scroll()
            .expect("the editor is asked to scroll to the match");
        let text = std::fs::read_to_string(&want).unwrap();
        assert_eq!(
            at,
            text.match_indices("counter").next().unwrap().0,
            "the caret goes to the match, not to the top of the file"
        );
        assert!(
            app.status.contains("dut.v:2"),
            "the status names the line: {}",
            app.status
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_search_finds_what_is_typed_but_not_saved_yet_and_leaves_out_what_is_only_on_disk() {
        let dir = tree_project("unsaved");
        let p = dir.join("dut.v");
        std::fs::write(&p, "module dut;\n  wire saved_word;\nendmodule\n").unwrap();
        let mut app = App::blank();
        app.set_root(dir.clone());
        let ps = p.to_string_lossy().to_string();
        app.open_file_tab(&ps);
        app.src_cache.insert(
            ps.clone(),
            "module dut;\n  wire typed_word;\nendmodule\n".into(),
        );
        app.dirty.insert(ps.clone());

        app.search_query.text = "typed_word".into();
        app.run_search();
        drain_search(&mut app);
        assert_eq!(
            app.search_report.total,
            1,
            "the buffer on screen is searched, not the older file: {}",
            app.search_report.summary()
        );
        assert!(
            app.search_report.files[0].unsaved,
            "the row knows it came from an unsaved buffer"
        );

        app.search_query.text = "saved_word".into();
        app.run_search();
        drain_search(&mut app);
        assert_eq!(
            app.search_report.total, 0,
            "the word that exists only on disk is not in the buffer being edited"
        );

        let out = SearchPanel::new(&mut app).run(vec![]);
        let txt = words(&out);
        assert!(
            txt.iter().any(|s| s.starts_with("no matches in 1 file")),
            "the panel counted the buffer as one file, and found nothing in it: {txt:?}"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn typing_in_the_box_does_not_walk_the_project_on_every_keystroke() {
        let dir = tree_project("debounce");
        for i in 0..40 {
            std::fs::write(
                dir.join(format!("f{i}.v")),
                format!("module f{i};\n  wire counter_out;\nendmodule\n"),
            )
            .unwrap();
        }
        let mut app = App::blank();
        app.set_root(dir.clone());
        let mut sp = SearchPanel::new(&mut app);
        sp.run(vec![]);
        let b = sp.box_spot();
        sp.run(left_click(b));
        sp.run(vec![]);
        for ch in ["c", "o", "u"] {
            sp.run(vec![egui::Event::Text(ch.into())]);
        }
        assert_eq!(app.search_query.text, "cou", "the box holds what was typed");
        assert!(
            app.search_job.is_none(),
            "a half-typed word must not start a walk of the tree"
        );
        assert!(
            app.search_due > 0.0,
            "the walk is scheduled rather than started: {}",
            app.search_due
        );
        // and when it is due, one walk covers the whole word that was typed
        app.run_search();
        drain_search(&mut app);
        assert!(
            app.search_files >= 40,
            "the whole project is in scope: {}",
            app.status
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn enter_steps_to_the_next_match_and_keeps_the_box() {
        let dir = tree_project("enter");
        std::fs::write(dir.join("a.v"), "module a;\n  wire counter;\nendmodule\n").unwrap();
        std::fs::write(dir.join("b.v"), "module b;\n  wire counter;\nendmodule\n").unwrap();
        let mut app = App::blank();
        app.set_root(dir.clone());
        app.search_query.text = "counter".into();
        app.run_search();
        drain_search(&mut app);
        assert_eq!(app.search_report.total, 2);
        let mut sp = SearchPanel::new(&mut app);
        sp.run(vec![]);
        let b = sp.box_spot();
        sp.run(left_click(b));
        sp.run(vec![]);
        sp.run(key(egui::Key::Enter));
        sp.run(vec![]);
        assert_eq!(sp.app.search_at, 1, "Enter moved to the second match");
        assert_eq!(
            sp.app.open_files.len(),
            1,
            "the first match was opened along the way"
        );
        sp.run(key(egui::Key::Enter));
        sp.run(vec![]);
        assert_eq!(
            sp.app.search_at, 0,
            "the list wraps rather than running off the end"
        );
        assert_eq!(sp.app.open_files.len(), 2, "both files are open now");
        assert!(
            sp.app
                .active_tab
                .as_deref()
                .is_some_and(|t| t.ends_with("a.v")),
            "and the caret is back on the first one: {:?}",
            sp.app.active_tab
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn the_explorer_sends_the_folder_it_is_looking_at_straight_to_the_search() {
        let dir = tree_project("fromtree");
        let rtl = dir.join("rtl");
        std::fs::create_dir_all(&rtl).unwrap();
        std::fs::write(
            rtl.join("dut.v"),
            "module dut;\n  wire needle;\nendmodule\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("top.v"),
            "module top;\n  wire nowhere;\nendmodule\n",
        )
        .unwrap();
        let mut app = App::blank();
        app.set_root(dir.clone());
        // open the rtl folder, then ask the tree to search it
        app.expanded.insert(rtl.clone());
        let mut ex = Explorer::new(&mut app);
        let first = ex.run(vec![]);
        let row = spot(&first, "rtl").expect("the tree lists the rtl folder");
        ex.run(left_click(row));
        ex.run(right_click(row));
        let menu = ex.run(vec![]);
        let item = spot(&menu, "Find in Folder…").expect("a folder's menu offers the search");
        ex.run(left_click(item));
        ex.run(vec![]);
        assert_eq!(
            app.search_scope,
            SearchScope::Folder,
            "the folder is the scope"
        );
        assert_eq!(
            app.side_view,
            SideView::Search,
            "the dock switched to search"
        );
        assert!(
            app.search_focus,
            "and the box has the caret, ready for a word"
        );
        assert!(
            app.browser_path.ends_with("rtl"),
            "the clicked folder is what the search covers: {}",
            app.browser_path
        );
        app.search_query.text = "needle".into();
        app.run_search();
        drain_search(&mut app);
        assert_eq!(
            app.search_report.total,
            1,
            "the folder's own file matched, the project's other file did not: {}",
            app.search_report.summary()
        );
        assert!(
            app.search_report.files[0].path.ends_with("dut.v"),
            "the hit is inside the folder that was asked for"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Ctrl+Shift+F starts from the word a person has already highlighted, which is the
    /// difference between searching and retyping.
    #[test]
    fn a_search_starts_from_the_word_the_editor_is_holding_down() {
        let dir = tree_project("prefill");
        let p = dir.join("dut.v");
        std::fs::write(&p, "module dut;\n  wire counter_out;\nendmodule\n").unwrap();
        let mut app = App::blank();
        app.set_root(dir.clone());
        let ps = p.to_string_lossy().to_string();
        app.open_file_tab(&ps);
        let pane = app.root.leaf_id_for_tab(&ps).expect("a tab holds it");
        let ctx = Context::default();
        // the editor's own selection state: `counter_out`, nothing else
        let text = std::fs::read_to_string(&p).unwrap();
        let at = text.find("counter_out").unwrap();
        let a = text[..at].chars().count();
        let b = a + "counter_out".chars().count();
        let mut st = egui::text_edit::TextEditState::default();
        st.cursor.set_char_range(Some(egui::text::CCursorRange::two(
            egui::text::CCursor::new(a),
            egui::text::CCursor::new(b),
        )));
        st.store(&ctx, editor::widget_id(&ps, pane));

        app.open_search_from_selection(&ctx);
        assert_eq!(
            app.search_query.text, "counter_out",
            "the word is in the box"
        );
        assert!(app.search_focus, "and the box takes the caret");
        assert!(app.show_browser, "the dock is open");
        assert_eq!(app.side_view, SideView::Search, "on the search view");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A two-file design whose board has something for a search to name.
    fn marks_project(tag: &str) -> std::path::PathBuf {
        let dir = tree_project(tag);
        std::fs::write(
            dir.join("top.sv"),
            "module top(input clk, output [3:0] q);\n  counter u_ctr (.clk(clk), .q(q));\nendmodule\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("counter.sv"),
            "module counter(input clk, output [3:0] q);\n  reg [3:0] q;\nendmodule\n",
        )
        .unwrap();
        dir
    }

    /// The same app, with the board's worth of results already in hand.
    fn marks_loaded(tag: &str) -> App {
        let dir = marks_project(tag);
        let tops = dir.join("top.sv").to_string_lossy().to_string();
        let cs = dir.join("counter.sv").to_string_lossy().to_string();
        let top_path = tops.clone();
        let mut a = App::blank();
        a.set_root(dir.clone());
        assert!(a.load_files(&[tops, cs], &top_path), "{}", a.status);
        a.search_board_on = true;
        a.run_search();
        drain_search(&mut a);
        a
    }

    /// A bus on the board has to say how wide it is. The notation digital diagrams
    /// actually use is a tick across the trace with the bit count: one line labelled "4"
    /// is four signals carried together, which is not the same claim as one line, and
    /// not the same claim as four lines.
    #[test]
    fn the_board_marks_a_bus_with_its_width() {
        let dir = marks_project("buswidth");
        let tops = dir.join("top.sv").to_string_lossy().to_string();
        let cs = dir.join("counter.sv").to_string_lossy().to_string();
        let top_path = tops.clone();
        let mut a = App::blank();
        a.set_root(dir);
        assert!(a.load_files(&[tops, cs], &top_path), "{}", a.status);
        a.center = Center::Board;
        let marked: Vec<_> = a
            .lay
            .wires
            .iter()
            .filter(|w| w.bus_mark)
            .map(|w| (w.label.clone(), w.width))
            .collect();
        assert!(
            marked.iter().any(|(_, wd)| *wd == 4),
            "the [3:0] bus is not known to be four bits: {marked:?}"
        );
        let view = Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 620.0));
        let ctx = Context::default();
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(view),
                ..Default::default()
            },
            |ui| {
                let (resp, painter) = ui.allocate_painter(view.size(), Sense::click_and_drag());
                a.origin = resp.rect.min.to_vec2();
                a.paint_board(&resp, &painter, resp.rect, &ctx);
            },
        );
        out.textures_delta.clear();
        let ws = words(&out);
        assert!(
            ws.iter().any(|w| w == "4"),
            "the board does not say how wide the bus is: {ws:?}"
        );
    }

    #[test]
    fn a_box_never_parks_itself_on_the_overview() {
        // the minimap says where on the design you are. a column of result boxes
        // parked on top of it would hide the map of the very results it lists.
        // a letter, not a whole name: one query should mark several parts, which is
        // what makes a column long enough to reach the corner the overview occupies
        let mut a = marks_loaded("boardmap");
        a.search_query.text = "c".into();
        a.run_search();
        drain_search(&mut a);
        assert!(
            a.search_board.len() >= 4,
            "one letter should mark several parts: {:?}",
            a.search_board
                .iter()
                .map(|h| h.name.clone())
                .collect::<Vec<_>>()
        );
        // small enough that the overview takes a proper bite out of the canvas
        let view = Rect::from_min_size(Pos2::new(0.0, 0.0), Vec2::new(560.0, 380.0));
        let mm = a
            .minimap_rect(view)
            .expect("a canvas this size gets an overview");
        let marks = a.search_marks(view);
        assert!(!marks.callouts.is_empty(), "the board should be marked up");
        for (cr, _) in &marks.callouts {
            assert!(
                !cr.intersects(mm),
                "a box sits on the overview: box {cr:?}, overview {mm:?}"
            );
        }
    }

    #[test]
    fn a_board_search_marks_the_part_it_named_with_a_box_that_points_at_it() {
        let dir = tree_project("boardmarks");
        std::fs::write(
            dir.join("top.sv"),
            "module top(input clk, output [3:0] q);\n  counter u_ctr (.clk(clk), .q(q));\nendmodule\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("counter.sv"),
            "module counter(input clk, output [3:0] q);\n  reg [3:0] q;\nendmodule\n",
        )
        .unwrap();
        let tops = dir.join("top.sv").to_string_lossy().to_string();
        let cs = dir.join("counter.sv").to_string_lossy().to_string();
        let mut a = App::blank();
        a.set_root(dir.clone());
        let top_path = dir.join("top.sv").to_string_lossy().to_string();
        assert!(
            a.load_files(&[tops, cs], &top_path),
            "the design elaborates: {}",
            a.status
        );
        a.search_board_on = true;
        a.search_query.text = "u_ctr".into();
        a.run_search();
        drain_search(&mut a);
        assert!(
            !a.search_board.is_empty(),
            "the board knows the instance it draws"
        );
        let chip_scope = a.search_board[0].scope;

        let view = Rect::from_min_size(Pos2::new(0.0, 0.0), Vec2::new(800.0, 600.0));
        let marks = a.search_marks(view);
        assert!(
            !marks.callouts.is_empty(),
            "a result on the board gets a box on the board"
        );
        for (cr, _) in &marks.callouts {
            assert!(
                view.contains(cr.min) && view.contains(cr.max),
                "the box stays on the canvas: {cr:?} in {view:?}"
            );
        }
        for (cr, i) in &marks.callouts {
            let tr = marks.targets.iter().find(|(_, j)| j == i).unwrap().0;
            assert!(
                !cr.expand(-2.0).intersects(tr),
                "the box is not sitting on the part it names: box {cr:?}, part {tr:?}"
            );
            // the leader line goes from the box to the part, so the two are connected
            let line = search::leader(
                [cr.min.x, cr.min.y, cr.max.x, cr.max.y],
                [tr.center().x, tr.center().y],
            );
            assert_eq!(
                line.len(),
                4,
                "the leader is a right-angled path to the part"
            );
        }

        let ctx = Context::default();
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(view),
                ..Default::default()
            },
            |ui| {
                let (resp, painter) = ui.allocate_painter(view.size(), Sense::click_and_drag());
                a.origin = resp.rect.min.to_vec2();
                a.paint_board(&resp, &painter, resp.rect, &ctx);
            },
        );
        out.textures_delta.clear();
        let txt = words(&out);
        assert!(
            txt.iter().any(|s| s == "u_ctr  chip"),
            "the box names the part and what it is: {txt:?}"
        );
        let _ = chip_scope;
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn clicking_a_board_box_selects_the_part_it_names_and_not_the_wire_under_it() {
        let dir = tree_project("boardclick");
        // A top module with enough pins, on both edges, that they run the height of the
        // canvas: that is what puts a pin under a callout box rather than beside one.
        std::fs::write(
            dir.join("top.sv"),
            "module top(\n  input clk, input rst,\n  input [3:0] d0, d1, d2, d3, d4, d5,\n  output [3:0] q0, q1, q2, q3, q4, q5\n);\n  counter u_ctr0 (.clk(clk), .d(d0), .q(q0));\n  counter u_ctr1 (.clk(clk), .d(d1), .q(q1));\n  counter u_ctr2 (.clk(clk), .d(d2), .q(q2));\nendmodule\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("counter.sv"),
            "module counter(input clk, input [3:0] d, output [3:0] q);\n  reg [3:0] q;\nendmodule\n",
        )
        .unwrap();
        let tops = dir.join("top.sv").to_string_lossy().to_string();
        let cs = dir.join("counter.sv").to_string_lossy().to_string();
        let mut a = App::blank();
        a.set_root(dir.clone());
        assert!(
            a.load_files(&[tops.clone(), cs], &tops),
            "the design elaborates: {}",
            a.status
        );
        a.search_board_on = true;
        a.search_query.text = "u_ctr1".into();
        a.origin = Vec2::ZERO;
        a.run_search();
        drain_search(&mut a);
        assert!(
            a.search_board
                .iter()
                .all(|h| h.kind != search::BoardKind::Port),
            "the query names a chip, not a pin: {:?}",
            a.search_board
                .iter()
                .map(|h| (&h.name, h.kind.name()))
                .collect::<Vec<_>>()
        );
        let view = Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0));
        // Then: pan the design until one of its pins sits under a callout box. That
        // overlap is the case the guard is about — the box is a button, and whatever it
        // happens to float over is not asked.
        a.zoom = 1.0;
        let ys: Vec<f32> = a.lay.ports.iter().map(|q| q.pos.y).collect();
        let y0 = ys.iter().cloned().fold(f32::INFINITY, f32::min);
        let y1 = ys.iter().cloned().fold(f32::NEG_INFINITY, f32::max);
        a.cam = Pos2::new(400.0, 300.0).to_vec2() - Vec2::new(0.0, (y0 + y1) * 0.5);
        let mut found: Option<(Rect, usize, crate::layout::PortNode)> = None;
        'pins: for port in a.lay.ports.clone() {
            for _ in 0..8 {
                let marks = a.search_marks(view);
                let Some((cr, which)) = marks.callouts.first().copied() else {
                    continue 'pins;
                };
                let pin = a.to_screen(Pos2::new(port.pos.x, port.pos.y));
                if cr.contains(pin) {
                    found = Some((cr, which, port.clone()));
                    break 'pins;
                }
                // pull the design toward the box until the pin is under it
                a.cam += cr.center() - pin;
            }
        }
        let (cr, which, under) =
            found.expect("a pin ends up under a callout box, which is what this checks");
        let pin = a.to_screen(Pos2::new(under.pos.x, under.pos.y));
        assert!(
            cr.contains(pin),
            "the pin is under the box, which is the whole point"
        );
        let before = a.sim.read(&under.loc).as_u64();

        let ctx = Context::default();
        let paint = |a: &mut App, events: Vec<egui::Event>| -> egui::FullOutput {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(view),
                    events,
                    ..Default::default()
                },
                |ui| {
                    let (resp, painter) = ui.allocate_painter(view.size(), Sense::click_and_drag());
                    a.origin = resp.rect.min.to_vec2();
                    a.paint_board(&resp, &painter, resp.rect, &ctx);
                },
            );
            out.textures_delta.clear();
            out
        };
        paint(&mut a, vec![egui::Event::PointerMoved(pin)]);
        paint(&mut a, left_click(pin));
        assert_eq!(
            a.focus, a.search_board[which].scope,
            "the box's own part is what got entered"
        );
        assert!(
            a.selected.is_none(),
            "the pin the box was covering was not selected"
        );
        assert_eq!(
            a.sim.read(&under.loc).as_u64(),
            before,
            "and it was not poked either"
        );
        assert!(
            app_status_names(&a.status, &a.search_board[which].name),
            "the status says what was picked: {}",
            a.status
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    fn app_status_names(status: &str, name: &str) -> bool {
        status.contains(name)
    }

    #[test]
    fn the_board_chip_taking_the_marks_off_also_ends_the_search() {
        let dir = tree_project("boardclear");
        std::fs::write(
            dir.join("top.sv"),
            "module top(input clk);\n  counter u_ctr (.clk(clk));\nendmodule\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("counter.sv"),
            "module counter(input clk);\nendmodule\n",
        )
        .unwrap();
        let tops = dir.join("top.sv").to_string_lossy().to_string();
        let cs = dir.join("counter.sv").to_string_lossy().to_string();
        let mut a = App::blank();
        a.set_root(dir.clone());
        assert!(
            a.load_files(&[tops.clone(), cs], &tops),
            "the design elaborates: {}",
            a.status
        );
        a.search_board_on = true;
        a.search_query.text = "u_ctr".into();
        a.zoom = 1.0;
        a.origin = Vec2::ZERO;
        a.cam = Pos2::new(400.0, 300.0).to_vec2() - {
            let b = &a.lay.boxes[0];
            Vec2::new((b.rect[0] + b.rect[2]) * 0.5, (b.rect[1] + b.rect[3]) * 0.5)
        };
        a.run_search();
        drain_search(&mut a);
        let view = Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0));
        assert!(!a.search_marks(view).callouts.is_empty());
        let ctx = Context::default();
        let paint = |a: &mut App, events: Vec<egui::Event>| -> egui::FullOutput {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(view),
                    events,
                    ..Default::default()
                },
                |ui| {
                    let (resp, painter) = ui.allocate_painter(view.size(), Sense::click_and_drag());
                    a.origin = resp.rect.min.to_vec2();
                    a.paint_board(&resp, &painter, resp.rect, &ctx);
                },
            );
            out.textures_delta.clear();
            out
        };
        let first = paint(&mut a, vec![]);
        let chip = spot_starting(&first, " on the board")
            .or_else(|| draws(&first, "1 on the board   ✕").first().copied());
        let dismiss =
            chip.expect("the canvas says how many marks it carries and offers to clear them");
        paint(&mut a, vec![egui::Event::PointerMoved(dismiss)]);
        paint(&mut a, left_click(dismiss));
        assert!(
            a.search_query.text.is_empty() && a.search_board.is_empty(),
            "dismissing on the board ends the search, not just the picture"
        );
        assert!(
            a.search_marks(view).callouts.is_empty(),
            "and the boxes go with it"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_right_click_on_blank_explorer_offers_to_create_here_a_row_does_not() {
        let dir = tree_project("blank");
        std::fs::write(dir.join("dut.v"), "module dut; endmodule\n").unwrap();
        let mut app = App::blank();
        app.set_root(dir.clone());
        let mut ex = Explorer::new(&mut app);

        let first = ex.run(vec![]);
        let row = spot(&first, "dut.v").expect("the tree lists dut.v");
        // well below the last row, but inside the tree area: nothing there
        let deepest = spots(&first)
            .iter()
            .map(|(_, p, _, h)| p.y + h)
            .fold(row.y, f32::max);
        let blank = Pos2::new(row.x, (deepest + 60.0).min(500.0));

        ex.run(right_click(row));
        let txt = words(&ex.run(vec![]));
        assert!(
            txt.iter().any(|s| s == "Copy Relative Path"),
            "a row keeps its own menu: {txt:?}"
        );
        assert!(
            !txt.iter().any(|s| s == "New Folder…"),
            "the blank menu must not open under a row: {txt:?}"
        );

        ex.run(right_click(blank));
        let txt = words(&ex.run(vec![]));
        for want in ["New File…", "New Folder…", "Open Containing Folder"] {
            assert!(
                txt.iter().any(|s| s == want),
                "{want} missing from the blank menu: {txt:?}"
            );
        }
        assert!(
            !txt.iter().any(|s| s == "Copy Relative Path"),
            "empty space is not a row: {txt:?}"
        );

        // the menu does what it says: clicking New Folder starts the create flow
        let menu = ex.run(vec![]);
        let item = spot(&menu, "New Folder…").expect("the blank menu offers New Folder");
        ex.run(left_click(item));
        ex.run(vec![]);
        assert!(
            matches!(ex.app.entry, Some(Entry::NewFolder)),
            "New Folder in the menu opens the create prompt"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A folder is a place to put things, so its own menu says so — and the box
    /// it opens is a row of that folder asking for a name *and* a type.
    #[test]
    fn right_clicking_a_folder_offers_a_new_file_whose_type_names_the_extension() {
        let dir = tree_project("dir");
        let rtl = dir.join("rtl");
        std::fs::create_dir_all(&rtl).unwrap();
        std::fs::write(rtl.join("dut.v"), "module dut; endmodule\n").unwrap();
        std::fs::write(dir.join("top.sv"), "module top; endmodule\n").unwrap();
        let mut app = App::blank();
        app.set_root(dir.clone());
        let mut ex = Explorer::new(&mut app);

        let first = ex.run(vec![]);
        let folder = spot(&first, "rtl").expect("the tree lists the rtl folder");
        let file = spot(&first, "top.sv").expect("the tree lists top.sv");

        // a folder's menu creates inside that folder
        ex.run(right_click(folder));
        let txt = words(&ex.run(vec![]));
        for want in ["New File…", "New Folder…", "Rename…", "Delete"] {
            assert!(
                txt.iter().any(|s| s == want),
                "{want} missing from a folder's menu: {txt:?}"
            );
        }
        // a file is not a place to put things, so its menu does not offer one
        ex.run(right_click(file));
        let txt = words(&ex.run(vec![]));
        assert!(
            !txt.iter().any(|s| s == "New File…"),
            "a file row must not offer to create inside it: {txt:?}"
        );

        ex.run(right_click(folder));
        let menu = ex.run(vec![]);
        let item = spot(&menu, "New File…").expect("a folder's menu offers a new file");
        ex.run(left_click(item));
        let prompt = ex.run(vec![]);
        assert!(
            matches!(ex.app.entry, Some(Entry::NewFile)),
            "New File in the folder menu opens the create prompt"
        );
        assert_eq!(
            ex.app.entry_dir.as_deref(),
            Some(rtl.as_path()),
            "the prompt points at the right-clicked folder, not the one being browsed"
        );
        // the box is a row of rtl/, not a field above the tree: it sits inside
        // the folder, after that folder's own rows
        let said = words(&prompt);
        let box_at = spot(&prompt, "type…").expect("the new file box asks for a type: {said:?}");
        let inside = spot(&prompt, "dut.v").expect("rtl's own file is listed");
        assert!(
            box_at.x > folder.x + 16.0 && box_at.y > inside.y,
            "the box is a row inside rtl/: folder row at {folder:?}, box at {box_at:?}, last file row at {inside:?}"
        );
        assert!(
            said.iter().any(|s| s == "name (e.g. adder.sv, tb.py)"),
            "the box is empty and says what it wants: {said:?}"
        );

        // the name is typed into the box; then the type picker at its end gives
        // it an extension, without creating anything yet
        ex.app.entry_name = "counter".into();
        let row = ex.run(vec![]);
        assert!(
            words(&row).iter().any(|s| s == "counter"),
            "the box shows the typed name"
        );
        let picker = spot(&row, "type…").expect("the new file box offers a file type");
        ex.run(left_click(picker));
        let list = ex.run(vec![]);
        let kinds = words(&list);
        for want in ["SystemVerilog", "Python testbench", "no extension"] {
            assert!(
                kinds.iter().any(|s| s.starts_with(want)),
                "{want} missing from the type list: {kinds:?}"
            );
        }
        let python = spot_starting(&list, "Python testbench").expect("the type list offers Python");
        ex.run(left_click(python));
        let named = ex.run(vec![]);
        assert_eq!(
            ex.app.entry_name, "counter.py",
            "picking a type rewrites the extension of the typed name"
        );
        assert!(
            ex.app.entry.is_some(),
            "choosing a type is not choosing to create the file yet"
        );
        let shown = words(&named);
        assert!(
            shown.iter().any(|s| s == ".py"),
            "the box now names the type it has: {shown:?}"
        );

        // Enter creates it inside the folder, from that type's template
        ex.run(key(egui::Key::Enter));
        ex.run(vec![]);
        let made = rtl.join("counter.py");
        assert!(made.is_file(), "counter.py was created inside rtl/");
        assert!(
            !dir.join("counter.py").is_file(),
            "…and not beside it, where the tree was browsing"
        );
        let text = std::fs::read_to_string(&made).unwrap();
        assert!(
            text.contains("import svboard as sb"),
            "a .py file starts from the testbench template: {text:?}"
        );
        assert_eq!(
            ex.app.active_tab.as_deref(),
            Some(made.to_string_lossy().as_ref()),
            "the new file opens where it was made"
        );
        assert!(ex.app.entry.is_none(), "the prompt closed with the name");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A rename edits the name on the row itself: one name on screen, in the
    /// place the row already had it, not a separate field above the tree.
    #[test]
    fn rename_edits_the_name_on_its_own_row_not_in_a_box_above_the_tree() {
        let dir = tree_project("rename");
        std::fs::write(dir.join("dut.v"), "module dut; endmodule\n").unwrap();
        let mut app = App::blank();
        app.set_root(dir.clone());
        let mut ex = Explorer::new(&mut app);

        let first = ex.run(vec![]);
        let row = spot(&first, "dut.v").expect("the tree lists dut.v");
        ex.run(right_click(row));
        let menu = ex.run(vec![]);
        let item = spot(&menu, "Rename…").expect("a row's menu offers Rename");
        ex.run(left_click(item));
        let on_row = ex.run(vec![]);
        assert!(
            matches!(ex.app.entry, Some(Entry::Rename(_))),
            "Rename opens the prompt"
        );
        assert_eq!(ex.app.entry_name, "dut.v", "the box starts on that name");
        let at = draws(&on_row, "dut.v");
        assert_eq!(
            at.len(),
            1,
            "the row is the box: the name is drawn once, not as a label and again above the tree: {:?}",
            words(&on_row)
        );
        assert!(
            (at[0].y - row.y).abs() < 20.0,
            "the box sits on the row it renames: row at {row:?}, box at {:?}",
            at[0]
        );

        ex.app.entry_name = "counter.sv".into();
        ex.run(key(egui::Key::Enter));
        ex.run(vec![]);
        assert!(dir.join("counter.sv").is_file(), "dut.v became counter.sv");
        assert!(!dir.join("dut.v").is_file(), "the old name is gone");
        assert!(ex.app.entry.is_none(), "the prompt closed with the rename");
        let again = ex.run(vec![]);
        assert!(
            again.shapes.iter().any(
                |s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text() == "counter.sv")
            ),
            "the tree lists the new name"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The filter box is not on screen until asked for, and hiding it stops the
    /// filtering it was doing.
    #[test]
    fn the_explorer_filter_box_is_hidden_until_the_search_button_is_used() {
        let dir = tree_project("filter");
        std::fs::write(dir.join("dut.v"), "module dut; endmodule\n").unwrap();
        let mut app = App::blank();
        app.set_root(dir.clone());
        let mut ex = Explorer::new(&mut app);

        // The search icon is the first item of the tree-controls row, so it is
        // the leftmost widget on the line the collapse button sits on. That row
        // does not move when the box opens, so one point clicks it open and shut
        // again.
        let first = ex.run(vec![]);
        let row = spot(&first, "⊟").expect("the row has the collapse button");
        let magnifier = ex.leftmost_on(row.y);
        let txt = words(&first);
        assert!(
            !txt.iter().any(|s| s == "filter files…"),
            "the filter box is hidden until asked for: {txt:?}"
        );
        assert!(
            txt.iter().any(|s| s == "dut.v"),
            "the tree is listed: {txt:?}"
        );

        ex.run(left_click(magnifier));
        let open = ex.run(vec![]);
        assert!(
            words(&open).iter().any(|s| s == "filter files…"),
            "the search button opens the filter box: {:?}",
            words(&open)
        );
        ex.app.tree_filter = "nope".into();
        let hidden = ex.run(vec![]);
        assert!(
            !words(&hidden).iter().any(|s| s == "dut.v"),
            "a filter that is showing filters the tree"
        );

        ex.run(left_click(magnifier));
        let shut = ex.run(vec![]);
        let txt = words(&shut);
        assert!(
            !txt.iter().any(|s| s == "filter files…"),
            "the search button closes it again: {txt:?}"
        );
        assert!(
            ex.app.tree_filter.is_empty(),
            "a filter nobody can see must not keep hiding files"
        );
        assert!(
            txt.iter().any(|s| s == "dut.v"),
            "the tree is back: {txt:?}"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A name longer than the panel is not cut short: it keeps its length, so
    /// the tree scrolls sideways and the name can still be read in full.
    #[test]
    fn a_long_name_in_the_tree_is_scrolled_to_not_cut_short() {
        let dir = tree_project("wide");
        let long = "a_very_long_module_instance_name_that_does_not_fit_this_panel.v";
        std::fs::write(dir.join(long), "module a; endmodule\n").unwrap();
        let mut app = App::blank();
        app.set_root(dir.clone());
        let mut ex = Explorer::new(&mut app);
        let out = ex.run(vec![]);
        assert_eq!(
            draws(&out, long).len(),
            1,
            "the name is drawn whole, not with an ellipsis: {:?}",
            words(&out)
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    // --- Simulate menu commands: what they do, without a window -----------

    /// A folder with a counter in it, loaded as the design.
    fn design_in_a_folder(tag: &str) -> (App, std::path::PathBuf) {
        let dir = tree_project(tag);
        let src = dir.join("counter.sv");
        std::fs::write(
            &src,
            "module counter(\n    input  logic       clk,\n    input  logic       rst,\n    output logic [7:0] q\n);\n    always_ff @(posedge clk) begin\n        if (rst) q <= '0;\n        else     q <= q + 1;\n    end\nendmodule\n",
        )
        .unwrap();
        let mut a = App::blank();
        a.set_root(dir.clone());
        a.rate_mhz = 1.0;
        a.load_file(&src.to_string_lossy());
        assert!(a.loaded, "the counter elaborates: {}", a.status);
        (a, dir)
    }

    #[test]
    fn run_to_time_walks_the_clock_to_the_time_typed_and_stops_there() {
        let (mut a, dir) = design_in_a_folder("runto");
        let target = waves::parse_time("2us").expect("2us is a time");
        a.start_run_to_time();
        assert!(a.run_to_open, "the menu item opens a prompt");
        assert_eq!(
            a.run_to_text,
            waves::fmt_t(a.sim.time_fs_i64()),
            "the prompt starts at where the clock is"
        );
        a.run_to_time(target);
        assert_eq!(a.run_to_fs, Some(target), "the jump is queued");
        assert!(!a.run_to_open, "the prompt closes once the jump starts");
        assert!(!a.running, "walking to a time is not free-running");
        let mut frames = 0;
        while a.run_to_tick() && frames < 50 {
            frames += 1;
        }
        assert!(
            a.sim.time_fs_i64() >= target,
            "the clock reached {}, it was left at {}",
            waves::fmt_t(target),
            waves::fmt_t(a.sim.time_fs_i64())
        );
        assert!(a.run_to_fs.is_none(), "the jump ends when it arrives");
        assert!(a.status.contains("ran to"), "{}", a.status);
        // a time already passed is refused, not left to spin reaching nothing
        a.run_to_time(target);
        assert!(a.run_to_fs.is_none());
        assert!(a.status.contains("already at"), "{}", a.status);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn running_the_designs_testbench_writes_one_when_the_folder_has_none() {
        let (mut a, dir) = design_in_a_folder("tb");
        a.run_design_testbench();
        let made = dir.join("counter_tb.py");
        assert!(
            made.is_file(),
            "the bench the design did not have is written beside it"
        );
        let text = std::fs::read_to_string(&made).unwrap();
        assert!(
            text.contains("import svboard as sb") && text.contains("# Top module: counter"),
            "it is the template for this design's top: {text}"
        );
        assert!(
            a.console
                .iter()
                .any(|(_, t)| t.contains("wrote counter_tb.py")),
            "the console says what it had to make: {:?}",
            a.console
        );
        assert_eq!(
            a.active_tab.as_deref(),
            Some(made.to_string_lossy().as_ref()),
            "the bench that was run is the one on screen"
        );
        a.stop_script();
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The middle of the breadcrumb row, found by the start of the path it names:
    /// a narrow panel wraps a long path into more than one drawn piece, so an
    /// exact match is not reliable.
    fn breadcrumb_start(p: &std::path::Path) -> String {
        let s = p.display().to_string();
        let cut = s.find('/').unwrap_or(0);
        let cut = s[cut + 1..]
            .find('/')
            .map(|i| cut + 1 + i)
            .unwrap_or(s.len());
        s[..cut].to_string()
    }

    /// Press and release one key with modifiers, for the shortcuts that belong to
    /// the tree rather than to a box holding the caret.
    fn key_with(k: egui::Key, m: egui::Modifiers) -> Vec<egui::Event> {
        let ev = |pressed: bool| egui::Event::Key {
            key: k,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: m,
        };
        vec![ev(true), ev(false)]
    }

    /// Put a file in front of the app the way opening it would, with an unsaved
    /// buffer, so a test can see whether a move on disk follows it.
    fn hold_a_tab(app: &mut App, path: &str) {
        app.open_files.push(path.to_string());
        app.active_tab = Some(path.to_string());
        let pane = app.root.id();
        if let Some(l) = app.root.find_leaf_mut(pane) {
            l.tabs.push(path.to_string());
            l.active_tab = Some(path.to_string());
        }
        app.src_cache.insert(
            path.to_string(),
            "module dut; endmodule // edited\n".to_string(),
        );
        app.dirty.insert(path.to_string());
        app.dirty_since.insert(path.to_string(), 0.0);
    }

    /// A file the parser cannot read, and a file svboard had to approximate something in,
    /// are findable while still browsing: their rows are reddened and ambered
    /// respectively. Nobody has to open a file to know it is the one to fix.
    #[test]
    fn a_file_that_will_not_parse_is_tinted_in_the_tree() {
        let dir = tree_project("tint");
        std::fs::write(dir.join("good.sv"), "module good; endmodule\n").unwrap();
        std::fs::write(
            dir.join("bad.sv"),
            "module bad(input a);\n  assign a = ;\nendmodule\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("noted.sv"),
            "module noted(input clk);\n  reg q;\n  task sync;\n    @(negedge clk) q = 1'b1;\n  endtask\nendmodule\n",
        )
        .unwrap();
        std::fs::write(dir.join("notes.md"), "# no checker, no verdict\n").unwrap();

        let a0 = App::blank();
        let th = a0.th;
        let red = theme::flag_tint(&th, diag::Flag::Bad).expect("an unreadable file is tinted");
        let amber = theme::flag_tint(&th, diag::Flag::Warn).expect("an approximated file is tinted");
        assert_ne!(red, amber, "the two states are told apart by eye, not by name");
        for c in [red, amber] {
            assert!(
                (c.a() as u32) < 96,
                "#{c:?} is a tint, not a highlight: the tree still has to read"
            );
        }

        let mut a = App::blank();
        a.set_root(dir.clone());
        let mut ex = Explorer::new(&mut a);
        let out = ex.run(vec![]);
        let filled = |out: &egui::FullOutput, y: f32, want: egui::Color32| {
            out.shapes.iter().any(|s| match &s.shape {
                egui::Shape::Rect(r) => r.fill == want && r.rect.y_range().contains(y),
                _ => false,
            })
        };

        let bad = spot(&out, "bad.sv").expect("the broken file is listed");
        assert!(
            filled(&out, bad.y, red),
            "a file that will not parse is reddened where it is listed"
        );
        let noted = spot(&out, "noted.sv").expect("the approximated file is listed");
        assert!(
            filled(&out, noted.y, amber),
            "a file svboard had to approximate something in is ambered"
        );
        assert!(
            !filled(&out, noted.y, red),
            "a note is not painted as an error: {:?} on {:?}",
            ex.app.file_flags.get(&noted.to_string()),
            amber
        );
        let good = spot(&out, "good.sv").expect("the clean file is listed");
        assert!(
            !filled(&out, good.y, red) && !filled(&out, good.y, amber),
            "a file with nothing wrong with it carries no colour"
        );
    }

    /// Judging a file means reading and parsing it, and the tree is painted every frame:
    /// a folder of two thousand sources cannot be parsed twice a second. The verdicts
    /// arrive a few files at a time, like a linter's marks, and are kept until the file
    /// itself changes.
    #[test]
    fn the_tree_judges_a_few_files_per_frame_and_remembers_the_verdicts() {
        let dir = tree_project("tintbudget");
        let n = MAX_PROBE_PER_FRAME + 16;
        for i in 0..n {
            std::fs::write(
                dir.join(format!("m{i}.sv")),
                "module x(input a);\n  assign a = ;\nendmodule\n",
            )
            .unwrap();
        }
        let mut a = App::blank();
        a.set_root(dir.clone());
        let mut ex = Explorer::new(&mut a);
        ex.run(vec![]);
        assert!(
            ex.app.file_flags.len() <= MAX_PROBE_PER_FRAME,
            "one frame reads at most what it can afford: {} judged",
            ex.app.file_flags.len()
        );
        assert!(
            ex.app.file_flags.len() >= 4,
            "and it makes a start: {} judged",
            ex.app.file_flags.len()
        );
        let first = ex.app.file_flags.len();
        ex.run(vec![]);
        assert!(
            ex.app.file_flags.len() > first,
            "the rest of the folder is judged on the frames after it"
        );
        let judged = ex.app.file_flags.len();
        ex.run(vec![]);
        ex.run(vec![]);
        assert_eq!(
            ex.app.file_flags.len(),
            judged,
            "a file nobody has touched is not read again to colour its row"
        );
    }

    /// The up button is not decoration at the project root: the tree is drawn from
    /// wherever the Explorer is standing, so one level up shows the folders this
    /// project happens to sit among, without reopening anything.
    #[test]
    fn going_up_out_of_the_project_folder_takes_the_whole_tree_with_it() {
        let dir = tree_project("uptree");
        let proj = dir.join("proj");
        std::fs::create_dir_all(proj.join("rtl")).unwrap();
        std::fs::write(proj.join("rtl/counter.sv"), "module counter; endmodule\n").unwrap();
        std::fs::create_dir_all(dir.join("scratch")).unwrap();
        std::fs::write(dir.join("notes.md"), "# notes\n").unwrap();

        let mut a = App::blank();
        a.set_root(proj.clone());
        let mut ex = Explorer::new(&mut a);

        let first = ex.run(vec![]);
        let row = spot_starting(&first, &breadcrumb_start(&proj)).unwrap_or_else(|| {
            panic!(
                "the breadcrumb names the folder the tree is standing on; drawn: {:?}",
                words(&first)
            )
        });
        assert!(
            !words(&first).iter().any(|w| w == "notes.md"),
            "the project's own tree stops at the project: {:?}",
            words(&first)
        );

        // the leftmost control of that row is the way up
        ex.run(left_click(ex.leftmost_on(row.y)));
        assert_eq!(
            ex.app.browser_path.clone(),
            dir.to_string_lossy().to_string(),
            "up should land on the folder the project sits in"
        );
        assert_eq!(ex.app.explorer_root(), dir);
        assert!(
            ex.app.status.contains("above the project folder"),
            "the status has to say the tree left the project: {}",
            ex.app.status
        );

        let out = ex.run(vec![]);
        for want in ["notes.md", "scratch", "proj"] {
            assert!(
                words(&out).iter().any(|w| w == want),
                "{want} missing from the tree one level up: {:?}",
                words(&out)
            );
        }
        // the project folder is a folder of that tree now: its files are one click
        // away, not gone
        let proj_row = spot(&out, "proj").expect("the project folder as a row of its parent");
        ex.run(left_click(proj_row));
        let out = ex.run(vec![]);
        assert!(
            words(&out).iter().any(|w| w == "rtl"),
            "the project's own folders should show once it is expanded: {:?}",
            words(&out)
        );

        // Standing above the project, there is one way back down that a row cannot
        // offer in a single click: a project whose folder has scrolled out of the
        // tree, or is several levels below, is still one button away.
        let at_proj = spot_starting(&ex.run(vec![]), &breadcrumb_start(&proj))
            .expect("the breadcrumb, back at the project folder");
        ex.run(left_click(ex.leftmost_on(at_proj.y)));
        assert!(
            !ex.app
                .browser_path
                .ends_with(&proj.to_string_lossy().to_string()),
            "up again should leave the project folder: {}",
            ex.app.browser_path
        );
        let menu = ex.run(vec![]);
        let back = spot(&menu, "Project")
            .unwrap_or_else(|| panic!("a way back to the project folder: {:?}", words(&menu)));
        ex.run(left_click(back));
        assert_eq!(ex.app.browser_path, proj.to_string_lossy().to_string());
        assert!(
            ex.app.status.contains("project folder"),
            "{}",
            ex.app.status
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Cutting in the Explorer is svboard's own clipboard, not the desktop's, and
    /// the point of it is that everything that knew the old name follows the move.
    #[test]
    fn cutting_a_row_and_pasting_it_into_a_folder_takes_the_open_tab_with_it() {
        let dir = tree_project("cut");
        let rtl = dir.join("rtl");
        let out = dir.join("out");
        std::fs::create_dir_all(&rtl).unwrap();
        std::fs::create_dir_all(&out).unwrap();
        let dut = rtl.join("dut.v");
        std::fs::write(&dut, "module dut; endmodule\n").unwrap();
        std::fs::write(dir.join("top.sv"), "module top; endmodule\n").unwrap();

        let mut a = App::blank();
        a.set_root(dir.clone());
        a.expanded.insert(rtl.clone());
        let duts = dut.to_string_lossy().to_string();
        hold_a_tab(&mut a, &duts);
        let mut ex = Explorer::new(&mut a);

        let first = ex.run(vec![]);
        let row = spot(&first, "dut.v").expect("the tree lists rtl/dut.v");
        ex.run(right_click(row));
        let txt = words(&ex.run(vec![]));
        for want in ["Cut", "Copy"] {
            assert!(
                txt.iter().any(|s| s == want),
                "{want} missing from a file row's menu: {txt:?}"
            );
        }
        let menu = ex.run(vec![]);
        let cut = spot(&menu, "Cut").expect("a file row offers Cut");
        ex.run(left_click(cut));
        assert!(
            ex.app
                .file_clip
                .as_ref()
                .is_some_and(|c| c.cut && c.paths == vec![dut.clone()]),
            "Cut should hold this one file: {:?}",
            ex.app.file_clip
        );
        assert!(
            dut.exists(),
            "Cut picks the file up, it does not delete it yet"
        );

        let folder = spot(&ex.run(vec![]), "out").expect("the tree lists the out folder");
        ex.run(right_click(folder));
        let txt = words(&ex.run(vec![]));
        assert!(
            txt.iter().any(|s| s == "Paste Into (dut.v)"),
            "a folder with something held offers to take it: {txt:?}"
        );
        let menu = ex.run(vec![]);
        let paste = spot(&menu, "Paste Into (dut.v)").expect("Paste Into in the folder menu");
        ex.run(left_click(paste));

        assert!(
            !dut.exists(),
            "a move leaves nothing behind at the old path"
        );
        assert!(
            out.join("dut.v").exists(),
            "and puts it where it was pasted"
        );
        assert!(
            ex.app.file_clip.is_none(),
            "a cut that landed is spent, so a second paste cannot duplicate it"
        );
        assert!(
            ex.app.status.contains("moved dut.v into out"),
            "{}",
            ex.app.status
        );

        // the tab, its buffer, its dirty marker and its diff baseline all move
        let moved = out.join("dut.v").to_string_lossy().to_string();
        assert_eq!(ex.app.open_files.len(), 1);
        assert_eq!(ex.app.open_files[0], moved, "the open tab follows the file");
        assert_eq!(ex.app.active_tab.as_deref(), Some(moved.as_str()));
        let pane = ex.app.root.id();
        assert_eq!(
            ex.app.root.find_leaf(pane).map(|l| l.tabs.clone()),
            Some(vec![moved.clone()]),
            "the pane's tab strip is rewritten too, not just the mirror field"
        );
        assert!(
            ex.app.dirty.contains(&moved),
            "an unsaved buffer stays unsaved"
        );
        assert_eq!(
            ex.app.src_cache.get(&moved).map(|s| s.as_str()),
            Some("module dut; endmodule // edited\n"),
            "the text being edited is not lost by a move"
        );
        assert!(
            !ex.app.dirty.contains(&duts) && !ex.app.src_cache.contains_key(&duts),
            "nothing is left keyed to a path that no longer exists"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The other half of the clipboard: a copy leaves the original alone, and the
    /// tab holding the original must keep holding it — re-targeting it to the copy
    /// would move the unsaved buffer out from under the person editing it.
    #[test]
    fn copying_a_row_pastes_a_second_copy_and_its_tab_stays_with_the_original() {
        let dir = tree_project("copyrow");
        let rtl = dir.join("rtl");
        let out = dir.join("out");
        std::fs::create_dir_all(&rtl).unwrap();
        std::fs::create_dir_all(&out).unwrap();
        let dut = rtl.join("dut.v");
        std::fs::write(&dut, "module dut; endmodule\n").unwrap();

        let mut a = App::blank();
        a.set_root(dir.clone());
        a.expanded.insert(rtl.clone());
        let duts = dut.to_string_lossy().to_string();
        hold_a_tab(&mut a, &duts);
        let mut ex = Explorer::new(&mut a);

        let row = spot(&ex.run(vec![]), "dut.v").expect("the tree lists rtl/dut.v");
        ex.run(right_click(row));
        let menu = ex.run(vec![]);
        let copy = spot(&menu, "Copy").expect("a file row offers Copy");
        ex.run(left_click(copy));
        assert!(
            ex.app.file_clip.as_ref().is_some_and(|c| !c.cut),
            "Copy holds the same path without meaning to move it: {:?}",
            ex.app.file_clip
        );

        let folder = spot(&ex.run(vec![]), "out").expect("the tree lists the out folder");
        ex.run(right_click(folder));
        let menu = ex.run(vec![]);
        let paste = spot(&menu, "Paste Into (dut.v)").expect("Paste Into in the folder menu");
        ex.run(left_click(paste));

        assert!(dut.exists(), "a copy keeps the original where it is");
        assert!(out.join("dut.v").exists(), "and writes another one");
        assert!(
            ex.app.file_clip.is_some(),
            "a copy is not spent by pasting it — the same copy can go in twice"
        );
        assert!(
            ex.app.status.contains("copied dut.v into out"),
            "{}",
            ex.app.status
        );
        assert_eq!(
            ex.app.open_files,
            vec![duts.clone()],
            "the open tab stays with the original file"
        );
        assert_eq!(ex.app.active_tab.as_deref(), Some(duts.as_str()));
        assert!(
            ex.app.dirty.contains(&duts) && ex.app.src_cache.contains_key(&duts),
            "the buffer of the original is untouched by pasting a copy of it"
        );
        assert!(
            !ex.app
                .src_cache
                .contains_key(&out.join("dut.v").to_string_lossy().to_string()),
            "the copy is a new file on disk, not a buffer the app was already holding"
        );

        // pasting the same copy again steps aside instead of overwriting
        ex.app.paste_files(Some(out.clone()));
        assert!(
            out.join("dut (2).v").exists(),
            "a second copy takes another name rather than replacing the first"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The same clipboard under the hand's other keys: Ctrl+X / Ctrl+C / Ctrl+V
    /// belong to the Explorer while it is holding a row, and paste lands where the
    /// Explorer is standing.
    #[test]
    fn ctrl_x_then_ctrl_v_in_the_tree_moves_the_row_being_held() {
        let dir = tree_project("ctrlcut");
        let rtl = dir.join("rtl");
        let out = dir.join("out");
        std::fs::create_dir_all(&rtl).unwrap();
        std::fs::create_dir_all(&out).unwrap();
        let dut = rtl.join("dut.v");
        std::fs::write(&dut, "module dut; endmodule\n").unwrap();
        std::fs::write(dir.join("top.sv"), "module top; endmodule\n").unwrap();

        let mut a = App::blank();
        a.set_root(dir.clone());
        a.expanded.insert(rtl.clone());
        let mut ex = Explorer::new(&mut a);

        // nothing is held yet, so the keys do nothing
        ex.run(key_with(egui::Key::X, egui::Modifiers::COMMAND));
        assert!(ex.app.file_clip.is_none(), "no row held, nothing picked up");

        let row = spot(&ex.run(vec![]), "dut.v").expect("the tree lists rtl/dut.v");
        ex.run(left_click(row));
        assert_eq!(
            ex.app.tree_sel.as_deref(),
            Some(dut.as_path()),
            "clicking a row is what holds it"
        );
        ex.run(key_with(egui::Key::X, egui::Modifiers::COMMAND));
        assert!(
            ex.app
                .file_clip
                .as_ref()
                .is_some_and(|c| c.cut && c.paths == vec![dut.clone()]),
            "Ctrl+X should pick up the held row: {:?}",
            ex.app.file_clip
        );
        ex.run(key_with(egui::Key::C, egui::Modifiers::COMMAND));
        assert!(
            ex.app.file_clip.as_ref().is_some_and(|c| !c.cut),
            "Ctrl+C should change the same row to a copy: {:?}",
            ex.app.file_clip
        );
        ex.run(key_with(egui::Key::X, egui::Modifiers::COMMAND));

        // paste goes where the Explorer is standing
        ex.app.browser_path = out.to_string_lossy().to_string();
        ex.run(key_with(egui::Key::V, egui::Modifiers::COMMAND));
        assert!(!dut.exists(), "Ctrl+V moved it");
        assert!(out.join("dut.v").exists(), "into the folder being browsed");
        assert!(
            ex.app.status.contains("moved dut.v into out"),
            "{}",
            ex.app.status
        );

        // and Ctrl+C then Ctrl+V leaves both
        ex.app.tree_sel = Some(out.join("dut.v"));
        ex.run(key_with(egui::Key::C, egui::Modifiers::COMMAND));
        ex.run(key_with(egui::Key::V, egui::Modifiers::COMMAND));
        assert!(out.join("dut.v").exists());
        assert!(out.join("dut (2).v").exists(), "a copy duplicates instead");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A key held while an editor or a text box has the keyboard must not be stolen
    /// by the tree, whose selection is only there because a row was clicked some
    /// time ago.
    #[test]
    fn the_tree_lets_go_of_cut_copy_and_paste_when_something_else_is_typing() {
        let dir = tree_project("ctrlgiveup");
        std::fs::write(dir.join("dut.v"), "module dut; endmodule\n").unwrap();
        let mut a = App::blank();
        a.set_root(dir.clone());
        let mut ex = Explorer::new(&mut a);
        let row = spot(&ex.run(vec![]), "dut.v").expect("the tree lists dut.v");
        ex.run(left_click(row));
        assert!(ex.app.tree_sel.is_some());
        ex.ctx
            .memory_mut(|m| m.request_focus(egui::Id::unique("somewhere-else")));
        ex.run(key_with(egui::Key::X, egui::Modifiers::COMMAND));
        assert!(
            ex.app.file_clip.is_none(),
            "a caret elsewhere wins these keys from a tree row"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Shift+click is the reason a file list has a Shift key: click one row, click
    /// another, and every row between them — in the order the tree shows them, contents
    /// of an open folder included — comes along. The first click stays the anchor, so a
    /// second Shift+click extends from where the group started rather than from wherever
    /// the last click landed.
    #[test]
    fn a_shift_click_takes_the_rows_between_the_two_you_clicked() {
        let dir = tree_project("shiftsel");
        std::fs::create_dir_all(dir.join("out")).unwrap();
        std::fs::create_dir_all(dir.join("rtl")).unwrap();
        for n in ["a.v", "b.v", "c.v"] {
            std::fs::write(dir.join(n), "module m; endmodule\n").unwrap();
        }
        let mut a = App::blank();
        a.set_root(dir.clone());
        a.expanded.insert(dir.join("rtl"));
        std::fs::write(dir.join("rtl/d.v"), "module d; endmodule\n").unwrap();
        let mut ex = Explorer::new(&mut a);

        // the rows on screen, in the order a range is measured over them:
        // out, rtl, d.v, a.v, b.v, c.v
        let first = ex.run(vec![]);
        let a_row = spot(&first, "a.v").expect("the tree lists a.v");
        ex.run(left_click(a_row));
        let again = ex.run(vec![]);
        let c_row = spot(&again, "c.v").expect("the tree lists c.v");
        ex.run(shift_click(c_row));

        let got: Vec<String> = ex
            .app
            .sel_rows()
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().to_string())
            .collect();
        assert_eq!(
            got, ["a.v", "b.v", "c.v"],
            "the row between the two clicked comes with them"
        );
        assert_eq!(
            ex.app.tree_sel.as_deref(),
            Some(dir.join("a.v").as_path()),
            "the first click stays the anchor a range is measured from"
        );
        assert_eq!(
            ex.app.active_tab.as_deref(),
            Some(dir.join("a.v").to_string_lossy().as_ref()),
            "the row clicked open is the one in the editor; the Shift+click only joined it"
        );

        // and one plain click takes the group back to the row under the pointer
        let again = ex.run(vec![]);
        let b_row = spot(&again, "b.v").expect("the tree lists b.v");
        ex.run(left_click(b_row));
        assert_eq!(ex.app.sel_rows().len(), 1, "a plain click starts over");
        assert!(ex.app.tree_more.is_empty());
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Ctrl+click adds a row to the group or takes it out again, and becomes the anchor for
    /// a following Shift+click.
    #[test]
    fn a_ctrl_click_adds_a_row_to_the_group_or_takes_it_away_again() {
        let dir = tree_project("ctrlsel");
        for n in ["a.v", "b.v", "c.v"] {
            std::fs::write(dir.join(n), "module m; endmodule\n").unwrap();
        }
        let mut a = App::blank();
        a.set_root(dir.clone());
        let mut ex = Explorer::new(&mut a);

        let first = ex.run(vec![]);
        ex.run(left_click(spot(&first, "a.v").unwrap()));
        let again = ex.run(vec![]);
        ex.run(ctrl_click(spot(&again, "c.v").unwrap()));
        let got: Vec<String> = ex
            .app
            .sel_rows()
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().to_string())
            .collect();
        assert_eq!(got, ["a.v", "c.v"], "both rows are held, b.v is not");

        // Ctrl+click again on a held row lets just that one go
        let again = ex.run(vec![]);
        ex.run(ctrl_click(spot(&again, "c.v").unwrap()));
        let got: Vec<String> = ex
            .app
            .sel_rows()
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().to_string())
            .collect();
        assert_eq!(got, ["a.v"], "letting go of one row leaves the other held");

        // and letting go of the last one leaves nothing selected at all
        let again = ex.run(vec![]);
        ex.run(ctrl_click(spot(&again, "a.v").unwrap()));
        assert!(ex.app.sel_rows().is_empty(), "no rows left in the group");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The range is measured over the rows on screen, which is what makes it mean what it
    /// looks like: a folder that has just been collapsed contributes its own row and not
    /// the files it hides, and a range never selects something the person cannot see.
    #[test]
    fn a_range_covers_the_rows_on_screen_and_not_the_ones_hidden_inside() {
        let dir = tree_project("rangesel");
        std::fs::create_dir_all(dir.join("rtl")).unwrap();
        std::fs::write(dir.join("rtl/hidden.v"), "module h; endmodule\n").unwrap();
        std::fs::write(dir.join("rtl/deeper.v"), "module d; endmodule\n").unwrap();
        for n in ["a.v", "b.v"] {
            std::fs::write(dir.join(n), "module m; endmodule\n").unwrap();
        }
        let mut a = App::blank();
        a.set_root(dir.clone());
        // open to start with, so the click on its row is the click that closes it
        a.expanded.insert(dir.join("rtl"));
        let mut ex = Explorer::new(&mut a);
        let first = ex.run(vec![]);
        assert!(
            spot(&first, "hidden.v").is_some(),
            "rtl starts open: {:?}",
            ex.app.tree_rows
        );
        ex.run(left_click(spot(&first, "rtl").unwrap()));
        let again = ex.run(vec![]);
        assert!(
            spot(&again, "hidden.v").is_none(),
            "a click on its row closed the folder"
        );
        ex.run(shift_click(spot(&again, "b.v").unwrap()));
        let got: Vec<String> = ex
            .app
            .sel_rows()
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().to_string())
            .collect();
        assert_eq!(
            got, ["rtl", "a.v", "b.v"],
            "the closed folder is one row, not everything inside it"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Ctrl+A takes the whole list, which is the shortcut that makes picking a large group
    /// a single key rather than a hundred clicks.
    #[test]
    fn ctrl_a_takes_every_row_the_tree_is_showing() {
        let dir = tree_project("selectall");
        std::fs::create_dir_all(dir.join("rtl")).unwrap();
        for n in ["a.v", "b.v", "c.v"] {
            std::fs::write(dir.join(n), "module m; endmodule\n").unwrap();
        }
        let mut a = App::blank();
        a.set_root(dir.clone());
        let mut ex = Explorer::new(&mut a);
        let first = ex.run(vec![]);
        ex.run(left_click(spot(&first, "a.v").unwrap()));
        ex.run(key_with(egui::Key::A, egui::Modifiers::COMMAND));
        let got: Vec<String> = ex
            .app
            .sel_rows()
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().to_string())
            .collect();
        assert_eq!(got, ["rtl", "a.v", "b.v", "c.v"]); 
        assert!(ex.app.status.contains("4 rows selected"), "{}", ex.app.status);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The row menu is about the group when the row clicked is part of a group — and about
    /// that one row when it is not, because right-clicking outside the group collapses it.
    #[test]
    fn the_row_menu_acts_on_the_whole_group_it_was_opened_over() {
        let dir = tree_project("menugroup");
        std::fs::create_dir_all(dir.join("out")).unwrap();
        for n in ["a.v", "b.v", "c.v"] {
            std::fs::write(dir.join(n), "module m; endmodule\n").unwrap();
        }
        let mut a = App::blank();
        a.set_root(dir.clone());
        let mut ex = Explorer::new(&mut a);

        let first = ex.run(vec![]);
        ex.run(left_click(spot(&first, "a.v").unwrap()));
        let again = ex.run(vec![]);
        ex.run(shift_click(spot(&again, "c.v").unwrap()));
        assert_eq!(ex.app.sel_rows().len(), 3);

        // right-click a row that is inside the group
        let again = ex.run(vec![]);
        ex.run(right_click(spot(&again, "b.v").unwrap()));
        let txt = words(&ex.run(vec![]));
        assert!(
            txt.iter().any(|w| w == "3 rows selected"),
            "the menu says what it is about: {txt:?}"
        );
        let again = ex.run(vec![]);
        let cut = spot(&again, "Cut").expect("Cut in the row menu");
        ex.run(left_click(cut));
        assert!(
            ex.app
                .file_clip
                .as_ref()
                .is_some_and(|c| c.cut && c.paths.len() == 3),
            "Cut picks up all three: {:?}",
            ex.app.file_clip
        );
        for n in ["a.v", "b.v", "c.v"] {
            assert!(dir.join(n).exists(), "cut does not delete on its own: {n}");
        }
        assert!(ex.app.status.contains("cut 3 items"), "{}", ex.app.status);

        // right-click a row outside the group: the group collapses onto it
        ex.app.file_clip = None;
        let again = ex.run(vec![]);
        ex.run(right_click(spot(&again, "out").unwrap()));
        let again = ex.run(vec![]);
        ex.run(left_click(spot(&again, "Cut").unwrap()));
        assert!(
            ex.app
                .file_clip
                .as_ref()
                .is_some_and(|c| c.paths == vec![dir.join("out")]),
            "a row outside the group is the group now: {:?}",
            ex.app.file_clip
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A group is not renamed one row at a time: the name box belongs to a single row, so
    /// the entry is offered greyed out while several rows are held.
    #[test]
    fn a_group_of_rows_is_not_renamed_one_row_at_a_time() {
        let dir = tree_project("grouprename");
        for n in ["a.v", "b.v"] {
            std::fs::write(dir.join(n), "module m; endmodule\n").unwrap();
        }
        let mut a = App::blank();
        a.set_root(dir.clone());
        let mut ex = Explorer::new(&mut a);
        let first = ex.run(vec![]);
        ex.run(left_click(spot(&first, "a.v").unwrap()));
        let again = ex.run(vec![]);
        ex.run(shift_click(spot(&again, "b.v").unwrap()));
        let again = ex.run(vec![]);
        ex.run(right_click(spot(&again, "b.v").unwrap()));
        let again = ex.run(vec![]);
        let ren = spot(&again, "Rename…").expect("Rename… is in the menu");
        ex.run(left_click(ren));
        assert!(
            ex.app.entry.is_none(),
            "no name box opened for a group"
        );
        assert!(dir.join("a.v").exists() && dir.join("b.v").exists());
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Deleting a group asks once, and then removes every row it named — including what is
    /// inside a selected folder. Nothing at all goes until the confirmation is answered.
    #[test]
    fn deleting_a_group_asks_once_then_removes_every_row_it_named() {
        let dir = tree_project("groupdelete");
        std::fs::create_dir_all(dir.join("rtl")).unwrap();
        std::fs::write(dir.join("rtl/d.v"), "module d; endmodule\n").unwrap();
        for n in ["a.v", "b.v", "c.v"] {
            std::fs::write(dir.join(n), "module m; endmodule\n").unwrap();
        }
        let mut a = App::blank();
        a.set_root(dir.clone());
        a.expanded.insert(dir.join("rtl"));
        let mut ex = Explorer::new(&mut a);

        let first = ex.run(vec![]);
        ex.run(left_click(spot(&first, "rtl").unwrap()));
        let again = ex.run(vec![]);
        ex.run(shift_click(spot(&again, "b.v").unwrap()));
        // `rtl` was open, the click on its row closed it, so its own row is what the range
        // takes — and deleting a folder takes what is inside it with it
        let got: Vec<String> = ex
            .app
            .sel_rows()
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().to_string())
            .collect();
        assert_eq!(got, ["rtl", "a.v", "b.v"]);

        let again = ex.run(vec![]);
        ex.run(right_click(spot(&again, "a.v").unwrap()));
        let again = ex.run(vec![]);
        let del = spot(&again, "Delete All").expect("a group's menu deletes them all");
        ex.run(left_click(del));

        let asked = ex.run(vec![]);
        let txt = words(&asked);
        assert!(
            txt.iter().any(|w| w.starts_with("Delete 3 rows")),
            "one question for the whole group, not one per row: {txt:?}"
        );
        for n in ["a.v", "b.v", "rtl"] {
            assert!(dir.join(n).exists(), "nothing is removed before the answer");
        }
        let again = ex.run(vec![]);
        let yes = spot(&again, "Delete").expect("the confirmation's Delete");
        ex.run(left_click(yes));
        for n in ["rtl", "a.v", "b.v"] {
            assert!(!dir.join(n).exists(), "{n} should be gone");
        }
        assert!(
            !dir.join("rtl/d.v").exists(),
            "the file inside a deleted folder went with it"
        );
        assert!(dir.join("c.v").exists(), "a row left out stays put");
        assert!(ex.app.status.contains("deleted 3"), "{}", ex.app.status);
        assert!(ex.app.sel_rows().is_empty(), "rows that are gone are not selected");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Ctrl+C / Ctrl+X belong to the group, not only to the row the anchor happens to
    /// stand on — otherwise a careful selection is thrown away by the key that was
    /// supposed to use it.
    #[test]
    fn the_tree_keys_pick_up_the_whole_group_not_just_the_anchor() {
        let dir = tree_project("keygroup");
        for n in ["a.v", "b.v", "c.v"] {
            std::fs::write(dir.join(n), "module m; endmodule\n").unwrap();
        }
        let mut a = App::blank();
        a.set_root(dir.clone());
        let mut ex = Explorer::new(&mut a);
        let first = ex.run(vec![]);
        ex.run(left_click(spot(&first, "a.v").unwrap()));
        let again = ex.run(vec![]);
        ex.run(shift_click(spot(&again, "c.v").unwrap()));
        ex.run(key_with(egui::Key::C, egui::Modifiers::COMMAND));
        assert!(
            ex.app
                .file_clip
                .as_ref()
                .is_some_and(|c| !c.cut && c.paths.len() == 3),
            "Ctrl+C copies the group: {:?}",
            ex.app.file_clip
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Dragging rows out of the tree is the same move as Cut-and-Paste — same collision
    /// rules, same cross-device fallback, and everything that knew the old path follows the
    /// file — but for a whole selection at once. The rows are not touched until the drop,
    /// and the app's own clipboard is left alone, so a drag does not leave rows still
    /// sitting cut for a later Ctrl+V to move a second time.
    #[test]
    fn dragging_the_selection_into_a_folder_moves_every_row_of_it() {
        let dir = tree_project("draggroup");
        std::fs::create_dir_all(dir.join("out")).unwrap();
        for n in ["a.v", "b.v", "c.v"] {
            std::fs::write(dir.join(n), "module dut; endmodule\n").unwrap();
        }
        let mut a = App::blank();
        a.set_root(dir.clone());
        let duts = dir.join("b.v").to_string_lossy().to_string();
        hold_a_tab(&mut a, &duts);
        let mut ex = Explorer::new(&mut a);

        let first = ex.run(vec![]);
        ex.run(left_click(spot(&first, "a.v").unwrap()));
        let again = ex.run(vec![]);
        ex.run(shift_click(spot(&again, "c.v").unwrap()));
        assert_eq!(ex.app.sel_rows().len(), 3);

        let again = ex.run(vec![]);
        let from = spot(&again, "b.v").expect("the row being picked up from");
        let to = spot(&again, "out").expect("the folder being dropped on");
        ex.run(vec![]);
        for frame in drag_frames(from, to, egui::Modifiers::default()) {
            ex.run(frame);
        }

        for n in ["a.v", "b.v", "c.v"] {
            assert!(!dir.join(n).exists(), "{n} left the folder it was picked up from");
            assert!(dir.join("out").join(n).exists(), "{n} is where it was dropped");
        }
        assert!(
            ex.app
                .open_files
                .iter()
                .any(|f| f == &dir.join("out/b.v").to_string_lossy().to_string()),
            "the open tab went with its file: {:?}",
            ex.app.open_files
        );
        assert!(
            ex.app.file_clip.is_none(),
            "a drag does not leave the rows sitting on the clipboard"
        );
        assert!(
            ex.app.needs_repaint,
            "the rows were painted before they moved, so the list has to be looked at again"
        );
        assert!(
            ex.app.status.contains("moved 3 items into out"),
            "{}",
            ex.app.status
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// What a drag carries is the group *if the row grabbed is part of the group*, and only
    /// that row if it is not. Grabbing one row out of a group of three and dropping it
    /// somewhere must not move three behind the person's back.
    #[test]
    fn grabbing_one_row_outside_the_group_carries_one_row() {
        let dir = tree_project("dragone");
        std::fs::create_dir_all(dir.join("out")).unwrap();
        for n in ["a.v", "b.v", "c.v", "d.v"] {
            std::fs::write(dir.join(n), "module m; endmodule\n").unwrap();
        }
        let mut a = App::blank();
        a.set_root(dir.clone());
        let mut ex = Explorer::new(&mut a);
        let first = ex.run(vec![]);
        ex.run(left_click(spot(&first, "a.v").unwrap()));
        let again = ex.run(vec![]);
        ex.run(shift_click(spot(&again, "c.v").unwrap()));
        assert_eq!(ex.app.sel_rows().len(), 3);

        let again = ex.run(vec![]);
        let from = spot(&again, "d.v").expect("d.v is not in the group");
        let to = spot(&again, "out").expect("the out folder");
        ex.run(vec![]);
        for frame in drag_frames(from, to, egui::Modifiers::default()) {
            ex.run(frame);
        }

        assert!(dir.join("out/d.v").exists(), "the grabbed row moved");
        for n in ["a.v", "b.v", "c.v"] {
            assert!(dir.join(n).exists(), "{n} was never grabbed and stays");
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Ctrl at the moment of the drop is the other answer to the same gesture: copy, not
    /// move. The originals stay exactly where they were.
    #[test]
    fn ctrl_held_at_the_drop_copies_the_rows_instead_of_moving_them() {
        let dir = tree_project("dragcopy");
        std::fs::create_dir_all(dir.join("out")).unwrap();
        for n in ["a.v", "b.v"] {
            std::fs::write(dir.join(n), "module m; endmodule\n").unwrap();
        }
        let mut a = App::blank();
        a.set_root(dir.clone());
        let mut ex = Explorer::new(&mut a);
        let first = ex.run(vec![]);
        ex.run(left_click(spot(&first, "a.v").unwrap()));
        let again = ex.run(vec![]);
        ex.run(shift_click(spot(&again, "b.v").unwrap()));

        let again = ex.run(vec![]);
        let from = spot(&again, "a.v").unwrap();
        let to = spot(&again, "out").unwrap();
        ex.run(vec![]);
        let held = egui::Modifiers {
            ctrl: true,
            ..Default::default()
        };
        for frame in drag_frames(from, to, held) {
            ex.run(frame);
        }
        for n in ["a.v", "b.v"] {
            assert!(dir.join(n).exists(), "{n} was copied, not moved");
            assert!(dir.join("out").join(n).exists(), "{n} has a copy below");
        }
        assert!(ex.app.status.contains("copied 2 items"), "{}", ex.app.status);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A folder dropped inside its own contents is refused, and the refusal is said out
    /// loud: it is the one drop that would quietly eat the tree.
    #[test]
    fn a_folder_is_never_moved_inside_itself() {
        let dir = tree_project("draginside");
        std::fs::create_dir_all(dir.join("rtl/inner")).unwrap();
        std::fs::write(dir.join("rtl/d.v"), "module d; endmodule\n").unwrap();
        let mut a = App::blank();
        a.set_root(dir.clone());
        a.expanded.insert(dir.join("rtl"));
        a.expanded.insert(dir.join("rtl/inner"));
        let mut ex = Explorer::new(&mut a);

        let first = ex.run(vec![]);
        let from = spot(&first, "rtl").expect("the rtl folder");
        let to = spot(&first, "inner").expect("a folder inside it");
        ex.run(vec![]);
        for frame in drag_frames(from, to, egui::Modifiers::default()) {
            ex.run(frame);
        }

        assert!(dir.join("rtl/d.v").exists(), "rtl did not go anywhere");
        assert!(
            !dir.join("rtl/rtl").exists(),
            "and no copy of it was made inside itself"
        );
        assert!(
            ex.app.status.contains("cannot be moved inside itself"),
            "and the refusal is what the status says: {}",
            ex.app.status
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Dropping on a file row puts the rows beside that file — the folder it stands in.
    /// Aiming at a folder and landing a few pixels off should not be a different
    /// operation, and dropping a row onto the folder it is already in says so rather than
    /// making a `name (2)` beside it.
    #[test]
    fn a_drop_lands_beside_the_row_it_was_pointed_at() {
        let dir = tree_project("dragsibling");
        std::fs::create_dir_all(dir.join("rtl")).unwrap();
        std::fs::write(dir.join("rtl/d.v"), "module d; endmodule\n").unwrap();
        std::fs::write(dir.join("a.v"), "module m; endmodule\n").unwrap();
        std::fs::write(dir.join("top.f"), "a.v\n").unwrap();
        let mut a = App::blank();
        a.set_root(dir.clone());
        a.expanded.insert(dir.join("rtl"));
        let mut ex = Explorer::new(&mut a);

        let first = ex.run(vec![]);
        let from = spot(&first, "a.v").unwrap();
        let to = spot(&first, "d.v").expect("the file row aimed at");
        ex.run(vec![]);
        for frame in drag_frames(from, to, egui::Modifiers::default()) {
            ex.run(frame);
        }
        assert!(dir.join("rtl/a.v").exists(), "it landed beside d.v");

        // now the same row, dropped on the folder it is already in
        let again = ex.run(vec![]);
        let from = spot(&again, "a.v").expect("a.v, now inside rtl");
        let to = spot(&again, "rtl").expect("the folder holding it");
        ex.run(vec![]);
        for frame in drag_frames(from, to, egui::Modifiers::default()) {
            ex.run(frame);
        }
        assert!(dir.join("rtl/a.v").exists());
        assert!(
            !dir.join("rtl/a (2).v").exists(),
            "no second copy made out of a no-op"
        );
        assert!(ex.app.status.contains("already in"), "{}", ex.app.status);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A tab dragged along the strip: the index it was dropped at counts the strip
    /// as it was painted, with the dragged tab still in it. Taking the tab out
    /// first shifts everything after it left, so a move that ignores that sends a
    /// tab two places for a drag of one.
    #[test]
    fn a_tab_dragged_one_place_in_the_strip_lands_one_place_not_two() {
        let mut a = App::blank();
        let pane = a.root.id();
        let set = |a: &mut App, tabs: &[&str]| {
            let l = a.root.find_leaf_mut(pane).unwrap();
            l.tabs = tabs.iter().map(|s| s.to_string()).collect();
            l.active_tab = l.tabs.last().cloned();
        };

        set(&mut a, &["a.sv", "b.sv", "c.sv", "d.sv"]);
        // `b.sv` dropped on the caret before `a.sv`
        a.move_tab(pane, "b.sv", pane, 0);
        let l = a.root.find_leaf(pane).unwrap();
        assert_eq!(
            l.tabs,
            ["b.sv", "a.sv", "c.sv", "d.sv"],
            "a tab dragged to the front goes to the front"
        );

        // `d.sv` dropped on the caret between `b.sv` and `c.sv`, which is index 2 of
        // the strip as it was drawn with `d.sv` still at the end
        set(&mut a, &["a.sv", "b.sv", "c.sv", "d.sv"]);
        a.move_tab(pane, "d.sv", pane, 2);
        let l = a.root.find_leaf(pane).unwrap();
        assert_eq!(
            l.tabs,
            ["a.sv", "b.sv", "d.sv", "c.sv"],
            "a tab dragged left lands on the caret, not one past it"
        );

        // the space past the last tab: dropping there means last
        set(&mut a, &["a.sv", "b.sv"]);
        a.move_tab(pane, "a.sv", pane, 2);
        let l = a.root.find_leaf(pane).unwrap();
        assert_eq!(l.tabs, ["b.sv", "a.sv"], "past the end means last");
        assert_eq!(
            l.active_tab.as_deref(),
            Some("a.sv"),
            "the tab that was dragged is the one being looked at"
        );

        // a drop of a tab that closed while it was in the air does nothing
        set(&mut a, &["a.sv"]);
        a.move_tab(pane, "gone.sv", pane, 0);
        assert_eq!(a.root.find_leaf(pane).unwrap().tabs, ["a.sv"]);
    }

    /// Dragging a tab into the other half of a split is how a second group gets its
    /// files: the pane being left loses that tab and shows its neighbour, and the
    /// pane it was dropped into becomes the one being worked in.
    #[test]
    fn a_tab_dropped_into_another_pane_leaves_the_one_it_came_from() {
        let mut a = App::blank();
        a.split_active(SplitDir::Columns);
        let mut ids = Vec::new();
        a.root.leaf_ids(&mut ids);
        assert_eq!(ids.len(), 2, "a split should give two panes");
        let (src, dst) = (ids[0], ids[1]);
        for (id, tabs) in [(src, vec!["a.sv", "b.sv", "c.sv"]), (dst, Vec::new())] {
            let l = a.root.find_leaf_mut(id).unwrap();
            l.tabs = tabs.iter().map(|s| s.to_string()).collect();
            l.active_tab = l.tabs.first().cloned();
        }

        a.move_tab(src, "b.sv", dst, 0);
        let l = a.root.find_leaf(src).unwrap();
        assert_eq!(
            l.tabs,
            ["a.sv", "c.sv"],
            "the pane left behind keeps the rest"
        );
        assert_eq!(
            l.active_tab.as_deref(),
            Some("a.sv"),
            "the pane left behind shows a tab it still has, not the one carried off"
        );
        let r = a.root.find_leaf(dst).unwrap();
        assert_eq!(r.tabs, ["b.sv"]);
        assert_eq!(r.active_tab.as_deref(), Some("b.sv"));
        assert_eq!(
            a.active_pane, dst,
            "the pane a tab was dropped into is the one being worked in"
        );
        assert_eq!(a.active_tab.as_deref(), Some("b.sv"));

        // dragging the last of them out empties the pane, and an empty half of a
        // split goes away the way an empty pane always does
        a.move_tab(src, "a.sv", dst, 2);
        a.move_tab(src, "c.sv", dst, 2);
        let mut ids = Vec::new();
        a.root.leaf_ids(&mut ids);
        assert_eq!(
            ids,
            vec![dst],
            "a pane emptied by drags does not stay as an empty half of a split"
        );
        assert_eq!(
            a.active_pane, dst,
            "and the focus cannot be left on a pane that is gone"
        );
        let r = a.root.find_leaf(dst).unwrap();
        assert_eq!(r.tabs, ["b.sv", "a.sv", "c.sv"]);
    }

    /// The same move, done with a real pointer drag through the pane drawing code.
    /// `move_tab` cannot check the payload plumbing, which tabs are drag sources,
    /// or that a drop on the far half of a tab means "after it".
    /// A design with a bus too wide for one line, used by the tests below: the top port
    /// carries it in, and the instance underneath sees it undriven.
    fn wide_bus_project(tag: &str) -> (App, std::path::PathBuf) {
        let dir = tree_project(tag);
        std::fs::write(
            dir.join("top.sv"),
            "module top(input clk, input [127:0] data, output [127:0] q);\n\
             \x20 sub u_sub (.data(data), .q(q));\n\
             endmodule\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("sub.sv"),
            "module sub(input [127:0] data, output [127:0] q);\n\
             \x20 reg [127:0] r;\n\
             endmodule\n",
        )
        .unwrap();
        let top = dir.join("top.sv").to_string_lossy().to_string();
        let sub = dir.join("sub.sv").to_string_lossy().to_string();
        let mut a = App::blank();
        a.set_root(dir.clone());
        assert!(
            a.load_files(&[top.clone(), sub], &top),
            "the design elaborates: {}",
            a.status
        );
        a.zoom = 1.0;
        a.need_fit = false;
        a.origin = Vec2::ZERO;
        a.cam = Pos2::new(420.0, 300.0).to_vec2();
        (a, dir)
    }

    /// Paint just the board, as the tests below see it.
    fn paint_only_board(a: &mut App, ctx: &Context, view: Rect) -> egui::FullOutput {
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(view),
                events: vec![egui::Event::PointerMoved(view.center())],
                ..Default::default()
            },
            |ui| {
                let (resp, painter) = ui.allocate_painter(view.size(), Sense::click_and_drag());
                a.origin = resp.rect.min.to_vec2();
                a.paint_board(&resp, &painter, resp.rect, ctx);
            },
        );
        out.textures_delta.clear();
        out
    }

    /// Where the board wrote a port's name and value, on screen. The place is the board's
    /// decision -- the label is slid along the chip edge to get clear of copper, symbols and
    /// the neighbouring port's label -- so a test aiming at a written value asks where it
    /// went rather than assuming a fixed offset from the pin.
    /// The pills as the board laid them out this frame -- the same call the drawing and the
    /// click tests use, so a test aims at what is actually on screen.
    fn frame_pills(a: &mut App, ctx: &Context, view: Rect) -> Vec<PortPill> {
        let zoom = a.zoom;
        let mut got: Vec<PortPill> = Vec::new();
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(view),
                ..Default::default()
            },
            |ui| {
                let (resp, painter) = ui.allocate_painter(view.size(), Sense::hover());
                a.origin = resp.rect.min.to_vec2();
                got = a.port_pills(&painter, zoom);
            },
        );
        // a headless frame does not apply its texture deltas; dropping them unapplied
        // trips epaint, and this frame was only ever here to measure
        out.textures_delta.clear();
        got
    }

    fn pill_spot(a: &mut App, ctx: &Context, view: Rect, port: usize) -> Pos2 {
        frame_pills(a, ctx, view)
            .into_iter()
            .find(|pl| pl.port == port)
            .map(|pl| pl.rect.center())
            .expect("that port has a written label on the board")
    }

    /// A design whose leaf has logic inside it, so its chip's edge carries labels over a
    /// schematic: `top` wires a bus through `u`, and `u` is registers, a mux and an adder.
    /// A design with one four-arm `case` in a leaf, for the tests that care about how the
    /// arms are drawn.
    fn case_project(tag: &str) -> (App, std::path::PathBuf) {
        let dir = tree_project(tag);
        std::fs::write(
            dir.join("mux_case.sv"),
            "module mux_case(input [1:0] sel, input a, b, c, d, output reg y);\n\x20\
             \x20 always @(*) case (sel) 2'b00: y = a; 2'b01: y = b; 2'b10: y = c;\n\x20\
             \x20 2'b11: y = d; endcase\nendmodule\n",
        )
        .unwrap();
        let top = dir.join("mux_case.sv").to_string_lossy().to_string();
        let mut a = App::blank();
        a.set_root(dir.clone());
        assert!(
            a.load_files(std::slice::from_ref(&top), &top),
            "the design elaborates: {}",
            a.status
        );
        a.relayout();
        (a, dir)
    }

    fn labelled_leaf_project(tag: &str) -> (App, std::path::PathBuf) {
        let dir = tree_project(tag);
        std::fs::write(
            dir.join("top.sv"),
            "module top(input clk, input rst_n, input [31:0] data, output [31:0] q);\n\
             \x20 sub u(.clk(clk), .rst_n(rst_n), .data(data), .q(q));\n\
             endmodule\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("sub.sv"),
            "module sub(input clk, input rst_n, input [31:0] data, output reg [31:0] q);\n\
             \x20 always @(posedge clk) if (!rst_n) q <= 32'h0; else q <= q + data;\n\
             endmodule\n",
        )
        .unwrap();
        let top = dir.join("top.sv").to_string_lossy().to_string();
        let sub = dir.join("sub.sv").to_string_lossy().to_string();
        let mut a = App::blank();
        a.set_root(dir.clone());
        assert!(
            a.load_files(&[top.clone(), sub], &top),
            "the design elaborates: {}",
            a.status
        );
        a.zoom = 1.0;
        a.need_fit = false;
        a.origin = Vec2::ZERO;
        a.cam = Pos2::new(300.0, 240.0).to_vec2();
        (a, dir)
    }

    /// Is `c` drawn inside `anc`'s box on the board.
    fn drawn_within(a: &App, anc: usize, c: usize) -> bool {
        let mut sc = c;
        while sc != usize::MAX {
            let p = a.sim.scopes[sc].parent;
            if p == anc {
                return true;
            }
            sc = p;
        }
        false
    }

    /// The port labels are written on the chip's edge, and everything else -- the child
    /// chips, the schematic, the copper of other nets -- is drawn inside that same edge.
    /// A value over a symbol is neither a value nor a schematic, and a number lying on a
    /// trace reads as a trace that changed shape.
    #[test]
    fn an_edge_label_keeps_off_the_chips_symbols_and_copper_inside_its_chip() {
        let (mut a, dir) = labelled_leaf_project("edgeplace");
        let ctx = Context::default();
        let view = Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 700.0));
        let pills = frame_pills(&mut a, &ctx, view);
        assert!(
            pills.len() >= 8,
            "two chips of four ports each have labels to write: {}",
            pills.len()
        );
        assert!(
            !a.lay.gates.is_empty(),
            "the leaf has a schematic drawn inside it"
        );

        // labels of the same chip never pile into one unreadable block
        for (i, x) in pills.iter().enumerate() {
            for y in pills.iter().skip(i + 1) {
                let (sx, sy) = (a.lay.ports[x.port].scope, a.lay.ports[y.port].scope);
                if sx == sy {
                    assert!(
                        !x.rect.intersects(y.rect),
                        "ports `{}` and `{}` of the same chip write on top of each other: {:?} {:?}",
                        a.lay.ports[x.port].name,
                        a.lay.ports[y.port].name,
                        x.rect,
                        y.rect
                    );
                }
            }
        }

        for pl in &pills {
            let sc = a.lay.ports[pl.port].scope;
            // not over a chip drawn inside the one the label belongs to
            for b in &a.lay.boxes {
                if drawn_within(&a, sc, b.scope) {
                    let r = Rect::from_min_max(
                        a.to_screen(Pos2::new(b.rect[0], b.rect[1])),
                        a.to_screen(Pos2::new(b.rect[2], b.rect[3])),
                    );
                    assert!(
                        !pl.rect.intersects(r),
                        "the label of `{}` sits over the chip `{}` drawn inside its own: {:?} vs {:?}",
                        a.lay.ports[pl.port].name,
                        b.label,
                        pl.rect,
                        r
                    );
                }
            }
            // not over a symbol of the schematic drawn inside it
            for (sid, net) in &a.lay.gates {
                if *sid != sc && !drawn_within(&a, sc, *sid) {
                    continue;
                }
                let Some(o) = a.lay.gate_origin.get(sid).copied() else {
                    continue;
                };
                for n in &net.nodes {
                    if n.kind == crate::gates::Kind::Dummy {
                        continue;
                    }
                    let r = Rect::from_min_max(
                        a.to_screen(Pos2::new(o[0] + n.x, o[1] + n.y)),
                        a.to_screen(Pos2::new(o[0] + n.x + n.w, o[1] + n.y + n.h)),
                    );
                    assert!(
                        !pl.rect.intersects(r),
                        "the label of `{}` sits over the {} symbol of `{}`: {:?} vs {:?}",
                        a.lay.ports[pl.port].name,
                        if n.label.is_empty() {
                            format!("{:?}", n.kind)
                        } else {
                            n.label.clone()
                        },
                        a.sim.scopes[*sid].name,
                        pl.rect,
                        r
                    );
                }
            }
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The Settings panel is the only place most people will look, so the two padding knobs
    /// have to reach the layout: writing them into the settings file and applying settings
    /// has to re-layout the board with wider chips, not just change a number somewhere.
    #[test]
    fn the_settings_panel_room_inside_a_chip_reach_the_board() {
        let (mut a, dir) = labelled_leaf_project("padsettings");
        let leaf = a
            .sim
            .scopes
            .iter()
            .position(|s| s.module == "sub")
            .expect("leaf scope");
        let wide_before = a.lay.boxes.iter().find(|b| b.scope == leaf).unwrap().rect[2]
            - a.lay.boxes.iter().find(|b| b.scope == leaf).unwrap().rect[0];
        a.cfg.doc = serde_json::json!({ "layout.innerMargin": 210.0, "layout.innerPad": 44.0 });
        a.cfg.merged = config::Settings::from_json(&a.cfg.doc);
        a.apply_settings();
        assert_eq!(a.params.inner_margin, 210.0);
        assert_eq!(a.params.inner_pad, 44.0);
        let b = a.lay.boxes.iter().find(|x| x.scope == leaf).unwrap().rect;
        assert!(
            b[2] - b[0] > wide_before + 150.0,
            "the leaf chip should have grown by the wider band on each side: {} -> {}",
            wide_before,
            b[2] - b[0]
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The other half of a setting: it has to change what is drawn, not only what is saved.
    /// Turning the mux fold off in the settings file has to put the comparators back on the
    /// leaf's schematic.
    #[test]
    fn the_settings_panel_fold_switch_reaches_the_board() {
        let (mut a, dir) = case_project("foldsetting");
        let leaf = a
            .sim
            .scopes
            .iter()
            .position(|s| s.module == "mux_case")
            .expect("mux scope");
        let blocks = |a: &App| {
            let net = a.lay.gates.get(&leaf).expect("a schematic");
            net.nodes
                .iter()
                .filter(|n| n.kind == gates::Kind::Mux)
                .count()
        };
        assert_eq!(blocks(&a), 1, "folded by default");
        a.cfg.doc = serde_json::json!({ "layout.foldCaseMuxes": false });
        a.cfg.merged = config::Settings::from_json(&a.cfg.doc);
        a.apply_settings();
        assert!(!a.params.fold_mux);
        assert_eq!(blocks(&a), 4, "and the four arms come back");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The copper rule at the same level: a label may lie along its own stub, because that
    /// is what the text is written along, but not along anybody else's.
    #[test]
    fn an_edge_label_lies_along_its_own_stub_and_nobody_elses() {
        let (mut a, dir) = labelled_leaf_project("edgestub");
        let ctx = Context::default();
        let view = Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 700.0));
        let pills = frame_pills(&mut a, &ctx, view);
        let zoom = a.zoom;
        let tol = 4.0 * zoom.max(0.4);
        let mut crossed = 0;
        for pl in &pills {
            let pin = a.to_screen(Pos2::new(
                a.lay.ports[pl.port].pos.x,
                a.lay.ports[pl.port].pos.y,
            ));
            for w in &a.lay.wires {
                for pr in w.pts.windows(2) {
                    let (a0, b0) = (
                        a.to_screen(Pos2::new(pr[0].x, pr[0].y)),
                        a.to_screen(Pos2::new(pr[1].x, pr[1].y)),
                    );
                    // its own stub: the label is written along it
                    if a0.distance(pin) <= tol || b0.distance(pin) <= tol {
                        continue;
                    }
                    let seg = Rect::from_min_max(a0.min(b0), a0.max(b0));
                    assert!(
                        !pl.rect.intersects(seg) || pl.rect.contains(a0) || pl.rect.contains(b0),
                        "the label of `{}` lies across the trace of net `{}`: {:?} vs {:?}",
                        a.lay.ports[pl.port].name,
                        w.label,
                        pl.rect,
                        seg
                    );
                    crossed += 1;
                }
            }
        }
        assert!(crossed > 0, "the labels were checked against copper");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A 128-bit bus written on one line makes the chip as wide as its own message and
    /// pushes the rest of the board off screen. On the board it is written across lines.
    #[test]
    fn a_wide_bus_is_written_across_lines_on_its_pill() {
        let (mut a, dir) = wide_bus_project("wideval");
        let pi = a
            .lay
            .ports
            .iter()
            .position(|p| p.name == "data" && p.scope == a.sim.top)
            .expect("the top's data port is on the board");
        let loc = a.lay.ports[pi].loc.clone();
        a.sim
            .set_val(&loc, Val::from_i128(0x0000_dead_beef_c0de_1234_i128, 128));
        a.sample_all();
        let ctx = Context::default();
        let view = Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 700.0));
        let out = paint_only_board(&mut a, &ctx, view);
        let said = words(&out);
        let head = said.iter().find(|w| w.starts_with("128'h"));
        assert!(
            head.is_some(),
            "the value starts where the name ends: {said:?}"
        );
        assert!(
            head.unwrap().chars().count() <= 20,
            "the first line of a value keeps its column budget: {:?}",
            head.unwrap()
        );
        // The other port on the chip is undriven and *is* shortened; the point here is
        // that this one — 32 hex digits, which four lines can hold — is not.
        assert!(
            !said.iter().any(|w| w.starts_with("128'h") && w.ends_with('\u{2026}')),
            "32 hex digits fit in four lines, so nothing is hidden: {said:?}"
        );
        assert!(
            said.iter().any(|w| w.starts_with("128'h"))
                && said
                    .iter()
                    .filter(|w| w.chars().all(|c| c.is_ascii_hexdigit()) && w.len() >= 8)
                    .count()
                    >= 2,
            "the value is spread over more than one line: {said:?}"
        );
        // the digits are spread over more than one drawn line, and they add up to the
        // same number the inspector would show
        let digits: String = said
            .iter()
            .filter(|w| w.chars().all(|c| c.is_ascii_hexdigit()))
            .cloned()
            .collect();
        assert!(
            digits.contains("DEADBEEFC0DE1234"),
            "the bus reads whole across its lines: {said:?}"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A value that will not fit even across the lines is shortened with an ellipsis —
    /// and the pointer that came to read it gets the whole number, grouped so it can be
    /// read and so the tooltip can break its line.
    #[test]
    fn an_elided_value_expands_under_the_pointer() {
        let (mut a, dir) = wide_bus_project("widehide");
        // undriven, so its 128 bits of x are far too long for the pill
        let ctx = Context::default();
        let view = Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 700.0));
        let pi = a
            .lay
            .ports
            .iter()
            .position(|p| p.name == "data" && p.scope == a.sim.top)
            .expect("the top's data port is on the board");
        let pin = a.to_screen(Pos2::new(
            a.lay.ports[pi].pos.x,
            a.lay.ports[pi].pos.y,
        ));
        paint_only_board(&mut a, &ctx, view);
        let out = paint_only_board(&mut a, &ctx, view);
        let said = words(&out);
        assert!(
            said.iter().any(|w| w.ends_with('\u{2026}')),
            "an unknown 128-bit bus cannot fit four lines: {said:?}"
        );
        // hover the written value, not the pin dot, and the whole value is said
        let over = pill_spot(&mut a, &ctx, view, pi);
        assert_ne!(over, pin, "the value is written away from the pin dot itself");
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(view),
                events: vec![egui::Event::PointerMoved(over)],
                ..Default::default()
            },
            |ui| {
                let (resp, painter) = ui.allocate_painter(view.size(), Sense::click_and_drag());
                a.origin = resp.rect.min.to_vec2();
                a.paint_board(&resp, &painter, resp.rect, &ctx);
            },
        );
        out.textures_delta.clear();
        let said = words(&out);
        assert!(
            said.iter().any(|w| w.matches('x').count() >= 64),
            "the hover says the whole 128-bit value: {:?}",
            said.iter().filter(|w| w.contains('x')).collect::<Vec<_>>()
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A value clicked on the board is the value the Inspector should be looking at: the
    /// port is selected, its scope's list is the one shown, and the click reads the number
    /// rather than changing it.
    #[test]
    fn clicking_a_written_value_selects_it_and_points_the_inspector_at_it() {
        let (mut a, dir) = wide_bus_project("wideclick");
        a.show_inspector = true;
        let pi = a
            .lay
            .ports
            .iter()
            .position(|p| p.name == "data" && p.scope == a.sim.top)
            .expect("the top's data port is on the board");
        let port = a.lay.ports[pi].clone();
        a.sim
            .set_val(&port.loc, Val::from_i128(0x0000_dead_beef_c0de_1234_i128, 128));
        a.sample_all();
        let before = a.sim.read(&port.loc).as_u64();
        let ctx = Context::default();
        let view = Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 700.0));
        // the written value sits somewhere along the chip edge, not at a fixed offset from
        // the pin, so the test asks the board where it put it and aims there
        let over = pill_spot(&mut a, &ctx, view, pi);
        paint_only_board(&mut a, &ctx, view);
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(view),
                events: left_click(over),
                ..Default::default()
            },
            |ui| {
                let (resp, painter) = ui.allocate_painter(view.size(), Sense::click_and_drag());
                a.origin = resp.rect.min.to_vec2();
                a.paint_board(&resp, &painter, resp.rect, &ctx);
            },
        );
        out.textures_delta.clear();
        assert!(
            a.selected.is_some(),
            "the click on the value text landed on its port"
        );
        assert_eq!(
            a.sim.read(&port.loc).as_u64(),
            before,
            "clicking a number reads it, it does not change it"
        );
        assert!(
            a.insp_jump.is_some(),
            "the Inspector was asked to bring the value forward"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A hidden Inspector is not forced open by a click on the board; the value is still
    /// selected, because that is what the board click has always meant.
    #[test]
    fn a_value_click_does_not_force_the_inspector_open() {
        let (mut a, dir) = wide_bus_project("widehidepanel");
        a.show_inspector = false;
        let pi = a
            .lay
            .ports
            .iter()
            .position(|p| p.name == "data" && p.scope == a.sim.top)
            .expect("the top's data port is on the board");
        let ctx = Context::default();
        let view = Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 700.0));
        let over = pill_spot(&mut a, &ctx, view, pi);
        paint_only_board(&mut a, &ctx, view);
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(view),
                events: left_click(over),
                ..Default::default()
            },
            |ui| {
                let (resp, painter) = ui.allocate_painter(view.size(), Sense::click_and_drag());
                a.origin = resp.rect.min.to_vec2();
                a.paint_board(&resp, &painter, resp.rect, &ctx);
            },
        );
        out.textures_delta.clear();
        assert!(a.selected.is_some(), "the value is still selected");
        assert!(
            a.insp_jump.is_none() && !a.show_inspector,
            "no panel was dragged into view"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A value that belongs to an instance, not to the top: the Inspector's scope list has
    /// to be the one that actually holds the signal, or the row it scrolled to is a row of
    /// something else.
    #[test]
    fn a_value_click_lists_the_scope_that_owns_the_value() {
        let (mut a, dir) = wide_bus_project("widescope");
        a.show_inspector = true;
        let child = a.sim.scopes[a.sim.top].children[0];
        assert_ne!(a.focus, child, "the list starts looking somewhere else");
        let pi = a
            .lay
            .ports
            .iter()
            .position(|p| p.name == "data" && p.scope == child)
            .expect("the instance's data port is on the board");
        let ctx = Context::default();
        let view = Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 700.0));
        let over = pill_spot(&mut a, &ctx, view, pi);
        paint_only_board(&mut a, &ctx, view);
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(view),
                events: left_click(over),
                ..Default::default()
            },
            |ui| {
                let (resp, painter) = ui.allocate_painter(view.size(), Sense::click_and_drag());
                a.origin = resp.rect.min.to_vec2();
                a.paint_board(&resp, &painter, resp.rect, &ctx);
            },
        );
        out.textures_delta.clear();
        assert_eq!(
            a.focus, child,
            "the Inspector is now listing the instance that holds the value"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn dragging_a_tab_across_the_strip_reorders_what_the_strip_shows() {
        let mut a = App::blank();
        a.center = Center::Source;
        let pane = a.root.id();
        a.open_files = ["one.sv", "two.sv", "three.sv"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        {
            let l = a.root.find_leaf_mut(pane).unwrap();
            l.tabs = a.open_files.clone();
            l.active_tab = Some("two.sv".into());
        }
        let ctx = Context::default();
        let press = |pos: Pos2, pressed: bool| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::default(),
        };
        let run = |a: &mut App, evs: Vec<egui::Event>| -> egui::FullOutput {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(760.0, 380.0))),
                    events: evs,
                    ..Default::default()
                },
                |ui| {
                    a.render_panes(ui, &ctx);
                },
            );
            out.textures_delta.clear();
            out
        };

        let first = run(&mut a, vec![]);
        let two = spot(&first, "two.sv").expect("the strip shows a two.sv tab");
        let three = spot(&first, "three.sv").expect("the strip shows a three.sv tab");
        // press it, pull it far enough to start a drag, then let go past the middle
        // of the tab to its right: that is "after three.sv"
        run(
            &mut a,
            vec![egui::Event::PointerMoved(two), press(two, true)],
        );
        run(
            &mut a,
            vec![egui::Event::PointerMoved(two + Vec2::new(14.0, 0.0))],
        );
        run(
            &mut a,
            vec![egui::Event::PointerMoved(two + Vec2::new(30.0, 0.0))],
        );
        assert!(
            egui::DragAndDrop::has_payload_of_type::<TabDrag>(&ctx),
            "pulling a tab along the strip should have started a drag"
        );
        run(
            &mut a,
            vec![
                egui::Event::PointerMoved(three + Vec2::new(24.0, 0.0)),
                press(three + Vec2::new(24.0, 0.0), false),
            ],
        );
        let l = a.root.find_leaf(pane).unwrap();
        assert_eq!(
            l.tabs,
            ["one.sv", "three.sv", "two.sv"],
            "the tab lands where it was dropped, one place right"
        );
    }

    /// A tab that can be dragged has to keep answering a right-click. The drag
    /// response covers the same area as the tab and takes the press, so the menu has
    /// to hang off the response that owns the pointer — and the menu still has to act
    /// on the tab it was opened for.
    #[test]
    fn right_clicking_a_draggable_tab_still_opens_its_menu() {
        let mut a = App::blank();
        a.center = Center::Source;
        let pane = a.root.id();
        a.open_files = ["one.sv", "two.sv"].iter().map(|s| s.to_string()).collect();
        {
            let l = a.root.find_leaf_mut(pane).unwrap();
            l.tabs = a.open_files.clone();
            l.active_tab = Some("two.sv".into());
        }
        let ctx = Context::default();
        let run = |a: &mut App, evs: Vec<egui::Event>| -> egui::FullOutput {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(760.0, 380.0))),
                    events: evs,
                    ..Default::default()
                },
                |ui| {
                    a.render_panes(ui, &ctx);
                },
            );
            out.textures_delta.clear();
            out
        };

        let first = run(&mut a, vec![]);
        let tab = spot(&first, "two.sv").expect("the strip shows a two.sv tab");
        run(&mut a, right_click(tab));
        let menu = run(&mut a, vec![]);
        let words = words(&menu);
        for want in ["Close", "Close Others", "Copy Path"] {
            assert!(
                words.iter().any(|s| s == want),
                "{want} missing from the tab's right-click menu: {words:?}"
            );
        }
        let item = spot(&menu, "Close").expect("Close in the tab menu");
        run(&mut a, left_click(item));
        assert_eq!(
            a.root.find_leaf(pane).unwrap().tabs,
            ["one.sv"],
            "the menu closed the tab it was opened on"
        );

        // …and so does the ✕, which is a child of the draggable rectangle
        let after = run(&mut a, vec![]);
        let (_t, p, w, h) = spots(&after)
            .into_iter()
            .find(|(s, ..)| s == "one.sv")
            .expect("one.sv is still in the strip");
        // the tab's close button: 16 px in from the tab's right edge, which is
        // 32 px past the end of its label
        run(&mut a, left_click(Pos2::new(p.x + w + 16.0, p.y + h * 0.5)));
        assert!(
            a.open_files.is_empty(),
            "the ✕ closed the tab it belongs to: {:?}",
            a.open_files
        );
    }

    /// Dragging a tab into the other pane, through real pointer events: the target is
    /// a tab in that pane's strip, because a pane with no tabs in it does not survive
    /// the split collapsing.
    #[test]
    fn dragging_a_tab_onto_a_tab_in_the_other_pane_moves_it_there() {
        let mut a = App::blank();
        a.center = Center::Source;
        a.open_files = ["one.sv", "two.sv"].iter().map(|s| s.to_string()).collect();
        {
            let l = a.root.find_leaf_mut(a.root.id()).unwrap();
            l.tabs = a.open_files.clone();
            l.active_tab = Some("two.sv".into());
        }
        a.split_active(SplitDir::Columns);
        let mut ids = Vec::new();
        a.root.leaf_ids(&mut ids);
        assert_eq!(ids.len(), 2, "a split gives two panes");
        let (src, dst) = (ids[0], ids[1]);
        // the new pane was seeded with the same tabs; leave it holding only `one.sv`
        if let Some(l) = a.root.find_leaf_mut(dst) {
            l.tabs = vec!["one.sv".to_string()];
            l.active_tab = Some("one.sv".to_string());
        }
        if let Some(l) = a.root.find_leaf_mut(src) {
            l.tabs = vec!["two.sv".to_string()];
            l.active_tab = Some("two.sv".to_string());
        }
        let ctx = Context::default();
        let press = |pos: Pos2, pressed: bool| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::default(),
        };
        let run = |a: &mut App, evs: Vec<egui::Event>| -> egui::FullOutput {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 380.0))),
                    events: evs,
                    ..Default::default()
                },
                |ui| {
                    a.render_panes(ui, &ctx);
                },
            );
            out.textures_delta.clear();
            out
        };

        let first = run(&mut a, vec![]);
        let src_tab = spot(&first, "two.sv").expect("the left pane's strip shows two.sv");
        // two draws of `one.sv` exist (left pane has none now, so this is the right
        // pane's tab); take the one on the far side of the split
        let dst_tab = spots(&first)
            .into_iter()
            .filter(|(t, p, ..)| t == "one.sv" && p.x > 450.0)
            .map(|(_, p, w, h)| p + Vec2::new(w * 0.5, h * 0.5))
            .next()
            .unwrap_or_else(|| panic!("the right pane's tab: {:?}", spots(&first)));
        run(
            &mut a,
            vec![egui::Event::PointerMoved(src_tab), press(src_tab, true)],
        );
        run(
            &mut a,
            vec![egui::Event::PointerMoved(src_tab + Vec2::new(16.0, 0.0))],
        );
        run(&mut a, vec![egui::Event::PointerMoved(dst_tab)]);
        run(
            &mut a,
            vec![egui::Event::PointerMoved(dst_tab), press(dst_tab, false)],
        );

        let mut ids = Vec::new();
        a.root.leaf_ids(&mut ids);
        assert_eq!(
            ids,
            vec![dst],
            "the half that lost its last tab closes, as it does when a tab is closed"
        );
        let r = a.root.find_leaf(dst).expect("the right pane");
        assert_eq!(
            r.tabs,
            ["two.sv", "one.sv"],
            "the right pane took it, in front of the tab it was dropped on"
        );
        assert_eq!(
            a.active_pane, dst,
            "and that pane is the one being worked in"
        );
    }

    /// The pane tree is not saved; the flat list of open files is. A dragged tab has
    /// to move through that list as well, or the order comes back wrong the next
    /// time the folder is opened.
    #[test]
    fn the_saved_tab_order_follows_the_order_the_strips_show() {
        let mut a = App::blank();
        let pane = a.root.id();
        a.open_files = ["a.sv", "b.sv", "c.sv"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let l = a.root.find_leaf_mut(pane).unwrap();
        l.tabs = a.open_files.clone();
        l.active_tab = Some("c.sv".into());
        a.move_tab(pane, "c.sv", pane, 0);
        assert_eq!(
            a.open_files,
            ["c.sv", "a.sv", "b.sv"],
            "the list the session writes is the order the tabs are in"
        );
    }

    /// Dropping a tab on a pane that already shows it focuses that pane rather than
    /// listing the same file twice in it.
    #[test]
    fn a_tab_dropped_where_it_is_already_shown_is_focused_not_duplicated() {
        let mut a = App::blank();
        a.split_active(SplitDir::Columns);
        let mut ids = Vec::new();
        a.root.leaf_ids(&mut ids);
        let (src, dst) = (ids[0], ids[1]);
        for (id, tabs) in [(src, vec!["a.sv", "b.sv"]), (dst, vec!["a.sv", "z.sv"])] {
            let l = a.root.find_leaf_mut(id).unwrap();
            l.tabs = tabs.iter().map(|s| s.to_string()).collect();
            l.active_tab = l.tabs.last().cloned();
        }
        a.move_tab(src, "a.sv", dst, 1);
        let l = a.root.find_leaf(src).unwrap();
        assert_eq!(l.tabs, ["b.sv"], "the pane it came from loses it");
        let r = a.root.find_leaf(dst).unwrap();
        assert_eq!(
            r.tabs,
            ["a.sv", "z.sv"],
            "the pane that already had it does not get a second copy of the tab"
        );
        assert_eq!(r.active_tab.as_deref(), Some("a.sv"));
    }

    /// The scenario the underline promises: a module instantiated in the file being
    /// edited, declared in a file that has never been opened. Following it opens that
    /// file and puts the caret on the declaration, not on a guess.
    #[test]
    fn following_a_module_name_opens_the_file_that_declares_it_and_lands_on_the_line() {
        let dir = tree_project("follow");
        std::fs::write(
            dir.join("top.sv"),
            "module top;\n  counter u0 (.clk(clk));\n  wire clk;\nendmodule\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("counter.sv"),
            "// the counter\nmodule counter;\nendmodule\n",
        )
        .unwrap();
        let top = dir.join("top.sv");
        let tops = top.to_string_lossy().to_string();
        let counter = dir.join("counter.sv");
        let cs = counter.to_string_lossy().to_string();

        let mut a = App::blank();
        a.set_root(dir.clone());
        a.open_file_tab(&tops);
        assert!(
            !a.index.knows(&cs),
            "counter.sv starts out unknown: it is not open"
        );
        // the same pass the frame runs every couple of seconds
        a.index_project_files();
        assert!(
            a.index.knows(&cs),
            "counter.sv was never opened, and is indexed anyway"
        );
        let text = std::fs::read_to_string(&top).unwrap();
        let under = a.index.followable(&tops);
        assert!(
            under
                .iter()
                .any(|f| f.name == "counter" && f.path == cs && f.line == 2),
            "the underline for `counter` points at the other file: {under:?}"
        );

        let off = text.find("counter").unwrap() + 2;
        let ctx = Context::default();
        a.goto_definition(&ctx, &tops, off);

        let want = std::fs::read_to_string(&counter).unwrap();
        // the word `counter` also appears in a comment at the top of that file: the
        // jump goes to the declaration, not to the first mention of the name
        let at = want.find("module counter").unwrap() + "module ".len();
        assert_eq!(
            a.active_tab.as_deref(),
            Some(cs.as_str()),
            "the declaring file is the one being looked at now"
        );
        assert!(
            a.open_files.iter().any(|f| f == &cs),
            "and it is open in a tab: {:?}",
            a.open_files
        );
        let pane = a.root.leaf_id_for_tab(&cs).expect("a pane shows it");
        assert_eq!(
            a.root.find_leaf(pane).unwrap().active_tab.as_deref(),
            Some(cs.as_str())
        );
        assert_eq!(
            a.active_pane, pane,
            "the pane showing it is the focused one"
        );
        assert_eq!(
            a.root.find_leaf(pane).unwrap().editor.pending_scroll(),
            Some(at),
            "its editor is scrolled to the declaration, not the top of the file"
        );
        assert!(
            a.status.contains("counter.sv:2"),
            "the status says where it landed: {}",
            a.status
        );
        assert!(
            a.status.contains("module counter"),
            "and what was found: {}",
            a.status
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The affordance chain, drawn: holding Ctrl puts a rule under the names this
    /// file can follow, and letting go takes them away again.
    #[test]
    fn holding_ctrl_underlines_the_names_the_file_can_follow() {
        let dir = tree_project("underlines");
        std::fs::write(
            dir.join("top.sv"),
            "module top;\n  counter u0 (.clk(clk));\n  wire clk;\nendmodule\n",
        )
        .unwrap();
        std::fs::write(dir.join("counter.sv"), "module counter;\nendmodule\n").unwrap();
        let tops = dir.join("top.sv").to_string_lossy().to_string();
        let mut a = App::blank();
        a.set_root(dir.clone());
        a.open_file_tab(&tops);
        a.center = Center::Source;
        a.index_project_files();
        let col = a.th.accent.gamma_multiply(0.72);
        let ctx = Context::default();
        let run = |a: &mut App, ctrl: bool| -> egui::FullOutput {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(760.0, 380.0))),
                    events: vec![egui::Event::ModifiersChanged(if ctrl {
                        // a held key is an edge, not a per-frame echo: egui keeps the
                        // modifier set from the last `ModifiersChanged`
                        egui::Modifiers::CTRL
                    } else {
                        egui::Modifiers::default()
                    })],
                    ..Default::default()
                },
                |ui| {
                    a.render_panes(ui, &ctx);
                },
            );
            out.textures_delta.clear();
            out
        };
        fn count(shapes: &[egui::Shape], col: egui::Color32) -> usize {
            shapes
                .iter()
                .map(|s| match s {
                    egui::Shape::Vec(v) => count(v, col),
                    egui::Shape::Rect(r) if r.fill == col => 1,
                    _ => 0,
                })
                .sum()
        }
        let rules = |out: &egui::FullOutput| {
            out.shapes
                .iter()
                .map(|cs| count(std::slice::from_ref(&cs.shape), col))
                .sum::<usize>()
        };
        let held = rules(&run(&mut a, true));
        assert!(
            held >= 3,
            "the three followable names of top.sv get a rule while Ctrl is held, got {held}"
        );
        assert_eq!(
            rules(&run(&mut a, false)),
            0,
            "no underline while nothing is held: a name that cannot be followed is a name that is plain"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The same affordance one level up: a chip on the circuit board knows the module
    /// it instantiates, so Ctrl+Click on the chip goes out to that module's source —
    /// the opposite direction from a double-click, which dives into the instance.
    #[test]
    fn ctrl_clicking_a_board_chip_opens_the_source_that_declares_its_module() {
        let dir = tree_project("boardfollow");
        std::fs::write(
            dir.join("top.sv"),
            "module top(input clk, output [3:0] q);\n  counter u0 (.clk(clk), .q(q));\nendmodule\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("counter.sv"),
            "// the counter\nmodule counter(input clk, output [3:0] q);\n  reg [3:0] q;\nendmodule\n",
        )
        .unwrap();
        let tops = dir.join("top.sv").to_string_lossy().to_string();
        let cs = dir.join("counter.sv").to_string_lossy().to_string();

        let mut a = App::blank();
        a.set_root(dir.clone());
        a.center = Center::Board;
        // the design the board would be showing: top.sv and the module it instantiates
        assert!(
            a.load_files(&[tops.clone(), cs.clone()], &tops),
            "the design elaborates: {}",
            a.status
        );
        a.index_project_files();

        // the chip for the instance, aimed at the middle of its box
        let chip = a
            .lay
            .boxes
            .iter()
            .find(|b| !b.is_gen && b.module == "counter")
            .expect("the board shows the counter instance");
        let chip_scope = chip.scope;
        let world = Pos2::new(
            (chip.rect[0] + chip.rect[2]) / 2.0,
            (chip.rect[1] + chip.rect[3]) / 2.0,
        );
        a.zoom = 1.0;
        a.origin = Vec2::ZERO;
        a.cam = Pos2::new(300.0, 250.0).to_vec2() - world.to_vec2();
        let screen = a.to_screen(world);

        let ctx = Context::default();
        let paint = |a: &mut App, events: Vec<egui::Event>| -> egui::FullOutput {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    let (resp, painter) =
                        ui.allocate_painter(Vec2::new(800.0, 600.0), Sense::click_and_drag());
                    a.origin = resp.rect.min.to_vec2();
                    a.paint_board(&resp, &painter, resp.rect, &ctx);
                },
            );
            out.textures_delta.clear();
            out
        };
        let press = |pressed: bool| egui::Event::PointerButton {
            pos: screen,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::CTRL,
        };
        fn count(shapes: &[egui::Shape], col: egui::Color32) -> usize {
            shapes
                .iter()
                .map(|s| match s {
                    egui::Shape::Vec(v) => count(v, col),
                    egui::Shape::Rect(r) if r.fill == col => 1,
                    _ => 0,
                })
                .sum()
        }
        let rules = |out: &egui::FullOutput, col: egui::Color32| {
            out.shapes
                .iter()
                .map(|cs| count(std::slice::from_ref(&cs.shape), col))
                .sum::<usize>()
        };

        // hovering the chip finds the declaration, with nothing held: that is what
        // makes the hover text and, a keystroke later, the underline honest
        // egui matches a pointer against the widgets of the *previous* frame, so the
        // first paint only establishes the canvas; the chip is known after the second
        let moved = egui::Event::PointerMoved(screen);
        paint(&mut a, vec![moved.clone()]);
        paint(&mut a, vec![moved]);
        let found = a.board_follow.clone().expect("the chip can be followed");
        assert_eq!(found.1.path, cs, "and it points at the other file");
        assert_eq!(found.1.def.name, "counter");
        assert_eq!(found.1.def.line, 2, "past the comment on the line above");

        let col = a.th.accent.gamma_multiply(0.72);
        assert_eq!(
            rules(
                &paint(
                    &mut a,
                    vec![egui::Event::ModifiersChanged(egui::Modifiers::default())]
                ),
                col
            ),
            0,
            "plain until Ctrl is held"
        );
        let held = paint(
            &mut a,
            vec![
                egui::Event::ModifiersChanged(egui::Modifiers::CTRL),
                egui::Event::PointerMoved(screen),
            ],
        );
        assert_eq!(
            rules(&held, col),
            1,
            "Ctrl puts one rule under the chip a click would act on"
        );

        let mv = || egui::Event::PointerMoved(screen);
        paint(&mut a, vec![mv(), press(true)]);
        paint(&mut a, vec![mv(), press(false)]);

        assert!(
            a.open_files.iter().any(|f| f == &cs),
            "the click opened the declaring file: {:?}",
            a.open_files
        );
        assert_eq!(
            a.active_tab.as_deref(),
            Some(cs.as_str()),
            "and looked at it"
        );
        let pane = a.root.leaf_id_for_tab(&cs).expect("a pane shows it");
        let want = std::fs::read_to_string(&cs).unwrap();
        // the name appears in a comment first; the jump lands on the declaration
        let at = want.find("module counter").unwrap() + "module ".len();
        assert_eq!(
            a.root.find_leaf(pane).unwrap().editor.pending_scroll(),
            Some(at),
            "its editor is scrolled to the declaration"
        );
        assert!(
            a.status.contains("counter.sv:2") && a.status.contains("module counter"),
            "the status says where it landed: {}",
            a.status
        );
        assert_eq!(
            a.center,
            Center::Both,
            "the board is not thrown away to show the code — the code opens beside it"
        );

        // the same two clicks without Ctrl dive into the instance instead, which is
        // what they always did: Ctrl is what turns a click into a jump to the source
        a.center = Center::Board;
        let click = |pressed: bool| egui::Event::PointerButton {
            pos: screen,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::default(),
        };
        let moved = || egui::Event::PointerMoved(screen);
        for evs in [
            vec![
                egui::Event::ModifiersChanged(egui::Modifiers::default()),
                moved(),
            ],
            vec![moved(), click(true)],
            vec![moved(), click(false)],
            vec![moved(), click(true)],
            vec![moved(), click(false)],
        ] {
            paint(&mut a, evs);
        }
        assert_eq!(
            a.focus, chip_scope,
            "a plain double-click is still a dive into the instance"
        );
        assert_eq!(
            a.center,
            Center::Board,
            "and it stayed on the board: without Ctrl nothing jumped to the source"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A chip whose module nobody has declared in an indexed file is not offered for
    /// following, and Ctrl+Click on it does nothing to the tabs.
    #[test]
    fn a_chip_whose_module_is_not_in_the_index_is_not_offered_for_following() {
        let dir = tree_project("boardunknown");
        std::fs::write(
            dir.join("top.sv"),
            "module top(input clk, output [3:0] q);\n  counter u0 (.clk(clk), .q(q));\nendmodule\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("counter.sv"),
            "module counter(input clk, output [3:0] q);\n  reg [3:0] q;\nendmodule\n",
        )
        .unwrap();
        let tops = dir.join("top.sv").to_string_lossy().to_string();
        let cs = dir.join("counter.sv").to_string_lossy().to_string();
        let mut a = App::blank();
        a.set_root(dir.clone());
        a.center = Center::Board;
        assert!(
            a.load_files(&[tops.clone(), cs.clone()], &tops),
            "the design elaborates: {}",
            a.status
        );
        // the module is in the design, but nothing has been indexed, so there is no
        // declaration the app could name: no jump is promised
        assert!(
            !a.index.knows(&cs),
            "counter.sv is not in the index to begin with"
        );
        let chip = a
            .lay
            .boxes
            .iter()
            .find(|b| !b.is_gen && b.module == "counter")
            .expect("the board still draws the instance");
        let world = Pos2::new(
            (chip.rect[0] + chip.rect[2]) / 2.0,
            (chip.rect[1] + chip.rect[3]) / 2.0,
        );
        a.zoom = 1.0;
        a.origin = Vec2::ZERO;
        a.cam = Pos2::new(300.0, 250.0).to_vec2() - world.to_vec2();
        let screen = a.to_screen(world);
        let ctx = Context::default();
        let paint = |a: &mut App, events: Vec<egui::Event>| -> egui::FullOutput {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    let (resp, painter) =
                        ui.allocate_painter(Vec2::new(800.0, 600.0), Sense::click_and_drag());
                    a.origin = resp.rect.min.to_vec2();
                    a.paint_board(&resp, &painter, resp.rect, &ctx);
                },
            );
            out.textures_delta.clear();
            out
        };
        let mv = || egui::Event::PointerMoved(screen);
        paint(&mut a, vec![mv()]);
        paint(
            &mut a,
            vec![egui::Event::ModifiersChanged(egui::Modifiers::CTRL), mv()],
        );
        assert!(
            a.board_follow.is_none(),
            "there is no declaration to promise a jump to"
        );
        let press = |pressed: bool| egui::Event::PointerButton {
            pos: screen,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::CTRL,
        };
        paint(&mut a, vec![press(true)]);
        paint(&mut a, vec![press(false)]);
        assert!(
            a.open_files.is_empty(),
            "and the click did not invent a file to open: {:?}",
            a.open_files
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A panel menu entry marks what is on screen and flips what is clicked.
    /// The key is empty here on purpose: a real key would write the developer's
    /// settings file from a test.
    /// A first window has to say what to do next. It used to load the bundled
    /// counter when the working directory happened to be the source tree, so the
    /// window opened showing a `counter8` nobody had asked for and no way to find out
    /// what to do with it — and an installed binary opened blank instead.
    #[test]
    fn an_empty_window_asks_what_to_open_instead_of_showing_a_mystery_design() {
        let a = App::blank();
        assert!(!a.loaded, "a blank app has no design on screen");
        assert!(a.open_files.is_empty(), "and no tabs");
        assert!(
            welcome_wanted(!a.loaded && a.lay.boxes.is_empty(), a.open_files.len()),
            "so the middle of the window is the card, not a board"
        );
        // a design that failed to parse still gets its board: the squiggles and the
        // status line are how that is fixed, and a help card would hide them
        assert!(
            !welcome_wanted(false, 0),
            "once something is drawn, the card is gone"
        );
        // text open without a design is the same story: the code is what they are looking at
        assert!(!welcome_wanted(true, 2), "and never over an open editor");
    }

    /// How much room the card takes is a decision, not an accident: a button stretched
    /// across a 1 200 px middle is no easier to press than one 470 px wide, and a window
    /// too narrow for two columns still has to get usable rows.
    #[test]
    fn the_card_bounds_its_own_buttons_whatever_the_window_does() {
        let (two, rows) = welcome_layout(1_200.0);
        assert!(two, "a wide middle puts the notes beside the buttons");
        assert!(
            (320.0..=470.0).contains(&rows),
            "and keeps a row a buttonable width: {rows}"
        );
        let (two, rows) = welcome_layout(650.0);
        assert!(!two, "a middle the width of a panel stacks them");
        assert!((240.0..=460.0).contains(&rows), "at {rows} px");
        let (two, rows) = welcome_layout(200.0);
        assert!(!two);
        assert!(
            (240.0..=460.0).contains(&rows),
            "even a window that small gets usable rows: {rows}"
        );
    }

    /// The card is set back from the edges of the middle. A button whose edge is the
    /// panel's edge does not read as a button, and in a wide window the card stays a
    /// card rather than becoming a banner across the whole thing.
    #[test]
    fn the_welcome_card_keeps_its_rows_off_the_edge_of_the_middle() {
        let th = Theme::dark();
        let recents: Vec<session::Recent> = vec![];
        for width in [460.0f32, 900.0, 1_600.0] {
            let ctx = Context::default();
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(width, 620.0))),
                    events: vec![],
                    ..Default::default()
                },
                |ui| {
                    welcome_card(ui, &th, "0.2.0", &recents, None, false);
                },
            );
            out.textures_delta.clear();
            let got = spots(&out);
            assert!(
                got.iter().any(|(t, ..)| t == "Open project folder\u{2026}"),
                "the card still offers its ways in at {width} px wide: {:?}",
                words(&out)
            );
            let left = got.iter().map(|(_, p, _, _)| p.x).fold(f32::MAX, f32::min);
            let right = got.iter().map(|(_, p, w, _)| p.x + w).fold(0.0, f32::max);
            let (content, pad) = welcome_block(width);
            assert!(
                left >= pad - 0.5,
                "only {left:.0} px of air on the left at a {width:.0} px middle, \
                 where the card asked for {pad:.0}"
            );
            assert!(
                right <= width - pad + 0.5,
                "the card runs out to {right:.0} px in a {width:.0} px middle \
                 (pad {pad:.0}, content {content:.0})"
            );
        }
    }

    /// The card's buttons are the File menu's actions, so clicking one has to be the
    /// same decision the menu makes — the card returns an intent rather than opening
    /// a native dialog itself.
    #[test]
    fn the_welcome_card_offers_the_two_ways_in_and_reports_which_one_was_taken() {
        let ctx = Context::default();
        let th = Theme::dark();
        let recents = vec![session::Recent {
            root: "/home/dev/work/blinkies".into(),
            design: vec!["main.v".into()],
        }];
        let mut chose: Option<Welcome> = None;
        let draw = |ctx: &Context,
                    chose: &mut Option<Welcome>,
                    recents: &[session::Recent],
                    events: Vec<egui::Event>|
         -> egui::FullOutput {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 600.0))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    *chose = Some(welcome_card(
                        ui,
                        &th,
                        "0.2.0 \u{b7} release \u{b7} 0f1e2d3",
                        recents,
                        Some("examples/python/counter.sv"),
                        false,
                    ));
                },
            );
            out.textures_delta.clear();
            out
        };
        let first = draw(&ctx, &mut chose, &recents, vec![]);
        let said = words(&first);
        for want in [
            "svboard",
            "Open project folder\u{2026}",
            "Open design file\u{2026}",
            "New design\u{2026}",
            "Load the bundled counter (counter.sv)",
            "recent projects",
            "blinkies",
        ] {
            assert!(
                said.iter().any(|w| w == want),
                "{want} should be on the card: {said:?}"
            );
        }
        assert_eq!(
            chose.take(),
            Some(Welcome::Nothing),
            "painting chooses nothing"
        );

        for (label, want) in [
            ("Open project folder\u{2026}", Welcome::OpenFolder),
            ("Open design file\u{2026}", Welcome::OpenDesign),
            ("New design\u{2026}", Welcome::NewDesign),
            (
                "Load the bundled counter (counter.sv)",
                Welcome::Demo("examples/python/counter.sv".into()),
            ),
            (
                "blinkies",
                Welcome::Recent("/home/dev/work/blinkies".into()),
            ),
        ] {
            let at = spot(&first, label).unwrap_or_else(|| panic!("{label} is not on the card"));
            let frame = draw(&ctx, &mut chose, &recents, left_click(at));
            assert_eq!(
                chose.take(),
                Some(want.clone()),
                "clicking {label} asks for {want:?}: {:?}",
                words(&frame)
            );
        }

        // and nothing it says may run off the edge: a help screen that loses a word
        // mid-sentence in a narrow window is worse than no help screen
        let (w, h) = (460.0, 520.0);
        let narrow = {
            // its own Context: centred layout is measured against the frame it was
            // painted in, and this context spent the previous frames at 900 px wide
            let nctx = Context::default();
            let mut out = nctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(w, h))),
                    events: vec![],
                    ..Default::default()
                },
                |ui| {
                    welcome_card(
                        ui,
                        &th,
                        "0.2.0 \u{b7} release \u{b7} 0f1e2d3",
                        &recents,
                        None,
                        false,
                    );
                },
            );
            out.textures_delta.clear();
            out
        };
        // and in a wide middle the notes belong beside the buttons, not under them:
        // stacking them is what made the card taller than the window
        let wide_ctx = Context::default();
        let wide_out = {
            let mut out = wide_ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1_100.0, 700.0))),
                    events: vec![],
                    ..Default::default()
                },
                |ui| {
                    welcome_card(ui, &th, "0.2.0", &recents, None, false);
                },
            );
            out.textures_delta.clear();
            out
        };
        let row1 = spot(&wide_out, "Open project folder\u{2026}").expect("the first row");
        let note = spots(&wide_out)
            .into_iter()
            .find(|(t, ..)| t == "left")
            .map(|(_, at, _, _)| at)
            .expect("the notes are drawn beside the buttons");
        assert!(
            note.x > row1.x && (note.y - row1.y).abs() < 160.0,
            "the notes sit to the right of the buttons at {},{} rather than under them at {},{}",
            row1.x,
            row1.y,
            note.x,
            note.y
        );

        // A galley wider than the middle of the window cannot be centred into it, and
        // the tail of the sentence falls off the edge — which is the bug this caught in
        // a live window: one hint line was 1 000 px in a 1 020 px panel and lost the
        // word "declaration".
        let too_wide: Vec<(String, f32)> = spots(&narrow)
            .into_iter()
            .filter(|(_, _, gw, _)| *gw > w + 1.0)
            .map(|(t, _, gw, _)| (t, gw))
            .collect();
        assert!(
            too_wide.is_empty(),
            "no line wants more than {w} px: {too_wide:?}"
        );
    }

    /// "New design\u{2026}" must never step on an existing file: the picker lets a
    /// person type a name that is already there.
    #[test]
    fn a_new_design_is_written_from_the_template_and_never_overwrites() {
        let dir = std::env::temp_dir().join(format!("svnew_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut a = App::blank();
        let target = dir.join("deep/nested/counter.sv");
        let written = a
            .write_new_design(&target)
            .expect("the missing folders are made and the starter written");
        assert_eq!(written, target.to_string_lossy());
        let text = std::fs::read_to_string(&target).unwrap();
        assert!(
            text.contains("module counter ("),
            "the module is named for the file: {text}"
        );
        assert!(a.status.is_empty(), "the helper itself says nothing yet");
        // and the same name again is refused, with the file left exactly as it was
        let said = a.write_new_design(&target).err().unwrap_or_default();
        assert!(
            said.contains("already there"),
            "refusing to overwrite, and saying so: {said}"
        );
        assert_eq!(std::fs::read_to_string(&target).unwrap(), text);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Open Recent has to be a **submenu**: the list must exist before the pointer
    /// reaches it, so hovering opens it and each remembered folder is a button that can
    /// actually be clicked. It used to be a plain button that built its list inside the
    /// frame *after* the click — the entries existed for one frame, nothing was ever
    /// clickable, and all the menu seemed to do was count.
    #[test]
    fn open_recent_is_a_submenu_that_hovers_open_and_names_each_remembered_folder() {
        let ctx = Context::default();
        let entries = vec![
            session::Recent {
                root: "/home/dev/work/beta".into(),
                design: vec!["beta.sv".into()],
            },
            session::Recent {
                root: "/home/dev/work/alpha".into(),
                design: vec!["top.sv".into(), "dut.sv".into()],
            },
        ];
        let mut picked: Option<RecentAction> = None;
        let draw = |ctx: &Context,
                    picked: &mut Option<RecentAction>,
                    entries: &[session::Recent],
                    events: Vec<egui::Event>|
         -> egui::FullOutput {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(700.0, 400.0))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    egui::containers::menu::MenuBar::new().ui(ui, |ui| {
                        ui.menu_button("File", |ui| {
                            *picked = recent_menu(ui, false, entries);
                        });
                    });
                },
            );
            out.textures_delta.clear();
            out
        };
        let open_file_menu = |ctx: &Context,
                              picked: &mut Option<RecentAction>,
                              entries: &[session::Recent]|
         -> egui::FullOutput {
            let bar = draw(ctx, picked, entries, vec![]);
            let file = spot(&bar, "File").expect("the File menu is in the bar");
            draw(ctx, picked, entries, left_click(file));
            draw(ctx, picked, entries, vec![])
        };

        let menu = open_file_menu(&ctx, &mut picked, &entries);
        let recent = spot_starting(&menu, "Open Recent").expect("Open Recent is in the File menu");
        assert!(
            words(&menu)
                .iter()
                .any(|w| w.starts_with("Open Recent  (2)")),
            "the label counts what is remembered: {:?}",
            words(&menu)
        );

        // hover it: egui opens a submenu on hover, so two more paints and the list is there
        draw(
            &ctx,
            &mut picked,
            &entries,
            vec![egui::Event::PointerMoved(recent)],
        );
        let list = draw(&ctx, &mut picked, &entries, vec![]);
        let said = words(&list);
        assert!(
            said.iter()
                .any(|w| w.starts_with("beta   ·   /home/dev/work/beta")),
            "hovering opens the list of remembered folders: {said:?}"
        );
        assert!(
            said.iter()
                .any(|w| w.starts_with("alpha   ·   /home/dev/work/alpha")),
            "each entry names its folder and where it is: {said:?}"
        );
        assert!(
            said.iter().any(|w| w == "Clear Recently Opened"),
            "and the list can be forgotten: {said:?}"
        );

        // click one: the entry answers, rather than vanishing before it can be reached
        let row = spot_starting(&list, "beta   ·").expect("the beta entry is drawn");
        let _ = &said;
        draw(
            &ctx,
            &mut picked,
            &entries,
            vec![egui::Event::PointerMoved(row)],
        );
        draw(
            &ctx,
            &mut picked,
            &entries,
            vec![
                egui::Event::PointerMoved(row),
                egui::Event::PointerButton {
                    pos: row,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::default(),
                },
            ],
        );
        let after = draw(
            &ctx,
            &mut picked,
            &entries,
            vec![egui::Event::PointerButton {
                pos: row,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::default(),
            }],
        );
        assert_eq!(
            picked,
            Some(RecentAction::Open(PathBuf::from("/home/dev/work/beta"))),
            "picking a folder asks for that folder: {:?}",
            words(&after)
        );
    }

    /// Nothing remembered is not a menu of one item: the entry says so and is greyed
    /// out, rather than opening an empty list.
    #[test]
    fn with_nothing_remembered_open_recent_says_so_and_offers_nothing() {
        let ctx = Context::default();
        let mut picked: Option<RecentAction> = None;
        let none: Vec<session::Recent> = Vec::new();
        let draw = |ctx: &Context,
                    picked: &mut Option<RecentAction>,
                    events: Vec<egui::Event>|
         -> egui::FullOutput {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(700.0, 400.0))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    egui::containers::menu::MenuBar::new().ui(ui, |ui| {
                        ui.menu_button("File", |ui| {
                            *picked = recent_menu(ui, false, &none);
                        });
                    });
                },
            );
            out.textures_delta.clear();
            out
        };
        let bar = draw(&ctx, &mut picked, vec![]);
        let file = spot(&bar, "File").expect("the File menu is in the bar");
        draw(&ctx, &mut picked, left_click(file));
        let menu = draw(&ctx, &mut picked, vec![]);
        let recent = spot(&menu, "Open Recent").expect("the entry is still there");
        assert!(
            !words(&menu).iter().any(|w| w.starts_with("Open Recent  (")),
            "no count when there is nothing to count: {:?}",
            words(&menu)
        );
        draw(&ctx, &mut picked, vec![egui::Event::PointerMoved(recent)]);
        let list = draw(&ctx, &mut picked, vec![]);
        assert!(
            !words(&list).iter().any(|w| w == "Clear Recently Opened"),
            "and no way to clear what was never there: {:?}",
            words(&list)
        );
        assert_eq!(picked, None, "and nothing is picked");
    }

    #[test]
    fn a_panel_menu_entry_marks_the_open_panel_and_clicking_it_closes_it() {
        let mut a = App::blank();
        let ctx = Context::default();
        let one = |a: &mut App, evs: Vec<egui::Event>| -> egui::FullOutput {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(320.0, 200.0))),
                    events: evs,
                    ..Default::default()
                },
                |ui| {
                    // what the Panels menu does: ask, then flip
                    let on = a.show_status;
                    if a.panel_toggle(ui, "Status Bar", on, "the bar along the bottom", "") {
                        a.show_status = !on;
                    }
                },
            );
            out.textures_delta.clear();
            out
        };
        assert!(a.show_status, "the status bar starts on");
        let first = one(&mut a, vec![]);
        let txt = words(&first);
        assert!(
            txt.iter().any(|s| s == "✓ Status Bar"),
            "an open panel is marked: {txt:?}"
        );
        let item = spot(&first, "✓ Status Bar").expect("the entry is drawn");
        one(&mut a, left_click(item));
        let after = one(&mut a, vec![]);
        assert!(!a.show_status, "clicking the entry hides the panel");
        let txt = words(&after);
        assert!(
            txt.iter().any(|s| s == "  Status Bar"),
            "and the mark goes away: {txt:?}"
        );
    }

    /// One panel at the bottom of the window, its tabs the testbench console and every
    /// shell. Two stacked panels meant two headers, two drag handles, and a script's
    /// output that could not be read in the same glance as the command that produced it.
    #[test]
    fn the_testbench_console_and_the_shells_are_tabs_of_one_dock() {
        let mut a = App::blank();
        a.show_console = true;
        a.show_term = true;
        a.term
            .open(std::path::PathBuf::from("/tmp"), Some("/bin/sh"))
            .expect("a shell for the dock to hold");
        let ctx = Context::default();
        let one = |a: &mut App, evs: Vec<egui::Event>| -> egui::FullOutput {
            let th = a.th;
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(760.0, 260.0))),
                    events: evs,
                    ..Default::default()
                },
                |ui| a.bottom_dock(ui, &ctx, &th),
            );
            out.textures_delta.clear();
            out
        };
        let first = one(&mut a, vec![]);
        let txt = words(&first);
        assert!(
            txt.iter().any(|s| s.contains("Testbench Console")),
            "the console is a tab: {txt:?}"
        );
        assert!(
            txt.iter().any(|s| s.contains("/bin/sh")),
            "so is the shell it shares the panel with: {txt:?}"
        );
        assert_eq!(
            a.bottom_choice(),
            BottomSel::Console,
            "the console is the tab up first"
        );
        let shell = spot(&first, "/bin/sh").expect("the shell tab is drawn");
        one(&mut a, left_click(shell));
        let after = one(&mut a, vec![]);
        assert_eq!(
            a.bottom_choice(),
            BottomSel::Term(0),
            "clicking the shell tab brings that shell up"
        );
        assert_eq!(a.term.active, 0, "and the book agrees which one is active");
        // The ✕ on the console tab hides the console; the dock stays for the shell.
        // The glyph sits 16 px past the end of the tab's label, which is where the
        // drawing above puts it: label at r.min.x + 30, tab 62 px wider than the label.
        let (_, lp, lw, lh) = spots(&after)
            .into_iter()
            .find(|(t, ..)| t.contains("Testbench Console"))
            .expect("the console tab is drawn");
        one(&mut a, left_click(Pos2::new(lp.x + lw + 16.0, lp.y + lh * 0.5)));
        assert!(!a.show_console, "the console tab's ✕ closes that view");
        assert!(a.show_term, "and leaves the shell alone");
        assert_eq!(
            a.bottom_choice(),
            BottomSel::Term(0),
            "so the dock falls back to the shell that is still there"
        );
        a.term.close(0);
        std::mem::drop(a);
    }

    /// The stored tab can name a shell that has since exited or a console that has been
    /// hidden. An empty panel is worse than showing what is actually there.
    #[test]
    fn a_dock_tab_that_has_gone_away_falls_back_to_the_tab_that_is_there() {
        let mut a = App::blank();
        a.bottom_sel = BottomSel::Term(3);
        assert_eq!(
            a.bottom_choice(),
            BottomSel::Console,
            "no shells means no third shell to show"
        );
        a.show_console = false;
        assert_eq!(
            a.bottom_choice(),
            BottomSel::Console,
            "with nothing open the dock is not drawn at all; the choice is moot"
        );
        a.show_console = true;
        a.bottom_sel = BottomSel::Console;
        a.show_console = false;
        assert_eq!(
            a.bottom_choice(),
            BottomSel::Console,
            "a hidden console is not shown even when it is the remembered tab"
        );
    }

    /// Running a testbench is about the script and its output. Taking the circuit board
    /// out of the middle of the window — or putting it back — while someone is holding a
    /// .py file reads as the editor being taken away.
    #[test]
    fn running_a_testbench_leaves_the_view_under_your_nose() {
        let (mut a, dir) = design_in_a_folder("tbview");
        let script = dir.join("go.py");
        std::fs::write(
            &script,
            "import svboard as sb\nprint('hello from the bench')\n",
        )
        .unwrap();
        a.center_on_board();
        a.show_console = false;
        a.run_script(&script.to_string_lossy());
        assert_eq!(
            a.center,
            Center::Board,
            "the centre stays whatever it was: no board, or board, or both"
        );
        assert!(a.show_console, "but the console that will show the run is up");
        assert_eq!(
            a.bottom_sel,
            BottomSel::Console,
            "as the tab that is actually showing"
        );
        // Let the run finish, so the child is not left behind by the test.
        for _ in 0..50 {
            if !a.script_running() {
                break;
            }
            a.pump_script();
        }
        a.stop_script();
        std::fs::remove_dir_all(&dir).ok();
    }

    // --- The base a value is shown and typed in ----------------------------

    // ---------- saving and restoring the state of the design ----------

    /// The half-cycle step of the simulation controls: the clock stops on one
    /// edge at a time, sampled there — the same reason `step_cycle` samples at
    /// both halves, so a hand-stepped trace shows the watched clock's edges.
    /// Two half steps must land where one full step lands.
    #[test]
    fn the_half_step_stops_on_each_clock_edge_in_turn() {
        let (mut a, _dir) = design_in_a_folder("halfstep");
        a.reset_sim();
        let clk = a.sim.scopes[a.sim.top].signals["clk"];
        let high = |a: &App| {
            a.sim
                .read(&Loc {
                    sig: clk,
                    path: vec![],
                    lo: 0,
                    w: 1,
                })
                .top()
        };
        assert!(!high(&a), "reset leaves the clock not-high");
        a.step_half_cycle();
        assert!(high(&a), "one half step stops on the rising edge");
        assert_eq!(a.sim.cycles, 1, "the rising edge opens exactly one cycle");
        a.step_half_cycle();
        assert!(
            !high(&a),
            "the next half step stops on the falling edge, still inside the cycle"
        );
        assert_eq!(a.sim.cycles, 1, "the falling edge opens no second cycle");
        let (mut b, _dir) = design_in_a_folder("halfstepfull");
        b.reset_sim();
        b.step_cycle();
        assert_eq!(
            (a.sim.cycles, a.sim.time_ns()),
            (b.sim.cycles, b.sim.time_ns()),
            "two half steps walk the same ground as one full step"
        );
        let q = |a: &App| {
            a.sim
                .read(&Loc {
                    sig: a.sim.scopes[a.sim.top].signals["q"],
                    path: vec![],
                    lo: 0,
                    w: 8,
                })
                .bits
                .iter()
                .map(|b| b.as_char())
                .collect::<String>()
        };
        assert_eq!(q(&a), q(&b), "and the register holds the same thing there");
    }

    #[test]
    fn a_checkpoint_takes_the_run_back_to_the_cycle_it_was_taken_at() {
        let (mut a, _dir) = design_in_a_folder("ckpt");
        let q = a.sim.scopes[a.sim.top].signals["q"];
        a.sim.set_val(
            &Loc {
                sig: q,
                path: vec![],
                lo: 0,
                w: 8,
            },
            Val::from_i128(40, 8),
        );
        a.sim.cycles = 11;
        a.sim.set_time_fs(11_000 * 1_000_000);
        a.take_checkpoint();
        assert!(a.checkpoint.is_some(), "{}", a.status);
        assert!(
            a.status.contains("counter") && a.status.contains("checkpoint"),
            "the status names what was remembered: {}",
            a.status
        );
        for _ in 0..5 {
            a.step_cycle();
        }
        assert_eq!(a.sim.cycles, 16, "the run moved on");
        a.restore_checkpoint();
        assert!(a.status.contains("restored"), "{}", a.status);
        assert_eq!(a.sim.cycles, 11, "the cycle count is part of the state");
        assert_eq!(a.sim.time_ns(), 11_000.0, "and so is where the clock stood");
        assert_eq!(
            a.sim
                .read(&Loc {
                    sig: q,
                    path: vec![],
                    lo: 0,
                    w: 8
                })
                .as_i128(),
            40,
            "and the register"
        );
    }

    #[test]
    fn a_waveform_row_that_the_restore_ran_past_is_forgotten() {
        // No rewind anywhere else in this program, so a restore is the one place
        // the clock goes back — and the wave panel has to go back with it.
        let (mut a, _dir) = design_in_a_folder("ckptwave");
        let q = a.sim.scopes[a.sim.top].signals["q"];
        a.watches.push(waves::Trace::new(
            Loc {
                sig: q,
                path: vec![],
                lo: 0,
                w: 8,
            },
            "counter.q".into(),
            &a.sim.read(&Loc {
                sig: q,
                path: vec![],
                lo: 0,
                w: 8,
            }),
            a.sim.time_fs_i64(),
        ));
        a.sim.set_val(
            &Loc {
                sig: q,
                path: vec![],
                lo: 0,
                w: 8,
            },
            Val::from_i128(9, 8),
        );
        a.take_checkpoint();
        for _ in 0..3 {
            a.step_cycle();
            a.sample_all();
        }
        assert!(
            a.watches[0].ev.len() > 2,
            "the row recorded the run: {:?}",
            a.watches[0].ev.len()
        );
        let before = a.watches[0].ev.len();
        a.restore_checkpoint();
        assert!(
            a.watches[0].ev.len() < before,
            "the events after the checkpoint are gone: {before} -> {:?}",
            a.watches[0].ev.len()
        );
        assert!(
            a.watches[0]
                .ev
                .iter()
                .all(|e| e.t_fs <= a.sim.time_fs_i64()),
            "nothing in the row is later than where the design now is"
        );
    }

    #[test]
    fn a_state_file_written_by_the_app_loads_back_into_the_same_design() {
        let (mut a, dir) = design_in_a_folder("statefile");
        let q = a.sim.scopes[a.sim.top].signals["q"];
        a.sim.set_val(
            &Loc {
                sig: q,
                path: vec![],
                lo: 0,
                w: 8,
            },
            Val::from_i128(61, 8),
        );
        a.sim.cycles = 4;
        a.sim.set_time_fs(4_000 * 1_000_000);
        // where the File menu would have suggested putting it
        assert_eq!(
            a.state_suggestion("state.json"),
            dir.join("counter.state.json").display().to_string(),
            "named after the top module, beside the source"
        );
        let path = dir.join("counter.state.json");
        a.save_state_to(&path);
        assert!(path.is_file(), "{}", a.status);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("\"counter.q\""), "{text}");
        assert!(
            text.contains("00111101"),
            "values as a person writes them: {text}"
        );

        for _ in 0..9 {
            a.step_cycle();
        }
        assert_eq!(a.sim.cycles, 13, "the design moved on before loading");
        a.load_state_path(&path);
        assert!(a.status.contains("restored"), "{}", a.status);
        assert_eq!(a.sim.cycles, 4);
        assert_eq!(
            a.sim
                .read(&Loc {
                    sig: q,
                    path: vec![],
                    lo: 0,
                    w: 8
                })
                .as_i128(),
            61
        );
    }

    #[test]
    fn state_is_not_restored_while_a_run_owns_the_design() {
        let (mut a, _dir) = design_in_a_folder("staterun");
        let q = a.sim.scopes[a.sim.top].signals["q"];
        a.sim.set_val(
            &Loc {
                sig: q,
                path: vec![],
                lo: 0,
                w: 8,
            },
            Val::from_i128(77, 8),
        );
        a.sim.cycles = 3;
        a.take_checkpoint();
        for _ in 0..4 {
            a.step_cycle();
        }
        a.running = true;
        a.restore_checkpoint();
        assert_eq!(a.sim.cycles, 7, "the run keeps where it is: {}", a.status);
        assert!(
            a.status.contains("pause") && a.status.contains("testbench"),
            "the way out is said with the refusal: {}",
            a.status
        );
        a.running = false;
        a.restore_checkpoint();
        assert_eq!(a.sim.cycles, 3, "paused, the state lands");
    }

    #[test]
    fn a_state_file_from_another_design_is_refused_by_name() {
        let (mut a, dir) = design_in_a_folder("stateother");
        let path = dir.join("other.state.json");
        std::fs::write(
            &path,
            r#"{"format":"svboard-state-1","top":"something_else","time_fs":0,"signals":[]}"#,
        )
        .unwrap();
        a.load_state_path(&path);
        assert!(
            a.status.contains("saved from something_else") && a.status.contains("is counter"),
            "both names are in the refusal: {}",
            a.status
        );
        assert_eq!(a.sim.cycles, 0, "nothing was applied");
    }

    #[test]
    fn a_waveform_file_drives_the_design_at_the_marker() {
        let (mut a, dir) = design_in_a_folder("statevcd");
        // A dump as another tool writes it: a memory element named by index, and
        // values that changed at 5 ns.
        let vcd = dir.join("counter.vcd");
        std::fs::write(
            &vcd,
            "$version Icarus Verilog $end
$timescale 1ns $end
$scope module counter $end
$var wire 1 ! clk $end
$var reg 8 \" q [7:0] $end
$upscope $end
$enddefinitions $end
#0
$dumpvars
0!
b00000000 \"
$end
#5
1!
b00001100 \"
#10
0!
b11111111 \"
",
        )
        .unwrap();
        let file = vcd::read(&vcd.to_string_lossy()).expect("the dump reads");
        a.wview.marker_fs = Some(5_000_000);
        a.load_state_vcd(&vcd);
        let q = a.sim.scopes[a.sim.top].signals["q"];
        assert_eq!(
            a.sim
                .read(&Loc {
                    sig: q,
                    path: vec![],
                    lo: 0,
                    w: 8
                })
                .as_i128(),
            12,
            "the state at the marker: {}",
            a.status
        );
        assert!(a.status.contains("5.000 ns"), "{}", a.status);
        // the marker did not move, and moving it and loading again is a different
        // state of the same file
        a.wview.marker_fs = Some(10_000_000);
        a.load_state_vcd(&vcd);
        assert_eq!(
            a.sim
                .read(&Loc {
                    sig: q,
                    path: vec![],
                    lo: 0,
                    w: 8
                })
                .as_i128(),
            255
        );
        // with no marker, the end of the file is the state that gets loaded
        a.wview.marker_fs = None;
        a.load_state_vcd(&vcd);
        assert!(a.status.contains("10.000 ns"), "{}", a.status);
        let _ = file;
    }

    /// A design to poke values at, with its settings file moved into the temp
    /// folder: choosing a base writes the setting where it is chosen, and
    /// `Config::set` persists on the spot — a test that let that through would
    /// edit the developer's own settings. Pinning the base also keeps the test
    /// from being moved by whatever the developer happens to have set.
    fn design_for_values(tag: &str) -> (App, std::path::PathBuf) {
        let (mut a, dir) = design_in_a_folder(tag);
        a.cfg.user_path = dir.join("settings.json");
        a.insp_fmt = waves::Fmt::Auto;
        (a, dir)
    }

    /// The Inspector offers the base its value is shown and typed in. The read-out
    /// follows the one picked, and whatever has already been typed in the box is
    /// converted into it rather than thrown away.
    #[test]
    fn a_base_picked_in_the_inspector_rewrites_the_value_being_typed() {
        let (mut a, dir) = design_for_values("inspbase");
        let sid = a.sim.sigs.iter().position(|s| s.name == "q").unwrap();
        a.selected = Some(Loc {
            sig: sid,
            path: vec![],
            lo: 0,
            w: 8,
        });
        a.sel_name = "q".into();
        // an unrun counter is all `x`, and a value of `x` is a case of its own;
        // what is being tested here is the base, so put a known value on the wire
        a.sim.set_val(
            &Loc {
                sig: sid,
                path: vec![],
                lo: 0,
                w: 8,
            },
            Val::from_i128(10, 8),
        );
        a.edit_buf = "10".into();
        let ctx = Context::default();
        let one = |a: &mut App, evs: Vec<egui::Event>| -> egui::FullOutput {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(360.0, 460.0))),
                    events: evs,
                    ..Default::default()
                },
                |ui| a.inspector(ui),
            );
            out.textures_delta.clear();
            out
        };
        let first = one(&mut a, vec![]);
        let txt = words(&first);
        for b in ["auto", "bin", "oct", "dec", "signed", "hex", "ascii"] {
            assert!(txt.iter().any(|s| s == b), "{b} is not offered: {txt:?}");
        }
        assert_eq!(a.insp_fmt, waves::Fmt::Auto, "it starts at auto");
        let saved = std::fs::read_to_string(dir.join("settings.json")).unwrap_or_default();
        assert!(
            !saved.contains("inspector.numberBase"),
            "nothing has been written yet: {saved}"
        );
        one(
            &mut a,
            left_click(spot(&first, "hex").expect("the hex button")),
        );
        assert_eq!(a.insp_fmt, waves::Fmt::Hex, "the click picks the base");
        assert_eq!(
            a.edit_buf, "8'h0a",
            "the 10 that was typed is hex now, padded to the width"
        );
        let after = one(&mut a, vec![]);
        let txt = words(&after);
        assert!(
            txt.iter().any(|s| s == "8'h0a"),
            "the read-out follows the base too: {txt:?}"
        );
        // and a second switch converts what is in the box *now*, which is hex
        one(
            &mut a,
            left_click(spot(&after, "bin").expect("the bin button")),
        );
        assert_eq!(
            a.edit_buf, "8'b0000_1010",
            "grouped, because 8 bits in ones and zeros blur"
        );
        // an empty box is seeded from the wire, so switching base is also how you
        // start an edit from the value the signal actually has
        a.edit_buf.clear();
        one(
            &mut a,
            left_click(spot(&after, "dec").expect("the dec button")),
        );
        assert_eq!(a.edit_buf, "10", "the box starts at the value on the wire");
        // ascii is for reading a value, so it does not eat what was typed
        a.edit_buf = "8'h41".into();
        one(
            &mut a,
            left_click(spot(&after, "ascii").expect("the ascii button")),
        );
        assert_eq!(
            a.edit_buf, "8'h41",
            "text that cannot be re-read is left alone"
        );
        assert!(a.status.contains("ascii"), "{}", a.status);
        let saved = std::fs::read_to_string(dir.join("settings.json")).unwrap_or_default();
        assert!(
            saved.contains("\"inspector.numberBase\": \"ascii\""),
            "the base you work in is kept for the next session: {saved}"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// What is typed in the Inspector's box is written the way an assignment
    /// writes it — truncated to the width — and the number that fell off the top
    /// is said out loud rather than left to be found later.
    #[test]
    fn a_too_wide_value_written_in_the_inspector_says_what_it_lost() {
        let (mut a, dir) = design_for_values("inspcommit");
        let sid = a.sim.sigs.iter().position(|s| s.name == "q").unwrap();
        let loc = Loc {
            sig: sid,
            path: vec![],
            lo: 0,
            w: 8,
        };
        a.selected = Some(loc.clone());
        a.sel_name = "q".into();
        a.commit_inspector_edit(&loc, "300");
        assert!(a.edit_buf.is_empty(), "the box empties once written");
        assert!(
            a.status.contains("does not fit in 8 bits"),
            "the write reports its own truncation: {}",
            a.status
        );
        assert_eq!(a.sim.read(&loc).fmt_hex(), "8'h2C", "44 = 300 mod 256");
        // a value that fits is simply confirmed, in the base being worked in
        a.insp_fmt = waves::Fmt::Bin;
        a.commit_inspector_edit(&loc, "7");
        assert_eq!(a.status, "set q to 8'b0000_0111", "{}", a.status);
        // text that is not a value writes nothing
        a.commit_inspector_edit(&loc, "0x");
        assert!(a.status.contains("invalid value"), "{}", a.status);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A signal nobody has driven yet holds `x`, which is nothing to convert: the
    /// read-out shows it, the box stays empty, and the status bar says what the
    /// person has to do instead — type a value, because an edit box takes a value
    /// a signal can be driven with.
    #[test]
    fn an_unknown_value_is_read_not_converted() {
        let (mut a, dir) = design_for_values("inspunknown");
        let sid = a.sim.sigs.iter().position(|s| s.name == "q").unwrap();
        a.selected = Some(Loc {
            sig: sid,
            path: vec![],
            lo: 0,
            w: 8,
        });
        a.sel_name = "q".into();
        let at = Loc {
            sig: sid,
            path: vec![],
            lo: 0,
            w: 8,
        };
        assert!(
            a.sim.read(&at).has_unknown(),
            "an unrun counter's q is unknown"
        );
        let ctx = Context::default();
        let one = |a: &mut App, evs: Vec<egui::Event>| {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(360.0, 460.0))),
                    events: evs,
                    ..Default::default()
                },
                |ui| a.inspector(ui),
            );
            out.textures_delta.clear();
            out
        };
        let first = one(&mut a, vec![]);
        let txt = words(&first);
        assert!(
            txt.iter().any(|s| s.contains('x') && s.contains("'b")),
            "the read-out says what it is: {txt:?}"
        );
        one(
            &mut a,
            left_click(spot(&first, "hex").expect("the hex button")),
        );
        assert_eq!(a.edit_buf, "", "nothing untypeable is put in the box");
        assert!(a.status.contains("unknown"), "{}", a.status);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A number too wide for the signal is reported when the base changes, not
    /// quietly cut to the bits that fit.
    #[test]
    fn a_value_wider_than_the_signal_says_so_when_the_base_changes() {
        let (mut a, dir) = design_for_values("inspwide");
        let sid = a.sim.sigs.iter().position(|s| s.name == "q").unwrap();
        a.selected = Some(Loc {
            sig: sid,
            path: vec![],
            lo: 0,
            w: 8,
        });
        a.sel_name = "q".into();
        a.edit_buf = "300".into();
        let ctx = Context::default();
        let one = |a: &mut App, evs: Vec<egui::Event>| {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(360.0, 460.0))),
                    events: evs,
                    ..Default::default()
                },
                |ui| a.inspector(ui),
            );
            out.textures_delta.clear();
            out
        };
        let first = one(&mut a, vec![]);
        one(
            &mut a,
            left_click(spot(&first, "hex").expect("the hex button")),
        );
        assert_eq!(a.edit_buf, "8'h2c", "44 = 300 mod 256");
        assert!(
            a.status.contains("does not fit in 8 bits"),
            "the truncation is said out loud: {}",
            a.status
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// signed and unsigned are a disagreement about the top bit, so switching to
    /// one of them states the other reading.
    #[test]
    fn switching_to_signed_in_the_inspector_says_what_the_top_bit_means() {
        let (mut a, dir) = design_for_values("inspsign");
        let sid = a.sim.sigs.iter().position(|s| s.name == "q").unwrap();
        let loc = Loc {
            sig: sid,
            path: vec![],
            lo: 0,
            w: 8,
        };
        a.sim.set_val(&loc, Val::from_i128(200, 8));
        a.selected = Some(loc);
        a.sel_name = "q".into();
        // a note needs something in the box to convert: an empty box is seeded
        // with the value, which needs no warning of its own
        a.edit_buf = "200".into();
        let ctx = Context::default();
        let one = |a: &mut App, evs: Vec<egui::Event>| {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(360.0, 460.0))),
                    events: evs,
                    ..Default::default()
                },
                |ui| a.inspector(ui),
            );
            out.textures_delta.clear();
            out
        };
        let first = one(&mut a, vec![]);
        one(
            &mut a,
            left_click(spot(&first, "signed").expect("the signed button")),
        );
        assert_eq!(a.edit_buf, "-56", "200 read as a signed 8 bit value");
        assert!(
            a.status.contains("top bit is set") && a.status.contains("200"),
            "both readings are given: {}",
            a.status
        );
        // typing it back in that form lands on the same bits
        let r = values::rewrite("-56", 8, true, waves::Fmt::Hex);
        assert_eq!(r.text, "8'hc8");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The multi-signal editor converts the whole group at once: a mask is driven
    /// in hex, a counter in decimal, and switching base does not mean retyping.
    #[test]
    fn the_group_editor_takes_every_row_to_the_chosen_base() {
        let (mut a, dir) = design_for_values("modalbase");
        assert_ne!(a.focus, usize::MAX, "loading focuses the top scope");
        a.open_edit_modal();
        let ctx = Context::default();
        // one frame of the window, which is where the rows get seeded in the base
        // the Inspector was last using
        let mut opened = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 620.0))),
                events: vec![],
                ..Default::default()
            },
            |ui| {
                let c = ui.ctx();
                a.edit_modal_window(c);
            },
        );
        opened.textures_delta.clear();
        let mut m = a.edit_modal.take().expect("the editor stays open");
        let seeded: Vec<String> = m.rows.values().map(|(_, t)| t.clone()).collect();
        assert!(!seeded.is_empty(), "the rows are seeded: {seeded:?}");
        assert!(
            seeded
                .iter()
                .all(|t| t == "x" || t.contains('x') || t.contains("'b") || !t.contains('\'')),
            "auto is where it starts: {seeded:?}"
        );
        assert_eq!(m.fmt, waves::Fmt::Auto, "seeded from the Inspector's base");
        let note = a.rebase_edit_rows(&mut m, waves::Fmt::Bin);
        assert!(
            note.is_none(),
            "nothing was typed, so nothing is at stake: {note:?}"
        );
        assert!(
            m.rows.values().all(|(_, t)| t.contains("'b")),
            "every row moved to binary at once: {:?}",
            m.rows
        );
        let note = a.rebase_edit_rows(&mut m, waves::Fmt::Hex);
        assert!(
            m.rows.values().all(|(_, t)| t.contains("'h")),
            "and back to hex together: {:?}",
            m.rows
        );
        assert!(note.is_none(), "{note:?}");
        // a row holding a number too wide for its signal says which one, rather
        // than being quietly cut to the bits that fit
        let sid = *m.rows.keys().next().expect("a row to spoil");
        m.rows.get_mut(&sid).unwrap().1 = "300".into();
        let w = a.sim.sigs[sid].w;
        let note = a
            .rebase_edit_rows(&mut m, waves::Fmt::Bin)
            .expect("a warning");
        assert!(
            note.contains(&a.sim.sigs[sid].name) && note.contains("does not fit in"),
            "the row that cannot be written as-is is named: {note}"
        );
        assert_eq!(
            w, a.sim.sigs[sid].w,
            "the signal width is what it always was"
        );
        a.edit_modal = Some(m);
        std::fs::remove_dir_all(&dir).ok();
    }

    // --- Saving source redraws the board ----------------------------------

    /// Which of these saves redraw the board on screen, and why not.
    #[test]
    fn saving_a_file_only_rebuilds_the_design_it_belongs_to() {
        let dir = "/proj";
        let design = || vec![format!("{dir}/cnt.sv")];
        let none: &[String] = &[];
        // the design's own source: yes
        assert_eq!(
            save_refresh(
                true,
                false,
                Some("/proj/cnt.sv"),
                &design(),
                none,
                "/proj/cnt.sv"
            ),
            OnSave::Rebuild
        );
        // a testbench, a constraints file, a README: the board does not care
        assert_eq!(
            save_refresh(
                true,
                false,
                Some("/proj/cnt.sv"),
                &design(),
                none,
                "/proj/cnt_tb.py"
            ),
            OnSave::Ignore
        );
        assert_eq!(
            save_refresh(
                true,
                false,
                Some("/proj/cnt.sv"),
                &design(),
                none,
                "/notes/readme.md"
            ),
            OnSave::Ignore
        );
        // a header the design includes but no filelist names: still its source
        assert_eq!(
            save_refresh(
                true,
                false,
                Some("/proj/cnt.sv"),
                &design(),
                none,
                "/proj/defs.svh"
            ),
            OnSave::Rebuild
        );
        // the filelist the design was built from has to be read again
        assert_eq!(
            save_refresh(
                true,
                false,
                Some("/proj/all.f"),
                &vec!["/proj/all.f".into()],
                none,
                "/proj/all.f"
            ),
            OnSave::Filelist
        );
        // no design on screen: nothing to refresh
        assert_eq!(
            save_refresh(false, false, None, &design(), none, "/proj/cnt.sv"),
            OnSave::Ignore
        );
        // another of this design's sources is not on disk yet, so a rebuild would
        // draw a mix of saved and unsaved code
        assert_eq!(
            save_refresh(
                true,
                false,
                Some("/proj/cnt.sv"),
                &design(),
                &["/proj/sub.sv".to_string()],
                "/proj/cnt.sv",
            ),
            OnSave::Unsaved(1)
        );
        // an unsaved file that is not part of the design is nobody's business
        assert_eq!(
            save_refresh(
                true,
                false,
                Some("/proj/cnt.sv"),
                &design(),
                &["/elsewhere/x.sv".to_string()],
                "/proj/cnt.sv",
            ),
            OnSave::Rebuild
        );
        // the file just saved is never counted against itself
        assert_eq!(
            save_refresh(
                true,
                false,
                Some("/proj/cnt.sv"),
                &design(),
                &["/proj/cnt.sv".to_string()],
                "/proj/cnt.sv",
            ),
            OnSave::Rebuild
        );
        // something is driving the sim: rebuilding would throw the run away
        assert_eq!(
            save_refresh(
                true,
                true,
                Some("/proj/cnt.sv"),
                &design(),
                none,
                "/proj/cnt.sv"
            ),
            OnSave::Busy
        );
        // …but a file the design does not care about is still just a save
        assert_eq!(
            save_refresh(
                true,
                true,
                Some("/proj/cnt.sv"),
                &design(),
                none,
                "/proj/cnt_tb.py"
            ),
            OnSave::Ignore
        );
    }

    /// A temp project holding a design with a submodule, plus its editor buffer.
    fn design_with_a_buffer(tag: &str) -> (App, std::path::PathBuf, String) {
        let dir = tree_project(tag);
        let src = dir.join("cnt.sv");
        std::fs::write(
            &src,
            "module sub(input logic clk, output logic [3:0] r);\n  always_ff @(posedge clk) r <= r + 1;\nendmodule\nmodule cnt(input logic clk, output logic [3:0] q);\n  sub u_s(.clk(clk), .r(q));\nendmodule\n",
        )
        .unwrap();
        let ps = src.to_string_lossy().to_string();
        let mut a = App::blank();
        a.set_root(dir.clone());
        a.open_file_tab(&ps);
        a.load_file(&ps);
        assert!(a.loaded, "{}", a.status);
        (a, dir, ps)
    }

    /// Type in the buffer the way keystrokes do, without a window.
    fn type_into(a: &mut App, path: &str, text: &str) {
        a.src_cache.insert(path.to_string(), text.to_string());
        a.dirty.insert(path.to_string());
    }

    #[test]
    fn saving_a_verilog_buffer_rebuilds_the_board_and_keeps_what_was_arranged() {
        let (mut a, dir, ps) = design_with_a_buffer("redraw");
        // what the person had on screen: inside u_s, watching q, holding r,
        // zoomed and panned the way they left it
        let sub = a
            .sim
            .scopes
            .iter()
            .position(|s| s.path == "cnt.u_s")
            .expect("the sub-scope is on screen");
        a.path_chain = vec![a.sim.top, sub];
        a.focus = sub;
        let loc = a.loc_by_name("cnt.q").expect("cnt.q exists");
        a.add_watch(loc.clone(), "cnt.q".into());
        a.watches[0].fmt = waves::Fmt::Hex;
        a.selected = Some(loc);
        a.sel_name = "cnt.q".into();
        a.zoom = 0.73;
        a.cam = Vec2::new(12.0, -31.0);
        // …and an edit: a net the old board cannot have
        type_into(
            &mut a,
            &ps,
            "module sub(input logic clk, output logic [3:0] r);\n  always_ff @(posedge clk) r <= r + 1;\nendmodule\nmodule cnt(input logic clk, output logic [3:0] q);\n  logic [3:0] sum;\n  assign sum = q;\n  sub u_s(.clk(clk), .r(q));\nendmodule\n",
        );
        a.save_file(&ps);

        assert!(
            a.loc_by_name("cnt.sum").is_some(),
            "the board on screen is the code on disk: {}",
            a.status
        );
        assert!(a.status.contains("board rebuilt"), "{}", a.status);
        assert!(!a.need_fit, "the view is not yanked back to fit-to-window");
        assert_eq!(a.zoom, 0.73);
        assert_eq!(a.cam, Vec2::new(12.0, -31.0));
        assert_eq!(
            a.scope_path(a.focus).as_deref(),
            Some("cnt.u_s"),
            "still inside the scope that was drilled into"
        );
        assert_eq!(a.path_chain.len(), 2, "the way back down is intact");
        assert_eq!(
            a.watches
                .iter()
                .map(|w| w.name.as_str())
                .collect::<Vec<_>>(),
            vec!["cnt.q"],
            "the watched signal came back"
        );
        assert_eq!(a.watches[0].fmt, waves::Fmt::Hex, "with its base");
        assert_eq!(a.sel_name, "cnt.q");
        assert!(a.selected.is_some(), "and the selection is still selected");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_save_that_no_longer_elaborates_keeps_the_board_that_worked() {
        let (mut a, dir, ps) = design_with_a_buffer("broken");
        let signals = a.sim.sigs.len();
        type_into(&mut a, &ps, "// the module was deleted by mistake\n");
        a.save_file(&ps);
        // the file really is broken on disk — this is not the save failing
        assert_eq!(
            std::fs::read_to_string(&ps).unwrap(),
            "// the module was deleted by mistake\n"
        );
        assert!(a.loaded, "the working design is still on screen");
        assert_eq!(a.sim.sigs.len(), signals, "and it is the same design");
        assert!(
            a.load_error.is_some(),
            "the source that does not build is the thing being reported"
        );
        assert!(a.status.contains("no modules"), "{}", a.status);
        assert!(
            !a.status.contains("board rebuilt"),
            "nothing was rebuilt: {}",
            a.status
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_save_is_left_alone_while_the_design_is_running_or_another_file_is_unsaved() {
        // running: the run belongs to the person, the board can wait
        let (mut a, dir, ps) = design_with_a_buffer("running");
        a.running = true;
        type_into(
            &mut a,
            &ps,
            "module cnt(input logic clk, output logic [3:0] q);\n  logic [3:0] sum;\n  assign sum = q;\nendmodule\n",
        );
        a.save_file(&ps);
        assert!(
            a.loc_by_name("cnt.sum").is_none(),
            "no rebuild in the middle of a run"
        );
        assert!(a.status.contains("not rebuilt"), "{}", a.status);
        assert!(a.running, "the run was not touched");
        std::fs::remove_dir_all(&dir).ok();

        // an unsaved second source: rebuilding would draw half the edit
        let (mut a, dir, ps) = design_with_a_buffer("halfsaved");
        let other = dir.join("sub.sv");
        std::fs::write(
            &other,
            "module sub(input logic clk, output logic [3:0] r);\nendmodule\n",
        )
        .unwrap();
        a.dirty.insert(other.to_string_lossy().to_string());
        type_into(
            &mut a,
            &ps,
            "module sub(input logic clk, output logic [3:0] r);\n  always_ff @(posedge clk) r <= r + 1;\nendmodule\nmodule cnt(input logic clk, output logic [3:0] q);\n  logic [3:0] sum;\n  assign sum = q;\n  sub u_s(.clk(clk), .r(q));\nendmodule\n",
        );
        a.save_file(&ps);
        assert!(a.loc_by_name("cnt.sum").is_none(), "no half-built board");
        assert!(a.status.contains("still unsaved"), "{}", a.status);
        std::fs::remove_dir_all(&dir).ok();
    }

    // --- Code and its circuit render, in one window ------------------------

    #[test]
    fn the_split_view_goes_back_to_whichever_single_view_it_came_from() {
        let mut a = App::blank();
        a.center = Center::Board;
        a.toggle_split_view();
        assert_eq!(a.center, Center::Both, "the split opens");
        a.toggle_split_view();
        assert_eq!(a.center, Center::Board, "and closes back to the board");
        a.center = Center::Source;
        a.toggle_split_view();
        a.toggle_split_view();
        assert_eq!(a.center, Center::Source, "…or back to the code");
        // opening a file inside a split does not throw the split away
        a.center = Center::Both;
        a.center_on_code();
        assert_eq!(a.center, Center::Both);
        a.center_on_board();
        assert_eq!(a.center, Center::Both);
        // and the other side of the split opens it when it was not open
        a.center = Center::Source;
        a.board_right = true;
        a.flip_board_side();
        assert_eq!(a.center, Center::Both);
        assert!(!a.board_right, "the board moved to the bottom");
    }

    /// The middle area shows the view of the file in front of you, not the view the last
    /// button press left behind. Opening another file — from the tree, a tab, or a jump —
    /// used to bring the code back up and drop the circuit board you had opened, so looking
    /// something up cost you the picture you were reading.
    #[test]
    fn the_circuit_board_stays_up_when_you_open_another_file() {
        let (mut a, dir) = labelled_leaf_project("viewkeep");
        let top = dir.join("top.sv").to_string_lossy().to_string();
        let sub = dir.join("sub.sv").to_string_lossy().to_string();
        a.open_file_tab(&top);
        a.center = Center::Board;
        a.open_file_tab(&sub);
        assert_eq!(a.center, Center::Board, "the board is still up");
        // a split survives opening a file you have not looked at yet
        std::fs::write(dir.join("notes.txt"), "read me\n").unwrap();
        let note = dir.join("notes.txt").to_string_lossy().to_string();
        a.center = Center::Both;
        a.open_file_tab(&note);
        assert_eq!(a.center, Center::Both, "the split is not thrown away");
        // and the file you left on the board comes back to the board, not to the split
        a.open_file_tab(&top);
        assert_eq!(a.center, Center::Board);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Each file keeps the view it was last left in, so moving between tabs puts back what
    /// you had put up for that file: the counter's source in one tab, its circuit in
    /// another, without either of them deciding to swap.
    #[test]
    fn each_file_keeps_the_view_it_was_left_in() {
        let (mut a, dir) = labelled_leaf_project("viewperfile");
        let top = dir.join("top.sv").to_string_lossy().to_string();
        let sub = dir.join("sub.sv").to_string_lossy().to_string();
        a.open_file_tab(&top);
        a.center = Center::Source;
        a.open_file_tab(&sub);
        a.center = Center::Board;
        assert_eq!(a.center, Center::Board, "the sub's board is up");
        a.open_file_tab(&top);
        assert_eq!(a.center, Center::Source, "the top was left in code, so code comes back");
        a.open_file_tab(&sub);
        assert_eq!(a.center, Center::Board, "and the board comes back for the sub");
        // a deliberate change follows the file it was made on, not every file
        a.center = Center::Both;
        a.open_file_tab(&top);
        assert_eq!(a.center, Center::Source);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A file you have not looked at before keeps the view that is already up: opening
    /// something to read a line of it is a lookup, not a change of scenery.
    #[test]
    fn a_file_seen_for_the_first_time_keeps_the_view_that_is_already_up() {
        let (mut a, dir) = labelled_leaf_project("viewnewfile");
        let top = dir.join("top.sv").to_string_lossy().to_string();
        let sub = dir.join("sub.sv").to_string_lossy().to_string();
        a.open_file_tab(&top);
        a.center = Center::Source;
        a.open_file_tab(&sub);
        assert_eq!(a.center, Center::Source, "a new file does not put a board up");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The tab strip and the tree reach the same rule by different doors: the strip changes
    /// the focused pane's active tab, and the pane tree re-syncs from there.
    #[test]
    fn clicking_a_tab_puts_back_the_view_that_tab_was_left_in() {
        let (mut a, dir) = labelled_leaf_project("viewtabs");
        let top = dir.join("top.sv").to_string_lossy().to_string();
        let sub = dir.join("sub.sv").to_string_lossy().to_string();
        a.open_file_tab(&top);
        a.open_file_tab(&sub);
        a.center = Center::Both;
        a.open_file_tab(&top);
        a.center = Center::Source;
        // what clicking the other tab does to the pane tree
        if let Some(leaf) = a.root.find_leaf_mut(a.active_pane) {
            leaf.active_tab = Some(sub.clone());
        }
        a.sync_active_tab();
        assert_eq!(a.center, Center::Both, "the split the sub was left in");
        if let Some(leaf) = a.root.find_leaf_mut(a.active_pane) {
            leaf.active_tab = Some(top.clone());
        }
        a.sync_active_tab();
        assert_eq!(a.center, Center::Source);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Sessions already remember the split and which side the board was on; they now carry
    /// the per-file views too, and a session written by an older svboard — which has no
    /// such entry — still loads.
    #[test]
    fn the_view_of_every_open_file_comes_back_with_the_session() {
        let (mut a, dir) = labelled_leaf_project("viewsession");
        let top = dir.join("top.sv").to_string_lossy().to_string();
        let sub = dir.join("sub.sv").to_string_lossy().to_string();
        a.open_file_tab(&top);
        a.center = Center::Source;
        a.open_file_tab(&sub);
        a.center = Center::Both;
        a.save_session();
        let s = session::Session::load(&dir).expect("the session was written");
        assert_eq!(s.view_modes.len(), 2);
        assert_eq!(
            s.view_modes.get(&top).map(String::as_str),
            Some("source"),
            "{:?}",
            s.view_modes
        );
        let mut b = App::blank();
        b.set_root(dir.clone());
        b.restore_session(&dir);
        assert_eq!(b.view_modes.get(&top), Some(&Center::Source));
        assert_eq!(b.view_modes.get(&sub), Some(&Center::Both));
        assert_eq!(
            b.center,
            Center::Both,
            "and the file that had focus came back showing what it was showing"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// `svboard dir/top.sv` opened the file and started in whatever the default middle view
    /// is, no matter how that file was left the last time it was on screen. The project's
    /// session knows — the same document Open Folder uses — so it is asked.
    #[test]
    fn a_design_named_on_the_command_line_returns_in_the_view_it_was_left_in() {
        let (mut a, dir) = labelled_leaf_project("startupview");
        let top = dir.join("top.sv").to_string_lossy().to_string();
        a.open_file_tab(&top);
        a.center = Center::Board;
        a.save_session();

        let mut b = App::blank();
        b.open_startup_arg(&top);
        assert!(
            b.loaded,
            "the design named on the command line loaded: {}",
            b.status
        );
        assert_eq!(b.project_root.as_deref(), Some(dir.as_path()));
        assert_eq!(
            b.center,
            Center::Board,
            "the board it was left on comes back; nobody should have to press Alt+B twice a day"
        );

        // and the other half of the promise: a file left in the code stays in the code
        let (mut c, dir2) = labelled_leaf_project("startupcode");
        let t2 = dir2.join("top.sv").to_string_lossy().to_string();
        c.open_file_tab(&t2);
        c.center = Center::Source;
        c.save_session();
        let mut d = App::blank();
        d.open_startup_arg(&t2);
        assert_eq!(d.center, Center::Source, "not the board it was never on");
        std::fs::remove_dir_all(&dir).ok();
        std::fs::remove_dir_all(&dir2).ok();
    }

    /// The rows a session restored are still in the panel once startup has finished. They
    /// were not: the command-line handling looped over `self.files` to load any further files,
    /// and opening a folder had just written the design's own source list into `self.files`, so
    /// the design was elaborated a second time and every engine-backed row went with the
    /// design it belonged to — a waveform panel that came up empty for no reason anyone could
    /// see, on a project that demonstrably had rows when it was closed.
    #[test]
    fn opening_a_folder_from_the_shell_keeps_the_rows_the_session_restored() {
        let dir = tree_project("cliwave");
        std::fs::create_dir_all(dir.join(".svboard")).unwrap();
        std::fs::copy("examples/python/counter.sv", dir.join("counter.sv")).unwrap();
        let f = dir.join("counter.sv").to_string_lossy().to_string();
        std::fs::write(
            dir.join(".svboard/session.json"),
            format!(
                r#"{{"design":["{f}"],"openFiles":["{f}"],"activeFile":"{f}","viewModes":{{"{f}":"board"}},"waveforms":[{{"name":"clk"}},{{"name":"q","base":"hex"}}]}}"#
            ),
        )
        .unwrap();
        let mut a = App::blank();
        a.open_cli_args(&["svboard".to_string(), dir.to_string_lossy().to_string()]);
        assert!(a.loaded, "the folder's design came up: {}", a.status);
        assert_eq!(
            a.watches
                .iter()
                .map(|w| w.name.clone())
                .collect::<Vec<_>>(),
            vec!["clk", "q"],
            "and the panel still holds the rows the session put in it"
        );
        assert_eq!(
            a.center,
            Center::Board,
            "in the view that file was left in, not the one the default would pick"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// `1`–`9` are the one-bit inputs of the scope on screen, in the order the board lists
    /// them, and nothing else: a bus is not a switch, an output is not a switch, and asking
    /// for a ninth switch when there are four must not panic.
    ///
    /// The test runs the workflow the two features exist for — bring the design out of reset
    /// with the Reset button, throw the enable with a number key, clock it — which is also the
    /// sequence `tools/screenshots.py` uses to stage a picture of a counting counter.
    #[test]
    fn the_number_keys_throw_the_switches_the_board_lists() {
        let mut a = App::blank();
        a.load_file("examples/python/counter.sv");
        assert!(a.loaded, "{}", a.status);
        let pin = |a: &App, name: &str| -> u64 {
            a.lay
                .ports
                .iter()
                .find(|p| p.name == name)
                .map(|p| a.sim.read(&p.loc).as_u64())
                .unwrap_or(u64::MAX)
        };
        let bus = |a: &App, name: &str| -> u64 { pin(a, name) };

        // counter8 declares clk, nrst, en, load and an 8-bit load_val. The digits take the
        // one-bit inputs in that order, so 2 is the active-low reset and 3 the enable.
        let pins = a.sim.reset_pins();
        assert_eq!(
            pins.iter()
                .map(|p| (p.name.clone(), p.active_low))
                .collect::<Vec<_>>(),
            vec![("nrst".to_string(), true)],
            "the reset button and the number keys are talking about the same pin"
        );
        a.apply_reset(ResetAct::Pulse);
        assert_eq!(bus(&a, "q"), 0, "the counter came out of reset at 0");

        assert!(a.switch_input(2), "the third switch exists");
        assert_eq!(pin(&a, "en"), 1, "and it is the enable the port list says it is");
        a.step_cycle();
        a.step_cycle();
        assert_eq!(bus(&a, "q"), 2, "two clocks with en high: 0, 1, 2");
        assert!(a.switch_input(3));
        assert_eq!(pin(&a, "load"), 1);
        assert!(!a.switch_input(8), "there is no ninth switch here");
    }

    /// A folder argument becomes the workspace, session and all: design, tabs, per-file
    /// views. The session restore is the same one the Open Folder dialog runs, so there is
    /// one behaviour, not a command-line approximation of it.
    #[test]
    fn a_folder_named_on_the_command_line_adopts_the_workspace_and_its_session() {
        let (mut a, dir) = labelled_leaf_project("startupfolder");
        let top = dir.join("top.sv").to_string_lossy().to_string();
        a.open_file_tab(&top);
        a.load_file(&top);
        a.center = Center::Both;
        a.save_session();

        // Opening a folder also records it in Open Recent, which is a list belonging to the
        // person using svboard — so for the duration of this test the config directory that
        // holds it points at a temp folder of the test's own.
        let _guard = TempConfigDir::new();

        let mut b = App::blank();
        b.open_startup_arg(&dir.to_string_lossy());
        assert_eq!(b.project_root.as_deref(), Some(dir.as_path()));
        assert!(
            b.loaded,
            "the design the session remembered came back: {}",
            b.status
        );
        assert!(
            b.open_files.iter().any(|f| f == &top),
            "the tabs came back too: {:?}",
            b.open_files
        );
        assert_eq!(b.center, Center::Both, "and the split it was left in");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A one-module project in a temp folder of its own. The module name is the tag a test reads
    /// back off the elaboration, so "which design is on screen" is a question with an answer.
    fn one_module_project(tag: &str, module: &str) -> (std::path::PathBuf, String) {
        let dir = tree_project(tag);
        let file = dir.join(format!("{module}.sv"));
        std::fs::write(
            &file,
            format!(
                "module {module}(input clk, output reg q);\n\
                 \x20 always @(posedge clk) q <= ~q;\n\
                 endmodule\n"
            ),
        )
        .unwrap();
        let path = file.to_string_lossy().to_string();
        (dir, path)
    }

    /// A project with its design loaded, one tab open, a waveform row and a session on disk:
    /// what a folder looks like at the end of a working session.
    fn project_with_session(tag: &str, module: &str) -> (App, std::path::PathBuf, String) {
        let (dir, path) = one_module_project(tag, module);
        let mut a = App::blank();
        a.set_root(dir.clone());
        a.open_file_tab(&path);
        a.load_file(&path);
        assert!(a.loaded, "the design elaborates: {}", a.status);
        if let Some(loc) = a.loc_by_name("q") {
            a.add_watch(loc, "q".into());
        }
        a.save_session();
        (a, dir, path)
    }

    /// The module the elaboration took as top, which is how a test tells one project's design
    /// from another's.
    fn top_module(a: &App) -> String {
        a.sim
            .scopes
            .get(a.sim.top)
            .map(|s| s.module.clone())
            .unwrap_or_default()
    }

    /// A session names a whole design (a filelist, or several sources) and, separately, which of
    /// its files was up in the editor. Restoring must take the design from the session: if opening
    /// the remembered *tab* re-loads just that one file, the hierarchy the session named is gone,
    /// the top becomes whatever that one file holds, and the waveform rows resolved against it.
    #[test]
    fn a_restored_session_keeps_the_design_it_named_rather_than_the_active_tab_s_file() {
        let dir = tree_project("designrestore");
        let top = dir.join("top.sv");
        let part = dir.join("part.sv");
        std::fs::write(
            &top,
            "module alpha(input clk, input [3:0] d, output reg [3:0] q);\n\
             \x20 part u(.clk(clk), .d(d), .q(q));\n\
             endmodule\n",
        )
        .unwrap();
        std::fs::write(
            &part,
            "module part(input clk, input [3:0] d, output reg [3:0] q);\n\
             \x20 always @(posedge clk) q <= q + d;\n\
             endmodule\n",
        )
        .unwrap();
        let (top, part) = (
            top.to_string_lossy().to_string(),
            part.to_string_lossy().to_string(),
        );
        let mut a = App::blank();
        a.set_root(dir.clone());
        assert!(
            a.load_files(&[top.clone(), part.clone()], &top),
            "the two-file design elaborates: {}",
            a.status
        );
        a.open_file_tab(&top);
        a.open_file_tab(&part);
        a.active_tab = Some(part.clone());
        // the name the panel itself writes: `<scope path>.<signal>`, the scope path of the
        // instance the signal lives in
        let row = {
            let sc = a
                .sim
                .scopes
                .iter()
                .find(|x| x.module == "part")
                .expect("the child scope exists");
            format!("{}.q", sc.path)
        };
        let loc = a.loc_by_name(&row).expect("the row resolves by that name");
        a.add_watch(loc, row.clone());
        assert_eq!(a.watches.len(), 1, "the row is on the panel");
        a.save_session();

        let mut b = App::blank();
        b.open_folder(dir.clone());
        // the frame loop runs this whenever the active tab changes — and a restore changes it
        b.auto_load_active_tab();
        assert_eq!(
            b.files.len(),
            2,
            "the design the session named is still the whole design: {:?}",
            b.files
        );
        assert_eq!(
            top_module(&b),
            "alpha",
            "the design the session named comes back, not just the file that was on screen"
        );
        assert_eq!(
            b.watches
                .iter()
                .map(|w| w.name.clone())
                .collect::<Vec<_>>(),
            vec![row],
            "and the waveform row comes back resolved against that design"
        );
    }

    /// The rule behind that restore bug, stated once: a tab which is one of the sources of the
    /// design on screen is a piece of that design, not a different design. Switching to it must
    /// not re-elaborate the design from that file alone. A tab for a source that is *not* part of
    /// the design still switches designs, which is what the feature is for.
    #[test]
    fn a_tab_that_is_part_of_the_design_on_screen_does_not_become_the_whole_design() {
        let dir = tree_project("membertab");
        let top = dir.join("top.sv");
        let part = dir.join("part.sv");
        let solo = dir.join("solo.sv");
        std::fs::write(
            &top,
            "module alpha(input clk, input [3:0] d, output reg [3:0] q);\n\
             \x20 part u(.clk(clk), .d(d), .q(q));\n\
             endmodule\n",
        )
        .unwrap();
        std::fs::write(
            &part,
            "module part(input clk, input [3:0] d, output reg [3:0] q);\n\
             \x20 always @(posedge clk) q <= q + d;\n\
             endmodule\n",
        )
        .unwrap();
        std::fs::write(
            &solo,
            "module solo(input clk, output reg q); always @(posedge clk) q <= ~q; endmodule\n",
        )
        .unwrap();
        let (top, part, solo) = (
            top.to_string_lossy().to_string(),
            part.to_string_lossy().to_string(),
            solo.to_string_lossy().to_string(),
        );
        let mut a = App::blank();
        a.set_root(dir.clone());
        assert!(
            a.load_files(&[top.clone(), part.clone()], &top),
            "{}",
            a.status
        );
        a.open_file_tab(&part);
        a.last_tab = None; // the frame loop compares this to decide whether to auto-load
        a.auto_load_active_tab();
        assert_eq!(top_module(&a), "alpha", "the board is still the hierarchy");
        assert_eq!(a.files.len(), 2, "and both sources are still in the design");

        // a source that belongs to no design on screen still becomes the design
        a.open_file_tab(&solo);
        a.auto_load_active_tab();
        assert_eq!(top_module(&a), "solo", "as advertised: {}", a.status);
        assert_eq!(a.files.len(), 1);
    }

    /// The bug: the Open Folder dialog moved the root and left everything else alone, so the
    /// previous project's tabs stayed open, its design stayed on the board, and the folder a
    /// person had just opened — an svboard project with a session of its own — never got restored.
    #[test]
    fn the_open_folder_dialog_switches_the_workspace_instead_of_only_moving_the_root() {
        let _guard = TempConfigDir::new();
        let (mut a, dir_a, tab_a) = project_with_session("switch_a", "alpha");
        let (_b, dir_b, tab_b) = project_with_session("switch_b", "beta");
        assert_eq!(top_module(&a), "alpha");
        assert!(a.open_files.iter().any(|f| f == &tab_a));

        // the exact path the File ▸ Open Folder… dialog result takes
        a.apply_dialog(
            dialogs::Kind::Folder,
            dialogs::Outcome::Picked(dir_b.clone()),
        );

        assert_eq!(a.project_root.as_deref(), Some(dir_b.as_path()));
        assert_eq!(top_module(&a), "beta", "the folder's own design came back");
        assert!(
            a.open_files.iter().any(|f| f == &tab_b),
            "and the tabs it was left with: {:?}",
            a.open_files
        );
        assert!(
            !a.open_files.iter().any(|f| f == &tab_a),
            "the tabs of the project that was left are closed: {:?}",
            a.open_files
        );

        // the folder being left kept its own session — the state that was on screen when the
        // switch was asked for, which is what brings alpha back on the way home
        let kept = session::Session::load(&dir_a).expect("the project being left has a session");
        assert_eq!(
            kept.open_files,
            vec![tab_a.clone()],
            "and it stores the tabs alpha was left with, not beta's"
        );
        assert_eq!(kept.design, vec![tab_a]);
    }

    /// The same switch from the other direction: reopening the folder a session was saved in
    /// restores that folder's tabs, and never stacks them onto whatever was open before.
    #[test]
    fn switching_project_folders_closes_the_old_tabs_and_opens_the_ones_the_project_remembered() {
        let (mut a, dir_a, tab_a) = project_with_session("back_a", "gamma");
        let (_, dir_b, tab_b) = project_with_session("back_b", "delta");
        a.open_folder(dir_b.clone());
        assert_eq!(
            a.open_files,
            vec![tab_b.clone()],
            "one tab, the one project B was left with"
        );
        assert!(!a.open_files.contains(&tab_a));
        assert_eq!(top_module(&a), "delta");
        assert_eq!(
            a.watches.iter().map(|w| w.name.clone()).collect::<Vec<_>>(),
            vec!["q".to_string()],
            "the waveform rows belong to the design now on screen"
        );

        // and back the other way: B's tabs close, A's come back
        a.open_folder(dir_a.clone());
        assert_eq!(a.open_files, vec![tab_a]);
        assert_eq!(top_module(&a), "gamma");
    }

    /// A folder with no session document is still a workspace switch: the previous project's
    /// board, rows and shells do not stay on screen under a new file tree.
    #[test]
    fn a_folder_with_no_saved_session_opens_empty_instead_of_borrowing_the_last_project() {
        let (mut a, _dir_a, _tab_a) = project_with_session("bare_a", "epsilon");
        let bare = tree_project("bare_z"); // a folder svboard has never seen
        a.open_folder(bare.clone());
        assert_eq!(a.project_root.as_deref(), Some(bare.as_path()));
        assert!(!a.loaded, "no design: the folder has none of its own");
        assert!(a.lay.boxes.is_empty(), "and no board left over from epsilon");
        assert!(a.open_files.is_empty(), "no tabs either: {:?}", a.open_files);
        assert!(a.watches.is_empty(), "nor the rows of the old project");
        assert!(a.term.tabs.is_empty(), "nor its shells");
        assert!(
            a.status.contains("no saved session"),
            "and the window says why it is empty: {}",
            a.status
        );
    }

    /// Unsaved edits are not silently dropped by a workspace switch. The gate is the one the tab
    /// menu's Close All already uses: name the count first, and the same request again — with the
    /// same files still dirty — is the acknowledgement to discard them.
    #[test]
    fn switching_projects_asks_before_discarding_unsaved_edits() {
        let (mut a, dir_a, tab_a) = project_with_session("dirty_a", "zeta");
        a.src_cache.insert(tab_a.clone(), "edited but not saved".into());
        a.dirty.insert(tab_a.clone());
        let (_, dir_b, tab_b) = project_with_session("dirty_b", "eta");

        a.open_folder(dir_b.clone());
        assert_eq!(
            a.project_root.as_deref(),
            Some(dir_a.as_path()),
            "the first request does not leave the project"
        );
        assert_eq!(top_module(&a), "zeta", "and nothing is thrown away yet");
        assert!(
            a.status.contains("unsaved changes"),
            "the status says what is in the way: {}",
            a.status
        );

        // same folder, same files dirty: that repetition is the acknowledgement
        a.open_folder(dir_b.clone());
        assert_eq!(a.project_root.as_deref(), Some(dir_b.as_path()));
        assert_eq!(top_module(&a), "eta");
        assert_eq!(a.open_files, vec![tab_b]);
        assert!(a.dirty.is_empty(), "the discarded edits are not left flagged");
        assert!(!a.open_files.contains(&tab_a));
    }

    /// Saving one file of several re-arms the warning rather than letting the rest go on the
    /// strength of an acknowledgement given before the save.
    #[test]
    fn saving_one_of_several_dirty_files_asks_again_before_the_switch() {
        let dir = tree_project("rearm_a");
        let one = dir.join("one.sv").to_string_lossy().to_string();
        let two = dir.join("two.sv").to_string_lossy().to_string();
        let mut a = App::blank();
        a.set_root(dir.clone());
        for f in [&one, &two] {
            std::fs::write(
                f,
                "module m(input clk, output reg q); always @(posedge clk) q <= ~q; endmodule\n",
            )
            .unwrap();
            a.open_file_tab(f);
            a.dirty.insert(f.clone());
        }
        let confirmed = a.confirm_switch.clone();
        let d0 = {
            let mut d: Vec<String> = a.dirty.iter().cloned().collect();
            d.sort();
            d
        };
        assert_eq!(
            workspace_switch(Some(dir.as_path()), dir.as_path(), &d0, confirmed.as_ref()),
            Switch::Same,
            "the folder that is already the project is not a switch at all"
        );
        let other = tree_project("rearm_b");
        assert_eq!(
            workspace_switch(Some(dir.as_path()), &other, &d0, None),
            Switch::Blocked(2)
        );
        // one file saved: the dirty set the warning was given for no longer matches
        let after: Vec<String> = vec![two.clone()];
        assert_eq!(
            workspace_switch(
                Some(dir.as_path()),
                &other,
                &after,
                Some(&(other.clone(), d0))
            ),
            Switch::Blocked(1),
            "a saved file re-arms the warning: the acknowledgement was given for a different set"
        );
        assert_eq!(
            workspace_switch(
                Some(dir.as_path()),
                &other,
                &after,
                Some(&(other.clone(), after.clone()))
            ),
            Switch::Go,
            "same folder, same files still dirty: that is the acknowledgement"
        );
    }

    /// Points `$XDG_CONFIG_HOME` at a throwaway directory until the test ends, so a test can
    /// take the path that records a folder in Open Recent without editing the list of folders
    /// a person actually works in.
    struct TempConfigDir {
        dir: PathBuf,
        prev: Option<std::ffi::OsString>,
    }

    impl TempConfigDir {
        fn new() -> Self {
            let prev = std::env::var_os("XDG_CONFIG_HOME");
            let dir = std::env::temp_dir().join(format!(
                "svboard-cfg-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_nanos()
            ));
            std::fs::create_dir_all(&dir).ok();
            // SAFETY: svboard's own tests never read the real config directory — `App::blank`
            // does not touch it — so the only things reading this variable while the guard is
            // alive are the assertions of the test that opened it.
            unsafe { std::env::set_var("XDG_CONFIG_HOME", &dir) };
            TempConfigDir { dir, prev }
        }
    }

    impl Drop for TempConfigDir {
        fn drop(&mut self) {
            match &self.prev {
                // SAFETY: as above — restoring what was there before this test began.
                Some(v) => unsafe { std::env::set_var("XDG_CONFIG_HOME", v) },
                None => unsafe { std::env::remove_var("XDG_CONFIG_HOME") },
            }
            std::fs::remove_dir_all(&self.dir).ok();
        }
    }

    /// The claim, checked where it is made: open a file from the tree while the circuit
    /// board has the middle to itself, and the board still has it afterwards — no tab strip,
    /// no editor, nothing but the render.
    #[test]
    fn the_board_owns_the_middle_after_opening_another_file() {
        let (mut a, dir, _ps) = design_with_a_buffer("viewpaint");
        let other = dir.join("notes.txt");
        std::fs::write(&other, "a note\n").unwrap();
        let ctx = Context::default();
        let run = |a: &mut App| -> egui::FullOutput {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 700.0))),
                    ..Default::default()
                },
                |ui| a.center_view(ui, &ctx),
            );
            out.textures_delta.clear();
            out
        };
        a.center = Center::Board;
        let _ = run(&mut a);
        assert!(
            a.avail.x > 950.0,
            "unsplit, the canvas is the whole centre: {:?}",
            a.avail
        );
        a.open_file_tab(&other.to_string_lossy());
        let out = run(&mut a);
        assert!(
            a.avail.x > 950.0,
            "and still is after the file switch: {:?}",
            a.avail
        );
        let txt = words(&out);
        assert!(
            !txt.iter().any(|w| w.contains("notes.txt")),
            "the editor did not come between you and the board: {txt:?}"
        );
        // and each file keeps its own: a split put on the note file comes back when you go
        // to it, while the design file you left on the board still takes the whole middle
        a.center = Center::Both;
        a.board_right = true;
        let _ = run(&mut a);
        assert!(
            a.avail.x > 200.0 && a.avail.x < 950.0,
            "the note file is in a split: {:?}",
            a.avail
        );
        a.open_file_tab(_ps.as_str());
        let _ = run(&mut a);
        assert!(
            a.avail.x > 950.0,
            "the design file was left on the board, so the board has the middle again: {:?}",
            a.avail
        );
        a.open_file_tab(&other.to_string_lossy());
        let out = run(&mut a);
        assert!(
            a.avail.x > 200.0 && a.avail.x < 950.0,
            "and the note file comes back to its split: {:?}",
            a.avail
        );
        let txt = words(&out);
        assert!(
            txt.iter().any(|w| w.contains("notes.txt")),
            "with its editors painted beside it: {txt:?}"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_split_view_gives_the_board_its_half_of_the_centre() {
        let (mut a, dir, ps) = design_with_a_buffer("splitview");
        let ctx = Context::default();
        let run = |a: &mut App| -> egui::FullOutput {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 700.0))),
                    ..Default::default()
                },
                |ui| a.center_view(ui, &ctx),
            );
            out.textures_delta.clear();
            out
        };
        // the board alone takes the whole middle
        a.center = Center::Board;
        let out = run(&mut a);
        assert!(!out.shapes.is_empty(), "the board draws");
        assert!(
            a.avail.x > 950.0,
            "unsplit, the canvas is the whole centre: {:?}",
            a.avail
        );
        // split: the tab strip and the board are both there, sharing the space
        a.center = Center::Both;
        a.board_right = true;
        let out = run(&mut a);
        let txt = words(&out);
        assert!(
            txt.iter().any(|w| w.contains("cnt.sv")),
            "the editor is on screen next to the board: {txt:?}"
        );
        assert!(
            a.avail.x > 200.0 && a.avail.x < 950.0,
            "the board was handed a half, not the whole centre: {:?}",
            a.avail
        );
        assert!(!out.shapes.is_empty(), "and it still draws");
        // the board at the bottom instead: the width is the editors' again
        a.board_right = false;
        let out = run(&mut a);
        assert!(
            a.avail.y > 150.0 && a.avail.y < 650.0,
            "the board took a slice off the bottom: {:?}",
            a.avail
        );
        assert!(a.avail.x > 950.0, "across the full width: {:?}", a.avail);
        assert!(!out.shapes.is_empty());
        std::fs::remove_dir_all(&dir).ok();
    }

    // --- Board diagnostics overlay: copy what it says ---------------------

    /// An `App` whose front end reported everything the overlay can show at once:
    /// a load that failed, two syntax problems in a file that did parse, and two
    /// elaboration notes about one that did not.
    fn design_with_problems() -> App {
        let mut a = App::blank();
        a.load_error = Some(("broken.sv".into(), "expected ';' near 'endmodule'".into()));
        a.load_diags = vec![
            (
                "dut.sv".into(),
                diag::Diag {
                    line: 3,
                    msg: "expected ';'".into(),
                },
            ),
            (
                "dut.sv".into(),
                diag::Diag {
                    line: 9,
                    msg: "expected 'endmodule'".into(),
                },
            ),
        ];
        a.sim
            .warnings
            .push("port 'a' is 2 bits, the driver is 3: truncated".into());
        a.sim
            .warnings
            .push("cannot evaluate 'mem[9]': index out of range".into());
        a
    }

    fn copied(out: &egui::FullOutput) -> Vec<String> {
        out.platform_output
            .commands
            .iter()
            .filter_map(|c| match c {
                egui::OutputCommand::CopyText(t) => Some(t.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_long_note_wraps_inside_the_notes_window_instead_of_pushing_it_wide() {
        let mut a = App::blank();
        a.warnings_open = true;
        a.sim.warnings.push(
            "a very long elaboration note that goes on and on and on for quite a \
             while, long enough to be more than a comfortable line of text"
                .into(),
        );
        let ctx = Context::default();
        let wide = Rect::from_min_size(Pos2::ZERO, Vec2::new(1400.0, 900.0));
        let mut run = |events: Vec<egui::Event>| {
            let input = egui::RawInput {
                screen_rect: Some(wide),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |_ui| a.notes_window(&ctx));
            out.textures_delta.clear();
            out
        };
        // egui tessellates its fonts on the first pass
        run(vec![]);
        let out = run(vec![]);
        let drawn = out.shapes.iter().fold(Rect::NOTHING, |acc, s| {
            acc.union(s.shape.visual_bounding_rect())
        });
        assert!(
            drawn.width() < wide.width() * 0.5,
            "the window opens to a readable width ({}), not to the screen",
            drawn.width()
        );
        let rows = out.shapes.iter().find_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.text().starts_with("a very long elaboration") => {
                Some(t.galley.rows.len())
            }
            _ => None,
        });
        assert!(
            matches!(rows, Some(n) if n > 1),
            "the long note is wrapped inside the window, not painted off its edge: {rows:?}"
        );
    }

    #[test]
    fn every_row_of_the_board_notice_is_copyable_in_full_not_as_painted() {
        let a = design_with_problems();
        let ctx = Context::default();
        // a Context has no fonts until it has run one pass, and laying a row out
        // needs them
        let mut warm = ctx.run_ui(egui::RawInput::default(), |_| {});
        warm.textures_delta.clear();
        let painter = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Middle,
            egui::Id::unique("notice-copy"),
        ));
        let (panel, rows) = a.diag_notice(
            &painter,
            Rect::from_min_size(Pos2::ZERO, Vec2::new(420.0, 320.0)),
        );
        assert!(panel.is_positive(), "a design with problems gets a panel");
        let i = rows
            .iter()
            .position(|r| r.jump == Some(NoticeJump::Notes))
            .expect("a row for the notes");
        // what the board paints for that row is only a count…
        assert!(
            rows[i].gal.text().contains("2 elaboration note(s)"),
            "{}",
            rows[i].gal.text()
        );
        // …and what copying it gives is the notes themselves, whole.
        let one = notice_clip(&rows, i);
        assert!(
            one.contains("port 'a' is 2 bits") && one.contains("mem[9]"),
            "{one}"
        );
        assert_eq!(one.lines().count(), 2, "one note per line, nothing else");
        // the whole panel at once, rows that lead nowhere included
        let all = notice_clip_all(&rows);
        for want in [
            "did not elaborate",
            "dut.sv:3",
            "dut.sv:9",
            "mem[9]",
            "still belongs to no design",
        ] {
            assert!(all.contains(want), "{want} missing from:\n{all}");
        }
        assert_eq!(
            all.lines().count(),
            rows.len() + 1,
            "one line per row, the count row expanding into both notes"
        );
        // a panel too narrow for a line shortens what it paints, never what it copies
        let (_, narrow) = a.diag_notice(
            &painter,
            Rect::from_min_size(Pos2::ZERO, Vec2::new(150.0, 320.0)),
        );
        let j = narrow.iter().position(|r| r.jump.is_none()).unwrap();
        assert!(
            narrow[j].gal.text().contains('\u{2026}'),
            "the narrow panel elides: {}",
            narrow[j].gal.text()
        );
        assert!(
            !notice_clip(&narrow, j).contains('\u{2026}'),
            "the clipboard does not"
        );
    }

    #[test]
    fn right_clicking_a_row_of_the_board_notice_copies_it() {
        let mut a = design_with_problems();
        let ctx = Context::default();
        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(760.0, 520.0));
        // where the rows ended up, so the clicks below land on them: the same
        // rows the frame paints, read back out of it
        let centers: std::cell::RefCell<Vec<Pos2>> = Default::default();
        let mut run = |events: Vec<egui::Event>| {
            let input = egui::RawInput {
                screen_rect: Some(screen),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                let (_resp, painter) = ui.allocate_painter(screen.size(), Sense::click_and_drag());
                let nl = a.notice_alloc(ui, &painter, screen);
                *centers.borrow_mut() = nl.rows.iter().map(|r| r.rect.center()).collect();
                a.notice_layer(nl, &painter, &ctx);
            });
            out.textures_delta.clear();
            out
        };
        run(vec![]);
        assert_eq!(
            centers.borrow().len(),
            6,
            "one rect per line, even the ones with nothing to open"
        );
        let spots = |out: &egui::FullOutput| -> Vec<(String, Pos2, f32, f32)> {
            out.shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Text(t) => Some((
                        t.galley.text().to_string(),
                        t.pos,
                        t.galley.rect.width(),
                        t.galley.rect.height(),
                    )),
                    _ => None,
                })
                .collect()
        };
        let m = egui::Modifiers::default();
        let right_click = |p: Pos2| -> Vec<egui::Event> {
            vec![
                egui::Event::PointerMoved(p),
                egui::Event::PointerButton {
                    pos: p,
                    button: egui::PointerButton::Secondary,
                    pressed: true,
                    modifiers: m,
                },
                egui::Event::PointerButton {
                    pos: p,
                    button: egui::PointerButton::Secondary,
                    pressed: false,
                    modifiers: m,
                },
            ]
        };
        let left = |p: Pos2| -> Vec<egui::Event> {
            vec![
                egui::Event::PointerMoved(p),
                egui::Event::PointerButton {
                    pos: p,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: m,
                },
                egui::Event::PointerButton {
                    pos: p,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: m,
                },
            ]
        };
        let item = |out: &egui::FullOutput, what: &str| -> Pos2 {
            spots(out)
                .into_iter()
                .find(|(t, ..)| t == what)
                .map(|(_, pos, w, h)| pos + Vec2::new(w * 0.5, h * 0.5))
                .unwrap_or_else(|| panic!("{what} is not in the menu: {:?}", words_of(out)))
        };
        fn words_of(out: &egui::FullOutput) -> Vec<String> {
            out.shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Text(t) => Some(t.galley.text().to_string()),
                    _ => None,
                })
                .collect()
        }

        // the notes row: it only counts, but it is the one worth copying
        let notes_row = *centers.borrow().last().unwrap();
        run(right_click(notes_row));
        let menu = run(vec![]);
        for want in ["copy this line", "copy all 6 line(s)"] {
            assert!(
                words_of(&menu).iter().any(|s| s == want),
                "{want} missing from the menu: {:?}",
                words_of(&menu)
            );
        }
        let got = copied(&run(vec![egui::Event::PointerMoved(item(
            &menu,
            "copy this line",
        ))]));
        assert!(got.is_empty(), "hovering the menu must not copy anything");
        let got = copied(&run(left(item(&menu, "copy this line"))));
        assert_eq!(got.len(), 1, "one line, one copy");
        assert_eq!(
            got[0],
            "port 'a' is 2 bits, the driver is 3: truncated\n\
             cannot evaluate 'mem[9]': index out of range",
            "the row that counts notes copies the notes"
        );

        // a row that is only an explanation still copies (second row: whose board)
        let whose_board = centers.borrow()[1];
        run(right_click(whose_board));
        let menu = run(vec![]);
        let got = copied(&run(left(item(&menu, "copy this line"))));
        assert_eq!(
            got[0], "the board on screen still belongs to no design",
            "a row with nothing to open still has text to copy"
        );

        // and the whole panel, in one go, elisions left out
        let headline = centers.borrow()[0];
        run(right_click(headline));
        let menu = run(vec![]);
        let all = copied(&run(left(item(&menu, "copy all 6 line(s)"))));
        assert_eq!(all.len(), 1, "one copy for the whole panel");
        let all = &all[0];
        assert_eq!(all.lines().count(), 7, "{all}");
        assert!(all.contains("dut.sv:9"), "{all}");
    }

    #[test]
    fn the_notes_window_shows_each_note_whole_and_copies_the_lot() {
        let mut a = design_with_problems();
        a.warnings_open = true;
        let ctx = Context::default();
        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(700.0, 500.0));
        let mut run = |events: Vec<egui::Event>| {
            let input = egui::RawInput {
                screen_rect: Some(screen),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |_ui| a.notes_window(&ctx));
            out.textures_delta.clear();
            out
        };
        // egui tessellates its fonts on the first pass, so the first frame has
        // no text in it: run one, and read the next.
        run(vec![]);
        let first = run(vec![]);
        let galleys: Vec<(String, Pos2, f32)> = first
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => {
                    Some((t.galley.text().to_string(), t.pos, t.galley.rect.width()))
                }
                _ => None,
            })
            .collect();
        // the whole note, not a shortened one: a window has room the panel does not
        let note = galleys
            .iter()
            .find(|(t, ..)| t.starts_with("port 'a' is 2 bits"))
            .expect("the first note, in full");
        assert_eq!(note.0, "port 'a' is 2 bits, the driver is 3: truncated");
        let button = galleys
            .iter()
            .find(|(t, ..)| t == "copy all 2")
            .map(|(_, pos, w)| *pos + Vec2::new(w * 0.5, 8.0))
            .expect("a button to copy the whole list");
        let m = egui::Modifiers::default();
        let got = copied(&run(vec![
            egui::Event::PointerMoved(button),
            egui::Event::PointerButton {
                pos: button,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: m,
            },
            egui::Event::PointerButton {
                pos: button,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: m,
            },
        ]));
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].lines().count(), 2, "every note, one per line");

        // the other way in: drag over a note and press the copy shortcut, as a
        // person would — the text is a selectable label, not a painted line
        let (text, pos, w) = galleys
            .into_iter()
            .find(|(t, ..)| t.starts_with("cannot evaluate"))
            .expect("the second note");
        let y = pos.y + 6.0;
        let drag = vec![
            egui::Event::PointerMoved(Pos2::new(pos.x + 2.0, y)),
            egui::Event::PointerButton {
                pos: Pos2::new(pos.x + 2.0, y),
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: m,
            },
            egui::Event::PointerMoved(Pos2::new(pos.x + w - 2.0, y)),
            egui::Event::PointerButton {
                pos: Pos2::new(pos.x + w - 2.0, y),
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: m,
            },
        ];
        run(drag);
        let got = copied(&run(vec![egui::Event::Copy]));
        assert!(
            got.iter().any(|s| s.contains("index out of range")),
            "drag-selecting the note and copying gives {text:?}: {got:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// Waveform panel: the watch list, and what the panel actually draws.
// ---------------------------------------------------------------------------
#[cfg(test)]
mod wave_panel_tests {
    use super::*;

    const COUNTER: &str = "module top(input clk, input en);\
         wire floating;\
         assign floating = 1'bz;\
         wire unk;\
         assign unk = 1'bx;\
         reg [7:0] q;\
         always @(posedge clk) q <= q + 8'd1;\
         endmodule";

    const NESTED: &str = "module sub(input clk, input [3:0] d, output reg [3:0] q); \
         always @(posedge clk) q <= d ^ 4'h1; \
         endmodule \
         module top(input clk, input [3:0] d); \
         wire [3:0] internal; \
         sub u_sub(.clk(clk), .d(d), .q(internal)); \
         endmodule";

    /// An `App` with a design elaborated and no files behind it, the same way
    /// the clock-stepping tests build one.
    fn app_for(src: &str, top: &str) -> App {
        let design = parser::Parser::new(lexer::tokenize(src), "wave.sv").parse_design();
        let mut app = App::blank();
        app.sim = Sim::new(design);
        app.sim.build(top);
        app.loaded = true;
        app.cur_key = Some("wave".into());
        app.rate_mhz = 100.0; // a 10 ns clock period
        app
    }

    fn loaded() -> App {
        app_for(COUNTER, "top")
    }

    fn loc_of(app: &App, name: &str) -> Loc {
        let sid = app.sim.scopes[app.sim.top]
            .signals
            .get(name)
            .copied()
            .unwrap_or_else(|| panic!("no signal {name} in top"));
        Loc {
            sig: sid,
            path: vec![],
            lo: 0,
            w: app.sim.sigs[sid].w,
        }
    }

    /// A counter with a low-asserted asynchronous reset: the shape that most often looks
    /// like a broken reset, because nothing is driving the pin.
    const RST_LOW: &str = "module top(input clk, input nrst, input up, output reg [3:0] count); \
         always @(posedge clk or negedge nrst) begin if (!nrst) count <= 4'b0000; \
         else if (up) count <= count + 1; else count <= count - 1; end endmodule";
    const RST_HIGH: &str = "module top(input clk, input rst, input up, output reg [3:0] count); \
         always @(posedge clk or posedge rst) begin if (rst) count <= 4'b0000; \
         else if (up) count <= count + 1; else count <= count - 1; end endmodule";
    const NO_RST: &str = "module top(input clk, input en, output reg [3:0] q); \
         always @(posedge clk) if (en) q <= q + 1; endmodule";

    fn bits_of(app: &App, name: &str) -> String {
        app.sim
            .read(&loc_of(app, name))
            .bits
            .iter()
            .rev()
            .map(|b| b.as_char())
            .collect()
    }

    /// The Reset button's menu, painted on its own into a headless frame. One frame only
    /// sees the clicks of the frame before it, so the harness keeps its context between
    /// calls the way the Explorer harness does.
    struct Menu<'a> {
        app: &'a mut App,
        ctx: Context,
        /// What the menu was last asked to do. The menu only decides; the toolbar applies
        /// the act, so a test that clicks has to look here rather than at the design.
        act: Option<ResetAct>,
    }

    impl Menu<'_> {
        fn new(app: &mut App) -> Menu<'_> {
            Menu {
                app,
                ctx: Context::default(),
                act: None,
            }
        }

        fn run(&mut self, events: Vec<egui::Event>) -> egui::FullOutput {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(560.0, 460.0))),
                events,
                ..Default::default()
            };
            let Self { app, ctx, act } = self;
            let pins = app.sim.reset_pins();
            let th = app.th;
            let mut out = ctx.run_ui(input, |ui| {
                *act = app.reset_menu(ui, &pins, &th);
            });
            // egui wants its texture deltas applied or explicitly dropped; nothing here
            // rasterises glyphs into a texture, so there is nothing to apply
            out.textures_delta.clear();
            out
        }
    }

    fn spots_of(out: &egui::FullOutput) -> Vec<(String, Pos2, f32)> {
        out.shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some((
                    t.galley.text().to_string(),
                    t.pos,
                    t.galley.rect.width(),
                )),
                _ => None,
            })
            .collect()
    }

    /// The middle of a drawn string, so the entry it belongs to can be clicked.
    fn spot_in(out: &egui::FullOutput, what: &str) -> Option<Pos2> {
        spots_of(out)
            .into_iter()
            .find(|(t, ..)| t == what)
            .map(|(_, p, w)| p + Vec2::new(w * 0.5, 8.0))
    }

    fn click_at(pos: Pos2) -> Vec<egui::Event> {
        let m = egui::Modifiers::default();
        vec![
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: m,
            },
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: m,
            },
        ]
    }

    /// Point the app's settings at a scratch file: pressing a settings button in a test
    /// has no business rewriting the settings of the machine the test runs on.
    fn scratch_settings(app: &mut App, tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("svrstcfg_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        app.cfg.user_path = dir.join("settings.json");
        app.cfg.ws_path = None;
        dir
    }

    /// How wide the widest thing drawn in a frame reaches. A menu that grows to fit a
    /// long sentence covers the board it is opened over.
    fn widest(out: &egui::FullOutput) -> f32 {
        spots_of(out)
            .iter()
            .map(|(_, p, w)| p.x + w)
            .fold(0.0, f32::max)
    }

    #[test]
    fn a_reset_click_pulses_a_named_pin_and_plain_resets_when_there_is_none() {
        let pin = sim::ResetPin {
            name: "nrst".into(),
            sig: 0,
            active_low: true,
        };
        assert_eq!(reset_click(&[pin]), ResetAct::Pulse);
        assert_eq!(reset_click(&[]), ResetAct::Plain);
    }

    /// The whole point of the button: a register that starts unknown never stops being
    /// unknown unless something drives the reset line, which is exactly what a board does
    /// at power-up and what a bare design on the screen never does by itself.
    #[test]
    fn the_reset_button_drives_the_reset_pin_the_way_its_name_says() {
        let mut a = app_for(RST_LOW, "top");
        // back to the starting point first, which is also where the design is when it has
        // just been loaded and nobody has driven the pin yet
        a.reset_sim();
        a.step_cycle();
        assert_eq!(
            bits_of(&a, "count"),
            "xxxx",
            "with `nrst` undriven, no reset branch runs and the register stays unknown"
        );

        a.apply_reset(ResetAct::Pulse);
        assert_eq!(
            bits_of(&a, "count"),
            "0000",
            "the pin was driven low for the configured cycle and let go"
        );
        assert_eq!(bits_of(&a, "nrst"), "1", "an active-low pin is released high");
        assert!(
            a.status.contains("nrst low") && a.status.contains("released"),
            "the status says what was driven and for how long: {:?}",
            a.status
        );

        // and the cleared value is the one the counter counts on
        let up = loc_of(&a, "up").sig;
        a.sim.force_input(up, true);
        a.step_cycle();
        assert_eq!(bits_of(&a, "count"), "0001");
    }

    #[test]
    fn a_high_active_reset_is_the_pin_held_high() {
        let mut a = app_for(RST_HIGH, "top");
        a.apply_reset(ResetAct::Pulse);
        assert_eq!(bits_of(&a, "count"), "0000", "`rst` without an n is held high");
        assert_eq!(bits_of(&a, "rst"), "0", "and released back low");
        assert!(a.status.contains("rst high"), "{:?}", a.status);
    }

    /// The hold length is a setting, not a guess: a slow board or a synchronous reset
    /// needs more than one cycle, and the cycles it costs should be the ones it says.
    #[test]
    fn the_reset_hold_costs_the_cycles_settings_say_it_does() {
        let period = 10.0; // the 100 MHz clock `app_for` runs at
        let mut one = app_for(RST_LOW, "top");
        one.apply_reset(ResetAct::Pulse);
        assert!(
            (one.sim.time_ns() - period).abs() < 1e-9,
            "the default is one cycle: time {}",
            one.sim.time_ns()
        );

        let mut many = app_for(RST_LOW, "top");
        // the in-memory merge, not the settings file: a test has no business
        // rewriting the settings on the machine it runs on
        many.cfg.merged.reset_hold_cycles = 3;
        many.apply_reset(ResetAct::Pulse);
        assert!(
            (many.sim.time_ns() - 3.0 * period).abs() < 1e-9,
            "three configured cycles, three clock cycles of time: {}",
            many.sim.time_ns()
        );
        assert_eq!(bits_of(&many, "count"), "0000");
        assert!(many.status.contains("3 clock cycles"), "{:?}", many.status);
    }

    #[test]
    fn holding_a_design_in_reset_costs_no_clock_cycle() {
        let mut a = app_for(RST_LOW, "top");
        a.apply_reset(ResetAct::Assert);
        assert_eq!(bits_of(&a, "nrst"), "0", "held at the active level");
        assert_eq!(bits_of(&a, "count"), "0000");
        assert!(
            a.sim.time_ns().abs() < 1e-9,
            "holding a pin is not a clock cycle: {}",
            a.sim.time_ns()
        );
        for _ in 0..3 {
            a.step_cycle();
        }
        assert_eq!(
            bits_of(&a, "count"),
            "0000",
            "held in reset, the counter cannot count"
        );
        a.apply_reset(ResetAct::Release);
        assert_eq!(bits_of(&a, "nrst"), "1", "released, the design is free to run");
        let up = loc_of(&a, "up").sig;
        a.sim.force_input(up, true);
        a.step_cycle();
        assert_eq!(bits_of(&a, "count"), "0001");
    }

    /// The menu says which pin it found and which level holds the design still, so the
    /// guess the button made is on the record rather than hidden behind an icon.
    #[test]
    fn the_reset_menu_names_the_pin_and_the_level_it_is_held_at() {
        let mut a = app_for(RST_LOW, "top");
        let mut m = Menu::new(&mut a);
        let out = m.run(vec![]);
        let w = words(&out);
        assert!(
            w.iter().any(|t| t.contains("reset pins: nrst (active low)")),
            "the menu has to name the pin and its level: {w:?}"
        );
        for want in [
            "Reset + pulse",
            "Reset only",
            "Hold in reset",
            "Release reset",
            "hold the pulse for",
        ] {
            assert!(w.iter().any(|t| t == want), "{want} should be offered: {w:?}");
        }
        assert!(
            widest(&out) < 360.0,
            "a menu {} pt wide covers the board it opens over",
            widest(&out)
        );
    }

    #[test]
    fn a_menu_with_no_reset_pin_says_so_and_refuses_the_pin_actions() {
        let mut a = app_for(NO_RST, "top");
        a.status = "nothing happened".into();
        let mut m = Menu::new(&mut a);
        let out = m.run(vec![]);
        let w = words(&out);
        assert!(
            w.iter().any(|t| t.contains("no reset pin at the top level")),
            "{w:?}"
        );
        assert!(
            w.iter().any(|t| t.contains("rst_n")),
            "the menu should say what name would have been driven: {w:?}"
        );
        // the pin actions are drawn but disabled: clicking one must not invent a drive
        let pos = spot_in(&out, "Hold in reset").expect("the entry is drawn even disabled");
        m.run(click_at(pos));
        assert_eq!(
            m.app.status, "nothing happened",
            "a disabled entry does nothing"
        );
        // the same click on an entry that is offered does land, so the assertion above
        // says "disabled", not "my click never got through"
        let pos = spot_in(&out, "Reset only").expect("the plain reset is always offered");
        m.run(click_at(pos));
        assert_eq!(
            m.act,
            Some(ResetAct::Plain),
            "an enabled entry answers the click that a disabled one refused"
        );
        assert!(
            widest(&out) < 360.0,
            "the explanation is wrapped, not one long line: {} pt",
            widest(&out)
        );
    }

    /// The hold length is picked in the menu and kept in settings, which is what makes it
    /// survive a restart — and the pulse has to honour the number that was picked.
    #[test]
    fn the_menu_picks_how_long_the_pulse_is_held() {
        let mut a = app_for(RST_LOW, "top");
        let dir = scratch_settings(&mut a, "hold");
        assert_eq!(a.cfg.merged.reset_hold_cycles, 1, "the default is one cycle");
        let mut m = Menu::new(&mut a);
        let out = m.run(vec![]);
        let pos = spot_in(&out, "5").expect("five cycles is offered as a hold length");
        m.run(click_at(pos));
        assert_eq!(m.app.cfg.merged.reset_hold_cycles, 5, "the pick is kept");
        m.app.apply_reset(ResetAct::Pulse);
        assert!(
            m.app.status.contains("5 clock cycles"),
            "the pulse honours the picked length: {:?}",
            m.app.status
        );
        let written: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join("settings.json")).unwrap())
                .unwrap();
        assert_eq!(
            written["sim.resetHoldCycles"],
            serde_json::json!(5),
            "the choice is in the settings file, so it comes back next run"
        );
    }

    #[test]
    fn a_design_without_a_reset_pin_says_so_rather_than_inventing_one() {
        let mut a = app_for(NO_RST, "top");
        a.apply_reset(ResetAct::Pulse);
        assert!(
            a.status.contains("no reset pin"),
            "the button has to say it found nothing to drive: {:?}",
            a.status
        );
        a.apply_reset(ResetAct::Assert);
        assert!(a.status.contains("no reset pin"), "{:?}", a.status);
        // a plain reset is still a plain reset
        a.apply_reset(ResetAct::Plain);
        assert!(a.status.contains("design reset"), "{:?}", a.status);
    }

    #[test]
    fn reset_only_leaves_the_reset_pin_to_its_own_devices() {
        let mut a = app_for(RST_LOW, "top");
        a.apply_reset(ResetAct::Plain);
        assert_eq!(
            bits_of(&a, "nrst"),
            "x",
            "the pin is nobody's business unless the pulse was asked for"
        );
        assert!(
            a.status.contains("left alone"),
            "and the status says that is what happened: {:?}",
            a.status
        );
    }

    /// Paint the panel into a headless egui frame and return the frame output
    /// plus the panel geometry, the way the board hover tests drive painting.
    fn painted(app: &mut App, w: f32, h: f32) -> (egui::FullOutput, waves::Geo) {
        let ctx = Context::default();
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(w, h))),
            ..Default::default()
        };
        let mut geo = waves::Geo {
            plot: Rect::NOTHING,
            rows: Vec::new(),
            first: 0,
            px_per_fs: 0.0,
            t_right: 0,
            row_h: 0.0,
        };
        let mut out = ctx.run_ui(input, |ui| {
            let (resp, painter) = ui.allocate_painter(Vec2::new(w, h), Sense::hover());
            geo = app.paint_waves(&resp, &painter);
        });
        // the font atlas deltas are for a real rendering pass; a headless test
        // only reads shapes, so they are dropped the way the other UI tests do
        out.textures_delta.clear();
        (out, geo)
    }

    fn words(out: &egui::FullOutput) -> Vec<String> {
        out.shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some(t.galley.text().to_string()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_watch_is_added_once_and_the_panel_says_what_it_captured() {
        let mut app = loaded();
        let l = loc_of(&app, "q");
        app.add_watch(l.clone(), "top.q".into());
        app.add_watch(l.clone(), "top.q".into());
        assert_eq!(
            app.watches.len(),
            1,
            "the same location is never watched twice"
        );
        // adding reports the value it seeded the trace with, because without
        // that first event the panel has nothing to draw before the first change
        assert!(
            app.status.starts_with("watching top.q = "),
            "{}",
            app.status
        );
        app.remove_watch(0);
        assert!(app.watches.is_empty());
        assert!(app.status.contains("removed top.q"), "{}", app.status);
    }

    #[test]
    fn changes_are_recorded_not_cycles() {
        let mut app = loaded();
        let l = loc_of(&app, "q");
        app.add_watch(l.clone(), "top.q".into());
        app.add_watch(loc_of(&app, "en"), "top.en".into());
        // 12 clock cycles: q moves every cycle, en never moves
        for _ in 0..12 {
            app.step_cycle();
        }
        assert_eq!(
            app.watches[0].ev.len(),
            13,
            "one per change, plus the initial value"
        );
        assert_eq!(
            app.watches[1].ev.len(),
            1,
            "a signal that never moved costs one entry"
        );
        // the newest change is the last *posedge*, which falls half a cycle before
        // the end of the cycle it drove: stepping samples twice per cycle so a
        // watched clock shows its edges, and a change is stamped when it happens
        assert_eq!(
            app.watches[0].last_t(),
            Some(waves::t_fs(app.sim.time_ns() - app.sim.clk_period_ns() / 2.0))
        );
        assert_eq!(app.watches[0].dropped, 0);
    }

    #[test]
    fn a_watched_clock_shows_its_edges_when_the_design_is_stepped_by_hand() {
        // why a manual step samples twice: one sample per cycle landed just after
        // the falling edge, so a stepped design drew a flat clock while the same
        // design run at speed drew edges — the same trace should not depend on how
        // the cycles were walked
        let mut app = loaded();
        app.add_watch(loc_of(&app, "clk"), "top.clk".into());
        for _ in 0..4 {
            app.step_cycle();
        }
        let ev: Vec<f64> = app.watches[0]
            .ev
            .iter()
            .map(|e| e.t_fs as f64 / 1000.0)
            .collect();
        assert_eq!(
            app.watches[0].hits_for("1").len(),
            4,
            "one rising edge per cycle: {ev:?}"
        );
        assert_eq!(
            app.watches[0].ev.len(),
            9,
            "t=0 plus a change every half cycle: {ev:?}"
        );
        assert_eq!(
            app.watches[0].level_now(),
            Some(waves::Level::Low),
            "and the cycle still ends with the clock low"
        );
    }

    #[test]
    fn a_parked_tab_keeps_the_changes_it_recorded() {
        let mut app = loaded();
        app.add_watch(loc_of(&app, "q"), "top.q".into());
        app.step_cycle();
        app.step_cycle();
        let mut slot = app.take_slot().expect("a loaded design parks");
        slot.tick(1.0);
        let parked = slot.watches[0].ev.len();
        assert!(parked > 1, "a parked design keeps stepping and recording");
        app.put_slot(slot);
        assert_eq!(app.watches.len(), 1);
        assert_eq!(
            app.watches[0].ev.len(),
            parked,
            "switching back loses nothing"
        );
    }

    #[test]
    fn reset_clears_every_trace_and_the_marker() {
        let mut app = loaded();
        app.add_watch(loc_of(&app, "q"), "top.q".into());
        for _ in 0..4 {
            app.step_cycle();
        }
        assert_eq!(app.watches[0].ev.len(), 5);
        app.wview.marker_fs = Some(1234);
        app.reset_sim();
        assert!(app.watches[0].ev.is_empty());
        assert_eq!(app.watches[0].dropped, 0);
        assert_eq!(app.wview.marker_fs, None);
        // the first sample after a reset re-seeds the trace from the new value
        app.sample_all();
        assert_eq!(app.watches[0].ev.len(), 1);
    }

    #[test]
    fn the_session_watch_list_comes_back_as_watches() {
        let mut app = loaded();
        app.add_watch(loc_of(&app, "q"), "top.q".into());
        let names = app.remembered_wave_views();
        app.watches.clear();
        app.restore_waveforms(&names);
        assert_eq!(app.watches.len(), 1);
        assert_eq!(app.watches[0].name, "top.q");
    }

    #[test]
    fn a_typed_time_moves_the_marker_and_a_second_bar_measures_a_duration() {
        let mut app = loaded();
        app.add_watch(loc_of(&app, "q"), "top.q".into());
        for _ in 0..20 {
            app.step_cycle();
        }
        // a log elsewhere named 120 ns; the window happens to be somewhere else
        app.wview.fit(&app.watches, 600.0);
        let (_, geo) = painted(&mut app, 900.0, 200.0);
        app.wave_px_per_fs = geo.px_per_fs;
        app.wave_plot_w = geo.plot.width();
        app.wview.jump_to(waves::t_fs(20.0));
        app.wave_goto = "120ns".into();
        app.goto_wave_time();
        assert_eq!(
            app.wview.marker_fs,
            Some(waves::t_fs(120.0)),
            "{}",
            app.status
        );
        assert!(app.status.contains("120.000 ns"), "{}", app.status);
        // the window moved with it, or the marker would be invisible
        let (_, geo) = painted(&mut app, 900.0, 200.0);
        let x = geo.x_of(waves::t_fs(120.0));
        assert!(
            x >= geo.plot.min.x && x <= geo.plot.max.x,
            "a marker the panel just moved to must be on screen"
        );

        // a time that is not a time is answered in the shape of a time
        app.wave_goto = "soon".into();
        app.goto_wave_time();
        assert!(app.status.contains("not a time"), "{}", app.status);
        assert_eq!(app.wview.marker_fs, Some(waves::t_fs(120.0)));

        // the measure-from bar, and the duration the panel writes between the two
        app.wview.ref_fs = Some(waves::t_fs(100.0));
        let (out, _) = painted(&mut app, 900.0, 200.0);
        let w = words(&out);
        assert!(
            w.iter()
                .any(|s| s.contains('\u{394}') && s.contains("20.000 ns")),
            "the panel writes the measured duration, not two numbers to subtract: {w:?}"
        );
    }

    /// Every colour the panel painted, so a test can ask "did this row change
    /// colour?" instead of trusting that a field was assigned.
    fn painted_colors(app: &mut App, w: f32, h: f32) -> Vec<egui::Color32> {
        let (out, _) = painted(app, w, h);
        let mut c = Vec::new();
        for s in &out.shapes {
            match &s.shape {
                egui::Shape::Rect(r) => {
                    c.push(r.fill);
                    c.push(r.stroke.color);
                }
                egui::Shape::LineSegment { stroke, .. } => c.push(stroke.color),
                egui::Shape::Path(p) => {
                    c.push(p.fill);
                    if let egui::epaint::ColorMode::Solid(cc) = p.stroke.color {
                        c.push(cc);
                    }
                }
                egui::Shape::Circle(ci) => {
                    c.push(ci.fill);
                    c.push(ci.stroke.color);
                }
                _ => {}
            }
        }
        c
    }

    #[test]
    fn a_value_can_be_searched_for_and_every_place_it_happens_marked() {
        let mut app = loaded();
        app.add_watch(loc_of(&app, "q"), "top.q".into());
        app.add_watch(loc_of(&app, "clk"), "top.clk".into());
        for _ in 0..12 {
            app.step_cycle();
        }
        let (_, geo) = painted(&mut app, 900.0, 200.0);
        app.wave_px_per_fs = geo.px_per_fs;
        app.wave_plot_w = geo.plot.width();
        app.wview.marker_fs = Some(0);
        // q reaches 10 (8'h0a) one cycle before the end: 95 ns, named in hex even
        // though the row is drawn in decimal
        app.wave_search = "8'h0a".into();
        app.search_wave(false);
        assert_eq!(
            app.wview.marker_fs,
            Some(waves::t_fs(95.0)),
            "{}",
            app.status
        );
        assert!(
            app.status.contains("top.q"),
            "the answer says which row: {}",
            app.status
        );
        // and marking puts a tick on the axis at every place it happened
        app.mark_wave_hits();
        assert_eq!(app.wview.hits, vec![waves::t_fs(95.0)], "{}", app.status);
        let (out, _) = painted(&mut app, 900.0, 200.0);
        assert!(
            out.shapes.iter().any(|s| {
                matches!(
                    &s.shape,
                    egui::Shape::LineSegment { stroke, .. } if stroke.color == app.th.warn
                )
            }),
            "the mark should be drawn on the axis"
        );
        // What "1" means depends on the row: for a 1-bit row it is the level, for
        // an 8-bit row it is the number 1 — so q became 1 once (at 10 ns), and
        // q=3, 5, 7 are not hits just because their low bit is set.
        app.wave_search = "1".into();
        let q_ones = app.watches[0]
            .ev
            .iter()
            .filter(|e| app.watches[0].value_matches(&e.v, "1"))
            .count();
        assert_eq!(q_ones, 1, "only the moment q *became* the number 1");
        let mut want: Vec<i64> = app.watches.iter().flat_map(|w| w.hits_for("1")).collect();
        want.sort_unstable();
        want.dedup();
        app.mark_wave_hits();
        assert_eq!(app.wview.hits, want, "{}", app.status);
        assert!(
            app.wview.hits.contains(&waves::t_fs(5.0)),
            "q became 1 at 5 ns: {:?}",
            app.wview.hits
        );
        // stepping between marks, in both directions, off the end saying so
        app.wview.marker_fs = Some(0);
        app.jump_wave_hit(false);
        assert_eq!(
            app.wview.marker_fs,
            Some(waves::t_fs(5.0)),
            "{}",
            app.status
        );
        app.jump_wave_hit(true);
        assert_eq!(
            app.wview.marker_fs,
            Some(waves::t_fs(5.0)),
            "{}",
            app.status
        );
        assert!(app.status.contains("no more marks"), "{}", app.status);

        // clearing the marks returns the arrows to one-at-a-time searching
        app.wview.hits.clear();
        app.wview.marker_fs = Some(waves::t_fs(50.0));
        app.wave_search = "8'h05".into();
        app.search_wave(false);
        assert_eq!(
            app.wview.marker_fs,
            Some(waves::t_fs(50.0)),
            "nothing after 50 ns became 5: {}",
            app.status
        );
        app.wave_search = "8'h0b".into();
        app.search_wave(false);
        assert_eq!(
            app.wview.marker_fs,
            Some(waves::t_fs(105.0)),
            "{}",
            app.status
        );
    }

    #[test]
    fn a_row_can_be_labeled_and_coloured_without_losing_its_real_name() {
        let mut app = loaded();
        app.add_watch(loc_of(&app, "q"), "top.q".into());
        app.add_watch(loc_of(&app, "clk"), "top.clk".into());
        for _ in 0..6 {
            app.step_cycle();
        }
        app.set_row_alias(0, Some("counter"));
        let w = words(&painted(&mut app, 900.0, 200.0).0);
        assert!(
            w.iter().any(|s| s == "counter"),
            "the gutter shows the label: {w:?}"
        );
        assert_eq!(
            app.watches[0].name, "top.q",
            "the signal's real name is untouched: hover, copy and export use it"
        );
        app.set_row_alias(0, Some("  "));
        assert_eq!(
            app.watches[0].alias, None,
            "an empty label clears back to the shortened path rather than painting blank"
        );
        app.set_row_alias(0, Some("counter"));

        // colour: the user's palette slot appears in the drawing, and `auto`
        // puts the row back on the palette position it earns
        let before = painted_colors(&mut app, 900.0, 200.0);
        assert!(
            !before.contains(&pal_rgb(5)),
            "slot 6 is not in use by these two rows"
        );
        app.set_row_color(0, Some(5));
        let after = painted_colors(&mut app, 900.0, 200.0);
        assert!(
            after.contains(&pal_rgb(5)),
            "the row should be drawn in the chosen palette slot"
        );
        app.set_row_color(0, None);
        let auto = painted_colors(&mut app, 900.0, 200.0);
        assert!(!auto.contains(&pal_rgb(5)), "auto colour gives it back");

        // order: the row the user put next to its partner stays there
        let names: Vec<String> = app.watches.iter().map(|t| t.name.clone()).collect();
        assert_eq!(names, vec!["top.q", "top.clk"]);
        app.move_row(0, 1);
        let names: Vec<String> = app.watches.iter().map(|t| t.name.clone()).collect();
        assert_eq!(names, vec!["top.clk", "top.q"], "moved down");
        app.move_row(1, -1);
        let names: Vec<String> = app.watches.iter().map(|t| t.name.clone()).collect();
        assert_eq!(names, vec!["top.q", "top.clk"], "and back up");
        // moving off either end is a no-op, not a panic or a wrapped row
        app.move_row(0, -1);
        app.move_row(1, 1);
        let names: Vec<String> = app.watches.iter().map(|t| t.name.clone()).collect();
        assert_eq!(names, vec!["top.q", "top.clk"]);
        // the painted order follows the list: first row is the first name
        let (out, geo) = painted(&mut app, 900.0, 200.0);
        assert_eq!(geo.rows.len(), 2);
        assert!(geo.rows[0].min.y < geo.rows[1].min.y);
    }

    /// The detached window and the dock carry the *same* panel body: header
    /// tools, the marker readout, and the traces. With a plain headless
    /// `Context` a new viewport embeds instead of becoming a real window —
    /// which is exactly why one shared body, not two near-copies, is the
    /// shape that cannot lose a tool when it detaches.
    #[test]
    fn the_panel_body_carries_its_tools_and_rows_to_any_window() {
        let mut app = loaded();
        app.add_watch(loc_of(&app, "clk"), "top.clk".into());
        app.add_watch(loc_of(&app, "q"), "top.q".into());
        app.wview.marker_fs = Some(5_000_000_000);
        let ctx = Context::default();
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 240.0))),
                ..Default::default()
            },
            |ui| app.waves_panel_body(ui),
        );
        out.textures_delta.clear();
        let drawn: Vec<String> = out
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some(t.galley.text().to_string()),
                _ => None,
            })
            .collect();
        for want in ["WAVEFORMS", "clear", "follow", "now", "fit"] {
            assert!(
                drawn.iter().any(|d| d == want),
                "the header tools travel with the panel: {want} — got {drawn:?}"
            );
        }
        assert!(
            drawn.iter().any(|d| d.starts_with("marker")),
            "the marker readout travels too"
        );
        assert!(
            drawn.iter().any(|d| d.contains("clk")) && drawn.iter().any(|d| d.contains('q')),
            "and so do the rows themselves"
        );
    }

    #[test]
    fn a_label_and_a_colour_come_back_with_the_row() {
        let mut app = loaded();
        app.add_watch(loc_of(&app, "q"), "top.q".into());
        app.set_row_alias(0, Some("counter"));
        app.set_row_color(0, Some(4));
        let saved = app.remembered_wave_views();
        assert_eq!(saved[0].alias.as_deref(), Some("counter"));
        assert_eq!(saved[0].color, Some(4));
        app.watches.clear();
        app.restore_waveforms(&saved);
        assert_eq!(app.watches[0].alias.as_deref(), Some("counter"));
        assert_eq!(
            app.watches[0].color,
            Some(4),
            "the row is drawn in the slot it was left in"
        );
        assert_eq!(
            app.watches[0].name, "top.q",
            "a row is found by its real name, never by its label"
        );
    }

    #[test]
    fn a_reopened_view_keeps_its_base_and_invert_not_just_its_names() {
        let mut app = loaded();
        app.add_watch(loc_of(&app, "q"), "top.q".into());
        app.watches[0].fmt = waves::Fmt::Signed;
        app.watches[0].invert = true;
        let saved = app.remembered_wave_views();
        assert_eq!(
            saved[0].base.as_deref(),
            Some("signed"),
            "a base the user chose is written down: {saved:?}"
        );
        app.watches.clear();
        app.restore_waveforms(&saved);
        assert_eq!(app.watches.len(), 1);
        assert_eq!(
            app.watches[0].fmt,
            waves::Fmt::Signed,
            "a row the user set to signed came back as a guess"
        );
        assert!(app.watches[0].invert, "and inverted");

        // Auto is not written at all, and a session that knows only names - the
        // shape older versions wrote - still gets its rows
        let mut app2 = loaded();
        app2.add_watch(loc_of(&app2, "q"), "top.q".into());
        assert_eq!(app2.remembered_wave_views()[0].base, None);
        app2.watches.clear();
        app2.restore_waveforms(&[session::WaveView::from("top.q")]);
        assert_eq!(app2.watches.len(), 1);
        assert_eq!(app2.watches[0].fmt, waves::Fmt::Auto);
    }

    #[test]
    fn reading_a_file_does_not_become_the_designs_watch_list() {
        // the session remembers the design's rows; while a VCD is on screen the
        // panel's rows are that file's, and a file's signal names would resolve
        // against nothing next time
        let mut app = loaded();
        app.add_watch(loc_of(&app, "q"), "top.q".into());
        app.load_waves_vcd(&read_vcd_path("session"));
        let saved = app.remembered_wave_views();
        assert_eq!(saved.len(), 1, "{saved:?}");
        assert_eq!(saved[0].name, "top.q");
    }

    #[test]
    fn a_bus_is_drawn_with_its_value_not_as_a_level() {
        let mut app = loaded();
        app.add_watch(loc_of(&app, "q"), "top.q".into());
        for _ in 0..12 {
            app.step_cycle();
        }
        app.watches[0].fmt = waves::Fmt::Hex;
        let (out, geo) = painted(&mut app, 900.0, 200.0);
        assert_eq!(geo.rows.len(), 1, "one row for one trace");
        let w = words(&out);
        // 12 cycles at 10 ns is 120 ns of history; q has reached 12
        assert!(
            w.iter().any(|t| t == "8'h0c"),
            "expected the counter's value in the panel, got {w:?}"
        );
        assert!(
            w.iter().any(|t| t == "q" || t == "top.q"),
            "the name gutter shows the signal, got {w:?}"
        );
    }

    #[test]
    fn the_default_base_prints_a_bus_in_decimal_not_high() {
        let mut app = loaded();
        app.add_watch(loc_of(&app, "q"), "top.q".into());
        for _ in 0..7 {
            app.step_cycle();
        }
        let (out, _) = painted(&mut app, 900.0, 200.0);
        let w = words(&out);
        assert!(
            w.iter().any(|t| t == "7"),
            "auto base reads as decimal: {w:?}"
        );
        app.watches[0].fmt = waves::Fmt::Bin;
        let (out, _) = painted(&mut app, 900.0, 200.0);
        let w = words(&out);
        assert!(w.iter().any(|t| t == "8'b00000111"), "binary base: {w:?}");
    }

    #[test]
    fn an_unknown_net_is_never_printed_as_a_zero() {
        let mut app = loaded();
        app.add_watch(loc_of(&app, "floating"), "top.floating".into());
        app.add_watch(loc_of(&app, "unk"), "top.unk".into());
        for _ in 0..3 {
            app.step_cycle();
        }
        // the panel shows what the engine holds; a net driven only by `1'bz`
        // and a variable that was never assigned must not look like a clean 0
        assert_eq!(
            app.watches[0].level_now(),
            Some(waves::Level::Float),
            "a net driven only by `1'bz` must read as floating, not low"
        );
        assert_eq!(
            app.watches[1].level_now(),
            Some(waves::Level::Unknown),
            "a net driven by `1'bx` must read as unknown, not low"
        );
        let (out, _) = painted(&mut app, 900.0, 200.0);
        let w = words(&out);
        let (out, _) = painted(&mut app, 900.0, 200.0);
        let w = words(&out);
        assert!(
            w.iter().any(|t| t == "z"),
            "a floating net reads as z, got {w:?}"
        );
        assert!(
            w.iter().any(|t| t == "x"),
            "an unknown net reads as x, got {w:?}"
        );
        assert!(
            !w.iter().any(|t| t == "0"),
            "neither unknown may print as a driven zero: {w:?}"
        );
    }

    #[test]
    fn the_ruler_is_a_time_axis_not_a_sample_count() {
        let mut app = loaded();
        app.add_watch(loc_of(&app, "q"), "top.q".into());
        for _ in 0..12 {
            app.step_cycle();
        }
        app.wview.fit(
            &app.watches,
            900.0 - app.wview.name_w - app.wview.val_w - 12.0,
        );
        let (out, geo) = painted(&mut app, 900.0, 200.0);
        let w = words(&out);
        let ticks: Vec<&String> = w
            .iter()
            .filter(|t| t.ends_with(" ns") || t.ends_with(" us") || t.ends_with(" ps"))
            .collect();
        assert!(!ticks.is_empty(), "the ruler prints times, got {w:?}");
        // 120 ns of history at 100 MHz; the axis has to reach it
        let reached = geo.t_of(geo.plot.min.x);
        assert!(
            reached <= 0 && geo.t_right >= waves::t_fs(110.0),
            "fit must span the run: {} .. {}",
            waves::fmt_t(reached),
            waves::fmt_t(geo.t_right)
        );
        // and the old "last N samples" caption is gone
        assert!(
            !w.iter().any(|t| t.contains("samples")),
            "the panel no longer describes itself in samples: {w:?}"
        );
    }

    #[test]
    fn the_filter_is_what_a_bulk_add_watches() {
        let mut app = loaded();
        let rows = app.shown_signals(app.sim.top, "q");
        assert!(rows.iter().any(|(n, _)| n == "q"), "{rows:?}");
        assert!(
            !rows.iter().any(|(n, _)| n == "clk"),
            "a filter narrows the list, it does not just reorder it: {rows:?}"
        );
        app.add_many(app.sim.top, &rows);
        assert_eq!(app.watches.len(), rows.len(), "{}", app.status);
        // bulk add is idempotent: pressing it twice does not double the rows
        app.add_many(app.sim.top, &rows);
        assert_eq!(app.watches.len(), rows.len());
        assert!(app.status.contains("nothing new"), "{}", app.status);
        app.remove_many(&rows);
        assert!(app.watches.is_empty(), "{}", app.status);
        assert!(app.status.contains("removed 1"), "{}", app.status);
        // a second press says so instead of claiming another removal
        app.remove_many(&rows);
        assert!(app.status.contains("none of the shown"), "{}", app.status);
    }

    #[test]
    fn watching_is_marked_in_the_list_and_toggles_by_name() {
        let mut app = loaded();
        let q = app
            .shown_signals(app.sim.top, "q")
            .into_iter()
            .find(|(n, _)| n == "q")
            .expect("q");
        assert!(!app.is_watched(q.1));
        app.add_watch(
            Loc {
                sig: q.1,
                path: vec![],
                lo: 0,
                w: 8,
            },
            "top.q".into(),
        );
        assert!(app.is_watched(q.1));
        app.unwatch_signal(q.1);
        assert!(!app.is_watched(q.1));
        assert!(app.watches.is_empty());
    }

    #[test]
    fn signals_inside_an_instance_are_watchable_without_zooming_the_board() {
        let mut app = app_for(NESTED, "top");
        assert!(app.sim.scopes.len() > 1, "the child elaborated as a scope");
        let child = (0..app.sim.scopes.len())
            .find(|&i| app.sim.scopes[i].path == "top.u_sub")
            .expect("top.u_sub scope");
        // the chooser's job: reach a scope *below* where the canvas is zoomed
        app.set_chain(child);
        assert_eq!(app.focus, child);
        assert_eq!(app.path_chain.last(), Some(&child));
        let rows = app.shown_signals(child, "");
        assert!(rows.iter().any(|(n, _)| n == "q"), "{rows:?}");
        app.add_many(child, &rows);
        assert!(
            app.watches.iter().any(|w| w.name == "top.u_sub.q"),
            "a row from the child scope carries the child's path: {:?}",
            app.watches
                .iter()
                .map(|w| w.name.clone())
                .collect::<Vec<_>>()
        );
        // and the top scope's own signals are unaffected by the dive
        assert!(
            !app.shown_signals(app.sim.top, "")
                .iter()
                .any(|(n, _)| n == "q")
        );
    }

    #[test]
    fn an_unpacked_array_is_named_as_the_reason_a_signal_cannot_be_a_row() {
        let mut app = app_for(
            "module top(input clk); reg [7:0] mem [0:15]; reg [3:0] q; \
             always @(posedge clk) q <= q + 4'h1; endmodule",
            "top",
        );
        let rows = app.shown_signals(app.sim.top, "");
        let mem = rows.iter().find(|(n, _)| n == "mem").expect("mem listed");
        assert!(
            !app.watchable(mem.1),
            "an unpacked array is several locations"
        );
        app.add_many(app.sim.top, &rows);
        assert!(
            app.watches.iter().any(|w| w.name == "top.q")
                && !app.watches.iter().any(|w| w.name == "top.mem"),
            "the array is skipped and the reason is reported: {}",
            app.status
        );
    }

    #[test]
    fn the_panel_exports_the_capture_it_drew() {
        let mut app = loaded();
        let dir = std::env::temp_dir().join(format!("svboard_vcd_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        app.project_root = Some(dir.clone());
        app.add_watch(loc_of(&app, "q"), "top.q".into());
        app.add_watch(loc_of(&app, "floating"), "top.floating".into());
        for _ in 0..4 {
            app.step_cycle();
        }
        let events: usize = app.watches.iter().map(|w| w.ev.len()).sum();
        app.export_waves_vcd();
        assert!(app.status.contains("wrote 2 signal(s)"), "{}", app.status);
        let text = std::fs::read_to_string(dir.join("wave.waves.vcd"))
            .unwrap_or_else(|e| panic!("{e} status={}", app.status));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(text.starts_with("$version svboard"), "{text}");
        assert!(text.contains("$timescale 1 ns $end"), "{text}");
        assert_eq!(
            text.lines()
                .filter(|l| !l.starts_with('$') && !l.starts_with('#') && !l.trim().is_empty())
                .count(),
            events,
            "every recorded change is in the file, and nothing else is:\n{text}"
        );
        // the stamps are the times the panel recorded, in the design's own unit:
        // the newest one is the newest change, not a cycle counter
        let newest = app.watches.iter().filter_map(|w| w.last_t()).max().unwrap();
        assert!(text.contains(&format!("#{}", newest / 1_000_000)), "{text}");
        assert!(
            text.lines().any(|l| l.starts_with('z')),
            "the floating net is exported as z: {text}"
        );
        // and the status tells the user where the file went
        assert!(app.status.contains("wave.waves.vcd"), "{}", app.status);
    }

    #[test]
    fn exporting_an_empty_panel_says_so_instead_of_writing_a_stub_file() {
        let mut app = loaded();
        app.export_waves_vcd();
        assert!(app.status.contains("no traces"), "{}", app.status);
    }

    /// A file for the panel to read: a clock and a 4-bit row, in the design's
    /// own unit, ending with `nib` at 12 and `clk` low.
    const READ_VCD: &str = "$version svboard-test $end\n\
$timescale 1 ns $end\n\
$scope module tb $end\n\
$var wire 1 ! clk $end\n\
$var reg 4 \" nib $end\n\
$upscope $end\n\
$enddefinitions $end\n\
#0\n\
0!\n\
b0000 \"\n\
#5\n\
1!\n\
#10\n\
0!\n\
#15\n\
1!\n\
#20\n\
0!\n\
b1100 \"\n\
#25\n\
1!\n\
#30\n\
0!\n";

    /// Write that file where a test may write, and hand back its path. The tag
    /// keeps tests out of each other's way: they run in parallel, and one test
    /// clearing its directory must not clear another's file out from under it.
    fn read_vcd_path(tag: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("svboard_waves_read_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("seen.vcd");
        std::fs::write(&p, READ_VCD).unwrap();
        p
    }

    #[test]
    fn a_vcd_takes_over_the_panel_and_the_live_rows_come_back_after_it() {
        let mut app = loaded();
        app.add_watch(loc_of(&app, "q"), "top.q".into());
        for _ in 0..6 {
            app.step_cycle();
        }
        let live_events: usize = app.watches.iter().map(|w| w.ev.len()).sum();
        assert!(live_events > 0, "the live row has something to lose");

        app.load_waves_vcd(&read_vcd_path("takeover"));
        assert!(app.reading_file(), "{}", app.status);
        assert_eq!(
            app.watches.len(),
            2,
            "the file has two rows: {}",
            app.status
        );
        assert!(
            app.watches.iter().all(|w| w.is_file_trace()),
            "a file row says it is not wired to the engine"
        );
        let (out, _) = painted(&mut app, 900.0, 200.0);
        let w = words(&out);
        assert!(
            w.iter().any(|s| s.contains("nib")),
            "the file's row names are on screen: {w:?}"
        );

        // stepping the design must not read an engine location for a file row:
        // `sig == usize::MAX` is not a signal, and a panic here would be the
        // panel crashing on someone else's file
        let before: Vec<usize> = app.watches.iter().map(|w| w.ev.len()).collect();
        for _ in 0..5 {
            app.step_cycle();
        }
        assert_eq!(
            before,
            app.watches.iter().map(|w| w.ev.len()).collect::<Vec<_>>(),
            "the design kept running, and the file's rows did not change"
        );

        app.waves_back_to_live();
        assert!(!app.reading_file());
        assert_eq!(app.watches.len(), 1, "the live row is back");
        assert_eq!(
            app.watches.iter().map(|w| w.ev.len()).sum::<usize>(),
            live_events,
            "with every change it had already recorded - that history cannot be re-simulated"
        );
    }

    #[test]
    fn a_row_from_a_file_prints_marks_and_searches_like_a_recorded_row() {
        let mut app = loaded();
        app.load_waves_vcd(&read_vcd_path("drawn"));
        let (out, geo) = painted(&mut app, 900.0, 200.0);
        app.wave_px_per_fs = geo.px_per_fs;
        app.wave_plot_w = geo.plot.width();
        let w = words(&out);
        assert!(
            w.iter().any(|s| s == "12"),
            "the 4-bit row prints the number it holds at the newest time: {w:?}"
        );
        assert!(
            w.iter().any(|s| s.ends_with(" ns")),
            "the ruler is in the file's time unit: {w:?}"
        );
        assert!(
            geo.t_right >= waves::t_fs(30.0),
            "the window reaches the end of the file: {}",
            waves::fmt_t(geo.t_right)
        );
        // edge search walks the file's transitions, not the design's
        app.jump_edge(true);
        assert_eq!(
            app.wview.marker_fs,
            Some(waves::t_fs(30.0)),
            "{}",
            app.status
        );
        app.jump_edge(true);
        assert_eq!(
            app.wview.marker_fs,
            Some(waves::t_fs(25.0)),
            "{}",
            app.status
        );
        assert!(
            app.status.contains("25.000 ns"),
            "the marker lands on a time of the file, not of the run: {}",
            app.status
        );
        // and the value column answers at the marker: nib has been 12 since #20
        assert!(w.iter().any(|s| s == "12"), "{w:?}");
    }

    #[test]
    fn a_file_view_refuses_the_actions_that_would_edit_the_running_design() {
        let mut app = loaded();
        app.add_watch(loc_of(&app, "q"), "top.q".into());
        for _ in 0..3 {
            app.step_cycle();
        }
        let live_events: usize = app.watches.iter().map(|w| w.ev.len()).sum();
        let dir =
            std::env::temp_dir().join(format!("svboard_waves_noexport_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        app.project_root = Some(dir.clone());

        app.load_waves_vcd(&read_vcd_path("refused"));
        let rows = app.shown_signals(app.sim.top, "");
        app.add_watch(loc_of(&app, "en"), "top.en".into());
        assert_eq!(app.watches.len(), 2, "watching was refused: {}", app.status);
        assert!(app.status.contains("live"), "{}", app.status);
        app.add_many(app.sim.top, &rows);
        assert_eq!(
            app.watches.len(),
            2,
            "bulk watching refused too: {}",
            app.status
        );
        app.export_waves_vcd();
        assert!(app.status.contains("came from"), "{}", app.status);
        assert!(
            !dir.join("wave.waves.vcd").exists(),
            "no stub file behind a refused export"
        );
        // dismissal is not needed to keep the live rows: they are still there,
        // and one click puts them back
        app.waves_back_to_live();
        assert_eq!(
            app.watches.iter().map(|w| w.ev.len()).sum::<usize>(),
            live_events
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn loading_a_file_that_is_not_a_vcd_leaves_the_panel_alone() {
        let dir = std::env::temp_dir().join(format!("svboard_waves_bad_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("not-a-vcd.vcd");
        std::fs::write(
            &p,
            "// this is a verilog file, not a dump\nmodule m; endmodule\n",
        )
        .unwrap();
        let mut app = loaded();
        app.add_watch(loc_of(&app, "q"), "top.q".into());
        app.step_cycle();
        let events = app.watches[0].ev.len();
        app.load_waves_vcd(&p);
        assert!(app.status.contains("cannot read"), "{}", app.status);
        assert!(!app.reading_file(), "the panel is still showing the run");
        assert_eq!(app.watches.len(), 1);
        assert_eq!(app.watches[0].ev.len(), events, "and its row is untouched");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn edge_search_walks_the_nearest_change_of_any_watch() {
        let mut app = loaded();
        app.add_watch(loc_of(&app, "q"), "top.q".into());
        for _ in 0..4 {
            app.step_cycle();
        }
        // q changes at the posedges — 5, 15, 25, 35 ns, since a posedge sits half a
        // cycle into the cycle that the half-cycle stepper drives it in; walk the
        // marker through them
        let mut seen = Vec::new();
        for _ in 0..5 {
            app.jump_edge(false);
            seen.push(app.wview.marker_fs.map(waves::fmt_t));
        }
        assert_eq!(
            seen,
            vec![
                Some("5.000 ns".into()),
                Some("15.000 ns".into()),
                Some("25.000 ns".into()),
                Some("35.000 ns".into()),
                // past the last change the marker stays put and says so
                Some("35.000 ns".into()),
            ],
            "{}",
            app.status
        );
        assert!(app.status.contains("no later edge"), "{}", app.status);
        app.jump_edge(true);
        assert_eq!(app.wview.marker_fs, Some(waves::t_fs(25.0)));
        assert!(!app.wview.follow, "searching for an edge pins the view");
    }

    #[test]
    fn the_marker_toggles_at_the_right_edge_and_says_where_it_landed() {
        let mut app = loaded();
        app.add_watch(loc_of(&app, "q"), "top.q".into());
        app.step_cycle();
        app.wview.follow = false;
        app.wview.t_right_fs = waves::t_fs(25.0);
        app.toggle_marker();
        assert_eq!(app.wview.marker_fs, Some(waves::t_fs(25.0)));
        assert!(app.status.contains("marker at 25.000 ns"), "{}", app.status);
        app.toggle_marker();
        assert_eq!(app.wview.marker_fs, None);
        assert_eq!(app.status, "marker cleared");
    }

    #[test]
    fn the_wave_keys_only_fire_with_the_pointer_over_the_panel() {
        let panel = egui::Rect::from_min_max(egui::pos2(10.0, 400.0), egui::pos2(800.0, 560.0));
        assert!(wave_key_hot(panel, Some(egui::pos2(400.0, 480.0))));
        assert!(
            !wave_key_hot(panel, Some(egui::pos2(400.0, 200.0))),
            "a key pressed over the board is the board's, not the panel's"
        );
        assert!(!wave_key_hot(panel, None), "no pointer, no wave key");
        assert!(
            !wave_key_hot(egui::Rect::NOTHING, Some(egui::pos2(0.0, 0.0))),
            "before the panel has ever painted, no wave key fires"
        );
    }

    #[test]
    fn a_marker_makes_the_value_column_answer_any_window() {
        let mut app = loaded();
        app.add_watch(loc_of(&app, "q"), "top.q".into());
        for _ in 0..12 {
            app.step_cycle();
        }
        app.watches[0].fmt = waves::Fmt::Dec;
        // park the marker at cycle 3 (30 ns): the column must read q = 3 even
        // though the newest value is 12
        app.wview.marker_fs = Some(waves::t_fs(30.0));
        app.wview.follow = false;
        app.wview.t_right_fs = waves::t_fs(120.0);
        let (out, _) = painted(&mut app, 900.0, 200.0);
        let w = words(&out);
        assert!(w.iter().any(|t| t == "3"), "marker readout: {w:?}");
    }
}
