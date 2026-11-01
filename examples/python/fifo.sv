// 4-deep synchronous FIFO (8-bit) with full/empty flags.
module fifo4 (
    input  logic       clk,
    input  logic       nrst,
    input  logic       push,
    input  logic [7:0] din,
    input  logic       pop,
    output logic [7:0] dout,
    output logic       full,
    output logic       empty,
    output logic [2:0] count
);
    logic [7:0] mem [4];
    logic [1:0] rp, wp;

    assign full  = (count == 3'd4);
    assign empty = (count == 3'd0);
    assign dout  = mem[rp];

    wire do_push = push && !full;
    wire do_pop  = pop  && !empty;

    always_ff @(posedge clk) begin
        if (!nrst) begin
            rp <= 2'd0; wp <= 2'd0; count <= 3'd0;
        end else begin
            if (do_push) begin mem[wp] <= din; wp <= wp + 2'd1; end
            if (do_pop)  rp <= rp + 2'd1;
            count <= count + {2'b0, do_push} - {2'b0, do_pop};
        end
    end
endmodule
