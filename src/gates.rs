//! Gate-level schematic of a module's logic.
//!
//! The module's `assign` statements and `always` blocks are converted to a
//! netlist of standard logic symbols (ANSI/IEEE 91 distinctive shapes: AND, OR,
//! XOR, NOT, NAND, NOR, XNOR, multiplexers, D flip-flops and generic blocks),
//! levelized left to right and routed orthogonally.  The model is independent
//! of the GUI; drawing goes through the [`Canvas`] trait so the same code feeds
//! both the egui board and the SVG exporter.
use crate::ast::{Always, CaseKind, Expr, Stmt};
use crate::sim::{Env, Loc, Sim};
use crate::theme::Theme;
use eframe::egui::Color32;
use std::collections::{HashMap, HashSet};

/// Above this size, replace individual gates with per-output logic summaries.
pub const MAX_NODES: usize = 160;
const VGAP: f32 = 10.0;
const LANE: f32 = 6.0;
const BUBBLE: f32 = 7.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Input,
    Output,
    Const,
    And,
    Or,
    Xor,
    Nand,
    Nor,
    Xnor,
    Not,
    /// Non-inverting buffer symbol (reserved; drawn like NOT without the bubble).
    #[allow(dead_code)]
    Buf,
    Mux,
    Block,
    /// Bus join: concatenation (inputs labelled with the output bits each
    /// carries) and replication (one input, the copy count inside the symbol).
    Concat,
    /// Bit slice: the labelled window `[msb:lsb]` taken out of the bus.
    Slice,
    Tap,
    Dff,
    /// Zero-size routing waypoint for edges that span several columns.
    Dummy,
}

impl Kind {
    fn is_gate(self) -> bool {
        matches!(
            self,
            Kind::And
                | Kind::Or
                | Kind::Xor
                | Kind::Nand
                | Kind::Nor
                | Kind::Xnor
                | Kind::Not
                | Kind::Buf
        )
    }
    fn inverted(self) -> bool {
        matches!(self, Kind::Nand | Kind::Nor | Kind::Xnor | Kind::Not)
    }
    fn or_family(self) -> bool {
        matches!(self, Kind::Or | Kind::Nor | Kind::Xor | Kind::Xnor)
    }
    fn xor_family(self) -> bool {
        matches!(self, Kind::Xor | Kind::Xnor)
    }
    /// Human-readable name + one-line explanation for the canvas hover tooltip.
    pub fn describe(self) -> (&'static str, &'static str) {
        match self {
            Kind::Input => ("input", "reads a port or signal of this module"),
            Kind::Output => ("output", "port or signal driven by this module"),
            Kind::Const => ("constant", "fixed value baked into the design"),
            Kind::And => ("AND gate", "output high only when every input is high"),
            Kind::Or => ("OR gate", "output high when any input is high"),
            Kind::Xor => (
                "XOR gate",
                "output high when an odd number of inputs are high",
            ),
            Kind::Nand => ("NAND gate", "AND followed by an inverter"),
            Kind::Nor => ("NOR gate", "OR followed by an inverter"),
            Kind::Xnor => ("XNOR gate", "XOR followed by an inverter"),
            Kind::Not => ("NOT / inverter", "output is the inverse of the input"),
            Kind::Buf => ("buffer", "passes the input through unchanged"),
            Kind::Mux => (
                "multiplexer",
                "passes the selected input, chosen by the select line",
            ),
            Kind::Block => ("logic block", "an expression evaluated as one unit"),
            Kind::Concat => (
                "bus concatenation",
                "joins its inputs into one bus; each pin is labelled with the bits it carries",
            ),
            Kind::Slice => (
                "bit slice",
                "takes the labelled window of bits out of the bus feeding it",
            ),
            Kind::Tap => ("signal tap", "branches one signal onto several wires"),
            Kind::Dff => (
                "D flip-flop",
                "clocked storage: captures D on a rising clock edge",
            ),
            Kind::Dummy => ("wire junction", "routing waypoint, no logic"),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Node {
    pub kind: Kind,
    pub label: String,
    /// Source node of every input pin, in pin order.
    pub ins: Vec<usize>,
    pub pin_labels: Vec<String>,
    /// Expression computing this node's value, when there is a single one.
    pub expr: Option<Expr>,
    /// Name of the signal this node drives or reads (for live values).
    pub sig: Option<String>,
    /// Arena index of `sig` in the owning scope, filled by [`bind_signals`].
    /// Live readout prefers this over hashing the name every frame.
    pub sig_id: Option<usize>,
    pub bits: usize,
    pub level: usize,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    /// Index of the original output represented by a summary block.
    pub summary_target: Option<usize>,
}

impl Node {
    fn new(kind: Kind, label: impl Into<String>, ins: Vec<usize>) -> Self {
        Node {
            kind,
            label: label.into(),
            pin_labels: vec![String::new(); ins.len()],
            ins,
            expr: None,
            sig: None,
            sig_id: None,
            bits: 1,
            level: 0,
            x: 0.0,
            y: 0.0,
            w: 0.0,
            h: 0.0,
            summary_target: None,
        }
    }

    pub fn out_pin(&self) -> (f32, f32) {
        (self.x + self.w, self.y + self.h / 2.0)
    }

    /// Where the wire for input pin `k` attaches (on the outline of the symbol).
    pub fn in_pin(&self, k: usize) -> (f32, f32) {
        let n = self.ins.len().max(1);
        let f = (k as f32 + 1.0) / (n as f32 + 1.0);
        let dx = if self.kind.or_family() {
            self.body_w() * or_curve(f) * if self.kind.xor_family() { 0.88 } else { 1.0 }
        } else {
            0.0
        };
        (self.x + dx, self.y + self.h * f)
    }

    fn body_w(&self) -> f32 {
        if self.kind.inverted() {
            self.w - BUBBLE
        } else {
            self.w
        }
    }
}

/// The short kind tag used inside a component id: one word per symbol kind,
/// never a Debug form a refactor could rename.
fn kind_tag(k: Kind) -> &'static str {
    match k {
        Kind::Input => "in",
        Kind::Output => "out",
        Kind::Const => "const",
        Kind::And => "and",
        Kind::Or => "or",
        Kind::Xor => "xor",
        Kind::Nand => "nand",
        Kind::Nor => "nor",
        Kind::Xnor => "xnor",
        Kind::Not => "not",
        Kind::Buf => "buf",
        Kind::Mux => "mux",
        Kind::Block => "block",
        Kind::Concat => "concat",
        Kind::Slice => "slice",
        Kind::Tap => "tap",
        Kind::Dff => "dff",
        Kind::Dummy => "dummy",
    }
}

/// Stable handles for the drawn components of a schematic — the names a
/// person writes in a `// svboard: gplace <id> <dx> <dy>` comment to pin a
/// flip-flop, mux, or gate somewhere other than where the auto-layout put it.
///
/// The scheme, in the order it tries:
///
/// 1. **A node that names a signal of the module gets `kind:sig`** —
///    `dff:q`, `mux:sel_y`, `in:a`, `out:sum`, `tap:clk`. Signal names are
///    what the source already gives these components, they are unique per
///    signal in a scope, and they survive every relayout, drag of the parent
///    chip, zoom change, or re-elaboration of an edited file that still
///    declares that signal. This covers every flip-flop, mux, output block,
///    input pin, output pin, tap, slice and concat, and every summary box
///    (a box is named by the signal it drives).
/// 2. **A name two nodes share gets an occurrence suffix**: `dff:q#0`,
///    `dff:q#1` — e.g. a register driven from two always blocks. The suffix
///    appears only on names that actually collide, so an id that never
///    collided never renumbers.
/// 3. **An unnamed internal gate gets `kind` plus a suffix when that kind
///    repeats**: `and`, `and#1`. These are the only ids that can shift when
///    the *expression* is edited — the honest limit of the scheme, and the
///    reason the hover text always shows the id, so a comment that stopped
///    matching can be retyped from the board.
///
/// Ids contain no whitespace and no `#`/`:` from signal names (Verilog
/// identifiers cannot), so one id is exactly one comment token.
pub fn node_ids(nodes: &[Node]) -> Vec<String> {
    let mut ids: Vec<String> = nodes
        .iter()
        .map(|n| match n.sig.as_deref().filter(|s| !s.is_empty()) {
            Some(name) => format!("{}:{name}", kind_tag(n.kind)),
            None => kind_tag(n.kind).to_string(),
        })
        .collect();
    let mut counts: HashMap<String, usize> = HashMap::new();
    for id in &ids {
        *counts.entry(id.clone()).or_default() += 1;
    }
    let mut seen: HashMap<String, usize> = HashMap::new();
    for id in &mut ids {
        if counts[id] > 1 {
            let k = seen.entry(id.clone()).or_default();
            *id = format!("{id}#{k}");
            *k += 1;
        }
    }
    ids
}

#[derive(Clone, Debug)]
pub struct Wire {
    pub pts: Vec<(f32, f32)>,
    /// Original driving node (never a dummy), used to color the wire by value.
    pub src: usize,
}

#[derive(Clone, Debug, Default)]
pub struct Net {
    pub nodes: Vec<Node>,
    /// A stable handle per node, same order as `nodes` — see [`node_ids`].
    /// This is what a `// svboard: gplace <id> <dx> <dy>` comment names, and
    /// what the hover text shows so the comment can be written by hand.
    pub ids: Vec<String>,
    pub wires: Vec<Wire>,
    pub dots: Vec<(f32, f32)>,
    pub w: f32,
    pub h: f32,
    /// Unlaid-out original nodes, retained only for summarized schematics.
    detail_nodes: Option<Vec<Node>>,
    /// When this leaf's always-blocks are a recognisable FSM, the bubble/arc
    /// diagram sits beside the gate net so a toggle can switch views without
    /// rebuilding. `None` for ordinary combinational / non-FSM leaves.
    pub fsm: Option<crate::fsm::Fsm>,
}

impl Net {
    /// True when the drawn board is a per-output summary rather than every
    /// gate, i.e. when the full detail is available on click-through.
    pub fn is_summarized(&self) -> bool {
        self.detail_nodes.is_some()
    }

    /// What one summary box stands for: the signal it drives and how much logic
    /// was folded into it. The box only has room for a name, so the rest of the
    /// story — that this one is a bank of registers and that one is arithmetic —
    /// belongs in the hover text.
    pub fn summary_note(&self, node_index: usize) -> Option<String> {
        let target = self.nodes.get(node_index)?.summary_target?;
        let detail = summary_detail(self, node_index)?;
        // the box already carries the name it was built with, in one field or
        // the other depending on how the module was written
        let name = self
            .nodes
            .get(node_index)
            .map(|n| {
                n.sig
                    .clone()
                    .filter(|x| !x.is_empty())
                    .unwrap_or_else(|| n.label.clone())
            })
            .filter(|x| !x.is_empty())
            .unwrap_or_else(|| "?".into());
        let gates = detail.nodes.iter().filter(|n| n.kind.is_gate()).count();
        let regs = detail.nodes.iter().filter(|n| n.kind == Kind::Dff).count();
        let blocks = detail
            .nodes
            .iter()
            .filter(|n| matches!(n.kind, Kind::Block | Kind::Mux | Kind::Concat | Kind::Slice))
            .count();
        let mut parts: Vec<String> = Vec::new();
        if gates > 0 {
            parts.push(format!(
                "{} gate{}",
                gates,
                if gates == 1 { "" } else { "s" }
            ));
        }
        if blocks > 0 {
            parts.push(format!(
                "{} operation{}",
                blocks,
                if blocks == 1 { "" } else { "s" }
            ));
        }
        if regs > 0 {
            parts.push(format!(
                "{} register{}",
                regs,
                if regs == 1 { "" } else { "s" }
            ));
        }
        // a register that is only wired to its clock has nothing in these buckets
        let others = detail
            .nodes
            .iter()
            .filter(|n| {
                matches!(
                    n.kind,
                    Kind::Input | Kind::Const | Kind::Tap | Kind::Dummy | Kind::Output
                )
            })
            .count();
        if parts.is_empty() {
            parts.push(format!(
                "{} term{}",
                others,
                if others == 1 { "" } else { "s" }
            ));
        }
        let _ = target;
        Some(format!(
            "everything that drives {name}: {}. Click to inspect it.",
            parts.join(", ")
        ))
    }
}

/// Everything the builder needs to know about one module instance.
#[derive(Clone, Debug, Default)]
pub struct Source {
    pub assigns: Vec<(Expr, Expr)>,
    pub always: Vec<Always>,
    /// Module-level `initial` statements.  The engine runs them once at time 0,
    /// so the schematic draws them as time-zero drivers of the signals they
    /// write — otherwise a design that boots its memory or registers from an
    /// `initial` block would show a board with no trace of that logic at all.
    pub initials: Vec<Stmt>,
    /// Parameters and constants: drawn as constants instead of input pins.
    pub consts: HashSet<String>,
    pub widths: HashMap<String, usize>,
    /// Parameter values, used to unroll `for` loops.
    pub params: HashMap<String, i128>,
}

impl Source {
    pub fn from_scope(sim: &Sim, sid: usize) -> Source {
        let sc = &sim.scopes[sid];
        let mut always = sc.ffs.clone();
        always.extend(sc.combs.iter().cloned());
        Source {
            assigns: sc
                .assigns
                .iter()
                .map(|(l, r)| (bind_index(l, &sc.params), r.clone()))
                .map(|(l, r)| (l, bind_index(&r, &sc.params)))
                .collect(),
            always,
            initials: sc.initials.clone(),
            params: sc.params.clone(),
            consts: sc.params.keys().chain(sc.consts.keys()).cloned().collect(),
            widths: sc
                .signals
                .iter()
                .map(|(n, &s)| (n.clone(), sim.sigs[s].w))
                .collect(),
        }
    }
}

fn const_int(e: &Expr, p: &HashMap<String, i128>) -> Option<i128> {
    match e {
        Expr::Num(s) => s.parse().ok(),
        Expr::Id(n) => p.get(n).copied(),
        Expr::Bin(op, a, b) => {
            let (x, y) = (const_int(a, p)?, const_int(b, p)?);
            match *op {
                "+" => Some(x + y),
                "-" => Some(x - y),
                "*" => Some(x * y),
                "<<" => Some(x << y.clamp(0, 100)),
                _ => None,
            }
        }
        _ => None,
    }
}

/// The widest mux a folded `case` or `if` ladder is drawn as. Past this the symbol is
/// taller than the sheet it sits on, and the comparators are the honest picture anyway.
const MAX_MUX_ARMS: usize = 16;

/// The number a `case` label, or an `if` comparison against a constant, is asking for: a
/// decimal, a parameter, or a based literal. Unknown digits — which is what a
/// `casez`/`casex` wildcard looks like here — answer `None` on purpose: a wildcard is not an
/// input number, and a mux that pretended it was would select a different input than the
/// source says it does.
fn lit_value(e: &Expr, p: &HashMap<String, i128>) -> Option<i128> {
    if let Some(v) = const_int(e, p) {
        return Some(v);
    }
    let raw = match e {
        Expr::Num(s) => s,
        _ => return None,
    };
    let clean: String = raw
        .chars()
        .filter(|c| *c != '_' && !c.is_whitespace())
        .collect();
    let (_, rest) = clean.split_once('\'')?;
    let rest = rest.trim_start_matches('s'); // `8'shFF` — the sign does not change the digits
    let (radix, digits): (u32, &str) = match rest.chars().next()? {
        'h' | 'H' => (16, &rest[1..]),
        'b' | 'B' => (2, &rest[1..]),
        'd' | 'D' => (10, &rest[1..]),
        'o' | 'O' => (8, &rest[1..]),
        _ => return None,
    };
    if digits.is_empty()
        || digits
            .chars()
            .any(|c| matches!(c, 'x' | 'X' | 'z' | 'Z' | '?'))
    {
        return None;
    }
    let mut v: i128 = 0;
    for c in digits.chars() {
        v = v
            .checked_mul(radix as i128)?
            .checked_add(c.to_digit(radix)? as i128)?;
    }
    Some(v)
}

/// The one assignment a branch does, looking through a single-statement `begin ... end` —
/// because `2'b00: begin y = a; end` and `2'b00: y = a;` are the same piece of hardware.
fn one_assign(s: &Stmt) -> Option<(&Expr, &Expr, bool)> {
    match s {
        Stmt::Assign(l, r, b) => Some((l, r, *b)),
        Stmt::DelayedAssign(l, r, b, _) => Some((l, r, *b)),
        Stmt::Block(_, v) | Stmt::Seq(v) if v.len() == 1 => one_assign(&v[0]),
        _ => None,
    }
}

/// A `case`, or an `if` ladder, that *is* a multiplexer: one select, one lvalue, one value
/// per arm. Synthesis builds exactly one N-way mux for that, which is why drawing a
/// comparator per arm turns four lines of Verilog into a schematic with four comparators,
/// four constants and a chain of two-way picks in it.
struct MuxShape<'a> {
    /// what the arm is chosen by — the mux's select, kept as wide as the source wrote it
    sel: &'a Expr,
    /// input number -> (the label text to write on that pin, the arm's assignment)
    arms: Vec<(i128, String, &'a Stmt)>,
    /// what an input number with no arm of its own drives
    rest: Option<&'a Stmt>,
}

/// One arm of a ternary ladder: the input number it asks for, the label as the source
/// wrote it (which becomes the pin label), and the value it drives.
type TernArm<'e> = (i128, String, &'e Expr);

/// How many input numbers the fold needs. The select's width sets the floor — a 2-bit
/// select has four numbers whether or not the source wrote an arm for every one of them —
/// and a label beyond that raises it. Past a point the fold stops being the clearer
/// picture: a case that uses two of sixteen numbers is a decoder and a mux, and sixteen
/// inputs is a taller symbol than the two arms it is supposed to explain. `None` means
/// "do not fold this one".
fn fold_inputs(width: Option<usize>, max_label: i128, arms: usize) -> Option<usize> {
    let from_labels = ((max_label + 1) as usize).next_power_of_two().max(2);
    let from_width = match width {
        Some(w) if (1..=4).contains(&w) => 1usize << w,
        _ => 2,
    };
    let n = from_labels.max(from_width);
    if n > MAX_MUX_ARMS || n > 2 * arms.max(1) {
        None
    } else {
        Some(n)
    }
}

/// The shared shape check both spellings go through: every branch has to drive the same
/// thing, the same way, or the fold is describing a circuit the source did not write.
fn same_branch(
    lvalue: &mut Option<String>,
    flavor: &mut Option<bool>,
    lhs: &Expr,
    blocking: bool,
) -> bool {
    match lvalue.as_deref() {
        Some(prev) if prev != expr_str(lhs) => false,
        Some(_) => {
            *flavor = Some(flavor.unwrap_or(blocking) && blocking);
            true
        }
        None => {
            *lvalue = Some(expr_str(lhs));
            *flavor = Some(blocking);
            true
        }
    }
}

fn case_shape<'a>(
    expr: &'a Expr,
    items: &'a [(Vec<Expr>, Stmt)],
    default: Option<&'a Stmt>,
    p: &HashMap<String, i128>,
) -> Option<MuxShape<'a>> {
    if items.is_empty() || items.len() > MAX_MUX_ARMS {
        return None;
    }
    let mut arms: Vec<(i128, String, &'a Stmt)> = Vec::new();
    let mut lvalue: Option<String> = None;
    let mut flavor: Option<bool> = None;
    for (labels, body) in items {
        let (lhs, _, blk) = one_assign(body)?;
        if !same_branch(&mut lvalue, &mut flavor, lhs, blk) {
            return None;
        }
        if labels.is_empty() {
            return None;
        }
        for lab in labels {
            let v = lit_value(lab, p)?;
            // a label repeated in two arms means the order of the arms decides, and an input
            // number can only hold one of them
            if v < 0 || v >= MAX_MUX_ARMS as i128 || arms.iter().any(|(x, _, _)| *x == v) {
                return None;
            }
            arms.push((v, short(&expr_str(lab), 8), body));
        }
    }
    if let Some(d) = default {
        let (lhs, _, blk) = one_assign(d)?;
        if !same_branch(&mut lvalue, &mut flavor, lhs, blk) {
            return None;
        }
    }
    Some(mux_shape(expr, arms, default))
}

/// The same shape written `if (sel == 0) … else if (sel == 1) …`. Both spellings get
/// folded, because they are the same circuit and the drawing has to agree with that.
fn ladder_shape<'a>(s: &'a Stmt, p: &HashMap<String, i128>) -> Option<MuxShape<'a>> {
    let mut sel: Option<&'a Expr> = None;
    let mut arms: Vec<(i128, String, &'a Stmt)> = Vec::new();
    let mut lvalue: Option<String> = None;
    let mut flavor: Option<bool> = None;
    let mut rest: Option<&'a Stmt> = None;
    let mut cur = s;
    loop {
        let Stmt::If(c, t, e) = cur else { return None };
        let Expr::Bin(op, a, b) = c else { return None };
        if *op != "==" {
            return None;
        }
        // `sel == 2'b01` and `2'b01 == sel` ask the same question: the select is the half
        // that is not a number, and the number is what belongs on the pin
        let (key, lab, v) = match (lit_value(a, p), lit_value(b, p)) {
            (None, Some(v)) => (a.as_ref(), b.as_ref(), v),
            (Some(v), None) => (b.as_ref(), a.as_ref(), v),
            _ => return None,
        };
        match sel {
            Some(prev) if expr_str(prev) != expr_str(key) => return None,
            Some(_) => {}
            None => sel = Some(key),
        }
        let (lhs, _, blk) = one_assign(t)?;
        if !same_branch(&mut lvalue, &mut flavor, lhs, blk) {
            return None;
        }
        if v < 0 || v >= MAX_MUX_ARMS as i128 || arms.iter().any(|(x, _, _)| *x == v) {
            return None;
        }
        arms.push((v, short(&expr_str(lab), 8), t.as_ref()));
        match e {
            Some(nb) => match nb.as_ref() {
                inner @ Stmt::If(..) => cur = inner,
                other => {
                    let (lhs, _, blk) = one_assign(other)?;
                    if !same_branch(&mut lvalue, &mut flavor, lhs, blk) {
                        return None;
                    }
                    rest = Some(other);
                    break;
                }
            },
            None => break,
        }
    }
    Some(mux_shape(sel?, arms, rest))
}

/// How many inputs the fold needs, and whether the fold is worth it: a case that picks
/// three numbers out of sixteen is a decoder and a mux, and the comparators describe that
/// better than a symbol taller than the logic it explains.
fn mux_shape<'a>(
    sel: &'a Expr,
    arms: Vec<(i128, String, &'a Stmt)>,
    rest: Option<&'a Stmt>,
) -> MuxShape<'a> {
    MuxShape { sel, arms, rest }
}
/// The largest label the arms use, which is what tells the fold whether it needs more
/// numbers than the select's width implies.
fn top_label(arms: &[(i128, String, &Stmt)]) -> i128 {
    arms.iter().map(|(v, _, _)| *v).max().unwrap_or(0)
}

fn cond_holds(e: &Expr, p: &HashMap<String, i128>) -> Option<bool> {
    if let Expr::Bin(op, a, b) = e {
        let (x, y) = (const_int(a, p)?, const_int(b, p)?);
        return match *op {
            "<" => Some(x < y),
            "<=" => Some(x <= y),
            ">" => Some(x > y),
            ">=" => Some(x >= y),
            "!=" => Some(x != y),
            _ => None,
        };
    }
    None
}

