// two continuous drivers on one net: contention resolves to x.
module top;
  wire w;
  assign w = 1'b0;
  assign w = 1'b1;
  initial #0 $display("GAP contention w=%b (want x)", w);
endmodule
