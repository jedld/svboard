//! State-machine detection and bubble/arc diagrams for the board.
//!
//! A classic FSM is easy to miss once the front end has folded its `case` into
//! multiplexers. This module looks at the same `always` trees the gate view
//! uses and, when the pattern is clear, builds a state diagram the leaf chip
//! can draw instead. The circuit net is always kept beside it so a toggle can
//! switch views without re-parsing.
//!
//! Detection is deliberately strict — a counter that happens to `case` on its
//! own bits is still a counter. What we accept:
//!
//! * **One-process:** `always @(posedge clk)` with (optional async reset and)
//!   a `case (state)` whose arms drive `state` with constants / ternary of
//!   constants.
//! * **Two-process:** a clocked `state <= next` plus combinational
//!   `case (state)` arms that drive `next` the same way.
//!
//! At least two distinct state values and two transitions are required. Wider
//! than four bits, or more than twelve states, is refused rather than drawn as
//! an unreadable spiderweb.

use crate::ast::{Always, Expr, Stmt};
use crate::gates::{Anchor, Canvas, Source};
use crate::theme::Theme;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::f32::consts::TAU;

const MAX_STATES: usize = 12;
const MAX_WIDTH: usize = 4;
const BUBBLE_R: f32 = 28.0;
/// Clearance around the bubble/arc cluster inside the panel. Large enough that
/// the title strip can sit in the top pad without overlapping bubbles.
const MARGIN: f32 = 28.0;
/// Top of the drawable cluster must stay below this so "FSM · …" / reset text
/// in the pad does not collide with a bubble or arc.
const TITLE_CLEAR: f32 = 24.0;

#[derive(Clone, Debug)]
pub struct State {
    pub value: i128,
    pub label: String,
}

#[derive(Clone, Debug)]
pub struct Transition {
    pub from: i128,
    pub to: i128,
    /// Condition shown on the arc; empty means unconditional / always.
    pub cond: String,
}

#[derive(Clone, Debug)]
struct Bubble {
    cx: f32,
    cy: f32,
    r: f32,
    value: i128,
    label: String,
}

#[derive(Clone, Debug)]
struct ArcGeom {
    /// Polyline approximating the arc (already in diagram coords).
    pts: Vec<(f32, f32)>,
    /// Where to park the condition label, if any.
    label_at: Option<(f32, f32)>,
    cond: String,
    from: i128,
    to: i128,
    /// Self-loop drawn as a small loop above the bubble.
    r#loop: bool,
}

/// A laid-out state diagram ready to paint inside a leaf chip.
#[derive(Clone, Debug)]
pub struct Fsm {
    pub state_sig: String,
    pub states: Vec<State>,
    pub transitions: Vec<Transition>,
    pub reset: Option<i128>,
    pub w: f32,
    pub h: f32,
    bubbles: Vec<Bubble>,
    arcs: Vec<ArcGeom>,
}

impl Fsm {
    pub fn state_index(&self, value: i128) -> Option<usize> {
        self.states.iter().position(|s| s.value == value)
    }
}

/// Try to recognise a state machine in this scope's logic. `None` leaves the
/// chip as an ordinary gate schematic.
pub fn detect(src: &Source) -> Option<Fsm> {
    let params = &src.params;
    let ffs: Vec<&Always> = src.always.iter().filter(|a| a.kind == "ff").collect();
    let combs: Vec<&Always> = src
        .always
        .iter()
        .filter(|a| a.kind != "ff")
        .collect();

    // Prefer two-process (state <= next + comb case) then one-process.
    for a in &ffs {
        if let Some(fsm) = two_process(src, a, &combs, params) {
            return Some(layout(fsm));
        }
    }
    for a in &ffs {
        if let Some(fsm) = one_process(src, a, params) {
            return Some(layout(fsm));
        }
    }
    None
}

struct Raw {
    state_sig: String,
    states: BTreeMap<i128, String>,
    transitions: Vec<Transition>,
    reset: Option<i128>,
}

fn finalize(mut raw: Raw) -> Option<Raw> {
    if raw.states.len() < 2 || raw.states.len() > MAX_STATES {
        return None;
    }
    if raw.transitions.len() < 2 {
        return None;
    }
    // Drop transitions that point at unknown states (keep the diagram honest).
    raw.transitions
        .retain(|t| raw.states.contains_key(&t.from) && raw.states.contains_key(&t.to));
    if raw.transitions.len() < 2 {
        return None;
    }
    // Dedup identical arcs; keep the first condition text.
    let mut seen = HashSet::new();
    raw.transitions.retain(|t| {
        seen.insert((t.from, t.to, t.cond.clone()))
    });
    Some(raw)
}

