// Circuit-board layout: places module instances as chips on a board and routes wires
// between ports (Manhattan traces with lane offsets).
#![allow(dead_code)]

use crate::sim::{Loc, Sim, Val};
use std::collections::{HashMap, HashSet};

pub const PALETTE: [&str; 14] = [
    "#e6b45a", "#e07a5f", "#6bb7e0", "#7fd67f", "#c98fe0", "#e0e07a", "#7fe0c9", "#e07f9f",
    "#9fb8e0", "#b0e07f", "#e09f5f", "#5fc9b0", "#d0d0e0", "#e06b6b",
];

/// How a port or wire value is written on the board.
///
/// A 128-bit bus written on one line makes the chip as wide as its own message and shoves
/// the rest of the board off screen, so a value wider than a byte is broken across lines.
/// When even that will not hold it, the last line says so with an ellipsis and the whole
/// text is kept for the pointer to expand — the board never claims a bus is shorter than
/// it is, and never hides a value the reader can ask for.
pub struct ValueText {
    /// The lines to draw, first on top. Never empty.
    pub lines: Vec<String>,
    /// The whole value, when `lines` left part of it out.
    pub hidden: Option<String>,
}

/// Values narrower than this are never broken up: a byte is one short word, and wrapping
/// it costs more room than it saves.
pub const VALUE_WRAP_FROM: usize = 9;

/// Break a value's text into at most `lines` lines of `cols` characters each. The radix
/// prefix (`128'h`) rides the first line; the continuation lines carry digits, so they all
/// start where the number does.
pub fn value_text(v: &Val, cols: usize, lines: usize) -> ValueText {
    let full = v.fmt_auto();
    let cols = cols.clamp(4, 200);
    if v.bits.len() < VALUE_WRAP_FROM || lines < 1 {
        return ValueText {
            lines: vec![full],
            hidden: None,
        };
    }
    let (head, digits) = split_radix(&full);
    let chars: Vec<char> = digits.chars().collect();
    // One line is allowed to be shorter because the prefix sits in front of it.
    let first_cols = cols.saturating_sub(head.chars().count()).max(2);
    // The lines are filled as they are counted, rather than worked out from a division:
    // the first line holds fewer digits than the ones below it, and a plan based on the
    // digit count alone could decide a value overflowed when one more line would have
    // taken it.
    let mut out: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < chars.len() && out.len() < lines {
        let take = if out.is_empty() { first_cols } else { cols };
        let take = take.min(cols);
        let chunk: String = chars[i..(i + take).min(chars.len())].iter().collect();
        out.push(if out.is_empty() {
            format!("{head}{chunk}")
        } else {
            chunk
        });
        i += take;
    }
    if i < chars.len() {
        // More digits than the lines can hold: the last line keeps the front of what is
        // left, and the ellipsis is a promise the pointer can keep.
        let last = out.len() - 1;
        let keep: String = out[last].chars().take(cols - 1).collect();
        out[last] = format!("{keep}…");
        return ValueText {
            lines: out,
            hidden: Some(full),
        };
    }
    ValueText {
        lines: out,
        hidden: None,
    }
}

/// The `128'h` in front of a number, and the digits that follow it. A bare run of bits
/// (`fmt_auto` of an unknown value has no prefix) splits into an empty head.
fn split_radix(text: &str) -> (String, String) {
    if let Some(k) = text.find("'") {
        let marker = &text[k + 1..];
        if marker.len() > 1 && marker.starts_with(['b', 'o', 'd', 'h']) {
            // the prefix is `W'h`; the digits begin after the radix letter
            return (text[..k + 2].to_string(), text[k + 2..].to_string());
        }
    }
    (String::new(), text.to_string())
}

/// Space a long number into groups, so it can be read — and so a wrapped label can break
/// between them, which a single 128-character word cannot. The radix prefix stays attached
/// to the first group.
pub fn group_value(text: &str, group: usize) -> String {
    let group = group.max(1);
    let (head, digits) = split_radix(text);
    let mut out = head;
    for (k, c) in digits.chars().enumerate() {
        if k > 0 && k % group == 0 {
            out.push(' ');
        }
        out.push(c);
    }
    out
}

/// The port whose written name and value — the pill along the chip's edge, not just the
/// pin dot on it — covers a point. A person aiming at a value aims at the text, and
/// missing the four pixel dot and selecting nothing is the usual complaint.
/// What a port's written name and value needs to sit down: the size of the text block,
/// where the pin is, and which way the text runs away from the pin.
#[derive(Clone, Copy, Debug)]
pub struct PillSpec {
    pub pin: Pos,
    pub w: f32,
    pub h: f32,
    /// `+1` writes the text to the right of the pin (an input), `-1` to the left (an
    /// output). The direction is the way *in*: a label is written inside the chip it
    /// belongs to, never out over the field of its neighbour.
    pub inward: i8,
}

/// Two rectangles that overlap at all.
pub fn crosses(a: [f32; 4], b: [f32; 4]) -> bool {
    a[0] < b[2] && b[0] < a[2] && a[1] < b[3] && b[1] < a[3]
}

/// Whether a trace end is this pin: the stub a pill is written along is its own copper.
fn at_pin(a: Pos, b: Pos) -> bool {
    (a.x - b.x).hypot(a.y - b.y) < 3.0
}

fn shared(a: [f32; 4], b: [f32; 4]) -> f32 {
    let w = (a[2].min(b[2]) - a[0].max(b[0])).max(0.0);
    let h = (a[3].min(b[3]) - a[1].max(b[1])).max(0.0);
    w * h
}

/// The stand-off from pin to text the board draws with.
pub const PILL_STANDOFF: f32 = 8.0;

/// Everything a written label has to keep off: the copper of every trace on the board and
/// inside the schematics, and the boxes and symbols drawn underneath.
///
/// Each trace carries the box it fits in. A pill's place is scored against the field over
/// and over, and almost all of it is nowhere near the place being tried -- without the box,
/// a leaf with a few hundred gate symbols takes more than a frame to lay its own port
/// labels out.
#[derive(Default)]
pub struct LabelField {
    pub traces: Vec<([f32; 4], Vec<Pos>)>,
    pub symbols: Vec<[f32; 4]>,
}

fn box_of(pts: &[Pos]) -> [f32; 4] {
    let mut b = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
    for p in pts {
        b[0] = b[0].min(p.x);
        b[1] = b[1].min(p.y);
        b[2] = b[2].max(p.x);
        b[3] = b[3].max(p.y);
    }
    b
}

/// Where every port's written name and value goes.
///
/// A port label used to be pinned at a fixed offset from its pin, which is exactly where
/// the stub is. The text lay along its own copper, over the symbols of the schematic drawn
/// inside the chip, and on top of the label of the port above it -- and a number lying on a
/// trace reads as a trace that changed shape. Pills are placed rather than pinned: slid
/// along the edge, bitten deeper into the chip, and scored against the traces of other
/// nets, the boxes and symbols drawn in the same scope, the pills already parked, and the
/// edge of the chip they belong to. The one stub a pill may lie on is its own: that is what
/// the text is written along.
///
/// Returns the top-left corner of each pill, in world coordinates, in the order of `spec`.
pub fn place_pills(spec: &[PillSpec], field: &LabelField, sheet: [f32; 4]) -> Vec<Pos> {
    const ON_COPPER: f32 = 60.0;
    const ON_SYMBOL: f32 = 45.0;
    // hanging off the chip is worse than anything drawn on it: a label that has slid onto
    // the neighbour's field is read as the neighbour's, which is a lie about the design
    const OFF_EDGE: f32 = 400.0;
    const ON_PILL: f32 = 55.0;
    // A label two fields over is not that port's label, so distance from the pin costs --
    // but it costs less than anything it would otherwise sit on.
    const SLID: f32 = 0.8;
    const DEEP: f32 = 1.4;

    let mut parked: Vec<[f32; 4]> = Vec::with_capacity(spec.len());
    let mut out: Vec<Pos> = Vec::with_capacity(spec.len());
    for s in spec {
        let mut best: Option<(f32, Pos)> = None;
        // scored against the best place found so far, and given up on the moment it is
        // already worse: a board with a hundred traces is redrawn every frame
        let score = |r: [f32; 4], base: f32, worst: f32| -> Option<f32> {
            let mut cost = base;
            for (tb, pts) in &field.traces {
                if !crosses(r, *tb) {
                    continue;
                }
                for pr in pts.windows(2) {
                    // the trace that leaves this very pin is the pill's own copper
                    if at_pin(pr[0], s.pin) || at_pin(pr[1], s.pin) {
                        continue;
                    }
                    if through(r, pr[0], pr[1]) {
                        cost += ON_COPPER;
                        if cost >= worst {
                            return None;
                        }
                    }
                }
            }
            for b in &field.symbols {
                if crosses(r, *b) {
                    cost += ON_SYMBOL;
                    if cost >= worst {
                        return None;
                    }
                }
            }
            for p in &parked {
                if crosses(r, *p) {
                    cost += ON_PILL;
                    if cost >= worst {
                        return None;
                    }
                }
            }
            let off = (s.w * s.h - shared(r, sheet)).max(0.0);
            if off > 0.0 {
                cost += OFF_EDGE * (off / (s.w * s.h)).min(1.0);
            }
            Some(cost)
        };
        // the places nearest the pin first, so the first one that is clear of everything
        // wins outright: on a board with room to spare that is a single look per pill
        let mut tries: Vec<(i32, i32)> = Vec::new();
        // nearest the pin first
        for deep in 0..4i32 {
            for slid in 0..=5i32 {
                for s in [slid, -slid] {
                    if s != 0 || slid == 0 {
                        tries.push((s, deep));
                    }
                    if s == 0 {
                        break;
                    }
                }
            }
        }
        tries.sort_by_key(|(s, d)| (s.abs() + d, *d, *s));
        let mut done = false;
        for (slid, deep) in tries {
            if done {
                break;
            }
            {
                let worst = best.map(|(c, _)| c).unwrap_or(f32::MAX);
                // half steps along the edge, so a pill can ease past a neighbour's pill
                // without jumping a whole row of them
                let along = slid as f32 * (s.h + 2.0) * 0.5;
                let gap = PILL_STANDOFF + deep as f32 * 10.0;
                let x = if s.inward >= 0 {
                    s.pin.x + gap
                } else {
                    s.pin.x - gap - s.w
                };
                let y = s.pin.y - s.h / 2.0 + along;
                let r = [x, y, x + s.w, y + s.h];
                let base = along.abs() * SLID + (gap - PILL_STANDOFF) * DEEP;
                let Some(cost) = score(r, base, worst) else {
                    continue;
                };
                if best.is_none_or(|(c, _)| cost < c) {
                    best = Some((cost, Pos { x, y }));
                    // the most natural place is also free of everything: take it
                    if cost == 0.0 {
                        done = true;
                    }
                }
            }
        }
        // Snapped places: with stubs, symbols and neighbours packed along a chip's edge,
        // the only clean band can be a few pixels — the step grid above sails past it.
        // A human reading a crowded edge parks the label *flush* against the copper line
        // that bounds the band, so try the places flush against every nearby trace:
        // just below/above each run, and just past each vertical, including the pill's
        // own stub, whose descent often bounds the band on the pin's side.
        if !done {
            let reach = 4.0 * (s.h + 2.0);
            let band_x = if s.inward >= 0 {
                [s.pin.x - 2.0, s.pin.x + 50.0 + s.w]
            } else {
                [s.pin.x - 50.0 - s.w, s.pin.x + 2.0]
            };
            let band_y = [s.pin.y - reach - s.h, s.pin.y + reach + s.h];
            let mut snaps: Vec<(f32, f32)> = Vec::new(); // (along, gap)
            for (tb, pts) in &field.traces {
                if tb[2] < band_x[0] || band_x[1] < tb[0] || tb[3] < band_y[0] || band_y[1] < tb[1]
                {
                    continue;
                }
                for pr in pts.windows(2) {
                    let (a, b) = (pr[0], pr[1]);
                    if (a.y - b.y).abs() < 0.01 {
                        // a run across the band: sit flush under it, or rest on top of it
                        for y in [a.y + 1.2, a.y - s.h - 1.2] {
                            let along = y - (s.pin.y - s.h / 2.0);
                            if along.abs() <= reach {
                                snaps.push((along, PILL_STANDOFF));
                            }
                        }
                    }
                    if (a.x - b.x).abs() < 0.01 {
                        // a run down the band: sit flush beside it, clear of it by a pixel
                        let gap = if s.inward >= 0 {
                            a.x + 1.2 - s.pin.x
                        } else {
                            s.pin.x - (a.x - 1.2 - s.w)
                        };
                        if (PILL_STANDOFF..=50.0).contains(&gap) {
                            snaps.push((0.0, gap));
                            for y in [(a.y.min(b.y) + 1.2), (a.y.max(b.y) - s.h - 1.2)] {
                                let along = y - (s.pin.y - s.h / 2.0);
                                if along.abs() <= reach {
                                    snaps.push((along, gap));
                                }
                            }
                        }
                    }
                }
            }
            snaps.sort_by(|a, b| {
                (a.0.abs() * SLID + (a.1 - PILL_STANDOFF) * DEEP)
                    .total_cmp(&(b.0.abs() * SLID + (b.1 - PILL_STANDOFF) * DEEP))
            });
            for (along, gap) in snaps {
                let worst = best.map(|(c, _)| c).unwrap_or(f32::MAX);
                let x = if s.inward >= 0 {
                    s.pin.x + gap
                } else {
                    s.pin.x - gap - s.w
                };
                let y = s.pin.y - s.h / 2.0 + along;
                let r = [x, y, x + s.w, y + s.h];
                let base = along.abs() * SLID + (gap - PILL_STANDOFF) * DEEP;
                let Some(cost) = score(r, base, worst) else {
                    continue;
                };
                if best.is_none_or(|(c, _)| cost < c) {
                    best = Some((cost, Pos { x, y }));
                }
            }
        }
        let at = best.map(|(_, p)| p).unwrap_or(Pos {
            x: s.pin.x,
            y: s.pin.y - s.h / 2.0,
        });
        parked.push([at.x, at.y, at.x + s.w, at.y + s.h]);
        out.push(at);
    }
    out
}

pub fn pill_at(pills: &[(usize, [f32; 4])], at: Pos) -> Option<usize> {
    pills
        .iter()
        .find(|(_, r)| at.x >= r[0] && at.x <= r[2] && at.y >= r[1] && at.y <= r[3])
        .map(|(i, _)| *i)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pos {
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Debug)]
pub struct BoxNode {
    pub scope: usize,
    pub rect: [f32; 4], // x0,y0,x1,y1
    pub label: String,
    pub module: String,
    pub leaf: bool,
    pub is_gen: bool,
    pub depth: usize,
}

#[derive(Clone, Debug)]
pub struct PortNode {
    pub scope: usize,
    pub name: String,
    pub dir: String,
    pub pos: Pos,
    pub loc: Loc,
    pub sig: usize,
    pub side: i8, // -1 left, +1 right
}

#[derive(Clone, Debug)]
pub struct WireNode {
    pub pts: Vec<Pos>,
    pub loc: Loc,
    pub color: usize,
    pub label: String,
    pub net_sig: usize,
    pub bold: bool,
    /// How many bits the trace carries. A bus drawn like a single wire is a lie, and a
    /// bus drawn as a dozen wires without saying so is worse: the reader counts signals
    /// that are not there.
    pub width: u32,
    /// Set on the one trace of a net that carries the width mark, so an eight bit net
    /// says "8" once on the board instead of once per branch.
    pub bus_mark: bool,
}

#[derive(Clone, Debug)]
pub struct Dot {
    pub pos: Pos,
    pub loc: Loc,
    pub color: usize,
}

#[derive(Default)]
pub struct Layout {
    pub boxes: Vec<BoxNode>,
    pub ports: Vec<PortNode>,
    pub wires: Vec<WireNode>,
    pub dots: Vec<Dot>,
    pub port_idx: HashMap<(usize, String), usize>,
    /// Gate-level schematic of each leaf scope that has logic, and its world origin.
    pub gates: HashMap<usize, crate::gates::Net>,
    pub gate_origin: HashMap<usize, [f32; 2]>,
    /// `(scope, node)` of every drawn D flip-flop — built once with the board so
    /// change detection does not scan every gate kind every half-step.
    pub dff_nodes: Vec<(usize, usize)>,
    connections: Connections,
    field: std::cell::OnceCell<LabelField>,
    id: u64,
    size: HashMap<usize, (f32, f32)>,
    rect: HashMap<usize, [f32; 4]>,
    bounds: [f32; 4],
}

#[derive(Default)]
struct Connections {
    wire_group: Vec<usize>,
    dot_group: Vec<usize>,
    port_groups: Vec<Vec<usize>>,
    group_ports: Vec<Vec<usize>>,
    bridge_port: Vec<bool>,
}

pub struct Highlight {
    pub wires: Vec<bool>,
    pub dots: Vec<bool>,
    pub ports: Vec<bool>,
}

const MARGIN: f32 = 34.0;
const HEADER: f32 = 26.0;
/// The default of the space kept free on the left/right of a schematic for the port
/// labels, and of the band kept clear along the top and bottom inside a chip. Both are
/// settings (`layout.innerMargin`, `layout.innerPad`); these are what a fresh install gets.
const GATE_MARGIN: f32 = 110.0;
const GATE_PAD: f32 = 12.0;
const MAX_LANES: usize = 24;

/// User-adjustable spacing, in board units.
#[derive(Clone, Debug, PartialEq)]
pub struct Params {
    /// Minimum space between neighbouring chips.
    pub gap: f32,
    /// Distance between port pins on a chip edge.
    pub port_pitch: f32,
    /// Distance between parallel wire lanes.
    pub lane_pitch: f32,
    /// Draw internal logic gates inside leaf modules.
    pub logic: bool,
    /// Fold a `case` — or an `if` ladder that says the same thing — into the one multiplexer
    /// it is. Synthesis builds a single N-way pick for those four lines of Verilog, so that
    /// is what the schematic shows: the labels written on the inputs they choose, and the
    /// select as wide as the source wrote it. Off, the board instead spells out the
    /// comparison per arm that the source text reads as, which is the better picture while
    /// learning the language and the worse one while reading a chip.
    pub fold_mux: bool,
    /// Space a chip keeps inside its own left and right edges, between its border and
    /// whatever is drawn in there: a leaf's schematic, or its children. The written port
    /// labels live in this band, so it is the distance between the copper a port pin
    /// leaves and the chips and symbols it must not sit on. Labels wider than this push it
    /// out further on their own.
    pub inner_margin: f32,
    /// Space a chip keeps inside its own top and bottom edges, around its schematic or its
    /// children. The header band is separate: this is the room between it and the contents.
    pub inner_pad: f32,
    /// The width/height ratio the board aims for. A scope chooses the column count for its
    /// children — and a schematic splits a level that stacks higher than the drawing is
    /// wide — so the finished shape lands near this ratio: 1.0 is square, 1.6 is a wide
    /// rectangle. `0.0` turns the optimization off and keeps the old count-only grid.
    pub aspect: f32,
    /// When a leaf's logic is a recognisable FSM, draw the state diagram (bubbles and
    /// arcs) instead of the gate/mux schematic. Off keeps the circuit view. Detection
    /// still runs either way — the toggle only picks which picture is laid out and painted.
    pub state_diagram: bool,
    /// Where the reader told a chip to sit, on top of the automatic grid:
    /// module → instance name → (dx, dy) in world units, added to the position
    /// the grid hands that child. The board aims at a shape, but the person
    /// reading the design knows which counter belongs beside which mux. The
    /// map is read back out of the source itself — see `place_directives` —
    /// so dragging a chip and editing the comment are the same edit.
    pub place: PlaceMap,
    /// The same, one level down: where the reader told a component *inside* a
    /// gate schematic to sit. module → component id (`gates::node_ids`) →
    /// (dx, dy) added to where the schematic's own layout put that symbol.
    /// Read back out of the source by `gplace_directives`, written back by a
    /// drag — the same round trip as `place`.
    pub gplace: GPlaceMap,
}

