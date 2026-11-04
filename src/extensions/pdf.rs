//! Built-in extension: render PDF documents inside an editor tab.
//!
//! Registered as a `customEditors` contribution with selector `*.pdf`
//! (see `BUILTINS` in `super::mod`). Pages are rasterized with the pure-Rust
//! `pdf-render` crate; each page is rendered lazily (at most one page per
//! frame) into an egui texture, cached per quantized zoom level.

use super::{CustomEditor, EditorInstance};
use crate::theme::Theme;
use eframe::egui::{self, Color32, ColorImage, Context, TextureHandle, Vec2};
use pdf_render::RenderSettings;
use pdf_render::pdf_interpret::InterpreterSettings;
use pdf_render::pdf_syntax::Pdf;
use std::collections::{BTreeMap, HashMap};

pub fn factory() -> Box<dyn CustomEditor> {
    Box::new(PdfEditor)
}

struct PdfEditor;

impl CustomEditor for PdfEditor {
    fn open(&self, path: &str) -> Result<Box<dyn EditorInstance>, String> {
        Ok(Box::new(PdfEditor::view(path)?))
    }
}

impl PdfEditor {
    /// Concrete open, also used directly by unit tests.
    pub(crate) fn view(path: &str) -> Result<PdfView, String> {
        let bytes = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
        let doc = Pdf::new(bytes).map_err(|e| format!("{path}: invalid PDF ({e:?})"))?;
        let dims: Vec<(f32, f32)> = doc.pages().iter().map(|p| p.render_dimensions()).collect();
        if dims.is_empty() {
            return Err(format!("{path}: no pages"));
        }
        let mtime = std::fs::metadata(path).ok().and_then(|m| m.modified().ok());
        let n = dims.len();
        Ok(PdfView {
            path: path.to_string(),
            doc,
            dims,
            zoom: 1.0,
            tex: HashMap::new(),
            bucket: -1,
            pending: (0..n).map(|i| (i, ())).collect(),
            current: 0,
            mtime,
        })
    }
}

struct PdfView {
    path: String,
    doc: Pdf,
    /// Page size in points at scale 1.0, from the PDF media/crop box.
    dims: Vec<(f32, f32)>,
    /// 1.0 = fit width to the pane.
    zoom: f32,
    tex: HashMap<usize, TextureHandle>,
    /// Quantized render scale currently baked into `tex`.
    bucket: i32,
    /// Pages not yet rendered at the current bucket.
    pending: BTreeMap<usize, ()>,
    current: usize,
    mtime: Option<std::time::SystemTime>,
}

/// Quantize a scale to 1/8 steps so continuous zooming doesn't re-rasterize
/// on every pixel of change.
fn bucket_of(scale: f32) -> i32 {
    (scale * 8.0).round() as i32
}

impl PdfView {
    /// Render one page at `scale` and upload it as a texture.
    fn rasterize(&mut self, page: usize, scale: f32, ctx: &Context) {
        let Some(p) = self.doc.pages().get(page) else {
            return;
        };
        let pm = pdf_render::render(
            p,
            &InterpreterSettings::default(),
            &RenderSettings {
                x_scale: scale,
                y_scale: scale,
                ..Default::default()
            },
        );
        // The pixmap is premultiplied RGBA over a transparent background;
        // composite each pixel onto white (the paper color) so the texture
        // is opaque and displays identically over any editor theme.
        let img = ColorImage::from_rgb(
            [pm.width() as usize, pm.height() as usize],
            &pm.data()
                .iter()
                .flat_map(|px| {
                    let inv = 255 - px.a;
                    [
                        px.r as u16 + inv as u16,
                        px.g as u16 + inv as u16,
                        px.b as u16 + inv as u16,
                    ]
                    .map(|v| v.min(255) as u8)
                })
                .collect::<Vec<u8>>(),
        );
        let tex = ctx.load_texture(format!("pdf:{page}:{scale:.3}"), img, Default::default());
        self.tex.insert(page, tex);
        self.pending.remove(&page);
    }

