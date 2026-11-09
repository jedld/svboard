// A decoder in a clocked-free always block: `case` with a `default` that drives x, an
// enable that leaves the previous value alone, and part-select assignments into a vector
// output — which is where an engine that only tracks whole signals starts lying.
module decoder2by4(in, en, y);
  input  [1:0] in;
  input        en;
  output reg [3:0] y;

  always @(*) begin
    if (en) begin
      case (in)
        2'b00: y = 4'b0001;
        2'b01: y = 4'b0010;
        2'b10: y = 4'b0100;
        2'b11: y = 4'b1000;
        default: y = 4'bx;
      endcase
    end else begin
      y = 4'b0000;
    end
  end
endmodule
