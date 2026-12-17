//! Project session state and the global "Open Recent" list.
//!
//! A project session lives in `<project root>/.svboard/session.json` and
//! captures everything needed to reopen a project exactly as it was: which
//! files were open and which was active, source-vs-design view, which docked
//! panels were visible, the selected FPGA board, the waveform watch list (by
//! signal name) and the cwd of each terminal tab. It is saved on project
//! close / quit and, debounced, while you work — so reopening a folder (or
//! launching svboard again on the last design) restores the whole workspace.
//!
//! The "Open Recent" list is global (`~/.config/svboard/recent.json`): the most
//! recently opened project folders, newest first, so the File menu can offer a
//! quick jump back. Like `config.rs`, JSON is built and read with plain
//! `serde_json::Value` (no derive feature in this crate).

use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The per-project session document.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Session {
    /// Design entry files (the filelist/top passed to the simulator).
    pub design: Vec<String>,
    /// Editor tabs that were open.
    pub open_files: Vec<String>,
    /// The tab that had focus.
    pub active_file: Option<String>,
    /// True when the focused pane showed source (vs the circuit canvas).
    pub view_source: bool,
    /// True when the source and the circuit board shared the centre (split view).
    pub split_view: bool,
    /// Which side the board was on in the split view: right, or below.
    pub board_right: bool,
    /// Which view each open file was last left in — `source`, `board` or `both`. The
    /// middle area shows one thing at a time, but *what* it shows belongs to the file you
    /// are looking at: switching files in the tree or clicking another tab used to leave
    /// you in whatever view the last button press had put up.
    pub view_modes: BTreeMap<String, String>,
    /// Active editor pane id (best-effort; panes are rebuilt lazily).
    pub active_pane: u32,
    /// Docked panel visibility.
    pub show_browser: bool,
    pub show_console: bool,
    pub show_waves: bool,
    /// Whether the waveform panel was last living in its own window rather than
    /// docked along the bottom. Like `splitView`, this is window state, not a
    /// setting: it describes where the panel was, not whether it is on.
    pub waves_detached: bool,
    /// Whether the circuit board was last in its own window (Python
    /// `board_window`, or a close-docked popover). Absent in older sessions.
    pub board_detached: bool,
    pub show_inspector: bool,
    pub show_board: bool,
    pub show_extensions: bool,
    /// Selected FPGA board id.
    pub board_id: Option<String>,
    /// Waveform signals, by display name, restored against the design they came
    /// from, together with the display settings that made the row readable.
    pub waveforms: Vec<WaveView>,
    /// Working directory of each terminal tab.
    pub terminals: Vec<String>,
    /// Last used simulation step rate (MHz).
    pub rate_mhz: Option<f64>,
}

/// One remembered waveform row: which signal, and how it was being displayed.
///
/// The name is what gets resolved against the freshly loaded design; the base and
/// invert are the difference between "I set that row to hex two days ago" and
/// "the panel came back with a wall of decimals". A session written before this
/// existed stores just the name as a bare string, and still loads.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WaveView {
    pub name: String,
    /// The base as `waves::Fmt::label` spells it (`hex`, `signed`, …). `None`
    /// means "whatever the panel picks".
    pub base: Option<String>,
    pub invert: bool,
    /// A short name for the gutter. The row is still *found* by `name`: a label
    /// is display, not identity, so renaming a row cannot orphan it.
    pub alias: Option<String>,
    /// Palette slot the row was drawn in. An index rather than a colour value,
    /// so the row matches the board's palette after a theme change too.
    pub color: Option<usize>,
}

impl From<&str> for WaveView {
    fn from(name: &str) -> Self {
        WaveView {
            name: name.to_string(),
            ..Default::default()
        }
    }
}

fn wave_views(v: Option<&Value>) -> Vec<WaveView> {
    v.and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|x| match x {
                    // the old shape: just a name
                    Value::String(name) => Some(WaveView::from(name.as_str())),
                    Value::Object(o) => {
                        o.get("name").and_then(Value::as_str).map(|name| WaveView {
                            name: name.to_string(),
                            base: o.get("base").and_then(Value::as_str).map(String::from),
                            invert: o.get("invert").and_then(Value::as_bool).unwrap_or(false),
                            alias: o.get("alias").and_then(Value::as_str).map(String::from),
                            color: o.get("color").and_then(Value::as_u64).map(|c| c as usize),
                        })
                    }
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default()
}

fn strs(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default()
}
fn opt_str(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str).map(String::from)
}
fn boolean(v: Option<&Value>, d: bool) -> bool {
    v.and_then(Value::as_bool).unwrap_or(d)
}
/// A `{path: view}` object: which view each open file was left in. Anything that is not
/// a pair of strings is skipped rather than trusted.
fn mode_map(v: Option<&Value>) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    if let Some(o) = v.and_then(Value::as_object) {
        for (k, val) in o {
            if let Some(m) = val.as_str() {
                out.insert(k.clone(), m.to_string());
            }
        }
    }
    out
}

