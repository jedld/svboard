use crate::logic4::{Bit, LogicVec};
use crate::{
    ast, lexer, parser, preproc,
    sim::{Loc, Sim, Val},
};
use std::{
    fmt::Write,
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicUsize, Ordering},
};

struct Scratch(PathBuf);
impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "svboard-example-parity-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}

struct Case {
    top: &'static str,
    files: Vec<&'static str>,
    inputs: &'static [(&'static str, usize)],
    outputs: &'static [(&'static str, usize)],
    clocked: bool,
    // Omit observations that are uninitialized, rather than treating X as zero.
    vectors: Vec<(Vec<u64>, Vec<bool>)>,
}

#[derive(Debug, PartialEq, Eq, Clone)]
struct TimedObservation {
    time_fs: u64,
    phase: String,
    signal: String,
    width: usize,
    bits: String,
}

fn parse_timed_trace(output: &str) -> Result<Vec<TimedObservation>, String> {
    let mut trace = Vec::new();
    for (line_number, line) in output.lines().enumerate() {
        let fields: Vec<_> = line.split_whitespace().collect();
        if fields.len() != 6 || fields[0] != "TRACE" {
            return Err(format!(
                "invalid trace record at line {}: {line}",
                line_number + 1
            ));
        }
        let time_fs = fields[1]
            .parse()
            .map_err(|_| format!("invalid time: {}", fields[1]))?;
        if !matches!(fields[2], "before" | "settled") {
            return Err(format!("invalid phase: {}", fields[2]));
        }
        let width: usize = fields[4]
            .parse()
            .map_err(|_| format!("invalid width: {}", fields[4]))?;
        let bits = fields[5].to_ascii_lowercase();
        if width == 0
            || bits.len() != width
            || !bits.bytes().all(|b| matches!(b, b'0' | b'1' | b'x' | b'z'))
        {
            return Err(format!("invalid {}-bit value: {}", width, fields[5]));
        }
        trace.push(TimedObservation {
            time_fs,
            phase: fields[2].into(),
            signal: fields[3].into(),
            width,
            bits,
        });
    }
    if trace.is_empty() {
        return Err("empty trace".into());
    }
    Ok(trace)
}

fn compare_timed_traces(
    reference: &[TimedObservation],
    actual: &[TimedObservation],
) -> Result<(), String> {
    if reference.is_empty() || actual.is_empty() {
        return Err("empty trace".into());
    }
    if reference.len() != actual.len() {
        return Err(format!(
            "trace length mismatch: expected {}, got {}",
            reference.len(),
            actual.len()
        ));
    }
    for (index, (expected, observed)) in reference.iter().zip(actual).enumerate() {
        if expected != observed {
            return Err(format!(
                "trace record {index} mismatch: expected {expected:?}, got {observed:?}"
            ));
        }
    }
    Ok(())
}

#[test]
fn timed_trace_contract_rejects_mismatches_and_malformed_records() {
    let reference =
        parse_timed_trace("TRACE 100 before data 4 01xz\nTRACE 100 settled data 4 10zX\n").unwrap();
    assert_eq!(reference[1].bits, "10zx");
    assert!(compare_timed_traces(&reference, &reference).is_ok());
    for actual in [
        "TRACE 101 before data 4 01xz\nTRACE 100 settled data 4 10zx\n",
        "TRACE 100 settled data 4 01xz\nTRACE 100 settled data 4 10zx\n",
        "TRACE 100 before other 4 01xz\nTRACE 100 settled data 4 10zx\n",
        "TRACE 100 before data 3 1xz\nTRACE 100 settled data 4 10zx\n",
        "TRACE 100 before data 4 010z\nTRACE 100 settled data 4 10zx\n",
        "TRACE 100 before data 4 01xz\n",
    ] {
        assert!(
            compare_timed_traces(&reference, &parse_timed_trace(actual).unwrap()).is_err(),
            "{actual}"
        );
    }
    for invalid in [
        "",
        "TRACE 1 before a 2 0",
        "TRACE 1 before a 1 q",
        "TRACE -1 before a 1 0",
        "TRACE 1 active a 1 0",
        "TRACE 1 before a 0 0",
        "TRACE 1 before a 1 0 extra",
        "unexpected output",
        "TRACE 1 before a 1 0\nunexpected output",
    ] {
        assert!(parse_timed_trace(invalid).is_err(), "{invalid:?}");
    }
}

#[test]
#[ignore = "requires iverilog and vvp"]
fn timed_nba_samples_and_event_boundary_match_icarus() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let scratch = Scratch::new();
    let image = scratch.0.join("timed-nba.vvp");
    let compile = Command::new("iverilog")
        .args(["-g2012", "-s", "timed_nba_tb", "-o"])
        .arg(&image)
        .arg(root.join("tests/fixtures/timed_nba.sv"))
        .arg(root.join("tests/fixtures/timed_nba_tb.sv"))
        .output()
        .expect("iverilog is required");
    assert!(
        compile.status.success(),
        "{}",
        String::from_utf8_lossy(&compile.stderr)
    );
    let run = Command::new("vvp")
        .arg(&image)
        .output()
        .expect("vvp is required");
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let reference = parse_timed_trace(std::str::from_utf8(&run.stdout).unwrap()).unwrap();

    let source = include_str!("../tests/fixtures/timed_nba.sv");
    let design = parser::Parser::new(lexer::tokenize(source), "timed_nba.sv").parse_design();
    let mut sim = Sim::new(design);
    sim.build("timed_nba");
    sim.reset();
    sim.set_clock_rate_mhz(50.0).unwrap();
    let loc = |sim: &Sim, name: &str| Loc {
        sig: sim.scopes[sim.top].signals[name],
        path: vec![],
        lo: 0,
        w: 1,
    };
    let d = loc(&sim, "d");
    let q = loc(&sim, "q");
    let zero = loc(&sim, "zero");
    let mut actual = Vec::new();
    let record = |sim: &Sim, signal: &str, loc: &Loc| TimedObservation {
        time_fs: (sim.time_ns() * 1_000_000.0) as u64,
        phase: "settled".into(),
        signal: signal.into(),
        width: 1,
        bits: if sim.read(loc).as_u64() == 0 {
            "0"
        } else {
            "1"
        }
        .into(),
    };
    sim.step_half();
    actual.push(record(&sim, "zero", &zero));
    sim.set_val(&d, Val::from_i128(1, 1));
    sim.set_clock_rate_mhz(250.0).unwrap();
    sim.step_half();
    actual.push(record(&sim, "q", &q));
    sim.step_half();
    actual.push(record(&sim, "q", &q));
    actual.push(record(&sim, "zero", &zero));
    sim.set_val(&d, Val::from_i128(0, 1));
    sim.step_half();
    actual.push(record(&sim, "q", &q));
    compare_timed_traces(&reference, &actual).unwrap();
}

