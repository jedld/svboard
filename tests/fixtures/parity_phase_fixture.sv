module phase_fixture(
    input wire clk, input wire rst_n, input wire d,
    output wire clk_value, output reg pos_value, output reg neg_value
);
    assign clk_value = clk;
    always @(posedge clk or negedge rst_n)
        if (!rst_n) pos_value <= 1'b0;
        else pos_value <= d;
    always @(negedge clk or negedge rst_n)
        if (!rst_n) neg_value <= 1'b0;
        else neg_value <= d;
endmodule
