// a specify block with path delays (timing annotation only).
module pass(input a, output o);
  assign o = a;
  specify
    (a => o) = (1.2, 1.2);
  endspecify
endmodule

module top;
  wire o;
  pass u(.a(1'b1), .o(o));
  initial $display("GAP specify o=%b", o);
endmodule