impl Default for Params {
    fn default() -> Self {
        Params {
            gap: 60.0,
            port_pitch: 24.0,
            lane_pitch: 7.0,
            logic: true,
            fold_mux: true,
            inner_margin: GATE_MARGIN,
            inner_pad: GATE_PAD,
            aspect: 1.4,
            state_diagram: true,
            place: PlaceMap::new(),
            gplace: GPlaceMap::new(),
        }
    }
}

/// Per-instance placement overrides: module (the scope that *contains* the
/// instance) → instance name → (dx, dy) offset added to the grid position.
pub type PlaceMap = HashMap<String, HashMap<String, (f32, f32)>>;

/// Per-component overrides inside a gate schematic: module (the one whose body
/// declares the logic) → component id → (dx, dy) offset added to where the
/// schematic layout placed the symbol.
pub type GPlaceMap = HashMap<String, HashMap<String, (f32, f32)>>;

/// The module name a line of source declares, when it is a `module <name>` header.
fn module_header_name(line: &str) -> Option<&str> {
    let t = line.trim_start();
    let rest = t
        .strip_prefix("module")
        .filter(|r| r.starts_with(char::is_whitespace))?;
    let name = rest.trim_start();
    // `module top;`, `module top(`, `module top #(` — the identifier ends
    // where the identifier characters do.
    let end = name
        .find(|c: char| !(c.is_alphanumeric() || c == '_'))
        .unwrap_or(name.len());
    let name = &name[..end];
    if name.is_empty() || !name.starts_with(|c: char| c.is_alphabetic() || c == '_') {
        return None; // `module;`, `module 3bad` — not a header we can name
    }
    Some(name)
}

/// One placement line: `// svboard: place f0 120 -40`. The numbers are whole
/// world units; the instance is named inside the module whose header the
/// comment block sits above.
fn place_directive(line: &str) -> Option<(String, (f32, f32))> {
    let t = line.trim();
    let rest = t.strip_prefix("//")?.trim();
    let rest = rest.strip_prefix("svboard:")?.trim();
    let rest = rest.strip_prefix("place")?.trim();
    let mut it = rest.split_whitespace();
    let inst = it.next()?;
    let dx: f32 = it.next()?.parse().ok()?;
    let dy: f32 = it.next()?.parse().ok()?;
    Some((inst.to_string(), (dx, dy)))
}

/// Read every placement override a source file declares: the `// svboard: place`
/// lines a person (or a drag on the board) writes above a module header. A
/// directive belongs to the next header it precedes with only comments and
/// blank lines between, so a directive buried in the middle of a module does
/// not silently claim the next module in the file.
pub fn place_directives(text: &str) -> PlaceMap {
    let mut map = PlaceMap::new();
    let mut pending: Vec<(String, (f32, f32))> = Vec::new();
    for line in text.lines() {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        if let Some(d) = place_directive(t) {
            pending.push(d);
            continue;
        }
        if t.starts_with("//") || t.starts_with("/*") || t.starts_with('*') {
            continue; // an ordinary comment does not break a directive block
        }
        match module_header_name(t) {
            Some(name) if !pending.is_empty() => {
                let m = map.entry(name.to_string()).or_default();
                for (inst, d) in pending.drain(..) {
                    m.insert(inst, d);
                }
            }
            Some(_) => {}
            None => pending.clear(), // it must actually sit above the header
        }
    }
    map
}

/// One clock line: `// svboard: clk tick`. The name is a port or signal of
/// the module whose header the comment block sits above, and it tells the
/// simulator which net is the clock — for the many real designs whose clock
/// is named `tick`, `gclk`, `sysclk_n`, or anything else the "named `clk` or
/// ends in `clk`" auto-detection misses.
fn clk_directive(line: &str) -> Option<String> {
    let t = line.trim();
    let rest = t.strip_prefix("//")?.trim();
    let rest = rest.strip_prefix("svboard:")?.trim();
    let mut it = rest.split_whitespace();
    if it.next()? != "clk" {
        return None;
    }
    let name = it.next()?;
    if it.next().is_some() {
        return None; // trailing junk is a typo in the comment, not a clock
    }
    Some(name.to_string())
}

/// Read the `// svboard: clk <name>` lines a source declares, keyed by the
/// module whose header the comment block sits directly above — the same
/// binding rule as [`place_directives`], and an ordinary comment (including
/// another `svboard:` directive) does not break the block. The first
/// directive for a module wins; one that is not above a header claims
/// nothing.
pub fn clk_directives(text: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let mut pending: Option<String> = None;
    for line in text.lines() {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        if let Some(d) = clk_directive(t) {
            if pending.is_none() {
                pending = Some(d);
            }
            continue;
        }
        if t.starts_with("//") || t.starts_with("/*") || t.starts_with('*') {
            continue; // an ordinary comment does not break a directive block
        }
        match module_header_name(t) {
            Some(name) => {
                if let Some(d) = pending.take() {
                    map.entry(name.to_string()).or_insert(d);
                }
            }
            None => pending = None, // it must actually sit above the header
        }
    }
    map
}

/// Render an offset the way a person would type it: `120`, not `120.0`.
fn place_num(v: f32) -> String {
    if v.fract() == 0.0 {
        format!("{}", v as i64)
    } else {
        format!("{v}")
    }
}

/// Write a placement override into the source: update the existing
/// `// svboard: place <inst> …` line above `module <module>`, or add one to
/// that comment block. Returns None when this text does not declare the
/// module — the caller found the file by the index, so saying so beats
/// writing a directive onto the wrong design.
pub fn place_edit(text: &str, module: &str, inst: &str, dx: f32, dy: f32) -> Option<String> {
    let mut lines: Vec<String> = text.split('\n').map(String::from).collect();
    let h = (0..lines.len()).find(|&i| module_header_name(lines[i].trim()) == Some(module))?;
    let line = format!(
        "// svboard: place {inst} {} {}",
        place_num(dx),
        place_num(dy)
    );
    // Walk back over the comment/blank block directly above the header: an
    // override for this instance already there is rewritten, not duplicated.
    let mut i = h;
    while i > 0 {
        let prev = lines[i - 1].trim_end();
        let t = prev.trim();
        if !(t.is_empty() || t.starts_with("//") || t.starts_with("/*")) {
            break;
        }
        if place_directive(t).is_some_and(|(n, _)| n == inst) {
            let indent = &prev[..prev.len() - prev.trim_start().len()];
            lines[i - 1] = format!("{indent}{line}");
            return Some(lines.join("\n"));
        }
        i -= 1;
    }
    let indent: String = lines[h]
        .chars()
        .take_while(|c| *c == ' ' || *c == '\t')
        .collect();
    lines.insert(h, format!("{indent}{line}"));
    Some(lines.join("\n"))
}

/// One gate-component placement line: `// svboard: gplace dff:q 40 -20`. The
/// id is a `gates::node_ids` handle for a symbol in *this* module's schematic
/// (the module whose header the comment block sits above — unlike `place`,
/// which names a child instance and therefore hangs off the parent), and the
/// numbers are whole world units added to where the schematic's own layout
/// placed the symbol.
fn gplace_directive(line: &str) -> Option<(String, (f32, f32))> {
    let t = line.trim();
    let rest = t.strip_prefix("//")?.trim();
    let rest = rest.strip_prefix("svboard:")?.trim();
    let rest = rest.strip_prefix("gplace")?.trim();
    let mut it = rest.split_whitespace();
    let id = it.next()?;
    let dx: f32 = it.next()?.parse().ok()?;
    let dy: f32 = it.next()?.parse().ok()?;
    Some((id.to_string(), (dx, dy)))
}

/// Read every `// svboard: gplace` line a source declares: module → component
/// id → (dx, dy). Same above-the-header binding as [`place_directives`]; the
/// directive belongs to the module whose header the block sits directly above,
/// because that module's body is what contains the symbol.
pub fn gplace_directives(text: &str) -> GPlaceMap {
    let mut map = GPlaceMap::new();
    let mut pending: Vec<(String, (f32, f32))> = Vec::new();
    for line in text.lines() {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        if t.starts_with("// svboard:") {
            // Two directive families share one comment block; whichever this
            // line belongs to joins the pending list for the header below.
            if let Some(d) = gplace_directive(t) {
                pending.push(d);
            }
            continue;
        }
        if t.starts_with("//") || t.starts_with("/*") || t.starts_with('*') {
            continue; // an ordinary comment does not break a directive block
        }
        match module_header_name(t) {
            Some(name) if !pending.is_empty() => {
                let m = map.entry(name.to_string()).or_default();
                for (id, d) in pending.drain(..) {
                    m.entry(id).or_insert(d);
                }
            }
            Some(_) => {}
            None => pending.clear(), // it must actually sit above the header
        }
    }
    map
}

/// Write a gate-component override into the source: update the existing
/// `// svboard: gplace <id> …` line above `module <module>`, or add one to
/// that comment block. The header written to is the module that *declares*
/// the logic — the mirror of `place_edit`, which writes to the module that
/// instantiates a chip.
pub fn gplace_edit(text: &str, module: &str, id: &str, dx: f32, dy: f32) -> Option<String> {
    let mut lines: Vec<String> = text.split('\n').map(String::from).collect();
    let h = (0..lines.len()).find(|&i| module_header_name(lines[i].trim()) == Some(module))?;
    let line = format!(
        "// svboard: gplace {id} {} {}",
        place_num(dx),
        place_num(dy)
    );
    let mut i = h;
    while i > 0 {
        let prev = lines[i - 1].trim_end();
        let t = prev.trim();
        if !(t.is_empty() || t.starts_with("//") || t.starts_with("/*")) {
            break;
        }
        if gplace_directive(t).is_some_and(|(n, _)| n == id) {
            let indent = &prev[..prev.len() - prev.trim_start().len()];
            lines[i - 1] = format!("{indent}{line}");
            return Some(lines.join("\n"));
        }
        i -= 1;
    }
    let indent: String = lines[h]
        .chars()
        .take_while(|c| *c == ' ' || *c == '\t')
        .collect();
    lines.insert(h, format!("{indent}{line}"));
    Some(lines.join("\n"))
}

/// Number of distinct nets that may need a routing lane next to this scope.
fn lane_need(sim: &Sim, sid: usize) -> usize {
    let mut keys: Vec<String> = sim.scopes[sid]
        .conns
        .iter()
        .filter(|c| c.dir != "const")
        .map(|c| loc_key(&c.loc))
        .collect();
    keys.sort();
    keys.dedup();
    keys.len().min(MAX_LANES)
}

/// Horizontal channel width needed between the columns of `sid`'s children.
fn channel_w(sim: &Sim, sid: usize, p: &Params) -> f32 {
    let need = sim.scopes[sid]
        .children
        .iter()
        .map(|&c| lane_need(sim, c))
        .max()
        .unwrap_or(0);
    p.gap.max(30.0 + need as f32 * p.lane_pitch)
}

fn grid_cols(n: usize) -> usize {
    if n <= 4 {
        n
    } else if n <= 9 {
        3
    } else if n <= 16 {
        4
    } else {
        (n as f32).sqrt().ceil() as usize
    }
}

/// The box a row-major fill of `sizes` into `cols` columns occupies inside a scope,
/// with the same pads and channels `grid_size` charges: width carries the column
/// gutters and the left/right edge lips, height the header band and inner pads.
fn grid_box(sizes: &[(f32, f32)], cols: usize, gx: f32, edge: f32, p: &Params) -> (f32, f32) {
    let n = sizes.len();
    let rows = n.div_ceil(cols.max(1));
    let mut col_w = vec![0.0f32; cols.max(1)];
    let mut row_h = vec![0.0f32; rows];
    for (i, &(cw, ch)) in sizes.iter().enumerate() {
        col_w[i % cols] = col_w[i % cols].max(cw);
        row_h[i / cols] = row_h[i / cols].max(ch);
    }
    let w = col_w.iter().sum::<f32>() + gx * (cols - 1) as f32 + gx.max(edge) + edge;
    let h = row_h.iter().sum::<f32>()
        + p.gap * (rows - 1) as f32
        + HEADER
        + (p.inner_pad + 4.0)
        + (p.inner_pad + 4.0);
    (w, h)
}

/// Columns for a plain child grid, chosen so the scope's box lands near the target
/// aspect ratio rather than trusting the child count alone. A row of tall children
/// gets fewer, a stack of wide children gets more; `aspect = 0.0` keeps the old
/// count-only rule.
fn best_cols(sizes: &[(f32, f32)], n: usize, gx: f32, edge: f32, p: &Params) -> usize {
    if p.aspect <= 0.0 {
        return grid_cols(n);
    }
    let mut best = 1;
    let mut best_cost = f32::MAX;
    for c in 1..=n {
        let (w, h) = grid_box(sizes, c, gx, edge, p);
        let cost = ((w / h.max(1.0)) / p.aspect.max(0.05)).ln().abs();
        // Strict improvement only: ties keep the smaller column count, and a grid
        // that is already near the target is not churned.
        if cost < best_cost - 1e-3 {
            best_cost = cost;
            best = c;
        }
    }
    best
}

fn n_children(sim: &Sim, sid: usize) -> usize {
    sim.scopes[sid].children.len()
}

/// Width of the pill a port pin gets in the board paint: the name, plus a
/// value for buses (`outBus 0`, `io 26'h04c4b20`), plus the 8 px the pill is
/// offset in from the border and its own padding.
fn pill_w(name: &str, bits: usize) -> f32 {
    let digits = bits.div_ceil(4).max(1) + 3; // "<w>'h" prefix + hex digits
    let chars = name.chars().count() + if bits > 1 { 1 + digits } else { 2 };
    11.0 + chars as f32 * 6.2
}

/// Space a scope must keep clear along its own left/right borders for the
/// pills of its edge ports. Pills are painted *inside* the box, so a scope
/// full of children has to hold its children back by this much, otherwise its
/// output pill lands on the outermost child's own port pills (a leaf keeps
/// this space as `GATE_MARGIN` around its schematic instead).
fn edge_w(sim: &Sim, sid: usize, p: &Params) -> f32 {
    let mut w = 0.0f32;
    for (name, sig, _) in &sim.scopes[sid].ports {
        w = w.max(pill_w(name, sim.sigs[*sig].w));
    }
    // `inner_margin` is what the chip reserves for its labels, not a ceiling on them: a
    // label wider than the reservation takes more room rather than landing on a child
    p.inner_margin.max(w + 6.0)
}

impl Layout {
    /// Which build of the board this is: two layouts of the same design share an id only if
    /// they are the same object.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// What the written labels of this board must keep off, worked out once and kept for as
    /// long as the layout lives: the board's traces, the traces drawn inside each leaf's
    /// schematic, and the boxes and symbols under them.
    pub fn label_field(&self) -> &LabelField {
        self.field.get_or_init(|| {
            let mut f = LabelField::default();
            for w in &self.wires {
                f.traces.push((box_of(&w.pts), w.pts.clone()));
            }
            for (sid, net) in &self.gates {
                let Some(o) = self.gate_origin.get(sid).copied() else {
                    continue;
                };
                for w in &net.wires {
                    let pts: Vec<Pos> = w
                        .pts
                        .iter()
                        .map(|q| Pos {
                            x: o[0] + q.0,
                            y: o[1] + q.1,
                        })
                        .collect();
                    f.traces.push((box_of(&pts), pts));
                }
                for n in &net.nodes {
                    if n.kind == crate::gates::Kind::Dummy {
                        continue;
                    }
                    f.symbols
                        .push([o[0] + n.x, o[1] + n.y, o[0] + n.x + n.w, o[1] + n.y + n.h]);
                }
            }
            for b in &self.boxes {
                f.symbols.push(b.rect);
            }
            f
        })
    }
}

/// Screen-pixel thresholds for how much of the hierarchy to draw.
///
/// Zoom alone is the wrong knob: a deep child can be unreadable while its
/// parent still fills half the window. These thresholds are measured in
/// *screen* pixels of each chip, so a zoomed-out board becomes a block
/// diagram of the modules that still have room to be named, instead of a
/// field of disappearing dots.
#[derive(Clone, Copy, Debug)]
pub struct LodThresh {
    /// Collapse a parent into an opaque block when every direct child is
    /// shorter than this on screen.
    pub child_px: f32,
    /// Gate-level schematics only when the leaf is at least this tall.
    pub gate_px: f32,
    /// Port name/value pills when the owning chip is at least this tall.
    pub pill_px: f32,
    /// Title font never goes below this many screen pixels when the box fits it.
    pub label_min: f32,
    pub label_max: f32,
}

impl LodThresh {
    pub const DEFAULT: Self = Self {
        child_px: 28.0,
        gate_px: 72.0,
        pill_px: 48.0,
        label_min: 10.0,
        label_max: 14.0,
    };
}

/// Which scopes the board should draw in detail vs as opaque blocks.
#[derive(Clone, Debug, Default)]
pub struct BoardLod {
    /// Parents whose children (and their internals) are hidden — painted as
    /// solid chips with a readable title. The parent itself stays visible.
    pub collapsed: HashSet<usize>,
    /// Descendants of a collapsed scope: do not paint their boxes, gates, or
    /// port pills. Wires wholly inside a collapsed parent are skipped too.
    pub hidden: HashSet<usize>,
    /// Leaf scopes whose gate schematic is large enough to draw.
    pub gates: HashSet<usize>,
    /// Scopes large enough for port name/value pills.
    pub pills: HashSet<usize>,
}

impl BoardLod {
    pub fn shows(&self, scope: usize) -> bool {
        !self.hidden.contains(&scope)
    }

    pub fn is_block(&self, scope: usize) -> bool {
        self.collapsed.contains(&scope)
    }
}

/// Height of a world-space rect on screen at the current zoom.
pub fn screen_h(rect: [f32; 4], zoom: f32) -> f32 {
    (rect[3] - rect[1]) * zoom.max(1e-6)
}

/// Title font size in screen pixels for a chip of the given screen height, or
/// `None` when the chip is too short to carry a label honestly.
pub fn lod_title_px(zoom: f32, box_screen_h: f32, t: LodThresh) -> Option<f32> {
    if box_screen_h < t.label_min + 6.0 {
        return None;
    }
    let px = (12.5 * zoom).clamp(t.label_min, t.label_max);
    if px > box_screen_h * 0.42 {
        return None;
    }
    Some(px)
}

/// Decide the board's level of detail for this zoom.
///
/// Walks deepest boxes first so a nest of tiny leaves collapses into its
/// mid-level modules, and those mid-level blocks can then collapse into the
/// parent when they themselves become too small — the picture a person sees
/// when they zoom out is the hierarchy, not empty space where chips used to be.
pub fn board_lod(lay: &Layout, sim: &Sim, zoom: f32, t: LodThresh) -> BoardLod {
    let by_scope: HashMap<usize, &BoxNode> = lay.boxes.iter().map(|b| (b.scope, b)).collect();
    let mut collapsed = HashSet::new();
    let mut order: Vec<&BoxNode> = lay.boxes.iter().collect();
    order.sort_by_key(|b| std::cmp::Reverse(b.depth));
    for b in order {
        if b.leaf {
            continue;
        }
        let kids = &sim.scopes[b.scope].children;
        if kids.is_empty() {
            continue;
        }
        let child_boxes: Vec<&BoxNode> = kids
            .iter()
            .filter_map(|c| by_scope.get(c).copied())
            .collect();
        if child_boxes.is_empty() {
            continue;
        }
        // Every child too short to name → this parent becomes the block.
        if child_boxes
            .iter()
            .all(|c| screen_h(c.rect, zoom) < t.child_px)
        {
            collapsed.insert(b.scope);
        }
    }

    // When both a mid-level module and its parent want to collapse, the outer
    // block wins: keep only collapses with no collapsed ancestor, then hide
    // everything under those. (Removing collapsed ids from `hidden` afterwards
    // used to un-hide a mid-level block that sat under a collapsed top.)
    let candidates = collapsed.clone();
    collapsed.retain(|s| {
        let mut p = sim.scopes[*s].parent;
        while p != usize::MAX {
            if candidates.contains(&p) {
                return false;
            }
            p = sim.scopes[p].parent;
        }
        true
    });
    let mut hidden = HashSet::new();
    for &sid in &collapsed {
        mark_hidden_descendants(sim, sid, &mut hidden);
    }

    let mut gates = HashSet::new();
    for b in &lay.boxes {
        if hidden.contains(&b.scope) || collapsed.contains(&b.scope) {
            continue;
        }
        if lay.gates.contains_key(&b.scope) && screen_h(b.rect, zoom) >= t.gate_px {
            gates.insert(b.scope);
        }
    }

    let mut pills = HashSet::new();
    for b in &lay.boxes {
        if hidden.contains(&b.scope) {
            continue;
        }
        if screen_h(b.rect, zoom) >= t.pill_px {
            pills.insert(b.scope);
        }
    }

    BoardLod {
        collapsed,
        hidden,
        gates,
        pills,
    }
}

