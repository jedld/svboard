// a statement delay inside a process, and a delayed nonblocking write.
module top;
  reg [3:0] q;
  reg [3:0] d;
  initial begin
    d = 4'd3;
    #4 q <= d + 4'd1;
    $display("GAP delay q=%0d (want 4 at 4ns)", q);
  end
endmodule
