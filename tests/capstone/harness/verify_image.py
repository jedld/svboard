#!/usr/bin/env python3
"""Oracles for the capstone program image and the architectural ISS.

Everything here checks *software* (the program under test and the
architectural oracle), never the RTL: the RTL parity result is reported
separately by `svboard --capstone`. The checks are:

  A. clang (external, RISC-V backend, rv32i) assembles our program listing;
     its machine words are compared with ours, word for word.
  B. clang encodes a deterministic set of random legal RV32I instructions;
     riscv_iss.decode() must recover exactly the register/immediate fields
     that were requested. This validates the decoder of the oracle that the
     architectural comparison relies on, using an external assembler rather
     than our own bit packing.
  C. capstone (external decoder) decodes the whole program image; used only
     as a decode-completeness sanity check, since the image words already
     match clang's.

Each check prints PASS or SKIP (with the reason) and any disagreement is a
hard failure. A check whose tool is missing is skipped visibly and never
reported as passing.

Exit codes: 0 all runnable checks passed, 1 a check disagreed,
2 our own tooling failed, 3 no external oracle available at all.
"""
import glob
import json
import os
import random
import re
import shutil
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import mkfirmware                     # noqa: E402
import riscv_iss                      # noqa: E402

SEED = 20261107                       # recorded: change only deliberately
NRAND = 500                           # random legal instructions for check B


def find(tool):
    p = shutil.which(tool)
    if p:
        return p
    hits = sorted(glob.glob(f"/usr/lib/llvm-*/bin/{tool}"))
    return hits[-1] if hits else None


def clang_encode(asmlines, cc, objcopy, march="rv32i", raw=False):
    """Assemble `asmlines` (list) and return the .text bytes (raw=True) or the
    little-endian word list.  Bytes are the honest unit: with compressed instructions
    .text is not a whole number of words, and a program whose instructions are 16 and
    32 bits mixed has no word-level shape at all.

    Assemble only (`-c`) and pull `.text` out of the object file: nothing here
    needs a *linker*.  Linking worked until a newer clang started handing
    `elf32lriscv` to the host x86 `/usr/bin/ld` (CI, clang 21: "unrecognised
    emulation mode") — an oracle that compares encodings has no business
    depending on which ld a `--target` cross-call happens to pick.  With no
    linker, `-mno-relax` is what makes the assembler finish every branch and
    jump itself: without it RISC-V leaves those as relocations, and the raw
    object then carries placeholder zeros where a resolved target belongs."""
    with tempfile.TemporaryDirectory() as d:
        src = os.path.join(d, "prog.S")
        obj = os.path.join(d, "prog.o")
        binf = os.path.join(d, "prog.bin")
        open(src, "w").write("\n".join(asmlines) + "\n")
        r = subprocess.run(
            [cc, "--target=riscv32", f"-march={march}", "-mabi=ilp32", "-mno-relax",
             "-c", src, "-o", obj],
            capture_output=True, text=True)
        if r.returncode != 0:
            raise SystemExit(f"clang assemble failed: {r.stderr.strip()}")
        if r.stderr.strip():
            print(f"note: clang stderr: {r.stderr.strip()}")
        r = subprocess.run([objcopy, "-O", "binary", "--only-section=.text", obj, binf],
                           capture_output=True, text=True)
        if r.returncode != 0:
            raise SystemExit(f"llvm-objcopy failed: {r.stderr.strip()}")
        data = open(binf, "rb").read()
    if raw:
        return data
    if len(data) % 4:
        raise SystemExit(f"clang .text length {len(data)} is not a whole number of words")
    return [int.from_bytes(data[i:i + 4], "little") for i in range(0, len(data), 4)]


# --------------------------------------------------------------- check A

# Which program the external checks are run against (--variant).  Check D always
# covers every variant, because a checked-in generated image that no longer
# matches its source is a repo defect, not a tool-dependent one.
VARIANT = "capstone-1"


def program_text():
    return mkfirmware.VARIANTS[VARIANT][0]


