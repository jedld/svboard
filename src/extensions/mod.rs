//! A VS Code–style extension framework for svboard.
//!
//! Just like VS Code distinguishes *contribution points* (`customEditors`,
//! services) from *manifests* (`package.json`), svboard extensions are split
//! into:
//!
//! * **Code** — compiled into the binary (`BUILTINS` below). Rust cannot load
//!   native plugins at runtime, so only built-in extensions provide
//!   implementations; this mirrors the "extension host owns the code" model.
//! * **Manifests** — flat JSON files (`extension.json`) dropped into
//!   `~/.config/svboard/extensions/<ext>/extension.json` (user scope) or
//!   `<project root>/.svboard/extensions/<ext>/extension.json` (workspace
//!   scope, wins over user). A manifest with the same `id` as a built-in
//!   **reconfigures** it: override the `selector` glob and/or `enabled`.
//!   Manifests for unknown ids are listed (with their selector) so the
//!   Extensions panel can report them.
//!
//! Two contribution kinds are supported:
//!
//! * `customEditors` — a custom editor replaces the text editor for files
//!   matching a selector glob (e.g. `**/*.pdf` → the built-in PDF viewer).
//! * `services` — headless contributors polled once per UI frame
//!   (e.g. the file-watcher that reloads files changed on disk).
//!
//! The [`Host`] is the per-app extension host: it owns the merged
//! [`Registry`], one open-editor instance per path, and the running service
//! instances. `main.rs` asks it whether a tab is handled (`render`) and
//! pumps `poll_services` from its frame loop.

pub mod filewatch;
pub mod image;
pub mod markdown;
pub mod pdf;

use crate::theme::Theme;
use eframe::egui::{self, Context};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// One built-in extension: identity + contribution factories.
pub struct Builtin {
    pub id: &'static str,
    pub name: &'static str,
    pub desc: &'static str,
    /// `customEditors` selector glob (none = not a custom editor).
    pub selector: Option<&'static str>,
    /// Tab icon contributed for files this extension handles (rgb triple).
    pub icon: Option<(crate::theme::Icon, Option<[u8; 3]>)>,
    pub editor: Option<fn() -> Box<dyn CustomEditor>>,
    pub service: Option<fn() -> Box<dyn Service>>,
}

/// Every built-in extension, in display order. Later entries do not override
/// earlier ones — same-id *manifests* override, see [`Registry::load`].
pub static BUILTINS: &[Builtin] = &[
    Builtin {
        id: "svboard.pdf",
        name: "PDF Viewer",
        desc: "Render PDF documents (exercise sheets, datasheets…) inside an editor tab.",
        selector: Some("*.pdf"),
        icon: Some((crate::theme::Icon::File, Some([0xE2, 0x4A, 0x3A]))),
        editor: Some(pdf::factory),
        service: None,
    },
    Builtin {
        id: "svboard.image",
        name: "Image Viewer",
        desc: "View raster images (png, jpg, gif, webp, bmp, tiff…) with zoom, pan and pixel info.",
        selector: Some(
            "*.{png,jpg,jpeg,gif,webp,bmp,tif,tiff,ico,dds,tga,pnm,ppm,pgm,pbm,hdr,qoi,ff,svg}",
        ),
        icon: Some((crate::theme::Icon::Image, Some([0x8A, 0x4F, 0xBE]))),
        editor: Some(image::factory),
        service: None,
    },
    Builtin {
        id: "svboard.markdown",
        name: "Markdown Preview",
        desc: "Render Markdown — GFM tables, task lists, code blocks, footnotes and inline images — inside an editor tab.",
        selector: Some("*.{md,markdown,mdown,mkdn,mkd}"),
        icon: Some((crate::theme::Icon::File, Some([0x42, 0xA5, 0xF5]))),
        editor: Some(markdown::factory),
        service: None,
    },
    Builtin {
        id: "svboard.filewatch",
        name: "File Watcher",
        desc: "Watch open files for external edits and revert clean buffers to disk.",
        selector: None,
        icon: None,
        editor: None,
        service: Some(filewatch::factory),
    },
];

