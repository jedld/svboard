# Python testbenches

Drive the same engine from Python. Sample scripts live in [examples/python/](../examples/python/).

Any `.py` file can drive the circuit while you watch it on the board. In the GUI:
**🐍 New testbench** (creates a template) → edit in the Source view → **▶ Run (Ctrl+R)**.
Output appears in the **Testbench console** tab of the bottom dock; pass/fail is shown in
the status bar. By default a run leaves the middle of the window alone (the board is
**Alt+B** away); a script can also take the centre with `view("both")` or float the
board with `board_window(True)`. Watched signals still go to the waveforms.

**Simulate → Run Testbench** (or ▶ when no `.py` tab is open) runs *this design's* bench, so the
button always has something to run: the Explorer's Python icon group first, then `<top>_tb.py`,
`<top>_testbench.py`, `tb_<top>.py` or `test_<top>.py` in the design's folder and then the project
root, then any `.py` that mentions the top module's name. If the project has none of those, the
command writes a testbench template for the loaded top module beside the design, opens it, and runs
it — the Console says that it created the file.

```python
import svboard as sb
dut = sb.dut                      # top module of the loaded design
sb.view("both")                   # script beside the live board
# sb.board_window(True)           # or float the board in its own window
sb.apply_reset()                  # holds every pin the app reads as a reset
sb.reset_pins()                     # what it detected, and at which level
for i in range(10):
    sb.step()                     # one clock cycle
    sb.check(dut.count.value == i + 1, "count")
dut.u_alu.y.watch()               # reach into children, add to waveforms
dut.count[3].select()             # probe one bit on the board / Inspector
snap = sb.state()                  # checkpoint storage
# ... later ...
sb.restore(snap)
```

API summary (full docs in [python/svboard.py](../python/svboard.py)):

| Area | Calls |
|---|---|
| Signals | `dut.name`, `dut.child.name`, `dut["g_row[0]"]`, `dut.mem[i]`, `dut.q[3]`, `dut.q[7:4]`; `.value` (get/set), `.signed`, `.width`, `.watch()` / `.unwatch()`, `.select()` |
| Time | `step(n)`, `half(n)`, `run()` / `pause()`, `run_to(t)`, `rate(mhz)`, `run_until(cond, max)`, `wait_until`, `apply_reset(signal=, cycles=, active_low=)`, `reset_pins()`, `sim_reset()`, `cycle`, `time_ns` |
| View | `view("board"\|"source"\|"both")`, `board_window(True/False)` |
| State | `state()`, `restore(doc)`, `save_state(path)`, `load_state(path)` |
| Checks | `check(cond, msg)`, `expect(sig, val)`, `fail(msg)`, `log(...)`; `print()` goes to the Console |
| Lookup | `signals(glob)`, `find(path)`, `watch(...)`, `unwatch(...)`, `select(...)` |

Headless (CI) mode: `svboard --run tb.py design.f` prints the output and exits
non-zero if any check fails. Use `cargo build --release` for long testbenches
(~10x faster). Set `SVBOARD_PYTHON` to choose the interpreter (default `python3`).

## Samples — [examples/python/](../examples/python/)
| File | Shows |
|---|---|
| `tb_01_counter.py` + `counter.sv` | basics: reset, step, check |
| `tb_02_alu_random.py` + `alu.sv` | randomized test vs Python golden model, child-instance access |
| `tb_03_fifo.py` + `fifo.sv` | protocol-style test, arrays, `run_until` |
| `tb_04_hierarchy.py` | hierarchy browsing on `alu.sv` |

```
svboard --run examples/python/tb_01_counter.py examples/python/counter.sv
```