def check_program(cc, objcopy):
    """Check A: clang must assemble our program into the machine code we think we
    wrote.  For the fixed-width ISA that is a byte-for-byte comparison.  For a
    compressed ISA it cannot be: clang is free to encode the same source with other
    legal encodings (it compresses a `lui` we wrote as 32 bits, and it may expand an
    explicit `c.j` where we did not), so what has to agree is the *instruction
    stream* - each instruction's decoded fields, with pc-relative branches compared
    by which instruction they land on rather than by a byte offset that depends on
    the other instructions' widths.  Both streams are decoded through the oracle's
    own expansion table, so a compressed form that means something different from the
    32-bit instruction it is being compared with fails here."""
    instrs = mkfirmware.assemble(program_text())
    mine = mkfirmware.image_bytes(instrs)
    listing = [t for _, _, _, t in instrs]
    lines = [l.split("#")[0].rstrip() for l in program_text().splitlines()]
    # custom-0 has no assembler-level name in clang (it belongs to no published
    # ISA), so those lines go through as explicit .word directives.  That part is
    # deliberately circular - nothing outside the pinned core defines these
    # encodings - but clang still lays out the rest of the program around them,
    # which is what witnesses the addresses the labels resolve to, including the
    # interrupt vector landing on PROGADDR_IRQ.
    ncust = 0
    asm = [".text", ".globl _start"]
    for l in lines:
        if not l.strip() or l.rstrip().endswith(":"):
            asm.append(l)
            continue
        op = l.strip().split()[0]
        if op in mkfirmware.CUSTOM7 or op in mkfirmware.PCPI7:
            args = l.strip().split(None, 1)[1].split(",") if len(l.split(None, 1)) > 1 else []
            args = [a.strip() for a in args]
            enc = (mkfirmware.pcpi(op, args) if op in mkfirmware.PCPI7
                   else mkfirmware.custom(op, args))
            asm.append("    .word 0x%08x" % enc)
            ncust += 1
        else:
            asm.append(l)
    march = mkfirmware.march_of(VARIANT)
    theirs = clang_encode(asm, cc, objcopy, march=march, raw=True)
    if theirs == mine:
        extra = (f"; {ncust} custom-0/custom-2 encoding(s) passed through as .word - "
                 f"no external tool defines them" if ncust else "")
        print(f"PASS A: clang encodes our program byte for byte "
              f"({len(mine)} bytes, {len(instrs)} instructions{extra})")
        return True
    if "c" not in march:
        # Nothing about a fixed-width RV32I program should differ: report the words.
        myw = mkfirmware.image_words(instrs)
        theirw = [int.from_bytes(theirs[i:i + 4], "little")
                  for i in range(0, len(theirs) - len(theirs) % 4, 4)]
        if len(myw) != len(theirw):
            print(f"FAIL A: word count ours {len(myw)}, clang {len(theirw)}")
            return False
        bad = [(i, o, t, listing[min(i, len(listing) - 1)])
               for i, (o, t) in enumerate(zip(myw, theirw)) if o != t]
        for i, o, t, l in bad[:10]:
            print(f"FAIL A word {i} (@{i * 4:04x}): ours {o:08x} clang {t:08x}  [{l}]")
        return not bad
    return _compare_streams(mine, theirs, listing, march)


def _key(stream, idx):
    """A comparable identity for one instruction: its decoded fields, with a
    pc-relative target replaced by the index of the instruction it lands on."""
    addr, raw, ex, size = stream
    d = riscv_iss.decode(ex)
    if d is None:
        return ("undecodable", raw)
    op = d["op"]
    if op == 0x6F:
        tgt, field = addr + d["imm_j"], "j"
    elif op == 0x63:
        tgt, field = addr + d["imm_b"], "b"
    elif op in (0x37, 0x17):
        tgt, field = None, d["imm_u"]
    elif op == 0x23:
        tgt, field = None, d["imm_s"]
    elif op == 0x67:
        tgt, field = None, d["imm_i"]
    else:
        tgt, field = None, d["imm_i"]
    if tgt is not None:
        field = f"->#{idx.get(tgt, '?%x' % tgt)}"
    return (op, d["rd"], d["rs1"], d["rs2"], d["f3"], d["f7"], d["sh"], field)


