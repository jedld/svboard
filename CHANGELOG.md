# Changelog

What has changed in svboard, newest first.

Versions are [semantic](https://semver.org/spec/v2.0.0.html) (`major.minor.patch`),
every release is tagged `vX.Y.Z` in git, and a build knows which tag it came from:
`svboard --version` prints the version, the tag, the revision and the profile, and the
About window shows the same. Releasing is described in [AGENTS.md](AGENTS.md) under
*Releases*. The format here follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [Unreleased]

### Added

- Nothing yet. Work that lands after 1.0.0 is recorded here until the next release.

## [1.0.0] - 2026-12-20

### Added

- **A memory panel for deep unpacked arrays.** An array at least 1024 cells deep is a
  memory, and the Inspector hands it to a panel of its own instead of squeezing it into a
  row: open it from the selected block's **Memory panel…** button or by double-clicking the
  signal row. **Load file…** stores a binary, image or text file into the cells under a
  chosen encoding — raw little- or big-endian (ceil(w/8) bytes per cell), one byte per cell,
  `$readmemh` hex (nibble stream, `_` and `//`/`/* */` comments skipped, `?`/`x`/`z` kept),
  `$readmem` binary (one character per bit), or UTF-8 text (one code point per cell) — and
  the cells settle so combinational logic sees the new memory. The panel renders the memory
  as an image under a chosen layout — mono, RGB, RGBA, NCHW (plane-major) or NHWC
  (pixel-major) — at a chosen depth (1/2/4/8/16 bytes per cell), with pan, zoom (−/+/1:1/fit
  and a slider), and a hover read-out that maps a texel back to the cells and their values
  behind it. An image file sets the grid to its own size; the texture rebuilds as the design
  steps, so a running memory renders live.
- **Markdown previews**: `.md`/`.markdown` files open rendered in a reading column —
  GFM tables that carry the delimiter row's alignment, task lists, code blocks that keep
  their language, block quotes, footnotes, strikethrough. Inline images decode through
  the same pipeline as the image viewer (raster or SVG), relative/absolute/`file://`
  destinations resolve against the Markdown file, and images shrink to the column but
  never enlarge. Local links open the target in the editor; `http(s)`/`mailto` links open
  in the browser. The buffer re-reads when the file changes on disk.
- **Non-design files open in the code view**: the first time you open a file that is not
  a design — docs, JSON, notes, plain scripts — the centre switches to the editor and the
  circuit board steps aside, recorded as that file's own view. Designs (`.sv`/`.v`/`.svh`/
  `.vh`, `.f` filelists) and Python testbenches annotated with `import svboard` keep the
  board; once a file has a view of its own, the per-file memory rules.
- **`examples/acc_project/`** — a self-contained project that stands as the clean
  diagnostics target: a parameterised accumulator (a function that answers a value, an
  `automatic` task that takes arguments, a `case` folded to the mux synthesis builds) under
  a top that narrows its width with a named parameter override. Checked with
  `svboard --check examples/acc_project/acc.f`, it elaborates with no syntax diagnostics —
  only the honest notes about what a cycle-based engine cannot do — which is what makes it
  the target a change is measured against.

### Fixed

- **Megabit-class testbenches open and stay responsive.** A design with
  multi-million-cell unpacked arrays (four `reg [31:0] … [1<<22]` memories plus
  a 64K-entry one elaborate to ~16.8M signals) used to squeeze each array into a
  full-array read per Inspector row per frame — a 4M-cell memory is a
  134M-bit wall in a 22-pixel row, and the first frame could stall for the best
  part of a minute. A memory at least 1024 cells deep now reads as its shape
  (`in_mem[4194304 × 32b]`), selecting it shows
  *"4194304 cells × 32 bits — 16.0 MiB"* with the memory panel one click away,
  and shallower arrays keep the cell-0 treatment — their rows show cell 0's
  value (`regs[64] = 32'hdead_beef`) and the selected block's edit box, set
  buttons and commit all act on that same cell. The gate schematic's live read-out reads one
  cell per node per redraw. Full-array reads — what checkpoints and waveform
  rows record — still carry every cell, now built in one reserved buffer instead
  of growing a `SmallVec` 4M times. The frame after the first settles to
  single-digit milliseconds on the design that started it.
- **Switching to a design tab no longer freezes the window.** Clicking a file in
  the Explorer elaborated the design synchronously on the UI thread — for a
  megabit-class testbench that is a fifteen-to-twenty-second frozen window with
  the old board still up and no sign anything was happening. The elaboration now
  runs on the load worker the Open Design dialog already used: frames keep
  painting, the status line reads *"loading tb_host_if.sv…"*, and the design is
  installed the moment the worker answers. Switching back to a design still on
  the parked-design list is instant, as before, and re-clicking the file whose
  load is already in flight does not start a second one.

## [0.7.0] - 2026-12-17

### Added

- **`--stats` reports peak RSS on macOS too.** The probe read Linux's
  `/proc/self/status` `VmHWM` and answered "not reported on this platform"
  everywhere else; it now reads `getrusage`'s `ru_maxrss` on macOS — the same
  high-water mark, in bytes, divided to kB — with a test pinning the unit.
  The full suite is green on Apple silicon: the Explorer harness canonicalises
  its temp project because macOS `temp_dir()` sits behind the `/var` symlink
  the app deliberately resolves to one spelling, and the parity/capstone
  harnesses put every `-I <dir>` before the source files, which is the one
  flag order Icarus 13 accepts — its driver feeds the preprocessor anything
  after the first source verbatim, so a trailing `-I` became a file literally
  named `-I`. (Icarus 12, which recorded the existing replays, tolerated the
  flag anywhere; the fix matters for any host with newer Icarus, Linux too.)
- **Flip-flops, muxes and gates are draggable, and their positions are source
  comments.** Zoom a leaf chip until its schematic draws, grab a symbol, and
  the offset lands as `// svboard: gplace <id> <dx> <dy>` above the header of
  the module whose logic it is — the schematic half of `// svboard: place`.
  Each drawn component carries a stable id, shown in its hover text:
  `kind:sig` (`dff:q`, `mux:sel_y`, `in:a`) when it names a signal of the
  module, `kind:sig#k` when two components share one name (a register driven
  from two always blocks), `kind#k` for an unnamed internal gate. Ids are
  invariant across relayouts, fold plans, zoom, parent-chip drags and
  rebuilds of an edited file; the honest limit — kind-numbered ids of unnamed
  gates may renumber when the *expression* is rewritten — is documented where
  it bites, and the hover text shows the token so a stale comment can be
  retyped from the board. Wires re-route from where a moved symbol lands, the
  chip box grows to contain it, a second drag rewrites the one line, and
  `--export` honours the comment too. `docs/UI.md`, *Flip-flops, muxes and
  gates too*.
- **A design can name its own clock.** A comment above the module header —
  `// svboard: clk CLK_100M` — tells the simulator which net to clock, for
  the many designs whose clock is called `tick`, `CLK`, `gclk` or anything
  else the auto-rule (a top port named `clk` or ending in `clk`,
  case-sensitive) misses. Same above-the-header binding as the
  `// svboard: place` lines; `--sim` honours it, and an explicit `--clock
  NAME` still outranks it. A name the design does not have is refused by
  name in the ⚠ notes, and the "no clock signal found" warnings — live,
  `--sim`, and Python `tb.run` — now point at the comment that fixes them.
  See `docs/UI.md`, *Naming your own clock*.

### Fixed

- **Right-clicking a selection in the editor no longer clears it.** Selecting
  text and right-clicking *on the highlight* used to erase (or replace with
  the word under the pointer) the selection before the context menu opened —
  so Copy was greyed out or copied the wrong span, and right-click-copy never
  worked. egui treats any pressed button over a `TextEdit` as a selection
  gesture; the editor now undoes exactly that for the right button: whatever
  was selected when the press landed stays selected, painted, and available
  to the menu — while left-dragging, shift-clicking, typing and right-pressing
  an empty caret all keep egui's own behavior.

- **Play at slow clock rates advanced nothing — including the default.** The
  per-frame lag clamp (0.25 s) sat *below* one half-step's worth of debt at
  any rate under 2 MHz — and the default rate is **1 MHz**, where a half-step
  is 0.5 s — so the clamp erased the step the moment it was earned: the clock
  never blinked, cycles and time sat at 0 / 0.0 ns, while manual Step (which
  skips the scheduler) worked. The catch-up bound is now never smaller than
  the step it gates. A play that still advances nothing — a design with no
  clock — **stops and says why in the status bar** instead of spinning with
  the reason hidden in the ⚠ notes.
- **A procedural statement written in item position now says so at its line.**
  `case`/`if` at module level is a *generate* construct, and its arms hold
  module items, not statements — so `y = a;` inside a bare `case (sel)` used to
  be rolled back and skipped without a word, and a whole multiplexer
  evaporated from the board in silence (the design elaborated, drew nothing,
  and answered `x`). Each such arm is now named at its own line with the fix
  spelled out: `assign y = …`, or an `always @*` block around the case — the
  shape that does draw as one multiplexer. Gap probe `procedural_at_item.sv`,
  claimed `no-oracle` (Icarus rejects the file outright).
- **The `readmem file` gap probe now brings its file.** `tests/gap/readmem.hex`
  matched the `*.hex` gitignore rule and had never been committed: at home the
  probe read it and modelled the construct; on CI the file was absent, both
  engines agreed on `x`, and only svboard said so — the cell measured
  `modelled+note` on the runner while it passed locally. The fixture is a
  tracked test input now, with a named exception beside the capstone one.
- **The bundled MicroPhase A7-Lite definition calls its user LEDs green.** It
  had D5/D6 as red; the vendor schematic (*A7-LITE Schematic* Rev 1.1, sheet 9)
  and LiteX's board definition both label them `GREEN_LED`. The whole pin table
  was verified pin-by-pin against that schematic — including the `activeLow`
  claims, read off the schematic's own circuits — and the record, down to the
  schematic's sha256, is in `boards/PROVENANCE.md`.

## [0.6.0] - 2026-12-17

### Changed

