//! Saving and restoring the state of the design: what every storage element
//! holds, plus where the clock had got to.
//!
//! ## Is there a standard format for this? (No — worth writing down)
//!
//! The question came up because Icarus is the tool this project is measured
//! against, so a shared checkpoint file would be worth having. What the research
//! turned up:
//!
//! * **`vvp` has no state-save at all.** Its interactive debug mode
//!   (`$stop`, or `vvp -s`) offers `cd/cont/finish/help/list/load/ls/pop/push/
//!   step/time/trace/where` — you can *look* at the state and single-step the
//!   scheduler, but there is no command that writes it out and no flag that reads
//!   it back. There is no `.vvp`-equivalent of a core dump.
//! * **The Verilog save tasks are optional and Icarus does not implement them.**
//!   IEEE 1364 leaves `$save` / `$restart` / `$clear` to the implementation;
//!   Icarus reports `$save` as "This task not defined by any modules", which is
//!   also what the file format ends up being: nowhere standardised.
//! * **The simulators that do checkpoint do it in private binary formats.**
//!   ModelSim/Questa `checkpoint`/`restore` and VCS `$save(...)`/`.chk` snapshots
//!   are kernel images: not documented, not readable by another tool, and not
//!   portable even between two builds of the same simulator.
//! * **The one format Icarus and svboard genuinely share is the waveform dump**
//!   — VCD (IEEE 1364's `$dumpvars` format; also FST/LXT2, which GTKWave and
//!   Icarus use for size). A dump is a record of *every signal over time*, which
//!   means it carries enough to reconstruct the state at any dumped instant.
//!
//! So svboard writes its own file — JSON, one entry per storage element, named by
//! hierarchical path, values written the way a person writes a Verilog literal —
//! and interoperates in the direction that *is* standard: [`from_vcd`] drives the
//! design from a VCD at a chosen time, so a run done by `iverilog`/`vvp` (or a
//! colleague's dump) becomes a starting state here.
//!
//! ## What a state file holds, and what it cannot
//!
//! Saved: every **variable** in every scope — `reg`, `logic`, `int`, structs,
//! enums and memories (cell by cell) — the **top module's input and inout ports**
//! (what the testbench or the user was driving is part of the state), and the
//! clock's position: simulation time, cycle count and phase.
//!
//! Not saved, and saying so matters: the scheduler's pending `#` delays and any
//! suspended `initial`/task processes (a Python testbench mid-`wait` is not
//! restorable), and combinational nets, which are recomputed from what was
//! restored rather than remembered. A state file is therefore a *starting* state:
//! load it, and the next half clock continues from there.
//!
//! ## Names, not indexes
//!
//! Entries are keyed by hierarchical name (`valdemo.u_ram.mem`, `valdemo.q`), the
//! same spelling [`crate::vcd::resolve`] accepts for a waveform row, because a
//! signal's index in `sims.sigs` is an artefact of the elaboration that produced
//! it. A file whose names no longer match the design is reported signal by signal
//! rather than half-applied under a guess — the same rule the session file and the
//! waveform rows follow.

use crate::logic4::Bit;
use crate::sim::{Loc, Sim, Val};
use crate::{vcd, waves};
use serde_json::{Value, json};
use std::path::Path;

/// The format tag written at the top of every state file. A reader that meets
/// anything else says so instead of applying a partial file it half understands.
pub const FORMAT: &str = "svboard-state-1";

/// What a restore did — and what it could not do, in words.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    /// Storage elements whose value was written.
    pub applied: usize,
    /// Entries that were not applied, each with the reason: the name is gone from
    /// the design, the design has several of that name, or the value does not fit
    /// the signal it landed on.
    pub skipped: Vec<String>,
    /// The time the state was restored to (femtoseconds).
    pub time_fs: i64,
    /// The top module the state was applied to.
    pub top: String,
}

/// One leaf's bits as text, most significant bit first, `0`/`1`/`x`/`z` — the
/// spelling a person would type in a Verilog literal, so a state file can be
/// opened in an editor and a single register changed by hand.
fn text(bits: &[Bit]) -> String {
    bits.iter().rev().map(|b| b.as_char()).collect()
}

