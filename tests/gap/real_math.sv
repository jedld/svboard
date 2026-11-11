// real variables, real arithmetic, and $rtoi.
module top;
  real r;
  integer i;
  initial begin
    r = 3.0 * 2.5;
    i = $rtoi(r);
    $display("GAP real r=%0d i=%0d", $rtoi(r), i);
  end
endmodule
