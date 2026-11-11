// A reference into a child scope from the parent. The child drives its output with a
// continuous assignment: written as `always @(*)` the probe made Icarus answer `xxxx`
// because of its own "found no sensitivities" problem, which is not a fact about
// hierarchical names.
module child(output wire [3:0] q);
  assign q = 4'b0101;
endmodule

module top;
  wire [3:0] y;
  child u();
  assign y = u.q;
  initial #0 $display("GAP hier u.q=%b y=%b (want 0101 0101)", u.q, y);
endmodule