fn bind_stmt(s: &Stmt, p: &HashMap<String, i128>) -> Stmt {
    let bx = |x: &Stmt| Box::new(bind_stmt(x, p));
    match s {
        Stmt::Seq(v) => Stmt::Seq(v.iter().map(|x| bind_stmt(x, p)).collect()),
        Stmt::Block(n, v) => Stmt::Block(n.clone(), v.iter().map(|x| bind_stmt(x, p)).collect()),
        Stmt::Assign(l, r, k) => Stmt::Assign(bind_index(l, p), bind_index(r, p), *k),
        Stmt::DelayedAssign(l, r, k, delay) => {
            Stmt::DelayedAssign(bind_index(l, p), bind_index(r, p), *k, bind_index(delay, p))
        }
        Stmt::Delay(delay, body) => Stmt::Delay(bind_index(delay, p), bx(body)),
        Stmt::If(c, t, e) => Stmt::If(bind_index(c, p), bx(t), e.as_ref().map(|x| bx(x))),
        Stmt::Case {
            expr,
            items,
            default,
            kind,
        } => Stmt::Case {
            expr: bind_index(expr, p),
            items: items
                .iter()
                .map(|(l, b)| (l.clone(), bind_stmt(b, p)))
                .collect(),
            default: default.as_ref().map(|x| bx(x)),
            kind: *kind,
        },
        other => other.clone(),
    }
}

/// Replace parameter/genvar identifiers used as array indices with their value,
/// so a generate-loop label reads `filt[0][2]` rather than `filt[0][c]`.
fn bind_index(e: &Expr, params: &HashMap<String, i128>) -> Expr {
    let b = |x: &Expr| Box::new(bind_index(x, params));
    let idx = |x: &Expr| match x {
        Expr::Id(n) => params
            .get(n)
            .map_or_else(|| x.clone(), |v| Expr::Num(v.to_string())),
        _ => bind_index(x, params),
    };
    match e {
        Expr::Index(a, i) => Expr::Index(b(a), Box::new(idx(i))),
        Expr::Field(a, f) => Expr::Field(b(a), f.clone()),
        Expr::Range(a, m, l) => Expr::Range(b(a), b(m), b(l)),
        Expr::Part(a, x, w, d) => Expr::Part(b(a), b(x), b(w), *d),
        Expr::Concat(v) => Expr::Concat(v.iter().map(|x| bind_index(x, params)).collect()),
        Expr::Repeat(n, x) => Expr::Repeat(b(n), b(x)),
        Expr::Unary(o, x) => Expr::Unary(o, b(x)),
        Expr::Bin(o, x, y) => Expr::Bin(o, b(x), b(y)),
        Expr::UnOp(o, x) => Expr::UnOp(*o, b(x)),
        Expr::BinOp(o, x, y) => Expr::BinOp(*o, b(x), b(y)),
        Expr::Ternary(c, t, f) => Expr::Ternary(b(c), b(t), b(f)),
        Expr::Cast(w, v) => Expr::Cast(b(w), b(v)),
        Expr::Call(n, a) => {
            Expr::Call(n.clone(), a.iter().map(|x| bind_index(x, params)).collect())
        }
        Expr::PostOp(o, x) => Expr::PostOp(o, b(x)),
        _ => e.clone(),
    }
}

/// Build the schematic of `scope`, or `None` when it has no logic. `fold` decides whether a
/// `case` or `if` ladder that is one multiplexer gets drawn as one multiplexer. `aspect` is
/// the width/height ratio the drawing aims for: level columns that stack far taller than
/// that get split into several, so a wide module's schematic ends up a near-square grid
/// rather than one enormous column. `0.0` keeps one column per logic level.
pub fn from_scope(sim: &Sim, sid: usize, fold: bool, aspect: f32) -> Option<Net> {
    from_scope_place(sim, sid, fold, aspect, &HashMap::new())
}

/// The production entry: build the schematic for one elaborated scope, honour-
/// ing the `// svboard: gplace` overrides its module declares (id → dx, dy).
pub fn from_scope_place(
    sim: &Sim,
    sid: usize,
    fold: bool,
    aspect: f32,
    place: &HashMap<String, (f32, f32)>,
) -> Option<Net> {
    let mut net = build_place(&Source::from_scope(sim, sid), fold, aspect, place)?;
    bind_signals(&mut net, sim, sid);
    Some(net)
}

/// Resolve each node's signal name to an arena id once, so live readout does
/// not hash names every frame. Safe to call more than once; unknown names stay
/// `None` and fall back to the name map / expression path.
pub fn bind_signals(net: &mut Net, sim: &Sim, sid: usize) {
    let Some(sc) = sim.scopes.get(sid) else {
        return;
    };
    let bind = |n: &mut Node| {
        if n.sig_id.is_some() {
            return;
        }
        if let Some(name) = n.sig.as_ref() {
            n.sig_id = sc.signals.get(name).copied();
        }
    };
    for n in &mut net.nodes {
        bind(n);
    }
    if let Some(detail) = net.detail_nodes.as_mut() {
        for n in detail {
            bind(n);
        }
    }
}

/// The fold-on, aspect-off default, kept for the tests that build a schematic by hand.
/// Production goes through `from_scope`, which takes both from the layout settings.
#[cfg(test)]
pub fn build(src: &Source) -> Option<Net> {
    build_with(src, true, 0.0)
}

#[cfg(test)]
pub fn build_with(src: &Source, fold: bool, aspect: f32) -> Option<Net> {
    build_place(src, fold, aspect, &HashMap::new())
}

/// `place` pins individual components by id (see [`node_ids`]) before the
/// wires are routed — the schematic half of the `// svboard: place` story.
/// Production enters through [`from_scope_place`]; this is the Source-level
/// door the tests and any by-name builder use.
pub fn build_place(
    src: &Source,
    fold: bool,
    aspect: f32,
    place: &HashMap<String, (f32, f32)>,
) -> Option<Net> {
    if src.assigns.is_empty() && src.always.is_empty() && src.initials.is_empty() {
        return None;
    }
    let mut b = Builder {
        src,
        nodes: Vec::new(),
        terms: HashMap::new(),
        defs: HashMap::new(),
        w: Writes::default(),
        at_zero: false,
        fold,
    };
    for (lhs, rhs) in &src.assigns {
        let v = b.expr(rhs, &Env0::default());
        let name = base_name(lhs);
        let whole = matches!(lhs, Expr::Id(_));
        b.output(name.as_deref().unwrap_or("?"), &expr_str(lhs), v, whole);
    }
    for a in &src.always {
        if a.kind == "ff" {
            b.flip_flop(a);
        } else {
            b.comb(a);
        }
    }
    for s in &src.initials {
        b.initial(s);
    }
    let nodes = b.finish();
    if nodes.is_empty() {
        return None;
    }
    let fsm = crate::fsm::detect(src);
    let mut net = if nodes.len() > MAX_NODES {
        let mut net = layout_place(summarize(&nodes, &src.widths), aspect, place);
        net.detail_nodes = Some(nodes);
        net
    } else {
        layout_place(nodes, aspect, place)
    };
    net.fsm = fsm;
    Some(net)
}

/// Summarize each driven signal as one block connected to its source signals.
/// This retains all outputs and their dependencies without laying out a large
/// number of intermediate gates and routing waypoints.
fn summarize(nodes: &[Node], widths: &HashMap<String, usize>) -> Vec<Node> {
    let mut result = Vec::new();
    let mut terminals: HashMap<String, usize> = HashMap::new();
    let mut visited = vec![false; nodes.len()];
    for (output_id, output) in nodes
        .iter()
        .enumerate()
        .filter(|(_, n)| n.kind == Kind::Output)
    {
        visited.fill(false);
        let mut stack = output.ins.clone();
        let mut inputs = Vec::new();
        let is_register = stack.iter().any(|&i| nodes[i].kind == Kind::Dff);
        while let Some(i) = stack.pop() {
            if std::mem::replace(&mut visited[i], true) {
                continue;
            }
            let n = &nodes[i];
            if matches!(n.kind, Kind::Input | Kind::Const)
                || (n.sig.is_some() && n.sig != output.sig)
            {
                inputs.push(i);
            } else {
                stack.extend(n.ins.iter().copied());
            }
        }
        inputs.sort_unstable();
        let mut ins = Vec::new();
        for i in inputs {
            let n = &nodes[i];
            let key = if n.kind == Kind::Const {
                format!("const:{:?}", n.expr)
            } else {
                format!("signal:{}", n.sig.as_deref().unwrap_or(&n.label))
            };
            let id = *terminals.entry(key).or_insert_with(|| {
                let id = result.len();
                if matches!(n.kind, Kind::Input | Kind::Const) {
                    result.push(n.clone());
                } else {
                    let mut terminal =
                        Node::new(Kind::Input, n.sig.as_deref().unwrap_or(&n.label), vec![]);
                    terminal.sig = n.sig.clone();
                    terminal.sig_id = n.sig_id;
                    terminal.bits = n
                        .sig
                        .as_ref()
                        .and_then(|name| widths.get(name))
                        .copied()
                        .unwrap_or(n.bits);
                    result.push(terminal);
                }
                id
            });
            if !ins.contains(&id) {
                ins.push(id);
            }
        }
        // A box called "logic summary" says nothing about *which* box it is; the
        // signal it drives does. The register/logic difference moves to the hover
        // text (`summary_note`), where there is room to say it in words.
        let name = output
            .sig
            .clone()
            .filter(|x| !x.is_empty())
            .or_else(|| (!output.label.is_empty()).then(|| output.label.clone()))
            .unwrap_or(if is_register { "register" } else { "logic" }.to_string());
        let mut block = Node::new(Kind::Block, short(&name, 15), ins);
        block.sig = output.sig.clone();
        block.sig_id = output.sig_id;
        block.bits = output.bits;
        block.summary_target = Some(output_id);
        let block_id = result.len();
        result.push(block);
        let mut out = output.clone();
        out.ins = vec![block_id];
        result.push(out);
    }
    result
}

/// Lay out the selected output's original logic, stopping at named signals
/// just as the corresponding summary does.
pub fn summary_detail(net: &Net, node_index: usize) -> Option<Net> {
    let nodes = net.detail_nodes.as_ref()?;
    let target = net.nodes.get(node_index)?.summary_target?;
    let output = nodes.get(target)?;
    let mut keep = vec![false; nodes.len()];
    let mut boundary = vec![false; nodes.len()];
    let mut stack = vec![target];
    while let Some(i) = stack.pop() {
        if std::mem::replace(&mut keep[i], true) {
            continue;
        }
        let n = &nodes[i];
        if i != target
            && n.sig.is_some()
            && n.sig != output.sig
            && !matches!(n.kind, Kind::Input | Kind::Const)
        {
            boundary[i] = true;
        } else {
            stack.extend(n.ins.iter().copied());
        }
    }
    let mut remap = vec![usize::MAX; nodes.len()];
    let mut detail = Vec::new();
    for (i, n) in nodes.iter().enumerate() {
        if !keep[i] {
            continue;
        }
        remap[i] = detail.len();
        if boundary[i] {
            let mut input = Node::new(Kind::Input, n.sig.as_deref().unwrap_or(&n.label), vec![]);
            input.sig = n.sig.clone();
            input.sig_id = n.sig_id;
            input.bits = net
                .nodes
                .iter()
                .find(|term| term.kind == Kind::Input && term.sig == n.sig)
                .map_or(n.bits, |term| term.bits);
            detail.push(input);
        } else {
            detail.push(n.clone());
        }
    }
    for n in &mut detail {
        for i in &mut n.ins {
            *i = remap[*i];
        }
    }
    // The Logic detail window is its own scrollable canvas and the reader opens it to
    // follow one signal's chain, so it keeps the plain one-column-per-level flow.
    Some(layout(detail, 0.0))
}

// ------------------------------------------------------------------ builder

#[derive(Clone, Default)]
struct Env0 {
    vals: HashMap<String, usize>,
    order: Vec<String>,
}

impl Env0 {
    fn set(&mut self, name: &str, v: usize) {
        if !self.vals.contains_key(name) {
            self.order.push(name.to_string());
        }
        self.vals.insert(name.to_string(), v);
    }
}

/// Writes that a per-process `Env0` name -> value map cannot represent: an
/// lvalue concatenation drives several ranges of the same signal, and an
/// indexed assignment drives one element of a memory through an address.
/// Both are recorded here and emitted by the process handler, which knows
/// whether it is combinational or clocked.
#[derive(Default)]
struct Writes {
    /// (base signal, piece label such as `[7:4]`, value node) in source order.
    concat: Vec<(String, String, usize)>,
    /// (base memory, index text, address node, value node).
    store: Vec<(String, String, usize, usize)>,
}

struct Builder<'a> {
    src: &'a Source,
    nodes: Vec<Node>,
    terms: HashMap<String, usize>,
    defs: HashMap<String, usize>,
    w: Writes,
    /// True while an `initial` block is being drawn: its writes happen once at
    /// time 0, which is not the same thing as a combinational or clocked write,
    /// and the schematic must not blur the two.
    at_zero: bool,
    /// Fold a `case` / `if` ladder that is one multiplexer into one multiplexer.
    fold: bool,
}

/// The `[m:l]`, `[i]` or `.f` suffix an lvalue piece selects; empty when the
/// piece is a whole name.
fn piece_suffix(e: &Expr) -> String {
    match e {
        Expr::Id(_) => String::new(),
        Expr::Index(a, i) => format!("{}[{}]", piece_suffix(a), expr_str(i)),
        Expr::Range(a, m, l) => format!("{}[{}:{}]", piece_suffix(a), expr_str(m), expr_str(l)),
        Expr::Part(a, b, w, d) => format!(
            "{}[{}{}{}]",
            piece_suffix(a),
            expr_str(b),
            if *d { "-:" } else { "+:" },
            expr_str(w)
        ),
        Expr::Field(a, f) => format!("{}.{f}", piece_suffix(a)),
        _ => expr_str(e),
    }
}

/// Root identifier of an l-value such as `a[3:0]` or `s.f`.
fn base_name(e: &Expr) -> Option<String> {
    match e {
        Expr::Id(n) => Some(n.clone()),
        Expr::Index(a, _) | Expr::Range(a, _, _) | Expr::Part(a, _, _, _) | Expr::Field(a, _) => {
            base_name(a)
        }
        _ => None,
    }
}

/// Compact source-like text of an expression, used for pin and block labels.
pub fn expr_str(e: &Expr) -> String {
    match e {
        Expr::Unconnected => String::new(),
        Expr::Num(s) => s.clone(),
        Expr::Str(s) => format!("\"{s}\""),
        Expr::SizedNum(w, d) => format!("{w}'{d}"),
        Expr::Id(n) => n.clone(),
        Expr::Scoped(v) => v.join("::"),
        Expr::Field(a, f) => format!("{}.{f}", expr_str(a)),
        Expr::Index(a, i) => format!("{}[{}]", expr_str(a), expr_str(i)),
        Expr::Range(a, m, l) => format!("{}[{}:{}]", expr_str(a), expr_str(m), expr_str(l)),
        Expr::Part(a, b, w, d) => format!(
            "{}[{}{}{}]",
            expr_str(a),
            expr_str(b),
            if *d { "-:" } else { "+:" },
            expr_str(w)
        ),
        Expr::Concat(v) => format!(
            "{{{}}}",
            v.iter().map(expr_str).collect::<Vec<_>>().join(",")
        ),
        Expr::Repeat(n, x) => format!("{{{}{{{}}}}}", expr_str(n), expr_str(x)),
        Expr::Unary(op, x) => format!("{op}{}", expr_str(x)),
        Expr::Bin(op, a, b) => format!("({} {op} {})", expr_str(a), expr_str(b)),
        Expr::UnOp(op, x) => format!("{}{}", op.as_str(), expr_str(x)),
        Expr::BinOp(op, a, b) => format!("({} {} {})", expr_str(a), op.as_str(), expr_str(b)),
        Expr::Ternary(c, t, f) => format!("{}?{}:{}", expr_str(c), expr_str(t), expr_str(f)),
        Expr::Cast(_, v) => expr_str(v),
        Expr::Call(n, _) => format!("{n}()"),
        Expr::PostOp(op, x) => format!("{}{op}", expr_str(x)),
        // Runtime-only forms: treat like the constants / ids they stand for.
        Expr::Lit(v) => format!("{}'h{:X}", v.width(), v.as_u64()),
        Expr::Sig(id) => format!("sig{id}"),
    }
}

fn short(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        format!(
            "{}…",
            s.chars().take(max.saturating_sub(1)).collect::<String>()
        )
    }
}

fn gate_for(op: &str) -> Option<Kind> {
    Some(match op {
        "&" | "&&" => Kind::And,
        "|" | "||" => Kind::Or,
        "^" => Kind::Xor,
        "~^" | "^~" => Kind::Xnor,
        "~&" => Kind::Nand,
        "~|" => Kind::Nor,
        _ => return None,
    })
}

fn negate(k: Kind) -> Option<Kind> {
    Some(match k {
        Kind::And => Kind::Nand,
        Kind::Or => Kind::Nor,
        Kind::Xor => Kind::Xnor,
        _ => return None,
    })
}

