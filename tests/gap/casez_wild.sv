// casez: a z in a label is a wildcard bit.
module top;
  reg [3:0] s;
  integer y;
  initial begin
    s = 4'b1001;
    casez (s)
      4'b1z01: y = 1;
      4'b00z0: y = 2;
      default: y = 3;
    endcase
    $display("GAP casez 1001 -> %0d (want 1)", y);
    s = 4'b0010;
    casez (s)
      4'b1z01: y = 1;
      4'b00z0: y = 2;
      default: y = 3;
    endcase
    $display("GAP casez 0010 -> %0d (want 2)", y);
  end
endmodule
