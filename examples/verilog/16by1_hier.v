// A 16-input multiplexer built from five 4-input ones — a two-level tree with a sliced
// select, positional port connections, and a module called `mux4` whose four inputs are
// separate wires. Elaborating this file alone has to pick the `mux4` defined in it, not
// the unrelated one in 4by1.v.
module mux4(a, b, c, d, sel, y);
  input  a, b, c, d;
  input  [1:0] sel;
  output reg y;

  always @(*) begin
    case (sel)
      2'b00:   y = a;
      2'b01:   y = b;
      2'b10:   y = c;
      2'b11:   y = d;
      default: y = 1'bx;
    endcase
  end
endmodule

module mux16(
  a, b, c, d, e, f, g, h,
  i, j, k, l, m, n, o, p,
  sel, y
);
  input  a, b, c, d, e, f, g, h;
  input  i, j, k, l, m, n, o, p;
  input  [3:0] sel;
  output y;

  wire low_a, low_b, low_c, low_d;

  mux4 group0(a, b, c, d, sel[1:0], low_a);
  mux4 group1(e, f, g, h, sel[1:0], low_b);
  mux4 group2(i, j, k, l, sel[1:0], low_c);
  mux4 group3(m, n, o, p, sel[1:0], low_d);

  mux4 top(low_a, low_b, low_c, low_d, sel[3:2], y);
endmodule
