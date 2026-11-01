"""Sample 3 - protocol-level test: helper functions, memory access, timeouts.

Design: examples/python/fifo.sv (top = fifo4).
"""
import svboard as sb

dut = sb.dut


def push(v):
    dut.din.value, dut.push.value = v, 1
    sb.step()
    dut.push.value = 0


def pop():
    v = dut.dout.value       # FIFO output is combinational: read before popping
    dut.pop.value = 1
    sb.step()
    dut.pop.value = 0
    return v


sb.apply_reset()
dut.count.watch()
dut.full.watch()
dut.empty.watch()

sb.expect(dut.empty, 1, "empty after reset")

for v in (11, 22, 33, 44):
    push(v)
sb.expect(dut.full, 1, "full after 4 pushes")
sb.expect(dut.count, 4)

push(99)                      # must be ignored while full
sb.expect(dut.count, 4, "push while full is dropped")

# unpacked arrays are indexable: peek at the raw storage
sb.check([dut.mem[i].value for i in range(4)] == [11, 22, 33, 44], "memory contents")

out = [pop() for _ in range(4)]
sb.check(out == [11, 22, 33, 44], "FIFO order preserved: %s" % out)
sb.expect(dut.empty, 1, "empty again")

# wait_until steps the clock until a condition holds (raises on timeout)
dut.din.value, dut.push.value = 7, 1
cycles = sb.wait_until(dut.empty, 0, timeout=10)
dut.push.value = 0
sb.log("became non-empty after", cycles, "cycles")
