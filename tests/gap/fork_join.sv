// fork / join: two concurrent branches in one process.
module top;
  initial fork
    $display("GAP fork branch one");
    $display("GAP fork branch two");
  join
  initial $display("GAP after fork");
endmodule
