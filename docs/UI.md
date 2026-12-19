# Using the window

How the board, Inspector, waveforms, sessions and export behave day to day. For the editor itself see [EDITOR.md](EDITOR.md); for settings see [SETTINGS.md](SETTINGS.md).

## A reset that is actually driven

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

## How the picture is "derived from the Verilog"
- Each module **instance** becomes a box on the board, nested inside its
  parent scope; `generate` blocks (`for`/`if`) become translucent dashed
  scopes, so a 4×4 systolic array elaborates into 16 real PE chips.
- Every **port** is a dot on its box edge (blue = input, amber = output) with a
  live value badge; 1-bit ports turn green when high.
- Every **net** (a `wire`/`logic` driven by a port output or `assign`, and read
  by other ports) is drawn as a routed, color-coded wire; nets with no driver
  in view get a junction dot.

## How wires are routed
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

## Moving a chip by hand
The auto-layout is a suggestion you are allowed to overrule. **Click a chip's body
and drag** — the chip rides under the pointer as an outline, its wires follow on
release, and where it landed is written into the source as a comment:

```verilog
// svboard: place f0 120 -40
module counter(input clk, output [3:0] q);
```

The comment sits above the header of the module that *instantiates* the chip, names
the instance, and gives the offset in board units from wherever the auto-layout put
it. It is yours to edit: move or retype the line, save, and the board obeys; drag
again and the same line is rewritten, never piled up. A directive belongs to the
header its comment block sits directly above, so a note buried in a module body
claims nothing. Nesting is included — a chip moved inside a scope takes its whole
subtree with it. `board.dragToMove` off (or a drag that starts on a port pin, or on
the top-level frame) keeps the old habit where every drag pans the board.

### Flip-flops, muxes and gates too
Zoom until a leaf chip shows its schematic and **the symbols themselves are
grabbable** — drag a flip-flop, mux, AND or summary box and the offset is
recorded the same way, one comment above the header of the module whose logic
it is:

```verilog
// svboard: gplace dff:q 60 40
module counter(input clk, input rst, output reg [7:0] q);
```

The id — shown in the symbol's hover text, and named in the status bar after a
drag — is assigned so it **means the same symbol across relayouts, zooms,
drags of the parent chip, and re-elaboration of an edited file**:

| id shape | what it names | example |
|---|---|---|
| `kind:sig` | a component that names a signal of the module — every flip-flop, mux, gate driving a named net, input/output pin, tap, slice, concat, and summary box (named by the signal it drives) | `dff:q`, `mux:sel_y`, `in:a`, `out:sum`, `block:y` |
| `kind:sig#k` | the same signal named by two components (a register written from two `always` blocks): numbered by source order; a name that never collides is never numbered | `dff:q#0`, `dff:q#1` |
| `kind` / `kind#k` | an **unnamed internal gate** — one with no signal of its own inside an expression | `and`, `and#1` |

Signal-named ids are as stable as the signal name itself. The kind-numbered
ones are the honest limit: they stay put through every redraw and rebuild, but
*rewriting the expression* can renumber them — which is why the hover text
always shows the id, so a comment that stopped matching can be retyped from
the board. The offset is measured from where the schematic's own layout places
the symbol (drag twice and the second move adds to the first, one line always
rewritten), wires re-route from where the symbol lands, and the chip box grows
if the symbol was shoved toward the margin. State-diagram bubbles are not
symbols and keep their own layout.

## Naming your own clock
The auto-clock looks for a top-level port **named `clk`, or ending in `clk`**
(`clk_100m` starts with it, which the rule deliberately does not match, and the
match is case-sensitive). A design whose clock is called `tick`, `CLK`, `gclk`
or `fcpu` can say so directly, in a comment above the module header — the same
comment convention as the placement lines above:

```verilog
// svboard: clk CLK_100M
module sensor(input CLK_100M, input start, output reg [3:0] n);
```

Play then clocks that net: the board blinks, cycles and time advance, and a
Python `tb.run(...)` has a clock to run. The comment names a **port or signal
of the module below it**; one above no header claims nothing, and a name the
design does not have is refused out loud — the ⚠ notes name the comment and the
name it asked for, and a press of play still says in the status bar why nothing
moves. The command-line `--sim` honours the comment too; an explicit
`--clock NAME` there outranks it, because the shell outranks the file.