#[test]
#[ignore = "requires iverilog and vvp"]
fn timed_nba_intermediate_observations_match_icarus() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let scratch = Scratch::new();
    let image = scratch.0.join("timed-nba-advance.vvp");
    let compile = Command::new("iverilog")
        .args(["-g2012", "-s", "timed_nba_advance_tb", "-o"])
        .arg(&image)
        .arg(root.join("tests/fixtures/timed_nba.sv"))
        .arg(root.join("tests/fixtures/timed_nba_advance_tb.sv"))
        .output()
        .expect("iverilog is required");
    assert!(
        compile.status.success(),
        "{}",
        String::from_utf8_lossy(&compile.stderr)
    );
    let run = Command::new("vvp")
        .arg(&image)
        .output()
        .expect("vvp is required");
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let reference = parse_timed_trace(std::str::from_utf8(&run.stdout).unwrap()).unwrap();

    let source = include_str!("../tests/fixtures/timed_nba.sv");
    let design = parser::Parser::new(lexer::tokenize(source), "timed_nba.sv").parse_design();
    let mut sim = Sim::new(design);
    sim.build("timed_nba");
    sim.reset();
    sim.set_clock_rate_mhz(50.0).unwrap();
    let loc = |sim: &Sim, name: &str| Loc {
        sig: sim.scopes[sim.top].signals[name],
        path: vec![],
        lo: 0,
        w: 1,
    };
    let d = loc(&sim, "d");
    let q = loc(&sim, "q");
    sim.set_val(&d, Val::from_i128(1, 1));
    sim.step_half();
    sim.set_val(&d, Val::from_i128(0, 1));
    let mut actual = Vec::new();
    for (time_ns, time_fs) in [(11.0, 11_000_000), (12.0, 12_000_000), (12.5, 12_500_000)] {
        sim.advance_to(time_ns).unwrap();
        actual.push(TimedObservation {
            time_fs,
            phase: "settled".into(),
            signal: "q".into(),
            width: 1,
            bits: if sim.read(&q).as_u64() == 0 { "0" } else { "1" }.into(),
        });
    }
    compare_timed_traces(&reference, &actual).unwrap();
}

#[test]
#[ignore = "requires iverilog and vvp"]
fn timed_fractional_nba_matches_icarus() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let scratch = Scratch::new();
    let image = scratch.0.join("timed-fractional-nba.vvp");
    let compile = Command::new("iverilog")
        .args(["-g2012", "-s", "timed_fractional_nba_tb", "-o"])
        .arg(&image)
        .arg(root.join("tests/fixtures/timed_fractional_nba.sv"))
        .arg(root.join("tests/fixtures/timed_fractional_nba_tb.sv"))
        .output()
        .expect("iverilog is required");
    assert!(
        compile.status.success(),
        "{}",
        String::from_utf8_lossy(&compile.stderr)
    );
    let run = Command::new("vvp")
        .arg(&image)
        .output()
        .expect("vvp is required");
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let reference = parse_timed_trace(std::str::from_utf8(&run.stdout).unwrap()).unwrap();

    let source = include_str!("../tests/fixtures/timed_fractional_nba.sv");
    let mut parser = parser::Parser::new(lexer::tokenize(source), "timed_fractional_nba.sv");
    let design = parser.parse_design();
    assert!(parser.errors.is_empty(), "{:?}", parser.errors);
    let mut sim = Sim::new(design);
    sim.build("timed_fractional_nba");
    sim.reset();
    sim.set_clock_rate_mhz(50.0).unwrap();
    let loc = |sim: &Sim, name: &str, w: usize| Loc {
        sig: sim.scopes[sim.top].signals[name],
        path: vec![],
        lo: 0,
        w,
    };
    let d = loc(&sim, "d", 1);
    let q = loc(&sim, "q", 6);
    // The reference testbench does `dut.q = 0;` at time 0, so a bit whose nonblocking
    // assignment has not come due reads 0 rather than the x an untouched reg starts at.
    sim.set_val(&q, Val::from_i128(0, 6));
    sim.set_val(&d, Val::from_i128(1, 1));
    sim.step_half();
    sim.set_val(&d, Val::from_i128(0, 1));
    let mut actual = Vec::new();
    for (time_ns, time_fs) in [
        (10.0, 10_000_000),
        (10.1, 10_100_000),
        (10.2, 10_200_000),
        (10.3, 10_300_000),
        (11.3, 11_300_000),
    ] {
        sim.advance_to(time_ns).unwrap();
        let actual_fs = (sim.time_ns() * 1_000_000.0).round() as u64;
        assert_eq!(actual_fs, time_fs);
        actual.push(TimedObservation {
            time_fs: actual_fs,
            phase: "settled".into(),
            signal: "q".into(),
            width: 6,
            bits: sim.read(&q).binary(),
        });
    }
    assert!(
        !sim.warnings
            .iter()
            .any(|message| message.contains("cannot evaluate")),
        "{:?}",
        sim.warnings
    );
    compare_timed_traces(&reference, &actual).unwrap();
}

