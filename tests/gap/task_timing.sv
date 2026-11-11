// a task whose body waits on an edge.
module top;
  reg clk;
  reg [3:0] q;
  task pulse;
    @(posedge clk) q = q + 4'd1;
  endtask
  initial begin
    clk = 1'b0;
    pulse;
    $display("GAP taskpulse q=%0d", q);
  end
endmodule