impl Session {
    fn path(root: &Path) -> PathBuf {
        root.join(".svboard").join("session.json")
    }

    /// Serialize to a pretty JSON string.
    pub fn to_json(&self) -> String {
        let v = json!({
            "design": self.design,
            "openFiles": self.open_files,
            "activeFile": self.active_file,
            "viewSource": self.view_source,
            "splitView": self.split_view,
            "boardRight": self.board_right,
            "viewModes": self.view_modes,
            "activePane": self.active_pane,
            "panels": {
                "browser": self.show_browser,
                "console": self.show_console,
                "waves": self.show_waves,
                "wavesDetached": self.waves_detached,
                "boardDetached": self.board_detached,
                "inspector": self.show_inspector,
                "board": self.show_board,
                "extensions": self.show_extensions,
            },
            "boardId": self.board_id,
            "waveforms": self
                .waveforms
                .iter()
                .map(|w| {
                    serde_json::json!({
                        "name": w.name,
                        "base": w.base,
                        "invert": w.invert,
                        "alias": w.alias,
                        "color": w.color,
                    })
                })
                .collect::<Vec<_>>(),
            "terminals": self.terminals,
            "rateMhz": self.rate_mhz,
        });
        serde_json::to_string_pretty(&v).unwrap_or_default()
    }

    /// Parse a session document produced by `to_json`.
    pub fn from_json(text: &str) -> Option<Session> {
        let v: Value = serde_json::from_str(text).ok()?;
        let p = v.get("panels").cloned().unwrap_or(Value::Null);
        Some(Session {
            design: strs(v.get("design")),
            open_files: strs(v.get("openFiles")),
            active_file: opt_str(v.get("activeFile")),
            view_source: boolean(v.get("viewSource"), false),
            split_view: boolean(v.get("splitView"), false),
            board_right: boolean(v.get("boardRight"), true),
            view_modes: mode_map(v.get("viewModes")),
            active_pane: v.get("activePane").and_then(Value::as_u64).unwrap_or(0) as u32,
            show_browser: boolean(p.get("browser"), true),
            show_console: boolean(p.get("console"), false),
            show_waves: boolean(p.get("waves"), true),
            waves_detached: boolean(p.get("wavesDetached"), false),
            board_detached: boolean(p.get("boardDetached"), false),
            show_inspector: boolean(p.get("inspector"), true),
            show_board: boolean(p.get("board"), false),
            show_extensions: boolean(p.get("extensions"), false),
            board_id: opt_str(v.get("boardId")),
            waveforms: wave_views(v.get("waveforms")),
            terminals: strs(v.get("terminals")),
            rate_mhz: v.get("rateMhz").and_then(Value::as_f64),
        })
    }

    /// Write the session under `<root>/.svboard/session.json` (created as needed).
    pub fn save(root: &Path, s: &Session) -> Result<(), String> {
        let p = Session::path(root);
        std::fs::create_dir_all(p.parent().unwrap_or(root)).map_err(|e| format!("mkdir: {e}"))?;
        std::fs::write(&p, s.to_json()).map_err(|e| format!("write session: {e}"))
    }

    /// Read a stored session, if present and parseable.
    pub fn load(root: &Path) -> Option<Session> {
        Session::from_json(&std::fs::read_to_string(Session::path(root)).ok()?)
    }
}

// ---------------------------------------------------------------------------
// Recent projects (global)
// ---------------------------------------------------------------------------

/// One recent entry: a project folder plus the design files last opened there.
#[derive(Clone, Debug, PartialEq)]
pub struct Recent {
    pub root: String,
    pub design: Vec<String>,
}

fn recent_path() -> PathBuf {
    crate::config::user_settings_path()
        .parent()
        .map(|p| p.join("recent.json"))
        .unwrap_or_else(|| PathBuf::from("svboard-recent.json"))
}

