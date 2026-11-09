// An asynchronous (ripple) up-counter, structural: every net is declared, every stage is
// an explicit DFlipFlop instance, and each stage's clock is the previous stage's inverted
// output. The port connections bite into the output bus a bit at a time (`.q(outBus[0])`),
// which is the case where a resolver has to know that a bit slice of a parent signal is
// the same storage as the child's port — and the module definition it has to pick is the
// one in DFlipFlop.v, not the copy this file drags in through Johnson.v.
module RippleUp(clk, rst, outBus);
  input  clk, rst;
  output [3:0] outBus;

  wire n1, n2, n3, n4;

  DFlipFlop stage0 (.q(outBus[0]), .qBar(n1), .D(n1), .clk(clk),   .rst(rst));
  DFlipFlop stage1 (.q(outBus[1]), .qBar(n2), .D(n2), .clk(n1),    .rst(rst));
  DFlipFlop stage2 (.q(outBus[2]), .qBar(n3), .D(n3), .clk(n2),    .rst(rst));
  DFlipFlop stage3 (.q(outBus[3]), .qBar(n4), .D(n4), .clk(n3),    .rst(rst));
endmodule
