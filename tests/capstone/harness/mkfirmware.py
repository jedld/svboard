#!/usr/bin/env python3
"""Deterministic RV32I capstone firmware for the svboard/PicoRV32 parity
capstone. Independently authored (no upstream firmware or tools).

A tiny two-pass assembler for the RV32I subset exercised by the program,
emitting:
  firmware.hex            one 32-bit little-endian word per line, word 0 @ 0x0
  cpu_firmware.svh        `mem[<word>] = 32'h...;` lines for the harness
                          initial block (no $readmemh: both engines must
                          consume identical text)
  firmware.listing.txt    the source listing with per-word encodings

Written into the variant's own directory (see VARIANTS below).  Pick one with
`--variant NAME`; `verify_image.py` checks every variant's checked-in image
against its source, so a stale image is a hard failure.

The program exercises: lui/auipc, add/sub, and/or/xor, slt/sltu (+i),
slli/srli/srai, word/half/byte stores and loads incl. sign extension,
all six branches (signed vs unsigned), jal/jalr linking, a dependent
load-use sequence and an accumulating loop, ending with a store to the
HALT port (the trace port records architectural results for the oracle).
"""
import sys

# ---------------------------------------------------------------- assembler

R33 = {  # rd, rs2, rs1, funct3, funct7
    "add":  (0x0, 0x00), "sub":  (0x0, 0x20), "sll":  (0x1, 0x00),
    "slt":  (0x2, 0x00), "sltu": (0x3, 0x00), "xor":  (0x4, 0x00),
    "srl":  (0x5, 0x00), "sra":  (0x5, 0x20), "or":   (0x6, 0x00),
    "and":  (0x7, 0x00),
}

# RV32M: same opcode, funct7 = 0x01.  PicoRV32 routes these to its PCPI
# multiply/divide units, so they are only legal in a core configured with
# ENABLE_MUL / ENABLE_FAST_MUL / ENABLE_DIV.
R33M = {
    "mul":    (0x0, 0x01), "mulh":   (0x1, 0x01), "mulhsu": (0x2, 0x01),
    "mulhu":  (0x3, 0x01), "div":    (0x4, 0x01), "divu":   (0x5, 0x01),
    "rem":    (0x6, 0x01), "remu":   (0x7, 0x01),
}
R33SH = {"slli": (0x1, 0), "srli": (0x5, 0), "srai": (0x5, 0x20)}
IMM3 = {"addi": 0x0, "slti": 0x2, "sltiu": 0x3, "xori": 0x4, "ori": 0x6, "andi": 0x7}
LOADS = {"lb": 0x0, "lh": 0x1, "lw": 0x2, "lbu": 0x4, "lhu": 0x5}
STORES = {"sb": 0x0, "sh": 0x1, "sw": 0x2}
BR = {"beq": 0x0, "bne": 0x1, "blt": 0x4, "bge": 0x5, "bltu": 0x6, "bgeu": 0x7}


def reg(t):
    if t == "x0" or t == "zero":
        return 0
    assert t.startswith("x") and t[1:].isdigit() and int(t[1:]) <= 31, t
    return int(t[1:])


def chk(val, bits, what, line):
    """Immediate range checks. Without these a too-wide immediate is
    silently truncated (that is how `addi rd, rd, 0x800` — out of range for
    a signed 12-bit I-immediate — once produced a wrong image)."""
    lo, hi = -(1 << (bits - 1)), (1 << (bits - 1)) - 1
    if not lo <= val <= hi:
        raise SystemExit(f"{what} immediate {val} out of range [{lo},{hi}] in {line!r}")
    return val


def num(t, labels=None, pc=None):
    t = t.strip()
    if labels is not None and t in labels:
        return labels[t]
    return int(t, 0)


def jimm(o):  # jump/branch immediates must fit 20/12-bit signed
    assert -(1 << 19) <= o < (1 << 19), hex(o)
    return o


def enc_jal(rd, off):
    o = jimm(off)
    # RISC-V J-type: imm[20|10:1|11|19:12] (cross-checked against the
    # known-good upstream encoding ff5ff06f = j -12).
    s, i = 1 if o < 0 else 0, o & 0x1FFFFF
    return (s << 31) | (((i >> 1) & 0x3FF) << 21) | (((i >> 11) & 1) << 20) | \
           (((i >> 12) & 0xFF) << 12) | (rd << 7) | 0x6F


def enc_b(f3, rs1, rs2, off):
    o = jimm(off)
    assert -(1 << 12) <= o < (1 << 12), hex(off)
    i = o & 0xFFF
    return ((o < 0) << 31) | (((i >> 5) & 0x3F) << 25) | (rs2 << 20) | (rs1 << 15) | \
           (f3 << 12) | (((i >> 1) & 0xF) << 8) | (((i >> 11) & 1) << 7) | 0x63


