//! Built-in extension: view raster images inside an editor tab.
//!
//! Registered as a `customEditors` contribution with a brace-selector over the
//! common image extensions (see `BUILTINS` in `super::mod`). Decoding uses the
//! `image` crate (png, jpeg, gif, webp, bmp, tiff, ico, tga, dds, pnm, hdr,
//! qoi — format sniffed from the bytes, so casing/mis-named files still work);
//! `.svg` is rasterized once with resvg (same path as `export.rs`) and then
//! behaves like a bitmap. The viewer offers zoom (toolbar buttons, Ctrl+wheel
//! toward the pointer), panning (drag or plain wheel), fit-to-window and 1:1,
//! a pixel-perfect (nearest-neighbour) sampling toggle, a checkerboard
//! transparency indicator behind images with an alpha channel, and a live
//! per-pixel readout (coordinates, RGB, alpha, hex) — double-click copies the
//! hex value to the clipboard.

use super::{CustomEditor, EditorInstance};
use crate::theme::Theme;
use eframe::egui::{
    self, Color32, ColorImage, Context, FontId, Pos2, Rect, TextureHandle, TextureOptions, Vec2,
};

pub fn factory() -> Box<dyn CustomEditor> {
    Box::new(ImageEditor)
}

struct ImageEditor;

impl CustomEditor for ImageEditor {
    fn open(&self, path: &str) -> Result<Box<dyn EditorInstance>, String> {
        Ok(Box::new(ImageView::open(path)?))
    }
}

const ZOOM_MIN: f32 = 0.02;
const ZOOM_MAX: f32 = 16.0;
/// Checkerboard texture edge length in texels (cells are a quarter of it).
const CHECK_TEX: usize = 64;

/// One pixel, un-premultiplied RGBA.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Pixel {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Pixel {
    /// `#RRGGBB` — what double-click copies to the clipboard.
    fn hex(&self) -> String {
        format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
    }
    fn readout(&self) -> String {
        if self.a == 255 {
            format!("{} {} {} · {}", self.r, self.g, self.b, self.hex())
        } else {
            format!(
                "{} {} {} · a {:.0}% · {}",
                self.r,
                self.g,
                self.b,
                self.a as f32 * 100.0 / 255.0,
                self.hex()
            )
        }
    }
}

/// Undo tiny-skia's premultiplied encoding for one texel.
fn unpremultiply(r: u8, g: u8, b: u8, a: u8) -> Pixel {
    if a == 0 {
        return Pixel {
            r: 0,
            g: 0,
            b: 0,
            a: 0,
        };
    }
    let up = |v: u8| (v as u32 * 255).div_ceil(a as u32).min(255) as u8;
    Pixel {
        r: up(r),
        g: up(g),
        b: up(b),
        a,
    }
}

/// The decoded source: a bitmap (decoded or vector-rasterized). Both expose
/// the same natural pixel grid the viewer zooms into.
pub enum Source {
    Raster { img: image::RgbaImage, alpha: bool },
    Vector { pm: resvg::tiny_skia::Pixmap },
}

impl Source {
    pub fn size(&self) -> (u32, u32) {
        match self {
            Source::Raster { img, .. } => (img.width(), img.height()),
            Source::Vector { pm } => (pm.width(), pm.height()),
        }
    }
    /// Texel at (x, y), or `None` out of bounds.
    pub fn pixel(&self, x: u32, y: u32) -> Option<Pixel> {
        let (w, h) = self.size();
        if x >= w || y >= h {
            return None;
        }
        Some(match self {
            Source::Raster { img, .. } => {
                let p = img.get_pixel(x, y).0;
                Pixel {
                    r: p[0],
                    g: p[1],
                    b: p[2],
                    a: p[3],
                }
            }
            Source::Vector { pm } => {
                let i = ((y * pm.width() + x) as usize) * 4;
                let d = pm.data();
                unpremultiply(d[i], d[i + 1], d[i + 2], d[i + 3])
            }
        })
    }

