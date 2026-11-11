// priority / unique case qualifiers.
module top;
  reg [1:0] s;
  integer y;
  initial begin
    s = 2'd2;
    unique case (s)
      2'd0: y = 10;
      2'd2: y = 20;
      default: y = 30;
    endcase
    $display("GAP unique 2 -> %0d (want 20)", y);
    priority case (s)
      2'd0: y = 11;
      2'd2: y = 22;
      default: y = 33;
    endcase
    $display("GAP priority 2 -> %0d (want 22)", y);
  end
endmodule
