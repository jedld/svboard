// Elaboration + cycle-based 2-state simulation.
// Signal model: arena of Sig nodes. Packed signals own `bits` plus `dims` (element counts,
// outermost first; element width elem_w). Unpacked arrays own `children`. Reads/writes resolve
// to (sig, element-path, bit-range).
#![allow(dead_code)]

use crate::ast::*;
use std::collections::HashMap;

// ---------------- values ----------------
#[derive(Clone, Debug)]
pub struct Val {
    pub bits: Vec<bool>, // index 0 = LSB
    pub signed: bool,
}

impl Val {
    pub fn zero(n: usize) -> Val {
        Val {
            bits: vec![false; n.max(1)],
            signed: false,
        }
    }
    pub fn from_i128(v: i128, n: usize) -> Val {
        let n = n.max(1);
        Val {
            bits: (0..n).map(|i| (v >> i) & 1 == 1).collect(),
            signed: true,
        }
    }
    pub fn width(&self) -> usize {
        self.bits.len()
    }
    pub fn top(&self) -> bool {
        *self.bits.last().unwrap_or(&false)
    }
    pub fn as_u64(&self) -> u64 {
        let mut r: u64 = 0;
        for (i, b) in self.bits.iter().enumerate().take(64) {
            if *b {
                r |= 1u64 << i;
            }
        }
        r
    }
    pub fn as_i128(&self) -> i128 {
        let mut r: i128 = 0;
        for (i, b) in self.bits.iter().enumerate() {
            if *b {
                r |= 1i128 << i;
            }
        }
        if self.signed && self.bits.len() < 127 && self.top() {
            r |= -1i128 << self.bits.len();
        }
        r
    }
    pub fn to_int(&self) -> i128 {
        if self.signed {
            self.as_i128()
        } else {
            self.as_u64() as i128
        }
    }
    pub fn resize(&self, n: usize, signed_fill: bool) -> Val {
        let n = n.max(1);
        let mut b = self.bits.clone();
        if b.len() < n {
            let fill = if signed_fill && self.top() {
                true
            } else {
                false
            };
            b.resize(n, fill);
        } else if b.len() > n {
            b.truncate(n);
        }
        Val {
            bits: b,
            signed: self.signed,
        }
    }
    pub fn fmt_hex(&self) -> String {
        let mut nibs: Vec<u8> = Vec::new();
        let mut i = 0;
        while i < self.bits.len() {
            let mut nib = 0u8;
            for j in 0..4 {
                if i + j < self.bits.len() && self.bits[i + j] {
                    nib |= 1 << j;
                }
            }
            nibs.push(nib);
            i += 4;
        }
        if nibs.is_empty() {
            nibs.push(0);
        }
        let s: String = nibs.iter().rev().map(|n| format!("{:X}", n)).collect();
        format!("{}'h{}", self.bits.len(), s)
    }
    pub fn fmt_bin(&self) -> String {
        let s: String = self
            .bits
            .iter()
            .rev()
            .map(|b| if *b { '1' } else { '0' })
            .collect();
        format!("{}'b{}", self.bits.len(), s)
    }
    /// Board-friendly value: all-zero wide values collapse to `W'h0`, and long
    /// hex is elided in the middle (`W'hDEAD…BEEF`). Full text stays in inspectors.
    pub fn fmt_compact(&self) -> String {
        let full = self.fmt_auto();
        if self.bits.len() <= 32 {
            return full;
        }
        if self.bits.iter().all(|b| !*b) {
            return format!("{}'h0", self.bits.len());
        }
        let (w, h) = full.split_once("'h").unwrap_or(("", &full));
        let h = h.trim_start_matches('0');
        let h = if h.is_empty() { "0" } else { h };
        if h.len() <= 8 {
            return format!("{w}'h{h}");
        }
        format!("{w}'h{}…{}", &h[..4], &h[h.len() - 4..])
    }
    pub fn fmt_auto(&self) -> String {
        if self.bits.len() <= 1 {
            if self.top() { "1".into() } else { "0".into() }
        } else if self.bits.len() <= 16 {
            if self.signed {
                self.as_i128().to_string()
            } else {
                self.as_u64().to_string()
            }
        } else {
            self.fmt_hex()
        }
    }
}

// ---------------- signals ----------------
#[derive(Clone, Debug)]
pub struct Sig {
    pub name: String,
    pub w: usize, // total packed bit width
    pub elem_w: usize,
    pub dims: Vec<usize>, // packed element multiplicities, outermost first
    pub signed: bool,
    pub bits: Vec<bool>,                     // leaf storage
    pub children: Vec<usize>,                // unpacked arrays only; index 0 first
    pub fields: Vec<(String, usize, usize)>, // struct fields: name, lsb, width
}

#[derive(Clone, Debug)]
pub struct Loc {
    pub sig: usize,
    pub path: Vec<usize>, // element indices into dims (packed) or children (unpacked)
    pub lo: usize,
    pub w: usize,
}

// ---------------- scopes ----------------
#[derive(Clone, Debug)]
pub struct PortConn {
    pub port: String,
    pub dir: String,
    pub child_sig: usize,
    pub loc: Loc,
}

#[derive(Clone, Debug)]
pub struct Scope {
    pub name: String,
    pub path: String,
    pub module: String,
    pub parent: usize,
    pub is_gen: bool,
    pub params: HashMap<String, i128>,
    pub typedefs: HashMap<String, PType>,
    pub consts: HashMap<String, i128>,
    pub signals: HashMap<String, usize>,
    pub sig_order: Vec<usize>,
    pub children: Vec<usize>,
    pub assigns: Vec<(Expr, Expr)>,
    pub ffs: Vec<Always>,
    pub combs: Vec<Always>,
    pub conns: Vec<PortConn>,
    pub ports: Vec<(String, usize, String)>, // name, sig, dir
}

#[derive(Clone)]
pub struct Env {
    pub scope: usize,
    pub locals: HashMap<String, i128>,
}

pub struct Sim {
    pub design: Design,
    pub pkg_types: HashMap<String, PType>,
    pub pkg_consts: HashMap<String, i128>,
    pub scopes: Vec<Scope>,
    pub sigs: Vec<Sig>,
    pub top: usize,
    pub warnings: Vec<String>,
    pub clk_sig: usize,
    pub clk_high: bool,
    pub cycles: u64,
    pub clk_period: f64,
    pub time_ns: f64,
    event_levels: Vec<Vec<Vec<bool>>>,
}

const NO_PARENT: usize = usize::MAX;

impl Sim {
    pub fn new(design: Design) -> Sim {
        let mut pkg_types = HashMap::new();
        let mut pkg_consts = HashMap::new();
        for p in &design.packages {
            for (n, t) in &p.typedefs {
                for (m, v) in &t.enum_members {
                    pkg_consts.insert(m.clone(), *v);
                }
                pkg_types.insert(n.clone(), t.clone());
            }
        }
        Sim {
            design,
            pkg_types,
            pkg_consts,
            scopes: Vec::new(),
            sigs: Vec::new(),
            top: 0,
            warnings: Vec::new(),
            clk_sig: usize::MAX,
            clk_high: false,
            cycles: 0,
            clk_period: 10.0,
            time_ns: 0.0,
            event_levels: Vec::new(),
        }
    }

    fn warn(&mut self, m: impl Into<String>) {
        let m = m.into();
        if !self.warnings.contains(&m) {
            self.warnings.push(m);
        }
    }

    fn new_sig(&mut self, name: &str) -> usize {
        self.sigs.push(Sig {
            name: name.to_string(),
            w: 1,
            elem_w: 1,
            dims: Vec::new(),
            signed: false,
            bits: vec![false],
            children: Vec::new(),
            fields: Vec::new(),
        });
        self.sigs.len() - 1
    }

    fn add_scope(
        &mut self,
        name: &str,
        path: &str,
        module: &str,
        parent: usize,
        is_gen: bool,
    ) -> usize {
        self.scopes.push(Scope {
            name: name.to_string(),
            path: path.to_string(),
            module: module.to_string(),
            parent,
            is_gen,
            params: HashMap::new(),
            typedefs: self.pkg_types.clone(),
            consts: self.pkg_consts.clone(),
            signals: HashMap::new(),
            sig_order: Vec::new(),
            children: Vec::new(),
            assigns: Vec::new(),
            ffs: Vec::new(),
            combs: Vec::new(),
            conns: Vec::new(),
            ports: Vec::new(),
        });
        self.scopes.len() - 1
    }

