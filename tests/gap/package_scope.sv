// a constant defined in a package, referenced through the scope operator.
package consts;
  parameter [7:0] MAGIC = 8'h5a;
endpackage

module top(output reg [7:0] y);
  always @(*) y = consts::MAGIC;
  initial #0 $display("GAP package y=%h (want 5a)", y);
endmodule
