// an identifier may not begin with a digit: Icarus refuses this design at the
// instantiation ("Invalid module instantiation"), and svboard refuses it too,
// naming the identifier at its own span instead of accepting it in silence.
module sub(input a, output y);
  assign y = a;
endmodule
module top;
  wire x, y;
  sub 4bit (.a(x), .y(y));
  initial #0 $display("GAP digit %b", y);
endmodule