- **A ternary ladder draws as one multiplexer.** `assign out = (sel == 3'b000) ? a :
  (sel == 3'b001) ? b : …` used to draw as a chain of two-way picks with a comparator
  and a constant apiece — five muxes for five arms. Synthesis builds one N-way mux for
  that shape (exactly as it does for a `case`, which svboard already folds), so the
  schematic now shows one mux with each arm's number written on the input it chooses and
  the select on `S`; a chain that only partly matches folds the part that matches and
  carries the rest on the default inputs. The **Fold Case Multiplexers** layout switch
  (`layout.foldCaseMuxes`) covers it.
- **README is a landing page.** Overview, screenshots, install, and a short
  feature map stay in `README.md`; editor/how-to and reference material moved
  to `docs/` (`UI`, `EDITOR`, `SETTINGS`, `LANGUAGE`, `PYTHON`, `FPGA`). Plan /
  agent scratch files (`*_PLAN.md`, `.cursor/`, …) are gitignored.
- **Release builds use thin LTO** (`lto = "thin"`, `codegen-units = 1`). A `[profile.profiling]`
  target inherits release with `debug = "line-tables-only"` for callgrind without invalidating
  the normal release cache — build with `cargo build --profile profiling`.
- **Parity, capstone and gap probes run in parallel** by default (`SVBOARD_JOBS` caps worker
  count; `SVBOARD_JOBS=1` keeps sequential output byte-for-byte).

### Added

- **Concatenation, replication and bit slicing draw as themselves on the gate
  schematic.** `{a, s, en}` is a join funnel whose input pins name the output
  bits each carries (`[7:4]`, `[3:2]`, `[1]`); `{4{en}}` is the same funnel
  with the copy count inside; slices like `v[3:0]` or `v[5 +: 3]` keep their
  whole window label — no more `[base[7]…` — and their outputs carry the
  standard width tick. A part whose width is not written in the source is
  labelled with its spelling, never with a guessed range.
- **Chips can be moved by hand, and the move lives in the source.** Grab a chip
  on the board by its body and drag: an outline rides under the pointer, the
  wires re-route on release, and the offset is written as a
  `// svboard: place <instance> <dx> <dy>` comment above the header of the
  module that instantiates it. The comment is the record — type or adjust it in
  the editor and the board obeys; drag again and the same line is rewritten.
  Every source comment is a venue for exactly this kind of override.
  `board.dragToMove` off restores the old pan-everything canvas.
- **Truncating assigns now say what they drop.** A continuous assignment whose
  value is wider than the net it drives is legal Verilog and both engines drop
  the top bits in silence — an un-ranged `output left_shift` fed by `a << 1`
  reads 0 forever and looks like a broken simulator. svboard answers the same
  value as Icarus and additionally warns
  `assign to 'left_shift' is 1 bit(s), but this value needs 5 — the top 4 are
  dropped` into the warnings list and `--check`. A gap probe
  (`wide continuous assign`) pins the agreement.
- **Verilog completion, no AI, no language server.** The editor reads the same
  declaration index that Ctrl+Click follows: after two letters (or on
  **Ctrl+Space**) a list appears under the caret with keywords, names from the
  buffer, and the project's modules and declarations. A module completes to a
  whole `counter inst ()` with the instance name selected; inside a connection
  list `DFlipFlop ff0 (.` it offers the ports and parameters not yet connected,
  each inserting `.name()` with the caret between the parens. Enter/Tab accept,
  ↑↓ pick, Esc closes. `editor.intellisense` turns it off.
- **Python drives the board UI, clock, state and probes.** A testbench can set
  the centre view (`view("board"|"source"|"both")`), float the circuit in its
  own window (`board_window(True)`), free-run / pause / `run_to` / `rate` the
  clock, capture and restore design state (`state` / `restore` / `save_state` /
  `load_state`), and probe any contact — including bit and part-selects
  (`dut.q[3]`, `dut.q[7:4]`) — with `watch` / `unwatch` / `select`. The owning
  script may restore state while it runs; the menu still refuses that during a
  free-run it does not own.
- **Vivado as a built-in board toolchain.** Board JSON `"toolchain": { "name":
  "vivado" }` runs `vivado -mode batch` for Build/Deploy when Vivado is on
  `$PATH`, `$XILINX_VIVADO`, or a common install tree. The Board panel offers
  **+ vivado.tcl** (writes `vivado_build.tcl` / `vivado_prog.tcl`) alongside the
  existing XDC scaffold; missing Vivado is reported but not auto-installed.
- **State machines draw as state diagrams.** A recognisable FSM (clocked state
  register plus a `case` on that state with constant next-states — one-process
  or two-process) paints as bubbles and arcs, with the live state highlighted,
  instead of a nest of multiplexers. **Layout → State Diagrams** (default on)
  and the board-bar **FSM / Gates** button switch to the circuit view of the
  same leaf without reloading. `svboard --export … --circuit` forces the gate
  view for screenshots. Detection is strict: counters and plain muxes stay
  gates. Example: `examples/fsm_light.sv`.
- **Zoomed-out boards become block diagrams.** When child instances are too
  small on screen to name, the parent paints as a solid chip (`instance :
  module`) instead of a field of disappearing dots. Gate schematics and port
  value pills appear only when that chip is large enough to read them; wiring
  trapped inside a collapsed block stays hidden, while nets that leave its pins
  still draw. Double-click (or zoom in) opens the block again. Thresholds are
  screen pixels per chip, not a global zoom cutoff, so a deep nest collapses
  level by level as you scroll out.
- **README rewritten for humans first.** Shorter pitch, corrected suite
  counts, zoom LOD described, and contributor/CI digressions pointed at
  `AGENTS.md` instead of living in the landing page.

- **The circuit is drawn to a shape, not just a row.** A new
  **Target Aspect Ratio** (`layout.aspectRatio`, default 1.4) says what shape
  the board aims for, and both levels of placement work toward it. A scope
  now picks the column count its children fill by measuring the box each
  count would produce: a row of tall chips reflows into columns, a stack of
  wide chips gets fewer, and a chain of three small instances that used to
  draw as a wide strip stacks into a near-square grid. Gate schematics fold
  the same way: a logic level that stacks taller than the drawing is wide
  splits into several adjacent columns of related logic, so a summarized
  60-signal chip stops being a 5,000-unit ribbon and lands near square. A
  fold has to honestly beat the plain flow — candidate plans are shortlisted
  by a model and the winner is measured on the placed sheet, because the
  wire-pull of placement stretches a real fold more than any estimate
  prices — so an already well-shaped schematic keeps its one column per
  level, and the Logic detail window keeps the plain reading flow. `0`
  turns the whole optimization off and keeps the old count-only grid.
  Labels on a folded summary stopped freezing the screen too: placement now
  files wire segments, symbols and written labels into a grid so each
  candidate is scored against what lies near it, and a label that drifts
  off the paper is slid back onto it.
- **The Explorer says what git thinks of each file.** Every file row now
  carries the repository's verdict on the file *on disk*: a **green name with
  a `U`** is untracked, green with an **`A`** is new and staged, **amber with
  an `M`** is modified (or an `R`, renamed), a **red `!`** is a merge conflict
  — and a file git has not seen touched keeps its plain name with nothing to
  read. The letter rides right after the name, where the tree's sideways
  scroll cannot leave it behind, and the row's hover states the verdict in
  words, so the letter is never a riddle. One `git status` answers the whole
  tree at once, re-asked a couple of seconds at a time and only while the
  Explorer is on screen — never one subprocess per row, and nothing at all
  while the panel is hidden. A folder outside any repository simply stays
  plain: no mark claims a verdict git never gave. Parsing git's answer, the
  real-repo round trip, and the painted letters and colors in the tree are
  each pinned by their own tests.
- **Clicking a git gutter mark shows the change and can put it back.** The
  green/amber/red gutter marks are now a target the whole changed region
  carries: hovering it widens the mark and says what the change is
  (*changed 1 line · click to see the diff*), and clicking it opens a card
  beside the mark with both sides of it — what git has, in red, and what the
  buffer has, in green — plus the answers: **Revert change** puts that one
  region back exactly as git has it (a removed region reads **Restore removed
  lines**), and **Revert all** discards every change in the file and shows
  git's version again. Reverting marks the file dirty — an undo is still
  unsaved work — and a card whose buffer has been edited since it opened
  closes instead of answering against lines that no longer exist. The change
  regions, the revert and the clickable claim each have their own tests.
- **The waveform panel detaches.** A detach button in the panel's header sends the
  panel — header tools, marker readout and traces, one shared body with the dock —
  into a window of its own: a second monitor, or the board and the traces side by
  side, at full height. The keys travel with it: `Space`, `→` and `1`–`9` drive the
  clock there as they do in the main window, and `,`, `.`, `m` and `Home` still mark
  edges while the pointer is over the traces, so watching from the window and
  stepping the design are one job. Closing the window's frame sends the panel back
  to the dock; the header's ✕ still hides the panel itself. The address is kept in
  the project session (`panels.wavesDetached`), and where multiple windows are not
  available the detached panel floats inside the window instead of vanishing.

### Fixed

- **The capstone image oracle stopped depending on a cross-linker.** The image
  check asked clang to *link* a RISC-V program and extracted `.text` from the
  ELF; a newer clang (CI: 21.x) handed `elf32lriscv` to the host x86 `ld` and
  the whole step died with an unread message — every recent CI run was red on
  it. The harness now assembles with `-c -mno-relax` and pulls `.text` out of
  the object; no linker is involved, and the check is verified against clang
  18 and 22 side by side. `svboard --capstone` also prints the harness's
  **stderr** on failure — a red job with no log is the one failure you cannot
  debug.
- **The SIGNALS IN SCOPE list follows the Inspector's number base.** Picking
  **hex** (or bin/oct/signed) under the read-out re-coursed the value box and the
  wave rows but left every row in the signal list decimal — the base is one
  decision, so it now covers the list too; `auto` keeps its per-value guess.
- **An identifier that begins with a digit is refused, not swallowed.** An
  instance like `adder_4bit 4bit (…)` parses in svboard but Icarus rejects the
  whole design ("Invalid module instantiation") — a quiet disagreement. svboard
  now raises `invalid instance name '4bit': identifiers cannot begin with a
  digit` at the name's own span (ports, wires and module names get the same
  check), and the design still loads so the typo can be seen and fixed. A
  gap probe (`digit-led identifier`) pins the cell.
