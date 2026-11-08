# Capstone: pinned PicoRV32, differential parity plus an architectural oracle

This directory holds the project's capstone test: third-party RTL of known
provenance, an independently authored SoC harness, a deterministic program
image, and an independent ISA oracle.  It exists to answer one question with
evidence: **does svboard run real, unmodified Verilog identically to Icarus
Verilog, and does the design then behave to architectural specification?**

## Three separate results — never merged

| layer | what is compared | tool | reported as |
|---|---|---|---|
| RTL parity | Icarus `vvp` traces vs svboard traces, sample for sample | `iverilog` + `vvp` vs `svboard` | `rtl-parity=PASS/FAIL` |
| architectural oracle | the ordered bus-commit stream and RAM window vs an ISS run of the same image | `riscv_iss.py` | `oracle=PASS/FAIL` |
| program self-check | the commits the program itself decided it would make: expected markers, and failure markers that must never appear - checked in *each* engine separately | the fixture manifest (`expect_commits` / `forbid_commits`) | `selfcheck=PASS/FAIL`, or no column at all when undeclared |
| image/oracle self-check | the program image and the ISS decoder against external software (clang, capstone) | `verify_image.py` | `image-oracle PASS/SKIP` |

RTL parity is *only* Icarus versus svboard.  The ISS never participates in it,
and an oracle PASS is never reported as RTL parity (or the reverse): a fixture
prints its statuses on one line and each has its own detail block.

The program self-check layer exists because there is a gap the other two do not
cover.  Two engines can agree perfectly while the machine does the wrong thing,
and for a fixture with no architectural oracle (custom-0 interrupts, custom-2
co-processor work) there is nobody external to say otherwise.  So the program
itself decides: it computes each answer a second way with ordinary RV32I
instructions, branches, and commits a different word depending on which way the
comparison went.  The fixture then states which words must appear, in order, and
which must never appear.

That separation is not decoration.  With the co-processor fixture below, a
deliberate fault injected into the harness device (xor returning `a ^ b ^ 1`) left
`rtl-parity=PASS` - both engines agreed perfectly, on a machine that was now
computing the wrong answer - and the run failed only at the third layer:

```
cpu_pcpi rtl-parity=PASS oracle=n/a selfcheck=FAIL cycles=57 observations=5400 commits=2
  self-check | Icarus: expected commit 0000005a at 40000000 never appeared after 0 earlier
               commit(s); the program committed [000000a5 00000000]
```

An undeclared layer prints no column at all, which is deliberately different from
`oracle=n/a`: a layer that does not apply is a statement, while a layer nobody
declared is simply absent.  `--capstone --list` prints each fixture's commit
assertions so the manifest can be audited without running anything.

## Layout

```
tests/capstone/
  picorv32/            pinned upstream RTL + COPYING + PROVENANCE.md  (do not edit)
  picorv32.f           file list used for the plain compile check
  harness/
    cpu_top.v          authored SoC harness: memory model, trace port, halt port
    mkfirmware.py      deterministic two-pass RV32I assembler (authored here)
    firmware.hex       program image, one 32-bit word per line
    cpu_firmware.svh   the same image as `mem[i] = 32'h…;` text (no $readmemh)
    firmware.listing.txt  source listing with per-word encodings
    riscv_iss.py       independent RV32I architectural oracle (ISS)
    verify_image.py    clang/capstone checks of the image and of the ISS decoder
  fixtures/
    cpu_rv32i.json     the capstone manifest (schema `svboard-capstone/1`)
```

## Provenance and licence

`picorv32/PROVENANCE.md` records the pinned revision
(`ef203c2b0a3fb793280f5114941416c425c5b461`), the sha256 of the vendored
`picorv32.v`, and the ISC licence (`picorv32/COPYING`).  The RTL is vendored
byte-for-byte: **`picorv32.v` is never edited.**  When a simulation gap blocks
the capstone, either the svboard engine is fixed generically or the gap is
recorded in the manifest as an expected failure — patching upstream RTL is not
an option.  `svboard --capstone --list` prints the manifest, the referenced
source files (each marked present/MISSING), the declared unknown exclusions and
the provenance records it found, so provenance drift is visible in one command.

## Determinism: both engines must see the same thing

Same RTL files, same parameters, same program image, same stimulus, same
clocking pattern, same observation points, same widths, same phases.  The
core configuration is pinned explicitly in the harness instantiation, so
neither engine can pick up a different module default:

```verilog
picorv32 #(
    .ENABLE_COUNTERS(0),  .ENABLE_COUNTERS64(0),   .ENABLE_REGS_16_31(1),
    .ENABLE_REGS_DUALPORT(1), .LATCHED_MEM_RDATA(0), .TWO_STAGE_SHIFT(1),
    .BARREL_SHIFTER(0),   .TWO_CYCLE_COMPARE(0),   .TWO_CYCLE_ALU(0),
    .COMPRESSED_ISA(0),   .CATCH_MISALIGN(0),      .CATCH_ILLINSN(0),
    .ENABLE_PCPI(0),      .ENABLE_MUL(0),          .ENABLE_FAST_MUL(0),
    .ENABLE_DIV(0),       .ENABLE_IRQ(0),          .ENABLE_IRQ_QREGS(0),
    .ENABLE_IRQ_TIMER(0), .ENABLE_TRACE(0),        .REGS_INIT_ZERO(1),
    .MASKED_IRQ(32'h0000_0000), .LATCHED_IRQ(32'h0000_0000),
    .PROGADDR_RESET(32'h0000_0000), .PROGADDR_IRQ(32'h0000_0010),
    .STACKADDR(32'h0000_0400)
) core (...);
```

The harness loads the firmware as literal Verilog text
(`cpu_firmware.svh`, included by `cpu_top.v`) rather than `$readmemh`, and the
generated testbench is Verilog-2001-strict-safe so a strict-mode Icarus run
sees the same source.

Clock pattern, per cycle, identical in both engines:

1. drive inputs while the clock is low;
2. sample every observation point **pre** (before the rising edge);
3. apply the rising edge and let non-blocking assignments settle;
4. sample every observation point **post**;
5. apply the falling edge.

Observations start at `observe_from_cycle` (3 for this fixture).  Reset and
initialization are deliberately *not* observations: before the first committed
edge the core's registers hold whatever the RTL puts there, and PicoRV32 drives
X into several of them on decode paths it does not implement.  Both engines now
agree on that state - reset leaves a variable at x and an undriven net at z,
the way Icarus does - but the region is still excluded from comparison because
no architectural claim depends on it.  The excluded region is stated in the
manifest and printed with the result; it is not hidden.

Reset during the run is part of the stimulus contract too.  A fixture may
declare extra pulses on the reset port:

```json
"reset_pulses": [{"start_cycle": 120, "cycles": 2}, {"start_cycle": 400, "cycles": 4}]
```

Cycle numbers index the same counter that indexes observations, so a pulse lands
on exactly the same run cycle in both engines.  There is one definition of the
answer - `CapFixture::reset_active()` for the Rust stepper and
`reset_condition_verilog()` for the generated bench, both derived from the same
field - which is what the unit test
`reset_pulses_are_validated_and_drive_both_engines_from_one_definition` pins.
The loader rejects zero-length, overlapping, past-timeout and
inside-the-initial-reset pulses, because a malformed pulse would look exactly
like a real one in a trace diff.

A fixture can also drive a *level* on any other declared input for a window of run
cycles.  Until this existed, a fixture could schedule reset and nothing else, so
there was no way at all to raise an interrupt request - or any other stimulus the
core reacts to and then consumes - at a chosen cycle:

```json
"inputs": [{"name": "rst", "width": 1}, {"name": "irq_i", "width": 32}],
"input_pulses": [{"signal": "irq_i", "start_cycle": 20, "cycles": 300, "value": 1}]
```

Again there is one definition, used by both engines: `CapFixture::input_level()`
for the Rust stepper and `input_drive_verilog()` for the generated bench, which
emits `irq_i = ((c >= 20) && (c < 320)) ? 32'd1 : 32'd0;` for the schedule above.
Windows are half-open and use the same cycle numbering as the observations.  A
window must name a declared input (that is what tells both engines the signal
exists and how wide it is), must not overlap another window on the same signal,
must not fall inside the initial reset and must fit inside `timeout_cycles`; the
reset port is refused here because reset already has its own mechanism.  The unit
test `input_pulses_drive_both_engines_from_one_definition` pins the levels, the
exact generated text and every rejection.

The wait pattern is a function of the *transaction count*, never of wall-clock
time or of how fast a simulator runs, which is why the two engines see the same
schedule; `--capstone` prints the parameter set on the run line (`config |`) and
in `--capstone --list`, so a configuration difference cannot hide inside a
number.

## Unknown values are declared, never tolerated

Unknowns fail by default.  A signal may only be excused by a structured
declaration in the fixture:

```json
{ "signal": "mem_wdata", "until_cycle": 4, "note": "why this is allowed" }
```

`from_cycle` and `until_cycle` bound the window (inclusive); without them the
window spans the whole run.  A signal may be named more than once, and a sample
is excused if any window for that signal covers its cycle.  A sample outside
every window, or on a signal with no declaration, fails:

```json
{ "signal": "c_decoded_imm", "from_cycle": 159, "until_cycle": 189,
  "note": "the window re-opens after the reset pulse at cycle 120" }