    /// Whether transparent texels may exist (drives the checkerboard default).
    pub fn has_alpha(&self) -> bool {
        match self {
            Source::Raster { alpha, .. } => *alpha,
            // vector rasterization: sample the alpha bytes (cap for huge rasters)
            Source::Vector { pm } => {
                let d = pm.data();
                (3..d.len()).step_by(4 * 4093).any(|i| d[i] != 255)
            }
        }
    }

    /// Upload-ready RGBA image for egui.
    pub fn to_color_image(&self) -> ColorImage {
        match self {
            Source::Raster { img, .. } => ColorImage::from_rgba_unmultiplied(
                [img.width() as usize, img.height() as usize],
                img.as_raw(),
            ),
            Source::Vector { pm } => ColorImage::from_rgba_premultiplied(
                [pm.width() as usize, pm.height() as usize],
                pm.data(),
            ),
        }
    }
}

/// Decode an image file: SVG through resvg, everything else through the
/// `image` crate with the format sniffed from the magic bytes.
pub fn load(path: &str) -> Result<Source, String> {
    if path.to_ascii_lowercase().ends_with(".svg") {
        return load_svg(path);
    }
    let bytes = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    let mut rdr = image::ImageReader::new(std::io::Cursor::new(bytes));
    let mut lim = image::Limits::default();
    lim.max_image_width = Some(20_000);
    lim.max_image_height = Some(20_000);
    rdr.limits(lim);
    let rdr = rdr
        .with_guessed_format()
        .map_err(|e| format!("{path}: {e}"))?;
    let img = rdr
        .decode()
        .map_err(|e| format!("{path}: cannot decode image ({e})"))?;
    let alpha = img.color().has_alpha();
    if img.width() == 0 || img.height() == 0 {
        return Err(format!("{path}: empty image"));
    }
    Ok(Source::Raster {
        img: img.into_rgba8(),
        alpha,
    })
}

/// Rasterize an SVG document once (at 2× its declared size, crisp for icons
/// but cheap enough for zoomed pixel inspection).
fn load_svg(path: &str) -> Result<Source, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    let mut opt = resvg::usvg::Options::default();
    opt.fontdb_mut().load_system_fonts();
    let tree = resvg::usvg::Tree::from_data(&bytes, &opt)
        .map_err(|e| format!("{path}: invalid SVG ({e})"))?;
    let sz = tree.size();
    let (w, h) = (sz.width(), sz.height());
    if !(w.is_finite() && h.is_finite()) || w <= 0.0 || h <= 0.0 {
        return Err(format!("{path}: empty SVG"));
    }
    let scale = 2.0f32;
    let pw = ((w * scale).ceil() as u32).clamp(1, 8192);
    let ph = ((h * scale).ceil() as u32).clamp(1, 8192);
    let mut pm = resvg::tiny_skia::Pixmap::new(pw, ph).ok_or("SVG too large")?;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(scale, scale),
        &mut pm.as_mut(),
    );
    Ok(Source::Vector { pm })
}

/// A 2×2 gray checker texel pair, tiled by NEAREST_REPEAT so transparency
/// grids are one quad no matter the area size.
fn checker_image() -> ColorImage {
    let s = CHECK_TEX;
    let cell = s / 4;
    let mut px = vec![0u8; s * s * 4];
    for y in 0..s {
        for x in 0..s {
            let i = (y * s + x) * 4;
            let light = ((x / cell) + (y / cell)).is_multiple_of(2);
            let v = if light { 0xC8 } else { 0x7E };
            px[i] = v;
            px[i + 1] = v;
            px[i + 2] = v;
            px[i + 3] = 255;
        }
    }
    ColorImage::from_rgba_unmultiplied([s, s], &px)
}

/// Zoom `z` by `factor`, clamped to the allowed range.
fn zoom_at(z: f32, factor: f32) -> f32 {
    (z * factor).clamp(ZOOM_MIN, ZOOM_MAX)
}