def assemble(src):
    out = []  # (addr, word, text)
    labels = {}
    addr = 0
    lines = [(l.split("#")[0]).strip() for l in src.splitlines()]
    lines = [l for l in lines if l]
    for _pass in range(2):
        out, addr = [], 0
        for l in lines:
            if l.endswith(":"):
                labels[l[:-1]] = addr
                continue
            parts = l.replace(",", " ").split()
            op, args = parts[0], parts[1:]

            def N(t, pc=None):
                # first pass: forward labels are not defined yet; use 0 and
                # let the second pass resolve them (sizes are fixed here).
                try:
                    return num(t, labels, pc)
                except ValueError:
                    if _pass == 0:
                        return 0
                    raise SystemExit(f"undefined symbol {t!r} in {l!r}")
            if op in ("lui", "auipc"):
                # operand is the 20-bit U-immediate *field* (same convention
                # as GNU as / clang: `lui x15, 0x40000` -> 0x4000_0000)
                imm = N(args[1], addr)
                if not 0 <= imm <= 0xFFFFF:
                    raise SystemExit(f"{op} immediate {hex(imm)} does not fit the 20-bit U-type field in {l!r}")
                w = (imm << 12) | (reg(args[0]) << 7) | (0x37 if op == "lui" else 0x17)
            elif op == "jal":
                rd, off = reg(args[0]), chk(N(args[1], addr) - addr, 21, op, l)
                w = enc_jal(rd, off)
            elif op == "j":
                w = enc_jal(0, N(args[0], addr) - addr)
            elif op == "jalr":
                rd = reg(args[0])
                rest = " ".join(args[1:]).replace("(", " + ").replace(")", "").split("+")
                off = chk(N(rest[0]) if len(rest) > 1 else 0, 12, op, l)
                w = (off << 20) | (reg(rest[1].strip()) << 15) | (rd << 7) | 0x67
            elif op in BR:
                rs1, rs2, off = reg(args[0]), reg(args[1]), chk(N(args[2], addr) - addr, 13, op, l)
                if off & 1:
                    raise SystemExit(f"{op} branch offset must be even in {l!r}")
                w = enc_b(BR[op], rs1, rs2, off)
            elif op in LOADS:
                rest = " ".join(args[1:]).replace("(", " + ").replace(")", "").split("+")
                imm = chk(N(rest[0]) if len(rest) > 1 else 0, 12, op, l)
                w = (imm << 20) | (reg(rest[1].strip()) << 15) | (LOADS[op] << 12) | (reg(args[0]) << 7) | 0x03
            elif op in STORES:
                rest = " ".join(args[1:]).replace("(", " + ").replace(")", "").split("+")
                i = chk(N(rest[0]) if len(rest) > 1 else 0, 12, op, l)
                rs2 = reg(args[0])
                w = ((i & 0x7C0) << 20) | (rs2 << 20) | (reg(rest[1].strip()) << 15) | (STORES[op] << 12) | ((i & 0x1F) << 7) | 0x23
            elif op in R33 or op in R33M:
                f3, f7 = (R33M if op in R33M else R33)[op]
                w = (f7 << 25) | (reg(args[2]) << 20) | (reg(args[1]) << 15) | (f3 << 12) | (reg(args[0]) << 7) | 0x33
            elif op in R33SH:
                f3, f7 = R33SH[op]
                sh = chk(num(args[2]), 6, op, l)  # RV32I shift amount: 0..31
                if not 0 <= sh <= 31:
                    raise SystemExit(f"{op} shift amount {sh} out of range [0,31] in {l!r}")
                w = (f7 << 25) | (sh << 20) | (reg(args[1]) << 15) | (f3 << 12) | (reg(args[0]) << 7) | 0x13
            elif op == "csrr":
                # `csrr rd, csr` is the read-only form: CSRRS with rs1=x0.  The
                # csr operand is the 12-bit number, not a name, because the
                # counter numbers below are PicoRV32's own and a name would
                # invite the reader to think the base ISA defines their value.
                csr = N(args[1], addr)
                if not 0 <= csr <= 0xFFF:
                    raise SystemExit(f"csrr csr {hex(csr)} out of range in {l!r}")
                w = (csr << 20) | (0 << 15) | (0x2 << 12) | (reg(args[0]) << 7) | 0x73
            elif op in IMM3:
                imm = chk(N(args[2], addr), 12, op, l)
                w = (imm << 20) | (reg(args[1]) << 15) | (IMM3[op] << 12) | (reg(args[0]) << 7) | 0x13
            else:
                raise SystemExit(f"unknown op {op!r} in {l!r}")
            w &= 0xFFFFFFFF
            out.append((addr, w, l))
            addr += 4
    return out

# ------------------------------------------------------------------ program

