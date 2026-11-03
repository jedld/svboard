"""svboard testbench for the A7-Lite blinky example.

Headless:  svboard --run examples/boards/microphase-a7-lite/tb_blinky.py \
                     examples/boards/microphase-a7-lite/main.v
In the GUI: open main.v, open this file, press Run (Ctrl+R).

The simulator has no `SYNTHESIZE` define, so BLINK_BIT = 3: LED0 (active
low) is lit while counter[3] is 1, i.e. it blinks once every 16 cycles.
LED1 is driven constantly high -> off.
"""
import svboard as sb

dut = sb.dut  # module main: (clk, leds[1:0])

sb.sim_reset()
dut.leds.watch()  # add the LED bus to the waveform panel

# after reset: counter = 0 -> counter[3]=0 -> leds[0]=1 (off), leds[1]=1 (off)
sb.expect(dut.counter, 0, "counter starts at 0")
sb.expect(dut.leds, 0b11, "both LEDs off after reset (active-low inputs high)")

# counter must advance exactly one per clock cycle
sb.step(5)
sb.expect(dut.counter, 5, "counter advances 1 per cycle")
sb.expect(dut.leds, 0b11, "still in blink phase 0 (bit 3 clear)")

# run up to cycle 12: bit 3 is set for cycles 8..15 -> LED0 lit (input low)
sb.step(3)
sb.expect(dut.counter, 8, "counter at 8")
sb.expect(dut.leds, 0b10, "LED0 ON at bit 3 (leds=0b10, active-low)")

# and back off in the next phase
sb.step(8)
sb.expect(dut.counter, 16, "counter at 16")
sb.expect(dut.leds, 0b11, "LED0 back OFF (phase wraps)")

sb.log("blinky ok: counter =", dut.counter.value, "leds =", bin(dut.leds.value))
