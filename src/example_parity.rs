use crate::{ast, lexer, parser, preproc, sim::{Loc, Sim, Val}};
use std::{fmt::Write, path::PathBuf, process::Command, sync::atomic::{AtomicUsize, Ordering}};

struct Scratch(PathBuf);
impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "svboard-example-parity-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)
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

fn compare(case: Case) {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let scratch = Scratch::new();
    let mut design = ast::Design { modules: vec![], packages: vec![] };
    let mut preproc = preproc::Preproc::new();
    for file in &case.files {
        let path = root.join(file);
        let dir = path.parent().unwrap();
        preproc.add_include_dir(dir);
        let source = preproc.run(&std::fs::read_to_string(&path).unwrap(), dir);
        let mut parser = parser::Parser::new(lexer::tokenize(&source), file);
        let parsed = parser.parse_design();
        for module in parsed.modules {
            if !design.modules.iter().any(|m| m.name == module.name) {
                design.modules.push(module);
            }
        }
        design.packages.extend(parsed.packages);
    }
    let mut sim = Sim::new(design);
    sim.build(case.top);
    for warning in &sim.warnings {
        assert!(
            warning.contains("procedural delays are ignored")
                || warning.contains("X/Z literals are not represented")
                || warning.contains("inout ports do not have four-state"),
            "{}: unexpected warning: {}", case.top, warning
        );
        eprintln!("{}: {}", case.top, warning);
    }
    sim.reset();
    let mut bench = String::from("`timescale 1ns/1ps\nmodule parity_tb;\n");
    if case.clocked { bench.push_str("reg clk = 0;\n"); }
    for (name, width) in case.inputs {
        writeln!(bench, "reg [{}:0] {};", width - 1, name).unwrap();
    }
    for (name, width) in case.outputs {
        writeln!(bench, "wire [{}:0] {};", width - 1, name).unwrap();
    }
    write!(bench, "{} dut(", case.top).unwrap();
    let mut ports: Vec<String> = case.inputs.iter().chain(case.outputs).map(|(n, _)| format!(".{n}({n})")).collect();
    if case.clocked {
        let clock_port = if matches!(case.top, "counter" | "onehzclk" | "tlfsm") { "i_clk" } else { "clk" };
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
            sim.set_val(&Loc { sig: id, path: vec![], lo: 0, w: *width }, Val::from_i128(*value as i128, *width));
        }
        if case.clocked {
            bench.push_str("#5; clk = 1; #5;\n");
            sim.full_cycle();
        } else {
            bench.push_str("#1;\n");
        }
        for ((name, width), enabled) in case.outputs.iter().zip(observed) {
            if !enabled { continue; }
            writeln!(bench, "$display(\"TRACE {cycle} {name} %b\", {name});").unwrap();
            let id = sim.scopes[sim.top].signals[*name];
            let value = sim.read_loc(&Loc { sig: id, path: vec![], lo: 0, w: *width });
            expected.push(format!("TRACE {cycle} {name} {}", value.bits.iter().rev().map(|b| if *b { '1' } else { '0' }).collect::<String>()));
        }
        if case.clocked { bench.push_str("clk = 0; #5;\n"); }
    }
    bench.push_str("$finish; end\nendmodule\n");
    let testbench = scratch.0.join("bench.sv");
    let image = scratch.0.join("sim.vvp");
    std::fs::write(&testbench, bench).unwrap();
    let mut compile = Command::new("iverilog");
    compile.args(["-g2012", "-s", "parity_tb", "-o"]).arg(&image).arg(&testbench);
    for file in &case.files {
        let path = root.join(file);
        compile.arg("-I").arg(path.parent().unwrap()).arg(path);
    }
    let result = compile.output().expect("iverilog is required for example parity tests");
    assert!(result.status.success(), "{}: {}", case.top, String::from_utf8_lossy(&result.stderr));
    let result = Command::new("vvp").arg(&image).output().expect("vvp is required for example parity tests");
    assert!(result.status.success(), "{}: {}", case.top, String::from_utf8_lossy(&result.stderr));
    let actual = String::from_utf8(result.stdout).unwrap();
    let actual: Vec<_> = actual.lines().filter(|line| line.starts_with("TRACE ")).collect();
    assert_eq!(actual.len(), expected.len(), "{}: incomplete trace", case.top);
    for (actual, expected) in actual.iter().zip(&expected) {
        assert_eq!(*actual, expected, "{} mismatch", case.top);
    }
}

fn combinational(
    top: &'static str, file: &'static str,
    inputs: &'static [(&'static str, usize)], outputs: &'static [(&'static str, usize)],
    vectors: Vec<Vec<u64>>,
) {
    compare(Case { top, files: vec![file], inputs, outputs, clocked: false,
        vectors: vectors.into_iter().map(|v| (v, vec![true; outputs.len()])).collect() });
}

