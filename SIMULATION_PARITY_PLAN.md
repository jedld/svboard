# Simulation timing and four-state parity plan

## Baseline and scope

svboard's simulator is four-state and cycle-oriented. Values are `logic4::Bit`
pairs inside a width-aware `Val`; high-impedance and contention resolve through
net groups, and the two differential fixtures for a floating bus and for
conflicting drivers now pass. What is still missing is *time*: procedural
delays, event-ordered processes, and the intermediate transitions between clock
edges. Parser warnings identify some uses but are not a complete
unsupported-feature check — see the measured matrix in section 5. The
replacement `cntclk` in `examples/` has a documented, independently chosen
contract; matching that replacement does not establish equivalence to the
missing original.

The original baseline was 188 passing default tests and 13 ignored tests.
With Icarus and `vvp` installed, run:

```sh
cargo test
cargo test example_parity -- --ignored --nocapture
cargo build --release
```

The explicit differential suite originally had 10 passes and three failures:
the traffic-light example's delayed process, a floating bus (Z), and
conflicting bus drivers (X). Other passing examples cover only the selected
stimulus and observations in their tests. Keep these failures visible until
the corresponding behavior is implemented; do not weaken comparisons or
convert failures into successes.

## 1. Establish an exact differential contract

- [x] Align clock level when comparing clocked examples, and add an independent
  fixture that observes the clock and both rising- and falling-edge registers.
  This does not yet align absolute simulator time or delayed event phases.
- [x] Check simulation warnings per design and parser diagnostics per source,
  including the board example's explicitly expected ignored `initial` block.
- Added a strict timed-trace comparator retaining femtosecond timestamps,
  before/settled phase, signal name, width, and four-state digits. Tests
  intentionally alter each field and reject malformed or incomplete traces.
  A clock-only, two-state fixture compares six edges against Icarus before
  the clock changes and after nonblocking updates settle. A separate delayed-NBA
  fixture compares observations at intermediate times using the internal
  `advance_to` API. Arbitrary timed inputs and general scheduling remain open.
- Extend the test adapter to drive both simulators at the same integer
  simulation times and observe at explicitly defined phases, including before
  and after delayed events and nonblocking updates. Do not equate an
  svboard full cycle with a sample taken while the reference clock is high.
- Preserve `0`, `1`, `x`, and `z`, signal width, time, and observation phase
  in traces. Test the comparator with intentional time, value, and width
  mismatches. Missing tools, failed compilation, incomplete traces, timeouts,
  unexpected warnings, and unexpected unknowns must fail the required suite.
- Author small independent fixtures for each behavior below, without copying
  external lab sources. Run each against Icarus and document any differences
  in supported features or permitted scheduling races.

## 2. Implement four-state values and resolved nets

- Added an isolated four-state bit/vector foundation with bitwise operations,
  conditional merge, equal-strength wire resolution, edge detection, vector
  equality, and resizing. Exhaustive small-value comparisons against Icarus
  cover those primitives. It is not connected to the cycle simulator, signal
  storage, hierarchy, GUI, or Python interface; it does not fix the failing
  bus fixtures.
- Replace the Boolean-only value and signal model with width-aware four-state
  values. Preserve unknown and high-impedance digits in parsed literals,
  storage, slices, concatenations, extension, expression evaluation, case and
  equality operations, assignment, and edge detection. Add truth-table,
  signedness, mixed-width, and initialization tests.
- Track each net driver's identity and driven bits separately, resolving
  released drivers, agreement, contention, and partial slices. Propagate
  resolved values bidirectionally through hierarchy and inout ports rather
  than copying only from parent to child. Cover drive changes, release,
  feedback, and multi-driver hierarchy; explicitly diagnose unsupported
  strengths or net types until implemented.
- Update GUI values, waveforms, inspection, exports, and the Python bridge to
  preserve and display X/Z without silently converting them to zero. Add
  round-trip and interaction tests for every affected interface.
- Require the floating and conflicting bus differential fixtures, plus
  two-sided hierarchical inout fixtures, to match Icarus before declaring this
  milestone complete.

## 3. Implement timed process scheduling

- The existing cycle simulator now settles deep combinational chains until a
  stable end-of-pass state, warning on two-pass oscillation or after 1,024
  passes. This is not a delta-cycle scheduler and does not capture intermediate
  signal transitions.
