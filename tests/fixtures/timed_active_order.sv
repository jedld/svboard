`timescale 1ns/1ps
module timed_active_order(input clk, input d, output reg q, output reg captured);
    reg derived;
    always @(posedge clk) q <= #10 d;
    always @(negedge clk) derived = 1;
    always @(posedge derived) captured <= q;
endmodule
