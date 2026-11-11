// unpacked array (memory style) written and read element by element.
module top;
  reg [7:0] mem [0:3];
  integer i;
  initial begin
    mem[0] = 8'hAA;
    mem[2] = 8'h11;
    for (i = 0; i < 4; i = i + 1) $display("GAP mem[%0d]=%h", i, mem[i]);
  end
endmodule