- Statement and intra-assignment delay expressions are now retained in the
  procedural AST for the parser's supported syntax. Most delays are still
  ignored and timing warnings remain.
- Basic `` `timescale `` directives are retained per module as femtosecond
  unit/precision metadata, respecting active includes, conditionals,
  `` `resetall ``, and ordered sources processed by one preprocessor. The
  standalone resolver parses discovered siblings independently. Missing
  scales remain unspecified; invalid scales generate parser diagnostics and
  elaboration warnings. An Icarus test checks representative inherited scales.
  The limited delayed nonblocking implementation below uses this metadata.
- Edge-triggered nonblocking intra-assignment delays with explicit module
  timescales now enqueue sampled values and locations. Zero-delay writes join
  the current nonblocking batch; positive delays are processed as clock time
  advances, and reset cancels pending writes. A focused Icarus comparison
  checks sampled RHS and edge-boundary behavior. An internal `advance_to`
  operation can observe pending updates between clock edges without toggling the
  clock; its next half-step starts from the requested time, and it is not
  exposed through the GUI or Python. Unsupported and unresolved delay expressions
  reaching the limited evaluator now warn instead of silently evaluating to zero.
  Standalone decimal and scientific-notation delay literals, optionally with an
  explicit time unit, are converted using checked integer arithmetic and rounded
  to the declaring module's precision. An Icarus fixture checks rounding
  boundaries, zero-delay updates, and sampled RHS values. Integer expressions
  support known literals and identifiers, unary `+`, `-`, `~`, `!`, and binary
  `+` and `-`, with a focused Icarus check for unsigned and mixed-signed
  arithmetic; real-valued expressions remain unsupported. Delayed RHS evaluation
  checks a subset of expressions and rejects unknown
  literals, unresolved names, unsupported expressions, and division by zero
  instead of scheduling a fabricated value; unknown values already lost by the
  two-state signal or parameter model remain undetectable. This is a limited
  floating-point, cycle-driven implementation, not a complete event
  scheduler; real-valued expressions, waveform sampling between clock edges,
  and unspecified timescales remain unsupported.
- Edge-triggered processes with an explicit timescale can suspend on statement
  delays and blocking intra-assignment delays to simple signals. Their
  continuations retain sampled RHS values, do not restart on edges while
  suspended, and are cleared on reset. Zero-delay resumptions run after active
  edge processes and before pending NBA updates. An Icarus fixture compares
  nested conditionals, later sampling, missed edges, and zero delay. Delays in
  loops and complex delayed blocking targets warn and stop the process;
  combinational-process suspension is not implemented.
- At each settling iteration, newly detected edge-triggered active processes
  execute before pending nonblocking updates are applied. A focused Icarus
  fixture verifies that a blocking-write-derived edge samples the old value
  before a delayed nonblocking update due at the same clock edge. This does not
  implement the complete active/inactive/NBA event-region model, and transitions
  that occur within a single process or between snapshot observations can still
  be missed.
- Clock-driven paths now advance the simulator's shared time by half a period
  per edge, increment cycles on rising edges, and use the selected rate for
  manual, foreground, background, and Python steps. Reset clears the clock
  time and pending wall-clock accumulator. This floating-point clock time is
  not a complete event scheduler.
- Preserve remaining delay forms and module time unit/precision through
  preprocessing, parsing, and elaboration. Define how files without explicit
  timescales are handled, including rounding and overflow diagnostics.
- Introduce a time-ordered event queue with explicit delta cycles and the
  relevant active, inactive, and nonblocking update ordering for the supported
  subset. Represent suspended process continuations and their sensitivity so
  that an active process does not incorrectly re-enter when inputs change.
- Implement statement delays, blocking and nonblocking intra-assignment
  delays, sampled RHS values, zero delays, event controls, derived clocks, and
  asynchronous reset. Add narrow race-free reference tests at event boundaries;
  characterize legal races instead of requiring a particular arbitrary order.
- Replace floating-point clock time with a scheduler-owned, precision-aware
  time representation and migrate waveform timestamps and all stepping
  paths to it. Test reset, pause, clock rate, and event-boundary timestamps
  across all paths.
- Require the existing traffic-light comparison and new event-boundary tests
  to pass without special-casing the example.

## 4. Gate and expand coverage

- Keep unsupported constructs explicit: use scoped diagnostics or reject
  simulation where behavior cannot be modeled faithfully. Replace broad
  warning allowances in the differential harness with per-case expectations.
