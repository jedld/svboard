# Performance plan

A measured, ordered list of performance work for svboard, written so that each task can be
picked up and finished by itself. Every task says **why** (the measurement that found it),
**where** (files and functions), **how** (steps), **what can go wrong**, and **how to prove
it is done**. Do the phases in order; inside a phase the tasks are independent unless a task
says otherwise.

All numbers below were taken on the development machine (32 cores, Ubuntu 24.04, release
build, no LTO) on the revision this plan was written against (`b90c0fe`). Re-measure before
you start: the baseline you compare against has to be your own.

---

## 0. Ground rules (read before touching anything)

1. **Behaviour must not change.** svboard is checked differentially against Icarus. Every
   task in this plan is a pure speed change. After each task run, at minimum:
   ```sh
   cargo test
   cargo run --release -- --check examples/examples.f
   make gap-check        # if iverilog is installed — the claims must not move
   make parity           # if iverilog is installed — failure *set* must equal the baseline
   make capstone         # if iverilog is installed — engine tasks (phases 1–3) only
   cargo clippy --all-targets
   ```
   Record the parity failure set **before** you start (`make parity 2>&1 | tee /tmp/parity-before.txt`)
   and compare after. AGENTS.md lists the accepted known failures.
2. **Never change evaluation order.** The settle loop visits assigns, then port connections,
   then level-sensitive processes, scope by scope, in index order. Races and oscillation
   reports depend on that order. Any "only run what is dirty" change must still visit the
   dirty items **in the same order** the full scan would.
3. **Parallel work must be deterministic.** Anything computed on several threads is reduced
   in the original sequential order, with the original tie-break rules. A board laid out on 8
   cores must be bit-identical to the one laid out on 1. Tests compare geometry.
4. **No new dependency without the notices step.** A new crate means `make notices` and a
   passing `make notices-check` in the same commit (AGENTS.md, "Releases"). Prefer
   `std::thread::scope` over `rayon`; prefer a 20-line in-tree hasher over `rustc-hash`.
   The one dependency this plan recommends (`smallvec`, task 3.2) is MIT/Apache.
5. **Keep `panic = "unwind"`.** `main.rs` and `gap.rs` use `catch_unwind` to survive a
   failing elaboration; `panic = "abort"` would turn that into a crash.
6. **GUI logic goes in pure functions** with a unit test in the nearest `mod tests`
   (AGENTS.md, "Conventions"). Per-frame caches get a test that proves they invalidate.
7. Put a line under `[Unreleased]` in `CHANGELOG.md` for each user-visible speed-up, saying
   what got faster and by how much on which design.

---

## 1. How to measure (do this first — task 0.x)

### Task 0.1 — a benchmark that actually exercises a CPU

**Why.** `svboard --sim tests/capstone/cpu_top.f --top picorv32_ez_top` leaves `rst`
undriven, so the core never leaves reset and the numbers flatter the engine (17 k cycles/s
idle vs 6.6 k cycles/s running). A benchmark has to run real instructions.

