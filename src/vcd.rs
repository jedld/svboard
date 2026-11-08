//! VCD export — the interchange this project already has no excuse for not
//! supporting, because `svbuild` runs `iverilog` and `vvp` for the Build/Run
//! buttons: svboard has been producing files it could not read or write.
//!
//! A VCD is a header (`$timescale`, a `$scope` tree, `$var` declarations that map
//! a short ident to a name and a width) followed by a value change stream: `#t`
//! moves the time, then one token per signal that moved. Two details decide
//! whether another tool can open the result, and both are pinned by tests here:
//!
//! * **Idents** are the bijective base-94 ramp over printable ASCII `!`..`~` that
//!   iverilog, VCS and GTKWave all emit — not a decimal counter, which GTKWave
//!   accepts but older readers have been known to reject.
//! * **Times are integers in the declared unit.** `Sim::time_ns` is an `f64`; the
//!   conversion happens once, into femtoseconds (see [`crate::waves`]), and the
//!   unit divides it exactly. A file that says `10 ps` and then prints `#1000.5`
//!   is not a VCD.
//!
//! Four-state values are written the way the engine holds them: `x` and `z` in the
//! value token, not folded into `0`.
use crate::logic4::Bit;
use crate::sim::{Sim, Val};
use std::collections::HashMap;
use std::io::{self, Write};

/// First printable VCD ident char and the size of the alphabet.
const ID_LOW: u32 = 0x21;
const ID_N: u32 = 0x7e - ID_LOW + 1; // 94

/// Ident `i` in the bijective base-94 ramp: `!` … `~`, then `!!` …, which is the
/// convention every writer in the ecosystem uses. A plain decimal counter is
/// legal-ish but has historically been the thing that makes a viewer refuse a
/// file, and refusing to read it is what makes this file useless.
pub fn ident(i: usize) -> String {
    let mut v = i as u32 + 1; // bijective: there is no zero digit
    let mut s = String::new();
    while v > 0 {
        let d = (v - 1) % ID_N;
        s.insert(0, char::from_u32(ID_LOW + d).unwrap_or('!'));
        v = (v - 1) / ID_N;
    }
    s
}

/// The VCD time unit for a simulation: the declared timescale precision, or 1 ns
/// for a design with no `timescale` (the engine counts those in ns).
pub fn time_unit(sim: &Sim) -> i64 {
    match sim.scopes.get(sim.top).and_then(|s| s.timescale) {
        Some(ts) if ts.precision_fs > 0 => ts.precision_fs as i64,
        _ => 1_000_000,
    }
}

/// `1 ns`, `10 ps`, `100 fs` — the header form, which is a mantish number times a
/// unit rather than a bare femtosecond count.
pub fn fmt_timescale(unit_fs: i64) -> String {
    let (n, unit) = match unit_fs {
        f if f >= 1_000_000_000_000_000 => (f / 1_000_000_000_000_000, "s"),
        f if f >= 1_000_000_000_000 => (f / 1_000_000_000_000, "ms"),
        f if f >= 1_000_000_000 => (f / 1_000_000_000, "us"),
        f if f >= 1_000_000 => (f / 1_000_000, "ns"),
        f if f >= 1_000 => (f / 1_000, "ps"),
        f => (f.max(1), "fs"),
    };
    format!("{n} {unit}")
}

/// Bits MSB first from any indexed source, which is how a panel snapshot reaches
/// the file without going back through the engine.
pub fn bits_of_snapshot(w: usize, get: impl Fn(usize) -> Bit) -> String {
    (0..w).rev().map(|i| ch(get(i))).collect()
}

/// Bit `i` of `b` as the character VCD uses for it.
fn ch(b: Bit) -> char {
    match b {
        Bit::Zero => '0',
        Bit::One => '1',
        Bit::X => 'x',
        Bit::Z => 'z',
    }
}

/// A value as a VCD bit string, most significant bit first.
pub fn bits(v: &Val) -> String {
    v.bits.iter().rev().map(|&b| ch(b)).collect()
}

/// Which scope owns signal id `sid`. The engine does not record it, and export
/// is not hot enough to justify a table for it.
fn scope_of_sig(sim: &Sim, sid: usize) -> Option<usize> {
    (0..sim.scopes.len()).find(|&sc| sim.scopes[sc].signals.values().any(|&s| s == sid))
}

/// What a panel export produced: how many rows went in, how many changes were
/// written, and which rows could not be — named, because a file that quietly
/// lacks a row the user was looking at is a bug they will blame on the tool.
#[derive(Clone, Debug, Default)]
pub struct Exported {
    pub rows: usize,
    pub changes: usize,
    pub skipped: Vec<String>,
}

