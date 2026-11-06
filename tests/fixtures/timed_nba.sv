`timescale 1ns/1ps
module timed_nba(input clk, input d, output reg q, output reg zero);
    always @(posedge clk) begin
        q <= #2 d;
        zero <= #0 d;
    end
endmodule
