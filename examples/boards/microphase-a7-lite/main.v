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
// On hardware apio defines `SYNTHESIZE` (it builds with -DSYNTHESIZE), so the
// blink taps counter bit 25: ~0.75 Hz at 50 MHz, a nice slow blink on the
// board.
//
// svboard's built-in simulator does NOT define SYNTHESIZE, and its clock-rate
// slider runs at roughly one simulation cycle per second at 1 MHz — tapping a
// high bit there would take days per blink. So in simulation the tap drops to
// bit 3: LED0 visibly blinks at the default clock rate, faster if you raise
// the slider. The hardware and simulator paths stay pin-identical.

module main (
    input clk,
    output wire [1:0] leds
);

`ifdef SYNTHESIZE
  localparam BLINK_BIT = 25;  //-- ~0.75 Hz @ 50 MHz on the real board
`else
  localparam BLINK_BIT = 3;   //-- one toggle every 8 clock cycles when simulating
`endif

  //-- 26-bit counter
  reg [25:0] counter;
  always @(posedge clk) begin
    counter <= counter + 1;
  end

  //-- Show the blink bit on LED0 (LEDs are active low)
  assign leds[0]   = ~counter[BLINK_BIT];

  assign leds[1:1] = {1{1'b1}};  //-- LED1 off (active low)

  //-- For simulation: the counter should start at 0
  initial begin
    counter = 0;
  end

endmodule

`default_nettype wire
