# Waveform inspector: capability review and enhancement plan

Goal: make svboard's waveform panel good enough that debugging a design **does not
require opening GTKWave**. This document records what the panel does today
(measured, with source references), what GTKWave gives a user that svboard does
not, and a phased plan to close the gaps that matter while declaring the ones
that do not.

## 0. Baseline measured on this tree

```sh
cargo test                                                     # 322 passed, 25 ignored
./target/release/svboard --stats tests/capstone/picorv32.f --cycles 2000
./target/release/svboard --run <probe.py> tests/capstone/cpu_top.f
```

| Measurement | Value |
|---|---|
| `picorv32_axi` model | 3 scopes, 326 signals, 4304 signal bits |
| `picorv32_axi` simulate | 2000 cycles in 638 ms → **3135 cycles/s** |
| `picorv32_axi` peak RSS | 10 120 kB |
| `counter8` simulate | 2000 cycles in 2 ms → 1 000 000 cycles/s |
| Value changes, capstone harness top (`tests/capstone/cpu_top.f`, `picorv32_ez_top`) | 278 addressable signals, 150 cycles, 2190 changes → **14.6 changes/cycle** |
| Capstone fixture run depths (`tests/capstone/README.md`) | `cpu_rv32i` 616 cycles, `cpu_rv32i_ws` 725, `cpu_rv32i_rst` 1017, `cpu_rv32m` 2383, `cpu_rv32i_long` **3194** |
| Waveform history (`const HIST: usize = 1600`, `src/main.rs:44`) | 1600 samples ÷ 2 samples/cycle = **800 clock cycles** |

The two numbers side by side are the whole motivation: every capstone run in
this repository's own test suite is deeper than the panel can remember, and the
longest one keeps only 25 % of its own execution.

---

## 0b. Status (updated as phases land)

`cargo test` is **356 passed, 25 ignored** (33 new waveform tests: 16 in
`src/waves.rs`, 17 driving the panel and the signal browser in `src/main.rs`, plus
1 stats cost test).

| Phase | State | What landed |
|---|---|---|
| 0 — pin behaviour | done, with a deviation | The pins exist, but they were written *with* the new model rather than against `VecDeque<bool>`, because the old behaviour (1600-sample truncation, `as_u64` collapse, X→low) had nothing worth freezing beyond the defects. What *is* pinned is the surrounding contract: add/dedup/status text, park→`take_slot`→`put_slot` keeps history, reset clears it, session restore by name, and the value column answering at the marker. |
| 1 — value-faithful traces | done | `waves::Trace` (event list) replaces `Watch`; the duplicated sampling copies in `App::sample_all` and `SimSlot::sample` collapsed into `waves::record_all`; four-state `x`/`z` drawn and printed honestly; bus bands + value column; per-row base menu (auto/bin/oct/dec/signed/hex/ascii) + invert + copy full name + remove; hierarchical-tail label gutter. |
| 2 — event history, real time, VCD | mostly | Integer-fs time base, decade ruler ticks, change-driven capture, and the visible cap (`MAX_EV = 100_000` per trace, "N older changes dropped" in the header) all landed early, inside Phase 1. `--stats` gained the recording stage, so this phase's cost is now a measured line rather than a claim. **VCD export landed:** `src/vcd.rs` (bijective base-94 idents, `$scope` tree, four-state value tokens, integer time in the design's own unit), `--vcd` headless with `--all`/`--watch` name resolution (qualified, instance-name or bare; ambiguity answered with the spellings that work), and a panel button that exports the capture rather than a re-run. It is pinned *differentially*: the same design dumped by svboard and by Icarus is compared value-for-value. **Still open:** change-stamping at the engine seam (`store_bit` + a drained changed-set), which is what would let the panel see a pulse that a half-cycle sample hides. |
| 3 — navigate time | mostly | Wheel scroll, Ctrl+wheel zoom about the cursor, drag pan, vertical row scroll, row height, fit/follow/now, marker by right-click with snap to the nearest transition, marker toggle, find next/previous edge across all watches, value column at marker-or-right-edge. A **second, quieter time bar** (Shift+right-click) is the point a duration is measured from, and the panel writes `Δ 275.000 ns` between the bars instead of leaving the user to subtract two ruler labels; the header's **go to time** box parses `287ns` / `1.5us` / `30ps` / a bare number-as-ns into the same integer femtoseconds a click stores. Keys are scoped to *pointer over the panel* rather than to egui focus, which is why `Home` is the only bare key taken so far. **Still open:** more than one named marker (the pair is fixed at two), skip-N-edges repeat count, and the panel becoming a real focus target rather than a pointer-over region. |
| 4 — browser, saved views, import | mostly | **VCD import** arrived too: `vcd::read` parses header, scope tree, `$var` widths and the change stream into the panel's own `Trace` rows, `--read-vcd` prints a dump without the GUI, and a file-open button in the panel header loads one. Engine rows are set aside rather than dropped, so `live` returns them with their recorded changes; while a file is displayed, watching and exporting are refused out loud. A reader test reads a file **Icarus** wrote, for the same reason the writer test does. The **signal browser**: scope chooser over every scope in the design (the breadcrumb only reaches ancestors), the existing filter now shared by the list and the bulk actions, double-click a row to watch/unwatch, a wave button that watches everything the filter matches and a trash button that removes them, and watched rows marked in the list. Rows whose newest value is `x`/`z` get a tinted name. Rows also carry their display settings into the session now - base and invert, in row order - so a reopened design looks the way it was left, and a session file that stored only names still loads. Rows can now be **labelled** (a short gutter name; the hierarchical name remains the identity used by hover, copy and export), **coloured** from the schematic's own 14-slot palette with `auto` to give it back, and **ordered** with up/down. Label, colour, base, invert and order all go into the session, so a view is set up once. **Still open:** more than one named view per design, `.gtkw`, named groups that bracket rows, drag-reorder (buttons only for now). |
| 5, 6 | begun | **Value search and mark-all-hits**: the header box matches a value however the row is printed (`0c`, `8'h0c`, `12`, `00001100` all find one row; `x`/`z` find the undefined ones; `0`/`1` are levels and so only mean something to a 1-bit row), the arrows step the marker through the moments a watch *became* it, and **mark** ticks every one of those places along the axis. Fixed on the way: a manual step sampled once per cycle (right after the falling edge), so a stepped design drew a flat clock while the same design run at speed drew edges - it now samples per half cycle like the run loop does. **Still open:** statistics, analog modes, gap compression, derived signals, SVG/PNG of the wave view, SDK helpers. |

