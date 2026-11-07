// Differential parity fixture: race-free sampling schedule.
//
// Verifies the harness contract itself: the pre sample lands one tick
// before the rising edge (old registered state), the post sample lands one
// tick after nonblocking updates settle (new state), and blocking
// assignments inside an edge-triggered process take effect before the NBA
// batch — so b2 observes the just-written b1, while q2 observes the
// previous q. The synchronous reset makes cycle 0 deterministic in both
// engines (Icarus regs start X; svboard zero-inits — reset removes the
// need to compare X). Independently authored for this repository.
module parity_sched (
    input  wire clk,
    input  wire rst,
    input  wire d,
    output reg  q,
    output reg  q2,
    output reg  b1,
    output reg  b2
);
    always @(posedge clk) begin
        if (rst) begin
            q  <= 1'b0;
            q2 <= 1'b0;
            b1 <= 1'b0;
            b2 <= 1'b0;
        end else begin
            b1 = d;      // blocking: visible to the rest of this process
            b2 = b1;     // sees the value written one statement above
            q  <= d;     // nonblocking: RHS sampled at the edge
            q2 <= q;     // the pre-edge q, not the new d
        end
    end
endmodule
