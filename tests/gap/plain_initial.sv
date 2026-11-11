// a plain initial block: statements run once, at time zero.
module top;
  reg [3:0] c;
  initial c = 4'd7;
  initial $display("GAP initial c=%0d (want 7)", c);
endmodule
