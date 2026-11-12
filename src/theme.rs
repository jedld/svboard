//! VS Code–style dark/light themes, vector icons and a tiny syntax highlighter.
use eframe::egui;
use egui::{Color32, FontId, Pos2, Rect, Response, Sense, Shape, Stroke, Ui, Vec2};

#[derive(Clone, Copy)]
pub struct Theme {
    pub light: bool,
    pub editor: Color32,
    pub sidebar: Color32,
    pub activity: Color32,
    pub activity_fg: Color32,
    pub activity_fg_active: Color32,
    pub tab_bar: Color32,
    pub tab_inactive: Color32,
    pub border: Color32,
    pub text: Color32,
    pub dim: Color32,
    pub accent: Color32,
    pub hover: Color32,
    pub select: Color32,
    pub input: Color32,
    pub button: Color32,
    pub board: Color32,
    pub box_leaf: Color32,
    pub box_node: Color32,
    pub box_stroke: Color32,
    pub box_label: Color32,
    pub gen_stroke: Color32,
    pub pin_off: Color32,
    pub pin_on: Color32,
    pub in_body: Color32,
    pub out_body: Color32,
    pub in_text: Color32,
    pub out_text: Color32,
    pub pill: Color32,
    pub good: Color32,
    pub bad: Color32,
    pub warn: Color32,
    pub info: Color32,
}

const fn rgb(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}

impl Theme {
    pub fn dark() -> Self {
        Theme {
            light: false,
            editor: rgb(0x1e, 0x1e, 0x1e),
            sidebar: rgb(0x25, 0x25, 0x26),
            activity: rgb(0x33, 0x33, 0x33),
            activity_fg: rgb(0x85, 0x85, 0x85),
            activity_fg_active: rgb(0xff, 0xff, 0xff),
            tab_bar: rgb(0x25, 0x25, 0x26),
            tab_inactive: rgb(0x2d, 0x2d, 0x2d),
            border: rgb(0x3c, 0x3c, 0x3c),
            text: rgb(0xcc, 0xcc, 0xcc),
            dim: rgb(0x85, 0x85, 0x85),
            accent: rgb(0x00, 0x7a, 0xcc),
            hover: rgb(0x2a, 0x2d, 0x2e),
            select: rgb(0x09, 0x47, 0x71),
            input: rgb(0x3c, 0x3c, 0x3c),
            button: rgb(0x3a, 0x3d, 0x41),
            board: rgb(0x1b, 0x1b, 0x1c),
            box_leaf: rgb(0x2d, 0x31, 0x3a),
            box_node: rgb(0x23, 0x27, 0x2e),
            box_stroke: rgb(0x56, 0x9c, 0xd6),
            box_label: rgb(0xdc, 0xdc, 0xdc),
            gen_stroke: rgb(0x5a, 0x5a, 0x5a),
            pin_off: rgb(0x6a, 0x6a, 0x6a),
            pin_on: rgb(0x6a, 0xd0, 0x7a),
            in_body: rgb(0x75, 0xb6, 0xe8),
            out_body: rgb(0xe6, 0xbe, 0x6e),
            in_text: rgb(0x9c, 0xdc, 0xfe),
            out_text: rgb(0xdc, 0xdc, 0xaa),
            pill: Color32::from_rgba_premultiplied(24, 24, 26, 220),
            good: rgb(0x89, 0xd1, 0x85),
            bad: rgb(0xf4, 0x87, 0x71),
            warn: rgb(0xcc, 0xa7, 0x00),
            info: rgb(0x75, 0xbe, 0xff),
        }
    }

    pub fn light() -> Self {
        Theme {
            light: true,
            editor: rgb(0xff, 0xff, 0xff),
            sidebar: rgb(0xf3, 0xf3, 0xf3),
            activity: rgb(0x2c, 0x2c, 0x2c),
            activity_fg: rgb(0xc5, 0xc5, 0xc5),
            activity_fg_active: rgb(0xff, 0xff, 0xff),
            tab_bar: rgb(0xf3, 0xf3, 0xf3),
            tab_inactive: rgb(0xec, 0xec, 0xec),
            border: rgb(0xd4, 0xd4, 0xd4),
            text: rgb(0x3b, 0x3b, 0x3b),
            dim: rgb(0x71, 0x71, 0x71),
            accent: rgb(0x00, 0x7a, 0xcc),
            hover: rgb(0xe8, 0xe8, 0xe8),
            select: rgb(0xcc, 0xe4, 0xf7),
            input: rgb(0xff, 0xff, 0xff),
            button: rgb(0xe4, 0xe6, 0xe8),
            board: rgb(0xfa, 0xfa, 0xfa),
            box_leaf: rgb(0xe8, 0xf0, 0xfa),
            box_node: rgb(0xf1, 0xf5, 0xfb),
            box_stroke: rgb(0x2f, 0x6f, 0xb8),
            box_label: rgb(0x1f, 0x2a, 0x3a),
            gen_stroke: rgb(0xb0, 0xb0, 0xb0),
            pin_off: rgb(0xa0, 0xa0, 0xa0),
            pin_on: rgb(0x1a, 0x9a, 0x3a),
            in_body: rgb(0x1f, 0x6f, 0xc0),
            out_body: rgb(0xb0, 0x70, 0x10),
            in_text: rgb(0x0b, 0x4f, 0x9a),
            out_text: rgb(0x8a, 0x55, 0x00),
            pill: Color32::from_rgba_premultiplied(250, 250, 250, 225),
            good: rgb(0x1a, 0x85, 0x1a),
            bad: rgb(0xc0, 0x20, 0x20),
            warn: rgb(0xbf, 0x88, 0x03),
            info: rgb(0x00, 0x5f, 0xb8),
        }
    }

