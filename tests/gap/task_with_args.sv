// a task with arguments, copied in and out.
module top;
  reg [3:0] a, b;
  task addit(input [3:0] x, input [3:0] y, output [3:0] out);
    out = x + y;
  endtask
  reg [3:0] r;
  initial begin
    a = 4'd3;
    b = 4'd4;
    addit(a, b, r);
    $display("GAP task r=%0d (want 7)", r);
  end
endmodule