**How.**
1. Create `tests/bench/picorv32_bench.v` (svboard's own file):
   ```verilog
   // Drives the capstone harness out of reset so --sim measures a running core.
   module bench_top (input clk);
       reg [7:0] cnt = 0;
       always @(posedge clk) if (cnt != 8'hff) cnt <= cnt + 1;
       wire rst = cnt < 8'd8;
       wire o_store, o_trace_stb, o_done, o_trap;
       wire [31:0] o_waddr, o_wdata, o_trace;
       wire [3:0] o_wstrb;
       picorv32_ez_top dut (
           .clk(clk), .rst(rst), .irq_i(32'h0),
           .o_store(o_store), .o_waddr(o_waddr), .o_wdata(o_wdata), .o_wstrb(o_wstrb),
           .o_trace(o_trace), .o_trace_stb(o_trace_stb), .o_done(o_done), .o_trap(o_trap)
       );
   endmodule
   ```
2. Create `tests/bench/picorv32_bench.f` listing
   `../capstone/picorv32/picorv32.v`, `../capstone/harness/cpu_top.v`, `picorv32_bench.v`
   (a `.f` expands against its own directory).
3. Check it runs instructions:
   `svboard --sim tests/bench/picorv32_bench.f --top bench_top --cycles 3000 --probe dut.core.reg_pc --probe-every 500`
   must show `reg_pc` advancing. It also must not print a `cannot include` warning for
   `cpu_firmware.svh`. If it does, run from `tests/capstone/` (that is how the measurement
   below was taken) and record that in the script.
4. Add `tools/bench.sh` and a `make bench` target that runs, and prints one line each:
   - `SVBOARD_PROF=1 svboard --sim tests/bench/picorv32_bench.f --top bench_top --cycles 20000`
     (keep the `--sim:` and `--sim prof` lines)
   - `svboard --stats examples/cntclk.v --cycles 200000` (the `simulate` line: a tiny design,
     so this measures per-cycle overhead)
   - `/usr/bin/time -f '%es %MKB' svboard --export /tmp/b.svg tests/capstone/cpu_top.f`
   - `/usr/bin/time -f '%es %MKB' svboard --check tests/capstone/cpu_top.f`
5. Do **not** add `make bench` to `make ci` (CI minutes are billed; see AGENTS.md).

**Baseline on the reference machine:**

| benchmark | result |
|---|---|
| PicoRV32 running (`bench_top`) | **6,600 cycles/s**, 153 µs/cycle; `ffexec`=77 µs, `assigns`=26, `combs`=23, `conns`=11 µs/cycle; 7.5 settle passes/cycle |
| PicoRV32 idle (`picorv32_ez_top`, no reset) | 17,000 cycles/s, 58 µs/cycle |
| `examples/cntclk.v` (8 signals) | 294,000 cycles/s — 3.4 µs for an 8-signal counter is pure interpreter overhead |
| `--export` of `cpu_top.f` | 0.84 s |
| `--check` of `cpu_top.f` | 0.34 s |

### Task 0.2 — how to profile

`perf` is not usable for an unprivileged user here (`/proc/sys/kernel/perf_event_paranoid`
is 4). Use callgrind on a release build with line tables, in a separate target dir so the
normal build is not invalidated:

```sh
CARGO_PROFILE_RELEASE_DEBUG=line-tables-only cargo build --release --target-dir /tmp/svb-prof
cd tests/capstone   # or wherever the bench runs from
valgrind --tool=callgrind --callgrind-out-file=/tmp/cg.out \
  /tmp/svb-prof/release/svboard --sim ../bench/picorv32_bench.f --top bench_top --cycles 1500
callgrind_annotate --inclusive=yes /tmp/cg.out | head -80   # where the time goes, by caller
callgrind_annotate /tmp/cg.out | head -60                   # self cost
```

1,500 cycles take ~15 s under callgrind. Add a `[profile.profiling]` (task 6.1) so this is
`cargo build --profile profiling` instead of an environment variable.

### What the profile of the running CPU says (inclusive instruction share)

| where | share | why it is there |
|---|---|---|
| `eval_typed` (all) | 95 % | tree-walking interpreter |
| `eval_bin` | 45 % | **re-evaluates operands** (task 2.3) |
| `settle_combinational` | 44 % | scans every driver each pass; snapshot compares (tasks 1.7, 3.1) |
| `try_resolve` | 26 % | resolves names by string on every read and write (task 2.2) |
| `lookup_param` | 18 % | walks the scope chain hashing the name **before** looking for the signal |
| SipHash (`hash_one` + `write`) | 17 % | string-keyed `HashMap`s on the hot path |
| `has_suspending_delay` | 13 % (30 % idle) | **walks the whole process body every time it fires** (task 1.1) |
| malloc + free | ~25 % | `Val { bits: Vec<Bit> }` for every intermediate value |
| `parse_num` | 7 % | **re-parses every literal's text on every evaluation** (task 2.1) |
| slice compare in settle | 9 % | due-checks compare full bit vectors (task 1.7) |
| `apply_const_ports` | 4 % | **called once per scope inside the per-pass loop** (task 1.2) |
| `getenv` | 1.4 % | `SVBOARD_SETTLE_DEBUG` read twice per settle pass (task 1.3) |

And for `--export cpu_top.f` (≈ the same work a GUI frame does when the schematic is on screen):

| where | share | why |
|---|---|---|
| `gates::draw` → `place_labels` → `Buckets::near` | 42 % | spatial hash with `HashMap<(i32,i32),Vec>` and a new `Vec` per query (task 4.4) |
| `gates::layout` → `place_net` | 28 % | several fold plans placed one after another (task 5.1); sort comparator recomputes keys (task 5.2) |
| `gates::live_value` → `fmt_compact`/`fmt_hex` | 9 % | `format!` per nibble (task 5.5) |

---

## Phase 1 — engine quick wins (small, local, low risk)

Each is a few lines. Do them one per commit and re-run `make bench` after each.

### Task 1.1 — stop re-walking process bodies every time they fire

**Where.** `src/sim.rs`, `settle_with_updates_inner`:
```rust
if self.scopes[s].timescale.is_some() && Self::has_suspending_delay(&body) {
```
`has_suspending_delay` recursively walks the whole statement tree. PicoRV32's main
`always @(posedge clk)` is hundreds of statements and fires every cycle.

**How.**
1. Add `ff_suspends: Vec<Vec<bool>>` to `Sim` next to `ff_bodies`; initialise it empty in
   `Sim::new`.
2. In `ff_table`, while building `per_bodies`, push
   `scope.timescale.is_some() && Self::has_suspending_delay(&a.body)` into a parallel
   `per_suspends`, and store it beside `self.ff_bodies`.
3. Replace the condition above with `self.ff_suspends[s][i]`.
4. `ff_table`'s `up_to_date` check already decides when to rebuild; the new table is rebuilt
   at the same time, so it cannot go stale.

**Verify.** `cargo test sim::`; bench. **Expected:** −12 % instructions on the running CPU,
−30 % idle.

### Task 1.2 — `apply_const_ports` once per pass, from a precomputed list

**Where.** `settle_combinational`, the port-connection loop:
```rust
for s in 0..nsc {
    self.apply_const_ports();        // <- runs for every scope, every pass
```
`apply_const_ports` itself walks **every connection of every scope**, so this is
O(scopes × connections) per pass whenever any instance ties a port to a constant (the
bench does: `.irq_i(32'h0)`).

**How.**
1. Move the call above the `for s in 0..nsc` loop (once per pass). Nothing in the
   connection loop writes a `const` port's `child_sig` (those ports have no other
   connection), so this is equivalent. Prove it: add a debug assertion in a test build that
   re-checks the const ports after the loop and finds nothing to rewrite.
2. Make `apply_const_ports` cheap: at the end of `build` (where `has_const_ports` is set),
   collect `const_ports: Vec<(usize /*child_sig*/, Val /*already resized to the sig width*/)>`.
   Then the function is: for each entry, compare stored bits with the wanted bits and
   `write_loc` only on a difference — no scope walk, no `cval.clone()`.

**Verify.** `cargo test`; the test `explicitly_unconnected_named_ports_are_not_auto_linked`
and any test with a tie-off (`rg "4'hC|const" src/sim.rs` in the tests) must still pass.
**Expected:** −4 %.

### Task 1.3 — read debug environment variables once

**Where.** `settle_combinational` calls `std::env::var_os("SVBOARD_SETTLE_DEBUG")` twice
per pass. `getenv` takes a lock and scans the environment (1.4 % of the run).

**How.** Add `settle_debug: bool` to `Sim`, set it in `Sim::new` from the variable, use the
field. Do the same for `SVBOARD_MAX_SETTLE_PASSES` (already in a `OnceLock`, fine) and
grep `rg -n "env::var" src/sim.rs` for any other per-call read.

### Task 1.4 — profiling timers only when profiling

`settle_combinational` and `settle_with_updates_inner` call `Instant::now()` 6–8 times per
pass even when `self.prof` is false. Change each to
`let t = self.prof.then(std::time::Instant::now);` and
`if let Some(t) = t { self.prof_x_ns += t.elapsed().as_nanos() as u64; }`.

