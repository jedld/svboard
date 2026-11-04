// Circuit-board layout: places module instances as chips on a board and routes wires
// between ports (Manhattan traces with lane offsets).
#![allow(dead_code)]

use crate::sim::{Loc, Sim};
use std::collections::HashMap;

pub const PALETTE: [&str; 14] = [
    "#e6b45a", "#e07a5f", "#6bb7e0", "#7fd67f", "#c98fe0", "#e0e07a", "#7fe0c9", "#e07f9f",
    "#9fb8e0", "#b0e07f", "#e09f5f", "#5fc9b0", "#d0d0e0", "#e06b6b",
];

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
    size: HashMap<usize, (f32, f32)>,
    rect: HashMap<usize, [f32; 4]>,
    bounds: [f32; 4],
}

const MARGIN: f32 = 34.0;
const HEADER: f32 = 26.0;
/// Space kept free on the left/right of a schematic for the port labels.
const GATE_MARGIN: f32 = 110.0;
const GATE_PAD: f32 = 12.0;
const MAX_LANES: usize = 24;

/// User-adjustable spacing, in board units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Params {
    /// Minimum space between neighbouring chips.
    pub gap: f32,
    /// Distance between port pins on a chip edge.
    pub port_pitch: f32,
    /// Distance between parallel wire lanes.
    pub lane_pitch: f32,
    /// Draw internal logic gates inside leaf modules.
    pub logic: bool,
}

impl Default for Params {
    fn default() -> Self {
        Params {
            gap: 60.0,
            port_pitch: 24.0,
            lane_pitch: 7.0,
            logic: true,
        }
    }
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

fn n_children(sim: &Sim, sid: usize) -> usize {
    sim.scopes[sid].children.len()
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
}

pub fn build_layout(sim: &Sim, p: &Params) -> Layout {
    let mut lay = Layout::default();
    measure(sim, sim.top, &mut lay, 0, p);
    place(sim, sim.top, MARGIN, MARGIN, &mut lay, 0, p);
    ports(sim, &mut lay, p);
    wires(sim, &mut lay, p);
    port_stubs(sim, &mut lay);
    // bounds
    let (w, h) = lay.size[&sim.top];
    lay.bounds = [0.0, 0.0, w + 2.0 * MARGIN, h + 2.0 * MARGIN];
    lay
}

fn measure(sim: &Sim, sid: usize, lay: &mut Layout, depth: usize, p: &Params) -> (f32, f32) {
    let kids = n_children(sim, sid);
    if p.logic {
        if let Some(net) = crate::gates::from_scope(sim, sid) {
            lay.gates.insert(sid, net);
        }
    }
    let (w, h) = if kids == 0 {
        leaf_size(sim, sid, p, lay.gates.get(&sid))
    } else {
        let mut sizes = Vec::new();
        for &c in &sim.scopes[sid].children {
            sizes.push(measure(sim, c, lay, depth + 1, p));
        }
        let (gw, gh) = grid_size(&sizes, kids, channel_w(sim, sid, p), p);
        match lay.gates.get(&sid) {
            // the module's own (glue) logic gets a strip below its children
            Some(n) => (gw.max(n.w + 2.0 * GATE_MARGIN), gh + strip_h(n)),
            None => (gw, gh),
        }
    };
    lay.size.insert(sid, (w, h));
    (w, h)
}

/// Height of the strip below the child grid that hosts a module's own logic.
fn strip_h(net: &crate::gates::Net) -> f32 {
    net.h + 2.0 * GATE_PAD + lane_room(net)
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
        Some(n) => (
            w.max(n.w + 2.0 * GATE_MARGIN),
            h.max(HEADER + n.h + 2.0 * GATE_PAD),
        ),
        None => (w, h),
    }
}

fn grid_size(sizes: &[(f32, f32)], n: usize, gx: f32, p: &Params) -> (f32, f32) {
    if n == 0 {
        return (120.0, 60.0);
    }
    let (_, col_w, row_h) = grid_dims(sizes, n);
    let w = col_w.iter().sum::<f32>() + gx * (col_w.len() - 1) as f32;
    let h = row_h.iter().sum::<f32>() + p.gap * (row_h.len() - 1) as f32;
    // left pad hosts the lanes of the first column; right pad is small
    (w + gx + 16.0, h + HEADER + 16.0 + 16.0)
}

fn grid_dims(sizes: &[(f32, f32)], n: usize) -> (usize, Vec<f32>, Vec<f32>) {
    let cols = grid_cols(n);
    let mut col_w: Vec<f32> = vec![0.0; cols];
    let mut row_h: Vec<f32> = Vec::new();
    for (i, (cw, ch)) in sizes.iter().enumerate() {
        let r = i / cols;
        let c = i % cols;
        if r >= row_h.len() {
            row_h.push(0.0);
        }
        col_w[c] = col_w[c].max(*cw);
        row_h[r] = row_h[r].max(*ch);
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
        let ox = x + (w - net.w) / 2.0;
        let oy = if kids.is_empty() {
            y + HEADER + GATE_PAD + (h - HEADER - 2.0 * GATE_PAD - net.h) / 2.0
        } else {
            y + h - GATE_PAD - net.h
        };
        lay.gate_origin.insert(sid, [ox, oy]);
    }
    if kids.is_empty() {
        return;
    }
    let n = kids.len();
    let gx = channel_w(sim, sid, p);
    let sizes: Vec<(f32, f32)> = kids.iter().map(|c| lay.size[c]).collect();
    let (cols, col_w, row_h) = grid_dims(&sizes, n);
    let inner_x = x + gx;
    let inner_y = y + HEADER + 16.0;
    for (i, &kid) in kids.iter().enumerate() {
        let r = i / cols;
        let col = i % cols;
        let cx = inner_x + col_w[..col].iter().sum::<f32>() + gx * col as f32;
        let cy = inner_y + row_h[..r].iter().sum::<f32>() + p.gap * r as f32;
        place(sim, kid, cx, cy, lay, depth + 1, p);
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
    }
}