- **Escape closes the completion list, not the editor.** egui answers Escape
  before any widget sees it by dropping the focused widget, so closing the
  Verilog completion list also dropped the caret: Enter stopped working until
  you clicked back in — and the click re-opened the very list you had just
  dismissed, because the dismissal was never recorded. The editor now takes
  the key back while the list is open: one Escape shuts the list, the caret
  stays live, Enter breaks the line as usual, and the same context stays shut
  until the question changes.
- **A test run no longer fills your Open Recent list.** The headless UI tests
  open throwaway `/tmp/svexplorer…` projects, and `push_recent` wrote them to
  the real `~/.config/svboard/recent.json` — the 10-entry cap then evicted the
  projects you actually work on. Under `cfg(test)` the whole global config
  folder (recents, settings, theme preference, extensions, user boards) now
  lives in a per-process temp folder, so a test run cannot touch it.
- **The build is warning-free.** All 63 dead-code and egui-0.37 deprecation
  warnings are gone: `Panel::show_inside`/`Id::new`/`ui.id()` moved to their
  0.37 names (`show`/`Id::unique`/`scope_id` — verified to hash the same ids,
  so remembered panel sizes and open menus still survive), code only tests
  call is now `#[cfg(test)]`, record fields tests read are `#[allow(dead_code)]`
  with a reason, and truly dead helpers were deleted. The two apio toolchain
  tests no longer fail on a machine that happens to have apio installed.
- **A trace no longer cuts back through the chip it is leaving.** The router
  used to treat the chips at a wire's two pins as no obstacle, so a trace
  could loop back through the chip it was leaving on its way to a lane.
  Every scope's child boxes are now obstacles for every wire, and the scored
  router routes around them: a trace lies inside a leaf only as its guest —
  it ends there, at its own pin or a stub into the schematic. A test over a
  chain of instances pins it: no trace cuts a chip it is not ending in.
- **The fold buttons read as buttons.** The gutter chevron was the ▾/▸ font
  glyph at 0.8 × the editor font, which at real editor sizes is a couple of
  dark pixels between the line numbers — hard to aim at, and at that size
  folded and unfolded were nearly the same speck. Each foldable header now
  carries a filled triangle sized to the row: pointing **down** when the body
  shows, pointing **right** when it is hidden, the collapsed one drawn
  brighter so the fold state is legible across the window. The clickable box
  and the gutter width are unchanged; only the mark grew. A headless test
  clicks a triangle at its own drawn centre and asserts the body folds —
  the mark you see is the target you hit — and that a collapsed header
  answers back with the triangle pointing right.
- **Tab reaches the shell in the embedded terminal.** egui walks keyboard focus on
  Tab, and latches that decision before the app ever sees the event, so pressing Tab
  in the terminal moved focus to the next widget instead of asking the shell for
  completion — and the keystrokes after it went there too, which made completion look
  dead and the terminal look deaf. The arrow keys (readline history) and Escape (vim)
  were stolen the same way. A focused terminal now claims those keys with egui's
  focus-lock filter, and all three reach the PTY. A headless test clicks the panel,
  presses Tab, ↑ and Esc, and asserts focus never left the terminal — and it fails
  without the fix, which is how the theft was proven rather than guessed.

### Changed

- **Wide values format without per-digit heap churn.** Hex readouts on the
  board and in waveforms write into one buffer with a digit lookup table
  instead of allocating a string for every nibble.
- **Board wire routing scores candidate paths faster.** Obstacle checks
  along each segment only touch module boxes whose span can intersect it,
  and a route that already cuts through too many modules is dropped before
  graze and overlap scoring — same traces, less work per net.
- **Gate schematics for each scope build in parallel.** Before the layout walk
  measures the board, every scope that has summarized logic is laid out on a
  worker thread instead of one after another — faster export and board refresh
  on designs with many instances, with unchanged geometry.
- **Gate schematic placement sorts faster.** Barycenter ordering in each column
  precomputes wire-averaging keys once per pass instead of on every comparison
  during the sort, which speeds layout and export on dense summarized logic
  without moving a symbol.
- **Large gate schematics try fold plans in parallel.** When a summarized
  logic sheet has enough nodes to fold, each shortlisted column plan is placed
  on its own thread instead of one after another — export and board layout pay
  less for wide chips, with the same geometry as before.
- **Parked designs tick side by side.** Background tabs that are still running
  used to advance one after another on the UI thread, so two running designs
  paid twice the frame budget in series. When two or more are running they now
  share a `thread::scope` (a single runner stays inline); each keeps its own
  per-frame step budget.
- **Heavy UI work leaves the frame.** Opening a design, fetching a git
  baseline for the gutter, re-parsing for syntax squiggles, and walking the
  project for go-to-definition used to run on the UI thread and stall the
  window (hundreds of milliseconds on PicoRV32, longer on bigger designs).
  Each now runs on a worker with a generation number so a late answer for an
  older request is dropped; the previous board stays until a load finishes,
  and the gutter stays empty until git answers. `Sim` is `Send` (`Arc` for
  process bodies) so elaboration can move off-thread.
- **The source editor stops rebuilding every frame.** A quiet pane used to
  re-tokenize the whole buffer into a fresh `LayoutJob`, clone the text for
  the fold projection, and clone the diagnostic list on every paint — sixty
  times a second while a design ran. The `LayoutJob` is memoized in
  `EditorState` until the buffer fingerprint or draw params change; the
  buffer is hashed once in `draw_leaf` and shared with the gutter and diag
  caches; nothing folded means the editor edits the live buffer in place
  (no projection clone, no write-back); and diagnostics are passed by
  reference.
- **Port pills skip off-screen pins.** Every port of the board used to be
  read, formatted and measured each frame before placement. Pills are now
  built only for pins in the visible world (grown by the widest-pill
  estimate) whose scope is large enough for LOD, and the formatted rows are
  reused until `Sim::generation` or the layout/column budget changes.
- **Gate label spatial queries skip the hash map.** Label placement filed
  obstacles into a `HashMap` cell grid and allocated a new neighbour list on
  every candidate score. The grid is now a dense `Vec` sized to the sheet, and
  queries reuse one caller-owned buffer — same geometry, less work on large
  schematics and `--export`.
- **Gate label placement is cached by digit count.** Scoring every value and
  signal-name label against wires and symbols used to run on every frame (and
  dominated `--export`). Placement now depends only on net geometry and each
  label's character count, so a value that keeps its width reuses its slot
  until the layout or the fingerprint changes.
- **Gate schematics cache live values per sim change.** Drawing a logic net
  used to look up and format every node's value by name on every paint call
  (and again for wires and labels), and D flip-flop blink detection compared
  formatted strings after every half-step while scanning every gate kind.
  Live values are now filled once per `(Sim::generation, layout id, scope)`,
  signal ids are resolved when the net is built, and FF change detection
  walks a precomputed list and compares raw bits.
- **Live simulation respects the window.** Running at a high clock rate used
  to hard-cap at 50 half-steps per frame (~1.5 k cycles/s at 60 fps) and to
  bank unbounded debt when the engine fell behind — so lowering the rate left
  the design bursting for a long time, and **Run to Time…** took up to 20 000
  half-steps in one frame (freezing on a large design). Stepping now spends at
  most ~8 ms of wall time per frame, clamps lag to 0.25 s of simulated debt,
  and says `running at N of M` in the status bar when the requested rate is
  out of reach.
- **The engine is faster on a running design.** A measured PicoRV32 bench
  (`tests/bench/picorv32_bench.f`, firmware driven out of reset) went from
  **6.4 k → 21.0 k cycles/s** on the development machine (**3.3×**); the tiny
  `examples/cntclk.v` counter went from **302 k → ~855 k cycles/s**. Phase 1
  cut scheduling overhead (cached suspend flags, const ports once per pass,
  version-stamp due-checks, flat edge snapshots, no getenv / Instant on the
  hot path). Phase 2 lowers runtime process bodies so literals are parsed and
  names resolved once (`Expr::Lit` / `Expr::Sig`), skips the conversion
  re-evaluation in `eval_bin` for context-free leaves, and matches operators
  as `BinOp`/`UnOp` enums on the lowered copies. Phase 3 visits only due
  assigns/conns/combs via fan-out bitsets, and keeps intermediate values
  (`Val`) inline up to 64 bits via `SmallVec` so settle does not malloc per
  evaluation. Behaviour is unchanged against the parity and gap suites.
  `make bench` (not in CI) re-measures.

## [0.5.0] - 2026-11-12

### Changed

- **Opening a folder is a workspace switch.** File ▸ Open Folder… used to move the project root and
  leave the rest of the window alone: the previous project's tabs stayed open, its design stayed on
  the board, and the folder just opened — an svboard project with a `.svboard/session.json` of its
  own — never had that session read. So a day of moving between two projects ended with four or five
  tabs open, half of them from a folder the tree no longer shows, and a board for a design that is
  not in the window's project anymore. Open Folder, a folder dropped on the window, and a folder
  typed into the Explorer's path box now all take the route Open Recent already used: the outgoing
  project's session is snapshotted, everything it owned is closed (tabs in every pane, the design
  and the board drawn from it, its waveform rows, its shells and console output, its per-file view
  map), and then the new folder's session is put back. A folder with no session opens *empty* for
  the same reason, and says so in the status line rather than leaving a person to wonder. Unsaved
  edits gate the switch instead of being silently dropped, using the two-step the tab menu's Close
  All already has: the first request names how many files would be lost, and the same request again
  with the same files still dirty is the acknowledgement — saving one of them re-arms the warning.
  Asking for the folder that is already the project is a no-op that says so, rather than a reload
  that throws the current work away. The decision is `workspace_switch`, a function over the current
  root, the folder asked for, the dirty set and what was already acknowledged; five tests cover the
  dialog route, tabs closing and coming back, the empty folder, the unsaved gate and the re-arm.

### Fixed