```

A window never drops a sample that both engines resolve - it can only excuse a
sample that has no logic value on one side or the other - so narrowing windows
costs nothing in comparison strength and gains the ability to notice a *new*
unknown.  The windows for the mid-run-reset fixture were not guessed: they are
generated from the normalized traces of the failing run (see *Tooling*).  Both
engines are audited with the same rules, so neither side passes by producing
fewer unknowns.  Excluded samples are removed from both traces *after* the
audit, are counted per engine and signal, and the counts are printed with the
result — e.g. `Icarus: 740 of 1226 sample(s) of c_alu_out_q had no logic value
(cycles 3..=615) … 486 sample(s) … are still compared`.  An unknown outside a
declaration's window, or on a signal with no declaration, is a hard failure.

Unbounded declarations are a trap: they keep passing while the signal goes
unknown anywhere, including in places nobody meant to excuse.  Both capstone
fixtures therefore carry `until_cycle` bounds set to the *observed* last unknown
cycle of each signal (read from the audit output, not guessed), so an unknown
appearing later in the run — or an unknown that a change in the engine starts
producing — fails instead of quietly disappearing.  Tightening the bounds did not
change either fixture's verdict, which is the check that the bound is honest.

## When an architectural layer does not apply

A capstone fixture runs two layers, and a fixture is allowed to state that the
second one genuinely does not apply - by declaring why, never by leaving the
oracle out:

```json
"oracle_skip": "The ISS models one uninterrupted architectural run from reset to halt ..."
```

That prints `oracle=n/a` with the reason and reports how many commits the engines
still produced; it is not counted as a pass, and `oracle` plus `oracle_skip`
together is a validation error.  A *skip* (a tool that could not run) remains a
hard failure in a required job - `n/a` is the only way to be red-free without
being vague.

## Tooling

```bash
# regenerate the allow_unknown windows of a fixture from the traces of its last
# failing run (target/capstone-failures/<id>/{icarus,svboard}-trace.txt)
python3 tests/capstone/harness/tune_unknowns.py \
  tests/capstone/fixtures/cpu_rv32i_rst.json --report
python3 tests/capstone/harness/tune_unknowns.py \
  tests/capstone/fixtures/cpu_rv32i_rst.json --write
```

The tool prints the region table (which signal is unknown over which cycle
ranges, merged across gaps of at most `--merge-gap` cycles, default 8) and can
write the fixture.  Run it after changing *stimulus*, not after changing the
engine: an engine change should shrink or clear unknown regions, so a fixture
that suddenly needs wider windows after an engine edit deserves a look rather
than a rewrite.

### The image self-checks (A-F)

`verify_image.py` runs without touching either simulator; it checks the *program image*
and the oracle's own decoder against external software.  Checks A and C run once per
variant - the compressed variant is the riskiest image, so leaving it out of the gate
would be exactly the wrong place to save time - B and E once overall, and D always:

| check | what it pins | external witness |
| --- | --- | --- |
| A | clang assembles our source into the machine code we claim: byte-for-byte for fixed-width ISAs, instruction-stream equality for a compressed one.  custom-0 and custom-2 lines (see the interrupt and co-processor sections) go through as `.word`, so clang witnesses the layout around them, not the encodings - nothing outside this repo defines those | clang |
| B | the ISS decoder recovers the exact fields of 500 seeded legal RV32I encodings | clang |
| C | every program byte decodes, with the 16-bit forms enabled only for a compressed march.  The only allowed gaps are words whose opcode *and* `funct7` match the custom-0 or custom-2 sets this repo defines; everything else must decode | capstone |
| D | every checked-in generated image, listing and `cpu_firmware.svh` equals what its source assembles to (all variants) | none needed |
| E | every compressed encoding my assembler emits is named back with the same operands, expands to the specified 32-bit instruction, and the encodings that must be refused are refused | capstone |
| F | a fixture that enables interrupts vectors to `PROGADDR_IRQ`, and that variant's program must place its `irq_entry` label at exactly that address | none needed (the assembler's own layout pass, already witnessed by A) |

## The commit contract (what the oracle checks)

The harness defines a commit as a *completed* write transaction on the bus, not
an internal strobe:

```verilog
o_store <= mem_valid & mem_ready & ~mem_instr & (mem_wstrb != 0);
```

Every commit records address, data and byte strobes in order.  The ISS models
the same bus convention: sub-word stores are reported at the word-aligned
address with the enabled byte-lane strobe and the byte placed in its own lane.
Comparison masks data to the enabled lanes, because PicoRV32 replicates a
sub-word value across the word while the oracle places it in its lane — the
masked-off lanes carry no information and must not create a false mismatch.

## Running it

```bash
make capstone        # SVBOARD_CAPSTONE_REQUIRED=1, tier extended, + image checks
make capstone-list   # manifest, file presence, unknown exclusions, provenance
./target/release/svboard --capstone --tier extended
./target/release/svboard --capstone --tier all --image-oracle
```

With `SVBOARD_CAPSTONE_REQUIRED=1` (set by the make target) a *skip* — a
missing tool, an unbuildable bench — is a hard failure instead of a free pass.
On failure the run writes both normalized traces and a replay file under
`target/capstone-failures/<fixture>/`, so a divergence can be diffed without
re-running either engine.

The gate has been observed red on GitHub Actions (run 42368151174) for a reason
local runs could not see: the 276-word firmware image was never committed,
because `.gitignore` ignores `*.hex`, and only the fresh CI checkout lacked it.
Check D of `verify_image.py` named the missing file exactly.  Generated artifacts
a fixture depends on are therefore committed and verified against their source
(the `tests/capstone/firmware/` tree is explicitly un-ignored), and a gate that
runs on a clean checkout is worth having for precisely this class of mistake.

## Current status

`cpu_rv32i` (tier `extended`, profile `two-state single-clock sync-reset
verilog-2001-subset`, 38 observation points including pipeline-internal probes):

```
cpu_rv32i rtl-parity=PASS oracle=PASS cycles=616 observations=46620 commits=31
  oracle | 31 commits match the ISS on both engines; RAM window matches; 112 steps, signature deef47df
```

Both engines run to the halt port in 616 cycles and agree on every compared
sample; the ISS, run separately on the same image, produces the same 31-commit
stream and the same RAM window.  27 unknown declarations apply, and the printed
per-signal counts show exactly what was excluded and what was still compared.

`cpu_rv32i_ws` is the same pinned core, same image, same memory map — only the
memory's latency changes, through top-level parameters that both engines receive
identically (`WAIT_CYCLES=2`, `WAIT_EVERY=3`: every third bus transaction
counted from reset is held two extra cycles before `mem_ready` rises):

```
cpu_rv32i_ws rtl-parity=PASS oracle=PASS cycles=725 observations=54904 commits=31
  config | picorv32_ez_top params: WAIT_CYCLES=2, WAIT_EVERY=3 (identical in both engines)
  oracle | 31 commits match the ISS on both engines; RAM window matches; 112 steps, signature deef47df