#[test]
#[ignore = "requires iverilog and vvp"]
fn timed_integer_delay_expressions_match_icarus() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let scratch = Scratch::new();
    let image = scratch.0.join("timed-integer-expr.vvp");
    let compile = Command::new("iverilog")
        .args(["-g2012", "-s", "timed_integer_expr_tb", "-o"])
        .arg(&image)
        .arg(root.join("tests/fixtures/timed_integer_expr.sv"))
        .arg(root.join("tests/fixtures/timed_integer_expr_tb.sv"))
        .output()
        .expect("iverilog is required");
    assert!(
        compile.status.success(),
        "{}",
        String::from_utf8_lossy(&compile.stderr)
    );
    let run = Command::new("vvp")
        .arg(&image)
        .output()
        .expect("vvp is required");
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let reference = parse_timed_trace(std::str::from_utf8(&run.stdout).unwrap()).unwrap();

    let source = include_str!("../tests/fixtures/timed_integer_expr.sv");
    let mut parser = parser::Parser::new(lexer::tokenize(source), "timed_integer_expr.sv");
    let design = parser.parse_design();
    assert!(parser.errors.is_empty(), "{:?}", parser.errors);
    let mut sim = Sim::new(design);
    sim.build("timed_integer_expr");
    sim.reset();
    sim.set_clock_rate_mhz(50.0).unwrap();
    let loc = |sim: &Sim, name: &str, w: usize| Loc {
        sig: sim.scopes[sim.top].signals[name],
        path: vec![],
        lo: 0,
        w,
    };
    let d = loc(&sim, "d", 1);
    let q = loc(&sim, "q", 5);
    // The reference testbench does `dut.q = 0;` at time 0, so a bit whose nonblocking
    // assignment has not come due reads 0 rather than the x an untouched reg starts at.
    sim.set_val(&q, Val::from_i128(0, 5));
    sim.set_val(&d, Val::from_i128(1, 1));
    sim.step_half();
    sim.set_val(&d, Val::from_i128(0, 1));
    let mut actual = Vec::new();
    for (time_ns, time_fs) in [
        (11.0, 11_000_000),
        (139.0, 139_000_000),
        (266.0, 266_000_000),
    ] {
        sim.advance_to(time_ns).unwrap();
        let actual_fs = (sim.time_ns() * 1_000_000.0).round() as u64;
        assert_eq!(actual_fs, time_fs);
        actual.push(TimedObservation {
            time_fs: actual_fs,
            phase: "settled".into(),
            signal: "q".into(),
            width: 5,
            bits: sim.read(&q).binary(),
        });
    }
    assert!(
        !sim.warnings
            .iter()
            .any(|message| message.contains("cannot evaluate")),
        "{:?}",
        sim.warnings
    );
    compare_timed_traces(&reference, &actual).unwrap();
}

#[test]
#[ignore = "requires iverilog and vvp"]
fn timed_active_derived_edge_precedes_due_nba_in_icarus() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let scratch = Scratch::new();
    let image = scratch.0.join("timed-active-order.vvp");
    let compile = Command::new("iverilog")
        .args(["-g2012", "-s", "timed_active_order_tb", "-o"])
        .arg(&image)
        .arg(root.join("tests/fixtures/timed_active_order.sv"))
        .arg(root.join("tests/fixtures/timed_active_order_tb.sv"))
        .output()
        .expect("iverilog is required");
    assert!(
        compile.status.success(),
        "{}",
        String::from_utf8_lossy(&compile.stderr)
    );
    let run = Command::new("vvp")
        .arg(&image)
        .output()
        .expect("vvp is required");
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let reference = parse_timed_trace(std::str::from_utf8(&run.stdout).unwrap()).unwrap();

    let source = include_str!("../tests/fixtures/timed_active_order.sv");
    let mut parser = parser::Parser::new(lexer::tokenize(source), "timed_active_order.sv");
    let design = parser.parse_design();
    assert!(parser.errors.is_empty(), "{:?}", parser.errors);
    let mut sim = Sim::new(design);
    sim.build("timed_active_order");
    sim.reset();
    sim.set_clock_rate_mhz(50.0).unwrap();
    let loc = |sim: &Sim, name: &str| Loc {
        sig: sim.scopes[sim.top].signals[name],
        path: vec![],
        lo: 0,
        w: 1,
    };
    let d = loc(&sim, "d");
    sim.set_val(&d, Val::from_i128(1, 1));
    sim.step_half();
    sim.step_half();
    let actual = ["q", "captured"]
        .iter()
        .map(|name| TimedObservation {
            time_fs: (sim.time_ns() * 1_000_000.0).round() as u64,
            phase: "settled".into(),
            signal: (*name).into(),
            width: 1,
            bits: if sim.read(&loc(&sim, name)).as_u64() == 0 {
                "0"
            } else {
                "1"
            }
            .into(),
        })
        .collect::<Vec<_>>();
    compare_timed_traces(&reference, &actual).unwrap();
}

#[test]
#[ignore = "requires iverilog and vvp"]
fn timed_suspended_processes_match_icarus() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let scratch = Scratch::new();
    let image = scratch.0.join("timed-suspended.vvp");
    let compile = Command::new("iverilog")
        .args(["-g2012", "-s", "timed_suspended_tb", "-o"])
        .arg(&image)
        .arg(root.join("tests/fixtures/timed_suspended.sv"))
        .arg(root.join("tests/fixtures/timed_suspended_tb.sv"))
        .output()
        .expect("iverilog is required");
    assert!(
        compile.status.success(),
        "{}",
        String::from_utf8_lossy(&compile.stderr)
    );
    let run = Command::new("vvp")
        .arg(&image)
        .output()
        .expect("vvp is required");
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let reference = parse_timed_trace(std::str::from_utf8(&run.stdout).unwrap()).unwrap();

    let source = include_str!("../tests/fixtures/timed_suspended.sv");
    let mut parser = parser::Parser::new(lexer::tokenize(source), "timed_suspended.sv");
    let design = parser.parse_design();
    assert!(parser.errors.is_empty(), "{:?}", parser.errors);
    let mut sim = Sim::new(design);
    sim.build("timed_suspended");
    sim.reset();
    let loc = |sim: &Sim, name: &str| Loc {
        sig: sim.scopes[sim.top].signals[name],
        path: vec![],
        lo: 0,
        w: 1,
    };
    let clk = loc(&sim, "clk");
    let d = loc(&sim, "d");
    let mut actual = Vec::new();
    let record = |sim: &Sim, out: &mut Vec<TimedObservation>| {
        for name in ["sampled", "after", "delayed", "captured", "q"] {
            out.push(TimedObservation {
                time_fs: (sim.time_ns() * 1_000_000.0).round() as u64,
                phase: "settled".into(),
                signal: name.into(),
                width: 1,
                bits: if sim.read(&loc(sim, name)).as_u64() == 0 {
                    "0"
                } else {
                    "1"
                }
                .into(),
            });
        }
    };
    sim.advance_to(10.0).unwrap();
    sim.set_val(&d, Val::from_i128(1, 1));
    sim.set_val(&clk, Val::from_i128(1, 1));
    record(&sim, &mut actual);
    sim.advance_to(11.0).unwrap();
    sim.set_val(&d, Val::from_i128(0, 1));
    sim.advance_to(20.0).unwrap();
    sim.set_val(&clk, Val::from_i128(0, 1));
    sim.advance_to(29.0).unwrap();
    sim.set_val(&d, Val::from_i128(1, 1));
    sim.advance_to(30.0).unwrap();
    sim.set_val(&clk, Val::from_i128(1, 1));
    sim.advance_to(31.0).unwrap();
    sim.set_val(&d, Val::from_i128(0, 1));
    record(&sim, &mut actual);
    sim.advance_to(35.0).unwrap();
    record(&sim, &mut actual);
    assert!(
        !sim.warnings
            .iter()
            .any(|message| message.contains("cannot ")),
        "{:?}",
        sim.warnings
    );
    compare_timed_traces(&reference, &actual).unwrap();
}

