// Differential parity fixture: scoped types, package constants, case sizing.
//
// Uses pkg::state_t in an ANSI port and pkg::localparams in expressions —
// the historical `::` scope-resolution and case-label-width defect
// classes. The case discriminant is 2-bit while enum constants elaborate
// wider, so labels must match at the common width or the FSM sticks in
// S_IDLE. The package MASK is re-timed through an ordinary wire slice so
// the comparison uses package constants without exotic expressions.
// Independently authored for this repository.
module parity_fsm (
    input wire clk,
    input wire rst,
    input wire start,
    input wire finish,
    output parity_pkg::state_t state,
    output reg [parity_pkg::WIDTH-1:0] acc,
    output reg hit
);
    wire [7:0] mask8 = parity_pkg::MASK;
    wire [parity_pkg::WIDTH-1:0] mask5 = mask8[parity_pkg::WIDTH-1:0];

    always @(posedge clk) begin
        if (rst) begin
            state <= parity_pkg::S_IDLE;
            acc   <= {parity_pkg::WIDTH{1'b0}};
            hit   <= 1'b0;
        end else begin
            hit <= (acc & mask5) == mask5;
            case (state)
                parity_pkg::S_IDLE:
                    if (start) state <= parity_pkg::S_RUN;
                parity_pkg::S_RUN: begin
                    acc <= acc + 5'd1;
                    if (finish) state <= parity_pkg::S_DONE;
                end
                parity_pkg::S_DONE:
                    if (start) state <= parity_pkg::S_IDLE;
                default:
                    state <= parity_pkg::S_IDLE;
            endcase
        end
    end
endmodule
