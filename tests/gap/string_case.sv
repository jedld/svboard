// a case whose labels are string literals.
module top;
  string s;
  integer y;
  initial begin
    s = "on";
    case (s)
      "on": y = 1;
      "off": y = 0;
      default: y = 9;
    endcase
    $display("GAP stringcase %s -> %0d (want 1)", s, y);
  end
endmodule
