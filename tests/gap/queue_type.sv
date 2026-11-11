// a queue, written through push_back and read by index.
module top;
  int q[$];
  initial begin
    q.push_back(7);
    q.push_back(9);
    $display("GAP queue size=%0d first=%0d", q.size(), q[0]);
  end
endmodule
