# AGENTS.md — contributing / working notes for svboard

Guidance for humans and AI coding agents working in this repository. Keep this
file current when you change how the project is built, tested or structured.

## What this project is

`svboard` is a native Rust desktop app (egui / eframe) that reads a
synthesizable SystemVerilog design (`.sv`/`.v` or a `.f` filelist), elaborates
the module hierarchy, draws it as a circuit board, and simulates it live. It
ships its **own** preprocessor, lexer, parser, elaborator and cycle-based
simulator — there is no dependency on external Verilog tooling (iverilog,
verilator, slang, …). It also embeds an IDE-style editor + project browser and
drives Python testbenches through an in-process bridge.

## Build, run, test

```sh
cargo build                 # debug build
cargo build --release       # release build (what `make` does)
cargo test                  # unit tests (no GUI required)
cargo run -- examples/examples.f
./run.sh                    # self-building launcher used by the desktop entry
make check                  # headless elaboration self-test on bundled examples
```

Useful headless modes (no window — good for CI and agent verification):

```sh
cargo run --release -- --check examples/examples.f   # elaborate + print scopes, exits 0
SVBOARD_TREE=1 cargo run --release -- --check examples/python/alu.sv
cargo run --release -- --export out.svg design.f     # render the board to SVG/PNG
cargo run --release -- --run tb.py design.f          # headless Python testbench
```

Before declaring work done, at minimum run `cargo test` and
`cargo run -- --check examples/examples.f`. Lint with
`cargo clippy --all-targets`; format with `cargo fmt`.

## Source layout

The app is a single binary crate. `src/main.rs` is the egui `App` and owns the
`App` struct; every other file is a `mod` it uses. Rough pipeline:

```
preproc.rs → lexer.rs → parser.rs → ast.rs → sim.rs → layout.rs → paint (main.rs)
```

| File | Role |
|---|---|
| `preproc.rs` | `` `define/`undef/`ifdef/`include `` and macro expansion |
| `lexer.rs`   | tokenizer (identifiers, sized literals, punctuation) |
| `parser.rs`  | recursive-descent parser → `ast.rs` types |
| `ast.rs`     | AST types (`ModuleDef`, `GenItem`, `Stmt`, `Expr`, `PType`) |
| `sim.rs`     | elaborator + cycle simulator (scopes, signals, `Loc`, `Val`, eval, step) |
| `layout.rs`  | board placement, port anchors, wire routing; `Params` spacing knobs |
| `board.rs`   | FPGA board support: board JSON defs (bundled/user/workspace), discovery, resource↔port matching, xdc + apio.ini generation |
| `extensions/` | VS Code-style extension framework: `mod.rs` (registry, manifest discovery, editor/service contribution points, Extensions panel), `pdf.rs` (built-in PDF custom editor), `image.rs` (built-in image viewer: decode via `image`/resvg, zoom/pan, checkerboard alpha grid, pixel readout), `filewatch.rs` (built-in file-watcher service) |
| `flow.rs`    | one-click build/deploy: runs a board toolchain's command chain as child processes, streams output to the console (pump pattern like `pytb.rs`) |
| `gates.rs`   | expression → gate-level schematic, symbol layout + drawing |
| `editor.rs`  | code editor: syntax highlight, auto-indent, find/replace, line ops; `EditorState`, `lang_of`; git gutter stripe + overview rail rendering |
| `git.rs`     | VS Code-style "changed lines": read git baseline (`git show :file`/`HEAD:file`), line diff via `similar`, classify Added/Modified + deletion runs |
| `term.rs`    | embedded OS terminal: portable-pty PTY + vte parser, VT100 emulator (`Screen`), key encoding, egui grid paint; `Book` = tab book |
| `session.rs` | per-project session (`<root>/.svboard/session.json`) + global "Open Recent" (`recent.json`); plain `serde_json::Value` (no derive) |
| `theme.rs`   | Dark+/Light+ `Theme`, vector `Icon`s, tabs/rows/activity buttons |
| `files.rs`   | Explorer file ops (new/rename/delete) + starter templates |
| `config.rs`  | VS Code-style JSON settings (see below) |
| `dialogs.rs` | native file/folder dialogs queued off the UI thread (`dialogs::Runner`; `App::start_dialog` / `App::apply_dialog`) |
| `pytb.rs`    | Python testbench bridge (line protocol, subprocess, SDK export) |
| `export.rs`  | SVG / PNG export of the board |
| `about.rs`   | build info (`BUILD`), About + shortcuts windows |
| `main.rs`    | the `App`: panels, canvas painting, waveforms, controls, dialogs |

`build.rs` bakes git revision/date/rustc into `about::BUILD` — the About
dialog and `--version` read it.