/// Write the waveform panel's own recording out as a VCD.
///
/// The file is the capture, not a fresh simulation of the design: the values are
/// the ones the panel drew, at the times it stamped them. It therefore begins
/// where the recording began - a viewer shows a row as undefined before its first
/// event, which is the honest representation rather than a guessed start value.
///
/// A row whose signal is an element of an unpacked array (a struct field, or
/// `mem[3]` picked off the board) cannot be a VCD var in this writer, and is
/// reported in `skipped`.
pub fn write_traces<W: Write>(
    mut w: W,
    sim: &Sim,
    traces: &[crate::waves::Trace],
) -> io::Result<Exported> {
    let mut want: Vec<(usize, usize)> = Vec::new();
    let mut skipped = Vec::new();
    for t in traces {
        if !t.loc.path.is_empty() {
            skipped.push(t.name.clone());
            continue;
        }
        match scope_of_sig(sim, t.loc.sig) {
            Some(sc) => {
                let k = (sc, t.loc.sig);
                if !want.contains(&k) {
                    want.push(k);
                }
            }
            None => skipped.push(t.name.clone()),
        }
    }
    let set: HashMap<(usize, usize), ()> = want.iter().copied().map(|k| (k, ())).collect();
    let mut d = Dump::begin(w.by_ref(), sim, time_unit(sim), &|sc, sid| set.contains_key(&(sc, sid)))?;
    // Each trace's events are already in time order; merged and sorted once, the
    // stream comes out ordered for the whole capture.
    let mut evs: Vec<(i64, usize, usize, String)> = Vec::new();
    for t in traces {
        let sc = match scope_of_sig(sim, t.loc.sig) {
            Some(sc) if t.loc.path.is_empty() => sc,
            _ => continue,
        };
        for e in &t.ev {
            evs.push((
                e.t_fs,
                sc,
                t.loc.sig,
                bits_of_snapshot(t.w, |i| e.v.bit(i)),
            ));
        }
    }
    evs.sort_by_key(|e| e.0);
    for (t, sc, sid, text) in evs {
        d.change(t, sc, sid, &text)?;
    }
    let rows = d.vars().len();
    let changes = d.changes();
    d.finish()?;
    Ok(Exported {
        rows,
        changes,
        skipped,
    })
}

/// One declared signal: its scope, its name, its width and the ident that stands
/// for it in the change stream.
#[derive(Clone, Debug)]
pub struct Var {
    pub scope: usize,
    pub sid: usize,
    pub name: String,
    pub width: usize,
    pub ident: String,
}

/// A writer in progress. `begin` writes the header; `change` writes the stream.
pub struct Dump<W: Write> {
    w: W,
    unit_fs: i64,
    vars: Vec<Var>,
    index: HashMap<(usize, usize), usize>,
    /// Last time written, so `#` appears once per time step rather than once per
    /// change. Every real reader handles a repeat, but it triples the file size.
    last_t: Option<i64>,
    changes: usize,
}

impl<W: Write> Dump<W> {
    /// Write the header for the signals `include` accepts, as a `$scope` tree in
    /// elaboration order. Signals are declared per scope because VCD's scope
    /// nesting is what lets a viewer show a hierarchy at all.
    pub fn begin(
        mut w: W,
        sim: &Sim,
        unit_fs: i64,
        include: &dyn Fn(usize, usize) -> bool,
    ) -> io::Result<Dump<W>> {
        let mut d = Dump {
            w,
            unit_fs: unit_fs.max(1),
            vars: Vec::new(),
            index: HashMap::new(),
            last_t: None,
            changes: 0,
        };
        writeln!(d.w, "$version svboard {} $end", crate::about::BUILD.version)?;
        writeln!(
            d.w,
            "$timescale {} $end",
            fmt_timescale(d.unit_fs.max(1))
        )?;
        writeln!(d.w, "$scope module {} $end", sim.scopes[sim.top].name)?;
        let mut vars: Vec<(String, usize)> = Vec::new();
        d.walk(sim, sim.top, include, &mut vars)?;
        writeln!(d.w, "$upscope $end")?;
        writeln!(d.w, "$enddefinitions $end")?;
        Ok(d)
    }

    /// Recurse the scope tree, declaring each scope's own vars between its
    /// `$scope` and `$upscope`.
    fn walk(
        &mut self,
        sim: &Sim,
        sid: usize,
        include: &dyn Fn(usize, usize) -> bool,
        _acc: &mut Vec<(String, usize)>,
    ) -> io::Result<()> {
        for &sig in &sim.scopes[sid].sig_order {
            if !include(sid, sig) {
                continue;
            }
            let s = &sim.sigs[sig];
            // An unpacked array or struct is several locations; a VCD var names
            // one. Its elements are reachable by index, which is what the panel
            // watches too.
            if s.w == 0 || !s.children.is_empty() {
                continue;
            }
            let id = ident(self.vars.len());
            if s.w == 1 {
                writeln!(self.w, "$var wire 1 {} {} $end", id, s.name)?;
            } else {
                writeln!(
                    self.w,
                    "$var wire [{}:0] {} {} $end",
                    s.w - 1,
                    id,
                    s.name
                )?;
            }
            self.index.insert((sid, sig), self.vars.len());
            self.vars.push(Var {
                scope: sid,
                sid: sig,
                name: s.name.clone(),
                width: s.w,
                ident: id,
            });
        }
        for &c in &sim.scopes[sid].children {
            writeln!(self.w, "$scope module {} $end", sim.scopes[c].name)?;
            self.walk(sim, c, include, _acc)?;
            writeln!(self.w, "$upscope $end")?;
        }
        Ok(())
    }

    pub fn vars(&self) -> &[Var] {
        &self.vars
    }

    /// The ident of `(scope, signal)`, if it was declared.
    pub fn ident_of(&self, scope: usize, sig: usize) -> Option<&str> {
        self.index
            .get(&(scope, sig))
            .map(|&i| self.vars[i].ident.as_str())
    }

    /// Move the clock of the stream. Times are integer multiples of the declared
    /// unit; a change that lands between two ticks is written at the earlier tick,
    /// which is what a viewer will show anyway.
    fn stamp(&mut self, t_fs: i64) -> io::Result<()> {
        let t = t_fs.div_euclid(self.unit_fs);
        if self.last_t != Some(t) {
            writeln!(self.w, "#{t}")?;
            self.last_t = Some(t);
        }
        Ok(())
    }

