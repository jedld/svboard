// indexed part select with a variable base.
module top;
  reg [7:0] v;
  reg [1:0] i;
  reg [3:0] y;
  always @(*) y = v[i+:4];
  initial begin
    v = 8'hE4;
    i = 2'd1;
    #0 $display("GAP part v=%h i=%0d y=%h (want 1h)", v, i, y);
  end
endmodule