```

The interesting part of that pair of rows is what did *not* change: 164 bus
transactions in both configurations (measured directly on the harness), 31
commits, the same RAM window and the same halt signature, while the run grew by
109 cycles and the longest `valid && !ready` stretch went from 1 to 3 cycles.
A memory model that duplicated or dropped a request across a wait would change
the commit stream or the signature, and both engines would still have to agree
sample-for-sample.

`cpu_rv32i_long` runs a *different program* — variant `capstone-2`, 276 words
instead of 95 — through the same pinned core, the same harness and the same
memory map:

```
cpu_rv32i_long rtl-parity=PASS oracle=PASS cycles=3194 observations=242548 commits=115
  oracle | 115 commits match the ISS on both engines; RAM window matches; 593 steps, signature 15a86bf3
```

It adds the coverage the plan asked stage 4 for: register-form shifts with
shamt masking (amounts 0, 1, 31, 32, 33 and 31-reached-by-shifting), immediate
shifts at both edges, ALU at INT_MIN/INT_MAX where the result must wrap,
byte/half/word stores into every lane of a word plus the read-back that proves
the untouched lanes kept their value, store-then-load of one address, dependent
ALU chains, load-use at zero, one and two instructions of spacing, all six real
branches taken and not taken, two loops that write then read the signature
window, a loop whose exit is decided by a value read back from RAM, nested
`jal`/`jalr` calls with saved links, a computed `jalr` with an odd offset (bit 0
of the target is ignored), and writes to `x0` that must be discarded.  That
program is what exposed two defects neither shorter program could: see *Bugs
this fixture found* below.

Two programs, one assembler, one harness: `mkfirmware.py --variant capstone-2`
writes `tests/capstone/firmware/capstone-2/{firmware.hex,cpu_firmware.svh,firmware.listing.txt}`,
and a fixture selects a program with its `include_dirs` (plus
`oracle.image`).  The generated images deliberately do **not** sit next to
`harness/cpu_top.v`: an `include` is resolved relative to the including file
first, so a sibling `cpu_firmware.svh` would silently win and the fixture's
selection would be ignored — the first attempt at this fixture appeared to run
the long program (the oracle reported its 115 commits) while both engines were
quietly executing the short one.  `verify_image.py` now also runs a check D that
fails if any checked-in generated image no longer matches the source it came
from, which is how a stale second variant would otherwise be discovered late.

`cpu_rv32i_rst` takes the same core and image and pulls `rst` again during
execution - 2 cycles from run cycle 120 and 4 cycles from run cycle 400 - which
catches the core mid-transaction and mid-dependency:

```
cpu_rv32i_rst rtl-parity=PASS oracle=n/a cycles=1017 observations=77096 commits=56
  oracle | not applicable: The ISS models one uninterrupted architectural run ...
```

Both engines see the abort, the recovery and the replay of the rest of the
program identically across all 77,096 samples, and the core still reaches the
halt port (1017 cycles, 56 committed stores because the tail of the program runs
twice).  The architectural layer is declared *not applicable* here, with the
reason printed - see *When an architectural layer does not apply*.

The unknown audit for that fixture has 46 windows rather than 24, because a
reset re-initializes pipeline registers and the unknown regions reopen: e.g.
`c_decoded_imm` is unknown in cycles 3..=7, then 40..=70, 159..=189 (after the
first pulse), 441..=471 (after the second) and in the replayed loop tail.  Every
window is read from the traces of the failing run, not guessed.

Reproduce the evidence trail (2026-11-07, Icarus 12.0, clang 18.1.3,
Python capstone 5.0.7):

Twenty-four fixtures, all with RTL parity green, and the other two layers reported
separately (9 with an architectural oracle, 15 declaring that layer not applicable with a
reason, 13 carrying program-level commit assertions):

| fixture | what differs | parity / oracle / self-check |
| --- | --- | --- |
| `cpu_rv32i` | baseline RV32I | PASS / PASS (`deef47df`) / - |
| `cpu_rv32i_ws` | + bus wait states (transaction-count based) | PASS / PASS (`deef47df`) / - |
| `cpu_rv32i_rst` | + reset pulses mid-run | PASS / n/a (declared) / - |
| `cpu_rv32i_long` | 276-word program | PASS / PASS (`15a86bf3`) / - |
| `cpu_rv32m`, `cpu_rv32m_ws` | `ENABLE_MUL=1 ENABLE_DIV=1` | PASS / PASS (`976d1b66`) / - |
| `cpu_rv32m_pcpi` | the above with an idle external PCPI device attached | PASS / PASS (`976d1b66`) / - |
| `cpu_rv32i_ctr`, `cpu_rv32i_ctr32` | `ENABLE_COUNTERS` 64-bit and 32-bit | PASS / PASS (`f8cb9de7`) / - |
| `cpu_ctr_bus` | counter values driven onto the bus | PASS / n/a (declared) / - |
| `cpu_rv32ic` | `COMPRESSED_ISA=1`, mixed 16/32-bit program | PASS / PASS (`2281bcac`) / - |
| `cpu_rv32irq` | `ENABLE_IRQ=1`, driven by `input_pulses` | PASS / n/a (declared) / PASS |
| `cpu_rv32irq_q` | + queue registers and the core timer | PASS / n/a (declared) / PASS |
| `cpu_irq_latched`, `cpu_irq_level` | one program/pulse, `LATCHED_IRQ` set vs clear | PASS / n/a (declared) / PASS, assertions inverted between the pair |
| `cpu_irq_fmask` | `MASKED_IRQ=1` with the request held | PASS / n/a (declared) / PASS |
| `cpu_pcpi`, `cpu_pcpi_wait` | `ENABLE_PCPI=1`, `PCPI_DELAY=0`/`5` | PASS / n/a (declared) / PASS |
| `cpu_catch_illegal` | `CATCH_ILLINSN=1`, unimplemented CSR write caught | PASS / n/a (declared) / PASS |
| `cpu_no_catch_illegal` | the same program with `CATCH_ILLINSN=0` | PASS / n/a (declared) / PASS |
| `cpu_irq_nested` | request level held across a whole handler visit | PASS / n/a (declared) / PASS |
| `cpu_irq_pulse_in_handler` | same program, the request is gone before the handler returns | PASS / n/a (declared) / PASS |
| `cpu_pcpi_silent` | co-processor enabled but says nothing, `CATCH_ILLINSN=1` | PASS / n/a (declared) / PASS |
| `cpu_pcpi_slow` | same program, the co-processor takes 100 cycles to answer | PASS / n/a (declared) / PASS |

```bash
cargo test --release                                    # 314 passed, 0 failed, 25 ignored
./target/release/svboard --parity --tier fast           # pass=7  fail=0 skip=0
./target/release/svboard --parity --tier extended       # pass=14 fail=0 skip=0
SVBOARD_CAPSTONE_REQUIRED=1 \
  ./target/release/svboard --capstone --tier extended   # 24 fixtures, all rtl-parity=PASS
python3 tests/capstone/harness/verify_image.py          # A-F PASS over 13 image variants
```

Out of scope, and stated rather than glossed: misaligned accesses (the base ISA
leaves them implementation-defined and this core *catches* them with
`CATCH_MISALIGN`, which is a real difference rather than a simulator quirk - see the
misaligned note below), and `CATCH_MISALIGN`, which stays 0 in
every fixture: misaligned behaviour is implementation-defined, and this core catching it
is a real difference rather than a simulator quirk.  `CATCH_ILLINSN` is now tested from
both sides by `cpu_catch_illegal` and `cpu_no_catch_illegal`.  There is no resume-after-
trap behaviour to test, incidentally: the pinned core has none, and a caught core stays
caught until reset.  Interrupts (`ENABLE_IRQ`, queue registers, the core
timer, `LATCHED_IRQ`, `MASKED_IRQ`), compressed instructions, counters, multiply/divide
and a custom PCPI device are all covered now, each in its own section below.  Still
open: an architectural test suite beyond this hand-authored RV32I/RV32M/RV32IC/custom
subset (riscv-tests and friends need an ELF/toolchain path this harness does not
have); an interrupt nesting *stack*, which this core does not have (a request arriving
while the handler already runs is covered by `cpu_irq_nested` and
`cpu_irq_pulse_in_handler`, which show it held off by `irq_active` and then taken or
dropped, rather than nested); `getq`/`setq` slots above 3, which index outside the four
queue registers and would need undefined-index and four-state semantics in scope first;
and a PCPI device that holds `pcpi_wait` up forever - the core is built to wait on that
indefinitely, so the run would reach the harness timeout, and a hang is reported as a
failure rather than recorded as a result.  A device that answers *nothing at all* is now
covered, by `cpu_pcpi_silent` measured against `cpu_pcpi_slow`.

## RV32M: the same pinned RTL, configured as a different machine

Two fixtures configure the *core*, not just the harness.  That is within the rule
that the pinned RTL is never edited: its parameters are part of the fixture, and
the core derives `WITH_PCPI` from those very parameters.  With the units off (the
other four fixtures), an M encoding is unrecognised and falls into the
illegal-instruction path.  With `ENABLE_MUL=1, ENABLE_DIV=1`, the same file
becomes a machine that multiplies and divides, taking a multi-cycle PCPI
handshake to do it.

```
cpu_rv32m    rtl-parity=PASS oracle=PASS cycles=2383 observations=180912 commits=52
  config | picorv32_ez_top params: ENABLE_DIV=1, ENABLE_MUL=1 (identical in both engines)
  oracle | 52 commits match the ISS on both engines; RAM window matches; 126 steps, signature 976d1b66