### Task 1.5 — the edge snapshot without allocation or re-parsing

**Where.** `event_snapshot` builds a fresh `Vec<Vec<Vec<Bit>>>` every loop iteration (4 per
cycle), and for an event whose location could not be resolved it **re-tokenizes and
re-parses the event text every time** (`crate::parser::Parser::new(crate::lexer::tokenize(name)…)`).

**How.**
1. Add `expr: Option<Expr>` to `FFEvent`. In `ff_table`, when `loc` is `None` and the kind
   is not `Other`, parse the name once (the same code as now) and store the `Expr`.
2. `event_snapshot` uses `ev.expr` instead of parsing.
3. Flatten the levels: store `event_levels: Vec<Bit>` plus `ff_event_base: Vec<Vec<usize>>`
   (index of process `(s,i)`'s first event). Keep two buffers (`event_levels`, a scratch
   one), fill the scratch, compare, then `std::mem::swap`. Zero allocations per iteration.
4. The `active` list clones an `Rc` per fired body — fine. But
   `self.suspended_processes.iter().any(...)` runs for every fired process; guard it with
   `!self.suspended_processes.is_empty() &&`.

**Pitfall.** `event_levels.len() != self.scopes.len()` is used as "not initialised yet"
(and `reset` clears it). Keep an explicit `event_levels_ready: bool` instead when you
flatten, and clear it in `reset`.

### Task 1.6 — small correctness-of-reporting fix found on the way

`--stats` prints `two-state engine` (in `stats.rs`); the engine is four-state. Fix the
string. Not a speed change, but the stats line is what people quote when they compare speed.

### Task 1.7 — due-checks by version stamp instead of bit snapshots

**Why.** `assign_is_due` / `conn_is_due` / `comb_is_due` compare every watched signal's
**whole bit vector** against a stored copy, and `*_note_ran` **clones** every watched
signal's bits after each run. That is the 9 % slice-compare plus a large share of malloc.

**Where.** `src/sim.rs`: `Scope::{assign_seen, conn_seen, comb_seen}`,
`assign_is_due`, `assign_note_ran`, `conn_is_due`, `conn_note_ran`, `comb_is_due`,
`comb_note_ran`, `store_bit`, `reset`, `declare_sig`.

**How.**
1. Add `sig_ver: Vec<u64>` to `Sim`, one per signal, grown in `new_sig` (initialise to 0).
2. In `store_bit`, after `self.change_seq = self.change_seq.wrapping_add(1);` set
   `self.sig_ver[sig] = self.change_seq;`.
3. Replace each `*_seen: Vec<Option<Vec<Vec<Bit>>>>` with `*_ran_at: Vec<Option<u64>>`.
4. `*_note_ran(sid, idx)` becomes `*_ran_at[idx] = Some(self.change_seq)` — keep the call
   **where it is now** (before the body runs for combs; after for assigns/conns), so a
   process that writes something it reads is still due on the next pass.
5. `*_is_due(sid, idx)` becomes: `None` read set ⇒ true; `None` ran_at ⇒ true; otherwise
   `sens.iter().any(|&s| self.sig_ver[self.net_root(s)] > ran_at)`.
6. `reset()` writes `sig.bits` directly (bypassing `store_bit`) — after the fill, bump
   `change_seq` once and set **every** `sig_ver` to it. It already sets all `*_seen` to
   `None`; set the `*_ran_at` vectors to `None` the same way.
7. `declare_sig` (elaboration) also writes bits directly; elaboration is followed by `reset`,
   so no extra work, but add a comment-free assertion in a test that a fresh `Sim` after
   `reset()` runs every comb once.
8. Search for any other direct write of signal storage:
   `rg -n "\.bits\s*=[^=]|for b in &mut .*bits" src/sim.rs src/state.rs src/main.rs`.
   At the time of writing only `declare_sig` and `reset` do; anything new must go through
   `store_bit` or bump versions itself.

**Semantics.** The snapshot test is "the bits differ from the last run"; the version test is
"a bit was written to a different value since the last run". The second is a superset (a
signal that flips and flips back reruns its readers once more), so it can only run *more*,
never skip a needed run. It is still exact on a settled network because a settled network
writes nothing.

**Verify.** `cargo test sim::` — especially
`a_settled_network_recomputes_only_after_a_bit_really_moves`,
`a_level_sensitive_chain_runs_once_per_cycle_rather_than_once_per_settle_pass`,
`a_level_sensitive_process_runs_for_what_it_reads_and_not_for_what_it_does_not`. If one of
those counts runs and now sees one more run caused by flip-and-flip-back, **look at why**
before touching the test; do not loosen a test to pass. **Expected:** −10–15 %.

**Phase 1 target:** PicoRV32 running ≥ 10 k cycles/s (from 6.6 k).

---

## Phase 2 — stop interpreting text at run time

The interpreter evaluates the parse tree as written: every `Id` is a string looked up
through three scope chains, every literal is a string parsed again, every operator is a
`&'static str` compared against a list. The fix is a **lowering pass**: at the end of
elaboration, make a runtime copy of each process body / assignment in which literals are
already values and names are already signal ids. The parse tree used by the board, the
schematic (`gates.rs`) and the read-set walks is **not** modified.

### Task 2.0 — runtime copies of the bodies

**Where.** `Scope::{assigns, combs}` and `Sim::ff_bodies`.

**How.**
1. `ff_bodies` is already a separate `Rc<Stmt>` copy — good, it can be lowered freely.
2. Add `Scope::assigns_rt: Vec<(Expr, Expr)>` and `Scope::comb_bodies_rt: Vec<Rc<Stmt>>`,
   filled at the end of `build` (after `build_comb_reads`, `build_assign_reads`,
   `build_conn_reads`, which must keep reading the original trees).
3. Switch `settle_combinational` to iterate `assigns_rt` / `comb_bodies_rt` (and keep the
   existing `std::mem::take` dance, or index through an `Rc` so no take is needed).
4. Change nothing else yet. Tests and bench must be identical (this is a pure refactor).