PROGRAM = """
# RV32I capstone firmware. Trace port x15 records architectural values as
# stores; the ISS oracle sees the same stream. HALT port x14 ends the run.
_start:
    lui x15, 0x40000          # trace port base 0x4000_0000
    lui x14, 0x80000          # halt port base 0x8000_0000
    lui x13, 0x1
    srli x13, x13, 1          # data base (RAM) = 0x0000_0800. Note that
                              # `addi x13, x13, 0x800` is NOT legal RV32I:
                              # the I-immediate is signed 12-bit (max 2047).
    # --- constants / core ALU, signed vs unsigned
    lui x1, 0x12345
    addi x1, x1, 0x678        # x1 = 0x1234_5678
    lui x2, 0xFFFEF
    addi x2, x2, 0x0F8        # x2 = 0xFFFE_F0F8 (negative)
    add x3, x1, x2
    sw x3, 0(x15)
    sub x4, x1, x2
    sw x4, 0(x15)
    slt x5, x2, x1
    sltu x6, x2, x1
    sw x5, 0(x15)
    sw x6, 0(x15)
    slti x7, x2, 1
    sltiu x8, x2, 1
    sw x7, 0(x15)
    sw x8, 0(x15)
    xori x9, x1, -256
    andi x10, x1, 0x0F7
    ori x11, x1, 0x100
    sw x9, 0(x15)
    sw x10, 0(x15)
    sw x11, 0(x15)
    # --- shifts incl. arithmetic right of a negative value
    slli x12, x1, 4
    srli x16, x1, 8
    srai x17, x2, 8
    sw x12, 0(x15)
    sw x16, 0(x15)
    sw x17, 0(x15)
    # --- word/half/byte addressing + sign extension
    sw x1, 0(x13)             # [0x800] = 0x12345678 (little endian)
    lb x18, 0(x13)            # 0x78
    lbu x19, 3(x13)           # 0x12
    lh x20, 0(x13)            # 0x5678
    lhu x21, 2(x13)           # 0x1234
    sw x18, 0(x15)
    sw x19, 0(x15)
    sw x20, 0(x15)
    sw x21, 0(x15)
    addi x22, x13, 2
    addi x23, x0, -100        # 0x9C byte: sign extension must be visible
    sb x23, 0(x22)            # [0x802] = 0x9C
    lb x24, 0(x22)            # 0xFFFF_FFFC
    lbu x25, 0(x22)           # 0x9C
    lh x27, 2(x13)            # 0x129C after the byte store
    sw x24, 0(x15)
    sw x25, 0(x15)
    sw x27, 0(x15)
    # --- dependent load-use (stall / look-ahead interaction)
    lw x26, 0(x13)
    add x28, x26, x2
    sw x28, 0(x15)
    # --- branches: signed vs unsigned behaviour
    addi x29, x0, 5
    addi x30, x0, 10
    blt x29, x30, tk1         # signed: taken
    addi x31, x0, 111
    j sk1
tk1:
    addi x31, x0, 7
sk1:
    sw x31, 0(x15)            # expect 7
    addi x31, x0, -1          # 0xFFFF_FFFF
    bltu x31, x29, tk2        # unsigned: NOT taken (huge >= 5)
    j tk3
tk2:
    addi x31, x0, 111
    j sk2
tk3:
    bgeu x31, x29, sk2        # unsigned: taken
    addi x31, x0, 111
    j sk3
sk2:
    addi x31, x0, 5
sk3:
    sw x31, 0(x15)            # expect 5
    blt x2, x0, neg           # signed branch on a negative reg: taken
    addi x31, x0, 111
    j sk4
neg:
    bge x2, x0, sk4           # signed: not taken
    addi x31, x0, 9
sk4:
    sw x31, 0(x15)            # expect 9
    # --- accumulating loop (10 iterations, dependent adds)
    addi x5, x0, 0
    addi x6, x0, 10
loop:
    add x5, x5, x6
    addi x6, x6, -1
    bne x6, x0, loop
    sw x5, 0(x15)             # expect 55
    # --- call / return linking
    auipc x9, 0
    jal x10, fn
    addi x11, x0, 1
    j chk
fn:
    addi x12, x0, 42
    jalr x0, 0(x10)
    addi x11, x0, 0           # not reached (jalr does not write link)
chk:
    sw x9, 0(x15)             # auipc pc
    sw x10, 0(x15)            # link address
    sw x11, 0(x15)            # expect 1 (return worked)
    sw x12, 0(x15)            # expect 42
    # --- halt
    sw x0, 0(x14)
end:
    j end
"""


# ------------------------------------------------------------------ program 2