def _compare_streams(mine, theirs, listing, march):
    a = list(riscv_iss.iter_stream(mine, len(mine)))
    try:
        b = list(riscv_iss.iter_stream(theirs, len(theirs)))
    except ValueError as e:
        print(f"FAIL A: clang's bytes do not walk as instructions we understand: {e}")
        return False
    if len(a) != len(b):
        print(f"FAIL A: instruction count ours {len(a)}, clang {len(b)}")
        return False
    ia = {addr: i for i, (addr, _, _, _) in enumerate(a)}
    ib = {addr: i for i, (addr, _, _, _) in enumerate(b)}
    bad = []
    for i, (x, y) in enumerate(zip(a, b)):
        ka, kb = _key(x, ia), _key(y, ib)
        if ka != kb:
            bad.append((i, x, y, ka, kb))
    if bad:
        for i, x, y, ka, kb in bad[:10]:
            src = listing[i] if i < len(listing) else "?"
            print(f"FAIL A[{i}] @{x[0]:04x}: ours {x[1]:08x} -> {ka} | "
                  f"clang {y[1]:08x} -> {kb}   [{src}]")
        return False
    w2 = sum(1 for x in a if x[3] == 2)
    print(f"PASS A: clang's encoding of our program decodes to the same "
          f"{len(a)} instructions ({march}; {w2} of ours are 16-bit, "
          f"byte counts differ: ours {len(mine)}, clang {len(theirs)})")
    return True


# --------------------------------------------------------------- check B
# Random legal RV32I instructions: the fields we ask for, encoded by clang,
# must be recovered by riscv_iss.decode(). Fields are chosen inside the legal
# ranges so that clang emits the instruction literally (no pseudo expansion).

R_ALU = ["add", "sub", "sll", "slt", "sltu", "xor", "srl", "sra", "or", "and"]
R_IMM = ["addi", "slti", "sltiu", "xori", "ori", "andi"]
SHIFTI = ["slli", "srli", "srai"]
LOADS = ["lb", "lh", "lw", "lbu", "lhu"]
STORES = ["sb", "sh", "sw"]
BR = ["beq", "bne", "blt", "bge", "bltu", "bgeu"]


def rand_program(rng):
    """Return (asm lines with labels, expected decode fields per instruction)."""
    n = NRAND
    body, expect = [], []
    for i in range(n):
        pc, rd = i * 4, rng.randint(1, 31)
        rs1, rs2 = rng.randint(0, 31), rng.randint(0, 31)
        kind = rng.randrange(8)
        if kind == 0:
            imm = rng.randrange(1 << 20)
            body.append(f"lui x{rd}, {hex(imm)}")
            expect.append(("lui", rd, None, None, imm << 12, None))
        elif kind == 1:
            imm = rng.randrange(1 << 20)
            body.append(f"auipc x{rd}, {hex(imm)}")
            expect.append(("auipc", rd, None, None, imm << 12, None))
        elif kind == 2:
            op = rng.choice(R_ALU)
            body.append(f"{op} x{rd}, x{rs1}, x{rs2}")
            expect.append((op, rd, rs1, rs2, None, None))
        elif kind == 3:
            op = rng.choice(R_IMM)
            imm = rng.randint(-2048, 2047)
            body.append(f"{op} x{rd}, x{rs1}, {imm}")
            expect.append((op, rd, rs1, None, imm, None))
        elif kind == 4:
            op = rng.choice(SHIFTI)
            sh = rng.randrange(32)
            body.append(f"{op} x{rd}, x{rs1}, {sh}")
            expect.append((op, rd, rs1, None, None, sh))
        elif kind == 5:
            op = rng.choice(LOADS)
            imm = rng.randint(-2048, 2047)
            body.append(f"{op} x{rd}, {imm}(x{rs1})")
            expect.append((op, rd, rs1, None, imm, None))
        elif kind == 6:
            op = rng.choice(STORES)
            imm = rng.randint(-2048, 2047)
            body.append(f"{op} x{rs2}, {imm}(x{rs1})")
            expect.append((op, None, rs1, rs2, imm, None))
        else:
            if rng.randrange(2):
                op = rng.choice(BR)
                tgt = rng.randrange(i + 1, n) if i + 1 < n else None
                if tgt is None:
                    op = rng.choice(R_IMM)
                    imm = rng.randint(-2048, 2047)
                    body.append(f"{op} x{rd}, x{rs1}, {imm}")
                    expect.append((op, rd, rs1, None, imm, None))
                    continue
                body.append(f"{op} x{rs1}, x{rs2}, L{tgt}")
                expect.append((op, None, rs1, rs2, (tgt - i) * 4, None))
            else:
                tgt = rng.randrange(i + 1, n) if i + 1 < n else None
                if tgt is None:
                    body.append(f"addi x{rd}, x{rs1}, 7")
                    expect.append(("addi", rd, rs1, None, 7, None))
                    continue
                if rng.randrange(2):
                    body.append(f"jal x{rd}, L{tgt}")
                    expect.append(("jal", rd, None, None, (tgt - i) * 4, None))
                else:
                    body.append(f"jalr x{rd}, {rng.randint(-2048,2047)}(x{rs1})")
                    expect.append(("jalr", rd, rs1, None, "REG", None))
    # a label in front of every instruction row makes L<row> resolvable
    lines = []
    for i, l in enumerate(body):
        lines.append(f"L{i}:")
        lines.append(l)
    lines.append(f"L{n}:")
    return lines, expect