Measured after Phase 1 (`--stats` now reports a recording stage; both binaries
run back to back in the same session, so the pair is comparable):

| Measurement | HEAD binary | with this work |
|---|---|---|
| `picorv32_axi` simulate, 2000 cycles | 727–740 ms (2703–2751 cycles/s) | 745–779 ms (2567–2685 cycles/s) |
| `picorv32_axi` peak RSS | 10 628 kB | 10 628 kB |
| Recording, 39 top-scope traces over the run | — | 4039 events (2.0/cycle), newest event at 40.000 µs, 0 dropped |
| `counter8`, 7 traces | — | 4007 events (2.0/cycle), 0 dropped |

The simulate line is the *same* pass in both binaries and differs by run-to-run
noise; recording 39 traces at 2 changes/cycle costs nothing measurable on top of
stepping (777 ms for sim+record vs 784 ms for sim alone). At that activity the
100 000-event cap is ~50 000 cycles of history, against the old panel's 800.

Note that §0's `638 ms` figure and this section's `~740 ms` for the same command
and same HEAD binary differ by machine load, not by code — worth remembering
before treating either as a regression baseline.

## 1. What the inspector is today

| What | Where | Behaviour |
|---|---|---|
| Watch list | `Watch { loc, name, trace: VecDeque<bool> }`, `src/main.rs:47` | one Boolean ring buffer per signal |
| History depth | `HIST = 1600`, `src/main.rs:44` | oldest samples popped from the front |
| Sampling | `App::sample_all` `src/main.rs:1227`, duplicated in `SimSlot::sample` `src/main.rs:272` | one sample per **half clock cycle**, driven from `step_half`/`full_cycle` only. `Sim::advance_to` (`src/sim.rs:3300`) is never sampled and is not reachable from the GUI or Python API (README: "does not expose time advancement"), so delayed and nonblocking activity between cycle boundaries is invisible |
| Value capture | `v.as_u64() != 0` | any non-zero vector → "high"; `Bit::X`/`Bit::Z` → "low" |
| Rendering | `paint_waves`, `src/main.rs:7391`; `PX_PER_SAMPLE = 3.0`, `src/main.rs:7389` | fixed 3 px/sample, newest pinned right, older samples scroll off the left |
| Time axis | `src/main.rs:7422` | "last {vis} samples" caption + a single `▸ <time>` marker at the right edge |
| Rows | `row_h = (h - 14) / n` | every watch crammed into the panel height; no vertical scroll |
| Labels | truncated to 15 chars of the leaf name in a 140 px gutter | full hierarchical name is not shown |
| Interaction | `Sense::hover()` (`src/main.rs:5837`) + `wave_row_controls` `src/main.rs:7543` | the **only** input is the per-row `×` and a `clear` button |
| Adding signals | inspector `+ Add to waveforms` `src/main.rs:4071`; board port `⌁` `src/main.rs:4740`; Board panel; Python `.watch()` (`src/pytb.rs:468`) | one signal per click |
| Persistence | `Session.waveforms: Vec<String>` (`src/session.rs`) | names only, re-resolved against the freshly loaded design (`restore_waveforms`, `src/main.rs:2461`) — top-scope `path.name` split on the last `.` |
| Panel | `egui::Panel::bottom("waves")` `src/main.rs:5804` | resizable, hide/show, persisted as `window.showWaveforms` |
| Keyboard | `about::SHORTCUTS` (`src/about.rs:80`) | no waveform shortcut of any kind |
| Export | `src/export.rs` | SVG/PNG of the **board** only; nothing exports traces |
| External simulation | `src/svbuild.rs` (`iverilog -g2012` + `vvp`, keys `Ctrl+Shift+B` / `Ctrl+B` / `Ctrl+F5`, `src/about.rs:100`-105) | svboard already compiles and runs someone else's simulator inside itself and shows its console output — but any `$dumpvars` VCD it writes has no viewer here |
| VCD / FST / `gtkwave` anywhere | — | no occurrence in the crate, tests, docs or Python SDK |