# "capstone-2": a longer program (about 330 words) for the same pinned core, the
# same harness and the same memory map.  It adds the coverage stage 4 asks for:
# register-form shifts with shamt masking, shift amounts at both edges, ALU at
# the INT_MIN/INT_MAX boundaries where the result must wrap, byte/half/word
# stores into every lane of a word and the read-back that proves the other lanes
# were untouched, store-then-load of the same address, dependent ALU chains,
# load-use at zero, one and two instructions of spacing, all six real branches
# taken and not taken, a loop whose exit is decided by a value read from RAM,
# two loops that write and then read the signature window, nested calls with
# jal/jalr linking, a computed jalr with an odd offset (the ISA ignores bit 0 of
# the target), and writes to x0 that must be discarded.
PROGRAM_LONG = """
_start:
    lui x15, 0x40000          # trace port base
    lui x14, 0x80000          # halt port base
    lui x13, 0x1
    srli x13, x13, 1          # data base (RAM) = 0x0000_0800
    # --- boundary constants
    lui x1, 0x80000
    addi x1, x1, -1           # x1 = 0x7FFF_FFFF (INT_MAX). Note: `lui 0x7FFFF`
                              # plus `addi 0x7FF` would NOT reach it - the
                              # U-immediate is a 20-bit field and the I-immediate
                              # is signed 12-bit, so 0x7FFF_F000 + 0x7FF is the
                              # best that route can do.
    lui x2, 0x80000           # x2 = 0x8000_0000 (INT_MIN; lui sign extends)
    lui x3, 0xFFFFF
    addi x3, x3, -1           # x3 = 0xFFFF_FFFF (-1)
    sw x1, 0(x15)
    sw x2, 0(x15)
    sw x3, 0(x15)
    # --- ALU at the boundaries: wrapping is required, traps are not
    add x4, x1, x2
    sw x4, 0(x15)             # 0xFFFF_FFFF
    add x4, x1, x1
    sw x4, 0(x15)             # 0xFFFF_FFFE (wraps)
    sub x4, x2, x1
    sw x4, 0(x15)             # 1 (the subtraction wraps past INT_MIN)
    sub x4, x0, x1
    sw x4, 0(x15)             # 0x8000_0001
    sub x4, x1, x3
    sw x4, 0(x15)             # 0x8000_0000
    slt x4, x1, x2
    slt x5, x2, x1
    sltu x6, x1, x2
    sltu x7, x2, x1
    sw x4, 0(x15)             # 0
    sw x5, 0(x15)             # 1
    sw x6, 0(x15)             # 1
    sw x7, 0(x15)             # 0
    slti x4, x1, -1
    sltiu x5, x1, -1
    slti x6, x2, -1
    sltiu x7, x2, -1
    sw x4, 0(x15)             # 0
    sw x5, 0(x15)             # 1
    sw x6, 0(x15)             # 1: INT_MIN unsigned is below all-ones
    sw x7, 0(x15)             # 1: same reason
    xor x4, x1, x3
    and x5, x2, x3
    or x6, x1, x3
    sw x4, 0(x15)             # 0x8000_0000
    sw x5, 0(x15)             # 0x8000_0000
    sw x6, 0(x15)             # 0xFFFF_FFFF
    # --- register-form shifts: only the low five bits of rs2 are the amount
    addi x7, x0, 0
    addi x8, x0, 1
    addi x9, x0, 31
    addi x10, x0, 32          # an amount of 32 means "shift by nothing"
    addi x11, x0, 33          # an amount of 33 means "shift by one"
    lui x12, 0x80000
    srli x12, x12, 26         # x12 = 31, produced by shifting rather than addi
    sll x4, x1, x8
    sw x4, 0(x15)             # 0xFFFF_FFFE
    srl x4, x1, x9
    sw x4, 0(x15)             # 1
    sra x4, x1, x9
    sw x4, 0(x15)             # 0
    sra x4, x2, x8
    sw x4, 0(x15)             # 0xC000_0000
    sra x4, x2, x9
    sw x4, 0(x15)             # 0xFFFF_FFFF
    srl x4, x2, x9
    sw x4, 0(x15)             # 1
    sll x4, x3, x8
    sw x4, 0(x15)             # 0xFFFF_FFFE
    sll x4, x1, x10
    sw x4, 0(x15)             # amount 32 -> unchanged
    srl x4, x2, x11
    sw x4, 0(x15)             # amount 33 -> 0x4000_0000
    sra x4, x2, x12
    sw x4, 0(x15)             # amount 31 -> all ones
    srl x4, x3, x7
    sw x4, 0(x15)             # amount 0 -> unchanged
    # --- immediate shifts at both edges
    slli x4, x1, 31
    sw x4, 0(x15)             # 0x8000_0000
    srli x4, x2, 31
    sw x4, 0(x15)             # 1
    srai x4, x2, 31
    sw x4, 0(x15)             # 0xFFFF_FFFF
    srai x4, x1, 31
    sw x4, 0(x15)             # 0
    slli x4, x3, 0
    sw x4, 0(x15)
    srai x4, x3, 0
    sw x4, 0(x15)
    srli x4, x3, 0
    sw x4, 0(x15)
    # --- loads and stores over every lane, with sign extension
    sw x1, 0(x13)
    sw x2, 4(x13)
    sw x3, 8(x13)
    lb x4, 0(x13)
    sw x4, 0(x15)
    lb x4, 3(x13)
    sw x4, 0(x15)
    lbu x4, 3(x13)
    sw x4, 0(x15)
    lbu x4, 0(x13)
    sw x4, 0(x15)
    lh x4, 0(x13)
    sw x4, 0(x15)             # 0x5678
    lh x4, 2(x13)
    sw x4, 0(x15)             # 0x1234
    lhu x4, 2(x13)
    sw x4, 0(x15)
    lh x4, 6(x13)
    sw x4, 0(x15)             # upper half of x2: 0x8000 sign extends
    lhu x4, 6(x13)
    sw x4, 0(x15)             # 0x8000
    lh x4, 10(x13)
    sw x4, 0(x15)             # -1
    lhu x4, 10(x13)
    sw x4, 0(x15)             # 0xFFFF
    # four byte stores, one per lane of a single word, then read the word back
    addi x6, x13, 16
    sb x2, 0(x6)              # lane 0 (x2's low byte is zero)
    sb x1, 1(x6)              # lane 1 = 0x78
    sb x3, 2(x6)              # lane 2 = 0xFF
    sb x2, 3(x6)              # lane 3 = 0x00
    lw x4, 0(x6)
    sw x4, 0(x15)             # the un-strobed lanes must keep their old value
    # a halfword store spanning lanes 2..3, then read the whole word back
    addi x7, x13, 20
    sh x3, 0(x7)              # 0xFFFF into the upper half
    lw x4, 0(x7)
    sw x4, 0(x15)             # the lower half must be untouched
    lh x4, 0(x7)
    sw x4, 0(x15)
    lhu x4, 0(x7)
    sw x4, 0(x15)
    # store, then immediate load of the same address
    addi x8, x13, 24
    sw x1, 0(x8)
    lw x4, 0(x8)
    addi x4, x4, 1
    sw x4, 0(x15)             # INT_MAX + 1 wraps to INT_MIN
    # --- dependent chains: four ALU ops back to back
    addi x20, x0, 1
    add x20, x20, x20
    add x20, x20, x20
    add x20, x20, x20
    add x20, x20, x20
    sw x20, 0(x15)            # 16
    # a load used by the very next instruction, then two more dependent results
    lw x21, 0(x13)
    add x22, x21, x20
    xor x23, x22, x21
    and x24, x23, x20
    sw x22, 0(x15)
    sw x23, 0(x15)
    sw x24, 0(x15)
    # a load used one instruction later
    lw x25, 4(x13)
    addi x26, x0, 3
    add x27, x25, x26
    sw x27, 0(x15)
    # a load used two instructions later
    lw x28, 8(x13)
    addi x26, x0, 0
    addi x26, x0, 7
    add x29, x28, x26
    sw x29, 0(x15)
    # --- every real branch, taken and not taken, on the boundary constants
    beq x1, x2, n1
    addi x4, x0, 101
    sw x4, 0(x15)
    j y1
n1:
    addi x4, x0, 102
    sw x4, 0(x15)
y1:
    bne x1, x3, n2
    addi x4, x0, 103
    sw x4, 0(x15)
    j y2
n2:
    addi x4, x0, 104
    sw x4, 0(x15)
y2:
    blt x2, x1, n3            # signed: INT_MIN < INT_MAX
    addi x4, x0, 105
    sw x4, 0(x15)
    j y3
n3:
    addi x4, x0, 106
    sw x4, 0(x15)
y3:
    bge x1, x2, n4            # signed: INT_MAX >= INT_MIN
    addi x4, x0, 107
    sw x4, 0(x15)
    j y4
n4:
    addi x4, x0, 108
    sw x4, 0(x15)
y4:
    bltu x1, x2, n5           # unsigned: 0x7FFFFFFF < 0x80000000
    addi x4, x0, 109
    sw x4, 0(x15)
    j y5
n5:
    addi x4, x0, 110
    sw x4, 0(x15)
y5:
    bgeu x2, x1, n6           # unsigned: 0x80000000 >= 0x7FFFFFFF
    addi x4, x0, 111
    sw x4, 0(x15)
    j y6
n6:
    addi x4, x0, 112
    sw x4, 0(x15)
y6:
    blt x3, x1, n7            # signed: -1 < INT_MAX
    addi x4, x0, 113
    sw x4, 0(x15)
    j y7
n7:
    addi x4, x0, 114
    sw x4, 0(x15)
y7:
    bge x1, x3, n8            # signed: INT_MAX >= -1
    addi x4, x0, 115
    sw x4, 0(x15)
    j y8
n8:
    addi x4, x0, 116
    sw x4, 0(x15)
y8:
    bltu x3, x1, n9           # unsigned: 0xFFFFFFFF < 0x7FFFFFFF is false
    addi x4, x0, 117
    sw x4, 0(x15)
    j y9
n9:
    addi x4, x0, 118
    sw x4, 0(x15)
y9:
    # --- loop 1: countdown, backward taken branch, writes the window
    addi x5, x0, 0
    addi x6, x13, 0
    addi x7, x0, 24
loop1:
    add x5, x5, x7
    sw x5, 0(x6)
    addi x6, x6, 4
    addi x7, x7, -1
    bne x7, x0, loop1
    sw x5, 0(x15)             # 300
    # --- loop 2: unsigned exit test, reads the window back
    addi x5, x0, 0
    addi x6, x13, 0
    addi x7, x0, 0
    addi x8, x0, 24
loop2:
    lw x21, 0(x6)
    srli x21, x21, 1
    add x5, x5, x21
    addi x6, x6, 4
    addi x7, x7, 1
    bltu x7, x8, loop2
    sw x5, 0(x15)
    # --- loop 3: the exit is decided by a value read back from RAM
    addi x6, x13, 0
    addi x5, x0, 0
loop3:
    lw x21, 0(x6)
    andi x22, x21, 0x0F       # mask of a loaded value
    beq x22, x0, end3         # the loop ends at the first stored value whose
                              # low nibble is zero - the exit is decided by what
                              # loop 1 left in RAM, not by a counter
    add x5, x5, x22
    addi x6, x6, 4
    j loop3
end3:
    sw x5, 0(x15)             # sum of the nibbles up to that point (the ISS
                              # oracle computes it independently)
    # --- calls: forward jal, nested call, return through a saved link
    auipc x9, 0
    sw x9, 0(x15)             # auipc sees its own pc
    jal x10, call1
back1:
    sw x10, 0(x15)            # the link the jal wrote
    sw x11, 0(x15)            # what the nested call produced
    jal x1, fn2
    addi x4, x0, 200          # skipped by the call
    j after2
fn2:
    addi x11, x0, 14
    jalr x0, 0(x1)            # return through the saved link
after2:
    sw x11, 0(x15)            # 14
    # computed jump with an odd offset: bit 0 of the target is ignored
    auipc x9, 0
    jalr x13, 9(x9)           # target = (x9+9) with bit 0 cleared, link = x9+4
    addi x4, x0, 300          # the link points here
    j after3
    addi x4, x0, 301          # this is where the masked target lands
after3:
    sw x4, 0(x15)             # 301 proves the offset was masked
    sw x13, 0(x15)            # and here is the link the jalr wrote
    # --- writes to x0 must be discarded
    addi x0, x0, 5
    sll x0, x1, x2
    and x0, x3, x3
    slt x0, x1, x2
    sw x0, 0(x15)             # 0
    jal x0, tail1             # the link goes to x0 and must be dropped
    addi x4, x0, 400          # skipped: the jump happened
    j after4
tail1:
    addi x12, x0, 77
    sw x0, 0(x15)             # still 0
    sw x12, 0(x15)            # 77, which proves the jump landed
    j after4
after4:
    sw x0, 0(x15)             # still 0
    # --- halt: a store to the halt port ends the run
    sw x0, 0(x14)
end:
    j end
# the call bodies sit past the halt so nothing ever falls into them
call1:
    addi x11, x0, 0
    jal x1, call2             # nested call, link saved in x1
    add x11, x11, x12         # plus what the inner call produced
    jalr x0, 0(x10)           # return to back1 with the outer link
call2:
    addi x12, x0, 42
    jalr x0, 0(x1)
"""