/// Wire a module's own edge ports, and its children's ports, to the terminal
/// flags of its logic schematic so every signal is connected end to end.
fn port_stubs(sim: &Sim, lay: &mut Layout) {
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
        let strip_top = rect[3] - strip_h(net);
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
                    let mx = port.pos.x - port.side as f32 * (10.0 + (lane % 4) as f32 * 4.0);
                    let pts = vec![
                        port.pos,
                        Pos {
                            x: mx,
                            y: port.pos.y,
                        },
                        Pos { x: mx, y: cy },
                        Pos { x: outer_x, y: cy },
                    ];
                    new.push(stub_wire(sim, port.loc.clone(), port.sig, pts));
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
                    let (fx, px) = (
                        outer_x + out_dir * 10.0,
                        port.pos.x + port.side as f32 * 8.0,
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
                    new.push(stub_wire(sim, c.loc.clone(), c.loc.sig, pts));
                }
            }
            lane += 1;
        }
    }
    lay.wires.extend(new);
}

fn stub_wire(sim: &Sim, loc: Loc, sig: usize, pts: Vec<Pos>) -> WireNode {
    WireNode {
        color: hash_color(&loc_key(&loc)),
        label: pname_net(sim, &loc),
        net_sig: sig,
        pts,
        loc,
    }
}

fn loc_key(l: &Loc) -> String {
    format!("{}:{:?}:{}:{}", l.sig, l.path, l.lo, l.w)
}

fn port_anchor(lay: &Layout, scope: usize, name: &str) -> Option<usize> {
    lay.port_idx.get(&(scope, name.to_string())).copied()
}

fn wires(sim: &Sim, lay: &mut Layout, p: &Params) {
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
            .map(|(n, s, d)| (lay.port_idx[&(parent, n.clone())], n.as_str(), d.as_str()))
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
                        if *pdir == "output" {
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
            for (li, &ti) in t_sorted.iter().enumerate() {
                let tp = &lay.ports[ti];
                let src = if !d.is_empty() {
                    lay.ports[d[0]].pos
                } else {
                    // net driven by assign / internal: draw from dot at targets centroid
                    continue;
                };
                let pts = route(src, tp.pos, child_rect, gi as f32, pitch, tp.side);
                lay.wires.push(WireNode {
                    pts,
                    loc: l.clone(),
                    color,
                    label: pname_net(sim, &l),
                    net_sig: l.sig,
                });
            }
            if d.is_empty() && !t.is_empty() {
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
                for (li, &ti) in t.iter().enumerate() {
                    let tp2 = &lay.ports[ti];
                    let pts = route(dot, tp2.pos, child_rect, gi as f32, pitch, tp2.side);
                    lay.wires.push(WireNode {
                        pts,
                        loc: l.clone(),
                        color,
                        label: pname_net(sim, &l),
                        net_sig: l.sig,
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

fn route(src: Pos, tgt: Pos, crect: [f32; 4], lane: f32, pitch: f32, side: i8) -> Vec<Pos> {
    let [x0, _y0, x1, _y1] = crect;
    if (src.y - tgt.y).abs() < 1.5 && ((side == -1 && src.x < x0) || (side == 1 && src.x > x1)) {
        return vec![src, tgt];
    }
    let lx = lane_x(crect, lane, pitch, side);
    vec![src, Pos { x: lx, y: src.y }, Pos { x: lx, y: tgt.y }, tgt]
}

fn hash_color(k: &str) -> usize {
    let mut h: u64 = 5381;
    for c in k.bytes() {
        h = h.wrapping_mul(33) ^ c as u64;
    }
    (h as usize) % PALETTE.len()
}

fn pname_net(sim: &Sim, l: &Loc) -> String {
    let s = &sim.sigs[l.sig];
    s.name.clone()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{lexer, parser::Parser};

    const SV: &str = "module leaf(input logic a, input logic b, output logic y);\n  assign y = a & b;\nendmodule\n\
                      module top(input logic a, input logic b, output logic y);\n  leaf u(.a(a), .b(b), .y(y));\nendmodule\n";

    fn layout(p: &Params) -> (Sim, Layout) {
        let design = Parser::new(lexer::tokenize(SV), "t.sv").parse_design();
        let mut sim = Sim::new(design);
        sim.build("top");
        let lay = build_layout(&sim, p);
        (sim, lay)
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
}
