// svboard — interactive SystemVerilog circuit-board visualizer & simulator.
mod about;
mod ast;
mod editor;
mod export;
mod files;
mod gates;
mod layout;
mod lexer;
mod parser;
mod preproc;
mod pytb;
mod sim;
mod theme;

use eframe::egui;
use egui::{Color32, Context, Pos2, Rect, Sense, Stroke, Vec2};
use layout::{Layout, Params, PALETTE};
use sim::{Loc, Sim, Val};
use theme::{Icon, Theme, activity_button, header, icon_button, icon_label, list_row};

const HIST: usize = 1600;

#[derive(Clone)]
struct Watch {
    loc: Loc,
    name: String,
    trace: Vec<bool>,
}

/// Inline Explorer prompt: what the typed name will be used for.
#[derive(Clone, PartialEq)]
enum Entry {
    NewFile,
    NewFolder,
    Rename(std::path::PathBuf),
}

struct App {
    sim: Sim,
    lay: Layout,
    cam: Vec2,
    zoom: f32,
    files: Vec<String>,
    status: String,
    running: bool,
    rate_mhz: f64,
    acc: f64,
    selected: Option<Loc>,
    sel_name: String,
    watches: Vec<Watch>,
    hist_len: usize,
    focus: usize,
    path_chain: Vec<usize>,
    hover_port: Option<usize>,
    hover_net: Option<usize>,
    warnings_open: bool,
    settings_open: bool,
    help: about::HelpWindow,
    logo: Option<egui::TextureHandle>,
    th: Theme,
    edit_buf: String,
    loaded: bool,
    avail: Vec2,
    // IDE-style project browser
    project_root: Option<std::path::PathBuf>,
    open_files: Vec<String>,
    active_tab: Option<String>,
    src_cache: std::collections::HashMap<String, String>,
    editor: editor::EditorState,
    browser_path: String,
    path_entry: String,
    entry: Option<Entry>,
    entry_name: String,
    entry_focus: bool,
    pending_delete: Option<std::path::PathBuf>,
    view_source: bool,
    show_browser: bool,
    need_fit: bool,
    params: Params,
    origin: Vec2,
    // python testbench + editor
    py: Option<pytb::PyRun>,
    console: Vec<(pytb::Kind, String)>,
    show_console: bool,
    reset_before_run: bool,
    dirty: std::collections::HashSet<String>,
    confirm_close: Option<String>,
    last_run_ok: Option<bool>,
    console_follow: bool,
}

impl App {
    fn blank() -> App {
        App {
            sim: Sim::new(ast::Design { modules: vec![], packages: vec![] }),
            lay: Layout::default(),
            cam: Vec2::new(20.0, 20.0),
            zoom: 1.0,
            files: Vec::new(),
            status: String::new(),
            running: false,
            rate_mhz: 1.0,
            acc: 0.0,
            selected: None,
            sel_name: String::new(),
            watches: Vec::new(),
            hist_len: 0,
            focus: usize::MAX,
            path_chain: Vec::new(),
            hover_port: None,
            hover_net: None,
            warnings_open: false,
            settings_open: false,
            help: about::HelpWindow::None,
            logo: None,
            th: Theme::dark(),
            edit_buf: String::new(),
            loaded: false,
            avail: Vec2::new(900.0, 600.0),
            project_root: None,
            open_files: Vec::new(),
            active_tab: None,
            src_cache: Default::default(),
            editor: Default::default(),
            browser_path: String::new(),
            path_entry: String::new(),
            entry: None,
            entry_name: String::new(),
            entry_focus: false,
            pending_delete: None,
            view_source: false,
            show_browser: true,
            need_fit: true,
            params: Params::default(),
            origin: Vec2::ZERO,
            py: None,
            console: Vec::new(),
            show_console: false,
            reset_before_run: true,
            dirty: Default::default(),
            confirm_close: None,
            last_run_ok: None,
            console_follow: true,
        }
    }
}