- Run the default tests, the complete explicit Icarus suite, and release build.
  Add an Icarus-enabled required CI job with no unexpected skips, warnings,
  trace mismatches, or missing observations. Publish tool versions and the
  exact supported feature profile.
- Re-run bundled examples with time-aligned stimulus, then expand with seeded
  tests, independent semantic expectations, and a licensed open-CPU capstone.
  A passing suite is evidence for its tested profile, not full SystemVerilog
  compliance. Full compliance additionally requires an edition-specific
  feature inventory, standards-oriented conformance tests, and remaining
  language and verification features.

---

# Part II — closing the remaining gap (measured 2026-11-11)

Sections 1–4 above are the plan as written when the value model was still
Boolean. Much of it landed. This second part re-measures where the engine
actually is, sorts what is left by how badly it misleads, and sequences the
work. It supersedes the bullet-level predictions above; the checkmarks stay as
the record of what was built.

## 5. Measured baseline, today

```
cargo test                      650 passed, 0 failed, 25 ignored
make parity                     pass=7 fail=0 skip=0 (fast tier)
make parity-extended            pass=15 fail=0 (both tiers: 7 fast + 8 extended)
cargo test example_parity -- --ignored   19 passed, 6 failed
cargo run --release -- --check examples/examples.f   rc 0
```

The 25 ignored tests are the Icarus comparisons. The six that fail, with the
reason each one fails — these are the specification for Part II:

| comparison | what the two engines say | class |
|---|---|---|
| `bundled_traffic_light` | svboard: `procedural delays are ignored in cycle-based simulation`; `o_state 011` where Icarus has `111` | no event scheduling |
| `clock_time_and_edges` | second observation after the first edge: svboard `0`, Icarus `1` | sample/NBA phase |
| `timed_trace_clock_phases` | `count` at t=10 ns *before* the edge: svboard `xx`, Icarus `00` | initial value / phase |
| `sampled_clock_phase_and_both_edges` | `neg_value` before the first falling edge: svboard `x`, Icarus `0` | initial value / phase |
| `timed_integer_delay_expressions` | `q` at t=11 ns: svboard `xx111`, Icarus `00111` | delay-expression width |
| `timed_fractional_nba` | `q` at t=10 ns: svboard `x1xxxx`, Icarus `010000` | fractional delay rounding |

Three causes, not six defects: the engine has no time-ordered event queue
(row 1), it samples and settles in the wrong order at an edge (rows 2–4), and
delay arithmetic loses width or precision (rows 5–6).

One of the seven failures this table originally carried was not a gap. The
board-blink fixture had been failing on an *expected parser diagnostic* —
`ignored 'initial' block` — that the parser stopped emitting once `initial` ran
at time 0; that assertion sits before the trace comparison, so the fixture could
not report that it now matches. Deleting the stale allowance moved the suite to
19/6 with the comparison untouched (`7cd6e80`). Expectations rot in both
directions, and re-running a suite is not the same as re-measuring it: that is
the argument for M0's scoreboard being a measurement rather than a checklist.

## 6. The worse-than-failing class: accepted silently, answered wrongly

A failing differential test is loud. A construct svboard parses, stays quiet
about, and then answers with a plausible value is worse, because the board and
the waveform panel render it as if it were understood. Probing one construct at
a time (`--check` per file, cross-checked against `iverilog -g2012`):

| construct | svboard today | diagnostic today |
|---|---|---|
| `casez` / `casex` | the case *kind* is dropped by the parser; a `4'b1z01` label is compared literally | none |
| named events (`-> ev`, `@ev`) | the body runs in sequence, once, at time 0 — e.g. prints `event fired at 0` where Icarus prints it at 5 and 15 | none |
| `wait (expr)` | runs in sequence: prints `wait fired a=x y=1` when Icarus never reaches it until `a` is 1 | none |
| string methods (`s.len()`) | `len=%0d` printed **24930**; also `expected ')' near '('` | parse error, value still printed |
| queues, `push_back`, `q[0]` | dropped; the read answers `x` | none |
| associative arrays (`int m[string]`) | dropped; the read answers `x` | none |
| `import "DPI-C"` | dropped; the call answers `x` | none |
| `interface` / `modport` | `unexpected 'interface' outside a module or package`, cascading | hard error, wrong message |
| `class` / `new` | `function '' is not modelled`, `expected ';' near 'begin'` | hard error, cascading |
| `fork` / `join` | `unsupported task call 'fork'`, then two cascading errors | hard error, cascading |
| `specify` / path delays | two cascading parse errors | hard error, cascading |
| `$readmemh` / `$readmemb` | `unsupported task call '$readmemh'` | honest |
| `real` and real literals | `real and explicit-unit literals have limited simulation support`; `%0f` printed as `%f` | honest, format verb missing |
| function with local variables | `function 'twice' is not modelled: svboard inlines a body that is one return <expr>;` | honest |
| `typedef struct packed`, `enum`, unpacked arrays, `$countones`, indexed part select `a[i+:4]`, `generate if`, hierarchical `u.q`, multi-driver nets, `inout`, `always_comb/ff/latch` | accepted and elaborated | — (semantics not yet compared; section 9 makes that comparison automatic) |

