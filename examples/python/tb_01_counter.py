"""Sample 1 - the basics: drive inputs, step the clock, check outputs.

Open examples/python/counter.sv as the design, then open this file and press Run.
Headless:  svboard --run examples/python/tb_01_counter.py examples/python/counter.sv
"""
import svboard as sb

dut = sb.dut                 # top module: counter8
dut.q.watch()                # show q in the waveform panel
dut.wrap.watch()

sb.apply_reset()             # finds `nrst` for us and pulses it
sb.expect(dut.q, 0, "q after reset")

dut.en.value = 1
sb.step(5)                   # run 5 clock cycles
sb.expect(dut.q, 5, "q after 5 counts")

dut.en.value = 0             # hold
sb.step(3)
sb.expect(dut.q, 5, "q holds when en=0")

dut.load_val.value = 0xFE    # parallel load
dut.load.value = 1
sb.step()
dut.load.value = 0
dut.en.value = 1
sb.expect(dut.q, 0xFE, "q after load")

sb.step()                    # 0xFE -> 0xFF
sb.step()                    # 0xFF -> 0x00 and wrap pulses
sb.expect(dut.q, 0, "q wrapped")
sb.expect(dut.wrap, 1, "wrap flag")
sb.step()
sb.expect(dut.wrap, 0, "wrap flag clears")

sb.log("finished at cycle", sb.cycle())