    /// Re-open the document from disk if the file changed externally.
    fn maybe_reload(&mut self, ctx: &Context) {
        let now = std::fs::metadata(&self.path)
            .ok()
            .and_then(|m| m.modified().ok());
        if now.is_some() && now != self.mtime {
            self.mtime = now;
            if let Ok(bytes) = std::fs::read(&self.path)
                && let Ok(doc) = Pdf::new(bytes)
            {
                self.dims = doc.pages().iter().map(|p| p.render_dimensions()).collect();
                self.doc = doc;
                self.tex.clear();
                self.bucket = -1;
                self.pending = (0..self.dims.len()).map(|i| (i, ())).collect();
                ctx.request_repaint();
            }
        }
    }
}

impl EditorInstance for PdfView {
    fn view(&mut self, ui: &mut egui::Ui, th: &Theme, ctx: &Context) -> bool {
        self.maybe_reload(ctx);
        let total = self.dims.len();
        if total == 0 {
            return false;
        }

        // ---- toolbar: page nav + zoom ----
        egui::Frame::new().fill(th.tab_bar).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                if ui
                    .add(egui::Button::new("‹").min_size(Vec2::new(22.0, 0.0)))
                    .on_hover_text("previous page")
                    .clicked()
                {
                    self.current = self.current.saturating_sub(1);
                }
                ui.label(format!("{} / {}", self.current + 1, total));
                if ui
                    .add(egui::Button::new("›").min_size(Vec2::new(22.0, 0.0)))
                    .on_hover_text("next page")
                    .clicked()
                {
                    self.current = (self.current + 1).min(total - 1);
                }
                ui.separator();
                if ui
                    .add(egui::Button::new("−").min_size(Vec2::new(22.0, 0.0)))
                    .on_hover_text("zoom out")
                    .clicked()
                {
                    self.zoom = (self.zoom / 1.25).max(0.1);
                }
                if ui
                    .add(egui::Button::new("+").min_size(Vec2::new(22.0, 0.0)))
                    .on_hover_text("zoom in")
                    .clicked()
                {
                    self.zoom = (self.zoom * 1.25).min(8.0);
                }
                if ui
                    .add(egui::Button::new("⤢").min_size(Vec2::new(22.0, 0.0)))
                    .on_hover_text("fit width")
                    .clicked()
                {
                    self.zoom = 1.0;
                }
                ui.label(format!("{:.0}%", self.zoom * 100.0));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add(egui::Button::new("⟳").min_size(Vec2::new(22.0, 0.0)))
                        .on_hover_text("reload from disk")
                        .clicked()
                    {
                        self.tex.clear();
                        self.bucket = -1;
                        self.pending = (0..total).map(|i| (i, ())).collect();
                    }
                });
            });
        });

        // ---- pages ----
        let want_bucket = bucket_of(self.zoom);
        if want_bucket != self.bucket {
            self.tex.clear();
            self.bucket = want_bucket;
            self.pending = (0..total).map(|i| (i, ())).collect();
        }
        let avail_w = (ui.available_width() - 32.0).max(50.0);
        let scale_of = |i: usize| (self.zoom * avail_w / self.dims[i].0.max(1.0)).clamp(0.02, 16.0);

        egui::ScrollArea::vertical()
            .auto_shrink([false; 2])
            .show(ui, |ui| {
                ui.vertical_centered_justified(|ui| {
                    for i in 0..total {
                        let scale = scale_of(i);
                        let pw = self.dims[i].0 * scale;
                        let ph = self.dims[i].1 * scale;
                        if let Some(tex) = self.tex.get(&i) {
                            let (r, _resp) =
                                ui.allocate_at_least(Vec2::new(pw, ph), egui::Sense::hover());
                            // white page on the editor background
                            ui.painter().rect_filled(r, 0.0, Color32::WHITE);
                            ui.painter().image(
                                tex.id(),
                                r,
                                egui::Rect::from_min_max(
                                    egui::pos2(0.0, 0.0),
                                    egui::pos2(1.0, 1.0),
                                ),
                                Color32::WHITE,
                            );
                            if i == self.current {
                                ui.painter().rect_stroke(
                                    r,
                                    0.0,
                                    egui::Stroke::new(1.0, th.accent.gamma_multiply(0.6)),
                                    egui::StrokeKind::Inside,
                                );
                            }
                        } else {
                            // reserve space so the layout is stable while rasterizing
                            let (r, _resp) =
                                ui.allocate_at_least(Vec2::new(pw, ph), egui::Sense::hover());
                            ui.painter().rect_filled(
                                r.shrink(1.0),
                                0.0,
                                th.hover.gamma_multiply(0.3),
                            );
                            ui.painter().text(
                                r.center(),
                                egui::Align2::CENTER_CENTER,
                                format!("page {} — rendering…", i + 1),
                                egui::FontId::proportional(12.0),
                                th.dim,
                            );
                        }
                        ui.add_space(10.0);
                    }
                });
            });

        // Rasterize at most one pending page per frame to keep the UI alive;
        // the visible page first, then the rest in document order.
        if !self.pending.is_empty() {
            let page = if self.pending.contains_key(&self.current) {
                self.current
            } else {
                *self.pending.keys().next().unwrap()
            };
            let scale = scale_of(page);
            self.rasterize(page, scale, ctx);
            ctx.request_repaint();
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Build a tiny valid one-page PDF (100×50 pt, empty content) with
    /// correct xref offsets, so the test needs no third-party fixture file.
    fn minimal_pdf() -> Vec<u8> {
        let objs: [&str; 3] = [
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 50] >>",
        ];
        let mut out = b"%PDF-1.4\n".to_vec();
        let mut offs = Vec::new();
        for (i, body) in objs.iter().enumerate() {
            offs.push(out.len());
            out.extend(format!("{n} 0 obj\n{body}\nendobj\n", n = i + 1).bytes());
        }
        let xref = out.len();
        out.extend(format!("xref\n0 {}\n", objs.len() + 1).bytes());
        out.extend(b"0000000000 65535 f \n");
        for o in &offs {
            out.extend(format!("{o:010} 00000 n \n").bytes());
        }
        out.extend(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
                objs.len() + 1
            )
            .bytes(),
        );
        out
    }

    fn tmp_pdf(tag: &str, bytes: &[u8]) -> std::path::PathBuf {
        let p = std::env::temp_dir().join(format!("svboard-pdf-{tag}-{}.pdf", std::process::id()));
        std::fs::write(&p, bytes).unwrap();
        p
    }

    #[test]
    fn rejects_non_pdf() {
        let d = tmp_pdf("bad", b"not a pdf");
        let e = PdfEditor.open(d.to_str().unwrap());
        assert!(e.is_err());
        std::fs::remove_file(&d).ok();
    }

    #[test]
    fn opens_synthetic_pdf() {
        let d = tmp_pdf("ok", &minimal_pdf());
        let v = PdfEditor::view(d.to_str().unwrap()).expect("open");
        assert_eq!(v.dims.len(), 1);
        assert!(v.dims.iter().all(|(w, h)| *w > 0.0 && *h > 0.0));
        std::fs::remove_file(&d).ok();
    }

    #[test]
    fn rasterizes_pages_to_pixmaps() {
        let d = tmp_pdf("raster", &minimal_pdf());
        let v = PdfEditor::view(d.to_str().unwrap()).expect("open");
        let pm = pdf_render::render(
            v.doc.pages().first().unwrap(),
            &InterpreterSettings::default(),
            &RenderSettings {
                x_scale: 2.0,
                y_scale: 2.0,
                ..Default::default()
            },
        );
        assert_eq!((pm.width(), pm.height()), (200, 100));
        std::fs::remove_file(&d).ok();
    }

    #[test]
    fn bucket_quantizes() {
        assert_eq!(bucket_of(1.0), 8);
        assert_eq!(bucket_of(1.03), 8);
        assert!(bucket_of(0.5) < bucket_of(1.0));
    }
}
