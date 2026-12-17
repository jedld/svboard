//! VS Code–style JSON settings for svboard.
//!
//! Settings live in flat *dotted-key* JSON documents (just like VS Code's
//! `settings.json`):
//!
//! * user scope:    `~/.config/svboard/settings.json`
//! * workspace:     `<project root>/.svboard/settings.json` (wins over user)
//!
//! The [`Config`] type loads both scopes, merges them and answers typed
//! getters through [`Settings`]. The Settings UI drives the merge with
//! [`set`](Config::set) (or edits the JSON files directly — they are normal
//! text files opened in the editor and reloaded when saved).

use crate::theme::Theme;
use eframe::egui::{self, RichText, Ui};
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};

/// Workspace settings live here (relative to the project root).
pub const WS_FILE: &str = ".svboard/settings.json";

/// How dirty files are saved automatically (VS Code `files.autoSave`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AutoSave {
    Off,
    AfterDelay,
    OnFocusChange,
    OnWindowChange,
}

impl AutoSave {
    #[cfg(test)]
    pub fn id(&self) -> &'static str {
        match self {
            AutoSave::Off => "off",
            AutoSave::AfterDelay => "afterDelay",
            AutoSave::OnFocusChange => "onFocusChange",
            AutoSave::OnWindowChange => "onWindowChange",
        }
    }
    pub fn parse(s: &str) -> AutoSave {
        match s {
            "afterDelay" => AutoSave::AfterDelay,
            "onFocusChange" => AutoSave::OnFocusChange,
            "onWindowChange" => AutoSave::OnWindowChange,
            _ => AutoSave::Off,
        }
    }
}

/// All supported settings, typed and defaulted.
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub theme_light: bool,
    pub show_browser: bool,
    pub show_console: bool,
    pub show_inspector: bool,
    pub show_waves: bool,
    pub show_status: bool,
    /// Which base the Inspector shows and types signal values in: `auto`, `bin`,
    /// `oct`, `dec`, `signed`, `hex` or `ascii`. Which base is useful is a habit
    /// held for a session, so it is a setting, not a per-click accident.
    pub inspector_base: String,
    pub show_board: bool,
    pub font_size: f64,
    /// How many columns a tab is worth, and how deep one level of indentation is.
    pub tab_size: usize,
    /// What Tab types: spaces (the default, because a Verilog port list and a pin map
    /// are aligned by column, and a tab aligns only on the machine that set the stop).
    pub insert_spaces: bool,
    /// Where whitespace is drawn as faint marks: `none`, `boundary`, `all`, `selection`.
    pub render_whitespace: String,
    /// Columns to draw a faint vertical rule at — the margin a line should not cross.
    pub rulers: Vec<usize>,
    /// The HDL completion popup: words, project symbols, ports of an
    /// instantiation. Shown while typing and on Ctrl+Space.
    pub intellisense: bool,
    pub auto_save: AutoSave,
    pub auto_save_delay_ms: f64,
    pub clock_mhz: f64,
    pub reset_before_run: bool,
    pub gap: f32,
    pub port_pitch: f32,
    pub lane_pitch: f32,
    /// Space a chip keeps inside its own left and right edges, between its border and what
    /// is drawn in there — a leaf's schematic, or its children. The written port labels sit
    /// in this band, so it is also the distance between the copper leaving a port pin and
    /// the chips and symbols that text must not lie on. A label wider than this claims more
    /// room by itself; the setting is the reservation, not a ceiling.
    pub inner_margin: f32,
    /// Space a chip keeps inside its own top and bottom edges, around its schematic or its
    /// children, below the title band.
    pub inner_pad: f32,
    pub logic_gates: bool,
    /// Draw a `case` / `if` ladder that is one multiplexer as one multiplexer (the circuit
    /// synthesis builds) rather than a comparator and a two-way pick per arm.
    pub fold_case_mux: bool,
    /// When a leaf is a recognisable FSM, draw bubbles and arcs instead of the gate/mux
    /// schematic. Off keeps the circuit view; detection still runs either way.
    pub state_diagrams: bool,
    /// The width/height ratio the circuit board aims for. Child grids pick their column
    /// count, and schematics split over-tall levels, so the drawn shape lands near this
    /// ratio. 0 turns the optimization off.
    pub layout_aspect: f32,
    /// Selected board id ("" = auto-detect only).
    pub board_id: String,
    /// Auto-detect the board from the project (apio.ini / boards folder).
    pub board_auto_detect: bool,
    /// Dragging a chip by its body moves it; the offset is recorded as a
    /// `// svboard: place` comment in the source that instantiates it.
    pub board_drag_move: bool,
    /// How many lines the circuit board may break a port or wire value across. A bus
    /// wider than a byte is written on more than one line so the chip does not become as
    /// wide as its own message; what will not fit gets an ellipsis the pointer expands.
    /// `1` is the old single line.
    pub board_value_lines: usize,
    /// Characters of a value per line before the board breaks it onto the next one.
    pub board_value_cols: usize,
    /// Clock cycles the Reset button holds a detected reset pin at its active level before
    /// letting go. One cycle is what a board does coming out of power-up; 0 asserts and
    /// releases without stepping the clock between.
    pub reset_hold_cycles: usize,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            theme_light: false,
            show_browser: true,
            show_console: false,
            show_inspector: true,
            show_waves: true,
            show_status: true,
            inspector_base: "auto".into(),
            show_board: false,
            font_size: 13.0,
            tab_size: 4,
            insert_spaces: true,
            render_whitespace: "all".into(),
            rulers: vec![80],
            intellisense: true,
            auto_save: AutoSave::Off,
            auto_save_delay_ms: 1000.0,
            clock_mhz: 1.0,
            reset_before_run: true,
            gap: 60.0,
            port_pitch: 24.0,
            lane_pitch: 7.0,
            inner_margin: 110.0,
            inner_pad: 12.0,
            logic_gates: true,
            fold_case_mux: true,
            state_diagrams: true,
            layout_aspect: 1.4,
            board_id: String::new(),
            board_auto_detect: true,
            board_drag_move: true,
            board_value_lines: 4,
            board_value_cols: 14,
            reset_hold_cycles: 1,
        }
    }
}

