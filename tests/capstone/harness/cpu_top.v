// Deterministic PicoRV32 memory + observation harness for the svboard
// parity capstone. Independently authored (2026); ISC-compatible patterns
// from the documented PicoRV32 valid/ready interface.
//
// The core configuration is fixture data, not RTL: every ENABLE_* below is a
// parameter of this harness so a fixture can ask for a different machine without
// touching the pinned picorv32.v.  Defaults keep the original configuration.
// PCPI, IRQ, trace and compressed ISA are all disabled by default; REGS_INIT_ZERO=1
// keeps the architectural register file deterministic for the two-state
// engine (Icarus X vs svboard zero-init) at the register file itself.
//
// Memory map (byte addresses):
//   0x0000_0000 .. 0x0000_0FFF  4 KiB RAM (program at word 0, data at 0x800)
//   0x4000_0000                 trace port: a store latches o_trace and
//                               pulses o_trace_stb for one cycle
//   0x8000_0000                 halt port:  a store sets o_done (sticky)
// Anything else: reads 0, writes dropped (still answered, never stalls).
//
// Every committed store (RAM or port) is registered onto the observation
// outputs for exactly one cycle after the commit edge: o_store pulses and
// o_waddr/o_wdata/o_wstrb carry the transaction.
//
// Written to iverilog strict Verilog-2001 rules so the same file can run
// under `-g2005` once the strict-Verilog tier opens.
//
// `timescale deliberately NOT declared here: the fixture testbench owns it.