impl Builder<'_> {
    fn add(&mut self, mut n: Node, expr: Option<&Expr>) -> usize {
        n.expr = expr.cloned();
        self.nodes.push(n);
        self.nodes.len() - 1
    }

    fn term(&mut self, name: &str) -> usize {
        if let Some(&i) = self.terms.get(name) {
            return i;
        }
        let bits = self.src.widths.get(name).copied().unwrap_or(1);
        let label = if bits > 1 {
            format!("{name}[{}:0]", bits - 1)
        } else {
            name.to_string()
        };
        let mut n = Node::new(Kind::Input, label, vec![]);
        n.sig = Some(name.to_string());
        n.bits = bits;
        let i = self.add(n, None);
        self.terms.insert(name.to_string(), i);
        i
    }

    fn constant(&mut self, label: &str, e: &Expr) -> usize {
        self.add(Node::new(Kind::Const, short(label, 14), vec![]), Some(e))
    }

    fn flatten<'e>(op: &str, e: &'e Expr, out: &mut Vec<&'e Expr>) {
        match e {
            Expr::Bin(o, a, b) if *o == op => {
                Self::flatten(op, a, out);
                Self::flatten(op, b, out);
            }
            Expr::BinOp(o, a, b) if o.as_str() == op => {
                Self::flatten(op, a, out);
                Self::flatten(op, b, out);
            }
            _ => out.push(e),
        }
    }

    fn expr(&mut self, e: &Expr, env: &Env0) -> usize {
        match e {
            Expr::Unconnected => self.term("<unconnected>"),
            Expr::Num(s) => self.constant(s, e),
            Expr::SizedNum(..) | Expr::Scoped(_) => self.constant(&expr_str(e), e),
            // A string has no place in a two-state gate graph: it is not a value the
            // logic view can draw, so it stays an open terminal rather than a made-up
            // constant.
            Expr::Str(_) => self.term("<string>"),
            Expr::Id(n) => {
                if let Some(&i) = env.vals.get(n) {
                    i
                } else if self.src.consts.contains(n) {
                    self.constant(n, e)
                } else {
                    self.term(n)
                }
            }
            Expr::Unary(op, x) => self.unary(op, x, e, env),
            Expr::UnOp(op, x) => self.unary(op.as_str(), x, e, env),
            Expr::Bin(op, a, b) => {
                if let Some(kind) = gate_for(op) {
                    let mut leaves = Vec::new();
                    Self::flatten(op, a, &mut leaves);
                    Self::flatten(op, b, &mut leaves);
                    let ins: Vec<usize> = leaves.iter().map(|l| self.expr(l, env)).collect();
                    self.add(Node::new(kind, "", ins), Some(e))
                } else {
                    let ins = vec![self.expr(a, env), self.expr(b, env)];
                    self.add(Node::new(Kind::Block, *op, ins), Some(e))
                }
            }
            Expr::BinOp(op, a, b) => {
                let s = op.as_str();
                if let Some(kind) = gate_for(s) {
                    let mut leaves = Vec::new();
                    Self::flatten(s, a, &mut leaves);
                    Self::flatten(s, b, &mut leaves);
                    let ins: Vec<usize> = leaves.iter().map(|l| self.expr(l, env)).collect();
                    self.add(Node::new(kind, "", ins), Some(e))
                } else {
                    let ins = vec![self.expr(a, env), self.expr(b, env)];
                    self.add(Node::new(Kind::Block, s, ins), Some(e))
                }
            }
            Expr::Ternary(c, t, f) => {
                // A ladder of `sel == k ? v :` arms is one multiplexer, not a
                // chain of two-way picks with a comparator apiece; a lone
                // ternary, or a chain whose arms are not equalities against one
                // select, still draws the way the source spells it.
                if self.fold
                    && let Some(m) = self.tern_mux(e, env)
                {
                    return m;
                }
                let f0 = self.expr(f, env);
                let t0 = self.expr(t, env);
                let c0 = self.expr(c, env);
                let s = self.pred(c0);
                let ins = vec![f0, t0, s];
                let mut n = Node::new(Kind::Mux, "", ins);
                n.pin_labels = vec!["0".into(), "1".into(), "S".into()];
                self.add(n, Some(e))
            }
            Expr::Index(a, i) => self.tap(a, format!("[{}]", expr_str(i)), e, env),
            Expr::Range(a, m, l) => {
                self.slice(a, format!("[{}:{}]", expr_str(m), expr_str(l)), e, env)
            }
            Expr::Part(a, b, w, d) => {
                let op = if *d { "-:" } else { "+:" };
                self.slice(a, format!("[{}{op}{}]", expr_str(b), expr_str(w)), e, env)
            }
            Expr::Field(a, f) => self.tap(a, format!(".{f}"), e, env),
            Expr::Concat(v) if v.len() == 1 => self.expr(&v[0], env),
            Expr::Concat(v) => {
                let ins: Vec<usize> = v.iter().map(|x| self.expr(x, env)).collect();
                let mut n = Node::new(Kind::Concat, String::new(), ins);
                // The funnel says *join*; the pins say *which bits go where*.
                // With every part's width written down, each pin names the
                // output range it carries, MSB first like the source spells it;
                // a part of unknown width gets its spelling instead of a
                // guessed range, so no pin ever lies about the bus.
                let widths: Vec<Option<usize>> = v.iter().map(|x| self.static_width(x)).collect();
                if let Some(total) = widths
                    .iter()
                    .copied()
                    .collect::<Option<Vec<usize>>>()
                    .map(|ws| ws.iter().sum())
                    .filter(|&t| t > 0)
                {
                    let mut top = total;
                    n.pin_labels = widths
                        .iter()
                        .map(|w| {
                            let w = w.unwrap();
                            let hi = top - 1;
                            top -= w;
                            let lo = top;
                            if lo == hi {
                                format!("[{hi}]")
                            } else {
                                format!("[{hi}:{lo}]")
                            }
                        })
                        .collect();
                    n.bits = total;
                } else {
                    n.pin_labels = v.iter().map(|x| short(&expr_str(x), 12)).collect();
                }
                self.add(n, Some(e))
            }
            Expr::Repeat(n, x) => {
                let i = self.expr(x, env);
                // Replication is a value concatenated with itself: the same
                // funnel, one input, and the copy count inside the symbol.
                let mut node = Node::new(Kind::Concat, String::new(), vec![i]);
                match (const_usize(n), self.static_width(x)) {
                    (Some(c), Some(w)) if c > 0 => {
                        node.label = format!("×{c}");
                        node.pin_labels = vec![format!("[{}:0]", c * w - 1)];
                        node.bits = c * w;
                    }
                    (Some(c), None) => {
                        node.label = format!("×{c}");
                        node.pin_labels = vec![short(&expr_str(x), 12)];
                    }
                    _ => {
                        node.label = short(&format!("×{}", expr_str(n)), 9);
                        node.pin_labels = vec![short(&expr_str(x), 12)];
                    }
                }
                self.add(node, Some(e))
            }
            Expr::Cast(_, v) => self.expr(v, env),
            Expr::Call(n, args)
                if matches!(n.as_str(), "$signed" | "$unsigned") && args.len() == 1 =>
            {
                self.expr(&args[0], env)
            }
            Expr::Call(n, args) => {
                let ins: Vec<usize> = args.iter().take(6).map(|x| self.expr(x, env)).collect();
                self.add(
                    Node::new(Kind::Block, short(&format!("{n}()"), 10), ins),
                    Some(e),
                )
            }
            Expr::PostOp(op, x) => {
                let i = self.expr(x, env);
                self.add(Node::new(Kind::Block, *op, vec![i]), Some(e))
            }
            // Runtime-only forms never appear in the trees gates draws from.
            Expr::Lit(_) => self.constant(&expr_str(e), e),
            Expr::Sig(id) => self.term(&format!("sig{id}")),
        }
    }

    fn tap(&mut self, base: &Expr, label: String, whole: &Expr, env: &Env0) -> usize {
        let i = self.expr(base, env);
        self.add(
            Node::new(Kind::Tap, short(&label, 12), vec![i]),
            Some(whole),
        )
    }

    /// A bit slice keeps its whole window label — `[base[7]+3:4]` is long but
    /// it is what the source says, and `[base[7]…` names nothing. The bit
    /// count lands on `bits` when the window is a constant, which is what
    /// puts the standard width tick on the output wire.
    fn slice(&mut self, base: &Expr, label: String, whole: &Expr, env: &Env0) -> usize {
        let i = self.expr(base, env);
        let mut n = Node::new(Kind::Slice, label, vec![i]);
        if let Some(w) = self.static_width(whole) {
            n.bits = w;
        }
        self.add(n, Some(whole))
    }

    /// The bit width of an expression fragment *when the source writes it
    /// down*: a named signal with a declared range, a sized literal, a join or
    /// slice of such parts. Anything context-determined (`a + b`, an unsized
    /// `3`) is `None` — a label built on a guessed width is a wrong label.
    fn static_width(&self, e: &Expr) -> Option<usize> {
        let w = match e {
            Expr::Id(name) => *self.src.widths.get(name)?,
            Expr::SizedNum(w, _) => *w,
            // The front end often keeps a sized literal as its spelling, and
            // the width is written right there in front of the tick. An
            // unsized `3` has no width written down — only a `'`-sized form
            // counts, or a bare number would invent its own.
            Expr::Num(s) => s.split_once('\'')?.0.replace('_', "").parse().ok()?,
            Expr::Str(s) => 8 * s.chars().count(),
            Expr::Concat(v) => v
                .iter()
                .map(|x| self.static_width(x))
                .sum::<Option<usize>>()?,
            Expr::Repeat(n, x) => const_usize(n)? * self.static_width(x)?,
            Expr::Range(_, m, l) => {
                let (a, b) = (const_usize(m)?, const_usize(l)?);
                a.max(b) - a.min(b) + 1
            }
            Expr::Part(_, _, w, _) => const_usize(w)?,
            Expr::Unary(op, x) => self.unary_width(op, x)?,
            Expr::UnOp(op, x) => self.unary_width(op.as_str(), x)?,
            _ => return None,
        };
        (w > 0).then_some(w)
    }

    /// Width of a unary: a reduction or logical operator answers one bit from
    /// any bus; bitwise `~` keeps its operand's width.
    fn unary_width(&self, op: &str, x: &Expr) -> Option<usize> {
        match op {
            "!" | "&" | "|" | "^" | "~&" | "~|" | "~^" => Some(1),
            "~" => self.static_width(x),
            _ => None,
        }
    }

    fn unary(&mut self, op: &str, x: &Expr, whole: &Expr, env: &Env0) -> usize {
        let inner = self.expr(x, env);
        match op {
            "~" | "!" => {
                // fuse with a freshly built gate: ~(a & b) is a NAND
                if let (true, Some(k)) =
                    (matches!(x, Expr::Bin(..)), negate(self.nodes[inner].kind))
                {
                    self.nodes[inner].kind = k;
                    self.nodes[inner].expr = Some(whole.clone());
                    return inner;
                }
                self.add(Node::new(Kind::Not, "", vec![inner]), Some(whole))
            }
            "+" => inner,
            "-" => self.add(Node::new(Kind::Block, "-", vec![inner]), Some(whole)),
            _ => match gate_for(op) {
                // reduction operator: a gate over the whole bus
                Some(k) => self.add(Node::new(k, op, vec![inner]), Some(whole)),
                None => self.add(Node::new(Kind::Block, op, vec![inner]), Some(whole)),
            },
        }
    }

    fn output(&mut self, name: &str, label: &str, v: usize, whole: bool) {
        if whole {
            self.defs.entry(name.to_string()).or_insert(v);
            if self.nodes[v].sig.is_none()
                && !matches!(self.nodes[v].kind, Kind::Input | Kind::Const)
            {
                self.nodes[v].sig = Some(name.to_string());
            }
        }
        let bits = self.src.widths.get(name).copied().unwrap_or(1);
        let mut o = Node::new(Kind::Output, short(label, 22), vec![v]);
        o.bits = bits;
        o.sig = Some(name.to_string());
        self.add(o, None);
    }

    fn hold(&mut self, base: &Env0, name: &str) -> usize {
        match base.vals.get(name) {
            Some(&v) => v,
            None => self.term(name),
        }
    }

    /// Merge the environments of several branches into `base` using muxes.
    fn merge(&mut self, base: &mut Env0, branches: Vec<(String, Env0)>, sel: usize) {
        let mut names: Vec<String> = Vec::new();
        for (_, env) in &branches {
            for n in &env.order {
                if !names.contains(n) {
                    names.push(n.clone());
                }
            }
        }
        for name in names {
            let vals: Vec<usize> = branches
                .iter()
                .map(|(_, env)| match env.vals.get(&name) {
                    Some(&v) => v,
                    None => self.hold(base, &name),
                })
                .collect();
            if vals.iter().all(|&v| v == vals[0]) {
                base.set(&name, vals[0]);
                continue;
            }
            let mut ins = vals;
            ins.push(sel);
            let mut labels: Vec<String> = branches.iter().map(|(l, _)| l.clone()).collect();
            labels.push("S".into());
            let mut mux = Node::new(Kind::Mux, "", ins);
            mux.pin_labels = labels;
            let m = self.add(mux, None);
            base.set(&name, m);
        }
    }

    /// Flatten a (possibly nested) lvalue concatenation left to right, which is
    /// the order the engine scatters the value in.
    fn piece_list<'e>(e: &'e Expr, out: &mut Vec<&'e Expr>) {
        match e {
            Expr::Concat(v) => v.iter().for_each(|x| Self::piece_list(x, out)),
            _ => out.push(e),
        }
    }

    /// The engine treats every bit of a multi-bit condition as significant
    /// (true when any bit is set), so a wide condition is drawn with the same
    /// reduction it simulates instead of as if it were a 1-bit select.
    /// One arm of a `case`, and everything after it, merged under that arm's condition --
    /// the shape a `case` has when it is read: try this arm, otherwise try the next.
    /// One multiplexer for a `case`, or for an `if` ladder that says the same thing: each
    /// arm's value on the input its label numbers, the case expression itself on the select,
    /// and every number with no arm of its own on the default. That is the circuit synthesis
    /// builds for those four lines of Verilog, and it is what the reader should be shown —
    /// not a comparator, a constant and a two-way pick per arm, which they then have to
    /// reassemble in their head to find the one four-input pick underneath.
    /// The width of a select written as a plain name. Anything more complicated — a slice,
    /// a concatenation, an expression — has no width to look up here, and the fold then
    /// sizes itself from the labels alone.
    fn sel_width(&self, e: &Expr) -> Option<usize> {
        match e {
            Expr::Id(n) => self.src.widths.get(n).copied(),
            _ => None,
        }
    }

    /// One arm of a ternary ladder: `(sel == k) ? v : ...`, read as the equality it is.
    /// Answers the select, the number it is asked for, and the label as the source wrote
    /// it. Anything else — a plain condition, a `casez`-style wildcard, an unknown
    /// parameter — is not an input number, and a mux that pretended it was would select
    /// something other than what the source says.
    fn eq_arm<'e>(
        c: &'e Expr,
        p: &std::collections::HashMap<String, i128>,
    ) -> Option<(&'e Expr, i128, String)> {
        let (a, b) = match c {
            Expr::Bin(op, a, b) if *op == "==" => (a.as_ref(), b.as_ref()),
            Expr::BinOp(op, a, b) if op.as_str() == "==" => (a.as_ref(), b.as_ref()),
            _ => return None,
        };
        if let Some(v) = lit_value(b, p) {
            Some((a, v, expr_str(b)))
        } else if let Some(v) = lit_value(a, p) {
            Some((b, v, expr_str(a)))
        } else {
            None
        }
    }

    /// The `assign` form of the case ladder: a chain of nested ternaries, each arm an
    /// equality of the same select against a number. Synthesis maps that to one N-way
    /// mux just like a `case` — which is why drawing a comparator and a two-way pick per
    /// arm makes the reader reassemble the select out of the chain. The walk stops at the
    /// first arm that is not a fresh number against the same select; whatever remains —
    /// a plain else value or the rest of the chain — is the default, so a ladder that
    /// only partly matches still draws its matched part as one mux.
    fn tern_ladder<'e>(&self, e: &'e Expr) -> Option<(&'e Expr, Vec<TernArm<'e>>, &'e Expr)> {
        let Expr::Ternary(c, t, f) = e else {
            return None;
        };
        let (sel, v, lab) = Self::eq_arm(c, &self.src.params)?;
        if v < 0 || v >= MAX_MUX_ARMS as i128 {
            return None;
        }
        let mut arms: Vec<TernArm> = vec![(v, lab, t)];
        let mut rest: &Expr = f;
        while let Expr::Ternary(c, t, f) = rest {
            let Some((s2, v2, lab2)) = Self::eq_arm(c, &self.src.params) else {
                break;
            };
            if v2 < 0
                || v2 >= MAX_MUX_ARMS as i128
                || expr_str(s2) != expr_str(sel)
                || arms.iter().any(|(x, _, _)| *x == v2)
            {
                break;
            }
            arms.push((v2, lab2, t));
            rest = f;
        }
        if arms.len() < 2 {
            return None;
        }
        Some((sel, arms, rest))
    }

    /// One N-way mux for a ternary ladder, under the same sizing rules as a folded
    /// `case`: the select's width sets the floor, a label raises it, and past a point
    /// the comparators are the clearer picture again.
    fn tern_mux(&mut self, e: &Expr, env: &Env0) -> Option<usize> {
        let (sel_e, arms, rest_e) = self.tern_ladder(e)?;
        let max_label = arms.iter().map(|(v, _, _)| *v).max()?;
        let inputs = fold_inputs(self.sel_width(sel_e), max_label, arms.len())?;
        // One node shared by every number with no arm of its own — that is what the
        // chain's else value means when the select lands off the labels.
        let rest = self.expr(rest_e, env);
        let sel = self.expr(sel_e, env);
        let mut ins = Vec::new();
        let mut labels = Vec::new();
        for i in 0..inputs as i128 {
            match arms.iter().find(|(v, _, _)| *v == i) {
                Some((_, text, body)) => {
                    ins.push(self.expr(body, env));
                    labels.push(text.clone());
                }
                None => {
                    ins.push(rest);
                    labels.push("-".into());
                }
            }
        }
        ins.push(sel);
        labels.push("S".into());
        let mut n = Node::new(Kind::Mux, "", ins);
        n.pin_labels = labels;
        Some(self.add(n, Some(e)))
    }

    fn mux_case(&mut self, base: &mut Env0, sh: &MuxShape, inputs: usize) {
        let sel = self.expr(sh.sel, base);
        let mut rest: Option<Env0> = None;
        let mut branches: Vec<(String, Env0)> = Vec::new();
        for i in 0..inputs {
            match sh.arms.iter().find(|(v, _, _)| *v == i as i128) {
                Some((_, text, body)) => {
                    let mut e = base.clone();
                    self.stmt(body, &mut e);
                    branches.push((text.clone(), e));
                }
                None => {
                    // One env shared by every number that has no arm: it leaves the signal
                    // alone, which is what an incomplete `case` means in hardware — a latch
                    // holding whatever it had.
                    if rest.is_none() {
                        let mut e = base.clone();
                        if let Some(d) = sh.rest {
                            self.stmt(d, &mut e);
                        }
                        rest = Some(e);
                    }
                    branches.push(("-".into(), rest.clone().unwrap()));
                }
            }
        }
        self.merge(base, branches, sel);
    }

    /// The fallback drawing when a `case` will not fold — wildcards, labels that are not
    /// plain numbers, arms that do more than one assignment, or labels sparse enough that
    /// the mux would need a decoder in front of it. Then the honest picture is the one the
    /// source spells: the arm that fires is the arm whose labels equal the case expression,
    /// tried in order. (Wildcards are not kept by the parser: `casez`/`casex` reach here as
    /// a plain `case`, and a `4'b1z01` label is drawn as an ordinary equality.)
    fn case_chain(
        &mut self,
        base: &mut Env0,
        sel_expr: usize,
        arms: &[(&Vec<Expr>, &Stmt)],
        default: Option<&Stmt>,
        kind: CaseKind,
    ) {
        let Some((labels, body)) = arms.first() else {
            if let Some(d) = default {
                self.stmt(d, base);
            }
            return;
        };
        let mut taken = base.clone();
        self.stmt(body, &mut taken);
        let mut next = base.clone();
        self.case_chain(&mut next, sel_expr, &arms[1..], default, kind);
        let sel = self.arm_matches(sel_expr, labels, kind, base);
        let mut label = labels
            .first()
            .map(|e| short(&expr_str(e), 6))
            .unwrap_or_else(|| "-".into());
        if labels.len() > 1 {
            label.push('…');
        }
        self.merge(base, vec![("0".into(), next), (label, taken)], sel);
    }

    /// The condition under which an arm fires: the case expression equal to one of the
    /// arm's labels. An arm written `2'b00, 2'b10:` is the OR of those two comparisons.
    ///
    /// A label with don't-cares in it is not an equality — synthesis builds a mask instead — so
    /// it is drawn that way: the select and the label are both OR-ed with a mask that is 1 where
    /// the design wrote `x`, `z` or `?`, which makes those bit pairs agree by construction and
    /// leaves the rest to be compared.
    fn arm_matches(
        &mut self,
        sel_expr: usize,
        labels: &[Expr],
        kind: CaseKind,
        env: &Env0,
    ) -> usize {
        let mut acc: Option<usize> = None;
        for lab in labels {
            let eq = match Self::wild_label(lab, kind) {
                Some((label, mask, width)) => {
                    let mask_node = self.constant(&mask, &Expr::Num(mask.clone()));
                    let mut covered = Node::new(Kind::Or, "|", vec![sel_expr, mask_node]);
                    covered.bits = width;
                    let covered = self.add(covered, None);
                    let rhs = self.constant(&label, &Expr::Num(label.clone()));
                    self.add(Node::new(Kind::Block, "==", vec![covered, rhs]), None)
                }
                None => {
                    let rhs = self.expr(lab, env);
                    self.add(Node::new(Kind::Block, "==", vec![sel_expr, rhs]), None)
                }
            };
            acc = Some(match acc {
                None => eq,
                Some(prev) => {
                    let mut or = Node::new(Kind::Or, "|", vec![prev, eq]);
                    or.bits = 1;
                    self.add(or, None)
                }
            });
        }
        // an arm with no label to test can never be chosen: give it a constant false so it
        // stays in the drawing rather than silently claiming everything
        acc.unwrap_or_else(|| self.constant("1'b0", &Expr::Num("0".into())))
    }

    /// A case label written with don't-cares, turned into the two binary constants a masked
    /// comparator needs: the label with its wildcard bits set, and a mask that is 1 exactly
    /// where the design wrote `x`, `z` or `?`. `None` means the label has no wildcards (or is
    /// not a based literal at all), and the ordinary equality is drawn.
    ///
    /// Only `casez`, `casex` and `case … inside` ask for this: a plain `case` label's `x` is a
    /// bit to compare, not a hole to ignore.
    fn wild_label(e: &Expr, kind: CaseKind) -> Option<(String, String, usize)> {
        if kind == CaseKind::Plain {
            return None;
        }
        let raw = match e {
            Expr::Num(s) => s.clone(),
            Expr::SizedNum(w, d) => format!("{w}'{d}"),
            _ => return None,
        };
        let clean: String = raw
            .chars()
            .filter(|c| *c != '_' && !c.is_whitespace())
            .collect();
        let (declared, rest) = match clean.split_once('\'') {
            Some((w, r)) => (w.parse::<usize>().ok(), r),
            None => (None, clean.as_str()),
        };
        let rest = rest.trim_start_matches('s');
        let (radix, per) = match rest.chars().next()? {
            'b' | 'B' => (2u32, 1usize),
            'o' | 'O' => (8, 3),
            'h' | 'H' => (16, 4),
            _ => return None,
        };
        let digits = &rest[1..];
        if digits.is_empty() {
            return None;
        }
        // Which digits of a label mean "don't care" is a property of the keyword: `?` and `z`
        // always do, `x` only for `casex` and `inside`.
        let cares = |c: char| -> bool {
            matches!(c, '?' | 'z' | 'Z')
                || (matches!(kind, CaseKind::X | CaseKind::Inside) && matches!(c, 'x' | 'X'))
        };
        // Bits are collected least-significant first, which is how the digits of a based
        // literal are written.
        let mut bits: Vec<u8> = Vec::new();
        for c in digits.chars().rev() {
            if cares(c) {
                bits.extend(std::iter::repeat_n(2u8, per));
                continue;
            }
            let v = c.to_digit(radix)? as usize;
            for i in 0..per {
                bits.push(((v >> i) & 1) as u8);
            }
        }
        if !bits.iter().any(|b| *b == 2) {
            return None;
        }
        let width = declared.unwrap_or(bits.len()).max(bits.len());
        // The drawer's constants are text, and the values behind them are `i128`-shaped; a
        // wildcard label wider than this is rarer than the drawing's ability to show one, so it
        // falls back to the ordinary comparison rather than to a truncated mask.
        if width > 120 || bits.len() > 120 {
            return None;
        }
        let text = |mask_only: bool| -> String {
            (0..width)
                .rev()
                .map(|i| match bits.get(i) {
                    // A don't-care is a 1 in the mask, and the label is OR-ed with that same
                    // mask, so the label side carries a 1 there too. Everywhere else the two
                    // strings say exactly what the design wrote.
                    Some(2) => '1',
                    Some(1) => {
                        if mask_only {
                            '0'
                        } else {
                            '1'
                        }
                    }
                    _ => '0',
                })
                .collect::<String>()
        };
        Some((
            format!("{width}'b{}", text(false)),
            format!("{width}'b{}", text(true)),
            width,
        ))
    }

    fn pred(&mut self, sel: usize) -> usize {
        if self.nodes[sel].bits > 1 {
            let mut n = Node::new(Kind::Or, "|", vec![sel]);
            n.bits = 1;
            self.add(n, None)
        } else {
            sel
        }
    }

    fn stmt(&mut self, s: &Stmt, env: &mut Env0) {
        match s {
            Stmt::Seq(v) | Stmt::Block(_, v) => v.iter().for_each(|x| self.stmt(x, env)),
            Stmt::Assign(lhs, rhs, _) | Stmt::DelayedAssign(lhs, rhs, _, _) => {
                // Lvalue concatenation: one value scattered over several bit
                // ranges, e.g. `{imm[31:20], imm[10:1], imm[11]} = …`.
                if matches!(lhs, Expr::Concat(_)) {
                    let mut ps: Vec<&Expr> = Vec::new();
                    Self::piece_list(lhs, &mut ps);
                    let v = self.expr(rhs, env);
                    for p in ps {
                        if let Some(b) = base_name(p) {
                            self.w.concat.push((b, piece_suffix(p), v));
                        }
                    }
                    return;
                }
                // A single range or part select drives only that slice: show
                // the slice, rather than implying the whole signal was driven.
                if matches!(lhs, Expr::Range(..) | Expr::Part(..) | Expr::Field(..)) {
                    if let Some(b) = base_name(lhs) {
                        let v = self.expr(rhs, env);
                        self.w.concat.push((b, piece_suffix(lhs), v));
                    }
                    return;
                }
                // Indexed write to a memory: keep the address visible.
                if let Expr::Index(base, idx) = lhs {
                    if let Some(b) = base_name(base) {
                        let a = self.expr(idx, env);
                        let v = self.expr(rhs, env);
                        self.w.store.push((b, format!("[{}]", expr_str(idx)), a, v));
                    }
                    return;
                }
                if let Some(n) = base_name(lhs) {
                    let v = self.expr(rhs, env);
                    env.set(&n, v);
                }
            }
            Stmt::Delay(_, body) => self.stmt(body, env),
            Stmt::If(c, t, e) => {
                if self.fold {
                    if let Some(sh) = ladder_shape(s, &self.src.params) {
                        if let Some(n) =
                            fold_inputs(self.sel_width(sh.sel), top_label(&sh.arms), sh.arms.len())
                        {
                            self.mux_case(env, &sh, n);
                            return;
                        }
                    }
                }
                let c0 = self.expr(c, env);
                let sel = self.pred(c0);
                let mut te = env.clone();
                self.stmt(t, &mut te);
                let mut ee = env.clone();
                if let Some(e) = e {
                    self.stmt(e, &mut ee);
                }
                self.merge(env, vec![("0".into(), ee), ("1".into(), te)], sel);
            }
            Stmt::Case {
                expr,
                items,
                default,
                kind,
            } => {
                // A `case` drawn the way it reads: the arm that fires is the arm whose
                // labels equal the case expression, tried in order, so every arm gets its
                // own `==` against the case expression and the arms chain into muxes the
                // same way an `if` ladder of the same logic does. The old drawing handed the
                // case *expression* to `pred` -- an OR of its bits when the select is wider
                // than one -- and merged all the arms under that single bit, so `case (sel)`
                // on a 2-bit `sel` became "is sel nonzero": one comparator-free branch, four
                // arms nobody could tell apart, and no trace of the labels that chose them.
                // (Wildcards are not kept: `casez`/`casex` reach here as a plain `case`, and
                // a `4'b1z01` label is drawn as an ordinary equality.)
                if self.fold {
                    if let Some(sh) = case_shape(expr, items, default.as_deref(), &self.src.params)
                    {
                        if let Some(n) =
                            fold_inputs(self.sel_width(expr), top_label(&sh.arms), sh.arms.len())
                        {
                            self.mux_case(env, &sh, n);
                            return;
                        }
                    }
                }
                let sel_expr = self.expr(expr, env);
                let arms: Vec<(&Vec<Expr>, &Stmt)> = items.iter().map(|(l, b)| (l, b)).collect();
                self.case_chain(env, sel_expr, &arms, default.as_deref(), *kind);
            }
            Stmt::For {
                var,
                init,
                cond,
                step,
                step_is_assign,
                body,
            } => self.unroll(var, init, cond, step, *step_is_assign, body, env),
            Stmt::Empty | Stmt::Call(_, _) => {}
            Stmt::Decl { vars, dir: _ } => {
                // Block-level local variable; its initializer drives the name
                // like an assignment would. Subsequent uses resolve through
                // the env name table.
                for (name, init) in vars {
                    if let Some(r) = init {
                        let v = self.expr(r, env);
                        env.set(name, v);
                    }
                }
            }
        }
    }

    /// Unroll a constant-bounded `for` loop (capped) by binding the loop variable.
    fn unroll(
        &mut self,
        var: &str,
        init: &Option<Expr>,
        cond: &Expr,
        step: &Expr,
        step_is_assign: bool,
        body: &Stmt,
        env: &mut Env0,
    ) {
        let mut p = self.src.params.clone();
        let mut i = match init.as_ref().and_then(|e| const_int(e, &p)) {
            Some(v) => v,
            None => 0,
        };
        for _ in 0..16 {
            p.insert(var.to_string(), i);
            match cond_holds(cond, &p) {
                Some(true) => {}
                _ => break,
            }
            let one = HashMap::from([(var.to_string(), i)]);
            let b = bind_stmt(body, &one);
            self.stmt(&b, env);
            match step {
                Expr::PostOp(op, _) => i += if *op == "++" { 1 } else { -1 },
                // Explicit `i = <expr>` step: evaluate the RHS in the
                // current unrolled parameter environment.
                _ if step_is_assign => match const_int(step, &p) {
                    Some(v) => i = v,
                    None => break,
                },
                _ => break,
            }
        }
    }

    fn comb(&mut self, a: &Always) {
        self.w = Writes::default();
        self.at_zero = false;
        let mut env = Env0::default();
        self.stmt(&a.body, &mut env);
        for name in env.order.clone() {
            let v = env.vals[&name];
            self.output(&name, &name, v, true);
        }
        self.flush_comb();
    }

    /// Emit the writes an `Env0` name map cannot carry — concatenation pieces
    /// and indexed memory writes — as combinational drivers.
    fn flush_comb(&mut self) {
        let at_zero = self.at_zero;
        let suffix = if at_zero { "@0" } else { "" };
        for (base, label, v) in std::mem::take(&mut self.w.concat) {
            let t = self.add(Node::new(Kind::Tap, short(&label, 12), vec![v]), None);
            self.output(&base, &format!("{base}{label}{suffix}"), t, false);
        }
        for (base, idx, a, v) in std::mem::take(&mut self.w.store) {
            // A time-zero memory load is a constant boot image, not a latch
            // that keeps assigning: label it as the load it is.
            let label = if at_zero { "load" } else { idx.as_str() };
            let mut n = Node::new(Kind::Block, short(label, 10), vec![v, a]);
            n.pin_labels = if at_zero {
                vec!["@0".into(), "A".into()]
            } else {
                vec!["D".into(), "A".into()]
            };
            let st = self.add(n, None);
            self.output(&base, &format!("{base}{idx}{suffix}"), st, false);
        }
    }

    /// The same writes inside a clocked process: each one is a register with
    /// the clock on its second pin, and a memory store also carries its
    /// address pin, so the board shows which address the store is gated by
    /// instead of implying the whole memory is written from one value.
    fn flush_ff(&mut self, clk: usize) {
        for (base, label, v) in std::mem::take(&mut self.w.concat) {
            let mut ff = Node::new(Kind::Dff, short(&label, 10), vec![v, clk]);
            ff.pin_labels = vec!["D".into(), String::new()];
            ff.sig = Some(base.clone());
            ff.bits = self.src.widths.get(&base).copied().unwrap_or(1);
            let q = self.add(ff, None);
            self.output(&base, &format!("{base}{label}"), q, false);
        }
        for (base, idx, a, v) in std::mem::take(&mut self.w.store) {
            let mut ff = Node::new(Kind::Dff, short(&idx, 10), vec![v, clk, a]);
            ff.pin_labels = vec!["D".into(), String::new(), "A".into()];
            ff.sig = Some(base.clone());
            ff.bits = self.src.widths.get(&base).copied().unwrap_or(1);
            let q = self.add(ff, None);
            self.output(&base, &format!("{base}{idx}"), q, false);
        }
    }

    /// A module-level `initial` block runs once at time 0 (that is exactly when
    /// the engine executes it), so it is drawn as a time-zero driver labelled
    /// `name@0` — never as if it were combinational or clocked logic.
    fn initial(&mut self, s: &Stmt) {
        self.w = Writes::default();
        self.at_zero = true;
        let mut env = Env0::default();
        self.stmt(s, &mut env);
        for name in env.order.clone() {
            let v = env.vals[&name];
            let mut b = Node::new(Kind::Block, "init", vec![v]);
            b.pin_labels = vec!["@0".into()];
            let d = self.add(b, None);
            let mut o = Node::new(Kind::Output, short(&format!("{name}@0"), 22), vec![d]);
            o.bits = self.src.widths.get(&name).copied().unwrap_or(1);
            o.sig = Some(name.clone());
            self.add(o, None);
        }
        self.flush_comb();
    }

    fn flip_flop(&mut self, a: &Always) {
        self.w = Writes::default();
        self.at_zero = false;
        let clk_name = a
            .events
            .first()
            .and_then(|e| e.split_once(' '))
            .map(|(_, s)| s.to_string())
            .unwrap_or_else(|| "clk".into());
        let clk = self.term(&clk_name);
        let mut body = &a.body;
        loop {
            match body {
                Stmt::Seq(v) | Stmt::Block(_, v) if v.len() == 1 => body = &v[0],
                Stmt::Delay(_, inner) => body = inner,
                _ => break,
            }
        }
        let empty = Env0::default();
        // asynchronous reset: `always_ff @(posedge clk or negedge rst) if (!rst) ... else ...`
        if let (true, Stmt::If(c, t, Some(e))) = (a.events.len() >= 2, body) {
            let rst = self.expr(c, &empty);
            let (mut te, mut ee) = (Env0::default(), Env0::default());
            self.stmt(t, &mut te);
            self.stmt(e, &mut ee);
            let mut names = ee.order.clone();
            names.extend(te.order.iter().filter(|n| !ee.order.contains(n)).cloned());
            for name in names {
                let d = ee
                    .vals
                    .get(&name)
                    .copied()
                    .unwrap_or_else(|| self.term(&name));
                let rv = te
                    .vals
                    .get(&name)
                    .copied()
                    .unwrap_or_else(|| self.term(&name));
                let mut ff = Node::new(Kind::Dff, "", vec![d, clk, rst, rv]);
                ff.pin_labels = vec!["D".into(), String::new(), "R".into(), "RV".into()];
                self.dff_out(&name, ff);
            }
            self.flush_ff(clk);
            return;
        }
        let mut env = Env0::default();
        self.stmt(body, &mut env);
        for name in env.order.clone() {
            let mut ff = Node::new(Kind::Dff, "", vec![env.vals[&name], clk]);
            ff.pin_labels = vec!["D".into(), String::new()];
            self.dff_out(&name, ff);
        }
        self.flush_ff(clk);
    }

    fn dff_out(&mut self, name: &str, mut ff: Node) {
        ff.sig = Some(name.to_string());
        ff.bits = self.src.widths.get(name).copied().unwrap_or(1);
        let q = self.add(ff, None);
        self.output(name, name, q, false);
    }

    /// Redirect reads of combinationally driven signals to their drivers, then
    /// keep only nodes that feed an output.
    fn finish(mut self) -> Vec<Node> {
        let redirect: Vec<(usize, usize, usize)> = (0..self.nodes.len())
            .flat_map(|i| {
                let n = &self.nodes[i];
                n.ins
                    .iter()
                    .enumerate()
                    .filter_map(|(k, &s)| {
                        let src = &self.nodes[s];
                        let name = src.sig.as_ref().filter(|_| src.kind == Kind::Input)?;
                        let &d = self.defs.get(name)?;
                        (d != i).then_some((i, k, d))
                    })
                    .collect::<Vec<_>>()
            })
            .collect();
        for (i, k, d) in redirect {
            self.nodes[i].ins[k] = d;
        }
        let mut keep = vec![false; self.nodes.len()];
        let mut stack: Vec<usize> = (0..self.nodes.len())
            .filter(|&i| self.nodes[i].kind == Kind::Output)
            .collect();
        while let Some(i) = stack.pop() {
            if std::mem::replace(&mut keep[i], true) {
                continue;
            }
            stack.extend(self.nodes[i].ins.iter().copied());
        }
        let mut remap = vec![usize::MAX; self.nodes.len()];
        let mut out = Vec::new();
        for (i, n) in self.nodes.into_iter().enumerate() {
            if keep[i] {
                remap[i] = out.len();
                out.push(n);
            }
        }
        for n in &mut out {
            for s in &mut n.ins {
                *s = remap[*s];
            }
        }
        out
    }
}

