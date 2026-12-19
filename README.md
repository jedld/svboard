<p align="center">
  <img src="svboard.svg" width="132" alt="svboard logo">
</p>

<h1 align="center">svboard</h1>

<p align="center"><strong>Open a SystemVerilog design. See the circuit. Step the clock.</strong></p>

<p align="center">
  <a href="#quick-start">Quick start</a> ·
  <a href="#prebuilt-binaries">Downloads</a> ·
  <a href="#what-it-looks-like">Screenshots</a> ·
  <a href="#how-it-compares-with-icarus-verilog">vs Icarus</a> ·
  <a href="#features">Features</a> ·
  <a href="#docs">Docs</a> ·
  <a href="CHANGELOG.md">Changelog</a> ·
  <a href="https://github.com/jedld/svboard/releases">Releases</a>
</p>

<p align="center">
  <img src="assets/screenshots/board.png" width="1000" alt="svboard showing a hierarchical 16-input multiplexer as a circuit board">
</p>

<p align="center"><sub><code>examples/verilog/16by1_hier.v</code> — chips are module instances, ticks on
traces are bus widths, wires route around modules instead of through them.</sub></p>

**svboard** turns synthesizable SystemVerilog (`.sv` / `.v`, or a `.f` filelist) into a live
circuit board: nested chips, edge pins, routed nets, values that update as you run. The picture
comes from elaboration — multiplexers, registers, and gates the front end actually built — not
from hand-drawn annotations on the source.