    pub fn by_name(light: bool) -> Self {
        if light { Self::light() } else { Self::dark() }
    }

    /// Wire colors tuned for the background (darker on light themes).
    pub fn wire(&self, c: Color32) -> Color32 {
        if self.light {
            Color32::from_rgb(
                (c.r() as f32 * 0.55) as u8,
                (c.g() as f32 * 0.55) as u8,
                (c.b() as f32 * 0.55) as u8,
            )
        } else {
            c
        }
    }

    pub fn apply(&self, ctx: &egui::Context) {
        let mut v = if self.light {
            egui::Visuals::light()
        } else {
            egui::Visuals::dark()
        };
        v.panel_fill = self.sidebar;
        v.window_fill = self.sidebar;
        v.extreme_bg_color = self.input;
        v.faint_bg_color = self.hover;
        v.override_text_color = Some(self.text);
        v.selection.bg_fill = self.select;
        v.selection.stroke = Stroke::new(1.0, self.accent);
        v.hyperlink_color = self.accent;
        v.window_stroke = Stroke::new(1.0, self.border);
        v.window_corner_radius = egui::CornerRadius::same(4);
        v.menu_corner_radius = egui::CornerRadius::same(4);
        let r = egui::CornerRadius::same(2);
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, self.border);
        v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, self.text);
        for (w, fill) in [
            (&mut v.widgets.inactive, self.button),
            (&mut v.widgets.hovered, self.hover),
            (&mut v.widgets.active, self.accent),
            (&mut v.widgets.open, self.hover),
        ] {
            w.corner_radius = r;
            w.weak_bg_fill = fill;
            w.bg_fill = fill;
            w.bg_stroke = Stroke::NONE;
            w.fg_stroke = Stroke::new(
                1.0,
                if w.weak_bg_fill == self.accent {
                    Color32::WHITE
                } else {
                    self.text
                },
            );
        }
        v.widgets.hovered.bg_stroke = Stroke::new(1.0, self.border);
        ctx.set_visuals(v);
        ctx.global_style_mut(|s| {
            s.spacing.item_spacing = Vec2::new(6.0, 4.0);
            s.spacing.button_padding = Vec2::new(8.0, 3.0);
            s.spacing.interact_size.y = 22.0;
        });
    }

    pub fn load_pref() -> bool {
        pref_path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .map(|s| s.trim() == "light")
            .unwrap_or(false)
    }

    pub fn save_pref(light: bool) {
        if let Some(p) = pref_path() {
            if let Some(d) = p.parent() {
                let _ = std::fs::create_dir_all(d);
            }
            let _ = std::fs::write(p, if light { "light" } else { "dark" });
        }
    }
}

fn pref_path() -> Option<std::path::PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".config"))
        })?;
    Some(base.join("svboard").join("theme"))
}

#[derive(Clone, Copy, PartialEq)]
pub enum Icon {
    Files,
    Terminal,
    Console,
    Warn,
    Gear,
    Sun,
    Moon,
    Play,
    Pause,
    Step,
    StepHalf,
    Stop,
    Reset,
    FolderOpen,
    FileOpen,
    NewFile,
    Reload,
    Fit,
    ZoomIn,
    ZoomOut,
    Search,
    Sliders,
    Save,
    Close,
    Trash,
    Board,
    Code,
    Up,
    Folder,
    File,
    Python,
    Hdl,
    Export,
    SplitCols,
    SplitRows,
    /// editors on one side, the circuit render on the other
    CodeBoard,
    Chip,
    Build,
    Upload,
    Puzzle,
    Wave,
    Image,
    EdgePrev,
    EdgeNext,
    Marker,
    /// a panel moving out: outlined box plus an arrow to the upper-right corner
    Detach,
}

