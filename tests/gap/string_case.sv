// comparing a string with ==, and a case whose labels are string literals.
module top;
  string s;
  integer y;
  initial begin
    s = "on";
    if (s == "on") y = 1;
    else y = 0;
    $display("GAP stringeq %s -> %0d (want 1)", s, y);
  end
endmodule