#[test]
#[ignore = "requires iverilog and vvp"]
fn timed_trace_clock_phases_match_icarus() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let scratch = Scratch::new();
    let image = scratch.0.join("timed-trace.vvp");
    let compile = Command::new("iverilog")
        .args(["-g2012", "-s", "timed_trace_clock_tb", "-o"])
        .arg(&image)
        .arg(root.join("tests/fixtures/timed_trace_clock_tb.sv"))
        .output()
        .expect("iverilog is required for timed trace parity");
    assert!(
        compile.status.success(),
        "{}",
        String::from_utf8_lossy(&compile.stderr)
    );
    let run = Command::new("vvp")
        .arg(&image)
        .output()
        .expect("vvp is required for timed trace parity");
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let output = String::from_utf8(run.stdout).expect("Icarus trace must be UTF-8");
    let reference = parse_timed_trace(&output).expect("invalid Icarus trace");

    let design = parser::Parser::new(lexer::tokenize(
        "module top(input clk, output reg [1:0] count); always @(posedge clk) count <= count + 1'b1; endmodule"
    ), "timed-trace.sv").parse_design();
    let mut sim = Sim::new(design);
    sim.build("top");
    assert!(sim.warnings.is_empty(), "{:?}", sim.warnings);
    sim.reset();
    sim.set_clock_rate_mhz(50.0).unwrap();
    let count = sim.scopes[sim.top].signals["count"];
    // The reference testbench declares `reg [1:0] count = 0;`. svboard's design in this test is
    // written without that initialiser, so the counter starts unknown and the first "before"
    // snapshot disagrees with the oracle for a reason that has nothing to do with phase ordering.
    sim.set_val(
        &Loc {
            sig: count,
            path: vec![],
            lo: 0,
            w: 2,
        },
        Val::from_i128(0, 2),
    );
    let mut actual = Vec::new();
    for _ in 0..6 {
        // The same alternating-half rule the engine steps by, worked out here in femtoseconds so
        // the comparison asks the oracle about a timestamp both sides can name exactly.
        let low_half = sim.clk_period_fs / 2;
        let half = if sim.clk_high {
            sim.clk_period_fs - low_half
        } else {
            low_half
        };
        let next_fs = sim.time_fs + half;
        assert!(next_fs > sim.time_fs && next_fs < i128::from(u64::MAX));
        let time_fs = next_fs as u64;
        let snapshot = |sim: &Sim, phase: &str| {
            [
                TimedObservation {
                    time_fs,
                    phase: phase.into(),
                    signal: "clk".into(),
                    width: 1,
                    bits: if sim.clk_high { "1" } else { "0" }.into(),
                },
                TimedObservation {
                    time_fs,
                    phase: phase.into(),
                    signal: "count".into(),
                    width: 2,
                    bits: sim.sigs[count]
                        .bits
                        .iter()
                        .rev()
                        .map(|&bit| bit.as_char())
                        .collect(),
                },
            ]
        };
        actual.extend(snapshot(&sim, "before"));
        sim.step_half();
        assert_eq!(
            sim.time_fs, next_fs,
            "the engine stepped to the femtosecond the harness named"
        );
        actual.extend(snapshot(&sim, "settled"));
    }
    compare_timed_traces(&reference, &actual).unwrap();
}

#[test]
#[ignore = "requires iverilog and vvp"]
fn clock_time_and_edges_match_icarus() {
    let scratch = Scratch::new();
    let source = scratch.0.join("clock.sv");
    let image = scratch.0.join("clock.vvp");
    std::fs::write(
        &source,
        "`timescale 1ns/1ps\nmodule clock_tb;\n\
        reg clk = 0; reg q = 0;\n\
        always @(posedge clk) q <= ~q;\n\
        initial begin #10; repeat (4) begin clk = ~clk; #0.001; \
        $display(\"TRACE %0d %0d %0d\", $time, clk, q); #9.999; end $finish; end\n\
        endmodule\n",
    )
    .unwrap();
    // Sample one picosecond after each edge to observe the nonblocking update.
    // The following delay is adjusted so edges remain ten ns apart.
    let result = Command::new("iverilog")
        .args(["-g2012", "-s", "clock_tb", "-o"])
        .arg(&image)
        .arg(&source)
        .output()
        .expect("iverilog is required");
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let result = Command::new("vvp")
        .arg(&image)
        .output()
        .expect("vvp is required");
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let actual = String::from_utf8(result.stdout).unwrap();
    let design = parser::Parser::new(
        lexer::tokenize(
            "module top(input clk, output reg q); always @(posedge clk) q <= ~q; endmodule",
        ),
        "clock.sv",
    )
    .parse_design();
    let mut sim = Sim::new(design);
    sim.build("top");
    sim.reset();
    sim.set_clock_rate_mhz(50.0).unwrap();
    let q = sim.scopes[sim.top].signals["q"];
    // The fourth instance of the same harness gap (see the two timed fixtures): the oracle's
    // testbench declares `reg q = 0;`, and an uninitialized `q` here makes `q <= ~q` compute
    // `~x`, which is x forever and for the right reason. Compare the same starting state.
    sim.set_val(
        &Loc {
            sig: q,
            path: vec![],
            lo: 0,
            w: 1,
        },
        Val::from_i128(0, 1),
    );
    let mut expected = String::new();
    for _ in 0..4 {
        sim.step_half();
        writeln!(
            expected,
            "TRACE {} {} {}",
            sim.time_ns() as u64,
            u8::from(sim.clk_high),
            u8::from(sim.sigs[q].bits[0] == Bit::One)
        )
        .unwrap();
    }
    let trace: Vec<_> = actual
        .lines()
        .filter(|line| line.starts_with("TRACE "))
        .collect();
    assert_eq!(trace, expected.lines().collect::<Vec<_>>());
}

