// a net with no driver reads z.
module top;
  wire w;
  reg [1:0] b;
  initial #0 $display("GAP float w=%b b=%b (want z xx)", w, b);
endmodule
