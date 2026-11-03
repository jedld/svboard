`default_nettype none

// Blinky for the MicroPhase A7-Lite board (bundled board definition:
// boards/microphase-a7-lite.json). This is the example used by the
// `microphase-a7-lite` board: open this folder (or this file) in svboard,
// pick the board in the Board panel, and press Build/Deploy, or run the
// Python testbench (tb_blinky.py) against the built-in simulator.
//
//   clk        50 MHz system oscillator (board pin J19)
//   leds[1:0]  two user LEDs, active low (pins M18 = D6, N18 = D5)
//
// 50 MHz / 2^26 ~= 0.75 Hz blink on LED0; LED1 stays off (driven high).

module main (
    input clk,
    output wire [1:0] leds
);

  //-- 26-bit counter
  reg [25:0] counter;
  always @(posedge clk) begin
    counter <= counter + 1;
  end

  //-- Show the counter's MSB on LED0 (LEDs are active low)
  assign leds[0]   = ~counter[25];

  assign leds[1:1] = {1{1'b1}};  //-- LED1 off (active low)

  //-- For simulation: the counter should start at 0
  initial begin
    counter = 0;
  end

endmodule

`default_nettype wire