- **A session came back with less design than it had saved.** `top.sv` + `part.sv` open with
  `part.sv` on screen, session saved; reopen the folder and the status line read `loaded part.sv —
  top: part`. The restore had loaded the design the session named, and then the frame loop noticed
  that the active tab had changed and did what it is designed to do when you click a Verilog tab —
  make that file the design — which re-elaborated from `part.sv` alone. The hierarchy was gone, the
  top became whichever module that one file holds, and the waveform rows were re-resolved against the
  smaller model, so a row like `alpha.u.q` had nothing to name. The same rule decides it now: a tab
  that is one of the *sources of the design on screen* is a piece of that design, not a different
  design, so switching to it changes what you are reading, not what is simulated — reading a sibling
  source is what drilling into a child on the board is for. A tab for a source that belongs to no
  design on screen still becomes the design, which is what the feature is for and is tested both
  ways.
- **A headless check that looked at nothing reported success.** `svboard --check <path>` reads the
  file, elaborates, prints a report and exits; the exit was hard-coded to 0, so a typo in the path
  printed `scopes: 0  sigs: 0 boxes: 0 wires: 0` and a green light — and `--check
  examples/examples.f` is a CI step, which is how it stayed unnoticed. A run that could not read
  the file it was named for, or that failed to elaborate a design, now prints `error: …` after the
  report and exits 1. A design that *did* load still exits 0 however many notes and diagnostics it
  carries: the bundled example set is full of notes on purpose, and a gate that fails on a note is
  a gate people learn to ignore. `check_exit` is the decision as a function with the three cases
  tested; the other headless modes (`--vcd`, `--export`, `--parity`, `--gap`, `--stats`,
  `--capstone`) were checked and already return meaningful codes.

## [0.4.0] - 2026-11-12

### Added

- **The number keys throw the switches.** `1`–`9` toggle the one-bit inputs of the scope
  currently on screen, in the order the board lists them — the pins you can see, counted the way
  you see them. Outputs and buses are not switches, the keys do nothing while the design is
  running because the clock owns those nets, and the status line says which pin moved and what it
  is now (`counter8.en = 1`), so a walkthrough of a design is a matter of typing `2`, `3`, `→`,
  `→` rather than hunting a two-pixel pin dot with the pointer each time. The layout code had
  advertised this shortcut since the beginning; the mouse was the only way that ever worked.
- **A folder on the command line is a workspace.** `svboard ~/proj` does what Open Folder does:
  the folder becomes the project, it is recorded in Open Recent, and its session comes back —
  design, tabs, waveform rows, panels and which view each file was left in. A single design file
  on the command line stays lighter: it opens and elaborates that one design and takes from the
  project's session only the *view* that file was last left in, so the board you were looking at
  comes back without dragging along the six tabs you had open beside it.
- **The README's figures are taken from the running program.** `tools/screenshots.py`
  (`make screenshots`) starts svboard on a private `Xvfb` display in a private `$HOME`, with a
  throwaway project copied out of `examples/`, stages each scene with the program's own session
  file, sends real key and mouse events through XTEST — number keys for the pins, the arrow key
  for the clock — and photographs the window with `import`. The circuit diagrams in the README
  are `svboard --export --light` output, cropped to the drawing. There is no screenshot mode and
  nothing is composited afterwards, so re-running the script against a build of a given commit is
  how "this program draws that circuit" stays checkable.

- **A note about a delay now says which delay it means.** One string used to cover every
  procedural delay — `procedural delays are ignored in cycle-based simulation` — and it was
  false for the common case: a `#` in a clocked process of a module that declares a
  `timescale` *is* scheduled, the process waits, and the engine advances the clock around that
  wait. That case is now silent. The three that genuinely do not wait each name their own
  reason at the line they are written: a delay in a **level-sensitive** process (`the settle
  loop re-runs the process instead of suspending it`), a delay **inside a loop** (`the loop body
  runs in sequence`), and a delay in a module that declares **no time unit** (`there is no time
  unit to measure it in`). `counter.v` turns out to be the third and `tlfsm.v` the second: their
  expected warning sets changed and their traces did not, which is the shape of the difference
  between a claim being corrected and a behaviour being changed. A note that is wrong about the
  case that works trains people to ignore notes, which is the whole reason M1 exists.

- **What a module with no time unit actually does, measured rather than assumed.** Icarus
  accepts a `#` in a module with no `timescale` and runs it at **1 s** — measured, it reports
  `$finish called at 11 (1s)` — so the oracle does not refuse unscaled delays, it picks a unit
  svboard's cycle engine cannot use: svboard clocks an unscaled module at 10 ns per cycle, so a
  delay scheduled at 1 s never lands inside a half period. Scheduling those delays at 1 ns
  instead, to agree with the clock, moves `counter.v`'s reset and load writes to the wrong side
  of the observation. Both were implemented and both measured wrong, so the engine still
  schedules nothing in a module without a time unit and now says that explicitly; the unit and
  the clock assumption are one decision, and the rest of M3 makes it.

- **Two delay behaviours are now pinned by stepping the clock through them**, not by asserting a
  warning: `preserved_delay_nodes_now_actually_wait` takes `always @(posedge clk) #1 begin q =
  #2 d; r <= #(3) q; end` in a `1ns/1ps` module and follows it — nothing driven at 5 ns, `q`
  written at 8 ns, `r` still owed at 10 ns and written by 15 ns. A delay inside a loop, and a
  delay in a level-sensitive process, are each asserted to name their own reason; a module with
  no time unit is asserted to name the missing unit and to run the statement in sequence
  meanwhile.

- **Level-sensitive processes have sensitivity lists.** The settle loop used to re-run every
  `always_comb`, `always @*` and `always_latch` process on every pass, whether or not anything
  that process reads had moved. The signals each one reads are now worked out at elaboration and
  watched: a read through an index or part-select watches the signal it lands on, an array read
  through a *variable* index watches every cell (the process cannot know which one the index will
  pick), a parent that reads through an instance watches the child's signal, and a body that calls
  a module function inherits that function's reads. A process whose reads the walk cannot account
  for — a task body the parser could not inline, say — keeps the run-every-pass behaviour, because
  a read set that misses a signal would leave the process holding a value computed from stale bits,
  which is worse than running it again. Measured over 1,000 clock cycles of a four-deep
  `always_comb` chain driven by a counting register: **16,024 process runs before, 4,012 after**,
  same values in the same places, asserted by a bound rather than by timing.
- Two defects came out of that work, and the regular parity tiers caught both before the new test
  did. **An unpacked array read through a variable index was watching the base signal**, whose own
  bits are element 0, so `cells[cidx]` went on reporting a cell that had already been written — the
  `parity_select` divergence at observation 42. **And a level-sensitive body that reads nothing at
  all** (a process that only assigns constants) has an empty read set, so it can never observe a
  change: after `reset()` wiped its outputs with everything else, it would never have run again.
- A process that prints counts its runs: `a_level_sensitive_process_runs_for_what_it_reads_and_not_for_what_it_does_not`
  uses the process's own `$display` as the counter, and `Sim` now carries `settle_passes`,
  `comb_runs` and `comb_considered` so the cost of a design can be read rather than inferred.

- **A testbench can reach into an instance.** `u.q`, `u.inner.z` and `u.WIDTH` now walk the
  instance tree, in both directions: a parent reading a child's signal sees the child's signal at
  the child's width, and a testbench writing `u.count = 0` writes the child's storage. A `.` after
  a name parses as a field select in the grammar, which is right for `pkt.valid` and wrong for a
  reference into `u`; what tells them apart is the elaborated tree — the root either names an
  instance or it does not. A chain that walks off the end of the tree reads unknown and is named
  in a note, because the alternative was a 32-bit zero, which is how a testbench poking at
  `dut.state_reg` concluded the machine was idle.

- **Memories load from a file.** `$readmemh` and `$readmemb` read a hex or binary image, honour
  `//` and `/*…*/` comments and `@1f` address jumps, treat `x`, `z` and `?` as digits rather than
  failures, and place each word in the low-order bits of its element — which is what lets a narrow
  file load into a wide memory. Words too wide for an element and words with nowhere to go are
  counted and reported rather than trimmed. The name is resolved against the directories the
  design's sources were read from before the current directory: `iverilog` runs from a shell
  sitting in the project folder, svboard runs from an icon, and a testbench that writes
  `$readmemh("prog.hex", ram)` means the file next to the testbench. Refusing the task by name
  left the memory unknown and the design executing unknowns, which is a slow way to discover that
  a file was never opened.

- **A parameter override written by position.** `wide #(4) u(...)` fills the module's parameter
  list in declaration order, next to the named form `#(.V(4))`. A named override that names no
  parameter of the module, and a positional list longer than the parameter list, are reported:
  both used to leave the default in place with nothing to read back.

- **A `case` answers to the keyword it was written with.** `casez` treats a `z` or `?` in an
  arm's label as a don't-care, `casex` treats `x`, `z` and `?` that way, and `case … inside`
  matches like `casex`. The case expression's own unknowns are never excused — only the label's
  are — and a plain `case` still compares `x` against `x`. The circuit view draws the same
  thing synthesis would: the select and the label each OR-ed with a mask that is 1 exactly where
  the design wrote a don't-care, then compared, one mask per arm. Under a plain `case` the same
  label gets an ordinary comparator, because none of its bits is being excused. A `case … inside`
  whose item is a range (`{[3:5]}`) says so where it is written: the labels are matched, the
  ranges are not modelled.

- **The system functions that ask a value about itself.** `$countones`, `$countzeros`,
  `$isunknown`, `$onehot`, `$onehot0`, `$bits`, `$size`, `$high`, `$low`, `$left`, `$right`,
  and `$time`/`$stime`/`$realtime` — the last of those reading the clock the engine owns, in
  the declaring module's time unit and rounded to its precision, which is what a `$time` in a
  testbench print has to mean. An unknown digit is not counted as a one, and `$isunknown`
  exists precisely so a testbench can ask whether there are any.

