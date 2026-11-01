"""Sample 4 - exploring the hierarchy: child instances, glob search, watch.

Design: alu.sv   (top = alu_top, with the child instance u_alu).  Prints what the
SDK can see and watches a few nested signals.
"""
import svboard as sb

dut = sb.dut
print("top-level names :", [n for n in dir(dut) if not n.startswith("_")][:12])
print("u_alu children  :", [n for n in dir(dut.u_alu) if not n.startswith("_")][:10])

# glob search over the whole hierarchy
for s in sb.signals("u_alu.*")[:6]:
    print("  %-24s %2d bits  = %s" % (s.path, s.width, hex(s.value)))

# attach waveforms by dotted path or handle
sb.watch("u_alu.y")
sb.watch(dut.result, dut.zero_q)

sb.apply_reset()
dut.a.value = 7
dut.b.value = 5
dut.op.value = 0
sb.step(3)
sb.log("result =", dut.result.value, " cycle =", sb.cycle())
assert dut.result.value == 12
