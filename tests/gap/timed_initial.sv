// an initial block that takes time, and forever: the clock it generates is a derived clock.
module top;
  reg clk;
  initial begin
    clk = 1'b0;
    forever #5 clk = ~clk;
  end
  initial begin
    // 12ns sits between the falling edge at 10 and the rising edge at 15.
    #12;
    $display("GAP timed clk=%b (want 0 at 12ns)", clk);
    $finish;
  end
endmodule
