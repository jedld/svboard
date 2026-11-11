// $readmemh loading a memory from a file next to this probe.
module top;
  reg [7:0] mem [0:1];
  initial begin
    $readmemh("readmem.hex", mem);
    $display("GAP readmem mem0=%h mem1=%h (want aa bb)", mem[0], mem[1]);
  end
endmodule