/// A file view contributed by an extension instead of the text editor.
pub trait CustomEditor: Send + Sync {
    /// Create a per-file editing instance.
    fn open(&self, path: &str) -> Result<Box<dyn EditorInstance>, String>;
}

/// One open instance of a custom editor (like VS Code's `CustomTextEditor`).
pub trait EditorInstance: Send {
    /// Draw the editor body into `ui`. Return true to claim keyboard focus.
    fn view(&mut self, ui: &mut egui::Ui, th: &Theme, ctx: &Context) -> bool;
    /// Local link clicks the instance has queued (markdown links to files),
    /// drained by the app so it can open them in the editor.
    fn take_local_links(&mut self) -> Vec<String> {
        Vec::new()
    }
}

/// A headless extension contribution polled from the UI frame loop.
pub trait Service: Send {
    fn poll(&mut self, cx: &mut FrameCtx);
    /// Fired after a file has been saved through the editor, so watchers can
    /// re-sync their stamps and do not treat our own save as an external edit.
    fn note_saved(&mut self, _path: &str) {}
}

/// Everything a service may touch in one frame, borrowed from `App`.
pub struct FrameCtx<'a> {
    /// egui input time (seconds).
    pub now: f64,
    pub egui: &'a Context,
    /// Every path currently open in any pane.
    pub open_files: &'a [String],
    pub dirty: &'a HashSet<String>,
    pub src_cache: &'a mut HashMap<String, String>,
    /// Status bar line the extension may write to.
    pub status: &'a mut String,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Source {
    Builtin,
    User,
    Workspace,
}

/// A merged extension: built-in defaults + manifest overrides + enable state.
pub struct Extension {
    pub id: String,
    pub name: String,
    pub desc: String,
    /// Active `customEditors` selector glob, if any.
    pub selector: Option<String>,
    /// Tab icon (built-in shape; manifests may recolor with `"icon_color"`).
    pub icon: Option<(crate::theme::Icon, Option<egui::Color32>)>,
    pub enabled: bool,
    pub source: Source,
    /// Where the manifest override was found, if any.
    pub manifest: Option<PathBuf>,
    /// A manifest existed but no built-in code matches this id.
    pub unimplemented: bool,
    editor: Option<Box<dyn CustomEditor>>,
    service: Option<fn() -> Box<dyn Service>>,
}

/// Which scope files live in (workspace wins over user).
fn scan_dir(base: &Path, source: Source, exts: &mut Vec<Extension>) {
    let Ok(rd) = std::fs::read_dir(base) else {
        return;
    };
    for e in rd.filter_map(|e| e.ok()) {
        let dir = e.path();
        let mf = dir.join("extension.json");
        if !mf.is_file() {
            continue;
        }
        let Ok(txt) = std::fs::read_to_string(&mf) else {
            continue;
        };
        let Ok(v) = serde_json::from_str::<Value>(&txt) else {
            continue;
        };
        let Some(id) = v.get("id").and_then(Value::as_str) else {
            continue;
        };
        // Apply the manifest on top of a matching entry, or append as new.
        if let Some(x) = exts.iter_mut().find(|x| x.id == id) {
            if let Some(s) = v.get("selector").and_then(Value::as_str) {
                x.selector = Some(s.to_string());
            }
            if let Some(n) = v.get("name").and_then(Value::as_str) {
                x.name = n.to_string();
            }
            if let Some(d) = v.get("description").and_then(Value::as_str) {
                x.desc = d.to_string();
            }
            if let Some(en) = v.get("enabled").and_then(Value::as_bool) {
                x.enabled = en;
            }
            if let Some(hex) = v.get("icon_color").and_then(Value::as_str)
                && let Some(c) = parse_hex_color(hex)
                && let Some((ic, _)) = x.icon
            {
                x.icon = Some((ic, Some(c)));
            }
            x.source = source;
            x.manifest = Some(mf);
        } else {
            exts.push(Extension {
                id: id.to_string(),
                name: v
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or(id)
                    .to_string(),
                desc: v
                    .get("description")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                selector: v
                    .get("selector")
                    .and_then(Value::as_str)
                    .map(|s| s.to_string()),
                icon: v
                    .get("icon_color")
                    .and_then(Value::as_str)
                    .and_then(parse_hex_color)
                    .map(|c| (crate::theme::Icon::File, Some(c))),
                enabled: v.get("enabled").and_then(Value::as_bool).unwrap_or(true),
                source,
                manifest: Some(mf),
                unimplemented: true,
                editor: None,
                service: None,
            });
        }
    }
}