- **A `wait`, a named event and a raised event now say what they do not do.** `wait (expr)` is
  reported rather than run in sequence in silence; `event go;` is reserved instead of being
  read as a type name that invents a signal; `-> go` is reported at the arrow instead of
  becoming a task call for a signal nobody declared.

 44 small designs — one per language
  construct — are handed the same file to Icarus and to svboard, and each is classified:
  modelled, modelled with a note, refused where it is written, approximated with a warning,
  accepted in silence, or no oracle. What each probe *claims* lives in `tests/gap/gap.json`,
  and a claim that drifts in either direction is reported, so the honest answer to "which
  Verilog works?" is a command rather than a paragraph. First sweep: 17 modelled, 1 with a
  note, 9 refused, 5 approximated, 4 with no oracle (Icarus 12.0 cannot compile those four
  either), and 8 answered quietly — `casez`/`casex` wildcards, `wait`, a child's port read from
  its parent, an `inout` driven from inside, contending drivers, one parameter override, and
  `$countones`/`$onehot`/`$bits`. Those eight are now a list with a note each, which is the
  only way they stop being a surprise. The suite runs in CI informationally; it becomes a
  required gate once the quiet cells are gone.

### Changed

- **The engine's clock is an integer count of femtoseconds.** `Sim::time_ns` was an `f64` of
  nanoseconds, and every timestamp the product shows was derived from it: waveform events, VCD
  stamps, saved-state positions, the Python bridge's time, and the delay arithmetic that had
  already been written in exact femtoseconds and then handed back to a float. It is now
  `Sim::time_fs`, and the period, the due-times of suspended processes and the pending-write
  queue are integers in the same unit. Measured before the change, a 3 MHz clock (a period of
  333333333⅓ fs) stamped its second half-step at 333333333 fs and its fourth at 666666667 fs —
  four half-steps were not twice two half-steps, so a cycle was not a cycle, and the wobble went
  into every waveform. A period that is an odd number of femtoseconds is now split alternately,
  which is what makes the two halves sum to the period exactly. Two ceilings that existed only
  because a float had to hold the number are gone: `delay_femtoseconds` refused beyond 2^53 fs
  (about nine days of simulation), and a delay shorter than one floating-point step of "now" was
  reported as exceeding "clock time precision" and dropped rather than scheduled. `time_ns()`
  remains as a *display* accessor, and the ns-taking `advance_to` remains for callers that speak
  ns; nothing computes with them. This is the key type M3's event queue needs — a
  `(time_fs, delta, region)` ordering cannot be built on a float — and the plan's claim that it
  unlocked two differential comparisons has been corrected: those were a harness gap, not time
  arithmetic.

- **README.md leads with the program instead of with itself.** The front of the file is now a
  landing page: the logo, a hero shot of a hierarchical multiplexer, six figures with captions
  saying what design and which keys produced them, a section on what is there that a batch
  simulator does not do, and a straight comparison with Icarus Verilog — including the rows where
  Icarus is the better tool (`#delay` processes, event regions, four-state bus resolution) and the
  numbers this repository actually runs today: 649 unit tests, seven fast and fifteen extended
  differential fixtures, twenty-four PicoRV32 capstone fixtures, and eighteen of the twenty-five
  bundled-example comparisons agreeing, with the seven that do not named. The long reference
  material is still there underneath, now with a contents list, and the simulator detail that had
  drifted under the examples heading went back to *Simulator model*.

- **One of the known Icarus gaps was not a gap.** The board-blink comparison had been
  failing on an *expected* parser note, `ignored 'initial' block`, from the time a plain
  `initial` was skipped outright. That block now runs at time 0 and the note no longer
  exists in the parser, but the allowance survived — and because it is asserted before the
  trace comparison, the fixture could not report that it now matches Icarus. The ignored
  differential suite measured 19 passed / 6 failed at that point. Four of those six turned out
  to be svboard's own harness rather than the engine — an initialisation the reference
  testbench performed and the svboard side did not — and one was a real engine defect in the
  four-state edge rule. The suite now measures **24 passed / 1 failed**, and the one that
  remains is named, with what it needs, in `SIMULATION_PARITY_PLAN.md`.

### Fixed

- **An edge event missed every transition that began or ended unknown.** The level an edge
  event is tested against was a `bool`, so `x` and `z` collapsed into whichever level made the
  comparison tidy, and `x -> 0` looked like no change at all. The rule, measured against Icarus
  across all sixteen four-state transitions rather than guessed: a posedge is a one the
  previous level was not, or a previous zero that is anything but a zero now; a negedge is the
  mirror; `x -> z` and `z -> x` are no edge; and `x -> 0`, `z -> 0`, `0 -> x`, `0 -> z`,
  `1 -> x` and `1 -> z` are all edges. The case that matters on a board: an async reset pin
  that starts unknown and is driven low *is* a falling edge, and
  `always @(posedge clk or negedge rst_n)` was being left out of reset by a testbench that
  never drove the pin high first — the register kept its unknown, which reads like a stuck
  design rather than a missed edge. Two tests pin it: the sixteen-pair table, and the reset
  driven low from an unknown start. This is what closed
  `sampled_clock_phase_and_both_edges_match_reference`, which had been blamed on observation
  order.

- **Four of the six differential comparisons blamed on the engine were the harness asking the
  wrong question.** The six had been written down as timing and event-scheduling failures. Four
  failed because the svboard side of the comparison did not do what the reference testbench
  does: Icarus's testbenches write `dut.q = 0;` at time 0, or declare `reg [1:0] count = 0;`,
  or start a clock from a declared `0` rather than an unknown, while the svboard side reset the
  design, drove the inputs, and never performed that initialisation. Both sides were then
  compared at the same instant, and what was reported was `x` against `0` — an initialisation
  the harness skipped, not a scheduling rule the engine gets wrong. All four pass with no
  change to the engine, each carrying a comment naming the line of the reference testbench it
  mirrors. Getting here meant reading a failed `assert_eq!` backwards once, and the first
  write-up of this finding repeated that mistake in print: `clock_time_and_edges` was said to
  need observable delta cycles on the assumption that `#0.001` at a `1 ns/1 ps` timescale
  rounds to nothing. It does not — running that fixture's own source through `iverilog` prints
  the post-nonblocking value, which is what svboard prints as well — and what the fixture
  needed was a starting `q = 0`, like the other three. Correcting that in writing matters more
  than the original claim being comfortable: the parity plan's remaining work is one
  comparison now, not three.

- **`initial #0 $display(...)` lost its `#0`.** The block header consumed the `#` and its number
  before parsing the statement, so the request for one delta disappeared and the print read
  whatever happened to be stored: two contending drivers reported `z` instead of `x`, an `inout`
  driven inside a child reported `x`, a package constant driving a combinational assignment
  reported `x`. The delay node is kept now, and `stmt_needs_time` — which already knows that a
  literal zero does not move time — is what decides whether the block is still initialisation.

- **The gap scoreboard's gate could not fail.** `make gap-check` set `SVBOARD_GAP_REQUIRED=1`,
  and the flag was checked for a missing `iverilog` and then never consulted again: regressions,
  quietly-accepted cells, crashes, cascading refusals and manifest drift printed their table and
  exited 0. It fails now, which was confirmed by lowering one probe's claim and watching the run
  go red — an understated claim counts, because a matrix that says less than the engine does is
  how a fixed defect keeps being reported as one.

- **Three probes were measuring Icarus, not svboard.** `package_scope`, `param_override` and
  `hierarchical_ref` drove their outputs with `always @(*)` on a constant right-hand side, which
  Icarus refuses to trigger ("found no sensitivities so it will never trigger") and answers `xx`.
  They drive with continuous assignments now, each carrying a comment about what the old form
  actually measured. The one that mattered: `package_scope` looked like a regression the moment
  `#0` started flushing, and was not.

- **A `?` digit in a based literal was quietly a zero.** The parser knew `4'b1?0?` was one
  token, and the value path only looked for `x` and `z` when deciding whether a literal needed
  the four-state route — so `?` fell into the arithmetic path, `to_digit` failed, and the digit
  became 0. `case (x) 4'b?1?1:` then matched a selection that had nothing in common with it.
  Such a digit is an unknown now, which is what it is in the language.

- **An unmodelled `$`-function answered zero.** `$countones(v)`, `$bits(v)` and every other
  `$`-call the engine did not know returned 0 with no diagnostic, which turns a missing
  feature into a passing check — the same trap this project already closed for user functions.
  Such a call reads unknown now, and the parser names it where it is written.
 The engine recorded that the run had finished and then executed
  the next statement anyway, so a testbench printing its closing line after `$finish` printed
  it, where Icarus stops. Found by the gap scoreboard on its first sweep.
- **A board label could crash the window.** Layout asked the signal table for the name of
  "no location" (`usize::MAX`) and panicked with an index out of bounds. It answers an empty
  name now; a label is allowed to be blank, a window is not allowed to die over one.
- **`#0` is now a flush, not a refusal.** A testbench that sets an input and prints the
  combinational result with `#0 $display(...)` had the whole `initial` block refused as
  "timed", and without the flush both svboard and Icarus printed a stale `x` and appeared to
  agree. A delay written as a literal zero now settles what the design owes and carries on;
  any delay that moves time is still refused where it is written.
- **A scratch folder with "venv" in its name could decide whether a design was buildable.**
  The apio search looked for a `*venv*` directory holding `bin/apio` in the project folder
  *and in every folder above it* — which includes `/tmp`, whose children belong to nobody. A
  temp folder elsewhere on the machine therefore made svboard claim apio was installed, picking
  the wrong Setup/Build commands; and because the search re-read the filesystem, the answer
  could change mid-question, which is the intermittency that had been hitting the CI board test.
  A differently-named venv now counts only inside the project folder; `.venv` still counts in
  ancestors, which is the workspace-hosts-the-venv case that walk exists for.
- **The notices file that ships with a binary named the previous release.**
  `THIRD_PARTY_NOTICES.md` starts its table with svboard's own version, and the 0.3.0 bump
  updated `Cargo.toml` without regenerating it. Nothing noticed because CI, unlike
  `make ci`, had no `notices-check` step — the check exists and had simply stopped being
  run. Regenerated, and it is now a CI step of its own.
- **Opening a project from the shell lost its waveform rows.** The design, tabs and view came
  back, and then a frame later the waveform panel was empty with nothing on screen to explain it.
  Startup loaded "any further files named on the command line" by looping over `self.files` — and
  installing a design writes that design's source list into `self.files`, so the folder argument
  elaborated its design a second time, and rows are addressed by signals of the design they were
  elaborated with, so all of them were discarded. The command line's own extra files are now
  captured before anything is opened, which also stops a restored session being re-elaborated for
  no reason a person can see.

