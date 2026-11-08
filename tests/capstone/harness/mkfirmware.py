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


# ------------------------------------------------------- compressed (16-bit) forms
#
# These are the RISC-V "C" extension formats.  The bit layouts were read off clang's
# encodings of single-form probe programs, and every form is re-checked at build time
# by check E in verify_image.py: that check encodes a matrix of operands with *this*
# code and asks capstone - a separate decoder - to name the instruction and operands
# back.  A wrong bit layout is therefore a build failure, not a fixture that passes
# for the wrong reason.  The *semantics* (what each encoding expands to) live on the
# oracle side in riscv_iss.py and come from the specification, not from here.

CR_F6_MV, CR_F6_ADD = 0b100001, 0b100100


def creg(t, line):
    """A register in the compressed x8..x15 window, returned as its 3-bit index."""
    n = reg(t)
    if not 8 <= n <= 15:
        raise SystemExit(f"{t} must be x8..x15 for the compressed form in {line!r}")
    return n - 8


def c_addi(rd, imm, line):
    if rd == 0:
        raise SystemExit(f"c.addi x0 is a HINT/nop encoding, not a real instruction: {line!r}")
    chk(imm, 6, "c.addi", line)
    return (0b000 << 13) | ((((imm >> 5) & 1) << 12)) | (rd << 7) | ((imm & 0x1F) << 2) | 0b01


def c_li(rd, imm, line):
    if rd == 0:
        raise SystemExit(f"c.li x0 is a HINT encoding: {line!r}")
    chk(imm, 6, "c.li", line)
    # funct3 = 010: c.li is `li rd, imm`, i.e. addi rd, x0, imm - a *different*
    # operation from c.addi (which adds to rd itself), and the encodings differ
    # only in funct3, so an off-by-one here silently changes what the program does.
    return (0b010 << 13) | ((((imm >> 5) & 1) << 12)) | (rd << 7) | ((imm & 0x1F) << 2) | 0b01


def c_lui(rd, imm, line):
    # Only the positive 1..31 field is accepted.  The assembler also allows a
    # negative 6-bit field ([0xfffe0,0xfffff] as it prints the range), and how that
    # sign interacts with lui's zero-extension is a question this program does not
    # need to answer; refusing it is cheaper than being wrong about it.
    chk(imm, 6, "c.lui", line)
    if not 1 <= imm <= 31:
        raise SystemExit(f"c.lui immediate {imm} must be 1..31 here (see comment): {line!r}")
    if rd in (0, 2):
        raise SystemExit(f"c.lui rd must not be x0 (HINT) or x2 (that slot is c.addi16sp): {line!r}")
    return (0b011 << 13) | ((((imm >> 5) & 1) << 12)) | (rd << 7) | ((imm & 0x1F) << 2) | 0b01


def c_mv(rd, rs2, line):
    if rd == 0 or rs2 == 0:
        raise SystemExit(f"c.mv with x0 is a HINT encoding (c.nop is c.addi x0,0): {line!r}")
    return (CR_F6_MV << 10) | (rd << 7) | (rs2 << 2) | 0b10


def c_add(rd, rs2, line):
    if rs2 == 0:
        # funct6 = 100101 with rs2 = x0 is c.jalr rd, not an add.  Accepting it would
        # emit a jump that the source never asked for; check E caught this by asking
        # capstone what the bytes meant.
        raise SystemExit(f"c.add with x0 encodes as c.jalr, not an add: {line!r}")
    return (CR_F6_ADD << 10) | (rd << 7) | (rs2 << 2) | 0b10


CFUNCT2 = {"c.xor": 0b01, "c.or": 0b10, "c.and": 0b11}


def c_r3(op, rd, rs2, line):
    """c.xor / c.or / c.and: both operands confined to the x8..x15 window."""
    return ((0b100 << 13) | (0b011 << 10) | (creg(rd, line) << 7)
            | (CFUNCT2[op] << 5) | (creg(rs2, line) << 2) | 0b01)


def c_lw(rd, off, rs1, line):
    """CISS format: the 7-bit byte offset is spread over five separate bits."""
    if not 0 <= off <= 124 or off & 3:
        raise SystemExit(f"c.lw offset {off} must be a multiple of 4 in 0..124: {line!r}")
    return ((0b010 << 13) | (((off >> 5) & 1) << 12) | (((off >> 3) & 3) << 10)
            | (creg(rs1, line) << 7) | (((off >> 2) & 1) << 6) | (((off >> 6) & 1) << 5)
            | (creg(rd, line) << 2))