impl Settings {
    /// Typed view of a merged settings document (missing keys take defaults).
    pub fn from_json(v: &Value) -> Settings {
        let d = Settings::default();
        Settings {
            theme_light: get_str(v, "window.theme") == Some("light"),
            show_browser: get_bool(v, "window.showExplorer").unwrap_or(d.show_browser),
            show_console: get_bool(v, "window.showConsole").unwrap_or(d.show_console),
            show_inspector: get_bool(v, "window.showInspector").unwrap_or(d.show_inspector),
            show_waves: get_bool(v, "window.showWaveforms").unwrap_or(d.show_waves),
            show_status: get_bool(v, "window.showStatusBar").unwrap_or(d.show_status),
            inspector_base: get_str(v, "inspector.numberBase")
                .map(|s| s.to_owned())
                .unwrap_or(d.inspector_base),
            show_board: get_bool(v, "window.showBoard").unwrap_or(d.show_board),
            font_size: get_num(v, "editor.fontSize").unwrap_or(d.font_size),
            tab_size: get_num(v, "editor.tabSize")
                .unwrap_or(d.tab_size as f64)
                .round()
                .clamp(1.0, 16.0) as usize,
            insert_spaces: get_bool(v, "editor.insertSpaces").unwrap_or(d.insert_spaces),
            render_whitespace: get_str(v, "editor.renderWhitespace")
                .map(|s| s.to_owned())
                .unwrap_or(d.render_whitespace),
            rulers: rulers_of(v, &d.rulers),
            intellisense: get_bool(v, "editor.intellisense").unwrap_or(d.intellisense),
            auto_save: AutoSave::parse(get_str(v, "files.autoSave").unwrap_or("off")),
            auto_save_delay_ms: get_num(v, "files.autoSaveDelay").unwrap_or(d.auto_save_delay_ms),
            clock_mhz: get_num(v, "simulation.clockRateMHz").unwrap_or(d.clock_mhz),
            reset_before_run: get_bool(v, "simulation.resetBeforeRun")
                .unwrap_or(d.reset_before_run),
            gap: get_num(v, "layout.componentGap").unwrap_or(d.gap as f64) as f32,
            port_pitch: get_num(v, "layout.pinSpacing").unwrap_or(d.port_pitch as f64) as f32,
            lane_pitch: get_num(v, "layout.wireSpacing").unwrap_or(d.lane_pitch as f64) as f32,
            inner_margin: get_num(v, "layout.innerMargin")
                .unwrap_or(d.inner_margin as f64)
                .clamp(0.0, 400.0) as f32,
            inner_pad: get_num(v, "layout.innerPad")
                .unwrap_or(d.inner_pad as f64)
                .clamp(0.0, 120.0) as f32,
            logic_gates: get_bool(v, "layout.showLogicGates").unwrap_or(d.logic_gates),
            fold_case_mux: get_bool(v, "layout.foldCaseMuxes").unwrap_or(d.fold_case_mux),
            state_diagrams: get_bool(v, "layout.stateDiagrams").unwrap_or(d.state_diagrams),
            layout_aspect: get_num(v, "layout.aspectRatio")
                .unwrap_or(d.layout_aspect as f64)
                .clamp(0.0, 10.0) as f32,
            board_id: get_str(v, "board.id").unwrap_or("").to_string(),
            board_auto_detect: get_bool(v, "board.autoDetect").unwrap_or(d.board_auto_detect),
            board_drag_move: get_bool(v, "board.dragToMove").unwrap_or(d.board_drag_move),
            board_value_lines: get_num(v, "board.valueLines")
                .unwrap_or(d.board_value_lines as f64)
                .max(1.0) as usize,
            board_value_cols: get_num(v, "board.valueWrapCols")
                .unwrap_or(d.board_value_cols as f64)
                .max(4.0) as usize,
            reset_hold_cycles: get_num(v, "sim.resetHoldCycles")
                .unwrap_or(d.reset_hold_cycles as f64)
                .clamp(0.0, 1024.0) as usize,
        }
    }
}