#[test]
#[ignore = "requires iverilog and vvp"]
fn timescale_source_order_matches_icarus() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let dir = root.join("tests/fixtures");
    let scratch = Scratch::new();
    let first = scratch.0.join("first.sv");
    let second = scratch.0.join("second.sv");
    let bench = scratch.0.join("bench.sv");
    let image = scratch.0.join("timescale.vvp");
    let first_source = "`define ACTIVE_SCALE\n`timescale 1ns/1ps\nmodule first; endmodule\n`include \"timescale_include.svh\"\n";
    let second_source = "module inherited; endmodule\n";
    std::fs::write(&first, first_source).unwrap();
    std::fs::write(&second, second_source).unwrap();
    std::fs::write(&bench, "module timescale_tb; first a(); included b(); inherited c(); initial begin $printtimescale(a); $printtimescale(b); $printtimescale(c); end endmodule\n").unwrap();

    let mut pp = preproc::Preproc::new();
    let first_processed = pp.run(first_source, &dir);
    let first_modules = parser::Parser::new(lexer::tokenize(&first_processed), "first.sv")
        .parse_design()
        .modules;
    let second_processed = pp.run(second_source, &dir);
    let second_modules = parser::Parser::new(lexer::tokenize(&second_processed), "second.sv")
        .parse_design()
        .modules;
    let scales: Vec<_> = first_modules
        .iter()
        .chain(&second_modules)
        .map(|m| m.timescale.unwrap())
        .collect();
    assert_eq!(
        scales,
        vec![
            ast::TimeScale {
                unit_fs: 1_000_000,
                precision_fs: 1_000
            },
            ast::TimeScale {
                unit_fs: 10_000_000,
                precision_fs: 1_000_000
            },
            ast::TimeScale {
                unit_fs: 100_000,
                precision_fs: 10_000
            },
        ]
    );

    let result = Command::new("iverilog")
        .args(["-g2012", "-s", "timescale_tb", "-I"])
        .arg(&dir)
        .arg("-o")
        .arg(&image)
        .arg(&first)
        .arg(&second)
        .arg(&bench)
        .output()
        .expect("iverilog is required");
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let result = Command::new("vvp")
        .arg(&image)
        .output()
        .expect("vvp is required");
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let output = String::from_utf8(result.stdout).unwrap();
    assert_eq!(
        output.lines().collect::<Vec<_>>(),
        vec![
            "Time scale of (timescale_tb.a) is 1ns / 1ps",
            "Time scale of (timescale_tb.b) is 10ns / 1ns",
            "Time scale of (timescale_tb.c) is 100ps / 10ps",
        ]
    );
}

fn expected_warnings(top: &str) -> Vec<String> {
    // X/Z literals and bidirectional nets are represented in the engine, so they say nothing.
    // A `#` in a clocked process is scheduled — the process waits — so `counter`, whose delays are
    // all in clocked processes, says nothing either. A `#` in a level-sensitive process is still
    // not a wait, and `tlfsm` is where that is said.
    let level = "a delay in a level-sensitive process is not scheduled: the settle loop re-runs \
                 the process instead of suspending it";
    let unit = "a delay in a module with no timescale is not scheduled: there is no time unit to \
                measure it in";
    let entries: Vec<(&str, &str)> = match top {
        // `counter.v` keeps its delays in clocked processes, and `tlfsm.v` keeps its in `always @*`.
        // Neither file declares a time unit, which is the reason each note gives.
        "counter" => vec![(top, unit)],
        "tlfsm" => vec![(top, unit), (top, level)],
        _ => vec![],
    };
    let mut warnings: Vec<_> = entries
        .into_iter()
        .map(|(scope, warning)| format!("{scope}: {warning}"))
        .collect();
    warnings.sort();
    warnings
}

