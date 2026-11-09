// A Johnson (twisted-ring) counter, behavioural: the state is one vector whose next value
// is the current one shifted with the inverted last bit wrapped round, and the output port
// is a continuous alias of that register — so reading `outBus` has to follow an assign back
// to a variable. The `include` below is the whole point of the file for the source
// resolver: this file's expansion also *contains* a DFlipFlop, which is a second candidate
// definition for the module RippleUp.v instantiates.
`include "DFlipFlop.v"

module Johnson(clk, rst, outBus);
  input  clk, rst;
  output [3:0] outBus;

  reg [3:0] link;

  always @(posedge clk or negedge rst) begin
    if (!rst) begin
      link <= 4'b0000;
    end else begin
      link <= { ~link[0], link[3:1] };
    end
  end

  assign outBus = link;
endmodule
