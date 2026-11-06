`timescale 1ns/1fs
module timed_active_order_tb;
    reg clk = 0, d = 0;
    wire q, captured;
    timed_active_order dut(clk, d, q, captured);
    time observed;
    initial begin
        dut.q = 0;
        dut.captured = 0;
        dut.derived = 0;
        #10 d = 1;
        clk = 1;
        #10 clk = 0;
        observed = $time;
        #0.001;
        $display("TRACE %0t settled q 1 %b", observed, q);
        $display("TRACE %0t settled captured 1 %b", observed, captured);
        $finish(0);
    end
endmodule
