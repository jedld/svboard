// an imported DPI-C function used as an expression.
module top;
  import "DPI-C" function int cfun(int x);
  reg [7:0] a;
  reg [7:0] y;
  always @(*) y = cfun(a);
  initial begin
    a = 3;
    #0 $display("GAP dpi y=%0d", y);
  end
endmodule