fn two_process(
    src: &Source,
    ff: &Always,
    combs: &[&Always],
    params: &HashMap<String, i128>,
) -> Option<Raw> {
    let (state, next, reset) = ff_state_from_next(ff, params)?;
    let width = src.widths.get(&state).copied().unwrap_or(2);
    if !(1..=MAX_WIDTH).contains(&width) {
        return None;
    }
    let mut raw = Raw {
        state_sig: state.clone(),
        states: BTreeMap::new(),
        transitions: Vec::new(),
        reset,
    };
    if let Some(r) = reset {
        note_state(&mut raw, r, &format_label(r, None));
    }
    let mut found = false;
    for c in combs {
        if harvest_case(
            &c.body,
            &state,
            &next,
            params,
            &mut raw,
            String::new(),
        ) {
            found = true;
        }
    }
    if !found {
        return None;
    }
    finalize(raw)
}

fn one_process(src: &Source, ff: &Always, params: &HashMap<String, i128>) -> Option<Raw> {
    let body = unwrap_body(&ff.body);
    let (reset, case_root) = split_reset(body, params);
    let (state_sel, items, default) = find_case(case_root)?;
    let state = match state_sel {
        Expr::Id(n) => n.clone(),
        _ => return None,
    };
    let width = src.widths.get(&state).copied().unwrap_or(2);
    if !(1..=MAX_WIDTH).contains(&width) {
        return None;
    }
    let mut raw = Raw {
        state_sig: state.clone(),
        states: BTreeMap::new(),
        transitions: Vec::new(),
        reset,
    };
    if let Some(r) = reset {
        note_state(&mut raw, r, &format_label(r, None));
    }
    if !collect_case_arms(
        &state,
        &state,
        items,
        default,
        params,
        &mut raw,
        String::new(),
    ) {
        return None;
    }
    finalize(raw)
}

/// Clocked `state <= next` (with optional async-reset if).
fn ff_state_from_next(
    ff: &Always,
    params: &HashMap<String, i128>,
) -> Option<(String, String, Option<i128>)> {
    let body = unwrap_body(&ff.body);
    let (reset, rest) = split_reset(body, params);
    // After reset: a single assign, or a block with one assign to state.
    let (lhs, rhs) = first_assign(rest)?;
    let state = match lhs {
        Expr::Id(n) => n.clone(),
        _ => return None,
    };
    let next = match rhs {
        Expr::Id(n) if n != &state => n.clone(),
        _ => return None,
    };
    Some((state, next, reset))
}

fn split_reset<'a>(
    body: &'a Stmt,
    params: &HashMap<String, i128>,
) -> (Option<i128>, &'a Stmt) {
    match body {
        Stmt::If(_, t, Some(e)) => {
            // Treat the then-branch as reset if it assigns a constant to something.
            let reset = first_assign(t).and_then(|(_, rhs)| lit_value(rhs, params));
            (reset, e.as_ref())
        }
        _ => (None, body),
    }
}

fn harvest_case(
    s: &Stmt,
    state: &str,
    next: &str,
    params: &HashMap<String, i128>,
    raw: &mut Raw,
    cond: String,
) -> bool {
    match s {
        Stmt::Case {
            expr,
            items,
            default,
            kind: _,
        } => {
            let sel = match expr {
                Expr::Id(n) if n == state => n.as_str(),
                _ => return false,
            };
            collect_case_arms(
                sel,
                next,
                items,
                default.as_deref(),
                params,
                raw,
                cond,
            )
        }
        Stmt::If(c, t, e) => {
            let ctxt = short_cond(c);
            let mut ok = harvest_case(t, state, next, params, raw, join_cond(&cond, &ctxt));
            if let Some(el) = e {
                let neg = if ctxt.is_empty() {
                    String::new()
                } else {
                    format!("!{ctxt}")
                };
                ok |= harvest_case(el, state, next, params, raw, join_cond(&cond, &neg));
            }
            ok
        }
        Stmt::Block(_, v) | Stmt::Seq(v) => {
            let mut ok = false;
            for st in v {
                ok |= harvest_case(st, state, next, params, raw, cond.clone());
            }
            ok
        }
        Stmt::Delay(_, inner) => harvest_case(inner, state, next, params, raw, cond),
        _ => false,
    }
}

fn find_case(s: &Stmt) -> Option<(&Expr, &[(Vec<Expr>, Stmt)], Option<&Stmt>)> {
    match s {
        Stmt::Case {
            expr,
            items,
            default,
            kind: _,
        } => Some((expr, items.as_slice(), default.as_deref())),
        Stmt::Block(_, v) | Stmt::Seq(v) => v.iter().find_map(find_case),
        Stmt::If(_, t, e) => find_case(t).or_else(|| e.as_ref().and_then(|b| find_case(b))),
        Stmt::Delay(_, inner) => find_case(inner),
        _ => None,
    }
}