    /// Write one change of a declared signal. `bits` is MSB first and may contain
    /// `x` and `z`. Returns false when the signal is not part of this dump.
    pub fn change(&mut self, t_fs: i64, scope: usize, sig: usize, bits: &str) -> io::Result<bool> {
        let Some(&i) = self.index.get(&(scope, sig)) else {
            return Ok(false);
        };
        // width first and the ident borrowed only after `stamp`, because `stamp`
        // writes through the same struct; this is the hot loop of a dump
        let width = self.vars[i].width;
        self.stamp(t_fs)?;
        let id = &self.vars[i].ident;
        if width == 1 {
            // a scalar is the bare digit against the ident, no `b` prefix
            writeln!(self.w, "{}{}", bits.chars().next().unwrap_or('x'), id)?;
        } else {
            writeln!(self.w, "b{} {}", bits, id)?;
        }
        self.changes += 1;
        Ok(true)
    }

    /// Convenience for a `Val` read straight off the engine.
    pub fn change_val(&mut self, t_fs: i64, scope: usize, sig: usize, v: &Val) -> io::Result<bool> {
        self.change(t_fs, scope, sig, &bits(v))
    }

    pub fn changes(&self) -> usize {
        self.changes
    }

    pub fn finish(&mut self) -> io::Result<()> {
        self.w.flush()
    }
}

/// Initial values, in the form a reader expects before any change: every declared
/// signal at `t`, so a viewer shows a defined starting state instead of blank rows.
pub fn initial<W: Write>(d: &mut Dump<W>, t_fs: i64, sim: &Sim) -> io::Result<()> {
    let vars = d.vars().to_vec();
    for v in vars {
        let loc = crate::sim::Loc {
            sig: v.sid,
            path: vec![],
            lo: 0,
            w: v.width,
        };
        let val = sim.read(&loc);
        d.change(t_fs, v.scope, v.sid, &bits(&val))?;
    }
    Ok(())
}

/// A change stream that writes only what moved.
///
/// VCD is a delta format: the header says which signals exist, and after that a
/// line means "this signal's value changed". Writing the value of every watched
/// signal at every tick would be a correct but ~50x larger file that every viewer
/// then has to collapse again, so the last written value is kept per signal and
/// only a difference is emitted. Both the headless dump and the tests go through
/// this type, so what is tested is what ships.
#[derive(Default)]
pub struct Deltas {
    prev: HashMap<(usize, usize), String>,
}

impl Deltas {
    pub fn new() -> Deltas {
        Deltas::default()
    }

    /// Snapshot every signal in `want` at `t_fs` and write the ones that moved.
    pub fn sample<W: Write>(
        &mut self,
        sim: &Sim,
        t_fs: i64,
        want: &[(usize, usize)],
        dump: &mut Dump<W>,
    ) -> io::Result<()> {
        for &(sc, sid) in want {
            let s = &sim.sigs[sid];
            // an unpacked array is several locations and a VCD var names one, so
            // it is skipped here exactly as the panel skips it
            if s.w == 0 || !s.children.is_empty() {
                continue;
            }
            let val = sim.read(&crate::sim::Loc {
                sig: sid,
                path: vec![],
                lo: 0,
                w: s.w,
            });
            let text = bits(&val);
            if self.prev.get(&(sc, sid)) != Some(&text) {
                dump.change(t_fs, sc, sid, &text)?;
                self.prev.insert((sc, sid), text);
            }
        }
        Ok(())
    }
}

/// What a written signal name resolved to.
#[derive(Clone, Debug, PartialEq)]
pub enum Found {
    One(usize, usize),
    /// The name exists in more than one scope, so picking one would be a guess.
    Many(Vec<String>),
    None,
}

/// Resolve a written name (`top.u_sub.q`, `u_sub.q`, or a bare `q`) to a
/// `(scope, signal)` pair.
///
/// A bare name is tried in the top scope first: that is the signal a user means
/// when they write a port name. Otherwise it is searched across every scope,
/// because in a design like the pinned core the signals worth naming live inside
/// the instance, not the wrapper. A name that ends up matching several places is
/// not guessed at - the caller is handed the qualified spellings to choose from,
/// because the wrong row in a waveform file is worse than no row.
pub fn resolve(sim: &Sim, name: &str) -> Found {
    let (prefix, leaf) = match name.rfind('.') {
        Some(p) => (Some(&name[..p]), &name[p + 1..]),
        None => (None, name),
    };
    let mut hits: Vec<(usize, usize)> = (0..sim.scopes.len())
        .filter_map(|sc| sim.scopes[sc].signals.get(leaf).map(|&sid| (sc, sid)))
        .collect();
    // Prefer the top scope when an unqualified name lives there: that is the
    // signal a user means when they write a port name.
    if prefix.is_none() && hits.iter().any(|&(sc, _)| sc == sim.top) {
        hits.retain(|&(sc, _)| sc == sim.top);
    }
    if let Some(pre) = prefix {
        let sel: Vec<(usize, usize)> = hits
            .iter()
            .copied()
            .filter(|&(sc, _)| {
                let sc_ = &sim.scopes[sc];
                // a scope is spelled by its path, by its instance name, or by the
                // tail of its path - all three are how people write them
                sc_.path == pre
                    || sc_.name == pre
                    || sc_.path.ends_with(&format!(".{pre}"))
            })
            .collect();
        // A prefix that matches no scope is not a license to fall back to an
        // unqualified hit: the caller has to be told the spellings that do work.
        if sel.is_empty() {
            return if hits.is_empty() {
                Found::None
            } else {
                Found::Many(qualify(sim, &hits, leaf))
            };
        }
        hits = sel;
    }
    match hits.len() {
        0 => Found::None,
        1 => Found::One(hits[0].0, hits[0].1),
        _ => Found::Many(qualify(sim, &hits, leaf)),
    }
}

