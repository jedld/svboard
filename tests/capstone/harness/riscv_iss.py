#!/usr/bin/env python3
"""Independent RV32I + RV32M architectural oracle (ISS) for the capstone program.

Written from the RISC-V Unprivileged ISA specification's RV32I semantics
(field names and immediate layouts are cited per instruction below), with no
third-party code copied in. This model never looks at the RTL: it is used to
check the *architectural* behaviour of the PicoRV32 SoC in
tests/capstone/harness/cpu_top.v, independently of any HDL simulator, and its
decoder is machine-checked against an external decoder by verify_image.py.

Implements the RV32I base integer ISA plus the RV32M multiply/divide
extension, because a fixture that turns the core's multiply/divide units on needs
an oracle that knows them.  M's specified corner cases are implemented from the
specification text rather than from anything observed in the RTL: division by
zero leaves an all-ones quotient and the dividend as the remainder, and signed
overflow (INT_MIN / -1) leaves INT_MIN with a zero remainder.  Anything outside I
and M reports a trap instead of guessing; a trap in a capstone run means the test
is invalid.

Usage:
  python3 riscv_iss.py [firmware.hex] [--trace] [--quiet]
                       [--ram-window WORDINDEX:COUNT]
Prints, in this order:
  the ordered bus-commit stream (every store: addr, data, byte strobes),
  a TRAP line if the program left RV32I,
  a HALTED line with the step count,
  the RAM data-window words,
  the final architectural register file.
Exit status: 0 normal halt, 2 trap, 3 no halt within the step budget.
"""
import sys

DATA_MASK = 0xFFFFFFFF

# Opcodes whose instruction format carries a destination register.  A store
# (S-type) and a branch (B-type) reuse bits 11:7 for immediate bits, so an
# opcode test - not `rd != 0` - is what decides whether write-back happens.
WRITES_RD = frozenset((0x33, 0x13, 0x03, 0x67, 0x6F, 0x37, 0x17))

# Read-only unprivileged CSRs the pinned core answers from counters of its own.
# The numbers here are the ones the privileged specification defines: `cycle` is
# 0xC00, `instret` is 0xC02, and the *h forms are the high halves of the same
# 64-bit quantities on RV32.  PicoRV32 additionally accepts 0xC01/0xC81 as extra
# spellings of the cycle counters; that aliasing is an implementation choice, so
# the oracle does not carry it - a program that reads 0xC01 is not something this
# oracle will vouch for.
#
# What the specification defines is the instruction and the CSR's identity.  It
# pointedly does not define the number: `cycle` counts execution-time on this
# platform, and this platform is a core with free-running counters.  The oracle
# therefore executes the read, records that it did so, and returns a quantity of
# the right shape (steps executed, and instructions retired) that is *not*
# claimed to equal what the RTL returns.  A fixture may only let these values
# reach the bus when it also declares the architectural layer not applicable.
CSR_COUNTERS = {0xC00: "cycle", 0xC02: "instret", 0xC80: "cycleh", 0xC82: "instreth"}
X0_MASK = 0                    # x0 is hard-wired zero (Vol II §2.3)
RAM_BASE, RAM_SIZE = 0x00000000, 4096
TRACE_PORT = 0x4000_0000
HALT_PORT = 0x8000_0000


def sx(v, bits):
    """Two's-complement sign extension of the low `bits` bits of v."""
    m = 1 << (bits - 1)
    v &= (1 << bits) - 1
    return v - (1 << bits) if v & m else v