/// The reverse of [`text`]. An unrecognised character is an error rather than a
/// quiet `x`, because a typo in a hand-edited file should stop the load.
fn parse_bits(s: &str) -> Result<Vec<Bit>, String> {
    let mut v = Vec::with_capacity(s.len());
    for c in s.chars().rev() {
        v.push(match c {
            '0' => Bit::Zero,
            '1' => Bit::One,
            'x' | 'X' => Bit::X,
            'z' | 'Z' => Bit::Z,
            other => return Err(format!("not a four-state bit: {other:?}")),
        });
    }
    Ok(v)
}

/// The leaf signals of a declared signal, depth first and in declaration order.
/// A plain register is one leaf; an unpacked array (or an array of arrays) is its
/// cells, which is how a memory is saved and restored as one named entry.
fn leaves(sim: &Sim, sid: usize, out: &mut Vec<usize>) {
    out.push(sid);
    let kids = sim.sigs[sid].children.clone();
    if !kids.is_empty() {
        out.pop();
        for k in kids {
            leaves(sim, k, out);
        }
    }
}

/// The direction of a top-level port, if this signal is one (`input`, `output`,
/// `inout`). The top's inputs are saved because the value driving them is part of
/// the state a person wants back.
fn top_port_dir(sim: &Sim, sid: usize) -> Option<String> {
    sim.scopes[sim.top]
        .ports
        .iter()
        .find(|(_, s, _)| *s == sid)
        .map(|(_, _, d)| d.clone())
}

/// Snapshot the design as a JSON document: every storage element in the design,
/// plus where the clock stands.
pub fn capture(sim: &Sim) -> Value {
    let mut entries: Vec<Value> = Vec::new();
    for (sc, scope) in sim.scopes.iter().enumerate() {
        for &sid in &scope.sig_order {
            let s = &sim.sigs[sid];
            let dir = if sc == sim.top {
                top_port_dir(sim, sid)
            } else {
                None
            };
            // A combinational net is whatever its drivers say it is; saving it
            // would be saving a fact about wires that the design will recompute.
            let holds_state =
                s.is_var || dir.as_deref() == Some("input") || dir.as_deref() == Some("inout");
            if !holds_state {
                continue;
            }
            let mut cells: Vec<usize> = Vec::new();
            leaves(sim, sid, &mut cells);
            let cells: Vec<String> = cells
                .iter()
                .filter(|&&l| !sim.sigs[l].bits.is_empty())
                .map(|&l| text(&sim.sigs[l].bits))
                .collect();
            if cells.is_empty() {
                continue;
            }
            let cell_w = cells[0].chars().count();
            let mut e = json!({
                "name": format!("{}.{}", scope.path, s.name),
                "w": cell_w,
                "cells": cells,
            });
            if let Some(d) = dir {
                e["port"] = json!(d);
            }
            entries.push(e);
        }
    }
    json!({
        "format": FORMAT,
        "top": sim.scopes[sim.top].module,
        "time_fs": sim.time_fs_i64(),
        "cycles": sim.cycles,
        "clock_high": sim.clk_high,
        "signals": entries,
    })
}

/// Read a state file. The parse error is the file's, not a rephrased one.
pub fn read_file(path: &Path) -> Result<Value, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
}

/// Write a state file. Pretty-printed, because these files are worth diffing and
/// worth editing by hand.
pub fn write_file(path: &Path, doc: &Value) -> Result<(), String> {
    if let Some(d) = path.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let text =
        serde_json::to_string_pretty(doc).map_err(|e| format!("could not write the state: {e}"))?;
    std::fs::write(path, format!("{text}\n")).map_err(|e| format!("{}: {e}", path.display()))
}