It is a native Rust desktop app ([egui](https://github.com/emilk/egui)) with its own preprocessor,
parser, elaborator, and cycle-based simulator. You do not need `iverilog`, Verilator, or slang
installed to open a file and poke at it. Around that engine is a small IDE: Explorer, editor tabs,
search (files and board), waveforms, Inspector, terminal, and per-project sessions.

**It is not** a synthesis tool, a formal verifier, or a drop-in replacement for a full
event-driven simulator. Use it when you want to *see* what the RTL became and drive it from the
keyboard or a short Python script. For overnight regression farms and deep timing semantics, keep
Icarus / Verilator / commercial tools in the loop (see [vs Icarus](#how-it-compares-with-icarus-verilog)).

Contributors and coding agents: day-to-day build/test conventions live in [AGENTS.md](AGENTS.md).
How-to guides for the window, editor, language, Python, and FPGA flows live under [docs/](docs/).

## What it looks like

Screenshots below are from this build (`make screenshots`) — real UI, real examples, no mock-ups.

### Source and board together

<p align="center">
  <img src="assets/screenshots/split.png" width="1000" alt="Split view: source on the left, circuit board on the right">
</p>

<sub>**Alt+B** splits the centre; **Alt+Shift+B** stacks board under source. Each file remembers
its own view. **Ctrl+Click** a module name in source, or a chip on the board, to jump to the
declaration (board stays visible in split).</sub>

### Zoom: block diagram when far, gates when close

Zoom out on a busy hierarchy and child chips do not shrink into unreadable dots. When instances
are too small on screen, the parent paints as a solid block (`instance : module`, with a hint to
double-click). Zoom or double-click in to open that scope; gate schematics appear only when a leaf
is large enough to read them. Inter-module wiring that leaves a block still draws; wiring trapped
inside a collapsed chip stays hidden with it.

### State machines as diagrams (toggleable)

A classic FSM — clocked `state` plus a `case (state)` that drives the next state with constants —
is drawn as bubbles and arcs instead of a nest of multiplexers. The live state is highlighted.
**Layout → State Diagrams** (or the **FSM / Gates** button on the board bar when an FSM is present)
switches back to the circuit view of the same leaf. `examples/fsm_light.sv` is the small example
used in the figures below.

<p align="center">
  <img src="assets/screenshots/fsm.png" width="520" alt="Three-state FSM drawn as bubbles and arcs">
  &nbsp;
  <img src="assets/screenshots/fsm_circuit.png" width="520" alt="Same FSM as a gate/mux schematic">
</p>

<p align="center"><sub>Left: state diagram (default). Right: the same module with
<strong>State Diagrams</strong> off / <code>--export --circuit</code>.</sub></p>

### `case` as the mux it is

<p align="center">
  <img src="assets/screenshots/muxfold.png" width="620" alt="Decoder drawn as one multiplexer">
</p>

<p align="center"><sub><code>examples/verilog/2by4.v</code> (`--export --light`). A four-arm
<code>case</code> folds to one mux with select values on the arms. Turn off
<strong>Layout → Fold case multiplexers</strong> if you want the expanded comparators.</sub></p>

Inside a leaf, continuous assigns and primitives become a gate schematic:

<p align="center">
  <img src="assets/screenshots/adder.png" width="700" alt="Full adder gate schematic">
</p>

<p align="center"><sub><code>examples/verilog/full_adder.v</code> — XOR/AND/OR with named nets.</sub></p>

### Waves and keyboard drive

<p align="center">
  <img src="assets/screenshots/waves.png" width="1000" alt="Waveform panel and Inspector">
</p>

<sub>Watch signals by name (survives re-elaborate and session reload). Import VCD from other tools.
**1**–**9** toggle one-bit inputs of the scope on screen; **Space** run/pause; **→** full cycle;
**Shift+→** half cycle. Reset finds pins named like `nrst` / `rst` and pulses them.</sub>

<p align="center">
  <img src="assets/screenshots/run.png" width="1000" alt="Counter running with waves">
</p>

### Also in the box

- **Sessions** — reopen a folder and get tabs, design, waves, panels, and view-per-file back ([docs/UI.md](docs/UI.md)).
- **Design state** — save/restore values by hierarchical name; load a VCD time as a starting point ([docs/UI.md](docs/UI.md)).
- **Search** — one query over files and over chips/ports/nets on the board ([docs/EDITOR.md](docs/EDITOR.md)).
- **Python** — `import svboard` against the same engine ([docs/PYTHON.md](docs/PYTHON.md)).
- **FPGA helpers** — board JSON, XDC / `apio.ini` / Vivado Tcl, Build/Deploy ([docs/FPGA.md](docs/FPGA.md)).
- **Export** — `svboard --export out.svg design.f` (same layout as the window).
- **Editor** — diagnostics, folding, git gutters, split panes, integrated terminal, VS Code-style JSON settings ([docs/EDITOR.md](docs/EDITOR.md), [docs/SETTINGS.md](docs/SETTINGS.md)).

## How it compares with Icarus Verilog

Icarus is the oracle this repo measures against (`make gap`, `make parity`, `make capstone`).
Numbers below are from the current tree, not marketing copy.

| | `iverilog` + `vvp` | `svboard` |
|---|---|---|
| Output of a run | VCD → another viewer | Live circuit + values in one window |
| See what an `always` / `case` became | ✗ | ✓ (optional fold of `case` → mux) |
| Poke pins, step clock, dive into instances | ✗ | ✓ |
| Waveforms | dump + GTKWave | in-window; VCD in and out |
| Resume / checkpoint | ✗ | saved state or VCD time |
| Workspace (tabs, watches, per-file view) | ✗ | sessions |
| Scripting | PLI/VPI or `initial` | Python on the engine |
| FPGA pin maps / Build-Deploy | ✗ | ✓ (`apio` / `openfpga` / `vivado` / custom) |
| Full `#delay` / event regions / strength | ✓ | partial — see gap scoreboard |
| Language coverage | large | smaller synthesizable subset; gaps are **reported**, not silently faked |
| Speed | bytecode | interpreter — for designs you are studying, not farm-scale regressions |

How we keep that honest:

- **`make gap`** — 47 one-construct probes vs Icarus. Today: **26 modelled**, 2 modelled with a note,
  8 refused, 5 approximated, 6 no-oracle, **0 quietly wrong**. Claims in `tests/gap/gap.json` are a ratchet.
- **`make parity`** / **`make capstone`** — differential traces and PicoRV32 fixtures; details in
  [AGENTS.md](AGENTS.md) and `tests/capstone/README.md`.
- **Bundled examples** — awkward Verilog-2001 in `examples/verilog/`; **24 / 25** match Icarus
  (`tlfsm.v` is the known holdout — `#1` inside `always @*`).
- **`cargo test`** — unit/GUI tests (Icarus comparisons need `iverilog` and stay ignored until asked).

## Quick start

```sh
cd svboard

./run.sh                       # auto-builds if needed; an empty window shows what to open
./run.sh examples/examples.f   # open a specific filelist / source
make run                       # same thing through the Makefile

# install so it can be started from your app menu (GNOME/KDE):
make install                   # puts the binary in ~/.local/bin/svboard
make desktop                   # adds a "svboard" launcher + icon to the menu
```

Started with nothing to open, svboard shows a card instead of a blank canvas: open a
project folder, open one design file, write a new design from a starter module, load the
bundled counter, or jump back to a recent project. It disappears as soon as anything is on
screen. `make install` + `make desktop` are reversible with `make uninstall`.

Other Makefile targets: `build` (release), `debug`, `check` (headless elaboration on the
bundled examples), `package`, `clean`. Extra GUI args go through `ARGS`
(`make ARGS=examples/verilog/tlfsm.v run`).

## Prebuilt binaries

[Releases](https://github.com/jedld/svboard/releases) carry three shapes, built from the
same tag the binary reports:

| file | what it is |
|---|---|
| `svboard-<ver>-linux-x86_64.tar.gz` | portable Linux build: unpack, run `bin/svboard`. The `README.md` inside names the glibc floor, measured off the finished binary. `./install-desktop.sh` adds a menu entry pointing at wherever you unpacked it. |
| `svboard_<ver>_amd64.deb` | Ubuntu/Debian: `sudo apt install ./svboard_<ver>_amd64.deb`. |
| `svboard-<ver>-macos-aarch64.dmg` / `.tar.gz` | `svboard.app` for Apple silicon, signed ad-hoc. First launch needs **right-click → Open** (no Apple Developer ID on this build). |

`SHA256SUMS.txt` sits beside them. The release notes are the CHANGELOG section for that version.

## Build

```sh
cd svboard
cargo build --release        # or: cargo run
```

## Bundled examples

[`examples/verilog/`](examples/verilog/) is plain Verilog-2001 written to stress the front
end. File-by-file notes are in that folder's README. Sources are svboard's own (MIT/Apache-2.0);
provenance of what they replaced is in [LICENSE_AUDIT.md](LICENSE_AUDIT.md).

```sh
cargo run --release -- examples/verilog/16by1_hier.v
cargo run --release -- examples/examples.f          # mux16 top
```

Optional Icarus checks: `cargo test example_parity -- --ignored` (needs `iverilog`/`vvp`).

## Command line

```sh
# GUI — design, filelist, or project folder (restores that folder's session)
cargo run --release -- examples/examples.f
cargo run --release -- examples/python/alu.sv
cargo run --release -- ~/workspace/myproj

# Headless
cargo run --release -- --check examples/examples.f
SVBOARD_TREE=1 cargo run --release -- --check examples/python/alu.sv
cargo run --release -- --export out.svg examples/examples.f
cargo run --release -- --export out.svg examples/fsm_light.sv --circuit   # gates, not FSM bubbles
cargo run --release -- --run examples/python/tb_01_counter.py examples/python/counter.sv
cargo run --release -- --vcd examples/python/counter.sv --all --watch q,nrst --cycles 40
cargo run --release -- --read-vcd trace.vcd
```

A `.f` filelist lists sources relative to its own directory. Opening a single `.sv`/`.v`
also pulls sibling dependencies from the same folder; use a filelist when you need an
explicit set or order. Details: [docs/LANGUAGE.md](docs/LANGUAGE.md).

## Features

| Region | What it does |
|---|---|
| **Top bar** | Open · Project · Reload · Run/Pause · Step · Reset · Build/Deploy · clock rate · cycle/time |
| **Left** | Explorer (files, cut/copy/paste) or project Search |
| **Centre** | Editor tabs and/or live circuit board (Alt+B split); per-file view memory |
| **Right** | Inspector (value + base; memory panel for deep arrays) and signal browser |
| **Bottom** | Waveforms and testbench console / integrated terminal |
| **Board panel** | FPGA board picker, Build/Deploy, I/O widgets |

Handy keys: **Space** run/pause · **→** / **Shift+→** full / half cycle · **1**–**9** toggle
one-bit inputs of the scope on screen · **Alt+B** source+board · **Ctrl+Click** follow a
declaration (source or chip) · **Ctrl+R** run the design's Python testbench.

More detail: [docs/UI.md](docs/UI.md) (board, waves, sessions, reset) and
[docs/EDITOR.md](docs/EDITOR.md) (editor, Explorer, search).

## Docs

| Doc | Covers |
|---|---|
| [docs/UI.md](docs/UI.md) | Reset, board picture & routing, waveforms, memory panel, number bases, design state, sessions, terminal, export |
| [docs/EDITOR.md](docs/EDITOR.md) | Explorer, diagnostics, folding, panes, goto, search, git marks, extensions |
| [docs/SETTINGS.md](docs/SETTINGS.md) | VS Code-style JSON settings and autosave |
| [docs/LANGUAGE.md](docs/LANGUAGE.md) | Supported SystemVerilog subset and simulator model |
| [docs/PYTHON.md](docs/PYTHON.md) | Python testbench bridge (`import svboard`) |
| [docs/FPGA.md](docs/FPGA.md) | Board JSON, XDC, apio / openFPGA / vivado / custom Build-Deploy |
| [AGENTS.md](AGENTS.md) | Build, test, CI, packaging, source layout — for contributors and agents |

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
| `iverilog`, `vvp`, apio's yosys/nextpnr, Vivado, `python3` | not distributed with svboard: started as separate programs, or installed into a project `.venv` when you ask for a build |

[LICENSE_AUDIT.md](LICENSE_AUDIT.md) records how that was established, what is still
unresolved, and what a packager has to carry.