/// Draw `icon` centered in `r`.
pub fn paint_icon(p: &egui::Painter, r: Rect, icon: Icon, col: Color32, bg: Color32) {
    let c = r.center();
    let s = r.width().min(r.height()) / 2.0; // half-size
    let st = Stroke::new((s / 8.0).max(1.3), col);
    let pt = |x: f32, y: f32| Pos2::new(c.x + x * s, c.y + y * s);
    let line = |a: Pos2, b: Pos2| {
        p.line_segment([a, b], st);
    };
    let poly = |pts: Vec<Pos2>, closed: bool| {
        p.add(if closed {
            Shape::closed_line(pts, st)
        } else {
            Shape::line(pts, st)
        });
    };
    let fill_poly = |pts: Vec<Pos2>| {
        p.add(Shape::convex_polygon(pts, col, Stroke::NONE));
    };
    let arc = |cx: f32, cy: f32, rad: f32, a0: f32, a1: f32| -> Vec<Pos2> {
        (0..=24)
            .map(|i| {
                let a = a0 + (a1 - a0) * i as f32 / 24.0;
                pt(cx + rad * a.cos(), cy + rad * a.sin())
            })
            .collect()
    };
    match icon {
        // a step boundary with an arrow: the time axis, and where to stop on it
        Icon::EdgePrev | Icon::EdgeNext => {
            let flip = if icon == Icon::EdgePrev { -1.0 } else { 1.0 };
            line(pt(-0.7 * flip, -0.75), pt(-0.7 * flip, 0.75));
            fill_poly(vec![
                pt(-0.3 * flip, -0.55),
                pt(0.65 * flip, 0.0),
                pt(-0.3 * flip, 0.55),
            ]);
        }
        Icon::Marker => {
            line(pt(-0.35, -0.85), pt(-0.35, 0.85));
            poly(
                vec![pt(-0.35, -0.85), pt(0.65, -0.5), pt(-0.35, -0.15)],
                true,
            );
        }
        Icon::Files | Icon::File | Icon::NewFile | Icon::FileOpen => {
            poly(
                vec![
                    pt(-0.55, -0.85),
                    pt(0.2, -0.85),
                    pt(0.6, -0.45),
                    pt(0.6, 0.85),
                    pt(-0.55, 0.85),
                ],
                true,
            );
            poly(vec![pt(0.2, -0.85), pt(0.2, -0.45), pt(0.6, -0.45)], false);
            if icon == Icon::NewFile {
                line(pt(-0.2, 0.2), pt(0.25, 0.2));
                line(pt(0.02, -0.02), pt(0.02, 0.42));
            }
            if icon == Icon::FileOpen {
                line(pt(-0.2, 0.15), pt(0.25, 0.15));
                line(pt(-0.2, 0.45), pt(0.25, 0.45));
            }
        }
        Icon::Folder | Icon::FolderOpen => {
            poly(
                vec![
                    pt(-0.9, -0.55),
                    pt(-0.3, -0.55),
                    pt(-0.1, -0.3),
                    pt(0.9, -0.3),
                    pt(0.9, 0.6),
                    pt(-0.9, 0.6),
                ],
                true,
            );
            if icon == Icon::FolderOpen {
                poly(
                    vec![
                        pt(-0.9, 0.6),
                        pt(-0.55, -0.05),
                        pt(1.0, -0.05),
                        pt(0.9, 0.6),
                    ],
                    false,
                );
            }
        }
        Icon::Terminal => {
            p.rect_stroke(
                Rect::from_center_size(c, Vec2::splat(s * 1.9)),
                2.0,
                st,
                egui::StrokeKind::Middle,
            );
            poly(vec![pt(-0.5, -0.3), pt(-0.1, 0.05), pt(-0.5, 0.4)], false);
            line(pt(0.05, 0.45), pt(0.5, 0.45));
        }
        Icon::Console => {
            // integrated-terminal glyph: a `>` prompt with an underscore caret
            poly(vec![pt(-0.7, -0.5), pt(-0.05, 0.0), pt(-0.7, 0.5)], false);
            line(pt(0.1, 0.5), pt(0.75, 0.5));
        }
        Icon::Warn => {
            poly(vec![pt(0.0, -0.85), pt(0.95, 0.75), pt(-0.95, 0.75)], true);
            line(pt(0.0, -0.3), pt(0.0, 0.25));
            p.circle_filled(pt(0.0, 0.53), s * 0.09, col);
        }
        Icon::Gear => {
            p.circle_stroke(c, s * 0.38, st);
            for i in 0..8 {
                let a = i as f32 * std::f32::consts::TAU / 8.0;
                line(
                    pt(0.62 * a.cos(), 0.62 * a.sin()),
                    pt(0.92 * a.cos(), 0.92 * a.sin()),
                );
            }
            p.circle_stroke(c, s * 0.68, st);
        }
        Icon::Sun => {
            p.circle_stroke(c, s * 0.38, st);
            for i in 0..8 {
                let a = i as f32 * std::f32::consts::TAU / 8.0;
                line(
                    pt(0.6 * a.cos(), 0.6 * a.sin()),
                    pt(0.92 * a.cos(), 0.92 * a.sin()),
                );
            }
        }
        Icon::Moon => {
            p.circle_filled(c, s * 0.8, col);
            p.circle_filled(pt(0.45, -0.35), s * 0.7, bg);
        }
        Icon::Play => fill_poly(vec![pt(-0.5, -0.8), pt(0.8, 0.0), pt(-0.5, 0.8)]),
        Icon::Pause => {
            p.rect_filled(
                Rect::from_min_max(pt(-0.55, -0.7), pt(-0.15, 0.7)),
                1.0,
                col,
            );
            p.rect_filled(Rect::from_min_max(pt(0.15, -0.7), pt(0.55, 0.7)), 1.0, col);
        }
        Icon::Step => {
            fill_poly(vec![pt(-0.7, -0.7), pt(0.35, 0.0), pt(-0.7, 0.7)]);
            p.rect_filled(Rect::from_min_max(pt(0.5, -0.7), pt(0.8, 0.7)), 1.0, col);
        }
        Icon::StepHalf => {
            // The arrow reaches only half the bar: one edge, not a whole cycle.
            fill_poly(vec![pt(-0.7, -0.7), pt(0.35, 0.0), pt(-0.7, 0.7)]);
            line(pt(0.65, -0.7), pt(0.65, -0.15));
            line(pt(0.65, 0.15), pt(0.65, 0.7));
        }
        Icon::Stop => {
            p.rect_filled(Rect::from_center_size(c, Vec2::splat(s * 1.3)), 1.5, col);
        }
        Icon::Reset | Icon::Reload => {
            poly(arc(0.0, 0.0, 0.7, -2.2, 3.4), false);
            let tip = pt(0.7 * (-2.2f32).cos(), 0.7 * (-2.2f32).sin());
            fill_poly(vec![
                tip + Vec2::new(-0.35 * s, -0.05 * s),
                tip + Vec2::new(0.3 * s, -0.3 * s),
                tip + Vec2::new(0.3 * s, 0.35 * s),
            ]);
        }
        Icon::Fit => {
            for (sx, sy) in [(-1.0f32, -1.0f32), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
                poly(
                    vec![
                        pt(sx * 0.35, sy * 0.85),
                        pt(sx * 0.85, sy * 0.85),
                        pt(sx * 0.85, sy * 0.35),
                    ],
                    false,
                );
            }
            p.rect_stroke(
                Rect::from_center_size(c, Vec2::splat(s * 0.7)),
                1.0,
                st,
                egui::StrokeKind::Middle,
            );
        }
        Icon::Search => {
            p.circle_stroke(pt(-0.15, -0.15), s * 0.6, st);
            line(pt(0.28, 0.28), pt(0.9, 0.9));
        }
        Icon::ZoomIn | Icon::ZoomOut => {
            p.circle_stroke(pt(-0.15, -0.15), s * 0.6, st);
            line(pt(0.28, 0.28), pt(0.9, 0.9));
            line(pt(-0.4, -0.15), pt(0.1, -0.15));
            if icon == Icon::ZoomIn {
                line(pt(-0.15, -0.4), pt(-0.15, 0.1));
            }
        }
        Icon::Sliders => {
            for (y, x) in [(-0.6f32, -0.3f32), (0.0, 0.4), (0.6, -0.1)] {
                line(pt(-0.9, y), pt(0.9, y));
                p.circle_filled(pt(x, y), s * 0.2, col);
            }
        }
        Icon::Save => {
            poly(
                vec![
                    pt(-0.8, -0.8),
                    pt(0.55, -0.8),
                    pt(0.8, -0.55),
                    pt(0.8, 0.8),
                    pt(-0.8, 0.8),
                ],
                true,
            );
            p.rect_stroke(
                Rect::from_min_max(pt(-0.45, -0.8), pt(0.3, -0.25)),
                0.0,
                st,
                egui::StrokeKind::Middle,
            );
            p.rect_stroke(
                Rect::from_min_max(pt(-0.5, 0.2), pt(0.5, 0.8)),
                0.0,
                st,
                egui::StrokeKind::Middle,
            );
        }
        Icon::Close => {
            line(pt(-0.55, -0.55), pt(0.55, 0.55));
            line(pt(0.55, -0.55), pt(-0.55, 0.55));
        }
        Icon::Trash => {
            line(pt(-0.8, -0.55), pt(0.8, -0.55));
            poly(
                vec![
                    pt(-0.25, -0.55),
                    pt(-0.25, -0.85),
                    pt(0.25, -0.85),
                    pt(0.25, -0.55),
                ],
                false,
            );
            poly(
                vec![
                    pt(-0.6, -0.55),
                    pt(-0.5, 0.85),
                    pt(0.5, 0.85),
                    pt(0.6, -0.55),
                ],
                false,
            );
        }
        Icon::Board | Icon::Hdl => {
            p.rect_stroke(
                Rect::from_center_size(c, Vec2::splat(s * 1.0)),
                1.0,
                st,
                egui::StrokeKind::Middle,
            );
            for k in [-0.3f32, 0.3] {
                line(pt(k, -0.5), pt(k, -0.9));
                line(pt(k, 0.5), pt(k, 0.9));
                line(pt(-0.5, k), pt(-0.9, k));
                line(pt(0.5, k), pt(0.9, k));
            }
        }
        Icon::Code => {
            poly(vec![pt(-0.35, -0.6), pt(-0.9, 0.0), pt(-0.35, 0.6)], false);
            poly(vec![pt(0.35, -0.6), pt(0.9, 0.0), pt(0.35, 0.6)], false);
            line(pt(0.15, -0.7), pt(-0.15, 0.7));
        }
        Icon::Up => {
            poly(vec![pt(-0.6, 0.15), pt(0.0, -0.45), pt(0.6, 0.15)], false);
            line(pt(0.0, -0.4), pt(0.0, 0.7));
        }
        Icon::Export => {
            poly(
                vec![pt(-0.8, 0.1), pt(-0.8, 0.8), pt(0.8, 0.8), pt(0.8, 0.1)],
                false,
            );
            line(pt(0.0, -0.8), pt(0.0, 0.35));
            poly(
                vec![pt(-0.45, -0.35), pt(0.0, -0.85), pt(0.45, -0.35)],
                false,
            );
        }
        Icon::SplitCols => {
            p.rect_stroke(
                Rect::from_min_max(pt(-0.85, -0.7), pt(-0.05, 0.7)),
                1.0,
                st,
                egui::StrokeKind::Middle,
            );
            p.rect_stroke(
                Rect::from_min_max(pt(0.05, -0.7), pt(0.85, 0.7)),
                1.0,
                st,
                egui::StrokeKind::Middle,
            );
        }
        Icon::Detach => {
            // a docked panel (outlined box, lower left) with an arrow pointing
            // out past the upper-right corner: this panel is going to its own window
            p.rect_stroke(
                Rect::from_min_max(pt(-0.8, -0.1), pt(0.1, 0.8)),
                1.0,
                st,
                egui::StrokeKind::Middle,
            );
            line(pt(-0.25, 0.45), pt(0.75, -0.55));
            line(pt(0.25, -0.55), pt(0.75, -0.55));
            line(pt(0.75, -0.55), pt(0.75, -0.05));
        }
        Icon::CodeBoard => {
            // code, drawn as lines of text; the board, drawn as a chip with pins
            p.rect_stroke(
                Rect::from_min_max(pt(-0.85, -0.6), pt(-0.1, 0.6)),
                1.0,
                st,
                egui::StrokeKind::Middle,
            );
            for y in [-0.3f32, 0.0, 0.3] {
                line(pt(-0.68, y), pt(-0.28, y));
            }
            p.rect_stroke(
                Rect::from_min_max(pt(0.1, -0.6), pt(0.85, 0.6)),
                1.0,
                st,
                egui::StrokeKind::Middle,
            );
            p.rect_stroke(
                Rect::from_min_max(pt(0.32, -0.24), pt(0.63, 0.24)),
                1.0,
                st,
                egui::StrokeKind::Middle,
            );
            line(pt(0.1, 0.0), pt(0.32, 0.0));
            line(pt(0.63, 0.0), pt(0.85, 0.0));
        }
        Icon::SplitRows => {
            p.rect_stroke(
                Rect::from_min_max(pt(-0.8, -0.75), pt(0.8, -0.05)),
                1.0,
                st,
                egui::StrokeKind::Middle,
            );
            p.rect_stroke(
                Rect::from_min_max(pt(-0.8, 0.05), pt(0.8, 0.75)),
                1.0,
                st,
                egui::StrokeKind::Middle,
            );
        }
        Icon::Chip => {
            p.rect_stroke(
                Rect::from_min_max(pt(-0.5, -0.5), pt(0.5, 0.5)),
                s * 0.15,
                st,
                egui::StrokeKind::Middle,
            );
            for k in [-0.25f32, 0.25] {
                line(pt(k, -0.5), pt(k, -0.85));
                line(pt(k, 0.5), pt(k, 0.85));
                line(pt(-0.5, k), pt(-0.85, k));
                line(pt(0.5, k), pt(0.85, k));
            }
            p.circle_filled(pt(0.0, 0.0), s * 0.12, col);
        }
        Icon::Build => {
            // hammer: handle + head
            line(pt(-0.75, 0.75), pt(0.3, -0.3));
            let head = vec![
                pt(0.0, -0.15),
                pt(0.45, -0.6),
                pt(0.8, -0.25),
                pt(0.35, 0.2),
            ];
            p.add(Shape::convex_polygon(head, col, Stroke::NONE));
        }
        Icon::Upload => {
            // board base + up arrow (program the FPGA)
            poly(
                vec![pt(-0.8, 0.5), pt(-0.8, 0.85), pt(0.8, 0.85), pt(0.8, 0.5)],
                false,
            );
            line(pt(0.0, 0.55), pt(0.0, -0.5));
            poly(vec![pt(-0.45, -0.1), pt(0.0, -0.55), pt(0.45, -0.1)], false);
        }
        Icon::Python => {
            let b = Color32::from_rgb(0x37, 0x76, 0xab);
            let y = Color32::from_rgb(0xff, 0xd4, 0x3b);
            p.rect_filled(
                Rect::from_min_max(pt(-0.85, -0.85), pt(0.25, 0.1)),
                s * 0.35,
                b,
            );
            p.rect_filled(
                Rect::from_min_max(pt(-0.25, -0.1), pt(0.85, 0.85)),
                s * 0.35,
                y,
            );
        }
        Icon::Puzzle => {
            // jigsaw tab (top knob) + square body
            p.rect_filled(
                Rect::from_center_size(pt(0.25, 0.35), Vec2::splat(s * 1.0)),
                s * 0.15,
                col,
            );
            p.rect_filled(
                Rect::from_min_max(pt(-0.45, -0.55), pt(0.05, -0.15)),
                s * 0.12,
                col,
            );
            p.circle_filled(pt(-0.2, -0.5), s * 0.28, col);
            p.rect_filled(Rect::from_min_max(pt(-0.15, 0.0), pt(0.25, 0.35)), 0.0, bg);
        }
        Icon::Wave => {
            // a step waveform (digital trace): high→low→high square wave
            poly(
                vec![
                    pt(-0.9, -0.45),
                    pt(-0.5, -0.45),
                    pt(-0.5, 0.45),
                    pt(0.0, 0.45),
                    pt(0.0, -0.45),
                    pt(0.5, -0.45),
                    pt(0.5, 0.45),
                    pt(0.9, 0.45),
                ],
                false,
            );
        }
        Icon::Image => {
            // picture frame with a "mountain + sun" motif
            p.rect_stroke(
                Rect::from_min_max(pt(-0.85, -0.7), pt(0.85, 0.7)),
                1.5,
                st,
                egui::StrokeKind::Middle,
            );
            p.circle_filled(pt(-0.45, -0.35), s * 0.18, col);
            poly(
                vec![
                    pt(-0.75, 0.55),
                    pt(-0.2, -0.1),
                    pt(0.15, 0.25),
                    pt(0.45, -0.15),
                    pt(0.75, 0.55),
                ],
                false,
            );
        }
    }
}