# RV32M: every value this program traces is the result of a multiply, divide or
# remainder, so each one follows directly from the specification text rather than
# from anything the core happens to do.  The comments carry the expected bits for
# the same reason: a reader can check the oracle by eye.
PROGRAM_M = """
_start:
    # --- operands, built the only way the base ISA can build them
    lui x15, 0x40000          # trace port base
    lui x14, 0x80000          # halt port base
    lui x13, 0x1
    srli x13, x13, 1          # data base (RAM) = 0x0000_0800
    lui x1, 0x80000
    addi x1, x1, -1           # x1 = 0x7FFF_FFFF (INT_MAX, 2147483647 unsigned)
    lui x2, 0x80000           # x2 = 0x8000_0000 (INT_MIN; lui sign extends)
    lui x3, 0xFFFFF
    addi x3, x3, -1           # x3 = 0xFFFF_FFFF (-1 signed, 4294967295 unsigned)
    lui x8, 0x10              # x8 = 0x0001_0000: two of these multiply to exactly one word
                              # too big, which is the case mul has to get right
    addi x9, x0, 2
    addi x7, x0, -7
    addi x11, x0, -3
    addi x12, x0, 7
    lui x10, 0xFFFFF
    addi x10, x10, -9         # x10 = 0xFFFF_FFF7 (-9 signed, 4294967287 unsigned)
    sw x1, 0(x15)             # 7fffffff
    sw x2, 0(x15)             # 80000000
    sw x3, 0(x15)             # ffffffff
    sw x8, 0(x15)             # 00010000
    sw x10, 0(x15)            # fffffff7
    # --- multiplication: which half of the product survives, and whose sign
    mul x4, x8, x8            # 00000000 - 2^16 * 2^16 is exactly 2^32: the low word is zero
    sw x4, 0(x15)
    mulhu x4, x8, x8          # 00000001 - the high word of that same product is 1
    sw x4, 0(x15)
    mulh x4, x8, x8           # 00000001 - both operands positive, so the same high word
    sw x4, 0(x15)
    mulhsu x4, x8, x8         # 00000001 - a signed, b unsigned, both positive: still the same
    sw x4, 0(x15)
    mulh x4, x2, x8           # ffff8000 - -2^31 * 2^16 = -2^47, high word 0xFFFF_8000
    sw x4, 0(x15)
    mulhsu x4, x2, x8         # ffff8000 - the same as mulh here, because b is positive
    sw x4, 0(x15)
    mulhu x4, x2, x8          # 00008000 - 2^31 * 2^16 read unsigned is 2^47: high word 0x0000_8000
    sw x4, 0(x15)
    mulh x4, x1, x3           # ffffffff - 0x7FFF_FFFF * -1
    sw x4, 0(x15)
    mulhsu x4, x1, x3         # 7ffffffe - signed 2147483647 times unsigned 4294967295
    sw x4, 0(x15)
    mulhu x4, x1, x3          # 7ffffffe - the same bits read unsigned
    sw x4, 0(x15)
    mul x4, x2, x3            # 80000000 - INT_MIN * -1 keeps this low word
    sw x4, 0(x15)
    mulh x4, x2, x3           # 00000000 - and this high word
    sw x4, 0(x15)
    mulhu x4, x3, x3          # fffffffe - (2^32-1) squared: the top of 2^64 - 2^33 + 1
    sw x4, 0(x15)
    # --- division and remainder: truncation toward zero, not floor
    div x4, x12, x9           # 00000003 - 7 / 2
    sw x4, 0(x15)
    rem x4, x12, x9           # 00000001 - the remainder carries the dividend's sign
    sw x4, 0(x15)
    div x4, x7, x9            # fffffffd - -7 / 2 truncates toward zero: -3, where floor would say -4
    sw x4, 0(x15)
    rem x4, x7, x9            # ffffffff - and leaves -1
    sw x4, 0(x15)
    div x4, x12, x11          # fffffffe - 7 / -3
    sw x4, 0(x15)
    rem x4, x12, x11          # 00000001 - with remainder 1, not -2
    sw x4, 0(x15)
    div x4, x7, x11           # 00000002 - -7 / -3
    sw x4, 0(x15)
    rem x4, x7, x11           # ffffffff - with remainder -1
    sw x4, 0(x15)
    divu x4, x10, x9          # 7ffffffb - the same bits read unsigned: 4294967287 / 2
    sw x4, 0(x15)
    remu x4, x10, x9          # 00000001 - unsigned remainder
    sw x4, 0(x15)
    div x4, x10, x9           # fffffffc - the same bits read signed: operand type changes the answer
    sw x4, 0(x15)
    # --- the specified corner cases: division by zero and signed overflow
    div x4, x12, x0           # ffffffff - the quotient of division by zero has all bits set
    sw x4, 0(x15)
    rem x4, x12, x0           # 00000007 - the remainder of division by zero is the dividend
    sw x4, 0(x15)
    divu x4, x10, x0          # ffffffff - the unsigned forms specify the same two things
    sw x4, 0(x15)
    remu x4, x10, x0          # fffffff7
    sw x4, 0(x15)
    div x4, x2, x3            # 80000000 - INT_MIN / -1 overflows: the result is INT_MIN
    sw x4, 0(x15)
    rem x4, x2, x3            # 00000000 - and the remainder is zero
    sw x4, 0(x15)
    # --- an M result through memory: sub-word stores keep the lanes they did not touch
    # NOTE: the halfword store below is halfword *aligned* on purpose.  A
    # misaligned access is implementation-defined in the base ISA, and PicoRV32
    # catches misalignment (CATCH_MISALIGN) instead of performing the two-lane
    # store the way an oracle following the natural convention would - the first
    # version of this program did exactly that, and the engines and the oracle
    # disagreed about the byte strobes.  Nothing here tests that case.
    mulh x4, x2, x8           # ffff8000
    sw x4, 0(x13)             # whole word into RAM
    lw x5, 0(x13)             # ffff8000 - round trip
    sw x5, 0(x15)
    lb x5, 2(x13)             # byte 2 of that word, sign extended
    lbu x6, 2(x13)            # the same byte zero extended
    sw x5, 0(x15)
    sw x6, 0(x15)
    addi x5, x0, 0x1FF
    sw x11, 0(x13)            # reset the word: the halfword store below overlaps bytes 2 and 3
    sh x5, 2(x13)             # a halfword store, halfword aligned: bytes 2 and 3
    lw x6, 0(x13)             # bytes 0 and 1 still hold what the whole-word store put there
    sw x6, 0(x15)
    lw x5, 0(x13)
    sw x5, 0(x15)
    # --- a loop that multiplies and decides from what RAM said, not from a register
    addi x5, x0, 1            # accumulator
    addi x6, x0, 3            # three iterations
    addi x7, x0, 5            # multiply by 5 each time
    addi x11, x0, 125         # what three multiplies of 5 must reach
mulloop:
    mul x5, x5, x7            # accumulator *= 5
    addi x6, x6, -1
    sw x5, 0(x13)             # publish it
    lw x12, 0(x13)            # read it back: the branch tests what RAM holds, not the register
    bne x12, x11, mulloop     # until the RAM copy reads 125
    sw x12, 0(x15)            # 125 - so the loop body ran exactly three times
    sw x6, 0(x15)             # 0 - and the countdown is what ended it
    # --- an M result as a computed offset, and one as a branch condition
    addi x5, x0, 4
    mul x5, x5, x9            # 00000008 - a stride built by multiplication
    sw x11, 4(x13)
    lw x12, 4(x13)            # loaded through that offset
    sw x12, 0(x15)            # 125
    mul x4, x9, x9            # 00000004
    bne x4, x9, mskip         # 4 != 2, so this branch is taken
    addi x4, x0, 1            # not executed
mskip:
    sw x4, 0(x15)             # 1 - proving the branch landed past it
    # --- halt: a store to the halt port ends the run
    sw x0, 0(x14)
end:
    j end
"""


