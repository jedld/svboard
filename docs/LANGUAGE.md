# Language and simulator

Supported SystemVerilog subset and the cycle-based simulator model.

## Supported SystemVerilog subset
Synthesizable-ish subset (typical RTL designs **and** the bundled public examples):
- **Preprocessor**: `` `define `` (object & function-like), `` `undef ``,
  `` `ifdef/`else/`endif ``, `` `include ``, and macro expansion in source.
- `module` / `package`, `import`, parameters & `localparam` (with `$clog2`,
  expressions), **ANSI and non-ANSI** port lists, `input`/`output`/`inout`,
  `logic`/`bit`/`wire`/`reg`/`int`/`struct packed`/`enum`/`typedef` (including
  `pkg::type`).
- **Positional and named** instance connections.
- `generate`/`for`/`if`, `genvar`, instance arrays.
- `assign`, `always_ff @(posedge clk …)`, `always_comb`, `always_latch`.
- Statements: blocking `=` / non-blocking `<=` (correctly distinguished);
  compound assignments; `if`/`else`, `case`/`casez`/`casex`, `begin`/`end`,
  `for`/`while`; `always @*` and `always @(...)`. An **lvalue concatenation**
  (`{a[7:4], a[2:0], a[3]} = …`) scatters one value across bit ranges, MSB
  first, for both assignment operators. Supported procedural
  statement and intra-assignment `#delay` controls are retained in the AST and
  scheduled — the process waits, and the engine advances the clock around it —
  for a clocked process in a module that declares a `timescale`. Where they
  cannot be scheduled, the statement runs in sequence and the line says which
  case it is: level-sensitive process, loop body, or no declared time unit.
- Expressions: arithmetic, bitwise, logical, comparisons, shifts, reduction,
  ternary, concat `{}`, replication `{N{}}`, part-select `x[a:b]`, indexed
  partial `x[i +: w]`, struct field access, `$signed`/`$unsigned`/`$clog2`.
- **String literals** are one token each, escapes resolved once at lexing. The print
  tasks — `$display` and its `$displayb/$displayo/$displayh` siblings, `$write` and its
  siblings, `$strobe`, `$monitor` — format `%b %o %d %h %x %s %c %t %%` with widths,
  left alignment and `%0d`, and their output goes to the **Testbench console** tab of the
  bottom dock as it happens. The severity tasks `$error`, `$warning`, `$info` and `$fatal`
  arrive in the colour of who is speaking, `$fatal` ends the run, and `$finish`/`$stop`
  end it too rather than clocking on past the point where the design said it was done.
  `$sformatf` builds the same text as a value, so a message can be assembled in a register
  and printed later.
- Packed + unpacked multidim arrays and packed structs, resolved to flat bit
  vectors with field maps.

Modelled but limited: module-level **`initial` blocks run once at time 0**
(elaboration/reset), including `for` loops over memory; a timed or
event-controlled `initial` is rejected at parse time rather than approximated.
`final` blocks are ignored. `$readmemh`/`$readmemb` load their image: `//` and
`/*…*/` comments, `@1f` address jumps, `x`/`z`/`?` as digits, each word in the
low-order bits of its element, and a count of anything too wide for the element
or past the end of the memory. The file is looked for next to the design's own
sources before the current directory. Not modelled (ignored with a note):
DPI/task bodies, timing delays. Scratchpad `mem` arrays are elaborated as plain
storage so their contents can be inspected and set in the Inspector.

Assignment extension follows the source's signedness (IEEE 1364-2005 §10.1):
`reg [31:0] v = $signed(w[31:20]);` sign-extends even though `v` is unsigned,
and an unsigned source into a signed destination zero-extends. A multi-bit
value used as a condition (`if (v)`, `v ? a : b`) is true when **any** bit is
set.

## Simulator model
- Two-phase per half-cycle: combinational settle, then registered
  (`always_ff`) edge on the clock's rising/falling edge. Clock signal is the
  top port named `clk`/`*clk*`.
- Values are two-state, not resolved four-state nets; `x`/`z` literals
  read as `0`.