/// Square icon button. `active` shows the VS Code left-accent marker style.
pub fn icon_button(
    ui: &mut Ui,
    th: &Theme,
    icon: Icon,
    tip: &str,
    size: f32,
    color: Option<Color32>,
) -> Response {
    let (r, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(r, 3.0, th.hover);
    }
    let col = color.unwrap_or(if resp.hovered() { th.text } else { th.dim });
    paint_icon(ui.painter(), r.shrink(size * 0.24), icon, col, th.sidebar);
    resp.on_hover_text(tip)
        .on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A wide two-line button: the action on the top line, why anyone would take it on
/// the line below. The fresh-window card uses it, where the person has not yet
/// learned what a "filelist" or a "project folder" is in this program.
pub fn action_row(
    ui: &mut Ui,
    th: &Theme,
    icon: Icon,
    label: &str,
    note: &str,
    width: f32,
    busy: bool,
) -> Response {
    let big = FontId::proportional(14.0);
    let small = FontId::proportional(11.5);
    let fg = if busy {
        th.text.gamma_multiply(0.55)
    } else {
        th.text
    };
    let dg = if busy {
        th.dim.gamma_multiply(0.6)
    } else {
        th.dim
    };
    let g = ui
        .painter()
        .layout_no_wrap(label.to_string(), big.clone(), fg);
    let n = ui
        .painter()
        .layout_no_wrap(note.to_string(), small.clone(), dg);
    let h = (g.size().y + n.size().y + 10.0).max(38.0);
    let (r, resp) = ui.allocate_exact_size(
        Vec2::new(width, h),
        if busy { Sense::hover() } else { Sense::click() },
    );
    let hot = resp.hovered() && !busy;
    ui.painter()
        .rect_filled(r, 4.0, if hot { th.hover } else { th.input });
    ui.painter().rect_stroke(
        r,
        4.0,
        Stroke::new(1.0, if hot { th.accent } else { th.border }),
        egui::StrokeKind::Inside,
    );
    let ir = Rect::from_center_size(Pos2::new(r.min.x + 20.0, r.center().y), Vec2::splat(19.0));
    paint_icon(
        ui.painter(),
        ir,
        icon,
        if hot { th.accent } else { th.dim },
        th.input,
    );
    let tx = r.min.x + 36.0;
    let top = r.center().y - (g.size().y + n.size().y + 4.0) * 0.5;
    ui.painter().galley(
        Pos2::new(tx, top),
        ui.painter().layout_no_wrap(label.to_string(), big, fg),
        Color32::PLACEHOLDER,
    );
    ui.painter().galley(
        Pos2::new(tx, top + g.size().y + 4.0),
        ui.painter().layout_no_wrap(note.to_string(), small, dg),
        Color32::PLACEHOLDER,
    );
    if hot {
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        resp
    }
}

/// Icon + label button (flat, with a hover background).
pub fn icon_label(ui: &mut Ui, th: &Theme, icon: Icon, label: &str, on: bool) -> Response {
    let font = FontId::proportional(13.0);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), font, th.text);
    let size = Vec2::new(galley.size().x + 34.0, 24.0);
    let (r, resp) = ui.allocate_exact_size(size, Sense::click());
    if on {
        ui.painter().rect_filled(r, 3.0, th.select);
    } else if resp.hovered() {
        ui.painter().rect_filled(r, 3.0, th.hover);
    }
    let ir = Rect::from_center_size(Pos2::new(r.min.x + 14.0, r.center().y), Vec2::splat(15.0));
    paint_icon(
        ui.painter(),
        ir,
        icon,
        if on { th.text } else { th.dim },
        th.sidebar,
    );
    ui.painter().galley(
        Pos2::new(r.min.x + 26.0, r.center().y - galley.size().y / 2.0),
        galley,
        th.text,
    );
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Section header such as "EXPLORER".
pub fn header(ui: &mut Ui, th: &Theme, text: &str) {
    ui.add_space(4.0);
    ui.label(egui::RichText::new(text).size(11.0).strong().color(th.dim));
    ui.add_space(2.0);
}

