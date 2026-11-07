// How a mixed-type binary operator converts an operand of the form
// `-$signed(x)`.  The operator's combined type reaches through the
// context-determined unary minus into the cast's *result* (so Icarus subtracts
// -1), but a cast never transmits a type into its own argument.  q2 and q3 pin
// the boundary: with no enclosing operator type — a lone cast, or a signed
// operand without the unary — the cast keeps its own signedness.  Every
// expected value below is Icarus 12.0's.
module parity_signed_unary(
  output [15:0] q1, q2, q3, q4, q5, q6, q7
);
  assign q1 = ((16'ha661 | 2'b01) - (-$signed(1'b1)));  // Icarus a662, svboard a660
  assign q2 = (-$signed(1'b1));                          // agree: 0001
  assign q3 = ((16'ha661 | 2'b01) - $signed(1'b1));      // agree: a660
  assign q4 = ((16'ha661 | 2'b11) - (-$signed(1'b1)));   // Icarus a664, svboard a662
  assign q5 = ((16'ha661 | 2'b10) + (-$signed(1'b1)));   // Icarus a662, svboard a664
  assign q6 = (16'h000f - (-$signed(1'b1)));             // Icarus 0010, svboard 000e
  // ... and the other half: the outer cast does not push its type down into a
  // nested cast, so the inner $unsigned keeps a logic shift.
  assign q7 = ($signed($unsigned(4'h8) >>> 4'h1));       // Icarus 0004 (not fffc)
endmodule
