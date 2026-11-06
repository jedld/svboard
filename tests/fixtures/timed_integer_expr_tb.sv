`timescale 1ns/1fs
module timed_integer_expr_tb;
    reg clk = 0, d = 0;
    wire [4:0] q;
    timed_integer_expr dut(clk, d, q);
    time observed;
    initial begin
        dut.q = 0;
        #10 d = 1;
        clk = 1;
        #0.001 d = 0;
        #0.999 observed = $time;
        #0.001 $display("TRACE %0t settled q 5 %b", observed, q);
        #127.999 observed = $time;
        #0.001 $display("TRACE %0t settled q 5 %b", observed, q);
        #126.999 observed = $time;
        #0.001 $display("TRACE %0t settled q 5 %b", observed, q);
        $finish(0);
    end
endmodule