def muldiv(f3, a, b):
    """RV32M multiply/divide, written from the specification text: the high-word
    forms take a full 64-bit product and return bits 63:32, division truncates
    toward zero, and the two special cases are stated by the spec rather than
    inferred from an implementation - division by zero leaves an all-ones
    quotient and the dividend as the remainder, and signed overflow leaves
    INT_MIN with a zero remainder.  Python's floor division is deliberately not
    used for the signed forms; it rounds the other way, which is the trap this
    extension sets."""
    au, bu = a & DATA_MASK, b & DATA_MASK
    as_, bs = sx(au, 32), sx(bu, 32)
    if f3 == 0:                                              # MUL
        return (au * bu) & DATA_MASK
    if f3 == 1:                                              # MULH
        return ((as_ * bs) >> 32) & DATA_MASK
    if f3 == 2:                                              # MULHSU
        return ((as_ * bu) >> 32) & DATA_MASK
    if f3 == 3:                                              # MULHU
        return ((au * bu) >> 32) & DATA_MASK
    if f3 == 4:                                              # DIV
        if bu == 0:
            return DATA_MASK
        if as_ == -(1 << 31) and bs == -1:
            return (1 << 31) & DATA_MASK
        q = abs(as_) // abs(bs)
        if (as_ < 0) != (bs < 0):
            q = -q
        return q & DATA_MASK
    if f3 == 5:                                              # DIVU
        return DATA_MASK if bu == 0 else (au // bu) & DATA_MASK
    if f3 == 6:                                              # REM
        if bu == 0:
            return au
        if as_ == -(1 << 31) and bs == -1:
            return 0
        q = abs(as_) // abs(bs)
        if (as_ < 0) != (bs < 0):
            q = -q
        return (as_ - q * bs) & DATA_MASK
    if f3 == 7:                                              # REMU
        return au if bu == 0 else (au % bu) & DATA_MASK
    raise ValueError(f"bad RV32M funct3 {f3}")


def decode(insn):
    """Decode one 32-bit word into a dict of spec field names.

    Field layouts follow RISC-V Volume I Table 2.1..2.6 (RV32I):
      opcode[6:0] rd[11:7] funct3[14:12] rs1[19:15] rs2[24:20] funct7[31:25]
      I-imm = insn[31:20]           (sign extended)
      S-imm = insn[31:25] insn[11:7]
      B-imm = insn[31] insn[30:25] insn[12] insn[11:8] insn[7]  (<<1)
      U-imm = insn[31:12]
      J-imm = insn[31] insn[30:21] insn[20] insn[19:12] (<<1)
    Returns None when the word is not a legal RV32I instruction.
    """
    insn &= DATA_MASK
    op, rd, f3, rs1, rs2 = (insn & 0x7F), (insn >> 7) & 0x1F, (insn >> 12) & 7, \
        (insn >> 15) & 0x1F, (insn >> 20) & 0x1F
    f7 = (insn >> 25) & 0x7F
    sh = (insn >> 20) & 0x1F
    d = {"insn": insn, "op": op, "rd": rd, "f3": f3, "rs1": rs1, "rs2": rs2,
         "f7": f7, "sh": sh}
    imm_i = sx(insn >> 20, 12)
    imm_s = sx(((insn >> 25) << 5) | ((insn >> 7) & 0x1F), 12)
    imm_b = sx((((insn >> 31) & 1) << 12) | (((insn >> 7) & 1) << 11)
               | (((insn >> 25) & 0x3F) << 5) | (((insn >> 8) & 0xF) << 1), 13)
    imm_u = insn & 0xFFFFF000
    imm_j = sx((((insn >> 31) & 1) << 20) | (((insn >> 12) & 0xFF) << 12)
               | (((insn >> 20) & 1) << 11) | (((insn >> 21) & 0x3FF) << 1), 21)
    d.update(imm_i=imm_i, imm_s=imm_s, imm_b=imm_b, imm_u=imm_u, imm_j=imm_j)

    if op == 0x37:                                   # LUI
        d["mnemonic"] = "lui"
    elif op == 0x17:                                 # AUIPC
        d["mnemonic"] = "auipc"
    elif op == 0x6F:                                 # JAL
        if rd == 0:
            d["mnemonic"] = "j"
        else:
            d["mnemonic"] = "jal"
    elif op == 0x67:                                 # JALR
        if f3 != 0:
            return None
        d["mnemonic"] = "jalr"
    elif op == 0x63:                                 # branches
        if f3 in (2, 3):                             # reserved
            return None
        if imm_b == 0:
            return None                              # *zimm must be non-zero
        d["mnemonic"] = {0: "beq", 1: "bne", 4: "blt", 5: "bge",
                         6: "bltu", 7: "bgeu"}[f3]
    elif op == 0x03:                                 # loads
        if f3 == 3 or f3 == 6 or f3 == 7:
            return None
        d["mnemonic"] = {0: "lb", 1: "lh", 2: "lw", 4: "lbu", 5: "lhu"}[f3]
    elif op == 0x23:                                 # stores
        if f3 > 2:
            return None
        d["mnemonic"] = {0: "sb", 1: "sh", 2: "sw"}[f3]
    elif op == 0x33:                                 # ALU reg-reg
        if f7 == 0x00:
            d["mnemonic"] = {0: "add", 1: "sll", 2: "slt", 3: "sltu", 4: "xor",
                             5: "srl", 6: "or", 7: "and"}[f3]
        elif f7 == 0x20:
            if f3 not in (0, 5):
                return None
            d["mnemonic"] = {0: "sub", 5: "sra"}[f3]
        elif f7 == 0x01:                             # RV32M
            d["mnemonic"] = {0: "mul", 1: "mulh", 2: "mulhsu", 3: "mulhu",
                             4: "div", 5: "divu", 6: "rem", 7: "remu"}[f3]
        else:
            return None                              # other extension bits set
    elif op == 0x13:                                 # ALU immediate
        if f3 == 1:                                  # SLLI: funct7 must be 0
            if f7 != 0x00:
                return None
            d["mnemonic"] = "slli"
        elif f3 == 5:                                # SRLI / SRAI
            if f7 not in (0x00, 0x20):
                return None
            d["mnemonic"] = "srai" if f7 == 0x20 else "srli"
        elif f3 in (0, 2, 3, 4, 6, 7):
            d["mnemonic"] = {0: "addi", 2: "slti", 3: "sltiu", 4: "xori",
                             6: "ori", 7: "andi"}[f3]
        else:
            return None
    elif op == 0x73 and f3 == 0 and rd == 0 and rs1 == 0 and imm_i == 1:
        d["mnemonic"] = "ecall"                      # legal encoding, no trap handler
    elif op == 0x73 and f3 == 2 and rs1 == 0 and ((insn >> 20) & 0xFFF) in CSR_COUNTERS:
        # A CSR number is the raw 12-bit field, not the sign-extended I-type
        # immediate the rest of this decoder uses: 0xC00 read as a signed
        # immediate is -1024, and comparing that against a CSR table is how this
        # fixture first failed with "non-RV32I instruction c0002e73".
        # f3 = 2 with rs1 = x0 is CSRRS with a zero source, i.e. the read-only
        # `csrr rd, csr` pseudo-op.  Legal on any RV32I machine that implements
        # the CSR; whether the value means anything is a platform question.
        d["mnemonic"] = "csrr"
        d["csr"] = (insn >> 20) & 0xFFF
    elif op in (0x73, 0x0F, 0x2F, 0x7F, 0x3F, 0x1F, 0x53, 0x5B, 0x57):
        return None                                  # non-RV32I / reserved
    else:
        return None
    return d


# ------------------------------------------------------- compressed instruction forms
#
# Every 16-bit encoding the machine accepts, expanded to the 32-bit instruction the
# specification says it is equivalent to.  The field layouts come from the compressed
# format tables (CI / CR / CSS / CISS / CA / CJ), and the *meaning* comes from each
# instruction's Operation column - not from anything the RTL does.  Keeping expansion
# in one table means the executor models a single instruction set, and it is the table
# that is under test: check A of verify_image.py expands clang's independent encoding
# of the same source through this same table and requires the instruction streams to
# agree, so a wrong field or a wrong equivalence shows up as a build failure.
#
# Encodings the table does not cover are reported as unsupported rather than guessed
# at; that includes the HINT slots and the pointer forms (c.jr/c.jalr/c.add16sp),
# which none of these programs use.

def _ity(imm, rs1, f3, rd, op):
    return ((imm & 0xFFF) << 20) | (rs1 << 15) | (f3 << 12) | (rd << 7) | op


def _sty(imm, rs1, rs2, f3):
    return (((imm >> 5) & 0x7F) << 25) | (rs2 << 20) | (rs1 << 15) | (f3 << 12) | \
           ((imm & 0x1F) << 7) | 0x23


def _ity2(f7, rs2, rs1, f3, rd):
    return (f7 << 25) | (rs2 << 20) | (rs1 << 15) | (f3 << 12) | (rd << 7) | 0x33


def _jty(off, rd):
    """JAL with the standard J-type packing, matching decode()'s imm_j extraction."""
    o = off & 0x1FFFFF
    return ((((off >> 20) & 1) << 31) | (((o >> 1) & 0x3FF) << 21) |
            (((o >> 11) & 1) << 20) | (((o >> 12) & 0xFF) << 12) | (rd << 7) | 0x6F)


def expand16(h):
    """(32-bit instruction, size) for a 16-bit encoding; None if unsupported."""
    op, f3 = h & 3, (h >> 13) & 7
    off = 0                                      # only the CJ branch assembles this one
    if op == 0b00:                       # CISS: c.lw / c.sw, word-aligned offsets
        off = ((((h >> 12) & 1) << 5) | (((h >> 10) & 3) << 3) |
               (((h >> 5) & 1) << 6) | (((h >> 6) & 1) << 2))
        rs1 = 8 + ((h >> 7) & 7)
        if f3 == 0b010:
            return _ity(off, rs1, 2, 8 + ((h >> 2) & 7), 0x03), 2
        if f3 == 0b110:
            return _sty(off, rs1, 8 + ((h >> 2) & 7), 2), 2
        return None
    if op == 0b01:
        # CI-format immediate: imm[4:0] live in bits[6:2] (not bits[11:7], which is
        # rd), and bit 12 is imm[5], the sign of a 6-bit signed value.
        imm = (((h >> 12) & 1) << 5) | ((h >> 2) & 0x1F)
        if (h >> 12) & 1:
            imm |= ~0x1F                                   # sign-extend to 32 bits
        rd = (h >> 7) & 0x1F
        if f3 == 0b000:
            return _ity(imm, rd, 0, rd, 0x13), 2            # c.addi rd, rd, n
        if f3 == 0b010:
            return _ity(imm, 0, 0, rd, 0x13), 2             # c.li  rd, x0, n
        if f3 == 0b011:
            return ((imm & 0xFFFFF) << 12) | (rd << 7) | 0x37, 2   # c.lui rd, n
        if f3 == 0b100 and ((h >> 10) & 7) == 0b011:        # CA: c.xor/c.or/c.and
            rd2, rs2 = 8 + ((h >> 7) & 7), 8 + ((h >> 2) & 7)
            f3m = {0b01: 0x4, 0b10: 0x6, 0b11: 0x7}.get((h >> 5) & 3)
            if f3m is None:
                return None                                # c.sub/c.add (CA quadrant 10)
            return _ity2(0, rs2, rd2, f3m, rd2), 2
        if f3 == 0b101:                                    # CJ: c.j, offset permuted
            # (offset bit, encoding bit position inside the field at [12:2]) - the
            # pairs are the published CJ order, and they are neither increasing nor
            # reversible by eye, which is why they are written as pairs rather than
            # as arithmetic.  An earlier version treated the field position as the
            # offset bit and turned `c.j +2` into a jump 2050 bytes away.
            for ob, fb in ((5, 0), (1, 1), (2, 2), (3, 3), (7, 4), (6, 5), (10, 6),
                           (8, 7), (9, 8), (4, 9), (11, 10)):
                if (h >> (fb + 2)) & 1:
                    off |= 1 << ob
            if (off >> 11) & 1:                            # 12-bit signed byte offset
                off -= 1 << 12
            return _jty(off, 0), 2
        return None
    if op == 0b10:
        f6, rd, rs2 = (h >> 10) & 0x3F, (h >> 7) & 0x1F, (h >> 2) & 0x1F
        if f6 == 0b100001 and rs2 != 0:
            return _ity2(0, rs2, 0, 0, rd), 2              # c.mv rd, x0, rs2
        if f6 == 0b100101 and rs2 != 0:   # c.add (with rs2=x0 this slot is c.jalr)
            # off and the expansion means a different operation; check A
            # (mine against clang, both expanded through this table) is
            # what pins it.
            return _ity2(0, rs2, rd, 0, rd), 2             # c.add rd, rd, rs2
        return None                                        # c.jr/c.jalr/c.nop slots
    return None


def iter_stream(data, limit=None):
    """Walk a byte stream the way the machine fetches from it: (addr, raw encoding,
    expanded 32-bit instruction, size).  `limit` bounds the walk to the bytes that
    actually belong to the program, since image words are zero-padded and padding is
    not code.  verify_image's check A walks clang's independent encoding of the same
    source through this function, so the comparison is between instruction streams,
    not byte layouts: two assemblers may lawfully choose different encodings."""
    addr, n = 0, len(data) if limit is None else min(limit, len(data))
    while addr + 2 <= n:
        half = int.from_bytes(data[addr:addr + 2], "little")
        if (half & 3) == 3:
            if addr + 4 > n:
                raise ValueError(f"truncated 32-bit instruction at {addr:04x}")
            w = int.from_bytes(data[addr:addr + 4], "little")
            yield addr, w, w, 4
            addr += 4
        else:
            got = expand16(half)
            if got is None:
                raise ValueError(f"unsupported 16-bit encoding {half:04x} at {addr:04x}")
            yield addr, half, got[0], 2
            addr += 2


class Iss:
    """Cycle-independent RV32I machine with the capstone memory map baked in."""

    def __init__(self, image, ram_base=RAM_BASE, ram_size=RAM_SIZE):
        self.mem = {}                        # byte address -> byte
        for widx, word in enumerate(image):
            for b in range(4):
                self.mem[widx * 4 + b] = (word >> (8 * b)) & 0xFF
        self.x = [0] * 32
        self.pc = 0
        self.commits = []                    # (addr, wdata, wstrb), program order
        self.retires = []                    # (pc, insn) in program order
        self.halted = False
        self.insn_size = 4                 # width of the instruction being executed
        # Counter reads the machine executed: a fixture whose commit stream depends
        # on one of these has no comparable architectural result, and this count is
        # how that shows up in the report instead of being invisible.
        self.impl_reads = 0
        self.trapped = None
        self.cycles = 0

    # ------------------------------------------------------------- memory
    def load8(self, a):
        return self.mem.get(a, 0)

    def load(self, a, size, signed):
        a &= DATA_MASK
        if a >= RAM_SIZE:                    # ports and unclaimed space read 0
            return 0
        v = 0
        for b in range(size):
            v |= self.load8(a + b) << (8 * b)
        return sx(v, size * 8) if signed else v & ((1 << (8 * size)) - 1)

    def store(self, a, v, size):
        a &= DATA_MASK
        if a == HALT_PORT:
            self.commits.append(self.bus_txn(a, v, size))
            self.halted = True
            return
        if TRACE_PORT <= a < TRACE_PORT + RAM_SIZE:
            self.commits.append(self.bus_txn(a, v, size))
            return
        if a < RAM_SIZE:
            for b in range(size):
                self.mem[a + b] = (v >> (8 * b)) & 0xFF
        self.commits.append(self.bus_txn(a, v, size))

    @staticmethod
    def bus_txn(a, v, size):
        """A commit as the bus sees it, which is what the RTL harness records.

        The pinned core's native interface drives a word-aligned address and
        puts the byte lanes on the write strobe (mem_la_addr is
        {reg_op1[31:2], 2'b00} with mem_la_wstrb = 4'b0001 << reg_op1[1:0]), so
        an architectural sub-word store becomes an aligned-address transaction
        with one or two lanes enabled. The value is reported with each written
        byte in its own lane; the comparison masks both sides to the enabled
        lanes, so this model and an implementation that replicates the byte
        across the word (as this core does) agree on what was written without
        either one dictating the other's data layout.
        """
        lane = a & 3
        sel = (1 << (8 * size)) - 1
        return (a & ~3, ((v & sel) << (8 * lane)) & DATA_MASK, Iss.lanes(a, size))

    @staticmethod
    def lanes(a, size):
        """Byte-enable lanes selected by the address, as a bus master drives
        them: strobe bit i covers byte (a & ~3) + i. An unaligned access
        therefore shifts the lane mask, exactly like the RTL harness."""
        return ((1 << size) - 1) << (a & 3)

    # -------------------------------------------------------------- execute
    def step(self):
        # Instruction fetch follows the specification, not the core: bits[1:0] != 11
        # means the instruction is 16 bits wide, and it is executed by expanding it
        # to the 32-bit instruction it is defined to be equivalent to.  A four-byte
        # read at pc always covers both halves of a 32-bit instruction even when pc
        # is only halfword aligned, which is the case the RTL's word fetch has extra
        # machinery for; the oracle needs no such machinery because it never fetches
        # a word, it fetches an instruction.
        half = self.load(self.pc, 2, False)
        size = 4
        if (half & 3) == 3:
            # bits[1:0] = 11 -> a 32-bit instruction; the four bytes at pc cover both
            # halves even when pc is only halfword aligned.  (Reading only the low
            # half here was a bug worth naming: the opcode and rd survive, so every
            # lui/addi silently decoded with a zero immediate and the run still
            # "worked" until the values were checked.)
            insn = self.load(self.pc, 4, False)
        else:
            got = expand16(half)
            if got is None:
                self.trapped = f"unsupported 16-bit encoding {half:04x} at pc {self.pc:08x}"
                return
            insn, size = got
        self.insn_size = size
        d = decode(insn)
        if d is None:
            self.trapped = f"non-RV32I instruction {insn:08x} at pc {self.pc:08x}"
            return
        op, rd, f3 = d["op"], d["rd"], d["f3"]
        f7, sh = d["f7"], d["sh"]
        a, b = self.x[d["rs1"]], self.x[d["rs2"]]
        a_s, b_s = sx(a, 32), sx(b, 32)
        pc = self.pc
        nxt = (pc + self.insn_size) & DATA_MASK
        res = None
        if op == 0x37:                                       # LUI
            res = d["imm_u"]
        elif op == 0x17:                                     # AUIPC
            res = (pc + d["imm_u"]) & DATA_MASK
        elif op == 0x6F:                                     # JAL
            res = nxt
            nxt = (pc + d["imm_j"]) & DATA_MASK
        elif op == 0x67:                                     # JALR
            res = nxt
            nxt = ((a + d["imm_i"]) & DATA_MASK) & ~1
        elif op == 0x63:                                     # branches
            taken = {0: a == b, 1: a != b, 4: a_s < b_s, 5: a_s >= b_s,
                     6: a < b, 7: a >= b}[f3]
            if taken:
                nxt = (pc + d["imm_b"]) & DATA_MASK
        elif op == 0x03:                                     # loads
            size = {0: 1, 1: 2, 2: 4, 4: 1, 5: 2}[f3]
            # sign extension applies to LB (f3=0) and LH (f3=1); LW (f3=2) is
            # already full width; LBU/LHU (f3=4/5) zero-extend.
            res = self.load(a + d["imm_i"], size, f3 in (0, 1)) & DATA_MASK
        elif op == 0x23:                                     # stores
            self.store(a + d["imm_s"], b, {0: 1, 1: 2, 2: 4}[f3])
        elif op == 0x33:                                     # ALU reg-reg
            sh = b & 31                                      # RV32I: low 5 bits
            if f7 == 0x00:
                res = {0: a + b, 1: a << sh, 2: 1 if a_s < b_s else 0,
                       3: 1 if a < b else 0, 4: a ^ b, 5: a >> sh,
                       6: a | b, 7: a & b}[f3]
            elif f7 == 0x20:                                 # sub / sra
                if f3 not in (0, 5):
                    self.trapped = f"funct7 0x20 with funct3 {f3} at pc {pc:08x}"
                    return
                res = a - b if f3 == 0 else (a_s >> sh)
            elif f7 == 0x01:                                 # RV32M
                res = muldiv(f3, a, b)
            else:
                self.trapped = f"unsupported funct7 {f7:02x} at pc {pc:08x}"
                return
            res &= DATA_MASK
        elif op == 0x13:                                     # ALU immediate
            sh = d["sh"]                                     # shamt field
            imm = d["imm_i"]
            if f3 == 0:
                res = a + imm
            elif f3 == 1:
                res = a << sh
            elif f3 == 2:
                res = 1 if a_s < imm else 0
            elif f3 == 3:
                res = 1 if a < (imm & DATA_MASK) else 0
            elif f3 == 4:
                res = a ^ imm
            elif f3 == 5:
                res = (a_s >> sh) if (d["f7"] & 0x20) else (a >> sh)
            elif f3 == 6:
                res = a | imm
            else:
                res = a & imm
            res &= DATA_MASK
        elif op == 0x73:
            csr = d.get("csr")
            if csr in CSR_COUNTERS:
                # The instruction is architectural; the number is not.  Both
                # engines must agree on the *instruction* (that it retires, that
                # it writes rd, that the run continues) - that is what the RTL
                # layer of a fixture checks.  A counter *value* that reaches the
                # bus is only comparable between the two engines, never against
                # this oracle, so the read is counted and reported.
                self.impl_reads += 1
                n = self.cycles if csr in (0xC00, 0xC80) else len(self.retires)
                self.x[rd] = (n >> 32) & DATA_MASK if csr in (0xC80, 0xC82) else n & DATA_MASK
                self.x[0] = 0
                self.pc = nxt
                self.retires.append((pc, insn))
                return
            self.trapped = f"ecall at pc {pc:08x} (no trap handler)"
            return
        # Write back only for the opcodes that really have an rd destination.
        # For an S-type store or a B-type branch, bits 11:7 are immediate bits,
        # not a register: taking them as rd makes a store with e.g. offset 2
        # (imm[4:1] = 1) scribble zero into x1.  The RV32I base subset that has
        # a destination register is exactly these opclasses:
        if rd and op in WRITES_RD:
            if res is None:
                self.trapped = f"internal: no result value for opcode {op:02x} at pc {pc:08x}"
                return
            self.x[rd] = res & DATA_MASK
        self.x[0] = 0
        self.pc = nxt
        self.retires.append((pc, insn))

    def run(self, max_steps=200000):
        while not self.halted and self.trapped is None and self.cycles < max_steps:
            self.step()
            self.cycles += 1
        return self.halted and self.trapped is None

    # ------------------------------------------------------------ results
    def signature(self):
        """Deterministic final-state signature (FNV-1a over the RAM image)."""
        h = 0x811C9DC5
        for a in range(RAM_SIZE):
            h = ((h ^ self.mem.get(a, 0)) * 0x01000193) & DATA_MASK
        return h

    def report(self, dump_lo_word=0x200, dump_count=64):
        """dump_* select the RAM window in WORD indices (byte addr = 4*word)."""
        out = [f"COMMIT {a:08x} {v:08x} {s:x}" for a, v, s in self.commits]
        if self.trapped:
            out.append(f"TRAP {self.trapped}")
        out.append(f"HALTED {int(self.halted)} steps={self.cycles} signature={self.signature():08x}")
        if self.impl_reads:
            out.append(f"IMPL_DEFINED_READS {self.impl_reads}")
        for k in range(dump_lo_word, dump_lo_word + dump_count):
            a = k * 4
            w = self.mem.get(a, 0) | (self.mem.get(a + 1, 0) << 8) | \
                (self.mem.get(a + 2, 0) << 16) | (self.mem.get(a + 3, 0) << 24)
            out.append(f"RAM {a:04x} {w:08x}")
        for i in range(1, 32):
            out.append(f"X{i:02d} {self.x[i]:08x}")
        return out


def load_hex(path):
    image = []
    with open(path) as f:
        for line in f:
            line = line.strip()
            if line:
                image.append(int(line, 16))
    return image


def main():
    args = sys.argv[1:]
    quiet = "--quiet" in args
    trace = "--trace" in args
    window = (0x200, 64)          # word indices: RAM 0x800..0x8FF by default
    for a in args:
        if a.startswith("--ram-window"):
            spec = a.split("=", 1)[1] if "=" in a else None
            if spec is None:
                print("--ram-window wants WORDINDEX:COUNT", file=sys.stderr)
                return 4
            first, count = spec.split(":")
            window = (int(first, 0), int(count, 0))
    hexpath = next((a for a in args if not a.startswith("--")), "firmware.hex")
    iss = Iss(load_hex(hexpath))
    ok = iss.run()
    if not quiet:
        print("\n".join(iss.report(*window)))
    if trace:
        from capstone import Cs, CS_ARCH_RISCV, CS_MODE_RISCV32
        md = Cs(CS_ARCH_RISCV, CS_MODE_RISCV32)
        for pc, insn in iss.retires:
            ins = next(md.disasm(insn.to_bytes(4, "little"), pc), None)
            print(f"RETIRE {pc:04x} {insn:08x} {ins.mnemonic if ins else '???'}")
    if iss.trapped:
        print(f"ISS trap: {iss.trapped}", file=sys.stderr)
        return 2
    if not ok:
        print("ISS did not halt within the step budget", file=sys.stderr)
        return 3
    return 0


if __name__ == "__main__":
    sys.exit(main())