    // ---------------- typedef / width ----------------
    fn lookup_typedef<'a>(&'a self, sid: usize, nm: &str) -> Option<&'a PType> {
        let mut s = sid;
        if s == NO_PARENT {
            return self.pkg_types.get(nm);
        }
        loop {
            if let Some(t) = self.scopes[s].typedefs.get(nm) {
                return Some(t);
            }
            if self.scopes[s].parent == NO_PARENT {
                break;
            }
            s = self.scopes[s].parent;
        }
        self.pkg_types.get(nm)
    }

    // returns (w, elem_w, dims, signed, struct fields)
    fn resolve_type(
        &mut self,
        t: &PType,
        sid: usize,
    ) -> (usize, usize, Vec<usize>, bool, Vec<(String, usize, usize)>) {
        let mut ty = t.clone();
        if ty.struct_fields.is_empty() && ty.enum_members.is_empty() && ty.enum_base.is_none() {
            if let Some(last) = ty.pkg_path.last() {
                if last != "logic" && last != "bit" && last != "wire" && last != "reg" {
                    if let Some(td) = self.lookup_typedef(sid, last).cloned() {
                        ty.struct_fields = td.struct_fields.clone();
                        ty.enum_members = td.enum_members.clone();
                        ty.enum_base = td.enum_base.clone();
                        if ty.dims.is_empty() {
                            ty.dims = td.dims.clone();
                        }
                    }
                }
            }
        }
        if !ty.struct_fields.is_empty() {
            let mut fields: Vec<(String, usize, usize)> = Vec::new();
            let total: usize = ty
                .struct_fields
                .iter()
                .map(|(_, f)| self.resolve_type(f, sid).0)
                .sum();
            let total = total.max(1);
            let mut msb = total;
            for (n, f) in ty.struct_fields.clone() {
                let fw = self.resolve_type(&f, sid).0.max(1);
                msb -= fw;
                fields.push((n, msb, fw));
            }
            return (total, total, Vec::new(), ty.signed, fields);
        }
        if !ty.enum_members.is_empty() {
            if let Some(b) = ty.enum_base.clone() {
                let (w, ew, dims, sg, _) = self.resolve_type(&b, sid);
                if ty.dims.is_empty() {
                    return (w, ew, dims, sg, Vec::new());
                }
            }
        }
        if ty.is_int {
            return (32, 32, vec![32], true, Vec::new());
        }
        if ty.is_real || ty.is_string {
            return (64, 64, vec![64], false, Vec::new());
        }
        if ty.dims.is_empty() {
            return (1, 1, Vec::new(), ty.signed, Vec::new());
        }
        let env0 = Env {
            scope: sid,
            locals: HashMap::new(),
        };
        let mut dims = Vec::new();
        let mut total = 1usize;
        let mut last_cnt = 1usize;
        for (a, b) in &ty.dims {
            let av = self.eval_const(a, sid).unwrap_or(0);
            let bv = self.eval_const(b, sid).unwrap_or(0);
            let _ = &env0;
            let cnt = (av - bv).abs() as usize + 1;
            dims.push(cnt);
            total *= cnt;
            last_cnt = cnt;
        }
        // Element width of the innermost packed dimension: only nested packed
        // dims have multi-bit elements (e.g. `reg [3:0][7:0]` has 8-bit
        // elements); a single packed dimension like `reg [25:0]` is a vector
        // of *bits*, so its elements are 1 bit wide.
        let elem_w = if dims.len() > 1 { last_cnt.max(1) } else { 1 };
        (total.max(1), elem_w, dims, ty.signed, Vec::new())
    }

    fn eval_const(&self, e: &Expr, sid: usize) -> Option<i128> {
        let env = Env {
            scope: sid,
            locals: HashMap::new(),
        };
        self.eval_expr(e, &env).ok().map(|v| v.to_int())
    }

    fn declare_sig(&mut self, t: &PType, extra_dims: &[Expr], name: &str, sid: usize) -> usize {
        let (w, elem_w, dims, signed, fields) = self.resolve_type(t, sid);
        let id = self.new_sig(name);
        self.sigs[id].w = w;
        self.sigs[id].elem_w = elem_w;
        self.sigs[id].dims = dims.clone();
        self.sigs[id].signed = signed;
        self.sigs[id].bits = vec![false; w];
        self.sigs[id].fields = fields.clone();
        if !extra_dims.is_empty() {
            let mut count: usize = 1;
            for d in extra_dims {
                let cnt = self.eval_const(d, sid).unwrap_or(0).max(0) as usize;
                count *= cnt;
            }
            let mut sub: Vec<Expr> = Vec::new();
            if extra_dims.len() > 1 {
                sub.extend_from_slice(&extra_dims[1..]);
            }
            for _ in 0..count {
                let child = if sub.is_empty() {
                    let cid = self.new_sig(name);
                    self.sigs[cid].w = w;
                    self.sigs[cid].elem_w = elem_w;
                    self.sigs[cid].dims = dims.clone();
                    self.sigs[cid].signed = signed;
                    self.sigs[cid].bits = vec![false; w];
                    self.sigs[cid].fields = fields.clone();
                    cid
                } else {
                    self.declare_sig(t, &sub, name, sid)
                };
                self.sigs[id].children.push(child);
            }
            self.sigs[id].bits = Vec::new();
        }
        id
    }

    // ---------------- elaboration ----------------
    pub fn build(&mut self, top_name: &str) {
        self.event_levels.clear();
        self.scopes.clear();
        self.sigs.clear();
        self.pkg_consts.clear();
        self.pkg_types.clear();
        for p in &self.design.packages {
            for (n, t) in &p.typedefs {
                for (m, v) in &t.enum_members {
                    self.pkg_consts.insert(m.clone(), *v);
                }
                self.pkg_types.insert(n.clone(), t.clone());
            }
        }
        // package params (with interdependencies) evaluated in a scratch scope
        let fake = self.add_scope("<pkg>", "<pkg>", "<pkg>", NO_PARENT, false);
        for p in &self.design.packages {
            for it in &p.items.clone() {
                if let GenItem::Decl {
                    kind, name, init, ..
                } = it
                {
                    if (kind == "param" || kind == "localparam") && init.is_some() {
                        let v = self.eval_const(init.as_ref().unwrap(), fake).unwrap_or(0);
                        self.pkg_consts.insert(name.clone(), v);
                        self.scopes[fake].consts.insert(name.clone(), v);
                    }
                }
            }
        }
        self.scopes.clear();
        self.sigs.clear();
        // re-seed typedefs/consts for real scopes
        for p in &self.design.packages {
            for (n, t) in &p.typedefs {
                self.pkg_types.insert(n.clone(), t.clone());
            }
        }
        let def = self
            .design
            .modules
            .iter()
            .find(|m| m.name == top_name)
            .cloned();
        let Some(def) = def else {
            self.warn(format!("top module '{}' not found", top_name));
            return;
        };
        let env0 = Env {
            scope: NO_PARENT,
            locals: HashMap::new(),
        };
        let top = self.elaborate(&def, NO_PARENT, &env0, &[], top_name, top_name);
        self.top = top;
        for (pn, sid, _) in self.scopes[top].ports.clone() {
            if pn == "clk" || pn.ends_with("_clk") || pn.ends_with("clk") {
                self.clk_sig = sid;
            }
        }
        if self.clk_sig == usize::MAX {
            // testbench tops declare clk as a local signal rather than a port
            let mut names: Vec<(String, usize)> = self.scopes[top]
                .signals
                .iter()
                .map(|(n, s)| (n.clone(), *s))
                .collect();
            names.sort();
            if let Some((_, sid)) = names
                .into_iter()
                .find(|(n, _)| n == "clk" || n.ends_with("clk"))
            {
                self.clk_sig = sid;
            }
        }
        for s in 0..self.scopes.len() {
            let env = self.mk_env(s);
            let events: Vec<String> = self.scopes[s].ffs.iter()
                .flat_map(|a| a.events.iter().cloned()).collect();
            for event in events {
                let name = event.split_whitespace().nth(1).unwrap_or("");
                if self.find_sig(&env, name).is_none() {
                    self.warn(format!("unresolved edge signal '{}' in {}", name, self.scopes[s].path));
                }
            }
        }
        self.settle();
    }

    fn elaborate(
        &mut self,
        def: &ModuleDef,
        parent: usize,
        penv: &Env,
        overrides: &[(String, Expr)],
        name: &str,
        path: &str,
    ) -> usize {
        let sid = self.add_scope(name, path, &def.name, parent, false);
        if parent != NO_PARENT {
            self.scopes[parent].children.push(sid);
        }
        for (n, t) in &def.typedefs {
            for (m, v) in &t.enum_members {
                self.scopes[sid].consts.insert(m.clone(), *v);
            }
            self.scopes[sid].typedefs.insert(n.clone(), t.clone());
        }
        // Parameters in source order: an instance override wins (evaluated in
        // the parent env); a default — including `parameter X = Y` where Y is
        // another parameter of this same module, and all localparams — is
        // evaluated in this module's own param scope so earlier entries are
        // visible (previously defaults evaluated in the parent env, silently
        // turning `OUT_PORTS = ROWS` into 0).
        for p in def.params.clone() {
            let v = if let Some((_, e)) = overrides.iter().find(|(n, _)| n == &p.name) {
                self.eval_expr_in(e, penv)
            } else if let Some(i) = &p.init {
                let env = Env {
                    scope: sid,
                    locals: HashMap::new(),
                };
                self.eval_expr_in(i, &env)
            } else {
                0
            };
            self.scopes[sid].params.insert(p.name.clone(), v.max(0));
        }
        for port in def.ports.clone() {
            let mut t = port.ty.clone();
            let dims = t.unpacked.clone();
            t.unpacked.clear();
            let id = self.declare_sig(&t, &dims, &port.name, sid);
            self.scopes[sid].signals.insert(port.name.clone(), id);
            self.scopes[sid].sig_order.push(id);
            self.scopes[sid]
                .ports
                .push((port.name.clone(), id, port.dir.clone()));
        }
        let mut env = Env {
            scope: sid,
            locals: HashMap::new(),
        };
        self.add_items(&def.items, sid, &mut env);
        sid
    }

    fn eval_expr_in(&self, e: &Expr, env: &Env) -> i128 {
        self.eval_expr(e, env).map(|v| v.to_int()).unwrap_or(0)
    }

    fn add_items(&mut self, items: &[GenItem], sid: usize, env: &mut Env) {
        for it in items {
            match it {
                GenItem::Decl {
                    kind,
                    ty,
                    name,
                    dims,
                    init,
                } => {
                    if kind == "typedef" {
                        for (m, v) in &ty.enum_members {
                            self.scopes[sid].consts.insert(m.clone(), *v);
                        }
                        self.scopes[sid].typedefs.insert(name.clone(), ty.clone());
                        continue;
                    }
                    if kind == "param" || kind == "localparam" {
                        let v = init
                            .as_ref()
                            .map(|i| self.eval_expr_in(i, env))
                            .unwrap_or(0);
                        self.scopes[sid].params.insert(name.clone(), v.max(0));
                        continue;
                    }
                    if kind == "var" {
                        continue;
                    }
                    let t = ty.clone();
                    let id = self.declare_sig(&t, dims, name, sid);
                    self.scopes[sid].signals.insert(name.clone(), id);
                    self.scopes[sid].sig_order.push(id);
                    if let Some(i) = init {
                        self.scopes[sid]
                            .assigns
                            .push((Expr::Id(name.clone()), i.clone()));
                    }
                }
                GenItem::Assign(l, r) => self.scopes[sid].assigns.push((l.clone(), r.clone())),
                GenItem::Task(_, _) => {}
                GenItem::SimulationWarning(message) => {
                    self.warn(format!("{}: {}", self.scopes[sid].path, message));
                }
                GenItem::Always(a) => {
                    if a.kind == "ff" {
                        self.scopes[sid].ffs.push(a.clone());
                    } else {
                        self.scopes[sid].combs.push(a.clone());
                    }
                }
                GenItem::Inst {
                    module,
                    params,
                    name,
                    conns,
                } => {
                    if matches!(module.as_str(), "and" | "or" | "xor" | "nand" | "nor" | "xnor" | "buf" | "not") {
                        if !params.is_empty() || conns.iter().any(|(port, _)| !port.is_empty())
                            || conns.len() < if matches!(module.as_str(), "buf" | "not") { 2 } else { 3 }
                        {
                            self.warn(format!("invalid or unsupported {} primitive at {}.{}", module, self.scopes[sid].path, name));
                            continue;
                        }
                        let input = |expr: &Expr| Expr::Cast(
                            Box::new(Expr::Num("1".into())),
                            Box::new(Expr::Call("$unsigned".into(), vec![expr.clone()])),
                        );
                        if matches!(module.as_str(), "buf" | "not") {
                            let mut value = input(&conns.last().unwrap().1);
                            if module == "not" {
                                value = Expr::Unary("~", Box::new(value));
                            }
                            for (_, output) in &conns[..conns.len() - 1] {
                                self.scopes[sid].assigns.push((output.clone(), value.clone()));
                            }
                        } else {
                            let op = match module.as_str() {
                                "and" | "nand" => "&",
                                "or" | "nor" => "|",
                                _ => "^",
                            };
                            let mut inputs = conns[1..].iter();
                            let mut value = input(&inputs.next().unwrap().1);
                            for (_, expr) in inputs {
                                value = Expr::Bin(op, Box::new(value), Box::new(input(expr)));
                            }
                            if matches!(module.as_str(), "nand" | "nor" | "xnor") {
                                value = Expr::Unary("~", Box::new(value));
                            }
                            self.scopes[sid].assigns.push((conns[0].1.clone(), value));
                        }
                        continue;
                    }
                    let child_def = match self.design.modules.iter().find(|m| m.name == *module) {
                        Some(d) => d.clone(),
                        None => {
                            self.warn(format!(
                                "unknown module '{}' (instance {}.{})",
                                module, self.scopes[sid].path, name
                            ));
                            continue;
                        }
                    };
                    let mut anc = sid;
                    let mut recursive = false;
                    while anc != NO_PARENT {
                        if self.scopes[anc].module == *module {
                            recursive = true;
                            break;
                        }
                        anc = self.scopes[anc].parent;
                    }
                    if recursive {
                        self.warn(format!(
                            "recursive instantiation of '{}' at {}.{} skipped",
                            module, self.scopes[sid].path, name
                        ));
                        continue;
                    }
                    let p = format!("{}.{}", self.scopes[sid].path, name);
                    let cs = self.elaborate(&child_def, sid, env, params, name, &p);
                    let declared_dirs: HashMap<String, String> = child_def
                        .ports
                        .iter()
                        .map(|pp| (pp.name.clone(), pp.dir.clone()))
                        .collect();
                    let mut connected: Vec<String> = Vec::new();
                    for (idx, (pn, expr)) in conns.iter().enumerate() {
                        // Resolve positional connections (empty name) by order.
                        let pn: String = if pn.is_empty() {
                            child_def
                                .ports
                                .get(idx)
                                .map(|p| p.name.clone())
                                .unwrap_or_default()
                        } else {
                            pn.clone()
                        };
                        let expr = expr.clone();
                        let port_sig = match self.scopes[cs].signals.get(&pn) {
                            Some(&s) => s,
                            None => {
                                self.warn(format!(
                                    "{}.{}: no such port '{}' on module {}",
                                    self.scopes[sid].path, name, pn, module
                                ));
                                continue;
                            }
                        };
                        let dir = declared_dirs
                            .get(&pn)
                            .cloned()
                            .unwrap_or_else(|| "input".into());
                        if matches!(expr, Expr::Unconnected) {
                            connected.push(pn);
                            continue;
                        }
                        let loc = match self.try_resolve(&expr, env) {
                            Some(l) => l,
                            None => {
                                // tie-off: constant expression (e.g. '0)
                                if let Some(v) = self.eval_expr(&expr, env).ok() {
                                    let lw = self.sigs[port_sig].w;
                                    let rv = v.resize(lw, false);
                                    self.write_loc(
                                        &Loc {
                                            sig: port_sig,
                                            path: vec![],
                                            lo: 0,
                                            w: lw,
                                        },
                                        rv,
                                    );
                                    // freeze: remove from connectable by marking conn with sig==usize::MAX
                                    self.scopes[cs].conns.push(PortConn {
                                        port: pn.clone(),
                                        dir: "const".into(),
                                        child_sig: port_sig,
                                        loc: Loc {
                                            sig: usize::MAX,
                                            path: vec![],
                                            lo: 0,
                                            w: 0,
                                        },
                                    });
                                    connected.push(pn.clone());
                                }
                                continue;
                            }
                        };
                        self.scopes[cs].conns.push(PortConn {
                            port: pn.clone(),
                            dir,
                            child_sig: port_sig,
                            loc,
                        });
                        connected.push(pn.clone());
                    }
                    // auto-connect unconnected ports by exact name (heuristic for
                    // partially-broken skeletons)
                    for (pn, psig, dir) in self.scopes[cs].ports.clone() {
                        if connected.contains(&pn) {
                            continue;
                        }
                        if let Some(parent_sig) = self.find_sig(env, &pn) {
                            let pw = self.sigs[parent_sig].w;
                            self.scopes[cs].conns.push(PortConn {
                                port: pn.clone(),
                                dir,
                                child_sig: psig,
                                loc: Loc {
                                    sig: parent_sig,
                                    path: vec![],
                                    lo: 0,
                                    w: pw,
                                },
                            });
                            self.warn(format!(
                                "{}.{}: port '{}' not connected; auto-linked by name to net '{}'",
                                self.scopes[sid].path, name, pn, pn
                            ));
                        } else if dir == "input" || dir == "inout" {
                            self.warn(format!(
                                "{}.{}: input port '{}' left floating",
                                self.scopes[sid].path, name, pn
                            ));
                        }
                    }
                }
                GenItem::ForGen {
                    var,
                    init,
                    cond,
                    step,
                    items,
                    name,
                } => {
                    let mut i = self.eval_expr_in(init, env);
                    let mut guard = 0i64;
                    while guard < 100000 {
                        let mut e2 = env.clone();
                        e2.locals.insert(var.clone(), i);
                        if self.eval_expr_in(cond, &e2) == 0 {
                            break;
                        }
                        let base_lbl = name.clone().unwrap_or_else(|| format!("gen_{}", var));
                        let lbl = format!("{}[{}]", base_lbl, i);
                        let p = format!("{}.{}", self.scopes[sid].path, lbl);
                        let modname = self.scopes[sid].module.clone();
                        let params = self.scopes[sid].params.clone();
                        let tds = self.scopes[sid].typedefs.clone();
                        let cts = self.scopes[sid].consts.clone();
                        let sigs = self.scopes[sid].signals.clone();
                        let sub = self.add_scope(&lbl, &p, &modname, sid, true);
                        self.scopes[sub].params = params;
                        self.scopes[sub].params.insert(var.clone(), i);
                        self.scopes[sub].typedefs = tds;
                        self.scopes[sub].consts = cts;
                        self.scopes[sub].signals = sigs;
                        self.scopes[sid].children.push(sub);
                        let mut e3 = Env {
                            scope: sub,
                            locals: HashMap::new(),
                        };
                        self.add_items(items, sub, &mut e3);
                        // remove signal map copies that belong to the scope itself
                        // (they alias parent sigs on purpose)
                        // `i++`/`i--` already evaluate to the updated value; a bare
                        // expression (parser stops at `=`) is treated as a +1 step.
                        let next = self.eval_expr_in(step, &e2);
                        i = if matches!(step, Expr::PostOp(..)) {
                            next
                        } else {
                            next + 1
                        };
                        guard += 1;
                    }
                }
                GenItem::IfGen { cond, t, e } => {
                    let c = self.eval_expr_in(cond, env);
                    if c != 0 {
                        self.add_items(t, sid, env);
                    } else {
                        self.add_items(e, sid, env);
                    }
                }
            }
        }
    }

    // ---------------- name / ref resolution ----------------
    fn lookup_param(&self, env: &Env, name: &str) -> Option<i128> {
        if let Some(v) = env.locals.get(name) {
            return Some(*v);
        }
        if env.scope != NO_PARENT {
            let mut s = env.scope;
            loop {
                if let Some(v) = self.scopes[s].params.get(name) {
                    return Some(*v);
                }
                if self.scopes[s].parent == NO_PARENT {
                    break;
                }
                s = self.scopes[s].parent;
            }
        }
        self.pkg_consts.get(name).copied()
    }

    fn enum_const(&self, env: &Env, n: &str) -> Option<i128> {
        if env.scope != NO_PARENT {
            let mut s = env.scope;
            loop {
                if let Some(v) = self.scopes[s].consts.get(n) {
                    return Some(*v);
                }
                if self.scopes[s].parent == NO_PARENT {
                    break;
                }
                s = self.scopes[s].parent;
            }
        }
        self.pkg_consts.get(n).copied()
    }

    fn find_sig(&self, env: &Env, name: &str) -> Option<usize> {
        let mut s = env.scope;
        if s == NO_PARENT {
            return None;
        }
        loop {
            if let Some(&id) = self.scopes[s].signals.get(name) {
                return Some(id);
            }
            if self.scopes[s].parent == NO_PARENT {
                return None;
            }
            s = self.scopes[s].parent;
        }
    }

    pub fn try_resolve(&self, e: &Expr, env: &Env) -> Option<Loc> {
        match e {
            Expr::Id(n) => {
                if self.lookup_param(env, n).is_some() || self.enum_const(env, n).is_some() {
                    return None;
                }
                let id = self.find_sig(env, n)?;
                Some(Loc {
                    sig: id,
                    path: vec![],
                    lo: 0,
                    w: self.sigs[id].w,
                })
            }
            Expr::Scoped(p) => {
                let last = p.last()?;
                let id = self.find_sig(env, last)?;
                Some(Loc {
                    sig: id,
                    path: vec![],
                    lo: 0,
                    w: self.sigs[id].w,
                })
            }
            Expr::Field(inner, f) => {
                let mut l = self.try_resolve(inner, env)?;
                let leaf = self.leaf_of(&l)?;
                let (lsb, fw) = self.sigs[leaf]
                    .fields
                    .iter()
                    .find(|(n, _, _)| n == f)
                    .map(|(_, l, w)| (*l, *w))?;
                l.lo += lsb;
                l.w = fw;
                Some(l)
            }
            Expr::Index(inner, idx) => {
                let mut l = self.try_resolve(inner, env)?;
                let iv = self.eval_expr(idx, env).ok()?.to_int().max(0) as usize;
                let leaf = self.leaf_of(&l)?;
                if !self.sigs[leaf].children.is_empty() {
                    if iv < self.sigs[leaf].children.len() {
                        let c = self.sigs[leaf].children[iv];
                        return Some(Loc {
                            sig: c,
                            path: vec![],
                            lo: 0,
                            w: self.sigs[c].w,
                        });
                    }
                    return None;
                }
                if !self.sigs[leaf].dims.is_empty() {
                    let d = self.sigs[leaf].dims.len();
                    if l.path.len() < d && iv < self.sigs[leaf].dims[l.path.len()] {
                        l.path.push(iv);
                        let ew = self.sigs[leaf].elem_w;
                        l.lo = 0;
                        l.w = ew;
                        return Some(l);
                    }
                    return None;
                }
                None
            }
            Expr::Range(inner, a, b) => {
                let mut l = self.try_resolve(inner, env)?;
                let leaf = self.leaf_of(&l)?;
                let av = self.eval_expr(a, env).ok()?.to_int();
                let bv = self.eval_expr(b, env).ok()?.to_int();
                let (hi, lo) = if av >= bv { (av, bv) } else { (bv, av) };
                if !self.sigs[leaf].dims.is_empty()
                    && lo == hi
                    && l.path.len() + 1 < self.sigs[leaf].dims.len()
                {
                    l.path.push(lo.max(0) as usize);
                    l.lo = 0;
                    l.w = self.sigs[leaf].elem_w;
                    return Some(l);
                }
                if lo < 0 {
                    return None;
                }
                l.lo += lo as usize;
                l.w = ((hi - lo).max(0) as usize) + 1;
                Some(l)
            }
            Expr::Part(inner, base, w) => {
                let mut l = self.try_resolve(inner, env)?;
                let b = self.eval_expr(base, env).ok()?.to_int().max(0) as usize;
                let ww = self.eval_expr(w, env).ok()?.to_int().max(0) as usize;
                l.lo += b;
                l.w = ww.max(1);
                Some(l)
            }
            _ => None,
        }
    }

    // element offset (in bits) for path within packed dims, or child navigation
    fn leaf_of(&self, l: &Loc) -> Option<usize> {
        let mut s = l.sig;
        for &p in &l.path {
            if p < self.sigs[s].children.len() {
                s = self.sigs[s].children[p];
            } else if self.sigs[s].children.is_empty() {
                // remaining path entries index packed dims; bit_off() converts
                // them to a bit offset, so the leaf signal is the current one
                break;
            } else {
                return None;
            }
        }
        Some(s)
    }

    fn bit_off(&self, sig: usize, path: &[usize]) -> usize {
        let s = &self.sigs[sig];
        let mut off = 0usize;
        for (k, &p) in path.iter().enumerate() {
            if k < s.dims.len() && p < s.dims[k] {
                // Bits below this element at this level = product of the
                // remaining packed dimensions. `dims` counts are already in
                // bits (a packed dim is a bit vector), so multiplying by
                // elem_w here double-counted the innermost dimension and
                // pushed every multiport lane past the end of the signal.
                let mut blk = 1usize;
                for d in s.dims[k..].iter().skip(1) {
                    blk *= d;
                }
                off += p * blk;
            }
        }
        off
    }

    // ---------------- read / write ----------------
    pub fn read_loc(&self, l: &Loc) -> Val {
        let leaf = match self.leaf_of(l) {
            Some(s) => s,
            None => return Val::zero(l.w),
        };
        let sig = &self.sigs[leaf];
        if !sig.children.is_empty() && l.path.is_empty() && l.lo == 0 && l.w == sig.w {
            // full unpacked array: element 0 is the first written; LSB side = index 0
            let mut bits: Vec<bool> = Vec::new();
            for c in sig.children.iter() {
                let cv = self.read_loc(&Loc {
                    sig: *c,
                    path: vec![],
                    lo: 0,
                    w: self.sigs[*c].w,
                });
                bits.extend(cv.bits);
            }
            return Val {
                bits: if bits.is_empty() { vec![false] } else { bits },
                signed: false,
            };
        }
        let off = self.bit_off(leaf, &l.path);
        let base = off + l.lo;
        let mut bits = vec![false; l.w.max(1)];
        for k in 0..l.w {
            if base + k < sig.bits.len() {
                bits[k] = sig.bits[base + k];
            }
        }
        let whole = l.path.is_empty() && l.lo == 0 && l.w == sig.w;
        Val {
            bits,
            signed: whole && sig.signed,
        }
    }

    pub fn write_loc(&mut self, l: &Loc, v: Val) -> bool {
        let leaf = match self.leaf_of(l) {
            Some(s) => s,
            None => return false,
        };
        if l.sig != leaf {
            // parent handle with children selected? not used; guard
        }
        let full = l.path.is_empty() && l.lo == 0 && l.w == self.sigs[leaf].w;
        if full && !self.sigs[leaf].children.is_empty() && l.w != 0 {
            let nch = self.sigs[leaf].children.len();
            if nch == 0 {
                return false;
            }
            let cw = self.sigs[leaf].children[0];
            let _ = cw;
            // split v LSB-first across children in order (index 0 = LSB side)
            let mut pos = 0usize;
            let children = self.sigs[leaf].children.clone();
            for c in children {
                let cw2 = self.sigs[c].w;
                let mut slice = vec![false; cw2];
                for k in 0..cw2 {
                    if pos + k < v.bits.len() {
                        slice[k] = v.bits[pos + k];
                    }
                }
                pos += cw2;
                self.write_loc(
                    &Loc {
                        sig: c,
                        path: vec![],
                        lo: 0,
                        w: cw2,
                    },
                    Val {
                        bits: slice,
                        signed: false,
                    },
                );
            }
            return true;
        }
        let fill_signed = v.signed && self.sigs[leaf].signed;
        let rv = v.resize(l.w.max(1), fill_signed);
        let off = self.bit_off(leaf, &l.path);
        let base = off + l.lo;
        let bits = self.sigs[leaf].bits.clone();
        let mut nb = bits;
        for k in 0..rv.width() {
            if base + k < nb.len() {
                nb[base + k] = rv.bits[k];
            }
        }
        self.sigs[leaf].bits = nb;
        true
    }

    // ---------------- expressions ----------------
    pub fn eval_expr(&self, e: &Expr, env: &Env) -> Result<Val, String> {
        match e {
            Expr::Unconnected => Err("cannot evaluate an unconnected port".into()),
            Expr::Num(s) => Ok(self.parse_num(s)),
            Expr::SizedNum(w, s) => {
                let mut v = self.parse_num(s);
                v = v.resize(*w, v.signed);
                Ok(v)
            }
            Expr::Id(n) => {
                if let Some(v) = self.lookup_param(env, n) {
                    return Ok(Val::from_i128(v, 32));
                }
                if let Some(v) = self.enum_const(env, n) {
                    return Ok(Val::from_i128(v, 32));
                }
                match self.try_resolve(e, env) {
                    Some(l) => Ok(self.read_loc(&l)),
                    None => Ok(Val::zero(32)),
                }
            }
            Expr::Scoped(p) => {
                let last = p.last().cloned().unwrap_or_default();
                if let Some(v) = self.enum_const(env, &last) {
                    return Ok(Val::from_i128(v, 32));
                }
                if let Some(v) = self.pkg_consts.get(&last) {
                    return Ok(Val::from_i128(*v, 32));
                }
                match self.try_resolve(e, env) {
                    Some(l) => Ok(self.read_loc(&l)),
                    None => Ok(Val::zero(32)),
                }
            }
            Expr::Field(..) | Expr::Index(..) | Expr::Range(..) | Expr::Part(..) => {
                match self.try_resolve(e, env) {
                    Some(l) => Ok(self.read_loc(&l)),
                    None => match e {
                        Expr::Field(inner, _) | Expr::Index(inner, _) => self.eval_expr(inner, env),
                        _ => Ok(Val::zero(32)),
                    },
                }
            }
            Expr::Concat(items) => {
                let mut vals: Vec<Val> = Vec::new();
                for it in items.iter().rev() {
                    vals.push(self.eval_expr(it, env)?);
                }
                let signed = items.len() == 1 && vals.first().map(|v| v.signed).unwrap_or(false);
                let mut bits: Vec<bool> = Vec::new();
                for v in vals {
                    bits.extend(v.bits);
                }
                Ok(Val {
                    bits: if bits.is_empty() { vec![false] } else { bits },
                    signed,
                })
            }
            Expr::Repeat(n, inner) => {
                let cnt = self.eval_expr(n, env)?.to_int().max(0) as usize;
                let v = self.eval_expr(inner, env)?;
                let mut bits = Vec::with_capacity(cnt * v.width());
                for _ in 0..cnt {
                    bits.extend(v.bits.iter().copied());
                }
                Ok(Val {
                    bits: if bits.is_empty() { vec![false] } else { bits },
                    signed: false,
                })
            }
            Expr::Unary(op, a) => {
                let v = self.eval_expr(a, env)?;
                let op: &str = op.as_ref();
                Ok(match op {
                    "!" => Val::from_i128(if v.as_u64() == 0 { 1 } else { 0 }, 1),
                    "~" => Val {
                        bits: v.bits.iter().map(|b| !b).collect(),
                        signed: false,
                    },
                    "&" => Val::from_i128(if v.bits.iter().all(|b| *b) { 1 } else { 0 }, 1),
                    "|" => Val::from_i128(if v.bits.iter().any(|b| *b) { 1 } else { 0 }, 1),
                    "^" => Val::from_i128(
                        if v.bits.iter().fold(false, |a, b| a ^ b) {
                            1
                        } else {
                            0
                        },
                        1,
                    ),
                    "~&" => Val::from_i128(if v.bits.iter().all(|b| *b) { 0 } else { 1 }, 1),
                    "~|" => Val::from_i128(if v.bits.iter().any(|b| *b) { 0 } else { 1 }, 1),
                    "~^" | "^~" => Val::from_i128(
                        if v.bits.iter().fold(false, |a, b| a ^ b) {
                            0
                        } else {
                            1
                        },
                        1,
                    ),
                    "+" => v,
                    "-" => {
                        let w = v.width();
                        let inv: Vec<bool> = v.bits.iter().map(|b| !b).collect();
                        let mut iv = Val {
                            bits: inv,
                            signed: false,
                        };
                        // +1
                        let mut carry = true;
                        for b in &mut iv.bits {
                            let s = *b ^ carry;
                            carry = *b && carry;
                            *b = s;
                        }
                        iv.signed = true;
                        let _ = w;
                        iv
                    }
                    _ => Val::zero(1),
                })
            }
            Expr::Bin(op, a, b) => self.eval_bin(op, a, b, env),
            Expr::Ternary(c, t, f) => {
                let cv = self.eval_expr(c, env)?;
                let tv = self.eval_expr(t, env)?;
                let fv = self.eval_expr(f, env)?;
                let w = tv.width().max(fv.width());
                let ps = tv.signed && fv.signed;
                Ok(if cv.as_u64() != 0 {
                    tv.resize(w, ps)
                } else {
                    fv.resize(w, ps)
                })
            }
            Expr::Cast(we, inner) => {
                let w = self.eval_expr(we, env)?.to_int().max(1) as usize;
                let v = self.eval_expr(inner, env)?;
                Ok(v.resize(w, v.signed))
            }
            Expr::PostOp(op, a) => {
                let v = self.eval_expr(a, env)?;
                let op: &str = op.as_ref();
                Ok(if op == "++" {
                    Val::from_i128(v.to_int() + 1, 32)
                } else {
                    Val::from_i128(v.to_int() - 1, 32)
                })
            }
            Expr::Call(f, args) => {
                let av: Vec<Val> = args
                    .iter()
                    .map(|a| self.eval_expr(a, env))
                    .collect::<Result<_, _>>()?;
                match f.as_str() {
                    "$signed" => Ok(Val {
                        bits: av
                            .into_iter()
                            .next()
                            .map(|v| v.bits)
                            .unwrap_or_else(|| vec![false]),
                        signed: true,
                    }),
                    "$unsigned" => Ok(Val {
                        bits: av
                            .into_iter()
                            .next()
                            .map(|v| v.bits)
                            .unwrap_or_else(|| vec![false]),
                        signed: false,
                    }),
                    "$clog2" => {
                        let v = av.into_iter().next().map(|x| x.as_u64()).unwrap_or(0);
                        let mut r = 0u32;
                        let mut x = v.saturating_sub(1);
                        while x > 0 {
                            x >>= 1;
                            r += 1;
                        }
                        Ok(Val::from_i128(r as i128, 32))
                    }
                    _ => Ok(Val::zero(32)),
                }
            }
        }
    }

    fn eval_bin(&self, op: &str, a: &Expr, b: &Expr, env: &Env) -> Result<Val, String> {
        if op == "&&" {
            let x = self.eval_expr(a, env)?;
            let y = self.eval_expr(b, env)?;
            return Ok(Val::from_i128(
                if x.as_u64() != 0 && y.as_u64() != 0 {
                    1
                } else {
                    0
                },
                1,
            ));
        }
        if op == "||" {
            let x = self.eval_expr(a, env)?;
            let y = self.eval_expr(b, env)?;
            return Ok(Val::from_i128(
                if x.as_u64() != 0 || y.as_u64() != 0 {
                    1
                } else {
                    0
                },
                1,
            ));
        }
        let x = self.eval_expr(a, env)?;
        let y = self.eval_expr(b, env)?;
        let signed = x.signed && y.signed;
        let w = x.width().max(y.width());
        let xs = x.resize(w, x.signed);
        let ys = y.resize(w, y.signed);
        let ux = xs.as_u64();
        let uy = ys.as_u64();
        let sx = if xs.signed { xs.as_i128() } else { ux as i128 };
        let sy = if ys.signed { ys.as_i128() } else { uy as i128 };
        Ok(match op {
            "==" | "===" => Val::from_i128(if xs.bits == ys.bits { 1 } else { 0 }, 1),
            "!=" | "!==" => Val::from_i128(if xs.bits != ys.bits { 1 } else { 0 }, 1),
            "<" => Val::from_i128(
                if signed {
                    (sx < sy) as i128
                } else {
                    (ux < uy) as i128
                },
                1,
            ),
            "<=" => Val::from_i128(
                if signed {
                    (sx <= sy) as i128
                } else {
                    (ux <= uy) as i128
                },
                1,
            ),
            ">" => Val::from_i128(
                if signed {
                    (sx > sy) as i128
                } else {
                    (ux > uy) as i128
                },
                1,
            ),
            ">=" => Val::from_i128(
                if signed {
                    (sx >= sy) as i128
                } else {
                    (ux >= uy) as i128
                },
                1,
            ),
            "+" => Val::from_i128(sx.wrapping_add(sy), w),
            "-" => Val::from_i128(sx.wrapping_sub(sy), w),
            // LRM 11.4.1: self-determined product width is the *sum* of the
            // operand widths (sign-preserving for signed operands).
            "*" => {
                let mw = (x.width() + y.width()).max(w).min(127);
                Val::from_i128(sx.wrapping_mul(sy), mw)
            }
            "/" => {
                if uy == 0 {
                    Val::zero(w)
                } else if signed {
                    Val::from_i128(sx.wrapping_div(sy), w)
                } else {
                    Val::from_i128((ux / uy) as i128, w)
                }
            }
            "%" => {
                if uy == 0 {
                    Val::zero(w)
                } else if signed {
                    Val::from_i128(sx.wrapping_rem(sy), w)
                } else {
                    Val::from_i128((ux % uy) as i128, w)
                }
            }
            "&" => Val {
                bits: xs
                    .bits
                    .iter()
                    .zip(ys.bits.iter())
                    .map(|(a, b)| *a && *b)
                    .collect(),
                signed,
            },
            "|" => Val {
                bits: xs
                    .bits
                    .iter()
                    .zip(ys.bits.iter())
                    .map(|(a, b)| *a || *b)
                    .collect(),
                signed,
            },
            "^" => Val {
                bits: xs
                    .bits
                    .iter()
                    .zip(ys.bits.iter())
                    .map(|(a, b)| *a ^ *b)
                    .collect(),
                signed,
            },
            "<<" => {
                let sh = uy as usize;
                let mut bits = vec![false; w];
                for i in 0..w {
                    if i >= sh && i - sh < xs.width() {
                        bits[i] = xs.bits[i - sh];
                    }
                }
                Val { bits, signed }
            }
            ">>" | ">>>" => {
                let sh = uy as usize;
                let fill = if op == ">>>" || signed {
                    xs.top()
                } else {
                    false
                };
                let mut bits = vec![fill; w];
                for i in 0..w {
                    if i + sh < xs.width() {
                        bits[i] = xs.bits[i + sh];
                    }
                }
                Val { bits, signed }
            }
            _ => Val::zero(w),
        })
    }

    fn parse_num(&self, s: &str) -> Val {
        let s = s.replace('_', "");
        if let Some(rest) = s.strip_prefix('\'') {
            let (radix, digits) = match rest.chars().next() {
                Some('h') => (16u32, &rest[1..]),
                Some('b') => (2, &rest[1..]),
                Some('d') => (10, &rest[1..]),
                Some('o') => (8, &rest[1..]),
                Some('0') => return Val::zero(1),
                Some('1') => return Val::from_i128(1, 1),
                _ => (10, &rest[1..]),
            };
            let mut v: u128 = 0;
            for c in digits.chars() {
                if c == 'x' || c == 'z' {
                    continue;
                }
                v = v * radix as u128 + c.to_digit(radix).unwrap_or(0) as u128;
            }
            return Val::from_i128(v as i128, 32);
        }
        if let Some(q) = s.find('\'') {
            let w: usize = s[..q].parse().unwrap_or(32);
            let rest = &s[q + 1..];
            // `16'shFF` is an explicitly signed literal; `16'hFF` is unsigned.
            let (sgn, rest) = match rest.chars().next() {
                Some('s') => (true, &rest[1..]),
                _ => (false, rest),
            };
            let (radix, digits) = match rest.chars().next() {
                Some('h') => (16u32, &rest[1..]),
                Some('b') => (2, &rest[1..]),
                Some('d') => (10, &rest[1..]),
                Some('o') => (8, &rest[1..]),
                _ => (10, rest),
            };
            let mut v: u128 = 0;
            for c in digits.chars() {
                if c == 'x' || c == 'z' {
                    continue;
                }
                v = v * radix as u128 + c.to_digit(radix).unwrap_or(0) as u128;
            }
            let mut val = Val::from_i128(v as i128, w);
            val.signed = sgn;
            return val;
        }
        let v: i128 = s.parse().unwrap_or(0);
        Val::from_i128(v, 32)
    }

    // ---------------- statements ----------------
    fn exec(&mut self, env: &mut Env, st: &Stmt, mut pend: Option<&mut Vec<(Loc, Val)>>) {
        match st {
            Stmt::Empty => {}
            Stmt::Call(name, _) => self.warn(format!("unsupported task call '{}'", name)),
            Stmt::Seq(v) | Stmt::Block(_, v) => {
                for s in v {
                    self.exec(env, s, pend.as_deref_mut());
                }
            }
            Stmt::If(c, t, e) => {
                let cv = self.eval_expr(c, env).unwrap_or(Val::zero(1));
                if cv.as_u64() != 0 {
                    self.exec(env, t, pend.as_deref_mut());
                } else if let Some(es) = e {
                    self.exec(env, es, pend.as_deref_mut());
                }
            }
            Stmt::Case {
                expr,
                items,
                default,
            } => {
                let d = self.eval_expr(expr, env).unwrap_or(Val::zero(32));
                let mut taken = false;
                for (vals, s) in items {
                    for v in vals {
                        let vv = self.eval_expr(v, env).unwrap_or(Val::zero(32));
                        // Enum members evaluate as 32-bit constants while the
                        // case expression (e.g. a 3-bit enum reg) is narrower;
                        // compare at the common width like `==` does, otherwise
                        // no case label ever matches.
                        let cw = d.width().max(vv.width());
                        let dd = d.resize(cw, d.signed);
                        let ii = vv.resize(cw, vv.signed);
                        if ii.bits == dd.bits {
                            self.exec(env, s, pend.as_deref_mut());
                            taken = true;
                            break;
                        }
                    }
                    if taken {
                        break;
                    }
                }
                if !taken {
                    if let Some(ds) = default {
                        self.exec(env, ds, pend.as_deref_mut());
                    }
                }
            }
            Stmt::For {
                var,
                init,
                cond,
                step,
                body,
            } => {
                if let Some(i) = init {
                    let iv = self.eval_expr(i, env).unwrap_or(Val::zero(32));
                    env.locals.insert(var.clone(), iv.to_int());
                } else if !env.locals.contains_key(var) {
                    env.locals.insert(var.clone(), 0);
                }
                let mut guard = 0;
                while guard < 100000 {
                    let cv = self.eval_expr(cond, env).unwrap_or(Val::zero(1));
                    if cv.as_u64() == 0 {
                        break;
                    }
                    self.exec(env, body, pend.as_deref_mut());
                    match step {
                        Expr::PostOp(op, a) => {
                            if let Expr::Id(n) = a.as_ref() {
                                let cur = env.locals.get(n).copied().unwrap_or(0);
                                env.locals
                                    .insert(n.clone(), if *op == "++" { cur + 1 } else { cur - 1 });
                            }
                        }
                        _ => {
                            let v = self.eval_expr(step, env).unwrap_or(Val::zero(32));
                            if let Expr::Id(n) = step {
                                env.locals.insert(n.clone(), v.to_int());
                            }
                        }
                    }
                    guard += 1;
                }
            }
            Stmt::Assign(l, r, blocking) => {
                // local variable write (for loop counters etc.)
                if let Expr::Id(n) = l {
                    let is_local = env.locals.contains_key(n) && self.find_sig(env, n).is_none();
                    if is_local {
                        let v = self.eval_expr(r, env).unwrap_or(Val::zero(32));
                        env.locals.insert(n.clone(), v.to_int());
                        return;
                    }
                }
                let v = self.eval_expr(r, env).unwrap_or(Val::zero(32));
                let lo = match self.try_resolve(l, env) {
                    Some(lc) => lc,
                    None => return,
                };
                if let Some(p) = pend {
                    if *blocking {
                        self.write_loc(&lo, v);
                    } else {
                        p.push((lo, v));
                    }
                } else {
                    self.write_loc(&lo, v);
                }
            }
        }
    }

    fn mk_env(&self, s: usize) -> Env {
        Env {
            scope: s,
            locals: HashMap::new(),
        }
    }

    // ---------------- simulation ----------------
    fn settle_combinational(&mut self) {
        for _ in 0..8 {
            let nsc = self.scopes.len();
            for s in 0..nsc {
                let assigns = std::mem::take(&mut self.scopes[s].assigns);
                let env = self.mk_env(s);
                for (l, r) in &assigns {
                    let v = self.eval_expr(r, &env).unwrap_or(Val::zero(1));
                    if let Some(lo) = self.try_resolve(l, &env) {
                        self.write_loc(&lo, v);
                    }
                }
                self.scopes[s].assigns = assigns;
            }
            let nsc = self.scopes.len();
            for s in 0..nsc {
                let conns = std::mem::take(&mut self.scopes[s].conns);
                for c in &conns {
                    if c.dir == "const" {
                        continue;
                    }
                    match c.dir.as_str() {
                        "input" | "inout" => {
                            let v = self.read_loc(&c.loc);
                            let lw = self.sigs[c.child_sig].w;
                            self.write_loc(
                                &Loc {
                                    sig: c.child_sig,
                                    path: vec![],
                                    lo: 0,
                                    w: lw,
                                },
                                v,
                            );
                        }
                        "output" => {
                            let v = self.read_loc(&Loc {
                                sig: c.child_sig,
                                path: vec![],
                                lo: 0,
                                w: self.sigs[c.child_sig].w,
                            });
                            self.write_loc(&c.loc, v);
                        }
                        _ => {}
                    }
                }
                self.scopes[s].conns = conns;
            }
            let nsc = self.scopes.len();
            for s in 0..nsc {
                let combs = std::mem::take(&mut self.scopes[s].combs);
                for a in &combs {
                    let mut env = self.mk_env(s);
                    self.exec(&mut env, &a.body, None);
                }
                self.scopes[s].combs = combs;
            }
        }
    }

    fn event_snapshot(&self) -> Vec<Vec<Vec<bool>>> {
        self.scopes.iter().enumerate().map(|(s, scope)| {
            let env = self.mk_env(s);
            scope.ffs.iter().map(|a| {
                a.events.iter().map(|event| {
                    let name = event.split_whitespace().nth(1).unwrap_or("");
                    self.eval_expr(&Expr::Id(name.to_string()), &env)
                        .map_or(false, |v| v.bits.first().copied().unwrap_or(false))
                }).collect()
            }).collect()
        }).collect()
    }

    pub fn settle(&mut self) {
        self.settle_combinational();
        if self.event_levels.len() != self.scopes.len() {
            self.event_levels = self.event_snapshot();
            return;
        }
        for _ in 0..1024 {
            let levels = self.event_snapshot();
            let mut active = Vec::new();
            for (s, scope) in self.scopes.iter().enumerate() {
                for (i, a) in scope.ffs.iter().enumerate() {
                    let fired = a.events.iter().enumerate().any(|(j, event)| {
                        let before = self.event_levels[s][i][j];
                        let after = levels[s][i][j];
                        (event.starts_with("posedge ") && !before && after)
                            || (event.starts_with("negedge ") && before && !after)
                            || (event.starts_with("edge ") && before != after)
                    });
                    if fired {
                        active.push((s, a.body.clone()));
                    }
                }
            }
            self.event_levels = levels;
            if active.is_empty() {
                return;
            }
            let mut pend = Vec::new();
            for (s, body) in active {
                let mut env = self.mk_env(s);
                self.exec(&mut env, &body, Some(&mut pend));
            }
            for (loc, value) in pend {
                self.write_loc(&loc, value);
            }
            self.settle_combinational();
        }
        self.warn("edge-triggered simulation did not settle after 1024 iterations");
    }

    // advance half a clock cycle; returns true if a full cycle completed (rising->falling)
    pub fn step_half(&mut self) -> bool {
        if self.clk_sig == usize::MAX {
            self.warn("no clock signal found on top module");
            return false;
        }
        if !self.clk_high {
            self.clk_high = true;
            self.write_loc(
                &Loc {
                    sig: self.clk_sig,
                    path: vec![],
                    lo: 0,
                    w: 1,
                },
                Val::from_i128(1, 1),
            );
            self.settle();
            true
        } else {
            self.clk_high = false;
            self.write_loc(
                &Loc {
                    sig: self.clk_sig,
                    path: vec![],
                    lo: 0,
                    w: 1,
                },
                Val::from_i128(0, 1),
            );
            self.settle();
            false
        }
    }

    pub fn full_cycle(&mut self) {
        self.step_half();
        self.step_half();
        self.cycles += 1;
        self.time_ns += self.clk_period;
    }

    pub fn reset(&mut self) {
        for sig in &mut self.sigs {
            for b in &mut sig.bits {
                *b = false;
            }
        }
        self.clk_high = false;
        self.cycles = 0;
        self.time_ns = 0.0;
        self.event_levels.clear();
        self.settle();
    }

    pub fn set_bit(&mut self, l: &Loc, val: bool) {
        self.write_loc(l, Val::from_i128(if val { 1 } else { 0 }, l.w.max(1)));
        self.settle();
    }

    pub fn set_val(&mut self, l: &Loc, v: Val) {
        self.write_loc(l, v);
        self.settle();
    }

    pub fn read(&self, l: &Loc) -> Val {
        self.read_loc(l)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{lexer, parser};

    fn sim_for(src: &str) -> Sim {
        let toks = lexer::tokenize(src);
        let mut p = parser::Parser::new(toks, "test.v");
        let design = p.parse_design();
        let mut s = Sim::new(design);
        s.build("main");
        s
    }

    fn sig_id(s: &Sim, name: &str) -> usize {
        s.scopes[s.top].signals[name]
    }

    #[test]
    fn full_adder_primitives_render_and_simulate() {
        let src = include_str!("../examples/full_adder.v");
        let mut parser = parser::Parser::new(lexer::tokenize(src), "full_adder.v");
        let mut sim = Sim::new(parser.parse_design());
        sim.build("full_adder");
        assert!(parser.errors.is_empty(), "{:?}", parser.errors);
        assert!(sim.warnings.is_empty(), "{:?}", sim.warnings);
        let layout = crate::layout::build_layout(&sim, &crate::layout::Params::default());
        let net = layout.gates.get(&sim.top).expect("rendered schematic");
        for (kind, expected) in [(crate::gates::Kind::Xor, 2), (crate::gates::Kind::And, 2), (crate::gates::Kind::Or, 1)] {
            assert_eq!(net.nodes.iter().filter(|n| n.kind == kind).count(), expected, "{kind:?}");
        }
        assert!(!net.wires.is_empty());
        for a in 0..=1 {
            for b in 0..=1 {
                for cin in 0..=1 {
                    for (name, value) in [("a", a), ("b", b), ("c_in", cin)] {
                        let sig = sig_id(&sim, name);
                        set(&mut sim, sig, value, 1);
                    }
                    assert_eq!(rd(&sim, sig_id(&sim, "sum")), (a + b + cin) & 1);
                    assert_eq!(rd(&sim, sig_id(&sim, "c_out")), (a + b + cin) >> 1);
                }
            }
        }
    }

    #[test]
    fn named_logic_primitives_use_scalar_inputs_and_drive_outputs() {
        let mut sim = sim_for(
            "module main(input signed [3:0] a, input b, input c,
                output [3:0] y, output na, output no, output nx, output nb, output b1, output b2);
             and g1(y, a, b, c);
             nand g2(na, a, b, c);
             nor g3(no, a, b, c);
             xnor g4(nx, a, b, c);
             not g5(nb, a);
             buf g6(b1, b2, a);
             endmodule"
        );
        assert!(sim.warnings.is_empty(), "{:?}", sim.warnings);
        for a in 0..16 {
            for b in 0..=1 {
                for c in 0..=1 {
                    for (name, value, width) in [("a", a, 4), ("b", b, 1), ("c", c, 1)] {
                        let sig = sig_id(&sim, name);
                        set(&mut sim, sig, value, width);
                    }
                    let bit = a & 1;
                    for (name, expected) in [
                        ("y", bit & b & c), ("na", 1 ^ (bit & b & c)),
                        ("no", 1 ^ (bit | b | c)), ("nx", 1 ^ (bit ^ b ^ c)),
                        ("nb", 1 ^ bit), ("b1", bit), ("b2", bit),
                    ] {
                        assert_eq!(rd(&sim, sig_id(&sim, name)), expected, "{name} a={a} b={b} c={c}");
                    }
                }
            }
        }
    }

    /// Regression: `always @(posedge clk)` (Verilog-2001 style) must be treated
    /// as sequential: exactly one update per full clock cycle, starting at 0.
    #[test]
    fn edge_triggered_always_fires_once_per_cycle() {
        let mut s = sim_for(
            "module main (input clk); reg [7:0] c; always @(posedge clk) c <= c + 1; endmodule",
        );
        s.reset();
        assert_eq!(
            s.read_loc(&Loc {
                sig: sig_id(&s, "c"),
                path: vec![],
                lo: 0,
                w: 8
            })
            .as_u64(),
            0
        );
        for i in 1..=10 {
            s.full_cycle();
            assert_eq!(
                s.read_loc(&Loc {
                    sig: sig_id(&s, "c"),
                    path: vec![],
                    lo: 0,
                    w: 8
                })
                .as_u64(),
                i
            );
        }
    }

    #[test]
    fn independent_edges_async_reset_and_nonblocking_updates() {
        let mut s = sim_for(
            "module main(input clk, input other, input rst_n,
             output reg a, output reg b, output reg neg);
             always @(posedge clk or negedge rst_n)
                 if (!rst_n) begin a <= 0; b <= 0; end
                 else begin a <= 1; b <= a; end
             always @(negedge other) neg <= ~neg;
             endmodule"
        );
        s.reset();
        let rst = sig_id(&s, "rst_n");
        let other = sig_id(&s, "other");
        set(&mut s, rst, 1, 1);
        set(&mut s, other, 1, 1);
        s.full_cycle();
        assert_eq!(rd(&s, sig_id(&s, "a")), 1);
        assert_eq!(rd(&s, sig_id(&s, "b")), 0);
        assert_eq!(rd(&s, sig_id(&s, "neg")), 0);
        s.full_cycle();
        assert_eq!(rd(&s, sig_id(&s, "b")), 1);
        set(&mut s, other, 0, 1);
        assert_eq!(rd(&s, sig_id(&s, "neg")), 1);
        set(&mut s, rst, 0, 1);
        assert_eq!(rd(&s, sig_id(&s, "a")), 0);
        assert_eq!(rd(&s, sig_id(&s, "b")), 0);
        assert_eq!(rd(&s, sig_id(&s, "neg")), 1);
    }

    #[test]
    fn local_task_calls_execute_in_order_and_reject_recursion() {
        let source = "module main(input clk, output reg [7:0] q);
             always @(posedge clk) begin inc(); twice; end
             task inc; q <= q + 1; endtask
             task twice(); inc(); endtask
             endmodule";
        let mut p = parser::Parser::new(lexer::tokenize(source), "task.v");
        let design = p.parse_design();
        assert!(p.errors.is_empty(), "{:?}", p.errors);
        let mut s = Sim::new(design);
        s.build("main");
        s.reset();
        s.full_cycle();
        assert_eq!(rd(&s, sig_id(&s, "q")), 1);
        let mut p = parser::Parser::new(lexer::tokenize(
            "module main(input clk); always @(posedge clk) loop(); task loop; loop(); endtask endmodule"
        ), "recursive.v");
        p.parse_design();
        assert!(p.errors.iter().any(|e| e.contains("unsupported task call 'loop'")));
    }

    #[test]
    fn explicitly_unconnected_named_ports_are_not_auto_linked() {
        let source = "module child(input unused, input a, output y);
            assign y = a;
            endmodule
            module main(input unused, input a, output y);
            child u(.unused(), .a(a), .y(y));
            endmodule";
        let mut p = parser::Parser::new(lexer::tokenize(source), "ports.v");
        let design = p.parse_design();
        assert!(p.errors.is_empty(), "{:?}", p.errors);
        let mut s = Sim::new(design);
        s.build("main");
        assert!(s.warnings.is_empty(), "{:?}", s.warnings);
        let child = s.scopes[s.top].children[0];
        assert!(!s.scopes[child].conns.iter().any(|c| c.port == "unused"));
        let a = sig_id(&s, "a");
        set(&mut s, a, 1, 1);
        assert_eq!(rd(&s, sig_id(&s, "y")), 1);
    }

    #[test]
    fn unsupported_timing_and_four_state_warn_when_elaborated() {
        let s = sim_for(
            "module main(input clk, inout wire bus);
             assign bus = 1'bz;
             reg a;
             always @(posedge clk) a <= #1 1'bx;
             endmodule"
        );
        for expected in [
            "inout ports do not have four-state",
            "X/Z literals are not represented",
            "procedural delays are ignored",
        ] {
            assert!(s.warnings.iter().any(|w| w.contains(expected)),
                "missing {expected}: {:?}", s.warnings);
        }
    }

    #[test]
    fn combinational_star_and_macro_case_labels() {
        let source = "`define FIRST 2'b01\n`define SECOND 2'b10\n\
            module main(input [1:0] sel, output reg y);\n\
            always @* begin\ncase (sel)\n\
            `FIRST: y = 1;\n`SECOND: y = 0;\n\
            default: y = 0;\nendcase\nend\nendmodule\n";
        let expanded = crate::preproc::Preproc::new().run(source, std::path::Path::new("."));
        let mut p = parser::Parser::new(lexer::tokenize(&expanded), "comb.v");
        let design = p.parse_design();
        assert!(p.errors.is_empty(), "{:?}", p.errors);
        let mut s = Sim::new(design);
        s.build("main");
        let sel = sig_id(&s, "sel");
        set(&mut s, sel, 1, 2);
        assert_eq!(rd(&s, sig_id(&s, "y")), 1);
        set(&mut s, sel, 2, 2);
        assert_eq!(rd(&s, sig_id(&s, "y")), 0);
    }

    /// Regression: bit-selects of packed vectors (`counter[3]`) must read and
    /// write correctly (previously silently dropped, leaving LED outputs stuck).
    #[test]
    fn packed_bit_select_reads_and_writes() {
        let mut s = sim_for(
            "module main (input clk, output wire [1:0] leds, output wire b3);\n\
             localparam BLINK_BIT = 3;\n\
             reg [25:0] counter;\n\
             always @(posedge clk) counter <= counter + 1;\n\
             assign b3 = counter[BLINK_BIT];\n\
             assign leds[0] = ~counter[BLINK_BIT];\n\
             assign leds[1] = 1'b1;\n\
             endmodule",
        );
        s.reset();
        let b3 = sig_id(&s, "b3");
        let leds = sig_id(&s, "leds");
        let read = |s: &Sim, sig: usize| {
            s.read_loc(&Loc {
                sig,
                path: vec![],
                lo: 0,
                w: s.sigs[sig].w,
            })
            .as_u64()
        };
        assert_eq!(read(&s, b3), 0);
        assert_eq!(read(&s, leds), 0b11);
        for _ in 0..8 {
            s.full_cycle();
        }
        // counter == 8: bit 3 set -> b3=1, active-high-ish leds[0]=0
        assert_eq!(
            read(&s, b3),
            1,
            "localparam-indexed bit select must follow the bit"
        );
        assert_eq!(read(&s, leds), 0b10);
        for _ in 0..8 {
            s.full_cycle();
        }
        assert_eq!(read(&s, b3), 0, "bit 3 clears again at counter=16");
        // element write via bit-select: force counter[0]=1 through leds is not
        // a port here; instead exercise an indexed assign target directly
    }

    /// Packed part-select `[hi:lo]` of a vector still works.
    #[test]
    fn packed_part_select() {
        let mut s = sim_for(
            "module main (input clk, output wire [3:0] nib);\n\
             reg [7:0] v;\n\
             always @(posedge clk) v <= v + 1;\n\
             assign nib = v[7:4];\n\
             endmodule",
        );
        s.reset();
        for _ in 0..16 {
            s.full_cycle();
        }
        let nib = sig_id(&s, "nib");
        assert_eq!(
            s.read_loc(&Loc {
                sig: nib,
                path: vec![],
                lo: 0,
                w: 4
            })
            .as_u64(),
            1
        );
    }

    fn rd(s: &Sim, sig: usize) -> i128 {
        let v = s.read_loc(&Loc {
            sig,
            path: vec![],
            lo: 0,
            w: s.sigs[sig].w,
        });
        v.to_int()
    }

    /// Regression: `pkg::type` on ANSI ports and in item declarations, and
    /// `pkg::constant` in dimension expressions, must elaborate (the lexer
    /// emits `::` as one token, but `is_p2col` used to match two `:` tokens
    /// and silently dropped scoped names).
    #[test]
    fn scoped_types_and_constants_elaborate() {
        let mut s = sim_for(
            "package chips;\n\
             localparam int FW = 16;\n\
             typedef struct packed { logic [15:0] a; logic [15:0] b; } pair_t;\n\
             endpackage\n\
             module child (input chips::pair_t p, output logic [chips::FW-1:0] diff);\n\
             chips::pair_t q;\n\
             assign diff = p.a - p.b;\n\
             endmodule\n\
             module main (input clk, input [31:0] pin, output [31:0] dout);\n\
             child u(.p(pin), .diff(dout));\n\
             endmodule",
        );
        assert!(s.warnings.is_empty(), "unexpected warnings: {:?}", s.warnings);
        let pin = sig_id(&s, "pin");
        let dout = sig_id(&s, "dout");
        // pair_t field `a` is declared first: MSB half, like Icarus.
        s.set_val(
            &Loc {
                sig: pin,
                path: vec![],
                lo: 0,
                w: 32,
            },
            Val::from_i128((0x1234 << 16) | 0x0100, 32),
        );
        assert_eq!(rd(&s, dout), 0x1234 - 0x0100);
    }

    /// Regression: sign extension must not swallow the rest of a
    /// concatenation (`{ {N{bit}}, sig }` misparsed as a repeat of the whole
    /// outer concat), and a signed product must be as wide as the sum of the
    /// operand widths so the accumulator sees negative values.
    #[test]
    fn signed_product_sign_extends_and_accumulates() {
        let mut s = sim_for(
            "module main (input clk, input logic start);\n\
             logic signed [7:0] f, g;\n\
             logic signed [15:0] prod;\n\
             wire signed [31:0] ext = { {(32-16){prod[15]}}, prod };\n\
             logic signed [31:0] acc;\n\
             always_ff @(posedge clk) if (start) begin f <= -8'sd3; g <= 8'sd7; end\n\
             always_ff @(posedge clk) prod <= $signed(f) * $signed(g);\n\
             always_ff @(posedge clk) acc <= acc + ext;\n\
             endmodule",
        );
        s.reset();
        let (f, g, prod, ext, acc) = (
            sig_id(&s, "f"),
            sig_id(&s, "g"),
            sig_id(&s, "prod"),
            sig_id(&s, "ext"),
            sig_id(&s, "acc"),
        );
        s.set_val(
            &Loc {
                sig: sig_id(&s, "start"),
                path: vec![],
                lo: 0,
                w: 1,
            },
            Val::from_i128(1, 1),
        );
        s.full_cycle();
        assert_eq!(rd(&s, f), -3);
        assert_eq!(rd(&s, g), 7);
        s.full_cycle();
        assert_eq!(rd(&s, prod), -21);
        // product width = 8 + 8 = 16, sign-extended into ext (not 0xffff):
        assert_eq!(rd(&s, ext), -21);
        s.full_cycle();
        assert_eq!(rd(&s, acc), -21);
        s.full_cycle();
        assert_eq!(rd(&s, acc), -42);
    }

    /// Regression: signed and unsigned sized literals.
    #[test]
    fn signed_and_unsigned_literals() {
        let s = sim_for(
            "module main (input clk);\n\
             logic signed [15:0] a = 16'shffb8;\n\
             logic [15:0] b = 16'hffb8;\n\
             endmodule",
        );
        assert_eq!(rd(&s, sig_id(&s, "a")), -72);
        assert_eq!(rd(&s, sig_id(&s, "b")), 0xffb8);
    }

    /// Regression: a 4-lane packed read port on a synchronous memory must
    /// drive every lane (bit_off used to multiply by elem_w on top of the
    /// already-bit-scaled dimension product, pushing lane r past the end).
    /// Element index 0 is the LSB-side chunk (svboard convention, mirrored
    /// by drivers via pytb).
    #[test]
    fn packed_multiport_memory_lanes() {
        let mut s = sim_for(
            "module main (input clk);\n\
             logic [7:0] mem[16];\n\
             logic [3:0][3:0] r_addr;\n\
             logic [3:0][7:0] r_data;\n\
             logic wen, wen2;\n\
             logic [3:0] w_addr;\n\
             logic [7:0] w_data, w_data2;\n\
             always_ff @(posedge clk) begin\n\
               for (int r = 0; r < 4; r++) begin\n\
                 r_data[r] <= mem[r_addr[r]];\n\
               end\n\
             end\n\
             always_ff @(posedge clk) if (wen) mem[w_addr] <= w_data;\n\
             always_ff @(posedge clk) if (wen2) mem[w_addr] <= w_data2;\n\
             endmodule",
        );
        s.reset();
        let (r_addr, r_data, wen, w_addr, w_data, wen2, w_data2) = (
            sig_id(&s, "r_addr"),
            sig_id(&s, "r_data"),
            sig_id(&s, "wen"),
            sig_id(&s, "w_addr"),
            sig_id(&s, "w_data"),
            sig_id(&s, "wen2"),
            sig_id(&s, "w_data2"),
        );
        let set = |s: &mut Sim, sig: usize, v: i128, w: usize| {
            s.set_val(
                &Loc {
                    sig,
                    path: vec![],
                    lo: 0,
                    w,
                },
                Val::from_i128(v, w),
            )
        };
        set(&mut s, wen, 1, 1);
        set(&mut s, w_addr, 3, 4);
        set(&mut s, w_data, 0x2a, 8);
        s.full_cycle();
        set(&mut s, w_data, 0xd1, 8);
        set(&mut s, w_addr, 7, 4);
        s.full_cycle();
        set(&mut s, wen, 0, 1);
        // lane 0 (LSB chunk) -> mem[3], lane 1 -> mem[7], lane 2 -> mem[3], lane 3 -> mem[7]
        set(&mut s, r_addr, (7 << 12) | (3 << 8) | (7 << 4) | 3, 16);
        s.full_cycle();
        assert_eq!(rd(&s, r_data), 0xd12a_d12a_u32 as i128);
        // Simultaneous read/write on the same address: nonblocking reads must
        // observe the OLD data even though the write commits the same edge.
        set(&mut s, wen, 1, 1);
        set(&mut s, w_addr, 3, 4);
        set(&mut s, w_data, 0x55, 8);
        set(&mut s, r_addr, 3, 16);
        s.full_cycle();
        assert_eq!(rd(&s, r_data), 0x2a);
        s.full_cycle();
        assert_eq!(rd(&s, r_data), 0x55);
        // Two write blocks to the same address on the same edge (wen and
        // wen2 both high, same w_addr): the later-scheduled nonblocking
        // write wins (Icarus semantics). The read register still lags the
        // write by one cycle, so it first shows the pre-write value 0x55.
        set(&mut s, w_data2, 0x99, 8);
        set(&mut s, wen2, 1, 1);
        s.full_cycle();
        assert_eq!(rd(&s, r_data), 0x55);
        s.full_cycle();
        assert_eq!(rd(&s, r_data), 0x99);
    }

    /// Regression: `case` labels that are enum members evaluate as 32-bit
    /// constants, so a narrow case expression previously never matched (the
    /// accelerator controller FSM stayed in S_IDLE forever).
    #[test]
    fn case_matches_narrow_expr_against_wide_labels() {
        let mut s = sim_for(
            "module main (input clk, input logic start);\n\
             typedef enum logic [2:0] { S_IDLE, S_RUN } state_e;\n\
             state_e state;\n\
             always_ff @(posedge clk) begin\n\
               case (state)\n\
                 S_IDLE: if (start) state <= S_RUN;\n\
                 S_RUN: state <= S_IDLE;\n\
                 default: state <= S_IDLE;\n\
               endcase\n\
             end\n\
             endmodule",
        );
        s.reset();
        let (state, start) = (sig_id(&s, "state"), sig_id(&s, "start"));
        set(&mut s, start, 1, 1);
        s.full_cycle();
        assert_eq!(rd(&s, state), 1, "start must move IDLE -> RUN");
        set(&mut s, start, 0, 1);
        s.full_cycle();
        assert_eq!(rd(&s, state), 0, "RUN must wrap back to IDLE");
    }

    fn set(s: &mut Sim, sig: usize, v: i128, w: usize) {
        s.set_val(
            &Loc {
                sig,
                path: vec![],
                lo: 0,
                w,
            },
            Val::from_i128(v, w),
        );
    }

    /// Regression: default parameters that reference other parameters of the
    /// same module (e.g. `OUT_PORTS = ROWS`, `GROUPS = ceil(ROWS/OUT_PORTS)`)
    /// previously evaluated in the parent scope and silently became 0.
    #[test]
    fn parameter_defaults_reference_module_params() {
        let s = sim_for(
            "module child #(parameter int ROWS = 4, parameter int OUT_PORTS = ROWS,\n\
             parameter int GROUPS = (ROWS + OUT_PORTS - 1) / OUT_PORTS) (input clk);\n\
             localparam int GW = GROUPS + 1;\n\
             endmodule\n\
             module main (input clk); child #(.ROWS(2)) u(.clk(clk)); endmodule",
        );
        let child = s.scopes[s.top].children[0];
        let p = |n: &str| *s.scopes[child].params.get(n).unwrap_or(&-1);
        assert_eq!(p("ROWS"), 2, "override must win");
        assert_eq!(p("OUT_PORTS"), 2, "default = other param of same module");
        assert_eq!(p("GROUPS"), 1, "localparam chain must see overrides");
    }
}
