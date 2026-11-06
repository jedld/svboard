# Simulation timing and four-state parity plan

## Baseline and scope

svboard currently uses a two-state, cycle-oriented simulator. It cannot
faithfully simulate procedural delays, X/Z values, resolved multiple drivers,
or bidirectional nets. Parser warnings identify some uses but are not a
complete unsupported-feature check. The replacement `cntclk` in `examples/`
has a documented, independently chosen contract; matching that replacement
does not establish equivalence to the missing original.

The last verified baseline is 188 passing default tests and 13 ignored tests.
With Icarus and `vvp` installed, run:

```sh
cargo test
cargo test example_parity -- --ignored --nocapture
cargo build --release
```

The explicit differential suite currently has 10 passes and three failures:
the traffic-light example's delayed process, a floating bus (Z), and
conflicting bus drivers (X). Other passing examples cover only the selected
stimulus and observations in their tests. Keep these failures visible until
the corresponding behavior is implemented; do not weaken comparisons or
convert failures into successes.

## 1. Establish an exact differential contract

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

- Preserve delay controls and module time unit/precision through preprocessing,
  parsing, and elaboration. Define how files without explicit timescales are
  handled, including rounding and overflow diagnostics.
- Introduce a time-ordered event queue with explicit delta cycles and the
  relevant active, inactive, and nonblocking update ordering for the supported
  subset. Represent suspended process continuations and their sensitivity so
  that an active process does not incorrectly re-enter when inputs change.
- Implement statement delays, blocking and nonblocking intra-assignment
  delays, sampled RHS values, zero delays, event controls, derived clocks, and
  asynchronous reset. Add narrow race-free reference tests at event boundaries;
  characterize legal races instead of requiring a particular arbitrary order.
- Make one simulator API responsible for time advancement. Migrate GUI,
  background execution, manual stepping, and Python testbench paths together;
  avoid duplicate increments and test reset, pause, clock rate, and waveform
  timestamps across all paths. Retain compatibility where semantics overlap.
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
