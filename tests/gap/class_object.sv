// a class with a field and a constructor.
module top;
  class Packet;
    int tag;
    function new(int t);
      tag = t;
    endfunction
  endclass
  Packet p;
  initial begin
    p = new(42);
    $display("GAP class tag=%0d", p.tag);
  end
endmodule
