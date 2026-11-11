// A parameter override at instantiation, used in a width and in a value.
// The driver is a continuous assignment, not `always @(*)`: an earlier version of this
// probe used @* and Icarus reported "found no sensitivities", so its answer was `xx` for
// a reason that had nothing to do with the parameter.
module wide #(parameter V = 1) (output wire [7:0] y);
  assign y = V * 8'd8;
endmodule

module top;
  wire [7:0] y;
  wide #(4) u(.y(y));
  initial #0 $display("GAP param y=%h (want 20)", y);
endmodule
