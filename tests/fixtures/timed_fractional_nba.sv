`timescale 1ns/100ps
module timed_fractional_nba(input clk, input d, output reg [5:0] q);
    always @(posedge clk) begin
        q[4] <= #0.049ns d;
        q[5] <= #0.05ns d;
        q[0] <= #0.14 d;
        q[1] <= #0.15 d;
        q[2] <= #250ps d;
        q[3] <= #1.26ns d;
    end
endmodule