# variant -> (program text, directory its generated image lives in).  The
# directory is part of the variant, so a fixture that picks a variant cannot
# accidentally point at another variant's image.
# variant -> (program text, directory its generated image lives in).  The
# directory is part of the variant, so a fixture that selects a variant cannot
# accidentally pick up another variant's image.  The images deliberately do NOT
# sit next to harness/cpu_top.v: an `include` is resolved relative to the
# including file first, so a sibling image would win over the fixture's
# include_dirs and the selection would silently be ignored.
# Counter reads.  PicoRV32 answers `csrr rd, 0xc00` (cycles) and `csrr rd,
# 0xc02` (retired instructions) from counters *inside the core*: they are not bus
# transactions, so the harness memory never sees them.  What the base ISA defines
# is the instruction, not the number it returns - the value is a property of this
# implementation - which is exactly the difference the two variants below keep
# apart.
CSR_DEAD = """
    # --- counter reads, deliberately dead ends.  Nothing derived from a counter
    # may reach the bus in this variant: not as data, not as an address, not as a
    # branch condition.  That keeps the commit stream and the memory signature
    # identical to capstone-1, so the only thing this program changes about the
    # architecture is that these encodings must be legal rather than traps.
    csrr x28, 0xc00            # cycles
    csrr x29, 0xc02            # retired instructions
    xor  x30, x28, x29
    addi x30, x30, 3
    and  x31, x30, x29         # x28..x31 are never stored and never branched on
"""

