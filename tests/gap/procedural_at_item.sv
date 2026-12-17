// A procedural statement written in item position.  A bare `case` at module
// level is a *generate* case, and a generate arm holds module items, not
// statements: Icarus calls this whole file a syntax error (so the cell has no
// oracle).  svboard names each assignment-shaped arm body at its own line —
// "my multiplexer never drew" must never be a silent outcome.
module top;
  reg [1:0] sel;
  reg a, b, y;
  case (sel)
    2'b00: y = a;
    2'b01: y = b;
    default: y = 0;
  endcase
  initial #0 $display("GAP itempos %b", y);
endmodule