fn collect_case_arms(
    _sel: &str,
    target: &str,
    items: &[(Vec<Expr>, Stmt)],
    default: Option<&Stmt>,
    params: &HashMap<String, i128>,
    raw: &mut Raw,
    outer_cond: String,
) -> bool {
    let mut any = false;
    for (labels, body) in items {
        let mut from_vals: Vec<(i128, String)> = Vec::new();
        for lab in labels {
            let Some(v) = lit_value(lab, params) else {
                return false; // wildcard / non-const label: not our shape
            };
            let name = match lab {
                Expr::Id(n) => Some(n.as_str()),
                _ => None,
            };
            from_vals.push((v, format_label(v, name)));
        }
        if from_vals.is_empty() {
            return false;
        }
        let nexts = assigns_to(body, target, params);
        if nexts.is_empty() {
            // Arm does something else (outputs only) — not a next-state arm.
            continue;
        }
        for (fv, flab) in &from_vals {
            note_state(raw, *fv, flab);
            for (cond, to, tlab) in &nexts {
                note_state(raw, *to, tlab);
                let c = join_cond(&outer_cond, cond);
                raw.transitions.push(Transition {
                    from: *fv,
                    to: *to,
                    cond: c,
                });
                any = true;
            }
        }
    }
    if let Some(d) = default {
        let nexts = assigns_to(d, target, params);
        // Only cover states that the labeled arms never left — otherwise every
        // arm gets a redundant "default" edge on top of the one it already has.
        let covered: HashSet<i128> = raw.transitions.iter().map(|t| t.from).collect();
        let uncovered: Vec<(i128, String)> = raw
            .states
            .iter()
            .filter(|(v, _)| !covered.contains(v))
            .map(|(&v, lab)| (v, lab.clone()))
            .collect();
        for (from, _flab) in uncovered {
            for (cond, to, tlab) in &nexts {
                note_state(raw, *to, tlab);
                let c = join_cond(&outer_cond, cond);
                raw.transitions.push(Transition {
                    from,
                    to: *to,
                    cond: if c.is_empty() {
                        "default".into()
                    } else {
                        join_cond(&c, "default")
                    },
                });
                any = true;
            }
        }
    }
    any
}

/// Assignments to `target` in this statement, as (condition, value, label).
fn assigns_to(
    s: &Stmt,
    target: &str,
    params: &HashMap<String, i128>,
) -> Vec<(String, i128, String)> {
    let mut out = Vec::new();
    walk_assigns(s, target, params, String::new(), &mut out);
    out
}

fn walk_assigns(
    s: &Stmt,
    target: &str,
    params: &HashMap<String, i128>,
    cond: String,
    out: &mut Vec<(String, i128, String)>,
) {
    match s {
        Stmt::Assign(l, r, _) | Stmt::DelayedAssign(l, r, _, _) => {
            if matches!(l, Expr::Id(n) if n == target) {
                for (c, v, lab) in next_values(r, params) {
                    out.push((join_cond(&cond, &c), v, lab));
                }
            }
        }
        Stmt::If(c, t, e) => {
            let ctxt = short_cond(c);
            walk_assigns(t, target, params, join_cond(&cond, &ctxt), out);
            if let Some(el) = e {
                let neg = if ctxt.is_empty() {
                    String::new()
                } else {
                    format!("!{ctxt}")
                };
                walk_assigns(el, target, params, join_cond(&cond, &neg), out);
            }
        }
        Stmt::Block(_, v) | Stmt::Seq(v) => {
            for st in v {
                walk_assigns(st, target, params, cond.clone(), out);
            }
        }
        Stmt::Delay(_, inner) => walk_assigns(inner, target, params, cond, out),
        _ => {}
    }
}

/// Constant, or ternary of constants: each arm becomes a (cond, value, label).
fn next_values(e: &Expr, params: &HashMap<String, i128>) -> Vec<(String, i128, String)> {
    if let Some(v) = lit_value(e, params) {
        let name = match e {
            Expr::Id(n) => Some(n.as_str()),
            _ => None,
        };
        return vec![(String::new(), v, format_label(v, name))];
    }
    match e {
        Expr::Ternary(c, t, f) => {
            let ctxt = short_cond(c);
            let mut out = Vec::new();
            for (c0, v, lab) in next_values(t, params) {
                out.push((join_cond(&ctxt, &c0), v, lab));
            }
            let neg = if ctxt.is_empty() {
                String::new()
            } else {
                format!("!{ctxt}")
            };
            for (c0, v, lab) in next_values(f, params) {
                out.push((join_cond(&neg, &c0), v, lab));
            }
            out
        }
        Expr::Id(n) => {
            // Stay in the same symbolic state (e.g. `following = state`).
            // Value resolved only if it is a known parameter; otherwise skip.
            if let Some(&v) = params.get(n) {
                vec![(String::new(), v, format_label(v, Some(n)))]
            } else {
                Vec::new()
            }
        }
        _ => Vec::new(),
    }
}