fn compare(case: Case) {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let scratch = Scratch::new();
    let mut design = ast::Design {
        modules: vec![],
        packages: vec![],
        typedefs: Vec::new(),
    };
    let mut preproc = preproc::Preproc::new();
    for file in &case.files {
        let path = root.join(file);
        let dir = path.parent().unwrap();
        preproc.add_include_dir(dir);
        let source = preproc.run(&std::fs::read_to_string(&path).unwrap(), dir);
        let mut parser = parser::Parser::new(lexer::tokenize(&source), file);
        let parsed = parser.parse_design();
        // No expected diagnostics. This file used to be allowed one note,
        // "ignored 'initial' block", from when `initial` was skipped entirely. A plain
        // `initial` now runs at time 0 (`Sim::run_initials`), the note is gone from the
        // parser, and this design's trace matches Icarus — so the allowance had become a
        // pinned expectation of a defect that no longer exists, and the one assertion it
        // guarded was reached before the trace comparison ever ran.
        let expected_errors: &[&str] = &[];
        assert_eq!(
            parser.errors, expected_errors,
            "{}: parser diagnostics in {}",
            case.top, file
        );
        for error in &parser.errors {
            eprintln!("{}: {}: {}", case.top, file, error);
        }
        for module in parsed.modules {
            if !design.modules.iter().any(|m| m.name == module.name) {
                design.modules.push(module);
            }
        }
        design.packages.extend(parsed.packages);
        // File-scope typedefs travel with the design (see the parity harness).
        for (n, t) in parsed.typedefs {
            match design.typedefs.iter_mut().find(|(e, _)| *e == n) {
                Some(existing) => existing.1 = t,
                None => design.typedefs.push((n, t)),
            }
        }
    }
    let mut sim = Sim::new(design);
    sim.build(case.top);
    let mut warnings = sim.warnings.clone();
    warnings.sort();
    assert_eq!(
        warnings,
        expected_warnings(case.top),
        "{}: warning mismatch",
        case.top
    );
    for warning in &warnings {
        eprintln!("{}: {}", case.top, warning);
    }
    sim.reset();
    let mut bench = String::from("`timescale 1ns/1ps\nmodule parity_tb;\n");
    if case.clocked {
        bench.push_str("reg clk = 0;\n");
    }
    for (name, width) in case.inputs {
        writeln!(bench, "reg [{}:0] {};", width - 1, name).unwrap();
    }
    for (name, width) in case.outputs {
        writeln!(bench, "wire [{}:0] {};", width - 1, name).unwrap();
    }
    write!(bench, "{} dut(", case.top).unwrap();
    let mut ports: Vec<String> = case
        .inputs
        .iter()
        .chain(case.outputs)
        .map(|(n, _)| format!(".{n}({n})"))
        .collect();
    if case.clocked {
        let clock_port = if matches!(case.top, "counter" | "onehzclk" | "tlfsm") {
            "i_clk"
        } else {
            "clk"
        };
        ports.push(format!(".{clock_port}(clk)"));
    }
    writeln!(bench, "{});\ninitial begin\n#1;", ports.join(",")).unwrap();
    let mut expected = Vec::new();
    for (cycle, (values, observed)) in case.vectors.iter().enumerate() {
        assert_eq!(values.len(), case.inputs.len());
        assert_eq!(observed.len(), case.outputs.len());
        for ((name, width), value) in case.inputs.iter().zip(values) {
            assert!(*width <= 64 && (*width == 64 || *value < (1u64 << width)));
            writeln!(bench, "{name} = {width}'d{value};").unwrap();
            let id = sim.scopes[sim.top].signals[*name];
            sim.set_val(
                &Loc {
                    sig: id,
                    path: vec![],
                    lo: 0,
                    w: *width,
                },
                Val::from_i128(*value as i128, *width),
            );
        }
        if case.clocked {
            bench.push_str("#5; clk = 1; #5;\n");
            sim.step_half();
        } else {
            bench.push_str("#1;\n");
        }
        for ((name, width), enabled) in case.outputs.iter().zip(observed) {
            if !enabled {
                continue;
            }
            writeln!(bench, "$display(\"TRACE {cycle} {name} %b\", {name});").unwrap();
            let id = sim.scopes[sim.top].signals[*name];
            let value = sim.read_loc(&Loc {
                sig: id,
                path: vec![],
                lo: 0,
                w: *width,
            });
            expected.push(format!("TRACE {cycle} {name} {}", value.binary()));
        }
        if case.clocked {
            bench.push_str("clk = 0; #5;\n");
            sim.step_half();
        }
    }
    bench.push_str("$finish; end\nendmodule\n");
    let testbench = scratch.0.join("bench.sv");
    let image = scratch.0.join("sim.vvp");
    std::fs::write(&testbench, bench).unwrap();
    let mut compile = Command::new("iverilog");
    // `-I` before the sources: Icarus 13 reads a `-I` following a source
    // file as the preprocessor's own argument — see parity_harness::run_icarus.
    compile.args(["-g2012", "-s", "parity_tb"]);
    for file in &case.files {
        let path = root.join(file);
        compile.arg("-I").arg(path.parent().unwrap());
    }
    compile.arg("-o").arg(&image).arg(&testbench);
    for file in &case.files {
        compile.arg(root.join(file));
    }
    let result = compile
        .output()
        .expect("iverilog is required for example parity tests");
    assert!(
        result.status.success(),
        "{}: {}",
        case.top,
        String::from_utf8_lossy(&result.stderr)
    );
    let result = Command::new("vvp")
        .arg(&image)
        .output()
        .expect("vvp is required for example parity tests");
    assert!(
        result.status.success(),
        "{}: {}",
        case.top,
        String::from_utf8_lossy(&result.stderr)
    );
    let actual = String::from_utf8(result.stdout).unwrap();
    let actual: Vec<_> = actual
        .lines()
        .filter(|line| line.starts_with("TRACE "))
        .collect();
    assert_eq!(
        actual.len(),
        expected.len(),
        "{}: incomplete trace",
        case.top
    );
    for (actual, expected) in actual.iter().zip(&expected) {
        assert_eq!(*actual, expected, "{} mismatch", case.top);
    }
}

fn combinational(
    top: &'static str,
    file: &'static str,
    inputs: &'static [(&'static str, usize)],
    outputs: &'static [(&'static str, usize)],
    vectors: Vec<Vec<u64>>,
) {
    compare(Case {
        top,
        files: vec![file],
        inputs,
        outputs,
        clocked: false,
        vectors: vectors
            .into_iter()
            .map(|v| (v, vec![true; outputs.len()]))
            .collect(),
    });
}

#[test]
#[ignore = "requires Icarus and vvp; run explicitly with cargo test example_parity -- --ignored"]
fn high_impedance_bus_matches_reference() {
    combinational(
        "resolved_bus",
        "tests/fixtures/resolved_bus.sv",
        &[("en_a", 1), ("val_a", 1), ("en_b", 1), ("val_b", 1)],
        &[("bus_value", 1)],
        vec![vec![0, 0, 0, 0]],
    );
}

#[test]
#[ignore = "requires Icarus and vvp; run explicitly with cargo test example_parity -- --ignored"]
fn conflicting_bus_drivers_match_reference() {
    combinational(
        "resolved_bus",
        "tests/fixtures/resolved_bus.sv",
        &[("en_a", 1), ("val_a", 1), ("en_b", 1), ("val_b", 1)],
        &[("bus_value", 1)],
        vec![vec![1, 0, 1, 1]],
    );
}

#[test]
fn bundled_file_list_uses_mux16_compatible_child() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples/examples.f");
    let mut app = crate::App::blank();
    app.load_file(path.to_str().unwrap());
    assert!(app.loaded, "{}", app.status);
    assert_eq!(app.sim.scopes[app.sim.top].module, "mux16");
    assert_eq!(app.sim.scopes[app.sim.top].children.len(), 5);
    let mut warnings = app.sim.warnings.clone();
    warnings.sort();
    assert_eq!(warnings, expected_warnings("mux16"));
}

#[test]
#[ignore = "requires Icarus and vvp; run explicitly with cargo test example_parity -- --ignored"]
fn deep_combinational_chain_matches_reference() {
    combinational(
        "parity_deep_chain",
        "tests/fixtures/parity_deep_chain.sv",
        &[("a", 1)],
        &[("y", 1)],
        vec![vec![0], vec![1], vec![0], vec![1]],
    );
}

#[test]
#[ignore = "requires Icarus and vvp; run explicitly with cargo test example_parity -- --ignored"]
fn sampled_clock_phase_and_both_edges_match_reference() {
    compare(Case {
        top: "phase_fixture",
        files: vec!["tests/fixtures/parity_phase_fixture.sv"],
        inputs: &[("rst_n", 1), ("d", 1)],
        outputs: &[("clk_value", 1), ("pos_value", 1), ("neg_value", 1)],
        clocked: true,
        vectors: vec![
            (vec![0, 0], vec![true, true, true]),
            (vec![1, 1], vec![true, true, true]),
            (vec![1, 0], vec![true, true, true]),
            (vec![1, 1], vec![true, true, true]),
        ],
    });
}