## 2. What GTKWave gives a user

Baseline for the comparison is the GTKWave 3.3 manual plus the current GTKWave
docs (gtkwave.github.io) and the gtkwave_plus / 4.0-prealpha feature notes:

- **Value fidelity**: multi-bit vectors as a bus with per-signal base
  (bin/oct/dec/unsigned/signed/hex/ASCII), `x` drawn hatched and `z` drawn at
  mid-level, reverse/underscore digits, fixed-point binary-point shift, enum
  literal names, real values.
- **Time manipulation**: zoom in/out by any factor, zoom-to-start/end, zoom to a
  marquee, From/To range entry, page and pixel shift, **timeshift** a trace
  relative to the marker, scroll back through the entire dump.
- **Navigation**: primary marker + baseline marker (delta readout), 26 named
  markers A–Z with optional text, move-to-time, find next/previous edge with a
  repeat count (skip 10 edges), pattern search over up to 500 highlighted
  traces with forward/backward search and hit counting, and *marking* every
  time a search condition holds.
- **Signal management**: Signal Search Tree / hierarchy browser / regexp search
  with **bundle up / bundle down** (re-assemble a bus from one-bit wires),
  groups (begin/end, collapsible, highlighted), inserted blanks and comment
  rows, aliases, per-trace colors, left/right justification, alphabetize /
  numeric sigsort / reverse, drag-and-drop reordering, up to thousands of traces
  with a vertical scrollbar and fixed row height.
- **Display modes**: analog off / step / interpolate, y-scaling to screen or
  fixed, trace spacing and row height control, separate name and value columns.
- **Persistence**: `.gtkw` save files (signals, groups, formats, markers, zoom),
  read/write; VCD/LXT/LXT2/VZT/FST/GHW loading; write-visible-traces-back-as-VCD.
- **Extras**: TwinWave (two synchronized dumps side by side), RTLBrowse source
  annotation, log-file reading with click-to-time, PostScript/PNG print, Tcl
  scripting for automation, gap compression of long idle stretches, derived
  signals (`(a & b) | c`, `cnt > 5`, `state == 3`) and packed-struct groups in
  newer forks.

## 3. Gap matrix

Ordered by how much each one blocks "I can stay in svboard".

