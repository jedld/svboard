// an initial block that takes time, and forever.
module top;
  reg clk;
  initial begin
    clk = 1'b0;
    forever #5 clk = ~clk;
  end
  initial begin
    #12;
    $display("GAP timed clk=%b", clk);
  end
endmodule