cpu_rv32m_ws rtl-parity=PASS oracle=PASS cycles=2542 observations=192996 commits=52
  config | picorv32_ez_top params: ENABLE_DIV=1, ENABLE_MUL=1, WAIT_CYCLES=2, WAIT_EVERY=2
  oracle | 52 commits match the ISS on both engines; RAM window matches; 126 steps, signature 976d1b66
```

`cpu_rv32m_ws` injects memory wait states at the same time, so a co-processor
stall and a delayed memory response overlap.  The cycles differ (2383 against
2542) and the *architecture* does not: same 52 commits, same signature.  That is
the property a fixture like this exists to check.

The oracle had to grow to meet it.  `riscv_iss.py` now implements RV32I plus
RV32M, with the high-word multiplies defined as "form the full 64-bit product and
return bits 63:32" and division truncating toward zero - Python's floor division
is deliberately not used, because it rounds the other way and that is exactly the
trap this extension sets.  The special cases come from the specification text, not
from watching the core: division by zero leaves an all-ones quotient and the
dividend as the remainder, and `INT_MIN / -1` leaves `INT_MIN` with a zero
remainder.  `verify_image.py` assembles that variant with `-march=rv32im`
(`mkfirmware.MARCH` says which variant needs which ISA) and check D now verifies
three generated images.

**The misaligned store, and why it is not in the fixture.**  The first version of
the M program did `sh x5, 1(x13)` - a halfword store at an odd address.  The two
engines agreed with each other; the oracle disagreed, on byte strobes: the core
reported `0011` where an oracle following the byte-lane convention reports `0110`
for bytes 1 and 2.  Nothing was wrong in either simulator.  Misaligned access is
implementation-defined in the base ISA, and PicoRV32 explicitly catches
misalignment rather than performing that store two lanes wide.  The honest fix was
to move the store to a halfword-aligned address and record the case as out of
scope above, rather than to teach the oracle whatever the core happens to do -
which would have made the architectural layer check the RTL instead of the
specification.

## Counters: the same pinned RTL asked to report how long it ran

Three fixtures enable the core's counters through harness parameters — again the
configuration is fixture data, never an edit to `picorv32.v`:

```
cpu_rv32i_ctr   rtl-parity=PASS oracle=PASS  cycles=636 observations=48140 commits=31
  config | ENABLE_COUNTERS=1, ENABLE_COUNTERS64=1
  oracle | 31 commits match the ISS on both engines; RAM window matches; 117 steps
cpu_rv32i_ctr32 rtl-parity=PASS oracle=PASS  cycles=636 observations=48140 commits=31
  config | ENABLE_COUNTERS=1, ENABLE_COUNTERS64=0
cpu_ctr_bus     rtl-parity=PASS oracle=n/a   cycles=650 observations=49204 commits=33
  config | ENABLE_COUNTERS=1, ENABLE_COUNTERS64=1
```

`capstone-4` is the original 95-word program with five instructions appended before
the halt: `csrr x28, 0xc00` (cycle), `csrr x29, 0xc02` (instret) and three mixing
ops whose results are thrown away.  Nothing derived from a counter reaches the bus —
not as data, not as an address, not as a branch condition — so the commit stream is
capstone-1's exactly (31 commits) and the compared RAM window matches.  What the
fixture actually establishes is that with `ENABLE_COUNTERS=1` those encodings are
legal instructions rather than traps, on both engines.

`cpu_rv32i_ctr32` runs the identical image with `ENABLE_COUNTERS64=0`.  Same cycle
count, same 31 commits, same RAM window: 64-bit counters are internal state this
program cannot observe through the bus, and the claim is made by *comparing two
separately verified fixtures*, not by asserting one.

`cpu_ctr_bus` does the thing the other two forbid: `sw x28, 0(x15)` puts a cycle
count on the bus.  The RTL layer passes — Icarus and svboard agree on the stored
value, which makes this one of the stricter cycle-accuracy checks in the suite.  The
architectural layer is declared not applicable, and the reason is the
spec/implementation boundary itself: the base specification defines the instruction
and the CSR number, and pointedly does not define what `cycle` *returns* — that is a
property of a core with free-running counters — and an instruction simulator has no
notion of how many cycles the RTL took.  Declining is not skipping: the fixture still
carries a full RTL-parity obligation, and the ISS reports `IMPL_DEFINED_READS 2` so
the reason is visible in its own output as well as in the manifest.

How far the oracle goes, and where it stops deliberately: it implements `cycle`,
`cycleh`, `instret` and `instreth` at the numbers the privileged specification uses,
executes the read, and returns a quantity of the right shape (steps executed,
instructions retired) that is *not* claimed to equal what the RTL returns.  It does
**not** carry PicoRV32's extra spellings — the core also accepts 0xC01 and 0xC81 as
the cycle counters — because that aliasing is an implementation choice, and an oracle
that absorbs implementation choices stops being a check of the specification.

Two things this round corrected rather than confirmed:

* a CSR number is the raw 12-bit field, not the sign-extended I-type immediate this
  decoder uses for everything else.  `0xC00` read as a signed immediate is `-1024`,
  and the fixture first failed as `non-RV32I instruction c0002e73`.
* the ISS's `signature` value is an FNV-1a fingerprint of **every RAM byte**, program
  text included, so it changes when the instructions change even when no architectural
  result does — capstone-1 and capstone-4 differ there (`deef47df` against
  `f8cb9de7`) while agreeing on all 31 commits and on the compared window.  What the
  harness compares is the commit stream and the RAM window, not that fingerprint.

## Compressed instructions: the same pinned RTL, asked to fetch 16-bit instructions

```
cpu_rv32ic rtl-parity=PASS oracle=PASS cycles=140 observations=10444 commits=8
  config | picorv32_ez_top params: COMPRESSED_ISA=1
  oracle | 8 commits match the ISS on both engines; RAM window matches; 25 steps, signature 2281bcac