fn note_state(raw: &mut Raw, v: i128, label: &str) {
    raw.states
        .entry(v)
        .and_modify(|e| {
            if e.starts_with('\'') || e.chars().all(|c| c.is_ascii_digit()) {
                if !label.starts_with('\'') && !label.chars().all(|c| c.is_ascii_digit()) {
                    *e = label.to_string();
                }
            }
        })
        .or_insert_with(|| label.to_string());
}

fn format_label(v: i128, name: Option<&str>) -> String {
    if let Some(n) = name {
        // Strip a leading backtick leftover from macro names if any slipped through.
        let n = n.trim_start_matches('`');
        if !n.is_empty() && n.chars().any(|c| c.is_ascii_alphabetic()) {
            return short(n, 10);
        }
    }
    if (0..16).contains(&v) {
        format!("'{v:X}")
    } else {
        format!("{v}")
    }
}

fn short(s: &str, n: usize) -> String {
    let t: String = s.chars().take(n).collect();
    if s.chars().count() > n {
        format!("{t}…")
    } else {
        t
    }
}

fn short_cond(e: &Expr) -> String {
    match e {
        Expr::Id(n) => short(n, 8),
        Expr::Unary("!", x) => format!("!{}", short_cond(x)),
        Expr::UnOp(op, x) if op.as_str() == "!" => format!("!{}", short_cond(x)),
        Expr::Bin("==", a, b) => format!("{}=={}", short_cond(a), short_cond(b)),
        Expr::BinOp(op, a, b) if op.as_str() == "==" => {
            format!("{}=={}", short_cond(a), short_cond(b))
        }
        _ => {
            let s = expr_brief(e);
            short(&s, 10)
        }
    }
}

fn expr_brief(e: &Expr) -> String {
    match e {
        Expr::Id(n) => n.clone(),
        Expr::Num(s) => s.clone(),
        Expr::SizedNum(w, d) => format!("{w}'{d}"),
        Expr::Unary(op, x) => format!("{op}{}", expr_brief(x)),
        Expr::UnOp(op, x) => format!("{}{}", op.as_str(), expr_brief(x)),
        Expr::Bin(op, a, b) => format!("{}{}{}", expr_brief(a), op, expr_brief(b)),
        Expr::BinOp(op, a, b) => format!("{}{}{}", expr_brief(a), op.as_str(), expr_brief(b)),
        _ => "?".into(),
    }
}

fn join_cond(a: &str, b: &str) -> String {
    match (a.is_empty(), b.is_empty()) {
        (true, true) => String::new(),
        (true, false) => b.to_string(),
        (false, true) => a.to_string(),
        (false, false) => format!("{a} · {b}"),
    }
}

fn unwrap_body(s: &Stmt) -> &Stmt {
    let mut body = s;
    loop {
        match body {
            Stmt::Seq(v) | Stmt::Block(_, v) if v.len() == 1 => body = &v[0],
            Stmt::Delay(_, inner) => body = inner,
            _ => return body,
        }
    }
}

fn first_assign(s: &Stmt) -> Option<(&Expr, &Expr)> {
    match s {
        Stmt::Assign(l, r, _) | Stmt::DelayedAssign(l, r, _, _) => Some((l, r)),
        Stmt::Block(_, v) | Stmt::Seq(v) => v.iter().find_map(first_assign),
        Stmt::Delay(_, inner) => first_assign(inner),
        _ => None,
    }
}

fn lit_value(e: &Expr, p: &HashMap<String, i128>) -> Option<i128> {
    match e {
        Expr::Num(s) => {
            if let Ok(v) = s.parse() {
                return Some(v);
            }
            parse_verilog_literal(s)
        }
        Expr::Id(n) => p.get(n).copied(),
        Expr::SizedNum(_, digits) => parse_verilog_literal(&format!("'{digits}")),
        Expr::Scoped(parts) => {
            let n = parts.last()?;
            p.get(n).copied()
        }
        Expr::Bin(op, a, b) => {
            let (x, y) = (lit_value(a, p)?, lit_value(b, p)?);
            match *op {
                "+" => Some(x + y),
                "-" => Some(x - y),
                "*" => Some(x * y),
                _ => None,
            }
        }
        Expr::BinOp(op, a, b) => {
            let (x, y) = (lit_value(a, p)?, lit_value(b, p)?);
            match op.as_str() {
                "+" => Some(x + y),
                "-" => Some(x - y),
                "*" => Some(x * y),
                _ => None,
            }
        }
        _ => None,
    }
}

