// an associative array indexed by string.
module top;
  int m[string];
  initial begin
    m["alpha"] = 12;
    $display("GAP assoc alpha=%0d", m["alpha"]);
  end
endmodule
