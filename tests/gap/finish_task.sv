// $finish ends the run before the following statement.
module top;
  initial begin
    $display("GAP before finish");
    $finish;
    $display("GAP after finish, must not print");
  end
endmodule
