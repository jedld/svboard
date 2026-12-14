//! Introspection: letting a coding agent (or a human at a terminal) see *inside*
//! a design and a running simulation without reading the SystemVerilog.
//!
//! Three facilities, all headless and all additive to the existing CLI:
//!
//!   `svboard --dump-json design.f [--top T] [--out FILE]`
//!       The elaborated design as JSON: every scope with its parameters, ports
//!       and signals (width, signedness, cell count), plus per-scope process
//!       counts. The map an agent reads instead of grepping the source.
//!
//!   `svboard --signals design.f [--top T] [--filter SUBSTR]`
//!       A flat, qualified listing of every signal in the design — the name
//!       discovery step that precedes `--probe` and `--vcd`.
//!
//!   `svboard --sim design.f … --probe NAME[:h|d|b] [--probe-every N]
//!            [--probe-window START:END]`
//!       Live state during a run: the named signals' values, sampled every N
//!       cycles, on stdout as `PROBE cyc=N name=VALUE` lines that never collide
//!       with the verdict vocabulary. When the run finishes, one final snapshot
//!       says what the design ended on.
//!
//! Name resolution reuses `vcd::resolve`, so `--probe` accepts exactly the
//! spellings `--vcd` does: a full scope path, an instance name, a path tail, or
//! a bare name (tried in the top scope first).

use crate::ast::Expr;
use crate::sim::{Loc, Sim};
use crate::{lexer, parser, stats, vcd};
use serde_json::{Map, Value, json};

/// Parse `--param K=V` pairs the way --sim does: each value is a full
/// SystemVerilog expression, evaluated in the (empty) top environment before
/// any instance exists. Shared by every mode that elaborates a design, so
/// `--dump-json` and `--signals` describe the same model `--sim` would run.
pub fn parse_param_overrides(params: &[(String, String)]) -> Result<Vec<(String, Expr)>, String> {
    let mut ovr = Vec::new();
    for (name, text) in params {
        let mut p = parser::Parser::new(lexer::tokenize(text), "param");
        let e = p.parse_expr();
        if !p.errors.is_empty() {
            return Err(format!("{name} = {text:?}: {:?}", p.errors));
        }
        ovr.push((name.clone(), e));
    }
    Ok(ovr)
}

/// Elaborate `design.f` (expanded from its own directory) to a `Sim`, with
/// optional top-level parameter overrides and an explicit top name. The error
/// string is what to print on stderr; the exit code convention is 1 for a
/// design that will not load, 2 for a usage problem.
pub fn elaborate(
    design_file: &str,
    top: &str,
    params: &[(String, String)],
) -> Result<(Sim, Vec<String>), (i32, String)> {
    let mut srcs: Vec<String> = Vec::new();
    for f in stats::expand(design_file) {
        srcs.push(f);
    }
    let design = match stats::read_design(&srcs) {
        Ok(d) => d,
        Err(e) => return Err((1, e.to_string())),
    };
    let top_name = if top.is_empty() {
        crate::pick_top(&design)
    } else {
        top.to_string()
    };
    if !design.modules.iter().any(|m| m.name == top_name) {
        return Err((2, format!("no module named {top_name:?}")));
    }
    let mut sim = Sim::new(design);
    sim.note_source_files(&srcs);
    if params.is_empty() {
        sim.build(&top_name);
    } else {
        match parse_param_overrides(params) {
            Ok(ovr) => sim.build_params(&top_name, &ovr),
            Err(e) => return Err((2, format!("cannot parse parameter {e}"))),
        }
    }
    if sim.top == usize::MAX || sim.top >= sim.scopes.len() {
        return Err((1, format!("cannot elaborate top module {top_name:?}")));
    }
    Ok((sim, srcs))
}

/// One `--probe NAME[:radix]` spec, resolved against the elaborated design.
pub struct Probe {
    pub name: String,
    pub radix: char,
    pub scope: usize,
    pub sig: usize,
}