/// Zoom about `pivot` (pane-relative points) so the image point under the
/// pivot stays put. Returns the new (zoom, origin).
fn zoom_about(z: f32, origin: Vec2, pivot: Vec2, factor: f32) -> (f32, Vec2) {
    let nz = zoom_at(z, factor);
    if nz == z {
        return (z, origin);
    }
    let p = (pivot - origin) / z;
    (nz, pivot - p * nz)
}

/// Zoom that fits `img` inside `area`, clamped.
fn zoom_to_fit(img: Vec2, area: Vec2) -> f32 {
    let area = area.max(Vec2::splat(1.0));
    ((area.x / img.x.max(1.0)).min(area.y / img.y.max(1.0))).clamp(ZOOM_MIN, ZOOM_MAX)
}

/// Which image texel the screen point `pt` maps to inside `rect` at `zoom`.
fn texel_at(rect: Rect, zoom: f32, pt: Pos2) -> Option<(u32, u32)> {
    if !rect.contains(pt) || zoom <= 0.0 {
        return None;
    }
    let x = ((pt.x - rect.min.x) / zoom).floor();
    let y = ((pt.y - rect.min.y) / zoom).floor();
    if x < 0.0 || y < 0.0 {
        return None;
    }
    Some((x as u32, y as u32))
}

/// Zoom/pan/inspect view for one image.
pub struct ImageView {
    path: String,
    src: Source,
    mtime: Option<std::time::SystemTime>,
    tex: Option<TextureHandle>,
    checker_tex: Option<TextureHandle>,
    /// 1.0 = one image pixel per egui point.
    zoom: f32,
    /// Image top-left, relative to the pane body's top-left.
    origin: Vec2,
    /// While true, zoom+origin are recomputed from the pane size each frame.
    fit: bool,
    /// Toolbar zoom factor applied on the next body layout.
    pending: f32,
    nearest: bool,
    checker: bool,
    /// Copied-hex flash: (hex, expiry time).
    flash: Option<(String, f64)>,
}

impl ImageView {
    /// Open and decode `path`.
    pub fn open(path: &str) -> Result<ImageView, String> {
        let src = load(path)?;
        let checker = src.has_alpha();
        let mtime = std::fs::metadata(path).ok().and_then(|m| m.modified().ok());
        Ok(ImageView {
            path: path.to_string(),
            src,
            mtime,
            tex: None,
            checker_tex: None,
            zoom: 1.0,
            origin: Vec2::ZERO,
            fit: true,
            pending: 1.0,
            nearest: false,
            checker,
            flash: None,
        })
    }

    /// Re-decode from disk when the file changed externally (mirrors `pdf.rs`).
    fn maybe_reload(&mut self, ctx: &Context) {
        let now = std::fs::metadata(&self.path)
            .ok()
            .and_then(|m| m.modified().ok());
        if now.is_some()
            && now != self.mtime
            && let Ok(src) = load(&self.path)
        {
            self.src = src;
            self.mtime = now;
            self.tex = None;
            ctx.request_repaint();
        }
    }

    fn ensure_tex(&mut self, ctx: &Context) {
        if self.tex.is_none() {
            let opts = if self.nearest {
                TextureOptions::NEAREST
            } else {
                TextureOptions::LINEAR
            };
            let img = self.src.to_color_image();
            match &mut self.tex {
                Some(t) => t.set(img, opts),
                None => {
                    self.tex = Some(ctx.load_texture(format!("img:{}", self.path), img, opts));
                }
            }
        }
    }

    fn ensure_checker(&mut self, ctx: &Context) -> TextureHandle {
        self.checker_tex
            .get_or_insert_with(|| {
                ctx.load_texture(
                    "img:checkerboard",
                    checker_image(),
                    TextureOptions::NEAREST_REPEAT,
                )
            })
            .clone()
    }
}