// ------------------------------------------------------------------- layout

/// Left-edge x of an OR-style symbol at relative height `f` (0..1), as a
/// fraction of the body width.
fn or_curve(f: f32) -> f32 {
    0.8 * f * (1.0 - f)
}

/// A constant integer written plainly — a repeat count or a window bound
/// (`4`, `7`). Underscore digit separators are what people write for wide
/// constants; anything not a plain number (`N`, `W-1`) is not a constant here.
fn const_usize(e: &Expr) -> Option<usize> {
    match e {
        Expr::Num(s) => s.replace('_', "").parse().ok(),
        _ => None,
    }
}

fn node_size(n: &Node) -> (f32, f32) {
    let chars = |s: &str| s.chars().count() as f32;
    let pins = n.ins.len().max(1) as f32;
    match n.kind {
        Kind::Input | Kind::Output => (12.0 + 6.0 * chars(&n.label), 18.0),
        Kind::Const => (8.0 + 6.0 * chars(&n.label), 14.0),
        Kind::Not | Kind::Buf => (30.0 + if n.kind.inverted() { BUBBLE } else { 0.0 }, 24.0),
        k if k.is_gate() => (
            42.0 + if k.inverted() { BUBBLE } else { 0.0 },
            (10.0 * pins + 10.0).max(30.0),
        ),
        Kind::Mux => (
            36.0 + 6.0 * n.pin_labels.iter().map(|l| chars(l)).fold(0.0, f32::max),
            (16.0 * pins).max(40.0),
        ),
        Kind::Block => (
            (8.0 * chars(&n.label) + 18.0).max(40.0),
            (12.0 * pins + 10.0).max(30.0),
        ),
        Kind::Concat => (
            (34.0 + 7.0 * n.pin_labels.iter().map(|l| chars(l)).fold(0.0f32, f32::max)).max(44.0),
            (14.0 * pins + 12.0).max(30.0),
        ),
        Kind::Slice => (7.0 * chars(&n.label) + 16.0, 26.0),
        Kind::Tap => (7.0 * chars(&n.label) + 12.0, 20.0),
        Kind::Dff => (54.0, (16.0 * pins + 12.0).max(52.0)),
        _ => (0.0, 6.0),
    }
}

fn levelize(nodes: &[Node]) -> Vec<usize> {
    fn visit(nodes: &[Node], i: usize, memo: &mut [Option<usize>], active: &mut [bool]) -> usize {
        if let Some(l) = memo[i] {
            return l;
        }
        if active[i] {
            return 0; // combinational loop: break it here
        }
        active[i] = true;
        let mut l = 0usize;
        let mut any = false;
        for &s in &nodes[i].ins {
            if nodes[s].kind != Kind::Const {
                l = l.max(visit(nodes, s, memo, active));
                any = true;
            }
        }
        active[i] = false;
        let lvl = if matches!(nodes[i].kind, Kind::Input | Kind::Const) {
            0
        } else if any || !nodes[i].ins.is_empty() {
            l + 1
        } else {
            0
        };
        memo[i] = Some(lvl);
        lvl
    }
    let mut memo = vec![None; nodes.len()];
    let mut active = vec![false; nodes.len()];
    let mut lv: Vec<usize> = (0..nodes.len())
        .map(|i| visit(nodes, i, &mut memo, &mut active))
        .collect();
    let deepest = (0..nodes.len())
        .filter(|&i| nodes[i].kind != Kind::Output)
        .map(|i| lv[i])
        .max()
        .unwrap_or(0);
    for i in 0..nodes.len() {
        if nodes[i].kind == Kind::Output {
            lv[i] = deepest + 1;
        }
    }
    // constants sit right next to their consumer
    for i in 0..nodes.len() {
        for &s in &nodes[i].ins {
            if nodes[s].kind == Kind::Const {
                lv[s] = lv[i].saturating_sub(1);
            }
        }
    }
    lv
}

/// One candidate fold, applied in memory: return the column each node lands in.
/// A level's members are first sorted near the average column of their (already
/// placed) inputs — members without inputs, the pulled-up constants, keep their
/// index order — then cut into `plan[level]` even chunks.
fn fold_columns(nodes: &[Node], plan: &[usize], top: usize) -> Vec<usize> {
    let mut members: Vec<Vec<usize>> = vec![Vec::new(); top + 1];
    for (i, n) in nodes.iter().enumerate() {
        members[n.level].push(i);
    }
    let mut base = vec![0usize; top + 1];
    for r in 1..=top {
        base[r] = base[r - 1] + plan[r - 1];
    }
    let mut col = vec![0usize; nodes.len()];
    for r in 0..=top {
        if plan[r] > 1 {
            let cn = &col;
            members[r].sort_by_key(|&i| {
                let ins = &nodes[i].ins;
                if ins.is_empty() {
                    usize::MAX / 2 + i
                } else {
                    ins.iter().map(|&s| cn[s]).sum::<usize>() / ins.len()
                }
            });
        }
        let per = members[r].len().div_ceil(plan[r]).max(1);
        for (g, chunk) in members[r].chunks(per).enumerate() {
            for &i in chunk {
                col[i] = base[r] + g.min(plan[r] - 1);
            }
        }
    }
    col
}

/// Score a fold by measuring the sheet it would produce with the very formulas
/// the router later uses: one column per sub-chunk (plus dummy waypoints for
/// every edge that skips a column, shared per source), the gutter after each
/// column carrying a wire lane per fan-out source, and height set by the tallest
/// column stack.
fn sheet_of(nodes: &[Node], col: &[usize], ncols: usize) -> (f32, f32) {
    let mut cw = vec![4.0f32; ncols];
    let mut stack = vec![0.0f32; ncols];
    let mut cnt = vec![0usize; ncols];
    for (i, n) in nodes.iter().enumerate() {
        let c = col[i];
        cw[c] = cw[c].max(n.w);
        stack[c] += n.h;
        cnt[c] += 1;
    }
    // dummy waypoints: source s gets one at every column between itself and its
    // furthest consumer (this is exactly the sharing the routing does). A dummy
    // feeds the next column, so it also occupies a wire lane in that gutter.
    let mut last_use = vec![0usize; nodes.len()];
    for (t, n) in nodes.iter().enumerate() {
        for &s in &n.ins {
            last_use[s] = last_use[s].max(col[t]);
        }
    }
    let mut thru = vec![0usize; ncols];
    let mut fan = vec![0usize; ncols];
    for s in 0..nodes.len() {
        if last_use[s] > col[s] {
            fan[col[s]] += 1;
        }
        for l in col[s] + 1..last_use[s] {
            stack[l] += 6.0; // a Dummy symbol is 6 tall
            cnt[l] += 1;
            thru[l] += 1;
        }
    }
    let mut w = 0.0f32;
    let mut h = 0.0f32;
    for c in 0..ncols {
        w += cw[c] + 26.0 + LANE * (fan[c] + thru[c]) as f32;
        h = h.max(stack[c] + VGAP * cnt[c].saturating_sub(1) as f32);
    }
    // the last column needs no gutter after it
    (
        w - 26.0 - LANE * (fan[ncols - 1] + thru[ncols - 1]) as f32,
        h.max(1.0),
    )
}

/// The most columns a fold may open: past this the drawing is a spreadsheet, not
/// a schematic.
const MAX_FOLD_COLS: usize = 64;

/// The most candidate folds a schematic actually re-places and measures. The
/// model (`sheet_of`) shortlists; the final word is the placed sheet, because
/// the wire-pull of the barycenter relaxation stretches a real fold more than
/// the model predicts (a summarized feeder net predicted 2294 tall and stood
/// 4729), so a plan picked from the model alone can leave the ribbon standing.
const MAX_FOLD_TRIES: usize = 24;

/// Shortlist the fold plans worth trying: for every cap `s` on how many nodes a
/// chunk may hold, the plan cuts each level's stack into `ceil(m/s)` columns.
/// A small schematic offers every cap; a huge one sweeps caps geometrically so
/// planning stays near-linear whatever the design grows into. Candidates are
/// ranked by the modelled sheet and cut to `MAX_FOLD_TRIES`; the unfolded plan
/// — one column per level — is always among them, so a fold is only chosen
/// when it honestly improves the shape.
fn candidate_plans(nodes: &[Node], aspect: f32, top: usize) -> Vec<(Vec<usize>, usize)> {
    let mut counts = vec![0usize; top + 1];
    for n in nodes {
        counts[n.level] += 1;
    }
    let maxm = counts.iter().copied().max().unwrap_or(1).max(1);
    let mut caps: Vec<usize> = if maxm > 800 {
        let mut v = vec![1usize];
        while *v.last().unwrap() < maxm {
            let next = (*v.last().unwrap() * 2).min(maxm);
            v.push(next);
        }
        v
    } else {
        (1..=maxm).collect()
    };
    if !caps.contains(&maxm) {
        caps.push(maxm);
    }
    let mut scored: Vec<(f32, usize, Vec<usize>)> = Vec::new();
    let mut seen: Vec<Vec<usize>> = Vec::new();
    caps.push(0); // s = 0 is the identity plan: one column per level
    for s in caps {
        let plan: Vec<usize> = if s == 0 {
            vec![1; top + 1]
        } else {
            counts.iter().map(|&m| m.div_ceil(s).max(1)).collect()
        };
        let cols: usize = plan.iter().sum();
        if cols > MAX_FOLD_COLS || seen.contains(&plan) {
            continue;
        }
        seen.push(plan.clone());
        let col = fold_columns(nodes, &plan, top);
        let (w, h) = sheet_of(nodes, &col, cols);
        scored.push((((w / h) / aspect.max(0.05)).ln().abs(), cols, plan));
    }
    scored.sort_by(|a, b| a.0.total_cmp(&b.0));
    scored.truncate(MAX_FOLD_TRIES);
    scored.into_iter().map(|(_, cols, p)| (p, cols)).collect()
}

/// One placed (but unrouted) sheet: the nodes with their columns and vertical
/// positions settled — enough to measure the shape honestly before committing
/// to it, and everything the router needs.
struct Placed {
    nodes: Vec<Node>,
    n_orig: usize,
    w: f32,
    h: f32,
}

/// Assign columns, split edges that skip columns with dummy waypoints, order
/// each column by barycenter to keep wires short, and settle vertical
/// positions. `nodes` arrive with their folded column in `level`.
fn place_net(mut nodes: Vec<Node>) -> Placed {
    let n_orig = nodes.len();

    // split edges that skip columns with dummy waypoints (shared per source)
    let mut dummies: HashMap<(usize, usize), usize> = HashMap::new();
    for i in 0..n_orig {
        for k in 0..nodes[i].ins.len() {
            let s = nodes[i].ins[k];
            let (sl, tl) = (nodes[s].level, nodes[i].level);
            if tl <= sl + 1 {
                continue;
            }
            let mut prev = s;
            for l in sl + 1..tl {
                prev = *dummies.entry((s, l)).or_insert_with(|| {
                    let mut d = Node::new(Kind::Dummy, "", vec![prev]);
                    d.level = l;
                    d.h = node_size(&d).1;
                    d.sig = nodes[s].sig.clone();
                    d.bits = nodes[s].bits;
                    nodes.push(d);
                    nodes.len() - 1
                });
            }
            nodes[i].ins[k] = prev;
        }
    }

    let ncols = nodes.iter().map(|n| n.level).max().unwrap_or(0) + 1;
    let mut cols: Vec<Vec<usize>> = vec![Vec::new(); ncols];
    for (i, n) in nodes.iter().enumerate() {
        cols[n.level].push(i);
    }
    let mut consumers: Vec<Vec<usize>> = vec![Vec::new(); nodes.len()];
    for (i, n) in nodes.iter().enumerate() {
        for &s in &n.ins {
            consumers[s].push(i);
        }
    }

    // barycenter ordering to reduce crossings
    let mut rank = vec![0.0f32; nodes.len()];
    let refresh = |cols: &[Vec<usize>], rank: &mut [f32]| {
        for c in cols {
            for (r, &i) in c.iter().enumerate() {
                rank[i] = (r as f32 + 0.5) / c.len() as f32;
            }
        }
    };
    refresh(&cols, &mut rank);
    for _ in 0..4 {
        for l in 1..ncols {
            let key = |i: usize, rank: &[f32]| -> f32 {
                let ins = &nodes[i].ins;
                if ins.is_empty() {
                    rank[i]
                } else {
                    ins.iter().map(|&s| rank[s]).sum::<f32>() / ins.len() as f32
                }
            };
            let mut c = std::mem::take(&mut cols[l]);
            let mut keys: Vec<(f32, usize)> = c.iter().map(|&i| (key(i, &rank), i)).collect();
            keys.sort_by(|a, b| a.0.total_cmp(&b.0));
            c = keys.into_iter().map(|(_, i)| i).collect();
            cols[l] = c;
            refresh(&cols, &mut rank);
        }
        for l in (0..ncols.saturating_sub(1)).rev() {
            let key = |i: usize, rank: &[f32]| -> f32 {
                let cs = &consumers[i];
                if cs.is_empty() {
                    rank[i]
                } else {
                    cs.iter().map(|&s| rank[s]).sum::<f32>() / cs.len() as f32
                }
            };
            let mut c = std::mem::take(&mut cols[l]);
            let mut keys: Vec<(f32, usize)> = c.iter().map(|&i| (key(i, &rank), i)).collect();
            keys.sort_by(|a, b| a.0.total_cmp(&b.0));
            c = keys.into_iter().map(|(_, i)| i).collect();
            cols[l] = c;
            refresh(&cols, &mut rank);
        }
    }

    // vertical placement: a compact stack first — a column is exactly as tall
    // as its symbols and their gaps — then each node slides within the free
    // space its neighbours leave to line up with the wires feeding it. The
    // slide is clamped so a node can never push the column taller or overlap a
    // neighbour, so the sheet's height is exactly what the fold planner
    // measures: a fold pays in width and buys height, never hidden slack.
    let colh: Vec<f32> = cols
        .iter()
        .map(|c| {
            c.iter().map(|&i| nodes[i].h).sum::<f32>() + VGAP * c.len().saturating_sub(1) as f32
        })
        .collect();
    for c in &cols {
        let mut y = 0.0;
        for &i in c {
            nodes[i].y = y;
            y += nodes[i].h + VGAP;
        }
    }
    for pass in 0..6 {
        let forward = pass % 2 == 0;
        let order: Vec<usize> = if forward {
            (1..ncols).collect()
        } else {
            (0..ncols.saturating_sub(1)).rev().collect()
        };
        for l in &order {
            for pos in 0..cols[*l].len() {
                let i = cols[*l][pos];
                let n = &nodes[i];
                let desired = {
                    let ys: Vec<f32> = if forward {
                        n.ins
                            .iter()
                            .map(|&s| nodes[s].y + nodes[s].h / 2.0 - (n.h / 2.0))
                            .collect()
                    } else {
                        consumers[i]
                            .iter()
                            .flat_map(|&c| {
                                let nodes = &nodes;
                                let nh = n.h;
                                nodes[c]
                                    .ins
                                    .iter()
                                    .enumerate()
                                    .filter(|&(_, &s)| s == i)
                                    .map(move |(k, _)| {
                                        let m = &nodes[c];
                                        m.y + m.h * (k as f32 + 1.0) / (m.ins.len() as f32 + 1.0)
                                            - nh / 2.0
                                    })
                            })
                            .collect()
                    };
                    if ys.is_empty() {
                        continue;
                    }
                    ys.iter().sum::<f32>() / ys.len() as f32
                };
                let lo = if pos == 0 {
                    0.0
                } else {
                    let p = cols[*l][pos - 1];
                    nodes[p].y + nodes[p].h + VGAP
                };
                let hi = match cols[*l].get(pos + 1) {
                    Some(&j) => (nodes[j].y - VGAP - n.h).max(lo),
                    None => (colh[*l] - n.h).max(lo),
                };
                nodes[i].y = desired.clamp(lo, hi);
            }
        }
    }
    let top = nodes.iter().map(|n| n.y).fold(f32::MAX, f32::min);
    for n in &mut nodes {
        n.y -= top;
    }

    // horizontal placement: column widths plus a gutter for the wire lanes
    // leaving each column
    let (colw, _lane_srcs, colx) = col_geo(&nodes, ncols);
    for n in &mut nodes {
        n.x = colx[n.level] + (colw[n.level] - n.w) / 2.0;
    }
    let w = nodes.iter().map(|n| n.x + n.w).fold(0.0, f32::max);
    let h = nodes.iter().map(|n| n.y + n.h).fold(0.0, f32::max);
    Placed {
        nodes,
        n_orig,
        w,
        h,
    }
}

/// Column widths, the source nodes that need a wire lane in the gutter after
/// each column (ordered by the settled `y`), and the column x positions. Both
/// the placing and the routing ask for this, from the same settled positions,
/// so the lanes they agree on are the same lanes.
fn col_geo(nodes: &[Node], ncols: usize) -> (Vec<f32>, Vec<Vec<usize>>, Vec<f32>) {
    let mut lane_srcs: Vec<Vec<usize>> = vec![Vec::new(); ncols];
    for n in nodes {
        for &s in &n.ins {
            let sl = nodes[s].level;
            if sl < ncols && !lane_srcs[sl].contains(&s) {
                lane_srcs[sl].push(s);
            }
        }
    }
    for srcs in &mut lane_srcs {
        srcs.sort_by(|&a, &b| nodes[a].y.total_cmp(&nodes[b].y));
    }
    let mut colw = vec![4.0f32; ncols];
    for n in nodes {
        colw[n.level] = colw[n.level].max(n.w);
    }
    let mut colx = vec![0.0f32; ncols];
    let mut x = 0.0;
    for l in 0..ncols {
        colx[l] = x;
        x += colw[l] + 26.0 + LANE * lane_srcs[l].len() as f32;
    }
    (colw, lane_srcs, colx)
}