Simulator signal model (`sim.rs`): signals are a flat arena of `Sig` nodes
and a `Loc` (signal + element path + lo/w slice) addresses any bit range.
Two invariants the bit/part-select paths depend on: (1) a *single* packed
dimension (`reg [25:0]`) is a bit vector with `elem_w=1`; only *nested*
packed dims have multi-bit elements. `leaf_of()` must accept packed element
paths (empty `children` is not an error) or `counter[3]` assigns are
silently dropped. (2) Any edge-triggered always block — including plain
`always @(posedge clk)` — must land in `Scope::ffs` (fired once per rising
edge), never `Scope::combs` (re-run each `settle()` pass, multiplying the
update); `parser::parse_always` sets kind="ff" whenever an event uses
posedge/negedge/edge.

## Settings / configuration

Settings use **flat, dotted-key JSON**, VS Code-style. Two scopes are merged
(workspace overrides user):

- User:      `~/.config/svboard/settings.json`
- Workspace: `<project root>/.svboard/settings.json` (only when a folder is open)

Board definitions are separate flat JSON files (not settings): bundled in
`boards/*.json` (compiled in via `include_str!`), overridable by
`~/.config/svboard/boards/*.json` and `<project root>/boards/*.json`; the
active board is selected by the `board.id` setting or auto-detected from
`apio.ini`. Adding a board = adding a JSON file (see `boards/_template.json`);
toolchain flows are `apio` / `openfpga` / `custom` (literal command arrays).
The Board panel (FPGA-chip activity icon) also drives the on-board I/O
simulator widgets that map resources (LEDs/buttons/…) onto top-level ports by alias.

## Extensions (VS Code-style framework)

`src/extensions/` is a VS Code-style extension framework. Extensions are
registered in `BUILTINS` (code is compiled in — Rust can't load native plugins
at runtime) and reconfigured by **manifests**: `extension.json` files in
`~/.config/svboard/extensions/<id>/` (user) or
`<project root>/.svboard/extensions/<id>/` (workspace; wins over user). A
manifest with a known `id` overrides `name`/`description`/`selector`/`enabled`/
`icon_color`; an unknown id is listed as unimplemented. On/off state persists
to `~/.config/svboard/extensions.json`.

Contribution points:
- `customEditors` (selector glob, e.g. `*.pdf`): the extension renders the tab
  instead of the text editor. `draw_leaf` asks `Host::handles` / `Host::render`
  per active tab; `open_file_tab` skips the text cache for handled files;
  save/dirty/rename/delete/close all route through the `Host`.
- `services`: polled once per frame from `App::ui()` via
  `Host::poll_services` (see `extensions::FrameCtx`), plus a `note_saved`
  event on editor saves. The built-in file watcher reverts clean buffers when
  files change on disk; dirty buffers are never touched.

Built-ins: `svboard.pdf` (renders PDFs in a tab with `pdf-render`, lazy page
rasterization + zoom buckets), `svboard.image` (views raster images via the
`image` crate + resvg for SVG; zoom/pan, nearest-neighbour "Pixels" mode,
checkerboard alpha indicator, live pixel readout with hex copy) and
`svboard.filewatch`. The Puzzle activity-bar icon opens the Extensions panel
(enable/disable + selectors); `svboard --extensions` lists the merged registry
headlessly. Selectors support `{a,b}` brace alternatives. Key wiring to remember:
`App::set_root` → `ext.rescan(root)` re-merges workspace manifests and
rebuilds services; renaming/deleting open files must call `ext.rename`/
`ext.close`; extension instances are owned per-path by the `Host`.

`src/config.rs` is the whole system: the `Config` type loads/merges/represents
the documents, `Settings` is the typed view with defaults, `DEFS` is the table
of every setting (key, category, label, description, kind, default), and
`row()` draws a settings row. `main.rs` keeps a `cfg: Config` on `App` and a
`settings_window()` renders the UI (User/Workspace scope tabs, search box,
grouped rows with per-row reset, and a raw-JSON tab).

Key wiring to remember:
- `App::apply_settings()` copies `cfg.merged` into live `App` fields (theme,
  panel visibility, editor font, clock rate, layout `Params`). Call it after
  any config change.
- `App::set_root()` points workspace settings at the opened folder.
- Saving a settings file in the editor reloads it via `Config::is_settings_path`
  + `Config::reload`, then `apply_settings`.
- The theme is still also persisted to `~/.config/svboard/theme` by `theme.rs`
  (legacy pref), while `window.theme` in settings takes precedence when set.