#[test]
#[ignore = "requires Icarus; currently fails because high impedance is not represented"]
fn high_impedance_bus_matches_reference() {
    combinational("resolved_bus", "tests/fixtures/resolved_bus.sv",
        &[("en_a",1),("val_a",1),("en_b",1),("val_b",1)],
        &[("bus_value",1)], vec![vec![0,0,0,0]]);
}

#[test]
#[ignore = "requires Icarus; currently fails because contention is not resolved to X"]
fn conflicting_bus_drivers_match_reference() {
    combinational("resolved_bus", "tests/fixtures/resolved_bus.sv",
        &[("en_a",1),("val_a",1),("en_b",1),("val_b",1)],
        &[("bus_value",1)], vec![vec![1,0,1,1]]);
}

#[test]
fn bundled_file_list_uses_mux16_compatible_child() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples/examples.f");
    let mut app = crate::App::blank();
    app.load_file(path.to_str().unwrap());
    assert!(app.loaded, "{}", app.status);
    assert_eq!(app.sim.scopes[app.sim.top].module, "mux16");
    assert_eq!(app.sim.scopes[app.sim.top].children.len(), 5);
    assert!(app.sim.warnings.iter().all(|w| w.contains("X/Z literals are not represented")),
        "{:?}", app.sim.warnings);
}

#[test]
#[ignore = "requires Icarus and vvp; run explicitly with cargo test example_parity -- --ignored"]
fn bundled_combinational_examples() {
    let pairs = (0..4).map(|v| vec![v & 1, (v >> 1) & 1]).collect::<Vec<_>>();
    combinational("half_adder", "examples/half_adder.v", &[("a",1),("b",1)], &[("s",1),("cout",1)], pairs);
    let triples = (0..8).map(|v| vec![v & 1, (v >> 1) & 1, (v >> 2) & 1]).collect();
    combinational("full_adder", "examples/full_adder.v", &[("a",1),("b",1),("c_in",1)], &[("sum",1),("c_out",1)], triples);
    let decoder = (0..8).map(|v| vec![v & 3, v >> 2]).collect();
    combinational("decoder2by4", "examples/2by4.v", &[("in",2),("en",1)], &[("y",4)], decoder);
    let mux = (0..64).map(|v| vec![v & 15, v >> 4]).collect();
    combinational("mux4", "examples/4by1.v", &[("in",4),("sel",2)], &[("y",1)], mux);
    let mux_t = (0..64).map(|v| vec![v&1,(v>>1)&1,(v>>2)&1,(v>>3)&1,v>>4]).collect();
    combinational("mux4_t", "examples/4by1.v", &[("a",1),("b",1),("c",1),("d",1),("sel",2)], &[("y",1)], mux_t);
    let names = &[("a",1),("b",1),("c",1),("d",1),("e",1),("f",1),("g",1),("h",1),("i",1),("j",1),("k",1),("l",1),("m",1),("n",1),("o",1),("p",1),("sel",4)];
    let mut mux16 = Vec::new();
    for sel in 0..16 {
        for bit in 0..16 {
            let mut values = (0..16).map(|i| u64::from(i == bit)).collect::<Vec<_>>();
            values.push(sel);
            mux16.push(values);
        }
    }
    combinational("mux16", "examples/16by1_hier.v", names, &[("y",1)], mux16);
}

#[test]
#[ignore = "requires Icarus and vvp; run explicitly with cargo test example_parity -- --ignored"]
fn bundled_counter_and_johnson_match_reference() {
    let mut vectors = vec![(vec![0,0,0,0], vec![true,true])];
    vectors.extend((0..270).map(|i| (vec![1,1, u64::from(i == 8), 249], vec![true,true])));
    compare(Case { top:"counter8", files:vec!["examples/python/counter.sv"], inputs:&[("nrst",1),("en",1),("load",1),("load_val",8)],
        outputs:&[("q",8),("wrap",1)], clocked:true, vectors });
    let mut vectors = vec![(vec![0], vec![true])];
    vectors.extend((0..24).map(|_| (vec![1], vec![true])));
    compare(Case { top:"Johnson", files:vec!["examples/Johnson.v"], inputs:&[("rst",1)], outputs:&[("outBus",4)], clocked:true, vectors });
}

#[test]
#[ignore = "requires Icarus and vvp; run explicitly with cargo test example_parity -- --ignored"]
fn bundled_alu_matches_reference() {
    let mut comb_vectors = Vec::new();
    for op in 0..8 {
        for a in [0,1,7,127,128,255] {
            for b in [0,1,3,7,128,255] {
                comb_vectors.push(vec![a,b,op]);
            }
        }
    }
    combinational("alu_core", "examples/python/alu.sv", &[("a",8),("b",8),("op",3)],
        &[("y",8),("zero",1)], comb_vectors);
    let mut vectors = vec![(vec![0,0,0,0], vec![true,true])];
    for op in 0..8 {
        for a in [0,1,7,127,128,255] {
            for b in [0,1,3,7,128,255] {
                vectors.push((vec![1,a,b,op], vec![true,true]));
            }
        }
    }
    compare(Case { top:"alu_top", files:vec!["examples/python/alu.sv"], inputs:&[("nrst",1),("a",8),("b",8),("op",3)],
        outputs:&[("result",8),("zero_q",1)], clocked:true, vectors });
}

