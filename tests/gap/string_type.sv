// a `string` variable printed with %s.
module top;
  string s;
  initial begin
    s = "hello";
    $display("GAP string %s", s);
  end
endmodule