// ------------------------------------------------------------- documents

/// The merged user + workspace settings state.
pub struct Config {
    /// Merged document (user overlaid by workspace), the source rows read.
    pub doc: Value,
    pub merged: Settings,
    pub user: Value,
    pub user_path: PathBuf,
    pub ws: Value,
    pub ws_path: Option<PathBuf>,
    /// Parse/IO error for either scope, if any (settings still usable).
    pub error: Option<String>,
}

impl Config {
    /// Load user settings, plus workspace settings under `ws_root` when given.
    pub fn load(ws_root: Option<&Path>) -> Config {
        let user_path = user_settings_path();
        let (user, e1) = read_json(&user_path);
        let (ws_path, ws, e2) = match ws_root {
            Some(r) => {
                let p = r.join(WS_FILE);
                let (v, e) = read_json(&p);
                (Some(p), v, e)
            }
            None => (None, Value::Object(Map::new()), None),
        };
        let mut c = Config {
            doc: Value::Object(Map::new()),
            merged: Settings::default(),
            user,
            user_path,
            ws,
            ws_path,
            error: e1.or(e2),
        };
        c.refresh();
        c
    }

    /// Re-read both scope files from disk (after the user edited one in the editor).
    pub fn reload(&mut self) {
        let (user, e1) = read_json(&self.user_path.clone());
        self.user = user;
        let ws_path = self.ws_path.clone();
        match ws_path {
            Some(p) => {
                let (ws, e2) = read_json(&p);
                self.ws = ws;
                if self.error.is_none() {
                    self.error = e2;
                }
            }
            None => {
                self.ws = Value::Object(Map::new());
            }
        }
        if self.error.is_none() {
            self.error = e1;
        }
        self.refresh();
    }

    /// Point workspace settings at `root` (re-reads the file if present).
    pub fn set_ws(&mut self, root: &Path) {
        let p = root.join(WS_FILE);
        let (v, e) = read_json(&p);
        self.ws = v;
        self.ws_path = Some(p);
        if self.error.is_none() {
            self.error = e;
        }
        self.refresh();
    }

    fn refresh(&mut self) {
        self.doc = merge_docs(&self.user, &self.ws);
        self.merged = Settings::from_json(&self.doc);
    }

    /// Write `key` (or remove it when `val` is `None`) in the chosen scope,
    /// persist the JSON file and refresh the merge.
    pub fn set(&mut self, user_scope: bool, key: &str, val: Option<Value>) {
        let ws_usable = !user_scope && self.ws_path.is_some();
        let (doc, path): (&mut Value, PathBuf) = if ws_usable {
            (&mut self.ws, self.ws_path.clone().unwrap())
        } else {
            (&mut self.user, self.user_path.clone())
        };
        if !doc.is_object() {
            *doc = Value::Object(Map::new());
        }
        match val {
            Some(v) => set_flat(doc, key, v),
            None => remove_flat(doc, key),
        }
        write_doc(&path, doc);
        self.refresh();
    }

    /// Replace a whole scope document and persist it. Errors when the
    /// workspace scope is requested but no folder is open.
    pub fn set_doc(&mut self, user_scope: bool, v: Value) -> Result<(), String> {
        if !v.is_object() {
            return Err("settings must be a single JSON object".into());
        }
        if user_scope {
            self.user = v;
            let p = self.user_path.clone();
            write_doc(&p, &self.user);
        } else {
            let p = self
                .ws_path
                .clone()
                .ok_or("no folder open — workspace settings unavailable")?;
            self.ws = v;
            write_doc(&p, &self.ws);
        }
        self.error = None;
        self.refresh();
        Ok(())
    }

    /// Pretty-printed JSON text for one scope's document. An empty scope
    /// shows every setting with its default value, as a useful template.
    pub fn doc_text(&self, user_scope: bool) -> String {
        let doc = if user_scope { &self.user } else { &self.ws };
        if doc.as_object().map(|o| o.is_empty()).unwrap_or(true) {
            defaults_json()
        } else {
            let s = serde_json::to_string_pretty(doc).unwrap_or_else(|_| "{}".into());
            format!("{s}\n")
        }
    }

    /// True when `path` is one of the settings files (so saves can reload).
    /// Compares canonical forms when both paths exist, so editor tabs opened
    /// through symlinks still match.
    pub fn is_settings_path(&self, path: &str) -> bool {
        let same = |a: &Path, b: &Path| {
            a == b
                || (a.exists()
                    && b.exists()
                    && std::fs::canonicalize(a).ok() == std::fs::canonicalize(b).ok())
        };
        let p = Path::new(path);
        same(p, &self.user_path) || self.ws_path.as_deref().is_some_and(|w| same(p, w))
    }
}

