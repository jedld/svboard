// a named event: a process waits on it, another raises it.
module top;
  event go;
  initial begin
    @go $display("GAP event seen");
  end
  initial begin
    -> go;
    $display("GAP event raised");
  end
endmodule
