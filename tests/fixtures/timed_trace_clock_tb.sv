`timescale 1ns/1fs
module timed_trace_clock_tb;
    reg clk = 0;
    reg [1:0] count = 0;

    always @(posedge clk) count <= count + 1'b1;

    initial begin
        repeat (6) begin
            #10;
            $display("TRACE %0t before clk 1 %b", $time, clk);
            $display("TRACE %0t before count 2 %b", $time, count);
            clk = ~clk;
            $strobe("TRACE %0t settled clk 1 %b", $time, clk);
            $strobe("TRACE %0t settled count 2 %b", $time, count);
        end
        #1;
        $finish(0);
    end
endmodule
