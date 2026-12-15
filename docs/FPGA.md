# FPGA board support

Board JSON, pin constraints, and Build/Deploy toolchains (apio, openFPGA, vivado, custom).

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

## Board definitions (JSON — fully extensible)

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
openFPGAPro; `"vivado"` → `vivado -mode batch` sourcing `vivado_build.tcl` /
`vivado_prog.tcl` (Board panel **+ vivado.tcl** writes them; finds `vivado` on
`$PATH`, `$XILINX_VIVADO`, or a common `/opt`/`~/Xilinx` install — Vivado itself
is not auto-installed); `"custom"` runs literal `steps`/`upload` command arrays
(Yosys+nextpnr Makefiles — anything runnable). `buildArgs` / `uploadArgs`
append extra flags to the built-in flows. For Vivado, set `"fpga"` to the part
string Vivado expects (e.g. `xc7a200tfbg484-1`).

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
packages (`apio packages install`, idempotent). `"vivado"` reports when the
binary is missing but cannot bootstrap itself (install Vivado, then put it on
`$PATH` or set `$XILINX_VIVADO`). Flows without a known bootstrap (`custom`,
`openfpga`) need an explicit `"setup"` array or report a clear error when the
tool is missing. Build/Deploy auto-run setup when the toolchain is absent,
then continue with the original request.

**Board detection** for an open project: the `board.id` setting wins, else an
`apio.ini` `board = …` line names a board, else a JSON under `<root>/boards/`
matches the folder. The panel can also scaffold the project: a starter
`apio.ini` (apio flow), `vivado_build.tcl` + `vivado_prog.tcl` (vivado flow),
and a generated `<id>.xdc` constraint file mapping the loaded design's ports
to the board's pins (ports are matched by each resource's `aliases`;
`leds[1]`, `led0`, `led_0` all resolve to bus element 1).

The optional `color` on a resource (LED etc.) is a color name (`red`,
`green`, `amber`, …) or `#rrggbb` / `0xrrggbb` hex and tints the simulator
widget: the LED symbol fills and glows in that color and its state label
shows an explicit `ON` / `OFF` (or `unmapped` when the resource has no
matching top-level port — every sim-capable resource always gets a row).

## Example: A7-Lite blinky (`examples/boards/microphase-a7-lite/`)

The bundled `microphase-a7-lite` board definition ships with a complete
starter project: `main.v` (50 MHz → ~0.75 Hz blink on the active-low LEDs),
the matching pin constraints, an `apio.ini`, and a Python testbench:

```sh
cargo run --release -- --run examples/boards/microphase-a7-lite/tb_blinky.py examples/boards/microphase-a7-lite/main.v
```

Open the folder in the GUI (📂 Project) to get the board auto-detected, then
hit 🔨 to build with apio or drive the LEDs/buttons widgets while simulating.
