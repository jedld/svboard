// Pins the context a `$signed()` / `$unsigned()` cast gives its argument:
// IEEE 1364-2005 11.4.10 evaluates the argument self-determined and then
// re-labels the finished bits, so the enclosing assignment width must not leak
// into the cast.  Getting that right exposed two further rules that svboard had
// wrong: a product has the operation width (never the sum of the operand
// widths), and a context-determined unary operand is evaluated at its
// enclosing operator's size, not truncated to its own.  Getting them wrong
// together is what looked like "Icarus propagates a cast's type downward".
// Every expected value below is Icarus 12.0's.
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