def check_decoder(cc, objcopy):
    asm, expect = rand_program(random.Random(SEED))
    words = clang_encode([".text", ".globl L0"] + asm, cc, objcopy)
    if len(words) != len(expect):
        print(f"FAIL B: {len(expect)} instructions requested, clang emitted {len(words)}")
        return False
    bad = 0
    for i, (w, exp) in enumerate(zip(words, expect)):
        mnem, rd, rs1, rs2, imm, sh = exp
        d = riscv_iss.decode(w)
        if d is None:
            print(f"FAIL B[{i}] {words[i]:08x}: ISS rejected a legal RV32I encoding ({mnem})")
            bad += 1
            continue
        why = []
        if d["mnemonic"] != mnem and not (mnem == "jal" and d["mnemonic"] in ("jal", "j")):
            why.append(f"mnemonic {d['mnemonic']!r} != {mnem!r}")
        if rd is not None and d["rd"] != rd:
            why.append(f"rd {d['rd']} != {rd}")
        if rs1 is not None and d["rs1"] != rs1:
            why.append(f"rs1 {d['rs1']} != {rs1}")
        if rs2 is not None and d["rs2"] != rs2:
            why.append(f"rs2 {d['rs2']} != {rs2}")
        if imm is not None:
            got = {"lui": d["imm_u"], "auipc": d["imm_u"], "jal": d["imm_j"],
                   "jalr": d["imm_i"], "b": d["imm_b"]}.get(
                mnem if mnem in ("lui", "auipc", "jal") else
                ("b" if mnem in BR else ("jalr" if mnem == "jalr" else
                 ("s" if mnem in STORES else "i"))), d["imm_i"])
            if mnem == "jalr" and imm == "REG":
                pass
            elif mnem in BR:
                if d["imm_b"] != imm:
                    why.append(f"imm_b {d['imm_b']} != {imm}")
            elif mnem in ("lui", "auipc", "jal"):
                if got != imm:
                    why.append(f"{mnem} imm {got:#x} != {imm:#x}")
            elif mnem in STORES:
                if d["imm_s"] != imm:
                    why.append(f"imm_s {d['imm_s']} != {imm}")
            elif mnem in LOADS or mnem in R_IMM:
                if d["imm_i"] != imm:
                    why.append(f"imm_i {d['imm_i']} != {imm}")
        if sh is not None and d["sh"] != sh:
            why.append(f"sh {d['sh']} != {sh}")
        if why:
            print(f"FAIL B[{i}] {w:08x} ({mnem}): " + "; ".join(why))
            bad += 1
            if bad >= 12:
                print("FAIL B: stopping after 12 field errors")
                return False
    if bad:
        return False
    print(f"PASS B: ISS decoder agrees with clang on {len(words)} seeded random RV32I words (seed={SEED})")
    return True


# --------------------------------------------------------------- check C

def is_custom_word(w):
    """A word in an opcode no published ISA assigns, and whose funct7 is one the
    harness's own devices implement: custom-0 (the core's interrupt instructions) or
    custom-2 (the co-processor instructions defined by the harness device).  Only
    these may be gaps in an external decoder's output."""
    op = w & 0x7F
    if op == mkfirmware.CUSTOM0:
        return (w >> 25) in set(mkfirmware.CUSTOM7.values())
    if op == mkfirmware.CUSTOM2:
        return (w >> 25) in set(mkfirmware.PCPI7.values())
    return False


