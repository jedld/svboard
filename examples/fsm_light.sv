// Small one-process FSM for the state-diagram view (and its screenshots).
// IDLE → WAIT when go, WAIT → RUN, RUN → IDLE; async reset to IDLE.
module fsm_light (
    input  wire       clk,
    input  wire       rst_n,
    input  wire       go,
    output reg  [1:0] state,
    output wire       red,
    output wire       green
);
  localparam IDLE = 2'd0;
  localparam WAIT = 2'd1;
  localparam RUN  = 2'd2;

  always @(posedge clk or negedge rst_n) begin
    if (!rst_n) state <= IDLE;
    else
      case (state)
        IDLE: state <= go ? WAIT : IDLE;
        WAIT: state <= RUN;
        RUN:  state <= IDLE;
        default: state <= IDLE;
      endcase
  end

  assign red   = (state == IDLE) || (state == WAIT);
  assign green = (state == RUN);
endmodule
