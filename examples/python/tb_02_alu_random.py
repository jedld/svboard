"""Sample 2 - randomized test against a Python golden model.

Design: examples/python/alu.sv (top = alu_top).  Shows reaching into a child
instance (dut.u_alu) and using Python as the reference model.
"""
import random
import svboard as sb

dut = sb.dut
random.seed(1234)

M = 0xFF
GOLDEN = [
    lambda a, b: (a + b) & M,
    lambda a, b: (a - b) & M,
    lambda a, b: a & b,
    lambda a, b: a | b,
    lambda a, b: a ^ b,
    lambda a, b: (a << (b & 7)) & M,
    lambda a, b: a >> (b & 7),
    lambda a, b: int(a < b),
]

sb.apply_reset()
dut.u_alu.y.watch()          # signals inside a child instance

errors = 0
for i in range(200):
    a, b, op = random.randrange(256), random.randrange(256), random.randrange(8)
    dut.a.value, dut.b.value, dut.op.value = a, b, op
    # combinational result is visible immediately, inside the child instance
    want = GOLDEN[op](a, b)
    if dut.u_alu.y.value != want:
        errors += 1
        sb.log("MISMATCH op=%d a=%d b=%d: got %d want %d" % (op, a, b, dut.u_alu.y.value, want))
    sb.step()                # registered output updates on the clock edge
    if dut.result.value != want:
        errors += 1
sb.check(errors == 0, "200 random vectors match the golden model")
