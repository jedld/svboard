// Minimized regressions for three assignment-semantics defects found while
// running the pinned-core capstone.  Every construct here is Verilog-2001
// strict-safe, authored from the LRM rules rather than copied from any design:
//
//   (1) an lvalue concatenation scatters one right-hand side across several
//       bit ranges, in a scrambled order, combinationally and non-blocking;
//   (2) a signed source assigned to an unsigned destination must extend by the
//       *source* sign (IEEE 1364-2005 10.1 self-determined assignment), and
//       an unsigned source assigned to a signed destination must zero-extend;
//   (3) a multi-bit value used as a boolean condition (here a ternary
//       predicate) is true when any bit is set, not when bit 0 is set, and a
//       combinational read of an unpacked-array element must observe the value
//       a clocked process wrote to that element;
//   (4) when the scattered source is *signed*, it must be sign-extended to the
//       width of the concatenation.  The permutation below mirrors what a
//       RISC-V soft core does with a jump immediate (the pinned capstone core
//       uses exactly this shape), where the source is a 21-bit signed value
//       scattered across all 32 bits of a register.
module parity_lvalue(clk, rst, idx, imm, we, widx, wval, insn, neg, scat,
                     scat_q, sgn, sgn_u, sel, mem_q, jtype, jtype_q, btype,
                     jtarget);
  input        clk;
  input        rst;
  input  [1:0] idx;
  input  [3:0] imm;
  input        we;
  input  [1:0] widx;
  input  [3:0] wval;
  input  [31:0] insn;
  input         neg;
  output [11:0] scat;
  output [11:0] scat_q;
  output [31:0] sgn;
  output [31:0] sgn_u;
  output [3:0]  sel;
  output [3:0]  mem_q;
  output [31:0] jtype;
  output [31:0] jtype_q;
  output [31:0] btype;
  output [31:0] jtarget;

  reg [11:0] scat;
  reg [11:0] scat_q;
  reg [3:0]  mem_q;
  reg [3:0]  mem [0:3];
  reg [31:0] dj;
  reg [31:0] dj_q;
  reg [31:0] db;

  // (1) combinational lvalue concatenation: 12 LHS pieces bits, 9 RHS bits, so
  // the source is zero-extended to the concatenation size and then scattered
  // MSB-first: scat[7:4] takes the top four bits, scat[2:0] the next three,
  // scat[11:8] the next four and scat[3] the last one.  Every bit of scat is
  // covered exactly once, so the result is fully defined.
  always @* begin
    { scat[7:4], scat[2:0], scat[11:8], scat[3] } = { imm, 1'b1, ~imm };
  end

  // (1') the same scatter performed non-blocking on a rising edge.
  always @(posedge clk) begin
    if (rst) begin
      scat_q <= 12'h000;
      dj_q   <= 32'h0000_0000;
      db     <= 32'h0000_0000;
      mem_q  <= 4'h0;
      mem[0] <= 4'h1;
      mem[1] <= 4'h2;
      mem[2] <= 4'h3;
      mem[3] <= 4'h4;
    end else begin
      { scat_q[2:0], scat_q[11:8], scat_q[7:4], scat_q[3] } <= { wval, imm };
      // (4') the same scatter non-blocking, with a signed 21-bit source: the
      // sign must reach every one of the 32 target bits.
      { dj_q[31:20], dj_q[10:1], dj_q[11], dj_q[19:12], dj_q[0] }
          <= $signed({ insn[31:12], 1'b0 });
      { db[31:11], db[4], db[9:8], db[10], db[6],
        db[7], db[3:1], db[5], db[0] } <= $signed({ insn[12:2], 1'b0 });
      if (we) begin
        mem[widx] <= wval;
      end
      mem_q <= mem[idx];
    end
  end

  // (2) sign handling follows the source, not the destination.
  wire signed [3:0] s4;
  assign s4    = $signed(imm);
  assign sgn   = s4;        // signed source, unsigned destination: sign extends
  assign sgn_u = { 28'h0, imm }; // unsigned source: zero extends

  // (3) a multi-bit predicate and a combinational read of an array element.
  assign sel = idx ? mem[idx] : 4'hE;

  // (4) the same scatter combinationally, from a signed source.  For a
  // backward jump the source is negative, and zero-filling the eleven bits
  // above the 21-bit field turns a small negative offset into a large positive
  // one - which is how a pinned-core run ended up executing garbage.
  always @* begin
    { dj[31:20], dj[10:1], dj[11], dj[19:12], dj[0] } = $signed({ insn[31:12], 1'b0 });
  end

  assign jtype   = dj;
  assign jtype_q = dj_q;
  assign btype   = db;
  assign jtarget = 32'h0000_03ac + dj;

endmodule