/// Put a saved state back into a design.
///
/// The design is not settled here — the caller settles once after the last write,
/// which is both faster and what makes the restored nets agree with the restored
/// storage.
pub fn apply(sim: &mut Sim, doc: &Value) -> Result<Report, String> {
    let fmt = doc.get("format").and_then(|v| v.as_str()).unwrap_or("");
    if fmt != FORMAT {
        return Err(format!(
            "not an svboard state file (it says {fmt:?}, this build reads {FORMAT:?})"
        ));
    }
    let from = doc.get("top").and_then(|v| v.as_str()).unwrap_or("");
    let here = sim.scopes[sim.top].module.clone();
    if !from.is_empty() && from != here {
        return Err(format!(
            "that state was saved from {from}; the design on screen is {here}"
        ));
    }
    let mut rep = Report {
        applied: 0,
        skipped: Vec::new(),
        time_fs: sim.time_fs_i64(),
        top: here.clone(),
    };
    let entries = doc.get("signals").and_then(|v| v.as_array()).cloned();
    for e in entries.iter().flatten() {
        let name = e
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("?")
            .to_string();
        let cells: Vec<String> = match e.get("cells") {
            Some(Value::Array(a)) => a
                .iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect(),
            Some(Value::String(s)) => vec![s.clone()],
            _ => Vec::new(),
        };
        if cells.is_empty() {
            rep.skipped
                .push(format!("{name}: the file holds no value for it"));
            continue;
        }
        // the scope is not needed: a signal id is enough to write into, and the
        // name has already said which one it is
        let sid = match vcd::resolve(sim, &name) {
            vcd::Found::One(_, sid) => sid,
            vcd::Found::Many(opts) => {
                rep.skipped
                    .push(format!("{name}: it exists in more than one scope ({}), so choosing one would be a guess", opts.join(", ")));
                continue;
            }
            vcd::Found::None => {
                rep.skipped
                    .push(format!("{name}: the design on screen has no such signal"));
                continue;
            }
        };
        let mut ids: Vec<usize> = Vec::new();
        leaves(sim, sid, &mut ids);
        let ids: Vec<usize> = ids
            .into_iter()
            .filter(|&l| !sim.sigs[l].bits.is_empty())
            .collect();
        if ids.len() != cells.len() {
            rep.skipped.push(format!(
                "{name}: the file has {} cell{} and the design has {}",
                cells.len(),
                if cells.len() == 1 { "" } else { "s" },
                ids.len()
            ));
            continue;
        }
        for (&leaf, cell) in ids.iter().zip(&cells) {
            let w = sim.sigs[leaf].bits.len();
            if cell.chars().count() != w {
                rep.skipped.push(format!(
                    "{name}: a {}-bit value does not fit a {} bit signal",
                    cell.chars().count(),
                    w
                ));
                continue;
            }
            match parse_bits(cell) {
                Ok(bits) => {
                    // `set_val` rather than poking the storage: it is what marks
                    // the design changed and the combinational network unsettled.
                    sim.set_val(
                        &Loc {
                            sig: leaf,
                            path: vec![],
                            lo: 0,
                            w,
                        },
                        Val {
                            bits: bits.into(),
                            signed: false,
                        },
                    );
                    rep.applied += 1;
                }
                Err(err) => rep.skipped.push(format!("{name}: {err}")),
            }
        }
    }
    if let Some(fs) = doc.get("time_fs").and_then(|v| v.as_i64()) {
        sim.set_time_fs(i128::from(fs));
        rep.time_fs = fs;
    }
    if let Some(c) = doc.get("cycles").and_then(|v| v.as_u64()) {
        sim.cycles = c;
    }
    if let Some(hi) = doc.get("clock_high").and_then(|v| v.as_bool()) {
        sim.clk_high = hi;
    }
    Ok(rep)
}

/// `mem[3]` -> `("mem", Some(3))`. A waveform file written by another tool names
/// each element of an array separately, and the index is the only thing saying
/// which one it was.
fn split_index(name: &str) -> (String, Option<usize>) {
    let Some(open) = name.find('[') else {
        return (name.to_string(), None);
    };
    if !name.ends_with(']') {
        return (name.to_string(), None);
    }
    match name[open + 1..name.len() - 1].trim().parse::<usize>() {
        Ok(i) => (name[..open].trim_end().to_string(), Some(i)),
        Err(_) => (name.to_string(), None),
    }
}

