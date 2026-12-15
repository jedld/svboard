//! Export the rendered circuit board (current theme and live values) as SVG or PNG.
use crate::gates::{self, Anchor, Canvas};
use crate::{App, dialogs, pal_rgb};
use eframe::egui::Color32;
use std::fmt::Write;

fn hex(c: Color32) -> String {
    format!("#{:02x}{:02x}{:02x}", c.r(), c.g(), c.b())
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// [`Canvas`] that appends SVG elements to a string, translated by `(ox, oy)`.
pub struct SvgCanvas<'a> {
    pub out: &'a mut String,
    pub ox: f32,
    pub oy: f32,
}

impl SvgCanvas<'_> {
    fn pts(&self, pts: &[(f32, f32)]) -> String {
        pts.iter()
            .map(|p| format!("{:.1},{:.1}", p.0 + self.ox, p.1 + self.oy))
            .collect::<Vec<_>>()
            .join(" ")
    }
}

fn paint_attrs(fill: Option<Color32>, stroke: Option<(f32, Color32)>) -> String {
    let f = fill.map_or("none".to_string(), hex);
    match stroke {
        Some((w, c)) => format!(
            "fill=\"{f}\" stroke=\"{}\" stroke-width=\"{w:.2}\" stroke-linejoin=\"round\"",
            hex(c)
        ),
        None => format!("fill=\"{f}\""),
    }
}

impl Canvas for SvgCanvas<'_> {
    fn line(&mut self, pts: &[(f32, f32)], width: f32, color: Color32) {
        let _ = writeln!(
            self.out,
            "<polyline points=\"{}\" fill=\"none\" stroke=\"{}\" stroke-width=\"{width:.2}\" stroke-linejoin=\"round\"/>",
            self.pts(pts),
            hex(color)
        );
    }
    fn poly(&mut self, pts: &[(f32, f32)], fill: Option<Color32>, stroke: Option<(f32, Color32)>) {
        let _ = writeln!(
            self.out,
            "<polygon points=\"{}\" {}/>",
            self.pts(pts),
            paint_attrs(fill, stroke)
        );
    }
    fn circle(
        &mut self,
        c: (f32, f32),
        r: f32,
        fill: Option<Color32>,
        stroke: Option<(f32, Color32)>,
    ) {
        let _ = writeln!(
            self.out,
            "<circle cx=\"{:.1}\" cy=\"{:.1}\" r=\"{r:.2}\" {}/>",
            c.0 + self.ox,
            c.1 + self.oy,
            paint_attrs(fill, stroke)
        );
    }
    fn text(&mut self, p: (f32, f32), s: &str, size: f32, color: Color32, anchor: Anchor) {
        let a = match anchor {
            Anchor::Left => "start",
            Anchor::Center => "middle",
            Anchor::Right => "end",
        };
        let _ = writeln!(
            self.out,
            "<text x=\"{:.1}\" y=\"{:.1}\" font-family=\"monospace\" font-size=\"{size:.1}\" fill=\"{}\" text-anchor=\"{a}\" dominant-baseline=\"central\">{}</text>",
            p.0 + self.ox,
            p.1 + self.oy,
            hex(color),
            esc(s)
        );
    }
}