/// Names in the design that contain `needle`, qualified and capped: what to print
/// when a name does not resolve, because "no such signal" without a next guess
/// sends the user back to the signal list anyway.
pub fn suggest(sim: &Sim, needle: &str, cap: usize) -> Vec<String> {
    let q = needle.rsplit('.').next().unwrap_or(needle).to_lowercase();
    // Three strengths of match, in order: the name contains what was typed, the
    // typed name contains the real one (an extra character is the commonest
    // typo), or the two share a run of at least three characters. Anything weaker
    // than that is noise wearing a suggestion.
    // signal names are ASCII identifiers, so byte windows are safe here
    let share_run = |a: &str, b: &str| -> bool {
        let ab = a.as_bytes();
        (3..=ab.len()).any(|n| (0..=ab.len() - n).any(|i| b.contains(&a[i..i + n])))
    };
    let mut hits: Vec<(u8, String)> = Vec::new();
    for sc in 0..sim.scopes.len() {
        let path = sim.scopes[sc].path.clone();
        for (n, _) in sim.scopes[sc].signals.iter() {
            let l = n.to_lowercase();
            let score = if l.contains(&q) {
                0
            } else if q.contains(&l) {
                1
            } else if share_run(&l, &q) {
                2
            } else {
                continue;
            };
            hits.push((score, format!("{path}.{n}")));
        }
    }
    hits.sort();
    hits.dedup();
    hits.truncate(cap);
    hits.into_iter().map(|(_, p)| p).collect()
}

/// The copy-pasteable form of each hit, so an ambiguous name is answered with
/// names that will work on the next try.
fn qualify(sim: &Sim, hits: &[(usize, usize)], leaf: &str) -> Vec<String> {
    hits.iter()
        .map(|&(sc, _)| format!("{}.{}", sim.scopes[sc].path, leaf))
        .collect()
}

// ------------------------------------------------------------------- headless

/// `svboard --vcd out.vcd <file|.f…> [--top T] [--cycles N] [--all | --watch a,b]`
///
/// Runs the design on the engine's own stepper and writes a VCD of it. The default
/// dump is every signal the top scope declares; `--all` takes every scope, and
/// `--watch` takes named signals (`top.u_sub.q`, or a name matched within the top
/// scope). Sampling is per half clock cycle, which is the same granularity the
/// waveform panel records at — see the README note on intermediate updates.
pub fn cli(args: &[String]) -> i32 {
    let mut out = String::new();
    let mut top = String::new();
    let mut cycles = 200usize;
    let mut all = false;
    let mut watch: Vec<String> = Vec::new();
    let mut files: Vec<String> = Vec::new();
    let mut i = 2;
    while i < args.len() {
        match args[i].as_str() {
            "--out" | "-o" => {
                i += 1;
                out = args.get(i).cloned().unwrap_or_default();
            }
            "--top" => {
                i += 1;
                top = args.get(i).cloned().unwrap_or_default();
            }
            "--cycles" => {
                i += 1;
                cycles = args.get(i).and_then(|s| s.parse().ok()).unwrap_or(cycles);
            }
            "--all" => all = true,
            "--watch" => {
                if let Some(v) = args.get(i + 1) {
                    i += 1;
                    watch.extend(
                        v.split(',')
                            .map(|s| s.trim().to_string())
                            .filter(|s| !s.is_empty()),
                    );
                }
            }
            other => files.push(other.to_string()),
        }
        i += 1;
    }
    if files.is_empty() {
        eprintln!(
            "usage: svboard --vcd <design.f|.sv…> [-o out.vcd] [--top T] [--cycles N] \
             [--all | --watch a,b]"
        );
        return 2;
    }
    let out = if out.is_empty() {
        let base = files[0].rsplit('/').next_back().unwrap_or(&files[0]);
        let stem = base
            .strip_suffix(".f")
            .or_else(|| base.strip_suffix(".sv"))
            .or_else(|| base.strip_suffix(".v"))
            .unwrap_or(base);
        format!("{stem}.vcd")
    } else {
        out
    };

    // The same loaders `--stats` uses: a `.f` list expands against its own
    // directory, `` `include `` resolves against each file, and several sources
    // become one model.
    let mut srcs: Vec<String> = Vec::new();
    for f in &files {
        srcs.extend(crate::stats::expand(f));
    }
    let design = match crate::stats::read_design(&srcs) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("✘ {e}");
            return 1;
        }
    };
    let top_name = if top.is_empty() {
        crate::pick_top(&design)
    } else {
        top.clone()
    };
    let mut owned_sim = Sim::new(design);
    owned_sim.build(&top_name);
    if owned_sim.top == usize::MAX {
        eprintln!("✘ no module named {top_name:?}");
        return 1;
    }
    let sim = &mut owned_sim;

    let want: Vec<(usize, usize)> = if all {
        (0..sim.scopes.len())
            .flat_map(|sc| {
                sim.scopes[sc]
                    .sig_order
                    .clone()
                    .into_iter()
                    .map(move |sid| (sc, sid))
            })
            .collect()
    } else if watch.is_empty() {
        sim.scopes[sim.top]
            .sig_order
            .iter()
            .copied()
            .map(|sid| (sim.top, sid))
            .collect()
    } else {
        let mut v = Vec::new();
        for name in &watch {
            match resolve(sim, name) {
                Found::One(sc, sid) => v.push((sc, sid)),
                Found::Many(paths) => {
                    // a bare name that lives in two places is ambiguous; a dotted
                    // one that matched no scope was simply spelled wrong, and the
                    // paths that do work are what the user needs next
                    let how = if name.contains('.') {
                        "no scope matches that prefix; this name exists as"
                    } else {
                        "in more than one scope; name the one you mean:"
                    };
                    eprintln!("✘ {name:?} {how} {}", paths.join(", "));
                    return 1;
                }
                Found::None => {
                    let near = suggest(sim, name, 4);
                    if near.is_empty() {
                        eprintln!("✘ no signal {name:?} in {}", sim.scopes[sim.top].path);
                    } else {
                        eprintln!(
                            "✘ no signal {name:?}; nearest names: {}",
                            near.join(", ")
                        );
                    }
                    return 1;
                }
            }
        }
        v
    };
    let set: HashMap<(usize, usize), ()> = want.iter().copied().map(|k| (k, ())).collect();

    let file = match std::fs::File::create(&out) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("✘ cannot write {out}: {e}");
            return 1;
        }
    };
    let unit = time_unit(sim);
    let mut dump = match Dump::begin(
        std::io::BufWriter::new(file),
        sim,
        unit,
        &|sc, sid| set.contains_key(&(sc, sid)),
    ) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("✘ cannot write {out}: {e}");
            return 1;
        }
    };
    let mut dl = Deltas::new();
    let mut run = |sim: &mut Sim, dump: &mut Dump<std::io::BufWriter<std::fs::File>>| -> io::Result<()> {
        // the starting state is written too: a reader with no initial values shows
        // blank rows until the first change
        dl.sample(sim, 0, &want, dump)?;
        while sim.cycles < cycles as u64 && sim.clk_sig != usize::MAX {
            sim.step_half();
            dl.sample(sim, crate::waves::t_fs(sim.time_ns), &want, dump)?;
            sim.step_half();
            dl.sample(sim, crate::waves::t_fs(sim.time_ns), &want, dump)?;
        }
        Ok(())
    };
    if let Err(e) = run(sim, &mut dump) {
        eprintln!("✘ cannot write {out}: {e}");
        let _ = dump.finish();
        return 1;
    }
    if let Err(e) = dump.finish() {
        eprintln!("✘ cannot write {out}: {e}");
        return 1;
    }
    println!(
        "✔ {out} · {} signals · {} changes · {} cycles · unit {}",
        dump.vars().len(),
        dump.changes(),
        sim.cycles,
        fmt_timescale(unit)
    );
    for w in &sim.warnings {
        println!("warn: {w}");
    }
    0
}