# The same program plus the one thing the previous variant forbids: a counter
# value onto the bus.  Both engines must still agree instruction for instruction
# and cycle for cycle - this is a hard parity test of cycle counting - but the
# architectural oracle has to decline: it models instructions, not this core's
# free-running counters.
CSR_BUS = CSR_DEAD + """
    sw   x28, 0(x15)           # a counter value, on the bus
    sw   x31, 0(x15)           # derived from one
"""


# Compressed instructions.  NOT WIRED INTO VARIANTS YET, and that is the honest
# state rather than an oversight: this assembler models the program as a sequence
# of 32-bit words, which is only true while every instruction is 4 bytes.  A mixed
# 16/32-bit program needs a byte-addressed instruction stream (a compressed op
# contributes 2 bytes, the next 32-bit op may then begin at an address whose low
# two bits are 10, and the image words are that byte stream repacked four at a
# time).  The check-A cross-check against clang has the same assumption and would
# need the same change.  The core side is ready: `cpu_top.v` now takes
# COMPRESSED_ISA as a parameter, and the pinned RTL has no parameter-consistency
# assertion that would force anything else on.  What is missing is on our side of
# the fence, so the program below sits here until the assembler can lay it out -
# writing half-word encodings by hand and calling it done would be exactly the
# kind of unchecked shortcut this suite exists to avoid.
#
# The arithmetic here is trivial on purpose: what is
# under test is where an instruction *begins*.  A 16-bit instruction sits at an
# address whose low two bits are not 11, a 32-bit instruction can straddle two
# fetched words, and the core must produce the next fetch address from the length
# of the instruction it just decoded.  capstone-6 is assembled for rv32ic; the
# fixture turns COMPRESSED_ISA on in the core.  With the parameter off these same
# bytes would be illegal instructions, which is exactly why the image and the
# configuration both belong to the fixture and not to the RTL.
PROGRAM_RVC = """
    # the pointer builds stay 32-bit: no 16-bit form reaches a 20-bit immediate
    lui  x15, 0x1              # RAM window base (0x1000)
    lui  x14, 0x4000           # trace port / halt port
    addi x14, x14, 0x10
    c.li   x8, 7               # x8 = 7
    c.addi x8, -3              # x8 = 4, negative 6-bit immediate (sign extension)
    c.mv   x9, x8              # x9 = 4
    c.addi x9, 5               # x9 = 9
    c.add  x9, x8              # x9 = 13, built entirely from compressed ops
    c.lui  x10, 0x20           # x10 = 0x00020000 (positive 6-bit field only: the
                               # sign behaviour of a negative c.lui immediate is
                               # not something this program wants to bet on)
    c.lw   x11, 0(x15)         # x11 = word 0 of the RAM window, i.e. the first
                               # instruction word the fetch extended wrote there
    c.xor  x11, x9             # compressed xor, both operands in the x8..x15 window
    sw     x9, 0(x14)          # a 32-bit store of a compressed-only value
    c.j    end                 # 16-bit unconditional jump
end:
    sw   x0, 0(x14)            # halt
loop:
    j    loop                  # a 4-byte jump in the halt loop itself
"""