/// Drive the design from a waveform file at one instant.
///
/// This is the standards-based way in: VCD is the format Icarus writes and this
/// program reads, so a run made somewhere else becomes a starting state here. It
/// can only restore what the file *dumped* — a svboard-written VCD holds the
/// signals that were being watched, and memories are not dumped unless the file
/// came from a tool that dumped them — so the report says how much landed.
pub fn from_vcd(sim: &mut Sim, file: &vcd::FileWaves, at_fs: i64) -> Report {
    let mut rep = Report {
        applied: 0,
        skipped: Vec::new(),
        time_fs: at_fs,
        top: sim.scopes[sim.top].module.clone(),
    };
    for (i, var) in file.vars.iter().enumerate() {
        let Some(snap) = file.traces.get(i).and_then(|t| t.value_at(at_fs)) else {
            continue;
        };
        let (bare, index) = split_index(&var.name);
        let sid = match vcd::resolve(sim, &bare) {
            vcd::Found::One(_, sid) => sid,
            vcd::Found::Many(opts) => {
                rep.skipped.push(format!(
                    "{}: it exists in more than one scope ({}), so choosing one would be a guess",
                    var.name,
                    opts.join(", ")
                ));
                continue;
            }
            vcd::Found::None => {
                rep.skipped.push(format!(
                    "{}: the design on screen has no such signal",
                    var.name
                ));
                continue;
            }
        };
        let mut ids: Vec<usize> = Vec::new();
        leaves(sim, sid, &mut ids);
        let target = match index {
            Some(k) => ids.get(k).copied(),
            None if ids.len() == 1 => ids.first().copied(),
            None => {
                rep.skipped.push(format!(
                    "{}: the design has {} cells of it and the file does not say which",
                    var.name,
                    ids.len()
                ));
                None
            }
        };
        let Some(leaf) = target else { continue };
        let w = sim.sigs[leaf].bits.len();
        let bits: Vec<Bit> = (0..w).map(|j| snap.bit(j)).collect();
        sim.set_val(
            &Loc {
                sig: leaf,
                path: vec![],
                lo: 0,
                w,
            },
            Val {
                bits: bits.into(),
                signed: false,
            },
        );
        rep.applied += 1;
    }
    rep.skipped.extend(file.notes.clone());
    rep
}

