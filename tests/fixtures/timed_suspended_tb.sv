`timescale 1ns/1fs
module timed_suspended_tb;
    reg clk = 0, d = 0;
    wire sampled, after, delayed, captured, q;
    timed_suspended dut(clk, d, sampled, after, delayed, captured, q);
    time observed;
    task report;
        begin
            $display("TRACE %0t settled sampled 1 %b", observed, sampled);
            $display("TRACE %0t settled after 1 %b", observed, after);
            $display("TRACE %0t settled delayed 1 %b", observed, delayed);
            $display("TRACE %0t settled captured 1 %b", observed, captured);
            $display("TRACE %0t settled q 1 %b", observed, q);
        end
    endtask
    initial begin
        dut.sampled = 0; dut.after = 0; dut.delayed = 0; dut.captured = 0; dut.q = 0;
        #10 d = 1; clk = 1;
        observed = $time; #0.001 report;
        #0.999 d = 0;
        #9 clk = 0;
        #9 d = 1;
        #1 clk = 1;
        #1 d = 0;
        observed = $time; #0.001 report;
        #3.999 observed = $time; #0.001 report;
        $finish(0);
    end
endmodule
