// signed and unsigned multiply of the same bit pattern.
module top;
  reg [3:0] a, b;
  reg signed [7:0] sp;
  reg [7:0] up;
  initial begin
    a = 4'hf;
    b = 4'd2;
    sp = $signed(a) * $signed(b);
    up = a * b;
    $display("GAP signed sp=%0d up=%0d (want -2 30)", sp, up);
  end
endmodule
