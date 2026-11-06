# Simulation timing and four-state parity plan

## Baseline and scope

svboard currently uses a two-state, cycle-oriented simulator. It cannot
faithfully simulate procedural delays, X/Z values, resolved multiple drivers,
or bidirectional nets. Parser warnings identify some uses but are not a
complete unsupported-feature check. The replacement `cntclk` in `examples/`
has a documented, independently chosen contract; matching that replacement
does not establish equivalence to the missing original.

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
