`timescale 1ns/1fs
module timed_fractional_nba_tb;
    reg clk = 0, d = 0;
    wire [5:0] q;
    timed_fractional_nba dut(clk, d, q);
    integer observed_fs;
    initial begin
        dut.q = 0;
        #10 d = 1;
        clk = 1;
        observed_fs = $rtoi($realtime * 1000000);
        #0.000001 $display("TRACE %0d settled q 6 %b", observed_fs, q);
        #0.000999 d = 0;
        #0.099 observed_fs = $rtoi($realtime * 1000000);
        #0.000001 $display("TRACE %0d settled q 6 %b", observed_fs, q);
        #0.099999 observed_fs = $rtoi($realtime * 1000000);
        #0.000001 $display("TRACE %0d settled q 6 %b", observed_fs, q);
        #0.099999 observed_fs = $rtoi($realtime * 1000000);
        #0.000001 $display("TRACE %0d settled q 6 %b", observed_fs, q);
        #0.999999 observed_fs = $rtoi($realtime * 1000000);
        #0.000001 $display("TRACE %0d settled q 6 %b", observed_fs, q);
        $finish(0);
    end
endmodule