def c_sw(rs2, off, rs1, line):
    if not 0 <= off <= 124 or off & 3:
        raise SystemExit(f"c.sw offset {off} must be a multiple of 4 in 0..124: {line!r}")
    return ((0b110 << 13) | (((off >> 5) & 1) << 12) | (((off >> 3) & 3) << 10)
            | (creg(rs1, line) << 7) | (((off >> 2) & 1) << 6) | (((off >> 6) & 1) << 5)
            | (creg(rs2, line) << 2))


def c_j(off, line):
    """CJ format: the 12-bit signed byte offset is permuted, not reversed."""
    chk(off, 12, "c.j", line)
    if off & 1:
        raise SystemExit(f"c.j offset must be even: {line!r}")
    f = ((((off >> 11) & 1) << 10) | (((off >> 4) & 1) << 9) | (((off >> 9) & 1) << 8)
         | (((off >> 8) & 1) << 7) | (((off >> 10) & 1) << 6) | (((off >> 6) & 1) << 5)
         | (((off >> 7) & 1) << 4) | (((off >> 1) & 7) << 1) | ((off >> 5) & 1))
    return (0b101 << 13) | (f << 2) | 0b01


def assemble(src, labels_out=None):
    """Returns [(addr, size, value, text)] - one entry per *instruction*, where size
    is 2 or 4.  A program mixing 16- and 32-bit instructions is not a list of words:
    a compressed op contributes two bytes, and the following 32-bit op can then begin
    at an address whose low two bits are 10.  The image words the harness loads are
    recovered from that byte stream by image_bytes()/image_words() below, so the
    address of every instruction is the real one and pc-relative offsets are computed
    against it."""
    out = []  # (addr, size, value, text)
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
            if ":" in l.split()[0] and l.split()[0].endswith(":"):
                # `L0: c.j L1` on one line, the way clang's assembler takes it.  The
                # label is defined by the address of the instruction that follows it,
                # so it is recorded before the instruction is laid out.
                lab, rest = l.split(":", 1)
                labels[lab] = addr
                l = rest.strip()
                if not l:
                    continue
            parts = l.replace(",", " ").split()
            op, args = parts[0], parts[1:]
            w, sz = None, 4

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
            elif op == "csrrw":
                # csrrw rd, csr, rs1 (funct3=1).  This core implements no CSR writes at
                # all - only the read-only counter CSRs - which is what the CATCH_ILLINSN
                # pair is about.  It is still a legal RV32I/Zicsr encoding, so clang
                # assembles it and capstone names it: "unimplemented here" is a property
                # of this core, not a malformed word.
                csr = N(args[1], addr)
                if not 0 <= csr <= 0xFFF:
                    raise SystemExit(f"csrrw csr {hex(csr)} out of range in {l!r}")
                w = (csr << 20) | (reg(args[2]) << 15) | (1 << 12) | (reg(args[0]) << 7) | 0x73
            elif op == "csrr":
                # `csrr rd, csr` is the read-only form: CSRRS with rs1=x0.  The
                # csr operand is the 12-bit number, not a name, because the
                # counter numbers below are PicoRV32's own and a name would
                # invite the reader to think the base ISA defines their value.
                csr = N(args[1], addr)
                if not 0 <= csr <= 0xFFF:
                    raise SystemExit(f"csrr csr {hex(csr)} out of range in {l!r}")
                w = (csr << 20) | (0 << 15) | (0x2 << 12) | (reg(args[0]) << 7) | 0x73
            elif op == "c.li":
                w, sz = c_li(reg(args[0]), N(args[1], addr), l), 2
            elif op == "c.addi":
                w, sz = c_addi(reg(args[0]), N(args[1], addr), l), 2
            elif op == "c.lui":
                w, sz = c_lui(reg(args[0]), N(args[1], addr), l), 2
            elif op == "c.mv":
                w, sz = c_mv(reg(args[0]), reg(args[1]), l), 2
            elif op == "c.add":
                w, sz = c_add(reg(args[0]), reg(args[1]), l), 2
            elif op in CFUNCT2:
                w, sz = c_r3(op, args[0], args[1], l), 2
            elif op == "c.lw":
                rest = " ".join(args[1:]).replace("(", " + ").replace(")", "").split("+")
                w, sz = c_lw(args[0], N(rest[1 - 1]) if len(rest) > 1 else 0,
                             rest[1].strip(), l), 2
            elif op == "c.sw":
                rest = " ".join(args[1:]).replace("(", " + ").replace(")", "").split("+")
                w, sz = c_sw(args[0], N(rest[0]) if len(rest) > 1 else 0,
                             rest[1].strip(), l), 2
            elif op in PCPI7:
                w = pcpi(op, args)
            elif op in CUSTOM7:
                w = custom(op, args)
            elif op == "c.j":
                w, sz = c_j(N(args[0], addr) - addr, l), 2
            elif op in IMM3:
                imm = chk(N(args[2], addr), 12, op, l)
                w = (imm << 20) | (reg(args[1]) << 15) | (IMM3[op] << 12) | (reg(args[0]) << 7) | 0x13
            else:
                raise SystemExit(f"unknown op {op!r} in {l!r}")
            w &= 0xFFFFFFFF if sz == 4 else 0xFFFF
            if w == 0:
                raise SystemExit(f"assembled to all-zero encoding, which is not a valid "
                                 f"instruction: {l!r}")
            out.append((addr, sz, w, l))
            addr += sz
    if labels_out is not None:
        # The label->address table is computed here, as part of the real layout.  A
        # check that needs a label's address asks for it rather than re-deriving an
        # address by counting bytes somewhere else.
        labels_out.update(labels)
    return out


