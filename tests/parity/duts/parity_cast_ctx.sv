// Known-deviation fixture (expected_fail): the context a `$signed()` /
// `$unsigned()` cast gives its argument.  svboard evaluates the argument
// self-determined and re-interprets the finished bits (IEEE 1364-2005
// 11.4.10); Icarus also lets a signedness context reach the operators inside
// the argument in some shapes, which changes the intermediate size and the
// extension of the operands.  Every expected value below is Icarus's.
module parity_cast_ctx(
  input [3:0] u, v,
  input one,
  output [7:0] a, b, c, d, e, f, g, h, i, j
);
  assign a = ($signed(u * v));                       // svboard: 0x0d, Icarus: 0xfd
  assign b = ($signed(u) * v);                       // agree
  assign c = ($unsigned($signed(u) * $signed(v)));   // agree
  assign d = ($unsigned((-one) * u));                // agree
  assign e = ($signed((-one) * u));                  // agree
  assign f = ($signed(u + v));                       // agree
  assign g = ($signed({1'b1, u}) >> 1);              // agree
  assign h = ($unsigned(u * v));                     // agree
  assign i = ($signed(u * u));                       // agree
  assign j = ($signed(-u) * 4'h1);                   // agree
endmodule
