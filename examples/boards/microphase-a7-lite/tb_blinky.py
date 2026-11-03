"""svboard testbench for the A7-Lite blinky example.

Headless:  svboard --run tb_blinky.py main.v   (run from this folder)
In the GUI: open main.v, open this file, press Run (Ctrl+R).

Behavior (LEDs are ACTIVE LOW on the A7-Lite):
  - counter starts at 0, its bit 25 is 0, so leds[0] = ~0 = 1 -> LED0 OFF
  - leds[1] is driven constant 1                              -> LED1 ON
  - the blink toggles every 2^25 cycles (~0.75 Hz @ 50 MHz);
    a smoke test only checks the counter is free-running.
"""
import svboard as sb

dut = sb.dut  # module main: (clk, leds[1:0])

sb.sim_reset()
dut.leds.watch()  # add the LED bus to the waveform panel

# right after reset: bit25=0 -> LED0 input high (off), LED1 input high (on)
sb.expect(dut.leds, 0b10, "leds after reset (LED0 off, LED1 on — active low)")

# the counter must free-run with the clock, and bit 25 must still be clear
c0 = dut.counter.value
sb.step(50)
c1 = dut.counter.value
sb.check(c1 > c0, "counter advances with the clock")
sb.check((c1 >> 25) & 1 == 0, "bit 25 still low (blink phase 0)")
sb.expect(dut.leds, 0b10, "leds unchanged during phase 0")

sb.log("blinky ok:", hex(dut.leds.value), "at cycle", sb.cycle())