impl EditorInstance for ImageView {
    fn view(&mut self, ui: &mut egui::Ui, th: &Theme, ctx: &Context) -> bool {
        self.maybe_reload(ctx);
        self.ensure_tex(ctx);
        let img_size = {
            let (w, h) = self.src.size();
            Vec2::new(w as f32, h as f32)
        };

        // ---- toolbar: zoom, sampling, transparency grid, reload ----
        egui::Frame::new().fill(th.tab_bar).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                if ui
                    .add(egui::Button::new("−").min_size(Vec2::new(22.0, 0.0)))
                    .on_hover_text("zoom out")
                    .clicked()
                {
                    self.pending /= 1.25;
                }
                if ui
                    .add(egui::Button::new("+").min_size(Vec2::new(22.0, 0.0)))
                    .on_hover_text("zoom in")
                    .clicked()
                {
                    self.pending *= 1.25;
                }
                if ui
                    .add(egui::Button::new("⤢").min_size(Vec2::new(22.0, 0.0)))
                    .on_hover_text("fit to window")
                    .clicked()
                {
                    self.fit = true;
                }
                if ui
                    .add(egui::Button::new("1:1").min_size(Vec2::new(28.0, 0.0)))
                    .on_hover_text("actual pixels (100%)")
                    .clicked()
                {
                    self.fit = false;
                    self.pending = 1.0 / self.zoom;
                }
                ui.label(format!("{:.0}%", self.zoom * 100.0));
                ui.separator();
                let mut px = self.nearest;
                if ui
                    .checkbox(&mut px, "Pixels")
                    .on_hover_text("pixel-perfect (nearest-neighbour) sampling")
                    .changed()
                {
                    self.nearest = px;
                    self.tex = None;
                }
                let mut ck = self.checker;
                if ui
                    .checkbox(&mut ck, "Alpha grid")
                    .on_hover_text("checkerboard behind transparent pixels")
                    .changed()
                {
                    self.checker = ck;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add(egui::Button::new("⟳").min_size(Vec2::new(22.0, 0.0)))
                        .on_hover_text("reload from disk")
                        .clicked()
                    {
                        if let Ok(src) = load(&self.path) {
                            self.src = src;
                            self.tex = None;
                            self.mtime = std::fs::metadata(&self.path)
                                .ok()
                                .and_then(|m| m.modified().ok());
                        }
                        ctx.request_repaint();
                    }
                });
            });
        });

        // ---- body: pan / zoom / inspect ----
        let body = ui.available_rect_before_wrap();
        let resp = ui.allocate_rect(body, egui::Sense::click_and_drag());

        if self.fit {
            self.zoom = zoom_to_fit(img_size, body.size());
            self.origin = (body.size() - img_size * self.zoom) * 0.5;
        }
        if self.pending != 1.0 {
            let (nz, o) = zoom_about(self.zoom, self.origin, body.size() * 0.5, self.pending);
            self.zoom = nz;
            self.origin = o;
            self.pending = 1.0;
            self.fit = false;
        }

        // wheel over the body pans; with Ctrl/⌘ it zooms toward the pointer
        if resp.hovered() {
            let (d, cmd) = ui.input(|i| (i.smooth_scroll_delta, i.modifiers.command));
            if d != Vec2::ZERO {
                if cmd && d.y != 0.0 {
                    let f = (1.0 + d.y * 0.004).clamp(0.5, 2.0);
                    let pivot = ctx.pointer_hover_pos().unwrap_or(body.center()) - body.min;
                    (self.zoom, self.origin) = zoom_about(self.zoom, self.origin, pivot, f);
                } else {
                    self.origin += d;
                }
                self.fit = false;
                ctx.request_repaint();
            }
        }
        // drag with primary/middle button pans
        if (resp.dragged_by(egui::PointerButton::Primary)
            || resp.dragged_by(egui::PointerButton::Middle))
            && !ui.input(|i| i.modifiers.command)
        {
            self.origin += resp.drag_delta();
            self.fit = false;
        }

        // ---- paint: backdrop, checkerboard, image, texel highlight ----
        let z = self.zoom;
        let rect = egui::Rect::from_min_size(body.min + self.origin, img_size * z);
        let p = ui.painter().with_clip_rect(body);
        p.rect_filled(body, 0.0, th.editor);
        if self.checker && self.src.has_alpha() {
            let ck = self.ensure_checker(ctx);
            let uv = egui::Rect::from_min_max(
                egui::pos2(0.0, 0.0),
                egui::pos2(
                    rect.width() / CHECK_TEX as f32,
                    rect.height() / CHECK_TEX as f32,
                ),
            );
            p.image(ck.id(), rect, uv, Color32::WHITE);
        }
        if let Some(tex) = &self.tex {
            p.image(
                tex.id(),
                rect,
                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        }
        p.rect_stroke(
            rect,
            0.0,
            egui::Stroke::new(1.0, th.border.gamma_multiply(0.8)),
            egui::StrokeKind::Middle,
        );

        let now = ctx.input(|i| i.time);
        let (w, h) = self.src.size();
        let mut info = format!("{w}×{h} px");
        let hover = resp
            .hover_pos()
            .and_then(|hp| texel_at(rect, z, hp))
            .and_then(|(x, y)| self.src.pixel(x, y).map(|px| (x, y, px)));
        if let Some((x, y, px)) = hover {
            info = format!("({x}, {y}) · {}", px.readout());
            // zoomed inspection aid: outline the texel under the pointer
            if z >= 6.0 {
                let r2 = egui::Rect::from_min_size(
                    rect.min + Vec2::new(x as f32 * z, y as f32 * z),
                    Vec2::splat(z),
                );
                p.rect_stroke(
                    r2,
                    0.0,
                    egui::Stroke::new(1.0, th.accent),
                    egui::StrokeKind::Inside,
                );
            }
        }
        if resp.double_clicked()
            && let Some((_, _, px)) = hover
        {
            ctx.copy_text(px.hex());
            self.flash = Some((px.hex(), now + 1.5));
        }
        if let Some((hex, until)) = &self.flash {
            if now < *until {
                info = format!("copied {hex}");
            } else {
                self.flash = None;
            }
        }

        // live readout chip, bottom-left of the body
        let gal = p.layout_no_wrap(info, FontId::proportional(12.0), th.text);
        let chip = Rect::from_min_size(
            body.min + Vec2::new(8.0, (body.height() - gal.size().y - 18.0).max(4.0)),
            gal.size() + Vec2::new(12.0, 8.0),
        );
        p.rect_filled(
            chip,
            4.0,
            th.tab_bar
                .gamma_multiply(if th.light { 0.92 } else { 1.15 }),
        );
        p.rect_stroke(
            chip,
            4.0,
            egui::Stroke::new(1.0, th.border),
            egui::StrokeKind::Middle,
        );
        p.galley(chip.min + Vec2::new(6.0, 4.0), gal, th.text);

        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::RgbaImage;

    fn tmp(tag: &str, ext: &str, bytes: &[u8]) -> std::path::PathBuf {
        let p =
            std::env::temp_dir().join(format!("svboard-image-{tag}-{}{ext}", std::process::id()));
        std::fs::write(&p, bytes).unwrap();
        p
    }

    fn png_2x2() -> Vec<u8> {
        let img = RgbaImage::from_pixel(2, 2, image::Rgba([10, 20, 30, 255]));
        let mut out = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        out
    }

    #[test]
    fn loads_bitmap_and_reads_pixels() {
        let d = tmp("png", ".png", &png_2x2());
        let v = ImageView::open(d.to_str().unwrap()).expect("open");
        assert_eq!(v.src.size(), (2, 2));
        assert!(v.src.has_alpha()); // rgba png
        assert_eq!(
            v.src.pixel(1, 1),
            Some(Pixel {
                r: 10,
                g: 20,
                b: 30,
                a: 255
            })
        );
        assert_eq!(v.src.pixel(2, 0), None); // out of bounds
        std::fs::remove_file(&d).ok();
    }

    #[test]
    fn sniffs_format_from_bytes() {
        // content is a png regardless of the bogus extension
        let d = tmp("sniff", ".nope", &png_2x2());
        assert!(ImageView::open(d.to_str().unwrap()).is_ok());
        std::fs::remove_file(&d).ok();
    }

    #[test]
    fn loads_svg_with_transparency() {
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect x="4" y="4" width="4" height="4" fill="#FF0000"/></svg>"##;
        let d = tmp("svg", ".svg", svg);
        let v = ImageView::open(d.to_str().unwrap()).expect("open");
        let (w, h) = v.src.size();
        assert_eq!((w, h), (20, 20)); // 10×10 rasterized at 2×
        assert!(v.src.has_alpha());
        // outside the red square: fully transparent (checker shows)
        let c = v.src.pixel(1, 1).unwrap();
        assert_eq!(c.a, 0);
        // middle of the red square: opaque red
        let m = v.src.pixel(w / 2, h / 2).unwrap();
        assert_eq!((m.a, m.r, m.g, m.b), (255, 255, 0, 0));
        std::fs::remove_file(&d).ok();
    }

    #[test]
    fn rejects_non_images() {
        let d = tmp("bad", ".png", b"definitely not a png");
        assert!(ImageView::open(d.to_str().unwrap()).is_err());
        std::fs::remove_file(&d).ok();
    }

    #[test]
    fn zoom_math() {
        assert_eq!(zoom_at(1.0, 1.25), 1.25);
        assert_eq!(zoom_at(ZOOM_MAX, 2.0), ZOOM_MAX); // clamped
        assert_eq!(zoom_at(ZOOM_MIN, 0.5), ZOOM_MIN);
        // fit: 100×50 image into 200×100 area → 2×; 100×100 into 50×50 → 0.5
        assert_eq!(
            zoom_to_fit(Vec2::new(100.0, 50.0), Vec2::new(200.0, 100.0)),
            2.0
        );
        assert_eq!(
            zoom_to_fit(Vec2::new(100.0, 100.0), Vec2::new(50.0, 50.0)),
            0.5
        );
        // zooming about a pivot keeps the same image point under it
        let pivot = Vec2::new(40.0, 40.0);
        let (nz, o) = zoom_about(1.0, Vec2::new(10.0, 10.0), pivot, 2.0);
        assert_eq!((pivot - o) / nz, (pivot - Vec2::new(10.0, 10.0)) / 1.0);
    }

    #[test]
    fn texel_mapping() {
        let r = Rect::from_min_size(Pos2::new(100.0, 100.0), Vec2::new(200.0, 100.0));
        assert_eq!(texel_at(r, 2.0, Pos2::new(100.0, 100.0)), Some((0, 0)));
        assert_eq!(texel_at(r, 2.0, Pos2::new(145.0, 135.0)), Some((22, 17)));
        assert_eq!(texel_at(r, 2.0, Pos2::new(99.0, 100.0)), None); // left of image
        assert_eq!(texel_at(r, 2.0, Pos2::new(301.0, 150.0)), None); // past right edge
    }

    #[test]
    fn unpremultiplies_texels() {
        assert_eq!(
            unpremultiply(128, 64, 0, 128),
            Pixel {
                r: 255,
                g: 128,
                b: 0,
                a: 128
            }
        );
        assert_eq!(
            unpremultiply(0, 0, 0, 0),
            Pixel {
                r: 0,
                g: 0,
                b: 0,
                a: 0
            }
        );
        assert_eq!(
            unpremultiply(255, 255, 255, 255),
            Pixel {
                r: 255,
                g: 255,
                b: 255,
                a: 255
            }
        );
    }

    #[test]
    fn pixel_readouts() {
        let p = Pixel {
            r: 0x1A,
            g: 0x2B,
            b: 0x3C,
            a: 255,
        };
        assert_eq!(p.hex(), "#1A2B3C");
        assert_eq!(p.readout(), "26 43 60 · #1A2B3C");
        let t = Pixel {
            r: 10,
            g: 20,
            b: 30,
            a: 51,
        };
        assert!(t.readout().contains("a 20%"));
    }
}
