// a cast to a type's size, and int'() of a real.
module top;
  reg [7:0] v;
  real r;
  initial begin
    v = 8'shff;
    r = 7.9;
    $display("GAP cast v=%0d i=%0d", $signed(v), int'(r));
  end
endmodule