### Auto save
`files.autoSave` = `off` | `afterDelay` | `onFocusChange` | `onWindowChange`,
with `files.autoSaveDelay` (ms). Detection lives at the top of
`App::ui()`: `onFocusChange` saves the tab when `active_tab` changes,
`onWindowChange` saves everything when `InputState::focused` goes false,
`afterDelay` runs through `App::autosave_tick()` (timer restarts each edit).
Dirty-file bookkeeping lives in `App::dirty` + `App::dirty_since`.

When you add a new setting: add a `Def` to `DEFS` in `config.rs`, map it in
`Settings::from_json` + the `Settings` struct, and apply it in
`App::apply_settings()`. The JSON tab, search and reset all pick up `DEFS`
automatically.

## Conventions & gotchas

- **Edition 2024** (`Cargo.toml`), current stable toolchain.
- egui 0.37 / eframe 0.37. Several egui APIs are renamed/deprecated
  (`Panel::show_inside` → `show`, `Id::new` → `Id::unique`/`IdSalt`); warnings
  are expected but keep new code on the non-deprecated forms.
- The GUI can't be exercised by unit tests. Put logic in pure functions/modules
  so it is testable without a window, then call it from `App`.
- Most modules have a `#[cfg(test)] mod tests` — extend the nearest one rather
  than adding a new test harness.
- The editor is a hand-written widget (`editor.rs`), not egui's
  `CodeWidget`; extend its command set there.
- Never run a blocking `rfd` call (`pick_file` / `pick_folder` / `save_file`) on
  the UI thread: on Linux `rfd` parks that thread in `block_on` while it waits
  for xdg-desktop-portal, so the window stops pumping events and the desktop
  environment raises an "Application Not Responding" alert a few seconds later.
  Queue the dialog through `App::start_dialog(kind, closure)` (result delivered
  by `App::apply_dialog`, pumped once per frame from `App::ui`) — same pattern
  as the other pumps (pytb / flow / svbuild / term).
- The board canvas has a navigation **minimap** overlay (bottom-right):
  `minimap_rect` (size/position), `paint_minimap` (overview + viewport marker)
  and `minimap_navigate` (click/drag to jump, wheel to zoom). The minimap's
  `ui.allocate_rect` happens *after* the canvas painter allocation — egui
  resolves overlapping widgets top-down by allocation order, so this is what
  lets a press on the minimap move the view instead of panning the board.

## Editor panes (split view)

The source editor is a tree of panes (VS Code "editor groups"), in `main.rs`:

```rust
enum SplitDir { Columns, Rows }            // side-by-side vs stacked
struct Leaf  { id, tabs, active_tab, editor } // one group: tabs + editor state
struct Group { id, dir, split, first, second } // a draggable split
enum Pane  { Group(Group), Leaf(Leaf) }
```

`App` holds `root: Pane`, `active_pane: u32` (focused leaf id) and
`next_pane_id`. The old single `active_tab` / `editor` fields were replaced by
per-leaf state; `App.active_tab` is now just a mirror of the focused leaf's
active tab (kept via `sync_active_tab`) so unrelated code keeps working.

Key points when editing this area:
- `App::render_panes` computes geometry with `Pane::collect_rects`, draws each
  leaf through the free `draw_leaf` fn (it borrows disjoint App fields), then
  draws draggable dividers (they call `Pane::adjust_split`). The focused pane
  gets an accent border.
- Each pane's egui id is salted by its `id` (`editor::show(..., pane, active)`
  and `editor::has_focus(ctx, path, pane)`), so the same file open in two panes
  keeps independent cursor/scroll/find state and only the active pane consumes
  the global Ctrl+F/H/G/zoom shortcuts.
- `split_active(dir)` splits the focused leaf into a Group; `focus_group(n)`
  focuses the n-th leaf (Ctrl+1…4); `root.prune()` collapses groups whose
  children are all empty after tabs close. Shortcuts: Ctrl+\ (columns),
  Ctrl+Alt+\ (rows).
- Because `draw_leaf` runs under a disjoint borrow of App fields, it cannot call
  `self` methods; closing tabs is deferred into a `to_close` list handled after
  the borrow ends. Keep that pattern if you add interactions there.
- Renames must update tabs in every leaf (`retitle` helper in `commit_entry`).
- `examples/` are third-party Verilog for interop testing; don't "fix" them —
  fix the parser/elaborator so they load.

## Releasing / packaging bits

- `Makefile` targets: `build`, `run`, `debug`, `check`, `install`
  (`~/.local/bin`), `desktop` (XDG menu entry via `run.sh` + `svboard.svg`),
  `uninstall`, `clean`.
- `run.sh` is the self-building launcher the desktop entry points at.
- `python/svboard.py` is the testbench SDK embedded into the binary; keep the
  API in `pytb.rs`, the SDK docstring, and `examples/python/` in sync.
