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
| Sequential | counters, FSMs, registered accumulators, valid chains | tested | `parity_fsm`, `parity_pipe` |
| Sequential | FIFO: occupancy flags, push-while-full gating, same-cycle pointer update | tested | `parity_pipe` |
| Statements | procedural `for` with `i++`, `i--`, and `i = i + 1` steps | tested | step-assignment class was a defect |
| Statements | `case`/`default`, if/else, `always @*` latching | tested | several fixtures |
| Four-state | X/Z propagation through operators | unverified | engine is two-state; fixtures never emit required X |
| Diagnostics | parser-error parity (expected diagnostics lists) | tested | fixture manifests carry `parser_errors` |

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
   flips them to a hard failure.