/// All recent projects, newest first.
pub fn recent() -> Vec<Recent> {
    match std::fs::read_to_string(recent_path()) {
        Ok(t) => {
            let v: Value = serde_json::from_str(&t).unwrap_or(Value::Array(vec![]));
            v.as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|e| {
                            e.get("root").and_then(Value::as_str).map(|root| Recent {
                                root: root.to_string(),
                                design: strs(e.get("design")),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default()
        }
        Err(_) => Vec::new(),
    }
}

/// Record a project as most-recent (dedup by path, cap 10).
pub fn push_recent(root: &Path, design: &[String]) {
    let root = root.to_string_lossy().to_string();
    let mut list = recent();
    if let Some(pos) = list.iter().position(|r| r.root == root) {
        list.remove(pos);
    }
    list.insert(
        0,
        Recent {
            root,
            design: design.to_vec(),
        },
    );
    list.truncate(10);
    let v: Vec<Value> = list
        .iter()
        .map(|r| json!({ "root": r.root, "design": r.design }))
        .collect();
    let _ = std::fs::create_dir_all(recent_path().parent().unwrap_or(Path::new(".")));
    let _ = std::fs::write(
        recent_path(),
        serde_json::to_string_pretty(&Value::Array(v)).unwrap_or_default(),
    );
}

/// Forget all recent projects.
pub fn clear_recent() {
    let _ = std::fs::remove_file(recent_path());
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn tmp() -> PathBuf {
        let n = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let d = std::env::temp_dir().join(format!("svboard-session-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    /// A session written before per-file views existed has no `viewModes` entry, and a
    /// session written after may carry one an older reader does not care about: both load.
    #[test]
    fn view_modes_survive_a_session_and_an_older_file_loads_without_them() {
        let mut s = Session {
            open_files: vec!["top.sv".into(), "sub.sv".into()],
            active_file: Some("sub.sv".into()),
            ..Default::default()
        };
        s.view_modes.insert("top.sv".into(), "source".to_string());
        s.view_modes.insert("sub.sv".into(), "both".to_string());
        let got = Session::from_json(&s.to_json()).expect("parse");
        assert_eq!(got.view_modes, s.view_modes);
        let old = Session::from_json(r#"{"openFiles":["a.sv"],"viewSource":true}"#).expect("parse");
        assert!(old.view_modes.is_empty(), "an older session has none");
        // anything that is not a pair of strings is skipped, not trusted
        let odd = Session::from_json(r#"{"viewModes":{"a.sv":"board","b.sv":7}}"#).expect("parse");
        assert_eq!(odd.view_modes.len(), 1);
    }

    #[test]
    fn session_roundtrip() {
        let s = Session {
            design: vec!["design.f".into()],
            open_files: vec!["a.sv".into(), "b.py".into()],
            active_file: Some("b.py".into()),
            view_source: true,
            split_view: true,
            board_right: false,
            show_inspector: false,
            board_id: Some("microphase-a7-lite".into()),
            waveforms: vec!["clk".into(), "rst_n".into()],
            terminals: vec!["/tmp/x".into()],
            rate_mhz: Some(1.0),
            ..Default::default()
        };
        let got = Session::from_json(&s.to_json()).expect("parse");
        assert_eq!(got, s);
    }

    #[test]
    fn session_file_roundtrip_on_disk() {
        let d = tmp();
        let s = Session {
            design: vec!["top.sv".into()],
            show_waves: false,
            waves_detached: true,
            ..Default::default()
        };
        Session::save(&d, &s).expect("save");
        assert!(Session::path(&d).is_file());
        let got = Session::load(&d).expect("load");
        assert_eq!(got, s);
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn load_missing_is_none() {
        let d = tmp();
        assert!(Session::load(&d).is_none());
    }

    #[test]
    fn session_is_underscore_folder() {
        let d = tmp();
        Session::save(&d, &Session::default()).unwrap();
        let rel = Session::path(&d).strip_prefix(&d).unwrap().to_path_buf();
        assert_eq!(rel, PathBuf::from(".svboard").join("session.json"));
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn defaults_when_fields_absent() {
        let got = Session::from_json("{}").expect("empty parses");
        assert!(got.show_inspector); // panels default visible
        assert!(!got.waves_detached); // a session predating detach loads docked
        assert!(!got.board_detached);
        assert!(got.waveforms.is_empty());
        assert_eq!(got.active_file, None);
    }

    #[test]
    fn wave_rows_keep_their_display_settings_across_a_session() {
        let s = Session {
            waveforms: vec![
                WaveView::from("clk"),
                WaveView {
                    name: "u_sub.q".into(),
                    base: Some("signed".into()),
                    invert: true,
                    alias: Some("dout".into()),
                    color: Some(3),
                },
            ],
            ..Default::default()
        };
        let text = s.to_json();
        assert!(text.contains("\"base\": \"signed\""), "{text}");
        let got = Session::from_json(&text).expect("parses");
        assert_eq!(got, s, "a row's base and invert survive the file");

        // a session written before display settings existed stored bare names;
        // that shape still loads, with the panel's own defaults
        let old = r#"{"design":["t.sv"],"waveforms":["clk","u_sub.q"]}"#;
        let got = Session::from_json(old).expect("an older session still loads");
        assert_eq!(got.waveforms.len(), 2);
        assert_eq!(got.waveforms[1].name, "u_sub.q");
        assert_eq!(got.waveforms[1].base, None);
        assert!(!got.waveforms[1].invert);
    }
}
