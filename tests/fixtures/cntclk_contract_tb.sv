`timescale 1ns/1ps
module cntclk_contract_tb;
    reg clk = 0;
    reg rst_n = 0;
    reg load = 0;
    reg [2:0] value = 0;
    wire [2:0] bus;
    wire divided;
    wire zero;

    assign bus = load ? value : 3'bz;
    cntclk #(.WIDTH(3)) dut (
        .o_clk(divided), .o_zero(zero), .io_value(bus),
        .i_clk(clk), .i_rst_n(rst_n), .i_load(load)
    );

    task tick;
        begin #5 clk = 1; #1; clk = 0; #4; end
    endtask

    task check;
        input [2:0] expected_value;
        input expected_clock;
        input expected_zero;
        begin
            if (bus !== expected_value || divided !== expected_clock || zero !== expected_zero)
                $fatal(1, "expected %b/%b/%b, got %b/%b/%b",
                    expected_value, expected_clock, expected_zero, bus, divided, zero);
        end
    endtask

    initial begin
        tick;
        check(0, 0, 1);
        rst_n = 1;
        value = 2;
        load = 1;
        tick;
        load = 0;
        #1;
        check(2, 0, 0);
        tick; check(1, 0, 0);
        tick; check(0, 0, 1);
        tick; check(2, 1, 0);
        tick; check(1, 1, 0);
        tick; check(0, 1, 1);
        tick; check(2, 0, 0);
        value = 0;
        load = 1;
        tick;
        load = 0;
        #1;
        check(0, 0, 1);
        tick; check(0, 1, 1);
        tick; check(0, 0, 1);
        rst_n = 0;
        #1;
        check(0, 0, 1);
        $finish;
    end
endmodule
