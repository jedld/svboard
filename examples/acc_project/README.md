# `acc_project` — the clean-diagnostics validation target

A small, self-contained project that stands as the thing a change is checked
against: it elaborates with **no syntax diagnostics** — only the honest notes
about what a cycle-based engine cannot do. Checked with:

```sh
svboard --check examples/acc_project/acc.f
```

The top is `acc_top`, picked among the filelist's own modules.

| File | What it is | Shows |
|---|---|---|
| `accumulator.sv` | a parameterised accumulator | a `function` that answers a value where it is called, an `automatic task` that takes arguments, a `case` the board folds to the mux synthesis builds, wrap detection |
| `acc_top.sv` | the top | a named parameter override (`#(.WIDTH(WIDTH))`) that narrows the leaf's width, named port connections |
| `acc.f` | the filelist | paths relative to the filelist, like every other `.f` here |

The task/function shapes are the ones every testbench is written in, and the
parameter override is how a real filelist pins a width at the top while the leaf
stays parameterised. Run it as a design in the GUI, or drive it from Python the
way `examples/python/` does — the datapath is reset, load, add, subtract, xor,
and wraps at `0xFFFF + 1`.