/// Digits after a tick: `'b01`, `8'hFF`, or the SizedNum form `'b01`.
fn parse_verilog_literal(raw: &str) -> Option<i128> {
    let clean: String = raw
        .chars()
        .filter(|c| *c != '_' && !c.is_whitespace())
        .collect();
    let rest = match clean.split_once('\'') {
        Some((_, r)) => r,
        None => return None,
    };
    let rest = rest.trim_start_matches('s');
    let (radix, digits): (u32, &str) = match rest.chars().next()? {
        'h' | 'H' => (16, &rest[1..]),
        'b' | 'B' => (2, &rest[1..]),
        'd' | 'D' => (10, &rest[1..]),
        'o' | 'O' => (8, &rest[1..]),
        _ => return None,
    };
    if digits.is_empty() || digits.chars().any(|c| matches!(c, 'x' | 'X' | 'z' | 'Z' | '?')) {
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

fn layout(raw: Raw) -> Fsm {
    let states: Vec<State> = raw
        .states
        .iter()
        .map(|(&value, label)| State {
            value,
            label: label.clone(),
        })
        .collect();
    let n = states.len().max(1) as f32;
    // Ellipse big enough that bubbles do not overlap. Origin is arbitrary —
    // content is re-centred into the panel after arcs are built.
    let rx = (BUBBLE_R * 2.4 * (n / TAU).max(1.0) + 20.0).max(90.0);
    let ry = (BUBBLE_R * 2.2 * (n / TAU).max(1.0) + 16.0).max(70.0);
    let cx = rx;
    let cy = ry;
    let mut bubbles: Vec<Bubble> = states
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let a = -std::f32::consts::FRAC_PI_2 + TAU * (i as f32) / n;
            Bubble {
                cx: cx + rx * a.cos(),
                cy: cy + ry * a.sin(),
                r: BUBBLE_R,
                value: s.value,
                label: s.label.clone(),
            }
        })
        .collect();
    let by_val: HashMap<i128, usize> = bubbles
        .iter()
        .enumerate()
        .map(|(i, b)| (b.value, i))
        .collect();
    let mut arcs = Vec::new();
    // Count parallel arcs between the same pair so we can offset them.
    let mut pair_count: HashMap<(i128, i128), usize> = HashMap::new();
    for t in &raw.transitions {
        *pair_count.entry((t.from, t.to)).or_insert(0) += 1;
    }
    let mut pair_seen: HashMap<(i128, i128), usize> = HashMap::new();
    for t in &raw.transitions {
        let (Some(&fi), Some(&ti)) = (by_val.get(&t.from), by_val.get(&t.to)) else {
            continue;
        };
        let k = *pair_seen.entry((t.from, t.to)).or_insert(0);
        *pair_seen.get_mut(&(t.from, t.to)).unwrap() += 1;
        let total = pair_count[&(t.from, t.to)];
        let a = &bubbles[fi];
        let b = &bubbles[ti];
        if t.from == t.to {
            // Self-loop on the outside of the ring. Top/bottom states always
            // swing right so the loop never climbs into the title pad or out
            // the left edge of a tight panel.
            let vx = a.cx - cx;
            let vy = a.cy - cy;
            let vlen = (vx * vx + vy * vy).sqrt().max(1.0);
            let (ux, uy) = if vy.abs() >= vx.abs() * 0.85 {
                (1.0, 0.0)
            } else {
                (vx / vlen, vy / vlen)
            };
            // Keep the loop's "up" side toward the top of the page so the
            // arrow reads as a loop, not a sideways U.
            let (px, py) = if uy.abs() < 0.2 {
                (0.0, -1.0)
            } else {
                (-uy, ux)
            };
            let loop_h = 16.0 + 8.0 * k as f32;
            let base = (a.cx + ux * a.r, a.cy + uy * a.r);
            let tip = (a.cx + ux * (a.r + loop_h), a.cy + uy * (a.r + loop_h));
            let pts = vec![
                (base.0 + px * 7.0, base.1 + py * 7.0),
                (tip.0 + px * 12.0, tip.1 + py * 12.0),
                (tip.0 - px * 12.0, tip.1 - py * 12.0),
                (base.0 - px * 7.0, base.1 - py * 7.0),
            ];
            let label_at = if t.cond.is_empty() {
                None
            } else {
                Some((tip.0 + ux * 11.0, tip.1 + uy * 11.0))
            };
            arcs.push(ArcGeom {
                pts,
                label_at,
                cond: t.cond.clone(),
                from: t.from,
                to: t.to,
                r#loop: true,
            });
            continue;
        }
        let dx = b.cx - a.cx;
        let dy = b.cy - a.cy;
        let len = (dx * dx + dy * dy).sqrt().max(1.0);
        let ux = dx / len;
        let uy = dy / len;
        // Perpendicular offset for parallel arcs.
        let off = if total > 1 {
            (k as f32 - (total as f32 - 1.0) * 0.5) * 14.0
        } else {
            0.0
        };
        let px = -uy;
        let py = ux;
        let start = (a.cx + ux * a.r + px * off * 0.3, a.cy + uy * a.r + py * off * 0.3);
        let end = (b.cx - ux * b.r + px * off * 0.3, b.cy - uy * b.r + py * off * 0.3);
        let mid = (
            (start.0 + end.0) * 0.5 + px * (18.0 + off.abs()),
            (start.1 + end.1) * 0.5 + py * (18.0 + off.abs()),
        );
        let pts = vec![start, mid, end];
        let label_at = if t.cond.is_empty() {
            None
        } else {
            Some((mid.0, mid.1 - 6.0))
        };
        arcs.push(ArcGeom {
            pts,
            label_at,
            cond: t.cond.clone(),
            from: t.from,
            to: t.to,
            r#loop: false,
        });
    }

    // Fit a panel around every drawn point and centre the cluster with even
    // margins. The title text lives in the top pad; if the cluster would sit
    // under it, nudge down (and grow the panel) rather than leaving a void
    // above the bubbles.
    let (min_x, min_y, max_x, max_y) = content_bounds(&bubbles, &arcs);
    let content_w = (max_x - min_x).max(1.0);
    let content_h = (max_y - min_y).max(1.0);
    let w = (content_w + 2.0 * MARGIN).max(200.0);
    let mut h = (content_h + 2.0 * MARGIN).max(160.0);
    let mid_x = (min_x + max_x) * 0.5;
    let mid_y = (min_y + max_y) * 0.5;
    let dx = w * 0.5 - mid_x;
    let mut dy = h * 0.5 - mid_y;
    let top_after = min_y + dy;
    if top_after < TITLE_CLEAR {
        let push = TITLE_CLEAR - top_after;
        dy += push;
        h += push;
    }
    for b in &mut bubbles {
        b.cx += dx;
        b.cy += dy;
    }
    for arc in &mut arcs {
        for p in &mut arc.pts {
            p.0 += dx;
            p.1 += dy;
        }
        if let Some((x, y)) = arc.label_at.as_mut() {
            *x += dx;
            *y += dy;
        }
    }
    Fsm {
        state_sig: raw.state_sig,
        states,
        transitions: raw.transitions,
        reset: raw.reset,
        w,
        h,
        bubbles,
        arcs,
    }
}