```

`COMPRESSED_ISA` reaches the core as a harness parameter, so the pinned RTL is still
untouched.  It is the largest configuration change available, because it does not add
decodes - it changes what an instruction *boundary* is.  The core grows machinery for
exactly that: the shuffle of `mem_rdata_latched[1:0]` into an instruction length, the
`mem_16bit_buffer` that holds the upper half of a word while a straddling 32-bit
instruction waits for the next fetch, and the immediate formats that only exist to
expand 16-bit forms.  A compressed program also puts data at addresses the other
fixtures never use: a 32-bit instruction is legal at an address whose low two bits are
`10`, so branch offsets in this program are not word-aligned multiples.

Our side needed real work, which is why this took a round on its own.  `mkfirmware.py`
modelled a program as a list of 32-bit words, which is only true while every
instruction is four bytes.  It now lays out `(addr, size, value, text)` per
instruction, emits a byte stream, and recovers image words by repacking four bytes at a
time; `image_bytes()` asserts the layout is dense, so an address that disagrees with its
byte offset - the symptom of a label that moved between the two passes - is an error
rather than a corrupted image.  The generated writers (`hex_text`, `svh_text`,
`listing_text`) are shared with check D, so the artifacts and the check that they are up
to date cannot drift apart.

Three independent witnesses over the encodings, and each of them caught a mistake:

* **My assembler** got its bit layouts from clang - single-form probe programs, fields
  read off the result - and nothing more: `c.lw`/`c.sw` spread a 7-bit offset over five
  separate bits, and `c.j` permutes its 12-bit offset in an order that is neither
  increasing nor reversible by eye.
* **Check E** encodes a matrix with my own assembler, then asks *capstone* to name the
  instruction and operands back and asks the oracle's expansion table for the 32-bit
  instruction.  16 encodings, 3 pc-relative jump cases, and 12 encodings that must be
  **refused** rather than emitted (HINT slots, out-of-range immediates, a `c.lw` base
  outside x8..x15, and `c.add x15, x0`, whose bits are actually `c.jalr`).
* **Check A** is byte-for-byte for the fixed-width ISAs.  For `rv32ic` it cannot be:
  clang lawfully picks different legal encodings (it compressed a `lui` I wrote as
  32-bit, and its `.text` is 60 bytes against my 76), so A compares the *instruction
  stream* - decoded fields, with pc-relative branches compared by which instruction they
  land on rather than by a byte offset that depends on the other instructions' widths.

The oracle executes the same program by expanding every 16-bit form to the 32-bit
instruction the specification says it is equivalent to, in one table, written from the
specification rather than from the RTL.  The fixture's oracle PASS *is* the claim that
the RTL agrees with that table; nothing assumes it.

Eight defects, all mine, each caught by something outside itself:

1. The oracle's fetch read only the low half of a 32-bit instruction.  The opcode and
   `rd` survive that, so every `lui`/`addi` decoded with a zero immediate and the run
   looked plausible until the register values were printed.
2. The CI-format immediate was taken from the wrong bits (`imm[4]` out of `rd`'s field).
3. `imm >> 5` for a negative immediate is an arithmetic shift in Python, so the sign bit
   smeared across the top of the encoding.  Masked shifts only.
4. The oracle table had `c.add`'s funct6 as `100100`; it is `100101`.  One bit, and the
   expansion means a different operation.
5. `c.j`'s field position was treated as the offset bit, turning `c.j +2` into a jump
   roughly 2 KB away.
6. `c.add rd, x0` silently encodes `c.jalr`: refused by the assembler now, excluded from
   the oracle table, and pinned as a rejection case in check E.
7. My *expected* expansions in check E assumed `op rd, x0, rs2`; the compressed R-type
   forms are `op rd, rd, rs2`, so capstone disagreed with me rather than with the
   assembler.
8. My expected jump offsets assumed word-aligned layout, which a compressed program does
   not have.

(One tool note worth keeping: capstone takes the RISC-V mode as `CS_MODE_RISCV32 |
CS_MODE_RISCVC`.  Passing the mode where the architecture belongs made it disassemble
the same bytes as SPARC, which is a mistake that fails loudly rather than quietly, but
only if you look at the mnemonic.)

## Interrupts: the core's own interface, not the one any specification defines

`cpu_rv32irq` sets `ENABLE_IRQ=1` and drives a request level into the harness's
`irq_i` input.  It is the first fixture whose architectural layer is not a published
ISA at all, so it declares `oracle_skip` rather than pretending otherwise.

PicoRV32 has no machine-mode interrupt interface: there is no `mstatus.MIE`, no
`mie`/`mip`, no `mtvec`, `mepc` or `mcause`, and no `mret` anywhere in the pinned
RTL.  What it has instead is a custom-0 opcode (`0b0001011`, `funct7` in
`insn[31:25]`) with `getq`, `setq`, `retirq`, `maskirq`, `waitirq` and `timer`; a
`PROGADDR_IRQ` vector; `irq_pending`/`irq_mask`/`irq_state`/`irq_active` state; and a
register file that grows by four queue registers when `ENABLE_IRQ_QREGS` is set.  An
instruction-set simulator written from a specification has nothing to model there,
and writing one that reproduces PicoRV32 exactly would produce a second copy of the
RTL to check the RTL against - a tautology, not a witness.  So the fixture checks the
RTL layer, sample for sample, and says out loud that the architectural layer does not
apply.

With `LATCHED_IRQ = 0` the request is level-sensitive, so the fixture holds it up for
most of the run and the *program* manages the mask: it starts fully masked, unmasks
just before `waitirq`, and the handler re-masks before returning so the still-raised
request cannot immediately force another entry (which would otherwise stall
instruction launch forever).

The trace is the interesting part - Icarus side shown, svboard matching sample for
sample:

```
PC walk (pre-edge):  0@3 32@9 36 40 44 48 52 56 60 64@45 16@48 20@55 24@63 28@65
                     68@69 72@84 76@91
commits:  cyc 36 data 00000011 | cyc 60 data 00000021 | cyc 81 data 00000011 |
          cyc 88 data 00000001 | cyc 95 halt
irq_pending bit 0 set from cycle 21;  irq_state leaves idle at cycles 47-48
```

`0x40` is the `waitirq`.  The next fetched PC is `0x10` - `PROGADDR_IRQ` - so the
handler ran, and its store of `0x21` is a value nothing else in the program produces.
`retirq` then returns and execution resumes at `0x44`, the instruction after the
wait, which commits `0x11` again.  The `waitirq`'s `rd` came out as `0x00000001`,
which is the pending-request mask - what the pinned core places there; that is
recorded as observed behaviour and is not claimed against any specification.
`core.irq_pending`, `core.irq_mask`, `core.irq_state` and `core.irq_active` are
probed as hierarchical observations (`"port": false`), so the comparison covers the
interrupt state machine itself and not merely its effect on the bus.

```
cpu_rv32irq rtl-parity=PASS oracle=n/a cycles=96 observations=7812 commits=5
  config | picorv32_ez_top params: ENABLE_IRQ=1, ENABLE_IRQ_QREGS=0, ENABLE_IRQ_TIMER=0 (identical in both engines)
  oracle | not applicable: PicoRV32's interrupts are custom-0 instructions and an internal state
           machine, not the machine-mode CSRs any specification defines ... (full text in the fixture)
```

### Queue registers and the core timer

`cpu_rv32irq_q` (program `capstone-8`) turns on `ENABLE_IRQ_QREGS` and
`ENABLE_IRQ_TIMER` as well, which probes three things the first fixture could not.

**The register file is wider, and both engines have to know.**  `regfile_size` is
`32 + 4*ENABLE_IRQ*ENABLE_IRQ_QREGS`, so `cpuregs[32..35]` exist, and the fixture
probes all four.  If either engine had elaborated the array at a hardcoded 32, those
probes would not resolve or would disagree.  Related: the same parameter drives
`regindex_bits` from 5 to 6, so `core.latched_rd`, `core.decoded_rd` and
`core.decoded_rs1` really are six bits wide here - and the harness refused the fixture
until it said so:

```
metadata mismatch for picorv32_ez_top/"c_latched_rd": elaborated width 6, fixture declares 5
```

That is the manifest check doing its job: a fixture that declares a width
elaboration disagrees with is describing a different design from the one both engines
built, and saying so before any values are compared beats arriving as a wall of
bit-width noise in a trace diff.  The unit test
`a_probe_or_input_whose_declared_width_lies_about_elaboration_is_refused` pins both
the probe-width and the input-width forms of that refusal.

**A queue register round-trips.**  The handler does `setq x2, x8` (queue slot 2 :=
`0x55`), and main later does `getq x5, x2` and stores `x5`.  The committed value is
`0x55`, so the write went where the read looks.  That is a functional claim at the RTL
layer, not an architectural one.

**Two request sources, distinguished by value.**  The fixture holds bit 1 of `irq_i`
(`value: 2`) while the program arms the core timer with `timer x12, x13`, `x13 = 1`,
which raises bit 0 when the countdown expires.  The traces separate them cleanly:

```
irq_pending bit 1 from cycle 21 (the held level)
irq_pending = 3 for exactly one cycle, at 113, then back to 2   (the timer expiry is a pulse)
cpuregs[32] = 0x0000005c at cycle 48    queue slot 0: the pc the entry saved
cpuregs[33] = 0x00000002 at cycle 49    queue slot 1: which sources were pending
cpuregs[34] = 0x00000055 at cycle 91    queue slot 2: what `setq` wrote
cpuregs[35] = 0                        slot 3: never written, probes the top of the array
timer: 0 -> 1 at 112, -> 0 at 113
commits: 0x11 | 0x21 | 0x5c | 0x02 | 0x11 | 0x55 | 0x00 | 0x02 | halt
```

Two behaviours this fixture observed, stated as observation rather than as
specification, because the first one refines what I wrote above after reading the
trace more carefully:

* An entry does **not** require `waitirq`.  Here the mask was cleared at `0x58`, an
  unmasked request was already pending, and the core vectored at the very next
  instruction boundary - `0x5c`, `addi x13, x0, 1`, which had not executed yet.  That
  address is what queue slot 0 holds, and execution resumes at exactly that address.
  (In the first IRQ fixture the request arrived a boundary later, just after the
  `waitirq` had run, which is why that trace reads the way it does.)
* `waitirq` reports `irq_pending` even when every request is masked: the last commit
  above stores `x3 = 2`, taken from a `waitirq` that ran with `irq_mask = 0xffffffff`,
  so no second entry happened but the register still received the pending bits.

```
cpu_rv32irq_q rtl-parity=PASS oracle=n/a cycles=164 observations=15134 commits=9
  config | picorv32_ez_top params: ENABLE_IRQ=1, ENABLE_IRQ_QREGS=1, ENABLE_IRQ_TIMER=1 (identical in both engines)
  oracle | not applicable: ... (full text in the fixture)