// WAIT_CYCLES / WAIT_EVERY shape the memory's response latency so the bus
// handshake (valid held, ready arriving late) is exercised reproducibly:
// every WAIT_EVERY-th bus transaction (counted from reset) is held for
// WAIT_CYCLES extra cycles before mem_ready rises.  WAIT_CYCLES=0 (the
// default) is the original one-cycle memory, so the existing fixture is
// unaffected.  The pattern depends only on the transaction count, never on
// wall-clock time, so both engines see exactly the same schedule.
// ---------------------------------------------------------------------------
// A PCPI device on the *harness* side of the co-processor interface.  This
// module is ours, not the pinned core's, which is what turns the fixture into an
// SoC-integration test rather than a configuration toggle: the core issues an
// instruction it does not implement (custom-2, opcode 0b0001100, which no
// published ISA assigns), holds pcpi_valid up while the device works, stalls on
// pcpi_wait, and takes the result back through pcpi_rd/pcpi_wr with pcpi_ready.
//
// The operation set below is defined by this file and by nothing else - there is
// no specification to check it against, which is why the fixture that uses it
// declares its architectural layer not applicable.  The operations are chosen so
// the program can work out the expected value with ordinary RV32I instructions
// and branch on it, so a device or handshake bug shows up as a wrong committed
// marker rather than as a quiet mismatch:
//
//   funct7 = insn[31:25]
//     1  rd := rs1 ^ rs2
//     2  rd := rs1 + rs2
//     3  rd := rs1 with its four bytes in reverse order
//     4  rd := rs1 unchanged
//     0 / anything else: no write-back at all - pcpi_ready without pcpi_wr, so rd
//        keeps whatever it held before the instruction.
//
// Every path has to finish.  The core's pcpi timeout machinery is only live when
// CATCH_ILLINSN is set and this harness keeps that clear, so a device that held
// pcpi_valid off would simply hang the run.
//
// The device answers ONLY custom-2.  That is not a detail: the core's own
// multiply/divide units are themselves PCPI devices, and `instr_trap` (the signal
// that raises the external pcpi_valid) is defined as "not one of the instructions
// the core lists as recognised" - a list that does not include instr_mul*/instr_div*.
// So with ENABLE_PCPI on, pcpi_valid is asserted for a multiply as well, and the
// core's write-back mux is priority-ordered:
//
//     case (1'b1)
//       ENABLE_PCPI && pcpi_ready:        int_wr  = pcpi_wr;  int_rd  = pcpi_rd;
//       (ENABLE_MUL || ENABLE_FAST_MUL) && pcpi_mul_ready: ...
//
// A device that answers everything therefore steals the multiply's result.  That is
// not hypothetical - the first version of this module did exactly that, and a fixture
// with the device merely attached and never used by the program stored 0 where the
// ISS expected 1 for `mulhu x4, x8, x8` (x8 = 0x10000, high half = 1), then walked off
// the end of the program into a data word and hung.  Opcode-decoding silence for
// anything else is what makes an external device safe to attach at all: see the
// cpu_rv32m_pcpi fixture, which turns the device on alongside ENABLE_MUL/ENABLE_DIV
// and still matches the architectural oracle.
module picorv32_pcpi_demo #(
    parameter DELAY_CYCLES = 0,
    // 0 makes the device say nothing at all: no wait, no ready, no write.  That is the
    // interesting unresponsive shape, and the core's watchdog is specific about it -
    // `pcpi_timeout_counter` only counts while `pcpi_valid && !pcpi_int_wait`, so a
    // device that says "I am still working" (pcpi_wait high) is tolerated indefinitely,
    // while one that says nothing at all is cut off after 15 cycles by pcpi_timeout,
    // which - with CATCH_ILLINSN set - sends the core into its trap state.  See
    // cpu_pcpi_silent against cpu_pcpi_slow: same program, one says nothing, the other
    // takes 100 cycles to answer, and only the silent one dies.
    parameter RESPOND      = 1
)(
    input             clk,
    input             rst,
    input             pcpi_valid,
    input      [31:0] pcpi_insn,
    input      [31:0] pcpi_rs1,
    input      [31:0] pcpi_rs2,
    output reg        pcpi_wr,
    output reg [31:0] pcpi_rd,
    output reg        pcpi_wait,
    output reg        pcpi_ready
);
    reg        busy;
    reg        answered;   // the core holds pcpi_valid for a cycle after it has taken
                          // the answer, so a bare `!busy && pcpi_valid` restarts the
                          // same transaction - which the first run of this fixture
                          // showed, as a second pcpi_wr pulse for one instruction
    reg [31:0] cnt;
    reg [31:0] insn_q, a_q, b_q;

    always @(posedge clk) begin
        pcpi_wr    <= 1'b0;
        pcpi_ready <= 1'b0;
        if (rst) begin
            busy       <= 1'b0;
            answered   <= 1'b0;
            cnt        <= 32'd0;
            insn_q     <= 32'd0;
            a_q        <= 32'd0;
            b_q        <= 32'd0;
            pcpi_wr    <= 1'b0;
            pcpi_rd    <= 32'd0;
            pcpi_wait  <= 1'b0;
            pcpi_ready <= 1'b0;
        end else if (RESPOND != 0 && !busy && pcpi_valid && !answered
                     && (pcpi_insn[6:0] == 7'b0001100)) begin
            // custom-2 only: everything else, including the core's own multiply and
            // divide (which raise pcpi_valid too - see the note above), is left for
            // the units inside the core to answer.
            // Latch the transaction: the core may move on from the operand
            // registers while the device is still working on this one.
            busy      <= 1'b1;
            cnt       <= DELAY_CYCLES[31:0];
            insn_q    <= pcpi_insn;
            a_q       <= pcpi_rs1;
            b_q       <= pcpi_rs2;
            pcpi_wait <= 1'b1;
        end else if (busy) begin
            if (cnt != 32'd0) begin
                cnt       <= cnt - 32'd1;
                pcpi_wait <= 1'b1;
            end else begin
                busy       <= 1'b0;
                answered   <= 1'b1;
                pcpi_wait  <= 1'b0;
                pcpi_ready <= 1'b1;
                case (insn_q[31:25])
                    7'd1:    begin pcpi_wr <= 1'b1; pcpi_rd <= a_q ^ b_q; end
                    7'd2:    begin pcpi_wr <= 1'b1; pcpi_rd <= a_q + b_q; end
                    7'd3:    begin pcpi_wr <= 1'b1; pcpi_rd <= { a_q[7:0], a_q[15:8],
                                                                 a_q[23:16], a_q[31:24] }; end
                    7'd4:    begin pcpi_wr <= 1'b1; pcpi_rd <= a_q; end
                    default: begin pcpi_wr <= 1'b0; pcpi_rd <= 32'd0; end
                endcase
            end
        end else begin
            pcpi_wait <= 1'b0;
            if (!pcpi_valid)
                answered <= 1'b0;   // request over: accept the next one
        end
    end
endmodule

module picorv32_ez_top #(
    parameter WAIT_CYCLES = 0,
    parameter WAIT_EVERY  = 1,
    // The core's own configuration is part of the fixture, not of the harness,
    // so both engines build the same machine.  The defaults keep the baseline
    // exactly as it was: with no multiply or divide unit, RV32M encodings reach
    // the illegal-instruction path.  A fixture that wants RV32M turns these on,
    // which pulls the core's PCPI units in (WITH_PCPI is derived inside the core
    // from these very parameters) and adds multi-cycle PCPI handshakes to the
    // timing picture.
    parameter ENABLE_COUNTERS = 0,
    parameter ENABLE_COUNTERS64 = 0,
    parameter ENABLE_MUL      = 0,
    parameter ENABLE_FAST_MUL = 0,
    parameter ENABLE_DIV      = 0,

    // Interrupts.  Also fixture data.  PicoRV32's interrupt interface is *not* the
    // RISC-V machine-mode CSR interface: there is no mstatus.MIE, no mie/mip, no
    // mtvec/mepc/mcause and no mret anywhere in the pinned RTL.  Instead the core
    // has custom-0 instructions - maskirq, waitirq, retirq, getq, setq, timer - an
    // interrupt vector parameter (PROGADDR_IRQ), an unmasked-pending state machine
    // that stalls instruction launch, and queue registers appended to the register
    // file (regfile_size grows by 4*ENABLE_IRQ*ENABLE_IRQ_QREGS).  MASKED_IRQ /
    // LATCHED_IRQ shape how the request inputs behave: with LATCHED_IRQ=0 a request
    // is level-sensitive, so a fixture has to hold it up until the core takes it.
    // The external co-processor interface, plus how long the harness device holds
    // the core off before answering.  Both are fixture data.
    parameter ENABLE_PCPI    = 0,
    parameter PCPI_DELAY     = 0,
    parameter PCPI_RESPOND   = 1,

    parameter ENABLE_IRQ       = 0,
    parameter ENABLE_IRQ_QREGS = 0,
    parameter ENABLE_IRQ_TIMER = 0,
    parameter [31:0] PROGADDR_IRQ = 32'h0000_0010,
    parameter [31:0] MASKED_IRQ   = 32'h0000_0000,
    parameter [31:0] LATCHED_IRQ  = 32'h0000_0000,

    // Compressed (16-bit) instructions.  Off by default, so every existing
    // fixture runs exactly as it always did.  Enabling it is the largest
    // configuration change available without touching the RTL: it does not just
    // add decodes, it changes what an instruction boundary *is*, and the core has
    // machinery purely for that - the `extension` register, `mem_rdata_latched`,
    // the `is_cpress_q` latch, and the two half-word instruction paths.
    parameter COMPRESSED_ISA  = 0,

    // Whether the core catches instructions it does not implement.  Its response is not
    // the architectural one: there is no mtvec, mepc or mcause anywhere in this core.  On
    // a catch it enters cpu_state_trap and raises its `trap` output until reset - it does
    // not vector anywhere.  cpu_catch_illegal turns this on and cpu_no_catch_illegal
    // turns it off with the same program, so the difference shows up in the commit
    // stream rather than only in a waveform.  The sibling parameter CATCH_MISALIGN stays
    // 0 in every fixture: misaligned behaviour is implementation-defined, and this core
    // catching it is a real difference rather than a simulator quirk (see
    // tests/capstone/README.md).
    parameter CATCH_ILLINSN   = 0
) (
    input         clk,
    input         rst,          // active-high synchronous reset to the core
    input  [31:0] irq_i,        // interrupt request levels.  A port rather than a
                                // tied constant, because a fixture has to be able to
                                // raise a request - and declared in every fixture's
                                // `inputs`, so both engines drive it identically: an
                                // undriven input is a difference waiting to happen.
    output reg        o_store,      // 1-cycle pulse: a store committed
    output reg [31:0] o_waddr,
    output reg [31:0] o_wdata,
    output reg [ 3:0] o_wstrb,
    output reg [31:0] o_trace,      // last value written to the trace port
    output reg        o_trace_stb,  // 1-cycle pulse on a trace-port store
    output reg        o_done,       // sticky after a halt-port store
    output            o_trap        // low in every fixture except
                                    // cpu_catch_illegal, which ends its run by trapping
                                    // rather than by the halt port
);
    localparam WORDS = 1024;            // 4 KiB RAM
    localparam [31:0] PORT_TRACE = 32'h4000_0000;
    localparam [31:0] PORT_HALT  = 32'h8000_0000;

    reg [31:0] mem [0:WORDS-1];

    wire        mem_valid;
    wire        mem_instr;
    reg         mem_ready;
    wire [31:0] mem_addr;
    wire [31:0] mem_wdata;
    wire [ 3:0] mem_wstrb;
    reg  [31:0] mem_rdata;

    wire        pcpi_valid;
    wire [31:0] pcpi_insn;
    wire [31:0] pcpi_rs1;
    wire [31:0] pcpi_rs2;
    wire        pcpi_wr;
    wire [31:0] pcpi_rd;
    wire        pcpi_wait;
    wire        pcpi_ready;
    wire [31:0] eoi;
    wire        trace_valid;
    wire [35:0] trace_data;

    // Unused core outputs are tied to named wires; never left dangling.  The pcpi
    // wires are no longer dead once the device above is attached.
    wire _unused_ok = &{1'b0, eoi, trace_valid, trace_data, 1'b0};

    picorv32_pcpi_demo #(
        .DELAY_CYCLES(PCPI_DELAY),
              .RESPOND(PCPI_RESPOND)
    ) pcpi_device (
        .clk       (clk),
        .rst       (rst),
        .pcpi_valid(pcpi_valid),
        .pcpi_insn (pcpi_insn),
        .pcpi_rs1  (pcpi_rs1),
        .pcpi_rs2  (pcpi_rs2),
        .pcpi_wr   (pcpi_wr),
        .pcpi_rd   (pcpi_rd),
        .pcpi_wait (pcpi_wait),
        .pcpi_ready(pcpi_ready)
    );

    wire resetn = ~rst;

    picorv32 #(
        .ENABLE_COUNTERS     (ENABLE_COUNTERS),
        .ENABLE_COUNTERS64   (ENABLE_COUNTERS64),
        .ENABLE_REGS_16_31   (1),
        .ENABLE_REGS_DUALPORT(1),
        .LATCHED_MEM_RDATA   (0),
        .TWO_STAGE_SHIFT     (1),
        .BARREL_SHIFTER      (0),
        .TWO_CYCLE_COMPARE   (0),
        .TWO_CYCLE_ALU       (0),
        .COMPRESSED_ISA(COMPRESSED_ISA),   // was hardcoded 0; now fixture data
        .CATCH_MISALIGN      (0),
        .CATCH_ILLINSN       (CATCH_ILLINSN),
        .ENABLE_PCPI         (ENABLE_PCPI),
        .ENABLE_MUL          (ENABLE_MUL),
        .ENABLE_FAST_MUL     (ENABLE_FAST_MUL),
        .ENABLE_DIV          (ENABLE_DIV),
        .ENABLE_IRQ          (ENABLE_IRQ),
        .ENABLE_IRQ_QREGS    (ENABLE_IRQ_QREGS),
        .ENABLE_IRQ_TIMER    (ENABLE_IRQ_TIMER),
        .ENABLE_TRACE        (0),
        .REGS_INIT_ZERO      (1),
        .MASKED_IRQ          (MASKED_IRQ),
        .LATCHED_IRQ         (LATCHED_IRQ),
        .PROGADDR_RESET      (32'h0000_0000),
        .PROGADDR_IRQ        (PROGADDR_IRQ),
        .STACKADDR           (32'h0000_0400)
    ) core (
        .clk        (clk),
        .resetn     (resetn),
        .trap       (o_trap),
        .mem_valid  (mem_valid),
        .mem_instr  (mem_instr),
        .mem_ready  (mem_ready),
        .mem_addr   (mem_addr),
        .mem_wdata  (mem_wdata),
        .mem_wstrb  (mem_wstrb),
        .mem_rdata  (mem_rdata),
        .mem_la_read(), .mem_la_write(), .mem_la_addr(),
        .mem_la_wdata(), .mem_la_wstrb(),
        .pcpi_valid (pcpi_valid), .pcpi_insn (pcpi_insn),
        .pcpi_rs1   (pcpi_rs1),   .pcpi_rs2  (pcpi_rs2),
        .pcpi_wr    (pcpi_wr),    .pcpi_rd   (pcpi_rd),
        .pcpi_wait  (pcpi_wait),  .pcpi_ready(pcpi_ready),
        .irq        (irq_i),
        .eoi        (eoi),
        .trace_valid(trace_valid),
        .trace_data (trace_data)
    );

    integer k;
    initial begin : init_mem
        for (k = 0; k < WORDS; k = k + 1)
            mem[k] = 32'h0000_0000;
        // Program image, generated by mkfirmware.py (identical text for
        // both engines; no $readmemh).
        `include "cpu_firmware.svh"
    end

    reg     stalled;        // a request has been claimed and is being held
    integer wait_cnt;       // remaining wait cycles for the claimed request
    integer txn_no;         // requests claimed since reset (the wait pattern)

    initial begin
        stalled  = 1'b0;
        wait_cnt = 0;
        txn_no   = 0;
        mem_ready = 1'b0;
        mem_rdata = 32'h0000_0000;
        o_store = 1'b0;
        o_waddr = 32'h0;
        o_wdata = 32'h0;
        o_wstrb = 4'b0;
        o_trace = 32'h0;
        o_trace_stb = 1'b0;
        o_done = 1'b0;
    end

    // RAM and ports, completing a request in the cycle mem_ready rises.  The
    // documented valid/ready handshake is the only timing contract: the core
    // holds addr/wdata/wstrb/valid stable until ready, so the payload may be
    // sampled whenever the response is produced, including after a wait.
    task do_respond;
        begin
            if (mem_addr >= PORT_HALT) begin
                if (mem_wstrb != 4'b0) o_done <= 1'b1;
                mem_rdata <= 32'h0000_0000;
                mem_ready <= 1'b1;
            end else if (mem_addr >= PORT_TRACE && mem_addr < (PORT_TRACE + WORDS*4)) begin
                if (mem_wstrb != 4'b0) begin
                    o_trace <= mem_wdata;
                    o_trace_stb <= 1'b1;
                end
                mem_rdata <= 32'h0000_0000;
                mem_ready <= 1'b1;
            end else if (mem_addr < WORDS*4) begin
                if (mem_wstrb[0]) mem[mem_addr >> 2][ 7: 0] <= mem_wdata[ 7: 0];
                if (mem_wstrb[1]) mem[mem_addr >> 2][15: 8] <= mem_wdata[15: 8];
                if (mem_wstrb[2]) mem[mem_addr >> 2][23:16] <= mem_wdata[23:16];
                if (mem_wstrb[3]) mem[mem_addr >> 2][31:24] <= mem_wdata[31:24];
                mem_rdata <= mem[mem_addr >> 2];
                mem_ready <= 1'b1;
            end else begin
                mem_rdata <= 32'h0000_0000;
                mem_ready <= 1'b1;
            end
            if (mem_wstrb != 4'b0) begin
                o_store  <= 1'b1;
                o_waddr  <= mem_addr;
                o_wdata  <= mem_wdata;
                o_wstrb  <= mem_wstrb;
            end
        end
    endtask

    // Which requests are delayed is a function of the request number only, so
    // the schedule is identical in both engines and reproducible from the
    // parameters.  A delayed request is claimed on its first cycle and
    // answered WAIT_CYCLES cycles later; a non-delayed one is answered in the
    // cycle after it appears, exactly as before.
    wire [31:0] next_wait =
        ((WAIT_CYCLES > 0) && (WAIT_EVERY > 0) && ((txn_no % WAIT_EVERY) == 0))
            ? WAIT_CYCLES[31:0] : 32'd0;

    always @(posedge clk) begin
        o_store <= 1'b0;
        o_trace_stb <= 1'b0;
        mem_ready <= 1'b0;
        if (mem_valid && !mem_ready) begin
            if (!stalled) begin
                stalled  <= 1'b1;
                txn_no   <= txn_no + 1;
                wait_cnt <= next_wait[31:0];
                if (next_wait == 32'd0) begin
                    stalled <= 1'b0;
                    do_respond;
                end
            end else if (wait_cnt <= 1) begin
                stalled <= 1'b0;
                do_respond;
            end else begin
                wait_cnt <= wait_cnt - 1;
            end
        end
    end

endmodule
