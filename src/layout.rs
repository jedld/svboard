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
    pub bold: bool,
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
    connections: Connections,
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
fn edge_w(sim: &Sim, sid: usize) -> f32 {
    let mut w = 0.0f32;
    for (name, sig, _) in &sim.scopes[sid].ports {
        w = w.max(pill_w(name, sim.sigs[*sig].w));
    }
    (w + 6.0).min(GATE_MARGIN) // 6 px kept clear of the child border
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

pub fn build_layout(sim: &Sim, p: &Params) -> Layout {
    let mut lay = Layout::default();
    measure(sim, sim.top, &mut lay, 0, p);
    place(sim, sim.top, MARGIN, MARGIN, &mut lay, 0, p);
    ports(sim, &mut lay, p);
    wires(sim, &mut lay, p);
    port_stubs(sim, &mut lay);
    lay.index_connections();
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
        let (gw, gh) = grid_size(
            &sizes,
            &cells(sim, sid, &sizes),
            kids,
            channel_w(sim, sid, p),
            edge_w(sim, sid),
            p,
        );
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
    (w + gx.max(edge) + edge, h + HEADER + 16.0 + 16.0)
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
fn cells(sim: &Sim, sid: usize, sizes: &[(f32, f32)]) -> Vec<(usize, usize)> {
    let kids = &sim.scopes[sid].children;
    let n = kids.len();
    let cols = grid_cols(n);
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
    let edge = edge_w(sim, sid);
    let sizes: Vec<(f32, f32)> = kids.iter().map(|c| lay.size[c]).collect();
    let cl = cells(sim, sid, &sizes);
    let (_cols, col_w, row_h) = grid_dims(&sizes, &cl, n);
    let inner_x = x + gx.max(edge);
    let inner_y = y + HEADER + 16.0;
    for (i, &kid) in kids.iter().enumerate() {
        let (r, col) = cl[i];
        let cx = inner_x + col_w[..col].iter().sum::<f32>() + gx * col as f32;
        let cy = inner_y + row_h[..r].iter().sum::<f32>() + p.gap * r as f32;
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
        bold: false,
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

fn cross_wires(sim: &Sim, lay: &mut Layout, nets: &HashMap<String, (Loc, Vec<usize>, Vec<usize>)>) {
    let mut keys: Vec<&String> = nets.keys().collect();
    keys.sort();
    for (n, k) in keys.into_iter().enumerate() {
        let (l, d, t) = &nets[k];
        let color = hash_color(k);
        let src = lay.ports[d[0]].pos;
        let sscope = lay.ports[d[0]].scope;
        let srect = lay.rect[&sscope];
        let lane = 6.0 + (n % 5) as f32 * 3.0;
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
            let pts = if trect[0] > srect[2] {
                let mx = ((srect[2] + trect[0]) / 2.0).max(srect[2] + 2.0) + lane - 6.0;
                vec![src, Pos { x: mx, y: src.y }, Pos { x: mx, y: tgt.y }, tgt]
            } else if trect[1] >= srect[3] {
                let rx = srect[2] + lane;
                let lx = trect[0] - lane;
                let gy = (srect[3] + trect[1]) / 2.0 + lane - 6.0;
                vec![
                    src,
                    Pos { x: rx, y: src.y },
                    Pos { x: rx, y: gy },
                    Pos { x: lx, y: gy },
                    Pos { x: lx, y: tgt.y },
                    tgt,
                ]
            } else {
                vec![src, tgt]
            };
            lay.wires.push(WireNode {
                pts,
                loc: l.clone(),
                color,
                label: pname_net(sim, l),
                net_sig: l.sig,
                bold: true,
            });
        }
    }
}

fn wires(sim: &Sim, lay: &mut Layout, p: &Params) {
    let nets = cross_nets(sim, lay);
    cross_wires(sim, lay, &nets);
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
                    bold: false,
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
                for (li, &ti) in t.iter().enumerate() {
                    let tp2 = &lay.ports[ti];
                    let pts = route(dot, tp2.pos, child_rect, gi as f32, pitch, tp2.side);
                    lay.wires.push(WireNode {
                        pts,
                        loc: l.clone(),
                        color,
                        label: pname_net(sim, &l),
                        net_sig: l.sig,
                        bold: false,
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
    /// the old 16 px lip, the top-level `outBus` pill of examples/upstream/RippleUp.v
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
}