The simulator processes named rising/falling edge signals, including derived
clocks and asynchronous resets, until they settle. It supports module-local
tasks by expanding them into their callers, with the arguments copied in and the
`output`/`inout` arguments copied back out. A `function` whose body is a single
`return <expr>;` is evaluated where it is called, which covers the helpers a
testbench writes. Recursive tasks, and anything that needs a call frame — a
function with locals and statements around its returns, a function that calls
itself — are reported at the declaration, and a call to one, or to a name the
design never declared, reads unknown rather than the zero it used to answer, so a
missing helper cannot pass a check. A `return` or an `@(edge)` inside a task is
real syntax whose semantics svboard lacks: it is parsed, said out loud once, and
the statement runs in sequence rather than on an edge. The argument cells are the
caller's two-state integers of at most 127 bits, and a procedural local is a
32-bit integer, so a `string` or `real` argument or local loses what it was; a
module-level `string` is a 64-character field, which is enough for the label a
failing testbench prints. This remains a cycle-oriented simulator: resolved
nets are four-state, procedural timing is partial, and there are no event regions.
Combinational logic iterates until the end-of-pass signal values stabilize.
A level-sensitive process is re-run when the signals it reads hold different bits
from the last time it ran — that read set is worked out at elaboration, watching
reads through indexes and part-selects, every cell of an array read through a
variable index, a child instance's signal when a parent reads through the instance,
and a module function's own reads when the body calls one; a process whose reads
cannot be accounted for keeps running on every pass. So a pass does not re-evaluate
stages whose inputs did not move. Iteration continues until the values stop changing,
with warnings for a detected two-pass oscillation — naming the signals still
flipping, so a `always #5 clk = ~clk;` clock, which cycle-based simulation cannot
hold still, identifies itself — or after 1,024 passes. This
is not an event scheduler and does not model intermediate glitches.
Elaboration warnings flag the delays that are not scheduled (a level-sensitive
process, a loop body, a module with no time unit), X/Z literals where they are
not modelled, inout ports the parser encounters, and continuous assignments
whose value is wider than the net it drives (a truncation that answers a
constant 0 and otherwise looks like a broken simulator); they do not cover
every unsupported timing or four-state construct.
Manual, automatic, background, and Python clock steps use the selected clock
rate for the same simulation time: each half-step advances by half a period.
The cycle counter increments on rising edges, including when paused at the high
clock phase. Reset clears time and cycle count.
For edge-triggered processes with an explicit module `` `timescale ``, supported
nonblocking intra-assignment delays schedule sampled values for later updates;
zero-delay updates use the current nonblocking batch. Due updates are processed
when stepping the clock, including between edges, and reset cancels them.
At a timestamp, newly detected edge-triggered active processes are run before
applying the pending nonblocking batch, including edges caused by blocking
writes. This remains a subset of SystemVerilog event-region semantics.
Supported delay expressions are limited to known integer literals and identifiers,
unary `+`, `-`, `~`, `!`, and binary `+` and `-`; unsupported or unresolved
expressions that reach this evaluator produce a warning instead of scheduling a
zero delay. A standalone decimal or scientific-notation literal, optionally
followed by `s`, `ms`, `us`, `ns`, `ps`, or `fs`, is also supported as a delay
and rounded to the module's declared precision; real-valued expressions remain
unsupported. The delayed RHS uses a checked subset (integer literals and
identifiers, common unary and binary operators, concatenations, and
conditionals); unsupported expressions, unknown literals, unresolved names,
and division by zero warn and do not schedule a write. It remains two-state:
unknown values already lost from signals or parameters cannot be recovered.
The internal Rust `advance_to` operation also processes due updates up to an
absolute time without toggling the clock. It does not expose time advancement in
the GUI or Python API, and the next clock step advances half a period from the
new time rather than preserving an independently scheduled clock edge.
A `#` in a clocked process of a module that declares a `timescale` is a real
wait: statement delays and blocking intra-assignment delays to a simple signal
suspend the process; the blocking assignment samples its RHS before the delay,
and edges while suspended do not restart the process. A zero delay resumes after
active processes and before pending nonblocking updates. Reset cancels suspended
processes. Three kinds of `#` are not waits, and each is now named where it is
written, rather than being covered by one blanket note: a delay in a
**level-sensitive** process (it is re-evaluated from its inputs when they move,
and there is nothing that holds it in the middle of its body), a delay **inside
a loop** (the loop body runs in sequence), and a
delay in a module that declares **no time unit** (there is nothing to measure it
in — Icarus's own default for such a module is 1 s, which svboard's 10 ns cycle
clock for unscaled modules would disagree with, so the choice is made once for
both rather than invented here). Blocking delayed assignments to indexed or other
complex targets warn and stop the process. Real-valued expressions and full
event-region semantics remain unsupported. Time is an **integer count of femtoseconds** owned by the engine —
the same number schedules a process, stamps a waveform and answers `$time` —
though SystemVerilog's regions inside one timestep (active, inactive,
nonblocking) are still not modelled; timing warnings remain in effect. Intermediate updates are not separately sampled in waveforms.
Basic `` `timescale `` directives are retained as per-module metadata, including
active includes and file-list source order; `` `resetall `` clears the inherited
scale. Automatically discovered sibling files are parsed as separate source
units. Missing scales remain unspecified. Module `timeunit`/`timeprecision`
declarations and complete preprocessor/timescale syntax are not supported.
An independent four-state primitive library is being developed and tested
against Icarus, but is not yet used by the simulator; it does not change
the live simulation path.
