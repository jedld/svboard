# Python testbench samples

API and usage: [docs/PYTHON.md](../../docs/PYTHON.md).

| File | Design to load | Shows |
|---|---|---|
| `tb_01_counter.py` | `counter.sv` | drive / step / expect / watch |
| `tb_02_alu_random.py` | `alu.sv` | random vectors vs a Python golden model, child-instance signals |
| `tb_03_fifo.py` | `fifo.sv` | helper functions, memory (array) access, `wait_until` |
| `tb_04_hierarchy.py` | `alu.sv` | browsing the hierarchy, `signals()` glob, `watch()` |

In the GUI: **Open design…** → pick the `.sv`, then open the `.py` from the project
panel and press **▶ Run** (Ctrl+R).  Headless (exit code 0 = pass):

```sh
svboard --run examples/python/tb_01_counter.py examples/python/counter.sv
```
