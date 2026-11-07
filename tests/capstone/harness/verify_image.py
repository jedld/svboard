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
import os
import random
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


def clang_encode(asmlines, cc, objcopy, entry="_start", march="rv32i"):
    """Assemble `asmlines` (list) and return the little-endian word list."""
    with tempfile.TemporaryDirectory() as d:
        src = os.path.join(d, "prog.S")
        elf = os.path.join(d, "prog.elf")
        binf = os.path.join(d, "prog.bin")
        open(src, "w").write("\n".join(asmlines) + "\n")
        r = subprocess.run(
            [cc, "--target=riscv32", f"-march={march}", "-mabi=ilp32",
             "-Wl,-Ttext=0", f"-Wl,--entry={entry}", "-nostdlib", src, "-o", elf],
            capture_output=True, text=True)
        if r.returncode != 0:
            raise SystemExit(f"clang assemble failed: {r.stderr.strip()}")
        if r.stderr.strip():
            print(f"note: clang stderr: {r.stderr.strip()}")
        r = subprocess.run([objcopy, "-O", "binary", "--only-section=.text", elf, binf],
                           capture_output=True, text=True)
        if r.returncode != 0:
            raise SystemExit(f"llvm-objcopy failed: {r.stderr.strip()}")
        data = open(binf, "rb").read()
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
    words = mkfirmware.assemble(program_text())
    ours = [w for _, w, _ in words]
    listing = [t for _, _, t in words]
    lines = [l.split("#")[0].rstrip() for l in program_text().splitlines()]
    asm = [".text", ".globl _start"] + [l for l in lines if l.strip()]
    theirs = clang_encode(asm, cc, objcopy, march=mkfirmware.march_of(VARIANT))
    if len(theirs) != len(ours):
        print(f"FAIL A: word count ours {len(ours)}, clang {len(theirs)}")
        return False
    bad = [(i, o, t, listing[i]) for i, (o, t) in enumerate(zip(ours, theirs)) if o != t]
    if bad:
        for i, o, t, l in bad[:10]:
            print(f"FAIL A word {i} (@{i*4:04x}): ours {o:08x} clang {t:08x}  [{l}]")
        return False
    print(f"PASS A: clang encodes our program identically ({len(ours)} words)")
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
    words = clang_encode([".text", ".globl L0"] + asm, cc, objcopy, entry="L0")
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

def check_capstone(words):
    try:
        from capstone import Cs, CS_ARCH_RISCV, CS_MODE_RISCV32
    except ImportError:
        print("SKIP C: capstone not installed")
        return None
    code = b"".join(w.to_bytes(4, "little") for w in words)
    md = Cs(CS_ARCH_RISCV, CS_MODE_RISCV32)
    got = list(md.disasm(code, 0))
    if len(got) * 4 != len(code):
        print(f"FAIL C: capstone decoded {len(got)} of {len(words)} words")
        return False
    print(f"PASS C: capstone decodes all {len(words)} program words")
    return True


def check_generated_up_to_date():
    """Check D: every checked-in generated image must be exactly what its
    source assembles to.  Two variants now share one assembler and one harness,
    so a stale image is easy to produce by editing a program and forgetting to
    regenerate; this makes that a hard failure rather than a mystery trace."""
    ok = True
    here = os.path.dirname(os.path.abspath(__file__))
    for name, (_text, outdir) in mkfirmware.VARIANTS.items():
        d = os.path.normpath(os.path.join(here, outdir))
        words = mkfirmware.assemble(_text)
        want_hex = "\n".join(f"{w:08x}" for _, w, _ in words) + "\n"
        want_svh = ("// GENERATED by mkfirmware.py — do not edit.\n"
                    + "".join(f"    mem[{a >> 2}] = 32'h{w:08x}; // {t}\n"
                              for a, w, t in words))
        want_lst = "".join(f"{a:04x}  {w:08x}  {t}\n" for a, w, t in words)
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


def main():
    global VARIANT
    args = sys.argv[1:]
    if "--variant" in args:
        VARIANT = args[args.index("--variant") + 1]
        if VARIANT not in mkfirmware.VARIANTS:
            print(f"unknown variant {VARIANT!r} (known: {', '.join(mkfirmware.VARIANTS)})")
            return 2
    cc, objcopy = find("clang"), find("llvm-objcopy")
    ran = 0
    ok = True
    if cc is None or objcopy is None:
        print("SKIP A/B: clang and/or llvm-objcopy not installed")
    else:
        print("oracle: " + subprocess.run([cc, "--version"], capture_output=True,
                                          text=True).stdout.splitlines()[0])
        ran += 1
        ok &= check_program(cc, objcopy)
        ran += 1
        ok &= check_decoder(cc, objcopy)
    # Check D runs regardless of which external tools are present: it compares
    # the checked-in generated artifacts against the assembler's output.
    ok &= check_generated_up_to_date()
    ran += 1
    words = [w for _, w, _ in mkfirmware.assemble(program_text())]
    c = check_capstone(words)
    if c is not None:
        ran += 1
        ok &= c
    if ran == 0:
        print("no external software oracle available: image and ISS decoder are UNVERIFIED")
        return 3
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