fn mark_hidden_descendants(sim: &Sim, sid: usize, hidden: &mut HashSet<usize>) {
    for &c in &sim.scopes[sid].children {
        if hidden.insert(c) {
            mark_hidden_descendants(sim, c, hidden);
        }
    }
}

/// True when every point of the trace sits strictly inside a collapsed
/// block (inset so edge-port stubs still draw). Internal wiring of a block
/// diagram chip is noise; the nets that leave its pins are the picture.
pub fn wire_inside_collapsed(pts: &[Pos], lod: &BoardLod, lay: &Layout) -> bool {
    if pts.is_empty() || lod.collapsed.is_empty() {
        return false;
    }
    for &sid in &lod.collapsed {
        let Some(b) = lay.box_for(sid) else {
            continue;
        };
        let r = b.rect;
        let inset = 6.0;
        let x0 = r[0] + inset;
        let y0 = r[1] + inset;
        let x1 = r[2] - inset;
        let y1 = r[3] - inset;
        if x1 <= x0 || y1 <= y0 {
            continue;
        }
        if pts
            .iter()
            .all(|p| p.x >= x0 && p.x <= x1 && p.y >= y0 && p.y <= y1)
        {
            return true;
        }
    }
    false
}

impl Layout {
    /// Whether the schematic of `scope` sits on a leaf-module background.
    pub fn gate_on_leaf(&self, scope: usize) -> bool {
        self.box_for(scope).is_some_and(|b| b.leaf)
    }
    pub fn bounds(&self) -> [f32; 4] {
        self.bounds
    }
    pub fn box_for(&self, scope: usize) -> Option<&BoxNode> {
        self.boxes.iter().find(|b| b.scope == scope)
    }
    pub fn scope_rect(&self, scope: usize) -> Option<[f32; 4]> {
        self.rect.get(&scope).copied()
    }

    fn index_connections(&mut self) {
        let mut keys = HashMap::new();
        let mut group = |loc: &Loc| {
            let next = keys.len();
            *keys.entry(loc_key(loc)).or_insert(next)
        };
        let wire_group: Vec<_> = self.wires.iter().map(|w| group(&w.loc)).collect();
        let dot_group: Vec<_> = self.dots.iter().map(|d| group(&d.loc)).collect();
        let own_group: Vec<_> = self.ports.iter().map(|p| group(&p.loc)).collect();
        let mut anchors: HashMap<(u32, u32), Vec<usize>> = HashMap::new();
        for (i, p) in self.ports.iter().enumerate() {
            anchors
                .entry((p.pos.x.to_bits(), p.pos.y.to_bits()))
                .or_default()
                .push(i);
        }
        let mut port_groups: Vec<Vec<usize>> = own_group.iter().map(|g| vec![*g]).collect();
        for (i, w) in self.wires.iter().enumerate() {
            for pt in w.pts.first().into_iter().chain(w.pts.last()) {
                if let Some(ports) = anchors.get(&(pt.x.to_bits(), pt.y.to_bits())) {
                    for &p in ports {
                        if !port_groups[p].contains(&wire_group[i]) {
                            port_groups[p].push(wire_group[i]);
                        }
                    }
                }
            }
        }
        let mut group_ports = vec![Vec::new(); keys.len()];
        for (p, groups) in port_groups.iter().enumerate() {
            for &g in groups {
                group_ports[g].push(p);
            }
        }
        let mut group_width = vec![0; keys.len()];
        for (i, w) in self.wires.iter().enumerate() {
            group_width[wire_group[i]] = w.loc.w;
        }
        // A whole-width, unambiguous port connection aliases its parent net
        // to the local port signal. Do not merge unrelated slices at a pin.
        let bridge_port = port_groups
            .iter()
            .enumerate()
            .map(|(p, groups)| {
                let external: Vec<_> = groups
                    .iter()
                    .copied()
                    .filter(|&g| g != own_group[p])
                    .collect();
                external.len() == 1 && group_width[external[0]] == self.ports[p].loc.w
            })
            .collect();
        self.connections = Connections {
            wire_group,
            dot_group,
            port_groups,
            group_ports,
            bridge_port,
        };
    }

    pub fn highlight(&self, wire: Option<usize>, port: Option<usize>) -> Highlight {
        let c = &self.connections;
        let mut groups = vec![false; c.group_ports.len()];
        let mut pending = Vec::new();
        if let Some(g) = wire.and_then(|i| c.wire_group.get(i)).copied() {
            pending.push(g);
        }
        if let Some(gs) = port.and_then(|i| c.port_groups.get(i)) {
            pending.extend(gs.iter().copied());
        }
        let mut ports = vec![false; self.ports.len()];
        while let Some(g) = pending.pop() {
            if groups[g] {
                continue;
            }
            groups[g] = true;
            for &p in &c.group_ports[g] {
                ports[p] = true;
                if c.bridge_port[p] {
                    pending.extend(
                        c.port_groups[p]
                            .iter()
                            .copied()
                            .filter(|&next| !groups[next]),
                    );
                }
            }
        }
        Highlight {
            wires: c.wire_group.iter().map(|&g| groups[g]).collect(),
            dots: c.dot_group.iter().map(|&g| groups[g]).collect(),
            ports,
        }
    }
}

/// Counts the layouts the board has built, so a frame can tell a fresh one from a redraw
/// of the same one.
static LAYOUT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

pub fn build_layout(sim: &Sim, p: &Params) -> Layout {
    let mut lay = Layout {
        id: LAYOUT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        ..Default::default()
    };
    let mut gate_nets = build_gate_nets(sim, p);
    measure(sim, sim.top, &mut lay, 0, p, &mut gate_nets);
    place(sim, sim.top, MARGIN, MARGIN, &mut lay, 0, p);
    ports(sim, &mut lay, p);
    wires(sim, &mut lay, p);
    port_stubs(sim, &mut lay, p.inner_pad, p.state_diagram);
    // Every trace is down, so the joins can be marked and each bus given the one trace
    // that will carry its width.
    post_routes(&mut lay);
    lay.index_connections();
    lay.dff_nodes = {
        let mut dffs = Vec::new();
        for (&sid, net) in &lay.gates {
            for (ni, n) in net.nodes.iter().enumerate() {
                if n.kind == crate::gates::Kind::Dff {
                    dffs.push((sid, ni));
                }
            }
        }
        dffs
    };
    // bounds
    let (w, h) = lay.size[&sim.top];
    lay.bounds = [0.0, 0.0, w + 2.0 * MARGIN, h + 2.0 * MARGIN];
    lay
}

