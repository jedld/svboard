// reduction and querying system functions.
module top;
  reg [7:0] v;
  initial begin
    v = 8'b1011_0000;
    $display("GAP sys ones=%0d onehot=%0b bits=%0d as=%0d",
      $countones(v), $onehot(v), $bits(v), $signed(v));
  end
endmodule
