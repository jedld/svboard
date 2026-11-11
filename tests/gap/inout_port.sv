// an inout port driven from inside the child.
module driver(inout b);
  assign b = 1'b0;
endmodule

module top(output z);
  wire bus;
  driver u(.b(bus));
  assign z = bus;
  initial #0 $display("GAP inout bus=%b z=%b (want 0 0)", bus, z);
endmodule