## Waveform inspector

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
- **An unpacked array reads as its shape.** A signal list row for a
  `reg [31:0] mem [4194304]`-deep memory shows `mem[4194304 × 32b]` — the cell
  count and the cell width — instead of concatenating every cell into a 134M-bit
  wall. Selecting the array opens the block above the list labelled *"4194304
  cells × 32 bits — 16.0 MiB"* with a **Memory panel…** button (see
  [The memory panel](#the-memory-panel)); shallower arrays show cell 0's value in
  the row (`regs[64] = 32'hdead_beef`) and the selected block's edit box, its
  **0**/**1** buttons and its commit all write that same cell. Checkpoints and
  waveform rows still record the whole array, cell by cell.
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
per half clock cycle (see [Simulator model](LANGUAGE.md#simulator-model)) — both when the design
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

## The memory panel

An unpacked array at least 1024 cells deep is a memory, and the Inspector hands it
to a panel of its own: **double-click** its signal row, or select it and press
**Memory panel…** in the block above the list. The panel opens titled with the
array's hierarchical name and its shape — *4096 cells × 8 bits*, *16.0 MiB* — and
defaults to the closest-to-square grid that fits the cell count, so a freshly
opened memory already renders as a picture instead of a wall of numbers.

**Load file…** stores a binary, image or text file into the cells, under one of
six encodings:

- **raw le / raw be** — ceil(w/8) bytes per cell, least- or most-significant byte
  first. A trailing partial cell is zero-padded, and it says so.
- **byte** — one byte per cell, masked to the cell width.
- **hex** — `$readmemh` style: a stream of nibbles, most significant first. `_`
  separators and `//` / `/* */` comments are skipped; `?`/`x` read as unknown and
  `z` as high-impedance, exactly like the Verilog loader.
- **bin** — `$readmem` style: one character per bit, most significant first.
- **text** — UTF-8, one code point per cell, masked to the cell width; invalid
  bytes become U+FFFD with a note.

The cells settle after a load, so combinational logic and the waveform rows see
the new memory immediately. A file shorter than the memory zero-pads the rest
and says how many cells that was; a longer one reports what it dropped. An image
file (PNG, JPEG, BMP, GIF, TIFF, WebP, SVG) decodes through the same pipeline as
the image viewer and sets the grid to its own size.

The **layout** decides how the cell samples become pixels:

- **mono** — one sample per pixel, read as luminance.
- **rgb / rgba** — three or four interleaved samples per pixel.
- **nchw** — plane-major, channel-major (PyTorch / ONNX): all of channel 0, then
  channel 1, …
- **nhwc** — pixel-major (TensorFlow / Keras): every channel of a pixel, then the
  next pixel.

**depth** is how many bytes of a cell the image pipeline works with
(1/2/4/8/16, clamped to the cell's own byte width): a sample's full range fills
0–255 in the rendered image, and an image loaded into memory scales its channels
the same way, so 255 lands at the sample's maximum. **W** and **H** set the grid;
**C** sets the channel count for NCHW/NHWC. Hovering the image reads the texel
back: the pixel coordinate and, for every channel, the cell index and its value.

Zoom is **−** / **+** / **1:1** / **fit** plus a slider; the image scrolls. The
render rebuilds as the design steps — a memory being written by a running testbench
renders live — and stays put on quiet frames. What the render could not say (cells
the image does not cover, samples past the last cell) is printed under it rather
than silently dropped.

## Choosing the base a value is shown and typed in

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

## Saving and restoring the state of the design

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
supported. [`src/state.rs`](../src/state.rs) records the whole comparison.

What a state file cannot hold, it does not pretend to: pending `#` delays and suspended
`initial`/task processes (a Python testbench parked in `wait_until` is not restorable), and
combinational nets, which are recomputed from the storage that was restored instead of remembered.
A state file is a **starting** state — load it and the next half clock continues from there.

## Opening projects — sessions & "Open Recent"
File **→ Open Folder…** (or drag a folder onto the window) opens a project folder
as the workspace: the Explorer roots there and the board / extensions scanners
pick up the project. **File → Open Design…** opens a single design file.
Whichever way a design is opened — dialog, Explorer click, tab switch — the
elaboration runs on a worker: the window keeps painting, the status line reads
*"loading …"*, and the board swaps in when the design is ready, so a
testbench with million-cell memories does not freeze the window while it
elaborates. **File → Open Recent** is a submenu — hover it, or click it, and the last 10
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

The view a file was left in is also what a *new* file gets by kind: designs (`.sv`/`.v`/…
and `.f` filelists) and annotated Python testbenches keep the board, while everything else
— docs, configs, notes — opens in the code view on first sight, so a README lookup never
leaves the circuit board in the way. Markdown files render in that code view as a preview
(see [Editor → Markdown previews](EDITOR.md#markdown-previews)).

## Integrated terminal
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

## Exporting the circuit as SVG / PNG
Click the **export** icon (top-right of the breadcrumb bar) and choose a `.svg` or `.png` file name.
The whole board is rendered with the current theme and the live signal values. From the command line:
```
svboard --export circuit.svg design.f            # or circuit.png; add --light for the light theme
```

## Internal logic gates
Leaf modules show their internal logic as a schematic using standard (IEEE distinctive-shape) symbols:
AND, OR, XOR, NAND, NOR, XNOR, NOT (bubbles for inversion), multiplexers (from `if`/`case`/`?:`),
D flip-flops with clock notch (and async reset pins) for `always_ff`, and boxes for arithmetic,
comparison and shift operators. Wires are coloured by live value, and wide buses show their value.
Bus shaping gets symbols that say what it does: `{a, b, 2'b01}` is a join funnel whose input
pins name the output bits each carries (`[7:4]`, `[3:2]`, `[1:0]`), replication is the same
funnel with the copy count inside (`×4`), and a bit slice is a small funnel wearing its whole
window (`[7:4]`, `[5+:3]`). A part whose width the source does not write down is labelled with
its spelling — a range guessed from a width nobody declared would be worse than no range.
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

## Menu bar & Help
The menu bar has **File** (new file/folder, export, quit), **View** (fit, splits, word wrap,
settings, theme, and the code/board split), **Panels** (check-marked entries for Explorer, Inspector, Testbench Console,
Terminal, Waveforms, Output, Simulations and the Status Bar — where a panel has a setting, the menu
writes it, so the choice is remembered across restarts), **Simulate** (see below), and **Help**.
Help → **About svboard**
shows the logo, version, git revision/branch (marked `-dirty` for uncommitted builds), build date, target,
compiler and developer info, with a *Copy build info* button for bug reports. It also lists keyboard/mouse
shortcuts and links to this guide, the issue tracker and the commit history. `svboard --version` prints the same
build information. Build metadata is captured by `build.rs`.