**Why separate copies.** `gates.rs` draws constants from `Expr::Num` text; delay evaluation
(`eval_delay_expr`, `delay_femtoseconds`, `is_zero_delay`, `has_suspending_delay`) reads
`Expr::Num` *text* to understand `1.5`, `10ns` and `#0`. Lowering the shared tree would
break all of those.

### Task 2.1 — literals parsed once

**Why.** `parse_num` builds a new `String` (stripping `_`) and re-parses digits on every
evaluation of every literal — 7 %, plus allocation. `case` labels are literals evaluated
for every arm on every execution.

**How.**
1. Add `Expr::Lit(Box<crate::sim::Val>)` to `ast::Expr` (`Val` is `Clone + Debug`; a module
   cycle between `ast` and `sim` is fine in one crate).
2. Fix every `match` on `Expr` the compiler now flags. In `gates.rs`, `layout.rs`, `index.rs`
   etc. the new variant never appears (they read the original trees); give it the arm the
   compiler asks for (`Expr::Lit(_) => …` treat like a constant / `unreachable!` is **not**
   acceptable — use the behaviour of `Expr::Num`).
3. Write `fn lower_expr(&self, e: &Expr, sid: usize, locals: &BTreeSet<String>) -> Expr` and
   `fn lower_stmt(...) -> Stmt` in `sim.rs`, applied to the runtime copies from task 2.0:
   - `Expr::Num(s)` → `Expr::Lit(Box::new(self.parse_num(s)))`.
   - `Expr::SizedNum(w, s)` → `Lit` of exactly what `eval_typed` returns for it today
     (`parse_num(s)` then `.resize(*w, v.signed)`).
   - Recurse into all children **except**: the delay expression of `Stmt::Delay` and of
     `Stmt::DelayedAssign` (leave the original subtree), and the arguments of any
     `Expr::Call` / `Stmt::Call` whose name starts with `$` (system functions may inspect
     shapes, e.g. `$bits`, `$realtime`). Being conservative here costs little.
4. In `eval_typed`: `Expr::Lit(v) => Ok((**v).clone())`.
5. Anything in `sim.rs` that pattern-matches `Expr::Num` on a runtime body
   (`expr_is_static`, `has_suspending_delay`'s `Stmt::Delay(Expr::Num(t), _) if t == "0"`,
   `is_zero_delay`) — check each: the delay ones see original subtrees (step 3), the
   others need a `Lit` arm.

**Verify.** Add a test that builds a small design, lowers it, and checks that evaluating
each literal through `Lit` equals evaluating the original `Num` (loop over a list of
literal spellings: `'0`, `'1`, `'x`, `4'bz`, `16'shFF`, `3'h 7`, `32'd1_000`, `1'b?`).
Then the full suite. **Expected:** −7 % plus fewer allocations.

### Task 2.2 — names resolved once

**Why.** Reading `x` does `lookup_param` (env locals → params up the scope chain →
package constants), then `enum_const` (consts up the chain → package constants), then
`find_sig` (signals up the chain): up to three SipHash lookups per scope level, before a
single bit is read. That is most of `try_resolve` (26 %), `lookup_param` (18 %) and SipHash
(17 %).

**How.**
1. Add `Expr::Sig(usize)` — a resolved whole-signal reference.
2. In `lower_expr`, for `Expr::Id(n)` in scope `sid`:
   - if `locals.contains(n)` → leave it (it is a loop variable / block local and lives in
     `env.locals`, which shadows everything);
   - else if `lookup_param(env_of(sid), n)` or `enum_const(...)` is `Some(v)` → replace
     with `Expr::Lit(Box::new(Val::from_i128(v, 32)))` — exactly what `eval_typed` returns
     for a parameter today;
   - else if `find_sig(env_of(sid), n)` is `Some(id)` → `Expr::Sig(id)`;
   - else leave it.
   `locals` is `block_locals(body)` (it already exists and collects `for` variables and
   `Decl`s). For function bodies do nothing — they are not lowered.
3. Do **not** lower an `Id` that is the root of a `.`-chain (`Expr::Field(base, _)` where
   `base` is an `Id`): `dotted_chain` / `hier_path` need the name to tell a struct field
   from a walk into a child instance. Lowering *inside* `Index`, `Range`, `Part` bases and
   indices is fine because `try_resolve` recurses through them.
4. `eval_typed`: `Expr::Sig(id) => Ok(self.read_loc(&Loc { sig: id, path: vec![], lo: 0, w: self.sigs[id].w }))`
   — identical to the `Id` path once it found the signal.
   `try_resolve`: `Expr::Sig(id) => Some(Loc { sig: id, path: vec![], lo: 0, w: self.sigs[id].w })`.
