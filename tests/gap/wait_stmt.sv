// wait (expr) suspends a process until the expression becomes true.
module top;
  reg a;
  initial begin
    $display("GAP before wait a=%b", a);
    wait (a);
    $display("GAP after wait a=%b", a);
  end
endmodule
