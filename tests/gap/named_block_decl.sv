// a named begin block with a declaration local to it.
module top;
  integer i;
  initial begin : blk
    int local_v;
    local_v = 6;
    i = local_v * 2;
    $display("GAP block i=%0d (want 12)", i);
  end
endmodule
