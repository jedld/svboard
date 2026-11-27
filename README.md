<p align="center">
  <img src="svboard.svg" width="132" alt="svboard logo: a chip with pins, in the program's own colours">
</p>

<h1 align="center">svboard</h1>

<p align="center"><strong>Interactive SystemVerilog circuit-board visualizer and simulator</strong></p>

<p align="center">
  <a href="#what-you-see-here-that-a-batch-simulator-does-not">What it shows</a> ·
  <a href="#how-it-compares-with-icarus-verilog">Icarus, honestly</a> ·
  <a href="#quick-start">Quick start</a> ·
  <a href="#prebuilt-binaries">Prebuilt binaries</a> ·
  <a href="#the-ui">The window</a> ·
  <a href="CHANGELOG.md">Changelog</a> ·
  <a href="https://github.com/jedld/svboard/releases">Releases</a>
</p>

<p align="center">
  <img src="assets/screenshots/board.png" width="1000" alt="The svboard window: a hierarchical 16-input multiplexer drawn as a circuit board, Explorer on the left, Inspector on the right">
</p>

<p align="center"><sub><code>examples/verilog/16by1_hier.v</code> — sixteen inputs, five 4-input multiplexers,
one output. The chips are the modules the elaborator made, the ticks on the traces are the bus widths, and the
wires go <em>around</em> the chip in the middle instead of through it.</sub></p>

`svboard` reads a synthesizable SystemVerilog design — `.sv`/`.v` files or a `.f` filelist —
elaborates the whole module hierarchy, and lays it out like a **printed circuit board**: chips
inside chips, pins along the edges, buses marked once with their width, traces routed around the
modules they only pass through. The drawing is derived from the elaboration rather than annotated
onto the source, so what you are looking at is the multiplexers, registers and gates the front end
found — and their values change while the design runs.

