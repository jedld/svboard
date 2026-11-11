// %f / %0f formatting of a real.
module top;
  real r;
  initial begin
    r = 12.75;
    $display("GAP format f=%f short=%0f exp=%0e", r, r, r);
  end
endmodule
