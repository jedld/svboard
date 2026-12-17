// a continuous assign whose value is wider than the net it drives: legal
// Verilog — both engines drop the top bits and answer the same value, but
// svboard also names the bits it dropped instead of leaving that silent.
module top;
  reg [3:0] a;
  wire s;
  assign s = a << 1;
  initial begin
    a = 4'd10;
    #0 $display("GAP wide s=%b a=%d (want 0 10)", s, a);
  end
endmodule