| # | GTKWave capability | svboard today | Cost of the gap |
|---|---|---|---|
| G1 | Multi-bit bus values in any base | one Boolean per signal | **Fatal.** A counter, a bus, an FSM state, a PC — the things you actually debug — render as "high since it was last zero". |
| G2 | Four-state fidelity | `x`/`z` silently become `0` | **Fatal.** A contended or undriven net looks like a clean low. On a tree whose whole recent history is four-state parity work, the inspector is the one place that hides it. |
| G3 | Scroll/zoom over the whole run | fixed 800-cycle sliding window | **Fatal.** A 3194-cycle capstone run loses 2394 cycles permanently; there is no way back to the interesting part. |
| G4 | Value readout at a point in time | none | High. You cannot ask "what was `state` at the edge of `o_trace_stb`?" |
| G5 | Markers, delta measurement, named markers | none | High. Timing questions ("how many cycles between valid and ready?") have no in-panel answer. |
| G6 | Find next/previous edge, repeat count | none | High. The single most-used GTKWave action. |
| G7 | Pattern search + mark all hits | none | Medium-high. Needed for "every cycle where the FIFO overflowed". |
| G8 | Real time axis (ns/ps ruler, From/To) | a "last N samples" caption, nothing else | Medium-high. The panel cannot be related to a VCD, a log line, or a datasheet. |
| G9 | VCD export | none | Medium-high. Blocks sharing results and every downstream tool, including the repo's own `apio test`/`vvp` flow. |
| G10 | VCD import | none | Medium-high. This one is *self-inflicted*: `svbuild.rs` already runs `iverilog`/`vvp` inside svboard, and `iverilog`/`vvp` are already required by `--parity` and `--capstone`, so svboard generates VCDs it cannot show — and hands that moment to GTKWave. |
| G11 | Signal browser (SST-like), bulk add, bundle | per-click add from one scope | Medium. Adding 40 signals to watch a bus handshake is 40 clicks in a list of the *focused* scope only. |
| G12 | Groups, comments, blanks, reorder, sort, alias, color | none | Medium. Large trace sets become unreadable; the 15-char truncated leaf label makes it worse. |
| G13 | Vertical scroll + fixed row height | rows crammed to `panel_h / n` | Medium. With 20 traces in the 120 px default panel, each row is 5 px. |
| G14 | Save/restore of the full view (formats, groups, zoom, markers); `.gtkw` compat | names only | Medium. Session restore also silently drops watches that are array elements or bit slices. |
| G15 | Analog / step / interpolate view | none | Low-medium. |
| G16 | Trace export as PNG/SVG, copy value/name/time | none | Low-medium. Reporting. |
| G17 | Derived/virtual signals | none | Low-medium (the expression evaluator already exists in `gates.rs`/`sim.rs`). |
| G18 | Gap compression of idle stretches, statistics | none | Low. |
| G19 | Keyboard-driven navigation | none | Low but cheap to fix, and it is what makes G4–G6 usable. |
| G20 | TwinWave / RTLBrowse / Tcl / FST / VHDL | none | Declare as non-goals (§7). |

## 4. Root cause: it is the data model, not the missing buttons

Nine of these gaps — G1–G8 and G14 — are not separate features waiting to be
bolted on. They are all blocked by the same data model:

```rust
struct Watch { trace: VecDeque<bool> }             // src/main.rs:47
const HIST: usize = 1600;                           // one sample per half cycle
fn sample_all(&mut self) { w.trace.push_back(v.as_u64() != 0) }  // src/main.rs:1234
```

A `VecDeque<bool>` with no time coordinate and no width cannot express a hex
value, an `x`, a zoom level, a search, a marker, an export, or a saved format.
Any plan that adds buttons on top of it will be re-litigating the same wall. So
the plan puts one data-model phase first; every later phase is then small.

The simulator already has everything the panel needs and does not use:

- `Val { bits: Vec<Bit>, signed }` (`src/sim.rs:15`) — width-aware, four-state,
  with `fmt_hex`/`fmt_bin`/`binary`/`as_i128`/`fmt_auto` already written.
- `Loc { sig, path, lo, w }` — a bit-slice address of any signal in any scope,
  which is exactly the granularity a VCD `$var` and a signal browser need.
- `Scope { path, children, sig_order, ports }` — the hierarchy an SST browser is
  a picture of.
