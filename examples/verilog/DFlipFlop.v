// D flip flop with an active-low asynchronous reset. Two sensitivity edges in one list
// (a clock edge OR a reset edge) and a `not` primitive generating the complement output,
// so the Q bar pin is a gate, not a second register.
module DFlipFlop(q, qBar, D, clk, rst);
  input  clk, rst, D;
  output q, qBar;

  reg q;

  not inverter (qBar, q);

  always @(posedge clk or negedge rst) begin
    if (!rst) begin
      q = 1'b0;
    end else begin
      q = D;
    end
  end
endmodule
