//! Help menu content: build/version information and the About window.
use eframe::egui::{self, Color32, RichText};

/// Static information about this build, captured at compile time by `build.rs`.
#[derive(Clone, Debug, PartialEq)]
pub struct BuildInfo {
    pub name: &'static str,
    pub version: &'static str,
    pub git_hash: &'static str,
    pub git_branch: &'static str,
    /// nearest release tag, `unknown` if the repository has none yet
    pub git_tag: &'static str,
    pub git_dirty: bool,
    pub build_date: &'static str,
    pub rustc: &'static str,
    pub profile: &'static str,
    pub target: &'static str,
    pub authors: &'static str,
    pub repository: &'static str,
}

/// Build information of the running binary.
pub const BUILD: BuildInfo = BuildInfo {
    name: env!("CARGO_PKG_NAME"),
    version: env!("CARGO_PKG_VERSION"),
    git_hash: env!("SVBOARD_GIT_HASH"),
    git_branch: env!("SVBOARD_GIT_BRANCH"),
    git_tag: env!("SVBOARD_GIT_TAG"),
    git_dirty: matches!(env!("SVBOARD_GIT_DIRTY").as_bytes(), b"true"),
    build_date: env!("SVBOARD_BUILD_DATE"),
    rustc: env!("SVBOARD_RUSTC"),
    profile: env!("SVBOARD_PROFILE"),
    target: env!("SVBOARD_TARGET"),
    authors: env!("CARGO_PKG_AUTHORS"),
    repository: env!("CARGO_PKG_REPOSITORY"),
};

impl BuildInfo {
    /// Revision such as `a1b2c3d4e` or `a1b2c3d4e-dirty` (uncommitted changes at build time).
    pub fn revision(&self) -> String {
        if self.git_dirty {
            format!("{}-dirty", self.git_hash)
        } else {
            self.git_hash.to_string()
        }
    }

    /// One-line version, e.g. `svboard 0.1.0 (a1b2c3d4e, debug)`.
    pub fn short(&self) -> String {
        format!(
            "{} {} ({}, {})",
            self.name,
            self.version,
            self.revision(),
            self.profile
        )
    }

    /// What release this build came from: the tag it sits on, or the nearest one
    /// plus how many commits past it — which is what tells someone reading a bug
    /// report whether the fix they want has been released yet.
    pub fn release(&self) -> String {
        if self.git_tag == "unknown" || self.git_tag.is_empty() {
            self.version.to_string()
        } else {
            self.git_tag.trim_start_matches('v').to_string()
        }
    }

    /// `0.2.0 · release · 081da22` — the line a welcome screen or a title bar shows.
    /// When the build sits past the newest tag, the line says so, because "0.2.0" alone
    /// would suggest the released thing when it is really the next thing.
    pub fn version_line(&self) -> String {
        let line = format!(
            "{} \u{b7} {} \u{b7} {}",
            self.version,
            self.profile,
            self.revision()
        );
        if self.release() == self.version {
            line
        } else {
            format!("{line} \u{b7} past {}", self.release())
        }
    }

    /// Multi-line report suitable for pasting into a bug report.
    pub fn report(&self) -> String {
        format!(
            "{}\nversion:  {}\ntag:      {}\nrevision: {} (branch {})\nbuilt:    {}\ntarget:   {} [{}]\ncompiler: {}\nrepo:     {}\n",
            self.name,
            self.version,
            self.git_tag,
            self.revision(),
            self.git_branch,
            self.build_date,
            self.target,
            self.profile,
            self.rustc,
            self.repository
        )
    }

    /// URL of the commit this build was made from, when it is known.
    pub fn commit_url(&self) -> Option<String> {
        (self.git_hash != "unknown")
            .then(|| format!("{}/commit/{}", self.repository, self.git_hash))
    }
}

/// Keyboard and mouse shortcuts shown in the Help menu.
pub const SHORTCUTS: &[(&str, &str)] = &[
    ("Space", "run / pause the simulation"),
    ("→", "step one clock cycle"),
    ("Shift+→", "step half a clock cycle (one edge)"),
    ("Scroll", "zoom the board"),
    ("Drag", "pan the board"),
    ("Double-click a chip", "zoom in to that module"),
    ("Click a port", "toggle an input value / inspect it"),
    ("Ctrl+S", "save the file in the editor"),
    ("Ctrl+,", "open the settings window"),
    ("Ctrl+\\ / Ctrl+Alt+\\", "split the editor right / down"),
    ("Ctrl+1…Ctrl+4", "focus the 1st…4th editor pane"),
    ("Ctrl+F / Ctrl+H", "find / find and replace"),
    ("Ctrl+G", "go to line"),
    ("Ctrl+/", "toggle line comment"),
    ("Tab / Shift+Tab", "indent / outdent selected lines"),
    ("Ctrl+D", "duplicate line"),
    ("Alt+↑ / Alt+↓", "move line up / down"),
    ("Ctrl+= / Ctrl+-", "editor font size (Ctrl+0 resets)"),
    ("Alt+Z", "toggle word wrap"),
    (
        "Drag an editor tab",
        "reorder it, or drop it in the other pane",
    ),
    (
        "Click a tree row, then Ctrl+X / C / V",
        "cut / copy / paste that file or folder (Explorer)",
    ),
    (
        "Alt+↑ / Alt+↓ with nothing focused",
        "Explorer up one level / back to the project folder",
    ),
    ("Ctrl+Shift+[ / ]", "fold / unfold the block at the caret"),
    (
        "Ctrl+Click a name / F12",
        "follow it to its declaration (followable names underline while Ctrl is held)",
    ),
    (
        "Ctrl+Click a board chip",
        "open the source that declares the module it instantiates",
    ),
    (
        "Caret on ( ) [ ] begin end case …",
        "the token and its partner are both boxed",
    ),
    ("Click a “… n lines hidden” mark", "open that fold again"),
    (
        "Ctrl+Shift+B / Ctrl+B",
        "iverilog build / build and run (Output panel)",
    ),
    ("Ctrl+F5", "run the compiled simulation (vvp)"),
    (
        "Wheel / Ctrl+Wheel over waves",
        "scroll / zoom the time axis",
    ),
    ("Drag over waves", "pan time; vertical drag scrolls rows"),
    (
        "Right-click a wave",
        "drop a marker on the nearest transition",
    ),
    (
        "Shift+right-click a wave",
        "drop the measure-from bar; the panel writes the duration",
    ),
    (
        "go to time box (wave header)",
        "park the marker on a typed time: 287ns, 1.5us, 30ps",
    ),
    (
        "value box (wave header)",
        "search every watch for a value; mark ticks every place it happens",
    ),
    (
        ", / .",
        "previous / next change of any watch (pointer over the panel)",
    ),
    (
        "m / Home",
        "marker at the right edge / follow the newest edge",
    ),
];