def image_bytes(instrs):
    """The program as bytes, little endian, in address order.  Every instruction must
    follow the previous one without a gap: this assembler emits no padding, and an
    address that disagrees with its position in the stream means the layout or a label
    moved between the two passes."""
    buf = bytearray()
    for addr, size, val, text in instrs:
        if len(buf) != addr:
            raise SystemExit(f"instruction at {addr:04x} is at byte offset {len(buf):04x}: "
                             f"the layout is not dense (check labels/passes): {text!r}")
        buf += val.to_bytes(size, "little")
    return bytes(buf)


def hex_text(instrs):
    """firmware.hex: one image word per line.  Both the generator and check D call
    these writers, so the artifacts and the check that they are up to date cannot
    drift apart (they used to duplicate the format strings, which is how a stale
    image could survive a format change)."""
    return "\n".join(f"{w:08x}" for w in image_words(instrs)) + "\n"


def svh_text(instrs):
    return ("// GENERATED by mkfirmware.py — do not edit.\n"
            + "".join(f"    mem[{i}] = 32'h{w:08x};\n"
                      for i, w in enumerate(image_words(instrs))))


def listing_text(instrs):
    out = "".join(f"{a:04x}  {v:0{sz * 2}x}  [{sz * 8:02d}-bit]  {t}\n"
                  for a, sz, v, t in instrs)
    out += "\n# image words (the byte stream four bytes per word, last word zero-padded)\n"
    out += "".join(f"{i * 4:04x}  {w:08x}\n" for i, w in enumerate(image_words(instrs)))
    return out


def image_words(instrs):
    """Image words for the harness memory: the byte stream, four bytes per word,
    little endian, the final word zero-padded.  With every instruction 32-bit this is
    exactly the old per-instruction word list; with compressed instructions two
    instructions share a word and the padding can be non-zero-free only if the program
    ends on a word boundary, which the callers state explicitly."""
    data = image_bytes(instrs)
    if len(data) % 4:
        data += b"\x00" * (4 - len(data) % 4)
    return [int.from_bytes(data[i:i + 4], "little") for i in range(0, len(data), 4)]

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
    lui  x15, 0x40000          # trace port base 0x4000_0000 (imm > 31: no 16-bit form)
    lui  x14, 0x80000          # halt port base 0x8000_0000  (same)
    lui  x12, 0x1
    addi x12, x12, -0x800      # x12 = 0x0000_0800 data base.  x12 is deliberately in
                               # the x8..x15 window, which c.lw and c.sw require of a
                               # base register; x14/x15 are kept outside it on purpose
                               # so the halt store stays 32-bit.
    c.li   x8, 7               # x8 = 7
    c.addi x8, -3              # x8 = 4, negative 6-bit immediate (sign extension)
    c.mv   x9, x8              # x9 = 4
    c.addi x9, 5               # x9 = 9
    c.add  x9, x8              # x9 = 13, built entirely from compressed arithmetic
    c.lui  x10, 0x8            # x10 = 0x0000_8000
    c.sw   x10, 0(x12)         # RAM[0x800] = 0x00008000, written *by* a compressed store
    lw     x11, 0(x12)         # read it back with a 32-bit load
    sw     x11, 0(x15)         # commit 1 = 0x00008000: a compressed store, seen by the
                               # rest of the ISA rather than only by itself
    c.lw   x11, 0(x12)         # compressed read of the same word
    c.xor  x11, x9             # 0x8000 ^ 13 = 0x0000800d
    sw     x11, 0(x15)         # commit 2 = 0x0000800d: compressed load and compressed
                               # arithmetic compose; neither result is a constant
    c.sw   x9, 4(x12)          # RAM[0x804] = 13, a second compressed store
    c.lw   x11, 4(x12)         # compressed read of it
    c.add  x11, x10            # 13 + 0x8000 = 0x0000800d, a different route to it
    sw     x11, 0(x15)         # commit 3 = 0x0000800d
    c.lw   x11, 0(x12)         # the first compressed store must still be there
    sw     x11, 0(x15)         # commit 4 = 0x00008000
    sw     x9, 0(x15)          # commit 5 = 13: the compressed-built value, via 32-bit store
    c.j    end                 # 16-bit unconditional jump