/// Resolve every `--probe` spec. The error string is what to print and exit 2
/// on: it names the spellings that would work, because a probe that cannot be
/// resolved is a typo, and a typo deserves a hint rather than a shrug.
pub fn resolve_probes(sim: &Sim, specs: &[String]) -> Result<Vec<Probe>, String> {
    let mut out = Vec::with_capacity(specs.len());
    for spec in specs {
        let (name, radix) = match spec.split_once(':') {
            Some((n, r)) => {
                let radix = r.chars().next().unwrap_or('h');
                if !matches!(radix, 'h' | 'd' | 'b') {
                    return Err(format!(
                        "--probe {spec:?}: radix must be h (hex), d (decimal) or b (binary), got {radix:?}"
                    ));
                }
                (n.to_string(), radix)
            }
            None => (spec.clone(), 'h'),
        };
        match vcd::resolve(sim, &name) {
            vcd::Found::One(scope, sig) => out.push(Probe {
                name,
                radix,
                scope,
                sig,
            }),
            vcd::Found::Many(cands) => {
                return Err(format!(
                    "--probe {name:?}: the name lives in several scopes; one of these:\n  {}",
                    cands.join("\n  ")
                ));
            }
            vcd::Found::None => {
                let sugg = vcd::suggest(sim, &name, 6);
                let mut msg = format!("--probe {name:?}: no such signal");
                if !sugg.is_empty() {
                    msg.push_str("; did you mean:\n  ");
                    msg.push_str(&sugg.join("\n  "));
                }
                return Err(msg);
            }
        }
    }
    Ok(out)
}

/// The value of a probed signal as text: hex by default (the radix an engineer
/// reads a bus in), binary for bit-level debugging, decimal for counters.
/// X/Z never masquerade as a number: any unknown bit in a nibble (hex) or a
/// position (binary) prints as `x`/`z`, the way the waveform viewer does.
pub fn format_probe(sim: &Sim, sig: usize, radix: char) -> String {
    let w = sim.sigs[sig].w;
    let bits = &sim.sigs[sig].bits;
    // An unpacked array's root has no flat bit vector — probing one used to
    // index past an empty vec and panic the whole run. Say what it is instead.
    if bits.len() != w {
        return format!(
            "<{w}-bit signal is not a flat vector (an unpacked array?); probe one element>"
        );
    }
    match radix {
        'b' => bits
            .iter()
            .rev()
            .map(|b| match b {
                crate::logic4::Bit::Zero => '0',
                crate::logic4::Bit::One => '1',
                crate::logic4::Bit::X => 'x',
                crate::logic4::Bit::Z => 'z',
            })
            .collect(),
        'd' => {
            // Decimal is only exact up to 128 bits; beyond that, say so rather
            // than wrapping silently.
            if w > 128 {
                return format!("<{w} bits: too wide for decimal, use :h or :b>");
            }
            let v = sim.read(&Loc {
                sig,
                path: vec![],
                lo: 0,
                w,
            });
            format!("{}", v.to_int())
        }
        _ => {
            // Hex nibbles tile from the least significant bit up, so the topmost
            // digit is the short one when the width is not a multiple of four,
            // and its vacant positions read as zero. Each nibble is assembled
            // MSB-first for `nibble_hex`.
            let digits = w.div_ceil(4).max(1);
            let mut chars: Vec<char> = Vec::with_capacity(digits);
            let mut base = 0usize;
            while base < w {
                let mut nib = [crate::logic4::Bit::Zero; 4];
                for (k, slot) in nib.iter_mut().enumerate() {
                    let pos = base + 3 - k;
                    *slot = if pos < w {
                        bits[pos]
                    } else {
                        crate::logic4::Bit::Zero
                    };
                }
                chars.push(nibble_hex(&nib));
                base += 4;
            }
            chars.reverse();
            chars.into_iter().collect()
        }
    }
}

fn nibble_hex(nib: &[crate::logic4::Bit]) -> char {
    use crate::logic4::Bit;
    // One unknown bit makes the whole nibble unknown: a hex digit that claims
    // to be a number while half of it is X is a lie.
    if nib.iter().any(|b| matches!(b, Bit::X | Bit::Z)) {
        return 'x';
    }
    // The nibble is collected MSB-first (the caller walks the bits in reverse),
    // so position 0 is the nibble's most significant bit, not its least.
    let mut v = 0u8;
    for (i, b) in nib.iter().enumerate() {
        if matches!(b, Bit::One) {
            v |= 1 << (3 - i);
        }
    }
    format!("{v:x}").chars().next().unwrap()
}