- `Sim::time_ns` + `TimeScale::precision_fs` — real time, and `advance_to`
  already reaches times the panel never shows.
- **`store_bit` (`src/sim.rs:391`)** — the single choke point through which every
  stored-bit mutation passes, already bumping `change_seq` only when a bit
  really differs. This is a change-driven trace recorder for free: the engine
  already knows exactly which writes were transitions.

Measured sizing says the fix is not expensive. At the measured 14.6 whole-design
value changes per cycle, a 3194-cycle run of the biggest capstone fixture is
≈47 000 events ≈ 0.7 MB of VCD text; the same run at the current 1 sample per
half cycle costs 6388 samples × *watched* signals and still cannot see past
cycle 2394. Event-based storage is simultaneously cheaper and unlimited.

## 5. Proposed core model

```rust
/// One recorded transition of one watched location.
struct Ev { t_fs: i64, val: Val }        // four-state, width-aware

/// Per-watch, append-mostly, sorted by t_fs.
struct Trace { loc: Loc, name: String, ev: Vec<Ev>, t_max_fs: i64 }

/// Panel view state — nothing here is per-signal.
struct WaveView {
    px_per_fs: f64,      // zoom: 0.0 means "fit To-From into the pane"
    t_right_fs: i64,     // newest visible time (follow-live pins this to sim time)
    row_h: f32,          // fixed, with a vertical scrollbar
    name_w: f32, val_w: f32,
    marker_fs: Option<i64>, base_fs: Option<i64>, named: [(i64, char); 26],
    follow: bool,        // live-follow vs. parked
}

/// Per-watch presentation, saved in the session and in .gtkw.
enum Fmt { Auto, Bin, Oct, Dec, DecSigned, Hex, Ascii, Enum, AnalogStep, AnalogInterp }
struct WaveItem { trace: Trace, fmt: Fmt, invert: bool, color: Option<u32>,
                  group: Option<usize>, alias: Option<String>, radix_group: bool }
```

Recording hooks, all of them outside the hot path:

1. `Sim::store_bit` stamps `changed_at[sig] = change_seq` (one `u64` store on an
   already-dirty path). Add `Sim::drain_changed()` returning the stamped signals.
2. `sample_all` becomes `commit(t_fs)`: for each watch, if its signal was
   stamped, push `Ev { t_fs, val: sim.read(loc) }`; otherwise nothing. Called
   from `step_half` and `full_cycle` — the recorder becomes *time-aware*, so an
   event carries the time it happened instead of "sample #427". Hooking the same
   commit into `advance_to` is one line once timed stepping is exposed, but
   exposing it is an engine/GUI/Python change README currently declares out of
   scope, so updates strictly *between* clock edges still collapse to one
   end-of-cycle sample. That limitation is stated, not hidden.
3. Depth policy: soft cap in events-per-trace (default e.g. 200 000) with a
   visible "dropped the first N cycles" badge, replacing today's silent
   `pop_front`. `--stats` reports the recorded event counts so a regression is
   measurable, in this repo's "numbers are measured, never estimated" style.

Rendering then becomes: binary-search the visible time window per trace, draw at
most two transitions per pixel column, `x` as a hatched band, `z` at mid-rail,
buses as the classic X-shaped bus with the formatted value written in the value
column, one ruler with decade ticks in ps/ns/µs/ms, marker line + named marker
flags + delta readout.

## 6. Phased plan

Each phase is independently shippable, has acceptance criteria, and adds
headless tests in the style already used in `src/main.rs` (`ctx.run_ui(...)`
plus assertions over `output.shapes`) and in `parity_harness`.

### Phase 0 — pin today's behaviour (½ day)

- Add the missing tests *first*: watch list add/remove, HIST truncation, `as_u64`
  collapse, X→low, session restore by name, park/restore of a slot's traces
  (`take_slot`/`put_slot`). These are the behaviours about to change; they should
  change inside a test, not under one.
- Extend `--stats` with a trace-recording stage: events/signal and cycles for a
  chosen design, so Phase 2's cost is a measured number rather than a claim.
- Acceptance: `cargo test` green with the new pins; no behaviour change.

### Phase 1 — make the trace say what the signal says (1–2 days)

G1, G2, plus per-signal base selection and `invert`.

- `Watch.trace: VecDeque<bool>` → `Vec<Ev>`; `sample_all`/`SimSlot::sample`
  collapse into one recorder on `Trace` (deleting the duplicated copy).
