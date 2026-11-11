// case ... inside, where the labels may hold wildcards.
module top;
  reg [3:0] s;
  integer y;
  initial begin
    s = 4'b0110;
    case (s) inside
      4'b01x0: y = 1;
      default: y = 9;
    endcase
    $display("GAP inside 0110 -> %0d (want 1)", y);
  end
endmodule