// ---------------------------------------------------------------- widgets

/// VS Code activity-bar button with a left marker when active and optional badge.
pub fn activity_button(
    ui: &mut Ui,
    th: &Theme,
    icon: Icon,
    tip: &str,
    active: bool,
    badge: usize,
) -> Response {
    let (r, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 42.0), Sense::click());
    let col = if active || resp.hovered() {
        th.activity_fg_active
    } else {
        th.activity_fg
    };
    if active {
        ui.painter().rect_filled(
            Rect::from_min_size(r.min, Vec2::new(2.0, r.height())),
            0.0,
            th.activity_fg_active,
        );
    }
    paint_icon(
        ui.painter(),
        Rect::from_center_size(r.center(), Vec2::splat(22.0)),
        icon,
        col,
        th.activity,
    );
    if badge > 0 {
        let c = r.center() + Vec2::new(9.0, 8.0);
        ui.painter().circle_filled(c, 7.0, th.accent);
        ui.painter().text(
            c,
            egui::Align2::CENTER_CENTER,
            if badge > 99 {
                "99+".to_string()
            } else {
                badge.to_string()
            },
            FontId::proportional(9.0),
            Color32::WHITE,
        );
    }
    resp.on_hover_text(tip)
        .on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A list row (Explorer entries, the signal list): full width for hover and