- Paint four-state honestly: `x` hatched/grey band, `z` mid-rail with a break.
  Buses as bus glyphs with the value in a value column at the right edge and at
  the marker; `Fmt` menu per row (right-click): auto/bin/oct/dec/signed/hex/
  ascii, default `Auto` reusing `Val::fmt_auto`.
- Fix the label gutter: hierarchical tail (GTKWave's `levels-from-right`
  equivalent), full name in a hover, and a "full name under pointer" strip.
- Acceptance, headless: watch an 8-bit counter, step 12 cycles, assert the panel
  emits text `8'h0c` (not a lone high run); watch an undriven net and assert a
  `z` glyph, never a low run; assert hex→bin format changes the painted text.
- README + `about::SHORTCUTS` + AGENTS.md table updated.

### Phase 2 — unbounded, event-based history and real time (2–3 days)

G3, G8, G9.

- `store_bit` stamping + `drain_changed`; record on `step_half` and
  `full_cycle`. This makes recording *time-stamped and change-driven*, but it
  does not by itself remove README's "intermediate updates are not separately
  sampled in waveforms": that needs timed stepping exposed in the GUI/Python
  API, an engine change (§7). README's wording is corrected to say what the
  panel now shows and what it still cannot.
- Time base in integer `fs` (round once at capture; do not do arithmetic on
  `time_ns` in the view). Ruler with decade ticks, From/To entry, cycle ruler as
  an alternate mode since the engine is cycle-oriented.
- VCD export: `--vcd out.vcd design.f --cycles N [--watch a,b | --all]`
  headless, plus "Export VCD…" from the panel. Emit `$timescale` from the top
  scope's `TimeScale`, `$scope/$updescend` from `Scope`, `$var` per signal with
  real widths, four-state strings, and `#t` in the file's time unit.
- Depth policy + visible badge (see §5).
- Acceptance: capstone `cpu_rv32i_long` (3194 cycles) recorded end-to-end with
  the first event at cycle 0; `--vcd` output checked against a golden dump
  (header, scope tree, var widths, four-state strings, `#` timing) and, once
  Phase 4's reader exists, a writer→reader→writer round trip; measured RSS
  delta printed by `--stats`.

### Phase 3 — navigate time (2–3 days)

G4, G5, G6, G13, G19.

- Mouse: wheel = zoom about the cursor (Ctrl/shift for horizontal scroll), drag
  = pan, follow-live toggle, `Home`/`End`, `+`/`-`, `z` fit.
- Marker: left-click drops the primary marker; middle/`b` drops the baseline and
  shows `Δt` and `Δcycles`; `Ctrl+M A..Z` drops a named marker, `A..Z` jumps to
  it; "Move to time…" (`Ctrl+T`) with `ps/ns/us` suffixes.