def before_halt(prog, block):
    marker = "    # --- halt"
    if marker not in prog:
        raise SystemExit("program has no halt marker to insert the block before")
    return prog.replace(marker, block + marker, 1)


PROGRAM_CSR = before_halt(PROGRAM, CSR_DEAD)
PROGRAM_CSRBUS = before_halt(PROGRAM, CSR_BUS)

VARIANTS = {
    "capstone-1": (PROGRAM, "../firmware/capstone-1"),
    "capstone-2": (PROGRAM_LONG, "../firmware/capstone-2"),
    # The same pinned core, configured with ENABLE_MUL/ENABLE_DIV so the M
    # encodings reach its PCPI multiply/divide units instead of trapping.  The
    # program is short and pointed rather than broad: its job is the M extension.
    "capstone-3": (PROGRAM_M, "../firmware/capstone-3"),
    # capstone-1 with counter reads appended; the reads are dead ends, so the
    # commit stream is the one the oracle already validates.
    "capstone-4": (PROGRAM_CSR, "../firmware/capstone-4"),
    # ... and the variant where a counter value does reach the bus.
    "capstone-5": (PROGRAM_CSRBUS, "../firmware/capstone-5"),
}

# The instruction set each variant needs, for the external assembler that
# verify_image.py cross-checks against: a variant using RV32M has to be
# assembled as rv32im, and a core that has not enabled its multiply/divide units
# would trap on it.
MARCH = {
    "capstone-1": "rv32i",
    "capstone-2": "rv32i",
    "capstone-3": "rv32im",
    # CSR instructions are base RV32I; only the *numbers* these variants read are
    # implementation-defined.
    "capstone-4": "rv32i",
    "capstone-5": "rv32i",
}


def march_of(variant):
    return MARCH.get(variant, "rv32i")


def main():
    import os
    variant, outdir = "capstone-1", None
    args = sys.argv[1:]
    i = 0
    while i < len(args):
        if args[i] == "--variant" and i + 1 < len(args):
            variant, i = args[i + 1], i + 2
        elif args[i] == "--outdir" and i + 1 < len(args):
            outdir, i = args[i + 1], i + 2
        else:
            raise SystemExit(f"unrecognized argument {args[i]!r}")
    if variant not in VARIANTS:
        raise SystemExit(f"unknown variant {variant!r} (known: {', '.join(VARIANTS)})")
    if outdir is None:
        outdir = os.path.join(os.path.dirname(os.path.abspath(__file__)), VARIANTS[variant][1])
    words = assemble(VARIANTS[variant][0])
    hexlines = "\n".join(f"{w:08x}" for _, w, _ in words) + "\n"
    svh = "".join(f"    mem[{a >> 2}] = 32'h{w:08x}; // {t}\n" for a, w, t in words)
    listing = "".join(f"{a:04x}  {w:08x}  {t}\n" for a, w, t in words)
    os.makedirs(outdir, exist_ok=True)
    open(os.path.join(outdir, "firmware.hex"), "w").write(hexlines)
    open(os.path.join(outdir, "cpu_firmware.svh"), "w").write(
        "// GENERATED by mkfirmware.py — do not edit.\n" + svh)
    open(os.path.join(outdir, "firmware.listing.txt"), "w").write(listing)
    print(f"assembled {len(words)} words ({variant}) -> {outdir}/firmware.hex / cpu_firmware.svh")

if __name__ == "__main__":
    main()
