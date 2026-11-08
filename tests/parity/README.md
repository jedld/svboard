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
`observe` mask. A required observation may not rest on an unknown value unless
the fixture says so explicitly: either it names that signal in `allow_unknown`
(the exclusion is then reported with its sample count and cycle span, never
hidden), or it sets `"unknown_policy": "compare"` to declare that unknowns are
what the fixture is testing and must match the reference bit for bit. Storage
that has never been written is no longer a reason for either: reset leaves a
variable at x and an undriven net at z, the same as Icarus.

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
| Elaboration | port actual that is an expression, part select included (`.z(b[1:0])`) | **tested** - driven continuously; a one-time write froze it at elaboration's value | `parity_type_gaps` |
| Elaboration | port tied to a constant expression (`.x(4'hC)`) surviving `reset()` | **tested** - elaboration wrote it, reset zeroed it, nothing put it back | `parity_type_gaps` submodule, plus a unit test |
| Elaboration | output port driving a part select, a plain bit, an array element (constant index), a struct field, or a part select of a struct field | **tested** | `parity_port_acts` |
| Elaboration | output port left unconnected (`.q()`) | tested | `parity_port_acts` |
| Elaboration | output port connected to something not assignable (arithmetic, a call) | Verilog itself forbids it; svboard warns and leaves it unmade instead of inventing a value | matches Icarus |
| Elaboration | parameter defaults incl. derived (`N = M*2`) | tested | `parity_elab`, `parity_pipe` |
| Elaboration | generate for/if, genvar, block labels | tested | `parity_elab`, `parity_pipe`, `parity_pkg` |
| Elaboration | packages, `::` scoped names, `import pkg::*` | tested | `parity_fsm`, `parity_pkg` |
| Elaboration | package `localparam` (int and sized-logic) | tested | `parity_fsm`, `parity_pkg` |
| Types | enum typedef with narrow base; enum case labels vs wide constants | tested | `parity_fsm`, `parity_pkg` |
| Types | packed struct via module-local `typedef struct packed` | tested | `parity_select` |
| Types | inline anonymous `enum {...} var;` declaration + its member names as constants | **tested** (members used to be unresolvable names, so `mode = RUN` wrote zero) | `parity_type_gaps` |
| Types | a module-scope `typedef` shadowing a file-scope one of the same name | **tested** | `parity_type_gaps` |
| Types | an instance must **not** see the enclosing instance's module typedefs | **tested** (the walk up the instance chain re-typed a submodule's struct) | `parity_type_gaps` |
| Types | explicit enum-to-enum casts | unverified | Icarus requires them for some patterns; untested |
| Types | packed struct assigned whole to a packed vector | Icarus refuses without an explicit structural cast - write `{ s.big, s.bit0 }` | learned writing `parity_type_gaps` |
| Types | integer or conditional assigned to an enum variable | Icarus requires an explicit cast; `if (en) mode = RUN; else mode = HALT;` is accepted | same |
| Types | two inline enums with the same member names in one scope | redeclaration of the members | same |
| Types | inline anonymous `struct {...} var;` declaration | **tested** | `parity_type_gaps` |
| Types | file-level (non-package, non-module) `typedef`, seen by every module incl. instances | **tested** | `parity_type_gaps` |
| Types | explicit enum-to-enum casts | unverified | Icarus requires them for some patterns; untested |
| Storage | unpacked arrays sized (`[N]`) and range-bounded (`[0:N-1]`) | tested | `parity_mp_mem`; range-bounds class was a defect |
| Storage | one net with two continuous drivers, the inactive one at high impedance | **tested** (complementary drivers only) | generated corpus |
| Storage | blocking write then read of the same element inside one combinational process | **tested** - and the clocked non-blocking form, where the read must see the *old* value, is generated alongside it | generated corpus |
| Four-state | two drivers that conflict (a 1 against a 0) resolving to `x` | **untested on purpose**: the generated drivers are kept complementary, and four-state resolution is an open item rather than something to sample by accident | — |
| Storage | multiport memory, packed read ports, RW collision | tested | `parity_mp_mem` |
| Storage | combinational (lookahead) read of sync memory | tested | `parity_pipe` |
| Storage | reset leaves a variable x, an undriven net z; unwritten memory reads x | tested | `parity_xprop` (was a deviation until this round) |
| Four state | unknown digits in sized and unsized literals; short literals pad with zeros unless the leftmost digit is x/z | tested | `parity_xprop`, `Sim::four_state_val` regression |
| Four state | unknown conditional predicate merges branches; unknown arithmetic operand; unknown shift amount | tested | `parity_xprop` |
| Four state | equality where a definite disagreement dominates unknowns; `===`/`!==` compare x and z exactly | tested | `parity_xprop` |
| Four state | out-of-range bit, range and indexed part selects read x | tested | `parity_xprop` |
| Four state | multi-driver net resolution, including z against a driven value and both drivers z | tested | `parity_xprop` |
| Four state | drive strengths, `wor`/`triand`/`pullup`, weak contention | unverified | equal-strength resolution only; strengths are not modelled |
| Four state | `~z` through a continuous assignment | **not asserted** | Icarus answers x inside an expression and z through an assign; see the four-state section |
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
| Assignment | the *signedness* an lvalue concatenation gives its right-hand side | tested | `parity_lvalue`; defect class: a permuted 32-bit scatter fed by a 21-bit signed source was zero-filled, turning a −20 jump offset into +2 097 132 — found by the capstone long-program fixture, invisible to the short one because every jump in it went forward |
| Expressions | `$signed(e)` / `$unsigned(e)` argument is self-determined; the cast re-labels the bits | tested | `parity_cast_ctx`; LRM 11.4.10 — the enclosing assignment width must not leak into the argument, so `$unsigned(4'hF * 4'h3)` is `0x0d`, not `0x2d` |
| Expressions | product width = the operation width, never the sum of the operand widths | tested | `parity_expr`, `parity_cast_ctx`; defect class: `*` widened its result to `x.width()+y.width()`, keeping bits Icarus truncates |
| Expressions | a context-determined unary operand is negated at its operator's size (`(-one) * 4'hF`) | tested | `parity_cast_ctx`; defect class: an operand narrower than the operation was never converted, so a 1-bit negation was truncated to 1 bit and then extended |
| Expressions | a cast's *result* follows the enclosing operator's combined type, but a cast never pushes a type into its own argument | tested | `parity_signed_unary`, `parity_expr_ctx`; both halves are needed: implementing only the first moved the random sweep 239/240 → 228/240. Defect class: `$signed(e)` re-labelled the bits and ignored the operator conversion, so `X - (-$signed(1'b1))` subtracted +1 where Icarus subtracts -1 |
| Expressions | a self-determined operator (`>=`, `==`, `&&`, …) keeps its own type context when an enclosing operator converts its value | tested | `parity_expr_ctx`; defect class: the conversion reached *into* the comparison and re-typed its operands, so `X & ($signed(a) >= $signed(b))` compared unsigned |
| Expressions | ternary branches share one size, and each branch's internals size to it (`cond ? (4'h7 & widx) : (one << widx)`) | tested | `parity_expr_ctx`; defect class: a branch shift took `one`'s 1 bit, truncated to 0, and was only widened afterwards |
| Four-state | X/Z propagation through operators | unverified | engine is two-state; fixtures never emit required X |
| Diagnostics | parser-error parity (expected diagnostics lists) | tested | fixture manifests carry `parser_errors` |

## The type shapes that used to be dropped (`parity_type_gaps`, XFAIL)

A `typedef struct packed { ... } byte_t;` written **outside any module or package** was
dropped in silence: the name reached a module as a plain `logic`, so a multi-field
struct read as `w.hi` became a one-bit part select — a wrong value with nothing
wrong-looking about it. File-scope typedefs now live on `Design.typedefs`, are merged
across the files of a compilation (last definition of a name wins, so a header pulled in
by two files cannot leave two entries under one name), and resolve after module and
package typedefs, which shadow them. Inline anonymous packed `struct` declarations parse
as well: `parse_type` handles `struct` / `packed struct` / `enum` itself through
`parse_struct_body` / `parse_enum_body` instead of every call site hand-rolling its own
copy, and the type parsers no longer swallow the declarator's `;`. That `;` business
matters more than it sounds: the file-scope typedef path was *missing* it and the
inline-struct path was *eating* it, which is what made the statement following an inline
anonymous struct look like a syntax error.

The fixture then became an **XFAIL that hid four unrelated engine defects**, and
resolving them one observation at a time is a better story than the parsing was:

1. **A port tied to a constant expression was written once.** Elaboration evaluated
   `.x(4'hC)`, wrote the port, and marked the connection `const` so nothing would
   overwrite it. `reset()` zeroes every signal and nothing put the value back, so the
   port read zero for the rest of the run. Fixed by keeping the value on the connection
   and re-applying it - but only for designs that have such a tie-off at all, since
   walking every connection of every scope on every settling pass cost 10 % on the
   capstone design.
2. **A non-constant expression actual was treated as a tie-off.** `.z(b[1:0])` is not
   something the resolver can name, so it took the same one-time path and froze at
   whatever it evaluated to at elaboration - zero. Such a port is now re-evaluated in
   the *instantiating* scope on every pass. An output port driven by an expression
   cannot be driven at all, so it now warns and leaves the connection unmade instead of
   inventing a value.
3. **An instance inherited the enclosing instance's typedefs.** `lookup_typedef` walked
   up the instance chain - the same nesting this engine uses for signal lookup - so a
   `split_t` declared inside the top module was visible inside a submodule that had its
   own meaning for that name at file scope. The submodule's struct was silently re-typed
   from 4+1 to 2+2, its field names stopped existing, and its outputs went to zero.
   Types are not lexically nested: an instance sees its own module's typedefs, then
   packages, then file scope, and never its container's.
4. **Enum member names from an inline declaration were never registered.** Only
   `typedef enum` put its members into scope, so `mode = RUN` named nothing and wrote
   zero; a register downstream of that enum value read `00` where Icarus read `01`.

My first hypothesis was wrong and worth recording: I assumed the file-scope typedef was
not resolving, and it *was* - printing the resolved width of the submodule's struct
(5, correct) killed that theory in one line and sent me to port driving instead. Measure
before editing.

The fixture now passes on all four shapes, so `expected_fail` was removed: the harness
reports an unexpected pass as a hard failure, which is what forced the fixture to be
updated rather than quietly left behind. `--tier extended` is 13 fixtures, no expected
failures.

## Rules the reference compiler enforces, learned while writing `parity_port_acts`

Each of these cost me a fixture revision, and all four are the *language or Icarus*
being strict rather than svboard being wrong, so they belong here for the next person
writing a DUT:

* `cell` is a reserved word (the gate-level delay specification), so `output [3:0] cell`
  is a syntax error at the port list, reported far from the cause.
* An output-port actual that selects an element of an array needs a **constant** index:
  `.qm(mem[ix])` with a variable `ix` is rejected - "a reference to a wire or reg is not
  allowed in a constant expression ... output port expression must support continuous
  assignment".
* Because an output actual must be net-addressable, an array written through a port
  becomes a net array; a procedural `initial begin mem[0] = ...; end` write to it is then
  rejected ("unable to assign words of unresolved wire array"), so give the untouched
  elements values with continuous assignments.
* Icarus refuses a non-blocking assignment to a **part select of a struct field** for an
  inline anonymous struct variable (`st.lo[1:0] <= ...`), and reports it as an unresolved
  member select. Assign the whole field instead.

That fixture came out **passing**, which is information too: svboard already drove part
selects, bit actuals, memory elements, struct fields and struct-field part selects
correctly. It did make me re-check a matrix row I had written the previous day, which
claimed an "output port connected to an expression" was unsupported without qualifying
that only a *non-assignable* actual is illegal - the row is corrected above, and the
engine's warning now states the rule instead of just the refusal.

## Four state, measured (`parity_xprop`)

`parity_xprop` is a 36-output fixture whose entire subject is unknown values: 26
signals carry x or z in 195 samples, and every one of those samples is a *required*
observation. The manifest sets `"unknown_policy": "compare"`, which tells the harness
that unknowns in this fixture are the thing under test and have to match Icarus bit
for bit rather than be excused. The default policy, `"reject"`, is what every other
fixture uses: a required observation carrying x or z is an error unless the fixture
names that signal in `allow_unknown`. A four-state fixture that declared its x's away
would assert nothing at all, which is why the policy is declared explicitly rather
than inferred.

Each row below was a defect until this round; the expected column is Icarus's answer,
measured, not reasoned out:

| Shape | Icarus | svboard used to |
|---|---|---|
| `4'bz`, `4'hx`, `4'dx`, `5'b1z` | unknown digits are values: `4'bz` is `zzzz`; a short literal pads with zeros unless its leftmost digit is x or z, so `5'b1z` is `0001z` | unknown digits were skipped while accumulating, so `4'bz` came out `000z` and `4'bx` came out `000x` |
| `cond ? t : f` with an unknown predicate | merge the two branches bit by bit; identical branches stay known | selected on one of the *branch* bits, so `xa[1] ? xa : xb` with `xa[1] = x` quietly returned `xb` |
| unassigned `reg`, never-written memory element, undriven `wire` | x, x, z | 0, 0, 0 |
| `-4'b01xz` | `xxxx` (an arithmetic operator with an unknown operand is unknown) | bitwise complement with the +1 carry dropped at the first unknown: `10xx` |
| `4'b01xz == 4'b1010` | 0 — bit 3 alone settles it | x |
| `xa << xa[0]` with `xa[0] = z` | `xxxx` (11.4.10: an unknown amount is unknown distance *and* direction) | read the amount as 0 and returned `xa` unchanged |
| `xa[1 +: 4]` on a four-bit vector | `x01x` — the bit past the end is unknown, the bits inside it are real | `001x`; and a plain out-of-range `Range` returned a 32-bit zero vector, wrong in both width and value |
| `v[k]` with `k` outside the value | x | returned the whole value |
| two `assign` driving one net | per-bit equal-strength resolution: matching bits keep their value, disagreement gives x, z against a driven value gives that value, both z stays z | already right; this fixture is the first differential evidence for it |

Storage initialization is no longer a deviation. Reset now leaves a variable at x and
an undriven net at z, which is what Icarus does; the parser had been discarding the
`reg`/`wire` keyword entirely, so the simulator could not tell the two apart. Six
engine unit tests had been reading a counter, an FSM state register or an accumulator
before anything wrote one and treating the absence of a value as 0; each now says where
its state starts, which is what a real design and Icarus both require. One of them,
`signed_product_sign_extends_and_accumulates`, is worth naming: with an honest reset, an
accumulator that starts adding before its product register has ever been clocked
genuinely becomes x, and the correct fix was to say where the product begins rather
than to keep the engine's flattering zero.

The capstone suite is the check that this did not disturb anything real: all 24
fixtures are unchanged number for number (616, 3194, 725, 2383, 140, ... cycles; the
same commit counts and the same oracle signatures), and the unknown counts the two
engines now report are symmetric - `c_reg_out` carries 4921 unknown samples in Icarus
and 4921 in svboard, where previously only one side had them.

One shape is deliberately **not** asserted, because the reference simulator is not a
witness for it. Icarus disagrees with itself about NOT of a floating bit:

    $display("%b", ~xz4[3]);         // x    (LRM Table 5-1: NOT of z is x)
    wire w = ~xz4[3];                // z    (a gate-level inverter with a floating input)
    assign o_znot = {2{~xz4[3]}};    // zz   (same expression, continuous assignment)

svboard implements the operator rule, `~z` = x. Copying the second answer would mean
imitating an artifact of how the reference compiler lowers continuous assignments, so
the shape is left out of the fixture and written down here instead.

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

The shape set grew as the search paid off, and now also draws:

* a replication inside a concatenation — `{ {3{b[11]}}, b }` — which is how a
  soft core builds a sign-extended field, and which exercises width arithmetic
  from the replication side rather than the select side;
* a **narrow signed source** (`$signed({ a[13:6], 1'b0 })`) whose sign has to
  reach every bit of whatever it is assigned to;
* a part select of a signed value, where the select itself is unsigned and the
  question is where the signedness came from;
* a second lvalue-concatenation scatter whose source is narrower than the
  concatenation and signed, in blocking and non-blocking form — the general
  shape of a RISC-V jump-offset rebuild, and the shape whose sign the engine had
  been discarding.

The first failures of that extension were **generator** defects, not engine
defects: the generated module declared `js_q` twice (as an output wire and as a
reg) and drove one register from two processes (a blocking `always @*` and a
non-blocking clocked one).  Both compile, and both make a differential result
meaningless, because the value is then whatever the last process to run happened
to leave — scheduling, not semantics.  They appeared as traces full of `x` and as
a divergence in a signal that had no reason to diverge, and are now pinned by a
structural test (`generated_sources_declare_each_name_once_and_drive_state_from_
one_process`) which inspects the emitted text over 120 seeds and costs no
simulation time.  A search is only as trustworthy as the generator, so the
generator gets regressions too.

Current state of the seeded search: batches of 24 fixtures covering seeds
100…3000 step 100, 4000…4700 step 100 and 5000…5800 step 100, plus unseen-seed
holdouts at 3100, 3250, 3400, 3555, 3707, 4800, 4950, 5123, 6007, 7001, 8007 and
9013 — **1200 generated designs, all matching Icarus 12.0**, re-measured as a whole
after the shape set grew again to: an indexed part select with a *variable* base
(`a[widx +: n]`, both blocking and clocked contexts), **one net with two continuous
drivers where the inactive one is high impedance** (the only thing in the corpus that
exercises the engine's net-resolution path), and a **blocking write followed by a read
of the same array element inside one combinational process** — the clocked
non-blocking form, where the read has to see the old value, was already generated.
Conflicting drivers are deliberately *not* generated: they resolve to `x`, and sampling
four-state semantics by accident is how a corpus starts passing for the wrong reason.

The generator produced two bugs of its own this round, both caught before any engine
was blamed: it declared the write-then-read output as a plain `output [3:0]`, i.e. a
net, and a procedural assignment to a net is illegal (Icarus said so, verbatim:
"mrd is not a valid l-value"); and it guarded the memory write with `if (en)`, which
leaves an element that was never written, and an unwritten element reads `x` in Icarus
against zero in svboard — the known storage-model deviation, which would have swamped
the ordering property under test while contradicting the contract that generated
fixtures carry no unknown-value allowances at all.  The structural checks were wrong
twice before they were right: a substring test for ` <= ` matched a comparison inside
the write's own right-hand side, so the final version reads the operator immediately
after the select's `]` instead of scanning the line. and no open `expected_fail` fixture in the
suite.  Earlier counts
of the same seeds (840, then 1152 under successively larger shape sets) are history,
not current results, and they are what rejected
wrong models: 231/240 before the product-width and operand-conversion fixes;
207/240 while an incorrect "a cast propagates its type into its argument" model
was in place; 228/240 when only half of the cast rule landed.  The generator is
a search tool: it keeps finding real defects (the ternary-branch-size rule and
the self-determined-type cut were both found this way), and each one is
minimized into `fixtures/` and pinned by a unit test before the sweep is
considered clean again.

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
   Run the reverted fixture through `make parity`, not the binary directly:
   `make` rebuilds, and a reverted engine tested against a stale binary proves
   nothing.  (`cargo test --release` rebuilds the *test* profile, not the
   release binary the parity harness execs, so a unit-test failure alone does
   not tell you the fixture would have caught it.)  The signed-scatter defect
   below was only proven discriminating on the second attempt, after the
   rebuild.