#[test]
#[ignore = "requires Icarus and vvp; run explicitly with cargo test example_parity -- --ignored"]
fn four_state_primitives_match_icarus() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let scratch = Scratch::new();
    let image = scratch.0.join("logic4.vvp");
    let result = Command::new("iverilog")
        .args(["-g2012", "-s", "logic4_reference_tb", "-o"])
        .arg(&image)
        .arg(root.join("tests/fixtures/logic4_reference_tb.sv"))
        .output()
        .expect("iverilog is required for four-state parity tests");
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let result = Command::new("vvp")
        .arg(&image)
        .output()
        .expect("vvp is required");
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let actual = String::from_utf8(result.stdout).expect("Icarus output must be UTF-8");
    let values = [Bit::Zero, Bit::One, Bit::X, Bit::Z];
    let mut expected = Vec::new();
    for (i, &a) in values.iter().enumerate() {
        for (j, &b) in values.iter().enumerate() {
            for (k, &c) in values.iter().enumerate() {
                let bits = [
                    a.not(),
                    a.and(b),
                    a.or(b),
                    a.xor(b),
                    a.conditional(b, c),
                    a.resolve(b).resolve(c),
                ];
                let text: String = bits.iter().map(|b| b.as_char()).collect();
                expected.push(format!("BITS {i} {j} {k} {text}"));
            }
        }
    }
    for (i, &a) in values.iter().enumerate() {
        for (j, &b) in values.iter().enumerate() {
            expected.push(format!(
                "EDGE {i} {j} {} {}",
                u8::from(a.posedge_to(b)),
                u8::from(a.negedge_to(b))
            ));
        }
    }
    for i in 0..16 {
        for j in 0..16 {
            let a = LogicVec::new(vec![values[i % 4], values[i / 4]]).unwrap();
            let b = LogicVec::new(vec![values[j % 4], values[j / 4]]).unwrap();
            expected.push(format!(
                "VEC {i} {j} {} {}",
                a.logical_eq(&b).unwrap().as_char(),
                a.resize(4, true).unwrap().binary()
            ));
        }
    }
    assert_eq!(
        actual.lines().collect::<Vec<_>>(),
        expected,
        "four-state primitive reference trace mismatch"
    );
}

#[test]
#[ignore = "requires Icarus and vvp; run explicitly with cargo test example_parity -- --ignored"]
fn bundled_combinational_examples() {
    let pairs = (0..4)
        .map(|v| vec![v & 1, (v >> 1) & 1])
        .collect::<Vec<_>>();
    combinational(
        "half_adder",
        "examples/verilog/half_adder.v",
        &[("a", 1), ("b", 1)],
        &[("s", 1), ("cout", 1)],
        pairs,
    );
    let triples = (0..8)
        .map(|v| vec![v & 1, (v >> 1) & 1, (v >> 2) & 1])
        .collect();
    combinational(
        "full_adder",
        "examples/verilog/full_adder.v",
        &[("a", 1), ("b", 1), ("c_in", 1)],
        &[("sum", 1), ("c_out", 1)],
        triples,
    );
    let decoder = (0..8).map(|v| vec![v & 3, v >> 2]).collect();
    combinational(
        "decoder2by4",
        "examples/verilog/2by4.v",
        &[("in", 2), ("en", 1)],
        &[("y", 4)],
        decoder,
    );
    let mux = (0..64).map(|v| vec![v & 15, v >> 4]).collect();
    combinational(
        "mux4",
        "examples/verilog/4by1.v",
        &[("in", 4), ("sel", 2)],
        &[("y", 1)],
        mux,
    );
    let mux_t = (0..64)
        .map(|v| vec![v & 1, (v >> 1) & 1, (v >> 2) & 1, (v >> 3) & 1, v >> 4])
        .collect();
    combinational(
        "mux4_t",
        "examples/verilog/4by1.v",
        &[("a", 1), ("b", 1), ("c", 1), ("d", 1), ("sel", 2)],
        &[("y", 1)],
        mux_t,
    );
    let names = &[
        ("a", 1),
        ("b", 1),
        ("c", 1),
        ("d", 1),
        ("e", 1),
        ("f", 1),
        ("g", 1),
        ("h", 1),
        ("i", 1),
        ("j", 1),
        ("k", 1),
        ("l", 1),
        ("m", 1),
        ("n", 1),
        ("o", 1),
        ("p", 1),
        ("sel", 4),
    ];
    let mut mux16 = Vec::new();
    for sel in 0..16 {
        for bit in 0..16 {
            let mut values = (0..16).map(|i| u64::from(i == bit)).collect::<Vec<_>>();
            values.push(sel);
            mux16.push(values);
        }
    }
    combinational(
        "mux16",
        "examples/verilog/16by1_hier.v",
        names,
        &[("y", 1)],
        mux16,
    );
}

#[test]
#[ignore = "requires Icarus and vvp; run explicitly with cargo test example_parity -- --ignored"]
fn bundled_counter_and_johnson_match_reference() {
    let mut vectors = vec![(vec![0, 0, 0, 0], vec![true, true])];
    vectors.extend((0..270).map(|i| (vec![1, 1, u64::from(i == 8), 249], vec![true, true])));
    compare(Case {
        top: "counter8",
        files: vec!["examples/python/counter.sv"],
        inputs: &[("nrst", 1), ("en", 1), ("load", 1), ("load_val", 8)],
        outputs: &[("q", 8), ("wrap", 1)],
        clocked: true,
        vectors,
    });
    let mut vectors = vec![(vec![0], vec![true])];
    vectors.extend((0..24).map(|_| (vec![1], vec![true])));
    compare(Case {
        top: "Johnson",
        files: vec!["examples/verilog/Johnson.v"],
        inputs: &[("rst", 1)],
        outputs: &[("outBus", 4)],
        clocked: true,
        vectors,
    });
}