/// `--dump-json [FILE] design.f [--top T] [--out FILE]`: the elaborated design
/// as JSON on stdout (or --out). Elaboration is the same path --sim takes, so
/// what the JSON says is what the engine runs.
pub fn dump_json_cli(args: &[String]) -> i32 {
    let mut design_file: Option<String> = None;
    let mut top = String::new();
    let mut out: Option<String> = None;
    let mut params: Vec<(String, String)> = Vec::new();
    let mut i = 2;
    while i < args.len() {
        match args[i].as_str() {
            "--top" => {
                i += 1;
                top = args.get(i).cloned().unwrap_or_default();
            }
            "--out" => {
                i += 1;
                out = args.get(i).cloned();
            }
            "--param" => {
                i += 1;
                if let Some(kv) = args.get(i) {
                    match kv.split_once('=') {
                        Some((k, v)) => params.push((k.to_string(), v.to_string())),
                        None => {
                            eprintln!("--param wants K=V, got {kv:?}");
                            return 2;
                        }
                    }
                }
            }
            other => {
                if design_file.is_none() {
                    design_file = Some(other.to_string());
                } else {
                    eprintln!("unexpected argument {other:?}");
                    return 2;
                }
            }
        }
        i += 1;
    }
    let Some(design_file) = design_file else {
        eprintln!(
            "usage: svboard --dump-json <design.f|.sv> [--top T] [--out FILE] [--param K=V]..."
        );
        return 2;
    };
    let (sim, _srcs) = match elaborate(&design_file, &top, &params) {
        Ok(v) => v,
        Err((code, msg)) => {
            eprintln!("✘ {msg}");
            return code;
        }
    };
    let value = design_to_json(&sim);
    let text =
        serde_json::to_string_pretty(&value).unwrap_or_else(|e| format!("{{\"error\": {e:?}}}"));
    match out {
        Some(path) => {
            if let Err(e) = std::fs::write(&path, format!("{text}\n")) {
                eprintln!("✘ cannot write {path}: {e}");
                return 1;
            }
            eprintln!("wrote {path}");
        }
        None => println!("{text}"),
    }
    0
}

/// The whole elaborated model as one JSON value. Scopes carry their parameters
/// (sorted, for a stable diff), ports, signals and process counts; a signal's
/// `cells` is 1 + its unpacked children, so `memory [0:1048575]` reads as
/// `cells: 1048576, width: 32` without rendering dimension expressions.
fn design_to_json(sim: &Sim) -> Value {
    let scopes: Vec<Value> = (0..sim.scopes.len())
        .map(|s| {
            let sc = &sim.scopes[s];
            let mut params = Map::new();
            let mut names: Vec<&String> = sc.params.keys().collect();
            names.sort();
            for n in names {
                params.insert(n.clone(), json!(sc.params[n]));
            }
            let ports: Vec<Value> = sc
                .ports
                .iter()
                .map(|(name, sig, dir)| {
                    json!({
                        "name": name,
                        "dir": dir,
                        "width": sim.sigs[*sig].w,
                        "signal": sim.sigs[*sig].name,
                    })
                })
                .collect();
            let mut sig_order = sc.sig_order.clone();
            sig_order.sort_by_key(|&id| sim.sigs[id].name.clone());
            let signals: Vec<Value> = sig_order
                .iter()
                .map(|&id| {
                    let sig = &sim.sigs[id];
                    json!({
                        "name": sig.name,
                        "width": sig.w,
                        "elem_width": sig.elem_w,
                        "signed": sig.signed,
                        "cells": 1 + sig.children.len(),
                        "register": sig.is_var,
                    })
                })
                .collect();
            json!({
                "path": sc.path,
                "module": sc.module,
                "params": params,
                "ports": ports,
                "signals": signals,
                "counts": {
                    "assigns": sc.assigns.len(),
                    "always_comb": sc.combs.len(),
                    "always_ff": sc.ffs.len(),
                    "initial": sc.initials.len(),
                    "children": sc.children.len(),
                },
            })
        })
        .collect();
    let clock = if sim.clk_sig == usize::MAX {
        Value::Null
    } else {
        json!(sim.sigs[sim.clk_sig].name)
    };
    json!({
        "top": sim.scopes[sim.top].path,
        "clock": clock,
        "sources": sim.source_dirs.iter().map(|p| p.display().to_string()).collect::<Vec<_>>(),
        "scopes": scopes,
    })
}