end:
    sw   x0, 0(x14)            # halt: x0 is outside the compressed window, so this
                               # store has no 16-bit form and stays 32-bit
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

# PicoRV32's interrupt instructions live in the custom-0 opcode space (opcode
# 0x0B, funct7 in insn[31:25]).  NO SPECIFICATION DEFINES THEM: the RISC-V priv
# spec's machine-mode interface - mstatus/mie/mip/mtvec/mepc/mcause/mret - does
# not exist anywhere in this core.  The encodings below are read off the pinned
# decoder, so a fixture that uses them has no architectural oracle: what it can
# and does check is that Icarus and svboard behave identically.
CUSTOM0 = 0x0B
CUSTOM7 = {
    "getq":    0b0000000,
    "setq":    0b0000001,
    "retirq":  0b0000010,
    "maskirq": 0b0000011,
    "waitirq": 0b0000100,
    "timer":   0b0000101,
}


def custom(op, args):
    """custom-0 interrupt instruction: insn[31:25]=funct7, [11:7]=rd, [19:15]=rs1.
    Which fields the core uses is the core's business; fields it ignores hold
    whatever the source asked for, and `retirq` has none (the core supplies its
    own source register for the saved return address)."""
    a = [reg(x) for x in args]
    if op == "retirq":
        if a:
            raise SystemExit("retirq takes no registers here")
        rd = rs1 = 0
    else:
        rd = a[0] if a else 0
        rs1 = a[1] if len(a) > 1 else (a[0] if a else 0)
    if rd > 31 or rs1 > 31:
        raise SystemExit("%s: registers must be x0..x31" % op)
    return (CUSTOM7[op] << 25) | (rs1 << 15) | (rd << 7) | CUSTOM0


# The core's co-processor interface: custom-2 (opcode 0b0001100), which no published
# ISA assigns either.  The core forwards the whole instruction (plus rs1/rs2) to the
# device on the other side of the handshake, and the device in tests/capstone/harness/
# cpu_top.v is the thing that defines what these mnemonics mean.  Encoding:
# insn[31:25]=funct7, [24:20]=rs2, [19:15]=rs1, [11:7]=rd.
CUSTOM2 = 0x0C
PCPI7 = {
    "pcpi.nope":     0,   # the device answers without writing back
    "pcpi.xor":      1,
    "pcpi.add":      2,
    "pcpi.swap":     3,   # four bytes of rs1 in reverse order
    "pcpi.passthru": 4,
}


def pcpi(op, args):
    a = [reg(x) for x in args]
    while len(a) < 3:
        a.append(0)
    rd, rs1, rs2 = a[0], a[1], a[2]
    if max(rd, rs1, rs2) > 31:
        raise SystemExit("%s: registers must be x0..x31" % op)
    return (PCPI7[op] << 25) | (rs2 << 20) | (rs1 << 15) | (rd << 7) | CUSTOM2