/// Which Help window is open.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HelpWindow {
    #[default]
    None,
    About,
    Shortcuts,
}

/// Draw the About window; returns `false` once the user closes it.
pub fn about_window(
    ctx: &egui::Context,
    logo: &egui::TextureHandle,
    accent: Color32,
    dim: Color32,
) -> bool {
    let mut open = true;
    egui::Window::new("About svboard")
        .open(&mut open)
        .resizable(false)
        .collapsible(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.image((logo.id(), egui::vec2(96.0, 96.0)));
                ui.vertical(|ui| {
                    ui.label(RichText::new("svboard").size(26.0).strong());
                    ui.label(RichText::new(format!("Version {}", BUILD.version)).color(accent).size(15.0));
                    ui.label(RichText::new("SystemVerilog circuit-board visualizer,\ncycle simulator and Python testbench host").color(dim));
                });
            });
            ui.separator();
            egui::Grid::new("about_grid").num_columns(2).spacing([14.0, 4.0]).show(ui, |ui| {
                let mut row = |k: &str, v: String| {
                    ui.label(RichText::new(k).color(dim));
                    ui.label(RichText::new(v).monospace());
                    ui.end_row();
                };
                row("Revision", BUILD.revision());
                row("Branch", BUILD.git_branch.to_string());
                row("Built", BUILD.build_date.to_string());
                row("Profile", BUILD.profile.to_string());
                row("Target", BUILD.target.to_string());
                row("Compiler", BUILD.rustc.to_string());
            });
            ui.separator();
            ui.label(RichText::new("Developer").color(dim));
            ui.label(BUILD.authors);
            ui.hyperlink_to(BUILD.repository, BUILD.repository);
            if let Some(u) = BUILD.commit_url() {
                ui.hyperlink_to("View this build's commit", u);
            }
            ui.add_space(4.0);
            if ui.button("Copy build info").clicked() {
                ui.ctx().copy_text(BUILD.report());
            }
        });
    open
}

/// Draw the shortcuts window; returns `false` once the user closes it.
pub fn shortcuts_window(ctx: &egui::Context, dim: Color32) -> bool {
    let mut open = true;
    egui::Window::new("Keyboard & mouse shortcuts")
        .open(&mut open)
        .resizable(false)
        .show(ctx, |ui| {
            egui::Grid::new("shortcut_grid")
                .num_columns(2)
                .spacing([16.0, 5.0])
                .show(ui, |ui| {
                    for (k, d) in SHORTCUTS {
                        ui.label(RichText::new(*k).monospace());
                        ui.label(RichText::new(*d).color(dim));
                        ui.end_row();
                    }
                });
        });
    open
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_info_is_populated() {
        assert_eq!(BUILD.name, "svboard");
        assert!(!BUILD.version.is_empty());
        // formal version control has to be visible from the inside: the tag this
        // build was cut from, and the one line the welcome screen shows
        let b = BUILD.clone();
        assert!(!b.version_line().is_empty(), "a version line for the UI");
        assert!(
            b.version_line().contains(b.version),
            "and it names the version: {}",
            b.version_line()
        );
        assert!(
            !b.release().is_empty(),
            "a release name even before any tag"
        );
        assert!(BUILD.authors.contains("Dayo"));
        assert!(!BUILD.profile.is_empty() && !BUILD.target.is_empty());
    }

    #[test]
    fn revision_marks_dirty_builds() {
        let mut b = BUILD.clone();
        b.git_hash = "abc123";
        b.git_dirty = false;
        assert_eq!(b.revision(), "abc123");
        b.git_dirty = true;
        assert_eq!(b.revision(), "abc123-dirty");
        assert!(b.short().contains("abc123-dirty"));
    }

    #[test]
    fn report_and_commit_url() {
        let mut b = BUILD.clone();
        b.git_hash = "abc123";
        b.repository = "https://example.org/r";
        assert_eq!(
            b.commit_url().as_deref(),
            Some("https://example.org/r/commit/abc123")
        );
        assert!(b.report().contains("version:"));
        b.git_hash = "unknown";
        assert_eq!(b.commit_url(), None);
    }
}