/// Axis-aligned bounds of bubbles, arc polylines, and condition labels.
fn content_bounds(bubbles: &[Bubble], arcs: &[ArcGeom]) -> (f32, f32, f32, f32) {
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    let mut hit = |x: f32, y: f32| {
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        max_x = max_x.max(x);
        max_y = max_y.max(y);
    };
    for b in bubbles {
        hit(b.cx - b.r, b.cy - b.r);
        hit(b.cx + b.r, b.cy + b.r);
    }
    for arc in arcs {
        for &(x, y) in &arc.pts {
            hit(x, y);
        }
        if !arc.cond.is_empty() {
            if let Some((x, y)) = arc.label_at {
                // Rough half-extents of the 9 pt condition string.
                let tw = (arc.cond.len() as f32 * 5.0).max(8.0) * 0.5;
                hit(x - tw, y - 6.0);
                hit(x + tw, y + 6.0);
            }
        }
    }
    if !min_x.is_finite() {
        return (0.0, 0.0, 0.0, 0.0);
    }
    (min_x, min_y, max_x, max_y)
}

/// Paint the diagram. `current` is the live value of the state register, when known.
pub fn draw(
    fsm: &Fsm,
    c: &mut dyn Canvas,
    th: &Theme,
    current: Option<i128>,
) {
    // Panel behind the bubbles: module-edge stubs land on this border instead of
    // dying in empty space where the gate I/O flags used to be.
    let inset = 1.0;
    let (x0, y0, x1, y1) = (inset, inset, fsm.w - inset, fsm.h - inset);
    c.poly(
        &[(x0, y0), (x1, y0), (x1, y1), (x0, y1)],
        Some(th.box_node),
        Some((1.6, th.box_stroke)),
    );
    // Soft inner rule so the frame reads as a sheet, not just an outline.
    let m = 5.0;
    c.poly(
        &[
            (x0 + m, y0 + m),
            (x1 - m, y0 + m),
            (x1 - m, y1 - m),
            (x0 + m, y1 - m),
        ],
        None,
        Some((1.0, th.gen_stroke)),
    );

    // Title strip.
    c.text(
        (10.0, 14.0),
        &format!("FSM · {}", fsm.state_sig),
        11.0,
        th.dim,
        Anchor::Left,
    );
    if let Some(r) = fsm.reset {
        if let Some(s) = fsm.states.iter().find(|s| s.value == r) {
            c.text(
                (fsm.w - 10.0, 14.0),
                &format!("rst → {}", s.label),
                10.0,
                th.dim,
                Anchor::Right,
            );
        }
    }

    for arc in &fsm.arcs {
        let col = th.box_stroke;
        c.line(&arc.pts, 1.3, col);
        // Arrowhead at the end.
        if let (Some(&a), Some(&b)) = (arc.pts.iter().nth(arc.pts.len().saturating_sub(2)), arc.pts.last())
        {
            let dx = b.0 - a.0;
            let dy = b.1 - a.1;
            let len = (dx * dx + dy * dy).sqrt().max(1.0);
            let ux = dx / len;
            let uy = dy / len;
            let px = -uy;
            let py = ux;
            let tip = b;
            let left = (tip.0 - ux * 8.0 + px * 4.0, tip.1 - uy * 8.0 + py * 4.0);
            let right = (tip.0 - ux * 8.0 - px * 4.0, tip.1 - uy * 8.0 - py * 4.0);
            c.poly(&[left, tip, right], Some(col), None);
        }
        if !arc.cond.is_empty() {
            if let Some((x, y)) = arc.label_at {
                c.text((x, y), &arc.cond, 9.0, th.dim, Anchor::Center);
            }
        }
        let _ = (arc.from, arc.to, arc.r#loop);
    }

    for b in &fsm.bubbles {
        let active = current == Some(b.value);
        let fill = if active {
            th.accent.gamma_multiply(0.35)
        } else {
            th.box_node
        };
        let stroke = if active {
            (2.2, th.accent)
        } else {
            (1.4, th.box_stroke)
        };
        c.circle((b.cx, b.cy), b.r, Some(fill), Some(stroke));
        c.text(
            (b.cx, b.cy - 5.0),
            &b.label,
            12.0,
            th.box_label,
            Anchor::Center,
        );
        c.text(
            (b.cx, b.cy + 10.0),
            &format!("{}", b.value),
            9.0,
            th.dim,
            Anchor::Center,
        );
    }
}

/// Read the state register's current numeric value in this scope, if it is fully known.
pub fn live_state(sim: &crate::sim::Sim, sid: usize, fsm: &Fsm) -> Option<i128> {
    use crate::logic4::Bit;
    let sc = sim.scopes.get(sid)?;
    let &sig = sc.signals.get(&fsm.state_sig)?;
    let v = sim.read(&crate::sim::Loc {
        sig,
        path: vec![],
        lo: 0,
        w: sim.sigs[sig].w,
    });
    if v.bits.iter().any(|b| !matches!(b, Bit::Zero | Bit::One)) {
        return None;
    }
    Some(v.as_i128())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lexer;
    use crate::parser::Parser;
    use crate::sim::Sim;

    fn source_of(sv: &str, top: &str) -> Source {
        let design = Parser::new(lexer::tokenize(sv), "t.sv").parse_design();
        let mut sim = Sim::new(design);
        sim.build(top);
        Source::from_scope(&sim, sim.top)
    }

    #[test]
    fn one_process_case_on_state_is_an_fsm() {
        let sv = r#"
module light(input clk, input rst_n, input go, output reg [1:0] state);
  localparam IDLE = 2'd0, WAIT = 2'd1, RUN = 2'd2;
  always @(posedge clk or negedge rst_n) begin
    if (!rst_n) state <= IDLE;
    else case (state)
      IDLE: state <= go ? WAIT : IDLE;
      WAIT: state <= RUN;
      RUN:  state <= IDLE;
      default: state <= IDLE;
    endcase
  end
endmodule
"#;
        let src = source_of(sv, "light");
        let fsm = detect(&src).expect("one-process FSM");
        assert_eq!(fsm.state_sig, "state");
        assert!(fsm.states.len() >= 3, "states: {:?}", fsm.states);
        assert!(fsm.transitions.len() >= 3, "arcs: {:?}", fsm.transitions);
        assert_eq!(fsm.reset, Some(0));
        // IDLE --go--> WAIT and IDLE --!go--> IDLE
        assert!(
            fsm.transitions
                .iter()
                .any(|t| t.from == 0 && t.to == 1 && t.cond.contains("go")),
            "go edge: {:?}",
            fsm.transitions
        );
        // Self-loops and labels stay inside the panel (the !go arc used to
        // climb past y = 0 on the top state).
        let pad = 1.0;
        for b in &fsm.bubbles {
            assert!(b.cx - b.r >= -pad && b.cx + b.r <= fsm.w + pad);
            assert!(b.cy - b.r >= TITLE_CLEAR - pad && b.cy + b.r <= fsm.h + pad);
        }
        for arc in &fsm.arcs {
            for &(x, y) in &arc.pts {
                assert!(
                    x >= -pad && x <= fsm.w + pad && y >= -pad && y <= fsm.h + pad,
                    "arc point ({x},{y}) outside {}×{}",
                    fsm.w,
                    fsm.h
                );
            }
            if let Some((x, y)) = arc.label_at {
                assert!(
                    x >= -pad && x <= fsm.w + pad && y >= -pad && y <= fsm.h + pad,
                    "label ({x},{y}) outside {}×{}",
                    fsm.w,
                    fsm.h
                );
            }
        }
    }

    #[test]
    fn two_process_next_state_is_an_fsm() {
        let sv = r#"
module tl(input clk, input rst_n, input tick, output reg [1:0] state);
  localparam S0 = 2'd0, S1 = 2'd1, S2 = 2'd2;
  reg [1:0] next;
  always @(posedge clk or negedge rst_n) begin
    if (!rst_n) state <= S0;
    else state <= next;
  end
  always @* begin
    if (tick) case (state)
      S0: next = S1;
      S1: next = S2;
      S2: next = S0;
      default: next = S0;
    endcase
    else next = state;
  end
endmodule
"#;
        let src = source_of(sv, "tl");
        // `next = state` when !tick is not a constant — stay transitions may be thin,
        // but the tick edges must be found.
        let fsm = detect(&src).expect("two-process FSM");
        assert_eq!(fsm.state_sig, "state");
        assert!(fsm.states.len() >= 3);
        assert!(
            fsm.transitions.iter().any(|t| t.from == 0 && t.to == 1),
            "{:?}",
            fsm.transitions
        );
    }

    #[test]
    fn a_plain_counter_is_not_an_fsm() {
        let sv = r#"
module ctr(input clk, input rst_n, output reg [3:0] q);
  always @(posedge clk or negedge rst_n) begin
    if (!rst_n) q <= 0;
    else q <= q + 1;
  end
endmodule
"#;
        let src = source_of(sv, "ctr");
        assert!(detect(&src).is_none());
    }

    #[test]
    fn a_mux_case_without_a_register_is_not_an_fsm() {
        let sv = r#"
module mux(input [1:0] sel, input a, b, c, d, output reg y);
  always @* case (sel)
    2'b00: y = a;
    2'b01: y = b;
    2'b10: y = c;
    2'b11: y = d;
  endcase
endmodule
"#;
        let src = source_of(sv, "mux");
        assert!(detect(&src).is_none());
    }

    /// Two-process with multi-assign `case` arms (next + side effects), the
    /// shape `tlfsm.v` uses — detection must not require single-assign arms.
    #[test]
    fn two_process_with_side_effect_arms_is_still_an_fsm() {
        let sv = r#"
module tl(input clk, input rst_n, input tick, output reg [2:0] state);
  localparam S0 = 3'd0, S1 = 3'd1, S2 = 3'd2, S3 = 3'd3;
  reg [2:0] next;
  reg load;
  always @(posedge clk or negedge rst_n) begin
    if (!rst_n) state <= S0;
    else state <= next;
  end
  always @* begin
    if (tick) case (state)
      S0: begin next = S1; load = 1'b1; end
      S1: begin next = S2; load = 1'b1; end
      S2: begin next = S3; load = 1'b1; end
      S3: begin next = S0; load = 1'b1; end
      default: begin next = S0; load = 1'b0; end
    endcase
    else begin next = state; load = 1'b0; end
  end
endmodule
"#;
        let src = source_of(sv, "tl");
        let fsm = detect(&src).expect("multi-assign arms still an FSM");
        assert_eq!(fsm.state_sig, "state");
        assert!(fsm.states.len() >= 4, "{:?}", fsm.states);
        assert!(fsm.transitions.len() >= 4, "{:?}", fsm.transitions);
    }

    /// The bundled traffic-light after preprocessing (macros become literals).
    #[test]
    fn the_bundled_tlfsm_is_recognised() {
        let dir = std::path::Path::new("examples");
        let cnt = std::fs::read_to_string(dir.join("cntclk.v")).expect("cntclk.v");
        let sv = std::fs::read_to_string(dir.join("verilog/tlfsm.v")).expect("tlfsm.v");
        let mut pp = crate::preproc::Preproc::new();
        let expanded = pp.run(&format!("{cnt}\n{sv}"), dir.join("verilog").as_path());
        let design = Parser::new(lexer::tokenize(&expanded), "tlfsm.v").parse_design();
        let mut sim = Sim::new(design);
        sim.build("tlfsm");
        let src = Source::from_scope(&sim, sim.top);
        let fsm = detect(&src).expect("tlfsm is a two-process FSM");
        assert_eq!(fsm.state_sig, "state");
        assert!(
            fsm.states.len() >= 4,
            "START/NS/NY/EW/EY expected, got {:?}",
            fsm.states
        );
        assert!(fsm.transitions.len() >= 4, "{:?}", fsm.transitions);
    }
}