#[test]
#[ignore = "requires Icarus and vvp; run explicitly with cargo test example_parity -- --ignored"]
fn bundled_alu_matches_reference() {
    let mut comb_vectors = Vec::new();
    for op in 0..8 {
        for a in [0, 1, 7, 127, 128, 255] {
            for b in [0, 1, 3, 7, 128, 255] {
                comb_vectors.push(vec![a, b, op]);
            }
        }
    }
    combinational(
        "alu_core",
        "examples/python/alu.sv",
        &[("a", 8), ("b", 8), ("op", 3)],
        &[("y", 8), ("zero", 1)],
        comb_vectors,
    );
    let mut vectors = vec![(vec![0, 0, 0, 0], vec![true, true])];
    for op in 0..8 {
        for a in [0, 1, 7, 127, 128, 255] {
            for b in [0, 1, 3, 7, 128, 255] {
                vectors.push((vec![1, a, b, op], vec![true, true]));
            }
        }
    }
    compare(Case {
        top: "alu_top",
        files: vec!["examples/python/alu.sv"],
        inputs: &[("nrst", 1), ("a", 8), ("b", 8), ("op", 3)],
        outputs: &[("result", 8), ("zero_q", 1)],
        clocked: true,
        vectors,
    });
}

#[test]
#[ignore = "requires Icarus and vvp; run explicitly with cargo test example_parity -- --ignored"]
fn bundled_fifo_matches_reference() {
    let mut vectors = vec![(vec![0, 0, 0, 0], vec![false, true, true, true])];
    let mut count = 0;
    for (push, pop, data) in [
        (1, 0, 11),
        (1, 0, 22),
        (1, 0, 33),
        (1, 0, 44),
        (1, 0, 55),
        (0, 1, 0),
        (1, 1, 66),
        (0, 1, 0),
        (0, 1, 0),
        (0, 1, 0),
        (0, 1, 0),
        (1, 0, 77),
        (0, 1, 0),
    ] {
        let do_push = push != 0 && count < 4;
        let do_pop = pop != 0 && count > 0;
        count += i32::from(do_push) - i32::from(do_pop);
        vectors.push((vec![1, push, data, pop], vec![count > 0, true, true, true]));
    }
    compare(Case {
        top: "fifo4",
        files: vec!["examples/python/fifo.sv"],
        inputs: &[("nrst", 1), ("push", 1), ("din", 8), ("pop", 1)],
        outputs: &[("dout", 8), ("full", 1), ("empty", 1), ("count", 3)],
        clocked: true,
        vectors,
    });
}

#[test]
#[ignore = "requires Icarus and vvp; run explicitly with cargo test example_parity -- --ignored"]
fn bundled_flip_flop_matches_reference() {
    let mut vectors = vec![(vec![0, 0], vec![true, true])];
    vectors.extend((0..32).map(|i| (vec![1, (i ^ (i >> 1)) & 1], vec![true, true])));
    compare(Case {
        top: "DFlipFlop",
        files: vec!["examples/verilog/DFlipFlop.v"],
        inputs: &[("rst", 1), ("D", 1)],
        outputs: &[("q", 1), ("qBar", 1)],
        clocked: true,
        vectors,
    });
}

#[test]
#[ignore = "requires Icarus and vvp; run explicitly with cargo test example_parity -- --ignored"]
fn bundled_ripple_matches_reference() {
    let mut vectors = vec![(vec![0], vec![true])];
    vectors.extend((0..24).map(|_| (vec![1], vec![true])));
    compare(Case {
        top: "RippleUp",
        files: vec![
            "examples/verilog/DFlipFlop.v",
            "examples/verilog/RippleUp.v",
        ],
        inputs: &[("rst", 1)],
        outputs: &[("outBus", 4)],
        clocked: true,
        vectors,
    });
}

#[test]
#[ignore = "requires Icarus and vvp; run explicitly with cargo test example_parity -- --ignored"]
fn bundled_board_blink_matches_reference() {
    let vectors = (0..32).map(|_| (vec![], vec![true])).collect();
    compare(Case {
        top: "main",
        files: vec!["examples/boards/microphase-a7-lite/main.v"],
        inputs: &[],
        outputs: &[("leds", 2)],
        clocked: true,
        vectors,
    });
}

#[test]
#[ignore = "requires Icarus and vvp; run explicitly with cargo test example_parity -- --ignored"]
fn bundled_programmable_counter_matches_reference() {
    let mut vectors = vec![(vec![0, 0, 0], vec![true, true])];
    vectors.extend((0..8).map(|i| (vec![1, u64::from(i == 4), 0], vec![true, true])));
    compare(Case {
        top: "counter",
        files: vec!["examples/verilog/counter.v"],
        inputs: &[("i_rst_n", 1), ("i_restart", 1), ("i_setup", 2)],
        outputs: &[("io_value", 16), ("o_match", 1)],
        clocked: true,
        vectors,
    });
}

#[test]
#[ignore = "requires Icarus and vvp; run explicitly with cargo test example_parity -- --ignored"]
fn bundled_clock_divider_matches_reference() {
    let mut vectors = vec![(vec![0], vec![true])];
    vectors.extend((0..30).map(|i| (vec![u64::from(i != 14)], vec![true])));
    compare(Case {
        top: "parity_clock_fixture",
        files: vec![
            "examples/cntclk.v",
            "examples/verilog/onehzclk.v",
            "tests/fixtures/parity_clock_fixture.sv",
        ],
        inputs: &[("rst_n", 1)],
        outputs: &[("divided", 1)],
        clocked: true,
        vectors,
    });
}

#[test]
#[ignore = "requires Icarus and vvp; run explicitly with cargo test example_parity -- --ignored"]
fn replacement_counter_contract_in_icarus() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let scratch = Scratch::new();
    let image = scratch.0.join("contract.vvp");
    let result = Command::new("iverilog")
        .args(["-g2012", "-s", "cntclk_contract_tb", "-o"])
        .arg(&image)
        .arg(root.join("tests/fixtures/cntclk_contract_tb.sv"))
        .arg(root.join("examples/cntclk.v"))
        .output()
        .expect("iverilog is required for example parity tests");
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let result = Command::new("vvp")
        .arg(&image)
        .output()
        .expect("vvp is required");
    assert!(
        result.status.success(),
        "{}{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
}

#[test]
#[ignore = "known limitation: the FSM's #1 delays inside always @* advance one cycle early in the cycle-based engine; net resolution is in place but procedural-delay scheduling is not"]
fn bundled_traffic_light_matches_reference() {
    let mut vectors = vec![(vec![0], vec![true])];
    vectors.extend((0..80).map(|_| (vec![1], vec![true])));
    compare(Case {
        top: "tlfsm",
        files: vec!["examples/cntclk.v", "examples/verilog/tlfsm.v"],
        inputs: &[("i_rst_n", 1)],
        outputs: &[("o_state", 3)],
        clocked: true,
        vectors,
    });
}