- **A fold chevron sat on top of the line numbers.** The gutter reserved fixed pixel offsets —
  the number ending 10 px left of the text, the chevron centred 30 px left of it — while the
  number column grows with the editor font. At `editor.fontSize` 26 the chevrons on lines 2, 4, 7
  and 12 were drawn through the digits, and the overlap started at the default size for any file
  with two-digit line numbers. The strip is now derived from the same numbers as both columns:
  the chevron box is sized from the font (never smaller than the 16 px box it had) and placed
  clear of wherever the widest line number reaches. At 13 px the strip is within about a pixel of
  the width it had before, so the ordinary case does not move; `gutter_layout` is checked across
  sizes 8–32 and 1–5 digit counts.

## [0.3.0] - 2026-11-11
Thirty-one changes in the two days since 0.2.0, most of them about what the picture
claims: which block a syntax error points at, where a written value is allowed to sit,
what a `case` draws as, which pin the reset button drives, and what the file tree can
tell you before you open anything. And downloads, so that reading this list no longer
requires a Rust toolchain.

### Added

- **Releases you can download instead of build.** Pushing a `v*` tag now builds the artifacts
  and attaches them to the release: a portable Linux archive (`bin/svboard` with the bundled
  examples exactly where the binary looks for them, and a README naming the glibc floor
  measured off the finished binary), an Ubuntu/Debian `.deb` whose dependencies are read off
  the packaged binary with `dpkg-shlibdeps` — XCB/X11, EGL/GL, ALSA and DBus are loaded when a
  window opens rather than linked in, so they are stated as Recommends instead of Depends —
  and an `svboard.app` for Apple silicon as `.tar.gz` and `.dmg`, signed ad-hoc because there
  is no Apple Developer ID here, which is why its first launch is right-click → Open.
  `make package` runs the same packaging locally, `SHA256SUMS.txt` travels with the files, and
  the release page shows this file's section for the version rather than a box typed at
  publish time. `README.md` gains a *Prebuilt binaries* table, and AGENTS.md the release steps.
- **Several rows in the Explorer, and a drag that moves them.** Ctrl+Click adds a row to the
  selection or drops it, Shift+Click takes that row and every row between it and the one clicked
  first — in tree order, so a collapsed folder counts as its own row — and Ctrl+A takes what is
  on screen. Cut, Copy, the row menu, Ctrl+X/C/V and Delete all act on the group rather than on
  the anchor row, and a menu opened over a row outside the group collapses the group to it
  (Rename stays single-row: a name is typed into one row). Dragging a selected row carries the
  whole selection to the folder it is dropped on; grabbing an unselected row carries only it;
  Ctrl held at the drop copies instead of moving; dropping on a file row or on the empty space
  below the tree lands the rows in that folder. Everything the Paste path already guaranteed still
  holds — taken names step aside, a folder is never moved inside itself, a row dropped where it
  already is says so, and moving an open file takes its tab and unsaved buffer with it. The tree
  asks for one more frame after a move: the rows it moved were painted earlier in the same frame
  as the drop, and a pointer that has stopped moving asks for no frame of its own.
- **The view is the file's, not the last button's.** Put `top.sv` on the circuit board and
  `tb_top.sv` in the code, and switching between them — by clicking a tab, a file in the
  Explorer, or a jump from a search hit — puts back the view each was last left in. Before
  this, clicking another file in the tree dropped the board you had opened and brought the
  code back up, so looking something up cost you the picture you were reading, and opening a
  design threw whatever view you were working in away. A file you have not opened before
  keeps whatever view is already up: opening something to read one line of it is a lookup,
  not a change of scenery. The per-file views are written into the project session
  (`viewModes`), and a session written by an older svboard — with no such entry — still
  loads.
- **Half a clock cycle, when you want to see an edge.** **Shift+→** (and a second toolbar
  button, and *Simulate → Step Half Cycle*) advances to the next clock edge — rising or
  falling — and samples there. A whole cycle steps high and low and samples at both halves,
  so a falling-edge register is only ever caught in its settled state: two half steps land
  exactly where one full step lands, and everything in between becomes visible. The waveform
  panel's own half-step keys (`,`, `.`) already worked this way; the toolbar now agrees with
  them.
- **A `case` is drawn as the one multiplexer it is.** `sample.sv` is four lines of `case`
  and a reader should not have to reassemble a comparator, a constant and a two-way pick per
  arm into the single four-input pick that is actually there. Each arm's value now sits on the
  input its label numbers, the case expression sits on the select at its full width, and the
  labels are written beside the inputs they choose — the circuit synthesis builds. Holes stay
  visible: a `case` that may match nothing puts its unlabelled input numbers on the signal's
  own value (the latch it means), and a label-less `else` in an equivalent `if` ladder gets a
  `-` on its pin rather than a number it never wrote. Both spellings fold, because they are the
  same circuit and a fold applied to one and not the other would put them back in different
  pictures. What will not fold keeps the spelled-out form: a wildcard label (`4'b1z01`) is not
  an input number, and two arms out of sixteen numbers is a decoder and a mux. **Fold Case
  Multiplexers** (`layout.foldCaseMuxes`, default on) gives the arms-back version whenever you
  want the drawing to read like the source.
- **Room inside a chip is now yours to set.** Two Layout settings — `layout.innerMargin`
  (default 110) and `layout.innerPad` (default 12) — control the band a chip keeps between
  its own border and whatever is drawn in there: a leaf's schematic, or its children. That
  band is where the written port labels live, so it is also the distance between the copper
  leaving a port pin and the chips and symbols the text must not sit on; when a board reads
  cramped, the answer used to be "zoom out and squint". Raising the margin widens the chip
  and pulls its children off the labels; raising the padding drops the schematic below the
  title band and gives the copper inside room to run. The margin is a reservation rather
  than a ceiling — a port label wider than the band claims more room instead of landing on a
  child, which is the one case the old fixed constant used to lose. Both live in the
  Settings panel under Layout and both take effect without a restart.
- **A chip's port labels keep off its own copper, its children and its schematic.** The
  written name and value used to be pinned a fixed stand-off from the pin, which is exactly
  where the stub is: the text lay along its own trace, over the symbols of the gate schematic
  drawn inside the same chip, and under the label of the port above it -- and a number lying
  on a trace reads as a trace that changed shape. Each label now scores the places along the
  edge of its own chip, slid up or down and deeper into the field, against the traces of other
  nets, the child chips and schematic symbols inside them, the labels already parked, and the
  chip's own edge -- copper costliest, then a symbol, then another label, then hanging off the
  chip, since a label that has slid onto the neighbour's field is read as the neighbour's
  port. Writing along its own stub is still allowed, that is what the text is written along,
  and it stays near the pin it names. The field of traces, boxes and symbols is built once per
  board and carried on the layout, and the places are remembered until a value changes width,
  a pin moves or the board is rebuilt: panning, or a counter keeping the same number of
  digits, costs nothing. Measured on the capstone board -- 24 labels, 346 gate symbols -- the
  per-frame cost went from 27 ms to under 2.
- **A schematic writes its numbers beside the trace, not across it.** Values and signal
  names used to be pinned relative to their output pin — three pixels right, six above the
  wire — which is on the wire, and on whatever else crosses that corner: another net, the
  outline of the symbol the value belongs to, the label of its neighbour. In the counter from
  the report, `4'b0000`, `0` and `1` lay across the mux inputs and the feedback trace, and a
  number on a wire reads as a wire that changed shape. Each label now scores the places it
  could sit — along its own traces on either side, and a ring round the pin when the trace is
  too short to sit beside — against traces, symbols, the sheet edge and the labels already
  placed, worst first, and takes the least bad; it is never dropped and never left off the
  sheet, and it stays near the trace it speaks for, so a clean far corner is not chosen over
  a readable place by the wire. Geometry helpers (`seg_hit`, `hit`, `Label::rect`) are shared
  with the drawing, so the test measures the same boxes the board paints.
- **The Reset button drives the design's reset pin, the way its name says.** A design with
  nothing driving `nrst` never leaves reset: `!nrst` is unknown, so no reset branch runs, and
  an unknown register stays unknown forever — which reads as "the async reset doesn't work".
  The amber ⟲ now puts time and values back *and* pulses the pins: an `nrst`/`rst_n`/`resetn`
  is driven low, an `rst`/`reset`/`areset` high, held for a configured number of clock cycles
  (default 1, what a board does out of power-up), then released. Names are matched on
  `_`-separated segments — `por_rst_n`, `sync_reset`, `arst` read; `burst_mode` and `first`
  do not — and only one-bit top-level inputs qualify. Right-click says which pins were found
  and at which level, offers **Reset + pulse**, **Reset only**, **Hold in reset** (no cycle
  spent) and **Release reset**, and picks the hold length; a design with no such pin is told
  so plainly and the pin entries are greyed out. The length is `sim.resetHoldCycles`
  (*Simulation → Reset Hold Cycles*).
- **A Python testbench and the button now agree on which pin is the reset.** The client used
  to keep its own list of plausible names and its own polarity rule, which drifted from what
  the UI inferred. `sb.reset_pins()` asks the app (`nrst:low`, `por_rst_n:low`), and
  `sb.apply_reset()` holds what the app found — `apply_reset(signal=dut.my_rst, cycles=4)`
  still drives one named pin with an overridden level if asked.
- **A file that will not parse is reddened in the Explorer, and one svboard had to
  approximate something in is ambered.** Finding the broken file used to mean opening
  candidates until one came back with squiggles. Now the tree says it: red for syntax
  errors, amber for legal syntax the cycle-based engine has no behaviour for — a `#delay`,
  an `@(negedge clk)` inside a process, a `string` local. The two are told apart because
  they ask for different fixes, and errors outrank notes when a file has both. The tints are
  slight (both under a third opacity), so a flagged folder still reads as a folder. The
  front end grew a matching split — `diag::Report { errors, notes }` — with `check()`
  keeping its old errors-only meaning for the editor's squiggles and the board's list.
  A file open with unsaved typing is judged from the buffer, not from disk; the rest are
  read as their rows come into view, a few per painted frame (`MAX_PROBE_PER_FRAME`), and
  the verdict is cached until the file's modification time moves — so a huge tree colours
  itself without reparsing on every frame. Files in languages with no checker are left
  alone.