/// Parse `#rrggbb` / `rrggbb` into a color (manifest `icon_color`).
fn parse_hex_color(s: &str) -> Option<egui::Color32> {
    let s = s.trim().trim_start_matches('#');
    if s.len() != 6 {
        return None;
    }
    let v = u32::from_str_radix(s, 16).ok()?;
    Some(egui::Color32::from_rgb(
        ((v >> 16) & 0xFF) as u8,
        ((v >> 8) & 0xFF) as u8,
        (v & 0xFF) as u8,
    ))
}

/// Persisted on/off state for every extension id (user scope).
pub struct State {
    path: PathBuf,
    disabled: HashSet<String>,
}

impl State {
    /// Read persisted enable/disable state from a specific file.
    fn at(path: &Path) -> State {
        let path = path.to_path_buf();
        let mut disabled = HashSet::new();
        if let Ok(Ok(Value::Object(m))) =
            std::fs::read_to_string(&path).map(|t| serde_json::from_str::<Value>(&t))
        {
            for (id, en) in m {
                if en.as_bool() == Some(false) {
                    disabled.insert(id);
                }
            }
        }
        State { path, disabled }
    }

    fn save(&self, exts: &[Extension]) {
        let mut m = serde_json::Map::new();
        for x in exts {
            m.insert(x.id.clone(), Value::Bool(x.enabled));
        }
        let _ = std::fs::create_dir_all(self.path.parent().unwrap_or(Path::new(".")));
        let _ = std::fs::write(
            &self.path,
            serde_json::to_string_pretty(&Value::Object(m)).unwrap_or_default(),
        );
    }
}

fn state_path() -> PathBuf {
    crate::config::user_settings_path()
        .parent()
        .map(|p| p.join("extensions.json"))
        .unwrap_or_else(|| PathBuf::from("svboard-extensions.json"))
}

/// Registry of all known extensions, merged from built-ins + manifest scopes.
pub struct Registry {
    pub exts: Vec<Extension>,
    state: State,
}

impl Registry {
    /// Scan the real user + workspace scopes and load the persisted state.
    pub fn load(ws_root: Option<&Path>) -> Registry {
        let user_dir = crate::config::user_settings_path()
            .parent()
            .map(|p| p.join("extensions"))
            .unwrap_or_else(|| PathBuf::from("svboard-extensions"));
        let state_path = state_path();
        Registry::scan(&user_dir, ws_root, &state_path)
    }

    /// Built-ins + manifest scopes + persisted enable state. Parameterized
    /// over the scope/state paths so the unit tests are hermetic (they never
    /// touch the real `~/.config/svboard`).
    pub fn scan(user_dir: &Path, ws_root: Option<&Path>, state_path: &Path) -> Registry {
        let mut exts: Vec<Extension> = BUILTINS
            .iter()
            .map(|b| Extension {
                id: b.id.to_string(),
                name: b.name.to_string(),
                desc: b.desc.to_string(),
                selector: b.selector.map(|s| s.to_string()),
                icon: b
                    .icon
                    .map(|(ic, c)| (ic, c.map(|[r, g, bl]| egui::Color32::from_rgb(r, g, bl)))),
                enabled: true,
                source: Source::Builtin,
                manifest: None,
                unimplemented: false,
                editor: b.editor.map(|f| f()),
                service: b.service,
            })
            .collect();
        scan_dir(user_dir, Source::User, &mut exts);
        if let Some(r) = ws_root {
            scan_dir(&r.join(".svboard/extensions"), Source::Workspace, &mut exts);
        }
        let state = State::at(state_path);
        for x in exts.iter_mut() {
            if state.disabled.contains(&x.id) {
                x.enabled = false;
            }
        }
        Registry { exts, state }
    }

