// Two parameters, one of them an expression in the parameter declaration, and an instance
// whose parameter is overridden by name. The loader bus is an inout that is driven to z
// when nothing is being loaded, and the reset the counter sees arrives through a wire that
// is continuously assigned a constant — so a port connection has to be able to be a wire,
// a literal, and an expression, all in one instance.
module onehzclk #(
  parameter COMPARE = 25000000 - 1,   // half a period, in input clocks
  parameter WIDTH = 25                // wide enough to hold it
) (
  output o_clk,
  input  i_clk,
  input  i_rst_n
);
  wire [WIDTH-1:0] loader;
  wire reloading;
  wire always_ready;

  assign always_ready = 1'b1;
  assign reloading    = !i_rst_n;
  assign loader       = reloading ? COMPARE : { WIDTH{1'bz} };

  cntclk #(.WIDTH(WIDTH)) divider (
    .o_clk(o_clk),
    .o_zero(),
    .io_value(loader),
    .i_clk(i_clk),
    .i_rst_n(always_ready),
    .i_load(reloading)
  );
endmodule