/// selection, but it never truncates — the row grows to fit its text so the
/// enclosing horizontal `ScrollArea` can scroll it into view. `min_w` is how wide
/// a short row should be, so a row still reaches the visible edge.
pub fn list_row_scroll(
    ui: &mut Ui,
    th: &Theme,
    icon: Icon,
    icon_col: Option<Color32>,
    label: &str,
    min_w: f32,
    selected: bool,
) -> Response {
    list_row_flag(ui, th, icon, icon_col, label, min_w, selected, None)
}

/// How a flagged file's row is tinted, and deliberately slightly: enough to catch the eye
/// while scanning a tree, not enough to make the whole tree look broken. `bad` reddens a
/// file that will not parse; `warn` ambers one svboard had to approximate something in.
pub fn flag_tint(th: &Theme, flag: crate::diag::Flag) -> Option<Color32> {
    use crate::diag::Flag;
    match flag {
        Flag::Clean => None,
        Flag::Warn => Some(th.warn.linear_multiply(0.18)),
        Flag::Bad => Some(th.bad.linear_multiply(0.22)),
    }
}

/// A list row that has something to say about the file it names. `tint` is painted under
/// the text — a reddened row for a file with a syntax error, an ambered one for a file
/// svboard had to approximate — because a file that cannot be read should be findable
/// while still browsing, without opening it.
/// What one row of a list is made of, so that the row widgets — plain, flagged, and the
/// draggable one the Explorer tree uses — share one implementation instead of three
/// nine-argument functions.
pub struct RowSpec<'a> {
    pub icon: Icon,
    pub icon_col: Option<Color32>,
    pub label: &'a str,
    /// The row spans the visible list, so a hover or a selection reaches the panel edge;
    /// callers pass the width left after subtracting the row's own indentation.
    pub min_w: f32,
    pub selected: bool,
    /// A tint under the text and over the selection — a flagged file, for instance.
    pub tint: Option<Color32>,
    /// What git says about this file: the letter it carries (U/A/M/…) and the
    /// colour it is drawn in. VS Code's habit — the *name* takes that colour and
    /// the letter rides at the end of the name — because a file's git state has
    /// to be readable while you are still looking at names, not after opening it.
    pub git_mark: Option<(char, Color32)>,
}