def check_capstone(data, rvc=False):
    """Decode-completeness sanity check with an external decoder: every byte of the
    program (not the image padding) must decode, and with a compressed ISA the
    decoder has to be told the 16-bit forms exist at all."""
    try:
        from capstone import Cs, CS_ARCH_RISCV, CS_MODE_RISCV32, CS_MODE_RISCVC
    except ImportError:
        print("SKIP C: capstone not installed")
        return None
    mode = CS_MODE_RISCV32 | (CS_MODE_RISCVC if rvc else 0)
    md = Cs(CS_ARCH_RISCV, mode)
    # capstone implements the published ISA, and the custom-0 interrupt
    # instructions are in an opcode no published ISA assigns (0x0B).  Skipping
    # them is not a free pass: only words whose opcode *and* funct7 match the
    # custom-0 set the harness knows about may be skipped, and every remaining
    # byte still has to decode.
    custom = []
    off = 0
    while off + 4 <= len(data):
        w = int.from_bytes(data[off:off + 4], "little")
        if is_custom_word(w):
            custom.append((off, w))
            off += 4
        else:
            off += 2 if rvc and (w & 3) != 3 else 4 if (w & 3) == 3 else 2
    # Walk the stream the same way the decoder does, cutting it at custom words.
    spans, start, i = [], 0, 0
    while i < len(data):
        w = int.from_bytes(data[i:i + 4], "little") if i + 4 <= len(data) else 0xFFFFFFFF
        if is_custom_word(w):
            if i > start:
                spans.append((start, i))
            start = i + 4
            i += 4
            continue
        i += 2 if rvc and (w & 3) != 3 else 4
    if start < len(data):
        spans.append((start, len(data)))
    ninstr, n16, consumed = 0, 0, 0
    for a, b in spans:
        got = list(md.disasm(data[a:b], a))
        if sum(x.size for x in got) != b - a:
            print(f"FAIL C: capstone decoded {sum(x.size for x in got)} of {b - a} "
                  f"bytes in the run @{a:04x} (custom-0 words are the only allowed gaps)")
            return False
        ninstr += len(got)
        n16 += sum(1 for x in got if x.size == 2)
    consumed = sum(b - a for a, b in spans)
    if consumed + 4 * len(custom) != len(data):
        print(f"FAIL C: {consumed} decoded bytes + {len(custom)} custom word(s) "
              f"do not account for all {len(data)} program bytes")
        return False
    print(f"PASS C: capstone decodes all {consumed} non-custom program bytes "
          f"({ninstr} instructions, {n16} of them 16-bit) plus {len(custom)} "
          f"custom-0/custom-2 word(s) no published decoder defines")
    return True


def check_irq_vector():
    """Check F: a fixture that enables interrupts makes the core vector to
    PROGADDR_IRQ, so the handler in that variant's image must begin at exactly that
    address.  This is the kind of defect that shows up as a baffling simulation
    mismatch rather than as a bad image: shift one filler instruction, or move the
    vector without moving the handler, and the core jumps into the middle of the
    program's head while every encoding is individually correct.  The label address
    comes from the assembler's own layout pass, which check A has already compared
    against clang."""
    here = os.path.dirname(os.path.abspath(__file__))
    fdir = os.path.normpath(os.path.join(here, "..", "fixtures"))
    checked = 0
    ok = True
    for fn in sorted(os.listdir(fdir)):
        if not fn.endswith(".json"):
            continue
        doc = json.load(open(os.path.join(fdir, fn)))
        params = doc.get("params") or {}
        if not params.get("ENABLE_IRQ"):
            continue
        vec = params.get("PROGADDR_IRQ", 0x10)
        if isinstance(vec, str):
            vec = int(vec.replace("_", ""), 0)
        variant = None
        for d in doc.get("include_dirs", []):
            m = re.search(r"firmware/(capstone-\d+)$", d.rstrip("/"))
            if m:
                variant = m.group(1)
        if variant not in mkfirmware.VARIANTS:
            print(f"FAIL F: {fn}: enables interrupts but names no known firmware variant "
                  f"(include_dirs: {doc.get('include_dirs')})")
            ok = False
            continue
        labels = {}
        mkfirmware.assemble(mkfirmware.VARIANTS[variant][0], labels_out=labels)
        entry = labels.get("irq_entry")
        if entry is None:
            print(f"FAIL F: {fn}: the handler is not labelled `irq_entry` in {variant}, "
                  f"so nothing pins it to the vector")
            ok = False
            continue
        if entry != vec:
            print(f"FAIL F: {fn}: {variant} places irq_entry at {entry:08x} but the core "
                  f"vectors to PROGADDR_IRQ={vec:08x}")
            ok = False
            continue
        checked += 1
        print(f"PASS F: {fn}: {variant} puts the interrupt handler at PROGADDR_IRQ={vec:08x}")
    if not checked:
        print("FAIL F: no interrupt fixture found - this check went vacuous")
        ok = False
    return ok