    /// The enabled custom-editor extension that should render `path`
    /// (last/outermost scope wins, like VS Code's priority ordering).
    pub fn editor_for(&self, path: &str) -> Option<&Extension> {
        self.exts.iter().rev().find(|x| {
            x.enabled
                && x.editor.is_some()
                && x.selector
                    .as_deref()
                    .is_some_and(|s| selector_matches(s, path))
        })
    }

    /// True when an enabled extension takes over rendering for `path`.
    pub fn handles(&self, path: &str) -> bool {
        self.editor_for(path).is_some()
    }

    /// Tab icon contributed by the extension that handles `path`.
    pub fn icon_for(&self, path: &str) -> Option<(crate::theme::Icon, Option<egui::Color32>)> {
        self.editor_for(path).and_then(|x| x.icon)
    }

    pub fn set_enabled(&mut self, id: &str, on: bool) {
        if let Some(x) = self.exts.iter_mut().find(|x| x.id == id) {
            x.enabled = on;
        }
        self.state.disabled = self
            .exts
            .iter()
            .filter(|x| !x.enabled)
            .map(|x| x.id.clone())
            .collect();
        self.state.save(&self.exts);
    }
}

/// Does extension `selector` match `path`? Globs follow VS Code semantics in
/// miniature: a pattern with no `/` matches the file name; otherwise it
/// matches the whole path. `*` matches any run of characters (including `/`
/// for simplicity, so `**/*.pdf` ≡ `*.pdf` when matched on the name).
/// `{a,b,c}` matches any one of the comma-separated alternatives, so
/// `*.{png,jpg}` covers both extensions.
pub fn selector_matches(sel: &str, path: &str) -> bool {
    let hay = path.to_ascii_lowercase();
    let pat = expand_braces(&sel.to_ascii_lowercase());
    let target = if pat.iter().any(|p| p.contains('/')) {
        &hay[..]
    } else {
        hay.rsplit('/').next().unwrap_or(&hay)
    };
    pat.iter().any(|p| glob(p, target))
}

/// Expand `{a,b}` groups into one pattern per alternative (Cartesian product
/// over successive groups; unclosed `{` or empty groups are kept literal).
fn expand_braces(pat: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut it = pat.chars().peekable();
    while let Some(c) = it.next() {
        if c != '{' {
            for p in out.iter_mut() {
                p.push(c);
            }
            continue;
        }
        // collect until the matching '}', tracking nested braces
        let mut body = String::new();
        let mut depth = 1usize;
        let mut broken = true;
        for c in it.by_ref() {
            match c {
                '{' => depth += 1,
                '}' if depth > 1 => depth -= 1,
                '}' => {
                    broken = false;
                    break;
                }
                _ => {}
            }
            body.push(c);
        }
        let alts: Vec<&str> = body.split(',').collect();
        if broken || alts.len() < 2 || alts.iter().any(|a| a.is_empty()) {
            for p in out.iter_mut() {
                p.push('{');
                p.push_str(&body);
                p.push('}');
            }
            continue;
        }
        let mut next = Vec::with_capacity(out.len() * alts.len());
        for p in &out {
            for a in &alts {
                next.push(format!("{p}{a}"));
            }
        }
        out = next;
    }
    out
}

fn glob(pat: &str, s: &str) -> bool {
    let p: Vec<char> = pat.chars().collect();
    let t: Vec<char> = s.chars().collect();
    glob_at(&p, 0, &t, 0)
}