Rule for everything in the top half of that table: **either model it, or refuse
it where it is written.** A cell must never be "accepted quietly". This is the
cheapest half of the gap and it is the half that protects trust in the picture
on screen while the harder half is being built.

## 7. Why the engine is shaped the way it is

`Sim` executes: an edge-event table for `always @(edge …)` processes
(`ff_table`), a combinational settle loop (`settle_combinational`, up to 1024
passes with oscillation reporting), a pending nonblocking list, and
`SuspendedProcess` records for edge-triggered processes that hit a statement
delay. The harness — GUI, `--check`, Python — toggles the clock; time is a
`f64` in nanoseconds; `advance_to` exists internally but is not a scheduler.

That buys the product its central feature: a board whose values are the current
settled state, always readable, stepable a cycle at a time. It also fixes the
ceiling, because there is nothing between two edges: no delta cycles, no
time-ordered queue, no process that is *waiting* rather than *not yet run*, no
event that is not a clock edge. Every row of the failure table and every cell of
the silent table is one consequence of that.

## 8. Three ways to close the gap

**A. Give svboard a real event kernel.** Four-state values, net groups and
process continuations already exist; add a time-ordered queue
(`time_fs`, delta, region), explicit active/inactive/NBA ordering, level and
event sensitivity, named events, and integer timescale-owned time. Everything
in-process stays: pin forcing, the Inspector, live board values, Python
testbenches, the schematic's value provenance. Cost: the largest change in the
project's history (the scheduling core, ~all of `settle_combinational`/`ff_table`
plus a process object model), and the cycle-based UI has to be re-expressed as a
view on top of it: *step a cycle* = *advance to the next edge of the named
clock*. This is the only option that keeps the promise of the product.

**B. Delegate simulation to Icarus.** Keep the board as a renderer and drive
`vvp` with a VCD/pipe protocol. Gap closes almost for free — breadth, timing,
event regions, DPI, SDF. But: values arrive on someone else's schedule, so live
pin forcing, the Inspector's per-signal addressing, the Python SDK driving the
same engine the window shows, and schematic-level "why is this wire this value"
all become second-class. svboard stops being a simulator and becomes a viewer.

**C. Status quo: own engine, Icarus as oracle only.** What exists today. Cheap,
honest as long as the refusals are complete — which section 6 says they are not.

Decision: **A**, with C's oracle discipline throughout the migration, and B
explicitly not taken. The reason is the sentence in the README: svboard's claim
is a design you can poke at and watch, not a faster batch runner. That claim
needs in-process state.

## 9. Milestones

Each milestone is separately shippable, ends green, and moves named rows of the
tables above. Sizes are effort, not promises.

**M0 — a scoreboard for the gap. Done: `src/gap.rs`, `tests/gap/`, `make gap`.**
44 probes, one construct each, same file handed to Icarus and to svboard, classified
*modelled / modelled+note / refused / approximated / accepted-quietly / no-oracle*, with the
claim a probe carries written in `tests/gap/gap.json` and re-measured on every run. Measured,
first sweep:

```
modelled 17   modelled+note 1   refused 9   approximated 5   no oracle 4   ACCEPTED QUIETLY 8
```

The eight quiet cells — different from Icarus, nothing said: `casez` wildcards, `casex`
wildcards, `wait (expr)`, a child's port read from its parent, an `inout` driven from inside
the child, two contending drivers (svboard resolves `z`, Icarus `x`), a parameter-override
digit disagreement, and `$countones`/`$onehot`/`$bits` answering zero. Those were M1's list,
and the manifest notes say what each one is doing wrong.