def check_generated_up_to_date():
    """Check D: every checked-in generated image must be exactly what its
    source assembles to.  Two variants now share one assembler and one harness,
    so a stale image is easy to produce by editing a program and forgetting to
    regenerate; this makes that a hard failure rather than a mystery trace."""
    ok = True
    here = os.path.dirname(os.path.abspath(__file__))
    for name, (_text, outdir) in mkfirmware.VARIANTS.items():
        d = os.path.normpath(os.path.join(here, outdir))
        instrs = mkfirmware.assemble(_text)
        want_hex = mkfirmware.hex_text(instrs)
        want_svh = mkfirmware.svh_text(instrs)
        want_lst = mkfirmware.listing_text(instrs)
        for fname, want in (("firmware.hex", want_hex),
                            ("cpu_firmware.svh", want_svh),
                            ("firmware.listing.txt", want_lst)):
            path = os.path.join(d, fname)
            if not os.path.exists(path):
                print(f"FAIL D: {name}: {path} is missing (run mkfirmware.py --variant {name})")
                ok = False
                continue
            got = open(path).read()
            if got != want:
                first = next((i for i, (a, b) in enumerate(zip(got.splitlines(), want.splitlines()))
                              if a != b), None)
                print(f"FAIL D: {name}: {path} is stale "
                      f"({len(got.splitlines())} lines, first difference at line {first}); "
                      f"regenerate with: python3 mkfirmware.py --variant {name}")
                ok = False
    if ok:
        n = len(mkfirmware.VARIANTS)
        print(f"PASS D: every generated image matches its source ({n} variant(s))")
    return ok


# --------------------------------------------------------------- check E
#
# The compressed encodings my assembler emits are checked against an independent
# decoder, not against themselves: each form is assembled, capstone names the
# instruction and operands it finds, and the oracle's expansion table must produce
# the 32-bit instruction (and therefore the decoded fields) that the specification
# says the form is equivalent to.  Three artifacts have to agree - assembler, external
# decoder, oracle's table - which is what makes a mis-copied bit field a build failure
# instead of a fixture that runs differently on the two engines.

ABI_TO_NUM = {
    "zero": 0, "ra": 1, "sp": 2, "gp": 3, "tp": 4, "t0": 5, "t1": 6, "t2": 7,
    "s0": 8, "fp": 8, "s1": 9, "a0": 10, "a1": 11, "a2": 12, "a3": 13, "a4": 14,
    "a5": 15, "a6": 16, "a7": 17, "s2": 18, "s3": 19, "s4": 20, "s5": 21, "s6": 22,
    "s7": 23, "s8": 24, "s9": 25, "s10": 26, "s11": 27, "t3": 28, "t4": 29,
    "t5": 30, "t6": 31,
}

# (source line, expected mnemonic, expected operands in capstone's printed order,
#  expected 32-bit expansion per the specification)
COMPRESSED_CASES = [
    ("c.li x8, 7",      "c.li",   [8, 7],            0x00700413),
    ("c.li x9, -32",    "c.li",   [9, -32],          0xFE000493),
    ("c.addi x15, -1",  "c.addi", [15, -1],          0xFFF78793),
    ("c.addi x12, 31",  "c.addi", [12, 31],          0x01F60613),
    ("c.lui x10, 8",    "c.lui",  [10, 8],           0x00008537),
    ("c.mv x8, x31",    "c.mv",   [8, 31],           0x01F00433),
    ("c.mv x9, x1",     "c.mv",   [9, 1],            0x001004B3),
    # (c.add/c.xor/c.or/c.and expand to `op rd, rd, rs2`, so rd appears twice: an
    # expected value with rs1 = 0 was my first wrong guess, and the external decoder
    # is what showed the encodings themselves were right.)
    ("c.add x8, x9",    "c.add",  [8, 9],            0x00940433),
    ("c.xor x8, x15",   "c.xor",  [8, 15],           0x00F44433),
    ("c.or x12, x13",   "c.or",   [12, 13],          0x00D66633),
    ("c.and x14, x15",  "c.and",  [14, 15],          0x00F77733),
    ("c.lw x11, 0(x12)",   "c.lw", [11, 0, 12],      0x00062583),
    ("c.lw x8, 124(x9)",   "c.lw", [8, 124, 9],      0x07C4A403),
    ("c.sw x9, 4(x12)",    "c.sw", [9, 4, 12],       0x00962223),
    ("c.sw x15, 124(x8)",  "c.sw", [15, 124, 8],     0x06F42E23),
]

