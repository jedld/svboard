`timescale 1ns/1ps
module timed_suspended(input clk, input d, output reg sampled, after, delayed, captured, q);
    always @(posedge clk) begin
        if (d) sampled = #25 d;
        after <= d;
    end
    always @(posedge clk) begin
        #25 delayed <= d;
    end
    always @(posedge clk) q <= d;
    always @(posedge clk) begin
        #0 captured = q;
    end
endmodule
