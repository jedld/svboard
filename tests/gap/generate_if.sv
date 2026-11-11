// a generate-time if selecting between two process bodies.
module top(input a, output reg y);
  parameter W = 1;
  generate
    if (W == 1) begin : g_direct
      always @(*) y = a;
    end else begin : g_invert
      always @(*) y = ~a;
    end
  endgenerate
  initial begin
    a = 1'b1;
    #0 $display("GAP generate y=%b (want 1)", y);
  end
endmodule
