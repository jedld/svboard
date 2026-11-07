// Known-deviation fixture (expected_fail): how a mixed-type binary operator's
// unsigned context reaches a unary minus whose operand is a `$signed()` cast.
// svboard converts the finished operand value (`-$signed(1'b1)` = +1), while
// Icarus lets the unsigned context propagate through the unary minus into the
// cast, so the value it subtracts is -1.  Every expected value below is
// Icarus 12.0's, and the shapes that do NOT need this extra rule (the cast at
// the top of a right-hand side, `$signed(1'b1)` on its own, same-type
// subtractions) are included so the boundary of the deviation is pinned too.
module parity_signed_unary(
  output [15:0] q1, q2, q3, q4, q5, q6
);
  assign q1 = ((16'ha661 | 2'b01) - (-$signed(1'b1)));  // Icarus a662, svboard a660
  assign q2 = (-$signed(1'b1));                          // agree: 0001
  assign q3 = ((16'ha661 | 2'b01) - $signed(1'b1));      // agree: a660
  assign q4 = ((16'ha661 | 2'b11) - (-$signed(1'b1)));   // Icarus a664, svboard a662
  assign q5 = ((16'ha661 | 2'b10) + (-$signed(1'b1)));   // Icarus a662, svboard a664
  assign q6 = (16'h000f - (-$signed(1'b1)));             // Icarus 0010, svboard 000e
endmodule