# capstone-7 exercises PicoRV32's interrupt entry/return path (ENABLE_IRQ=1).
# `j main` skips over the interrupt vector, whose entry point is PROGADDR_IRQ
# (0x10, left at its default by the fixture), so the handler sits at exactly that
# address.  `waitirq` waits for an unmasked pending request; the core vectors to
# the handler, which commits a store of a value the main flow never produces,
# then re-masks (so the still-held request cannot immediately re-enter) and
# `retirq` returns to the instruction after the wait.  The request itself is a
# level on the harness's irq_i input, scheduled by the fixture.
PROGRAM_IRQ = r"""
_start:
    j      main              # 0x00: branch over the interrupt vector
    addi   x0, x0, 0         # 0x04 filler, so the handler lands at 0x10
    addi   x0, x0, 0         # 0x08 filler
    addi   x0, x0, 0         # 0x0C filler: irq_entry must be at PROGADDR_IRQ
irq_entry:                   # must sit at PROGADDR_IRQ (0x10) - see the check below
    addi   x9, x0, 0x21      # a value no other part of this program produces
    sw     x9, 0(x15)        # commit: the interrupt handler ran
    maskirq x4               # x4 = -1: mask every request before returning
    retirq                   # back to the instruction after the wait
main:
    lui    x15, 0x40000      # trace port
    lui    x14, 0x80000      # halt port
    addi   x4, x0, -1        # 'every request masked'
    maskirq x4               # start masked, so no request is taken early
    addi   x2, x0, 0x11
    sw     x2, 0(x15)        # commit: before the wait
    addi   x1, x0, 0         # a mask of zero: unmask everything
    maskirq x1
    waitirq x3               # vector to 0x10 while a request is pending
    sw     x2, 0(x15)        # commit: execution resumed after the wait
    sw     x3, 0(x15)        # commit: whatever the core left in x3 (observed)

    # --- halt: a store to the halt port ends the run
    sw     x0, 0(x14)
end:
    j      end
"""

# capstone-8: the same interrupt path with the *queue registers* switched on
# (ENABLE_IRQ_QREGS=1) and the core's own timer (ENABLE_IRQ_TIMER=1).  Three things
# are being probed at once:
#
#   * the register file is widened - regfile_size becomes 32 + 4*ENABLE_IRQ*
#     ENABLE_IRQ_QREGS, so cpuregs[32..35] exist.  Both engines are probed at those
#     indices, which is a direct check that each elaborated the array to the size the
#     parameter says, not to a hardcoded 32.
#   * getq/setq: `getq rd, rs1` reads cpuregs[32 + rs1] (the rs1 field's top bit is
#     forced by the decoder), `setq rd, rs1` writes cpuregs[32 + rd] from the value in
#     rs1.  The handler writes queue slot 2 and main reads it back, so a queue write
#     that did not happen, or happened somewhere else, shows up as a wrong commit
#     value rather than passing unnoticed.
#   * two independent request sources: the core timer raises request bit 0 when its
#     countdown expires, while the fixture holds bit 1 on irq_i.  The handler commits
#     what the core recorded as the pending mask, so the value separates the two.
#
# Like capstone-7, the encodings come from the pinned decoder and there is no
# architectural oracle for any of it.
PROGRAM_IRQQ = r"""
_start:
    j      main              # 0x00: branch over the interrupt vector
    addi   x0, x0, 0         # 0x04 filler, so the handler lands at 0x10
    addi   x0, x0, 0         # 0x08 filler
    addi   x0, x0, 0         # 0x0C filler: irq_entry must be at PROGADDR_IRQ
irq_entry:                   # must sit at PROGADDR_IRQ (0x10) - see check F
    addi   x9, x0, 0x21      # a value no other part of this program produces
    sw     x9, 0(x15)        # commit: the interrupt handler ran
    getq   x6, x0            # queue slot 0 = cpuregs[32] (what entry saved first)
    getq   x7, x1            # queue slot 1 = cpuregs[33] (the recorded request mask)
    sw     x6, 0(x15)        # commit: observed
    sw     x7, 0(x15)        # commit: observed - which request sources were pending
    addi   x8, x0, 0x55
    setq   x2, x8            # queue slot 2 (cpuregs[34]) := 0x55
    addi   x10, x0, -1
    maskirq x11, x10         # mask every request again; x11 gets the previous mask
    retirq                   # back to the instruction after the wait
main:
    lui    x15, 0x40000      # trace port
    lui    x14, 0x80000      # halt port
    addi   x10, x0, -1       # 'every request masked' - kept in x10, never clobbered
    maskirq x4, x10          # mask := x10; the core returns the previous mask in x4
    addi   x2, x0, 0x11
    sw     x2, 0(x15)        # commit: before the wait
    addi   x1, x0, 0         # a mask of zero: unmask everything
    maskirq x5, x1
    addi   x13, x0, 1
    timer  x12, x13          # timer := 1 (its expiry raises request bit 0); x12 gets the old value
    waitirq x3               # take whichever request is pending and unmasked
    sw     x2, 0(x15)        # commit: execution resumed after the wait
    getq   x5, x2            # read queue slot 2 back - the handler wrote 0x55 there
    addi   x13, x0, 0
    timer  x12, x13          # timer := 0 (stop it); x12 gets whatever was left
    sw     x5, 0(x15)        # commit: queue-slot read-back
    sw     x12, 0(x15)       # commit: the timer value the core handed back (observed)
    sw     x3, 0(x15)        # commit: what the wait's own rd received (observed)

    # --- halt: a store to the halt port ends the run
    sw     x0, 0(x14)
end:
    j      end
"""

