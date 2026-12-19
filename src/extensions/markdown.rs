//! Built-in extension: render Markdown files inside an editor tab.
//!
//! Registered as a `customEditors` contribution with a brace-selector over the
//! common Markdown extensions (see `BUILTINS` in `super::mod`). Parsing is
//! `pulldown-cmark` with GFM (tables, strikethrough, task lists, autolinks) and
//! footnotes; the view is a reader's column — styled headings, task-list
//! checkboxes, code blocks that keep their language, block quotes, tables with
//! the alignment the delimiter row asked for.
//!
//! Inline images go through the same `image`/resvg pipeline as the image
//! viewer, so `![diagram](img/plan.svg)` inside a README renders beside the
//! text it belongs to; destinations may be relative to the Markdown file,
//! absolute, or `file://`, and remote `http(s)` images render as a link the
//! browser opens. Links follow the same split: `http(s)`/`mailto` go to the
//! system browser, local files are queued for the app to open in the editor
//! (`Host::take_local_links` → `TabOp::OpenLink`).
//!
//! The buffer is read from disk and re-read when the file changes underneath
//! (the same mtime guard the PDF and image viewers use), so editing happens
//! in another tool — or after disabling this extension in the Extensions
//! panel, which hands `.md` back to the text editor.

use super::{CustomEditor, EditorInstance};
use crate::theme::Theme;
use eframe::egui::{
    self, Context, FontId, Rect, RichText, Sense, Stroke, TextureHandle, TextureOptions, Vec2,
};
use pulldown_cmark::{Alignment, CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub fn factory() -> Box<dyn CustomEditor> {
    Box::new(MarkdownEditor)
}

struct MarkdownEditor;

impl CustomEditor for MarkdownEditor {
    fn open(&self, path: &str) -> Result<Box<dyn EditorInstance>, String> {
        Ok(Box::new(MarkdownView::open(path)?))
    }
}

/// Widest the reading column gets, in points — beyond this a line of prose
/// stops being readable, whatever the window is worth.
const COL_MAX: f32 = 920.0;

// -------------------------------------------------------------------- model

/// One styled run of inline content: a paragraph is a sequence of these.
#[derive(Clone, Debug, PartialEq)]
pub struct Span {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    /// Inline code: monospace on a subtle background.
    pub code: bool,
    /// Link destination when this run sits inside a link.
    pub link: Option<String>,
}

impl Span {
    fn plain(text: impl Into<String>) -> Span {
        Span {
            text: text.into(),
            bold: false,
            italic: false,
            strike: false,
            code: false,
            link: None,
        }
    }
}

/// An image reference inside the flow of a paragraph.
#[derive(Clone, Debug, PartialEq)]
pub struct Img {
    /// Destination exactly as written (relative, absolute, `file://`, or a URL).
    pub dest: String,
    pub alt: String,
}

/// One piece of a paragraph or heading, in source order.
#[derive(Clone, Debug, PartialEq)]
pub enum Flow {
    Text(Span),
    Image(Img),
    /// Raw inline HTML: rendered as dim monospace, as written.
    Html(String),
}

#[derive(Clone, Debug)]
pub enum Block {
    Heading {
        level: u8,
        flows: Vec<Flow>,
    },
    Para(Vec<Flow>),
    Code {
        lang: Option<String>,
        code: String,
    },
    Quote(Vec<Block>),
    List {
        ordered: bool,
        start: u64,
        items: Vec<Item>,
    },
    Table {
        align: Vec<Alignment>,
        header: Vec<Vec<Flow>>,
        rows: Vec<Vec<Vec<Flow>>>,
    },
    Rule,
    /// A footnote definition: its label, then its blocks.
    FootNote {
        label: String,
        blocks: Vec<Block>,
    },
}

#[derive(Clone, Debug)]
pub struct Item {
    /// Task-list checkbox state (`- [ ]` / `- [x]`), when the item had one.
    pub task: Option<bool>,
    pub blocks: Vec<Block>,
}

// ------------------------------------------------------------------- parse

/// Markdown text → blocks. Pure: the view only draws what comes back.
pub fn parse(md: &str) -> Vec<Block> {
    let mut opts = Options::empty();
    opts.insert(Options::ENABLE_TABLES);
    opts.insert(Options::ENABLE_STRIKETHROUGH);
    opts.insert(Options::ENABLE_TASKLISTS);
    opts.insert(Options::ENABLE_FOOTNOTES);

    // Where a finished block lands: the document, a quote, a list item, or a
    // footnote definition. A list frame holds items, never blocks of its own.
    enum Frame {
        Top(Vec<Block>),
        Quote(Vec<Block>),
        List {
            ordered: bool,
            start: u64,
            items: Vec<Item>,
        },
        Item {
            task: Option<bool>,
            blocks: Vec<Block>,
        },
        FootNote {
            label: String,
            blocks: Vec<Block>,
        },
    }
    fn sink(stack: &mut [Frame]) -> &mut Vec<Block> {
        match stack.last_mut() {
            Some(Frame::Top(v))
            | Some(Frame::Quote(v))
            | Some(Frame::Item { blocks: v, .. })
            | Some(Frame::FootNote { blocks: v, .. }) => v,
            // a list frame's direct sink is its last item
            Some(Frame::List { items, .. }) => items
                .last_mut()
                .map(|it| &mut it.blocks)
                .expect("a list frame always has its item pushed before any block can land"),
            None => panic!("empty frame stack"),
        }
    }

    struct Tbl {
        align: Vec<Alignment>,
        head: Vec<Vec<Flow>>,
        rows: Vec<Vec<Vec<Flow>>>,
        row: Vec<Vec<Flow>>,
        in_head: bool,
    }

    let mut stack = vec![Frame::Top(Vec::new())];
    let mut bold = false;
    let mut italic = false;
    let mut strike = false;
    // Open link destinations, innermost last — a span inside two nested links
    // carries the inner one.
    let mut links: Vec<String> = Vec::new();
    let mut flows: Vec<Flow> = Vec::new();
    let mut img: Option<(String, String)> = None; // (dest, alt-so-far)
    let mut code: Option<(Option<String>, String)> = None;
    let mut html: Option<String> = None;
    let mut tbl: Option<Tbl> = None;
    // Headings never nest, so one slot carries the level from Start to End.
    let mut heading_level: Option<u8> = None;

    for ev in Parser::new_ext(md, opts) {
        match ev {
            Event::Start(Tag::Paragraph) => flows.clear(),
            Event::End(TagEnd::Paragraph) => {
                if !flows.is_empty() {
                    sink(&mut stack).push(Block::Para(std::mem::take(&mut flows)));
                }
            }
            Event::Start(Tag::Heading { level, .. }) => {
                flows.clear();
                heading_level = Some(level as u8);
            }
            Event::End(TagEnd::Heading(_)) => {
                let level = heading_level.take().unwrap_or(1);
                sink(&mut stack).push(Block::Heading {
                    level,
                    flows: std::mem::take(&mut flows),
                });
            }
            Event::Start(Tag::CodeBlock(kind)) => {
                let lang = match kind {
                    CodeBlockKind::Indented => None,
                    CodeBlockKind::Fenced(s) => {
                        let t = s.to_string();
                        t.split_whitespace().next().map(str::to_string)
                    }
                };
                code = Some((lang, String::new()));
            }
            Event::End(TagEnd::CodeBlock) => {
                if let Some((lang, c)) = code.take() {
                    sink(&mut stack).push(Block::Code { lang, code: c });
                }
            }
            Event::Start(Tag::HtmlBlock) => html = Some(String::new()),
            Event::End(TagEnd::HtmlBlock) => {
                if let Some(mut h) = html.take() {
                    if h.ends_with('\n') {
                        h.pop();
                    }
                    sink(&mut stack).push(Block::Code {
                        lang: None,
                        code: h,
                    });
                }
            }
            Event::Start(Tag::BlockQuote(_)) => stack.push(Frame::Quote(Vec::new())),
            Event::End(TagEnd::BlockQuote(_)) => {
                let inner = match stack.pop() {
                    Some(Frame::Quote(v)) => v,
                    _ => Vec::new(),
                };
                sink(&mut stack).push(Block::Quote(inner));
            }
            Event::Start(Tag::List(start)) => {
                // A tight list's first text arrives without a Paragraph tag
                // around it; whatever flowed before this list belongs to the
                // container it sits in, so flush before the list frame pushes.
                if !flows.is_empty() {
                    sink(&mut stack).push(Block::Para(std::mem::take(&mut flows)));
                }
                stack.push(Frame::List {
                    ordered: start.is_some(),
                    start: start.unwrap_or(1),
                    items: Vec::new(),
                })
            }
            Event::End(TagEnd::List(_)) => {
                if let Some(Frame::List {
                    ordered,
                    start,
                    items,
                }) = stack.pop()
                {
                    sink(&mut stack).push(Block::List {
                        ordered,
                        start,
                        items,
                    });
                }
            }
            Event::Start(Tag::Item) => stack.push(Frame::Item {
                task: None,
                blocks: Vec::new(),
            }),
            Event::End(TagEnd::Item) => {
                let (task, mut blocks) = match stack.pop() {
                    Some(Frame::Item { task, blocks }) => (task, blocks),
                    _ => (None, Vec::new()),
                };
                // Tight items carry their text without a Paragraph tag: the
                // flows accumulated between the item markers are the item's
                // first paragraph.
                if !flows.is_empty() {
                    blocks.push(Block::Para(std::mem::take(&mut flows)));
                }
                if let Some(Frame::List { items, .. }) = stack.last_mut() {
                    items.push(Item { task, blocks });
                }
            }
            Event::TaskListMarker(done) => {
                if let Some(Frame::Item { task, .. }) = stack.last_mut() {
                    *task = Some(done);
                }
            }
            Event::Start(Tag::Table(align)) => {
                tbl = Some(Tbl {
                    align,
                    head: Vec::new(),
                    rows: Vec::new(),
                    row: Vec::new(),
                    in_head: false,
                })
            }
            Event::Start(Tag::TableHead) => {
                if let Some(t) = tbl.as_mut() {
                    t.in_head = true;
                }
            }
            Event::End(TagEnd::TableHead) => {
                if let Some(t) = tbl.as_mut() {
                    // The header row has no TableRow of its own — its cells
                    // landed straight into the row buffer.
                    if t.head.is_empty() {
                        t.head = std::mem::take(&mut t.row);
                    }
                    t.in_head = false;
                }
            }
            Event::Start(Tag::TableRow) => {
                if let Some(t) = tbl.as_mut() {
                    t.row = Vec::new();
                }
            }
            Event::Start(Tag::TableCell) => flows.clear(),
            Event::End(TagEnd::TableCell) => {
                if let Some(t) = tbl.as_mut() {
                    t.row.push(std::mem::take(&mut flows));
                }
            }
            Event::End(TagEnd::TableRow) => {
                if let Some(t) = tbl.as_mut() {
                    let row = std::mem::take(&mut t.row);
                    if t.in_head && t.head.is_empty() {
                        t.head = row;
                    } else {
                        t.rows.push(row);
                    }
                }
            }
            Event::End(TagEnd::Table) => {
                if let Some(t) = tbl.take() {
                    sink(&mut stack).push(Block::Table {
                        align: t.align,
                        header: t.head,
                        rows: t.rows,
                    });
                }
            }
            Event::Rule => sink(&mut stack).push(Block::Rule),
            Event::Start(Tag::FootnoteDefinition(label)) => stack.push(Frame::FootNote {
                label: label.to_string(),
                blocks: Vec::new(),
            }),
            Event::End(TagEnd::FootnoteDefinition) => {
                if let Some(Frame::FootNote { label, blocks }) = stack.pop() {
                    sink(&mut stack).push(Block::FootNote { label, blocks });
                }
            }
            Event::FootnoteReference(label) => flows.push(Flow::Text(Span {
                text: format!("[^{label}]"),
                link: Some(format!("#fn-{label}")),
                ..Span::plain("")
            })),
            Event::Text(t) => {
                if let Some((_, buf)) = code.as_mut() {
                    buf.push_str(&t);
                } else if let Some((_, alt)) = img.as_mut() {
                    alt.push_str(&t);
                } else {
                    let mut sp = Span::plain(t.as_ref());
                    sp.bold = bold;
                    sp.italic = italic;
                    sp.strike = strike;
                    sp.link = links.last().cloned();
                    flows.push(Flow::Text(sp));
                }
            }
            Event::Code(c) => {
                if let Some((_, alt)) = img.as_mut() {
                    alt.push_str(&c);
                } else {
                    let mut sp = Span::plain(c.as_ref());
                    sp.bold = bold;
                    sp.italic = italic;
                    sp.strike = strike;
                    sp.code = true;
                    sp.link = links.last().cloned();
                    flows.push(Flow::Text(sp));
                }
            }
            Event::SoftBreak => {
                if code.is_none() {
                    flows.push(Flow::Text(Span::plain(" ")));
                }
            }
            Event::HardBreak => {
                if code.is_none() {
                    flows.push(Flow::Text(Span::plain("\n")));
                }
            }
            Event::Html(h) => {
                if let Some(buf) = html.as_mut() {
                    buf.push_str(&h);
                } else {
                    flows.push(Flow::Html(h.to_string()));
                }
            }
            Event::InlineHtml(h) => flows.push(Flow::Html(h.to_string())),
            Event::Start(Tag::Emphasis) => italic = true,
            Event::End(TagEnd::Emphasis) => italic = false,
            Event::Start(Tag::Strong) => bold = true,
            Event::End(TagEnd::Strong) => bold = false,
            Event::Start(Tag::Strikethrough) => strike = true,
            Event::End(TagEnd::Strikethrough) => strike = false,
            Event::Start(Tag::Link { dest_url, .. }) => links.push(dest_url.to_string()),
            Event::End(TagEnd::Link) => {
                links.pop();
            }
            Event::Start(Tag::Image { dest_url, .. }) => {
                img = Some((dest_url.to_string(), String::new()));
            }
            Event::End(TagEnd::Image) => {
                if let Some((dest, alt)) = img.take() {
                    flows.push(Flow::Image(Img { dest, alt }));
                }
            }
            _ => {}
        }
    }

    let Frame::Top(blocks) = stack.pop().expect("one frame always left") else {
        unreachable!()
    };
    blocks
}

// ------------------------------------------------------- image resolution

/// Percent-decode a URL component (`%20` → space); anything that is not a
/// valid escape is copied through, because a literal `%` in a filename is
/// more likely than a broken escape.
pub fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Resolve an image destination against the Markdown file's folder. Remote
/// destinations and empty ones come back as `None` (the view renders those as
/// a link or nothing); local ones as a path, absolute or joined.
pub fn resolve_img(md_dir: &Path, dest: &str) -> Option<PathBuf> {
    let d = dest.trim();
    if d.is_empty() {
        return None;
    }
    if d.starts_with("http://") || d.starts_with("https://") || d.starts_with("data:") {
        return None;
    }
    let d = match d.strip_prefix("file://") {
        Some(rest) => percent_decode(rest),
        None => percent_decode(d),
    };
    let p = Path::new(&d);
    if p.is_absolute() {
        Some(p.to_path_buf())
    } else {
        Some(md_dir.join(p))
    }
}

// -------------------------------------------------------------------- view

struct CachedImg {
    mtime: Option<std::time::SystemTime>,
    tex: TextureHandle,
    /// Natural size in pixels.
    size: Vec2,
}

/// The rendered Markdown view for one file.
pub struct MarkdownView {
    path: String,
    mtime: Option<std::time::SystemTime>,
    blocks: Vec<Block>,
    imgs: HashMap<PathBuf, CachedImg>,
    /// Local link clicks queued for the app to open.
    pending_links: Vec<String>,
    /// Counter so repeated code blocks / tables get distinct ids in a frame.
    seq: usize,
}

impl MarkdownView {
    /// Read and parse `path`.
    pub fn open(path: &str) -> Result<MarkdownView, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
        let blocks = parse(&text);
        let mtime = std::fs::metadata(path).ok().and_then(|m| m.modified().ok());
        Ok(MarkdownView {
            path: path.to_string(),
            mtime,
            blocks,
            imgs: HashMap::new(),
            pending_links: Vec::new(),
            seq: 0,
        })
    }

    /// Re-read from disk when the file changed underneath (mirrors `pdf.rs`).
    fn maybe_reload(&mut self, ctx: &Context) {
        let now = std::fs::metadata(&self.path)
            .ok()
            .and_then(|m| m.modified().ok());
        if now.is_some()
            && now != self.mtime
            && let Ok(text) = std::fs::read_to_string(&self.path)
        {
            self.blocks = parse(&text);
            self.mtime = now;
            ctx.request_repaint();
        }
    }

    fn md_dir(&self) -> PathBuf {
        Path::new(&self.path)
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_default()
    }

    /// A link was clicked: remote destinations go to the browser, local files
    /// are queued for the app.
    fn follow_link(&mut self, ctx: &Context, dest: &str) {
        let d = dest.trim();
        if d.is_empty() || d.starts_with('#') {
            return;
        }
        if d.starts_with("http://") || d.starts_with("https://") || d.starts_with("mailto:") {
            ctx.open_url(egui::OpenUrl::new_tab(d));
            return;
        }
        let d = d.strip_prefix("file://").unwrap_or(d);
        let decoded = percent_decode(d);
        let p = Path::new(&decoded);
        let full = if p.is_absolute() {
            p.to_path_buf()
        } else {
            self.md_dir().join(p)
        };
        self.pending_links.push(full.to_string_lossy().into_owned());
    }

    fn draw_image(&mut self, ui: &mut egui::Ui, img: &Img, th: &Theme, ctx: &Context) {
        let d = img.dest.trim();
        if d.starts_with("http://") || d.starts_with("https://") {
            let resp = ui.add(
                egui::Label::new(
                    RichText::new(format!("[image: {}]({d})", img.alt))
                        .color(th.accent)
                        .underline(),
                )
                .sense(Sense::click()),
            );
            if resp.clicked() {
                ctx.open_url(egui::OpenUrl::new_tab(d));
            }
            return;
        }
        let Some(p) = resolve_img(&self.md_dir(), d) else {
            if !img.alt.is_empty() {
                ui.colored_label(th.dim, format!("[{}]", img.alt));
            }
            return;
        };
        let mtime = std::fs::metadata(&p).ok().and_then(|m| m.modified().ok());
        if self.imgs.get(&p).map(|c| c.mtime) != Some(mtime) {
            match super::image::load(&p.to_string_lossy()) {
                Ok(src) => {
                    let size = Vec2::new(src.size().0 as f32, src.size().1 as f32);
                    let color = src.to_color_image();
                    let tex = match self.imgs.get_mut(&p) {
                        Some(c) => {
                            c.tex.set(color, TextureOptions::LINEAR);
                            c.tex.clone()
                        }
                        None => ctx.load_texture(
                            format!("md-img:{}", p.display()),
                            color,
                            TextureOptions::LINEAR,
                        ),
                    };
                    self.imgs.insert(p.clone(), CachedImg { mtime, tex, size });
                }
                Err(e) => {
                    ui.colored_label(th.dim, format!("image unavailable — {e}"));
                    return;
                }
            }
        }
        let Some(c) = self.imgs.get(&p) else { return };
        // Shrink to the column, never enlarge: a 40×40 icon stays an icon.
        let colw = ui.available_width().max(64.0);
        let scale = (colw / c.size.x.max(1.0)).min(1.0);
        let disp = c.size * scale;
        let resp = ui.add(
            egui::Image::from_texture(egui::load::SizedTexture::from_handle(&c.tex))
                .fit_to_exact_size(disp)
                .maintain_aspect_ratio(true),
        );
        if !img.alt.is_empty() {
            resp.on_hover_text(&img.alt);
        }
    }

    /// Draw a run of inline content: consecutive text spans flow and wrap as
    /// one paragraph row; images break the row and take the column width.
    /// `hdr` bolds the runs (headings and table header rows).
    fn draw_flows(
        &mut self,
        ui: &mut egui::Ui,
        flows: &[Flow],
        th: &Theme,
        ctx: &Context,
        base: Option<FontId>,
        hdr: bool,
    ) {
        let mut i = 0;
        while i < flows.len() {
            let start = i;
            while i < flows.len() && !matches!(flows[i], Flow::Image(_)) {
                i += 1;
            }
            if i > start {
                ui.horizontal_wrapped(|ui| {
                    for f in &flows[start..i] {
                        match f {
                            Flow::Text(sp) => {
                                let mut rt = RichText::new(&sp.text);
                                if let Some(b) = &base {
                                    rt = rt.font(b.clone());
                                }
                                if sp.bold || hdr {
                                    rt = rt.strong();
                                }
                                if sp.italic {
                                    rt = rt.italics();
                                }
                                if sp.strike {
                                    rt = rt.strikethrough();
                                }
                                if sp.code {
                                    rt = rt.code().background_color(th.input);
                                }
                                if sp.link.is_some() {
                                    rt = rt.color(th.accent).underline();
                                }
                                let label = egui::Label::new(rt);
                                let label = if sp.link.is_some() {
                                    label.sense(Sense::click())
                                } else {
                                    label
                                };
                                let resp = ui.add(label);
                                if let Some(dest) = &sp.link {
                                    if resp.clicked() {
                                        self.follow_link(ctx, dest);
                                    }
                                }
                            }
                            Flow::Html(h) => {
                                let t = h.trim();
                                if !t.is_empty() {
                                    ui.label(RichText::new(t).monospace().color(th.dim));
                                }
                            }
                            Flow::Image(_) => {}
                        }
                    }
                });
            }
            while i < flows.len() && matches!(flows[i], Flow::Image(_)) {
                if let Flow::Image(im) = &flows[i] {
                    ui.add_space(4.0);
                    self.draw_image(ui, im, th, ctx);
                    ui.add_space(4.0);
                }
                i += 1;
            }
        }
    }

    /// One table cell: its flows, aligned inside the column the grid gave it.
    fn draw_cell(
        &mut self,
        ui: &mut egui::Ui,
        flows: &[Flow],
        align: Alignment,
        th: &Theme,
        ctx: &Context,
        header: bool,
    ) {
        match align {
            Alignment::Right => {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::TOP), |ui| {
                    self.draw_flows(ui, flows, th, ctx, None, header)
                });
            }
            Alignment::Center => {
                ui.with_layout(
                    egui::Layout::top_down_justified(egui::Align::Center),
                    |ui| self.draw_flows(ui, flows, th, ctx, None, header),
                );
            }
            _ => {
                self.draw_flows(ui, flows, th, ctx, None, header);
            }
        }
    }

    fn draw_block(&mut self, ui: &mut egui::Ui, b: Block, th: &Theme, ctx: &Context) {
        self.seq += 1;
        match b {
            Block::Heading { level, flows } => {
                let size = match level {
                    1 => 28.0,
                    2 => 22.0,
                    3 => 18.0,
                    4 => 16.0,
                    5 => 14.5,
                    _ => 13.5,
                };
                ui.add_space(if level <= 2 { 10.0 } else { 7.0 });
                self.draw_flows(ui, &flows, th, ctx, Some(FontId::proportional(size)), true);
                if level <= 2 {
                    ui.add_space(3.0);
                    ui.separator();
                }
            }
            Block::Para(flows) => {
                ui.add_space(6.0);
                self.draw_flows(ui, &flows, th, ctx, None, false);
            }
            Block::Code { lang, code } => {
                ui.add_space(4.0);
                let frame = egui::Frame::new()
                    .fill(th.editor)
                    .stroke(Stroke::new(1.0, th.border))
                    .corner_radius(4.0)
                    .inner_margin(egui::Margin::same(8));
                frame.show(ui, |ui| {
                    if let Some(l) = lang.as_deref().filter(|l| !l.is_empty()) {
                        ui.label(RichText::new(l).small().color(th.dim));
                        ui.add_space(2.0);
                    }
                    egui::ScrollArea::horizontal()
                        .id_salt(("md-code", self.seq))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new(code.trim_end_matches('\n'))
                                    .monospace()
                                    .size(13.0)
                                    .line_height(Some(16.0)),
                            );
                        });
                });
                ui.add_space(4.0);
            }
            Block::Quote(inner) => {
                ui.add_space(4.0);
                let frame = egui::Frame::new()
                    .inner_margin(egui::Margin::symmetric(10, 4))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        for b in inner {
                            self.draw_block(ui, b, th, ctx);
                        }
                    });
                let r = frame.response.rect;
                ui.painter().rect_filled(
                    Rect::from_min_max(
                        egui::pos2(r.min.x, r.min.y),
                        egui::pos2(r.min.x + 3.0, r.max.y),
                    ),
                    0.0,
                    th.accent,
                );
                ui.add_space(4.0);
            }
            Block::List {
                ordered,
                start,
                items,
            } => {
                ui.add_space(2.0);
                // One slot width for every marker in the list, so the content
                // column lines up whether the markers are "•" or "10.".
                let widest = if ordered {
                    format!("{}.", start + items.len().saturating_sub(1) as u64)
                } else {
                    "•".to_string()
                };
                for (i, it) in items.into_iter().enumerate() {
                    ui.horizontal(|ui| {
                        ui.add_space(4.0);
                        match it.task {
                            Some(done) => {
                                let mut d = done;
                                ui.add(egui::Checkbox::without_text(&mut d));
                            }
                            None => {
                                let marker = if ordered {
                                    format!("{}.", start + i as u64)
                                } else {
                                    widest.clone()
                                };
                                ui.add_sized(
                                    Vec2::new(26.0, 0.0),
                                    egui::Label::new(RichText::new(marker).color(th.dim)),
                                );
                            }
                        }
                        ui.vertical(|ui| {
                            for b in it.blocks {
                                self.draw_block(ui, b, th, ctx);
                            }
                        });
                    });
                }
                ui.add_space(2.0);
            }
            Block::Table {
                align,
                header,
                rows,
            } => {
                let ncols = align
                    .len()
                    .max(header.iter().map(Vec::len).max().unwrap_or(0))
                    .max(rows.iter().map(Vec::len).max().unwrap_or(0));
                if ncols == 0 {
                    return;
                }
                ui.add_space(4.0);
                egui::Grid::new(("md-table", self.seq))
                    .num_columns(ncols)
                    .spacing(Vec2::new(18.0, 6.0))
                    .striped(true)
                    .show(ui, |ui| {
                        for (ci, cell) in header.iter().enumerate() {
                            let a = align.get(ci).copied().unwrap_or(Alignment::None);
                            self.draw_cell(ui, cell, a, th, ctx, true);
                        }
                        ui.end_row();
                        for row in &rows {
                            for (ci, cell) in row.iter().enumerate() {
                                let a = align.get(ci).copied().unwrap_or(Alignment::None);
                                self.draw_cell(ui, cell, a, th, ctx, false);
                            }
                            ui.end_row();
                        }
                    });
                ui.add_space(4.0);
            }
            Block::Rule => {
                ui.add_space(6.0);
                ui.separator();
                ui.add_space(6.0);
            }
            Block::FootNote { label, blocks } => {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("[^{label}]")).color(th.dim).strong());
                    ui.vertical(|ui| {
                        for b in blocks {
                            self.draw_block(ui, b, th, ctx);
                        }
                    });
                });
            }
        }
    }
}

