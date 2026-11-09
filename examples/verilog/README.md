# `examples/verilog/` — plain Verilog-2001, written for svboard's front end

These eleven sources are Verilog in the style svboard's parser and elaborator were *not*
written for: non-ANSI port lists, positional port connections, two unrelated modules named
`mux4`, back-tick macros, `` `include ``, `always @*`, `casez`, `inout` buses released to
`z`, and `#delay`. They are here so the engine is judged on awkward Verilog rather than on
designs written to suit it.

**These files are svboard's own, under svboard's MIT / Apache-2.0 licence.** Each was written
from the module's interface, not copied: same module, port and parameter names as the
sources they replaced, independently written bodies. They replace a set of files borrowed
from public GitHub repositories whose provenance could not be settled — the record of what
was removed, and why, is in `LICENSE_AUDIT.md`.

| file | what it exercises |
| --- | --- |
| `half_adder.v` | non-ANSI ports, outputs driven by `assign`, a comment containing braces |
| `full_adder.v` | gate primitives (`xor`/`and`/`or`), named wire intermediates |
| `2by4.v` | `case` with a `default` driving `x`, part-select writes to a vector output |
| `4by1.v` | a procedural `mux4` over a vector **and** `mux4_t` built from nested ternaries |
| `16by1_hier.v` | a two-level tree, a *second* module called `mux4`, sliced `sel[3:2]`, positional connections — the pair that makes the name clash in `examples.f` real |
| `counter.v` | parameters in port widths, an `inout` released to `z`, tasks called from a `case`, `#1` everywhere |
| `onehzclk.v` | an expression parameter default, `.WIDTH(...)` override, `inout` resolved against another driver |
| `DFlipFlop.v` | one sensitivity list with two different edges, a `not` primitive driving a second output |
| `Johnson.v` | `` `include ``-driven duplicate definitions: after preprocessing this file *contains* a `DFlipFlop`, which is a second candidate for the module `RippleUp.v` instantiates |
| `RippleUp.v` | structural hierarchy, named connections biting into a bus (`.q(outBus[0])`) |
| `tlfsm.v` | `` `define ``, `` `include ``-free macro labels, `casez`, `always @*`, `#1` inside it, an unconnected `.o_clk()` |

Two rules, both inherited from the set they replaced:

1. **The syntax is the point.** If the engine fails on one of these files, the engine is
   wrong; fix svboard rather than simplifying the source. Deleting coverage makes the
   parser's tests easier and the product no better.
2. **Behaviour is checked differentially.** `cargo test example_parity -- --ignored`
   (`make parity`) runs these same files through Icarus Verilog and compares values. A
   rewrite therefore has to agree with the reference simulator, not merely parse.

`examples/cntclk.v`, next to this directory, is the same kind of clean-room source: a
replacement for a `cntclk` that the borrowed `onehzclk.v` and `tlfsm.v` instantiated but
that could not be found anywhere. Its contract is written out in the README.