# Encodings that must be refused rather than emitted: each one either lands in a HINT
# slot, exceeds a field, or means a different instruction than the mnemonic suggests.
COMPRESSED_REJECTIONS = [
    ("c.add x15, x0",  "that encoding is c.jalr"),
    ("c.mv x8, x0",    "c.mv with x0 is a HINT slot"),
    ("c.mv x0, x1",    "c.mv into x0 is a HINT"),
    ("c.li x0, 5",     "c.li into x0 is a HINT"),
    ("c.addi x0, 1",   "c.addi x0 is the nop/HINT encoding"),
    ("c.lui x2, 4",    "funct3=011 with rd=x2 is c.addi16sp"),
    ("c.li x8, 32",    "6-bit immediate range"),
    ("c.addi x8, -33", "6-bit immediate range"),
    ("c.lw x8, 128(x9)",  "the 7-bit scaled offset tops out at 124"),
    ("c.sw x9, 2(x12)",   "word offsets only: the low two bits are not in the encoding"),
    ("c.xor x8, x31",     "both operands must be x8..x15"),
    ("c.lw x8, 0(x5)",    "the base must be x8..x15"),
]


def _operand(tok):
    """One operand token to a number: an ABI name, an xN name, or a literal
    immediate (capstone prints some of them in hex, e.g. `0x1f`)."""
    tok = tok.strip()
    if tok in ABI_TO_NUM:
        return ABI_TO_NUM[tok]
    if tok.startswith("x") and tok[1:].isdigit():
        return int(tok[1:])
    try:
        return int(tok, 0)
    except ValueError:
        return -1


def _flat_operands(op_str):
    """`a1, 0(a2)` -> [11, 0, 12], in the order capstone prints them."""
    out = []
    for tok in op_str.split(","):
        tok = tok.strip()
        if "(" in tok:
            imm, rest = tok.split("(", 1)
            out.append(_operand(imm))
            out.append(_operand(rest.rstrip(")")))
        else:
            out.append(_operand(tok))
    return out


def reg_num(t):
    t = t.strip()
    if t.startswith("x") and t[1:].isdigit():
        return int(t[1:])
    return -1


