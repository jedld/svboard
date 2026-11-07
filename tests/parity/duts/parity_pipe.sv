// Differential parity fixture (extended tier): composed pipeline + FIFO.
//
// A 4-stage pipeline (registered accumulate with valid propagation) feeds a
// simple synchronous FIFO, exercising: deterministic multi-cycle accumulation,
// valid/ready handshake ordering, FIFO write/read on the same edge (read sees
// pre-edge contents), empty/full flag generation from pointer arithmetic, and
// a generate-parameterized stage count. Stage count comes from a top-level
// parameter that a child default derives from (the derived-default class).
// Independently authored for this repository.
module pipe_stage #(parameter W = 8)(
    input wire clk,
    input wire rst,
    input wire v_in,
    input wire [W-1:0] d_in,
    input wire [W-1:0] addend,
    output reg v_out,
    output reg [W-1:0] acc
);
    always @(posedge clk) begin
        if (rst) begin
            v_out <= 1'b0;
            acc   <= {W{1'b0}};
        end else begin
            v_out <= v_in;
            if (v_in) acc <= acc + addend;
        end
    end
endmodule

module parity_pipe #(
    parameter STAGES = 3,
    parameter W      = 8,
    parameter DEPTH  = 4,
    // derived default: elaborated in this module's own parameter scope
    parameter PTR_W  = 3
)(
    input  wire clk,
    input  wire rst,
    input  wire push,
    input  wire pop,
    input  wire [W-1:0] data,
    input  wire [W-1:0] addend,
    output wire        out_v,
    output wire [W-1:0] out_acc,
    output reg [W-1:0] rd_data,
    output reg         fifo_empty,
    output reg         fifo_full
);
    // ---- pipeline: STAGES registered accumulation stages ------------------
    wire [STAGES*W-1:0] accs;
    wire [STAGES-1:0]   vs;
    genvar s;
    generate
        for (s = 0; s < STAGES; s = s + 1) begin : lane
            if (s == 0) begin : g_first
                pipe_stage #(.W(W)) u(
                    .clk(clk), .rst(rst), .v_in(push), .d_in(data),
                    .addend(addend), .v_out(vs[s]), .acc(accs[s*W +: W]));
            end else begin : g_rest
                pipe_stage #(.W(W)) u(
                    .clk(clk), .rst(rst), .v_in(vs[s-1]), .d_in(data),
                    .addend(addend), .v_out(vs[s]), .acc(accs[s*W +: W]));
            end
        end
    endgenerate
    assign out_v   = vs[STAGES-1];
    assign out_acc = accs[(STAGES-1)*W +: W];

    // ---- FIFO: free-running pointers, same-edge read/write, flags ---------
    // Total-push/total-pop pointers (PTR_W = $clog2(DEPTH)+2 equivalent so a
    // bounded fixture never overflows them); occupancy = wptr - rptr. The
    // combinational read port (lookahead) exposes mem[rptr] continuously.
    localparam [PTR_W-1:0] DEPTH_C = DEPTH;
    localparam [PTR_W-1:0] DEPTH_M = DEPTH - 1;
    reg [W-1:0] mem [0:DEPTH-1];
    reg [PTR_W-1:0] wptr, rptr;
    always @(posedge clk) begin
        if (rst) begin
            wptr <= {PTR_W{1'b0}};
            rptr <= {PTR_W{1'b0}};
        end else begin
            if (push && !fifo_full) begin
                mem[wptr & DEPTH_M] <= data;
                wptr <= wptr + 1'b1;
            end
            if (pop && !fifo_empty)
                rptr <= rptr + 1'b1;
        end
    end
    always @* rd_data = mem[rptr & DEPTH_M];
    always @* begin
        fifo_empty = (wptr == rptr);
        fifo_full  = ((wptr - rptr) == DEPTH_C);
    end
endmodule