/// Draw the wires of a placed sheet: one trace per input edge, leaving on a
/// lane in the gutter beside the column its source sits in, with a dot where
/// one net splits to several consumers.
fn route_net(p: Placed) -> Net {
    let Placed {
        nodes,
        n_orig,
        w,
        h,
    } = p;
    let ncols = nodes.iter().map(|n| n.level).max().unwrap_or(0) + 1;
    let mut consumers: Vec<Vec<usize>> = vec![Vec::new(); nodes.len()];
    for (i, n) in nodes.iter().enumerate() {
        for &s in &n.ins {
            consumers[s].push(i);
        }
    }
    let (colw, lane_srcs, colx) = col_geo(&nodes, ncols);
    let gap_x = |l: usize| colx[l] + colw[l];
    let gap_w = |l: usize| 26.0 + LANE * lane_srcs[l].len() as f32;

    // orthogonal routing
    let mut wires = Vec::new();
    let mut dots = Vec::new();
    let mut real_src: Vec<usize> = (0..nodes.len()).collect();
    for i in n_orig..nodes.len() {
        real_src[i] = real_src[nodes[i].ins[0]];
    }
    for (i, n) in nodes.iter().enumerate() {
        for (k, &s) in n.ins.iter().enumerate() {
            let a = nodes[s].out_pin();
            let b = n.in_pin(k);
            let sl = nodes[s].level;
            let mut pts = vec![a];
            if n.level > sl && (a.1 - b.1).abs() > 0.01 {
                let idx = lane_srcs[sl].iter().position(|&q| q == s).unwrap_or(0);
                let lx =
                    gap_x(sl) + (idx as f32 + 1.0) * gap_w(sl) / (lane_srcs[sl].len() as f32 + 1.0);
                pts.push((lx, a.1));
                pts.push((lx, b.1));
                if consumers[s].len() > 1 {
                    dots.push((lx, b.1));
                }
            }
            pts.push(b);
            wires.push(Wire {
                pts,
                src: real_src[s],
            });
            let _ = i;
        }
    }
    Net {
        ids: node_ids(&nodes),
        nodes,
        wires,
        dots,
        w,
        h,
        detail_nodes: None,
        fsm: None,
    }
}

/// Lay out a gate schematic aiming at `aspect` (width/height; 0 keeps the
/// plain one column per logic level). A level whose stack towers over the
/// target becomes several adjacent columns of related logic; the plans that
/// *could* land near the target are shortlisted by the model, and the winner
/// is the one whose placed sheet is closest — the barycenter relaxation pulls
/// symbols further apart than any model prices, so a fold promised by the
/// estimate has to be checked against the real thing before it ships.
///
/// `place` carries the reader's overrides — component id → (dx, dy) — and is
/// applied to the winning plan *before* the wires are routed, so every wire
/// leaves from the pin where the symbol actually stands. The sheet then grows
/// to contain what was moved: the chip's own box is sized from this sheet, so
/// a component shoved toward the margin widens the chip rather than escaping
/// the drawing.
fn layout_place(mut nodes: Vec<Node>, aspect: f32, place: &HashMap<String, (f32, f32)>) -> Net {
    let level = levelize(&nodes);
    for (n, l) in nodes.iter_mut().zip(&level) {
        n.level = *l;
        let (w, h) = node_size(n);
        n.w = w;
        n.h = h;
    }
    let top = nodes.iter().map(|n| n.level).max().unwrap_or(0);
    let cost = |w: f32, h: f32| ((w / h.max(1.0)) / aspect.max(0.05)).ln().abs();
    // The unfolded flow is the incumbent: a fold has to beat it honestly, so
    // an already well-shaped schematic keeps its plain columns.
    let mut best = place_net(nodes.clone());
    let mut best_cost = cost(best.w, best.h);
    let mut best_cols = top + 1;
    if aspect > 0.0 && top > 0 {
        let mut folded: Vec<(usize, Vec<Node>)> = Vec::new();
        for (plan, cols) in candidate_plans(&nodes, aspect, top) {
            if plan.iter().all(|&k| k <= 1) {
                continue;
            }
            let mut cand = nodes.clone();
            let col = fold_columns(&cand, &plan, top);
            for (n, c) in cand.iter_mut().zip(col) {
                n.level = c;
            }
            folded.push((cols, cand));
        }
        let cols_list: Vec<usize> = folded.iter().map(|(cols, _)| *cols).collect();
        const PARALLEL_FOLD_NODES: usize = 200;
        let placed: Vec<Placed> = if nodes.len() > PARALLEL_FOLD_NODES && !folded.is_empty() {
            std::thread::scope(|s| {
                folded
                    .into_iter()
                    .map(|(_, cand)| s.spawn(move || place_net(cand)))
                    .collect::<Vec<_>>()
                    .into_iter()
                    .map(|h| h.join().unwrap())
                    .collect()
            })
        } else {
            folded
                .into_iter()
                .map(|(_, cand)| place_net(cand))
                .collect()
        };
        for (cols, pl) in cols_list.into_iter().zip(placed) {
            let c = cost(pl.w, pl.h);
            if c < best_cost - 1e-3 || ((c - best_cost).abs() <= 1e-3 && cols < best_cols) {
                best = pl;
                best_cost = c;
                best_cols = cols;
            }
        }
    }
    // The reader's word, last: overrides move the winning plan's symbols from
    // where the engine put them, and the sheet is re-measured so the chip
    // still draws everything inside itself. Routing follows, from the pins as
    // they landed — a moved symbol's wires come with it, not left behind.
    if !place.is_empty() {
        let ids = node_ids(&best.nodes);
        for (i, id) in ids.iter().enumerate() {
            if let Some(&(dx, dy)) = place.get(id) {
                best.nodes[i].x += dx;
                best.nodes[i].y += dy;
            }
        }
        let tx = best
            .nodes
            .iter()
            .map(|n| n.x)
            .fold(f32::MAX, f32::min)
            .min(0.0);
        let ty = best
            .nodes
            .iter()
            .map(|n| n.y)
            .fold(f32::MAX, f32::min)
            .min(0.0);
        for n in &mut best.nodes {
            n.x -= tx;
            n.y -= ty;
        }
        best.w = best.nodes.iter().map(|n| n.x + n.w).fold(0.0, f32::max);
        best.h = best.nodes.iter().map(|n| n.y + n.h).fold(0.0, f32::max);
    }
    route_net(best)
}

/// The no-overrides layout: every caller that has no `gplace` map in hand.
fn layout(nodes: Vec<Node>, aspect: f32) -> Net {
    layout_place(nodes, aspect, &HashMap::new())
}

// ------------------------------------------------------------------ drawing

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Anchor {
    Left,
    Center,
    Right,
}

/// Minimal vector drawing surface, in schematic coordinates.
pub trait Canvas {
    fn line(&mut self, pts: &[(f32, f32)], width: f32, color: Color32);
    fn poly(&mut self, pts: &[(f32, f32)], fill: Option<Color32>, stroke: Option<(f32, Color32)>);
    fn circle(
        &mut self,
        c: (f32, f32),
        r: f32,
        fill: Option<Color32>,
        stroke: Option<(f32, Color32)>,
    );
    fn text(&mut self, p: (f32, f32), s: &str, size: f32, color: Color32, anchor: Anchor);
}

/// Live value of a node: its single-bit level (if 1 bit wide) and a short text.
#[derive(Clone, Debug, PartialEq)]
pub struct Live {
    pub high: Option<bool>,
    pub text: String,
}

/// Raw bits `n` currently carries in scope `sid` (for change detection without
/// formatting).
pub fn live_bits(sim: &Sim, sid: usize, n: &Node) -> Option<crate::sim::Bits> {
    live_val(sim, sid, n).map(|v| v.bits)
}

/// Evaluate what `n` currently carries in scope `sid`.
pub fn live_value(sim: &Sim, sid: usize, n: &Node) -> Option<Live> {
    let val = live_val(sim, sid, n)?;
    let high = (val.width() == 1).then(|| val.top());
    Some(Live {
        high,
        text: val.fmt_compact(),
    })
}

/// One live readout per node — used to fill a per-scope cache before `draw`.
pub fn live_values(sim: &Sim, sid: usize, net: &Net) -> Vec<Option<Live>> {
    net.nodes.iter().map(|n| live_value(sim, sid, n)).collect()
}

fn live_val(sim: &Sim, sid: usize, n: &Node) -> Option<crate::sim::Val> {
    // An unpacked array root reads as cell 0 — the cell the Inspector's list
    // shows — so a four-million-cell memory costs one cell per node per
    // redraw instead of a 134M-bit wall, and the compact read-out stays a
    // read-out.
    let read = |s: usize| {
        let w = sim.sigs[s].w;
        if sim.sigs[s].children.is_empty() {
            sim.read(&Loc {
                sig: s,
                path: vec![],
                lo: 0,
                w,
            })
        } else {
            sim.read(&Loc {
                sig: s,
                path: vec![0],
                lo: 0,
                w,
            })
        }
    };
    if let Some(s) = n.sig_id {
        return Some(read(s));
    }
    let sc = sim.scopes.get(sid)?;
    if let Some(&s) = n.sig.as_ref().and_then(|name| sc.signals.get(name)) {
        Some(read(s))
    } else {
        let e = n.expr.as_ref()?;
        sim.eval_expr(
            e,
            &Env {
                scope: sid,
                locals: HashMap::new(),
            },
        )
        .ok()
    }
}

fn quad(p0: (f32, f32), p1: (f32, f32), p2: (f32, f32), steps: usize) -> Vec<(f32, f32)> {
    (0..=steps)
        .map(|i| {
            let t = i as f32 / steps as f32;
            let u = 1.0 - t;
            (
                u * u * p0.0 + 2.0 * u * t * p1.0 + t * t * p2.0,
                u * u * p0.1 + 2.0 * u * t * p1.1 + t * t * p2.1,
            )
        })
        .collect()
}

/// Outline of the body (unit square) for the gates that have a curved edge.
fn gate_outline(kind: Kind) -> Vec<(f32, f32)> {
    match kind {
        Kind::And | Kind::Nand => {
            let mut p = vec![(0.0, 0.0), (0.5, 0.0)];
            p.extend((1..16).map(|i| {
                let t = std::f32::consts::PI * i as f32 / 16.0;
                (0.5 + 0.5 * t.sin(), 0.5 - 0.5 * t.cos())
            }));
            p.extend([(0.5, 1.0), (0.0, 1.0)]);
            p
        }
        Kind::Or | Kind::Nor | Kind::Xor | Kind::Xnor => {
            let mut p = quad((0.0, 0.0), (0.55, 0.0), (1.0, 0.5), 12);
            p.extend(
                quad((1.0, 0.5), (0.55, 1.0), (0.0, 1.0), 12)
                    .into_iter()
                    .skip(1),
            );
            p
        }
        _ => vec![(0.0, 0.0), (1.0, 0.5), (0.0, 1.0)],
    }
}

fn back_curve(x0: f32, w: f32) -> Vec<(f32, f32)> {
    quad((0.0, 1.0), (0.4, 0.5), (0.0, 0.0), 12)
        .into_iter()
        .map(|(x, y)| (x0 + x * w, y))
        .collect()
}

/// Draw the whole schematic. `live(i)` supplies the value of node `i`;
/// `bg` is the colour of the surface behind the symbols.
/// An axis-aligned box: x0, y0, x1, y1.
type Rect = (f32, f32, f32, f32);

fn hit(a: Rect, b: Rect) -> bool {
    a.0 < b.2 && b.0 < a.2 && a.1 < b.3 && b.1 < a.3
}

fn grow(r: Rect, d: f32) -> Rect {
    (r.0 - d, r.1 - d, r.2 + d, r.3 + d)
}

fn inside(r: Rect, w: f32, h: f32) -> bool {
    r.0 >= 1.0 && r.1 >= 1.0 && r.2 <= w - 1.0 && r.3 <= h - 1.0
}

fn node_rect(n: &Node) -> Rect {
    (n.x, n.y, n.x + n.w, n.y + n.h)
}

/// Does the segment `p`→`q` pass through `r`? Slab clipping (Liang–Barsky). A segment
/// lying exactly along an edge counts as inside, which is what "riding the border" means.
fn seg_hit(p: (f32, f32), q: (f32, f32), r: Rect) -> bool {
    let dx = q.0 - p.0;
    let dy = q.1 - p.1;
    let mut t0 = 0.0f32;
    let mut t1 = 1.0f32;
    for (pp, qq) in [
        (-dx, p.0 - r.0),
        (dx, r.2 - p.0),
        (-dy, p.1 - r.1),
        (dy, r.3 - p.1),
    ] {
        if pp.abs() < 1e-6 {
            if qq < 0.0 {
                return false;
            }
        } else {
            let t = qq / pp;
            if pp < 0.0 {
                if t > t1 {
                    return false;
                }
                if t > t0 {
                    t0 = t;
                }
            } else {
                if t < t0 {
                    return false;
                }
                if t < t1 {
                    t1 = t;
                }
            }
        }
    }
    true
}

/// One written label on the schematic: the box it occupies and the node it speaks for.
///
/// The text is the easy half. Written three pixels past its pin and six above the wire, a
/// value lands *on* the trace it explains — and on whatever else crosses that corner:
/// another net, a symbol outline, the neighbouring label. Then the reader sees a number
/// sitting on a wire and reads a wire that changed shape. So the places a label could go
/// are scored against the traces, the symbols, the other labels and the edge of the sheet,
/// and the least bad one is taken.
#[derive(Clone, Debug, PartialEq)]
pub struct Label {
    pub text: String,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub node: usize,
    /// A value or a signal's name: they are written in different inks.
    pub value: bool,
}

impl Label {
    // The collision tests ask a label for its box; painting uses x/y/w/h directly.
    #[cfg(test)]
    pub fn rect(&self) -> Rect {
        (
            self.x - self.w / 2.0,
            self.y - self.h / 2.0,
            self.x + self.w / 2.0,
            self.y + self.h / 2.0,
        )
    }
}

/// How wrong each collision is, worst first: on a trace, on a symbol, off the sheet, on
/// another label. A crowded schematic cannot have all four, and the order says which to
/// give up.
const ON_TRACE: f32 = 100.0;
const ON_SYMBOL: f32 = 120.0;
const OFF_SHEET: f32 = 90.0;
const ON_LABEL: f32 = 70.0;
/// A label with no trace beside it belongs to nothing, which is its own kind of wrong.
const ORPHAN: f32 = 14.0;
/// Worth paying per pixel of distance from the pin, so a clean place near the wire beats a
/// clean place on the other side of the schematic.
const REACH: f32 = 0.05;

/// The places a label for `node` could sit: beside the traces leaving it, at a few points
/// along each stretch and on either side, and — when the node has no trace long enough to
/// sit beside — in a ring around its output pin.
fn label_places(net: &Net, node: usize, w: f32, h: f32) -> Vec<(f32, f32)> {
    let mut out: Vec<(f32, f32)> = Vec::new();
    let half = h.max(10.0) * 0.5;
    for wr in net.wires.iter().filter(|wr| wr.src == node) {
        for pr in wr.pts.windows(2) {
            let (a, b) = (pr[0], pr[1]);
            let len = ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2)).sqrt();
            if len < 6.0 {
                // a stub has nowhere to put anything and would only overlap its own pin
                continue;
            }
            let (ux, uy) = ((b.0 - a.0) / len, (b.1 - a.1) / len);
            for t in [0.3f32, 0.5, 0.7] {
                let (cx, cy) = (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
                for d in [half + 2.5, half + 7.0, half + 12.0] {
                    // perpendicular to the run, on either side of it
                    out.push((cx - uy * d, cy + ux * d));
                    out.push((cx + uy * d, cy - ux * d));
                }
                // and sliding along the run, clear of it by the label's own half-height
                for s in [half + 2.5, half + 7.0] {
                    out.push((cx, cy - s));
                    out.push((cx, cy + s));
                    out.push((cx - s, cy));
                    out.push((cx + s, cy));
                }
            }
            // and past the ends of the run: a long label written clear of the
            // corner has the whole trace beside it, which beside-a-midpoint
            // never is — the midpoint rows only clear the trace's height, so a
            // wide value collides with the symbol or the next bend instead
            let cw = w * 0.5 + 4.0;
            out.push((b.0 + ux * cw, b.1 + uy * cw));
            out.push((a.0 - ux * cw, a.1 - uy * cw));
        }
    }
    if out.is_empty() || w > 40.0 {
        let o = net.nodes[node].out_pin();
        for d in [w * 0.5 + 4.0, w * 0.5 + 12.0, h + 14.0] {
            for (dx, dy) in [
                (1.0f32, 0.0),
                (1.0, -1.0),
                (1.0, 1.0),
                (-1.0, 0.0),
                (-1.0, -1.0),
                (-1.0, 1.0),
                (0.0, -1.0),
                (0.0, 1.0),
            ] {
                out.push((o.0 + dx * d, o.1 + dy * d));
            }
        }
    }
    out
}

/// Uniform-grid filing for label placement: wire segments, symbol boxes and
/// already-written labels, reachable by the cells their bounds cross. Scoring
/// every candidate against every trace is fine on a hand-sized schematic and a
/// frozen screen on a summarized one (a folded summary draws a thousand traces).
/// Dense `cells` indexed by sheet size — no SipHash per cell, no alloc per query.
struct Buckets {
    step: f32,
    cols: i32,
    rows: i32,
    rect: Vec<Rect>,
    cells: Vec<Vec<u32>>,
    seen: Vec<u32>,
    stamp: u32,
}

impl Buckets {
    fn new(step: f32, sheet_w: f32, sheet_h: f32) -> Self {
        let cols = ((sheet_w.max(1.0) / step).ceil() as i32).max(1) + 1;
        let rows = ((sheet_h.max(1.0) / step).ceil() as i32).max(1) + 1;
        Buckets {
            step,
            cols,
            rows,
            rect: Vec::new(),
            cells: vec![Vec::new(); (cols * rows) as usize],
            seen: Vec::new(),
            stamp: 0,
        }
    }

    fn cell_ix(&self, cx: i32, cy: i32) -> Option<usize> {
        if cx < 0 || cy < 0 || cx >= self.cols || cy >= self.rows {
            None
        } else {
            Some((cy * self.cols + cx) as usize)
        }
    }

    fn push(&mut self, r: Rect) {
        let id = self.rect.len() as u32;
        self.rect.push(r);
        self.seen.push(0);
        let cx0 = (r.0 / self.step) as i32;
        let cx1 = (r.2 / self.step) as i32;
        let cy0 = (r.1 / self.step) as i32;
        let cy1 = (r.3 / self.step) as i32;
        for cx in cx0..=cx1 {
            for cy in cy0..=cy1 {
                if let Some(i) = self.cell_ix(cx, cy) {
                    self.cells[i].push(id);
                }
            }
        }
    }

    /// The bounds of everything that could touch `q`, each item at most once.
    /// Clears and fills `out` so the caller owns the buffer across queries.
    fn near_into(&mut self, q: Rect, out: &mut Vec<Rect>) {
        out.clear();
        self.stamp = self.stamp.wrapping_add(1);
        if self.stamp == 0 {
            // wrap: every `seen` slot looks "current" if left at 0
            self.seen.fill(0);
            self.stamp = 1;
        }
        let cx0 = (q.0 / self.step) as i32;
        let cx1 = (q.2 / self.step) as i32;
        let cy0 = (q.1 / self.step) as i32;
        let cy1 = (q.3 / self.step) as i32;
        for cx in cx0..=cx1 {
            for cy in cy0..=cy1 {
                let Some(i) = self.cell_ix(cx, cy) else {
                    continue;
                };
                for &id in &self.cells[i] {
                    if self.seen[id as usize] != self.stamp {
                        self.seen[id as usize] = self.stamp;
                        out.push(self.rect[id as usize]);
                    }
                }
            }
        }
    }
}

/// One label the schematic wants to write: node index, character count (for
/// width), and whether it is a live value or a signal name.
pub type LabelWant = (usize, usize, bool);

/// Geometry of a placed label — independent of the characters once width is known.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LabelSlot {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// Collect value and signal-name labels, longest first (fewest clean places).
pub fn label_wants(net: &Net, live: &dyn Fn(usize) -> Option<Live>) -> Vec<(usize, String, bool)> {
    let mut want: Vec<(usize, String, bool)> = Vec::new();
    for (i, n) in net.nodes.iter().enumerate() {
        let drawn = !matches!(n.kind, Kind::Dummy);
        if drawn && n.bits > 1 && !matches!(n.kind, Kind::Const | Kind::Output) {
            if let Some(v) = live(i) {
                if !v.text.is_empty() {
                    want.push((i, v.text.clone(), true));
                }
            }
        }
        if drawn && !matches!(n.kind, Kind::Input | Kind::Output | Kind::Const) {
            if let Some(name) = n.sig.as_ref() {
                if !name.is_empty() {
                    want.push((i, name.clone(), false));
                }
            }
        }
    }
    // The longest first: a long label has the fewest clean places to go, so it should get
    // first pick of them rather than be squeezed by its shorter neighbours.
    want.sort_by(|a, b| {
        b.1.chars()
            .count()
            .cmp(&a.1.chars().count())
            .then(a.0.cmp(&b.0))
            .then(a.2.cmp(&b.2))
    });
    want
}

/// Geometry-only placement: width is `chars × 4.6 + 6`, so digit-count-stable
/// values keep the same slots across frames. Each entry of `want` is
/// `(node, chars, is_value)`; successfully placed items return as
/// `(want_index, slot)`.
pub fn place_label_slots(net: &Net, want: &[LabelWant]) -> Vec<(usize, LabelSlot)> {
    // Everything a candidate label could lie on, filed into a grid so each
    // candidate is scored against what lies near it, not against the whole net.
    let step = 64.0;
    let mut wg = Buckets::new(step, net.w, net.h);
    for wr in &net.wires {
        for pr in wr.pts.windows(2) {
            let (a, b) = (pr[0], pr[1]);
            wg.push((a.0.min(b.0), a.1.min(b.1), a.0.max(b.0), a.1.max(b.1)));
        }
    }
    let mut ng = Buckets::new(step, net.w, net.h);
    for m in &net.nodes {
        ng.push(node_rect(m));
    }
    let mut lg = Buckets::new(step, net.w, net.h);
    let mut scratch: Vec<Rect> = Vec::new();
    let mut out: Vec<(usize, LabelSlot)> = Vec::new();
    for (wi, &(node, chars, _value)) in want.iter().enumerate() {
        let (w, h) = (chars as f32 * 4.6 + 6.0, 11.0);
        let o = net.nodes[node].out_pin();
        let mut best: Option<(f32, f32, f32)> = None;
        for (cx, cy) in label_places(net, node, w, h) {
            // A candidate off the paper slides back onto it: a label clipped at
            // the edge belongs to no wire the reader can follow, and every
            // honest place beside the trace it names is on the sheet anyway.
            let cx = cx.clamp(w * 0.5, (net.w - w * 0.5).max(w * 0.5));
            let cy = cy.clamp(h * 0.5, (net.h - h * 0.5).max(h * 0.5));
            let r = (cx - w * 0.5, cy - h * 0.5, cx + w * 0.5, cy + h * 0.5);
            let mut cost = 0.0f32;
            let qr = grow(r, 1.0);
            wg.near_into(qr, &mut scratch);
            for &s in &scratch {
                if seg_hit((s.0, s.1), (s.2, s.3), qr) {
                    cost += ON_TRACE;
                }
            }
            ng.near_into(r, &mut scratch);
            for &m in &scratch {
                if hit(r, m) {
                    cost += ON_SYMBOL;
                }
            }
            lg.near_into(r, &mut scratch);
            for &lr in &scratch {
                if hit(r, lr) {
                    cost += ON_LABEL;
                }
            }
            if !inside(r, net.w, net.h) {
                cost += OFF_SHEET;
            }
            // a label nobody could connect to a wire is a footnote on an empty corner
            let gr = grow(r, 4.0);
            wg.near_into(gr, &mut scratch);
            let beside = scratch.iter().any(|s| seg_hit((s.0, s.1), (s.2, s.3), gr));
            if !beside {
                cost += ORPHAN;
            }
            cost += ((cx - o.0).hypot(cy - o.1)) * REACH;
            if best.is_none_or(|(c, _, _)| cost < c) {
                best = Some((cost, cx, cy));
            }
        }
        let Some((_, x, y)) = best else {
            continue;
        };
        let slot = LabelSlot { x, y, w, h };
        lg.push((
            slot.x - slot.w / 2.0,
            slot.y - slot.h / 2.0,
            slot.x + slot.w / 2.0,
            slot.y + slot.h / 2.0,
        ));
        out.push((wi, slot));
    }
    out
}

