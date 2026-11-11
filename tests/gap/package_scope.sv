// A constant defined in a package, referenced through the scope operator.
// The driver is a continuous assignment: written as `always @(*)` with nothing but a constant
// on the right, Icarus reported "found no sensitivities so it will never trigger" and answered
// `xx` — an answer about its own sensitivity list, not about the package.
package consts;
  parameter [7:0] MAGIC = 8'h5a;
endpackage

module top(output wire [7:0] y);
  assign y = consts::MAGIC;
  initial #0 $display("GAP package y=%h (want 5a)", y);
endmodule