# capstone-9 drives work through the PCPI handshake, to a device written in the
# harness rather than in the pinned RTL (see picorv32_pcpi_demo there).  The program
# is self-checking: for every device operation it computes the expected value with
# ordinary RV32I instructions and branches, so a handshake or device bug commits a
# different marker (0xa5) from the one that says every check agreed (0x5a).  That is
# a claim about behaviour, made inside the program, even though no architectural
# oracle exists for custom-2.
#
# `pcpi.nope` (funct7 = 0) is the no-write-back path: the device answers with
# pcpi_ready and pcpi_wr clear, so rd has to keep the value it had beforehand.
PROGRAM_PCPI = r"""
_start:
    lui    x15, 0x40000      # trace port
    lui    x14, 0x80000      # halt port
    addi   x6, x0, 0x2a      # operand a
    addi   x7, x0, 0x17      # operand b

    pcpi.xor x5, x6, x7      # device: rs1 ^ rs2
    xor    x8, x6, x7        # the CPU's own expectation of the same thing
    bne    x5, x8, wrong

    pcpi.add x5, x6, x7      # device: rs1 + rs2
    add    x8, x6, x7
    bne    x5, x8, wrong

    lui    x6, 0x1020
    addi   x6, x6, 0x304     # x6 = 0x01020304  (lui scales by 12 bits: 0x1020 -> 0x01020000)
    pcpi.swap x5, x6, x0     # device: four bytes of rs1 in reverse order
    lui    x8, 0x4030
    addi   x8, x8, 0x201     # x8 = 0x04030201
    bne    x5, x8, wrong

    addi   x7, x0, 0x3f
    pcpi.passthru x5, x7, x0 # device: rs1 unchanged
    bne    x5, x7, wrong

    addi   x9, x0, 0x77
    pcpi.nope x9, x6, x7     # no write-back: x9 must keep 0x77
    addi   x11, x0, 0x77
    bne    x9, x11, wrong

    addi   x12, x0, 0x5a     # every check agreed
    sw     x12, 0(x15)       # commit: 0x5a (anything else, especially 0xa5, is a bug)
    sw     x5, 0(x15)        # commit: the last device result (observed)

    # --- halt: a store to the halt port ends the run
    sw     x0, 0(x14)
end:
    j      end
# The failure block sits past the halt loop on purpose: the halt store does not
# freeze the core, it only tells the harness to stop, so anything in line after it
# could still execute.  A failing branch jumps here explicitly.
wrong:
    addi   x13, x0, 0xa5     # a check disagreed: the device, the handshake, or me
    sw     x13, 0(x15)       # commit: 0xa5 - and the trace shows which check broke
    sw     x0, 0(x14)
    j      end
"""

# capstone-10: one program, three fixtures, and the only difference between them is
# core *parameters* - which is exactly what makes the comparison interesting.  The
# fixture drives a request level on irq_i; whether the core remembers a request that
# has already gone away is decided by LATCHED_IRQ, and whether a request can exist at
# all is decided by MASKED_IRQ:
#
#   irq_pending <= (irq_pending & LATCHED_IRQ) | irq,  then masked by ~MASKED_IRQ
#
# so a bit inside LATCHED_IRQ is sticky across cycles and a bit outside it simply
# mirrors the input level.  A one-cycle pulse therefore leaves a pending request behind
# in one configuration and nothing at all in the other.  The program never waits: it
# unmasks after the pulse window, keeps committing, and the handler - if it ever runs -
# commits a word nothing else produces.  That makes "did the core remember?" observable
# in the commit stream, and each fixture states its expected answer with commit
# assertions: the latched fixture requires the handler marker, the level fixture
# forbids it.
PROGRAM_LATCH = r"""
_start:
    j      main              # 0x00: branch over the interrupt vector
    addi   x0, x0, 0         # 0x04 filler, so the handler lands at 0x10
    addi   x0, x0, 0         # 0x08 filler
    addi   x0, x0, 0         # 0x0C filler: irq_entry must be at PROGADDR_IRQ
irq_entry:                   # must sit at PROGADDR_IRQ (0x10) - see check F
    addi   x9, x0, 0x21      # the handler ran: no other part of this program writes this
    sw     x9, 0(x15)
    addi   x10, x0, -1
    maskirq x11, x10         # re-mask before returning
    retirq
main:
    lui    x15, 0x40000      # trace port
    lui    x14, 0x80000      # halt port
    addi   x10, x0, -1
    maskirq x4, x10          # everything masked while the pulse is driven
    addi   x2, x0, 0x11
    sw     x2, 0(x15)        # commit A: before the unmask
    addi   x1, x0, 0         # a mask of zero: unmask everything
    maskirq x5, x1
    addi   x12, x0, 0x33
    sw     x12, 0(x15)       # commit B: reached here with or without an interrupt entry
    addi   x2, x0, 0x12
    sw     x2, 0(x15)        # commit C: still going

    # --- halt: a store to the halt port ends the run
    sw     x0, 0(x14)
end:
    j      end
"""