impl EditorInstance for MarkdownView {
    fn take_local_links(&mut self) -> Vec<String> {
        std::mem::take(&mut self.pending_links)
    }

    fn view(&mut self, ui: &mut egui::Ui, th: &Theme, ctx: &Context) -> bool {
        self.maybe_reload(ctx);
        // Per-frame counter: ids built from it must be the same on every
        // frame for the same block, or a fresh Grid would re-run its sizing
        // pass (and stay invisible) forever.
        self.seq = 0;
        let blocks = std::mem::take(&mut self.blocks);
        egui::ScrollArea::vertical()
            .id_salt(("md-view", self.path.clone()))
            .show(ui, |ui| {
                let avail = ui.available_width();
                let col = (avail - 32.0).clamp(320.0, COL_MAX);
                let pad = ((avail - col) / 2.0).max(16.0);
                ui.horizontal(|ui| {
                    ui.add_space(pad);
                    // vertical, not scope: a scope inside a horizontal row keeps
                    // the row layout, which would lay every block side by side.
                    ui.vertical(|ui| {
                        ui.set_width(col);
                        for b in &blocks {
                            self.draw_block(ui, b.clone(), th, ctx);
                        }
                    });
                });
            });
        self.blocks = blocks;
        false
    }
}

// ------------------------------------------------------------------- tests

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(blocks: &[Block]) -> Vec<String> {
        // flatten every span's text, for shape assertions
        fn walk(b: &Block, out: &mut Vec<String>) {
            match b {
                Block::Heading { flows, .. } | Block::Para(flows) => {
                    for f in flows {
                        if let Flow::Text(sp) = f {
                            out.push(sp.text.clone());
                        }
                    }
                }
                Block::Code { code, .. } => out.push(code.clone()),
                Block::Quote(inner) => inner.iter().for_each(|b| walk(b, out)),
                Block::List { items, .. } => {
                    for it in items {
                        it.blocks.iter().for_each(|b| walk(b, out));
                    }
                }
                Block::Table { header, rows, .. } => {
                    for row in std::iter::once(header).chain(rows.iter()) {
                        for cell in row {
                            for f in cell {
                                if let Flow::Text(sp) = f {
                                    out.push(sp.text.clone());
                                }
                            }
                        }
                    }
                }
                Block::Rule => {}
                Block::FootNote { blocks, .. } => blocks.iter().for_each(|b| walk(b, out)),
            }
        }
        blocks
            .iter()
            .map(|b| {
                let mut v = Vec::new();
                walk(b, &mut v);
                v.join("|")
            })
            .collect()
    }

    /// The text of every cell in one table row, in order.
    fn row_texts(row: &[Vec<Flow>]) -> Vec<String> {
        row.iter()
            .flat_map(|cell| {
                cell.iter().filter_map(|f| match f {
                    Flow::Text(sp) => Some(sp.text.clone()),
                    _ => None,
                })
            })
            .collect()
    }

    #[test]
    fn headings_carry_their_level() {
        let b = parse("# one\n\n### three\n");
        assert_eq!(b.len(), 2);
        assert!(matches!(&b[0], Block::Heading { level: 1, .. }));
        assert!(matches!(&b[1], Block::Heading { level: 3, .. }));
        assert_eq!(texts(&b), vec!["one", "three"]);
    }

    #[test]
    fn inline_styles_survive() {
        let b = parse("a **b** _c_ `d` [e](f.g) ~~h~~\n");
        let Block::Para(flows) = &b[0] else {
            panic!("para")
        };
        let got: Vec<(String, bool, bool, bool, bool, Option<String>)> = flows
            .iter()
            .map(|f| match f {
                Flow::Text(sp) => (
                    sp.text.clone(),
                    sp.bold,
                    sp.italic,
                    sp.strike,
                    sp.code,
                    sp.link.clone(),
                ),
                _ => (String::new(), false, false, false, false, None),
            })
            .collect();
        assert!(got.contains(&(String::from("b"), true, false, false, false, None)));
        assert!(got.contains(&(String::from("c"), false, true, false, false, None)));
        assert!(got.contains(&(String::from("d"), false, false, false, true, None)));
        assert!(got.contains(&(
            String::from("e"),
            false,
            false,
            false,
            false,
            Some(String::from("f.g"))
        )));
        assert!(got.contains(&(String::from("h"), false, false, true, false, None)));
    }

    #[test]
    fn nested_lists_and_tasks() {
        let b = parse("- one\n- [x] two\n  - deep\n- [ ] three\n");
        assert_eq!(b.len(), 1);
        let Block::List { ordered, items, .. } = &b[0] else {
            panic!("list")
        };
        assert!(!ordered);
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].task, None);
        assert_eq!(items[1].task, Some(true));
        assert_eq!(items[2].task, Some(false));
        // the nested list lives inside item two, after its own paragraph
        assert!(matches!(&items[1].blocks[0], Block::Para(_)));
        assert!(matches!(&items[1].blocks[1], Block::List { .. }));
        let Block::List { items: deep, .. } = &items[1].blocks[1] else {
            unreachable!()
        };
        assert_eq!(deep.len(), 1);
        let Block::Para(flows) = &deep[0].blocks[0] else {
            panic!("para")
        };
        assert!(matches!(&flows[0], Flow::Text(sp) if sp.text == "deep"));
    }

    #[test]
    fn ordered_lists_keep_their_start() {
        let b = parse("3. a\n4. b\n");
        let Block::List {
            ordered,
            start,
            items,
        } = &b[0]
        else {
            panic!("list")
        };
        assert!(ordered);
        assert_eq!(*start, 3);
        assert_eq!(items.len(), 2);
    }

    #[test]
    fn code_blocks_keep_their_language() {
        let b = parse("```rust\nfn main() {}\n```\n\n    indented\n");
        assert_eq!(b.len(), 2);
        match &b[0] {
            Block::Code { lang, code } => {
                assert_eq!(lang.as_deref(), Some("rust"));
                assert!(code.contains("fn main() {}"));
            }
            _ => panic!("code"),
        }
        assert!(matches!(&b[1], Block::Code { lang: None, .. }));
    }

    #[test]
    fn tables_carry_alignment_and_rows() {
        let b = parse("| a | b | c |\n|:--|:-:|--:|\n| 1 | 2 | 3 |\n| 4 | 5 | 6 |\n");
        let Block::Table {
            align,
            header,
            rows,
        } = &b[0]
        else {
            panic!("table")
        };
        assert_eq!(
            align,
            &vec![Alignment::Left, Alignment::Center, Alignment::Right]
        );
        assert_eq!(row_texts(header).join(","), "a,b,c");
        assert_eq!(rows.len(), 2);
        assert_eq!(row_texts(&rows[0]).join(","), "1,2,3");
    }

    #[test]
    fn quotes_rules_and_footnotes() {
        let b = parse("> quoted\n\n---\n\nsee[^1]\n\n[^1]: the note\n");
        assert!(matches!(&b[0], Block::Quote(inner) if inner.len() == 1));
        assert!(matches!(&b[1], Block::Rule));
        // the reference is a link-shaped span in a paragraph
        assert!(matches!(&b[2], Block::Para(_)));
        match &b[3] {
            Block::FootNote { label, blocks } => {
                assert_eq!(label, "1");
                assert_eq!(texts(blocks).join("|"), "the note");
            }
            _ => panic!("footnote"),
        }
    }

    #[test]
    fn images_collect_alt_and_dest() {
        let b = parse("see ![the plan](img/plan.svg) now\n");
        let Block::Para(flows) = &b[0] else {
            panic!("para")
        };
        assert!(matches!(flows[0], Flow::Text(_)));
        match &flows[1] {
            Flow::Image(im) => {
                assert_eq!(im.dest, "img/plan.svg");
                assert_eq!(im.alt, "the plan");
            }
            _ => panic!("image"),
        }
        assert!(matches!(flows[2], Flow::Text(_)));
    }

    #[test]
    fn percent_decoding() {
        assert_eq!(percent_decode("my%20pic.png"), "my pic.png");
        assert_eq!(percent_decode("100%.png"), "100%.png");
        assert_eq!(percent_decode("%C3%A9"), "é");
    }

    #[test]
    fn image_destinations_resolve_against_the_file() {
        let dir = Path::new("/proj/docs");
        assert_eq!(
            resolve_img(dir, "img/a.png"),
            Some(PathBuf::from("/proj/docs/img/a.png"))
        );
        assert_eq!(
            resolve_img(dir, "/abs/b.png"),
            Some(PathBuf::from("/abs/b.png"))
        );
        assert_eq!(
            resolve_img(dir, "file:///x/y.png"),
            Some(PathBuf::from("/x/y.png"))
        );
        assert_eq!(resolve_img(dir, "https://e.io/a.png"), None);
        assert_eq!(resolve_img(dir, "  "), None);
    }

    #[test]
    fn opens_and_rejects() {
        let d = std::env::temp_dir().join(format!("svboard-md-{}.md", std::process::id()));
        std::fs::write(&d, "# hi\n").unwrap();
        let v = MarkdownView::open(d.to_str().unwrap()).expect("open");
        assert_eq!(v.blocks.len(), 1);
        std::fs::remove_file(&d).ok();
        let missing = std::env::temp_dir().join("svboard-md-missing.md");
        assert!(MarkdownView::open(missing.to_str().unwrap()).is_err());
    }

    /// The whole draw path, headless: heading, styled paragraph, inline image
    /// decoded through the `image` pipeline, code block, table and task list
    /// all reach the screen, and a local link click is queued for the app.
    #[test]
    fn renders_headless() {
        let dir = std::env::temp_dir().join(format!("svboard-md-render-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let img = image::RgbaImage::from_pixel(2, 2, image::Rgba([9, 9, 9, 255]));
        let mut png = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        std::fs::write(dir.join("dot.png"), &png).unwrap();
        let md = dir.join("README.md");
        std::fs::write(
            &md,
            concat!(
                "# Title\n",
                "\n",
                "A paragraph with `code`, **bold** and a [link](sub/page.sv).\n",
                "\n",
                "![the dot](dot.png)\n",
                "\n",
                "```rust\nfn main() {}\n```\n",
                "\n",
                "| a | b |\n|:--|--:|\n| 1 | 2 |\n",
                "\n",
                "- [ ] task\n",
            ),
        )
        .unwrap();
        {
            // ctx outlives v: the cached image textures belong to it, and a
            // TextureHandle dropped after its Context panics in its destructor.
            let ctx0 = eframe::egui::Context::default();
            let mut v = MarkdownView::open(md.to_str().unwrap()).expect("open");
            let raw = || eframe::egui::RawInput {
                screen_rect: Some(Rect::from_min_size(
                    eframe::egui::Pos2::ZERO,
                    Vec2::new(900.0, 700.0),
                )),
                ..Default::default()
            };
            // Two frames: a fresh Grid hides itself in a sizing pass on the
            // first (column widths are unknown until the cells have been
            // measured), so the frame worth inspecting is the second.
            let mut out = ctx0.run_ui(raw(), |ui| {
                v.view(ui, &crate::theme::Theme::dark(), &ctx0);
            });
            out.textures_delta.clear();
            let mut out = ctx0.run_ui(raw(), |ui| {
                v.view(ui, &crate::theme::Theme::dark(), &ctx0);
            });
            out.textures_delta.clear();
            let mut texts = String::new();
            let mut rects = 0;
            for cs in &out.shapes {
                match &cs.shape {
                    eframe::egui::epaint::Shape::Text(t) => {
                        texts.push_str(t.galley.text());
                        texts.push('\n');
                    }
                    eframe::egui::epaint::Shape::Rect(_) => rects += 1,
                    _ => {}
                }
            }
            assert!(texts.contains("Title"), "the heading painted: {texts:?}");
            assert!(texts.contains("fn main() {}"), "the code block painted");
            assert!(texts.contains("rust"), "the code language painted");
            assert!(texts.contains("task"), "the task list painted");
            // table cells: header row and a body row, each on its own line
            assert!(
                texts.lines().any(|l| l.trim() == "a") && texts.lines().any(|l| l.trim() == "2"),
                "the table painted its cells: {texts:?}"
            );
            assert!(
                rects >= 3,
                "code frame, checkbox and image are rects: {rects}"
            );
            assert!(
                v.imgs.contains_key(&dir.join("dot.png")),
                "the inline image was decoded and cached"
            );
            // a local link click is queued for the app to open in the editor
            v.follow_link(&ctx0, "sub/page.sv");
            let links = v.take_local_links();
            assert_eq!(links.len(), 1);
            assert!(links[0].ends_with("sub/page.sv"), "{}", links[0]);
        }
        std::fs::remove_dir_all(&dir).ok();
    }
}
