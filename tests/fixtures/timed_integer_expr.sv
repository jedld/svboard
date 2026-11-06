`timescale 1ns/1ps
module timed_integer_expr(input clk, input d, output reg [4:0] q);
    always @(posedge clk) begin
        q[0] <= #(1'b1 + 1'b0) d;
        q[1] <= #(!0) d;
        q[2] <= #(~8'hfe) d;
        q[3] <= #(8'h80 + 8'h01) d;
        q[4] <= #(8'shff + 16'h0001) d;
    end
endmodule
