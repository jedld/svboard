// Independent replacement: load a period, count down, reload and toggle.
module cntclk #(
    parameter WIDTH = 25
) (
    output reg o_clk,
    output wire o_zero,
    inout wire [WIDTH-1:0] io_value,
    input wire i_clk,
    input wire i_rst_n,
    input wire i_load
);
    reg [WIDTH-1:0] remaining;
    reg [WIDTH-1:0] period;

    assign io_value = i_load ? {WIDTH{1'bz}} : remaining;
    assign o_zero = remaining == {WIDTH{1'b0}};

    always @(posedge i_clk or negedge i_rst_n) begin
        if (!i_rst_n) begin
            remaining <= {WIDTH{1'b0}};
            period <= {WIDTH{1'b0}};
            o_clk <= 1'b0;
        end else if (i_load) begin
            remaining <= io_value;
            period <= io_value;
            o_clk <= 1'b0;
        end else if (remaining == {WIDTH{1'b0}}) begin
            remaining <= period;
            o_clk <= ~o_clk;
        end else begin
            remaining <= remaining - 1'b1;
        end
    end
endmodule
