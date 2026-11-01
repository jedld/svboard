// 8-bit loadable up-counter with synchronous active-low reset.
module counter8 (
    input  logic       clk,
    input  logic       nrst,
    input  logic       en,
    input  logic       load,
    input  logic [7:0] load_val,
    output logic [7:0] q,
    output logic       wrap      // high for one cycle when q rolls over 255 -> 0
);
    always_ff @(posedge clk) begin
        wrap <= 1'b0;
        if (!nrst)      q <= 8'd0;
        else if (load)  q <= load_val;
        else if (en) begin
            q <= q + 8'd1;
            if (q == 8'hFF) wrap <= 1'b1;
        end
    end
endmodule
