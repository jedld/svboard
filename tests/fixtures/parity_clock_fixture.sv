module parity_clock_fixture(
    input clk,
    input rst_n,
    output divided
);
    onehzclk #(.COMPARE(2), .WIDTH(3)) divider (
        .i_clk(clk),
        .i_rst_n(rst_n),
        .o_clk(divided)
    );
endmodule