After the first slice of M1 — the case kind kept end to end, the querying system functions,
`$time`, `wait`/named events/`disable` named where they are written:

```
modelled 20   modelled+note 1   refused 9   approximated 6   no oracle 4   ACCEPTED QUIETLY 4
```

What is left quiet is one group, not four defects: net resolution and elaboration — a child's
port read through its parent, an `inout` driven from inside the child, contending drivers
resolving `z` where Icarus says `x`, and a parameter-override digit. Section 2 is the fix.

**M1's quiet-cell list is closed, and the scoreboard is a gate.** The four remaining quiet cells
turned out to have one cause each, and three of the four were not what they looked like:

```
modelled 24   modelled+note 1   refused 9   approximated 6   no oracle 4   ACCEPTED QUIETLY 0
```

- Contention read `z` and the `inout` read `x` because **`initial #0 $display(...)` was losing
  its `#0`**: the block header consumed the `#` and its number itself, so the print ran before
  any settle. The delay node is kept now, and both cells agree with Icarus.
- A child signal read as `u.q` was resolved by searching the *parent* for a signal called `q`,
  failing, and answering a 32-bit zero. `.`-chains rooted at an instance name now walk the
  instance tree (`u.q`, `u.inner.z`, `u.WIDTH`), in both directions — a testbench writing
  `u.count = 0` writes the child's storage — and a chain that walks off the end reads unknown
  with a note naming it.
- A parameter given by position, `wide #(4) u(...)`, was skipped token by token in the
  instantiation parser, so the child kept its default with nothing said. Positional overrides
  fill the declaration order; a named override naming no parameter of the module is reported.
- `package_scope` went from *modelled* to *quiet* when the `#0` fix landed — and the regression
  was the probe's fault, not the engine's: with `always @(*)` and a constant on the right,
  Icarus warns "found no sensitivities" and answers `xx`. The probe now drives with a continuous
  assignment. Three probes were rewritten for that reason (this one, `param_override`,
  `hierarchical_ref`), each with a comment saying what the old version measured instead.

`make gap-check` (`SVBOARD_GAP_REQUIRED=1`) is now the CI step, and the flag was wired into the
exit code that whole time without ever returning non-zero for the conditions it claimed to
check — a gate that cannot fail is worse than no gate, so it was tested by lowering one claim
and watching the run go red.

With the matrix quiet-free, M1 went on to take one language item outright: `$readmemh` and
`$readmemb` now read their file — comments, `@hex` jumps, `x`/`z`/`?` as digits, each word placed
in the low-order bits of its element, and a count of whatever did not fit or had nowhere to go.
The name resolves against the directories the design's own sources came from before the current
directory, which is the difference between a GUI started by clicking an icon and a simulator
started from a shell sitting in the project folder. The matrix moved to
`modelled 25   modelled+note 1   refused 9   approximated 5   no oracle 4   ACCEPTED QUIETLY 0`.
Of the five `approximated` cells, three are waiting on one thing: `real math`, `real format` and
`int'(r)` are all M4 (reals). The M1
language items still open are interface/modport lowering — the plan still calls it the
highest-value one, and note that Icarus 12 will not score it either, because it cannot
instantiate an interface — and the string/collection refusals.

The four no-oracle cells are honest rather than tidy: `interface`/`modport`,
`case … inside`, associative arrays and DPI — Icarus 12.0 cannot compile them either, so the
reference tool is not a superset in those rows, which is worth knowing before writing the
README comparison. `interface` stays on the plan because svboard cannot parse it either and
its errors do not name the construct.

M0 also paid for itself twice before the sweep finished, which is what a scoreboard is for:

- **`$finish` ended nothing.** The flag was set, and the statement after the call still ran,
  so a testbench that printed "all done" then `$finish` printed the line below it too. Icarus
  stops. Fixed in `Sim::exec`/`run_initials`, pinned by a test.
- **A layout helper indexed the "no location" sentinel.** `pname_net` did `sim.sigs[l.sig]`
  with `l.sig == usize::MAX`: `index out of bounds: the len is 7 but the index is
  18446744073709551615`, which is a window dying over a label. It now returns an empty name
  and there is a test for both sentinel indices.

The suite also needed its own discipline: the oracle is capped at ten seconds and its output
goes to files, because a probe with `forever #5 clk = ~clk` and no `$finish` is a legitimate
thing to probe and a piped `wait()` on it is a hang wearing a timeout costume.