/// Attach the collected texts to geometry slots from [`place_label_slots`].
pub fn attach_labels(want: &[(usize, String, bool)], slots: &[(usize, LabelSlot)]) -> Vec<Label> {
    slots
        .iter()
        .filter_map(|&(wi, slot)| {
            let (node, text, value) = want.get(wi)?;
            Some(Label {
                text: text.clone(),
                x: slot.x,
                y: slot.y,
                w: slot.w,
                h: slot.h,
                node: *node,
                value: *value,
            })
        })
        .collect()
}

/// The labels a schematic writes: a value on every wide node with something on it, and the
/// name of every intermediate signal. Each one is placed where it covers the least.
pub fn place_labels(net: &Net, live: &dyn Fn(usize) -> Option<Live>) -> Vec<Label> {
    let want = label_wants(net, live);
    let key: Vec<LabelWant> = want
        .iter()
        .map(|(n, t, v)| (*n, t.chars().count(), *v))
        .collect();
    let slots = place_label_slots(net, &key);
    attach_labels(&want, &slots)
}

/// Fingerprint of a want list for the per-scope label-slot cache.
pub fn label_want_key(want: &[(usize, String, bool)]) -> Vec<LabelWant> {
    want.iter()
        .map(|(n, t, v)| (*n, t.chars().count(), *v))
        .collect()
}