/// Build gate schematics for every scope in parallel; each net depends only on its scope.
fn build_gate_nets(sim: &Sim, p: &Params) -> HashMap<usize, crate::gates::Net> {
    if !p.logic {
        return HashMap::new();
    }
    let sids: Vec<usize> = (0..sim.scopes.len()).collect();
    if sids.is_empty() {
        return HashMap::new();
    }
    let workers = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .min(sids.len());
    let chunk = (sids.len() + workers - 1) / workers;
    std::thread::scope(|s| {
        let handles: Vec<_> = sids
            .chunks(chunk)
            .map(|chunk| {
                let chunk: Vec<usize> = chunk.to_vec();
                s.spawn(move || {
                    chunk
                        .into_iter()
                        .filter_map(|sid| {
                            let over = p
                                .gplace
                                .get(sim.scopes[sid].module.as_str())
                                .cloned()
                                .unwrap_or_default();
                            crate::gates::from_scope_place(sim, sid, p.fold_mux, p.aspect, &over)
                                .map(|net| (sid, net))
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        let mut out = HashMap::new();
        for h in handles {
            for (sid, net) in h.join().unwrap() {
                out.insert(sid, net);
            }
        }
        out
    })
}

fn measure(
    sim: &Sim,
    sid: usize,
    lay: &mut Layout,
    depth: usize,
    p: &Params,
    gate_nets: &mut HashMap<usize, crate::gates::Net>,
) -> (f32, f32) {
    let kids = n_children(sim, sid);
    if p.logic {
        if let Some(net) = gate_nets.remove(&sid) {
            lay.gates.insert(sid, net);
        }
    }
    let (w, h) = if kids == 0 {
        leaf_size(sim, sid, p, lay.gates.get(&sid))
    } else {
        let mut sizes = Vec::new();
        for &c in &sim.scopes[sid].children {
            sizes.push(measure(sim, c, lay, depth + 1, p, gate_nets));
        }
        let (gw, gh) = grid_size(
            &sizes,
            &cells(sim, sid, &sizes, p),
            kids,
            channel_w(sim, sid, p),
            edge_w(sim, sid, p),
            p,
        );
        match lay.gates.get(&sid) {
            // the module's own (glue) logic gets a strip below its children
            Some(n) => (
                gw.max(n.w + 2.0 * p.inner_margin),
                gh + strip_h(n, p.inner_pad),
            ),
            None => (gw, gh),
        }
    };
    lay.size.insert(sid, (w, h));
    (w, h)
}

/// Height of the strip below the child grid that hosts a module's own logic.
fn strip_h(net: &crate::gates::Net, pad: f32) -> f32 {
    net.h + 2.0 * pad + lane_room(net)
}

/// Room for the horizontal wire lanes between the child grid and the strip.
fn lane_room(net: &crate::gates::Net) -> f32 {
    let flags = net.nodes.iter().filter(|n| is_flag(n.kind)).count();
    6.0 + 3.0 * flags as f32
}

fn is_flag(k: crate::gates::Kind) -> bool {
    matches!(k, crate::gates::Kind::Input | crate::gates::Kind::Output)
}

fn leaf_size(sim: &Sim, sid: usize, p: &Params, net: Option<&crate::gates::Net>) -> (f32, f32) {
    let np = sim.scopes[sid].ports.len().max(2);
    let name_w = sim.scopes[sid].module.len().max(sim.scopes[sid].name.len()) as f32 * 7.5 + 30.0;
    let (w, h) = (
        name_w.max(170.0),
        (HEADER + np as f32 * p.port_pitch + 18.0).max(64.0),
    );
    match net {
        Some(n) if p.state_diagram && n.fsm.is_some() => {
            let f = n.fsm.as_ref().unwrap();
            (
                w.max(f.w + 2.0 * p.inner_margin),
                h.max(HEADER + f.h + 2.0 * p.inner_pad),
            )
        }
        Some(n) => (
            w.max(n.w + 2.0 * p.inner_margin),
            h.max(HEADER + n.h + 2.0 * p.inner_pad),
        ),
        None => (w, h),
    }
}

fn grid_size(
    sizes: &[(f32, f32)],
    cells: &[(usize, usize)],
    n: usize,
    gx: f32,
    edge: f32,
    p: &Params,
) -> (f32, f32) {
    if n == 0 {
        return (120.0, 60.0);
    }
    let (_, col_w, row_h) = grid_dims(sizes, cells, n);
    let w = col_w.iter().sum::<f32>() + gx * (col_w.len() - 1) as f32;
    let h = row_h.iter().sum::<f32>() + p.gap * (row_h.len() - 1) as f32;
    // left pad hosts the lanes of the first column *and* this scope's input
    // pills; the right pad is its lip, enough for its output pills
    (
        w + gx.max(edge) + edge,
        h + HEADER + (p.inner_pad + 4.0) + (p.inner_pad + 4.0),
    )
}

/// One child dwarfs its siblings: put it in the middle column and stack the
/// smaller ones beside it (earlier siblings left, later ones right) instead of
/// letting its height push them far away.
fn anchored(sizes: &[(f32, f32)]) -> Option<Vec<(usize, usize)>> {
    let n = sizes.len();
    if !(3..=8).contains(&n) {
        return None;
    }
    let area = |i: usize| sizes[i].0 * sizes[i].1;
    let big = (0..n).max_by(|&a, &b| area(a).total_cmp(&area(b)))?;
    let rest: f32 = (0..n).filter(|&i| i != big).map(area).sum::<f32>() / (n - 1) as f32;
    if area(big) < 3.0 * rest {
        return None;
    }
    let (mut l, mut r) = (0usize, 0usize);
    Some(
        (0..n)
            .map(|i| {
                if i == big {
                    (0, 1)
                } else if i < big {
                    l += 1;
                    (l - 1, 0)
                } else {
                    r += 1;
                    (r - 1, 2)
                }
            })
            .collect(),
    )
}

/// Glue loops around a nested array (feed/psum loops beside a rows x cols PE grid):
/// the first loop sits left of the array row by row, the last one right of it, and
/// any loops in between stack above on the left, so glue wires stay short.
fn flanked(
    sim: &Sim,
    kids: &[usize],
    base: &dyn Fn(usize) -> String,
    nested: &dyn Fn(usize) -> bool,
) -> Option<Vec<(usize, usize)>> {
    let _ = sim;
    let n_nested = kids.iter().filter(|&&k| nested(k)).count();
    if n_nested < 2 {
        return None;
    }
    let mut groups: Vec<(String, Vec<usize>)> = Vec::new();
    for (i, &k) in kids.iter().enumerate() {
        if nested(k) {
            continue;
        }
        let b = base(k);
        match groups.last_mut() {
            Some((gb, v)) if *gb == b => v.push(i),
            _ => groups.push((b, vec![i])),
        }
    }
    if groups.len() < 2
        || groups[0].1.len() != n_nested
        || groups[groups.len() - 1].1.len() != n_nested
    {
        return None;
    }
    let top: usize = groups[1..groups.len() - 1].iter().map(|g| g.1.len()).sum();
    let mut out = vec![(0, 0); kids.len()];
    let mut r = 0;
    for g in &groups[1..groups.len() - 1] {
        for &i in &g.1 {
            out[i] = (r, 0);
            r += 1;
        }
    }
    for (j, &i) in groups[0].1.iter().enumerate() {
        out[i] = (top + j, 0);
    }
    let last = &groups[groups.len() - 1];
    for (j, &i) in last.1.iter().enumerate() {
        out[i] = (top + j, 2);
    }
    for (j, i) in (0..kids.len()).filter(|&i| nested(kids[i])).enumerate() {
        out[i] = (top + j, 1);
    }
    Some(out)
}

/// Grid cell (row, col) of every child of `sid`. Generate loops keep their natural
/// shape: each loop is a row, and a loop whose iterations are themselves loops
/// (e.g. rows x cols of PEs) is stacked vertically so the result is a 2D grid.
fn cells(sim: &Sim, sid: usize, sizes: &[(f32, f32)], p: &Params) -> Vec<(usize, usize)> {
    let kids = &sim.scopes[sid].children;
    let n = kids.len();
    let cols = best_cols(sizes, n, channel_w(sim, sid, p), edge_w(sim, sid, p), p);
    let default = || (0..n).map(|i| (i / cols, i % cols)).collect::<Vec<_>>();
    if n == 0 {
        return default();
    }
    if !kids.iter().all(|&k| sim.scopes[k].is_gen) {
        return anchored(sizes).unwrap_or_else(default);
    }
    let base = |k: usize| {
        sim.scopes[k]
            .name
            .split('[')
            .next()
            .unwrap_or("")
            .to_string()
    };
    let nested = |k: usize| {
        let c = &sim.scopes[k].children;
        !c.is_empty() && c.iter().all(|&x| sim.scopes[x].is_gen)
    };
    if let Some(v) = flanked(sim, kids, &base, &nested) {
        return v;
    }
    const WRAP: usize = 8;
    let mut out = Vec::with_capacity(n);
    let (mut row, mut col) = (0usize, 0usize);
    let mut prev: Option<String> = None;
    for &k in kids {
        let b = base(k);
        let same = prev.as_deref() == Some(b.as_str());
        if nested(k) {
            if prev.is_some() && (!same || col > 0) {
                row += 1;
            }
            col = 0;
            out.push((row, 0));
            row += 1;
            prev = Some(b);
            // next sibling starts a fresh row (already incremented)
            prev = prev.map(|p| format!("{}\u{0}", p));
            continue;
        }
        if prev.is_some() && (!same || col >= WRAP) {
            row += 1;
            col = 0;
        }
        out.push((row, col));
        col += 1;
        prev = Some(b);
    }
    out
}

fn grid_dims(
    sizes: &[(f32, f32)],
    cells: &[(usize, usize)],
    _n: usize,
) -> (usize, Vec<f32>, Vec<f32>) {
    let cols = cells.iter().map(|c| c.1).max().map_or(1, |m| m + 1);
    let rows = cells.iter().map(|c| c.0).max().map_or(1, |m| m + 1);
    let mut col_w: Vec<f32> = vec![0.0; cols];
    let mut row_h: Vec<f32> = vec![0.0; rows];
    for (&(cw, ch), &(r, c)) in sizes.iter().zip(cells) {
        col_w[c] = col_w[c].max(cw);
        row_h[r] = row_h[r].max(ch);
    }
    (cols, col_w, row_h)
}

fn place(sim: &Sim, sid: usize, x: f32, y: f32, lay: &mut Layout, depth: usize, p: &Params) {
    let (w, h) = lay.size[&sid];
    lay.rect.insert(sid, [x, y, x + w, y + h]);
    lay.boxes.push(BoxNode {
        scope: sid,
        rect: [x, y, x + w, y + h],
        label: sim.scopes[sid].name.clone(),
        module: sim.scopes[sid].module.clone(),
        leaf: sim.scopes[sid].children.is_empty(),
        is_gen: sim.scopes[sid].is_gen,
        depth,
    });
    let kids: Vec<usize> = sim.scopes[sid].children.clone();
    if let Some(net) = lay.gates.get(&sid) {
        let (cw, ch) = match (p.state_diagram, net.fsm.as_ref()) {
            (true, Some(f)) => (f.w, f.h),
            _ => (net.w, net.h),
        };
        let ox = x + (w - cw) / 2.0;
        let oy = if kids.is_empty() {
            y + HEADER + p.inner_pad + (h - HEADER - 2.0 * p.inner_pad - ch) / 2.0
        } else {
            y + h - p.inner_pad - ch
        };
        lay.gate_origin.insert(sid, [ox, oy]);
    }
    if kids.is_empty() {
        return;
    }
    let n = kids.len();
    let gx = channel_w(sim, sid, p);
    let edge = edge_w(sim, sid, p);
    let sizes: Vec<(f32, f32)> = kids.iter().map(|c| lay.size[c]).collect();
    let cl = cells(sim, sid, &sizes, p);
    let (_cols, col_w, row_h) = grid_dims(&sizes, &cl, n);
    let inner_x = x + gx.max(edge);
    let inner_y = y + HEADER + 16.0;
    let over = p.place.get(sim.scopes[sid].module.as_str());
    for (i, &kid) in kids.iter().enumerate() {
        let (r, col) = cl[i];
        let mut cx = inner_x + col_w[..col].iter().sum::<f32>() + gx * col as f32;
        let mut cy = inner_y + row_h[..r].iter().sum::<f32>() + p.gap * r as f32;
        // The reader's word beats the grid: the whole subtree moves with the
        // chip, and the router — which reads the rects that actually landed —
        // re-lays the wires around the new position.
        if let Some(m) = over
            && let Some(&(dx, dy)) = m.get(sim.scopes[kid].name.as_str())
        {
            cx += dx;
            cy += dy;
        }
        place(sim, kid, cx, cy, lay, depth + 1, p);
    }
}

/// Continuous assigns inside a scope (e.g. generate glue) drive/read parent-level
/// signals without port connections; give them synthetic ports on the box edge.
fn glue_ports(sim: &Sim, lay: &mut Layout, sid: usize, rect: [f32; 4], p: &Params) {
    let sc = &sim.scopes[sid];
    let env = crate::sim::Env {
        scope: sid,
        locals: sc.params.clone(),
    };
    let own: Vec<usize> = sc.ports.iter().map(|x| x.1).collect();
    let [x0, y0, x1, _] = rect;
    let mut k = sc.ports.len();
    for (i, (l, r)) in sc.assigns.iter().enumerate() {
        for (e, out, tag) in [(l, true, "o"), (r, false, "i")] {
            let Some(loc) = sim.try_resolve(e, &env) else {
                continue;
            };
            if own.contains(&loc.sig) {
                continue;
            }
            let name = format!("@{}{}", tag, i);
            let idx = lay.ports.len();
            lay.ports.push(PortNode {
                scope: sid,
                name: name.clone(),
                dir: if out { "output" } else { "input" }.into(),
                pos: Pos {
                    x: if out { x1 } else { x0 },
                    y: y0 + HEADER * 0.6 + 8.0 + k as f32 * p.port_pitch,
                },
                sig: loc.sig,
                loc,
                side: if out { 1 } else { -1 },
            });
            lay.port_idx.insert((sid, name), idx);
            k += 1;
        }
    }
}

fn ports(sim: &Sim, lay: &mut Layout, p: &Params) {
    for sid in 0..sim.scopes.len() {
        let Some(rect) = lay.rect.get(&sid).copied() else {
            continue;
        };
        let [x0, y0, x1, _y1] = rect;
        for (k, (name, sig, dir)) in sim.scopes[sid].ports.iter().enumerate() {
            let ly = y0 + HEADER * 0.6 + 8.0 + k as f32 * p.port_pitch;
            let (side, px) = if dir == "output" {
                (1i8, x1)
            } else {
                (-1i8, x0)
            };
            let idx = lay.ports.len();
            lay.ports.push(PortNode {
                scope: sid,
                name: name.clone(),
                dir: dir.clone(),
                pos: Pos { x: px, y: ly },
                loc: Loc {
                    sig: *sig,
                    path: vec![],
                    lo: 0,
                    w: sim.sigs[*sig].w,
                },
                sig: *sig,
                side,
            });
            lay.port_idx.insert((sid, name.clone()), idx);
        }
        glue_ports(sim, lay, sid, rect, p);
    }
}

/// Wire a module's own edge ports, and its children's ports, to the terminal
/// flags of its logic schematic so every signal is connected end to end.
/// Two axis-aligned segments lying on the same line, overlapping by more than a couple of
/// pixels. Crossing at a point is not this: that is normal, and no dot means no
/// connection.
fn shares_run(a: &[Pos], b: &[Pos]) -> bool {
    let horiz = |p: &[Pos]| (p[0].y - p[1].y).abs() < 0.5;
    if horiz(a) && horiz(b) && (a[0].y - b[0].y).abs() <= 1.25 {
        let (a0, a1) = (a[0].x.min(a[1].x), a[0].x.max(a[1].x));
        let (b0, b1) = (b[0].x.min(b[1].x), b[0].x.max(b[1].x));
        a0 < b1 - 2.0 && a1 > b0 + 2.0
    } else if !horiz(a) && !horiz(b) && (a[0].x - b[0].x).abs() <= 1.25 {
        let (a0, a1) = (a[0].y.min(a[1].y), a[0].y.max(a[1].y));
        let (b0, b1) = (b[0].y.min(b[1].y), b[0].y.max(b[1].y));
        a0 < b1 - 2.0 && a1 > b0 + 2.0
    } else {
        false
    }
}

/// How many times a stub would lie on top of another net's stub already drawn in here.
/// Inside a chip the same rule applies as between chips: two nets sharing a run read as
/// one wire, and the reader who follows it ends up at the wrong pin.
fn overlaps_stubs(used: &[(Vec<Pos>, usize)], pts: &[Pos], sig: usize) -> usize {
    let mut n = 0;
    for (up, us) in used {
        if *us == sig {
            continue;
        }
        for a in pts.windows(2) {
            for b in up.windows(2) {
                if shares_run(a, b) {
                    n += 1;
                }
            }
        }
    }
    n
}

fn port_stubs(sim: &Sim, lay: &mut Layout, pad: f32, state_diagram: bool) {
    let mut new = Vec::new();
    let mut sids: Vec<usize> = lay.gates.keys().copied().collect();
    sids.sort_unstable();
    for sid in sids {
        let net = &lay.gates[&sid];
        let Some(o) = lay.gate_origin.get(&sid).copied() else {
            continue;
        };
        let Some(rect) = lay.rect.get(&sid).copied() else {
            continue;
        };
        let has_kids = !sim.scopes[sid].children.is_empty();
        // State-diagram leaves: route stubs to the FSM panel's left/right edges
        // (where the painted border is), not to hidden gate I/O flags whose
        // coordinates belong to the circuit layout.
        if state_diagram && !has_kids {
            if let Some(fsm) = net.fsm.as_ref() {
                let mut used: Vec<(Vec<Pos>, usize)> = Vec::new();
                let margin = 12.0;
                let y0 = o[1] + margin;
                let y1 = o[1] + fsm.h - margin;
                let ports: Vec<usize> = lay
                    .ports
                    .iter()
                    .enumerate()
                    .filter(|(_, p)| p.scope == sid)
                    .map(|(i, _)| i)
                    .collect();
                for pi in ports {
                    let port = &lay.ports[pi];
                    let is_out = port.dir == "output";
                    let cy = port.pos.y.clamp(y0, y1.max(y0));
                    let edge_x = if is_out { o[0] + fsm.w } else { o[0] };
                    let mut pick: Option<(usize, Vec<Pos>)> = None;
                    for k in 0..12usize {
                        let mx = port.pos.x - port.side as f32 * (10.0 + k as f32 * 4.0);
                        let pts = vec![
                            port.pos,
                            Pos {
                                x: mx,
                                y: port.pos.y,
                            },
                            Pos { x: mx, y: cy },
                            Pos { x: edge_x, y: cy },
                        ];
                        let over = overlaps_stubs(&used, &pts, port.sig);
                        if over == 0 {
                            pick = Some((0, pts));
                            break;
                        }
                        if pick.as_ref().is_none_or(|(o, _)| over < *o) {
                            pick = Some((over, pts));
                        }
                    }
                    if let Some((_, pts)) = pick {
                        used.push((pts.clone(), port.sig));
                        new.push(stub_wire(sim, port.loc.clone(), port.sig, pts));
                    }
                }
                continue;
            }
        }
        let strip_top = rect[3] - strip_h(net, pad);
        // The stubs drawn inside this scope so far, with the signal each one carries: the
        // next one is steered off them.
        let mut used: Vec<(Vec<Pos>, usize)> = Vec::new();
        let mut lane = 0usize;
        for n in net.nodes.iter().filter(|n| is_flag(n.kind)) {
            let Some(name) = n.sig.as_deref() else {
                continue;
            };
            let is_out = n.kind == crate::gates::Kind::Output;
            let cy = o[1] + n.y + n.h / 2.0;
            // outside edge of the flag: left of an input, right of an output
            let outer_x = o[0] + n.x + if is_out { n.w } else { 0.0 };

            // the module's own edge port of the same name
            if let Some(&pi) = lay.port_idx.get(&(sid, name.to_string())) {
                let port = &lay.ports[pi];
                if (port.dir == "output") == is_out {
                    // The column this stub turns in is chosen so it does not sit on
                    // another net's stub: the tidy version cycled through four columns and
                    // re-used them, which put two nets on one line inside the chip.
                    let mut pick: Option<(usize, Vec<Pos>)> = None;
                    for k in 0..12usize {
                        let mx = port.pos.x - port.side as f32 * (10.0 + k as f32 * 4.0);
                        let pts = vec![
                            port.pos,
                            Pos {
                                x: mx,
                                y: port.pos.y,
                            },
                            Pos { x: mx, y: cy },
                            Pos { x: outer_x, y: cy },
                        ];
                        let over = overlaps_stubs(&used, &pts, port.sig);
                        if over == 0 {
                            pick = Some((0, pts));
                            break;
                        }
                        if pick.as_ref().is_none_or(|(o, _)| over < *o) {
                            pick = Some((over, pts));
                        }
                    }
                    if let Some((_, pts)) = pick {
                        used.push((pts.clone(), port.sig));
                        new.push(stub_wire(sim, port.loc.clone(), port.sig, pts));
                    }
                }
            }

            // child ports connected to this signal
            let Some(&sig) = sim.scopes[sid].signals.get(name) else {
                continue;
            };
            if !has_kids {
                continue;
            }
            for &kid in &sim.scopes[sid].children {
                for c in sim.scopes[kid]
                    .conns
                    .iter()
                    .filter(|c| c.dir != "const" && c.loc.sig == sig)
                {
                    // a flag reads what a child drives, and drives what a child reads
                    if (c.dir == "output") == is_out {
                        continue;
                    }
                    let Some(&pi) = lay.port_idx.get(&(kid, c.port.clone())) else {
                        continue;
                    };
                    let port = &lay.ports[pi];
                    let ymid = strip_top + 4.0 + lane as f32 * 3.0;
                    let out_dir = if is_out { 1.0 } else { -1.0 };
                    let mut pick: Option<(usize, Vec<Pos>)> = None;
                    for k in 0..12usize {
                        let (fx, px) = (
                            outer_x + out_dir * (10.0 + k as f32 * 4.0),
                            port.pos.x + port.side as f32 * (8.0 + k as f32 * 4.0),
                        );
                        let pts = vec![
                            Pos { x: outer_x, y: cy },
                            Pos { x: fx, y: cy },
                            Pos { x: fx, y: ymid },
                            Pos { x: px, y: ymid },
                            Pos {
                                x: px,
                                y: port.pos.y,
                            },
                            port.pos,
                        ];
                        let over = overlaps_stubs(&used, &pts, port.sig);
                        if over == 0 {
                            pick = Some((0, pts));
                            break;
                        }
                        if pick.as_ref().is_none_or(|(o, _)| over < *o) {
                            pick = Some((over, pts));
                        }
                    }
                    let pts = match pick {
                        Some((_, p)) => p,
                        None => continue,
                    };
                    used.push((pts.clone(), port.sig));
                    new.push(stub_wire(sim, c.loc.clone(), c.loc.sig, pts));
                }
            }
            lane += 1;
        }
    }
    lay.wires.extend(new);
}

fn stub_wire(sim: &Sim, loc: Loc, sig: usize, pts: Vec<Pos>) -> WireNode {
    let width = loc.w as u32;
    WireNode {
        color: hash_color(&loc_key(&loc)),
        label: pname_net(sim, &loc),
        net_sig: sig,
        bold: false,
        pts,
        loc,
        width,
        bus_mark: false,
    }
}

fn loc_key(l: &Loc) -> String {
    format!("{}:{:?}:{}:{}", l.sig, l.path, l.lo, l.w)
}

fn port_anchor(lay: &Layout, scope: usize, name: &str) -> Option<usize> {
    lay.port_idx.get(&(scope, name.to_string())).copied()
}

/// Nets driven by one scope's output and read by another scope's input
/// (e.g. neighbouring PEs in a systolic array): key -> (driver ports, target ports).
fn cross_nets(sim: &Sim, lay: &Layout) -> HashMap<String, (Loc, Vec<usize>, Vec<usize>)> {
    let mut m: HashMap<String, (Loc, Vec<usize>, Vec<usize>)> = HashMap::new();
    for sid in 0..sim.scopes.len() {
        for c in &sim.scopes[sid].conns {
            if c.dir == "const" {
                continue;
            }
            let Some(pi) = port_anchor(lay, sid, &c.port) else {
                continue;
            };
            let e = m
                .entry(loc_key(&c.loc))
                .or_insert_with(|| (c.loc.clone(), vec![], vec![]));
            if c.dir == "output" {
                e.1.push(pi);
            } else {
                e.2.push(pi);
            }
        }
    }
    for (&(sid, ref name), &pi) in &lay.port_idx {
        if !name.starts_with('@') {
            continue;
        }
        let _ = sid;
        let pn = &lay.ports[pi];
        let e = m
            .entry(loc_key(&pn.loc))
            .or_insert_with(|| (pn.loc.clone(), vec![], vec![]));
        if pn.dir == "output" {
            e.1.push(pi);
        } else {
            e.2.push(pi);
        }
    }
    m.retain(|_, (_, d, t)| {
        !d.is_empty()
            && t.iter().any(|&ti| {
                d.iter()
                    .any(|&di| lay.ports[di].scope != lay.ports[ti].scope)
            })
    });
    m
}

fn cross_wires(
    sim: &Sim,
    lay: &mut Layout,
    nets: &HashMap<String, (Loc, Vec<usize>, Vec<usize>)>,
    blocks: &HashMap<usize, Obstacles>,
    occ: &mut HashMap<usize, Occ>,
) {
    let mut keys: Vec<&String> = nets.keys().collect();
    keys.sort();
    for (n, k) in keys.into_iter().enumerate() {
        let (l, d, t) = &nets[k];
        let color = hash_color(k);
        let src = lay.ports[d[0]].pos;
        let sscope = lay.ports[d[0]].scope;
        let srect = lay.rect[&sscope];
        let lane = 6.0 + (n % 5) as f32 * 3.0;
        let mut obs = Obstacles::default();
        lay.dots.push(Dot {
            pos: src,
            loc: l.clone(),
            color,
        });
        for &ti in t {
            let tp = &lay.ports[ti];
            if tp.scope == sscope {
                continue;
            }
            let trect = lay.rect[&tp.scope];
            let tgt = tp.pos;
            let (mut pts, want) = if trect[0] > srect[2] {
                let mx = ((srect[2] + trect[0]) / 2.0).max(srect[2] + 2.0) + lane - 6.0;
                (
                    vec![src, Pos { x: mx, y: src.y }, Pos { x: mx, y: tgt.y }, tgt],
                    mx,
                )
            } else if trect[1] >= srect[3] {
                let rx = srect[2] + lane;
                let lx = trect[0] - lane;
                let gy = (srect[3] + trect[1]) / 2.0 + lane - 6.0;
                (
                    vec![
                        src,
                        Pos { x: rx, y: src.y },
                        Pos { x: rx, y: gy },
                        Pos { x: lx, y: gy },
                        Pos { x: lx, y: tgt.y },
                        tgt,
                    ],
                    (rx + lx) / 2.0,
                )
            } else {
                (vec![src, tgt], (src.x + tgt.x) / 2.0 + lane - 6.0)
            };
            // A net that crosses scopes is drawn in the channels of the scope its target
            // sits in — and the mid-channel route above runs straight along them, which
            // is how an internal bus ends up cut through every module between its driver
            // and its pin. Where that happens, route it the way the rest are routed: in
            // the clear channels of that scope, past the modules it is only passing.
            let scope = sim.scopes[tp.scope].parent;
            if let Some(fr) = lay.rect.get(&scope).copied() {
                blockers_for(blocks, scope, &mut obs);
                if !obs.by_x.is_empty() {
                    let empty = Occ::default();
                    let sc = occ.get(&scope).unwrap_or(&empty);
                    let r = Route {
                        obs_x: &obs.by_x,
                        obs_y: &obs.by_y,
                        frame: &fr,
                        occ: sc,
                        net: l.sig,
                        pitch: 1.0,
                        lane,
                    };
                    let best = wire_path(src, tgt, want, &r);
                    if score(&best, &obs.by_x, &obs.by_y, sc, l.sig)
                        < score(&pts, &obs.by_x, &obs.by_y, sc, l.sig)
                    {
                        pts = best;
                    }
                }
            }
            occ.entry(scope).or_default().add(&pts, l.sig);
            lay.wires.push(WireNode {
                pts,
                loc: l.clone(),
                color,
                label: pname_net(sim, l),
                net_sig: l.sig,
                bold: true,
                width: l.w as u32,
                bus_mark: false,
            });
        }
    }
}

fn wires(sim: &Sim, lay: &mut Layout, p: &Params) {
    let blocks = scope_blockers(sim, lay);
    // The traces laid down in each scope's channels, kept as they are drawn: every later
    // net is scored against them, so two nets do not end up sharing a run and reading as
    // one wire.
    let mut occ: HashMap<usize, Occ> = HashMap::new();
    let nets = cross_nets(sim, lay);
    cross_wires(sim, lay, &nets, &blocks, &mut occ);
    for sid in 0..sim.scopes.len() {
        if sid == sim.top {
            continue;
        }
        let parent = sim.scopes[sid].parent;
        if parent == usize::MAX {
            continue;
        }
        let Some(child_rect) = lay.rect.get(&sid).copied() else {
            continue;
        };
        // group this child's conns by parent-side loc
        let mut groups: Vec<(String, Loc, Vec<usize>, Vec<usize>)> = Vec::new(); // key, loc, driver ports, target ports
        for c in &sim.scopes[sid].conns {
            if c.dir == "const" {
                continue;
            }
            let key = loc_key(&c.loc);
            let pi = match port_anchor(lay, sid, &c.port) {
                Some(p) => p,
                None => continue,
            };
            let g = groups.iter_mut().find(|g| g.0 == key);
            match g {
                Some(g) => {
                    if c.dir == "output" {
                        g.2.push(pi);
                    } else {
                        g.3.push(pi);
                    }
                }
                None => {
                    let (d, t) = if c.dir == "output" {
                        (vec![pi], vec![])
                    } else {
                        (vec![], vec![pi])
                    };
                    groups.push((key, c.loc.clone(), d, t));
                }
            }
        }
        // also parent-side ports that share this loc
        let parent_ports: Vec<(usize, &str, &str)> = sim.scopes[parent]
            .ports
            .iter()
            .map(|(n, _, d)| (lay.port_idx[&(parent, n.clone())], n.as_str(), d.as_str()))
            .collect();
        let mut local_groups: Vec<(String, Loc, Vec<usize>, Vec<usize>)> = groups.clone();
        let n_lanes = local_groups.len().max(1);
        let gx = channel_w(sim, parent, p);
        let pitch = p.lane_pitch.min((gx - 24.0) / n_lanes as f32).max(2.0);
        for (gi, (k, l, mut d, mut t)) in local_groups.drain(..).enumerate() {
            // parent port sharing this loc?
            for (pi, pname, pdir) in &parent_ports {
                let psig = sim.scopes[parent]
                    .ports
                    .iter()
                    .find(|(n, _, _)| n == pname)
                    .map(|(_, s, _)| *s);
                if let Some(s) = psig {
                    if s == l.sig && l.path.is_empty() {
                        // Which way does the value flow *in this scope* — not what
                        // the port is called on the module's edge. A parent output
                        // port wired straight to a child's output port (very common:
                        // `.y (y)`) is that child's load; counting it as a second
                        // driver left the pair with two sources and no target, so no
                        // wire was ever drawn between the child's pin and the top's.
                        // A parent input port is a source for the child pins it feeds.
                        if *pdir == "input" {
                            d.push(*pi);
                        } else {
                            t.push(*pi);
                        }
                    }
                }
            }
            let color = hash_color(&k);
            let mut t_sorted = t.clone();
            t_sorted.sort_by_key(|&ti| lay.ports[ti].pos.y as i64);
            let frame = lay.rect.get(&parent).copied().unwrap_or(child_rect);
            let mut obs = Obstacles::default();
            for &ti in t_sorted.iter() {
                let tp = &lay.ports[ti];
                let src = if !d.is_empty() {
                    lay.ports[d[0]].pos
                } else {
                    // net driven by assign / internal: draw from dot at targets centroid
                    continue;
                };
                blockers_for(&blocks, parent, &mut obs);
                let empty = Occ::default();
                let r = Route {
                    obs_x: &obs.by_x,
                    obs_y: &obs.by_y,
                    frame: &frame,
                    occ: occ.get(&parent).unwrap_or(&empty),
                    net: l.sig,
                    pitch,
                    lane: gi as f32,
                };
                let pts = route(src, tp.pos, child_rect, tp.side, &r);
                occ.entry(parent).or_default().add(&pts, l.sig);
                lay.wires.push(WireNode {
                    pts,
                    loc: l.clone(),
                    color,
                    label: pname_net(sim, &l),
                    net_sig: l.sig,
                    bold: false,
                    width: l.w as u32,
                    bus_mark: false,
                });
            }
            if d.is_empty() && !t.is_empty() && !nets.contains_key(&k) {
                // net without in-scope driver: draw junction dot at first target stub end
                let dot = {
                    let tp = &lay.ports[t[0]];
                    Pos {
                        x: lane_x(child_rect, gi as f32, pitch, tp.side),
                        y: tp.pos.y,
                    }
                };
                lay.dots.push(Dot {
                    pos: dot,
                    loc: l.clone(),
                    color,
                });
                for &ti in t.iter() {
                    let tp2 = &lay.ports[ti];
                    blockers_for(&blocks, parent, &mut obs);
                    let empty = Occ::default();
                    let r = Route {
                        obs_x: &obs.by_x,
                        obs_y: &obs.by_y,
                        frame: &frame,
                        occ: occ.get(&parent).unwrap_or(&empty),
                        net: l.sig,
                        pitch,
                        lane: gi as f32,
                    };
                    let pts = route(dot, tp2.pos, child_rect, tp2.side, &r);
                    occ.entry(parent).or_default().add(&pts, l.sig);
                    lay.wires.push(WireNode {
                        pts,
                        loc: l.clone(),
                        color,
                        label: pname_net(sim, &l),
                        net_sig: l.sig,
                        bold: false,
                        width: l.w as u32,
                        bus_mark: false,
                    });
                }
            }
            if !d.is_empty() {
                lay.dots.push(Dot {
                    pos: lay.ports[d[0]].pos,
                    loc: l.clone(),
                    color,
                });
            }
        }
    }
}

fn local_groups_color(_g: &[(String, Loc, Vec<usize>, Vec<usize>)], _l: &Layout) -> usize {
    0
}

fn lane_x(crect: [f32; 4], lane: f32, pitch: f32, side: i8) -> f32 {
    if side == -1 {
        crect[0] - 14.0 - lane * pitch
    } else {
        crect[2] + 14.0 + lane * pitch
    }
}

/// How far a trace keeps off a module border it is only passing.
const CLEAR: f32 = 9.0;

/// A trace already drawn for one net, kept so the next net can be routed around it
/// instead of on top of it. Axis-aligned, so a horizontal trace is found by the row it
/// lies on and a vertical by its column.
#[derive(Clone, Copy)]
struct Seg {
    a: Pos,
    b: Pos,
    net: usize,
}

#[derive(Default)]
struct Occ {
    hor: HashMap<i32, Vec<Seg>>,
    ver: HashMap<i32, Vec<Seg>>,
}

impl Occ {
    fn add(&mut self, pts: &[Pos], net: usize) {
        for w in pts.windows(2) {
            let (a, b) = (w[0], w[1]);
            if (a.y - b.y).abs() < 0.5 {
                self.hor
                    .entry(a.y.round() as i32)
                    .or_default()
                    .push(Seg { a, b, net });
            } else {
                self.ver
                    .entry(a.x.round() as i32)
                    .or_default()
                    .push(Seg { a, b, net });
            }
        }
    }

    /// How far this polyline lies on top of some *other* net's trace. Two nets sharing a
    /// run read as one wire, which is worse than a long detour: on a board a shared run
    /// is a short, and a crossing that is not a connection has to look like a crossing.
    fn shares(&self, pts: &[Pos], net: usize) -> usize {
        let mut n = 0;
        for w in pts.windows(2) {
            let (a, b) = (w[0], w[1]);
            if (a.y - b.y).abs() < 0.5 {
                let (lo, hi) = (a.x.min(b.x), a.x.max(b.x));
                for k in (a.y.round() as i32 - 1)..=(a.y.round() as i32 + 1) {
                    for g in self.hor.get(&k).into_iter().flatten() {
                        if g.net == net || (g.a.y - a.y).abs() > 1.25 {
                            continue;
                        }
                        let (gl, gh) = (g.a.x.min(g.b.x), g.a.x.max(g.b.x));
                        if lo < gh - 2.0 && hi > gl + 2.0 {
                            n += 1;
                        }
                    }
                }
            } else {
                let (lo, hi) = (a.y.min(b.y), a.y.max(b.y));
                for k in (a.x.round() as i32 - 1)..=(a.x.round() as i32 + 1) {
                    for g in self.ver.get(&k).into_iter().flatten() {
                        if g.net == net || (g.a.x - a.x).abs() > 1.25 {
                            continue;
                        }
                        let (gl, gh) = (g.a.y.min(g.b.y), g.a.y.max(g.b.y));
                        if lo < gh - 2.0 && hi > gl + 2.0 {
                            n += 1;
                        }
                    }
                }
            }
        }
        n
    }
}

/// The module boxes drawn inside one scope, keyed by the scope whose channels they sit
/// in — the things a wire in that scope would be cutting through.
///
/// A generate block is left out: the dashed frame is where its modules live, not
/// something standing between two pins, and its children *are* in the way. So a chip
/// inside a generate block is filed under the scope that owns the wiring instead.
/// Module boxes a wire may run through in one scope, sorted for segment queries.
#[derive(Clone, Default)]
struct Obstacles {
    by_x: Vec<[f32; 4]>,
    by_y: Vec<[f32; 4]>,
}

fn scope_blockers(sim: &Sim, lay: &Layout) -> HashMap<usize, Obstacles> {
    let gens: std::collections::HashSet<usize> = lay
        .boxes
        .iter()
        .filter(|b| b.is_gen)
        .map(|b| b.scope)
        .collect();
    let mut out: HashMap<usize, Vec<[f32; 4]>> = HashMap::new();
    for b in &lay.boxes {
        if b.is_gen {
            continue;
        }
        let mut p = sim.scopes[b.scope].parent;
        while p != usize::MAX && gens.contains(&p) {
            p = sim.scopes[p].parent;
        }
        if p != usize::MAX {
            out.entry(p).or_default().push(b.rect);
        }
    }
    out.into_iter()
        .map(|(scope, mut by_x)| {
            by_x.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
            let mut by_y = by_x.clone();
            by_y.sort_by(|a, b| a[1].total_cmp(&b[1]).then(a[0].total_cmp(&b[0])));
            (scope, Obstacles { by_x, by_y })
        })
        .collect()
}

/// True when `p` is on or inside the box: a pin that sits there means the wire belongs
/// to that module, so the module is a destination and not an obstacle.
fn on_box(r: [f32; 4], p: Pos) -> bool {
    p.x >= r[0] - 1.5 && p.x <= r[2] + 1.5 && p.y >= r[1] - 1.5 && p.y <= r[3] + 1.5
}

/// Does the run from `a` to `b` pass through the inside of `r`? Running along its edge
/// is not passing through — pins are on the edge, and a lane beside a chip is how a
/// board is normally wired.
fn through(r: [f32; 4], a: Pos, b: Pos) -> bool {
    let (x0, y0, x1, y1) = (r[0] + 0.5, r[1] + 0.5, r[2] - 0.5, r[3] - 0.5);
    if a.x == b.x {
        a.x > x0 && a.x < x1 && a.y.min(b.y) < y1 && a.y.max(b.y) > y0
    } else if a.y == b.y {
        a.y > y0 && a.y < y1 && a.x.min(b.x) < x1 && a.x.max(b.x) > x0
    } else {
        // not a shape this router produces; read a diagonal as crossing the box
        a.x.min(b.x) < x1 && a.x.max(b.x) > x0 && a.y.min(b.y) < y1 && a.y.max(b.y) > y0
    }
}

/// Obstacles that might intersect a vertical segment at `x` (sorted by `r[0]`).
fn vertical_cut_candidates<'a>(x: f32, obs: &'a [[f32; 4]]) -> &'a [[f32; 4]] {
    for (i, r) in obs.iter().enumerate() {
        if r[0] > x {
            return &obs[..i];
        }
    }
    obs
}

/// Obstacles that might intersect a horizontal segment at `y` (sorted by `r[1]`).
fn horizontal_cut_candidates<'a>(y: f32, obs: &'a [[f32; 4]]) -> &'a [[f32; 4]] {
    for (i, r) in obs.iter().enumerate() {
        if r[1] > y {
            return &obs[..i];
        }
    }
    obs
}

/// How many modules a polyline cuts through. Zero means the wire only ever ran in the
/// channels between chips, which is what makes a route followable by eye.
fn cuts(pts: &[Pos], obs_x: &[[f32; 4]], obs_y: &[[f32; 4]]) -> usize {
    let mut n = 0;
    for w in pts.windows(2) {
        let (a, b) = (w[0], w[1]);
        let obs = if a.x == b.x {
            vertical_cut_candidates(a.x, obs_x)
        } else if a.y == b.y {
            horizontal_cut_candidates(a.y, obs_y)
        } else {
            obs_x
        };
        for r in obs {
            if through(*r, a, b) {
                n += 1;
            }
        }
    }
    n
}

/// How many module borders the polyline runs *along*. A trace glued to the side of a
/// chip looks like it belongs to that chip, and the pin it is really heading for hides
/// under it; a trace meant to pass a module keeps its distance and stays legible.
fn grazes(pts: &[Pos], obs: &[[f32; 4]]) -> usize {
    let mut n = 0;
    for w in pts.windows(2) {
        let (a, b) = (w[0], w[1]);
        for r in obs {
            if (a.y - b.y).abs() < 0.5 {
                for edge in [r[1], r[3]] {
                    if (a.y - edge).abs() <= 1.5
                        && a.x.min(b.x) < r[2] - 2.0
                        && a.x.max(b.x) > r[0] + 2.0
                    {
                        n += 1;
                        break;
                    }
                }
            } else {
                for edge in [r[0], r[2]] {
                    if (a.x - edge).abs() <= 1.5
                        && a.y.min(b.y) < r[3] - 2.0
                        && a.y.max(b.y) > r[1] + 2.0
                    {
                        n += 1;
                        break;
                    }
                }
            }
        }
    }
    n
}

/// How much a route is worth: crossing modules dominates everything, then riding
/// borders, then lying on top of another net; length and bends only break ties.
fn score(pts: &[Pos], obs_x: &[[f32; 4]], obs_y: &[[f32; 4]], occ: &Occ, net: usize) -> f32 {
    score_bounded(pts, obs_x, obs_y, occ, net, None)
}

fn score_bounded(
    pts: &[Pos],
    obs_x: &[[f32; 4]],
    obs_y: &[[f32; 4]],
    occ: &Occ,
    net: usize,
    bound: Option<f32>,
) -> f32 {
    let c = cuts(pts, obs_x, obs_y) as f32 * 1_000.0;
    if bound.is_some_and(|bs| c > bs) {
        return c;
    }
    c + grazes(pts, obs_x) as f32 * 60.0
        + occ.shares(pts, net) as f32 * 40.0
        + (pts.len() - 1) as f32 * 3.0
        + length(pts) * 0.02
}

/// The length of a polyline: the tie-break between two routes that cost the same.
fn length(pts: &[Pos]) -> f32 {
    pts.windows(2)
        .map(|w| (w[1].x - w[0].x).abs() + (w[1].y - w[0].y).abs())
        .sum()
}

/// The vertical channels a wire may run in, nearest to the one it asked for first: the
/// lane beside its own module, the gaps beside and between the modules it has to get
/// past, the gutters between neighbours, and the rails along the scope's own edges.
/// Lanes are staggered by the same pitch the tidy routing uses, so two nets sharing a
/// channel still draw as separate wires.
fn channels_x(obs: &[[f32; 4]], frame: &[f32; 4], want: f32, pitch: f32, lane: f32) -> Vec<f32> {
    let mut cand = vec![want, want - lane * pitch, want + lane * pitch];
    for r in obs {
        cand.push(r[0] - CLEAR - lane * pitch);
        cand.push(r[2] + CLEAR + lane * pitch);
    }
    let mut spans: Vec<[f32; 2]> = obs.iter().map(|r| [r[0], r[2]]).collect();
    spans.sort_by(|a, b| a[0].total_cmp(&b[0]));
    for w in spans.windows(2) {
        if w[1][0] > w[0][1] + 2.0 * CLEAR {
            cand.push((w[0][1] + w[1][0]) * 0.5);
        }
    }
    cand.push(frame[0] + CLEAR);
    cand.push(frame[2] - CLEAR);
    let mut out: Vec<f32> = Vec::new();
    for x in cand {
        if x <= frame[0] + 1.0 || x >= frame[2] - 1.0 {
            continue;
        }
        if !out.iter().any(|o: &f32| (o - x).abs() < 1.0) {
            out.push(x);
        }
    }
    out.sort_by(|a, b| {
        (a - want)
            .abs()
            .total_cmp(&(b - want).abs())
            .then(a.total_cmp(b))
    });
    out.truncate(14);
    out
}

/// The horizontal rails a wire may use to get past a row of modules, nearest the middle
/// of its run first.
fn rails_y(obs: &[[f32; 4]], frame: &[f32; 4], mid: f32, pitch: f32, lane: f32) -> Vec<f32> {
    let mut cand = Vec::new();
    for r in obs {
        cand.push(r[1] - CLEAR - lane * pitch);
        cand.push(r[3] + CLEAR + lane * pitch);
    }
    let mut spans: Vec<[f32; 2]> = obs.iter().map(|r| [r[1], r[3]]).collect();
    spans.sort_by(|a, b| a[0].total_cmp(&b[0]));
    for w in spans.windows(2) {
        if w[1][0] > w[0][1] + 2.0 * CLEAR {
            cand.push((w[0][1] + w[1][0]) * 0.5);
        }
    }
    cand.push(frame[1] + CLEAR);
    cand.push(frame[3] - CLEAR);
    let mut out: Vec<f32> = Vec::new();
    for y in cand {
        if y <= frame[1] + 1.0 || y >= frame[3] - 1.0 {
            continue;
        }
        if !out.iter().any(|o: &f32| (o - y).abs() < 1.0) {
            out.push(y);
        }
    }
    out.sort_by(|a, b| {
        (a - mid)
            .abs()
            .total_cmp(&(b - mid).abs())
            .then(a.total_cmp(b))
    });
    out.truncate(8);
    out
}

/// The same polyline with the pointless points taken out: a repeated corner, or the
/// middle of three points that run straight on. Fewer bends is the same wire, and it is
/// what makes a board read as routes rather than as a pile of segments.
fn tidy(pts: Vec<Pos>) -> Vec<Pos> {
    let mut out: Vec<Pos> = Vec::new();
    for p in pts {
        if out
            .last()
            .is_some_and(|q: &Pos| (q.x - p.x).abs() < 0.01 && (q.y - p.y).abs() < 0.01)
        {
            continue;
        }
        out.push(p);
    }
    let mut i = 0;
    while i + 2 < out.len() {
        let (a, b, c) = (out[i], out[i + 1], out[i + 2]);
        if (a.x == b.x && b.x == c.x) || (a.y == b.y && b.y == c.y) {
            out.remove(i + 1);
        } else {
            i += 1;
        }
    }
    out
}

/// The route for a net between two pins, given the channel the tidy lane routing would
/// have used (`want`), the modules it must not run through, the scope it is drawn in and
/// the traces already laid down in that scope.
///
/// The old routing drew one vertical lane beside the module being wired and ran straight
/// at it from the other pin, which is exactly the shape that cuts a wire through every
/// module in between — a `sel` feeding a mux on the far side reads as if it belongs to
/// the two modules it passes through. So every candidate is scored: crossing a module is
/// nearly free-looking but costs the most, riding a module's border costs the next most,
/// lying on another net's trace costs a lot, and length and bends settle what is left.
/// The winner is normally a route that goes around the outside of everything, which is
/// how a board is read by eye.
fn wire_path(src: Pos, tgt: Pos, want: f32, c: &Route<'_>) -> Vec<Pos> {
    let mut best: Option<(f32, Vec<Pos>)> = None;
    let offer = |pts: Vec<Pos>, best: &mut Option<(f32, Vec<Pos>)>| {
        let pts = tidy(pts);
        if pts.len() < 2 {
            return;
        }
        let bound = best.as_ref().map(|(bs, _)| *bs);
        let sc = score_bounded(&pts, c.obs_x, c.obs_y, c.occ, c.net, bound);
        if best.as_ref().is_none_or(|(bs, _)| sc < *bs - 0.01) {
            *best = Some((sc, pts));
        }
    };
    if (src.y - tgt.y).abs() < 1.5 || (src.x - tgt.x).abs() < 1.5 {
        offer(vec![src, tgt], &mut best);
    }
    if c.obs_x.is_empty() {
        return best.map(|(_, p)| p).unwrap_or_else(|| {
            tidy(vec![
                src,
                Pos { x: want, y: src.y },
                Pos { x: want, y: tgt.y },
                tgt,
            ])
        });
    }
    // Two channel lists: a trace leaves home through the channel nearest its own pin and
    // arrives through the lane it was assigned, so the two ends of a route are chosen
    // against different neighbours.
    let out = channels_x(c.obs_x, c.frame, src.x, c.pitch, c.lane);
    let xs = channels_x(c.obs_x, c.frame, want, c.pitch, c.lane);
    for x in xs.iter().take(12) {
        offer(
            vec![src, Pos { x: *x, y: src.y }, Pos { x: *x, y: tgt.y }, tgt],
            &mut best,
        );
    }
    // No one channel does the whole job: carry the wire along a band that gets past the
    // modules, leaving through the channel nearest its start and coming back on its lane.
    let mid = (src.y + tgt.y) * 0.5;
    for y in rails_y(c.obs_x, c.frame, mid, c.pitch, c.lane)
        .iter()
        .take(6)
    {
        for x1 in out.iter().take(6) {
            for x2 in xs.iter().take(6) {
                offer(
                    vec![
                        src,
                        Pos { x: *x1, y: src.y },
                        Pos { x: *x1, y: *y },
                        Pos { x: *x2, y: *y },
                        Pos { x: *x2, y: tgt.y },
                        tgt,
                    ],
                    &mut best,
                );
            }
        }
    }
    best.map(|(_, p)| p).unwrap_or_else(|| {
        tidy(vec![
            src,
            Pos { x: want, y: src.y },
            Pos { x: want, y: tgt.y },
            tgt,
        ])
    })
}

/// The modules a wire between two pins has to get around: every module in its scope.
/// The box a pin sits on stays an obstacle too — `through` only counts the strict
/// interior, so leaving through the pin's own border is free, but a wire may not
/// re-enter the chip it starts from and run back across its body to reach a pin
/// below or beside it (which is what put a trace on top of that chip's own port
/// stub once children started stacking in columns).
fn blockers_for(blocks: &HashMap<usize, Obstacles>, scope: usize, out: &mut Obstacles) {
    out.by_x.clear();
    out.by_y.clear();
    if let Some(v) = blocks.get(&scope) {
        out.by_x.extend(v.by_x.iter().copied());
        out.by_y.extend(v.by_y.iter().copied());
    }
}

/// The connection dots. On a schematic a dot means "connected", so a dot goes where one
/// net's own traces join — a fan-out, a tap onto a trunk — and nowhere else. Two nets
/// crossing without a dot says, by the same convention, that they are not connected:
/// which is why the traces are also routed so that they cross rather than overlap.
/// Once every trace is down: mark the joins, and choose the one trace of each bus that
/// will carry its width.
fn post_routes(lay: &mut Layout) {
    junction_dots(lay);
    mark_buses(lay);
}

fn junction_dots(lay: &mut Layout) {
    // segments per net, and the existing dots so a branch already marked is not marked
    // twice a pixel apart
    let mut segs: HashMap<usize, Vec<(Pos, Pos)>> = HashMap::new();
    let mut verts: Vec<(Pos, usize, usize)> = Vec::new(); // point, net, wire index
    for (wi, w) in lay.wires.iter().enumerate() {
        for p in &w.pts {
            verts.push((*p, w.net_sig, wi));
        }
        for win in w.pts.windows(2) {
            segs.entry(w.net_sig).or_default().push((win[0], win[1]));
        }
    }
    // Which points are the ends of a trace: a trace ending here, rather than turning
    // through here, means something joins.
    let mut ends: HashMap<usize, Vec<Pos>> = HashMap::new();
    for w in &lay.wires {
        if let (Some(f), Some(l)) = (w.pts.first(), w.pts.last()) {
            ends.entry(w.net_sig).or_default().push(*f);
            ends.entry(w.net_sig).or_default().push(*l);
        }
    }
    let mut out: Vec<Dot> = Vec::new();
    let mut seen: Vec<Pos> = lay.dots.iter().map(|d| d.pos).collect();
    let mut tried: Vec<Pos> = Vec::new();
    for (p, net, wi) in verts {
        if tried
            .iter()
            .any(|q| (q.x - p.x).abs() < 0.5 && (q.y - p.y).abs() < 0.5)
        {
            continue;
        }
        tried.push(p);
        if seen
            .iter()
            .any(|q| (q.x - p.x).abs() < 2.0 && (q.y - p.y).abs() < 2.0)
        {
            continue;
        }
        // How many directions this net leaves the point in, and how many of its traces
        // stop here. A bend is two directions and no trace end; a wire passing through is
        // two directions in one line; a fan-out, a tap onto a trunk, or two traces meeting
        // end to end is three directions, or two with something stopping at the point.
        let mut dirs: Vec<(i32, i32)> = Vec::new();
        for (a, b) in segs.get(&net).into_iter().flatten() {
            if near(*a, p) {
                push_dir(&mut dirs, *a, *b);
            } else if near(*b, p) {
                push_dir(&mut dirs, *b, *a);
            } else if on_seg(*a, *b, p) {
                // the net's trace runs through this point: it arrives and leaves again
                push_dir(&mut dirs, *a, *b);
                push_dir(&mut dirs, *b, *a);
            }
        }
        let stopping = ends
            .get(&net)
            .map(|e| e.iter().filter(|q| near(**q, p)).count())
            .unwrap_or(0);
        if dirs.len() >= 3 || (stopping >= 2 && !dirs.is_empty()) {
            let w = &lay.wires[wi];
            out.push(Dot {
                pos: p,
                loc: w.loc.clone(),
                color: w.color,
            });
            seen.push(p);
        }
    }
    lay.dots.extend(out);
}

fn near(a: Pos, b: Pos) -> bool {
    (a.x - b.x).abs() < 0.5 && (a.y - b.y).abs() < 0.5
}

/// The direction a segment leaves `p` in, from its far end: left, right, up or down.
fn push_dir(dirs: &mut Vec<(i32, i32)>, from: Pos, to: Pos) {
    let d = (
        (to.x - from.x).signum() as i32,
        (to.y - from.y).signum() as i32,
    );
    if d != (0, 0) && !dirs.contains(&d) {
        dirs.push(d);
    }
}

/// Is `p` strictly inside the run from `a` to `b`?
fn on_seg(a: Pos, b: Pos, p: Pos) -> bool {
    if (a.y - b.y).abs() < 0.5 && (a.y - p.y).abs() < 0.5 {
        p.x > a.x.min(b.x) + 0.5 && p.x < a.x.max(b.x) - 0.5
    } else if (a.x - b.x).abs() < 0.5 && (a.x - p.x).abs() < 0.5 {
        p.y > a.y.min(b.y) + 0.5 && p.y < a.y.max(b.y) - 0.5
    } else {
        false
    }
}

/// One trace per net carries the width mark: the one with the longest straight run, which
/// is normally the trunk of the bus. Marking every branch of an eight bit net would put
/// eight eights on the board to say one thing.
fn mark_buses(lay: &mut Layout) {
    let mut best: HashMap<usize, (f32, usize)> = HashMap::new();
    for (i, w) in lay.wires.iter().enumerate() {
        if w.width < 2 {
            continue;
        }
        let run = longest(&w.pts);
        let e = best.entry(w.net_sig).or_insert((0.0, usize::MAX));
        if run > e.0 + 0.5 {
            *e = (run, i);
        }
    }
    for (_, wi) in best.values() {
        if *wi != usize::MAX {
            lay.wires[*wi].bus_mark = true;
        }
    }
}

fn longest(pts: &[Pos]) -> f32 {
    pts.windows(2)
        .map(|w| (w[1].x - w[0].x).abs() + (w[1].y - w[0].y).abs())
        .fold(0.0f32, |a, b| if b > a { b } else { a })
}

/// The route to a child's pin from the driver of its net: the lane beside the child is
/// the one asked for, and the child's siblings are what must not be cut through.
fn route(src: Pos, tgt: Pos, crect: [f32; 4], side: i8, c: &Route<'_>) -> Vec<Pos> {
    let want = lane_x(crect, c.lane, c.pitch, side);
    wire_path(src, tgt, want, c)
}

/// What a route has to be drawn against: the modules it must not cross, the scope it is
/// drawn in, the traces already laid down in it, and the lane geometry that keeps two
/// nets sharing a channel from being drawn on one line.
struct Route<'a> {
    obs_x: &'a [[f32; 4]],
    obs_y: &'a [[f32; 4]],
    frame: &'a [f32; 4],
    occ: &'a Occ,
    net: usize,
    pitch: f32,
    lane: f32,
}

fn hash_color(k: &str) -> usize {
    let mut h: u64 = 5381;
    for c in k.bytes() {
        h = h.wrapping_mul(33) ^ c as u64;
    }
    (h as usize) % PALETTE.len()
}

/// The name to write for a location.
///
/// `usize::MAX` is this codebase's "no location" sentinel, and a layout helper that indexes
/// the signal table by it is a crash waiting for the design shape that hands one over: the
/// first sweep of the gap scoreboard (`tests/gap/`) found exactly that, on a file the
/// manifest listed by mistake. A label is allowed to come out empty; the window is not
/// allowed to die over it.
fn pname_net(sim: &Sim, l: &Loc) -> String {
    sim.sigs
        .get(l.sig)
        .map(|s| s.name.clone())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{lexer, parser::Parser, sim::Val};

    /// A 128-bit value on one line makes a chip as wide as its message. It is broken
    /// across lines instead, with the radix prefix only on the first of them.
    #[test]
    fn a_wide_bus_value_is_broken_across_lines() {
        let v = Val::from_i128(0xdead_beef_c0de_1234, 64);
        let t = value_text(&v, 8, 4);
        assert!(t.lines[0].starts_with("64'h"), "{:?}", t.lines[0]);
        assert!(
            t.lines.iter().all(|l| l.chars().count() <= 8),
            "each line keeps its column budget: {:?}",
            t.lines
        );
        assert_eq!(
            t.lines.len(),
            3,
            "the digits fit in three short lines: {:?}",
            t.lines
        );
        assert_eq!(t.hidden, None, "it fits, so nothing is hidden");
        // read the lines back together and they are still the same number
        let joined: String = t
            .lines
            .iter()
            .map(|l| l.split("'h").nth(1).unwrap_or(l))
            .collect();
        assert_eq!(
            joined,
            format!("{:016X}", 0xdead_beef_c0de_1234_i128),
            "the lines read back as the same number"
        );
        // a wider column budget needs fewer of them
        let wide = value_text(&v, 20, 4);
        assert_eq!(wide.lines.len(), 1, "{:?}", wide.lines);
    }

    /// What will not fit in four lines is elided, and the whole text is kept for the
    /// pointer — the board says "there is more", it does not pretend the bus is short.
    #[test]
    fn a_value_that_will_not_fit_elides_and_keeps_the_whole_text() {
        let v = Val {
            bits: vec![crate::logic4::Bit::X; 128].into(),
            signed: false,
        };
        let t = value_text(&v, 12, 4);
        assert_eq!(t.lines.len(), 4, "{:?}", t.lines);
        assert!(
            t.lines.last().unwrap().ends_with('…'),
            "the last line has to say there is more: {:?}",
            t.lines
        );
        assert_eq!(t.hidden.as_deref(), Some(v.fmt_auto().as_str()));
    }

    /// A byte, and anything narrower, stays one word: wrapping it costs more room than
    /// it saves, and `lines = 1` is the setting for a person who wants the old one line.
    #[test]
    fn a_byte_or_narrower_is_never_broken_up() {
        let v = Val::from_i128(0xa5, 8);
        let t = value_text(&v, 4, 4);
        assert_eq!(t.lines.len(), 1, "{:?}", t.lines);
        assert_eq!(t.hidden, None);
        // asking for a single line is the setting for the old behaviour: the value is
        // shortened, and what was left out is still available to the pointer
        let wide = Val::from_i128(0xdead_beef, 32);
        let one = value_text(&wide, 6, 1);
        assert_eq!(
            one.lines.len(),
            1,
            "one line was asked for: {:?}",
            one.lines
        );
        assert!(one.lines[0].ends_with('…'), "{:?}", one.lines);
        assert_eq!(one.hidden.as_deref(), Some(wide.fmt_auto().as_str()));
    }

    /// The whole value behind an ellipsis is grouped for the tooltip, so it can be read
    /// and so the label can break its line.
    #[test]
    fn a_whole_value_is_grouped_for_reading() {
        let v = Val::from_i128(0xdead_beef_c0de_1234, 64);
        assert_eq!(group_value(&v.fmt_auto(), 4), "64'hDEAD BEEF C0DE 1234");
        let bits = Val {
            bits: vec![crate::logic4::Bit::X; 5].into(),
            signed: false,
        };
        assert_eq!(group_value(&bits.fmt_auto(), 2), "xx xx x");
    }

    /// A value is written along the chip edge, well away from the pin dot it belongs to.
    /// A click on the text means the port the text names.
    /// A field to place pills against, from traces and symbols given by hand.
    fn field_of(tr: &[Vec<Pos>], sym: &[[f32; 4]]) -> LabelField {
        LabelField {
            traces: tr.iter().map(|p| (box_of(p), p.clone())).collect(),
            symbols: sym.to_vec(),
        }
    }

    /// The rectangle a placed pill covers, from where it was put and how big it is.
    fn pill_box(w: f32, h: f32, at: Pos) -> [f32; 4] {
        [at.x, at.y, at.x + w, at.y + h]
    }

    fn hits_pill(tr: &[Vec<Pos>], r: [f32; 4]) -> bool {
        tr.iter()
            .any(|pts| pts.windows(2).any(|pr| through(r, pr[0], pr[1])))
    }

    /// A port label used to be pinned at a fixed stand-off from its pin, which is exactly
    /// where the stub is -- so the name and value lay along the copper, and a number lying
    /// on a trace reads as a trace that changed shape. It slides along the edge instead.
    #[test]
    fn a_port_label_keeps_off_the_copper_it_is_not_written_on() {
        let spec = [PillSpec {
            pin: Pos { x: 10.0, y: 50.0 },
            w: 40.0,
            h: 12.0,
            inward: 1,
        }];
        let tr = vec![
            // the pin's own stub: the text is written along this, and that is the idea
            vec![Pos { x: 10.0, y: 50.0 }, Pos { x: 70.0, y: 50.0 }],
            // a foreign net crossing the chip at the height the pinned pill used to sit at
            vec![Pos { x: 0.0, y: 58.0 }, Pos { x: 160.0, y: 58.0 }],
        ];
        let at = place_pills(&spec, &field_of(&tr, &[]), [0.0, 0.0, 200.0, 120.0]);
        let r = pill_box(40.0, 12.0, at[0]);
        assert!(
            !hits_pill(&tr[1..], r),
            "the pill of the port at (10,50) lies across another net's trace: {r:?}"
        );
    }

    /// The same chip has a schematic drawn inside it. A value written over the symbols of
    /// that schematic is neither a value nor a schematic.
    #[test]
    fn a_port_label_keeps_off_the_symbols_drawn_inside_its_chip() {
        let spec = [PillSpec {
            pin: Pos { x: 10.0, y: 50.0 },
            w: 40.0,
            h: 12.0,
            inward: 1,
        }];
        let sym = [[18.0, 42.0, 80.0, 62.0]];
        let at = place_pills(&spec, &field_of(&[], &sym), [0.0, 0.0, 200.0, 120.0]);
        let r = pill_box(40.0, 12.0, at[0]);
        assert!(
            !crosses(r, sym[0]),
            "the pill sits over a symbol: pill {r:?} vs {sym:?}"
        );
    }

    #[test]
    fn two_port_labels_never_pile_on_the_same_place() {
        let spec = [
            PillSpec {
                pin: Pos { x: 10.0, y: 40.0 },
                w: 40.0,
                h: 12.0,
                inward: 1,
            },
            PillSpec {
                pin: Pos { x: 10.0, y: 46.0 },
                w: 40.0,
                h: 12.0,
                inward: 1,
            },
        ];
        let at = place_pills(&spec, &field_of(&[], &[]), [0.0, 0.0, 200.0, 120.0]);
        let a = pill_box(40.0, 12.0, at[0]);
        let b = pill_box(40.0, 12.0, at[1]);
        assert!(
            !crosses(a, b),
            "two ports 6 apart stack their labels into one unreadable block: {a:?} {b:?}"
        );
    }

    /// The chip is only so big. A label that has slid off its own chip is a label on top of
    /// whatever lives next to it -- and at the zoomed-out levels, that is another chip.
    #[test]
    fn a_port_label_stays_on_the_chip_it_is_written_on() {
        let spec = [PillSpec {
            pin: Pos { x: 10.0, y: 30.0 },
            w: 40.0,
            h: 12.0,
            inward: 1,
        }];
        // copper and symbols everywhere: the only place left is along the edge, in the chip
        let tr = (0..12)
            .map(|i| {
                vec![
                    Pos {
                        x: 0.0,
                        y: 8.0 + i as f32 * 8.0,
                    },
                    Pos {
                        x: 100.0,
                        y: 8.0 + i as f32 * 8.0,
                    },
                ]
            })
            .collect::<Vec<_>>();
        let sheet = [0.0, 0.0, 60.0, 44.0];
        let at = place_pills(&spec, &field_of(&tr, &[]), sheet);
        let r = pill_box(40.0, 12.0, at[0]);
        assert!(
            r[0] >= sheet[0] && r[2] <= sheet[2] && r[1] >= sheet[1] && r[3] <= sheet[3],
            "the pill {r:?} hangs off its {} x {} chip",
            sheet[2] - sheet[0],
            sheet[3] - sheet[1]
        );
    }

    /// And when nothing is in the way, the label stays exactly where the pin says it
    /// belongs: placement is there to get out of trouble, not to wander.
    #[test]
    fn a_port_label_stays_put_when_nothing_is_in_its_way() {
        let pin = Pos { x: 10.0, y: 50.0 };
        let spec = [PillSpec {
            pin,
            w: 40.0,
            h: 12.0,
            inward: 1,
        }];
        let at = place_pills(&spec, &field_of(&[], &[]), [0.0, 0.0, 200.0, 120.0]);
        assert_eq!(at[0].x, pin.x + PILL_STANDOFF);
        assert_eq!(at[0].y, pin.y - 6.0);
    }

    #[test]
    fn a_click_on_the_written_value_means_the_port_it_names() {
        let pills = [(3usize, [10.0f32, 20.0, 90.0, 34.0])];
        assert_eq!(pill_at(&pills, Pos { x: 60.0, y: 26.0 }), Some(3));
        assert_eq!(pill_at(&pills, Pos { x: 60.0, y: 60.0 }), None);
        assert_eq!(pill_at(&pills, Pos { x: 5.0, y: 26.0 }), None);
    }

    /// A layout helper asked about "no location" answers with an empty name. The sentinel is
    /// a normal thing to carry around in this code; indexing the signal table with it is not.
    #[test]
    fn a_missing_location_names_nothing_and_crashes_nothing() {
        let (sim, _) = layout(&Params::default());
        for sig in [usize::MAX, 999] {
            assert_eq!(
                pname_net(
                    &sim,
                    &Loc {
                        sig,
                        path: vec![],
                        lo: 0,
                        w: 1
                    }
                ),
                "",
                "signal index {sig}"
            );
        }
        let name = pname_net(
            &sim,
            &Loc {
                sig: 0,
                path: vec![],
                lo: 0,
                w: 1,
            },
        );
        assert!(!name.is_empty(), "a real location still names its signal");
    }

    const SV: &str = "module leaf(input logic a, input logic b, output logic y);\n  assign y = a & b;\nendmodule\n\
                      module top(input logic a, input logic b, output logic y);\n  leaf u(.a(a), .b(b), .y(y));\nendmodule\n";

    fn layout(p: &Params) -> (Sim, Layout) {
        let design = Parser::new(lexer::tokenize(SV), "t.sv").parse_design();
        let mut sim = Sim::new(design);
        sim.build("top");
        let lay = build_layout(&sim, p);
        (sim, lay)
    }

    /// The source comment is the venue: a `// svboard: place` line above a module
    /// header is an override the reader can write by hand, and the layout engine
    /// has to read it exactly as written.
    #[test]
    fn a_place_directive_above_a_header_names_an_override() {
        let src = "// a hand-written note first\n\
                   // svboard: place u 120 -40\n\
                   module top;\n  leaf u();\nendmodule\n";
        let m = place_directives(src);
        assert_eq!(m["top"]["u"], (120.0, -40.0));
        // A header with no space before `(` — the common ANSI shape — is still
        // a header: the name ends where identifier characters end, not at the
        // next whitespace.
        let ansi = "// svboard: place u 3 4\n\
                    module top(input a, output b);\n  leaf u();\nendmodule\n";
        assert_eq!(place_directives(ansi)["top"]["u"], (3.0, 4.0));
    }

    /// A directive buried in a module body must not silently claim the *next*
    /// module in the file — only a block directly above a header counts.
    #[test]
    fn a_directive_only_belongs_to_the_header_it_sits_above() {
        let src = "module a;\n  // svboard: place x 10 20\nendmodule\n\
                   module b;\nendmodule\n";
        let m = place_directives(src);
        assert!(m.is_empty(), "the stray directive claims nothing: {m:?}");
    }

    /// `// svboard: clk <name>` names the clock for the module below it —
    /// the same above-header rule as placement, and both kinds of directive
    /// may share one comment block without disturbing each other.
    #[test]
    fn a_clk_directive_above_a_header_names_the_clock() {
        let src = "// svboard: place u 5 5\n\
                   // svboard: clk tick\n\
                   module top(input tick, output q);\n  leaf u();\nendmodule\n";
        let c = clk_directives(src);
        assert_eq!(c["top"], "tick", "the block below owns the directive");
        assert_eq!(
            place_directives(src)["top"]["u"],
            (5.0, 5.0),
            "place still reads"
        );

        // A directive inside a body claims nothing, and trailing junk is a
        // typo in the comment rather than a clock.
        let body = "module a;\n  // svboard: clk tick\nendmodule\n";
        assert!(clk_directives(body).is_empty(), "buried claims nothing");
        let typo = "// svboard: clk tick or two\nmodule a;\nendmodule\n";
        assert!(
            clk_directives(typo).is_empty(),
            "a malformed line is not a hint"
        );
    }

    /// `// svboard: gplace <id> <dx> <dy>` pins one symbol inside a module's
    /// own schematic — bound to the header below (the module whose body holds
    /// the logic, not the parent that instantiates it, as `place` is). The
    /// board's drag writes exactly this line, and rewrites it on the next drag.
    #[test]
    fn a_gplace_directive_binds_to_its_module_and_round_trips() {
        let src = "// svboard: place u 5 5\n\
                   // svboard: gplace dff:q 40 -20\n\
                   module top(input tick, output q);\n  leaf u();\nendmodule\n";
        let g = gplace_directives(src);
        assert_eq!(g["top"]["dff:q"], (40.0, -20.0), "the block below owns it");
        assert_eq!(
            place_directives(src)["top"]["u"],
            (5.0, 5.0),
            "place still reads"
        );
        let body = "module a;\n  // svboard: gplace dff:q 1 2\nendmodule\n";
        assert!(gplace_directives(body).is_empty(), "buried claims nothing");
        let junk = "// svboard: gplace dff:q forty\nmodule a;\nendmodule\n";
        assert!(
            gplace_directives(junk).is_empty(),
            "a malformed line is not a pin"
        );

        let one = gplace_edit("module top;\nendmodule\n", "top", "mux:y", 12.0, -8.5).unwrap();
        assert_eq!(one.matches("// svboard: gplace mux:y").count(), 1, "{one}");
        assert!(one.contains("gplace mux:y 12 -8.5"), "{one}");
        let two = gplace_edit(&one, "top", "mux:y", 30.0, 4.0).unwrap();
        assert_eq!(
            two.matches("// svboard: gplace mux:y").count(),
            1,
            "rewritten: {two}"
        );
        assert_eq!(gplace_directives(&two)["top"]["mux:y"], (30.0, 4.0));
    }

    /// The board writes the same comment the person could have typed: an update
    /// rewrites the existing line for that instance instead of stacking a second
    /// one, and the rest of the header's comment block is left alone.
    #[test]
    fn place_edit_writes_then_rewrites_one_line() {
        let src = "// the counter board\nmodule top;\n  leaf u();\nendmodule\n";
        let one = place_edit(src, "top", "u", 120.0, -40.0).expect("top is declared here");
        assert_eq!(
            one.matches("// svboard: place u").count(),
            1,
            "one directive: {one}"
        );
        assert!(one.contains("// the counter board"), "the note survives");
        assert!(
            one.find("// the counter board").unwrap() < one.find("// svboard: place u").unwrap()
        );
        let two = place_edit(&one, "top", "u", 0.0, 260.5).expect("still top");
        assert_eq!(
            two.matches("// svboard: place u").count(),
            1,
            "the same line is rewritten, not stacked"
        );
        assert!(two.contains("place u 0 260.5"), "{two}");
        assert_eq!(
            place_edit(src, "nope", "u", 1.0, 1.0),
            None,
            "not this file's module"
        );
        // and what the edit writes is exactly what the reader reads back
        assert_eq!(place_directives(&two)["top"]["u"], (0.0, 260.5));
    }

    /// The override lands where it says: the chip — and only that chip's
    /// subtree — moves by the offset, and the wires are laid again for the
    /// position that actually resulted, not the one the grid asked for.
    #[test]
    fn the_place_offset_moves_the_chip_and_the_wires_follow() {
        let design = Parser::new(lexer::tokenize(CHAIN), "t.sv").parse_design();
        let mut sim = Sim::new(design);
        sim.build("simple_logic_unit");
        let plain = build_layout(&sim, &Params::default());
        let mut p = Params::default();
        p.place
            .entry("simple_logic_unit".into())
            .or_default()
            .insert("local_mux".into(), (60.0, 180.0));
        let moved = build_layout(&sim, &p);
        let at = |lay: &Layout, name: &str| {
            lay.boxes
                .iter()
                .find(|b| b.label == name)
                .map(|b| b.rect)
                .expect(name)
        };
        for name in ["local_and", "local_or"] {
            assert_eq!(
                at(&plain, name),
                at(&moved, name),
                "{name} did not ask to move"
            );
        }
        let (a, b) = (at(&plain, "local_mux"), at(&moved, "local_mux"));
        assert_eq!(
            [b[0] - a[0], b[1] - a[1]],
            [60.0, 180.0],
            "moved by the directive"
        );
        assert!(!plain.wires.is_empty() && !moved.wires.is_empty());
        // every net still reaches its pins: the same wire count means the router
        // re-ran over the new geometry rather than dropping the moved chip
        assert_eq!(plain.wires.len(), moved.wires.len());
    }

    /// The teaching design in `ai362/crash_course/simple_logic_unit.sv`: three
    /// children (one instantiated with ordered ports, Verilog-2001 style) and a
    /// mux whose output pin is hooked straight to the parent's own output port.
    const CHAIN: &str = r"
module bitwise_and(input  [7:0] a, input [7:0] b, output [7:0] y);
  assign y = a & b;
endmodule
module bitwise_or(input  [7:0] a, input [7:0] b, output [7:0] y);
  assign y = a | b;
endmodule
module mux2(input  [7:0] d0, input [7:0] d1, input sel, output [7:0] y);
  assign y = sel ? d1 : d0;
endmodule
module simple_logic_unit(
    input  [7:0] input1,
    input  [7:0] input2,
    input        sel,
    output [7:0] y
);
    wire [7:0] and_bus;
    wire [7:0] or_bus;
    bitwise_and local_and(input1, input2, and_bus);
    bitwise_or  local_or(.a(input1), .b(input2), .y(or_bus));
    mux2        local_mux(.d0(and_bus), .d1(or_bus), .sel(sel), .y(y));
endmodule
";

    /// `.y (y)` — a parent output port driven straight by a child's output port —
    /// has to read as connected on the board: a wire between the two pins, and
    /// hovering one names the other. Labelling the parent's output port as a
    /// *driver* of that net (rather than its load) left the pair with two sources
    /// and no target, so no wire was ever drawn.
    /// The space a chip keeps inside its own edges is a setting, and it has to move the
    /// things that crowd. A leaf's schematic is laid out with that band on each side of it;
    /// a parent holds its children back from its own border by the band its port labels
    /// live in. Widening the band has to widen the chip and push the contents inward —
    /// which is what people reach for the setting when a board reads cramped.
    #[test]
    fn a_wider_inner_margin_widens_a_chip_and_pushes_its_contents_inward() {
        let with = |margin: f32| {
            let mut sim = Sim::new(
                Parser::new(lexer::tokenize(CHAIN), "simple_logic_unit.sv").parse_design(),
            );
            sim.build("simple_logic_unit");
            let p = Params {
                inner_margin: margin,
                ..Params::default()
            };
            let lay = build_layout(&sim, &p);
            let leaf = sim
                .scopes
                .iter()
                .position(|s| s.module == "bitwise_and")
                .expect("leaf");
            let net = &lay.gates[&leaf];
            let leaf = lay
                .boxes
                .iter()
                .find(|b| b.scope == leaf)
                .expect("leaf box")
                .rect;
            let parent = lay
                .boxes
                .iter()
                .find(|b| b.depth == 0)
                .expect("parent")
                .rect;
            let first_kid = lay
                .boxes
                .iter()
                .filter(|b| b.depth == 1)
                .map(|b| b.rect[0])
                .min_by(f32::total_cmp)
                .expect("a child");
            (
                leaf[2] - leaf[0] - net.w,
                parent[2] - parent[0],
                first_kid - parent[0],
            )
        };
        let (band_t, wide_t, kid_t) = with(110.0);
        let (band_r, wide_r, kid_r) = with(200.0);
        // the leaf keeps the band it was told to keep, on both sides of its schematic
        assert!(
            (band_r - band_t - 2.0 * 90.0).abs() < 1.0,
            "the band inside a leaf should follow the setting: {band_t} -> {band_r}"
        );
        assert!(wide_r > wide_t, "and the parent chip grows with it");
        // its children start further from the border, off the copper the labels sit on
        assert!(
            kid_r - kid_t >= 85.0,
            "children should be held further in: {kid_t} -> {kid_r}"
        );
    }

    /// The same knob vertically, on a chip whose schematic is what decides its height: the
    /// band under the title band is the setting, and the schematic has to start inside it.
    #[test]
    fn a_taller_inner_padding_lifts_a_leafs_schematic_off_its_title_band() {
        let with = |pad: f32| {
            let mut sim = Sim::new(
                Parser::new(lexer::tokenize(CHAIN), "simple_logic_unit.sv").parse_design(),
            );
            sim.build("simple_logic_unit");
            let p = Params {
                inner_pad: pad,
                ..Params::default()
            };
            let lay = build_layout(&sim, &p);
            let sid = sim
                .scopes
                .iter()
                .position(|s| s.module == "bitwise_and")
                .expect("leaf");
            let b = lay.boxes.iter().find(|b| b.scope == sid).expect("box").rect;
            (b[3] - b[1], lay.gate_origin[&sid][1] - b[1])
        };
        // roomy enough at both ends that the schematic, not the port stack, sets the height
        let (h0, o0) = with(30.0);
        let (h1, o1) = with(58.0);
        assert!(
            (h1 - h0 - 2.0 * 28.0).abs() < 1.0,
            "the chip grows by the band at top and bottom: {h0} -> {h1}"
        );
        assert!(
            (o1 - o0 - 28.0).abs() < 1.0,
            "and the schematic starts that much further down: {o0} -> {o1}"
        );
    }

    /// Two nets must not lie on top of one another. A shared run reads as one wire, and
    /// a reader who follows it ends up at the wrong pin — so every net is scored against
    /// the traces already laid down, and the ones that would overlap are routed
    /// somewhere else.
    #[test]
    fn two_nets_never_lie_on_top_of_each_other() {
        let design = Parser::new(lexer::tokenize(CHAIN), "simple_logic_unit.sv").parse_design();
        let mut sim = Sim::new(design);
        sim.build("simple_logic_unit");
        let lay = build_layout(&sim, &Params::default());
        let mut bad: Vec<(String, String)> = Vec::new();
        for (i, a) in lay.wires.iter().enumerate() {
            for b in lay.wires.iter().skip(i + 1) {
                if a.net_sig == b.net_sig {
                    continue;
                }
                for sa in a.pts.windows(2) {
                    for sb in b.pts.windows(2) {
                        if shares_run(sa, sb) {
                            bad.push((a.label.clone(), b.label.clone()));
                        }
                    }
                }
            }
        }
        assert!(bad.is_empty(), "two nets share a run: {bad:?}");
    }

    /// A wire leaving a chip may use any channel outside it, but it may not exit
    /// its pin and then run back through the chip's own body to reach a pin lower
    /// down — that trace lies on top of the port stub it left from, and hides the
    /// leaf's schematic on the way. Since the board reflows child grids toward the
    /// target aspect, stacked children are exactly where that shortcut appears.
    #[test]
    fn a_wire_never_runs_back_through_the_chip_it_is_leaving() {
        let design = Parser::new(lexer::tokenize(CHAIN), "simple_logic_unit.sv").parse_design();
        let mut sim = Sim::new(design);
        sim.build("simple_logic_unit");
        let lay = build_layout(&sim, &Params::default());
        let mut bad: Vec<String> = Vec::new();
        for w in &lay.wires {
            let last = match w.pts.last() {
                Some(p) => *p,
                None => continue,
            };
            for b in lay.boxes.iter().filter(|b| b.leaf && !b.is_gen) {
                let crossing = w.pts.windows(2).any(|s| through(b.rect, s[0], s[1]));
                // a trace may lie inside a leaf only as its guest: the trace ends
                // there (its own pin or a stub into the schematic).
                if crossing && !on_box(b.rect, last) {
                    bad.push(format!("{} runs through {}", w.label, b.label));
                }
            }
        }
        assert!(bad.is_empty(), "a trace cuts a chip it is leaving: {bad:?}");
    }

    /// The column count of a child grid follows the shape of the children, not
    /// just their number: a row of tall chips gets more columns, a stack of wide
    /// chips gets fewer, and both land nearer the configured ratio.
    #[test]
    fn the_grid_column_count_follows_the_target_aspect_not_just_the_child_count() {
        let p = Params::default(); // aspect 1.4 out of the box
        assert_eq!(
            grid_cols(12),
            4,
            "the count-only rule gives 12 four columns"
        );
        let tall = vec![(220.0f32, 900.0f32); 12];
        let wide = vec![(900.0, 220.0); 12];
        let c_tall = best_cols(&tall, 12, 60.0, 110.0, &p);
        let c_wide = best_cols(&wide, 12, 60.0, 110.0, &p);
        assert!(
            c_tall > 4,
            "tall children want more than the count rule's columns: {c_tall}"
        );
        assert!(
            c_wide < 4,
            "wide children want fewer than the count rule's columns: {c_wide}"
        );
        let off = |sizes: &[(f32, f32)], c: usize| {
            let (w, h) = grid_box(sizes, c, 60.0, 110.0, &p);
            ((w / h) / p.aspect).ln().abs()
        };
        assert!(off(&tall, c_tall) <= off(&tall, 4));
        assert!(off(&wide, c_wide) <= off(&wide, 4));
        // the setting at zero keeps the old rule exactly
        let off0 = Params {
            aspect: 0.0,
            ..Params::default()
        };
        assert_eq!(best_cols(&tall, 12, 60.0, 110.0, &off0), grid_cols(12));
        assert_eq!(best_cols(&wide, 12, 60.0, 110.0, &off0), grid_cols(12));
        // and children that are themselves square reflow into a square of
        // columns rather than a strip
        let one = vec![(400.0f32, 400.0f32); 4];
        assert_eq!(best_cols(&one, 4, 60.0, 110.0, &Params::default()), 2);
    }

    /// A trace that is only passing a module keeps off its border. Glued to the side of a
    /// chip, it reads as belonging to that chip, and the pin it is really heading for
    /// hides under it.
    #[test]
    fn a_trace_keeps_off_the_borders_of_the_modules_it_passes() {
        let design = Parser::new(lexer::tokenize(CHAIN), "simple_logic_unit.sv").parse_design();
        let mut sim = Sim::new(design);
        sim.build("simple_logic_unit");
        let lay = build_layout(&sim, &Params::default());
        let mut bad: Vec<(String, String)> = Vec::new();
        for w in &lay.wires {
            for seg in w.pts.windows(2) {
                for b in lay.boxes.iter().filter(|b| !b.is_gen) {
                    if on_box(b.rect, seg[0]) || on_box(b.rect, seg[1]) {
                        continue;
                    }
                    if rides_edge(b.rect, seg[0], seg[1]) {
                        bad.push((w.label.clone(), b.label.clone()));
                    }
                }
            }
        }
        assert!(bad.is_empty(), "a trace rides a module border: {bad:?}");
    }

    /// Does the run from `a` to `b` lie along an edge of `r`, within a pixel and a half,
    /// overlapping it by more than a couple of pixels?
    fn rides_edge(r: [f32; 4], a: Pos, b: Pos) -> bool {
        if (a.y - b.y).abs() < 0.5 {
            (a.y - r[1]).abs() <= 1.5 && a.x.min(b.x) < r[2] - 2.0 && a.x.max(b.x) > r[0] + 2.0
        } else if (a.x - b.x).abs() < 0.5 {
            (a.x - r[0]).abs() <= 1.5 && a.y.min(b.y) < r[3] - 2.0 && a.y.max(b.y) > r[1] + 2.0
        } else {
            false
        }
    }

    /// A bus has to say how wide it is, or the drawing lies in both directions: one line
    /// claims one signal where there are eight, and eight lines claim eight signals where
    /// there is one bus. Every trace knows its own bit count, and exactly one trace per
    /// net carries the mark.
    #[test]
    fn a_bus_knows_its_width_and_marks_it_once() {
        let design = Parser::new(lexer::tokenize(CHAIN), "simple_logic_unit.sv").parse_design();
        let mut sim = Sim::new(design);
        sim.build("simple_logic_unit");
        let lay = build_layout(&sim, &Params::default());
        assert!(
            lay.wires
                .iter()
                .any(|w| w.width == 8 && w.label == "input1"),
            "the 8-bit input is drawn as if it were one wire: {:?}",
            lay.wires
                .iter()
                .map(|w| (w.label.clone(), w.width))
                .collect::<Vec<_>>()
        );
        assert!(
            lay.wires.iter().all(|w| w.width == 1 || w.width == 8),
            "a bus width came out wrong: {:?}",
            lay.wires
                .iter()
                .map(|w| (w.label.clone(), w.width))
                .collect::<Vec<_>>()
        );
        let marked = lay.wires.iter().filter(|w| w.bus_mark).count();
        let wide = {
            let mut nets: std::collections::HashSet<usize> = std::collections::HashSet::new();
            for w in lay.wires.iter().filter(|w| w.width >= 2) {
                nets.insert(w.net_sig);
            }
            nets.len()
        };
        assert_eq!(
            marked, wide,
            "every bus gets exactly one width mark, not one per branch"
        );
        assert!(
            lay.wires.iter().all(|w| !w.bus_mark || w.width >= 2),
            "a single bit wire does not need a bus mark"
        );
    }

    /// A junction dot means "connected", so it belongs where one net's own traces join —
    /// a fan-out, a tap onto a trunk — and must not appear where two nets merely cross,
    /// which by the same convention means they are not connected.
    #[test]
    fn a_join_gets_a_dot_and_a_crossing_does_not() {
        const FAN: &str = r"
module cell(input logic a, output logic y);
  assign y = a;
endmodule
module fan(input logic clk, output logic p, output logic q, output logic r);
  wire n;
  cell src(.a(clk), .y(n));
  cell u1(.a(n), .y(p));
  cell u2(.a(n), .y(q));
  cell u3(.a(n), .y(r));
endmodule
";
        let design = Parser::new(lexer::tokenize(FAN), "fan.sv").parse_design();
        let mut sim = Sim::new(design);
        sim.build("fan");
        let lay = build_layout(&sim, &Params::default());
        let n = lay
            .wires
            .iter()
            .find(|w| w.label == "n")
            .expect("n is wired up")
            .net_sig;
        let traces: Vec<&WireNode> = lay.wires.iter().filter(|w| w.net_sig == n).collect();
        assert_eq!(
            traces.len(),
            3,
            "n feeds three cells, so three traces are drawn"
        );
        // All three leave the same pin: that point is where one net branches into three,
        // so it is a connection and carries a dot.
        let src = traces[0].pts[0];
        assert!(
            traces.iter().all(|w| near(w.pts[0], src)),
            "all three traces of one net start at its driver"
        );
        assert!(
            lay.dots.iter().any(|d| near(d.pos, src)),
            "the fan-out is not marked as a connection"
        );
        // And where two different nets cross, nothing is connected, so nothing is marked.
        for (i, a) in lay.wires.iter().enumerate() {
            for b in lay.wires.iter().skip(i + 1) {
                if a.net_sig == b.net_sig {
                    continue;
                }
                for sa in a.pts.windows(2) {
                    for sb in b.pts.windows(2) {
                        if let Some(p) = cross_point(sa, sb) {
                            assert!(
                                !lay.dots.iter().any(|d| near(d.pos, p)),
                                "a dot sits on the crossing of {}, which is not a connection",
                                a.label
                            );
                        }
                    }
                }
            }
        }
    }

    /// Where a horizontal and a vertical segment meet at a point: a crossing, which with
    /// no dot means no connection.
    fn cross_point(a: &[Pos], b: &[Pos]) -> Option<Pos> {
        let (h, v) = if (a[0].y - a[1].y).abs() < 0.5 {
            (a, b)
        } else if (b[0].y - b[1].y).abs() < 0.5 {
            (b, a)
        } else {
            return None;
        };
        if (v[0].x - v[1].x).abs() > 0.5 {
            return None;
        }
        let (x, y) = (v[0].x, h[0].y);
        let in_h = x > h[0].x.min(h[1].x) + 0.5 && x < h[0].x.max(h[1].x) - 0.5;
        let in_v = y > v[0].y.min(v[1].y) + 0.5 && y < v[0].y.max(v[1].y) - 0.5;
        if in_h && in_v {
            Some(Pos { x, y })
        } else {
            None
        }
    }

    #[test]
    fn a_parent_output_port_wired_to_a_child_output_port_is_connected() {
        let design = Parser::new(lexer::tokenize(CHAIN), "simple_logic_unit.sv").parse_design();
        let mut sim = Sim::new(design);
        sim.build("simple_logic_unit");
        let lay = build_layout(&sim, &Params::default());
        let mux = sim
            .scopes
            .iter()
            .position(|s| s.name == "local_mux")
            .expect("the mux is instantiated");
        let top_y = lay.port_idx[&(sim.top, "y".to_string())];
        let mux_y = lay.port_idx[&(mux, "y".to_string())];
        let joined = |a: usize, b: usize| -> bool {
            let (pa, pb) = (lay.ports[a].pos, lay.ports[b].pos);
            lay.wires.iter().any(|w| {
                let ends = [w.pts[0], w.pts[w.pts.len() - 1]];
                ends == [pa, pb] || ends == [pb, pa]
            })
        };
        assert!(
            joined(mux_y, top_y),
            "local_mux.y must reach the top's y pin: {:?}",
            lay.wires
                .iter()
                .map(|w| (
                    w.label.clone(),
                    w.pts.first().copied(),
                    w.pts.last().copied()
                ))
                .collect::<Vec<_>>()
        );
        // the wire leaves the driver (the child's pin), it does not arrive at it
        let out_of_child = lay.wires.iter().any(|w| w.pts[0] == lay.ports[mux_y].pos);
        assert!(out_of_child, "the mux pin drives the net");
        // what the board highlights on hover: each pin lights the other
        assert!(
            lay.highlight(None, Some(mux_y)).ports[top_y],
            "hovering local_mux.y highlights the top's y"
        );
        assert!(
            lay.highlight(None, Some(top_y)).ports[mux_y],
            "and the other way round"
        );
        // and the parent's own input pin is a source for the child pin it feeds,
        // not a second load of it
        let top_sel = lay.port_idx[&(sim.top, "sel".to_string())];
        assert!(
            lay.wires.iter().any(|w| w.pts[0] == lay.ports[top_sel].pos),
            "the top's sel pin feeds the mux, so a wire starts there"
        );
    }

    #[test]
    fn hover_connectivity_follows_fanout_and_port_aliases_not_crossings() {
        let loc = |sig, w| Loc {
            sig,
            path: vec![],
            lo: 0,
            w,
        };
        let pos = |x, y| Pos { x, y };
        let wire = |sig, a, b| WireNode {
            pts: vec![a, b],
            loc: loc(sig, 1),
            color: 0,
            label: String::new(),
            net_sig: sig,
            bold: false,
            width: 1,
            bus_mark: false,
        };
        let port = |sig, x, y| PortNode {
            scope: sig,
            name: format!("p{sig}"),
            dir: "input".into(),
            pos: pos(x, y),
            loc: loc(sig, 1),
            sig,
            side: -1,
        };
        let mut lay = Layout::default();
        lay.ports = vec![port(1, 0.0, 0.0), port(2, 20.0, 0.0), port(3, 20.0, 10.0)];
        lay.wires = vec![
            wire(10, pos(0.0, 0.0), pos(20.0, 0.0)),
            wire(10, pos(0.0, 0.0), pos(20.0, 10.0)),
            wire(1, pos(0.0, 0.0), pos(-10.0, 0.0)),
            wire(20, pos(10.0, -5.0), pos(10.0, 5.0)),
        ];
        lay.index_connections();
        let h = lay.highlight(Some(0), None);
        assert_eq!(h.wires, vec![true, true, true, false]);
        assert_eq!(h.ports, vec![true, true, true]);
        let h = lay.highlight(None, Some(0));
        assert_eq!(h.wires, vec![true, true, true, false]);
        assert!(lay.highlight(None, None).wires.iter().all(|v| !v));
    }

    #[test]
    fn ambiguous_port_slices_do_not_join_unrelated_nets() {
        let loc = |sig, lo, w| Loc {
            sig,
            path: vec![],
            lo,
            w,
        };
        let p = Pos { x: 0.0, y: 0.0 };
        let mut lay = Layout::default();
        lay.ports.push(PortNode {
            scope: 0,
            name: "bus".into(),
            dir: "input".into(),
            pos: p,
            loc: loc(1, 0, 8),
            sig: 1,
            side: -1,
        });
        for (lo, y) in [(0, 10.0), (4, 20.0)] {
            lay.wires.push(WireNode {
                pts: vec![p, Pos { x: 10.0, y }],
                loc: loc(2, lo, 4),
                color: 0,
                label: String::new(),
                net_sig: 2,
                bold: false,
                width: 4,
                bus_mark: false,
            });
        }
        lay.index_connections();
        assert_eq!(lay.highlight(Some(0), None).wires, vec![true, false]);
        assert_eq!(lay.highlight(None, Some(0)).wires, vec![true, true]);
    }

    #[test]
    fn real_hierarchy_port_hover_follows_fanout_to_siblings() {
        let sv = "module child(input a, output y); assign y = a; endmodule
                  module top(input a, output y, output z);
                    child one(.a(a), .y(y));
                    child two(.a(a), .y(z));
                  endmodule";
        let design = Parser::new(lexer::tokenize(sv), "test.sv").parse_design();
        let mut sim = Sim::new(design);
        sim.build("top");
        let lay = build_layout(&sim, &Params::default());
        let top_port = lay.port_idx[&(sim.top, "a".into())];
        let highlight = lay.highlight(None, Some(top_port));
        for name in ["one", "two"] {
            let sid = sim
                .scopes
                .iter()
                .position(|scope| scope.name == name)
                .unwrap();
            let port = lay.port_idx[&(sid, "a".into())];
            assert!(highlight.ports[port], "{name} input is connected");
            assert!(lay.wires.iter().enumerate().any(|(i, w)| highlight.wires[i]
                && (w.pts.first() == Some(&lay.ports[port].pos)
                    || w.pts.last() == Some(&lay.ports[port].pos))));
        }
        let output = lay.port_idx[&(sim.top, "y".into())];
        assert!(!highlight.ports[output]);
    }

    #[test]
    fn leaf_box_encloses_its_schematic() {
        let (sim, lay) = layout(&Params::default());
        let sid = sim
            .scopes
            .iter()
            .position(|s| s.module == "leaf")
            .expect("leaf scope");
        let net = lay.gates.get(&sid).expect("schematic");
        let o = lay.gate_origin[&sid];
        let b = lay.boxes.iter().find(|b| b.scope == sid).expect("box");
        assert!(
            o[0] >= b.rect[0] + GATE_MARGIN - 0.5 && o[0] + net.w <= b.rect[2] - GATE_MARGIN + 0.5
        );
        assert!(o[1] >= b.rect[1] + HEADER && o[1] + net.h <= b.rect[3]);
    }

    #[test]
    fn edge_ports_connect_to_terminal_flags() {
        let (sim, lay) = layout(&Params::default());
        let sid = sim
            .scopes
            .iter()
            .position(|s| s.module == "leaf")
            .expect("leaf scope");
        let (net, o) = (&lay.gates[&sid], lay.gate_origin[&sid]);
        for (name, _, dir) in &sim.scopes[sid].ports {
            let port = &lay.ports[lay.port_idx[&(sid, name.clone())]];
            let flag = net
                .nodes
                .iter()
                .find(|n| {
                    matches!(
                        n.kind,
                        crate::gates::Kind::Input | crate::gates::Kind::Output
                    ) && n.sig.as_deref() == Some(name.as_str())
                })
                .expect("flag");
            let end = if dir == "output" {
                [o[0] + flag.x + flag.w, o[1] + flag.y + flag.h / 2.0]
            } else {
                [o[0] + flag.x, o[1] + flag.y + flag.h / 2.0]
            };
            let w = lay
                .wires
                .iter()
                .find(|w| {
                    w.pts.first().map(|p| (p.x, p.y)) == Some((port.pos.x, port.pos.y))
                        && w.net_sig == port.sig
                        && w.pts.len() == 4
                })
                .unwrap_or_else(|| panic!("no stub for {name}"));
            let last = w.pts.last().unwrap();
            assert!(
                (last.x - end[0]).abs() < 0.01 && (last.y - end[1]).abs() < 0.01,
                "{name}"
            );
        }
    }

    const GLUE: &str = "module leaf(input logic a, output logic y);\n  assign y = ~a;\nendmodule\n\
        module top(input logic clk, input logic a, output logic q);\n  logic y;\n  leaf u(.a(a), .y(y));\n  always_ff @(posedge clk) q <= y;\nendmodule\n";

    #[test]
    fn parent_logic_connects_to_child_ports_and_edge_ports() {
        let design = Parser::new(lexer::tokenize(GLUE), "t.sv").parse_design();
        let mut sim = Sim::new(design);
        sim.build("top");
        let lay = build_layout(&sim, &Params::default());
        let top = sim.top;
        let net = lay.gates.get(&top).expect("glue schematic");
        let o = lay.gate_origin[&top];
        let b = lay.box_for(top).unwrap();
        assert!(o[1] + net.h <= b.rect[3] && o[1] >= b.rect[1] + HEADER);
        let u = sim.scopes.iter().position(|s| s.module == "leaf").unwrap();
        let ub = lay.box_for(u).unwrap();
        assert!(o[1] >= ub.rect[3], "strip sits below the child");
        // child output y reaches the glue flag, and the wire ends at the child port
        let py = &lay.ports[lay.port_idx[&(u, "y".to_string())]];
        assert!(
            lay.wires.iter().any(|w| w.pts.len() == 6
                && w.pts.last().map(|p| (p.x, p.y)) == Some((py.pos.x, py.pos.y)))
        );
        // edge ports clk and q are wired to flags
        for name in ["clk", "q"] {
            let port = &lay.ports[lay.port_idx[&(top, name.to_string())]];
            assert!(
                lay.wires.iter().any(|w| w.pts.len() == 4
                    && w.pts[0].x == port.pos.x
                    && w.pts[0].y == port.pos.y),
                "{name}"
            );
        }
    }

    #[test]
    fn disabling_logic_removes_schematics() {
        let (_, lay) = layout(&Params {
            logic: false,
            ..Params::default()
        });
        assert!(lay.gates.is_empty() && lay.gate_origin.is_empty());
    }
    #[test]
    fn generate_array_is_a_connected_grid() {
        let sv = "module pe(input logic a, output logic y);\n assign y = ~a;\nendmodule\n\
                  module top(input logic i, output logic o);\n\
                  logic w[3][4];\n\
                  assign w[0][0] = i;\n\
                  assign o = w[2][3];\n\
                  for (genvar r = 0; r < 3; r++) begin : g_r\n\
                  for (genvar c = 0; c < 3; c++) begin : g_c\n\
                  pe u(.a(w[r][c]), .y(w[r][c+1]));\n\
                  end\nend\nendmodule\n";
        let design = Parser::new(lexer::tokenize(sv), "t.sv").parse_design();
        let mut sim = Sim::new(design);
        sim.build("top");
        let pes: Vec<usize> = (0..sim.scopes.len())
            .filter(|&s| sim.scopes[s].module == "pe")
            .collect();
        assert_eq!(pes.len(), 9, "every index elaborates (stride 1)");
        let lay = build_layout(&sim, &Params::default());
        let rects: Vec<[f32; 4]> = pes.iter().map(|&s| lay.box_for(s).unwrap().rect).collect();
        let mut ys: Vec<i32> = rects.iter().map(|r| r[1].round() as i32).collect();
        ys.sort();
        ys.dedup();
        let mut xs: Vec<i32> = rects.iter().map(|r| r[0].round() as i32).collect();
        xs.sort();
        xs.dedup();
        assert_eq!((ys.len(), xs.len()), (3, 3), "3x3 grid");
        // PE(0,0).y feeds PE(0,1).a across scopes, so a wire links the two ports
        assert!(
            lay.wires
                .iter()
                .any(|w| w.pts.len() >= 2 && !w.label.is_empty())
        );
    }

    #[test]
    fn pe_outputs_wire_to_neighbour_inputs() {
        let sv = "module pe(input logic a, output logic y);\n assign y = ~a;\nendmodule\n\
                  module top(input logic i, output logic o);\n\
                  logic w[3][4];\n\
                  assign w[0][0] = i;\n\
                  assign o = w[2][3];\n\
                  for (genvar r = 0; r < 3; r++) begin : g_r\n\
                  for (genvar c = 0; c < 3; c++) begin : g_c\n\
                  pe u(.a(w[r][c]), .y(w[r][c+1]));\n\
                  end\nend\nendmodule\n";
        let design = Parser::new(lexer::tokenize(sv), "t.sv").parse_design();
        let mut sim = Sim::new(design);
        sim.build("top");
        let lay = build_layout(&sim, &Params::default());
        let nets = cross_nets(&sim, &lay);
        let pe_links = nets
            .values()
            .filter(|(_, d, t)| {
                d.iter().any(|&x| {
                    t.iter().any(|&y| {
                        lay.ports[x].scope != lay.ports[y].scope
                            && sim.scopes[lay.ports[x].scope].module == "pe"
                            && sim.scopes[lay.ports[y].scope].module == "pe"
                    })
                })
            })
            .count();
        assert_eq!(pe_links, 6, "w[r][1..2] link PE(r,c)->PE(r,c+1)");
    }

    #[test]
    fn dominant_child_is_anchored_with_siblings_beside_it() {
        let sizes = [
            (100.0, 100.0),
            (1000.0, 1000.0),
            (100.0, 100.0),
            (100.0, 100.0),
        ];
        let c = super::anchored(&sizes).unwrap();
        assert_eq!(c, vec![(0, 0), (0, 1), (0, 2), (1, 2)]);
        assert!(super::anchored(&[(10.0, 10.0); 4]).is_none());
    }

    /// A scope's port pills are painted *inside* its own border, so its child
    /// grid has to be held back far enough to leave them a clear lip. With only
    /// the old 16 px lip, the top-level `outBus` pill of examples/verilog/RippleUp.v
    /// landed on F4's q/qBar pills.
    #[test]
    fn parent_keeps_a_clear_lip_for_its_own_port_pills() {
        let sv = "module dff(input logic clk, output logic q, output logic qBar);\n\
                   assign q = clk; assign qBar = ~clk;\nendmodule\n\
                  module top(input logic clk, input logic rst, output logic [3:0] outBus);\n\
                  wire n1, n2, n3, n4;\n\
                  dff F1(.clk(clk), .q(outBus[0]), .qBar(n1));\n\
                  dff F2(.clk(clk), .q(outBus[1]), .qBar(n2));\n\
                  dff F3(.clk(clk), .q(outBus[2]), .qBar(n3));\n\
                  dff F4(.clk(clk), .q(outBus[3]), .qBar(n4));\nendmodule\n";
        let design = Parser::new(lexer::tokenize(sv), "t.sv").parse_design();
        let mut sim = Sim::new(design);
        sim.build("top");
        let lay = build_layout(&sim, &Params::default());
        let parent = lay.rect[&sim.top];
        let kids: Vec<usize> = sim.scopes[sim.top].children.clone();
        assert_eq!(kids.len(), 4);
        let right = kids
            .iter()
            .map(|&k| lay.rect[&k][2])
            .fold(f32::MIN, f32::max);
        let left = kids
            .iter()
            .map(|&k| lay.rect[&k][0])
            .fold(f32::MAX, f32::min);
        let out = lay
            .ports
            .iter()
            .find(|p| p.scope == sim.top && p.name == "outBus")
            .unwrap();
        let inp = lay
            .ports
            .iter()
            .find(|p| p.scope == sim.top && p.name == "clk")
            .unwrap();
        assert_eq!((out.pos.x, inp.pos.x), (parent[2], parent[0]));
        assert!(
            out.pos.x - right >= pill_w("outBus", 4),
            "right lip {} is too narrow for the outBus pill",
            out.pos.x - right
        );
        assert!(
            left - inp.pos.x >= pill_w("clk", 1),
            "left lip {} is too narrow for the clk pill",
            left - inp.pos.x
        );
    }

    /// A nest of small instances stays a readable block diagram when zoomed
    /// out: the parent collapses, its children are hidden, and zooming back in
    /// restores the leaves. Gate schematics follow the same rule — a leaf that
    /// still has room for a title is not yet a place to draw a hundred gates.
    #[test]
    fn zoomed_out_hierarchy_collapses_to_block_diagram() {
        let sv = "module cell(input logic a, output logic y);\n assign y = ~a;\nendmodule\n\
                  module mid(input logic a, output logic y);\n\
                  cell u0(.a(a), .y(y));\nendmodule\n\
                  module top(input logic a, output logic y);\n\
                  logic w;\n\
                  mid m0(.a(a), .y(y));\n\
                  mid m1(.a(a), .y(w));\nendmodule\n";
        let design = Parser::new(lexer::tokenize(sv), "t.sv").parse_design();
        let mut sim = Sim::new(design);
        sim.build("top");
        let lay = build_layout(&sim, &Params::default());
        let t = LodThresh::DEFAULT;

        // Close enough: every chip is large on screen — nothing collapses.
        let near = board_lod(&lay, &sim, 1.0, t);
        assert!(near.collapsed.is_empty(), "zoomed in: {near:?}");
        assert!(near.hidden.is_empty());
        for b in lay.boxes.iter().filter(|b| b.leaf) {
            if lay.gates.contains_key(&b.scope) {
                assert!(
                    near.gates.contains(&b.scope) || screen_h(b.rect, 1.0) < t.gate_px,
                    "leaf {} should keep its schematic when large enough",
                    b.label
                );
            }
        }

        // Far enough that every mid/leaf child is a speck: top becomes the block.
        let far = board_lod(&lay, &sim, 0.06, t);
        assert!(
            far.collapsed.contains(&sim.top),
            "top should be a block when its children are tiny: {far:?}"
        );
        for &c in &sim.scopes[sim.top].children {
            assert!(far.hidden.contains(&c), "child {c} stays under the block");
        }
        assert!(
            far.gates.is_empty(),
            "no gate soup inside a zoomed-out block"
        );
        assert!(
            lod_title_px(0.06, screen_h(lay.rect[&sim.top], 0.06), t).is_some()
                || screen_h(lay.rect[&sim.top], 0.06) < t.label_min + 6.0,
            "a visible block keeps a readable title floor when it has room"
        );
    }

    #[test]
    fn wire_inside_a_collapsed_block_is_culled() {
        let lod = BoardLod {
            collapsed: [0].into_iter().collect(),
            ..BoardLod::default()
        };
        let mut lay = Layout::default();
        lay.boxes.push(BoxNode {
            scope: 0,
            rect: [0.0, 0.0, 100.0, 80.0],
            label: "u".into(),
            module: "m".into(),
            leaf: false,
            is_gen: false,
            depth: 0,
        });
        let inner = vec![Pos { x: 20.0, y: 20.0 }, Pos { x: 40.0, y: 40.0 }];
        let edge = vec![Pos { x: 2.0, y: 40.0 }, Pos { x: 120.0, y: 40.0 }];
        assert!(wire_inside_collapsed(&inner, &lod, &lay));
        assert!(!wire_inside_collapsed(&edge, &lod, &lay));
    }

    #[test]
    fn cuts_candidates_match_full_scan_on_chain() {
        fn cuts_full(pts: &[Pos], obs: &[[f32; 4]]) -> usize {
            let mut n = 0;
            for w in pts.windows(2) {
                for r in obs {
                    if through(*r, w[0], w[1]) {
                        n += 1;
                    }
                }
            }
            n
        }
        let design = Parser::new(lexer::tokenize(CHAIN), "simple_logic_unit.sv").parse_design();
        let mut sim = Sim::new(design);
        sim.build("simple_logic_unit");
        let lay = build_layout(&sim, &Params::default());
        let blocks = scope_blockers(&sim, &lay);
        for obs in blocks.values() {
            for w in &lay.wires {
                for seg in w.pts.windows(2) {
                    let pts = vec![seg[0], seg[1]];
                    assert_eq!(
                        cuts_full(&pts, &obs.by_x),
                        cuts(&pts, &obs.by_x, &obs.by_y),
                        "{} {:?}",
                        w.label,
                        seg,
                    );
                }
            }
        }
    }
}