/// One line saying what a restore did, for the status bar and the console.
pub fn summary(rep: &Report, source: &str) -> String {
    let time = waves::fmt_t(rep.time_fs);
    if rep.skipped.is_empty() {
        format!(
            "restored {} values from {source} — design {}, time {time}",
            rep.applied, rep.top
        )
    } else {
        let head = rep.skipped[..rep.skipped.len().min(3)].join("; ");
        let more = if rep.skipped.len() > 3 {
            format!(", and {} more", rep.skipped.len() - 3)
        } else {
            String::new()
        };
        format!(
            "restored {} values from {source} — design {}, time {time}; not applied: {head}{more}",
            rep.applied, rep.top
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{lexer, parser};

    fn sim_for(src: &str) -> Sim {
        let toks = lexer::tokenize(src);
        let mut p = parser::Parser::new(toks, "test.sv");
        let design = p.parse_design();
        let mut s = Sim::new(design);
        s.build("main");
        s
    }

    /// A design brought up the way the app brings one up: elaborated, then reset,
    /// which is what runs the `initial` blocks and leaves registers `x`.
    fn sim_ran(src: &str) -> Sim {
        let mut s = sim_for(src);
        s.reset();
        s
    }

    const COUNTER: &str = "
module main(input logic clk, input logic rst, input logic [7:0] mask, output logic [7:0] q, output logic [7:0] s);
    logic [7:0] tbl [0:3];
    wire [7:0] wnet;
    assign wnet = q | mask;
    always_ff @(posedge clk) begin
        if (rst) q <= '0;
        else     q <= q + 1;
    end
    assign s = q & mask;
endmodule
";

    fn put(sim: &mut Sim, name: &str, v: i128, w: usize) {
        let sid = sim.scopes[sim.top].signals[name];
        sim.set_val(
            &Loc {
                sig: sid,
                path: vec![],
                lo: 0,
                w,
            },
            Val::from_i128(v, w),
        );
    }

    fn get(sim: &Sim, name: &str, w: usize) -> Val {
        let sid = sim.scopes[sim.top].signals[name];
        sim.read(&Loc {
            sig: sid,
            path: vec![],
            lo: 0,
            w,
        })
    }

    #[test]
    fn a_saved_state_comes_back_with_the_registers_and_where_the_clock_got_to() {
        let mut sim = sim_ran(COUNTER);
        put(&mut sim, "q", 200, 8);
        put(&mut sim, "mask", 0x0f, 8);
        sim.set_time_fs(1_234 * 1_000_000);
        sim.cycles = 617;
        sim.clk_high = true;

        let doc = capture(&sim);
        assert_eq!(doc["format"].as_str(), Some(FORMAT));
        assert_eq!(doc["top"].as_str(), Some("main"));
        let names: Vec<String> = doc["signals"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["name"].as_str().unwrap().to_string())
            .collect();
        assert!(names.contains(&"main.q".to_string()), "{names:?}");
        assert!(
            names.contains(&"main.mask".to_string()),
            "what the testbench was driving is part of the state too: {names:?}"
        );
        assert!(
            names.contains(&"main.s".to_string()),
            "an output declared `logic` is a variable in SystemVerilog, so it is saved: {names:?}"
        );
        assert!(
            !names.contains(&"main.wnet".to_string()),
            "a wire driven by an assign is not storage, and saving it would be saving a fact about wires: {names:?}"
        );

        // A second elaboration of the same source. The signal *indexes* come out
        // the same numbers by luck, which is exactly why the restore must be shown
        // to go by name: start from a design whose storage says otherwise.
        let mut fresh = sim_ran(COUNTER);
        put(&mut fresh, "q", 3, 8);
        let rep = apply(&mut fresh, &doc).expect("the same design takes its own state");
        assert_eq!(rep.top, "main");
        assert_eq!(get(&fresh, "q", 8).as_i128(), 200, "the register came back");
        assert_eq!(
            get(&fresh, "mask", 8).as_i128(),
            0x0f,
            "so did what was being driven"
        );
        assert_eq!(fresh.time_ns(), 1234.0, "the clock position came back");
        assert_eq!(
            rep.time_fs, 1_234_000_000,
            "times in the file are femtoseconds"
        );
        assert_eq!(fresh.cycles, 617);
        assert!(fresh.clk_high, "the clock phase is part of the state");
        assert!(rep.skipped.is_empty(), "{:?}", rep.skipped);
    }

    #[test]
    fn values_are_written_the_way_a_person_writes_a_verilog_literal() {
        let mut sim = sim_ran(COUNTER);
        put(&mut sim, "q", 0b1010_0101, 8);
        let doc = capture(&sim);
        let q = doc["signals"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["name"].as_str() == Some("main.q"))
            .expect("q is storage, so it is in the file");
        assert_eq!(
            q["cells"][0].as_str(),
            Some("10100101"),
            "MSB first, four-state"
        );
        assert_eq!(q["w"].as_u64(), Some(8));

        // A hand-edited cell is what a text format is for: change one register in
        // an editor and load it, with nothing needing to have written the file.
        let edited = r#"{"format":"svboard-state-1","top":"main","time_fs":0,
            "signals":[{"name":"main.q","w":8,"cells":["0000zzz1"]}]}"#;
        let doc: Value = serde_json::from_str(edited).unwrap();
        let mut fresh = sim_ran(COUNTER);
        let rep = apply(&mut fresh, &doc).unwrap();
        assert_eq!(rep.applied, 1);
        assert_eq!(
            fresh
                .read(&Loc {
                    sig: fresh.scopes[fresh.top].signals["q"],
                    path: vec![],
                    lo: 0,
                    w: 8
                })
                .binary(),
            "0000zzz1"
        );
        // and a typo stops the entry rather than becoming an unknown
        let typo = r#"{"format":"svboard-state-1","top":"main","signals":[{"name":"main.q","w":8,"cells":["0000qzz1"]}]}"#;
        let doc: Value = serde_json::from_str(typo).unwrap();
        let rep = apply(&mut fresh, &doc).unwrap();
        assert_eq!(rep.applied, 0, "a bad cell is not applied");
        assert!(
            rep.skipped
                .iter()
                .any(|s| s.contains("not a four-state bit")),
            "{:?}",
            rep.skipped
        );
    }

    #[test]
    fn a_memory_comes_back_cell_by_cell_and_says_when_the_cells_do_not_match() {
        let mut sim = sim_ran(COUNTER);
        let mem = sim.scopes[sim.top].signals["tbl"];
        for (i, v) in [0x11i128, 0x22, 0x33, 0x44].iter().enumerate() {
            sim.set_val(
                &Loc {
                    sig: mem,
                    path: vec![i],
                    lo: 0,
                    w: 8,
                },
                Val::from_i128(*v, 8),
            );
        }
        let doc = capture(&sim);
        let e = doc["signals"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["name"].as_str().unwrap().ends_with(".tbl"))
            .expect("the memory is in the file under its own name");
        assert_eq!(e["cells"].as_array().unwrap().len(), 4);
        assert_eq!(e["cells"][0].as_str(), Some("00010001"));
        assert_eq!(e["cells"][3].as_str(), Some("01000100"));

        let mut fresh = sim_ran(COUNTER);
        apply(&mut fresh, &doc).unwrap();
        for (i, v) in [0x11i128, 0x22, 0x33, 0x44].iter().enumerate() {
            assert_eq!(
                fresh
                    .read(&Loc {
                        sig: mem,
                        path: vec![i],
                        lo: 0,
                        w: 8
                    })
                    .as_i128(),
                *v,
                "cell {i}"
            );
        }

        // A design whose memory changed size is refused for that signal: loading
        // the first four cells and dropping the rest would be inventing a history.
        let shrunk = json!({
            "format": FORMAT, "top": "main", "time_fs": 0,
            "signals": [{"name": "main.tbl", "w": 8, "cells": ["00000001","00000010","00000011","00000100","00000101","00000110"]}]
        });
        let mut fresh = sim_ran(COUNTER);
        let rep = apply(&mut fresh, &shrunk).unwrap();
        assert_eq!(rep.applied, 0, "no partial memory: {rep:?}");
        assert!(
            rep.skipped
                .iter()
                .any(|s| s.contains("6 cells") && s.contains("4")),
            "{:?}",
            rep.skipped
        );
    }

    #[test]
    fn a_state_from_another_design_is_refused_before_anything_is_written() {
        let mut sim = sim_ran(COUNTER);
        put(&mut sim, "q", 7, 8);
        let doc = capture(&sim);

        // A state file is identified by its top module, so the other design gets a
        // top of its own name — the same name would genuinely be indistinguishable.
        let src = "module other(input logic a); logic [7:0] q; endmodule";
        let mut p = parser::Parser::new(lexer::tokenize(src), "other.sv");
        let design = p.parse_design();
        let mut other = Sim::new(design);
        other.build("other");
        other.reset();
        let err = apply(&mut other, &doc).expect_err("a different top is not the same design");
        assert!(
            err.contains("saved from main") && err.contains("is other"),
            "{err}"
        );
        assert_eq!(
            other
                .read(&Loc {
                    sig: other.scopes[other.top].signals["q"],
                    path: vec![],
                    lo: 0,
                    w: 8
                })
                .binary()
                .matches('x')
                .count(),
            8,
            "refusing wrote nothing: that register is still x"
        );
    }

    #[test]
    fn a_name_the_design_no_longer_has_is_reported_rather_than_guessed_at() {
        let mut sim = sim_ran(COUNTER);
        put(&mut sim, "q", 5, 8);
        let mem = sim.scopes[sim.top].signals["tbl"];
        sim.set_val(
            &Loc {
                sig: mem,
                path: vec![2],
                lo: 0,
                w: 8,
            },
            Val::from_i128(0x5a, 8),
        );
        let doc = capture(&sim);

        // The design was edited after the state was written — save a run, then
        // change the code. `q` is now `q_r` and the `s` output is gone, so the
        // answer is to apply the rest and name what no longer fits.
        let renamed = r"module main(input logic clk, input logic rst, input logic [7:0] mask, output logic [7:0] q_r);
            logic [7:0] tbl [0:3];
            always_ff @(posedge clk) if (rst) q_r <= '0; else q_r <= q_r + 1;
        endmodule";
        let mut fresh = sim_ran(renamed);
        let rep = apply(&mut fresh, &doc).expect("the file itself is fine");
        assert!(
            rep.skipped
                .iter()
                .any(|s| s.contains("main.q:") && s.contains("no such signal")),
            "the renamed register is named in the report: {:?}",
            rep.skipped
        );
        assert!(
            rep.skipped.iter().any(|s| s.contains("main.s:")),
            "and so is the port that went away: {:?}",
            rep.skipped
        );
        assert!(
            rep.skipped
                .iter()
                .all(|s| s.contains("main.q:") || s.contains("main.s:")),
            "nothing else was refused: {:?}",
            rep.skipped
        );
        let mem_now = fresh.scopes[fresh.top].signals["tbl"];
        assert_eq!(
            fresh
                .read(&Loc {
                    sig: mem_now,
                    path: vec![2],
                    lo: 0,
                    w: 8
                })
                .as_i128(),
            0x5a,
            "the memory cell that still exists was restored: {rep:?}"
        );
    }

    #[test]
    fn a_vcd_from_another_run_drives_the_design_at_the_time_asked() {
        // A dump as Icarus writes it, including an array element spelled `tbl [1]`
        // and the clock edges where the state moved.
        let text = "
$version Icarus Verilog $end
$timescale 1ns $end
$scope module main $end
$var wire 1 ! clk $end
$var wire 1 \" rst $end
$var wire 8 # q [7:0] $end
$var wire 8 $ tbl [1] $end
$upscope $end
$enddefinitions $end
#0
$dumpvars
0!
1\"
b00000000 #
b00000000 $
$end
#5
1!
0\"
b00001100 #
b10101010 $
#10
0!
b11111111 #
";
        let file = vcd::read_str(text).expect("a small VCD parses");
        let mut sim = sim_ran(COUNTER);
        put(&mut sim, "mask", 0x55, 8);
        let rep = from_vcd(&mut sim, &file, 5_000_000);
        assert_eq!(rep.applied, 4, "{:?}", rep.skipped);
        assert_eq!(rep.time_fs, 5_000_000);
        assert_eq!(get(&sim, "q", 8).as_i128(), 12, "the state at 5 ns");
        assert_eq!(
            get(&sim, "mask", 8).as_i128(),
            0x55,
            "not in the dump, so left alone"
        );
        let mem = sim.scopes[sim.top].signals["tbl"];
        assert_eq!(
            sim.read(&Loc {
                sig: mem,
                path: vec![1],
                lo: 0,
                w: 8
            })
            .as_i128(),
            0xAA,
            "an element the dump named `tbl [1]` found cell 1"
        );
        assert_eq!(
            sim.read(&Loc {
                sig: mem,
                path: vec![0],
                lo: 0,
                w: 8
            })
            .binary(),
            "xxxxxxxx",
            "a cell the dump did not hold stays unknown rather than becoming zero"
        );
        // and a later instant is a different state, which is the whole point
        let rep = from_vcd(&mut sim, &file, 10_000_000);
        assert_eq!(rep.applied, 4);
        assert_eq!(get(&sim, "q", 8).as_i128(), 255);
    }

    #[test]
    fn a_file_this_build_does_not_understand_is_said_so() {
        let mut sim = sim_ran(COUNTER);
        put(&mut sim, "q", 1, 8);
        let doc: Value =
            serde_json::from_str(r#"{"format":"questa-checkpoint-9","signals":[]}"#).unwrap();
        let err = apply(&mut sim, &doc).expect_err("a foreign format is not an svboard state");
        assert!(err.contains("questa-checkpoint-9"), "{err}");
        assert_eq!(get(&sim, "q", 8).as_i128(), 1, "and nothing was touched");
    }

    #[test]
    fn round_trip_through_a_file_keeps_the_time_and_the_summary_says_what_it_did() {
        let dir = std::env::temp_dir().join(format!("svstate_{}", std::process::id()));
        let path = dir.join("state.json");
        let mut sim = sim_ran(COUNTER);
        put(&mut sim, "q", 199, 8);
        sim.set_time_fs(250 * 1_000_000);
        sim.clk_high = false;
        write_file(&path, &capture(&sim)).expect("the file is written");
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("\"main.q\""), "{text}");

        let doc = read_file(&path).expect("and read back");
        let mut fresh = sim_ran(COUNTER);
        let rep = apply(&mut fresh, &doc).unwrap();
        assert_eq!(get(&fresh, "q", 8).as_i128(), 199);
        assert_eq!(rep.time_fs, 250_000_000);
        let line = summary(&rep, "state.json");
        assert!(line.contains("values"), "{line}");
        assert!(line.contains("250.000 ns"), "{line}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