/// Where `settings.json` lives for the user scope.
/// The directory holding svboard's global preferences (settings, recent.json,
/// the theme pref, extension state, user board defs).
///
/// During tests this moves to a per-process temp folder. The headless UI tests
/// drive real flows — `open_workspace(.., remember = true)` pushes recent
/// projects, `set_theme` saves the pref — and `session::push_recent` writes
/// the global file directly, so without this a `cargo test` run fills the
/// developer's Open Recent list with `/tmp/svexplorer_*` fixtures.
#[cfg(test)]
pub(crate) fn user_config_dir() -> PathBuf {
    static DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        let d = std::env::temp_dir().join(format!("svboard_test_config_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&d);
        d
    })
    .clone()
}

pub fn user_settings_path() -> PathBuf {
    #[cfg(test)]
    {
        user_config_dir().join("settings.json")
    }
    #[cfg(not(test))]
    {
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
            .unwrap_or_else(|| PathBuf::from("."));
        base.join("svboard").join("settings.json")
    }
}

/// A starter document containing every setting with its default value.
pub fn defaults_json() -> String {
    let mut m = Map::new();
    for d in DEFS {
        m.insert(d.key.to_string(), default_val(d));
    }
    let s = serde_json::to_string_pretty(&Value::Object(m)).unwrap_or_else(|_| "{}".into());
    format!("{s}\n")
}

/// Create `path` (and parents) with `content`, ignoring errors.
pub fn write_starter(path: &Path, content: &str) {
    if let Some(d) = path.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(path, content);
}

fn read_json(path: &Path) -> (Value, Option<String>) {
    if !path.exists() {
        return (Value::Object(Map::new()), None);
    }
    match std::fs::read_to_string(path) {
        Err(e) => (
            Value::Object(Map::new()),
            Some(format!("{}: {e}", path.display())),
        ),
        Ok(s) if s.trim().is_empty() => (Value::Object(Map::new()), None),
        Ok(s) => match serde_json::from_str::<Value>(&s) {
            Ok(v) if v.is_object() => (v, None),
            Ok(_) => (
                Value::Object(Map::new()),
                Some(format!("{}: expected a JSON object", path.display())),
            ),
            Err(e) => (
                Value::Object(Map::new()),
                Some(format!("{}: invalid JSON ({e})", path.display())),
            ),
        },
    }
}

fn write_doc(path: &Path, v: &Value) {
    if let Some(d) = path.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let s = serde_json::to_string_pretty(v)
        .map(|s| format!("{s}\n"))
        .unwrap_or_else(|_| "{}\n".into());
    let _ = std::fs::write(path, s);
}

fn merge_docs(user: &Value, ws: &Value) -> Value {
    let mut m = Map::new();
    if let Some(o) = user.as_object() {
        for (k, v) in o {
            m.insert(k.clone(), v.clone());
        }
    }
    if let Some(o) = ws.as_object() {
        for (k, v) in o {
            m.insert(k.clone(), v.clone());
        }
    }
    Value::Object(m)
}

/// Look up a dotted key: first as one literal key (VS Code style), then as a
/// nested path.
pub fn get_flat<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    if let Some(x) = v.get(key) {
        return Some(x);
    }
    let mut cur = v;
    for part in key.split('.') {
        cur = cur.get(part)?;
    }
    Some(cur)
}

/// `editor.rulers` is a list of columns. VS Code writes it as a JSON array; someone
/// typing it into the settings table types `80, 120`, so both are read.
fn rulers_of(v: &Value, dflt: &[usize]) -> Vec<usize> {
    let raw = match get_flat(v, "editor.rulers") {
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(|x| x.as_f64().map(|n| n as usize))
            .collect(),
        Some(Value::Number(n)) => vec![n.as_f64().unwrap_or(0.0) as usize],
        Some(Value::String(s)) => s
            .split([',', ' '])
            .filter_map(|t| t.trim().parse::<usize>().ok())
            .collect(),
        _ => return dflt.to_vec(),
    };
    let mut out: Vec<usize> = raw.into_iter().filter(|c| *c > 0 && *c <= 400).collect();
    out.sort_unstable();
    out.dedup();
    out
}

fn get_bool(v: &Value, key: &str) -> Option<bool> {
    get_flat(v, key).and_then(|x| x.as_bool())
}
fn get_num(v: &Value, key: &str) -> Option<f64> {
    get_flat(v, key).and_then(|x| x.as_f64())
}
fn get_str<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    get_flat(v, key).and_then(|x| x.as_str())
}

fn set_flat(v: &mut Value, key: &str, val: Value) {
    if !v.is_object() {
        *v = Value::Object(Map::new());
    }
    v.as_object_mut().unwrap().insert(key.to_string(), val);
}

fn remove_flat(v: &mut Value, key: &str) {
    if let Some(o) = v.as_object_mut() {
        o.remove(key);
    }
}

// ------------------------------------------------------------- setting defs

