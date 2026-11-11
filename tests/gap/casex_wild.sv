// casex: both x and z in a label are wildcards.
module top;
  reg [3:0] s;
  integer y;
  initial begin
    s = 4'b1010;
    casex (s)
      4'b1x1x: y = 1;
      default: y = 0;
    endcase
    $display("GAP casex 1010 -> %0d (want 1)", y);
  end
endmodule
