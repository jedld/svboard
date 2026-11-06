`timescale 1ns/1fs
module timed_nba_advance_tb;
    reg clk = 0, d = 0;
    wire q, zero;
    timed_nba dut(.clk(clk), .d(d), .q(q), .zero(zero));
    integer observed_fs;
    initial begin
        dut.q = 0;
        #10 d = 1;
        clk = 1;
        #0.001 d = 0;
        #0.999 observed_fs = $rtoi($realtime * 1000000);
        #0.001 $display("TRACE %0d settled q 1 %b", observed_fs, q);
        #0.999 observed_fs = $rtoi($realtime * 1000000);
        #0.001 $display("TRACE %0d settled q 1 %b", observed_fs, q);
        #0.499 observed_fs = $rtoi($realtime * 1000000);
        #0.001 $display("TRACE %0d settled q 1 %b", observed_fs, q);
        $finish(0);
    end
endmodule
