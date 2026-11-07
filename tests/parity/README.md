# Differential parity suite (svboard vs Icarus Verilog)

Schema: `svboard-parity/1`. This suite is evidence of behavioral parity
between svboard's engine and Icarus Verilog **only** for the constructs,
configurations, and observation points exercised by the fixtures below.
It is not a claim of IEEE 1800 compliance.

## Running

```sh
make parity            # fast tier, required mode (missing tools/skips fail)
make parity-extended   # extended tier (composed designs)
make parity-list       # show every fixture with tier/tags/profile
SVBOARD_PARITY_REQUIRED=1 target/release/svboard --parity --tier extended
```

Local runs without `iverilog`/`vvp` skip visibly; a required job fails on
any skip, mismatch, unexpected pass, compile failure, timeout, or required
X/Z observation. Failure artifacts (generated bench, logs, replay command)
are retained under `target/parity-failures/<id>/` and never for passing runs.

Toolchain at last full run: Icarus Verilog 12.0 (stable), vvp (version not
reported), svboard built from this tree. `--parity` prints tool versions on
every invocation.

## Observation contract

Clock fixtures drive inputs while the clock is low, optionally sample
`pre`-edge values, advance the rising edge (NBA + combinational settle),
sample `post` values, then advance the falling edge. Icarus benches emit the
identical `TRACE <cycle> <pre|post> <signal> <width> <bits>` records from
race-free sampling points. Every vector lists an explicit per-output
`observe` mask; exclusions exist only for documented X-initialization
regions (Icarus regs read X until the synchronous reset edge commits while
svboard zero-initializes) and are reported, never hidden.

## Feature matrix

States: **tested** = fixture evidence below; **unverified** = svboard
accepts it but no differential evidence; **unsupported** = recorded gap.

