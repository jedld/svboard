// packed struct with member writes and a whole-word read.
module top;
  typedef struct packed { logic [3:0] hi; logic [3:0] lo; } nib2_t;
  nib2_t p;
  initial begin
    p.hi = 4'ha;
    p.lo = 4'h5;
    $display("GAP struct word=%h hi=%h lo=%h", p, p.hi, p.lo);
  end
endmodule