pub fn list_row_flag(
    ui: &mut Ui,
    th: &Theme,
    icon: Icon,
    icon_col: Option<Color32>,
    label: &str,
    min_w: f32,
    selected: bool,
    tint: Option<Color32>,
) -> Response {
    let spec = RowSpec {
        icon,
        icon_col,
        label,
        min_w,
        selected,
        tint,
        git_mark: None,
    };
    list_row(ui, th, &spec, Sense::click(), false)
}

/// The same row, but one that can also be picked up and dragged. Only the file tree asks
/// for this: a row that senses drags swallows the drag that would otherwise scroll the list
/// it sits in, so every other list keeps the plain row. The click still answers, and so does
/// the right-click menu — what makes a draggable row work is that the rectangle is
/// allocated once, with both senses, before anything is painted into it.
pub fn list_row_draggable(
    ui: &mut Ui,
    th: &Theme,
    spec: &RowSpec<'_>,
    // `carrying`: rows being dragged out of the list are dimmed, so the list says what
    // is in the air
    carrying: bool,
) -> Response {
    list_row(ui, th, spec, Sense::click_and_drag(), carrying)
}

fn list_row(ui: &mut Ui, th: &Theme, spec: &RowSpec<'_>, sense: Sense, carrying: bool) -> Response {
    const MAX_CHARS: usize = 20_000;
    let text: String = spec.label.chars().take(MAX_CHARS).collect();
    // A file with something to say about git wears that colour in its own name.
    let col = spec.git_mark.map_or(th.text, |(_, c)| c);
    let galley = ui
        .painter()
        .layout_no_wrap(text, FontId::proportional(13.0), col);
    let name_w = galley.size().x;
    let badge_w = if spec.git_mark.is_some() { 16.0 } else { 0.0 };
    let w = (name_w + 32.0 + badge_w).max(spec.min_w);
    let (r, resp) = ui.allocate_exact_size(Vec2::new(w, 22.0), sense);
    if spec.selected {
        ui.painter().rect_filled(r, 2.0, th.select);
    } else if resp.hovered() {
        ui.painter().rect_filled(r, 2.0, th.hover);
    }
    if let Some(c) = spec.tint {
        // over the selection, under the text: a row can be both the one you picked and
        // the one that will not parse
        ui.painter().rect_filled(r, 2.0, c);
    }
    paint_icon(
        ui.painter(),
        Rect::from_center_size(Pos2::new(r.min.x + 12.0, r.center().y), Vec2::splat(14.0)),
        spec.icon,
        spec.icon_col.unwrap_or(th.dim),
        th.sidebar,
    );
    ui.painter().galley(
        Pos2::new(r.min.x + 25.0, r.center().y - galley.size().y / 2.0),
        galley,
        col,
    );
    if let Some((ch, c)) = spec.git_mark {
        // the letter follows the name rather than sitting at the row's right
        // edge: the tree scrolls sideways on long names, and an indicator that
        // scrolls off the screen is an indicator with no screen
        ui.painter().text(
            Pos2::new(r.min.x + 25.0 + name_w + 6.0, r.center().y),
            egui::Align2::LEFT_CENTER,
            ch.to_string(),
            FontId::proportional(11.5),
            c,
        );
    }
    if carrying {
        ui.painter()
            .rect_filled(r, 2.0, th.sidebar.linear_multiply(0.55));
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Editor tab. Returns (tab response, close clicked).
/// How wide a tab labelled `name` is: the icon, the label, and the close button.
pub fn tab_size(ui: &Ui, name: &str) -> Vec2 {
    let galley =
        ui.painter()
            .layout_no_wrap(name.to_string(), FontId::proportional(13.0), Color32::WHITE);
    Vec2::new(galley.size().x + 62.0, 32.0)
}

/// The close button: an 18 px square at the right end of the tab.
fn tab_close_rect(r: Rect) -> Rect {
    Rect::from_center_size(Pos2::new(r.max.x - 16.0, r.center().y), Vec2::splat(18.0))
}

/// How a tab looks: the file's icon, its label, whether it is the tab being looked
/// at, and whether it has unsaved changes. The last two decide the accent line and
/// whether the close glyph replaces the unsaved dot.
pub struct TabFace<'a> {
    pub icon: Icon,
    pub icon_col: Option<Color32>,
    pub name: &'a str,
    pub active: bool,
    pub dirty: bool,
}

/// Draw a tab inside `r`, with no interaction of its own: the frame, the accent
/// line for the active one, the file icon, the label, and the unsaved dot or the
/// close glyph. Painted separately from the interaction so a dragged tab can be
/// painted a second time, under the pointer, on another layer.
pub fn paint_tab(
    p: &egui::Painter,
    th: &Theme,
    r: Rect,
    face: &TabFace,
    hovered: bool,
    close_hovered: bool,
) {
    let (icon, icon_col, name, active, dirty) =
        (face.icon, face.icon_col, face.name, face.active, face.dirty);
    let font = FontId::proportional(13.0);
    let col = if active { th.text } else { th.dim };
    p.rect_filled(r, 0.0, if active { th.editor } else { th.tab_inactive });
    p.line_segment(
        [r.right_top(), r.right_bottom()],
        Stroke::new(1.0, th.border),
    );
    if active {
        p.line_segment([r.left_top(), r.right_top()], Stroke::new(2.0, th.accent));
    } else if hovered {
        p.rect_filled(r, 0.0, th.hover);
    }
    paint_icon(
        p,
        Rect::from_center_size(Pos2::new(r.min.x + 16.0, r.center().y), Vec2::splat(14.0)),
        icon,
        icon_col.unwrap_or(th.dim),
        th.editor,
    );
    let galley = p.layout_no_wrap(name.to_string(), font, col);
    p.galley(
        Pos2::new(r.min.x + 30.0, r.center().y - galley.size().y / 2.0),
        galley,
        col,
    );
    let cr = tab_close_rect(r);
    if close_hovered {
        p.rect_filled(cr, 3.0, th.hover);
    }
    if dirty && !close_hovered {
        p.circle_filled(cr.center(), 4.0, th.text);
    } else if active || hovered || close_hovered {
        paint_icon(p, cr.shrink(2.0), Icon::Close, th.text, th.editor);
    }
}

/// Draw a tab into a rect the caller allocated, and sense its close button. `resp`
/// is the tab's own response and the caller decides what it senses: a plain tab
/// senses clicks, a draggable one senses clicks *and* drags. Returns true when the
/// close button was clicked.
pub fn tab_at(ui: &mut Ui, th: &Theme, r: Rect, resp: &Response, face: &TabFace) -> bool {
    let cr = tab_close_rect(r);
    let cresp = ui.interact(cr, ui.id().with(("tabx", face.name)), Sense::click());
    paint_tab(ui.painter(), th, r, face, resp.hovered(), cresp.hovered());
    cresp.clicked()
}

pub fn tab(
    ui: &mut Ui,
    th: &Theme,
    icon: Icon,
    icon_col: Option<Color32>,
    name: &str,
    active: bool,
    dirty: bool,
) -> (Response, bool) {
    let size = tab_size(ui, name);
    let (r, resp) = ui.allocate_exact_size(size, Sense::click());
    let face = TabFace {
        icon,
        icon_col,
        name,
        active,
        dirty,
    };
    let close = tab_at(ui, th, r, &resp, &face);
    (resp, close)
}