| Area | Construct | Status | Evidence / notes |
|---|---|---|---|
| Scheduling | pre-edge / post-NBA sampling, blocking vs nonblocking | tested | `parity_sched` |
| Scheduling | two-state, single clock, sync reset | tested | all clocked fixtures |
| Scheduling | multiple clocks, async reset, `#` delays in DUT | unverified | two-state engine limits; not exercised |
| Expressions | arithmetic/comparison widths, signed/unsigned mixes | tested | `parity_expr` |
| Expressions | operand signedness of intermediates (LRM 11.4.1) | tested | defect class: unsigned `-` widened into `==` must zero-extend |
| Expressions | literals (sized/unsized, hex/bin), concat, nested replication | tested | `parity_expr` |
| Expressions | bit select, ascending `+:` and descending `-:` part selects | tested | `parity_select`; `-:` folded to `base-:w ≡ (base-w+1)+:w` |
| Expressions | selects on value bases (package constants, literals) | tested | slicing fallback in evaluator |
| Elaboration | named/positional ports, hierarchy, parameter overrides | tested | `parity_elab` |
| Elaboration | parameter defaults incl. derived (`N = M*2`) | tested | `parity_elab`, `parity_pipe` |
| Elaboration | generate for/if, genvar, block labels | tested | `parity_elab`, `parity_pipe`, `parity_pkg` |
| Elaboration | packages, `::` scoped names, `import pkg::*` | tested | `parity_fsm`, `parity_pkg` |
| Elaboration | package `localparam` (int and sized-logic) | tested | `parity_fsm`, `parity_pkg` |
| Types | enum typedef with narrow base; enum case labels vs wide constants | tested | `parity_fsm`, `parity_pkg` |
| Types | packed struct via module-local `typedef struct packed` | tested | `parity_select` |
| Types | inline anonymous `struct {...} var;` declaration | **unsupported** | parser silently skips — recorded gap, do not rely on |
| Types | file-level (non-package, non-module) `typedef` | **unsupported** | dropped by `parse_design` — recorded gap |
| Types | explicit enum-to-enum casts | unverified | Icarus requires them for some patterns; untested |
| Storage | unpacked arrays sized (`[N]`) and range-bounded (`[0:N-1]`) | tested | `parity_mp_mem`; range-bounds class was a defect |
| Storage | multiport memory, packed read ports, RW collision | tested | `parity_mp_mem` |
| Storage | combinational (lookahead) read of sync memory | tested | `parity_pipe` |
| Storage | reg/memory initialization state before the first clocked edge | **deviation** | svboard zero-initializes, Icarus leaves X; fixtures start observing after reset and the capstone declares the few pre-reset unknowns with counted exclusions |
| Sequential | counters, FSMs, registered accumulators, valid chains | tested | `parity_fsm`, `parity_pipe` |
| Sequential | FIFO: occupancy flags, push-while-full gating, same-cycle pointer update | tested | `parity_pipe` |
| Statements | procedural `for` with `i++`, `i--`, and `i = i + 1` steps | tested | step-assignment class was a defect |
| Statements | `case`/`default`, if/else, `always @*` latching | tested | several fixtures |
| Statements | lvalue concatenation scatter, blocking and nonblocking, nested | tested | `parity_lvalue`; defect class: the LHS concat resolved to nothing and the whole write was silently dropped |
| Statements | module-level `initial` at time 0, incl. `for` over an unpacked array | tested | engine runs them once at reset (`run_initials`); the capstone harness relies on this; timed/event-controlled `initial` is rejected at parse time and `final` is ignored |
| Assignment | extension follows the **source** signedness (`reg [31:0] v = $signed(w[31:20]);`) | tested | `parity_lvalue`; LRM 10.1 self-determined RHS — an unsigned destination must not reinterpret a signed source |
| Expressions | multi-bit value as a boolean condition (`if (v)`, `v ? a : b`) | tested | `parity_lvalue`; defect class: only bit 0 was tested, so even indices read as false |
| Expressions | shift fill: `>>` logic, `>>>` arithmetic, both on signed and unsigned values | tested | `parity_expr_ctx`; defect class: `>>` sign-filled for signed operands and `>>>` was treated as always arithmetic, so `s >> 1` disagreed by 16 bits |
| Expressions | shift size: result is the shifted value plus context, never the count | tested | `parity_expr_ctx`; defect class: a 4-bit count widened a 2-bit `>>>` result, and that widened −1 then shifted by 15 instead of 3 |
| Expressions | shift count is self-determined and unsigned (`8'hff >>> $signed(2'b10)` shifts by 2) | tested | `parity_expr_ctx` |
| Expressions | the type an operator sets propagates *into* nested shifts (`x + (s >> 1)` converts `s >> 1`) | tested | `parity_expr_ctx`; defect class: the second operand was never converted, leaving the shift's sign fill in place |
| Expressions | comparison operands share one size and one type (`(4'h1 - 4'h8) == 5'…`) | tested | `parity_expr_ctx`; defect class: the narrower operand kept its 4-bit size, so the subtraction wrapped in the wrong width |
| Expressions | unary `~`, `+`, `-` are context-determined and keep the operand's type | tested | `parity_expr_ctx`; defect class: the context was dropped, so `~u4` filled an 8-bit destination with zeros instead of ones |
| Expressions | `&&` / `\|\|` produce a 1-bit **unsigned** result | tested | `parity_expr_ctx`; defect class: a signed 1-bit true sign-extended to `0xff` when assigned |
| Assignment | the size an lvalue concatenation gives its right-hand side | tested | `parity_expr_ctx`; defect class: `… = -(en \|\| one)` was evaluated at 1 bit instead of 4 |
| Assignment | the size an lvalue concatenation gives its right-hand side | tested | `parity_expr_ctx`; defect class: `… = -(en \|\| one)` was evaluated at 1 bit instead of 4 |
| Expressions | `$signed(e)` / `$unsigned(e)` argument is self-determined; the cast re-labels the bits | tested | `parity_cast_ctx`; LRM 11.4.10 — the enclosing assignment width must not leak into the argument, so `$unsigned(4'hF * 4'h3)` is `0x0d`, not `0x2d` |
| Expressions | product width = the operation width, never the sum of the operand widths | tested | `parity_expr`, `parity_cast_ctx`; defect class: `*` widened its result to `x.width()+y.width()`, keeping bits Icarus truncates |
| Expressions | a context-determined unary operand is negated at its operator's size (`(-one) * 4'hF`) | tested | `parity_cast_ctx`; defect class: an operand narrower than the operation was never converted, so a 1-bit negation was truncated to 1 bit and then extended |
| Expressions | a mixed-type binary operator reaching through a unary minus into a `$signed()` cast | **deviation, pinned** | `parity_signed_unary` (expected_fail): Icarus lets the unsigned context pass through `-$signed(1'b1)` and subtracts `-1`; svboard converts the finished operand (`+1`). The same cast at the top of a right-hand side, and a signed operand without the unary, agree — the fixture pins that boundary too. Modelling the reach-through was measured to break more seeded-random shapes than it fixes, so the difference is recorded, not hidden |
| Four-state | X/Z propagation through operators | unverified | engine is two-state; fixtures never emit required X |
| Diagnostics | parser-error parity (expected diagnostics lists) | tested | fixture manifests carry `parser_errors` |

## Seeded random differential fixtures

`--parity --random N [--seed S] [--vectors V]` generates N expression/FSM
fixtures, runs both engines, and reports the usual summary.  Generated sources
live in `target/random/` (not checked in) and reproduce exactly:

```bash
./target/release/svboard --parity --random 24 --seed 100 --vectors 6
```

A failure leaves its RTL in the normal `target/parity-failures/<id>/` directory
plus the generation command to replay it.  These fixtures are a search tool, not
a claim of coverage: whatever they expose is minimized and added to
`fixtures/` as a checked-in regression (that is how `parity_expr_ctx` came to
exist) and pinned by a Rust unit test in the owning module.

Current state, `--random 24 --vectors 6` over seeds 100…1000 (step 100, 240
fixtures): **239 pass, 1 fail** (seed 600).  That one mismatch is the recorded
mixed-type/unary/cast deviation above, whose minimized form is the
`parity_signed_unary` expected-fail fixture.  Earlier counts of this sweep are
history, not current results: the same seeds gave 231/240 before the
product-width and operand-conversion fixes landed, and 207/240 while an
incorrect "a cast propagates its type downward" experiment was in place — which
is how that experiment was rejected.

## Adding or triaging a regression

1. Author a generic DUT (independently; no external project code) plus a
   manifest in `fixtures/`; `id` must equal the file stem.
2. Declare `tier` (`fast` = every CI commit, `extended` = composed/slower),
   `tags`, `profile`, and per-vector `observe` masks. Exclusions require a
   `note` explaining the X-initialization or unsupported overlap.
3. Run `make parity` (and `parity-extended` when relevant). Minimize any
   failure and add a Rust unit regression in the owning module alongside a
   differential fixture.
4. Expected failures use `expected_fail` with a reason; an unexpected pass
   flips them to a hard failure.  A failing or expected-failing fixture keeps
   its inputs *and* both normalized traces
   (`target/parity-failures/<id>/icarus-trace.txt`, `svboard-trace.txt`), so the
   full set of divergent samples — not just the first — is reviewable without
   re-running either engine.  That trace diff is how the `$signed`/`$unsigned`
   shapes were minimized to one deviation instead of nine guessed bugs.
5. To check that a checked-in fixture is actually *discriminating*, revert the
   engine fix it pins and confirm the fixture (or a unit test) fails.  The
   `parity_expr_ctx` rows above were triaged that way, one revert at a time.