```

Still untested here, deliberately left out rather than quietly half-covered: the
`MASKED_IRQ` and `LATCHED_IRQ` parameter shapes (with `LATCHED_IRQ = 0` the request is
level-sensitive, which the fixtures lean on), a request that arrives while the handler
is already running, and `getq`/`setq` with a slot number above 3 - with
`ENABLE_IRQ_QREGS = 1` the decoder forces the top bit of the rs1 field, so slot
numbers wider than the four queue registers index outside the array, which is
undefined in Verilog and therefore a thing to test only when four-state semantics are
in scope.

### What the core *remembers*: `LATCHED_IRQ` and `MASKED_IRQ`

Three fixtures share one program (`capstone-10`), one image and one piece of stimulus,
and differ only in core parameters.  The pending-request register is updated as

```verilog
next_irq_pending = irq_pending & LATCHED_IRQ;        // bits outside LATCHED_IRQ are re-taken
next_irq_pending = next_irq_pending | irq;           // ...from the current input level
irq_pending      <= next_irq_pending & ~MASKED_IRQ;  // force-masked sources never become pending
```

so a bit inside `LATCHED_IRQ` is sticky across cycles while a bit outside it merely
mirrors the input, and a bit inside `MASKED_IRQ` can never be pending at all.  The
fixture drives bit 0 of `irq_i` for exactly **one cycle** - the shortest window a
cycle-stepping simulator can be asked to sample - at a cycle read off the trace rather
than guessed (cycle 22), while the program still has every source masked:

| fixture | parameters | cycles | handler marker |
| --- | --- | --- | --- |
| `cpu_irq_latched` | `LATCHED_IRQ=1` | 104 | required by the assertions |
| `cpu_irq_level` | `LATCHED_IRQ=0` | 74 | **forbidden** by the assertions |
| `cpu_irq_fmask` | `MASKED_IRQ=1`, level held for 200 cycles | 74 | **forbidden** by the assertions |

The traces show the difference directly.  In the latched run, `irq_pending` bit 0 rises
at cycle 23 and stays set until interrupt entry clears it at 49 - so the request is
taken long after the input went away (the program's first store is at 36, and it clears
its mask just before that entry), the handler commits its marker at 60, and `retirq`
returns the program to its next marker at 85.  In the level run the same bit rises at
23 and falls again at 24, exactly mirroring the one-cycle level, and no entry happens
anywhere in the run.  In the force-masked run the bit never rises even though the input
is held for 200 cycles, and the run still ends normally, because a force-masked request
never blocks instruction launch.

The commit assertions of the first two fixtures are deliberately the reverse of each
other, from the same binary and the same stimulus.  That inversion is also what makes
the pair a test of the *engines*: if svboard's stepper and Icarus' generated bench
drove that one-cycle window even a cycle apart, the two fixtures would not merely
disagree with each other, they would disagree between engines.

`MASKED_IRQ` is worth separating from the mask register, because they are not the same
mechanism.  The program's `maskirq` writes `irq_mask`, which the core consults when
deciding whether an entry may happen; `MASKED_IRQ` is applied to `irq_pending` itself,
so a force-masked source is invisible to `irq_pending`, to `waitirq`'s read-back and to
the entry test, and no instruction can re-enable it.  The force-masked fixture shows
`irq_pending` never setting.

### A request that arrives while the handler is already running

Two more fixtures share a third interrupt program (`capstone-12`) and differ only in the
pulse schedule.  That program's handler counts its own entries in a register the entry
machinery does not touch (with `ENABLE_IRQ_QREGS` clear, entry writes only `cpuregs[3]`
and `[4]`) and commits `0x20 + n`, so the commit stream says which entry it is, and the
assertions can require exactly two entries or exactly one and forbid a third.

The pinned core has two relevant rules, both read off the RTL before the program was
written:

```verilog
assign launch_next_insn = ... && (!ENABLE_IRQ || irq_delay || irq_active || !(irq_pending & ~irq_mask));
...
if (ENABLE_IRQ && ((decoder_trigger && !irq_active && !irq_delay && |(irq_pending & ~irq_mask)) || irq_state))
```

so an unmasked pending request blocks instruction launch - but *not* while `irq_active` is
set, which is what lets the handler itself keep running - and entry is gated off entirely
while `irq_active` or `irq_delay` is set.  The two schedules show both halves:

| fixture | schedule | cycles | commits | entries |
| --- | --- | --- | --- | --- |
| `cpu_irq_nested` | level held from cycle 20 for 200 cycles | 150 | 5 | two: `0x21`, then `0x22` |
| `cpu_irq_pulse_in_handler` | level ends at 70 (handler still running); a 2-cycle request at 76-77 | 108 | 4 | one: `0x21` only |

Sampled traces of the two, at the same cycles, make the mechanism visible rather than
inferred (`irq_pending`/`irq_mask`/`irq_active`/`irq_state`, all bit-0 relevant here):

```
cpu_irq_nested            54 pend=1 mask=...1110 act=0 state=00   <- entry machinery starts
cpu_irq_nested            62 pend=1 mask=...1110 act=1 state=00   <- handler running, request still there
cpu_irq_nested            78 pend=1 mask=...1110 act=1 state=00   <- seen, not taken
cpu_irq_pulse_in_handler  74 pend=0 mask=...1110 act=1 state=00   <- level ended mid-handler
cpu_irq_pulse_in_handler  78 pend=1 mask=...1110 act=1 state=00   <- short request lands mid-handler
```

In the held case, entry happens again after `retirq` clears `irq_active` (the second entry
begins at cycle 96, `irq_active` falls again at 133), and it is the *second* handler visit
that re-masks the sources - which is what prevents the still-held level producing a third
entry and looping the run forever.  In the short-request case nothing is pending at the
return, so main simply continues, and the second-entry marker is forbidden.

The pulse windows came from the sibling run's trace, not from a guess: entry machinery at
cycles 55-57, handler body 56-86, `retirq` clearing `irq_active` at 87 - so the first
window ends at 70 and the short one sits at 76-77, both strictly inside the handler and
strictly before the return.  `input_pulses` rejects two overlapping windows on the same
signal, which is why they are placed apart rather than expressed as one window with a
hole.

**`maskirq` polarity is the reverse of what the mnemonic suggests, and the traces said so
before I did.**  `maskirq rd, rs1` writes `irq_mask <= rs1 | MASKED_IRQ`, the reset value
is all-ones, and entry requires `irq_pending & ~irq_mask` - so a **set** bit *masks* a
source.  The first version of this program wrote `1` intending "unmask bit 0", and no
interrupt ever happened: `irq_mask` stayed `0x0000_0001`, `irq_pending` sat at 1, and the
run finished normally with no entry at all.  Writing `-2` (bit 0 clear, everything else
masked) is what makes bit 0 the only live source.  This is the kind of thing that only
reads as obvious afterwards, so it is written into the program source where the next
person writing an interrupt program will meet it.

Two defects in my own program, both located from the trace rather than by blaming the
core: the mask polarity just described, and an inverted handler branch (`bne` where
`beq` belonged) that made the handler re-mask the sources on its **first** visit, so no
second entry was possible and the assertion failed.  The trace line that gave it away was
`irq_mask` going to all-ones inside the first handler visit.  The core was correct both
times; the fixture descriptions now record the measured timings rather than the ones I
first asserted.

## The co-processor interface: a device the harness authors

`cpu_pcpi` and `cpu_pcpi_wait` (program `capstone-9`) turn on `ENABLE_PCPI`, after
which an instruction the core does not implement is handed across the pcpi
handshake to a device that lives in **this harness** (`picorv32_pcpi_demo` in
`cpu_top.v`) instead of being treated as illegal.  That makes it the one fixture
whose non-trivial logic is code I wrote: the pinned core contributes the issue and
handshake side (hold `pcpi_valid` up, stall on `pcpi_wait`, take `pcpi_rd` back with
`pcpi_wr` when `pcpi_ready` rises), the harness contributes what gets computed.

The instruction is custom-2, opcode `0b0001100`, which no published ISA assigns; the
device decodes `insn[31:25]`:

| funct7 | the device writes back |
|---|---|
| 1 | `rs1 ^ rs2` |
| 2 | `rs1 + rs2` |
| 3 | `rs1` with its four bytes in reverse order |
| 4 | `rs1` unchanged |
| 0 / anything else | nothing - `pcpi_ready` without `pcpi_wr`, so `rd` keeps its old value |

There is no architectural oracle for any of it, and the reason is stated in the
fixture: an ISS written from a specification has no such instruction, and an oracle
written to match my own device would be a third copy of the same logic.  What stands
in its place is the program's own comparison - each answer is recomputed with
ordinary RV32I instructions and branched on - so the commit stream carries the
verdict: `0x5a` means every check agreed, `0xa5` means one did not, and the failure
block sits *past* the halt loop so nothing can fall into it by accident.

Twelve extra probes cover the handshake itself (`pcpi_valid`, `pcpi_insn`,
`pcpi_rs1/rs2`, `pcpi_wr`, `pcpi_rd`, `pcpi_wait`, `pcpi_ready`) plus the device's
own state (`pcpi_device.busy`, `.insn_q`, `.a_q`, `.b_q`), which is what made the
first bug visible:

* **My program's constant was wrong, and its own check caught it.**  I wrote
  `lui x6, 0x102` intending `0x01020304`; `lui` scales by 12 bits, so the register
  held `0x00102304`.  The byte swap the device produced (`0x04231000`) was correct for
  the value the program actually had, and the run committed `0xa5`.  The device was
  right and the program was wrong - which is exactly what a self-checking program is
  for.
* **The device answered the same instruction twice.**  The core holds `pcpi_valid`
  for a cycle *after* it has taken the answer, and the device restarted on that
  overlap: one `pcpi_wr` pulse at the right time, then a second for the same
  transaction.  A bare `!busy && pcpi_valid` is not a handshake; the fix is an
  `answered` flag that only clears once `pcpi_valid` falls.

`cpu_pcpi_wait` is the same program with `PCPI_DELAY=5` instead of 0: the device holds
the core off for five cycles per transaction, so the cycle count changes (158 against
133) while the program's decisions - and therefore its committed markers - do not.
That pair is the pcpi version of the wait-state pair: a timing change that must not
become a behavioural one.

```
cpu_pcpi      rtl-parity=PASS oracle=n/a selfcheck=PASS cycles=133 observations=13000 commits=3
cpu_pcpi_wait rtl-parity=PASS oracle=n/a selfcheck=PASS cycles=158 observations=15500 commits=3
  config | picorv32_ez_top params: ENABLE_PCPI=1, PCPI_DELAY=0 / PCPI_DELAY=5 (identical in both engines)
