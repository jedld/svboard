// a parameter override at instantiation, used in a width.
module wide(output reg [7:0] y);
  parameter V = 1;
  always @(*) y = V * 8'd8;
endmodule

module top;
  wire [7:0] y;
  wide #(4) u(.y(y));
  initial #0 $display("GAP param y=%h (want 20)", y);
endmodule