fn loc_key(l: &Loc) -> String {
    format!("{}:{:?}:{}:{}", l.sig, l.path, l.lo, l.w)
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let mut a = App::blank();
        a.files = std::env::args().skip(2).filter(|f| !f.ends_with(".py")).map(|f| canon(&f)).collect();
        let scripts: Vec<String> = std::env::args().skip(1).filter(|f| f.ends_with(".py")).map(|f| canon(&f)).collect();
        a.status = "open a design (.f filelist or .sv), or a folder, to begin".into();
        a.show_browser = true;
        a.need_fit = true;
        a.th = Theme::by_name(Theme::load_pref());
        a.th.apply(&cc.egui_ctx);
        // If launched with a file argument, open it (and auto-load designs).
        if let Some(f) = std::env::args().nth(1).filter(|f| !f.ends_with(".py")).map(|f| canon(&f)) {
            if std::path::Path::new(&f).exists() {
                a.open_file_tab(&f);
                if f.ends_with(".sv") || f.ends_with(".v") || f.ends_with(".f") {
                    let ff = f.clone();
                    a.load_file(&ff);
                    if let Some(r) = std::path::Path::new(&f).parent().map(|p| p.to_path_buf()) {
                        a.browser_path = r.to_string_lossy().to_string();
                        a.project_root = Some(r);
                    }
                }
            }
        }
        for sc in &scripts {
            a.open_file_tab(sc);
            a.view_source = true;
            if a.project_root.is_none() {
                if let Some(d) = std::path::Path::new(sc).parent() {
                    a.set_root(d.to_path_buf());
                }
            }
        }
        if a.files.is_empty() {
            for c in ["examples/python/counter.sv", "svboard/examples/python/counter.sv"] {
                if std::path::Path::new(c).exists() {
                    a.load_file(c);
                    break;
                }
            }
        } else {
            for f in a.files.clone() {
                a.load_file(&f);
            }
        }
        a
    }

    fn load_file(&mut self, path: &str) {
        self.files = vec![path.to_string()];
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) => {
                self.status = format!("cannot read {}: {}", path, e);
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

    fn load_files(&mut self, files_in: &[String], path: &str) {
        let files: Vec<String> = files_in.to_vec();
        let mut design = ast::Design { modules: Vec::new(), packages: Vec::new() };
        let mut pp = preproc::Preproc::new();
        for f in &files {
            let dir = std::path::Path::new(f).parent().map(|p| p.to_path_buf()).unwrap_or_default();
            pp.add_include_dir(&dir);
            let t = std::fs::read_to_string(f).unwrap_or_default();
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
        }
        if design.modules.is_empty() {
            self.status = format!("no modules found in {}", path);
            return;
        }
        let top = pick_top(&design);
        self.sim = Sim::new(design);
        self.sim.build(&top);
        if std::env::var("SVBOARD_TREE").is_ok() {
            println!("[tree] top={} scopes={}", self.sim.top, self.sim.scopes.len());
            for (i, s) in self.sim.scopes.iter().enumerate() {
                println!("[tree] {} parent={} mod={} name={} children={:?}", i, s.parent, s.module, s.name, s.children);
            }
        }
        let l = layout::build_layout(&self.sim, &self.params);
        self.lay = l;
        self.focus = self.sim.top;
        self.path_chain = vec![self.sim.top];
        self.status = format!(
            "loaded: {} — top: {}",
            files.iter().map(|f| f.rsplit('/').next().unwrap_or(f)).collect::<Vec<_>>().join(", "),
            top
        );
        self.loaded = true;
        self.watches.clear();
        self.hist_len = 0;
        self.selected = None;
        self.reset_sim();
        self.need_fit = true;
    }

    fn relayout(&mut self) {
        if !self.loaded {
            return;
        }
        self.lay = layout::build_layout(&self.sim, &self.params);
        if self.focus != usize::MAX && self.focus != self.sim.top && self.focus < self.sim.scopes.len() {
            let f = self.focus;
            self.zoom_to(f);
        } else {
            self.need_fit = true;
        }
    }

    fn reset_sim(&mut self) {
        self.sim.reset();
        self.running = false;
        self.hist_len = 0;
        for w in &mut self.watches {
            w.trace.clear();
        }
    }

    fn sample_all(&mut self) {
        self.hist_len += 1;
        let vals: Vec<Val> = self.watches.iter().map(|w| self.sim.read(&w.loc)).collect();
        for (i, w) in self.watches.iter_mut().enumerate() {
            let v = &vals[i];
            w.trace.push(v.as_u64() != 0);
            if w.trace.len() > HIST {
                w.trace.remove(0);
            }
        }
    }

    fn add_watch(&mut self, loc: Loc, name: String) {
        if self.watches.iter().any(|w| loc_key(&w.loc) == loc_key(&loc)) {
            return;
        }
        let v = self.sim.read(&loc);
        self.watches.push(Watch { loc, name, trace: vec![v.as_u64() != 0] });
    }

    fn to_screen(&self, p: Pos2) -> Pos2 {
        Pos2::new(p.x * self.zoom + self.cam.x + self.origin.x, p.y * self.zoom + self.cam.y + self.origin.y)
    }
    fn to_world(&self, p: Pos2) -> Pos2 {
        Pos2::new((p.x - self.cam.x - self.origin.x) / self.zoom, (p.y - self.cam.y - self.origin.y) / self.zoom)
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
        self.cam = Vec2::new((a.x - b[2] * self.zoom) * 0.5, (a.y - b[3] * self.zoom) * 0.5);
    }

    fn zoom_to(&mut self, scope: usize) {
        let Some(r) = self.lay.scope_rect(scope) else { return };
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
            p.dir != "output" && p.loc.sig == loc.sig && p.loc.w == loc.w && p.loc.lo == loc.lo && p.loc.path == loc.path
        })
    }

    // ---- project / tabs ----
    fn open_file_tab(&mut self, path: &str) {
        if !self.dirty.contains(path) {
            if let Ok(t) = std::fs::read_to_string(path) {
                self.src_cache.insert(path.to_string(), t);
            }
        }
        if !self.open_files.iter().any(|f| f == path) {
            self.open_files.push(path.to_string());
        }
        self.active_tab = Some(path.to_string());
    }
    fn close_tab(&mut self, path: &str) {
        if self.dirty.contains(path) && self.confirm_close.as_deref() != Some(path) {
            self.confirm_close = Some(path.to_string());
            self.status = format!("{} has unsaved changes — Ctrl+S to save, or close again to discard", short_name(path));
            return;
        }
        self.confirm_close = None;
        self.dirty.remove(path);
        self.open_files.retain(|f| f != path);
        self.src_cache.remove(path);
        if self.active_tab.as_deref() == Some(path) {
            self.active_tab = self.open_files.last().cloned();
        }
    }

    fn save_file(&mut self, path: &str) {
        let Some(text) = self.src_cache.get(path) else { return };
        match std::fs::write(path, text) {
            Ok(_) => {
                self.dirty.remove(path);
                self.status = format!("saved {}", short_name(path));
            }
            Err(e) => self.status = format!("cannot save {path}: {e}"),
        }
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

    fn open_design_dialog(&mut self) {
        let mut dlg = rfd::FileDialog::new()
            .set_title("Open design")
            .add_filter("SystemVerilog / filelist", &["f", "sv", "v", "svh", "vh"])
            .add_filter("All files", &["*"]);
        if let Some(r) = &self.project_root {
            dlg = dlg.set_directory(r);
        }
        if let Some(p) = dlg.pick_file() {
            self.open_design_path(&p);
        }
    }

    fn open_design_path(&mut self, p: &std::path::Path) {
        let ps = canon(&p.to_string_lossy());
        let p = std::path::Path::new(&ps);
        if let Some(dir) = p.parent() {
            self.set_root(dir.to_path_buf());
        }
        self.open_file_tab(&ps);
        if ps.ends_with(".py") {
            self.view_source = true;
            return;
        }
        self.load_file(&ps);
        self.view_source = false;
    }

    fn open_folder_dialog(&mut self) {
        let mut dlg = rfd::FileDialog::new().set_title("Open project folder");
        if let Some(r) = &self.project_root {
            dlg = dlg.set_directory(r);
        }
        if let Some(p) = dlg.pick_folder() {
            self.set_root(p);
            self.show_browser = true;
        }
    }

    fn set_root(&mut self, p: std::path::PathBuf) {
        let p = if p.as_os_str().is_empty() { std::path::PathBuf::from(".") } else { p };
        let p = std::fs::canonicalize(&p).unwrap_or(p);
        self.project_root = Some(p);
        self.browser_path = self
            .project_root
            .as_ref()
            .map(|r| r.to_string_lossy().to_string())
            .unwrap_or_default();
    }

    // Recursively load every .sv/.v under the project root as a filelist.
    fn load_project(&mut self) {
        let Some(root) = self.project_root.clone() else { return };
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
    fn target_dir(&self) -> Option<std::path::PathBuf> {
        let cur = std::path::PathBuf::from(&self.browser_path);
        if cur.is_dir() { Some(cur) } else { self.project_root.clone() }
    }

    fn start_entry(&mut self, kind: Entry, name: &str) {
        if self.target_dir().is_none() {
            self.status = "open a folder first".into();
            return;
        }
        self.entry = Some(kind);
        self.entry_name = name.to_string();
        self.entry_focus = true;
    }

    /// Python testbench template for the loaded design (or a placeholder).
    fn py_template(&self) -> String {
        let (top, ports) = if self.loaded {
            let sc = &self.sim.scopes[self.sim.top];
            let ports = sc.ports.iter().map(|(n, sid, d)| (n.clone(), d.clone(), self.sim.sigs[*sid].w)).collect::<Vec<_>>();
            (sc.name.clone(), ports)
        } else {
            ("<load a design>".to_string(), Vec::new())
        };
        pytb::template(&top, &ports)
    }

    fn commit_entry(&mut self) {
        let Some(kind) = self.entry.clone() else { return };
        let name = self.entry_name.trim().to_string();
        let res: Result<std::path::PathBuf, String> = match &kind {
            Entry::NewFile => match self.target_dir() {
                Some(dir) => {
                    let name = files::with_default_ext(&name);
                    let content = files::template_for(&name, &self.py_template());
                    files::create_file(&dir, &name, &content)
                }
                None => Err("open a folder first".into()),
            },
            Entry::NewFolder => self.target_dir().ok_or_else(|| "open a folder first".to_string()).and_then(|d| files::create_dir(&d, &name)),
            Entry::Rename(p) => files::rename(p, &name),
        };
        match res {
            Ok(path) => {
                self.entry = None;
                let ps = path.to_string_lossy().to_string();
                match kind {
                    Entry::NewFile => {
                        self.open_file_tab(&ps);
                        self.view_source = true;
                        self.status = format!("created {}", path.display());
                    }
                    Entry::NewFolder => {
                        self.browser_path = ps;
                        self.status = format!("created folder {}", path.display());
                    }
                    Entry::Rename(old) => {
                        let old_s = old.to_string_lossy().to_string();
                        for f in self.open_files.iter_mut().filter(|f| **f == old_s) {
                            *f = ps.clone();
                        }
                        if let Some(t) = self.src_cache.remove(&old_s) {
                            self.src_cache.insert(ps.clone(), t);
                        }
                        if self.dirty.remove(&old_s) {
                            self.dirty.insert(ps.clone());
                        }
                        if self.active_tab.as_deref() == Some(old_s.as_str()) {
                            self.active_tab = Some(ps);
                        }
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

    fn delete_path(&mut self, path: &std::path::Path) {
        let ps = path.to_string_lossy().to_string();
        match files::delete(path) {
            Ok(()) => {
                let prefix = format!("{ps}/");
                let gone: Vec<String> = self.open_files.iter().filter(|f| **f == ps || f.starts_with(&prefix)).cloned().collect();
                for f in gone {
                    self.dirty.remove(&f);
                    self.confirm_close = None;
                    self.close_tab(&f);
                }
                self.status = format!("deleted {}", short_name(&ps));
            }
            Err(e) => self.status = format!("cannot delete: {e}"),
        }
    }

    fn row_menu(&mut self, r: &egui::Response, path: &std::path::Path, name: &str) {
        r.context_menu(|ui| {
            if ui.button("Rename…").clicked() {
                self.start_entry(Entry::Rename(path.to_path_buf()), name);
                ui.close();
            }
            if ui.button("Delete").clicked() {
                self.pending_delete = Some(path.to_path_buf());
                ui.close();
            }
        });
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
            if icon_button(ui, &th, Icon::NewFile, "New file…  (.sv, .v, .py, …)", 26.0, Some(Color32::from_rgb(0x4b, 0x8b, 0xbe))).clicked() {
                self.start_entry(Entry::NewFile, "");
            }
            if icon_button(ui, &th, Icon::Folder, "New folder…", 26.0, Some(th.warn)).clicked() {
                self.start_entry(Entry::NewFolder, "");
            }
            if self.project_root.is_some() && icon_button(ui, &th, Icon::Play, "Load project (all .sv/.v)", 26.0, Some(th.good)).clicked() {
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
                    self.set_root(p);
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
            // path breadcrumb / up
            ui.horizontal(|ui| {
                if cur.parent().is_some() && cur != root {
                    if icon_button(ui, &th, Icon::Up, "Parent folder", 22.0, None).clicked() {
                        let up = cur.parent().map(|p| p.to_path_buf()).unwrap_or_else(|| root.clone());
                        self.browser_path = up.to_string_lossy().to_string();
                    }
                }
                ui.label(egui::RichText::new(short_path(&cur, &root)).small().weak());
            });
            if let Some(kind) = self.entry.clone() {
                let hint = match kind {
                    Entry::NewFile => "file name (e.g. adder.sv, tb.py)",
                    Entry::NewFolder => "folder name",
                    Entry::Rename(_) => "new name",
                };
                ui.horizontal(|ui| {
                    let r = ui.add(egui::TextEdit::singleline(&mut self.entry_name).hint_text(hint).desired_width(ui.available_width() - 56.0));
                    if self.entry_focus {
                        r.request_focus();
                        self.entry_focus = false;
                    }
                    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    let esc = ui.input(|i| i.key_pressed(egui::Key::Escape));
                    if ui.small_button("OK").clicked() || enter {
                        self.commit_entry();
                    } else if esc || ui.small_button("✕").clicked() {
                        self.entry = None;
                    }
                });
            }
            if let Some(p) = self.pending_delete.clone() {
                ui.horizontal_wrapped(|ui| {
                    ui.label(egui::RichText::new(format!("Delete {}?", short_name(&p.to_string_lossy()))).color(th.bad));
                    if ui.small_button("Delete").clicked() {
                        self.delete_path(&p);
                        self.pending_delete = None;
                    }
                    if ui.small_button("Cancel").clicked() {
                        self.pending_delete = None;
                    }
                });
            }
            if let Ok(rd) = std::fs::read_dir(&cur) {
                let mut entries: Vec<_> = rd.filter_map(|e| e.ok()).collect();
                entries.sort_by_key(|e| {
                    let is_dir = e.path().is_dir();
                    (!is_dir, e.file_name().to_string_lossy().to_lowercase())
                });
                egui::ScrollArea::vertical().show(ui, |ui| {
                    for e in entries {
                        let path = e.path();
                        let name = e.file_name().to_string_lossy().to_string();
                        if path.is_dir() {
                            let r = list_row(ui, &th, Icon::Folder, Some(th.warn), &name, false, false);
                            if r.clicked() {
                                self.browser_path = path.to_string_lossy().to_string();
                            }
                            self.row_menu(&r, &path, &name);
                        } else {
                            let selected = self.active_tab.as_deref() == Some(path.to_string_lossy().as_ref());
                            let (ic, icol) = file_icon(&name);
                            let r = list_row(ui, &th, ic, icol, &name, selected, false)
                                .on_hover_text("click: open in editor · double-click: load as design (.sv/.f) · right-click: rename/delete");
                            let design = [".sv", ".v", ".vh", ".svh", ".f"].iter().any(|e| name.ends_with(e));
                            if r.double_clicked() && design {
                                self.open_design_path(&path);
                            } else if r.clicked() {
                                self.open_file_tab(&path.to_string_lossy());
                                self.view_source = true;
                            }
                            self.row_menu(&r, &path, &name);
                        }
                    }
                });
            } else {
                ui.label("cannot read directory");
            }
        } else {
            ui.label("No folder open.\nUse “Open folder…” or “Open file…”, or drop a file/folder onto the window.");
        }
    }

    fn browse_for_root(&mut self, _ctx: &Context) {
        // Lightweight folder chooser: read the current path box value if set via
        // a follow-up text entry (handled in the panel). No-op placeholder; the
        // browser also offers a direct-path entry below the tree.
    }
}

fn canon(p: &str) -> String {
    std::fs::canonicalize(p).map(|x| x.to_string_lossy().to_string()).unwrap_or_else(|_| p.to_string())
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
        for it in &m.items {
            if let ast::GenItem::Inst { module, .. } = it {
                instantiated.insert(module.clone());
            }
        }
    }
    let roots: Vec<&ast::ModuleDef> = design.modules.iter().filter(|m| !instantiated.contains(&m.name)).collect();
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
            ast::GenItem::Inst { .. } => 1,
            ast::GenItem::ForGen { items, .. } => 1 + count_items(items),
            ast::GenItem::IfGen { t, e, .. } => count_items(t) + count_items(e),
            _ => 0,
        })
        .sum()
}


fn file_icon(path: &str) -> (Icon, Option<Color32>) {
    if path.ends_with(".py") {
        (Icon::Python, None)
    } else if path.ends_with(".f") {
        (Icon::Files, None)
    } else if [".sv", ".v", ".svh", ".vh"].iter().any(|e| path.ends_with(e)) {
        (Icon::Hdl, Some(Color32::from_rgb(0x4f, 0xa8, 0xe0)))
    } else {
        (Icon::File, None)
    }
}

impl App {
    fn set_theme(&mut self, light: bool, ctx: &Context) {
        self.th = Theme::by_name(light);
        self.th.apply(ctx);
        Theme::save_pref(light);
    }

    fn inspector(&mut self, ui: &mut egui::Ui) {
        let th = self.th;
        if let Some(loc) = self.selected.clone() {
            let v = self.sim.read(&loc);
            ui.label(egui::RichText::new(&self.sel_name).strong());
            ui.label(egui::RichText::new(format!("{} bits", loc.w)).color(th.dim));
            ui.horizontal(|ui| {
                ui.label("value:");
                ui.monospace(v.fmt_auto());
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
            if ui.text_edit_singleline(txt).lost_focus() {
                if let Some(vv) = parse_val(txt) {
                    self.sim.set_val(&loc, vv);
                    self.running = false;
                    self.sample_all();
                    self.edit_buf.clear();
                }
            }
            ui.label(egui::RichText::new("hex (0x..), binary (0b..) or decimal").small().color(th.dim));
            ui.add_space(4.0);
            if ui.button("+ Add to waveforms").clicked() {
                self.add_watch(loc.clone(), self.sel_name.clone());
            }
        } else {
            ui.label(
                egui::RichText::new("Click a port or wire to inspect.\n\n• click a port = toggle its value\n• drag = pan, scroll = zoom\n• double-click a chip = zoom in\n• space = run/pause, → = step")
                    .color(th.dim),
            );
        }
        ui.add_space(6.0);
        header(ui, &th, "SIGNALS IN SCOPE");
        if self.loaded && self.focus != usize::MAX {
            egui::ScrollArea::vertical().show(ui, |ui| {
                let sc = self.focus;
                let mut rows: Vec<(String, usize)> = self.sim.scopes[sc]
                    .sig_order
                    .iter()
                    .map(|&sid| (self.sim.sigs[sid].name.clone(), sid))
                    .collect();
                rows.sort();
                for (n, sid) in rows {
                    let w = self.sim.sigs[sid].w;
                    let v = self.sim.read(&Loc { sig: sid, path: vec![], lo: 0, w });
                    let cur = self.selected.as_ref().is_some_and(|l| l.sig == sid && l.path.is_empty());
                    let r = list_row(ui, &th, Icon::Hdl, Some(th.in_body), &format!("{n} = {}", v.fmt_auto()), cur, false);
                    if r.clicked() {
                        self.selected = Some(Loc { sig: sid, path: vec![], lo: 0, w });
                        self.sel_name = format!("{}.{}", self.sim.scopes[sc].path, n);
                        self.edit_buf.clear();
                    }
                }
            });
        }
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

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if self.pump_script() {
            ctx.request_repaint();
        }
        if self.running && self.loaded {
            let dt = ctx.input(|i| i.stable_dt) as f64;
            self.acc += dt;
            let half = 0.5 / self.rate_mhz;
            let mut steps = 0;
            while self.acc >= half && self.running && steps < 50 {
                self.acc -= half;
                steps += 1;
                let rising = self.sim.step_half();
                self.sample_all();
                if rising {
                    self.sim.cycles += 1;
                    self.sim.time_ns += 1000.0 / self.rate_mhz;
                }
            }
            ctx.request_repaint();
        }

        let th = self.th;
        let fr = |fill: Color32, mx: i8, my: i8| egui::Frame::new().fill(fill).inner_margin(egui::Margin::symmetric(mx, my));

        // ---- menu bar ----
        egui::Panel::top("menubar").frame(fr(th.tab_bar, 6, 2)).show_inside(ui, |ui| {
            egui::containers::menu::MenuBar::new().ui(ui, |ui| {
                ui.menu_button("File", |ui| {
                    if ui.button("Export circuit as SVG / PNG…").clicked() {
                        self.export_dialog();
                        ui.close();
                    }
                    if ui.button("Quit").clicked() {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                });
                ui.menu_button("View", |ui| {
                    if ui.button("Fit design to view").clicked() {
                        self.fit_view();
                        ui.close();
                    }
                    if ui.button("Settings & spacing").clicked() {
                        self.settings_open = true;
                        ui.close();
                    }
                    if ui.button(if th.light { "Switch to Dark+" } else { "Switch to Light+" }).clicked() {
                        self.set_theme(!th.light, &ctx);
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
                    ui.hyperlink_to("User guide (README)", format!("{}#readme", about::BUILD.repository));
                    ui.hyperlink_to("Report an issue", format!("{}/issues", about::BUILD.repository));
                    ui.hyperlink_to("Source & version history", format!("{}/commits", about::BUILD.repository));
                    ui.separator();
                    if ui.button("Copy build info").clicked() {
                        ctx.copy_text(about::BUILD.report());
                        ui.close();
                    }
                    ui.label(egui::RichText::new(about::BUILD.short()).small().color(th.dim));
                });
            });
        });

        // ---- toolbar ----
        egui::Panel::top("top").frame(fr(th.tab_bar, 8, 4)).show_inside(ui, |ui| {
            ui.horizontal(|ui| {
                let (ic, tip) = if self.running { (Icon::Pause, "Pause (Space)") } else { (Icon::Play, "Run simulation (Space)") };
                if icon_button(ui, &th, ic, tip, 28.0, Some(th.good)).clicked() {
                    self.running = !self.running;
                    ctx.request_repaint();
                }
                if icon_button(ui, &th, Icon::Step, "Step one clock cycle (→)", 28.0, Some(th.info)).clicked() {
                    self.sim.full_cycle();
                    self.sample_all();
                }
                if icon_button(ui, &th, Icon::Reset, "Reset the design", 28.0, Some(th.warn)).clicked() {
                    self.reset_sim();
                }
                if icon_button(ui, &th, Icon::Reload, "Reload design from disk", 28.0, None).clicked() {
                    if let Some(f) = self.files.first().cloned() {
                        self.src_cache.clear();
                        self.load_file(&f);
                    }
                }
                ui.separator();
                ui.label(egui::RichText::new("Clock").color(th.dim));
                ui.add(egui::Slider::new(&mut self.rate_mhz, 0.001..=500.0).logarithmic(true).suffix(" MHz"));
                ui.label(egui::RichText::new(format!("{:.1} ns", 1000.0 / self.rate_mhz)).color(th.dim));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if self.loaded {
                        ui.label(egui::RichText::new(format!("t = {:.1} ns", self.sim.time_ns)).monospace());
                    }
                    ui.label(egui::RichText::new(format!("cycle {}", self.sim.cycles)).monospace());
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
                    if ui.add(egui::Button::new(t).fill(Color32::TRANSPARENT).stroke(Stroke::NONE)).clicked() {
                        self.set_chain(*s);
                        self.zoom_to(*s);
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if icon_button(ui, &th, Icon::Export, "Export circuit as SVG / PNG", 24.0, None).clicked() {
                        self.export_dialog();
                    }
                    if icon_button(ui, &th, Icon::Sliders, "Layout spacing & settings", 24.0, None).clicked() {
                        self.settings_open = !self.settings_open;
                    }
                    if icon_button(ui, &th, Icon::ZoomOut, "Zoom out", 24.0, None).clicked() {
                        self.zoom = (self.zoom / 1.25).max(0.08);
                    }
                    if icon_button(ui, &th, Icon::ZoomIn, "Zoom in", 24.0, None).clicked() {
                        self.zoom = (self.zoom * 1.25).min(4.0);
                    }
                    if icon_button(ui, &th, Icon::Fit, "Fit design to view", 24.0, None).clicked() {
                        self.fit_view();
                    }
                });
            });
        });

        // ---- status bar ----
        egui::Panel::bottom("status").frame(fr(th.accent, 10, 2)).show_inside(ui, |ui| {
            ui.horizontal(|ui| {
                let white = Color32::WHITE;
                ui.add(egui::Label::new(egui::RichText::new(&self.status).color(white).size(12.0)).truncate());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(egui::RichText::new(if th.light { "Light+" } else { "Dark+" }).color(white).size(12.0));
                    if self.view_source {
                        if let Some(t) = &self.active_tab {
                            let lang = match editor::lang_of(t) {
                                editor::Lang::Python => "Python",
                                editor::Lang::Verilog => "SystemVerilog",
                                editor::Lang::Plain => "Plain Text",
                            };
                            ui.label(egui::RichText::new(lang).color(white).size(12.0));
                            let (l, c) = self.editor.caret;
                            let sel = if self.editor.selected_chars > 0 { format!(" ({} selected)", self.editor.selected_chars) } else { String::new() };
                            ui.label(egui::RichText::new(format!("Ln {l}, Col {c}{sel}")).color(white).size(12.0));
                        }
                    }
                    ui.label(egui::RichText::new(format!("⚠ {}", self.sim.warnings.len())).color(white).size(12.0));
                    if let Some(ok) = self.last_run_ok {
                        ui.label(egui::RichText::new(if ok { "✔ testbench passed" } else { "✘ testbench failed" }).color(white).size(12.0));
                    }
                });
            });
        });

        // drag & drop a file or folder to open it
        let dropped: Vec<std::path::PathBuf> =
            ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
        if let Some(p) = dropped.first() {
            if p.is_dir() {
                self.set_root(p.clone());
                self.show_browser = true;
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
                if activity_button(ui, &th, Icon::Files, "Explorer", self.show_browser, 0).clicked() {
                    self.show_browser = !self.show_browser;
                }
                if activity_button(ui, &th, Icon::Terminal, "Testbench console", self.show_console, 0).clicked() {
                    self.show_console = !self.show_console;
                }
                if activity_button(ui, &th, Icon::Warn, "Elaboration warnings", self.warnings_open, self.sim.warnings.len()).clicked() {
                    self.warnings_open = !self.warnings_open;
                }
                ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                    ui.add_space(4.0);
                    if activity_button(ui, &th, Icon::Gear, "Settings & spacing", self.settings_open, 0).clicked() {
                        self.settings_open = !self.settings_open;
                    }
                    let (ic, tip) = if th.light { (Icon::Moon, "Switch to dark theme") } else { (Icon::Sun, "Switch to light theme") };
                    if activity_button(ui, &th, ic, tip, false, 0).clicked() {
                        self.set_theme(!th.light, &ctx);
                    }
                });
            });

        // ---- explorer ----
        if self.show_browser {
            egui::Panel::left("proj")
                .frame(fr(th.sidebar, 8, 6).stroke(Stroke::new(1.0, th.border)))
                .default_size(240.0)
                .size_range(170.0..=320.0)
                .show_inside(ui, |ui| {
                    header(ui, &th, "EXPLORER");
                    self.file_browser(ui, &ctx);
                });
        }

        // ---- python console ----
        if self.show_console {
            egui::Panel::bottom("console")
                .frame(fr(th.editor, 8, 4).stroke(Stroke::new(1.0, th.border)))
                .resizable(true)
                .default_size(150.0)
                .show_inside(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new("TESTBENCH CONSOLE").size(11.0).strong().color(th.dim));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if icon_button(ui, &th, Icon::Close, "Hide console", 22.0, None).clicked() {
                                self.show_console = false;
                            }
                            if icon_button(ui, &th, Icon::Trash, "Clear console", 22.0, None).clicked() {
                                self.console.clear();
                            }
                            if icon_button(ui, &th, Icon::Save, "Export svboard.py next to your scripts (editor completion)", 22.0, None).clicked() {
                                let dir = self.project_root.clone().unwrap_or_else(|| std::path::PathBuf::from("."));
                                self.export_sdk(&dir);
                            }
                            ui.checkbox(&mut self.reset_before_run, "reset before run");
                            if self.script_running() {
                                if icon_button(ui, &th, Icon::Stop, "Stop script", 22.0, Some(th.bad)).clicked() {
                                    self.stop_script();
                                }
                            } else if let Some(t) = self.active_tab.clone().filter(|t| t.ends_with(".py")) {
                                if icon_button(ui, &th, Icon::Play, "Run script (Ctrl+R)", 22.0, Some(th.good)).clicked() {
                                    self.run_script(&t);
                                }
                            }
                        });
                    });
                    egui::ScrollArea::vertical().auto_shrink([false, false]).stick_to_bottom(true).show(ui, |ui| {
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
                });
        }

        // ---- waveform panel ----
        egui::Panel::bottom("waves").frame(fr(th.editor, 8, 4).stroke(Stroke::new(1.0, th.border))).show_inside(ui, |ui| {
            header(ui, &th, "WAVEFORMS");
            let (resp, painter) = ui.allocate_painter(Vec2::new(ui.available_width(), 120.0), Sense::hover());
            self.paint_waves(&resp, &painter);
        });

        // ---- inspector ----
        egui::Panel::right("insp")
            .frame(fr(th.sidebar, 8, 6).stroke(Stroke::new(1.0, th.border)))
            .default_size(260.0)
            .size_range(200.0..=380.0)
            .show_inside(ui, |ui| {
                header(ui, &th, "INSPECTOR");
                self.inspector(ui);
            });

        // ---- central area: tabs + board/source ----
        egui::CentralPanel::default().frame(fr(th.editor, 0, 0)).show_inside(ui, |ui| {
            if !self.open_files.is_empty() {
                egui::Frame::new().fill(th.tab_bar).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing = Vec2::ZERO;
                    ui.horizontal(|ui| {
                        egui::ScrollArea::horizontal().id_salt("tabs").max_width(ui.available_width() - 150.0).show(ui, |ui| {
                            ui.horizontal(|ui| {
                                for f in self.open_files.clone() {
                                    let name = f.rsplit('/').next().unwrap_or(&f).to_string();
                                    let active = self.active_tab.as_deref() == Some(f.as_str());
                                    let (ic, icol) = file_icon(&f);
                                    let (resp, close) = theme::tab(ui, &th, ic, icol, &name, active, self.dirty.contains(&f));
                                    if close {
                                        self.close_tab(&f);
                                    } else if resp.clicked() {
                                        self.active_tab = Some(f.clone());
                                    }
                                }
                            });
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.spacing_mut().item_spacing = Vec2::new(2.0, 0.0);
                            let src = self.view_source;
                            if icon_button(ui, &th, Icon::Code, "Source editor", 26.0, Some(if src { th.accent } else { th.dim })).clicked() {
                                self.view_source = true;
                            }
                            if icon_button(ui, &th, Icon::Board, "Circuit board", 26.0, Some(if !src { th.accent } else { th.dim })).clicked() {
                                self.view_source = false;
                            }
                            if src {
                                let t = self.active_tab.clone().unwrap_or_default();
                                if icon_button(ui, &th, Icon::Save, "Save (Ctrl+S)", 26.0, Some(if self.dirty.contains(&t) { th.text } else { th.dim })).clicked() {
                                    self.save_file(&t);
                                }
                                if t.ends_with(".py") {
                                    if self.script_running() {
                                        if icon_button(ui, &th, Icon::Stop, "Stop script", 26.0, Some(th.bad)).clicked() {
                                            self.stop_script();
                                        }
                                    } else if icon_button(ui, &th, Icon::Play, "Run script (Ctrl+R)", 26.0, Some(th.good)).clicked() {
                                        self.run_script(&t);
                                    }
                                } else if icon_button(ui, &th, Icon::Reload, "Load this file as the design", 26.0, Some(th.good)).clicked() {
                                    self.load_active_tab();
                                }
                            }
                        });
                    });
                });
                let y = ui.cursor().min.y;
                ui.painter().line_segment([Pos2::new(ui.min_rect().min.x, y), Pos2::new(ui.max_rect().max.x, y)], Stroke::new(1.0, th.border));
            }

            if self.view_source {
                let Some(t) = self.active_tab.clone() else {
                    ui.add_space(20.0);
                    ui.vertical_centered(|ui| ui.label(egui::RichText::new("Select a file in the Explorer").color(th.dim)));
                    return;
                };
                if !self.src_cache.contains_key(&t) {
                    let text = std::fs::read_to_string(&t).unwrap_or_else(|e| format!("‹cannot read: {e}›"));
                    self.src_cache.insert(t.clone(), text);
                }
                let text = self.src_cache.get_mut(&t).unwrap();
                let changed = editor::show(ui, &th, &mut self.editor, &t, text);
                if changed {
                    self.dirty.insert(t.clone());
                    self.confirm_close = None;
                }
                return;
            }

            self.avail = ui.available_size();
            if self.need_fit {
                self.fit_view();
            }
            let (resp, painter) = ui.allocate_painter(self.avail, Sense::click_and_drag());
            let rect = resp.rect;
            self.origin = rect.min.to_vec2();
            painter.rect_filled(rect, 0.0, th.board);
            self.paint_board(&resp, &painter, rect, &ctx);
        });

        match self.help {
            about::HelpWindow::About => {
                let logo = self
                    .logo
                    .get_or_insert_with(|| {
                        let img = egui::ColorImage::from_rgba_unmultiplied([256, 256], include_bytes!("../assets/icon.rgba"));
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
            let mut open = true;
            egui::Window::new("Settings").open(&mut open).resizable(false).default_pos([300.0, 90.0]).show(&ctx, |ui| {
                header(ui, &th, "COLOR THEME");
                ui.horizontal(|ui| {
                    if icon_label(ui, &th, Icon::Moon, "Dark+", !th.light).clicked() {
                        self.set_theme(false, &ctx);
                    }
                    if icon_label(ui, &th, Icon::Sun, "Light+", th.light).clicked() {
                        self.set_theme(true, &ctx);
                    }
                });
                header(ui, &th, "LAYOUT SPACING");
                let mut p = self.params;
                ui.add(egui::Slider::new(&mut p.gap, 30.0..=200.0).text("component gap"));
                ui.add(egui::Slider::new(&mut p.lane_pitch, 3.0..=20.0).text("wire spacing"));
                ui.add(egui::Slider::new(&mut p.port_pitch, 16.0..=48.0).text("pin spacing"));
                ui.checkbox(&mut p.logic, "show internal logic gates");
                if ui.button("Reset spacing").clicked() {
                    p = Params::default();
                }
                if p != self.params {
                    self.params = p;
                    self.relayout();
                }
            });
            self.settings_open = open;
        }

        if self.warnings_open {
            let mut wopen = true;
            egui::Window::new("Elaboration notes & warnings")
                .open(&mut wopen)
                .resizable(true)
                .default_pos([140.0, 70.0])
                .show(&ctx, |ui| {
                    egui::ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
                        if self.sim.warnings.is_empty() {
                            ui.label("none");
                        }
                        for w in &self.sim.warnings {
                            ui.label(w);
                        }
                    });
                });
            self.warnings_open = wopen;
        }

        let (save, run) = ctx.input(|i| {
            (
                i.modifiers.command && i.key_pressed(egui::Key::S),
                i.modifiers.command && i.key_pressed(egui::Key::R),
            )
        });
        if save {
            self.save_all();
        }
        if run {
            if let Some(t) = self.active_tab.clone().filter(|t| t.ends_with(".py")) {
                self.run_script(&t);
            }
        }
        if !ctx.egui_wants_keyboard_input() {
            ctx.input(|i| {
                if i.key_pressed(egui::Key::Space) {
                    self.running = !self.running;
                }
                if i.key_pressed(egui::Key::ArrowRight) {
                    self.sim.full_cycle();
                    self.sample_all();
                }
            });
        }
    }
}