pub fn draw(
    net: &Net,
    c: &mut dyn Canvas,
    th: &Theme,
    bg: Color32,
    live: &dyn Fn(usize) -> Option<Live>,
    labels: &[Label],
) {
    let wire_col = |src: usize, bits: usize| -> Color32 {
        match live(src).and_then(|l| l.high) {
            Some(true) => th.pin_on,
            Some(false) => th.dim,
            None if bits > 1 => th.in_body,
            None => th.dim,
        }
    };
    for w in &net.wires {
        let bits = net.nodes[w.src].bits;
        c.line(
            &w.pts,
            if bits > 1 { 1.8 } else { 1.1 },
            wire_col(w.src, bits),
        );
    }
    for &d in &net.dots {
        c.circle(d, 1.8, Some(th.dim), None);
    }
    let fill = th.box_leaf;
    let ink = th.box_stroke;
    for n in &net.nodes {
        let (x, y, w, h) = (n.x, n.y, n.w, n.h);
        let tx = |p: (f32, f32)| (x + p.0 * n.body_w(), y + p.1 * h);
        let stroke = Some((1.3, ink));
        match n.kind {
            Kind::Dummy => continue,
            Kind::Input => {
                c.poly(
                    &[
                        (x, y),
                        (x + w - 6.0, y),
                        (x + w, y + h / 2.0),
                        (x + w - 6.0, y + h),
                        (x, y + h),
                    ],
                    Some(th.box_node),
                    Some((1.0, th.in_body)),
                );
                c.text(
                    (x + 5.0, y + h / 2.0),
                    &n.label,
                    10.0,
                    th.in_text,
                    Anchor::Left,
                );
            }
            Kind::Output => {
                c.poly(
                    &[
                        (x, y + h / 2.0),
                        (x + 6.0, y),
                        (x + w, y),
                        (x + w, y + h),
                        (x + 6.0, y + h),
                    ],
                    Some(th.box_node),
                    Some((1.0, th.out_body)),
                );
                c.text(
                    (x + 9.0, y + h / 2.0),
                    &n.label,
                    10.0,
                    th.out_text,
                    Anchor::Left,
                );
            }
            Kind::Const => c.text((x + w, y + h / 2.0), &n.label, 9.0, th.dim, Anchor::Right),
            Kind::And | Kind::Nand | Kind::Not | Kind::Buf => {
                let pts: Vec<_> = gate_outline(n.kind).into_iter().map(tx).collect();
                c.poly(&pts, Some(fill), stroke);
            }
            Kind::Or | Kind::Nor | Kind::Xor | Kind::Xnor => {
                let bw = n.body_w();
                let x0 = if n.kind.xor_family() { 0.12 } else { 0.0 };
                let scale = |p: (f32, f32)| (x + (x0 + p.0 * (1.0 - x0)) * bw, y + p.1 * h);
                let outline: Vec<_> = gate_outline(n.kind).into_iter().map(scale).collect();
                c.poly(&outline, Some(fill), None);
                // paint the concave sliver back to the surface colour, then the strokes
                let curve: Vec<_> = back_curve(0.0, 1.0).into_iter().map(scale).collect();
                c.poly(&curve, Some(bg), None);
                let mut edge = outline.clone();
                edge.extend(curve.iter().skip(1));
                c.line(&edge, 1.3, ink);
                if n.kind.xor_family() {
                    let extra: Vec<_> = back_curve(0.0, 0.88)
                        .into_iter()
                        .map(|p| (x + p.0 * bw, y + p.1 * h))
                        .collect();
                    c.line(&extra, 1.3, ink);
                }
            }
            Kind::Mux => {
                c.poly(
                    &[
                        (x, y),
                        (x + w, y + h * 0.18),
                        (x + w, y + h * 0.82),
                        (x, y + h),
                    ],
                    Some(fill),
                    stroke,
                );
                c.text((x + w * 0.62, y + 9.0), "MUX", 7.0, th.dim, Anchor::Center);
            }
            Kind::Block => {
                c.poly(
                    &[(x, y), (x + w, y), (x + w, y + h), (x, y + h)],
                    Some(fill),
                    stroke,
                );
                c.text(
                    (x + w / 2.0, y + h / 2.0),
                    &n.label,
                    11.0,
                    th.box_label,
                    Anchor::Center,
                );
            }
            Kind::Concat => {
                // The join funnel: the tall left edge is where the parts come
                // in, each pin labelled with the output bits it carries; the
                // narrow right edge is the one bus they become. Replication is
                // the same symbol with its copy count inside.
                c.poly(
                    &[
                        (x, y),
                        (x + w, y + h * 0.18),
                        (x + w, y + h * 0.82),
                        (x, y + h),
                    ],
                    Some(fill),
                    stroke,
                );
                if !n.label.is_empty() {
                    c.text(
                        (x + w * 0.52, y + h / 2.0),
                        &n.label,
                        9.0,
                        th.box_label,
                        Anchor::Center,
                    );
                }
            }
            Kind::Slice => {
                // A smaller funnel: the wide bus in on the left, the labelled
                // window out on the right. The label is never cut — the window
                // is the whole point of the symbol.
                c.poly(
                    &[
                        (x, y),
                        (x + w, y + h * 0.22),
                        (x + w, y + h * 0.78),
                        (x, y + h),
                    ],
                    Some(th.box_node),
                    Some((1.0, th.dim)),
                );
                c.text(
                    (x + w * 0.54, y + h / 2.0),
                    &n.label,
                    9.0,
                    th.box_label,
                    Anchor::Center,
                );
            }
            Kind::Tap => {
                c.poly(
                    &[(x, y), (x + w, y), (x + w, y + h), (x, y + h)],
                    Some(th.box_node),
                    Some((1.0, th.dim)),
                );
                c.text(
                    (x + w / 2.0, y + h / 2.0),
                    &n.label,
                    9.0,
                    th.box_label,
                    Anchor::Center,
                );
            }
            Kind::Dff => {
                c.poly(
                    &[(x, y), (x + w, y), (x + w, y + h), (x, y + h)],
                    Some(fill),
                    stroke,
                );
                c.text(
                    (x + w - 5.0, y + 10.0),
                    "Q",
                    10.0,
                    th.out_text,
                    Anchor::Right,
                );
            }
        }
        if n.kind.inverted() {
            c.circle(
                (x + w - BUBBLE / 2.0, y + h / 2.0),
                BUBBLE / 2.0 - 0.3,
                Some(bg),
                Some((1.3, ink)),
            );
        }
        if n.kind.is_gate() && !n.label.is_empty() {
            c.text(
                (x + n.body_w() * 0.5, y + h / 2.0),
                &n.label,
                8.0,
                th.dim,
                Anchor::Center,
            );
        }
        for (k, l) in n.pin_labels.iter().enumerate() {
            let p = n.in_pin(k);
            if n.kind == Kind::Dff && k == 1 {
                c.poly(
                    &[(p.0, p.1 - 5.0), (p.0 + 7.0, p.1), (p.0, p.1 + 5.0)],
                    None,
                    Some((1.0, ink)),
                );
            } else if !l.is_empty() && matches!(n.kind, Kind::Mux | Kind::Dff | Kind::Concat) {
                c.text((p.0 + 3.0, p.1), l, 8.0, th.dim, Anchor::Left);
            }
        }
    }
    // Values and signal names last, at the places the caller worked out. Written at
    // the pin they come out of, a value sits on the trace it explains and on whatever else
    // crosses that corner -- another net, the outline of the symbol it belongs to, the
    // label of its neighbour. The reader takes that as a wire that changed shape.
    for l in labels {
        c.text(
            (l.x, l.y),
            &l.text,
            8.0,
            if l.value { th.in_text } else { th.dim },
            Anchor::Center,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ast::GenItem, lexer, parser};

    fn paint(
        net: &Net,
        c: &mut dyn Canvas,
        th: &Theme,
        bg: Color32,
        live: &dyn Fn(usize) -> Option<Live>,
    ) {
        let labels = place_labels(net, live);
        draw(net, c, th, bg, live, &labels);
    }

    fn source(sv: &str) -> Source {
        let mut p = parser::Parser::new(lexer::tokenize(sv), "test.sv");
        let design = p.parse_design();
        let m = design.modules.into_iter().next().expect("module");
        let mut s = Source::default();
        for it in m.items {
            match it {
                GenItem::Assign(l, r) => s.assigns.push((l, r)),
                GenItem::Always(a) => s.always.push(a),
                GenItem::Initial(st) => s.initials.push(st),
                GenItem::Decl { name, ty, .. } => {
                    let w = if ty.dims.is_empty() { 1 } else { 8 };
                    s.widths.insert(name, w);
                }
                _ => {}
            }
        }
        s
    }

    fn net(sv: &str) -> Net {
        build(&source(sv)).expect("schematic")
    }

    /// The same, through the real front end — elaborated scope and all — because the
    /// hand-built `Source` above does not know the width of a port written in the ANSI
    /// header, and a fold that sizes a mux from a select's width needs it.
    fn net_of(sv: &str, top: &str) -> Net {
        let mut p = parser::Parser::new(lexer::tokenize(sv), "test.sv");
        let design = p.parse_design();
        assert!(p.errors.is_empty(), "parse errors: {:?}", p.errors);
        let mut sim = Sim::new(design);
        sim.build(top);
        from_scope(&sim, sim.top, true, 0.0).expect("schematic")
    }

    fn count(n: &Net, k: Kind) -> usize {
        n.nodes.iter().filter(|x| x.kind == k).count()
    }

    /// The id scheme on real schematics: signal-named components get
    /// `kind:sig`, an id two components share gets `#k`, and an unnamed
    /// internal gate falls back to its kind. Every id is one token — no
    /// whitespace — so it survives the comment round trip.
    #[test]
    fn component_ids_name_the_signal_or_fall_back_to_the_kind() {
        let mux = net_of(
            "module m(input s, input a, input b, output y); assign y = s ? a : b; endmodule",
            "m",
        );
        assert!(mux.ids.iter().any(|i| i == "mux:y"), "got {:?}", mux.ids);
        assert!(mux.ids.iter().any(|i| i == "in:a"), "got {:?}", mux.ids);
        assert!(mux.ids.iter().any(|i| i == "out:y"), "got {:?}", mux.ids);
        assert_eq!(mux.ids.len(), mux.nodes.len(), "one id per drawn symbol");
        assert!(mux.ids.iter().all(|i| i.split_whitespace().count() == 1));

        // A register written from two always blocks is two flip-flops sharing
        // the signal name: the collision is numbered, not swallowed.
        let two = net_of(
            "module m(input ck, input a, input b, output reg [1:0] q); \
             always @(posedge ck) q[0] <= a; \
             always @(posedge ck) q[1] <= b; endmodule",
            "m",
        );
        let dffs: Vec<&String> = two.ids.iter().filter(|i| i.starts_with("dff:q")).collect();
        assert_eq!(dffs.len(), count(&two, Kind::Dff), "got {:?}", two.ids);
        assert!(dffs.iter().any(|i| *i == "dff:q#0"), "got {:?}", two.ids);
        assert!(dffs.iter().any(|i| *i == "dff:q#1"), "got {:?}", two.ids);

        // Unnamed internal gates carry their kind; ids stay unique overall.
        let deep = net_of(
            "module m(input a, input b, input c, output y); assign y = (a & b) & (a & c); endmodule",
            "m",
        );
        let mut uniq = deep.ids.clone();
        uniq.sort();
        uniq.dedup();
        assert_eq!(uniq.len(), deep.ids.len(), "ids are unique: {:?}", deep.ids);
    }

    /// The whole point of the scheme: ids do not move when the drawing does.
    /// A different fold plan rearranges columns and a `gplace` offset shoves
    /// symbols around; neither may renumber a symbol.
    #[test]
    fn component_ids_survive_relayout_and_offsets() {
        let src = "module m(input ck, input en, input [3:0] d, output reg [3:0] q); \
                   always @(posedge ck) if (en) q <= d; endmodule";
        let mut p = parser::Parser::new(lexer::tokenize(src), "t.sv");
        let design = p.parse_design();
        assert!(p.errors.is_empty(), "{:?}", p.errors);
        let mut sim = Sim::new(design);
        sim.build("m");
        let plain = from_scope(&sim, sim.top, true, 0.0).expect("schematic");
        let wide = from_scope(&sim, sim.top, true, 1.4).expect("folded schematic");
        assert_eq!(plain.ids, wide.ids, "a fold plan does not renumber");
        let over: HashMap<String, (f32, f32)> =
            [("dff:q".to_string(), (40.0, 25.0))].into_iter().collect();
        let off = from_scope_place(&sim, sim.top, true, 0.0, &over).expect("placed schematic");
        assert_eq!(plain.ids, off.ids, "an offset does not renumber");
    }

    /// A placed symbol moves, and its wires move with it: routing runs after
    /// the override, from the pins as they landed. The sheet grows to contain
    /// what was shoved toward the margin.
    #[test]
    fn a_placed_component_moves_and_its_wires_follow() {
        let src = "module m(input s, input a, input b, output y); assign y = s ? a : b; endmodule";
        let mut p = parser::Parser::new(lexer::tokenize(src), "t.sv");
        let design = p.parse_design();
        assert!(p.errors.is_empty(), "{:?}", p.errors);
        let mut sim = Sim::new(design);
        sim.build("m");
        let plain = from_scope(&sim, sim.top, true, 0.0).expect("schematic");
        let k = plain
            .ids
            .iter()
            .position(|i| i == "mux:y")
            .expect("the mux is named");
        let over: HashMap<String, (f32, f32)> =
            [("mux:y".to_string(), (30.0, 15.0))].into_iter().collect();
        let moved = from_scope_place(&sim, sim.top, true, 0.0, &over).expect("placed schematic");
        let near =
            |a: (f32, f32), b: (f32, f32)| (a.0 - b.0).abs() < 0.01 && (a.1 - b.1).abs() < 0.01;
        assert!(
            near(
                (moved.nodes[k].x - 30.0, moved.nodes[k].y - 15.0),
                (plain.nodes[k].x, plain.nodes[k].y)
            ),
            "the symbol itself moved: {:?} -> {:?}",
            (plain.nodes[k].x, plain.nodes[k].y),
            (moved.nodes[k].x, moved.nodes[k].y)
        );
        for pin in 0..moved.nodes[k].ins.len() {
            let want = moved.nodes[k].in_pin(pin);
            assert!(
                moved
                    .wires
                    .iter()
                    .any(|w| w.pts.last().is_some_and(|p| near(*p, want))),
                "wire {pin} did not follow the pin to {want:?}"
            );
        }
        assert!(moved.w >= plain.w, "the sheet widened to contain it");
    }

    #[test]
    fn a_concatenation_names_the_bits_each_pin_carries() {
        // The join funnel replaces the anonymous `{ }` box: every pin says
        // which output bits ride on it, MSB first like the source spells it.
        let n = net_of(
            "module m(input [3:0] a, input [1:0] s, input en, output [10:0] y);\n\
             \x20 assign y = {a, s, en, 4'd9};\nendmodule\n",
            "m",
        );
        assert_eq!(count(&n, Kind::Concat), 1, "one funnel, not a block box");
        let c = n.nodes.iter().find(|x| x.kind == Kind::Concat).unwrap();
        assert_eq!(c.pin_labels, ["[10:7]", "[6:5]", "[4]", "[3:0]"]);
        assert_eq!(c.bits, 11, "4 + 2 + 1 + 4 — the width the wire becomes");
    }

    #[test]
    fn a_replication_is_one_funnel_marked_with_its_copy_count() {
        let n = net_of(
            "module m(input en, output [3:0] y);\n\x20 assign y = {4{en}};\nendmodule\n",
            "m",
        );
        assert_eq!(count(&n, Kind::Concat), 1);
        let c = n.nodes.iter().find(|x| x.kind == Kind::Concat).unwrap();
        assert_eq!(c.ins.len(), 1, "one input repeated, not four boxes");
        assert_eq!(c.label, "×4");
        assert_eq!(c.pin_labels, ["[3:0]"]);
        assert_eq!(c.bits, 4);
    }

    #[test]
    fn a_bit_slice_keeps_its_window_and_says_how_wide_it_is() {
        let n = net_of(
            "module m(input [7:0] v, output [3:0] lo, output [2:0] mid);\n\
             \x20 assign lo = v[3:0];\n\x20 assign mid = v[5 +: 3];\nendmodule\n",
            "m",
        );
        let slices: Vec<(&str, usize)> = n
            .nodes
            .iter()
            .filter(|x| x.kind == Kind::Slice)
            .map(|x| (x.label.as_str(), x.bits))
            .collect();
        assert!(
            slices.contains(&("[3:0]", 4)) && slices.contains(&("[5+:3]", 3)),
            "{slices:?}"
        );
    }

    #[test]
    fn a_long_slice_label_is_never_cut_to_fit() {
        // `short(_, 12)` used to turn `[top_idx-1:top_idx-8]` into
        // `[top_idx-1:` — a window with the right edge deleted names nothing.
        let n = net_of(
            "module m(input [15:0] v, input [7:0] top_idx, output [7:0] w);\n\
             \x20 assign w = v[top_idx-1:top_idx-8];\nendmodule\n",
            "m",
        );
        let s = n.nodes.iter().find(|x| x.kind == Kind::Slice).unwrap();
        assert_eq!(s.label, "[(top_idx - 1):(top_idx - 8)]");
    }

    #[test]
    fn a_concat_part_of_unknown_width_gets_its_spelling_not_a_guessed_range() {
        // `a + b` is context-determined: the schematic does not know its width,
        // so the pin says `a + b` instead of inventing `[7:4]`.
        let n = net_of(
            "module m(input [3:0] a, input [3:0] b, output [7:0] y);\n\
             \x20 assign y = {a + b, a};\nendmodule\n",
            "m",
        );
        let c = n.nodes.iter().find(|x| x.kind == Kind::Concat).unwrap();
        assert_eq!(c.pin_labels.len(), 2);
        assert!(
            c.pin_labels.iter().all(|l| !l.starts_with('[')),
            "no ranges without widths: {:?}",
            c.pin_labels
        );
        assert!(c.pin_labels[0].contains('+'), "{:?}", c.pin_labels);
    }

    #[test]
    fn large_schematic_keeps_every_output_and_its_sources() {
        let mut src = Source::default();
        for i in 0..80 {
            src.assigns.push((
                Expr::Id(format!("y{i}")),
                Expr::Bin(
                    "+",
                    Box::new(Expr::Id("a".into())),
                    Box::new(Expr::Id("b".into())),
                ),
            ));
        }
        let n = build(&src).expect("large schematic is summarized, not omitted");
        assert_eq!(count(&n, Kind::Output), 80);
        assert_eq!(count(&n, Kind::Block), 80);
        for output in n.nodes.iter().filter(|node| node.kind == Kind::Output) {
            let block = &n.nodes[output.ins[0]];
            assert_eq!(
                block.label, output.label,
                "the box is named for the signal it drives"
            );
            let mut names: Vec<_> = block
                .ins
                .iter()
                .map(|&i| n.nodes[i].sig.as_deref().unwrap())
                .collect();
            names.sort_unstable();
            assert_eq!(names, ["a", "b"]);
        }
    }

    #[test]
    fn summary_handles_cycles_and_marks_registers() {
        let mut input = Node::new(Kind::Input, "clk", vec![]);
        input.sig = Some("clk".into());
        let ff = Node::new(Kind::Dff, "", vec![1, 0]);
        let output = Node::new(Kind::Output, "q", vec![1]);
        let orig = vec![input, ff, output];
        let nodes = summarize(&orig, &HashMap::new());
        assert_eq!(nodes.len(), 3);
        // the box says which signal it is; the hover text says it is a register
        assert_eq!(nodes[1].label, "q");
        assert_eq!(nodes[1].ins, [0]);
        assert_eq!(nodes[2].ins, [1]);
        let mut net = layout(nodes, 0.0);
        // what `build` keeps for click-through, and what the note counts
        net.detail_nodes = Some(orig);
        let q = net
            .nodes
            .iter()
            .position(|n| n.summary_target.is_some())
            .unwrap();
        assert_eq!(
            net.summary_note(q).as_deref(),
            Some("everything that drives q: 1 register. Click to inspect it."),
            "the register/logic difference is not lost, only moved"
        );
    }

    /// A board of boxes called "logic summary" is unreadable; a board of boxes
    /// called `state`, `y`, `carry` is a map of the module.
    #[test]
    fn a_summary_box_is_named_for_the_signal_it_drives() {
        let mut src = Source::default();
        for i in 0..80 {
            src.assigns.push((
                Expr::Id(if i == 0 {
                    "state".into()
                } else {
                    format!("flag_{i}_from_a_longish_name")
                }),
                Expr::Bin(
                    "+",
                    Box::new(Expr::Id("a".into())),
                    Box::new(Expr::Id(if i == 0 {
                        "b".into()
                    } else {
                        format!("c{i}").into()
                    })),
                ),
            ));
        }
        let n = build(&src).expect("summarized");
        let blocks: Vec<&str> = n
            .nodes
            .iter()
            .filter(|x| x.kind == Kind::Block)
            .map(|x| x.label.as_str())
            .collect();
        assert!(blocks.contains(&"state"), "{:?}", &blocks[..4]);
        assert!(
            !blocks.iter().any(|b| *b == "logic summary"),
            "no box is left with the generic name"
        );
        assert!(
            blocks.iter().all(|b| b.chars().count() <= 15),
            "a long signal name is shortened so the box still fits: {blocks:?}"
        );
        let at = n.nodes.iter().position(|x| x.label == "state").unwrap();
        assert_eq!(
            n.summary_note(at).as_deref(),
            Some("everything that drives state: 1 operation. Click to inspect it.")
        );
    }

    #[test]
    fn summary_uses_named_intermediate_signal_as_a_boundary() {
        let input = Node::new(Kind::Input, "a", vec![]);
        let mut intermediate = Node::new(Kind::Block, "+", vec![0]);
        intermediate.sig = Some("sum".into());
        let next = Node::new(Kind::Not, "", vec![1]);
        let mut output = Node::new(Kind::Output, "y", vec![2]);
        output.sig = Some("y".into());
        let nodes = summarize(
            &[input, intermediate, next, output],
            &HashMap::from([("sum".into(), 16)]),
        );
        assert_eq!(nodes[0].sig.as_deref(), Some("sum"));
        assert_eq!(nodes[0].bits, 16);
        assert_eq!(nodes[1].ins, [0]);
    }

    #[test]
    fn summary_drilldown_preserves_selected_output_logic_and_boundaries() {
        let mut src = Source::default();
        for i in 0..80 {
            src.assigns.push((
                Expr::Id(format!("y{i}")),
                Expr::Bin(
                    "+",
                    Box::new(Expr::Id("a".into())),
                    Box::new(Expr::Id("b".into())),
                ),
            ));
        }
        let net = build(&src).unwrap();
        let block = net
            .nodes
            .iter()
            .position(|n| n.summary_target.is_some() && n.sig.as_deref() == Some("y42"))
            .unwrap();
        let detail = summary_detail(&net, block).unwrap();
        assert_eq!(count(&detail, Kind::Output), 1);
        assert!(
            detail
                .nodes
                .iter()
                .any(|n| n.kind == Kind::Output && n.sig.as_deref() == Some("y42"))
        );
        assert!(
            detail
                .nodes
                .iter()
                .any(|n| n.kind == Kind::Block && n.label == "+")
        );
        assert!(
            detail
                .nodes
                .iter()
                .any(|n| n.kind == Kind::Input && n.sig.as_deref() == Some("a"))
        );
        assert!(
            detail
                .nodes
                .iter()
                .any(|n| n.kind == Kind::Input && n.sig.as_deref() == Some("b"))
        );
        assert!(
            detail
                .nodes
                .iter()
                .all(|n| n.ins.iter().all(|&i| i < detail.nodes.len()))
        );
        assert!(summary_detail(&net, net.nodes.len()).is_none());
        assert!(summary_detail(&detail, 0).is_none());
    }

    #[test]
    fn drilldown_keeps_register_and_stops_at_named_signal() {
        let input = Node::new(Kind::Input, "a", vec![]);
        let mut boundary = Node::new(Kind::Block, "+", vec![0]);
        boundary.sig = Some("source".into());
        let mut ff = Node::new(Kind::Dff, "", vec![1]);
        ff.sig = Some("q".into());
        let mut out = Node::new(Kind::Output, "q", vec![2]);
        out.sig = Some("q".into());
        let nodes = vec![input, boundary, ff, out];
        let mut net = layout(
            summarize(&nodes, &HashMap::from([("source".into(), 16)])),
            0.0,
        );
        net.detail_nodes = Some(nodes);
        let block = net
            .nodes
            .iter()
            .position(|n| n.summary_target.is_some())
            .unwrap();
        let detail = summary_detail(&net, block).unwrap();
        assert_eq!(count(&detail, Kind::Dff), 1);
        assert_eq!(count(&detail, Kind::Block), 0);
        let term = detail
            .nodes
            .iter()
            .find(|n| n.sig.as_deref() == Some("source"))
            .unwrap();
        assert_eq!((term.kind, term.bits), (Kind::Input, 16));
    }

    /// A summary of a busy module used to stack every driven signal into one
    /// column, so a chip with 60 signals stood nearly 5000 units on 700 wide —
    /// a ribbon, not a picture. With a target aspect the level columns fold
    /// into a grid of columns that lands near square, keeping the same flow.
    #[test]
    fn a_summary_that_becomes_a_tall_ribbon_is_folded_toward_the_target_aspect() {
        let mut sv = String::from(
            "module t(input [3:0] s, input [3:0] r, input [3:0] k, input [3:0] m, output [3:0] y0,",
        );
        for i in 1..60 {
            sv += &format!(" output [3:0] y{i},");
        }
        sv.pop(); // the trailing comma becomes the port list's `)`
        sv.push(')');
        sv.push_str(";\n");
        for i in 0..60 {
            sv += &format!(" assign y{i} = s ^ r ^ k ^ m ^ 4'h{i:x};\n");
        }
        sv.push_str("endmodule\n");
        let src = source(&sv);
        let ribbon = build_with(&src, true, 0.0).expect("a schematic");
        let square = build_with(&src, true, 1.4).expect("a folded schematic");
        assert!(ribbon.is_summarized(), "60 driven signals summarize");
        let ar = |n: &Net| n.w / n.h.max(1.0);
        let off = |n: &Net| (ar(n) / 1.4f32).ln().abs();
        assert!(
            off(&square) + 0.3 < off(&ribbon),
            "folding should close the aspect gap: ribbon {:.2} ({:.0}x{:.0}) \
             folded {:.2} ({:.0}x{:.0})",
            ar(&ribbon),
            ribbon.w,
            ribbon.h,
            ar(&square),
            square.w,
            square.h
        );
        assert!(
            square.h < ribbon.h * 0.7,
            "the stack must come down: {:.0} -> {:.0}",
            ribbon.h,
            square.h
        );
        assert!(square.w > ribbon.w, "and the sheet spreads out to meet it");
        // every drawn node still lands inside the sheet
        for n in &square.nodes {
            assert!(n.x >= 0.0 && n.y >= 0.0 && n.x + n.w <= square.w + 1.0);
        }
    }

    /// A schematic that is already near the target keeps the plain one-column-
    /// per-level flow: the fold only happens when it honestly improves shape.
    #[test]
    fn an_already_square_schematic_keeps_its_plain_columns() {
        let src = source(
            "module m(input a, input b, output y, output z); \
                          assign y = a & b; assign z = a | b; endmodule",
        );
        let plain = build_with(&src, true, 0.0).expect("logic");
        let aimed = build_with(&src, true, 1.4).expect("logic");
        assert_eq!((plain.w, plain.h), (aimed.w, aimed.h));
    }

    #[test]
    fn and_gate_from_assign() {
        let n = net("module m(input a, input b, output y); assign y = a & b; endmodule");
        assert_eq!(
            (
                count(&n, Kind::Input),
                count(&n, Kind::And),
                count(&n, Kind::Output)
            ),
            (2, 1, 1)
        );
        let and = n.nodes.iter().find(|x| x.kind == Kind::And).unwrap();
        assert_eq!(and.ins.len(), 2);
    }

    #[test]
    fn negated_gate_is_fused_into_nand() {
        let n = net("module m(input a, input b, output y); assign y = ~(a & b); endmodule");
        assert_eq!(count(&n, Kind::Nand), 1);
        assert_eq!(count(&n, Kind::Not), 0);
        assert_eq!(count(&n, Kind::And), 0);
    }

    #[test]
    fn negating_a_plain_signal_uses_an_inverter() {
        let n = net("module m(input a, output y); assign y = ~a; endmodule");
        assert_eq!(count(&n, Kind::Not), 1);
    }

    #[test]
    fn chained_operators_become_one_wide_gate() {
        let n =
            net("module m(input a, input b, input c, output y); assign y = a | b | c; endmodule");
        assert_eq!(count(&n, Kind::Or), 1);
        assert_eq!(
            n.nodes
                .iter()
                .find(|x| x.kind == Kind::Or)
                .unwrap()
                .ins
                .len(),
            3
        );
    }

    #[test]
    fn xor_and_xnor_are_distinct_symbols() {
        let n = net(
            "module m(input a, input b, output y, output z); assign y = a ^ b; assign z = ~(a ^ b); endmodule",
        );
        assert_eq!((count(&n, Kind::Xor), count(&n, Kind::Xnor)), (1, 1));
    }

    #[test]
    fn ternary_becomes_a_two_input_mux_with_select() {
        let n =
            net("module m(input s, input a, input b, output y); assign y = s ? a : b; endmodule");
        let mux = n.nodes.iter().find(|x| x.kind == Kind::Mux).unwrap();
        assert_eq!(mux.ins.len(), 3);
        assert_eq!(mux.pin_labels.last().map(String::as_str), Some("S"));
    }

    /// The `assign` form of the case ladder: five `sel == k` arms are one pick with
    /// the numbers written on its inputs — not five comparators, five constants and a
    /// chain of two-way picks the reader has to reassemble in their head.
    #[test]
    fn a_ternary_ladder_folds_into_one_multiplexer_with_its_labels_on_the_inputs() {
        let n = net_of(
            "module m(input [2:0] sel, input [7:0] a, b, c, d, e, output [7:0] out); \
             assign out = (sel == 3'b000) ? a : (sel == 3'b001) ? b : (sel == 3'b010) ? c : \
             (sel == 3'b011) ? d : (sel == 3'b100) ? e : 8'd0; \
             endmodule",
            "m",
        );
        assert_eq!(count(&n, Kind::Mux), 1, "one pick for the whole ladder");
        assert_eq!(
            compares(&n),
            0,
            "the equalities became pin labels, not comparators"
        );
        let mux = n.nodes.iter().find(|x| x.kind == Kind::Mux).unwrap();
        // eight input numbers (five labelled, three the else value's), plus the select
        assert_eq!(mux.ins.len(), 9, "{:?}", mux.pin_labels);
        assert_eq!(
            &mux.pin_labels[..5],
            ["3'b000", "3'b001", "3'b010", "3'b011", "3'b100"],
            "each arm's number names the input it drives"
        );
        assert_eq!(&mux.pin_labels[5..8], ["-", "-", "-"], "the rest default");
        assert_eq!(mux.pin_labels.last().map(String::as_str), Some("S"));
        // the select pin carries the select itself, kept as wide as the source wrote it
        let s_pin = n.nodes[mux.ins[8]].kind == Kind::Input;
        assert!(s_pin, "the select arrives as the signal, not a reduced bit");
    }

    /// A ladder that only partly matches still folds its matched part: what remains —
    /// here, a plain condition test — becomes the default input, one node shared by
    /// every number with no arm of its own.
    #[test]
    fn a_ladder_that_only_partly_matches_folds_the_part_that_matches() {
        let n = net_of(
            "module m(input [1:0] s, input a, b, c, d, output y); \
             assign y = (s == 2'd0) ? a : (s == 2'd1) ? b : (c > d) ? c : d; endmodule",
            "m",
        );
        // the folded ladder, plus the one two-way pick the leftover ternary still draws
        assert_eq!(count(&n, Kind::Mux), 2);
        let mux = n
            .nodes
            .iter()
            .find(|x| x.kind == Kind::Mux && x.pin_labels.len() == 5)
            .unwrap();
        assert_eq!(&mux.pin_labels[..4], ["2'd0", "2'd1", "-", "-"]);
        assert_eq!(mux.ins[2], mux.ins[3], "the default is one node, not two");
    }

    /// How many `==` symbols the drawing has.
    fn compares(n: &Net) -> usize {
        n.nodes
            .iter()
            .filter(|x| x.kind == Kind::Block && x.label == "==")
            .count()
    }

    /// The ask: the arms of a `case` are one multiplexer, the way synthesis maps them — not
    /// a comparator, a constant and a two-way pick per arm, which the reader then has to
    /// reassemble in their head to find the one four-input pick underneath. The labels do not
    /// disappear in the process: they move to the inputs they choose.
    #[test]
    fn a_case_is_folded_into_one_multiplexer_with_its_labels_on_the_inputs() {
        let n = net_of(
            "module m(input [1:0] s, input a, input b, output logic y); \
             always_comb case (s) 2'd0: y = a; 2'd1: y = b; default: y = 1'b0; endcase \
             endmodule",
            "m",
        );
        assert_eq!(count(&n, Kind::Mux), 1, "one pick for the whole case");
        let mux = n.nodes.iter().find(|x| x.kind == Kind::Mux).unwrap();
        // four input numbers (two of them the default's), plus the select
        assert_eq!(mux.ins.len(), 5, "{:?}", mux.pin_labels);
        assert_eq!(
            mux.pin_labels.last().map(String::as_str),
            Some("S"),
            "the last pin is the select"
        );
        assert_eq!(
            &mux.pin_labels[..4],
            ["2'd0", "2'd1", "-", "-"],
            "every arm on the input its label numbers, the unlabelled numbers on the default"
        );
        assert_eq!(
            compares(&n),
            0,
            "no comparator per arm once the labels are inputs"
        );
        assert_eq!(
            count(&n, Kind::Or),
            0,
            "and the select is never folded into `is it nonzero`: that bit cannot choose four arms"
        );
    }

    /// `sample.sv`: four arms on a 2-bit select, no default. One 4-input pick, with the four
    /// labels written on the inputs they choose.
    #[test]
    fn a_four_arm_case_is_one_pick_with_four_labels() {
        let n = net_of(
            "module mux_case(input [1:0] sel, input a, b, c, d, output reg y); \
             always @(*) case (sel) 2'b00: y = a; 2'b01: y = b; 2'b10: y = c; \
             2'b11: y = d; endcase endmodule",
            "mux_case",
        );
        assert_eq!(count(&n, Kind::Mux), 1, "one multiplexer, not a chain");
        let mux = n.nodes.iter().find(|x| x.kind == Kind::Mux).unwrap();
        assert_eq!(mux.ins.len(), 5, "four data inputs and the select");
        for lab in ["2'b00", "2'b01", "2'b10", "2'b11"] {
            assert!(
                mux.pin_labels.iter().any(|l| l == lab),
                "the label {lab} belongs on the input it chooses: {:?}",
                mux.pin_labels
            );
        }
        assert_eq!(compares(&n), 0);
        assert_eq!(count(&n, Kind::Or), 0);
        let src = |k: usize| n.nodes[mux.ins[k]].label.as_str();
        assert_eq!(
            (src(0), src(1), src(2), src(3)),
            ("a", "b", "c", "d"),
            "an arm's value has to sit on the input its label numbers"
        );
    }

    /// A `case` and the `if` ladder that says the same thing draw the same circuit — which
    /// is also why both are folded: a fold applied to one spelling and not the other would
    /// put the two back into different pictures.
    #[test]
    fn a_case_and_the_equivalent_if_ladder_draw_the_same_logic() {
        let c = net(
            "module m(input [1:0] sel, input a, b, c, d, output reg y); \
             always @(*) case (sel) 2'b00: y = a; 2'b01: y = b; 2'b10: y = c; \
             default: y = d; endcase endmodule",
        );
        let i = net(
            "module m(input [1:0] sel, input a, b, c, d, output reg y); \
             always @(*) if (sel == 2'b00) y = a; else if (sel == 2'b01) y = b; \
             else if (sel == 2'b10) y = c; else y = d; endmodule",
        );
        for k in [
            Kind::Block,
            Kind::Mux,
            Kind::Const,
            Kind::Input,
            Kind::Output,
        ] {
            assert_eq!(
                count(&c, k),
                count(&i, k),
                "a `case` and its `if` ladder disagree about {k:?}"
            );
        }
        assert_eq!(count(&c, Kind::Mux), 1, "both fold to one pick");
        let labels = |n: &Net| {
            let m = n.nodes.iter().find(|x| x.kind == Kind::Mux).unwrap();
            m.pin_labels.clone()
        };
        assert_eq!(
            labels(&c),
            labels(&i),
            "and put the same words on the same pins"
        );
    }

    /// The select of a folded mux is the case expression, kept as wide as the source wrote
    /// it. Collapsing `sel [1:0]` to a single bit — which is what the first version of this
    /// drawing did, by handing the case expression to `pred` — cannot choose four arms, and
    /// the mux underneath would be lying about what decides it.
    #[test]
    fn a_folded_case_selects_with_the_case_expression_not_a_bit_of_it() {
        let n = net_of(
            "module mux_case(input [1:0] sel, input a, b, c, d, output reg y); \
             always @(*) case (sel) 2'b00: y = a; 2'b01: y = b; 2'b10: y = c; \
             2'b11: y = d; endcase endmodule",
            "mux_case",
        );
        let mux = n.nodes.iter().find(|x| x.kind == Kind::Mux).unwrap();
        let sel = &n.nodes[*mux.ins.last().unwrap()];
        assert!(
            matches!(sel.kind, Kind::Input | Kind::Tap),
            "the select pin is driven by the select itself, not by a reduction of it: {:?}",
            sel.kind
        );
        assert!(
            sel.label.starts_with("sel"),
            "and it is still the select the source named: {}",
            sel.label
        );
        assert_eq!(
            count(&n, Kind::Or),
            0,
            "no OR reducing the select to a single bit anywhere in it"
        );
    }

    /// A `case` that may match nothing keeps a latch, and the fold has to show that rather
    /// than pretend the labels were dense: the numbers with no arm of their own sit on the
    /// signal's own value.
    #[test]
    fn a_folded_case_with_a_hole_holds_what_it_had() {
        let n = net_of(
            "module m(input [1:0] sel, input a, b, output reg y); \
             always @(*) case (sel) 2'b00: y = a; 2'b01: y = b; endcase endmodule",
            "m",
        );
        let mux = n.nodes.iter().find(|x| x.kind == Kind::Mux).unwrap();
        assert_eq!(mux.ins.len(), 5, "the two holes still get inputs");
        assert_eq!(
            &mux.pin_labels[..4],
            ["2'b00", "2'b01", "-", "-"],
            "and say so on the pin"
        );
        assert_eq!(
            mux.ins[2], mux.ins[3],
            "both unlabelled numbers are driven by the same thing: the value it already had"
        );
        assert_ne!(
            mux.ins[2], mux.ins[0],
            "which is not the same thing as arm 0"
        );
    }

    /// Not every `case` is a multiplexer. A label with a wildcard in it is not an input
    /// number, and labels far apart need a decoder in front of the pick — in both cases the
    /// honest drawing goes back to spelling out the comparison the source makes.
    #[test]
    fn a_case_that_is_not_a_multiplexer_keeps_its_comparators() {
        // A `z` digit is not an input number, whatever the keyword: this label cannot be
        // input 9 of anything, and a mask is the honest drawing instead.
        let wild = net("module m(input [3:0] sel, input a, b, output reg y); \
             always @(*) casez (sel) 4'b1z01: y = a; 4'b0000: y = b; endcase endmodule");
        assert!(
            compares(&wild) >= 1,
            "a wildcard label is a comparison, not an input number"
        );
        assert!(
            count(&wild, Kind::Mux) >= 2,
            "so the arms chain instead of folding: {}",
            count(&wild, Kind::Mux)
        );
        // two arms out of sixteen numbers: that is a decoder and a mux, and sixteen inputs
        // would be a taller symbol than the two arms it is explaining
        let sparse = net("module m(input [3:0] sel, input a, b, output reg y); \
             always @(*) case (sel) 4'd0: y = a; 4'd8: y = b; endcase endmodule");
        assert!(
            compares(&sparse) >= 2,
            "sparse labels are compared, not indexed"
        );
    }

    /// A wildcard arm is drawn the way synthesis builds it: the select and the label are both
    /// OR-ed with a mask that is 1 exactly where the design wrote `x`, `z` or `?`, and the
    /// result is compared. A plain `case` label that merely *looks* the same gets no mask,
    /// because none of its bits is being excused.
    #[test]
    fn a_wildcard_arm_is_drawn_with_a_mask_over_the_bits_it_does_not_test() {
        let zed = net_of(
            "module m(input [3:0] sel, input a, b, output reg y); \
             always @(*) casez (sel) 4'b1z01: y = a; 4'b00z0: y = b; endcase endmodule",
            "m",
        );
        let consts = |n: &Net| -> Vec<String> {
            n.nodes
                .iter()
                .filter(|x| x.kind == Kind::Const)
                .map(|x| x.label.clone())
                .collect()
        };
        let seen = consts(&zed);
        // `4'b1z01` has its hole at bit 2, so the mask is 0100 and the label is carried with
        // that bit set: `sel|0100 == 1101` agrees on the hole and compares the rest.
        assert!(
            seen.iter().any(|c| c == "4'b0100"),
            "the mask names the bit being excused: {seen:?}"
        );
        assert!(
            seen.iter().any(|c| c == "4'b1101"),
            "and the label is compared with that bit set: {seen:?}"
        );
        assert!(
            seen.iter().any(|c| c == "4'b0010"),
            "the second arm masks its own hole, at bit 1: {seen:?}"
        );
        assert!(
            count(&zed, Kind::Or) >= 2,
            "one mask per wildcard arm, not one for the whole case: {}",
            count(&zed, Kind::Or)
        );
        let plain = net_of(
            "module m(input [3:0] sel, input a, b, output reg y); \
             always @(*) case (sel) 4'b1z01: y = a; 4'b00z0: y = b; endcase endmodule",
            "m",
        );
        let pc = consts(&plain);
        assert!(
            !pc.iter().any(|c| c == "4'b0100" || c == "4'b0010"),
            "nothing is excused in a plain `case`, so nothing is masked: {pc:?}"
        );
    }

    /// The fold is a setting, and off has to mean the spelled-out form: a comparator per arm
    /// against its label, and the arms chained in the order the source wrote them.
    #[test]
    fn switching_the_fold_off_spells_out_the_arms_again() {
        let src = source(
            "module mux_case(input [1:0] sel, input a, b, c, d, output reg y); \
             always @(*) case (sel) 2'b00: y = a; 2'b01: y = b; 2'b10: y = c; \
             2'b11: y = d; endcase endmodule",
        );
        let folded = build(&src).expect("logic");
        let spelled = build_with(&src, false, 0.0).expect("logic");
        assert_eq!(count(&folded, Kind::Mux), 1);
        assert_eq!(count(&spelled, Kind::Mux), 4, "a pick per arm");
        assert_eq!(
            compares(&spelled),
            4,
            "one comparison per arm, against its label"
        );
        assert_eq!(
            count(&spelled, Kind::Const),
            4,
            "and the labels come back as the constants they are compared against"
        );
    }

    #[test]
    fn if_else_in_comb_becomes_mux() {
        let n = net(
            "module m(input c, input a, input b, output logic y); always_comb if (c) y = a; else y = b; endmodule",
        );
        assert_eq!(count(&n, Kind::Mux), 1);
    }

    #[test]
    fn flip_flop_has_data_and_clock() {
        let n = net(
            "module m(input clk, input d, output logic q); always_ff @(posedge clk) q <= d; endmodule",
        );
        let ff = n.nodes.iter().find(|x| x.kind == Kind::Dff).expect("dff");
        assert_eq!(ff.ins.len(), 2);
        assert_eq!(n.nodes[ff.ins[1]].label, "clk");
    }

    #[test]
    fn async_reset_adds_reset_pins() {
        let n = net("module m(input clk, input nrst, input d, output logic q);
               always_ff @(posedge clk or negedge nrst) if (!nrst) q <= 1'b0; else q <= d;
             endmodule");
        let ff = n.nodes.iter().find(|x| x.kind == Kind::Dff).unwrap();
        assert_eq!(ff.ins.len(), 4);
        assert_eq!(ff.pin_labels[2], "R");
    }

    #[test]
    fn delayed_async_reset_keeps_register_and_reset_pins() {
        let n = net("module m(input clk, input nrst, input d, output logic q);
               always @(posedge clk or negedge nrst) #1
                 if (!nrst) q <= #2 1'b0; else q <= #2 d;
             endmodule");
        let ff = n.nodes.iter().find(|x| x.kind == Kind::Dff).unwrap();
        assert_eq!(ff.ins.len(), 4);
        assert_eq!(ff.pin_labels[2], "R");
    }

    #[test]
    fn enable_feedback_uses_a_mux_around_the_register() {
        let n = net(
            "module m(input clk, input en, input d, output logic q); always_ff @(posedge clk) if (en) q <= d; endmodule",
        );
        assert_eq!((count(&n, Kind::Mux), count(&n, Kind::Dff)), (1, 1));
    }

    #[test]
    fn internal_nets_connect_driver_to_consumer() {
        let n = net(
            "module m(input a, input b, input c, output y); logic t; assign t = a ^ b; assign y = t & c; endmodule",
        );
        let and = n.nodes.iter().find(|x| x.kind == Kind::And).unwrap();
        assert!(
            and.ins.iter().any(|&s| n.nodes[s].kind == Kind::Xor),
            "AND must be fed by the XOR"
        );
        assert!(
            !n.nodes
                .iter()
                .any(|x| x.kind == Kind::Input && x.label == "t")
        );
    }

    #[test]
    fn unused_logic_is_dropped() {
        let s = source("module m(input a, output y); assign y = a; endmodule");
        let n = build(&s).unwrap();
        assert!(n.nodes.iter().all(|x| x.kind != Kind::Block));
    }

    #[test]
    fn module_without_logic_has_no_schematic() {
        assert!(build(&source("module m(input a, output y); endmodule")).is_none());
    }

    #[test]
    fn oversized_logic_is_summarized() {
        let mut sv = String::from("module m(input a, output y);\n");
        for i in 0..700 {
            sv.push_str(&format!("assign y{i} = a & a;\n"));
        }
        sv.push_str("endmodule");
        let n = build(&source(&sv)).expect("summary");
        assert_eq!(count(&n, Kind::Output), 700);
        assert_eq!(count(&n, Kind::Block), 700);
    }

    #[test]
    fn combinational_loop_does_not_hang() {
        let n = net(
            "module m(input a, output y, output z); assign y = z & a; assign z = y | a; endmodule",
        );
        assert!(count(&n, Kind::Output) == 2);
    }

    #[test]
    fn constants_and_parameters_are_not_input_pins() {
        let mut s = source("module m(input [7:0] a, output y); assign y = (a == W); endmodule");
        s.consts.insert("W".into());
        let n = build(&s).unwrap();
        assert!(
            n.nodes
                .iter()
                .any(|x| x.kind == Kind::Const && x.label == "W")
        );
        assert!(
            !n.nodes
                .iter()
                .any(|x| x.kind == Kind::Input && x.label.starts_with('W'))
        );
    }

    #[test]
    fn expr_str_is_compact() {
        let s = source("module m(input [7:0] a, output y); assign y = a[3:0] == 4'd5; endmodule");
        assert_eq!(expr_str(&s.assigns[0].1), "(a[3:0] == 4'd5)");
    }

    const ALU: &str =
        "module m(input [1:0] s, input a, input b, input c, output logic y, output logic z);
        always_comb begin
          case (s) 2'd0: y = a & b; 2'd1: y = a | c; 2'd2: y = a ^ b; default: y = ~c; endcase
          z = (y & a) | (b ^ c);
        end
      endmodule";

    #[test]
    fn levels_increase_along_every_wire() {
        let n = net(ALU);
        for node in &n.nodes {
            for &s in &node.ins {
                assert!(
                    n.nodes[s].level < node.level,
                    "{:?} -> {:?}",
                    n.nodes[s].kind,
                    node.kind
                );
            }
        }
    }

    #[test]
    fn nodes_in_a_column_never_overlap() {
        let n = net(ALU);
        for a in 0..n.nodes.len() {
            for b in a + 1..n.nodes.len() {
                let (p, q) = (&n.nodes[a], &n.nodes[b]);
                if p.level == q.level && p.kind != Kind::Dummy && q.kind != Kind::Dummy {
                    let apart = p.y + p.h <= q.y + 0.01 || q.y + q.h <= p.y + 0.01;
                    assert!(apart, "{:?} overlaps {:?}", p.kind, q.kind);
                }
            }
        }
    }

    #[test]
    fn wires_start_at_the_source_and_end_at_the_pin() {
        let n = net(ALU);
        let mut i = 0;
        for node in &n.nodes {
            for (k, &s) in node.ins.iter().enumerate() {
                let w = &n.wires[i];
                i += 1;
                assert_eq!(w.pts.first(), Some(&n.nodes[s].out_pin()));
                assert_eq!(w.pts.last(), Some(&node.in_pin(k)));
                assert!(
                    w.pts
                        .windows(2)
                        .all(|p| (p[0].0 - p[1].0).abs() < 0.01 || (p[0].1 - p[1].1).abs() < 0.01),
                    "orthogonal {:?}",
                    w.pts
                );
            }
        }
        assert_eq!(i, n.wires.len());
    }

    #[test]
    fn layout_bounds_contain_all_nodes() {
        let n = net(ALU);
        assert!(n.w > 0.0 && n.h > 0.0);
        assert!(n.nodes.iter().all(|x| x.x >= 0.0
            && x.y >= 0.0
            && x.x + x.w <= n.w + 0.01
            && x.y + x.h <= n.h + 0.01));
    }

    #[derive(Default)]
    struct Rec {
        polys: usize,
        circles: usize,
        lines: usize,
        texts: Vec<String>,
    }

    impl Canvas for Rec {
        fn line(&mut self, _: &[(f32, f32)], _: f32, _: Color32) {
            self.lines += 1;
        }
        fn poly(&mut self, _: &[(f32, f32)], _: Option<Color32>, _: Option<(f32, Color32)>) {
            self.polys += 1;
        }
        fn circle(&mut self, _: (f32, f32), _: f32, _: Option<Color32>, _: Option<(f32, Color32)>) {
            self.circles += 1;
        }
        fn text(&mut self, _: (f32, f32), s: &str, _: f32, _: Color32, _: Anchor) {
            self.texts.push(s.to_string());
        }
    }

    #[test]
    fn drawing_emits_symbols_and_labels() {
        let n = net("module m(input a, input b, output y); assign y = ~(a & b); endmodule");
        let mut rec = Rec::default();
        paint(&n, &mut rec, &Theme::dark(), Color32::BLACK, &|_| None);
        assert!(rec.polys >= 3, "two terminals + gate body");
        assert_eq!(rec.circles, 1, "NAND bubble");
        assert!(rec.texts.iter().any(|t| t == "a") && rec.texts.iter().any(|t| t == "y"));
        assert!(rec.lines >= n.wires.len());
    }

    /// A wide bus (like a 26-bit counter) must print its value in full next to
    /// the driving symbol — the old `short(.., 10)` cap cut the right edge off
    /// and made the value unreadable.
    /// A wide bus (like a 26-bit counter) must print its value in full next to
    /// the driving symbol — the old `short(.., 10)` cap cut the right edge off
    /// and made the value unreadable.
    #[test]
    fn wide_bus_value_is_not_elided() {
        // a 26-bit inverter (as drawn for a counter FF): the value label sits
        // beside the symbol and must never be truncated
        let mut n = Net::default();
        let mut inp = Node::new(Kind::Input, "counter", vec![]);
        inp.bits = 26;
        inp.sig = Some("counter".into());
        inp.x = 0.0;
        inp.y = 20.0;
        inp.w = 60.0;
        inp.h = 26.0;
        n.nodes.push(inp);
        let mut inv = Node::new(Kind::Not, "", vec![0]);
        inv.bits = 26;
        inv.sig = Some("counter".into());
        inv.level = 1;
        inv.x = 120.0;
        inv.y = 20.0;
        inv.w = 34.0;
        inv.h = 26.0;
        n.nodes.push(inv);
        n.w = 170.0;
        n.h = 60.0;

        let long = "26'h04c4b20";
        let mut rec = Rec::default();
        paint(&n, &mut rec, &Theme::dark(), Color32::BLACK, &|_| {
            Some(Live {
                high: None,
                text: long.to_string(),
            })
        });
        assert!(
            rec.texts.iter().any(|t| t == long),
            "full 26-bit value drawn (got {:?})",
            rec.texts
        );
        assert!(
            !rec.texts.iter().any(|t| t.ends_with('…')),
            "no elided text (got {:?})",
            rec.texts
        );
    }

    /// Every label the schematic writes, with a live value everywhere.
    fn labels_everywhere(n: &Net) -> Vec<Label> {
        place_labels(n, &|_| {
            Some(Live {
                high: Some(true),
                text: "4'b0000".into(),
            })
        })
    }

    fn touches_a_wire(l: &Label, n: &Net) -> bool {
        n.wires
            .iter()
            .any(|w| w.pts.windows(2).any(|pr| seg_hit(pr[0], pr[1], l.rect())))
    }

    /// A value written on the trace it names reads as a wire that changed shape, and the
    /// old placement did exactly that: three pixels past the pin, six above the wire, which
    /// is on the wire. The counter's `4'b0000`, `0` and `1` used to sit across the mux
    /// inputs and the feedback trace.
    #[test]
    fn a_written_value_keeps_off_the_wire_it_names() {
        let n = net(
            "module counter_with_reset(input clk, input reset, output reg [3:0] count); \
             always @(posedge clk) if (reset) count <= 4'b0000; else count <= count + 1; \
             endmodule",
        );
        let labels = labels_everywhere(&n);
        assert!(
            !labels.is_empty(),
            "this schematic has wide nets to write on"
        );
        for l in &labels {
            assert!(
                !touches_a_wire(l, &n),
                "label `{}` at {:?} sits across a trace",
                l.text,
                (l.x, l.y)
            );
        }
    }

    #[test]
    fn a_label_never_covers_a_symbols_it_is_not_part_of() {
        let n = net(
            "module m(input clk, input sel, input [3:0] a, input [3:0] b, output reg [3:0] y); \
             always @(posedge clk) y = sel ? a + b : a - b; \
             endmodule",
        );
        for l in labels_everywhere(&n) {
            for (j, m) in n.nodes.iter().enumerate() {
                assert!(
                    !hit(l.rect(), node_rect(m)),
                    "label `{}` at {:?} covers the symbol of node {j} ({:?})",
                    l.text,
                    (l.x, l.y),
                    node_rect(m)
                );
            }
        }
    }

    /// Two numbers written on top of each other are neither of them readable.
    #[test]
    fn two_labels_never_pile_on_each_other() {
        let n = net(
            "module m(input clk, input [7:0] a, input [7:0] b, input [7:0] c, \
             output reg [7:0] s, output reg [7:0] p); \
             always @(posedge clk) begin s <= a + b + c; p <= a & b & c; end \
             endmodule",
        );
        let labels = labels_everywhere(&n);
        assert!(
            labels.len() >= 2,
            "there is more than one thing to write here: {labels:?}"
        );
        for (i, x) in labels.iter().enumerate() {
            for y in labels.iter().skip(i + 1) {
                assert!(
                    !hit(x.rect(), y.rect()),
                    "`{}` at {:?} and `{}` at {:?} are written on top of each other",
                    x.text,
                    (x.x, x.y),
                    y.text,
                    (y.x, y.y)
                );
            }
        }
    }

    /// A label that cannot be placed cleanly is still placed: the least bad place on the
    /// sheet, never dropped and never off it. A value nobody can read is worse than one
    /// that grazes a corner.
    #[test]
    fn a_crowded_schematic_places_every_label_without_leaving_the_sheet() {
        let mut src = Source::default();
        src.params.insert("N".into(), 6);
        let n = net(
            "module m(input clk, input [3:0] d, output reg [3:0] q0, output reg [3:0] q1, \
             output reg [3:0] q2, output reg [3:0] q3); \
             always @(posedge clk) begin q0 <= d + 1; q1 <= d + 2; q2 <= d + 3; q3 <= d + 4; end \
             endmodule",
        );
        let labels = labels_everywhere(&n);
        assert!(
            labels.len() >= 4,
            "four outputs each have something to say: {labels:?}"
        );
        for l in &labels {
            assert!(
                inside(l.rect(), n.w, n.h),
                "label `{}` at {:?} runs off the {} x {} sheet",
                l.text,
                (l.x, l.y),
                n.w,
                n.h
            );
        }
    }

    /// And a label stays within reach of the trace it speaks for: a clean place on the far
    /// side of the schematic is a footnote, not a value on a wire.
    #[test]
    fn a_written_value_stays_within_reach_of_its_trace() {
        let n = net(
            "module m(input clk, input [15:0] a, input [15:0] b, output reg [15:0] y); \
             always @(posedge clk) y <= a ^ b; endmodule",
        );
        for l in labels_everywhere(&n) {
            let near = n.wires.iter().any(|w| {
                w.pts
                    .windows(2)
                    .any(|pr| seg_hit(pr[0], pr[1], grow(l.rect(), 12.0)))
            });
            assert!(
                near,
                "label `{}` at {:?} is nowhere near a wire",
                l.text,
                (l.x, l.y)
            );
        }
    }

    #[test]
    fn for_loop_in_always_ff_is_unrolled() {
        let mut s = source(
            "module m(input clk, input [7:0] d, output logic [7:0] q[2]);
               always_ff @(posedge clk) for (int i = 0; i < N; i++) q[i] <= d;
             endmodule",
        );
        s.params.insert("N".into(), 2);
        let n = build(&s).expect("schematic for for-loop logic");
        assert!(!n.nodes.is_empty());
    }

    #[test]
    fn live_levels_color_wires() {
        let n = net("module m(input a, output y); assign y = ~a; endmodule");
        struct Cols(Vec<Color32>);
        impl Canvas for Cols {
            fn line(&mut self, _: &[(f32, f32)], _: f32, c: Color32) {
                self.0.push(c);
            }
            fn poly(&mut self, _: &[(f32, f32)], _: Option<Color32>, _: Option<(f32, Color32)>) {}
            fn circle(
                &mut self,
                _: (f32, f32),
                _: f32,
                _: Option<Color32>,
                _: Option<(f32, Color32)>,
            ) {
            }
            fn text(&mut self, _: (f32, f32), _: &str, _: f32, _: Color32, _: Anchor) {}
        }
        let th = Theme::dark();
        let mut hi = Cols(vec![]);
        paint(&n, &mut hi, &th, Color32::BLACK, &|_| {
            Some(Live {
                high: Some(true),
                text: "1".into(),
            })
        });
        assert!(hi.0.iter().all(|&c| c == th.pin_on));
        let mut lo = Cols(vec![]);
        paint(&n, &mut lo, &th, Color32::BLACK, &|_| {
            Some(Live {
                high: Some(false),
                text: "0".into(),
            })
        });
        assert!(lo.0.iter().all(|&c| c == th.dim));
    }

    #[test]
    fn place_label_slots_stable_for_same_lengths() {
        // Elaborated so bus widths are known and value labels are requested.
        let n = net_of(
            "module counter_with_reset(input clk, input reset, output reg [3:0] count); \
             always @(posedge clk) if (reset) count <= 4'b0000; else count <= count + 1; \
             endmodule",
            "counter_with_reset",
        );
        let live = |_: usize| {
            Some(Live {
                high: Some(true),
                text: "4'b0000".into(),
            })
        };
        let want = label_wants(&n, &live);
        assert!(
            want.iter().any(|(_, _, is_val)| *is_val),
            "wide nets should ask for value labels"
        );
        let key = label_want_key(&want);
        let a = place_label_slots(&n, &key);
        let b = place_label_slots(&n, &key);
        assert_eq!(a, b, "same character counts must re-place identically");
        let labels = attach_labels(&want, &a);
        assert_eq!(place_labels(&n, &live), labels);

        // Stretch one value's digit count: geometry must move.
        let mut longer = key.clone();
        let entry = longer
            .iter_mut()
            .find(|(_, _, is_val)| *is_val)
            .expect("value label");
        entry.1 += 4;
        let c = place_label_slots(&n, &longer);
        assert_ne!(
            a, c,
            "a longer value must re-score placement against the sheet"
        );
    }
}

#[cfg(test)]
mod board_render_tests {
    //! The board/schematic view has to keep up with the language the simulator
    //! executes: anything the engine can run must appear in the drawing, or the
    //! schematic the user reads is not the design that runs.  These go through
    //! the real elaboration path (`from_scope`) rather than a hand-built
    //! Source, so parsing, elaboration and rendering are covered together.
    use super::*;
    use crate::{lexer, sim::Sim};

    fn sim_of(files: &[&str], top: &str, inc: &str) -> Sim {
        let mut src = String::new();
        for f in files {
            src.push_str(&std::fs::read_to_string(f).unwrap_or_else(|e| panic!("{f}: {e}")));
            src.push('\n');
        }
        let mut pp = crate::preproc::Preproc::new();
        let processed = pp.run(&src, std::path::Path::new(inc));
        let mut p = crate::parser::Parser::new(lexer::tokenize(&processed), "board.sv");
        let d = p.parse_design();
        assert!(p.errors.is_empty(), "parse errors: {:?}", p.errors);
        let mut sim = Sim::new(d);
        sim.build(top);
        sim
    }

    /// The same elaboration the app runs, from source text rather than from files.
    fn sim_of_source(sv: &str, top: &str) -> Sim {
        let mut p = crate::parser::Parser::new(lexer::tokenize(sv), "inline.sv");
        let d = p.parse_design();
        assert!(p.errors.is_empty(), "parse errors: {:?}", p.errors);
        let mut sim = Sim::new(d);
        sim.build(top);
        sim
    }

    /// The counters and muxes of a real design, laid out as the board lays them out:
    /// the hand-built fixtures do not carry bus widths, and a wide net is exactly where a
    /// written value is long enough to cover a trace.
    const COUNTER: &str = "module counter_with_reset(input clk, input reset, output reg [3:0] count); \
         always @(posedge clk) if (reset) count <= 4'b0000; else count <= count + 1; endmodule";

    /// Every place a schematic writes something -- values on the wide nets and the names
    /// of the signals in between -- has to miss the wires, the symbols, the sheet edge and
    /// each other. This is the shape from the bug report: a 4-bit counter whose `4'b0000`
    /// and `1` sat across the mux inputs and the feedback trace.
    #[test]
    fn a_schematic_writes_its_numbers_beside_the_traces_not_across_them() {
        let sim = sim_of_source(COUNTER, "counter_with_reset");
        let net = from_scope(&sim, sim.top, true, 0.0).expect("the counter renders a schematic");
        assert!(
            net.nodes.iter().any(|n| n.bits > 1),
            "this is where bus widths show up"
        );
        let labels = place_labels(&net, &|_| {
            Some(Live {
                high: Some(true),
                text: "4'b0000".into(),
            })
        });
        assert!(
            labels.iter().any(|l| l.value),
            "the wide nets have their values written: {labels:?}"
        );
        for l in &labels {
            for w in &net.wires {
                for pr in w.pts.windows(2) {
                    assert!(
                        !seg_hit(pr[0], pr[1], l.rect()),
                        "`{}` at ({:.0},{:.0}) lies across a trace",
                        l.text,
                        l.x,
                        l.y
                    );
                }
            }
            for (j, n) in net.nodes.iter().enumerate() {
                assert!(
                    !hit(l.rect(), node_rect(n)),
                    "`{}` at ({:.0},{:.0}) covers the symbol of node {j} ({:?})",
                    l.text,
                    l.x,
                    l.y,
                    node_rect(n)
                );
            }
            assert!(
                inside(l.rect(), net.w, net.h),
                "`{}` at ({:.0},{:.0}) is off the {:.0}x{:.0} sheet",
                l.text,
                l.x,
                l.y,
                net.w,
                net.h
            );
        }
        for (i, a) in labels.iter().enumerate() {
            for b in labels.iter().skip(i + 1) {
                assert!(
                    !hit(a.rect(), b.rect()),
                    "`{}` and `{}` are written on top of each other",
                    a.text,
                    b.text
                );
            }
        }
        // and each one is still near the trace it belongs to: a clean corner on the far
        // side of the schematic is a footnote, not a value on a wire
        for l in &labels {
            assert!(
                net.wires.iter().any(|w| {
                    w.pts
                        .windows(2)
                        .any(|pr| seg_hit(pr[0], pr[1], grow(l.rect(), 14.0)))
                }),
                "`{}` at ({:.0},{:.0}) belongs to no trace",
                l.text,
                l.x,
                l.y
            );
        }
    }

    #[test]
    fn a_memory_booted_by_an_initial_block_is_visible_on_the_board() {
        // The capstone harness loads its program image from an `initial` block.
        let sim = sim_of(
            &["tests/capstone/harness/cpu_top.v"],
            "picorv32_ez_top",
            "tests/capstone/harness",
        );
        let net = from_scope(&sim, sim.top, true, 0.0).expect("the capstone harness renders");
        let booted: Vec<&Node> = net
            .nodes
            .iter()
            .filter(|n| n.kind == Kind::Output && n.label.ends_with("@0"))
            .collect();
        assert!(
            !booted.is_empty(),
            "the harness initializes state in an initial block; the schematic shows none of it"
        );
        assert!(net.w > 0.0 && net.h > 0.0, "laid out board has an extent");
        // Summarized boards keep their full detail for the click-through view.
        if net.nodes.len() > MAX_NODES {
            assert!(net.detail_nodes.is_some(), "summary keeps its detail");
        }
    }

    #[test]
    fn the_parity_lvalue_fixture_boards_render_every_write() {
        let sim = sim_of(
            &["tests/parity/duts/parity_lvalue.sv"],
            "parity_lvalue",
            ".",
        );
        let net = from_scope(&sim, sim.top, true, 0.0).expect("fixture renders");
        let label = |k: Kind| -> Vec<String> {
            net.nodes
                .iter()
                .filter(|n| n.kind == k)
                .map(|n| n.label.clone())
                .collect()
        };
        let outs = label(Kind::Output);
        // The concatenation scatter shows each written range, not a bare name
        // and not a dropped statement.
        assert!(outs.iter().any(|l| l == "scat[7:4]"), "outputs: {outs:?}");
        assert!(outs.iter().any(|l| l == "scat[2:0]"), "outputs: {outs:?}");
        assert!(
            outs.iter()
                .any(|l| l == "scat_q[2:0]" || l.starts_with("scat_q[")),
            "clocked scatter outputs: {outs:?}"
        );
        // The indexed store keeps its address on a pin.
        let store = net
            .nodes
            .iter()
            .find(|n| n.kind == Kind::Dff && n.pin_labels.last().map(String::as_str) == Some("A"))
            .unwrap_or_else(|| {
                panic!(
                    "an indexed memory write is drawn with an address pin; dffs: {:?}",
                    net.nodes
                        .iter()
                        .filter(|n| n.kind == Kind::Dff)
                        .map(|n| (n.label.clone(), n.pin_labels.clone()))
                        .collect::<Vec<_>>()
                )
            });
        assert_eq!(store.pin_labels.last().map(String::as_str), Some("A"));
        assert_eq!(store.ins.len(), 3, "D, clock and address pins");
        // The multi-bit predicate is drawn as the reduction the engine applies.
        assert!(
            net.nodes
                .iter()
                .any(|n| n.kind == Kind::Or && n.label == "|" && n.ins.len() == 1),
            "a wide condition feeding a mux must show its reduction"
        );
    }

    #[test]
    fn bind_signals_resolves_ids_and_live_tracks_generation() {
        let sv = "module t(input wire a, output wire y);\n  assign y = a;\nendmodule\n";
        let dir = std::env::temp_dir().join(format!("svb-live-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.sv");
        std::fs::write(&path, sv).unwrap();
        let mut sim = sim_of(&[path.to_str().unwrap()], "t", dir.to_str().unwrap());
        let net = from_scope(&sim, sim.top, true, 0.0).expect("schematic");
        assert!(
            net.nodes
                .iter()
                .filter(|n| n.sig.is_some())
                .all(|n| n.sig_id.is_some()),
            "every named node should resolve to an arena id"
        );
        let before = sim.generation();
        let lives0 = live_values(&sim, sim.top, &net);
        let a = sim.scopes[sim.top].signals["a"];
        sim.set_val(
            &Loc {
                sig: a,
                path: vec![],
                lo: 0,
                w: 1,
            },
            crate::sim::Val::from_i128(1, 1),
        );
        sim.settle();
        assert_ne!(
            sim.generation(),
            before,
            "a bit write must bump Sim::generation"
        );
        let lives1 = live_values(&sim, sim.top, &net);
        assert_ne!(
            lives0, lives1,
            "live values must change after the driven input flips"
        );
        let mut unbound = net.clone();
        for n in &mut unbound.nodes {
            n.sig_id = None;
        }
        assert_eq!(
            live_values(&sim, sim.top, &unbound),
            lives1,
            "sig_id and name lookup must agree"
        );
        std::fs::remove_dir_all(&dir).ok();
    }
}
