// an incomplete combinational process keeps the previous value.
module top;
  reg d;
  reg q;
  always @(*) if (d) q = d;
  initial begin
    d = 1'b0;
    #0 $display("GAP latch d=0 q=%b", q);
    d = 1'b1;
    #0 $display("GAP latch d=1 q=%b", q);
  end
endmodule