fn glob_at(p: &[char], mut pi: usize, t: &[char], mut ti: usize) -> bool {
    while pi < p.len() {
        match p[pi] {
            '*' => {
                // greedy-lite: try the shortest consumption first
                for k in ti..=t.len() {
                    if glob_at(p, pi + 1, t, k) {
                        return true;
                    }
                }
                return false;
            }
            '?' => {
                if ti >= t.len() {
                    return false;
                }
                pi += 1;
                ti += 1;
            }
            c => {
                if ti >= t.len() || t[ti] != c {
                    return false;
                }
                pi += 1;
                ti += 1;
            }
        }
    }
    ti == t.len()
}

/// An open custom editor instance: which extension created it + its state.
struct Opened {
    ext_id: String,
    inst: Box<dyn EditorInstance>,
}

/// The per-app extension host: registry + open instances + live services.
pub struct Host {
    pub reg: Registry,
    opened: HashMap<String, Opened>,
    services: Vec<(String, Box<dyn Service>)>,
}

impl Host {
    pub fn load(ws_root: Option<&Path>) -> Host {
        Host::new(Registry::load(ws_root))
    }

    /// Build a host from a (test-constructed) registry.
    pub fn new(reg: Registry) -> Host {
        let services = reg
            .exts
            .iter()
            .filter(|x| x.enabled)
            .filter_map(|x| x.service.map(|f| (x.id.clone(), f())))
            .collect();
        Host {
            reg,
            opened: HashMap::new(),
            services,
        }
    }

    /// Point the registry at a new workspace root (re-merges manifests and
    /// rebuilds services; open instances are re-keyed by the caller).
    pub fn rescan(&mut self, ws_root: Option<&Path>) {
        self.reg = Registry::load(ws_root);
        self.services = self
            .reg
            .exts
            .iter()
            .filter(|x| x.enabled)
            .filter_map(|x| x.service.map(|f| (x.id.clone(), f())))
            .collect();
        // drop instances whose extension was disabled
        self.opened
            .retain(|_, o| self.reg.exts.iter().any(|x| x.id == o.ext_id && x.enabled));
    }

    /// True when an extension takes over rendering for `path`.
    pub fn handles(&self, path: &str) -> bool {
        self.reg.handles(path)
    }

    /// Render `path` through its extension editor. Returns `None` when no
    /// extension handles the file (caller falls back to the text editor),
    /// otherwise `Some(claims_focus)`.
    pub fn render(
        &mut self,
        path: &str,
        ui: &mut egui::Ui,
        th: &Theme,
        ctx: &Context,
    ) -> Option<bool> {
        if !self.opened.contains_key(path) {
            let ext = self.reg.editor_for(path)?;
            let ext_id = ext.id.clone();
            let inst = match ext.editor.as_ref().unwrap().open(path) {
                Ok(i) => i,
                Err(e) => Box::new(ErrorInstance { msg: e }),
            };
            self.opened
                .insert(path.to_string(), Opened { ext_id, inst });
        }
        let o = self.opened.get_mut(path)?;
        Some(o.inst.view(ui, th, ctx))
    }

    /// Forget the instance for a closed file.
    pub fn close(&mut self, path: &str) {
        self.opened.remove(path);
    }

    /// Drain the local links the custom editor for `path` queued (markdown
    /// link clicks), so the app can open them in the editor.
    pub fn take_local_links(&mut self, path: &str) -> Vec<String> {
        self.opened
            .get_mut(path)
            .map(|o| o.inst.take_local_links())
            .unwrap_or_default()
    }

    /// Re-key the instance after a rename.
    pub fn rename(&mut self, old: &str, new: &str) {
        if let Some(o) = self.opened.remove(old) {
            self.opened.insert(new.to_string(), o);
        }
    }

