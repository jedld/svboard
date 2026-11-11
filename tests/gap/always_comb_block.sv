// always_comb with a full if/else.
module top;
  reg [3:0] a;
  reg [3:0] y;
  always_comb begin
    if (a > 4'd5) y = a + 4'd1;
    else y = a;
  end
  initial begin
    a = 4'd9;
    #0 $display("GAP comb a=%0d y=%0d (want 10)", a, y);
  end
endmodule