```

Still untested here: a device that deliberately holds `pcpi_wait` forever (the core's
escape for that needs `CATCH_ILLINSN`, which this harness keeps clear, so the run would
simply hit the timeout), a device that drives `pcpi_wr` without `pcpi_ready`, and
`ENABLE_PCPI` combined with the internal multiply/divide units competing for the same
write-back mux.

### An attached device has to decode, or it hijacks the core's own arithmetic

`cpu_rv32m_pcpi` runs the RV32M program with the external device attached *and enabled*
(`ENABLE_PCPI=1` alongside `ENABLE_MUL=1 ENABLE_DIV=1`) while the program itself never
issues a custom-2 instruction.  It reports numbers identical to `cpu_rv32m` - 2383
cycles, 180912 observations, 52 commits, RAM signature `976d1b66` - with the
architectural oracle passing on both engines.  That equality is the assertion: an
attached, switched-on device that decodes its own opcode changes nothing anywhere.

It was not the starting behaviour.  The first version of the device answered every
request it was shown, and that configuration stored `00000000` where the ISS expects
`00000001` for `mulhu x4, x8, x8` with `x8 = 0x10000` (the high half of
0x1_0000_0000); the program then ran off the end of its code into a data word and hung
at the watchdog.  The reason is structural in the pinned core, and it is the opposite of
what "just attach an unused device" suggests:

* the core's own multiply and divide units *are* PCPI devices, on the far side of the
  same handshake;
* `instr_trap` - the signal that raises the external `pcpi_valid` - means "not one of the
  instructions in the recognised list", and that list does not contain
  `instr_mul*`/`instr_div*`.  So with `ENABLE_PCPI=1`, a multiply raises `pcpi_valid`
  externally as well;
* the write-back mux is priority-ordered, with the external interface first:

  ```verilog
  case (1'b1)
    ENABLE_PCPI && pcpi_ready:                          int_wr = pcpi_wr;  int_rd = pcpi_rd;
    (ENABLE_MUL || ENABLE_FAST_MUL) && pcpi_mul_ready:  ...
  ```

so a device that answers everything wins the multiply's write-back slot and replaces its
result with whatever it happened to drive.  The device now checks
`pcpi_insn[6:0] == 7'b0001100` before responding and stays silent for anything else.
`cpu_rv32m_pcpi` is the guard for that rule: if the opcode check is ever removed, the
architectural oracle in that fixture goes red rather than quietly storing zeroes.

## Catching an instruction the core does not implement

Two fixtures run one program (`capstone-11`) whose only interesting instruction is
`csrrw x5, 0x300, x0` - a write to `mstatus`.  That encoding is legal RV32I/Zicsr: clang
assembles it and capstone names it back, so "unimplemented here" is a property of this
core, not a malformed word.  The core implements no CSR writes at all; its only CSRs are
read-only counters.  What the pair tests is the `CATCH_ILLINSN` parameter, which every
earlier fixture deliberately left at 0:

| fixture | `CATCH_ILLINSN` | cycles | commits | run ends on | marker `0x33` |
| --- | --- | --- | --- | --- | --- |
| `cpu_catch_illegal` | 1 | 33 | 1 | `o_trap` asserting | forbidden |
| `cpu_no_catch_illegal` | 0 | 51 | 3 | the halt port | **required** |

The traces settle what happened rather than leaving it to inference.  In the catching
run `core.cpu_state` becomes `1000_0000` - `cpu_state_trap` - at cycle 31 and stays
there, `o_trap` samples 1 at cycle 32, and the only commit is the marker before the
instruction.  In the other run `o_trap` never samples 1 anywhere, and the program commits
both markers plus the halt.  The catching fixture also forbids the halt-port commit at
`0x80000000`, so its run is required to have ended by trapping rather than by halting,
and had it done neither, the timeout watchdog would have reported it.

Both directions are discriminating, which was checked rather than assumed.  Forcing the
no-catch fixture's parameter to 1 makes it hang, because it waits on `o_done`, which
never asserts once the core is parked in the trap state, so the watchdog fires.  Forcing
the catching fixture's parameter to 0 makes its self-check fail with `forbidden commit
00000033 appeared (address 40000000, data 00000033)`.  Running that experiment also
caught a stale release binary: the new message text only appeared after a rebuild.

Reading the RTL first changed the program.  My first instinct was to end it with
`ebreak`, which every decoder names.  The pinned core would not have discriminated that
way: `ebreak`/`ecall` enter the trap state *even with `CATCH_ILLINSN` clear*

```verilog
if (!CATCH_ILLINSN && decoder_trigger_q && !decoder_pseudo_trigger_q && instr_ecall_ebreak)
    cpu_state <= cpu_state_trap;
```

so both configurations would trap and the pair would have passed for no reason.  `csrrw`
separates them because it is an unrecognised instruction rather than a
recognised-but-trapping one.

Neither outcome has an architectural oracle, and the fixtures say why at length.  The
privileged specification answers an illegal instruction with an exception: `pc` goes to
`mtvec`, `mcause` and `mepc` are written.  This core has no `mtvec`, no `mepc`, no
`mcause` and no exception mechanism; on a catch it parks in an internal state and raises
an output pin until reset, vectoring nowhere.  With `CATCH_ILLINSN` clear it does
something else no specification allows - treating a legal Zicsr write as a no-op and
carrying on.  An ISS written from a specification cannot assert either behaviour, and an
oracle written to match this core would be a second copy of the RTL.

One caveat the fixture does not claim: the ignored write is architecturally invisible *in
this program* only because `x5` is never read afterwards.  That is not a statement that
ignoring CSR writes is generally harmless, and the fixture description says so in those
terms.

### Silence is watched; waiting is not

The core has a watchdog on the PCPI interface, and what it watches is not what the name
suggests.  From the pinned RTL:

```verilog
if (WITH_PCPI && CATCH_ILLINSN) begin
    if (resetn && pcpi_valid && !pcpi_int_wait) begin
        if (pcpi_timeout_counter) pcpi_timeout_counter <= pcpi_timeout_counter - 1;
    end else
        pcpi_timeout_counter <= ~0;
    pcpi_timeout <= !pcpi_timeout_counter;
end
```

The counter is four bits, so fifteen cycles, and it only moves while the device has said
*nothing* - `pcpi_valid` up with no `pcpi_wait`.  A device that claims it is still working
is tolerated for as long as it likes.  Two fixtures on one image (`capstone-13`: the
self-checking co-processor program with one marker store added at the top) make that the
whole difference between them:

| fixture | device | `CATCH_ILLINSN` | cycles | commits | run ends on |
| --- | --- | --- | --- | --- | --- |
| `cpu_pcpi_silent` | `PCPI_RESPOND=0`: no wait, no ready, no write | 1 | 54 | 1 (the marker) | `o_trap` |
| `cpu_pcpi_slow` | answers after 100 cycles | 1 | 644 | 4 (verdict `0x5a`, result `0x3f`) | halt port |

`pcpi_timeout_counter` and `pcpi_timeout` are probed directly, which is what makes the
claim readable rather than inferred:

```
cpu_pcpi_silent  pcpi_valid 1 at 36, pcpi_wait never 1
                 counter 1111 -> 1110 at 37 ... -> 0000 by 51   pcpi_timeout 1 at 52
                 cpu_state = 1000_0000 (trap) at 53   o_trap 1 at 53   run ends at 54
cpu_pcpi_slow    pcpi_valid 1 at 36, pcpi_wait 1 at 37
                 counter 1111 -> 1110 at 37, reloaded to 1111 at 38, never counts again
                 pcpi_timeout stays 0 for all 644 cycles; five transactions ~101 cycles each
```

The silent run commits only the marker - it reaches no verdict in either direction, and
both verdict markers are forbidden.  The slow run commits its normal pass verdict, which
is the point: latency is not a failure, silence is.  Neither has an architectural oracle,
and both say why - the watchdog, the trap-on-timeout and what the device computes are
defined by this core and this harness, not by any published ISA.

A device that holds `pcpi_wait` up forever is deliberately not a fixture: the core would
wait forever, the run would reach the harness timeout watchdog, and the harness reports
that as a failure rather than recording it as a result.  That is the right behaviour for a
hang, and the reason hangs are not promoted into passing fixtures.

### An observation with a path has to say whether it is a port

Adding probes for `core.pcpi_timeout` and `core.pcpi_timeout_counter` first produced an
Icarus elaboration error about a port of `u_dut` that does not exist:

```
bench.v:100: error: port ``c_pcpi_timeout'' is not a port of u_dut.
```

The manifest's `port` field defaulted to `true`, so a probe naming an internal path was
emitted into the generated bench's port list.  Top-level port observations legitimately
rely on that default, so it was not simply flipped: the rule is now that an observation
which gives a `path` must also state `port`.  A fixture-authoring slip then reports as a
fixture error naming the observation, instead of a simulator complaining about a port
nobody asked for.  Pinned by the unit test
`an_observation_with_a_path_must_say_whether_it_is_a_port`, next to the existing rule that
a probe whose declared width disagrees with elaboration is refused.

While adding those probes, the two existing PCPI fixtures were also found to still carry
an `input_pulses` entry driving `irq_i`, left over from an earlier copy - harmless, since
they run with `ENABLE_IRQ=0` and the input is ignored, but stale stimulus in a manifest is
how a later reader ends up wondering what depends on it.  Removed; both fixtures are
otherwise unchanged and still run 133 and 158 cycles.

## Bugs this longer fixture found

Both were latent in the 95-word program, and *why* it hid them is the point.

- **svboard: an lvalue-concatenation scatter zero-filled a signed source.**
  The pinned core builds a jump offset with a permuted scatter across all 32
  bits from a 21-bit signed source (`picorv32.v:880`).  svboard resized the
  source to the concatenation width as *unsigned*, so a −20 offset became
  +2 097 132 and the core jumped into memory it was never meant to execute —
  12 missing stores, then divergence.  The short program never showed this
  because **every jump in it went forward**, where zero-fill and sign-fill
  agree.  Fixed by keeping the source's signedness
  (`an_signed_lvalue_concatenation_scatter_sign_extends_the_source` and friends
  in `sim::semantics_regressions`, plus new `parity_lvalue` outputs).
- **The ISS oracle wrote back to a register on stores and branches.**  Bits
  11:7 of an S-type or B-type word are immediate bits, not `rd`; the ISS wrote
  `x[rd] = 0` whenever those bits happened to be non-zero, so a store at offset
  2 or 3, or a branch with an offset whose low bits were non-zero, scribbled
  zero into a live register.  The short program used store offsets that were
  multiples of four and branch offsets that never landed on a live register, so
  it passed anyway.  Fixed with an opcode test (`WRITES_RD`) plus a "no result
  value" trap.  Found because the long program used byte stores at offsets 1, 2
  and 3, and it is a reminder that an oracle is also code under test: the ISS's
  *decoding* was machine-checked against clang, but its *write-back rule* was
  not covered by anything.

## Engine gaps this capstone found (all fixed in svboard, not in the RTL)

Each fix has a minimized regression: a unit test in `src/sim.rs`
(`semantics_regressions`) and, where it is engine-visible, a differential
parity fixture (`tests/parity/fixtures/parity_lvalue.json`).

- Based-literal lexing: `3'h 0000` (whitespace between base and digits),
  unsized `'hFF`, signed forms.
- `initial` blocks: executed once at time 0 (`Scope.initials` +
  `run_initials()`); timed or event-controlled initial blocks are rejected at
  parse time rather than silently approximated; `final` is ignored.
- Whitespace inside a numeric literal token is filtered before parsing.
- Conditional and ternary predicates test **every** bit: `idx ? mem[idx] : 0`
  with a multi-bit `idx` previously looked only at bit 0.
- Assignment extension follows the **source** signedness (IEEE 1364-2005
  §10.1 self-determined context): `reg [31:0] imm; imm = $signed(insn[31:20]);`
  must yield `32'hffff_ff00`, not `32'h0000_0f00`.
- Lvalue concatenations (`{a[31:20], a[10:1], a[11]} = …`) were resolved to
  nothing and the assignment was silently dropped; they now scatter MSB-first,
  blocking and non-blocking.

Known deviations that remain, recorded rather than papered over:

- ~~svboard zero-initializes regs/memory where Icarus leaves them X~~ - **closed**:
  reset now leaves a variable at x and an undriven net at z, and the capstone's
  unknown counts became symmetric across the two engines as a result (the
  fixtures still declare their unknown windows, and the declared regions now
  cover the same samples on both sides).
- `step_half()` drives the top module's `clk` **port** (with a fallback to a
  top-level signal named `clk`); a DUT whose clock is an internal `reg` is not
  clocked by the engine's own stepper, so the clocked harness exposes `clk` as
  a port.
- PicoRV32 writes `1'bx` on decode paths it does not implement; those samples
  are excluded by declaration and counted, per the policy above.