#[test]
#[ignore = "requires Icarus and vvp; run explicitly with cargo test example_parity -- --ignored"]
fn bundled_fifo_matches_reference() {
    let mut vectors = vec![(vec![0,0,0,0], vec![false,true,true,true])];
    let mut count = 0;
    for (push, pop, data) in [
        (1,0,11), (1,0,22), (1,0,33), (1,0,44), (1,0,55),
        (0,1,0), (1,1,66), (0,1,0), (0,1,0), (0,1,0),
        (0,1,0), (1,0,77), (0,1,0),
    ] {
        let do_push = push != 0 && count < 4;
        let do_pop = pop != 0 && count > 0;
        count += i32::from(do_push) - i32::from(do_pop);
        vectors.push((vec![1,push,data,pop], vec![count > 0,true,true,true]));
    }
    compare(Case { top:"fifo4", files:vec!["examples/python/fifo.sv"],
        inputs:&[("nrst",1),("push",1),("din",8),("pop",1)],
        outputs:&[("dout",8),("full",1),("empty",1),("count",3)], clocked:true, vectors });
}

#[test]
#[ignore = "requires Icarus and vvp; run explicitly with cargo test example_parity -- --ignored"]
fn bundled_flip_flop_matches_reference() {
    let mut vectors = vec![(vec![0,0], vec![true,true])];
    vectors.extend((0..32).map(|i| (vec![1, (i ^ (i >> 1)) & 1], vec![true,true])));
    compare(Case { top:"DFlipFlop", files:vec!["examples/DFlipFlop.v"],
        inputs:&[("rst",1),("D",1)], outputs:&[("q",1),("qBar",1)], clocked:true, vectors });
}

#[test]
#[ignore = "requires Icarus and vvp; run explicitly with cargo test example_parity -- --ignored"]
fn bundled_ripple_matches_reference() {
    let mut vectors = vec![(vec![0], vec![true])];
    vectors.extend((0..24).map(|_| (vec![1], vec![true])));
    compare(Case { top:"RippleUp", files:vec!["examples/DFlipFlop.v", "examples/RippleUp.v"],
        inputs:&[("rst",1)], outputs:&[("outBus",4)], clocked:true, vectors });
}

#[test]
#[ignore = "requires Icarus and vvp; run explicitly with cargo test example_parity -- --ignored"]
fn bundled_board_blink_matches_reference() {
    let vectors = (0..32).map(|_| (vec![], vec![true])).collect();
    compare(Case { top:"main", files:vec!["examples/boards/microphase-a7-lite/main.v"],
        inputs:&[], outputs:&[("leds",2)], clocked:true, vectors });
}

#[test]
#[ignore = "requires Icarus and vvp; run explicitly with cargo test example_parity -- --ignored"]
fn bundled_programmable_counter_matches_reference() {
    let mut vectors = vec![(vec![0,0,0], vec![true,true])];
    vectors.extend((0..8).map(|i| (vec![1,u64::from(i == 4),0], vec![true,true])));
    compare(Case { top:"counter", files:vec!["examples/counter.v"],
        inputs:&[("i_rst_n",1),("i_restart",1),("i_setup",2)],
        outputs:&[("io_value",16),("o_match",1)], clocked:true, vectors });
}

#[test]
#[ignore = "requires Icarus and vvp; run explicitly with cargo test example_parity -- --ignored"]
fn bundled_clock_divider_matches_reference() {
    let mut vectors = vec![(vec![0], vec![true])];
    vectors.extend((0..30).map(|i| (vec![u64::from(i != 14)], vec![true])));
    compare(Case { top:"parity_clock_fixture",
        files:vec!["examples/cntclk.v", "examples/onehzclk.v", "tests/fixtures/parity_clock_fixture.sv"],
        inputs:&[("rst_n",1)], outputs:&[("divided",1)], clocked:true, vectors });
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
        .output().expect("iverilog is required for example parity tests");
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    let result = Command::new("vvp").arg(&image).output().expect("vvp is required");
    assert!(result.status.success(), "{}{}", String::from_utf8_lossy(&result.stdout), String::from_utf8_lossy(&result.stderr));
}

#[test]
#[ignore = "requires Icarus and vvp; run explicitly with cargo test example_parity -- --ignored"]
fn bundled_traffic_light_matches_reference() {
    let mut vectors = vec![(vec![0], vec![true])];
    vectors.extend((0..80).map(|_| (vec![1], vec![true])));
    compare(Case { top:"tlfsm", files:vec!["examples/cntclk.v", "examples/tlfsm.v"],
        inputs:&[("i_rst_n",1)], outputs:&[("o_state",3)], clocked:true,
        vectors });
}