# capstone-11: one program whose only interesting instruction is a CSR write that the
# pinned core does not implement at all.  `csrrw x5, 0x300, x0` (0x300 is mstatus in
# the privileged specification) is a legal RV32I/Zicsr encoding, so clang assembles
# it and capstone names it back, and "unimplemented
# here" is a property of this core rather than a broken word.  With CATCH_ILLINSN=1 the
# core catches it, enters cpu_state_trap and raises its trap output, ending the run
# there; with CATCH_ILLINSN=0 the instruction is quietly ignored and the program runs on
# to the halt port.  The two fixtures state opposite things about one marker, 0x33,
# which the program can only commit if execution continued past the instruction.
# Neither outcome has an architectural reading: this core has no mtvec/mepc/mcause and
# no CSR write path, so both fixtures declare the architectural layer not applicable and
# let the program's own markers carry the claim.
PROGRAM_ILLGN = r"""
_start:
    j      main              # 0x00
    addi   x0, x0, 0         # 0x04
    addi   x0, x0, 0         # 0x08
    addi   x0, x0, 0         # 0x0C
    addi   x0, x0, 0         # 0x10 - no interrupt vector here; filler keeps the
                             # layout the same shape as the other programs
main:
    lui    x15, 0x40000      # trace port
    lui    x14, 0x80000      # halt port
    addi   x2, x0, 0x11
    sw     x2, 0(x15)        # commit A: reached the unimplemented instruction

    csrrw  x5, 0x300, x0     # a write to mstatus: legal RV32I/Zicsr (clang and
                             # capstone both name it), unimplemented by this core - it
                             # has read-only counter CSRs and no write path at all

    addi   x12, x0, 0x33
    sw     x12, 0(x15)       # commit B: reachable only if the instruction was ignored

    # --- halt: a store to the halt port ends the run
    sw     x0, 0(x14)
end:
    j      end
"""