/// `--signals design.f [--top T] [--filter SUBSTR]`: the flat qualified listing.
/// Filtered by case-insensitive substring; capped so a full listing of a huge
/// design does not bury the terminal, with the cap stated when it bites.
pub fn signals_cli(args: &[String]) -> i32 {
    let mut design_file: Option<String> = None;
    let mut top = String::new();
    let mut filter: Option<String> = None;
    let mut params: Vec<(String, String)> = Vec::new();
    let mut i = 2;
    while i < args.len() {
        match args[i].as_str() {
            "--top" => {
                i += 1;
                top = args.get(i).cloned().unwrap_or_default();
            }
            "--filter" => {
                i += 1;
                filter = args.get(i).cloned();
            }
            "--param" => {
                i += 1;
                if let Some(kv) = args.get(i) {
                    match kv.split_once('=') {
                        Some((k, v)) => params.push((k.to_string(), v.to_string())),
                        None => {
                            eprintln!("--param wants K=V, got {kv:?}");
                            return 2;
                        }
                    }
                }
            }
            other => {
                if design_file.is_none() {
                    design_file = Some(other.to_string());
                } else {
                    eprintln!("unexpected argument {other:?}");
                    return 2;
                }
            }
        }
        i += 1;
    }
    let Some(design_file) = design_file else {
        eprintln!(
            "usage: svboard --signals <design.f|.sv> [--top T] [--filter SUBSTR] [--param K=V]..."
        );
        return 2;
    };
    let (sim, _srcs) = match elaborate(&design_file, &top, &params) {
        Ok(v) => v,
        Err((code, msg)) => {
            eprintln!("✘ {msg}");
            return code;
        }
    };
    let needle = filter.as_deref().map(|f| f.to_lowercase());
    let cap = 2000usize;
    let mut shown = 0usize;
    let mut total = 0usize;
    for s in 0..sim.scopes.len() {
        let sc = &sim.scopes[s];
        let mut ids = sc.sig_order.clone();
        ids.sort_by_key(|&id| sim.sigs[id].name.clone());
        for id in ids {
            let sig = &sim.sigs[id];
            if let Some(n) = &needle {
                if !sig.name.to_lowercase().contains(n.as_str()) {
                    continue;
                }
            }
            total += 1;
            if shown < cap {
                let signed = if sig.signed { " signed" } else { "" };
                let cells = if sig.children.is_empty() {
                    String::new()
                } else {
                    format!("  cells={}", 1 + sig.children.len())
                };
                println!("{}.{}  w={}{}{}", sc.path, sig.name, sig.w, signed, cells);
                shown += 1;
            }
        }
    }
    if shown >= cap {
        println!("… {total} matching signals, showing the first {cap} (narrow with --filter)");
    } else if let Some(n) = &filter {
        if total == 0 {
            eprintln!("no signal name contains {n:?}");
            return 1;
        }
    }
    0
}

/// Parse the probe-related `--sim` arguments. Kept apart from simrun's loop so
/// the usage text has one home.
pub fn parse_probe_args(args: &[String]) -> Result<(Vec<String>, u64, Option<(u64, u64)>), String> {
    let mut probes: Vec<String> = Vec::new();
    let mut every: u64 = 1;
    let mut window: Option<(u64, u64)> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--probe" => {
                i += 1;
                match args.get(i) {
                    Some(p) => probes.push(p.clone()),
                    None => return Err("--probe wants a signal name".into()),
                }
            }
            "--probe-every" => {
                i += 1;
                every = args
                    .get(i)
                    .and_then(|s| s.parse().ok())
                    .filter(|n| *n > 0)
                    .ok_or("--probe-every wants a positive integer")?;
            }
            "--probe-window" => {
                i += 1;
                let spec = args.get(i).ok_or("--probe-window wants START:END")?;
                let (a, b) = spec
                    .split_once(':')
                    .ok_or_else(|| format!("--probe-window wants START:END, got {spec:?}"))?;
                let start: u64 = a.parse().map_err(|_| format!("bad window start {a:?}"))?;
                let end: u64 = b.parse().map_err(|_| format!("bad window end {b:?}"))?;
                window = Some((start, end));
            }
            _ => {}
        }
        i += 1;
    }
    Ok((probes, every, window))
}

/// The `name=VALUE` pairs of every probe at the current state, in spec order.
pub fn probe_values(sim: &Sim, probes: &[Probe]) -> Vec<String> {
    probes
        .iter()
        .map(|p| format!("{}={}", p.name, format_probe(sim, p.sig, p.radix)))
        .collect()
}

/// One `PROBE cyc=N …` line: the live-state sample the --sim loop prints.
pub fn sample_probes(sim: &Sim, probes: &[Probe], cyc: u64) -> String {
    format!("PROBE cyc={cyc} {}", probe_values(sim, probes).join(" "))
}
