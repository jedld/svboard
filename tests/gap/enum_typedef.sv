// typedef enum, and enum constants used as values.
module top;
  typedef enum logic [1:0] { RED = 0, GREEN = 1, BLUE = 3 } color_t;
  color_t c;
  initial begin
    c = GREEN;
    $display("GAP enum c=%b as_int=%0d", c, c);
    c = BLUE;
    $display("GAP enum blue=%b", c);
  end
endmodule