# capstone-12: re-entrancy.  The core gates interrupt entry on `irq_active`
# (`decoder_trigger && !irq_active && !irq_delay && |(irq_pending & ~irq_mask)`), and it
# deliberately keeps launching instructions while `irq_active` even with a request
# pending (`launch_next_insn` allows irq_active through), so a request that is present
# *while the handler is running* is not lost but is also not taken until the handler
# returns.  What happens afterwards depends only on whether a request is still pending
# at that point, which is a stimulus question rather than a program question - so one
# program and two pulse schedules give two different, both deterministic, outcomes.
# The handler counts entries in a register the entry machinery does not touch (entry
# writes only cpuregs[3] and [4] when ENABLE_IRQ_QREGS is clear) and commits 0x20+n, so
# the commit stream reports which entry it is and the assertions can require exactly two
# entries or exactly one.  Mask polarity is worth spelling out because the mnemonic
# misleads: maskirq writes `irq_mask <= rs1 | MASKED_IRQ`, the reset value is all-ones,
# and entry requires `irq_pending & ~irq_mask` - a SET bit masks a source.  The second
# entry re-masks everything, so the held level
# in the first schedule cannot produce a third entry that would loop the run forever.
PROGRAM_REENTR = r"""
_start:
    j      main              # 0x00
    addi   x0, x0, 0         # 0x04
    addi   x0, x0, 0         # 0x08
    addi   x0, x0, 0         # 0x0C filler: irq_entry must land on PROGADDR_IRQ
irq_entry:                   # must sit at PROGADDR_IRQ (0x10) - see check F
    addi   x9, x9, 1         # which entry is this (entry only clobbers x3/x4)
    addi   x10, x0, 0x20
    add    x11, x10, x9      # marker = 0x20 + entry number
    sw     x11, 0(x15)       # commit: 0x21 for the first entry, 0x22 for the second
    beq    x9, x13, nores    # first entry (x9 has just become 1): skip the re-mask and
                             # leave the sources as the program set them, so the held
                             # level can take a second entry.  The first version of this
                             # program had the branch the other way round, so the
                             # handler re-masked everything on its FIRST entry and the
                             # second entry never happened - the trace showed irq_mask
                             # going to all-ones inside the first handler visit, which is
                             # what made it obvious.
    addi   x10, x0, -1
    maskirq x6, x10          # second entry: re-mask so a held level cannot take a third
nores:
    retirq
main:
    lui    x15, 0x40000      # trace port
    lui    x14, 0x80000      # halt port
    addi   x13, x0, 1        # the entry number at which the handler re-masks
    addi   x9, x0, 0         # entry counter
    addi   x10, x0, -1
    maskirq x6, x10          # every source masked while the schedule starts
    addi   x2, x0, 0x11
    sw     x2, 0(x15)        # commit A: before the mask is cleared
    addi   x1, x0, -2        # 0xfffffffe: bit 0 CLEAR, all others set.  maskirq writes
    maskirq x7, x1           # irq_mask <= rs1 | MASKED_IRQ and entry needs
                             # (irq_pending & ~irq_mask), so a SET bit masks a source -
                             # the reverse of what the mnemonic suggests.  The first
                             # version of this program wrote 1 here and no interrupt
                             # ever happened, which is how the polarity got measured.
    addi   x12, x0, 0x33
    sw     x12, 0(x15)       # commit B: reached with one entry or two
    sw     x0, 0(x14)        # halt

    # --- halt: a store to the halt port ends the run
end:
    j      end
"""

# capstone-13: capstone-9's self-checking co-processor program with one extra store at
# the top, so the commit stream shows that the program got as far as the device before
# anything went wrong.  cpu_pcpi_slow keeps the verdict assertions (the device answers
# after 100 cycles, so the program finishes normally); cpu_pcpi_silent requires only the
# marker and forbids both verdict markers, because the core is cut off by its own
# pcpi_timeout and traps.  Same image, opposite claims, one device parameter.
MARKER = """
    addi   x2, x0, 0x11
    sw     x2, 0(x15)        # commit A: about to talk to the co-processor
"""

_prog = PROGRAM_PCPI.replace("    pcpi.xor x5, x6, x7", MARKER.rstrip("\n") + "\n    pcpi.xor x5, x6, x7", 1)
if _prog == PROGRAM_PCPI:
    raise SystemExit("capstone-13: the marker insertion point was not found in PROGRAM_PCPI")
PROGRAM_PCPI_MARKED = _prog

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
    # compressed instructions: only runs at all with COMPRESSED_ISA=1 in the core.
    "capstone-6": (PROGRAM_RVC, "../firmware/capstone-6"),
    "capstone-7": (PROGRAM_IRQ, "../firmware/capstone-7"),
    "capstone-8": (PROGRAM_IRQQ, "../firmware/capstone-8"),
    "capstone-9": (PROGRAM_PCPI, "../firmware/capstone-9"),
    "capstone-10": (PROGRAM_LATCH, "../firmware/capstone-10"),
    "capstone-11": (PROGRAM_ILLGN, "../firmware/capstone-11"),
    "capstone-12": (PROGRAM_REENTR, "../firmware/capstone-12"),
    "capstone-13": (PROGRAM_PCPI_MARKED, "../firmware/capstone-13"),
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
    # `c` is what lets the assembler accept the 16-bit forms at all.
    "capstone-6": "rv32ic",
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
    instrs = assemble(VARIANTS[variant][0])
    os.makedirs(outdir, exist_ok=True)
    open(os.path.join(outdir, "firmware.hex"), "w").write(hex_text(instrs))
    open(os.path.join(outdir, "cpu_firmware.svh"), "w").write(svh_text(instrs))
    open(os.path.join(outdir, "firmware.listing.txt"), "w").write(listing_text(instrs))
    print(f"assembled {len(image_words(instrs))} words / {len(instrs)} instructions "
          f"({variant}, {len(image_bytes(instrs))} bytes) -> {outdir}/firmware.hex")

if __name__ == "__main__":
    main()
