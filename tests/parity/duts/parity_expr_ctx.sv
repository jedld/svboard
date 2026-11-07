// Differential parity fixture: expression context, signedness and shift rules.
//
// This is the minimized regression for a family of engine defects found by the
// seeded random differential harness (`--parity --random`):
//
//   * `>>` is a logic shift (it fills zero even for a signed left operand) and
//     `>>>` is the arithmetic form; the fill follows the type of the shifted
//     value, and a left shift always fills zero;
//   * a shift takes the *size of its left operand* - the shift count never
//     widens the result, and the count is self-determined and unsigned, so a
//     negative `$signed` count shifts by its unsigned value;
//   * operands of a context-determined operator are converted to that
//     operator's combined type, and the conversion reaches *into* the operand:
//     `(s4 >> k) + 1'b0` shifts logically because the `+` makes the operand
//     unsigned, while the same shift assigned on its own keeps its signed type;
//   * relational and equality operands share a size as well as a type, so a
//     narrow subtraction inside a comparison is widened by its partner operand;
//   * unary `~`, `+` and `-` are context-determined: the operand takes the
//     context width, extended by its own signedness;
//   * a logical operator yields a 1-bit *unsigned* result;
//   * an lvalue concatenation establishes the size context of its right-hand
//     side.
//
// The expected values are whatever Icarus Verilog produces; the point of the
// fixture is that svboard produces the same thing.
module parity_expr_ctx(
    clk, rst, en, one, sel, u4, k4, k8, sel2,
    y_shl, y_sha, y_shw, y_shamt, y_nest,
    y_conv, y_cnv2, y_keep, y_sgn,
    y_cmpsz, y_cmpty, y_uctx, y_uneg, y_lg, y_land, y_not, y_negs,
    y_negsh, y_notadd, y_notsh, y_negmul, y_cmpiso, y_cmpsh, y_tern, y_tern2,
    scat, q_reg
);
  input clk, rst, en, one;
  input sel;
  input [3:0] u4, k4;
  input [7:0] k8;
  input [1:0] sel2;

  output [7:0] y_shl, y_sha, y_shw, y_shamt, y_nest;
  output [7:0] y_conv, y_cnv2, y_keep, y_sgn;
  output [7:0] y_cmpsz, y_cmpty, y_uctx, y_uneg, y_lg;
  output [7:0] y_not, y_negs;
  output [7:0] y_land;
  output [7:0] y_negmul;
  output [7:0] y_cmpiso, y_cmpsh;
  output [7:0] y_tern, y_tern2;
  output [7:0] y_negsh, y_notadd, y_notsh;
  output reg [3:0] scat;
  output reg [7:0] q_reg;

  wire signed [3:0] s4 = $signed(u4);
  wire [4:0] w5 = { 1'b0, k4 };
  reg [3:0] memr [0:1];

  // --- shift shape: fill, width, and the treatment of the count ------------
  assign y_shl = (s4 >> k4);                // `>>` never sign-fills
  assign y_sha = (s4 >>> k4);               // `>>>` sign-fills a signed value
  assign y_shw = (s4 >>> k8);               // an 8-bit count does not widen it
  assign y_shamt = (u4 >>> $signed(sel2));  // a negative count is unsigned
  // A shift used as a shift amount keeps its own width: the inner `>>>` yields
  // 2 bits, and widening it would sign-extend into a huge shift count.
  assign y_nest = (s4 >>> ($signed(sel2) >>> $unsigned(k4)));

  // --- type context: the same shift, converted and unconverted -------------
  assign y_conv = ((s4 >> k4) + 1'b0);      // unsigned context: zero-extended
  assign y_cnv2 = ((s4 >>> k4) | 1'b0);     // converted `>>>` becomes logical
  assign y_keep = (s4 >> k4);               // unconverted: signed left operand
  assign y_sgn = (($signed(u4) - 4'h1) + 1'b0);

  // --- comparison operands share size and type ----------------------------
  assign y_cmpsz = ((4'h1 - u4) == w5);     // subtraction takes the 5-bit width
  assign y_cmpty = ($signed(u4) > sel);     // mixed types: unsigned comparison

  // --- context-determined unary operators ---------------------------------
  assign y_uctx = (~u4);
  assign y_uneg = (-u4);
  // `~` and unary `-` keep the type of their operand, so applied to a signed
  // value they fill a wider destination with the sign bit.
  assign y_not = (~s4);
  assign y_negs = (-s4);
  // The type a unary operator returns is its operand's type, and that type is
  // what the *next* operator sees: `(-u4) >>> k4` is a logic shift because the
  // negated unsigned value is still unsigned, and `(~s4) + $signed(4'h1)` is a
  // signed addition because `~` of a signed value stays signed.
  assign y_negsh = ((-u4) >>> k4);
  assign y_notadd = ((~s4) + $signed(4'h1));
  assign y_notsh = ((~s4) >>> k4);

  // --- logical operators produce a 1-bit unsigned result ------------------
  assign y_lg = (sel || u4);
  assign y_land = (sel && u4);
  // A 1-bit unary minus inside a wider expression: the context reaches the
  // unary operator, and the multiplication then happens at the wider size.
  assign y_negmul = ((-one) * memr[sel]);
  // A comparison inside an unsigned operator contributes a converted value,
  // not a re-typed comparison: the operands of `>=` keep their own signedness.
  assign y_cmpiso = ((u4 - $unsigned(4'h9)) & ($signed(one) >= $signed(u4)));
  assign y_cmpsh = (8'h10 >> ($signed(k4) > $signed(u4)));
  // Ternary branches share a size, so a shift in one branch is taken at the
  // width the branches agree on even under a self-determined cast.
  assign y_tern = ($signed(((k8 && en) ? ($signed(4'h7) & sel2) : (one << sel2))));
  assign y_tern2 = ($signed((sel ? (u4 >>> sel2) : (one << sel2))));

  always @(posedge clk) begin
    if (rst) begin
      scat <= 4'h0;
      memr[0] <= 4'h3; memr[1] <= 4'hC;
      q_reg <= 8'h0;
    end else begin
      // The concatenation sizes the right-hand side: the negation happens at
      // 4 bits, not at the single bit of the logical operator's result.
      { scat[1:0], scat[3:2] } <= (-(en || one));
      q_reg <= (u4 << k4);
    end
  end
endmodule
