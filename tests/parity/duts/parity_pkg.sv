// Differential parity fixture: package with scoped type and constants.
//
// Reproduces the historical "`::` lexer/parser inconsistency" and
// "case label width vs enum constant width" defect classes: enum members
// evaluate as 32-bit constants while the narrow enum case expression is
// 2 bits, so labels must be compared at the common width. Independently
// authored for this repository.
package parity_pkg;
    typedef enum logic [1:0] {
        S_IDLE = 2'd0,
        S_RUN  = 2'd1,
        S_DONE = 2'd2
    } state_t;
    localparam int WIDTH = 5;
    localparam logic [7:0] MASK = 8'h0C;
endpackage

// Consumes the package through `::` scoped names: a scoped enum-typed input,
// scoped constants in expressions, and enum constants as case labels under
// `import`. The state register itself is a plain 2-bit reg, so enum values
// flow in only through comparisons and assignments from enum constants
// (explicit enum-to-enum casts are a separate, unverified feature).
import parity_pkg::*;

module parity_pkg_top (
    input  wire clk,
    input  wire rst,
    input  parity_pkg::state_t goal,
    input  wire [3:0] key,
    output wire [1:0] state,
    output wire [parity_pkg::WIDTH-1:0] mask_sh,
    output reg match
);
    reg [1:0] r_state;
    reg [1:0] ns;
    assign state    = r_state;
    assign mask_sh  = {3'b000, parity_pkg::MASK[2:0]} ^ {1'b0, parity_pkg::WIDTH[3:0]};

    always @(posedge clk) begin
        if (rst) r_state <= parity_pkg::S_IDLE;
        else     r_state <= ns;
    end

    always @* begin
        case (r_state)
            S_IDLE:  ns = (key == 4'h1) ? S_RUN  : S_IDLE;
            S_RUN:   ns = (key == 4'hF) ? S_DONE : S_RUN;
            default: ns = goal;
        endcase
    end

    always @* match = (r_state == parity_pkg::S_DONE) &&
                      ((key & parity_pkg::MASK[3:0]) != 4'h0);
endmodule
