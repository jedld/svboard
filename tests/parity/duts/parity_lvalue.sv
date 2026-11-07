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
//       a clocked process wrote to that element.
module parity_lvalue(clk, rst, idx, imm, we, widx, wval, scat, scat_q, sgn,
                     sgn_u, sel, mem_q);
  input        clk;
  input        rst;
  input  [1:0] idx;
  input  [3:0] imm;
  input        we;
  input  [1:0] widx;
  input  [3:0] wval;
  output [11:0] scat;
  output [11:0] scat_q;
  output [31:0] sgn;
  output [31:0] sgn_u;
  output [3:0]  sel;
  output [3:0]  mem_q;

  reg [11:0] scat;
  reg [11:0] scat_q;
  reg [3:0]  mem_q;
  reg [3:0]  mem [0:3];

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
      mem_q  <= 4'h0;
      mem[0] <= 4'h1;
      mem[1] <= 4'h2;
      mem[2] <= 4'h3;
      mem[3] <= 4'h4;
    end else begin
      { scat_q[2:0], scat_q[11:8], scat_q[7:4], scat_q[3] } <= { wval, imm };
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
endmodule