impl App {
    /// Render the whole layout (not just the visible viewport) as an SVG document.
    pub fn render_svg(&self) -> Option<String> {
        if self.lay.boxes.is_empty() {
            return None;
        }
        let th = self.th;
        let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for b in &self.lay.boxes {
            x0 = x0.min(b.rect[0]);
            y0 = y0.min(b.rect[1]);
            x1 = x1.max(b.rect[2]);
            y1 = y1.max(b.rect[3]);
        }
        let pad = 40.0;
        let (x0, y0) = (x0 - pad, y0 - pad);
        let (w, h) = (x1 + pad - x0, y1 + pad - y0);
        let mut o = String::new();
        let _ = write!(
            o,
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w:.0}\" height=\"{h:.0}\" viewBox=\"{x0:.1} {y0:.1} {w:.1} {h:.1}\">\n<rect x=\"{x0:.1}\" y=\"{y0:.1}\" width=\"{w:.1}\" height=\"{h:.1}\" fill=\"{}\"/>\n",
            hex(th.board)
        );
        let mut boxes: Vec<_> = self.lay.boxes.iter().collect();
        boxes.sort_by_key(|b| b.depth);
        for b in boxes {
            let (bx, by, bw, bh) = (
                b.rect[0],
                b.rect[1],
                b.rect[2] - b.rect[0],
                b.rect[3] - b.rect[1],
            );
            if b.is_gen {
                let _ = writeln!(
                    o,
                    "<rect x=\"{bx:.1}\" y=\"{by:.1}\" width=\"{bw:.1}\" height=\"{bh:.1}\" rx=\"4\" fill=\"none\" stroke=\"{}\"/>\n<text x=\"{:.1}\" y=\"{:.1}\" font-family=\"sans-serif\" font-size=\"11\" fill=\"{}\">{}</text>",
                    hex(th.gen_stroke),
                    bx + 6.0,
                    by + 18.0,
                    hex(th.dim),
                    esc(&b.label)
                );
                continue;
            }
            let fill = if b.leaf { th.box_leaf } else { th.box_node };
            let _ = writeln!(
                o,
                "<rect x=\"{bx:.1}\" y=\"{by:.1}\" width=\"{bw:.1}\" height=\"{bh:.1}\" rx=\"6\" fill=\"{}\" stroke=\"{}\" stroke-width=\"1.4\"/>\n<text x=\"{:.1}\" y=\"{:.1}\" font-family=\"sans-serif\" font-size=\"12.5\" fill=\"{}\">{} : {}</text>",
                hex(fill),
                hex(th.box_stroke),
                bx + 8.0,
                by + 19.0,
                hex(th.box_label),
                esc(&b.label),
                esc(&b.module)
            );
        }
        for (sid, net) in &self.lay.gates {
            let Some(&[ox, oy]) = self.lay.gate_origin.get(sid) else {
                continue;
            };
            let mut canvas = SvgCanvas {
                out: &mut o,
                ox,
                oy,
            };
            let bg = if self.lay.gate_on_leaf(*sid) {
                th.box_leaf
            } else {
                th.box_node
            };
            if self.params.state_diagram {
                if let Some(fsm) = net.fsm.as_ref() {
                    let cur = crate::fsm::live_state(&self.sim, *sid, fsm);
                    crate::fsm::draw(fsm, &mut canvas, &th, cur);
                    continue;
                }
            }
            let live = |i| gates::live_value(&self.sim, *sid, &net.nodes[i]);
            let labels = gates::place_labels(net, &live);
            gates::draw(net, &mut canvas, &th, bg, &live, &labels);
        }
        for w in &self.lay.wires {
            if w.pts.len() < 2 {
                continue;
            }
            let pts: Vec<String> = w
                .pts
                .iter()
                .map(|p| format!("{:.1},{:.1}", p.x, p.y))
                .collect();
            let _ = writeln!(
                o,
                "<polyline points=\"{}\" fill=\"none\" stroke=\"{}\" stroke-width=\"1.2\" stroke-linejoin=\"round\"><title>{}</title></polyline>",
                pts.join(" "),
                hex(th.wire(pal_rgb(w.color))),
                esc(&w.label)
            );
        }
        for d in &self.lay.dots {
            let _ = writeln!(
                o,
                "<circle cx=\"{:.1}\" cy=\"{:.1}\" r=\"2.6\" fill=\"{}\"/>",
                d.pos.x,
                d.pos.y,
                hex(th.wire(pal_rgb(d.color)))
            );
        }
        for p in &self.lay.ports {
            let v = self.sim.read(&p.loc);
            let is_out = p.dir == "output";
            let body = if p.loc.w == 1 {
                if v.top() { th.pin_on } else { th.pin_off }
            } else if is_out {
                th.out_body
            } else {
                th.in_body
            };
            let _ = writeln!(
                o,
                "<circle cx=\"{:.1}\" cy=\"{:.1}\" r=\"3.4\" fill=\"{}\"/>",
                p.pos.x,
                p.pos.y,
                hex(body)
            );
            let mut txt = p.name.clone();
            if p.loc.w > 1 {
                let mut vs = v.fmt_compact();
                if vs.chars().count() > 14 {
                    vs = format!("{}…", vs.chars().take(13).collect::<String>());
                }
                txt = format!("{} {}", p.name, vs);
            } else if v.top() {
                txt = format!("{} ●", p.name);
            }
            let tw = txt.chars().count() as f32 * 6.0 + 4.0;
            let ax = p.pos.x - p.side as f32 * 8.0;
            let rx = if is_out { ax - tw } else { ax };
            let _ = writeln!(
                o,
                "<rect x=\"{:.1}\" y=\"{:.1}\" width=\"{tw:.1}\" height=\"14\" rx=\"2\" fill=\"{}\" fill-opacity=\"0.85\"/>\n<text x=\"{:.1}\" y=\"{:.1}\" font-family=\"monospace\" font-size=\"10\" fill=\"{}\" text-anchor=\"{}\">{}</text>",
                rx - 2.0,
                p.pos.y - 7.0,
                hex(th.pill),
                ax,
                p.pos.y + 3.5,
                hex(if is_out { th.out_text } else { th.in_text }),
                if is_out { "end" } else { "start" },
                esc(&txt)
            );
        }
        o.push_str("</svg>\n");
        Some(o)
    }

    /// Write the circuit to `path`; the extension (.svg / .png) selects the format.
    pub fn export_to(&self, path: &std::path::Path) -> Result<(), String> {
        let svg = self
            .render_svg()
            .ok_or("nothing to export: load a design first")?;
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("svg")
            .to_lowercase();
        if ext == "png" {
            use resvg::{tiny_skia, usvg};
            let mut opt = usvg::Options::default();
            opt.fontdb_mut().load_system_fonts();
            let tree = usvg::Tree::from_str(&svg, &opt).map_err(|e| e.to_string())?;
            let sz = tree.size();
            let scale = (2.0f32).min(8000.0 / sz.width().max(sz.height())).max(0.05);
            let (w, h) = (
                (sz.width() * scale).ceil() as u32,
                (sz.height() * scale).ceil() as u32,
            );
            let mut pm = tiny_skia::Pixmap::new(w.max(1), h.max(1)).ok_or("image too large")?;
            resvg::render(
                &tree,
                tiny_skia::Transform::from_scale(scale, scale),
                &mut pm.as_mut(),
            );
            pm.save_png(path).map_err(|e| e.to_string())
        } else {
            std::fs::write(path, svg).map_err(|e| e.to_string())
        }
    }

    pub fn export_dialog(&mut self) {
        let base = if self.sim.top != usize::MAX {
            self.sim.scopes[self.sim.top].name.clone()
        } else {
            "circuit".into()
        };
        // The picker runs on the dialog thread; `App::apply_dialog` writes the
        // file once the answer comes back, so a long-open save dialog cannot
        // make the window look dead (see `dialogs.rs`).
        self.start_dialog(dialogs::Kind::Export, move || {
            let dlg = rfd::FileDialog::new()
                .set_title("Export circuit image")
                .set_file_name(format!("{base}.svg"))
                .add_filter("SVG vector image", &["svg"])
                .add_filter("PNG image", &["png"]);
            dialogs::picked(dlg.save_file())
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn svg_canvas_emits_elements_with_offset_and_escaping() {
        let mut s = String::new();
        let red = Color32::from_rgb(255, 0, 0);
        {
            let mut c = SvgCanvas {
                out: &mut s,
                ox: 10.0,
                oy: 20.0,
            };
            c.line(&[(0.0, 0.0), (5.0, 0.0)], 1.0, red);
            c.poly(&[(0.0, 0.0), (1.0, 0.0), (1.0, 1.0)], Some(red), None);
            c.circle((1.0, 1.0), 2.0, None, Some((1.0, red)));
            c.text((0.0, 0.0), "a<b", 9.0, red, Anchor::Right);
        }
        assert!(s.contains("points=\"10.0,20.0 15.0,20.0\""));
        assert!(s.contains("<polygon") && s.contains("fill=\"#ff0000\""));
        assert!(s.contains("cx=\"11.0\" cy=\"21.0\""));
        assert!(s.contains("a&lt;b") && s.contains("text-anchor=\"end\""));
    }

    #[test]
    fn hex_and_escape() {
        assert_eq!(hex(Color32::from_rgb(1, 2, 255)), "#0102ff");
        assert_eq!(esc("<&\">"), "&lt;&amp;&quot;&gt;");
    }
}
