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
            elif op in R33:
                f3, f7 = R33[op]
                w = (f7 << 25) | (reg(args[2]) << 20) | (reg(args[1]) << 15) | (f3 << 12) | (reg(args[0]) << 7) | 0x33
            elif op in R33SH:
                f3, f7 = R33SH[op]
                sh = chk(num(args[2]), 6, op, l)  # RV32I shift amount: 0..31
                if not 0 <= sh <= 31:
                    raise SystemExit(f"{op} shift amount {sh} out of range [0,31] in {l!r}")
                w = (f7 << 25) | (sh << 20) | (reg(args[1]) << 15) | (f3 << 12) | (reg(args[0]) << 7) | 0x13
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


def main():
    words = assemble(PROGRAM)
    hexlines = "\n".join(f"{w:08x}" for _, w, _ in words) + "\n"
    svh = "".join(f"    mem[{a >> 2}] = 32'h{w:08x}; // {t}\n" for a, w, t in words)
    listing = "".join(f"{a:04x}  {w:08x}  {t}\n" for a, w, t in words)
    open("firmware.hex", "w").write(hexlines)
    open("cpu_firmware.svh", "w").write(
        "// GENERATED by mkfirmware.py — do not edit.\n" + svh)
    open("firmware.listing.txt", "w").write(listing)
    print(f"assembled {len(words)} words -> firmware.hex / cpu_firmware.svh")


if __name__ == "__main__":
    main()