**M1 — stop answering quietly (2–4 days).** No core change.
- Keep the case kind (`case`/`casez`/`casex`/`case … inside`) through parser,
  simulator and schematic; implement wildcard matching for `z`/`x` labels, and
  keep the existing refusal to fold a non-dense case into one mux.
- Named events and `wait (expr)`: model the small honest subset (a named event
  that a waiting process can consume, re-checked whenever its inputs change) or
  refuse at the construct. Never "runs in sequence".
- String/collection method calls (`s.len()`, `q.push_back`): a parse error that
  names the construct and its line, and **no value printed as if it worked**.
- Queues and associative arrays: refuse with one note ("queues and associative
  arrays are not modelled; a fixed unpacked array is") — unpacked arrays work
  today, which gives users the way to say what they mean.
- `interface`/`modport`: parse and lower to plain nets and ports. This is the
  highest-value language item in the table because SV testbenches are written
  with them, and the lowering is mechanical.
- `class`/`fork`/`specify`: one honest note each, no cascade (the unclosed-block
  discipline from the parser work applies).
- DPI import: refuse at the import, naming the prototype.
- `%f`/`%0f`/`%e`/`%g` in `$display`-family formatting, or refuse the verb.

*Unlocks:* the silent half of section 6 disappears; `make gap` shows no
accepted-quietly cells. *Doesn't* unlock any of the seven failing comparisons —
that is deliberate; honesty first, so a half-migrated engine never lies.

**M2 — time as an integer the engine owns (2–3 days).** *The unlock claim was corrected
after measurement:* this was listed as unlocking `timed_fractional_nba` and
`timed_integer_delay_expressions`. Neither was a time-representation failure — both were
comparing an unknown register against a zero the oracle's testbench had written at time 0, and
they pass with no engine change. What M2 is for instead: `time_ns` is an `f64`, so a delay is
computed exactly in femtoseconds and then handed back to float arithmetic —
`delay_femtoseconds` refuses anything beyond 2^53 fs, and a delay shorter than one ulp of the
current time is refused as "exceeds clock time precision". And it is the key type the M3 queue
needs: `(time_fs, delta, region)` cannot be a float.

**M2 is done: the clock is `Sim::time_fs`, an integer count of femtoseconds.** The
period, the dues of suspended processes and the pending-write queue are integers in the same
unit; waveform, VCD and saved-state stamps take the engine's own integer; `advance_to` (ns) and
`time_ns()` survive as the display/harness edge, and nothing computes with them. The measured
defect this pins: at 3 MHz — a period of 333333333⅓ fs — the second half-step stamped
333333333 fs and the fourth 666666667 fs, four half-steps not being twice two. A period that is
an odd count of fs now alternates which half carries the extra one, so two halves are exactly
the period. The 2^53 fs ceiling and the "delay shorter than one ulp of now" refusal are gone
(a 1 fs delay scheduled 119 days in lands, with a test saying so). What M2 did *not* change is
the region structure: one bundled comparison is left, and it is M3's — see the M3 write-up below.

Replace `f64` ns with
`s64` femtoseconds carried by the scheduler; every delay, every timestamp, every
waveform sample, every `advance_to`/step path and the Python bridge use it;
`$time`/`$realtime`/`$stime`/`$fstrobe` read it; timescale rounding applies to
all of it (the delay-expression evaluator already rounds to the declaring
module's precision — generalise it, including real-valued delays).
*Unlocks:* `timed_fractional_nba`, `timed_integer_delay_expressions`, and the
format-verb work in M1 becomes testable against reference time.

**M3 attempt 1 — suspend the level-sensitive processes. Built, measured, wrong, useful.**

The last failing comparison is a `#1` on blocking assignments inside `always @*`, so the step
looked small: run a level-sensitive body through the continuation machinery an edge-triggered
process already uses, hold it in a `comb_suspended` queue while it waits, do not start it again
while it is in flight, wake it when the settle loop reaches its due. Every unit test still passed,
which says the wiring was right and the *model* was wrong. Measured on `tlfsm.v`: `o_state`
stayed `111` for all 40 cycles while the wakes advanced time 1 ns at a time. The cause is
svboard's level-sensitive model rather than the delay code — the settle loop re-runs every
level-sensitive process on every pass, so a process that finishes is started from the top,
reaches its `#1` again, and delays again. Nothing converges, because each restart costs a
nanosecond. Reverted; the comparison is where it was.

**That names the prerequisite, and it was already worth building.** A level-sensitive process
needs a read set computed at elaboration, run only when a sensed bit moved and — the half that
makes a delay safe — remembering whether anything moved while it was blocked, so that finishing a
delayed body re-triggers it exactly once. That is the starred-event rule the LRM describes and
the one Icarus implements. It also stops the settle loop from being brute force (fewer passes per
step, and the oscillation warning becoming an empty-queue condition rather than a snapshot
comparison), so it is worth doing for its own sake, before delays in level-sensitive code are
attempted a second time.

**M3a — sensitivity lists — is done, and it changed the shape of the remaining step.**
Level-sensitive processes now have a read set computed at elaboration and are re-run when those
bits differ from what they saw on their last run; a process whose reads cannot be accounted for
keeps running on every pass. Over 1,000 cycles of a four-deep `always_comb` chain that is
16,024 process runs becoming 4,012, with the same values. Two defects fell out: watching the
*base* of an unpacked array when the read was `cells[cidx]` (the base's own bits are element 0, so
other cells never re-triggered it — the `parity_select` divergence at observation 42), and a
level-sensitive body that reads nothing at all, whose empty read set can never show a change and
which therefore had to be re-run explicitly after `reset()`.

That removes the restart storm that killed attempt 1 — the settle loop no longer re-runs a
level-sensitive process that has nothing to do — but it does not by itself make a `#` inside
`always @*` a wait. What is still missing is the starred-event half: while such a process is
blocked on a delay, a change among its sensed inputs has to be *remembered* so the process
re-triggers exactly once when it resumes. The read set is the thing to remember it on, so the step
is now small enough to attempt: suspend the process, watch the same set while it sleeps, and mark
it pending-on-resume if any of those bits moved.

**And the traffic light has a second dependency, measured rather than assumed.** Not one of the
bundled Verilog examples declares a `timescale` — `grep -c timescale examples/verilog/*.v` is 0 for
every file, `tlfsm.v` included. So every `#` in that suite sits in a module with no declared time
unit, which the engine declines to schedule (and says so). Retrying level-sensitive suspension
without first settling what a time unit means for an unscaled module cannot turn that fixture
green: it would suspend a process whose delay still has no unit to be measured in. The order is
therefore: decide the unit and the clock assumption together (above), then suspend
level-sensitive processes with starred-event memory, then the traffic light is the test.

**A measured fact about modules with no time unit, which constrains M3.** Icarus accepts a `#` in
a module with no `timescale` and runs it at **1 s** (measured: `$finish called at 11 (1s)`). It
does not refuse them; it defaults. svboard's cycle engine clocks such a module at 10 ns per
cycle, so the two disagree about whether `#1` lands inside a half period. Scheduling those delays
at 1 ns, to agree with the clock, put `counter.v`'s reset and load writes on the wrong side of the
observation; scheduling them at 1 s, to agree with the oracle, left `io_value` unknown from cycle
0. Both implemented, both measured, neither kept. So an unscaled module's delay stays unscheduled
and is named as such, and the time unit and the clock assumption have to be chosen in one change.

**M3 — the event kernel (the long one; staged).**
**Four of those six were the harness, and one was a real defect; one comparison is left.**
The re-read is recorded here because the first reading of it was wrong in print: a failed
`assert_eq!` was read with its sides swapped, and `clock_time_and_edges` was blamed on needing
observable delta cycles on the assumption that the fixture's `#0.001` at a `1 ns/1 ps`
timescale rounds to no time. It does not; the fixture's own source through `iverilog` prints
the post-nonblocking value, which is what svboard prints. What the fixture needed was the
`reg q = 0;` its testbench declares — the fourth instance of the same harness gap (two
`dut.q = 0;` initialisations, one `reg [1:0] count = 0;`, one declared-zero clock).

The real one was `sampled_clock_phase_and_both_edges`, and it was not observation order: the
engine's edge test kept its previous level as a `bool`, so `x -> 0` was "no change" and an
async reset driven low from an unknown start never fired. The rule is now the measured
sixteen-pair table (see the CHANGELOG), and the fixture matches.

What is left, measured:

- `bundled_traffic_light`: `#1` blocking delays inside an `always @*`. A level-sensitive
  process today runs inside the settle loop and cannot be suspended, so the delay is warned
  about and the assignment lands immediately. That is 3b's "combinational processes as
  suspended processes rather than as a settle loop" — which is also what makes delta cycles
  observable and gives the oscillation warning a meaning beyond "1024 passes".

Differential suite: **24 passed / 1 failed** (was 19 / 6 when this section was written).

- **3a** Process objects with continuations (generalising `SuspendedProcess`),
  a time-ordered queue keyed `(time_fs, delta, region)`, and active → inactive →
  NBA ordering for the subset svboard already supports. Edge processes and
  `initial` blocks become processes, not tables. *Unlocks:* `clock_time_and_edges`,
  `timed_trace_clock_phases`, `sampled_clock_phase_and_both_edges` — the
  before/after phase failures are the same defect as the NBA ordering.
- **3b** Level-sensitive and `wait`-style sensitivity in the queue; combinational
  processes as suspended processes rather than as a settle loop; delta cycles
  become observable, and `settle_combinational` reduces to "run until the queue
  is empty at this time" — which is what the oscillation warning should mean.
- **3c** Statement/intra-assignment delays everywhere, `initial` blocks that
  take time — `forever #5 clk = ~clk` is a derived clock and today is honestly
  refused (a plain `initial` at time 0 already runs) — named events,
  `fork/join` without `join_none`/`disable fork`, and the traffic light.
  *Unlocks:* `bundled_traffic_light`.
- Throughout: the cycle/half-cycle/run UI is re-expressed as advancing to the
  next edge of the design's clock — the toolbar, `→`, `Shift+→`, the run rate and
  `--check` all keep their meaning, and the tests that encode that meaning stay
  green or are re-pinned with the reason written down.

**M4 — reals, real math, `$itor/$rtoi/$bitstoreal`, `$random` family (2–3 days).**
The `real` warning becomes a modelled type; real-valued delays and comparisons
stop being a special case of M2.

**M5 — the SystemVerilog surface a testbench needs (staged, decide per item).**
Structs/unions with member access, enums beyond constants (ranges, `next()`,
`num()`), unpacked arrays with `$readmem*` (the task itself is M1's easy win),
`string` operators, `$sformat`/`%p`, `$cast`, packages beyond parameters,
`generate` for-loops with named blocks in more positions, hierarchical references
through more forms. **Open decision:** classes. They are the entry point for
constrained-random testbenches, which is a different product direction from a
board you drive by hand; the plan says: decide at M5, and if yes, scope it to
testbench-side classes (no synthesis claim, no `randomize()` until there is a
solver).

**M6 — say what is not going to be modelled, and keep saying it.** SDF
annotation and path delays, UDPs, `fork … join_none`/`disable fork` races,
complete LRM region set (Preponed/NBA-Inactive/Observed/Frozen/Reactive), DPI-C
execution. Each gets a diagnostic that names it, a row in the README comparison
table, and a fixture that stays failing rather than being deleted.

## 10. Test discipline through the migration

- The six failing comparisons stay in the tree, failing visibly, until the
  behaviour is real. No fixture is weakened, re-tiered, or deleted to go green;
  the plan above says which milestone owes which one.
- `make gap` (M0) runs in CI: informational at first, required once the
  accepted-quietly cells are gone — and it must stay required after that,
  because a new construct slipping in silently is how section 6 got written.
- During M3, both engines exist: `--engine cycle` (today's) and `--engine event`.
  Every fixture runs on both, every commit, and any difference is reported with
  the fixture name. The cycle engine is deleted only in its own commit, with the
  README table updated in the same commit, once the matrix, all fixtures and all
  675 tests agree.- Differential fixtures for new behaviour come from `make parity-random` seeds
  minimised into `tests/parity/fixtures/`, each pinned by a unit test, as before.
- GUI-facing behaviour (waveform timestamps, step/half-step, Inspector bases,
  saved state, Python) gets its own tests per milestone: a kernel change that
  only satisfies `--check` is not finished.

## 11. First slice, if this is started

M0 plus three M1 fixes — the case kind and wildcard matching, one honest note
for named events and `wait`, and one honest note (not a cascade) for `specify`,
`fork`, `class`, DPI imports and collection method calls. That is roughly a day,
it removes the part of the gap that misleads rather than merely limits, and the
`make gap` output tells us, every run, how much of Part II is left.
