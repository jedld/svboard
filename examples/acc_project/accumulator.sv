// A parameterised accumulator: it folds a stream of input values into a running total, the
// mode picking how each step combines them. This is the shape a real bench is written in, and
// so it carries the two constructs the task/function work was validated against: a task that
// takes arguments and runs a case, and a function that answers a value where it is called.
//
// The project is checked with `svboard --check examples/acc_project/acc.f` and is expected to
// elaborate with no syntax diagnostics — only the honest notes about what a cycle-based engine
// cannot do. That is what makes it the clean target a change is measured against.
module accumulator #(
  parameter WIDTH = 32
) (
  output reg  [WIDTH-1:0] o_total,
  output reg              o_wrap,
  input  wire             i_clk,
  input  wire             i_rst_n,
  input  wire             i_en,
  input  wire [WIDTH-1:0] i_data,
  input  wire [1:0]       i_mode    // 00 load · 01 add · 10 subtract · 11 xor
);
  // A function answers a value: the mode decides how the next total is formed from the
  // current one and the incoming value. It is evaluated where it is called.
  function [WIDTH-1:0] form_total;
    input [WIDTH-1:0] cur;
    input [WIDTH-1:0] v;
    input [1:0]       mode;
    reg   [WIDTH-1:0] nxt;
    begin
      case (mode)
        2'b00:   nxt = v;          // load
        2'b01:   nxt = cur + v;    // add
        2'b10:   nxt = cur - v;    // subtract
        default: nxt = cur ^ v;    // xor
      endcase
      form_total = nxt;
    end
  endfunction

  // A task that takes arguments: one accumulate step. `automatic` so the formals belong to
  // the caller and two steps in flight cannot share storage.
  task automatic step;
    input [WIDTH-1:0] v;
    input [1:0]       mode;
    reg   [WIDTH-1:0] cur;
    reg   [WIDTH-1:0] nxt;
    begin
      cur     = o_total;
      nxt     = form_total(cur, v, mode);
      o_wrap  = (mode == 2'b01) && (nxt < cur);   // an add that went backwards wrapped
      o_total = nxt;
    end
  endtask

  always @(posedge i_clk or negedge i_rst_n) begin
    if (!i_rst_n) begin
      o_total <= {WIDTH{1'b0}};
      o_wrap  <= 1'b0;
    end else if (i_en) begin
      step(i_data, i_mode);
    end
  end
endmodule