- Value readout column at the marker (GTKWave's "=" equivalent) and a
  hover-while-parked readout of the time and value under the pointer.
- Find next / previous edge of the highlighted trace (`.` / `,`), with a repeat
  count field (skip N edges) — this is also the primitive Phase 5's pattern
  search is built from.
- Fixed `row_h` with a vertical scrollbar; the panel stops rescaling rows.
- Focus and collisions: the wave panel becomes a real focus target and its keys
  are scoped to it. Already taken globally/elsewhere: `Space`, `→`, `Ctrl+S`,
  `Ctrl+,`, `Ctrl+\`, `Ctrl+1…4`, `Ctrl+F`, `Ctrl+H`, `Ctrl+G`, `Ctrl+/`, `Tab`,
  `Ctrl+D`, `Alt+↑/↓`, `Ctrl+=`/`-`, `Alt+Z`, `Ctrl+Shift+B`, `Ctrl+B`,
  `Ctrl+F5`, `Ctrl+Click` (`about::SHORTCUTS`, `src/about.rs:80`). The bindings
  proposed above (`Ctrl+T`, `.`, `,`, `z`, `Home`, `End`, `A`–`Z`, `+`/`-`) are
  free of those, but the bare keys only reach the panel when it holds focus —
  otherwise they would be swallowed by the editor or a text field. `SHORTCUTS`
  gains a waveform section in the same commit.
- Acceptance (headless `run_ui` + synthetic input events): after a scripted
  60-cycle run, `find_next_edge` from t=0 lands on the measured transition
  times; the marker readout string equals the value the same `Loc` reports at
  that time; zoom keeps the marker pinned under the cursor.

### Phase 4 — signals in, saved views, VCD in (3–4 days)

G10, G11, G12, G14.

- **Wave Signal Browser**: a collapsible hierarchy tree of `Scope` → signals
  with a filter box and multi-select (`Ctrl`-click, `Shift`-click), "add",
  "add all ports of this scope", "add top-level ports". Bundle up/down is
  automatic: one-bit signals under `sig[3]`…`sig[0]` are offered as one entry
  when the parent is a packed array, and the packed/leaf invariants in AGENTS.md
  decide which side of that line a signal is on.
- Row management: drag to reorder, groups (collapsible, with a composite label),
  inserted blank and comment rows, alias, per-row color, alphabetize /
  natural-numeric sort / reverse, hide (mute) rather than delete.
- Session: extend `Session` (or a sibling `.svboard/waves.json`) with items,
  order, groups, formats, colors, aliases, view state and markers — restoring
  bit-slice and array-element watches by `Loc` identity, not only by name, so
  G14's silent drops go away.
- **VCD reader** (`.vcd`/`.evcd`): streaming parser → the same `Trace` store,
  opened as a *read-only dump session* that reuses the whole panel. The first
  consumer is svboard's own `Ctrl+B`/`Ctrl+F5` Icarus flow: when a compiled
  run's sources contain `$dumpvars`, offer "open the dump it just wrote" in the
  Output panel. Declared scope: VCD only; FST/LXT2/VZT/GHW stay out (§7). A cap
  (events + file size) with an explicit warning, mirroring how the parity
  harness refuses to be silent about partial input.
- `.gtkw` read and write (the pyvcd directive subset: `dumpfile`, `saveopen`,
  `trace`, `tracebits`, `group`/`endgroup`, `blank`, `comment`, `marker`,
  `markercount`, zoom/time). Writing costs little and guarantees the user is
  never *trapped*, which is the honest meaning of "no GTKWave needed".
- Acceptance: `--open dump.vcd` headless produces the same trace list as the
  `--vcd` writer consumed, in the same order and formats; a saved session
  restores 30 items across 3 groups with their bases and marker times.

### Phase 5 — analysis (3–4 days)

G7, G15, G17, G18.

- Pattern search over highlighted traces: per-trace condition
  (`=value`, `≠value`, `/regex/`, `edge`, `posedge`, `negedge`), forward or
  backward from the marker, hit count, "mark all hits" drawing them as vertical
  ticks on the ruler (GTKWave's Mark/Clear), repeat count.
- Statistics per trace: toggle count, min/max/mean for a vector (as a
  precondition for analog scaling), high-time percentage.
- Analog step and interpolated views with autoscale, driven by the same value
  formatting already added in Phase 1.
- Idle-gap compression ("blank gaps"): collapse runs longer than N cycles with a
  double-slash break, non-destructively (the real times stay in `Trace`).
- Derived/virtual signals: an expression row built with the existing
  expression parser/evaluator, evaluated across the stored traces
  (`valid && ready`, `cnt > 5`, `state == S_IDLE`, `{a,b[1:0]}`), stored in the
  session like any other trace.
- Acceptance: mark-all-hits returns the expected hit count on the wait-state
  fixture `cpu_rv32i_ws` (whose documented signature is `valid && !ready`
  stretches growing from 1 to 3 cycles); `sb.derive(...)` in a Python testbench
  produces the same row.

### Phase 6 — sharing and automation (1–2 days)

G16, plus headless CI use.

- Panel export: SVG and PNG (reuse `export.rs`'s `Canvas` trait — the wave panel
  becomes a `Canvas` client instead of a bespoke painter, which also makes it
  theme-consistent), "copy value / name / time" on click, and a clipboard
  TSV of the visible window.
- Python SDK: `sb.vcd(path)`, `sb.dump_waves()`, `sb.derive(name, expr)`,
  `sb.marker(t)`, `sb.wave_fmt(sig, "hex")` — the scripting surface GTKWave
  only offers through Tcl, and svboard already has a real interpreter bridge.
- `--vcd` in CI alongside `--parity`/`--capstone`, so a trace regression is a
  test the repo can run headless.
- Acceptance: `--run tb.py design.f --vcd out.vcd` in CI writes a byte-stable
  dump for a fixture, and the wave panel SVG renders through the existing
  `--export` machinery.

## 7. Declared non-goals (GTKWave stays better here, and that is fine)

- **Dump formats other than VCD/EVCD**: FST, LXT, LXT2, VZT, GHW, FSDB, and the
  multi-gigabyte random-access machinery behind them. svboard's own dumps are
  generated in-process, so it never needs a seekable compressed format; the
  escape hatch is `.gtkw` + VCD export, not parity with FST.
- **TwinWave** two-dump comparison, **RTLBrowse** source annotation, Tcl
  scripting, VHDL/GHDL/MyHDL front ends, PostScript printing.
- Multi-million-signal SST performance tuning; svboard's signal universe is the
  design it elaborated, which is orders of magnitude smaller.
- Anything requiring the engine to *change*: exact SV time units, event-region
  scheduling, real-valued signals, and **exposing timed stepping** (`advance_to`)
  in the GUI/Python API — which is what would let the panel show updates that
  happen between clock edges. The panel work here is shaped so that change lands
  as one extra `commit()` call when it happens. If a phase turns out to need one
  of these, it becomes its own plan rather than an unannounced engine change.

## 8. What "no GTKWave needed" must mean, as testable scenarios

1. A counter/FSM debug: watch an 8-bit state and a 16-bit bus, read both in hex
   at any instant, see `x` where the design has `x`. (Phases 1, 3, 4)
2. A full capstone run: 3194 cycles retained, scroll from cycle 0, `.` to the
   next `o_trace_stb` edge, drop markers A and B and read `Δ = 430 ns /
   43 cycles` (10 ns clock period). (Phases 2, 3)
3. A handshake bug: mark every cycle where `valid && !ready` (Phase 5) and jump
   between them.
4. A bus that came in as 32 one-bit wires: add it as one entry, display in hex
   with radix grouping. (Phase 4)
5. Hand-off: export VCD of the watched set, a colleague opens it in whatever
   tool they already use; a teammate hands *us* their `dump.vcd` and we open it
   in svboard with our saved `.gtkw`. (Phases 2, 4)
6. Reopen the project: same 30 traces, groups, bases, colors, zoom, markers —
   including bit slices and memory elements. (Phase 4)
7. CI: `--vcd` + a trace diff catches a regression headlessly, the way
   `--parity` already does. (Phase 0, 6)

If scenarios 1–7 pass, the panel stands on its own for this project's workflows.
If a user still opens GTKWave after that, it will be for a 400 MB FST from
someone else's simulator, which is §7 — not a gap in svboard.

## 9. Risks, and how the plan keeps them visible

- **Hot path cost.** `store_bit` gains one stamp store; measured with `--stats`
  before/after on `picorv32` (baseline 3135 cycles/s) as a committed number, in
  the same manner as the earlier throughput work.
- **Memory growth.** Event caps + a visible truncation badge; `--stats` prints
  peak RSS with recording on (baseline 10 MB without it).
- **Float time.** `time_ns: f64` is converted to integer `fs` exactly once, at
  capture, with rounding; view arithmetic stays integral so long runs do not
  smear the ruler.
- **Two sampling paths.** `App::sample_all` and `SimSlot::sample` must become
  one recorder, or parked tabs drift from whatever the panel does.
- **VCD import of large files.** Streaming, hard caps, and a loud warning —
  following the parity harness rule that partial input must never look like a
  pass.
- **Rendering blowup.** Window-binary-search + per-pixel transition merging, so
  a 10⁶-event trace in a 900 px pane draws ≤1800 segments.
- **Half-implemented states.** Phases 1 and 2 are the load-bearing ones; a
  Phase-3 button on a `VecDeque<bool>` is worse than no button, which is why the
  ordering is not optional.

## 10. Suggested commit order

`0 → 1 → 2 → 3 → 4 → 5 → 6` with no reordering, and each phase shipped with its
tests and README/AGENTS.md/`about::SHORTCUTS` updates in the same commit. Phases
1 and 2 together are the point of this document: they turn the panel from a
Boolean oscilloscope with 800 cycles of memory into a four-state, event-based,
time-addressed trace view — which is the substrate every remaining GTKWave
feature is cheap on top of.
