// The top of the accumulator validation project: a wrapper around the accumulator with a
// narrower data path than the module's default, the way a real project pins a width at the
// top and lets the leaf stay parameterised. Two things happen here that the board is here to
// show: the parameter override `#(.WIDTH(WIDTH))`, which the elaborator applies to the child,
// and the named port connections, which is how every instantiation in a real filelist is
// written.
//
// Checked with `svboard --check examples/acc_project/acc.f`; the top is `acc_top`.
module acc_top #(
  parameter WIDTH = 16
) (
  output wire [WIDTH-1:0] o_total,
  output wire             o_wrap,
  input  wire             i_clk,
  input  wire             i_rst_n,
  input  wire             i_en,
  input  wire [WIDTH-1:0] i_data,
  input  wire [1:0]       i_mode
);
  // The accumulator's default WIDTH is 32; the top narrows it to 16. A named parameter
  // override fills the module's parameter list, exactly as synthesis reads it.
  accumulator #(.WIDTH(WIDTH)) u_acc (
    .o_total (o_total),
    .o_wrap  (o_wrap),
    .i_clk   (i_clk),
    .i_rst_n (i_rst_n),
    .i_en    (i_en),
    .i_data  (i_data),
    .i_mode  (i_mode)
  );
endmodule