// ---------------------------------------------------------------------- tests

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser;
    use crate::sim::Loc;
    use crate::lexer;

    fn sim_of(src: &str, top: &str) -> Sim {
        let design = parser::Parser::new(lexer::tokenize(src), "v.sv").parse_design();
        let mut sim = Sim::new(design);
        sim.build(top);
        sim.reset();
        sim
    }

    const COUNTER: &str = "module cnt(input clk, output reg [7:0] q); \\
                           always @(posedge clk) q <= q + 8'h1; \\
                           endmodule";

    /// Drive a design and dump it, through the same `Deltas` path the CLI uses.
    fn dump_all(sim: &mut Sim, cycles: usize) -> String {
        let want: Vec<(usize, usize)> = sim.scopes[sim.top]
            .sig_order
            .iter()
            .copied()
            .map(|sid| (sim.top, sid))
            .collect();
        let mut buf: Vec<u8> = Vec::new();
        {
            let mut d = Dump::begin(&mut buf, sim, time_unit(sim), &|_, _| true).expect("header");
            let mut dl = Deltas::new();
            dl.sample(sim, 0, &want, &mut d).expect("initial values");
            for _ in 0..cycles {
                sim.step_half();
                dl.sample(sim, crate::waves::t_fs(sim.time_ns), &want, &mut d).unwrap();
                sim.step_half();
                dl.sample(sim, crate::waves::t_fs(sim.time_ns), &want, &mut d).unwrap();
            }
            d.finish().unwrap();
        }
        String::from_utf8(buf).expect("ascii")
    }

    #[test]
    fn idents_are_the_ramp_every_other_writer_uses() {
        assert_eq!(ident(0), "!");
        assert_eq!(ident(1), "\"");
        assert_eq!(ident(93), "~");
        assert_eq!(ident(94), "!!");
        assert_eq!(ident(95), "!\"");
        // a full design of nested scopes runs into multi-char idents; they must
        // stay unique and printable
        let mut seen = std::collections::HashSet::new();
        for i in 0..10_000 {
            let s = ident(i);
            assert!(
                s.chars().all(|c| (0x21..=0x7e).contains(&(c as u32))),
                "{s} is not printable-ASCII idents"
            );
            assert!(seen.insert(s.clone()), "{s} reused at {i}");
        }
    }

    #[test]
    fn the_header_declares_the_time_unit_that_the_numbers_use() {
        let sim = sim_of(COUNTER, "cnt");
        assert_eq!(time_unit(&sim), 1_000_000, "no timescale means the engine's ns");
        assert_eq!(fmt_timescale(1_000_000), "1 ns");
        assert_eq!(fmt_timescale(10_000), "10 ps");
        assert_eq!(fmt_timescale(1), "1 fs");
        let src = "`timescale 1ns/1ps\n".to_string() + COUNTER;
        let sim = sim_of(&src, "cnt");
        assert_eq!(time_unit(&sim), 1_000, "the declared precision is the unit");
        assert_eq!(fmt_timescale(time_unit(&sim)), "1 ps");
    }

    /// The ident a `$var` line gave a name. Tests read the header for it instead
    /// of hard-coding `!`: the mapping only has to be *consistent*, and asserting
    /// a particular one would pin an accident rather than the contract.
    fn var_ident(text: &str, name: &str) -> String {
        let line = text
            .lines()
            .find(|l| l.starts_with("$var") && l.ends_with(&format!("{name} $end")))
            .unwrap_or_else(|| panic!("no $var for {name} in:\n{text}"));
        line.split_whitespace()
            .nth(3)
            .expect("a $var line has a width and an ident")
            .to_string()
    }

    /// Every value-change line, as (token, ident).
    fn stream(text: &str) -> Vec<(String, String)> {
        text.lines()
            .filter(|l| !l.starts_with('$') && !l.starts_with('#') && !l.trim().is_empty())
            .map(|l| {
                let mut it = l.split_whitespace();
                let a = it.next().unwrap_or_default().to_string();
                let b = it.next().unwrap_or_default().to_string();
                // a scalar change is one token (`0!`): split the digit from the ident
                if b.is_empty() && a.len() >= 2 {
                    (a[..1].to_string(), a[1..].to_string())
                } else {
                    (a, b)
                }
            })
            .collect()
    }

    #[test]
    fn every_change_names_a_signal_the_header_declared() {
        // the one invariant a viewer depends on: the stream and the header agree
        let mut sim = sim_of(COUNTER, "cnt");
        let text = dump_all(&mut sim, 4);
        let declared: std::collections::HashSet<String> = text
            .lines()
            .filter(|l| l.starts_with("$var"))
            .map(|l| l.split_whitespace().nth(3).unwrap().to_string())
            .collect();
        let used: std::collections::HashSet<String> =
            stream(&text).into_iter().map(|(_, id)| id).collect();
        assert!(!used.is_empty(), "the run wrote nothing:\n{text}");
        for id in &used {
            assert!(declared.contains(id), "{id} is in the stream but not declared:\n{text}");
        }
    }

    #[test]
    fn a_dump_is_a_header_a_scope_tree_and_a_change_stream() {
        let mut sim = sim_of(COUNTER, "cnt");
        let text = dump_all(&mut sim, 3);
        assert!(text.contains("$version svboard"), "{text}");
        assert!(text.contains("$timescale 1 ns $end"), "{text}");
        assert!(text.contains("$scope module cnt $end"), "{text}");
        assert!(text.contains("$enddefinitions $end"), "{text}");
        let q = var_ident(&text, "q");
        let clk = var_ident(&text, "clk");
        assert!(text.contains(&format!("$var wire [7:0] {q} q $end")), "{text}");
        assert!(text.contains(&format!("$var wire 1 {clk} clk $end")), "{text}");
        // a vector change is `b<bits> <ident>`; a scalar is the bare digit against
        // the ident with no space, which is the part readers get picky about
        let st = stream(&text);
        assert!(
            st.iter().any(|(v, id)| *id == q && v.starts_with('b')),
            "no vector change for q: {st:?}"
        );
        assert!(
            st.iter().any(|(v, id)| *id == clk && (v == "0" || v == "1")),
            "no scalar change for clk: {st:?}"
        );
        assert!(
            text.lines()
                .filter(|l| l.starts_with('#'))
                .all(|l| l[1..].bytes().all(|b| b.is_ascii_digit())),
            "times are integers in the declared unit: {text}"
        );
    }

    #[test]
    fn only_signals_that_moved_are_written_and_only_once_per_tick() {
        let mut sim = sim_of(COUNTER, "cnt");
        let text = dump_all(&mut sim, 2);
        let q = var_ident(&text, "q");
        let clk = var_ident(&text, "clk");
        let q_lines = stream(&text)
            .into_iter()
            .filter(|(_, id)| *id == q)
            .count();
        // `q` here is an unassigned register, so it starts unknown and four-state
        // arithmetic keeps it unknown: it is written *once*, at the start, and not
        // again for the whole run. That is the claim this test exists for - a
        // signal that never moves costs one line, not one line per tick - and it
        // also says what a dump of a design with unknown inputs looks like: the
        // file reports the unknowns rather than pretending they are zeros.
        assert_eq!(q_lines, 1, "{text}");
        let clk_lines = stream(&text)
            .into_iter()
            .filter(|(_, id)| *id == clk)
            .count();
        assert_eq!(clk_lines, 5, "the clock is written once at the start, then twice a cycle for two cycles: {text}");
        assert!(
            text.contains("bxxxxxxxx"),
            "an unassigned register is exported as unknown: {text}"
        );
        let times: Vec<&str> = text.lines().filter(|l| l.starts_with('#')).collect();
        let mut uniq: Vec<&str> = times.clone();
        uniq.dedup();
        assert_eq!(times.len(), uniq.len(), "one `#` per time step:\n{text}");
    }

    #[test]
    fn four_state_reaches_the_file_as_four_state() {
        let mut sim = sim_of(
            "module t(input clk); wire f; assign f = 1'bz; wire u; assign u = 1'bx; \\
             reg [3:0] n; always @(posedge clk) n <= n; endmodule",
            "t",
        );
        let mut buf: Vec<u8> = Vec::new();
        {
            let mut d = Dump::begin(&mut buf, &sim, 1_000_000, &|_, _| true).unwrap();
            initial(&mut d, 0, &sim).unwrap();
            d.finish().unwrap();
        }
        let text = String::from_utf8(buf).unwrap();
        let n = var_ident(&text, "n");
        let f = var_ident(&text, "f");
        let st = stream(&text);
        assert!(
            st.iter().any(|(v, id)| id == &f && v == "z"),
            "an undriven net is z, not 0: {st:?}"
        );
        assert!(
            st.iter().any(|(v, id)| id == &n && v == "bxxxx"),
            "an unassigned variable is four xes: {st:?}"
        );
    }

    #[test]
    fn a_written_signal_name_resolves_or_says_why_it_cannot() {
        let sim = sim_of(
            "module sub(input clk, output reg [1:0] q); always @(posedge clk) q <= q; \
             endmodule \
             module top(input clk); wire [1:0] a; sub u_a(.clk(clk), .q(a)); \
             sub u_b(.clk(clk), .q(a)); endmodule",
            "top",
        );
        // a fully qualified name is exact
        assert!(matches!(resolve(&sim, "top.u_a.q"), Found::One(sc, _) if sim.scopes[sc].path == "top.u_a"));
        // a bare name inside one instance is what a user types, and means it
        assert!(matches!(resolve(&sim, "a"), Found::One(sc, _) if sc == sim.top));
        // a name in two instances is not guessed at: the caller gets the choices
        let many = resolve(&sim, "q");
        match &many {
            Found::Many(paths) => {
                assert_eq!(paths.len(), 2, "{paths:?}");
                assert!(paths.iter().all(|p| p.starts_with("top.u_")), "{paths:?}");
            }
            other => panic!("expected an ambiguous name, got {other:?}"),
        }
        // a scope may be spelled by path, by instance name, or by the tail of the
        // path - all three are how people write them, and all three are unambiguous
        let core = (0..sim.scopes.len()).find(|&i| sim.scopes[i].name == "u_a").expect("u_a");
        assert_eq!(
            resolve(&sim, &format!("{}.q", sim.scopes[core].path)),
            Found::One(core, sim.scopes[core].signals["q"])
        );
        assert_eq!(resolve(&sim, "u_a.q"), Found::One(core, sim.scopes[core].signals["q"]));
        // a prefix that matches no scope answers with the spellings that do,
        // rather than quietly picking one of the hits
        match resolve(&sim, "no_such_scope.q") {
            Found::Many(paths) => {
                assert_eq!(paths.len(), 2, "{paths:?}");
                assert!(paths.iter().all(|p| p.ends_with(".q")), "{paths:?}");
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(resolve(&sim, "nope"), Found::None);
        // a name that does not resolve comes back with the nearest real ones
        // an extra typed character is the commonest typo: `qq` should still find
        // `q`, and `q` (a real name) should be found rather than every name that
        // merely shares a letter
        let near = suggest(&sim, "qq", 6);
        assert!(near.iter().any(|p| p.ends_with(".q")), "{near:?}");
        let near = suggest(&sim, "clk", 6);
        assert!(near.iter().any(|p| p.ends_with(".clk")), "{near:?}");
        assert!(suggest(&sim, "zzzznothing", 4).is_empty());
    }

    #[test]
    fn nested_instances_nest_in_the_header() {
        let mut sim = sim_of(
            "module sub(input clk, output reg [1:0] q); always @(posedge clk) q <= q + 2'h1; \\
             endmodule \\
             module top(input clk); wire [1:0] bus; sub u_a(.clk(clk), .q(bus)); endmodule",
            "top",
        );
        assert!(sim.scopes.len() >= 2, "the child elaborated");
        let mut buf: Vec<u8> = Vec::new();
        {
            let mut d = Dump::begin(&mut buf, &sim, 1_000_000, &|_, _| true).unwrap();
            d.finish().unwrap();
        }
        let text = String::from_utf8(buf).unwrap();
        let open = text.matches("$scope module").count();
        let close = text.matches("$upscope").count();
        assert_eq!(open, close, "the scope tree must balance:\n{text}");
        assert!(open >= 2, "the child instance is a scope:\n{text}");
        assert!(text.contains("$var wire [1:0]"), "{text}");
    }

    /// Read a VCD into `name -> [(time, value)]`, keyed by the leaf name so two
    /// writers with different scope paths can still be compared.
    fn read_vcd(text: &str) -> std::collections::BTreeMap<String, Vec<(i64, String)>> {
        // ident -> leaf name, from the $var lines
        let mut names: HashMap<String, String> = HashMap::new();
        let mut t: i64 = 0;
        let mut out: std::collections::BTreeMap<String, Vec<(i64, String)>> = Default::default();
        for line in text.lines() {
            let l = line.trim();
            if l.starts_with("$var") {
                let f: Vec<&str> = l.split_whitespace().collect();
                // $var wire [7:0] ! q $end  /  $var wire 1 ! clk $end
                let (id, name) = (f[3].to_string(), f[4].to_string());
                names.insert(id, name);
            } else if let Some(rest) = l.strip_prefix('#') {
                t = rest.trim().parse().unwrap_or(t);
            } else if l.starts_with('$') || l.is_empty() {
                continue;
            } else {
                let mut f = l.split_whitespace();
                let (a, b) = (f.next().unwrap_or(""), f.next().unwrap_or(""));
                let (val, id) = if b.is_empty() && a.len() >= 2 {
                    (&a[..1], &a[1..])
                } else {
                    (a, b)
                };
                if let Some(n) = names.get(id) {
                    out.entry(n.clone())
                        .or_default()
                        .push((t, val.trim_start_matches('b').to_string()));
                }
            }
        }
        out
    }

    /// The same run, in both engines, read back out of the two files. This is the
    /// differential that makes the export real: a file only parses against the
    /// tool that wrote it until someone else's reader says the same thing.
    #[test]
    fn svboards_vcd_reads_as_icaruss_vcd_of_the_same_run() {
        use std::process::Command;
        if crate::parity_harness::tool("iverilog").is_none()
            || crate::parity_harness::tool("vvp").is_none()
        {
            return; // runs without Icarus skip the differential
        }
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("vcd-diff");
        std::fs::create_dir_all(&dir).unwrap();
        let dut = dir.join("cnt.sv");
        std::fs::write(
            &dut,
            "module cnt(input clk, output reg [7:0] q);\n\
             initial q = 8'h0;\n\
             always @(posedge clk) q <= q + 8'h1;\nendmodule\n",
        )
        .unwrap();
        let bench = dir.join("bench.sv");
        std::fs::write(
            &bench,
            "module tb;\n  reg clk;\n  cnt dut(.clk(clk));\n\
             initial clk = 1'b0;\n  always #5 clk = ~clk;\n\
             initial begin $dumpfile(\"icarus.vcd\"); $dumpvars(0, tb); #100 $finish; end\nendmodule\n",
        )
        .unwrap();

        // Icarus: compile the bench and dump its own VCD
        let exe = dir.join("sim.vvp");
        let c = Command::new(crate::parity_harness::tool("iverilog").unwrap())
            .args(["-g2012", "-s", "tb", "-o"])
            .arg(&exe)
            .arg(&bench)
            .arg(&dut)
            .output()
            .expect("iverilog runs");
        assert!(c.status.success(), "{}", String::from_utf8_lossy(&c.stderr));
        let vvp_out = dir.join("icarus.vcd");
        let _ = std::fs::remove_file(&vvp_out);
        let r = Command::new(crate::parity_harness::tool("vvp").unwrap())
            .current_dir(&dir)
            .arg(&exe)
            .output()
            .expect("vvp runs");
        assert!(
            r.status.success(),
            "{}",
            String::from_utf8_lossy(&r.stderr)
        );
        let icarus = std::fs::read_to_string(&vvp_out).expect("icarus vcd");

        // svboard: the same design, the same number of clock cycles
        let mine = dir.join("svboard.vcd");
        let mut sim = sim_of(
            &std::fs::read_to_string(&dut).unwrap(),
            "cnt",
        );
        let want: Vec<(usize, usize)> = (0..sim.scopes.len())
            .flat_map(|sc| {
                sim.scopes[sc]
                    .sig_order
                    .clone()
                    .into_iter()
                    .map(move |sid| (sc, sid))
            })
            .collect();
        let mut buf: Vec<u8> = Vec::new();
        {
            let mut d = Dump::begin(&mut buf, &sim, 1_000_000, &|_, _| true).unwrap();
            let mut dl = Deltas::new();
            dl.sample(&sim, 0, &want, &mut d).unwrap();
            for _ in 0..10 {
                sim.step_half();
                dl.sample(&sim, crate::waves::t_fs(sim.time_ns), &want, &mut d).unwrap();
                sim.step_half();
                dl.sample(&sim, crate::waves::t_fs(sim.time_ns), &want, &mut d).unwrap();
            }
            d.finish().unwrap();
        }
        std::fs::write(&mine, buf.clone()).unwrap();
        let ours = String::from_utf8(buf).unwrap();

        let mut a = read_vcd(&icarus);
        let mut b = read_vcd(&ours);
        // The t=0 seed is the one thing the two writers are entitled to disagree
        // on: Icarus's bench declares `initial clk = 1'b0`, while svboard is
        // running the module on its own and an input port it has not yet clocked
        // is genuinely unknown. Everything after the first tick has to agree.
        for m in [&mut a, &mut b] {
            for v in m.values_mut() {
                v.retain(|(t, _)| *t != 0);
            }
        }
        // both engines agree on the clock and the counter's value stream; a
        // leading zero or an unknown that one side resolved first is a formatting
        // difference, so known values are compared as numbers
        for name in ["clk", "q"] {
            let (ta, tb) = (
                a.get(name).unwrap_or_else(|| panic!("no {name} in Icarus's file:\n{icarus}")),
                b.get(name).unwrap_or_else(|| panic!("no {name} in ours:\n{ours}")),
            );
            assert_eq!(ta.len(), tb.len(), "{name}: change counts differ\n{ta:?}\n{tb:?}");
            for (x, y) in ta.iter().zip(tb) {
                // leading zeros are a formatting choice, not a value: `b00000001`
                // and `b1` are the same number, and the two writers pad
                // differently
                let norm = |s: &str| -> String {
                    if s.chars().all(|c| c.is_ascii_digit()) {
                        let t = s.trim_start_matches('0');
                        if t.is_empty() { "0".to_string() } else { t.to_string() }
                    } else {
                        s.to_string()
                    }
                };
                assert_eq!(x.0, y.0, "{name} changed at different times: {ta:?} vs {tb:?}");
                assert_eq!(norm(&x.1), norm(&y.1), "{name} differs at t={}: {x:?} vs {y:?}", x.0);
            }
        }
    }

    #[test]
    fn a_signal_that_is_not_declared_is_not_written() {
        let mut sim = sim_of(COUNTER, "cnt");
        let q = sim.scopes[sim.top]
            .signals
            .get("q")
            .copied()
            .expect("q");
        let clk = sim.scopes[sim.top]
            .signals
            .get("clk")
            .copied()
            .expect("clk");
        let mut buf: Vec<u8> = Vec::new();
        {
            let only_q = |_: usize, sid: usize| sid == q;
            let mut d = Dump::begin(&mut buf, &sim, 1_000_000, &only_q).unwrap();
            assert!(d.ident_of(sim.top, q).is_some());
            assert_eq!(d.vars().len(), 1);
            // asking for an undeclared signal says no rather than corrupting the
            // stream with a name no reader knows
            assert!(!d.change_val(0, sim.top, clk, &sim.read(&Loc { sig: clk, path: vec![], lo: 0, w: 1 })).unwrap());
            assert!(d.change_val(0, sim.top, q, &sim.read(&Loc { sig: q, path: vec![], lo: 0, w: 8 })).unwrap());
            d.finish().unwrap();
        }
        let text = String::from_utf8(buf).unwrap();
        assert_eq!(text.matches("$var").count(), 1, "{text}");
        assert_eq!(stream(&text).len(), 1, "{text}");
    }

}
