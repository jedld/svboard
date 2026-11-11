// $time and $stime at time zero, with a timescale in force.
`timescale 1ns/1ps
module top;
  initial $display("GAP time t=%0t st=%0d", $time, $stime);
endmodule