impl App {
    fn paint_board(&mut self, resp: &egui::Response, painter: &egui::Painter, rect: Rect, ctx: &Context) {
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

        // hover
        self.hover_port = None;
        self.hover_net = None;
        if let Some(mp) = resp.hover_pos() {
            let wp = self.to_world(mp);
            let hit = 9.0 / zoom;
            for (i, p) in self.lay.ports.iter().enumerate() {
                if (p.pos.x - wp.x).abs() < hit && (p.pos.y - wp.y).abs() < hit {
                    self.hover_port = Some(i);
                    break;
                }
            }
            if self.hover_port.is_none() {
                for (i, w) in self.lay.wires.iter().enumerate() {
                    if polyline_near(&w.pts, wp, hit) {
                        self.hover_net = Some(i);
                        break;
                    }
                }
            }
        }
        if self.hover_net.is_some() || self.hover_port.is_some() {
            ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
        }

        // click
        if let Some(pp) = resp.interact_pointer_pos() {
            let wp = self.to_world(pp);
            let hit = 9.0 / zoom;
            let mut hit_port = None;
            for (i, p) in self.lay.ports.iter().enumerate() {
                if (p.pos.x - wp.x).abs() < hit && (p.pos.y - wp.y).abs() < hit {
                    hit_port = Some(i);
                    break;
                }
            }
            if let Some(pi) = hit_port {
                let p = self.lay.ports[pi].clone();
                if p.dir != "output" && !self.running {
                    let cur = self.sim.read(&p.loc);
                    let nv = Val::from_i128((cur.as_u64() ^ 1) as i128, p.loc.w.max(1));
                    self.sim.set_val(&p.loc, nv);
                    self.sample_all();
                }
                self.selected = Some(p.loc.clone());
                self.sel_name = format!("{}.{}", self.sim.scopes[p.scope].path, p.name);
                self.edit_buf.clear();
            } else {
                let mut hit_wire = None;
                for (i, w) in self.lay.wires.iter().enumerate() {
                    if polyline_near(&w.pts, wp, hit) {
                        hit_wire = Some(i);
                        break;
                    }
                }
                if let Some(wi) = hit_wire {
                    let w = self.lay.wires[wi].clone();
                    self.selected = Some(w.loc.clone());
                    self.sel_name = w.label.clone();
                    self.edit_buf.clear();
                }
            }
        }

        // double-click to dive into a chip
        if resp.double_clicked() {
            if let Some(pp) = resp.hover_pos().or_else(|| resp.interact_pointer_pos()) {
                let wp = self.to_world(pp);
                let mut best: Option<(usize, usize)> = None; // (scope, depth)
                for b in self.lay.boxes.iter().filter(|b| !b.is_gen) {
                    let r = Rect::from_min_max(Pos2::new(b.rect[0], b.rect[1]), Pos2::new(b.rect[2], b.rect[3]));
                    if r.contains(wp) && best.map(|(_, d)| b.depth > d).unwrap_or(true) {
                        best = Some((b.scope, b.depth));
                    }
                }
                if let Some((s, _)) = best {
                    self.set_chain(s);
                    self.zoom_to(s);
                }
            }
        }

        // boxes: deepest on top
        let mut boxes = self.lay.boxes.clone();
        boxes.sort_by_key(|b| b.depth as i64);
        for b in boxes {
            let r = Rect::from_min_max(
                self.to_screen(Pos2::new(b.rect[0], b.rect[1])),
                self.to_screen(Pos2::new(b.rect[2], b.rect[3])),
            );
            if r.max.x < rect.min.x || r.min.x > rect.max.x || r.max.y < rect.min.y || r.min.y > rect.max.y {
                continue;
            }
            if b.is_gen {
                painter.rect_stroke(r, 4.0, Stroke::new(1.0, th.gen_stroke), egui::StrokeKind::Middle);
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
            painter.rect_stroke(r, 6.0, Stroke::new(1.4, th.box_stroke), egui::StrokeKind::Middle);
            if zoom > 0.12 {
                let label = if b.scope == self.sim.top {
                    format!("{} : {}", b.label, b.module)
                } else {
                    format!("{} : {}", b.label, b.module)
                };
                painter.text(
                    r.min + Vec2::new(8.0, 14.0 * zoom),
                    egui::Align2::LEFT_TOP,
                    label,
                    egui::FontId::proportional(12.5 * zoom),
                    th.box_label,
                );
            }
        }

        // internal logic of modules (standard gate symbols)
        if zoom > 0.3 {
            let scopes: Vec<usize> = self.lay.gates.keys().copied().collect();
            for sid in scopes {
                let (Some(net), Some(o)) = (self.lay.gates.get(&sid), self.lay.gate_origin.get(&sid)) else { continue };
                let r = Rect::from_min_max(
                    self.to_screen(Pos2::new(o[0], o[1])),
                    self.to_screen(Pos2::new(o[0] + net.w, o[1] + net.h)),
                );
                if !r.intersects(rect) {
                    continue;
                }
                let sim = &self.sim;
                let bg = if self.lay.gate_on_leaf(sid) { th.box_leaf } else { th.box_node };
                let mut canvas = EguiCanvas { painter, origin: r.min, k: zoom };
                gates::draw(net, &mut canvas, &th, bg, &|i| gates::live_value(sim, sid, &net.nodes[i]));
            }
        }

        // wires (over box fills, under ports)
        let sel_key = self.selected.as_ref().map(|l| loc_key(l));
        for (i, w) in self.lay.wires.iter().enumerate() {
            let col = th.wire(pal_rgb(w.color));
            let hot = self.hover_net == Some(i) || sel_key.as_deref() == Some(loc_key(&w.loc).as_str());
            let pts: Vec<Pos2> = w.pts.iter().map(|p| self.to_screen(Pos2::new(p.x, p.y))).collect();
            if pts.len() >= 2 {
                painter.add(egui::Shape::line(pts, Stroke::new(if hot { 2.8 } else { 1.2 }, col)));
            }
        }
        for d in &self.lay.dots {
            let p = self.to_screen(Pos2::new(d.pos.x, d.pos.y));
            painter.circle_filled(p, 2.6, th.wire(pal_rgb(d.color)));
        }

        // ports with live values
        for (i, p) in self.lay.ports.iter().enumerate() {
            let sp = self.to_screen(Pos2::new(p.pos.x, p.pos.y));
            let hot = self.hover_port == Some(i);
            let is_out = p.dir == "output";
            let v = self.sim.read(&p.loc);
            if p.loc.w == 1 {
                let bc = if v.top() { th.pin_on } else { th.pin_off };
                painter.circle_filled(sp, if hot { 4.6 } else { 3.4 }, bc);
            } else {
                let body = if is_out { th.out_body } else { th.in_body };
                painter.circle_filled(sp, if hot { 4.6 } else { 3.4 }, if hot { th.text } else { body });
            }
            if zoom > 0.45 {
                let mut txt = p.name.clone();
                if p.loc.w > 1 {
                    let mut vs = v.fmt_auto();
                    if vs.chars().count() > 14 {
                        vs = format!("{}…", vs.chars().take(13).collect::<String>());
                    }
                    txt = format!("{} {}", p.name, vs);
                } else if v.top() {
                    txt = format!("{} ●", p.name);
                }
                let col = if is_out { th.out_text } else { th.in_text };
                let align = if is_out { egui::Align2::RIGHT_CENTER } else { egui::Align2::LEFT_CENTER };
                let font = egui::FontId::monospace(10.0 * zoom);
                let anchor = sp + Vec2::new(-(p.side as f32) * 8.0 * zoom.max(0.6), 0.0);
                let galley = painter.layout_no_wrap(txt, font, col);
                let r = align.anchor_size(anchor, galley.size());
                painter.rect_filled(r.expand(1.5), 2.0, th.pill);
                painter.galley(r.min, galley, col);
            }
        }
    }

    fn paint_waves(&mut self, resp: &egui::Response, painter: &egui::Painter) {
        let th = self.th;
        let r = resp.rect;
        painter.rect_filled(r, 0.0, th.board);
        if self.watches.is_empty() {
            painter.text(
                r.center(),
                egui::Align2::CENTER_CENTER,
                "⌁ waveform panel — inspect a port/net and press “add to waveforms”",
                egui::FontId::proportional(12.0),
                th.dim,
            );
            return;
        }
        let row_h = (r.height() - 12.0) / self.watches.len().max(1) as f32;
        let x0 = r.min.x + 140.0;
        for (i, w) in self.watches.iter().enumerate() {
            let y = r.min.y + 6.0 + row_h * i as f32;
            let col = th.wire(pal_rgb(i));
            painter.text(
                Pos2::new(r.min.x + 6.0, y + row_h * 0.5),
                egui::Align2::LEFT_CENTER,
                w.name.rsplit('.').next().unwrap_or(&w.name),
                egui::FontId::proportional(10.5),
                th.text,
            );
            if w.trace.len() < 2 {
                continue;
            }
            let span = w.trace.len().max(HIST) as f32;
            let off = span - w.trace.len() as f32;
            let wpx = r.max.x - x0 - 12.0;
            let mut pts = Vec::with_capacity(w.trace.len() * 2);
            let mut prev_hi = w.trace[0];
            for k in 0..w.trace.len() {
                let xx = x0 + ((off + k as f32) / span) * wpx;
                let hi = w.trace[k];
                let yy = if hi { y + 3.0 } else { y + row_h - 4.0 };
                if k > 0 && hi != prev_hi {
                    pts.push(Pos2::new(xx, if prev_hi { y + 3.0 } else { y + row_h - 4.0 }));
                }
                pts.push(Pos2::new(xx, yy));
                prev_hi = hi;
            }
            painter.add(egui::Shape::line(pts, Stroke::new(1.4, col)));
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
        self.painter.add(egui::Shape::line(v, Stroke::new((width * self.k).max(0.8), color)));
    }
    fn poly(&mut self, pts: &[(f32, f32)], fill: Option<Color32>, stroke: Option<(f32, Color32)>) {
        let v: Vec<Pos2> = pts.iter().map(|&q| self.p(q)).collect();
        let st = stroke.map(|(w, c)| Stroke::new((w * self.k).max(0.8), c)).unwrap_or(Stroke::NONE);
        match fill {
            Some(f) => self.painter.add(egui::Shape::convex_polygon(v, f, st)),
            None => self.painter.add(egui::Shape::closed_line(v, st)),
        };
    }
    fn circle(&mut self, c: (f32, f32), r: f32, fill: Option<Color32>, stroke: Option<(f32, Color32)>) {
        let st = stroke.map(|(w, col)| Stroke::new((w * self.k).max(0.8), col)).unwrap_or(Stroke::NONE);
        self.painter.add(egui::epaint::CircleShape { center: self.p(c), radius: r * self.k, fill: fill.unwrap_or(Color32::TRANSPARENT), stroke: st });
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
        self.painter.text(self.p(p), al, s, egui::FontId::monospace(px), color);
    }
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

fn seg_near(a: Pos2, b: Pos2, p: Pos2, tol: f32) -> bool {
    let ab = b - a;
    let len2 = ab.length_sq();
    if len2 < 1e-6 {
        return p.distance(a) <= tol;
    }
    let tt = ((p - a).x * ab.x + (p - a).y * ab.y).clamp(0.0, len2) / len2;
    let proj = a + ab * tt;
    p.distance(proj) <= tol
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

fn default_design() -> String {
    for c in ["examples/python/counter.sv", "svboard/examples/python/counter.sv"] {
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
            println!("scope {} parent={} mod={} name={} children={:?}", i, s.parent, s.module, s.name, s.children);
        }
        println!("scopes: {}  sigs: {}  boxes: {}  wires: {}", a.sim.scopes.len(), a.sim.sigs.len(), a.lay.boxes.len(), a.lay.wires.len());
        for w in &a.sim.warnings {
            println!("warn: {}", w);
        }
        for _ in 0..20 {
            a.sim.full_cycle();
        }
        println!("after 20 cycles, top scope signals:");
        if a.sim.top != usize::MAX {
            for &sid in &a.sim.scopes[a.sim.top].sig_order {
                let v = a.sim.read(&Loc { sig: sid, path: vec![], lo: 0, w: a.sim.sigs[sid].w });
                println!("  {:<24} = {}", a.sim.sigs[sid].name, v.fmt_auto());
            }
        }
        println!("cycles={}", a.sim.cycles);
        std::process::exit(0);
    }
    if args.len() > 1 && matches!(args[1].as_str(), "--version" | "-V") {
        print!("{}", about::BUILD.report());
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
            .with_icon(egui::IconData { rgba: include_bytes!("../assets/icon.rgba").to_vec(), width: 256, height: 256 }),
        ..Default::default()
    };
    eframe::run_native("svboard", opts, Box::new(|cc| Ok(Box::new(App::new(cc)))))
}
