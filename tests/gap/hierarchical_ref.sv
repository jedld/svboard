// a reference into a child scope from the parent.
module child(output reg [3:0] q);
  always @(*) q = 4'b0101;
endmodule

module top;
  wire [3:0] y;
  child u();
  assign y = u.q;
  initial #0 $display("GAP hier u.q=%b y=%b", u.q, y);
endmodule