- **A wide value on the circuit board is written across lines, not cut off or blown up.**
  A 128-bit bus beside its pin used to be one long word, which made the chip as wide as its
  own message and pushed the rest of the board out of the view; the old compact form
  (`128'hDEAD…BEEF`) hid the middle of a number nobody had asked to shorten. A port or wire
  value wider than a byte is now broken across up to four lines of fourteen characters —
  `board.valueLines` and `board.valueWrapCols` in settings, 1 line for anyone who wants the
  old shape back — and what four lines cannot hold ends in an ellipsis that the pointer
  expands: hover the pill and the tooltip says the whole value, grouped in fours so it is
  readable and so the tooltip can break its line. A tall pill is slid back inside the chip it
  is written on rather than hanging over its corner.
- **Click a value and the Inspector goes to it.** The written text beside a pin counts as a
  click on that port, not just the four-pixel dot — aiming at a number and selecting nothing
  was the usual complaint — and the click selects the port or wire, switches the Inspector's
  scope list to the one that actually owns the signal, scrolls the signal's row into view and
  rings it, and rings the selected block at the top of the panel for as long as the click is
  recent. A hidden Inspector is not forced open. Clicking a number never changes it: toggling
  stays where it was, on the pin dot.
- Ten tests, five of the arithmetic and five of the painted board. The pure half: a wide
  value is broken across lines and reads back as the same number, an overflowing value keeps
  an ellipsis and the whole text, a byte is never broken up and `lines = 1` is the old single
  shortened line, the written text hit-tests to the port it names, and a whole value is
  grouped for reading. The painted half, driving the real board painter and clicking real
  coordinates: the lines arrive on the canvas and are not shortened when four lines can hold
  them, hovering an elided pill says the whole value, a value click selects the port without
  changing it, a hidden Inspector is not forced open, and a value that belongs to an instance
  switches the Inspector's list to the scope that owns it.
- **Tasks take arguments, and functions come back.** `task automatic run_case(input string
  name, output [7:0] got)` used to be reported as `task 'run_case' with arguments is
  unsupported`, and a call to it as `unsupported task call 'run_case'`, because svboard had no
  call frames — so the testbench in front of you is the one that reaches for it on the first
  line. There is no frame: the call becomes its own block in the caller, the actuals are copied
  into the formals, the body runs, and the `output`/`inout` formals are copied back onto the
  actuals. A `function` whose body is one `return <expr>;` — `addr_of`, the address helpers —
  is evaluated where it is called, with the actuals substituted for the formals. What needs a
  real frame (a function with locals and statements around its returns, recursion) is now
  reported **at the declaration**, and a call to it, or to a name the design never declared,
  reads **unknown** instead of the `0` it answered before: a zero can nod along with a check,
  an unknown fails it.
- **A task body that waits is said once, not shredded.** `@(negedge clk)` inside a task fell
  into the expression parser and came out as `expected ')' near 'clk'` plus two invented task
  calls; `return` in the middle of a body vanished. Both are real syntax whose *semantics*
  svboard lacks, so they are parsed, reported once as `event control inside a process is not
  modelled` / `an early return in a task is not modelled`, and the statement runs in sequence.
- **A declaration is a declaration in a procedural block, whatever the type.** `string prefix;`
  used to degrade into `unsupported task call 'string'`. A procedural local is still a 32-bit
  two-state cell, and it says so for `string` and `real`; a module-level `string` is a
  64-character field, which is long enough for the label a failing testbench prints.
- **The oscillation warning names the nets that will not settle.** `combinational simulation
  oscillates and did not settle` across a whole design is a dead end; it now lists the signals
  whose readings differ between the two identical snapshots, with their scope paths, which is
  how `always #(CLK_PRD/2) clk = ~clk;` — a clock svboard's cycle engine cannot hold still —
  identifies itself as `tb_output_stage.clk, tb_output_stage.uut.clk`.
- **The editor's right-click menu, and the word you are looking at.** Right-clicking the text
  offers **Cut, Copy, Paste** (greyed when there is nothing to act on), **Select All**,
  **Find / Replace**, **Toggle Comment** and **Go to Definition**, each labelled with the
  shortcut it repeats. **Double-click** selects the word, and every other place that word occurs
  in the buffer gets a soft box — whole words for a whole word, substring matching for a partial
  selection or an operator, case-sensitive because Verilog, SystemVerilog and Python are, capped
  at 1 000 marks, and nothing at all when the caret's word appears once. egui already moved a
  right-click's Cut/Copy/Paste keys; this is the same behaviour for a hand on the mouse, and
  `arboard` becomes a direct dependency for the one thing egui cannot do from a menu item — read
  the system clipboard, which has no event waiting for it the way Ctrl+V does.
- **The testbench console and the terminal are tabs of one panel.** Along the bottom of the
  window sits a single dock with a tab for the console and a tab for every shell, the way the
  Explorer and the search share the left dock — one header, one drag handle, one height, and
  script output readable in the same glance as the command that produced it. The **✕** on a tab
  closes that view and the dock falls back to a tab that is actually there; **Ctrl+`** still
  toggles the terminal, **Ctrl+Shift+\`** opens another shell, and opening a view from the
  activity bar, the Panels menu, a session restore or a testbench run also brings its tab
  forward.
- **The design can say what it saw.** String literals are single tokens with their escapes
  resolved at lexing, which they were not: `$error("accel_top: K = %0d exceeds the buffers", …)`
  used to lex as a `%`, a word `0d`, the word `exceeds` and a `:` — an unsupported task call,
  two more task calls after it, and a ternary colon that was really the middle of a message.
  What looked like four syntax problems in `accel_top.sv` was one missing feature. The
  `$display`/`$write` family (with the `b`/`o`/`h` siblings, `$strobe` and `$monitor`) now
  formats `%b %o %d %h %x %s %c %t %%` with widths, left alignment and `%0d`, and its lines
  land in the Testbench console tab as they happen; the severity tasks `$error`, `$warning`,
  `$info` and `$fatal` arrive in the colour of whoever said them, `$sformatf` builds the same
  text into a register, and `$finish`/`$stop`/`$fatal` end the run instead of clocking on
  past the point where the design said it was done. Unknown digits stay unknown through a
  format: `%d` of `4'b1x00` is `x`.
- **The shell cursor blinks.** A focused terminal pulses a block about once a second, and the
  character under it is re-drawn so the block does not swallow the letter it sits on; an
  unfocused shell holds a steady hollow box. A blue box that never moved read as a selection
  rather than as "your keys land here".
- **Search — files, folders and the board at once.** **Ctrl+Shift+F** opens a search dock
  in the left panel, which is now one panel with two views (Explorer and Search) the way an
  editor's side bar is shared. Whatever is selected in the editor goes into the box as the
  query. A query is a word or a regex, with match case, whole word and a `board` switch;
  the scope is the project, the folder the Explorer is looking at, the sources of the design
  on screen, or the open tabs, and include/exclude globs (`*.sv rtl/`, `target/ *.vcd`) narrow
  it further. Unsaved buffers are searched, so a file that has never been written is still
  found. Results group by file with `line:col` and a preview of the line with the match
  marked; click one and the caret lands on the match, **Enter** and **Shift+Enter** step
  through everything found, board parts included. The same query marks up the circuit board:
  chips, pins, nets and logic blocks are ringed where they are drawn and each gets a callout
  box with a leader line back to it, laid out so the boxes stay inside the picture, off the
  part they name and off the minimap — and clicking a box selects the part it names instead of
  whatever is drawn under it. The Explorer's menus offer **Find in Folder…** for the folder you
  clicked. Costs are capped (3 000 files, 1 MiB each, 2 000 matches, 200 per file), typing is
  debounced, and the walk runs on a worker that is dropped the moment the query changes.
  `regex` 1.13 joins the dependencies for this; `THIRD_PARTY_NOTICES.md` was regenerated.
- **The editor shows the invisible part of a line,** which is what a port list, a pin map
  and a register table are aligned by: spaces as faint dots, tabs as dashes with an arrow,
  a faint rule at every level of indentation, and a margin rule at each column of
  `editor.rulers`. `editor.renderWhitespace` chooses how much is drawn (`none`,
  `boundary`, `all`, `selection`), `editor.tabSize` sets the width of a stop and of one
  indent level, and `editor.insertSpaces` decides whether Tab types spaces or a tab
  character — Enter opens a block at the same width and Shift+Tab takes one level off.
- **The circuit board routes wires the way a reader follows them.** A trace no longer
  cuts across the modules it is passing. Every candidate route is scored — crossing a
  module costs most, riding a module's border next, lying on top of another net's trace
  after that, then length and bends — so what gets drawn normally runs around the outside
  in the channels between chips. A `sel` feeding a mux on the far side arrives along the
  top of the board instead of through two modules that have nothing to do with it. Two
  nets are also never drawn on one line, between chips and inside a leaf chip alike,
  where the port stubs used to re-use the same column.
- **A bus says how wide it is,** in the notation digital diagrams use: a tick across the
  trace and the bit count, once per net rather than once per branch. Hovering a trace
  names the range as well as the net — `net — dout [7:0] · 8 bits`.
- **Connections are marked, crossings are not.** Where one net's own traces join, a dot
  says *connected*; where two nets merely cross, nothing is drawn, which by the same
  convention says they are not connected.

### Changed

- **Running a testbench leaves the middle of the window alone.** Run / **Ctrl+R** used to switch
  the centre view to the circuit board — "watch the circuit while the script runs" — which reads
  as the editor being taken away mid-edit. The console that receives the script's output comes up
  instead, on its tab, and the board stays wherever it was; **Alt+B** puts it beside the code when
  watching it is what you want.
