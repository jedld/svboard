// a method call on a string: len().
module top;
  string s;
  initial begin
    s = "abcd";
    $display("GAP strlen=%0d", s.len());
  end
endmodule