#[derive(Clone)]
pub enum Kind {
    Bool,
    Num {
        min: f64,
        max: f64,
    },
    Enum(&'static [(&'static str, &'static str)]),
    /// Free-form text (single-line).
    Str,
}

/// Allowed values for `files.autoSave`.
pub const AUTOSAVE_OPTS: &[(&str, &str)] = &[
    ("off", "off"),
    ("afterDelay", "afterDelay"),
    ("onFocusChange", "onFocusChange"),
    ("onWindowChange", "onWindowChange"),
];

pub struct Def {
    pub key: &'static str,
    pub category: &'static str,
    pub label: &'static str,
    pub desc: &'static str,
    pub kind: Kind,
    /// Default value as JSON text (usable in const context).
    pub default_json: &'static str,
}

/// Default value of a setting, parsed from [`Def::default_json`].
pub fn default_val(d: &Def) -> Value {
    serde_json::from_str(d.default_json).unwrap_or(Value::Null)
}

/// Every setting the UI can edit, in display order.
pub const DEFS: &[Def] = &[
    Def {
        key: "window.theme",
        category: "Appearance",
        label: "Theme",
        desc: "Color theme used across the whole app.",
        kind: Kind::Enum(&[("dark", "Dark+"), ("light", "Light+")]),
        default_json: "\"dark\"",
    },
    Def {
        key: "window.showExplorer",
        category: "Appearance",
        label: "Show Explorer",
        desc: "Show the file explorer panel.",
        kind: Kind::Bool,
        default_json: "true",
    },
    Def {
        key: "window.showConsole",
        category: "Appearance",
        label: "Show Console",
        desc: "Show the Python testbench console panel.",
        kind: Kind::Bool,
        default_json: "false",
    },
    Def {
        key: "window.showInspector",
        category: "Appearance",
        label: "Show Inspector",
        desc: "Show the signal inspector panel.",
        kind: Kind::Bool,
        default_json: "true",
    },
    Def {
        key: "window.showWaveforms",
        category: "Appearance",
        label: "Show Waveforms",
        desc: "Show the waveform panel.",
        kind: Kind::Bool,
        default_json: "true",
    },
    Def {
        key: "inspector.numberBase",
        category: "Inspector",
        label: "Number Base",
        desc: "Base the Inspector shows and types signal values in. Choosing a base in the Inspector converts what is already in the edit box; a number too wide for the signal is reported, not quietly cut.",
        kind: Kind::Enum(&[
            ("auto", "Auto"),
            ("bin", "Binary"),
            ("oct", "Octal"),
            ("dec", "Decimal"),
            ("signed", "Signed decimal"),
            ("hex", "Hexadecimal"),
            ("ascii", "ASCII"),
        ]),
        default_json: "\"auto\"",
    },
    Def {
        key: "window.showStatusBar",
        category: "Appearance",
        label: "Show Status Bar",
        desc: "Show the status bar along the bottom of the window.",
        kind: Kind::Bool,
        default_json: "true",
    },
    Def {
        key: "editor.fontSize",
        category: "Text Editor",
        label: "Font Size",
        desc: "Editor font size, in points.",
        kind: Kind::Num {
            min: 8.0,
            max: 32.0,
        },
        default_json: "13.0",
    },
    Def {
        key: "editor.tabSize",
        category: "Text Editor",
        label: "Tab Size",
        desc: "How many columns a tab is worth, and how deep one level of indentation is. Tab stops, indentation guides and the indent keys all follow it.",
        kind: Kind::Num {
            min: 1.0,
            max: 16.0,
        },
        default_json: "4",
    },
    Def {
        key: "editor.insertSpaces",
        category: "Text Editor",
        label: "Insert Spaces",
        desc: "Tab types spaces rather than a tab character. Spaces keep a port list or a pin map aligned for everyone; a tab aligns only where its stop was set.",
        kind: Kind::Bool,
        default_json: "true",
    },
    Def {
        key: "editor.renderWhitespace",
        category: "Text Editor",
        label: "Render Whitespace",
        desc: "Draw whitespace as faint marks — a dot per space, a dash for a tab — so column alignment is visible. Every space, only the ones touching a word, only inside the selection, or not at all.",
        kind: Kind::Enum(&[
            ("none", "Nothing"),
            ("boundary", "Around words"),
            ("all", "Every space"),
            ("selection", "In the selection"),
        ]),
        default_json: "\"all\"",
    },
    Def {
        key: "editor.rulers",
        category: "Text Editor",
        label: "Rulers",
        desc: "Columns to draw a faint vertical rule at — the margin a line should not cross. Written as `80, 120`.",
        kind: Kind::Str,
        default_json: "[80]",
    },
    Def {
        key: "editor.intellisense",
        category: "Text Editor",
        label: "Intellisense",
        desc: "Complete Verilog while typing: keywords, names from the buffer and the project, and the ports of an instantiation `(.name())`. The list appears after two letters and on Ctrl+Space; Enter or Tab accepts it.",
        kind: Kind::Bool,
        default_json: "true",
    },
    Def {
        key: "files.autoSave",
        category: "Text Editor",
        label: "Auto Save",
        desc: "Controls auto-saving of dirty files: after a delay, when the editor (tab) loses focus, or when the window loses focus.",
        kind: Kind::Enum(AUTOSAVE_OPTS),
        default_json: "\"off\"",
    },
    Def {
        key: "files.autoSaveDelay",
        category: "Text Editor",
        label: "Auto Save Delay",
        desc: "Delay in milliseconds before a dirty file is auto-saved (used by afterDelay).",
        kind: Kind::Num {
            min: 100.0,
            max: 10000.0,
        },
        default_json: "1000",
    },
    Def {
        key: "simulation.clockRateMHz",
        category: "Simulation",
        label: "Clock Rate",
        desc: "Starting clock rate for the simulated design, in MHz.",
        kind: Kind::Num {
            min: 0.001,
            max: 500.0,
        },
        default_json: "1.0",
    },
    Def {
        key: "simulation.resetBeforeRun",
        category: "Simulation",
        label: "Reset Before Run",
        desc: "Reset the design before running a Python testbench.",
        kind: Kind::Bool,
        default_json: "true",
    },
    Def {
        key: "layout.componentGap",
        category: "Layout",
        label: "Component Gap",
        desc: "Minimum space between neighbouring chips.",
        kind: Kind::Num {
            min: 30.0,
            max: 200.0,
        },
        default_json: "60.0",
    },
    Def {
        key: "layout.pinSpacing",
        category: "Layout",
        label: "Pin Spacing",
        desc: "Distance between port pins on a chip edge.",
        kind: Kind::Num {
            min: 16.0,
            max: 48.0,
        },
        default_json: "24.0",
    },
    Def {
        key: "layout.wireSpacing",
        category: "Layout",
        label: "Wire Spacing",
        desc: "Distance between parallel wire lanes.",
        kind: Kind::Num {
            min: 3.0,
            max: 20.0,
        },
        default_json: "7.0",
    },
    Def {
        key: "layout.innerMargin",
        category: "Layout",
        label: "Inner Margin",
        desc: "Space kept inside a chip's left and right edges for its written port labels:                raises a leaf's schematic and holds its children off the copper.",
        kind: Kind::Num {
            min: 0.0,
            max: 400.0,
        },
        default_json: "110.0",
    },
    Def {
        key: "layout.innerPad",
        category: "Layout",
        label: "Inner Padding",
        desc: "Space kept inside a chip's top and bottom edges, below the title band.",
        kind: Kind::Num {
            min: 0.0,
            max: 120.0,
        },
        default_json: "12.0",
    },
    Def {
        key: "layout.foldCaseMuxes",
        category: "Layout",
        label: "Fold Case Multiplexers",
        desc: "Draw a case, an if ladder, or a `sel == k ? v :` ternary chain as the one \
               multiplexer synthesis builds for it, with the labels on the inputs they \
               choose, instead of a comparator and a two-way pick per arm.",
        kind: Kind::Bool,
        default_json: "true",
    },
    Def {
        key: "layout.stateDiagrams",
        category: "Layout",
        label: "State Diagrams",
        desc: "When a leaf module is a recognisable FSM (clocked state register plus a case \
               on that state), draw bubbles and arcs instead of the gate/mux schematic. Turn \
               off to see the circuit view of the same logic.",
        kind: Kind::Bool,
        default_json: "true",
    },
    Def {
        key: "layout.showLogicGates",
        category: "Layout",
        label: "Show Logic Gates",
        desc: "Draw internal logic gates inside leaf modules.",
        kind: Kind::Bool,
        default_json: "true",
    },
    Def {
        key: "layout.aspectRatio",
        category: "Layout",
        label: "Target Aspect Ratio",
        desc: "The width/height ratio the board aims for. A scope picks how many columns of \
               children — and a schematic how many columns of gates per logic level — land the \
               drawing nearest this shape, so a design that would otherwise run tall and thin \
               comes out square or a slightly wide rectangle. 1.0 is square, 1.6 is a wide \
               rectangle, 0 keeps the old count-only grid and one column per level.",
        kind: Kind::Num {
            min: 0.0,
            max: 10.0,
        },
        default_json: "1.4",
    },
    Def {
        key: "window.showBoard",
        category: "Appearance",
        label: "Show Board Panel",
        desc: "Show the FPGA board panel (build/deploy + on-board I/O simulation widgets).",
        kind: Kind::Bool,
        default_json: "false",
    },
    Def {
        key: "board.id",
        category: "Board",
        label: "Board",
        desc: "Board id used for compile/deploy and the I/O simulator (see the Board panel; leave empty to auto-detect).",
        kind: Kind::Str,
        default_json: "\"\"",
    },
    Def {
        key: "board.autoDetect",
        category: "Board",
        label: "Auto-Detect Board",
        desc: "Detect the board from apio.ini / a boards/ folder in the project when no board id is set.",
        kind: Kind::Bool,
        default_json: "true",
    },
    Def {
        key: "board.dragToMove",
        category: "Board",
        label: "Drag Chips To Move",
        desc: "Dragging a chip by its body moves it and records the offset as a \
               `// svboard: place <instance> <dx> <dy>` comment above the module header that \
               instantiates it. Dragging a flip-flop, mux or gate inside a visible schematic \
               does the same for that symbol, as `// svboard: gplace <id> <dx> <dy>` above the \
               module whose logic it is (the hover text shows the id). Off, every drag pans the board.",
        kind: Kind::Bool,
        default_json: "true",
    },
    Def {
        key: "board.valueLines",
        category: "Board",
        label: "Value Lines",
        desc: "How many lines the circuit board may break a value across. A bus wider than 8 bits is written on several lines so a 128-bit value does not make the chip as wide as its own message; what still will not fit shows an ellipsis that expands on mouseover. Set to 1 for one line.",
        kind: Kind::Num { min: 1.0, max: 8.0 },
        default_json: "4",
    },
    Def {
        key: "sim.resetHoldCycles",
        category: "Simulation",
        label: "Reset Hold Cycles",
        desc: "Clock cycles the Reset button holds a detected reset pin at its active level, then releases it. The pin is read from its name: `nrst`/`rst_n`/`resetn` are driven low, `rst`/`reset`/`areset` high. One cycle is what a board does coming out of power-up; 0 asserts and releases without stepping the clock.",
        kind: Kind::Num {
            min: 0.0,
            max: 1024.0,
        },
        default_json: "1",
    },
    Def {
        key: "board.valueWrapCols",
        category: "Board",
        label: "Value Line Width",
        desc: "Characters of a value per line on the circuit board before it is broken onto the next line.",
        kind: Kind::Num {
            min: 4.0,
            max: 60.0,
        },
        default_json: "14",
    },
];

/// A change produced by a settings row.
pub enum Action {
    /// Write this value into the selected scope.
    Set(Value),
    /// Remove the key (revert to the parent scope / default).
    Reset,
}

/// Draw one settings row (label + description + control + reset). Returns the
/// requested action, if the user changed something.
pub fn row(ui: &mut Ui, th: &Theme, def: &Def, doc: &Value) -> Option<Action> {
    let at = get_flat(doc, def.key).cloned();
    let shown = at.clone().unwrap_or_else(|| default_val(def));
    let mut act = None;
    let mut shown = shown;
    // keep numbers stable across frames when the row was just changed
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            let label = if at.is_some() {
                RichText::new(format!("● {}", def.label)).strong()
            } else {
                RichText::new(def.label).strong()
            };
            ui.label(label);
            ui.label(
                RichText::new(format!("{} — {}", def.key, def.desc))
                    .small()
                    .color(th.dim),
            );
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if at.is_some() && ui.small_button("reset").clicked() {
                act = Some(Action::Reset);
            }
            match &def.kind {
                Kind::Bool => {
                    let mut b = shown.as_bool().unwrap_or(false);
                    if ui.checkbox(&mut b, "").changed() {
                        act = Some(Action::Set(json!(b)));
                    }
                }
                Kind::Num { min, max } => {
                    let (min, max) = (*min, *max);
                    let mut x = shown.as_f64().unwrap_or(min).clamp(min, max);
                    if ui.add(egui::Slider::new(&mut x, min..=max)).changed() {
                        let x = x.clamp(min, max);
                        shown = json!(x);
                        act = Some(Action::Set(json!(x)));
                    }
                }
                Kind::Enum(opts) => {
                    let s = shown.as_str().unwrap_or("").to_string();
                    for (id, lab) in *opts {
                        if ui.selectable_label(s == *id, *lab).clicked() {
                            act = Some(Action::Set(json!(id)));
                        }
                    }
                }
                Kind::Str => {
                    let before = shown.as_str().unwrap_or("").to_string();
                    let mut s = before.clone();
                    let r = ui.add(
                        egui::TextEdit::singleline(&mut s)
                            .hint_text("(auto)")
                            .desired_width(150.0),
                    );
                    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if (r.lost_focus() || enter) && s != before {
                        act = Some(Action::Set(json!(s)));
                    }
                }
            }
        });
    });
    let _ = &shown;
    ui.add_space(2.0);
    ui.separator();
    act
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn global_config_points_at_a_temp_folder_under_tests() {
        // Guards the Open-Recent leak: `session::push_recent` and the theme
        // pref write the *global* files from headless UI tests, so during a
        // test run that whole directory has to be test-local - otherwise
        // `cargo test` fills the developer's real recent list with
        // `/tmp/svexplorer_*` fixtures.
        assert!(user_config_dir().starts_with(std::env::temp_dir()));
        assert_eq!(user_settings_path().parent().unwrap(), user_config_dir());
    }

    #[test]
    fn defaults_when_missing() {
        let s = Settings::from_json(&json!({}));
        let d = Settings::default();
        assert_eq!(s.font_size, d.font_size);
        assert_eq!(s.auto_save, AutoSave::Off);
        assert!(!s.theme_light);
    }

    #[test]
    fn dotted_and_nested_keys() {
        let v = json!({"editor.fontSize": 17.0, "files": {"autoSave": "afterDelay"}});
        let s = Settings::from_json(&v);
        assert_eq!(s.font_size, 17.0);
        assert_eq!(s.auto_save, AutoSave::AfterDelay);
    }

    /// The length of a pulsed reset lives in settings, so it has to survive the settings
    /// file: 0 is a legitimate value (assert and release without a cycle between), and a
    /// wild number is clamped rather than obeyed.
    #[test]
    fn the_reset_hold_length_comes_from_settings() {
        assert_eq!(Settings::default().reset_hold_cycles, 1);
        assert_eq!(
            Settings::from_json(&json!({"sim.resetHoldCycles": 3.0})).reset_hold_cycles,
            3
        );
        assert_eq!(
            Settings::from_json(&json!({"sim.resetHoldCycles": 0.0})).reset_hold_cycles,
            0,
            "0 means assert and release without stepping the clock"
        );
        assert_eq!(
            Settings::from_json(&json!({"sim.resetHoldCycles": -4.0})).reset_hold_cycles,
            0
        );
        assert_eq!(
            Settings::from_json(&json!({"sim.resetHoldCycles": 1e9})).reset_hold_cycles,
            1024,
            "a wild number is clamped, not obeyed"
        );
    }

    /// "The board reads cramped" is a thing people see, and what fixes it is the room a
    /// chip keeps inside its own edges — so both bands come from settings, and a wild
    /// number gets clamped rather than turned into a board nobody can read.
    #[test]
    fn the_room_inside_a_chip_comes_from_settings() {
        assert_eq!(Settings::default().inner_margin, 110.0);
        assert_eq!(Settings::default().inner_pad, 12.0);
        let s = Settings::from_json(&json!({"layout.innerMargin": 190.0, "layout.innerPad": 40.0}));
        assert_eq!((s.inner_margin, s.inner_pad), (190.0, 40.0));
        let s = Settings::from_json(&json!({"layout.innerMargin": -20.0, "layout.innerPad": 1e6}));
        assert_eq!(
            (s.inner_margin, s.inner_pad),
            (0.0, 120.0),
            "a wild number is clamped, not obeyed"
        );
    }

    /// The shape of the whole circuit is a setting too: a target width/height
    /// ratio the grid and the schematic fold toward. Square by intent,
    /// slightly-rectangular by choice, off by zero.
    #[test]
    fn the_layout_target_aspect_parses_and_clamps() {
        assert_eq!(Settings::default().layout_aspect, 1.4);
        let s = Settings::from_json(&json!({"layout.aspectRatio": 1.0}));
        assert_eq!(s.layout_aspect, 1.0, "square on request");
        let s = Settings::from_json(&json!({"layout.aspectRatio": 2.5}));
        assert_eq!(s.layout_aspect, 2.5, "a deliberately wide board");
        let s = Settings::from_json(&json!({"layout.aspectRatio": 0.0}));
        assert_eq!(
            s.layout_aspect, 0.0,
            "zero switches the old count-only rule back on"
        );
        let s = Settings::from_json(&json!({"layout.aspectRatio": -3.0}));
        assert_eq!(s.layout_aspect, 0.0);
        let s = Settings::from_json(&json!({"layout.aspectRatio": 99.0}));
        assert_eq!(s.layout_aspect, 10.0, "clamped, not obeyed");
        assert!(
            DEFS.iter().any(|d| d.key == "layout.aspectRatio"),
            "and it is a documented setting"
        );
    }

    #[test]
    fn merge_workspace_overrides_user() {
        let user = json!({"window.theme": "dark", "editor.fontSize": 11.0});
        let ws = json!({"editor.fontSize": 15.0});
        let m = merge_docs(&user, &ws);
        let s = Settings::from_json(&m);
        assert!(!s.theme_light);
        assert_eq!(s.font_size, 15.0);
    }

    #[test]
    fn set_remove_flat_round_trip() {
        let mut v = json!({"a.b": 1.0});
        set_flat(&mut v, "a.b", json!(2.0));
        assert_eq!(get_flat(&v, "a.b").unwrap().as_f64(), Some(2.0));
        remove_flat(&mut v, "a.b");
        assert!(get_flat(&v, "a.b").is_none());
    }

    #[test]
    fn every_def_parses_from_defaults_json() {
        let doc: Value = serde_json::from_str(&defaults_json()).unwrap();
        let s = Settings::from_json(&doc);
        assert_eq!(s, Settings::default());
        assert_eq!(DEFS.len(), doc.as_object().unwrap().len());
    }

    #[test]
    fn autosave_modes_round_trip() {
        for m in [
            AutoSave::Off,
            AutoSave::AfterDelay,
            AutoSave::OnFocusChange,
            AutoSave::OnWindowChange,
        ] {
            assert_eq!(AutoSave::parse(m.id()), m);
        }
    }
}
