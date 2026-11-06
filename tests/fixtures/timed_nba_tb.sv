`timescale 1ns/1fs
module timed_nba_tb;
    reg clk = 0;
    reg d = 0;
    wire q, zero;
    time observed;
    timed_nba dut(.clk(clk), .d(d), .q(q), .zero(zero));
    initial begin
        #10 clk = 1;
        observed = $time;
        #0.001;
        $display("TRACE %0t settled zero 1 %b", observed, zero);
        d = 1;
        #1.999 clk = 0;
        observed = $time;
        #0.001;
        $display("TRACE %0t settled q 1 %b", observed, q);
        #1.999 clk = 1;
        observed = $time;
        #0.001;
        $display("TRACE %0t settled q 1 %b", observed, q);
        $display("TRACE %0t settled zero 1 %b", observed, zero);
        d = 0;
        #1.999 clk = 0;
        observed = $time;
        #0.001;
        $display("TRACE %0t settled q 1 %b", observed, q);
        $finish(0);
    end
endmodule