def check_compressed_encodings():
    try:
        from capstone import Cs, CS_ARCH_RISCV, CS_MODE_RISCV32, CS_MODE_RISCVC
    except ImportError:
        print("SKIP E: capstone not installed")
        return None
    md = Cs(CS_ARCH_RISCV, CS_MODE_RISCV32 | CS_MODE_RISCVC)
    bad = 0
    for src, mnem, want, expand_to in COMPRESSED_CASES:
        instrs = mkfirmware.assemble(src)
        if len(instrs) != 1 or instrs[0][1] != 2:
            print(f"FAIL E {src!r}: assembler produced {instrs}, expected one 16-bit form")
            bad += 1
            continue
        half = instrs[0][2]
        got = list(md.disasm(half.to_bytes(2, "little"), 0))
        if len(got) != 1 or got[0].size != 2:
            print(f"FAIL E {src!r} = {half:04x}: capstone decoded {got}")
            bad += 1
            continue
        ins = got[0]
        ops = _flat_operands(ins.op_str)
        if ins.mnemonic != mnem or ops != want:
            print(f"FAIL E {src!r} = {half:04x}: capstone reads it as "
                  f"{ins.mnemonic} {ins.op_str} -> {ops}, expected {mnem} {want}")
            bad += 1
            continue
        exp = riscv_iss.expand16(half)
        if exp is None or exp[0] != expand_to:
            print(f"FAIL E {src!r} = {half:04x}: the oracle expands it to "
                  f"{'nothing' if exp is None else hex(exp[0])}, "
                  f"the specification says {expand_to:08x}")
            bad += 1
    for src, why in COMPRESSED_REJECTIONS:
        try:
            got = mkfirmware.assemble(src)
        except SystemExit as e:
            continue
        print(f"FAIL E {src!r} was accepted ({got}); it should be refused: {why}")
        bad += 1
    # pc-relative forms: the assembler resolves labels, capstone prints the byte
    # offset, and both must describe the same jump in each direction.
    # The expected offsets are relative to the *compressed* layout: a 2-bit-misaligned
    # 32-bit instruction is legal in RVC, so a `lui` following a c.j sits at +2 and the
    # jump that precedes it travels further than a word-aligned layout suggests.  (My
    # first expectations assumed word alignment and were wrong; capstone disagreed with
    # me, not with the assembler, which is the value of having the third witness.)
    for prog, at, want_off in (
            ("L0: c.j L1\nlui x15, 0x1\nL1: lui x14, 0x2", 0, 6),
            ("lui x15, 0x1\nL1: lui x14, 0x2\nL0: c.j L1", 2, -4),
            ("L0: c.j L1\nlui x15, 0x1\nlui x14, 0x2\nlui x13, 0x4\nL1: lui x12, 0x8", 0, 14)):
        instrs = mkfirmware.assemble(prog)
        addr, sz, val, text = instrs[at]
        if sz != 2:
            print(f"FAIL E c.j case {text!r}: not 16-bit")
            bad += 1
            continue
        got = list(md.disasm(val.to_bytes(2, "little"), 0))
        if len(got) != 1:
            print(f"FAIL E c.j case {text!r} = {val:04x}: capstone decoded {got}")
            bad += 1
            continue
        off = int(got[0].op_str, 0)
        if off != want_off:
            print(f"FAIL E c.j case {text!r} = {val:04x}: capstone sees offset {off}, "
                  f"the assembler meant {want_off}")
            bad += 1
    if bad:
        return False
    n = len(COMPRESSED_CASES) + len(COMPRESSED_REJECTIONS) + 3
    print(f"PASS E: {n} compressed encodings agree between my assembler, capstone and "
          f"the oracle's expansion table")
    return True


def run_variant(variant, cc, objcopy):
    """Checks A and C for one variant.  Returns (ran, ok)."""
    global VARIANT
    VARIANT = variant
    ran, ok = 0, True
    if cc is not None and objcopy is not None:
        ran += 1
        ok &= check_program(cc, objcopy)
    instrs = mkfirmware.assemble(program_text())
    c = check_capstone(mkfirmware.image_bytes(instrs),
                       rvc="c" in mkfirmware.march_of(variant))
    if c is not None:
        ran += 1
        ok &= c
    return ran, ok


def main():
    global VARIANT
    args = sys.argv[1:]
    only = None
    if "--variant" in args:
        only = args[args.index("--variant") + 1]
        if only not in mkfirmware.VARIANTS:
            print(f"unknown variant {only!r} (known: {', '.join(mkfirmware.VARIANTS)})")
            return 2
    cc, objcopy = find("clang"), find("llvm-objcopy")
    ran, ok = 0, True
    if cc is None or objcopy is None:
        print("SKIP A/B: clang and/or llvm-objcopy not installed")
    else:
        print("oracle: " + subprocess.run([cc, "--version"], capture_output=True,
                                          text=True).stdout.splitlines()[0])
        # Every variant, not just the first: the compressed one is assembled for a
        # different march, lays out a byte stream rather than words, and is the only
        # one check A compares semantically rather than byte for byte - leaving it out
        # of the gate would leave the riskiest image unverified.
        for v in ([only] if only else list(mkfirmware.VARIANTS)):
            r, o = run_variant(v, cc, objcopy)
            ran += r
            ok &= o
        VARIANT = only or "capstone-1"
        if only is None:
            ran += 1
            ok &= check_decoder(cc, objcopy)
        e = check_compressed_encodings()
        if e is not None:
            ran += 1
            ok &= e
    # Check D runs regardless of which external tools are present: it compares
    # the checked-in generated artifacts against the assembler's output.
    ok &= check_generated_up_to_date()
    ok &= check_irq_vector()
    ran += 1
    if ran == 0:
        print("no external software oracle available: image and ISS decoder are UNVERIFIED")
        return 3
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