- **The borrowed Verilog is gone; `examples/verilog/` replaces it.** The eleven sources under
  `examples/upstream/` had been copied out of public GitHub repositories during development,
  mostly without recording where they came from, three of them carrying another person's name
  and course number and none of them carrying a licence. `examples/verilog/` now holds eleven
  files written from the module interfaces instead of from someone's source — same module, port
  and parameter names, same awkward coverage: non-ANSI port lists, gate primitives with named
  wire intermediates, a `case` whose default drives `x`, part-select writes into a vector
  output, two unrelated modules named `mux4` joined by a sliced select and positional
  connections, parameters used in port widths with tasks called from a `case` and `#1` on the
  assignments, `inout` buses released to `z`, a `not` primitive driving a second output, one
  sensitivity list carrying two different edges, an `` `include `` that pulls a second candidate
  definition of a module another file instantiates, and the traffic-light controller with
  `` `define ``, `casez`, `always @*` and `#1` inside it. They are svboard's own, so
  `examples/verilog/README.md` explains what each file is there to exercise and
  `LICENSE_AUDIT.md` keeps the record — with hashes — of what was removed and why.
  `cargo test example_parity -- --ignored`, which runs these sources through Icarus Verilog and
  compares values, passes and fails identically before and after the swap (18 passed, the same
  seven accepted timing failures), so the front end is still being judged on the same things.
  The `export-ignore` rule in `.gitattributes`, the `examples/upstream` exclusion in
  `make install`, and the packaging warning in `LICENSE_AUDIT.md` all went with it.

### Fixed

- **A `case` on a wide select stopped being drawn as "is the select nonzero".** The schematic
  fed the case *expression* through `pred` — an OR of its bits when the select is wider than
  one — and merged every arm under that single bit. So `case (sel)` on a 2-bit `sel` drew one
  wide mux, no comparator anywhere, none of the arm labels, and four arms nobody could tell
  apart, while the `if (sel == 2'b00) … else if …` version of the same multiplexer drew three
  comparators, three constants and a chain of picks. Same logic, two different boards, and the
  `case` one was the lie: the simulator had always compared the case expression against each
  arm's labels, in order, and taken the default when none matched. Each arm now gets its own
  `==` against the case expression (an arm written `2'b00, 2'b10:` gets the OR of two
  comparisons), and the arms chain into picks exactly as the `if` ladder does — so the two
  spellings draw the same thing. A `case` whose arms cover nothing extra still ends against the
  old value of the signal, because that is what an incomplete combinational `case` means.
  `wildcards` remain unwritten: `casez`/`casex` reach the schematic as a plain `case`, so a
  `4'b1z01` label is drawn as an ordinary equality.
- **An unclosed block says which block, and stops inventing tasks.** A `//` comment that
  runs past the end of a line — what happens when a file is pasted out of a document — can
  swallow the statement and the `end` that closes a `begin`. The report on such a file said
  `expected 'endmodule' to close module 'mux_case'` on **line 1**, `expected ':' near end of
  file`, and `unsupported task call 'endcase'`: it blamed the header and the end of the file
  for a mistake made in the middle, and read a keyword as a call to a task named after it.
  A `begin` or `case` that runs to the end of the file is now reported at **its own** `begin`
  / `case` — which is where the missing `end` has to be written — with a note that a same-line
  `//` can hide the `end` that was meant to close it; a closer with nothing to close (`endcase`,
  `endfunction`, `endtask`, `join*`, …) is reported as the syntax problem it is instead of
  becoming an identifier; and a module whose body lost its own closer is not also reported as a
  missing `endmodule`, which is the same mistake counted again. Verified against Icarus on the
  reported file: both reject it, both for the same reason, and the corrected file is clean in
  both.
- **The welcome card keeps its margins.** An empty window's "Open folder…", "New design…"
  and the rest sat flush against the edge of the middle panel, and at wide sizes their rows
  ran the full width of the window. The card now keeps padding at every width and its text
  wraps inside it.

## [0.2.0] - 2026-11-09

Seven days of work after the first release, most of it spent on the parts that were
still a first draft: the waveform panel, the editor, the Explorer, and the questions a
newcomer asks an empty window.

### Added

- **A card for an empty window.** A fresh window used to open showing a design nobody
  had chosen (the bundled counter, whenever the working directory happened to be the
  source tree) or a blank canvas. It now asks what you want: open a project folder,
  open one design, write a new one from a starter module, load the bundled counter, or
  go back to a recent project — plus a sentence on where the Explorer, the board and
  the Inspector are. It disappears the moment anything is on screen. **New design…** is
  in the File menu as well.
- **Formal releases.** `CHANGELOG.md`, a git tag per release, and a build that reports
  its tag (`about::BUILD.release()`, `--version`, the About window).
- **A licence for the project** — dual MIT or Apache-2.0 — with the boundary around
  third-party material made explicit: `tests/capstone/picorv32/` stays ISC with its
  upstream notice, `examples/upstream/` holds the borrowed Verilog that is *not* under
  svboard's licence, and `THIRD_PARTY_NOTICES.md` (generated by `tools/notices.py`)
  carries the crate and font licences the distributed binary needs.
  [LICENSE_AUDIT.md](LICENSE_AUDIT.md) records what was checked and what is still open.
- **Waveforms as a panel of traces**, not a value table: a watch list with a signal
  browser that reaches any scope and watches everything a filter matches, value-change
  events with a time axis, zoom, a ruler you can drag, a second ruler to measure from,
  a box to type a time into, search a value across every row, per-row name/colour/base/
  invert saved with the view, rows reordered and renamed.
- **VCD both ways**: svboard writes the file its own Build/Run buttons have always
  produced, and reads one — its own or another tool's — so a dump from `vvp` or a
  colleague opens where the debugging already happens. The export is checked against
  Icarus rather than against itself.
- **Saving and restoring the state of the design** (`src/state.rs`, format
  `svboard-state-1`): a checkpoint in memory, a state file on disk, and a VCD as the
  door in from another tool. Entries are hierarchical names (`counter.q`,
  `valdemo.u_ram.mem`) so a file survives renaming signals and re-elaboration, and a
  file from another design is refused by name before anything is written.
- **Following a declaration**: Ctrl+Click a name — in the editor or a chip on the
  board — or F12, and it opens the source that declares it, scrolling to the line. The
  names that really jump underline while Ctrl is held; the ones that would go nowhere
  stay plain. Declarations in files you never opened are found by indexing the
  project's own sources.
- **Editor**: split panes right/down with focus keys, tabs you can drag to reorder or
  drop into the other pane, find and replace, go to line, comment toggle, indent,
  duplicate line, move line, word wrap, fold regions with a `… n lines hidden` mark you
  can click to open, and both halves of a matched pair — `( ) [ ] { }`,
  `begin`/`end`, `case`/`endcase`, `module`/`endmodule`, … — boxed while the caret is on
  either one.
- **Explorer**: inline rename and file creation with a file-type picker, right-click
  actions per row, cut / copy / paste (a move reopens the tab under its new path and
  keeps the unsaved buffer, the diff baseline and the fold state), a filter box,
  horizontal scrolling, and going up out of the project folder with the tree following
  the browse position.
- **Panels menu** for every docked panel and the status bar, a **Simulate menu** (run /
  pause / step / run to a time / reset / run the design's testbench / checkpoint),
  a split view with code beside the circuit render, and a status-bar setting.
- **Values in the base you work in**: auto / bin / oct / dec / signed / hex / ascii for
  read-outs, the Inspector edit box and the group editor, with the number converted —
  not merely redrawn — when the base changes, and a too-wide value reporting what it
  lost rather than silently cutting it.
- **Board definitions and one-click builds**: MicroPhase A7-Lite definition, pin-map
  panel, `.xdc` written for you, `apio` build/deploy, and a starter `apio.ini`.
- **Capstone** (`--capstone`): a pinned PicoRV32 SoC simulated against an
  independently written RV32I/RV32M oracle, with provenance and hash checks, tiers, and
  fixtures that say what a difference means.
- Packaging: `make install`, `make desktop` (a `.desktop` entry and sized hicolor
  icons, which is what puts the logo in a Wayland taskbar), `run.sh` self-building
  launcher, `make uninstall`.

### Fixed

- A parent **output** port wired straight to a child's output port drew no wire at all:
  both ends were counted as drivers, so nothing looked like a load
  (`simple_logic_unit.sv`'s `local_mux.y` never reached the top-level `y`).
- An **array element named through its parent** addressed the wrong cell: the path entry
  that selected the cell was applied again as a bit offset, so `tbl[1]` held `tbl[1]`
  shifted by one.
- Dragging editor tabs had been built with egui's drag source, which took clicks from the
  tab's own children: the right-click menu never opened and the ✕ stopped closing the
  tab.
- **Open Recent** listed a count and did nothing: its entries were built in the frame
  after the click, so the list existed for one paint and nothing in it was ever clickable.
- Restoring a saved state left waveform rows holding events from *after* the restored
  instant, so the timestamps ran backwards; a restore now rewinds the rows it invalidates.
- Saving an HDL source while the design was running, or with another design source
  unsaved, used to redraw the board from a mix of saved and unsaved code; the decision
  is now one function with a stated reason for every answer.
- Simulation parity work along the way: non-blocking-assignment scheduling, `#`-delay
  handling in the cycle engine, resolved/x handling on shared buses, and timescale
  handling in `include`d files.

### Changed

- An empty window starts empty. The bundled counter is one button on the welcome card,
  found wherever it actually lives — including the data directory `make install` fills.
- `make install` copies the bundled examples to `$PREFIX/share/svboard/examples` (so a
  launcher-started svboard can offer them), skips `examples/upstream`, and puts the licence
  texts and `THIRD_PARTY_NOTICES.md` next to them. `make ci` now checks the notices file is
  up to date with the dependency graph, and `rust-version` is declared as 1.87 — which is
  what the code already uses.
- Saved state and saved *workspace* are different things and stay separate:
  `session.json` is how you had the window arranged, `state.rs` is what the design holds.

## [0.1.0] - 2026-11-01

The first working whole: a SystemVerilog front end (lexer, preprocessor, parser, elaborator),
a cycle-based two-state simulator with `always_ff` / `always_comb` / `always_latch`, and the
circuit-board render — module chips, ports, gates, registers, muxes and wires you can pan,
zoom and dive into — in an egui window. Plus the first editor, the file list, the Inspector,
`.py` testbenches talking to the running design through the `svboard` Python SDK, Verilog
filelist handling, and the theme/settings foundation.
