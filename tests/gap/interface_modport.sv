// an interface with a modport, passed to a port.
interface dbus(input logic clk);
  logic [3:0] d;
  modport master(output d);
  modport slave(input d);
endinterface

module consumer(dbus.slave s, output reg [3:0] y);
  always @(*) y = s.d;
endmodule

module top;
  dbus i(1'b0);
  wire [3:0] y;
  consumer c(i, y);
  initial begin
    i.d = 4'b0110;
    #0 $display("GAP interface y=%b", y);
  end
endmodule