It is a native Rust program ([egui/eframe](https://github.com/emilk/egui)) with its **own
preprocessor, lexer, parser, elaborator and cycle-based simulator**: no Verilog toolchain has to be
installed for it to work. Around the engine sits an IDE-shaped window — project browser, tabs,
search across files and across the board, an integrated terminal, waveforms, an Inspector, and
sessions that put a workspace back exactly the way you left it.

It is not a synthesis tool, not a formal tool, and not a replacement for a simulator with an event
scheduler (see [Icarus, honestly](#how-it-compares-with-icarus-verilog)). What it gives you is the
thing those tools don't: the circuit the code describes, on screen, live, about twenty seconds
after you open the file — and a way to drive it without writing a testbench first.

## What you see here that a batch simulator does not

The figures below are screenshots and exports from the program in this repository, taken by
[`tools/screenshots.py`](tools/screenshots.py): it starts svboard on a private X display with a
throwaway project built from real files under `examples/`, sends real key and mouse events through
XTEST, and grabs the window. Nothing is drawn on afterwards, and there is no screenshot mode — the
scenes are staged with the same session file the program writes for itself, so a picture of a
counting counter means the keys in that scene made this build count. `make screenshots` reruns it;
the scenes are also in [AGENTS.md](AGENTS.md) as the project's documentation convention.

### Source and board of the same design, at the same time

<p align="center">
  <img src="assets/screenshots/split.png" width="1000" alt="The middle panel split: 16by1_hier.v source on the left, its circuit board on the right">
</p>

<sub>**Alt+B** splits the middle panel; **Alt+Shift+B** moves the board to the other side. The view belongs to
the file, not to the last button pressed: `16by1_hier.v` left in split view comes back in split view when you
switch tabs, and a file you have never opened keeps whatever view is already up. **Ctrl+Click** a module name in
the source to jump to its declaration; **Ctrl+Click** a chip on the board to open the source that declares that
module type, beside the board you were looking at.</sub>

### The circuit the code became — including what synthesis would make of a `case`

<p align="center">
  <img src="assets/screenshots/muxfold.png" width="620" alt="A decoder drawn as one large multiplexer with its select values labelled on the inputs">
</p>

<p align="center"><sub><code>examples/verilog/2by4.v</code>, exported with <code>--export --light</code>. A four-arm
<code>case</code> with a default is drawn as the one multiplexer it is, with the select values written on the inputs
they choose between and the constants beside them — and the <code>7</code> symbol at the right is the seven-segment
display the example drives.</sub></p>

The same drawing rule applies whether the design says `case (sel)` or `if (sel == 2'b00) … else if …`: both fold to
one multiplexer, because that is what the circuit is. Turn **Layout → Fold case multiplexers**
(`layout.foldCaseMuxes`) off and you get the spelled-out comparators instead, which is the other thing you
sometimes want to see. An incomplete `case` keeps its holes: an input with no arm driving it is marked `-` and
holds the signal's own previous value rather than inventing a zero. A `case` that isn't a multiplexer — wildcards,
sparse labels, several lvalues per arm — refuses to fold rather than drawing one misleading giant mux.

Inside a leaf chip, svboard draws the gate-level schematic the design elaborated to:

<p align="center">
  <img src="assets/screenshots/adder.png" width="700" alt="A full adder drawn from two XOR gates, two AND gates and an OR gate, with the intermediate nets named">
</p>

<p align="center"><sub><code>examples/verilog/full_adder.v</code>: primitives and continuous assignment, with the
carries named after the nets the source names. Written values, net names and pin labels are <em>placed</em> — the
layout solver keeps them off the trace they describe, off the symbol they belong to, off other labels and off the
sheet edge, and gives up in the honest direction when there is nowhere clean to put one.</sub></p>

### State history, in the window

<p align="center">
  <img src="assets/screenshots/waves.png" width="1000" alt="The waveform panel with clk and a 4-bit bus, the Johnson counter's gate schematic inside its chip, and the Inspector listing signal values">
</p>

<sub>The waveform panel records as you step or run: rows for as many bits or buses as you like, each with its own
base (binary, hex, signed, ASCII), optional inversion, alias and colour; a cursor that reads the value at the
pointer; markers, edge jumps, and search that lands on the edge where a signal first changed. Rows are addressed
by <em>signal name</em>, which is what lets a project reopen, a session reload and a saved-state
restore put the rows back. A design that is re-elaborated is a different design, and the live rows
go with it — that is honest, not a loss — so the panel keeps them by name for the way back.
The panel also reads VCD — including one written by Icarus — so an existing dump is a waveform you can inspect
without a second program.</sub>

### Drive the design from the keyboard

<p align="center">
  <img src="assets/screenshots/run.png" width="1000" alt="The counter design running: waveform rows, the Inspector listing counter8.en, and the status bar naming the pin the last key pressed">
</p>

<sub>The bottom-left status line reads `counter8.en = 1 (en — the pins of the scope on screen are 1 to 9 in order)`:
**1**–**9** throw the one-bit inputs of the scope currently on screen, in the order the board lists them, and the
status line says which pin it moved. **Space** runs and pauses, **→** steps a full clock cycle, **Shift+→** steps
half a cycle — one edge, so you can watch the falling edge of the clock too. The **Reset** button does more than
clear state: it finds the reset pin the design's own names imply (`nrst`, `rst_n`, `por_rst_n` active low; `rst`,
`areset` active high), drives it to its active level, holds it for as many cycles as you asked
(**Simulation → Reset Hold Cycles**), and releases it — which is the difference between a counter that starts at
zero and a counter stuck at `x` because nothing ever resolved its reset.</sub>

### Everything else that is not a simulator

- **Sessions.** A project folder keeps `.svboard/session.json`: open tabs, the design filelist, which
  view each file was left in, panel visibility, the selected FPGA board, the waveform watch list by
  name, terminal working directories, step rate. Reopening the folder — from **File → Open Recent**,
  by dragging it onto the window, or by `svboard ~/proj` — brings the workspace back as it was.
- **Save and restore the state of a running design** (`svboard-state-1`), by signal name rather than by
  index, so a restore still means something after the source changed; and a VCD's time-step as a way *in*
  from someone else's simulation.
- **Search that covers both halves**: one query over files (plain or regex, case, whole word, include/exclude
  globs, unsaved buffers included) and the same query over the board, where matches become callouts.
- **Python testbenches**: `import svboard` and drive the same engine the window shows — set pins, step
  cycles, read values, dump waves, assert in Python — with no C PLI and no recompilation. See
  [Python testbenches](#python-testbenches).
- **FPGA board support**: board definitions in JSON, pin constraint and `apio.ini`/XDC scaffolding,
  on-board I/O widgets, and Build/Deploy buttons that shell out to `apio`.
  See [FPGA board support](#fpga-board-support).
- **Export the circuit as SVG or PNG**, headlessly: `svboard --export out.svg design.f`. The two
  light-background figures above came out of that command; the SVG is the same layout the window draws.
- **An editor you can actually read code in**: syntax errors marked where they are (and reddening the file
  in the tree before you open it), folding, matching pairs, same-word marks, whitespace and ruler settings,
  git change gutters, git verdicts on every Explorer row (untracked / changed / clean), split panes,
  drag-reorderable tabs, an integrated PTY terminal, and VS Code-shaped settings in JSON.

## How it compares with Icarus Verilog

Icarus is the reference this project measures itself against — CI runs the same RTL through both — so the
comparison is not a guess.

| | `iverilog` + `vvp` | `svboard` |
|---|---|---|
| What you get out of a run | a VCD you open in another program | the circuit, drawn, with live values, in the window |
| See the multiplexers, registers and gates an `always` block became | ✗ | ✓ (including folding a `case` to the one mux synthesis builds) |
| Throw an input, step a clock, hover a wire, zoom into a child module | ✗ — it is a batch tool | ✓ toolbar, keys, half-cycle steps, Ctrl+Click between source and board |
| Waveforms | dump one, open it in GTKWave | ✓ in-window rows with history, markers, search, cursor read-outs; VCD in **and** out |
| Resume a simulation where it was | ✗ | ✓ saved state, or a VCD position |
| Workspace state (tabs, panels, watch list, view per file) | ✗ | ✓ sessions |
| Scripting the run | PLI/VPI C modules, or `initial` blocks | ✓ Python against the engine directly |
| FPGA project niceties (pin maps, `apio.ini`, XDC, Build/Deploy) | ✗ | ✓ |
| `#delay` processes, event regions, `always @(posedge clk) #1`, absolute time | ✓ | partly — a `#` in a clocked process of a module with a `timescale` suspends that process and the clock advances around it, and time is exact integer femtoseconds; what is missing is the *region* structure (no observable delta between active and nonblocking) and the delays that are not scheduled at all: in a level-sensitive process, inside a loop, or in a module with no time unit |
| Four-state resolution: a floating bus reads `z`, two drivers fighting read `x` | ✓ | ✓ for a resolved bus — a floated bus reads `z`, one strong driver wins, two disagreeing drivers read `x`, and the differential fixtures for all three pass; what is missing is driver *strength* (`wired_or`, weak drivers) and `specify` delays |
| Verilog/SystemVerilog breadth | large, with its own SV gaps | a smaller synthesizable subset; what is not modelled is **reported**, not quietly approximated |
| Speed on a large design | compiled to bytecode | an interpreter; sized for the designs you are trying to understand, not for an overnight regression farm |

Where the gaps are known they stay in the test suite instead of being deleted from it:

- **A scoreboard for what is still missing, run against Icarus.** `make gap` takes 44 small
  designs — one per language construct — hands the same file to Icarus and to svboard, and
  classifies each: modelled, refused where it is written, approximated with a warning, or
  accepted in silence with a different answer. The last of those is the only really dangerous
  one, and the count is in the open because the file is: today **25 modelled**, 1 modelled with a
  note, 9 refused, 5 approximated, 4 with no oracle (Icarus 12 cannot compile them either), and
  **none answered quietly**. The claims live in `tests/gap/gap.json`, and a claim that drifts in
  either direction fails the run — the matrix is a gate now, not a table. The eight cells that
  were silent when the scoreboard was written became eight fewer excuses for the engine: some by
  modelling what the construct does (`$countones` and friends, `casez`/`casex`, `#0` at the head
  of an `initial`, positional parameter overrides, references into a child instance), the rest by
  refusing or noting the construct where it is written so no plausible value is printed for it.
- **Differential parity against Icarus.** `make parity` runs authored RTL and stimulus through Icarus and
  through svboard and compares the normalized traces sample for sample; seven fixtures in the fast tier and
  fifteen in the extended tier (elaboration and generate, packages, composition, signed cast context, X
  propagation, type gaps…). **A skip is a failure** — if `iverilog` is missing the run fails rather than
  quietly passing.
- **A CPU as the capstone.** `make capstone` runs 24 fixtures on pinned, unmodified
  [PicoRV32](tests/capstone/README.md) RTL: an RV32I baseline, a 276-word program, RV32M twice (one with an
  idle external co-processor attached), bus wait states, reset during execution, compressed instructions,
  interrupts, PCPI against a co-processor that is slow and one that says nothing at all, and an unimplemented
  instruction caught or ignored depending on one parameter. Each fixture is reported at three layers that are
  never merged: RTL parity with Icarus, the program's own self-check, and an architectural oracle where one
  exists. The second layer is there because agreement is not correctness: a fault injected into the
  co-processor left `rtl-parity=PASS` on both engines and was caught only by the self-check.
- **Bundled-example comparisons** are a separate, deliberately harder suite: plain Verilog-2001 written to be
  awkward (see [the bundled examples](#the-bundled-verilog-nobody-wrote-for-svboard)). Currently **24 of the
  25** agree. The cases that used to fail on four-state resolution — a floated bus read as `0` instead of `z`,
  contended drivers producing a Boolean instead of `x`, a chain four scopes deep with no clock — now pass, as
  do the timed ones (a fractional `#(10.5)` read between the active and nonblocking regions, a `#10` process
  that crosses a clock edge, a `100 ns` trace sampled every 10 ns). The one that does not is `tlfsm.v`, whose
  40-cycle trace depends on *when a level-sensitive process is re-entered*; it stays in the suite as a
  written-down record of that gap, with what it needs named in `SIMULATION_PARITY_PLAN.md`.
- **`cargo test`** is 721 unit and GUI tests (25 of them the Icarus comparisons, which need `iverilog` and are
  skipped unless a suite asks for them). The GUI tests drive the real widgets — menus, tabs, drag, the tree —
  through egui, which is why the label-placement and layout rules above are enforced by assertions rather than
  by someone looking at pictures.

## Contents

**Getting it** — [Quick start](#quick-start) · [Prebuilt binaries](#prebuilt-binaries) ·
[Build](#build) · [The bundled Verilog nobody wrote for svboard](#the-bundled-verilog-nobody-wrote-for-svboard) ·
[Run, and what the command line does](#command-line)

**Using it** — [The UI](#the-ui) · [A reset that is actually driven](#a-reset-that-is-actually-driven) ·
[How the picture is derived from the Verilog](#how-the-picture-is-derived-from-the-verilog) ·
[How wires are routed](#how-wires-are-routed) · [Waveform inspector](#waveform-inspector) ·
[Choosing the base a value is shown and typed in](#choosing-the-base-a-value-is-shown-and-typed-in) ·
[Saving and restoring the state of the design](#saving-and-restoring-the-state-of-the-design) ·
[Searching](#searching--the-project-a-folder-and-the-board) ·
[Integrated terminal](#integrated-terminal) · [Sessions and Open Recent](#opening-projects--sessions--open-recent)

**Language and engine** — [Supported SystemVerilog subset](#supported-systemverilog-subset) ·
[Simulator model](#simulator-model)

**Extending it** — [Python testbenches](#python-testbenches) ·
[FPGA board support](#fpga-board-support) · [Settings](#settings-json--vs-code-style-configuration) ·
[Source layout](#source-layout) · [Development, parity and measurement](#development) ·
[Licence](#licence)

## Quick start

The easiest ways to launch:

```sh
cd svboard

./run.sh                     # auto-builds if needed; an empty window shows what to open
./run.sh examples/examples.f   # open a specific filelist / source
make run                     # same thing through the Makefile

# install so it can be started from your app menu (GNOME/KDE):
make install                 # puts the binary in ~/.local/bin/svboard
make desktop                 # adds a "svboard" launcher + icon to the menu
```

Started with nothing to open, svboard shows a card instead of a blank canvas: open a
project folder, open one design file, write a new design from a starter module, load the
bundled counter, or jump back to a recent project — with a line on where the Explorer,
the board and the Inspector are. It disappears as soon as anything is on screen, and
**File → New design…** does the same thing from a window that already has something open.

`make install` + `make desktop` are reversible with `make uninstall`. The
desktop entry points at `run.sh`, so it keeps self-rebuilding when sources
change. Override the install location with `make install PREFIX=/usr/local`.

That launcher is also what puts the **svboard logo in the taskbar**. The window
sets its own icon from `assets/icon.rgba` (which is what X11 shows), but a
Wayland session looks the window's app id (`svboard`) up in an installed
`.desktop` file — with none installed it draws its own generic icon no matter
what the program asks for. `make desktop` installs the entry plus raster icons
in the hicolor theme (`assets/make-icons.py` scales them from the same artwork),
and the entry's `StartupWMClass` matches the app id. Log out and back in if the
icon does not change by itself.

Other Makefile targets: `build` (release), `debug`, `check` (headless
elaboration self-test on the bundled examples), `package` (the downloadable artifacts
for this host), `clean`. Extra GUI args go through `ARGS`
(`make ARGS=examples/verilog/tlfsm.v run`).

## Prebuilt binaries

[Releases](https://github.com/jedld/svboard/releases) carry three shapes, built from the
same tag the binary reports:

| file | what it is |
|---|---|
| `svboard-<ver>-linux-x86_64.tar.gz` | portable Linux build: unpack, run `bin/svboard`. The `README.md` inside names the glibc floor, measured off the finished binary. `./install-desktop.sh` adds a menu entry pointing at wherever you unpacked it. |
| `svboard_<ver>_amd64.deb` | Ubuntu/Debian: `sudo apt install ./svboard_<ver>_amd64.deb`. The dependencies are read off the binary (`dpkg-shlibdeps`); the windowing/audio libraries load when a window opens, so they are Recommends rather than Depends. |
| `svboard-<ver>-macos-aarch64.dmg` / `.tar.gz` | `svboard.app` for Apple silicon, signed ad-hoc. The first launch needs **right-click → Open**: there is no Apple Developer ID on this build, which is what Gatekeeper is objecting to. |

`SHA256SUMS.txt` sits beside them. The release notes on the page are the CHANGELOG section
for that version — the same text, not a second copy written at publish time.

Two things about those files are stated rather than assumed. The glibc floor travels with the build
host, because it is measured off the finished binary: the 0.4.0 archive says **GLIBC 2.39** (built
on an Ubuntu 24.04 desktop) where 0.3.0's said 2.35 (built on `ubuntu-22.04`) — a narrower set of
machines, and the only way to know is that the number is printed inside the archive. And the macOS
pair needs a macOS runner: when the workflow cannot get one, a release ships the two Linux files
built by `make package` and the page says so, rather than a release with a hole in the middle of the
table above.

## Build

```sh
cd svboard
cargo build --release        # or: cargo run
```

## The bundled Verilog nobody wrote for svboard

[`examples/verilog/`](examples/verilog/) is eleven plain Verilog-2001 sources — basic
gates → adders, muxes, a decoder; D flip-flop; Johnson & ripple counters; a clock divider;
a programmable counter; and a traffic-light FSM — chosen and written to be awkward:
non-ANSI port lists, positional port connections, two unrelated modules named `mux4`,
back-tick macros, `` `include ``, `always @*`, `casez`, `inout` buses released to `z`, and
`#delay`. They are included specifically so the engine is judged on Verilog nobody designed
for it, and the README in that folder records which feature each file exists to exercise.

They are **svboard's own, under svboard's licence**, each written from a module's interface
rather than from someone's source. They replace a set of files copied out of public GitHub
repositories whose provenance was mostly never recorded; that set has been removed from the
repository and [LICENSE_AUDIT.md](LICENSE_AUDIT.md) keeps the record of what it was, with
hashes, and why it had to go. `examples/cntclk.v`, beside them, is the same kind of
clean-room source: an independently written stand-in for a module those designs instantiate
but which could not be found. Load any single file, or the whole set:

```sh
cargo run --release -- examples/verilog/16by1_hier.v  # hierarchical mux, positional ports
cargo run --release -- examples/verilog/tlfsm.v       # `define macros, always @*, #delay
cargo run --release -- examples/examples.f     # bundled sources; mux16 is the selected top
```

Browse them in the UI via the project panel (open folder = `examples`).
The set contains two different modules named `mux4`; `examples.f` lists
the definition used by `mux16` first, which is the one that file list resolves.
The other definition is in `4by1.v`, although automatic top selection currently
chooses `mux4_t` for that file.
`onehzclk.v` and `tlfsm.v` require a `cntclk` module. The original was not
found; `examples/cntclk.v` is an independently written replacement, not a
verified reconstruction. The callers indicate a loadable counter with a
bidirectional value bus, a clock output, and a zero indication; `onehzclk`
describes a half-period of `COMPARE + 1` input cycles. They do not specify
the counter's exact reset, reload, or zero-indication timing. A search of
public GitHub code found another copy of the
[traffic-light caller](https://github.com/jitendra-bhandari/LLM-Aided-Testbench-Generation-for-FSM/tree/main/FSM92)
but no matching `cntclk` implementation.

The replacement's explicit contract is: an active-low asynchronous reset
clears the count, saved period and clock; a rising edge with load asserted
loads and saves the external bus value and clears the output clock; otherwise
the count decrements, or reloads and toggles the output clock when already
zero. The zero output is high while the count equals zero. The bus is released
during load and otherwise drives the current count. A saved period `N` therefore
produces an output-clock half-period of `N + 1` input edges; `N = 0` toggles on
every non-load edge. This chosen behavior is not proof of equivalence to the
missing original.

The optional Icarus differential checks for the examples require `iverilog` and
`vvp` on PATH and run with `cargo test example_parity -- --ignored --nocapture`.
The traffic-light comparison currently fails because its trace depends on when a
level-sensitive process is re-entered, which is the half of the event work that
needs sensitivity lists. The clock divider comparison uses the replacement above
and a reduced period.
The resolved-bus fixtures that used to fail now pass: an undriven bus reads `z`,
and two disagreeing strong drivers read `x` rather than a Boolean or a level.
Passing cases compare specified initialized observations, not every possible
input, tri-state bus, delay, or asynchronous behavior — which is why the
harness performs the same `dut.q = 0;` initialisation the reference testbench
does: four of the six comparisons once blamed on the engine were that the two
sides were not comparing the same starting state. Clocked comparisons sample
both simulators with the clock high, after the rising edge; a fixture also
checks the preceding falling edge. Edge events follow the four-state rule
measured against Icarus across all sixteen transitions: `x -> 0` and `z -> 0`
are negedges, `0 -> x` and `0 -> z` are posedges, and `x -> z` is no edge — so
an async reset driven low from an unknown start is a falling edge and resets
the design. The simulator still has no timed event scheduler, so this is not an
absolute-time comparison. Of the bundled-example comparisons, one does not
match: the traffic light's `#1` inside an `always @*`. A level-sensitive process
now has a real sensitivity list — it is re-evaluated when something it reads
moves, not on every pass of the settle loop — but it is still re-evaluated
*from its inputs* rather than resumed mid-body, so a `#` inside one cannot wait.
The missing half is remembering which of its inputs moved while it was blocked,
which is the starred-event rule the LRM states. That is the remaining item in
`SIMULATION_PARITY_PLAN.md`. The regular
`cargo test` does not require Icarus and reports these checks as ignored;
`cargo test example_parity -- --ignored` runs them, and currently measures
24 passed / 1 failed.
An additional clock-only differential fixture compares femtosecond timestamps,
signal widths and values before clock edges and after updates settle. This
does not validate delayed processes or arbitrary timed stimulus.

## Command line

```sh
# Open a design, or a whole project folder (a folder argument also restores that
# project's saved session). With no arguments the window opens empty and shows a card.
cargo run --release -- examples/examples.f

# Or one file, or a filelist:
cargo run --release -- examples/python/alu.sv
cargo run --release -- ~/workspace/myproj      # the folder: tabs, design, waves, panels come back
```

A `.f` filelist is supported: every non-comment line is treated as a source
file path, resolved relative to the filelist's own directory.

When opening a single `.sv` or `.v` file, svboard also looks in the same
directory for transitively instantiated modules and referenced packages. The top
is a module the opened file *declares itself*: a definition that is only present
there because the file `` `include ``d another one (a flip-flop, a shared helper)
is a dependency, not the board you asked to see. A dependency counts as ambiguous
only when two files in the directory declare different definitions of it; a file
that merely `` `include ``s the declaring file does not compete for it. Use a `.f`
filelist to specify the intended sources and their order. Automatic discovery does
not search subdirectories or infer compilation-unit macro definitions from sibling
files; use includes or a filelist for those designs. Reload explicitly after
changing include files outside the source directory.

A tab that cannot be elaborated does not throw away a running design: the
previous board stays on the canvas, and the canvas then carries a red notice
naming the file that failed, why, and which design is actually being displayed.

Headless self-check (useful in CI / debugging; no GUI):

```sh
cargo run --release -- --check examples/examples.f
SVBOARD_TREE=1 cargo run --release -- --check examples/python/alu.sv   # print scope tree
cargo run --release -- --vcd tests/capstone/picorv32.f --cycles 200 -o trace.vcd
cargo run --release -- --vcd examples/python/counter.sv --all --watch q,nrst --cycles 40
cargo run --release -- --read-vcd trace.vcd          # what a dump holds, no GUI
```

`--vcd` runs the design on the engine's own stepper and writes a **VCD** of it —
the same interchange the built-in `iverilog`/`vvp` Build/Run buttons produce — and
`make vcd FILE=… [CYCLES=n] [ALL=1] [WATCH=a,b] [OUT=f.vcd]` wraps it. `--all`
dumps every scope, `--watch` names signals (`picorv32_core.mem_valid`, `u_sub.q`, or
a bare `q`); a name that is ambiguous or spelled wrongly comes back with the
spellings that work. `--read-vcd <file>` reads a dump — this program's or another
tool's — and prints its signals, widths, time range and change counts, which
answers "did that run do what I thought?" without opening a viewer at all. Both
halves are pinned against Icarus: the writer is compared value-for-value with
Icarus's dump of the same design, and the reader is tested on a file Icarus wrote.


## The UI

| Region | What it does |
|---|---|
| **Top bar** | 📂 Open design · 🗂 Project (toggle browser) · ⟲ Reload · ▶ Run / ⏸ Pause · ⏭ Step · half-step (Shift+→) · ⟲ Reset (right-click: pulse options) · 🔨 Build / 🚀 Deploy (FPGA board) · clock-rate slider (MHz) · cycle + time counters · warnings |
| **Left panel** | **Project browser** (📂 native folder/file dialogs, drag-and-drop, or paste a path; **New file / New folder** buttons): browse `.sv`/`.v` files, ▶ Load project (all sources). Clicking a file opens it in a source tab; a clicked row can be **cut / copied / pasted** (**Ctrl+X / Ctrl+C / Ctrl+V**), and **↑** takes the tree one level up — out of the project folder if need be — without changing the project. |
| **Center tabs** | tabbed editor strip (double-click / ✕ to close, **drag a tab** to reorder it or drop it into another split) with a **⚡ Board / Source** toggle; Source view is a full code editor (see below), ▶ load compiles it. Lines the front end could not parse are squiggled, dotted in the gutter and ticked on the overview rail; the status bar counts them |
| **2nd bar** | 🔍 fit · ＋/－ zoom · breadcrumb of the zoom scope chain (`top › u_core › g_pe_rows[0] › …`) |
| **Canvas** | the circuit board: nested chips, routed wires, live per-port value badges. Hovering a gate symbol, module instance, or generate block shows a tooltip naming its kind (e.g. *D flip-flop — clocked storage*, with its live value); state symbols (FFs such as a counter's) pulse a subtle ring for a moment after they update. A bus wider than 8 bits is written across up to four lines beside its pin, so a 128-bit value does not make the chip as wide as its own message; what will not fit ends in an ellipsis, and hovering that pill shows the whole value grouped for reading |
| **Right panel** | Inspector (selected port/net value with **base buttons** — auto/bin/oct/dec/signed/hex/ascii — set 0/1, text entry) + a filterable **signal browser** of any scope in the design (scope chooser, **double-click** a row to watch/unwatch, a wave button that watches everything the filter matches) |
| **Bottom panel** | **waveform inspector** — watched signals as rows on a real time axis: 1-bit signals draw square waves, wider signals draw bus bands with a printed value, and `x`/`z` are drawn and printed as unknown/floating rather than as a level or a `0`. Records *value changes*, so zooming out costs no extra recording. Wheel zooms/scrolls, drag pans, markers and edge search read exact times. See [Waveform inspector](#waveform-inspector) |
| **Board panel** | FPGA-board activity-bar icon (chip): board picker, one-click Build/Deploy, constraint + apio.ini scaffolding, and interactive on-board I/O widgets (see [FPGA board support](#fpga-board-support)) |

### Controls
- **Drag** canvas = pan, **scroll** = zoom (centered on cursor).
- **Click a port** = inspect + toggle its value (while paused).
- **Click a wire** = inspect that net.
- **Hover a trace or edge connector** = highlight its connected routed branches and pins; the tooltip lists connected ports. Inside logic schematics, hover a trace to highlight its branches and connected symbols.
- **Double-click a chip** = dive in (zoom to that scope). Use the breadcrumb or
  the `fit`/`－` buttons to zoom back out.
- **Ctrl+Click a chip** = the other way out: open the source that **declares** the module
  the chip instantiates, scrolled to the declaration, with the board kept on screen
  (the code opens beside it). Hovering a chip with Ctrl held underlines its title and the
  hover text names the file and line it will open.
- **Space** = run/pause, **→** = single full clock cycle, **Shift+→** = half a clock cycle (advance to the next edge, rising or falling, and sample there — a hand-stepped trace then records the watched clock's falling edges too, the way running it does), **1**–**9** = throw the switches: toggle the one-bit inputs of the scope currently on screen, in the order the board lists them (the status line names the pin that moved and what it is now; outputs and buses are not switches, and the keys do nothing while the design is running, because the clock owns those nets then), **Ctrl+S** = save, **Ctrl+R** = run the active `.py` testbench (use the ⟲ Reset button to reset the design). Running a testbench brings up the console that will show its output; it does not move whatever you were looking at in the middle of the window.
- **Saving a Verilog/SystemVerilog source redraws the board.** The board is a
  picture of that code, so the render is re-elaborated from disk: the drill-in
  scope, the selection, the watched signals (by name), the zoom and the pan all
  come back, and a design that was stepping keeps stepping. It is skipped when it
  would cost you something — while the design is running, or while another source
  of the same design still has unsaved edits (the status bar says which) — and a
  source that no longer elaborates leaves the working board on screen with the
  error in the status bar and the diagnostics overlay.
- **Alt+B** (or the ⌗ icon in the strip above the editors) shows the source and
  this design's circuit board **in the same window**: editors on one side, the
  render on the other, divider draggable, and Alt+Shift+B moves the board to the
  bottom when the window is tall rather than wide. The ⌗ button closes the split
  and goes back to whichever single view was up before; opening a file never
  closes it. **The view belongs to the file you are looking at**: put a file on the
  circuit board and another one in the code, and switching between them — by tab, by the
  Explorer, by a jump — puts back the view each was last left in. A file you have not
  opened before keeps whatever view is already up, so looking something up never changes
  the scenery, and the per-file views are saved with the project session.
- **Ctrl+Shift+F** = search the project, the folder the Explorer is looking at, the
  design's sources or the open tabs — with the editor's selection used as the query. The
  same query marks up the circuit board; see *Searching — the project, a folder, and the
  board*.
- Over the waveform panel: **wheel** = scroll time, **Ctrl+wheel** = zoom about the
  cursor, **drag** = pan time, **vertical drag** = scroll rows, **right-click** = drop
  a marker on the nearest transition, **,** / **.** = previous / next change of any
  watch, **m** = marker at the right edge, **Home** = follow the newest edge. Those
  keys fire only with the pointer over the panel, so a terminal or a form keeps
  `,`, `.` and `m`.
- Set a net/port to a constant with the inspector's text box — accepts
  decimal, `0x..` hex, `0b..` binary, or `NN'h..`-style literals.
- The **Simulate** menu drives the loaded design without hunting for toolbar icons:
  **Run Testbench** (this design's own `.py` bench), **Pause/Simulate**, **Step**,
  **Run to Time…** (type a time like `2us` or `40ns`; the clock walks to it and stops, the jump is
  refused when that time has already passed), and **Reset**. The menu titles mark what is happening;
  **Run to Time…** is greyed while the design is free-running, since a jump only makes sense stopped.

### A reset that is actually driven

A design whose reset pin nobody drives never comes out of reset: an undriven `nrst` reads
`x`, `!nrst` matches neither branch of the `always`, and `x + 1` is still `x` — so a counter
that starts unknown stays unknown through any number of cycles, in svboard as anywhere else.
The **Reset** button (⟲, amber) therefore does both halves: time and values go back to where
the design started, **and** the reset pins are driven the way their names say.

A pin reads as a reset when one of its `_`-separated name segments is `rst` or `reset` —
`rst`, `reset`, `areset`, `arst`, `sync_reset`, `por_rst_n` — and the level comes from the
`n`/`b` marker: a leading `n`, or a trailing `n`/`b`, joined or separate (`nrst`, `rstn`,
`rst_n`, `reset_n`, `rstb`) is held **low**; the others are held **high**. Only one-bit
top-level inputs qualify — a several-bit "reset" is a bus of them, and a pin deeper in the
hierarchy is the parent's port to drive. Words that merely contain the letters, such as
`burst_mode` or `first`, are left alone.

Right-clicking the button says what it found and offers the choices:

| entry | what it does |
|---|---|
| **Reset + pulse** | back to the start, then every detected pin to its active level, held, released |
| **Reset only** | time and values back; the pins are nobody's business |
| **Hold in reset** | drive the pins to the active level and leave them there — without spending a clock cycle |
| **Release reset** | drive them to the inactive level, so the design runs |
| **hold the pulse for** | `0 / 1 / 2 / 5 / 10` clock cycles, marked where it stands |

The length is `sim.resetHoldCycles` (**Simulation → Reset Hold Cycles**, default `1`): one
cycle is what a board does coming out of power-up, `0` asserts and releases without stepping
the clock. A design with no reset pin is not left guessing — the button says so, names the
shapes it looks for, and greys out the entries that would drive a pin.

A Python testbench gets the same answer instead of a second one: `sb.reset_pins()` asks the
app which pins it detected and at which level, and `sb.apply_reset()` holds them all;
`apply_reset(signal=dut.my_rst, cycles=4)` drives one pin for a chosen length.

### How the picture is "derived from the Verilog"
- Each module **instance** becomes a box on the board, nested inside its
  parent scope; `generate` blocks (`for`/`if`) become translucent dashed
  scopes, so a 4×4 systolic array elaborates into 16 real PE chips.
- Every **port** is a dot on its box edge (blue = input, amber = output) with a
  live value badge; 1-bit ports turn green when high.
- Every **net** (a `wire`/`logic` driven by a port output or `assign`, and read
  by other ports) is drawn as a routed, color-coded wire; nets with no driver
  in view get a junction dot.

### How wires are routed
- A trace never cuts across a module it is only passing. Every candidate route is
  scored: crossing a module costs the most, riding along a module's border next, lying
  on top of another net's trace after that, and length and bends settle what is left.
  The winner normally runs around the outside of everything, in the channels between
  chips, which is how a board is followed by eye: a `sel` feeding a mux on the far side
  arrives along the top of the board instead of through two modules that have nothing
  to do with it.
- Two nets do not share a run. Each net is scored against the traces already laid down
  in its scope, and inside a leaf chip the port stubs are steered off each other the
  same way — a shared run reads as one wire, and following it ends at the wrong pin.
- **A dot means connected.** Where one net's own traces join — a fan-out, a tap onto a
  trunk — a dot is drawn. Where two nets merely cross, nothing is drawn, which by the
  same convention says they are not connected.
- **A bus says how wide it is.** Multi-bit traces get the standard notation: a tick
  across the trace with the bit count, once per net, on its longest run. Hovering a
  trace gives the range too — `net — dout [7:0] · 8 bits`.

### Waveform inspector

Signals reach the panel from the inspector (**+ Add to waveforms**, or
**double-click** a row in the signal list), from the signal list's wave button
(watches *every* signal the filter matches, and the trash button next to it undoes
that), from any scope in the design through the scope chooser — not just the one the
canvas is zoomed into — or from a Python testbench (`sig.watch()`, `sb.watch(...)`).
A watched row is marked with a wave icon in that list. Each watched signal is a
**trace of value changes**, not a fixed stream of samples: the first event is the
value at the moment it was added, then one entry per change. A bus that sits still
for 10,000 cycles is one entry; a clock that toggles twice a cycle costs what its
toggles cost. History is therefore bounded by transitions, not by wall-clock time,
and zooming out costs nothing extra to record.

- **Time is real.** The ruler is labelled in s/ms/µs/ns/ps/fs from the design's own
  precision, so a marker reads "287.000 ns", not "sample 287". Times are stored as
  integer femtoseconds, so nothing drifts or jitters at high zoom.
- **Values keep their width and their four states.** A `q [7:0]` draws as a bus band
  and reads `8'h0c`; an 8-bit counter that reaches 12 does not become "high". An
  unknown bit prints `x` and an undriven net prints `z` — in the drawing, in the
  digits, and in the value column; a floating net is never shown as a low level.
- **Per-row menu** (right-click the name): base — auto / binary / octal / decimal /
  signed decimal / hex / ASCII; invert; **colour** (the same 14-slot palette the
  schematic uses, so a row coloured here matches the same wire on the board, with
  `auto` returning it to the slot its position earns); **label**, a short name for
  the gutter (`awaddr` instead of `picorv32_axi.mem_axi_awaddr`) — the signal's real
  name is untouched, and hover, copy-full-name and a VCD export still use it; **↑ / ↓**
  to order rows, since a bus next to its strobe reads as one thing; copy the full
  hierarchical name; remove. Labels, colours and order are saved with the design.
- **Navigate:** wheel, drag, **fit**, **follow** (the right edge tracks the run),
  **now** (look at the current time without leaving follow), zoom in/out, row height.
  The **value column** answers every row at the marker, or at the right edge when no
  marker is set — so a window can be showing 30 ns while the readout says 287 ns.
- **Markers, edge search and durations:** right-click a row and the marker snaps to
  that row's nearest transition; **,** and **.** step the marker to the
  previous/next change of any watch, panning the window if the edge was off screen.
  **Shift+right-click** puts a second, quieter bar down as the point to measure
  *from*, and the panel writes the duration between the two (`Δ 275.000 ns`) where
  the bars are — a measurement the user should not have to subtract from two ruler
  labels. The header's **go to time** box takes `287ns`, `1.5us`, `30ps` or a bare
  number (ns) and parks the marker there, which is how you reach the instant a log
  line named.
- **History is capped and says so.** Each trace keeps up to 100,000 changes; older
  ones are dropped and the header reports "*N* older changes dropped" — the panel
  never silently shows less than it recorded.
- **A row's display settings are remembered.** The base picked in its menu (hex,
  signed, ASCII, …) and its invert travel with the signal into the project session,
  in the order they were added, so a reopened design comes back looking the way it
  was left rather than as a wall of decimals. A session written by an older svboard,
  which stored only the names, still loads.
- **Search a value, and mark every place it happens.** The header's value box takes
  what a row can be *called* — `1`, `0c`, `8'h0c`, `12`, `00001100` all find the same
  row, however it happens to be drawn, and `x` / `z` find the rows that went unknown
  or undriven (`0`/`1` are levels, so they only match a 1-bit row — a counter sitting
  at 3 is not "1" because its low bit is set). The arrows step the marker to the
  previous/next place a watched row **became** that value; **mark** ticks every such
  place along the axis at once, and the arrows then walk the ticks. Searching runs
  over every watched row, not just the one under the cursor, because the transition
  worth stopping at is rarely on that row.
- **Export.** The panel's export button writes the **capture** — the values it drew,
  at the times it stamped them — as a VCD next to the design, and the status names
  the file. It is not a re-simulation, and the file begins where the recording
  began, so a viewer shows a row as undefined before its first event. Rows whose
  signal is an element of an array (`mem[3]`) are named in the status as
  not-exportable rather than quietly omitted.

- **Import.** The file-open button reads a VCD back into the same panel: a dump this
  program wrote, the one `vvp` writes when Build/Run is used, or one someone else
  sent. A row from a file keeps the width and four-state values the file declares,
  prints in the base the panel offers, and zooms, marks and steps with **,**/**.**
  like a row the panel recorded itself. While it is up the header says
  `reading <file>`, and the design's own rows are set aside rather than discarded, so
  `live` puts them back with every change they had already recorded — the one thing
  a re-simulation could not give back. While a file is on screen the panel refuses to
  watch a signal or export: a row of the running design dropped into the middle of
  someone else's capture would read as though the file contained it. Times come from
  the file's own `$timescale` (a header of `1s / 1ns` means the numbers are ns), and
  the oddities real writers produce — a multi-line `$date`, a bit range after the
  name, an unpacked-array element that becomes its own `mem[3]` row — are read
  without complaint, with anything genuinely unparsable reported in the status
  instead of a row quietly missing.

One caveat worth stating: the panel records what the *stepper* samples, one snapshot
per half clock cycle (see [Simulator model](#simulator-model)) — both when the design
is running and when it is stepped by hand, which it does not always: a manual step
used to sample once per cycle, right after the falling edge, so a watched clock drew
as a flat line while the same design run at speed drew edges. A pulse that exists
only between combinational settling and the next clock edge still collapses to its
end-of-cycle value. That is a sampling limit, not a storage limit.

Not there yet: more than one named view per design, folding rows into named groups
(rows can be labelled, coloured and ordered, but not bracketed as a bus), dragging
rows instead of clicking ↑/↓, analog rendering, derived signals, and idle-gap
compression; `--read-vcd` and the panel reader cover VCDs, but not the
`.gtkw` save format, and FST/LXT2 are out of scope.
The export is checked against Icarus: `svboards_vcd_reads_as_icaruss_vcd_of_the_same_run`
dumps the same design from both engines and compares the value streams time for
time, so the file is not merely self-consistent.

### Choosing the base a value is shown and typed in

The Inspector writes its value in whichever base you are working in: **auto · bin · oct · dec ·
signed · hex · ascii**, as a row of buttons under the signal's name. A mask reads in hex, a
counter in decimal, a shifter in binary, a flag in 0/1 — so the base is a control on the panel
rather than a guess baked into the code. And picking one **converts what is already in the edit
box** instead of leaving `0x2a` under a "binary" label: type `10`, click **bin**, and the box
reads `8'b0000_1010` — padded to the signal's width, digit runs grouped in fours because long
runs of ones and zeros blur; click **dec** and it is `10` again. An empty box is filled with the
value the signal has at that moment, so switching base is also a way to start an edit from the
current value rather than from nothing.

What a base cannot say is said out loud rather than hidden:

- `300` in an 8-bit signal leaves the box at `8'h2c` and the status bar says *"300 does not fit
  in 8 bits: only 44 is kept, the bits above bit 7 are dropped"* — the cut is reported, never
  silent.
- signed and unsigned are a disagreement about the top bit, so switching to one of them while it
  is set states both readings: *"the top bit is set: read signed this is -56, read unsigned 200"*.
- **ascii** is a way to read a value, never a way to write one: it changes the read-out and
  leaves the box alone, and the group editor does not offer it at all.
- a base with no digit for `x` does not invent a zero to fill the gap — decimal of an unknown
  value falls back to binary, which can show it. In an edit box that is not a display question:
  whatever is in the box is what **Apply** drives, and an `x` drawn as `0` would drive the
  signal by being looked at.

The same buttons sit in **Edit values…** (the multi-signal editor) and move every row on screen
at once: a row nobody has typed in is redrawn from the wire in the new base, a row someone *has*
typed in is converted, because the number they wrote is theirs. Which base the Inspector uses is
the setting `inspector.numberBase`, so the next session starts in the base you work in.

### Saving and restoring the state of the design

The clock in svboard only goes forward, so a run has one way back: **Simulate → Take
Checkpoint**, and **Simulate → Restore Checkpoint — 12.500 us**, which names the instant it
returns to. A checkpoint holds every storage element in every scope — registers, `logic`,
memories cell by cell — plus the top module's input ports (what the testbench or you were driving
is part of the state) and the clock's position: time, cycle count and phase. Restoring also rolls
the wave panel back with the design: events recorded after the checkpoint are dropped, because
leaving them would draw a future that no longer happened.

The durable version is **File → Save Simulation State…**, which writes a text file beside the
design named after its top module (`counter.sv` suggests `counter.state.json`), and **File → Load
Simulation State…** reads one back:

```json
{ "format": "svboard-state-1", "top": "counter", "time_fs": 1000000000, "cycles": 1,
  "signals": [ { "name": "counter.q", "w": 8, "cells": ["00001010"] },
               { "name": "counter.tbl", "w": 8,
                 "cells": ["00010001", "00100010", "00110011", "01000100"] },
               { "name": "counter.din", "w": 8, "cells": ["xxxxxxxx"], "port": "input" } ] }
```

Values are written the way you would write a Verilog literal — most significant bit first, `01xz`
— so a state file can be opened in an editor and one register changed by hand, then loaded. Names
are hierarchical paths, not indexes, because an index only means something to the elaboration that
produced it: a file whose names no longer match the edited design has each entry reported by name
(*"main.q: the design on screen has no such signal"*) rather than half-applied under a guess, and
a file whose `top` is a different module is refused outright. Restoring is refused while a run or
a testbench owns the design, because it would be driven straight past.

**File → Load State from VCD…** is the standards-based door in: pick a waveform file — one
`vvp` wrote, a colleague's dump, one svboard exported — and the values at the marker (or at the end
of the file if there is no marker) become the design's starting state, memories included if the
dump held them. Only what a file *dumped* can come back, and the report says how much landed.

There is no shared checkpoint format to write into, which is why this file is svboard's own:
`vvp` has no state-save at all (its debug mode can inspect and step the scheduler, not snapshot
it), IEEE 1364 leaves `$save`/`$restart` to the implementation and Icarus does not implement them,
and the simulators that do checkpoint (Questa, VCS) write private kernel images no other tool can
read. VCD is the one record every simulator agrees on, so that is the interchange that is
supported. [`src/state.rs`](src/state.rs) records the whole comparison.

What a state file cannot hold, it does not pretend to: pending `#` delays and suspended
`initial`/task processes (a Python testbench parked in `wait_until` is not restorable), and
combinational nets, which are recomputed from the storage that was restored instead of remembered.
A state file is a **starting** state — load it and the next half clock continues from there.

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
not modelled, and inout ports the parser encounters; they do not cover every
unsupported timing or four-state construct.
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

### Opening projects — sessions & "Open Recent"
File **→ Open Folder…** (or drag a folder onto the window) opens a project folder
as the workspace: the Explorer roots there and the board / extensions scanners
pick up the project. **File → Open Design…** opens a single design file.
**File → Open Recent** is a submenu — hover it, or click it, and the last 10
folders open beside the menu (newest first, each one naming the design it
remembers; *Clear Recently Opened* at the bottom). With nothing remembered the
entry is greyed out instead of offering an empty list.

Reopening a project restores how you left it. svboard saves a small session file
at **`<project root>/.svboard/session.json`** capturing the open editor tabs and
active file, the design filelist, source-vs-design view, which docked panels were
visible, the selected FPGA board, the waveform watch list (by signal name), the
working directory of each terminal tab, and the step rate. It is written on quit
and every few seconds while you work, so the workspace comes back exactly as it
was. (`session.json` is machine-local and git-ignored.)

Switching projects is a full swap, in both directions. Opening a second folder closes the tabs the
first one had open — in every pane — and puts back the tabs the second folder was left with, with
its design, its waveform rows, its shells and which view each of its files was in; the folder being
left keeps a session of its own, so coming home puts that work back up. A folder svboard has never
seen opens empty and says so in the status line, rather than keeping the previous project's board
under a new file tree. Unsaved edits are not collateral: the first request says how many files
would be lost, and repeating it with the same files still dirty is what discards them.

A folder named on the command line is the same gesture from the shell: `svboard ~/proj`
opens that folder as the workspace, records it in **Open Recent**, and restores the design,
the tabs, the waveform rows and which view each file was left in. A single design file
named on the command line is deliberately lighter: it opens and elaborates that one design
and takes from the project's session only the *view* that file was last left in — the board
you were looking at, not the six other tabs you happened to have open.

### Integrated terminal
Press **Ctrl+`** (or the `>_` icon in the activity bar) for a real OS shell,
VS Code-style: a true PTY (works with vim, ssh, curses TUIs), colored output,
resize, and **tabs**. **Ctrl+Shift+\`** opens another shell; the **✕** on a shell tab
kills that shell, leaving the others. The cursor blinks while the shell has focus —
the pulse is what says your keys are going there — and sits as a hollow box when it
does not. Each tab's working directory is saved in the project session, and reopening
the project brings the shells back.

The shell shares its panel with the **Testbench console**: one dock along the bottom of
the window with a tab for the console and a tab for every shell, the way the Explorer and
the search share the left dock. Clicking a tab switches what the panel shows; the **✕** on
a tab closes that view, and the dock falls back to whatever tab is still there.

### Git "changed lines" gutters
For files tracked by **git**, the editor shows VS Code–style change markers in
the line-number gutter beside each line — **green** = added, **amber** =
modified, a **red bar** = removed lines — and mirrors them on a slim overview
rail next to the scrollbar so edits are visible even when scrolled away. The
baseline comes from the git index (falling back to `HEAD`); untracked files show
no gutter. Markers refresh when you reopen a tab or save the file.

The marks are also a **target**: hovering the gutter column beside a changed
region widens the mark and names the change, and clicking it opens a card
beside the mark showing both sides — what git has in red, what the buffer has
in green — with **Revert change** to put that one region back as git has it
(**Restore removed lines** for a removal) and **Revert all** to discard every
change in the file. Reverting leaves the file dirty, and a card whose buffer
has been edited since it opened closes rather than act on stale text.

### Git marks in the Explorer tree
The same git state answers from one level up: every file row carries what the
repository says about the file **on disk** — a **green name with a `U`** is
untracked, green with an **`A`** is new and staged, **amber with an `M`** is
modified (`R` renamed), a **red `!`** is a merge conflict — and a file
git has not seen touched keeps its plain name, with no mark to read. The
letter rides right after the name (where it cannot scroll away sideways), and
the row's hover says the state in words, so the letter is never a riddle. One
`git status` answers the whole tree at once, re-asked a couple of seconds at a
time and only while the Explorer is on screen; a folder outside any git repo
simply stays plain — no mark claims a verdict git never gave.

### Creating and editing files
- In the Explorer, click **New file** (or **New folder**) and a name box appears **in the tree**,
  inside the folder the new file will land in — no dialog, no field somewhere else in the panel.
  Type a name, press Enter, and the file is created there and opened in the editor. `.sv` is added
  when the name has no extension, and the **`type…` menu** next to the box picks the extension from
  a list (SystemVerilog, Verilog, SV header, Python testbench, filelist, XDC, JSON, Markdown, Tcl,
  shell, C, text, CSV, or none) — choosing a type rewrites the extension of what you typed, so
  `counter` + *Python testbench* becomes `counter.py`. `.sv`/`.v` files start from a module
  skeleton, `.py` files from a testbench template for the loaded design, other kinds from a matching
  header. Existing files are never overwritten, and **Rename…** edits the row itself (the stem is
  pre-selected, so retyping the stem and pressing Enter keeps the extension).
- Right-click any file or folder for **Rename…** / **Delete**; right-click a **folder** also for
  **New File…** / **New Folder…**, which create inside that folder even when the breadcrumb is
  browsing elsewhere.
- Right-click the empty space in the tree for **New File…**, **New Folder…** and **Open Containing
  Folder**; the menu names the folder it would create in, and a right-click that lands on a row keeps
  that row's own menu.
- **Cut** and **Copy** are in every row's menu, and a folder that has something held offers
  **Paste Into**. Clicking a row selects it, after which **Ctrl+X / Ctrl+C / Ctrl+V** do the same
  thing, pasting into the folder the tree is looking at. A copy takes the name `notes (2).md` if the
  name is taken rather than replacing what is there; a move reopens the file under its new path,
  keeping an unsaved buffer, its tab and its diff baseline. These keys belong to the tree only while
  nothing else has the keyboard, so the editor keeps Ctrl+C in a text box.
- **Several rows at once.** **Ctrl+Click** adds a row to the selection, or takes it out
  again; **Shift+Click** takes that row and every row between it and the one you first
  clicked — in the order the tree shows them, so a collapsed folder counts as its own row and
  not as what hides inside it; **Ctrl+A** takes every row on screen. A menu opened over a row
  that is part of the group acts on the group (*Cut*, *Copy*, *Delete All*; *Rename…* is
  greyed out, because a name is typed into one row), and the keyboard — **Ctrl+X / Ctrl+C /
  Ctrl+V / Delete** — works on the group too, so a careful selection is not thrown away by the
  key that was supposed to use it. Right-clicking a row *outside* the group collapses the
  group onto it, which is what keeps the menu, the keys and the status bar talking about the
  same thing.
- **Drag rows onto a folder to move them.** Grab a row that is part of the group and the whole
  group travels; grab one that is not and only that row does. Hold **Ctrl** as you let go and
  it copies instead of moving; drop onto a file row and the rows land beside that file; drop in
  the empty space below the tree and they land in the folder the tree is looking at. The rules
  are the Paste rules — a taken name steps aside instead of overwriting, a folder is never
  moved inside itself (the status bar says why), a row dropped where it already is says *already
  in* rather than making a `name (2)` beside it, and moving a file that is open in an editor
  takes the tab, its unsaved buffer and its diff baseline along. A dragged row dims the rows
  that are in the air and rings the folder it would land in.

- The **↑** button at the top of the tree goes up one level, and the tree follows: standing above the
  project folder shows the folders it sits among, with the project itself as one of the rows. Nothing
  about the project changes — the status bar says *above the project folder*, and **Project** jumps
  back down to it (**Alt+↑ / Alt+↓** do both, when nothing has the keyboard; in the editor those keys
  move lines).
- The filter box is hidden until the **search button** in the Explorer header is clicked; clicking it
  again closes the box and clears the filter (as does Escape inside it). Typing filters the tree by
  name — folders stay open while filtered, and a folder matching the filter shows everything inside
  it. A name longer than the panel is drawn whole and scrolled with the horizontal scrollbar, so no
  row hides its open/close triangle behind an ellipsis.
- The editor highlights SystemVerilog/Verilog (keywords, types, `` `directives``, `$system tasks`,
  sized literals) and Python (keywords, builtins, decorators, f-strings, triple quotes), and supports
  auto-indent, auto-closing brackets/quotes, and the shortcuts below. Ctrl+S saves.

| Shortcut | Action |
|---|---|
| Ctrl+F / Ctrl+H | find / find & replace (Aa = match case, Enter = next) |
| Ctrl+G | go to line |
| Ctrl+Click a name | follow it to its **declaration** (module, signal, port, parameter, function) |
| F12 | follow the declaration of the name the caret is in |
| Ctrl+/ | toggle line comment (`//` or `#`) |
| Right-click the text | **Cut / Copy / Paste**, Select All, Find, Replace, Toggle Comment, Go to Definition |
| Double-click a word | select the word — and mark every other place it occurs |
| Tab / Shift+Tab | indent / outdent (multi-line aware) |
| Ctrl+D | duplicate line |
| Alt+↑ / Alt+↓ | move line up / down (editor); Explorer up one level / back to the project, when nothing has the keyboard |
| Ctrl+X / Ctrl+C / Ctrl+V | cut / copy / paste the selected Explorer rows (when nothing has the keyboard) |
| Ctrl+Click / Shift+Click a tree row | add that row to the selection / take it and every row between it and the first click |
| Ctrl+A (nothing focused) | select every row the Explorer is showing |
| Delete (nothing focused) | delete the selected rows — the tree asks first |
| Drag tree rows onto a folder | move them there (hold Ctrl while dropping to copy instead) |
| Drag an editor tab | reorder it in the strip, or drop it into the other pane |
| Ctrl+= / Ctrl+- / Ctrl+0 | editor font size |
| Ctrl+\ | split the focused pane **right** (side by side) |
| Ctrl+Alt+\ | split the focused pane **down** (stacked) |
| Ctrl+1 … Ctrl+4 | focus editor pane 1…4 (left→right / top→bottom) |
| Alt+B | the code and its **circuit board** in one window (again to close it) |
| Alt+Shift+B | move the board between the right side and the bottom |

### Syntax errors are marked where they are
A file that does not parse is not left to a status-bar count. The line the front
end gave up on gets a **wavy red underline**, a **red dot in the gutter**, and a
**red tick on the overview rail** (so it stays findable once it has scrolled
away); hovering the line gives the parser's own reason (e.g. *expected ';' near
'DFlipFlop'*, *'def' expects ':' before the end of the line*), and the status bar
shows **✕ N syntax** with the list on hover.

The circuit board says the same thing where the circuit is drawn: a panel at the
top-left lists syntax problems in the files the design was built from —
*RippleUp.v:31 expected ';' near 'DFlipFlop'* — plus a row counting the
elaboration notes (constructs that were dropped or assumed). Clicking a listed
line opens the file at that line in the source view. A design that failed to
load keeps the board it had, and the panel names the file, the reason, and whose
circuit is actually on screen. `svboard --check design.v` prints the same report
as `diag: file:line: message`, so a headless run says what a squiggle says.

A value on the board is written beside the pin it belongs to: the port's name, then its
number. Anything wider than a byte is broken across lines — by default up to four lines of
fourteen characters, set by `board.valueLines` and `board.valueWrapCols` — because a 128-bit
value on one line makes the chip as wide as its own message and pushes the rest of the board
off screen. What even four lines cannot hold ends in an ellipsis, and the pointer that came
to read it is answered: hover the pill and the tooltip says the whole value, grouped in
fours so it can be read and so the tooltip can break its line. The board never claims a bus
is shorter than it is.

A `case` — and the `if (sel == …) else if …` ladder that says the same thing — is drawn as
**the one multiplexer it is**: each arm's value on the input its label numbers, the case
expression on the select at its full width, and every number with no arm of its own on the
default. That is the circuit synthesis builds for those four lines of Verilog, and the labels
are still on the drawing — as the words written beside the inputs they choose. An incomplete
`case` shows its holes: the unlabelled numbers sit on the signal's own value, which is the
latch it means, and a label-less `else` gets a `-` on its pin instead of a number it never
had. Turn **Fold Case Multiplexers** (`layout.foldCaseMuxes`) off and the board instead spells
out what the source text reads as: a comparison per arm against its label, and the arms chained
in the order written — the better picture while learning the language, the worse one while
reading a chip. Some cases will not fold and keep the spelled-out form whatever the setting: a
label with a wildcard in it is not an input number, and two arms out of sixteen numbers is a
decoder and a mux, not a mux. A `case` on a select wider than one bit never collapses into a
single "is the select nonzero" bit either way.

Where that pill **sits** is worked out, not fixed. It used to be pinned a set distance from
its pin, which is where the stub is: the name and number lay along their own copper, over the
symbols of the schematic drawn inside the chip, and on top of the label of the port above. A
number lying on a trace reads as a trace that changed shape, which is a lie about the design.
So each label scores the places it could sit along the edge of its own chip -- slid up or
down, and deeper into the field -- against the traces of other nets, the child chips and
schematic symbols drawn inside, the labels already parked, and the edge of the chip it belongs
to. Copper is the costliest thing to cover, then a symbol, then another label, then the edge
of the chip; a label that has slid off its own chip is read as the neighbour's port, so
hanging over the edge costs more than anything drawn on it. The label is written along its own
stub, though -- that is what the text is written along -- and it stays near its pin, because a
port label two fields over is not that port's label. The whole field of traces and symbols is
built once per board and carried on the layout, and the answers are remembered until a value
changes width, a pin moves or the board is rebuilt, so panning the view or a counter keeping
the same number of digits costs nothing.

Clicking a value does two things. It selects the port or wire — the written text counts, not
just the four-pixel pin dot, which is what people aim at — and it asks the **Inspector** to
bring that value forward: the scope that owns the signal becomes the one its list shows, the
signal's row is scrolled into view and ringed, and the selected block at the top of the panel
is ringed too, for as long as the click is still the thing you just did. A hidden Inspector
is not forced open by a click on the board; the value is still selected, because that is what
a board click has always meant. Clicking the *number* reads it; clicking the pin dot on an
input still toggles it, which is how pins are driven by hand.

What that panel says can be copied, even though the board paints it rather than
drawing a text widget: **right-click any row** for *copy this line* or *copy all
N line(s)*. What reaches the clipboard is the whole line, never the shortened
form the panel had room for — and the row that only counts notes copies **every
note**, one per line, so a pile of notes becomes something you can paste next to
the design that made them.

The notes themselves live in a window, opened by **⚠** in the activity bar, by
the **⚠ N** count in the status bar, or by the *⚑ N elaboration note(s)* row on
the board. There each note is shown whole and wrapped to the window width: drag
over one to select it, right-click for *Copy*, or press **copy all N** for the
lot.

Only languages svboard has a parser for are checked: **SystemVerilog/Verilog**
(the same front end that elaborates the design, so a squiggle means exactly
"this will not build") and **Python** testbenches (a structural check for the
mistakes that make a script unrunnable — unclosed brackets, runaway quotes, a
block header missing its colon; the real interpreter's traceback stays the
authority for anything subtler). For anything else the status bar says
*syntax not checked*, because a clean file and an unchecked one otherwise look
identical. Adding a language is one `Checker` implementation plus one line in
the registry — see `src/diag.rs` and `AGENTS.md`.

### Folding, and the pair the caret is on
A foldable header — a `begin`, a `module`, a `case`, a Python block — has a ▾ beside its
line number; clicking it (or **Ctrl+Shift+[** / **Ctrl+Shift+]** at the caret) hides the body.
The collapsed line then says what it is hiding, at the point the body used to start:
**`... 3 lines hidden`**. Clicking that mark opens the fold again, so hidden text is never
something the reader has to go looking for. Nothing is hidden that the mark does not name.

Put the caret on `(`, `[`, `{`, `begin`, `end`, `case`, `endcase`, `module`, `endmodule`,
`function`/`endfunction`, `task`/`endtask`, `generate`/`endgenerate`, `class`/`endclass`,
`fork`/`join`, or `` `ifdef ``/`` `endif `` and **both that token and the one it belongs to
are boxed in place**, so a block's extent is visible without scrolling to find its other
half. Nesting is respected — the `end` of an inner `begin` is not matched to an outer one —
and a bracket inside a comment or a string literal is text, not a pair, so it is left alone.
A pair with one half inside a collapsed body marks only the half that is on screen; a `begin`
with no `end` marks nothing rather than something wrong, which is the honest answer to
unbalanced code.

### Whitespace, indentation and margins
A Verilog port list, a pin map and a register table are all aligned by column, so the
invisible part of a line is part of the reading. The editor therefore draws it:

- **Spaces are faint dots, tabs are dashes with an arrow**, at the height of a lower case
  letter — where a mark reads as *the gap here* rather than as punctuation.
  `editor.renderWhitespace` chooses how much: `all` marks every gap, `boundary` only the
  ones with ink on one side (plus trailing whitespace, the invisible bug), `selection`
  only what is selected, `none` nothing.
- **A faint rule stands at every level of indentation**, so which lines belong to a
  `begin` — and whether this line is inside it — is answered without counting spaces.
- **`editor.rulers` draws the margin**: a faint vertical line at each column a line is
  not meant to cross (`40, 80` or a JSON array).
- **Tab honours the settings**: `editor.tabSize` (default 4) is the width of a stop and of
  one indent level, and `editor.insertSpaces` (default true) decides whether Tab types
  spaces or a tab character. Spaces keep a port list aligned for everyone; a tab aligns
  only where its stop happens to be set. Shift+Tab takes one level off, and **Enter**
  opens a block at the configured width.

### Pane splitting
The source editor can be split into multiple panes, like VS Code editor groups.
**Ctrl+\** splits the focused pane side-by-side; **Ctrl+Alt+\** splits it stacked; the
⧉ buttons on the right of the action strip (in source view) do the same. Each pane
has its own tab strip and editor state, so different files (or the same file at a
different scroll/cursor) can be open side by side. Drag the divider between panes
to resize; **Ctrl+1…Ctrl+4** focuses a pane. The focused pane is outlined in accent
blue. Closing the last tab in a pane collapses the split automatically.

Tabs move by **dragging** them: a copy of the tab follows the pointer, a thin marker shows where it
will land in the strip, and the space past the last tab means "last". Drop it on a tab in the **other**
pane and it moves there — the pane it came from shows its neighbour (and closes if that was its last
tab, as it does when you close one), and the pane it landed in becomes the focused one. A tab dropped
on a pane that already lists that file focuses it instead of listing it twice. Reordering tabs is
session state, so the order comes back when the folder is reopened.

### Following a declaration (Ctrl+Click)
Hold **Ctrl** in the editor and the names that can be followed get a **subtle
underline** (and the pointer turns into a hand): a module being instantiated, a signal
being read, a parameter, a function call. **Ctrl+Click** one — or press **F12** with the
caret in it — and the editor jumps to where that name is **declared**: the same file moves
the caret and selects the name; another file opens in a tab, is scrolled to the
declaration, and the status bar reads `→ counter.sv:2 (module counter)`. A module
instantiated in `top.sv` and declared in a `counter.sv` you never opened is found: the
design's sources and the project's own HDL folders are indexed in the background
(build output, dependencies and hidden folders are skipped, and the walk is capped, so a
vendor checkout cannot stall the app). Underlines appear only for names the index really
has a declaration for, and a declaration's own name is never underlined — following it
would just move the caret to where it already is, so an underlined name always jumps.

**The circuit board follows too.** Hold **Ctrl** over a module chip and its title gets the
same underline; **Ctrl+Click** opens the source that declares the module it instantiates —
the opposite direction from a double-click, which dives into the instance. The board is not
thrown away to do it: the code opens beside it (Alt+B splits, Alt+Shift+B puts the board at
the bottom). A chip whose module has no declaration in the index stays plain, because a jump
that goes nowhere is worse than no underline, and the status bar says so rather than
inventing a file.

### A bad file, coloured where it is listed

A source file that **will not parse** is reddened in the Explorer's tree; a file that
parsed but contains something svboard's engine has no behaviour for — a `#delay`, an
`@(negedge clk)` in a process, a `string` local — is ambered. Both are tints rather than
coloured names, so a folder of flagged files still reads as a folder, and the difference
matters: red says the file cannot be read as written, amber says it was read and something
in it was dropped. Opening either still shows the same diagnostics in the editor and on the
board; the point is to see which file to open at all.

The verdict for a file you have open comes from the editor, so unsaved typing is judged, not
the copy on disk. Otherwise the file is read as its row scrolls into view — a few files per
painted frame, cached until the file's own modification time changes — so a tree of two
thousand sources colours itself in without turning every repaint into two thousand parses.
Languages svboard has no checker for (Markdown, waveforms, a `.f` filelist) are left alone.

### Searching — the project, a folder, and the board

**Ctrl+Shift+F** opens it. The left dock is one panel with two views, the way an
editor's side bar is shared: the **Explorer** and **Search**, switched by the two icons
in its header, and the ✕ gives the dock back to the tree. Text selected in the editor
when the shortcut is pressed goes into the box as the query — the difference between
searching and retyping.

The box takes a plain word or, with `.*` on, a regular expression. Three other switches
sit beside it: `Aa` match case, `ab|` whole word, and `board` for whether the circuit
board is searched along with the files. **in project** picks where to look — the whole
project, the folder the Explorer is looking at, the sources of the design on screen, or
the tabs that are open — and **files ▸** opens two glob boxes, an include and an exclude
(`*.sv rtl/`, `target/ *.vcd`); a pattern that fails to compile is reported in the panel
rather than quietly dropped.

Unsaved buffers are searched, so a file that has never been written is still found.
The cost is capped — 3 000 files, 1 MiB each, 2 000 matches, 200 per file, with binary,
oversized and non-UTF-8 files skipped and counted — typing is debounced by 0.12 s, and
the walk runs on a worker that is dropped the moment the query changes: a walk of a
thousand files per keystroke is not what typing a word means.

Results are grouped by file: a header with the number of matches (click it to collapse
that file) and one row per match with `line:col` and a window of the line with the match
highlighted. Click a row and the file opens with the caret on the match and the match
selected; **Enter** steps forward through every match — files and board parts alike —
**Shift+Enter** back, and the counter says which one you are on.

**The same query marks up the board.** With `board` on, the chips, pins, nets and logic
blocks whose names match are ringed where they are drawn, and each gets a floating
callout box — the name, and what kind of thing it is — with a right-angled leader line
back to it. The boxes are laid out in columns on whichever side of the canvas has more
room: they stay inside the picture, never overlap each other, never sit on the part they
name, and keep clear of the minimap. A box is a **button**: clicking it selects the part
it names (a chip is entered, a pin goes to the Inspector, a net is followed) and centers
the board on it, and it does not click the wire drawn underneath. What does not fit is
left off the board and stays in the list; the board says how many more there are, and the
chip in the corner (`6 on the board ✕`) takes the marks — and the search — off.

The Explorer reaches the same search from its menus: **Find in Folder…** on a row and
**Find in This Folder…** on empty space, and either one searches the folder you clicked.

### Opening PDFs (and other file types) — the extension framework
Some files aren't text and need a dedicated viewer. **PDFs open rendered inside an
editor tab** (page navigation, zoom / fit-width, reload) — the same machinery a
VS Code *custom editor* uses. It is not special-cased in the app: it ships as a
built-in **extension**, and the framework it plugs into is the general way svboard
gains new file types and background features.

- **Built-in extensions**: `svboard.pdf` (renders `.pdf` via a pure-Rust rasterizer)
  and `svboard.filewatch` (auto-reverts clean buffers when a file changes on disk).
- The **Extensions panel** (puzzle icon in the activity bar, or View → Extensions)
  lists every extension with an enable/disable toggle and its active selector.
- `svboard --extensions` prints the merged registry from the command line.
- A manifest can **reconfigure** any built-in — `~/.config/svboard/extensions/<id>/extension.json`
  (user) or `<project root>/.svboard/extensions/<id>/extension.json` (workspace wins) —
  with keys `name`, `description`, `selector` (a glob like `*.pdf`), `enabled` and
  `icon_color`. That is how you re-target the PDF viewer to other extensions, change
  which files it claims, or recolor its tab icon, with no code change.
- A manifest for an id with no compiled-in implementation is still listed (the panel
  shows "no implementation"), mirroring how VS Code recognizes a plugin it can't run.

> Note: because svboard is a single native Rust binary, the *viewer code* for a brand
> new file format is compiled in (a new entry in `BUILTINS`), while manifests cover
> selection, enablement and configuration — the split VS Code draws between code and
> contribution. See `src/extensions/` and `AGENTS.md` for the contract.

### Look & feel
The UI follows VS Code: an activity bar (Explorer, Testbench console, Warnings, theme toggle,
Settings), tabbed editor with Python/SystemVerilog syntax highlighting, a blue status bar, and
**Dark+ / Light+** themes (sun/moon button at the bottom of the activity bar; the choice is remembered
in `~/.config/svboard/theme`). Along the bottom, one dock holds the **Testbench console** and the
integrated **terminal** as tabs rather than as two panels stacked over each other. All icons are
drawn as vectors, so they scale with the display.

### Exporting the circuit as SVG / PNG
Click the **export** icon (top-right of the breadcrumb bar) and choose a `.svg` or `.png` file name.
The whole board is rendered with the current theme and the live signal values. From the command line:
```
svboard --export circuit.svg design.f            # or circuit.png; add --light for the light theme
```

### Internal logic gates
Leaf modules show their internal logic as a schematic using standard (IEEE distinctive-shape) symbols:
AND, OR, XOR, NAND, NOR, XNOR, NOT (bubbles for inversion), multiplexers (from `if`/`case`/`?:`),
D flip-flops with clock notch (and async reset pins) for `always_ff`, and boxes for arithmetic,
comparison and shift operators. Wires are coloured by live value, and wide buses show their value.
Zoom in (or focus a module) to read it; symbols are hidden when zoomed far out. Toggle it in
**Settings → show internal logic gates**. Schematics with more than 160 nodes use labeled
one summary box per driven signal — each named for the signal it drives, and hovering one says how many gates, operations and registers are folded inside — connected to their source signals rather than individual
gates. These summaries omit intermediate operations and stop at named signals. Modules with no
logic remain plain boxes. Click a summary block to open its detailed logic in a scrollable,
zoomable window with live values. Hover a trace or its input/output connector to highlight its
branches and connected symbols; close the window to return to the board. The detail stops at
named source signals, matching the summary's boundaries. Schematics are included in SVG/PNG exports.
Named, zero-delay `and`, `or`, `xor`, `nand`, `nor`, `xnor`, `not`, and `buf`
gate primitives also participate in the schematic and the two-state simulator;
gate delays, drive strengths, and unnamed or arrayed instances are not covered
by this support.

The values and signal names a schematic writes are **placed, not pinned to their pin**. A
number written three pixels past its output pin lands on the trace it explains, and on
whatever else crosses that corner — another net, the outline of the symbol it belongs to,
the neighbour's label — and a number sitting on a wire reads as a wire that changed shape.
So every label tries the places along its own traces, on either side, plus a ring around the
pin when the trace is too short to sit beside, and takes the least bad: costliest to avoid is
a trace, then a symbol, then the edge of the sheet, then another label. A label that cannot
be placed cleanly is still placed — never dropped, never off the sheet — and it stays within
reach of the trace it speaks for, because a clean corner on the far side of the schematic is
a footnote rather than a value on a wire.

### Menu bar & Help
The menu bar has **File** (new file/folder, export, quit), **View** (fit, splits, word wrap,
settings, theme, and the code/board split), **Panels** (check-marked entries for Explorer, Inspector, Testbench Console,
Terminal, Waveforms, Output, Simulations and the Status Bar — where a panel has a setting, the menu
writes it, so the choice is remembered across restarts), **Simulate** (see below), and **Help**.
Help → **About svboard**
shows the logo, version, git revision/branch (marked `-dirty` for uncommitted builds), build date, target,
compiler and developer info, with a *Copy build info* button for bug reports. It also lists keyboard/mouse
shortcuts and links to this guide, the issue tracker and the commit history. `svboard --version` prints the same
build information. Build metadata is captured by `build.rs`.

### Spacing
**⚙ Settings** (gear, or **Ctrl+,**) opens a VS Code–style settings window. The
**Settings** tab has User / Workspace scope tabs, a search box, grouped rows
(Appearance, Text Editor, Simulation, Layout) and per-row **reset**. The
**{ } Settings (JSON)** tab edits the raw JSON. Layout-only controls (component
gap, pin spacing, wire spacing, logic gates) apply live.

### Settings (JSON) — VS Code-style configuration
Settings are flat, dotted-key JSON, exactly like VS Code `settings.json`:

| Scope | File | Notes |
|---|---|---|
| User | `~/.config/svboard/settings.json` | applies to every project |
| Workspace | `<folder>/.svboard/settings.json` | overrides User for that folder |

Workspace settings are only used while a folder is open. Both are normal text
files: use **View → Open Settings (JSON)…** / **Open Workspace Settings (JSON)…**
to edit them in the source editor; **Ctrl+S** re-applies them immediately.

Example `settings.json`:

```json
{
  "window.theme": "dark",
  "window.showExplorer": true,
  "window.showInspector": true,
  "window.showWaveforms": true,
  "window.showConsole": false,
  "editor.fontSize": 14,
  "editor.tabSize": 4,
  "editor.insertSpaces": true,
  "editor.renderWhitespace": "all",
  "editor.rulers": "40, 80",
  "inspector.numberBase": "hex",
  "files.autoSave": "afterDelay",
  "files.autoSaveDelay": 1000,
  "simulation.clockRateMHz": 1.0,
  "simulation.resetBeforeRun": true,
  "layout.componentGap": 60.0,
  "layout.pinSpacing": 24.0,
  "layout.wireSpacing": 7.0,
  "layout.innerMargin": 110.0,
  "layout.innerPad": 12.0,
  "layout.foldCaseMuxes": true,
  "layout.showLogicGates": true,
  "layout.aspectRatio": 1.4
}
```

| Key | Type | Meaning |
|---|---|---|
| `window.theme` | `dark` \| `light` | color theme |
| `window.showExplorer/showConsole/showInspector/showWaveforms/showBoard` | bool | panel visibility |
| `window.showStatusBar` | bool | the bar along the bottom (also the **Panels** menu) |
| `inspector.numberBase` | `auto` \| `bin` \| `oct` \| `dec` \| `signed` \| `hex` \| `ascii` | base the Inspector shows and types values in (its base buttons also convert what is in the edit box) |
| `editor.fontSize` | 8–32 | editor font size |
| `editor.tabSize` | 1–16 | columns a tab is worth, and how deep one indent level is |
| `editor.insertSpaces` | bool | Tab types spaces rather than a tab character |
| `editor.renderWhitespace` | `none` \| `boundary` \| `all` \| `selection` | how whitespace is drawn: dots for spaces, dashes for tabs |
| `editor.rulers` | `80, 120` | columns to draw a faint margin rule at |
| `files.autoSave` | `off` \| `afterDelay` \| `onFocusChange` \| `onWindowChange` | autosave mode |
| `files.autoSaveDelay` | ms | delay for `afterDelay` |
| `simulation.clockRateMHz` | 0.001–500 | starting clock rate |
| `simulation.resetBeforeRun` | bool | reset the design before a testbench |
| `sim.resetHoldCycles` | number | clock cycles the Reset button holds a detected reset pin at its active level (`0` = no cycle between) |
| `layout.componentGap / pinSpacing / wireSpacing` | number | board layout spacing |
| `layout.innerMargin / innerPad` | number | room a chip keeps inside its own edges, for its written port labels |
| `layout.foldCaseMuxes` | bool | draw a case (or an if ladder) as the one multiplexer it is |
| `layout.showLogicGates` | bool | draw internal gate schematics |
| `layout.aspectRatio` | number | the width/height ratio the board aims for: a scope picks its child columns, and a schematic how many columns a logic level folds into, to land nearest this shape (`0` keeps the old count-only grid) |
| `board.valueLines` | 1–8 | lines the circuit board may break a value across (1 = one line, shortened) |
| `board.valueWrapCols` | 4–60 | characters of a value per line before the board breaks it |
| `board.autoDetect` | bool | detect the board from apio.ini / a boards/ folder in the project |

### Auto save
`files.autoSave` controls when dirty files are written automatically:

- **`afterDelay`** — a file is saved once it has been idle for `files.autoSaveDelay` ms (the timer restarts on each edit, like VS Code).
- **`onFocusChange`** — a file is saved when you switch to a different editor tab.
- **`onWindowChange`** — all dirty files are saved when the svboard window loses focus.

Dirty files still show the unsaved-dot in their tab and `●` in the explorer.

## Python testbenches

Any `.py` file can drive the circuit while you watch it on the board. In the GUI:
**🐍 New testbench** (creates a template) → edit in the Source view → **▶ Run (Ctrl+R)**.
Output appears in the **Testbench console** tab of the bottom dock; pass/fail is shown in
the status bar. Running a bench leaves the middle of the window alone — the editor you
were holding stays held, and the board is **Alt+B** away if watching it is what you want.
Watched signals still go to the waveforms.

**Simulate → Run Testbench** (or ▶ when no `.py` tab is open) runs *this design's* bench, so the
button always has something to run: the Explorer's Python icon group first, then `<top>_tb.py`,
`<top>_testbench.py`, `tb_<top>.py` or `test_<top>.py` in the design's folder and then the project
root, then any `.py` that mentions the top module's name. If the project has none of those, the
command writes a testbench template for the loaded top module beside the design, opens it, and runs
it — the Console says that it created the file.

```python
import svboard as sb
dut = sb.dut                      # top module of the loaded design
sb.apply_reset()                  # holds every pin the app reads as a reset
sb.reset_pins()                     # what it detected, and at which level
for i in range(10):
    sb.step()                     # one clock cycle
    sb.check(dut.count.value == i + 1, "count")
dut.u_alu.y.watch()               # reach into children, add to waveforms
```

API summary (full docs in [python/svboard.py](python/svboard.py)):

| Area | Calls |
|---|---|
| Signals | `dut.name`, `dut.child.name`, `dut["g_row[0]"]`, `dut.mem[i]`; `.value` (get/set), `.signed`, `.width`, `.watch()` |
| Time | `step(n)`, `half(n)`, `run_until(cond, max)`, `wait_until`, `apply_reset(signal=, cycles=, active_low=)`, `reset_pins()`, `sim_reset()`, `cycle`, `time_ns` |
| Checks | `check(cond, msg)`, `expect(sig, val)`, `fail(msg)`, `log(...)`; `print()` goes to the Console |
| Lookup | `signals(glob)`, `find(path)`, `watch(...)` |

Headless (CI) mode: `svboard --run tb.py design.f` prints the output and exits
non-zero if any check fails. Use `cargo build --release` for long testbenches
(~10x faster). Set `SVBOARD_PYTHON` to choose the interpreter (default `python3`).

### Samples — [examples/python/](examples/python/)
| File | Shows |
|---|---|
| `tb_01_counter.py` + `counter.sv` | basics: reset, step, check |
| `tb_02_alu_random.py` + `alu.sv` | randomized test vs Python golden model, child-instance access |
| `tb_03_fifo.py` + `fifo.sv` | protocol-style test, arrays, `run_until` |
| `tb_04_hierarchy.py` | hierarchy browsing on `alu.sv` |

```
svboard --run examples/python/tb_01_counter.py examples/python/counter.sv
```

## FPGA board support

The **Board panel** (FPGA-board chip icon on the activity bar, or the
`window.showBoard` setting) turns svboard into a small FPGA IDE:

- **One-click compile & deploy**: 🔨 / 🚀 on the toolbar (or Build / Deploy /
  Build+Deploy inside the panel) run the board's toolchain commands against
  the open project folder. Output streams live into the console; the running
  job can be stopped any time. If the toolchain isn't installed, svboard runs
  the board's one-time **Setup** steps first and then resumes the build
  automatically (see *Toolchains*). The apio flow bootstraps itself: it finds
  a project/ancestor `.venv/bin/apio` (or a system install), and otherwise
  creates a `.venv`, pip-installs apio into it, and fetches its tool packages.
- **On-board I/O simulator**: every board resource (clock, LEDs, buttons,
  UART, GPIO headers …) that matches a top-level port of the loaded design
  gets an interactive widget — press/release buttons, watch LEDs light up —
  wired to the same signals the circuit-board canvas and waveforms show.
  Widgets use standard schematic symbols: an IEC LED (triangle + cathode bar
  with emission arrows when lit, click to toggle) and IEC make-contact
  devices — a hinged-bar normally-open pushbutton (click to press/release)
  and an SPDT changeover switch. Each mapped row also has explicit
  press/toggle controls and a **hotkey chip**: click it, then press any key
  to bind that key to the resource. Bound keys work from anywhere: a key held
  presses a pushbutton (springs back on release), a press flips a switch/LED;
  Esc or × clears the binding.

### Board definitions (JSON — fully extensible)

A board is a small JSON file; no code is needed to support new hardware:

```json
{
  "id": "my-board",
  "name": "My Board",
  "fpga": "XC7A100T-FGB484",
  "constraintFormat": "xdc",
  "defaultIostandard": "LVCMOS33",
  "toolchain": {
    "name": "custom",
    "steps": [["make", "synth"], ["make", "bit"]],
    "upload": ["make", "program"]
  },
  "resources": [
    { "name": "SYSCLK", "kind": "clock",  "pins": ["J19"],         "aliases": ["clk"] },
    { "name": "LED0",   "kind": "led",    "pins": ["M18"], "activeLow": true, "color": "red", "aliases": ["led", "leds"] },
    { "name": "BTN0",   "kind": "button", "pins": ["AA1"], "activeLow": true, "aliases": ["btn"] },
    { "name": "UART",   "kind": "uart",   "pins": ["V2"],          "aliases": ["tx"] },
    { "name": "JP1",    "kind": "gpio",   "pins": [],              "aliases": ["gpio"] }
  ]
}
```

| Scope | Where the file lives |
|---|---|
| bundled | shipped in the binary — `boards/microphase-a7-lite.json` (A7-Lite starter) |
| user | `~/.config/svboard/boards/*.json` |
| workspace | `<project root>/boards/*.json` (overrides the same `id` above) |

`boards/_template.json` is a copy-paste starting point for new hardware.

**Toolchains** decide the Build/Deploy buttons:
`"name": "apio"` → `apio build` + `apio upload` (uses the project's
`.venv/bin/apio` when present; `"venv"` picks another); `"openfpga"` →
openFPGAPro; `"custom"` runs literal `steps`/`upload` command arrays (Vivado
tcl scripts, Yosys+nextpnr Makefiles — anything runnable). `buildArgs` /
`uploadArgs` append extra flags to the built-in flows.

**Toolchain auto-setup** — the optional `"setup"` array in a board's
`toolchain` declares how to install that board's toolchain (one-time, run
before the first build, or on demand via the Board panel's **⚙ Setup**
button). Any board can define its own bootstrap steps; commands run in the
project folder, so paths can be relative:

```json
"toolchain": {
  "name": "custom",
  "steps": [["make", "synth"]],
  "upload": ["make", "program"],
  "setup": [
    ["sh", "-c", "test -d .venv || python3 -m venv .venv"],
    [".venv/bin/pip", "install", "-r", "requirements.txt"]
  ]
}
```

For `"apio"` the setup is built in (no JSON needed): if no apio is found,
svboard creates `.venv`, `pip install --upgrade apio`, then
`apio packages install`; when apio *is* found, setup just refreshes the tool
packages (`apio packages install`, idempotent). Flows without a known
bootstrap (`custom`, `openfpga`) need an explicit `"setup"` array or report a
clear error when the tool is missing. Build/Deploy auto-run setup when the
toolchain is absent, then continue with the original request.

**Board detection** for an open project: the `board.id` setting wins, else an
`apio.ini` `board = …` line names a board, else a JSON under `<root>/boards/`
matches the folder. The panel can also scaffold the project: a starter
`apio.ini` and a generated `<id>.xdc` constraint file mapping the loaded
design's ports to the board's pins (ports are matched by each resource's
`aliases`; `leds[1]`, `led0`, `led_0` all resolve to bus element 1).

The optional `color` on a resource (LED etc.) is a color name (`red`,
`green`, `amber`, …) or `#rrggbb` / `0xrrggbb` hex and tints the simulator
widget: the LED symbol fills and glows in that color and its state label
shows an explicit `ON` / `OFF` (or `unmapped` when the resource has no
matching top-level port — every sim-capable resource always gets a row).

### Example: A7-Lite blinky (`examples/boards/microphase-a7-lite/`)

The bundled `microphase-a7-lite` board definition ships with a complete
starter project: `main.v` (50 MHz → ~0.75 Hz blink on the active-low LEDs),
the matching pin constraints, an `apio.ini`, and a Python testbench:

```sh
cargo run --release -- --run examples/boards/microphase-a7-lite/tb_blinky.py examples/boards/microphase-a7-lite/main.v
```

Open the folder in the GUI (📂 Project) to get the board auto-detected, then
hit 🔨 to build with apio or drive the LEDs/buttons widgets while simulating.

## Source layout
```
src/
  preproc.rs Verilog preprocessor (`define/`undef/`ifdef/`include + expansion)
  lexer.rs   tokenizer (identifiers, sized literals, punctuation)
  parser.rs  recursive-descent parser → ast.rs (parse errors carry the char span
             they were raised at, so they can be put back on a source line)
  diag.rs    syntax diagnostics: the reporting type, one Checker per language and
             the registry that maps a file to its checker (see AGENTS.md)
  ast.rs     AST types (ModuleDef, GenItem, Stmt, Expr, PType)
  sim.rs     elaborator + cycle simulator (scopes, signals, Loc = signal+range,
             value model Val, expr/statement eval, settle/step_half)
  state.rs   the state of the design: capture/apply of every storage element, and
             driving the design from a VCD at one instant
  layout.rs  circuit-board placement, port anchors, wire routing
  board.rs   board JSON parsing, discovery, port matching, xdc/apio.ini generation
  flow.rs    one-click compile/deploy runner (streams toolchain output)
  pytb.rs    Python bridge (line protocol, script process, SDK export) and the
             structural Python syntax checker registered with diag.rs
  theme.rs   Dark+/Light+ themes, vector icons, tabs
  editor.rs  code editor: tokenizer/highlighting, auto-indent, find/replace, line ops
  files.rs   Explorer file operations (new/rename/delete, cut/copy/paste) and file templates
  index.rs   declaration index over the sources: definitions, references, fold regions,
             follow-a-declaration (Ctrl+Click) across files
  search.rs  the search engine: query → matcher, glob include/exclude, bounded file walk,
             hits with previews, the names on a circuit board, and where callouts go
  config.rs  VS Code-style JSON settings (user + workspace scopes, merge,
             autosave modes, grouped settings UI widgets)
  gates.rs   gate-level schematic: expression → gates, layout, symbol drawing
  about.rs   Help menu: build info (BuildInfo), About and shortcuts windows
  export.rs  SVG / PNG export of the board (PNG via resvg)
  main.rs    egui app (canvas painting, panels, waveforms, controls)
```

## Development
```
cargo test                      # unit tests (gate builder/layout/drawing, layout integration, export)
cargo clippy --all-targets      # lints
cargo fmt                       # formatting (gates.rs / export.rs are rustfmt-clean)
```

### Differential parity against Icarus Verilog

The simulation semantics are tested differentially: the same authored RTL and
the same stimulus run in Icarus (`iverilog` + `vvp`) and in svboard, and the
normalized traces are compared sample for sample.

```
make parity              # fast tier (requires Icarus; a skip is a hard failure)
make parity-extended     # fast + elaboration/package/composition tiers
make parity-list         # fixture inventory
make parity-random       # seeded random expression search (SEED=, N=, VECTORS=)
make gap                 # the language-gap scoreboard: one construct per probe, vs Icarus
make gap-check           # the same, failing on anything the project has not admitted
make capstone            # pinned PicoRV32: RTL parity + architectural oracle +
                         # program self-check, reported as three separate layers
                         # (24 fixtures: RV32I baseline, bus wait states, reset during
                         #  execution, a 276-word program, RV32M x2, RV32M with an idle
                         #  external co-processor, two counter configurations, a counter
                         #  value on the bus, compressed instructions, interrupts x2,
                         #  latched/force-masked interrupt sources x3, a request held or
                         #  gone by the time the handler returns x2, PCPI x4 (plain,
                         #  delayed, slow, unresponsive), and an unimplemented
                         #  instruction caught or ignored x2 — see
                         #  tests/capstone/README.md)
make capstone-list       # manifest, source presence, unknown exclusions, provenance
make ci                  # the whole required sequence, exactly as CI runs it
```

`.github/workflows/ci.yml` runs that same sequence on every pull request and on pushes to
`main`; a `v*` tag runs `.github/workflows/release.yml` instead, which builds the
downloadable artifacts from that tag and checks them before publishing (see
[Prebuilt binaries](#prebuilt-binaries)).
Current counts: 721 unit tests (`cargo test`; 25 of them the Icarus comparisons, skipped
without `iverilog`), 7 fast + 15 extended differential fixtures, twenty-four
capstone fixtures (an RV32I baseline, bus wait states, reset during execution, a
276-word program, RV32M twice, RV32M with an idle external co-processor attached, two
counter configurations, a counter value driven onto the bus, a mostly-16-bit compressed
program, two interrupt programs - one plain, one with queue registers and the core timer
- three fixtures that share one interrupt program and differ only in `LATCHED_IRQ` and
`MASKED_IRQ`, a pair whose only difference is when the request stops relative to the
interrupt handler returning, two co-processor programs, and a pair that shows the same
unimplemented CSR write being caught or ignored depending only on `CATCH_ILLINSN`, plus a
co-processor that is merely slow against one that says nothing at all), and the firmware
image oracle whose checks A-F run the fixed-width variants byte for byte against clang
and the compressed one as an instruction stream, plus capstone decoding of every program
byte, a matrix of compressed encodings, and a check that each of the seven
interrupt-enabled fixtures puts its handler at the vector the core will actually jump
to.

The capstone reports three layers per fixture and never merges them: RTL parity
(Icarus against svboard, sample for sample), a program self-check (the commits the
program decided it would make - expected markers in order, and failure markers that
must never appear, checked in each engine), and the architectural oracle where one
applies.  The second layer exists because agreement is not correctness: injecting a
fault into the co-processor device left `rtl-parity=PASS` on both engines and failed
only at the self-check.

A capstone fixture can now drive a level on any declared input for a window of run
cycles (`input_pulses`), which is what made the interrupt fixture possible: one
definition feeds both the Rust stepper and the generated Icarus bench, exactly as
reset pulses do.  The interrupt fixture has no architectural oracle and says so -
PicoRV32's interrupts are custom-0 instructions and internal state, not the
machine-mode CSRs any published specification defines - so it is checked at the RTL
layer only.

The extended tier includes `parity_type_gaps`, which probes packed-struct and enum
types declared at file scope, inline anonymous `struct`/`enum` declarations, and a
module-scope typedef shadowing a file-scope one.  It started life as an expected
failure and turned out to hide four unrelated engine defects - a constant port tie-off
erased by `reset()`, an expression port actual (`.z(b[1:0])`) frozen at its elaboration
value, a submodule inheriting its container's typedefs, and enum member names from an
inline declaration never being registered.  See `tests/parity/README.md`.

request (unit tests, both parity tiers, the capstone and its image oracle, the
measurement rows, and upload of the failure artifacts), and
`.github/workflows/random-parity.yml` runs a scheduled seeded expression sweep on
seeds it has never used before — exploratory, so it reports rather than gates.
Do not block a day of work on a hosted run: a round is done when the local gates are
green (unit tests, both parity tiers, the capstone tier and its image oracle, `make ci`
exit 0).  Push and move on; read the hosted result later, since it is the only view of a
fresh checkout.  That is not a suggestion to ignore it - hosted CI is what caught a
generated firmware image that had never been committed.

Both have been observed on GitHub Actions (job "unit tests + Icarus differential
parity + CPU capstone"): green for runs 42362935386, 42363729195, 42365593578 and
42370313428 on `main`, and red for 42368151174 - not a tool difference but a
generated artifact I had not committed (`tests/capstone/firmware/capstone-2/`),
which the image oracle's check D named precisely.  The firmware directory is now
explicitly un-ignored so a variant cannot be left out again.  `gh run list`
reproduces that check.

Alongside the authored fixtures, `make parity-random` generates expression
designs from a seed and runs both engines on them — 1200 of them currently match
Icarus sample-for-sample, and every rule they exposed is minimized back into
`tests/parity/fixtures/` as a checked-in regression (see
`tests/parity/README.md` for the feature matrix, the defect classes, and the
triage-by-revert procedure).  The generator has its own regressions: it once
emitted designs in which one name was declared twice and one register was driven
by two processes, which would have made any differential result meaningless, so
the emitted text is checked structurally over many seeds.

Fixtures live in `tests/parity/duts` + `tests/parity/fixtures` (schema
`svboard-parity/1`); the capstone — pinned unmodified PicoRV32 (ISC, see
`tests/capstone/picorv32/PROVENANCE.md`), an authored SoC harness, a
deterministic RV32I (plus RV32M in two fixtures) program images and an independent ISS oracle — lives in
`tests/capstone`. Both suites print the two results separately: RTL parity is
only Icarus vs svboard, and the ISS result is never merged into it. Unknown
values fail unless a fixture declares an exclusion, and every excluded sample is
counted and reported. See `tests/parity/README.md` (feature matrix and defect
classes) and `tests/capstone/README.md` (run contract, provenance, deviations).

Also: `python/svboard.py` (the SDK, embedded in the binary) and `examples/python/` (samples).

### Measuring elaboration and simulation

`make stats FILE=<file.f|.sv…> CYCLES=n` (or `svboard --stats …`) prints the
cost of one design, without the GUI:

```
model       scopes, signals, signal bits
elaboration parse + bind + build time and peak RSS
simulation  cycles, elapsed, cycles/second
waveforms   traces, recorded changes, changes/cycle, newest event time, drops —
            the waveform panel's recorder attached to the same stepper, as a
            second pass so the simulation row keeps its meaning
schematic   node and wire counts, whether the view is summarized, build time
drawable    draw operations and draw time (what the GUI would render)
```

The waveforms row is what bounds a user's history depth: on the pinned core, 39
top-scope traces over 4000 cycles produce 4039 changes (2.0/cycle — the clock's own
two edges dominate at that scope) with nothing dropped, and the recording pass costs
nothing measurable on top of stepping (777 ms with recording, 784 ms without).

The schematic and drawable rows are the elaborated-circuit cost the GUI pays
when it boards a design, so they are measured on the same path the GUI uses. The
capstone design gives, on this machine:

```
svboard --stats tests/capstone/cpu_top.f --top picorv32_ez_top --scope core --cycles 616
```

For a same-design comparison against another simulator, give it the identical
file list and the identical number of clock cycles, and compare wall time and
peak RSS (Linux: `/usr/bin/time -v`, macOS: `time -l`); the `--stats` model
rows say what each tool had to elaborate to get there.

#### Engine throughput, and the change that got caught

Cycle simulation of the pinned-capstone design used to run at about 815 cycles/s
(616 cycles in 756 ms).  It now runs at about 2,000 cycles/s (620 cycles in
309 ms): 2.5x faster, with identical outputs.  Four things were wrong, all of
them repeated work that scales with the size of the design rather than with the
work of the cycle:

* **Edge events were re-parsed and re-evaluated on every settle iteration.**
  The sensitivity list of every sequential process was stored as text, and each
  pass split the string and evaluated an identifier expression to read one bit.
  They are now classified once per design and, where the expression is a plain
  signal reference, resolved to a location that is sampled directly.
* **Firing a process deep-cloned its statement tree.**  The pinned core's single
  `always` block is a few hundred statements, cloned on every clock.  Bodies are
  now shared behind an `Rc`.
* **Every write copied the destination signal's whole storage.**  Writes are now
  in place, through one helper that also records that a bit really changed.
* **Combinational settling compared two whole-design bit snapshots per pass** -
  every signal in the design, twice, on every pass, on every half cycle.  It now
  uses a change clock bumped by that write helper, and falls back to snapshot
  comparison only when a network has failed to settle in a few passes, which is
  the only situation where recognising an oscillation matters.

The optimization introduced a bug, and the suite caught it immediately: the
multi-driver (`resolved`) net path wrote storage directly, bypassing the change
clock, so the fixed-point test believed a pass had done nothing and a deep chain
of continuous assignments stalled after a single propagation step.  The failing
test was `deep_combinational_chain_settles_after_input_changes`, which had looked
like cheap insurance when it was written.  Every path that mutates signal storage
now goes through `store_bit`, and that invariant is stated where the counter is
read.

Verification that the speed came free: 283 unit tests, 7 fast + 12 extended
parity fixtures, and the four capstone fixtures with *identical* cycles,
observation counts, commit counts and oracle signatures to the run before the
change, plus 192 seeded random fixtures.

#### Measuring before optimizing again, and what the measurement ruled out

The next throughput round started by counting instead of guessing, with temporary
counters over the settle loop of the pinned-capstone design.  Per clock cycle the
engine calls `settle_combinational` four times (two half steps, plus the settling
around the non-blocking update), and each call converges in **1.5 passes on
average** - so the dependency-ordering idea that had been on the list would have
bought very little, because the fixed-point loop was never iterating many times.
What it found instead was that roughly half of those settles happened when *no
stored bit in the design had moved at all*, most often the settle attached to the
falling-edge half step.

So the engine now remembers the change clock at which the combinational network
last reached its fixed point, and a settle that sees the clock unchanged returns
immediately.  That is sound precisely because every write that changes a stored
bit goes through `store_bit` and bumps the clock - the same invariant the previous
round had to establish - and it is pinned directly by
`a_settled_network_recomputes_only_after_a_bit_really_moves`, which asserts both
that a redundant settle is idempotent and that a real change still walks a
three-deep assign chain in a single settle.

#### The next round of the same measurement: who gets run inside a pass

The same counters were put back over a design with `always_comb` stages, and this
time the number that moved was not the pass count.  Per clock cycle the loop still
made the same passes; what it was doing inside them was re-running **every**
level-sensitive process, every pass, whether or not anything that process reads had
moved.  1,000 cycles of a four-deep `always_comb` chain hanging off a register that
counts once per clock: **16,024 process runs**, for a chain that has to be evaluated
4,000 times.

The engine now works out, at elaboration, which stored signals each level-sensitive
process reads — watching signal reads through indexes and part-selects, the whole
array when the index is a variable, the child instance's signal when the parent reads
through an instance, and the module's own functions when the body calls one — and
re-runs the process only when those bits differ from what it saw on its last run.
The same 1,000 cycles measure **4,012 process runs**, with the same values in the
same places, and `a_level_sensitive_chain_runs_once_per_cycle_rather_than_once_per_settle_pass`
asserts the bound rather than trusting the timing.

Two defects came out of building it, both found by the regular parity tiers rather
than by the new test.  A read of `cells[cidx]` watched the *base* signal of an
unpacked array, whose own bits are element 0, so writes to other cells left the
process holding a stale cell — that was the `parity_select` divergence at observation
42.  And a level-sensitive body that reads nothing at all, only assigning constants,
has an empty read set and so can never see a change: after `reset()` wiped its
outputs along with everything else it would never have run again.

Measured on the pinned design, output-for-output identical everywhere:

    616 cycles    312 ms -> 214 ms   (1,974 -> 2,879 cycles/s)
    2,383 cycles                     3,055 cycles/s
    3,194 cycles  1,512 ms -> 1,022 ms (2,112 -> 3,125 cycles/s)

The gap to `vvp`, which does the same 616 cycles in about 20 ms, is now roughly
11x rather than 15x.  The remaining cost is not the settle structure any more - it
is the per-evaluation cost itself: every intermediate in an expression allocates a
`Vec<Bit>` of one byte per bit.  Closing the rest means changing the value
representation to packed words, which is a much larger and much more invasive
change than the two constant-factor rounds so far, and is recorded here as the
known open item rather than as something a further cleanup will deliver.

## Licence

svboard's own code is dual-licensed under the
[MIT](LICENSE-MIT)/[Apache-2.0](LICENSE-APACHE) licences, at your option — the same
terms as egui and eframe, with the patent grant the Apache branch brings.

That covers this repository **except** material that belongs to other people, which
keeps its own terms and is listed where it lives rather than in a header on every
source file:

| material | terms |
| --- | --- |
| `tests/capstone/picorv32/` (PicoRV32) | ISC — upstream `COPYING` and `PROVENANCE.md` (pinned revision, sha256) sit beside the file |
| `examples/verilog/*.v` | svboard's own — written from module interfaces; what they replaced, and why it was removed, is recorded in [LICENSE_AUDIT.md](LICENSE_AUDIT.md) |
| the crates the binary links, and the fonts egui compiles into it (OFL-1.1, Ubuntu Font Licence 1.0, Unicode data) | their own — [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md), generated by `make notices`, must travel with a distributed binary |
| `iverilog`, `vvp`, apio's yosys/nextpnr, `python3` | not distributed with svboard: started as separate programs, or installed into a project `.venv` when you ask for a build |

[LICENSE_AUDIT.md](LICENSE_AUDIT.md) records how that was established, what is still
unresolved, and what a packager has to carry.
