// Traffic-light controller: the file the front end is judged on for the awkward parts.
//
//   * parameters whose defaults are arithmetic on sized literals (8'd9 - 1'b1)
//   * `define macros used as case labels and as right-hand values
//   * a `casez` (the patterns here are all exact: svboard's Icarus parity for this file is
//     an accepted known limitation, and wildcard patterns would change which limitation is
//     being measured)
//   * `always @*` with no parentheses, and `#1` on blocking assignments inside it
//   * an instance with a parameter override, an output left unconnected as `.o_clk()`, and
//     an inout bus shared between the FSM and the counter
`define START 3'b111
`define NS    3'b011
`define NY    3'b010
`define EW    3'b000
`define EY    3'b001

module tlfsm #(
  parameter T_WIDTH = 8,
  parameter NS_TIME = 8'd9 - 1'b1,
  parameter EW_TIME = 8'd6 - 1'b1,
  parameter Y_TIME  = 8'd3 - 1'b1
) (
  output wire [2:0] o_state,
  input  wire       i_clk,
  input  wire       i_rst_n
);
  wire evt_due;
  wire [T_WIDTH-1:0] counted;
  reg  [T_WIDTH-1:0] reload;
  reg  loading;
  reg  first;

  cntclk #(.WIDTH(T_WIDTH)) ticker (
    .o_clk(),
    .o_zero(evt_due),
    .io_value(counted),
    .i_clk(i_clk),
    .i_rst_n(1'b1),
    .i_load(loading)
  );

  assign counted = loading ? reload : { T_WIDTH{1'bz} };

  reg [2:0] state;
  reg [2:0] following;

  assign o_state = state;

  always @(posedge i_clk or negedge i_rst_n) begin
    if (!i_rst_n) begin
      state <= #1 `START;
      first <= #1 1'b1;
    end else begin
      state <= #1 following;
      first <= #1 1'b0;
    end
  end

  always @* begin
    if (first) begin
      following = `START;
      reload    = #1 Y_TIME;
      loading   = #1 1'b1;
    end else if (evt_due) begin
      casez (state)
        `START: begin
          following = `NS;
          reload    = #1 NS_TIME;
          loading   = #1 1'b1;
        end
        `NS: begin
          following = `NY;
          reload    = #1 Y_TIME;
          loading   = #1 1'b1;
        end
        `NY: begin
          following = `EW;
          reload    = #1 EW_TIME;
          loading   = #1 1'b1;
        end
        `EW: begin
          following = `EY;
          reload    = #1 Y_TIME;
          loading   = #1 1'b1;
        end
        `EY: begin
          following = `NS;
          reload    = #1 NS_TIME;
          loading   = #1 1'b1;
        end
        default: begin
          following = `START;
          reload    = #1 Y_TIME;
          loading   = #1 1'b1;
        end
      endcase
    end else begin
      following = state;
      reload    = #1 { T_WIDTH{1'bz} };
      loading   = #1 1'b0;
    end
  end
endmodule