5. `exec`'s local-write check `if let Expr::Id(n) = l` stays correct: a lowered target is
   never a local (step 2's first rule).
6. Add a fast hasher for what still hashes strings at run time (`Env::locals`,
   `Scope::{signals, params, consts}`): an in-tree FxHasher
   (`type FastMap<K, V> = HashMap<K, V, BuildHasherDefault<FxHasher>>`, ~20 lines in a new
   `src/fasthash.rs`). Do it as a separate commit; it is a type change only.

**Pitfall.** Parameters can differ per instance — lowering is per scope, and each scope gets
its own copy of the body (the `assigns`/`combs`/`ffs` vectors are already per scope), so a
per-scope constant is correct.

**Verify.** Full suite + `make parity` + `make capstone`. **Expected:** −25–35 %.

### Task 2.3 — evaluate each operand once (the double evaluation in `eval_bin`)

**Why.** `eval_bin` evaluates both operands, works out the operation's width and
signedness, and then **evaluates an operand a second time** if its width or signedness
differs (`let x = if signed != x0.signed || x0.width() != osize { self.eval_typed(a, …) }`).
Nested expressions do this at every level, so a chain of `k` operators can cost up to `2^k`
evaluations of its leaves. PicoRV32's decoders are exactly that shape.

**How (safe version — no static type system needed).**
1. Write `fn context_free(e: &Expr) -> bool`: true when the operand's value does not depend
   on the context passed to it, so re-evaluating it with `(Some(osize), Some(signed))` would
   return the same bits that `resize` gives. Candidates: `Lit`, `Num`, `SizedNum`, `Sig`,
   `Id`, `Scoped`, `Field`, `Index`, `Range`, `Part`, `Concat`, `Repeat`, `Str`, and `Bin`
   with a comparison/logical operator (self-determined, 1-bit result).
   **Not** candidates: arithmetic/bitwise/shift `Bin`, `Unary`, `Ternary`, `Cast`, `Call`.
2. **Before** relying on the list, read `eval_typed` from top to bottom and confirm, for each
   candidate, that it ignores `ctx` and `sty` (no width or signed adjustment of its result).
   Remove from the list any variant that does not. The comments in `eval_typed` around
   casts and unary operators say several are context-dependent on purpose.
3. In `eval_bin`, when the re-evaluation condition is true and `context_free(a)`, skip
   the re-evaluation and use `x0`; the existing `x.resize(w, xext).with_signed(xext)` after
   it does the extension. Same for `b`.
4. **Differential test.** Keep the old behaviour reachable in tests: add
   `#[cfg(test)] fn eval_reference(...)` = the current code path (call the re-evaluation
   unconditionally). Write a test that generates a few thousand random expressions over
   `+ - * & | ^ << >> >>> == < ?: $signed $unsigned ~ -` with random widths 1–70, signed
   and unsigned operands and `x`/`z` digits (seeded, deterministic RNG written inline — no
   new dependency), evaluates each both ways in 1/4/8/32/64-bit assignment contexts, and
   asserts identical `Val` (bits **and** `signed`).
5. Then `make parity`, `make gap-check`, `make capstone`.

**Expected:** large on deep expressions; measure. If the differential test finds any
mismatch, remove that variant from `context_free` — never adjust the reference.

### Task 2.4 — operators as enums

`Expr::Bin(&'static str, …)` and `Expr::Unary(&'static str, …)` are matched with string
comparisons (`op == "&&"`, `matches!(op, "==" | "!=" | …)`) for every evaluation. In the
lowered copy, store `BinOp`/`UnOp` enums: add `Expr::BinOp(BinOp, Box<Expr>, Box<Expr>)`
produced only by `lower_expr`, and have `eval_bin` take a `BinOp`. Keep the string forms for
the parse tree (everything else reads them). Small win (≈3–5 %); do it after 2.3 so the two
refactors of `eval_bin` do not overlap.

**Phase 2 target:** PicoRV32 running ≥ 25 k cycles/s; `cntclk` ≥ 1 M cycles/s.

---

## Phase 3 — scheduling and values

### Task 3.1 — visit only what is due (fan-out sets)

**Why.** Every settle pass visits **every** assignment, connection and process of **every**
scope just to ask whether it is due (`considered` = 1.5 M for 20 k cycles on the bench, of
which a tiny fraction run). On large designs this scan is the floor of the cost per pass.

**Depends on** task 1.7 (version stamps).

**How.**
1. At the end of `build`, build `readers: Vec<Vec<Item>>` indexed by signal root, where
   `Item` is a compact `(kind: u8 /*0 assign, 1 conn, 2 comb*/, scope: u32, idx: u32)`,
   from `assign_sens`, `conn_sens` and `comb_sens`. Items whose read set is `None`
   (unknown) go in a separate `always: Vec<Item>` list; they are visited every pass, as now.
2. Keep one **bitset per kind** (`Vec<u64>`) over a global item numbering that follows the
   current visiting order: assigns of scope 0, scope 1, …; then conns; then combs.
   Precompute `first_index[kind][scope]`.
3. In `store_bit`, when a bit changes, mark every reader of `net_root(sig)` in the bitsets.
   (Use the root: reads are routed through `net_root`.)
4. In `settle_combinational`, replace the three full loops with "iterate the set bits of
   the kind's bitset **in increasing index order**, clearing each as it is visited, then the
   `always` items in their original order merged by index". Bits set during the pass at a
   higher index are picked up in the same pass, bits at a lower index in the next pass —
   exactly the behaviour of the full scan.
5. Keep the version check (`*_is_due`) inside the loop as a second filter; the bitset only
   narrows what is looked at.
6. `reset()` sets every bit (everything is due after a wipe).

**Pitfall.** The global item number must follow the exact visiting order of today's loops,
or results differ on designs with races. Write a test that runs a design with an
intentional race (two `always @*` blocks writing the same `reg`) and compares the final
value with the full-scan version.

**Expected:** per-pass cost proportional to activity instead of design size. Small on the
bench (3 scopes), large on hierarchical designs with many instances.

### Task 3.2 — values without heap allocation

**Why.** `Val { bits: Vec<Bit> }` — every literal, every intermediate result, every
`resize`, every `read_loc` allocates. malloc/free is ~25 % of the run.

**How (incremental).**
1. Add `smallvec = { version = "1", features = ["union", "const_generics"] }` and run
   `make notices` (rule 4).
2. `pub type Bits = smallvec::SmallVec<[Bit; 64]>;` in `sim.rs`, and `Val { bits: Bits }`.
   Values up to 64 bits (nearly all of them) then live inline.
3. Fix compile errors mechanically: `vec![b; n]` → `smallvec![b; n]` or
   `Bits::from_elem(b, n)`, `.to_vec()` → `Bits::from_slice(..)`, `Vec<Bit>` parameters →
   `&[Bit]` where possible. `Sig::bits` stays `Vec<Bit>` (storage, allocated once).
   Users outside `sim.rs` (waves, state, gates, capstone, parity_harness) mostly read
   `v.bits` as a slice and keep compiling.
4. In `read_loc`, build the result with one `Bits::from_slice(&sig.bits[base..base + w])`
   on the in-range fast path instead of `vec![X; w]` plus a per-bit loop.
5. In `write_loc`, avoid `v.resize(...)` (which clones) when `v.width() == l.w`.

**Expected:** −15–20 %.

### Task 3.3 — (optional, large) a packed four-state value

Two `u64` planes per 64 bits (value, unknown), with word-wide `and/or/xor/add/compare`, is
how fast four-state simulators work and would be 10× on the operator code. It touches every
operator in `eval_bin`/`eval_typed`, `logic4.rs`, and the 113 `.bits` uses in `sim.rs`.
Only start it after phases 1–3 are merged and the differential test of task 2.3 exists —
that test is what makes this rewrite safe. Note also that `eval_bin` does arithmetic through
`as_u64` / `as_i128`, which truncates operands wider than 64/128 bits; a word-wise rewrite
should fix that, and the gap scoreboard (`make gap`) must be updated in the same commit if a
claim moves (AGENTS.md, the ratchet rule).

**Phase 3 target:** PicoRV32 running ≥ 40 k cycles/s.

---

## Phase 4 — the window stays responsive

### Task 4.1 — run at the requested clock rate, within a frame budget (and a bug)

**Why.** `App::tick_simulation` and `SimSlot::tick` (`src/main.rs`) step at most **50 half
steps per frame**: 25 cycles × 60 fps = **1,500 cycles/s, whatever the rate box says**. The
counter design can do 294 k/s. Worse, `self.acc` is never clamped: while the engine is
behind, `acc` grows without bound, so after lowering the rate the design keeps bursting 50
steps a frame for a long time. And `run_to_tick` does **20,000 half steps per frame**
regardless of cost: on PicoRV32 that is ~1.5 s per frame, i.e. the window freezes.

**How.**
1. Write a pure function in `main.rs` (or a small new module):
   ```rust
   /// How many half steps to take now. `acc` is seconds of simulated-clock debt.
   fn steps_due(acc: &mut f64, half: f64, spent: Duration, budget: Duration, max_lag: f64) -> bool
   ```
   used in a loop: keep stepping while `acc >= half` and the wall time spent this frame is
   under `budget` (start with 8 ms, i.e. half a 60 Hz frame). Clamp `acc` to
   `max_lag` (e.g. `0.25` s worth of debt) so a stalled engine does not bank work.
2. Use it in `tick_simulation`, `SimSlot::tick` and `run_to_tick` (which has no rate: it
   steps toward the target time until the budget is spent).
3. When the engine cannot keep up, say so: show "running at N kHz of M" in the status
   bar when the achieved rate is below the requested one, instead of silently running slower.
4. Tests: `steps_due` with a fake clock — a fast engine reaches the rate, a slow one stops at
   the budget, and the debt stays bounded.

### Task 4.2 — one live value per schematic node per change, not per draw call

**Why.** On every frame, for every visible schematic, `gates::draw` calls the `live`
closure — `gates::live_value`, which looks the node's signal up **by name**
(`sc.signals.get(name)`), reads it or **evaluates an expression**, and formats it with
`fmt_compact` (several `format!`s) — once per wire, once per node, and again for labels.
`detect_ff_changes` does it again after **every half step** for every D flip-flop and
compares strings.

**How.**
1. Expose `pub fn generation(&self) -> u64` on `Sim` returning `change_seq` (bump
   `change_seq` in `reset()` too, task 1.7 already does).
2. Add to `App` (and `SimSlot`) a `LiveCache { gen: u64, lay_id: u64, vals: HashMap<(usize /*scope*/, usize /*node*/), Option<gates::Live>> }`
   filled lazily: on lookup, if `gen`/`lay_id` changed, clear; then compute-and-store.
3. Pass `&|i| cache.get_or_compute(sim, sid, i)` to `gates::draw`. Because `draw` takes
   `&dyn Fn`, the cache needs interior mutability (`RefCell`) or pre-fill the scope's
   values before calling `draw` (simplest: `let vals: Vec<Option<Live>> = net.nodes.iter().map(..).collect()` once per visible net per generation, then `&|i| vals[i].clone()`).
4. Resolve each node's signal id once when the gate net is built (store `sig_id:
   Option<usize>` in `gates::Node` next to `sig: Option<String>`), so `live_value` stops
   hashing names.
5. `detect_ff_changes`: compare the raw `Val.bits` of the DFF's signal against the last
   seen bits (store `Vec<Bit>` or a hash), not the formatted text; return immediately when
   the layout has no `Kind::Dff` nodes (precompute a list of `(sid, node)` DFFs once per
   layout).
6. Test: build a design, fill the cache, step the clock, assert the cache reports the new
   value (it must invalidate on `generation()`).

### Task 4.3 — label placement once per shape, not once per frame

**Why.** `gates::draw` calls `place_labels` every frame. That scores every candidate place
of every label against nearby wires, symbols and earlier labels — the 42 % of `--export`.
The result depends only on the net geometry and on each label's **width**, which is
`text_w(s) = chars × 4.6 + 6` — i.e. only on the number of characters.

**How.**
1. Split `place_labels` into `place_label_slots(net, want: &[(node, chars, is_value)]) ->
   Vec<(x, y, w, h)>` (geometry only) and the cheap step that attaches texts.
2. Cache per `(scope, layout id)` keyed by a hash of `want` (`node`, `chars`, `is_value`
   triples). While a value keeps its digit count, nothing is recomputed. Put the cache next
   to the live cache (task 4.2); `gates::draw` takes the placed labels as a parameter.
3. Keep `--export` and `stats.rs` working through the same API (they call it once).
4. Test: placing twice with the same lengths returns identical geometry; changing one
   length re-places.

### Task 4.4 — spatial buckets without allocation

**Where.** `gates.rs`, `struct Buckets`: `cells: HashMap<(i32, i32), Vec<u32>>` (SipHash per
cell) and `near()` returns a **new `Vec`** per query.

**How.**
1. The sheet size is known (`net.w`, `net.h`): use a dense grid,
   `cols = ceil(w/step)+1`, `rows = …`, `cells: Vec<Vec<u32>>` indexed `cy * cols + cx`,
   clamping indices into range.
2. Replace `near(&mut self, q) -> Vec<Rect>` with
   `for_near(&mut self, q, mut f: impl FnMut(Rect))` or `near_into(&mut self, q, out: &mut Vec<Rect>)`
   with a caller-owned buffer that is cleared per query.
3. Keep the `seen`/`stamp` dedup exactly as is (it defines "each item at most once").
4. Verify with the existing label tests in `gates.rs` (`rg -n "place_labels" src/gates.rs`
   in `mod tests`) — positions must be identical.

### Task 4.5 — port pills: only what is on screen

`App::port_pills` reads, formats and lays out a galley for **every port of the whole
board** each frame (`for (i, p) in self.lay.ports.iter().enumerate()`), before placement
(which is cached). Skip ports whose pin is outside the visible world rect (grown by the
widest pill), and cache the formatted `rows` per port keyed by `sim.generation()`. Keep the
hit-testing contract: a pill that is not drawn is not clickable, which is already true for
off-screen geometry.

### Task 4.6 — the source editor does not rebuild everything per frame

**Where.** `editor::show` and `draw_leaf` (`main.rs` ~8400) run every frame for every
visible pane; while a design runs, that is 60 times a second.
- `editor::highlight` re-tokenizes the **whole buffer** and builds a new `LayoutJob`
  inside the `layouter` closure every frame.
- `fold::project(text, …)` copies the buffer, then `proj.shown.clone()` copies it again.
- `draw_leaf` hashes the whole buffer byte-by-byte (FNV) each frame, and `diags` are cloned.

**How.**
1. Memoize the `LayoutJob` (or the `Arc<Galley>`) in `EditorState`, keyed by
   `(hash of buf, lang, theme id, wrap_w bits, size bits)`; recompute only on a miss. egui's
   own code editor demo does exactly this.
2. Compute the buffer hash once per frame in `draw_leaf` and pass it into `editor::show`
   instead of hashing again.
3. When nothing is folded, `fold::project` is the identity: skip the projection and the
   extra clone (edit a single copy).
4. Pass `diags` by reference (`&[Diag]`) instead of cloning the cached vector.

### Task 4.7 — nothing blocking on the UI thread

Each of these runs synchronously inside a frame today. Move each to a worker thread using
the pattern `search_job` already uses (a channel, a generation number, results from an old
generation dropped, `ctx.request_repaint()` when an answer arrives):

1. `git::baseline` spawns `git show` as a child process **on first open of a file**
   (`draw_leaf`, `main.rs` ~8427). Ask on a worker; show no gutter until it answers.
2. `diag::check` re-parses the whole file on a typing pause (`main.rs` ~8447). On a 95 kB
   file that is a visible hitch. Run it on a worker keyed by `(path, text hash)`.
3. `App::index_project_files` (every 2 s) stats up to 400 files and reads changed ones on
   the UI thread. Run the walk on a worker; apply results to `ProjectIndex` on the UI thread.
4. Loading a design (`load_files`: read + preprocess + parse + elaborate + `build_layout`)
   freezes the window for the duration (0.3–0.8 s on PicoRV32, far more on bigger designs).
   This needs `Sim: Send`: replace `std::rc::Rc` with `std::sync::Arc` in `Sim::ff_bodies`
   (and anything task 2.0 added), check with
   `fn _assert_send() { fn f<T: Send>() {} f::<Sim>(); f::<layout::Layout>(); }`.
   Then build on a worker and swap the result in, keeping the old board until it arrives
   (AGENTS.md: a failed load must leave the old board standing — keep that).

### Task 4.8 — parked designs tick in parallel

`App::ui` ticks every parked `SimSlot` one after another on the UI thread. They are
independent: with task 4.7's `Sim: Send`, run them with
```rust
std::thread::scope(|s| for slot in self.parked.iter_mut().filter(|p| p.running) { s.spawn(move || slot.tick(dt)); });
```
only when two or more are running (thread spawn costs ~20 µs; for one slot call it inline).
Each slot gets its own budget share (task 4.1).

### Task 4.9 — (optional, large) the foreground simulation off the UI thread

After 4.1, the engine still shares a thread with painting. A dedicated simulation thread
needs the UI to stop reading `self.sim` directly while it runs (there are hundreds of
`self.sim.read(...)` calls in `main.rs`). The workable shape: the worker owns the `Sim`
while running and publishes, after each batch, a snapshot of signal storage
(`Vec<Vec<Bit>>` of `sigs[..].bits`, or only the watched/visible signals) plus prints and
warnings; painting reads the snapshot through a small `SigView` trait implemented by both
`Sim` and the snapshot; on pause the `Sim` comes back to the UI thread. Write a design note
before starting; do not start before phases 1–3 are done (a faster engine may make this
unnecessary).

---

## Phase 5 — layout and export

### Task 5.1 — schematic fold plans in parallel

**Where.** `gates::layout`: the unfolded flow plus each plan from `candidate_plans` is
placed with `place_net(cand)` one after another, then the cheapest is kept.

**How.** Compute all `place_net` results with `std::thread::scope` (one thread per plan;
there are only a few), collect them **into a `Vec` in plan order**, then run the existing
selection loop over that `Vec` unchanged — same costs, same tie-break
(`c < best_cost - 1e-3 || (equal && cols < best_cols)`), same winner. Only parallelise when
`nodes.len()` is above a threshold (say 200) so small schematics do not pay thread spawns.

### Task 5.2 — barycenter sort without recomputing keys

In `place_net`, `c.sort_by(|&a, &b| key(a, &rank).total_cmp(&key(b, &rank)))` recomputes
the average of a node's inputs (or consumers) on every comparison. `rank` does not change
during one sort, so precompute `let keys: Vec<(f32, usize)> = c.iter().map(|&i| (key(i, &rank), i)).collect();`,
`keys.sort_by(|a, b| a.0.total_cmp(&b.0))` (stable — same order as now), and write the
indices back. Identical output, O(n log n) instead of O(n log n × fan-in). The same applies
to the six vertical-placement passes if they sort.

### Task 5.3 — gate nets for several scopes at once

`layout::measure` calls `gates::from_scope` per leaf scope while it recurses. Before the
recursion, collect the leaf scopes that need a schematic, build their nets in parallel
(`std::thread::scope`, chunked over `available_parallelism()`), store them in a
`HashMap<usize, Net>` and let `measure` take from it. Needs `Sim: Sync` for shared reads
(true once `Rc` is gone, task 4.7). Deterministic: each net depends only on its scope.

### Task 5.4 — the wire router scores less

`layout::wire_path` scores up to ~230 candidate routes per wire; each `score` walks every
segment against **every** obstacle in the scope (`cuts`, `grazes`), and `channels_x` /
`rails_y` are rebuilt per wire from all obstacles.
1. Branch and bound: compute `cuts` first; if `cuts × 1000` already exceeds the best
   score, skip `grazes` and `shares` for that candidate. The chosen route cannot change
   because every skipped candidate is strictly worse.
2. Sort the obstacles of a scope by `x0` once (`scope_blockers` already sorts) and, for a
   vertical segment at `x`, only test obstacles whose x-range contains `x`
   (binary search on `x0`, stop when `x0 > x`); similar for horizontal segments with a
   y-sorted copy.
3. Profile before and after on a design with many children in one scope (a generate loop of
   64 instances is a good synthetic test); on PicoRV32 routing is not the bottleneck.

### Task 5.5 — value formatting without per-digit allocations

`Val::fmt_hex` does `nibs.iter().rev().map(|n| format!("{:X}", n)).collect()` — one `String`
allocation per hex digit — and `fmt_compact` calls `fmt_auto` then reslices. Write digits
into one `String::with_capacity(w / 4 + 8)` with a lookup table `b"0123456789ABCDEF"`.
Keep the exact output (tests in `sim.rs`, `values.rs` and `waves.rs` pin it).

---

## Phase 6 — build and CI

### Task 6.1 — release profile

Add to `Cargo.toml`:
```toml
[profile.release]
lto = "thin"
codegen-units = 1

[profile.profiling]
inherits = "release"
debug = "line-tables-only"
```
Measure `make bench` before/after and the build time (`time cargo build --release`). Try
`lto = "fat"` too and keep whichever is faster at run time unless it doubles the build time
— CI minutes are billed. Do **not** set `panic = "abort"` (rule 5). Update AGENTS.md's
"Build, run, test" with the profiling recipe.

### Task 6.2 — parity, capstone and gap fixtures in parallel

`parity_harness.rs` (`for f in &fixtures`), `capstone.rs` and `gap.rs` run one fixture
after another; each fixture spawns `iverilog` + `vvp` and runs svboard. They are
independent processes, ideal for parallelism, and the suites are the bulk of the paid CI
run.
1. Run fixtures on a bounded pool: `std::thread::scope` with
   `n = std::env::var("SVBOARD_JOBS").ok().and_then(|s| s.parse().ok()).unwrap_or(available_parallelism())`
   workers pulling indices from an `AtomicUsize`.
2. Each worker returns its fixture's **whole report as a value**; print the reports
   afterwards **in fixture order**, so the output is byte-identical to a sequential run.
3. Use a unique temp directory per fixture (check how each harness names its scratch files
   first — shared scratch paths are the usual reason this breaks).
4. Verify: run each suite with `SVBOARD_JOBS=1` and with the default, `diff` the outputs.

---

## Things that look tempting and are not worth it now

- **Parallelising inside one settle pass.** The interpreter mutates `self` while it
  evaluates, ordering is semantic (rule 2), and the designs svboard targets are small
  enough that per-pass overhead, not parallel width, is the cost. Revisit only after 3.3.
- **Rewriting the lexer.** It uses `Vec<char>` and allocates a `String` per token, but the
  whole front end is ~20 ms on PicoRV32; the UI-side problem (re-parsing on typing) is
  solved by moving it off the UI thread (4.7). Preprocessing a filelist must stay sequential
  anyway — `` `define`` carries across files.
- **Waveform painting.** `waves::paint_trace` already binary-searches the visible window and
  decimates to a per-pixel stride.
- **Pointer-keyed caches** (keying a cache on `&Expr as *const _`). The bodies move (`mem::take`,
  rebuilds); use the lowered copies of phase 2 instead.
- **A faster global allocator** (mimalloc). It would mask, not remove, the allocation
  volume of phase 3.2, and it is a dependency with a notices cost. Re-measure after 3.2.

---

## Order of work and expected results

| phase | tasks | risk | expected on the running PicoRV32 |
|---|---|---|---|
| 0 | 0.1, 0.2 | none | baseline 6.6 k cycles/s |
| 1 | 1.1–1.7 | low | ≥ 10 k cycles/s |
| 2 | 2.0–2.4 | medium (differential tests guard it) | ≥ 25 k cycles/s |
| 3 | 3.1–3.2 (3.3 optional) | medium | ≥ 40 k cycles/s |
| 4 | 4.1–4.8 | low–medium | UI runs at the requested rate (not 1.5 kHz); no frame over ~16 ms while a design runs; no freeze on load/save |
| 5 | 5.1–5.5 | low | `--export cpu_top.f` < 0.3 s |
| 6 | 6.1–6.2 | low | +10–20 % from LTO; CI suites several × faster |

The expected numbers are estimates from the profile shares above, not promises. Measure
after every task, write the measured number in the commit message, and put the final ones
in `CHANGELOG.md` and the README's measured-numbers sections (AGENTS.md: documents state
measured numbers, updated in the same commit).

## Definition of done, for every task

- [ ] `cargo test` passes; no test was weakened to make it pass.
- [ ] `cargo run --release -- --check examples/examples.f` exits 0.
- [ ] `cargo clippy --all-targets` adds no new warnings; `cargo fmt`.
- [ ] Engine tasks: `make gap-check`, `make parity` (same failure set as before),
      `make capstone` — when Icarus is available. If it is not, say so in the commit message.
- [ ] `make bench` before and after, numbers in the commit message.
- [ ] Layout/GUI tasks: board geometry unchanged (existing layout tests), and a look at the
      real window for anything that paints.
- [ ] A new dependency comes with `make notices` and a passing `make notices-check`.
- [ ] `CHANGELOG.md` `[Unreleased]` updated for user-visible speed-ups.
