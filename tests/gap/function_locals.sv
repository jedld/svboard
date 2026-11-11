// a function whose body is more than one return statement.
module top;
  reg [7:0] a;
  reg [7:0] y;
  function automatic [7:0] twice(input [7:0] v);
    reg [7:0] t;
    begin
      t = v + v;
      twice = t;
    end
  endfunction
  always @(*) y = twice(a);
  initial begin
    a = 4'd5;
    #0 $display("GAP function y=%0d (want 10)", y);
  end
endmodule