    /// Drop all instances + services of one extension (after enable/disable).
    pub fn reload_extension(&mut self, id: &str) {
        self.opened.retain(|_, o| o.ext_id != id);
        self.services.retain(|(sid, _)| sid != id);
        if let Some(x) = self.reg.exts.iter().find(|x| x.id == id)
            && x.enabled
            && let Some(f) = x.service
        {
            self.services.push((id.to_string(), f()));
        }
    }

    pub fn poll_services(&mut self, cx: &mut FrameCtx) {
        for (_, s) in self.services.iter_mut() {
            s.poll(cx);
        }
    }

    /// Broadcast a "saved through the editor" event to all services.
    pub fn note_saved(&mut self, path: &str) {
        for (_, s) in self.services.iter_mut() {
            s.note_saved(path);
        }
    }

    /// The Extensions panel (VS Code "Extensions" view): every known
    /// extension with an enable checkbox and its active selector.
    pub fn panel(&mut self, ui: &mut egui::Ui, th: &Theme) {
        let ids: Vec<String> = self.reg.exts.iter().map(|x| x.id.clone()).collect();
        for id in ids {
            let Some(x) = self.reg.exts.iter().find(|x| x.id == id) else {
                continue;
            };
            let (on, sel, src, desc, unimpl) = (
                x.enabled,
                x.selector.clone(),
                x.source,
                x.desc.clone(),
                x.unimplemented,
            );
            let src_tag = match src {
                Source::Builtin => "built-in",
                Source::User => "user",
                Source::Workspace => "workspace",
            };
            ui.horizontal(|ui| {
                let mut on = on;
                if ui.checkbox(&mut on, id.as_str()).changed() {
                    self.reg.set_enabled(&id, on);
                    self.reload_extension(&id);
                }
                ui.label(egui::RichText::new(src_tag).weak().small());
                if unimpl {
                    ui.label(
                        egui::RichText::new("no implementation")
                            .color(th.warn)
                            .small(),
                    );
                }
                if let Some(s) = sel {
                    ui.label(egui::RichText::new(format!("selector: {s}")).weak().small());
                }
            });
            if !desc.is_empty() {
                ui.horizontal(|ui| {
                    ui.add_space(18.0);
                    ui.label(egui::RichText::new(desc).weak().small());
                });
            }
        }
    }
}

/// Fallback instance shown when a custom editor fails to open a file.
struct ErrorInstance {
    msg: String,
}

impl EditorInstance for ErrorInstance {
    fn view(&mut self, ui: &mut egui::Ui, th: &Theme, _ctx: &Context) -> bool {
        ui.add_space(20.0);
        ui.vertical_centered(|ui| {
            ui.label(egui::RichText::new("Cannot open file").color(th.warn));
            ui.label(egui::RichText::new(&self.msg).color(th.dim));
        });
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selectors_match_like_vscode() {
        assert!(selector_matches("*.pdf", "/a/b/Doc.PDF"));
        assert!(selector_matches("**/*.pdf", "/a/b/doc.pdf"));
        assert!(!selector_matches("*.pdf", "doc.sv"));
        assert!(selector_matches("*.sv", "x.sv"));
        assert!(selector_matches("**/boards/*.json", "/p/boards/b.json"));
        assert!(!selector_matches("**/boards/*.json", "/p/b.json"));
        assert!(selector_matches("tb?.py", "tb1.py"));
        assert!(!selector_matches("tb?.py", "tb11.py"));
        assert!(selector_matches("*.{png,jpg}", "photo.JPG"));
        assert!(selector_matches("*.{png,jpg}", "photo.png"));
        assert!(!selector_matches("*.{png,jpg}", "photo.sv"));
        assert!(selector_matches("*.png", "a.png"));
    }

    #[test]
    fn builtin_registry_resolves_images() {
        let d = sandbox();
        let r = Registry::scan(&d.join("user"), None, &d.join("state.json"));
        assert!(r.handles("/tmp/plot/output.png"));
        assert!(r.handles("/tmp/Plot.jpeg"));
        assert!(r.handles("/tmp/icon.svg"));
        assert!(!r.handles("/tmp/sim/run.py"));
        assert_eq!(r.editor_for("/x/y.png").unwrap().id, "svboard.image");
        assert!(r.icon_for("/x/y.png").is_some());
        std::fs::remove_dir_all(&d).ok();
    }

    /// A fully isolated scope tree under a temp dir: user manifests,
    /// workspace manifests and a scratch state file.
    fn sandbox() -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "svboard-ext-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("user")).unwrap();
        d
    }

