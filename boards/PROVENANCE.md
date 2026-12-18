# Board definition provenance

`boards/microphase-a7-lite.json` is svboard's own JSON file — the schema, aliases,
resource names and toolchain wiring are authored here. What cannot be authored here are
the **pin assignments** it records: those are facts about a physical board, and the table
they were read from was not written down at transcription time. This file records what the
table was checked against afterwards, which is verification, not a claim about where it
came from.

## microphase-a7-lite.json — verification record (2026-12-17/18)

Every pin in the file was checked, pin by pin, against three independent public sources:

1. **Vendor schematic** — `A7-LITE_R11.pdf`, footer: *MicroPhase Inc.
   (www.microphase.cn), "09 KEY LED USB-UART SD", A7-LITE Schematic, Rev 1.1, dated
   Wednesday, June 22, 2022* (sheet 9 of 14; the PDF's own document properties name
   `a7-lite_20220622.opj`). A copy is carried in the community repository below; the
   downloaded file's sha256 is
   `8d597402111c00f1e182e629cc287178011f90849745b365a336fd07b8201a99`.
   Sheet 4 carries the FPGA-side nets (`M18`/`N18` → `LED1`/`LED2`), sheet 9 the
   peripheral wiring.
2. **litex-hub/litex-boards** — `litex_boards/platforms/microphase_a7_lite.py`, master
   at `9a5961a645f9` (2026-12-15).
3. **aleiei/A7-LITE-xdc** — `a7_lite_master.xdc`, branch `main` at `f65df1a25be2`
   (2026-07-13); that repository carries the vendor schematic as its own cross-check.

| svboard resource | pin | schematic | litex-boards | aleiei XDC |
| --- | --- | --- | --- | --- |
| SYSCLK 50 MHz | `J19` | ✓ 50 MHz osc | ✓ `("clk50", 0, Pins("J19"), LVCMOS33)` | ✓ `CLK_50M`, `create_clock` 20 ns |
| LED1 (D6) | `M18` | ✓ sheet 4, LED on sheet 9 | ✓ `user_led 0` | ✓ `LED1` |
| LED2 (D5) | `N18` | ✓ sheet 4, LED on sheet 9 | ✓ `user_led 1` | ✓ `LED2` |
| KEY1 | `AA1` | ✓ K1 on sheet 9 | ✓ `user_btn 0` | ✓ `KEY1` |
| KEY2 | `W1` | ✓ K2 on sheet 9 | ✓ `user_btn 1` | ✓ `KEY2` |
| UART TX (CH340) | `V2` | ✓ U17 CH340E, sheet 9 | ✓ `uart_p. tx Pins("V2")` | ✓ `UART_TX` |
| UART RX (CH340) | `U2` | ✓ U17 CH340E, sheet 9 | ✓ `uart_p. rx Pins("U2")` | ✓ `UART_RX` |
| fpga `XC7A200T-FBG484` | — | ✓ board part | ✓ variant `200t` = `xc7a200t-fbg484-2` | ✓ |
| `defaultIostandard LVCMOS33` | — | ✓ rails are `VCC_3V3` | ✓ every pin `LVCMOS33` | ✓ |

The electrical claims the JSON makes were read off the schematic itself, not copied from
a constraints file:

- **`"activeLow": true` on both LEDs** — sheet 9: `VCC_3V3` → D6/D5 diode → 1K resistor
  (R85/R87) → net `LED1`/`LED2`. The anode is on the 3V3 rail, so the FPGA lights the LED
  by driving the pin low.
- **`"activeLow": true` on both keys** — sheet 9: K1/K2 (SW_2P) switch to GND through a
  100R series resistor (R81/R83) into the net; pressed = 0. (No external pull-up is shown
  on the sheet, so a design should enable the FPGA's internal pull-up on these pins.)
- **`"color"` on the LEDs was corrected red → green** during this verification: sheet 9
  labels D6/D5 `GREEN_LED`, and litex-boards names the same pins `green_led 1/2`. The
  board shipped in svboard ≤ 0.6.0 called them red; that was a transcription error.

What is *not* claimed: that the original transcription in svboard's initial commit was
made from any of these documents. It was probably made from a document like them, but
nobody wrote that down, and an invented source is worth less than a missing one. What
matters publicly is that the shipped values demonstrably agree with the vendor schematic.

Licence note: pin tables are facts, and facts are not copyrightable; the concern
`LICENSE_AUDIT.md` raises is a *verbatim copy of someone's table*, which this file's
comparison addresses — the JSON here uses svboard's own schema and naming, and every
shared value is a bare pin name.
