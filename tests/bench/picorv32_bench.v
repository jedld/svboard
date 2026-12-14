// Drives the capstone harness out of reset so --sim measures a running core.
// svboard's own file (PERFORMANCE_PLAN.md task 0.1).
module bench_top (input clk);
    reg [7:0] cnt = 0;
    always @(posedge clk) if (cnt != 8'hff) cnt <= cnt + 1;
    wire rst = cnt < 8'd8;
    wire o_store, o_trace_stb, o_done, o_trap;
    wire [31:0] o_waddr, o_wdata, o_trace;
    wire [3:0] o_wstrb;
    picorv32_ez_top dut (
        .clk(clk), .rst(rst), .irq_i(32'h0),
        .o_store(o_store), .o_waddr(o_waddr), .o_wdata(o_wdata), .o_wstrb(o_wstrb),
        .o_trace(o_trace), .o_trace_stb(o_trace_stb), .o_done(o_done), .o_trap(o_trap)
    );
endmodule