    #[test]
    fn builtin_registry_resolves_pdf() {
        let d = sandbox();
        let r = Registry::scan(&d.join("user"), None, &d.join("state.json"));
        assert!(r.handles("/tmp/some/handout.pdf"));
        assert!(!r.handles("/tmp/some/accel_top.sv"));
        assert_eq!(r.editor_for("/x/y.pdf").unwrap().id, "svboard.pdf");
        assert!(r.icon_for("/x/y.pdf").is_some());
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn manifests_override_builtins() {
        let d = sandbox();
        let ws = d.join("ws");
        std::fs::create_dir_all(ws.join(".svboard/extensions/svboard.pdf")).unwrap();
        std::fs::write(
            ws.join(".svboard/extensions/svboard.pdf/extension.json"),
            r#"{"id":"svboard.pdf","selector":"*.bin","icon_color":"00ff00"}"#,
        )
        .unwrap();
        let r = Registry::scan(&d.join("user"), Some(&ws), &d.join("state.json"));
        // the workspace manifest re-targets the built-in code (selector swap)
        assert!(r.handles("/x/y.bin"));
        assert!(!r.handles("/x/y.pdf"));
        assert_eq!(r.editor_for("/x/y.bin").unwrap().name, "PDF Viewer");
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn manifest_disable_and_unknown_ids_are_listed() {
        let d = sandbox();
        std::fs::create_dir_all(d.join("user/svboard.pdf")).unwrap();
        std::fs::write(
            d.join("user/svboard.pdf/extension.json"),
            r#"{"id":"svboard.pdf","enabled":false}"#,
        )
        .unwrap();
        let ghost = d.join("user/acme.mystery");
        std::fs::create_dir_all(&ghost).unwrap();
        std::fs::write(
            ghost.join("extension.json"),
            r#"{"id":"acme.mystery","selector":"*.xyz"}"#,
        )
        .unwrap();
        let r = Registry::scan(&d.join("user"), None, &d.join("state.json"));
        assert!(!r.handles("a.pdf")); // disabled by user manifest
        let g = r
            .exts
            .iter()
            .find(|x| x.id == "acme.mystery")
            .expect("manifest listed");
        assert!(g.unimplemented && g.enabled);
        assert!(!r.handles("a.xyz")); // listed but has no implementation
        assert!(r.handles("a.png")); // the built-in image viewer takes over
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn persisted_state_roundtrips() {
        let d = sandbox();
        let st = d.join("state.json");
        {
            let mut r = Registry::scan(&d.join("user"), None, &st);
            r.set_enabled("svboard.pdf", false);
        }
        let r2 = Registry::scan(&d.join("user"), None, &st);
        assert!(
            !r2.exts
                .iter()
                .find(|x| x.id == "svboard.pdf")
                .unwrap()
                .enabled
        );
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn host_close_rename_and_disable() {
        let d = sandbox();
        let mut h = Host::new(Registry::scan(&d.join("user"), None, &d.join("state.json")));
        assert!(h.handles("a.pdf"));
        assert!(!h.handles("a.sv"));
        h.rename("a.pdf", "b.pdf");
        if let Some(x) = h.reg.exts.iter_mut().find(|x| x.id == "svboard.pdf") {
            x.enabled = false;
        }
        assert!(!h.handles("b.pdf"));
        std::fs::remove_dir_all(&d).ok();
    }
}
