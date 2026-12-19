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
cargo build --release       # release build (what `make` does; thin LTO, codegen-units = 1)
cargo build --profile profiling   # release + line tables, for callgrind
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

macOS hosts get two extras to know before a suite looks broken: the headless
Explorer tests build their temp projects under `temp_dir()`, which on macOS sits
behind the `/var` → `/private/var` symlink — the app canonicalises every path it
opens, so a test that compares against the un-canonical spelling is comparing two
spellings of one folder (`tree_project` canonicalises for this reason); and the
differential harnesses put every `iverilog -I <dir>` **before** the source files,
because Icarus 13 (Homebrew's current) forwards anything after the first source
to the preprocessor verbatim, where a trailing `-I` fails as a file named `-I`,
while Icarus 12 tolerated the flag anywhere.

Before declaring work done, at minimum run `cargo test` and
`cargo run -- --check examples/examples.f`. Lint with
`cargo clippy --all-targets`; format with `cargo fmt`.

`make gap` is the language-gap scoreboard (`src/gap.rs`, `tests/gap/`): one small design per
construct, handed to Icarus and to svboard, each with a *claimed* class in `tests/gap/gap.json`
— modelled, refused, approximated, quietly-accepted. Two rules go with it, and they are the
reason it exists:

- **A construct is never accepted in silence.** If svboard parses something and answers
  differently from the oracle without saying anything, that cell is `quietly-accepted`, and
  fixing the behaviour *or* refusing the construct where it is written are both acceptable —
  leaving it is not. Eight cells were in that state when the scoreboard was introduced; none are
  left, which is why `make gap-check` is a required CI step and `make gap` is what to run before
  touching the front end or the engine.
- **The manifest is a ratchet, and it changes in the same commit as the behaviour.** Fixing a
  construct moves its claim (`make gap --bless` measures the move); a claim that no longer
  matches what the engine does — in either direction — is reported. Do not lower a claim to
  make a run green, and do not raise one in the hope the code catches up.

## The CI machine, and what its minutes cost

- `svboard` is a **private** repository, so Actions time is metered against the account. A full
  CI run is tens of Linux minutes; a macOS release run is billed at a multiple of that. Ten pushes
  in a day — parity, capstone, three macOS packaging rehearsals — spent the allotment, and past
  the allotment every job fails **in seconds with no steps and no log**, which looks exactly like
  broken YAML. It is not: the reason is an annotation on the check run, which the Actions UI hides
  and this prints — take the job's `databaseId` from `gh run view <run-id> --json jobs --jq
  '.jobs[0].databaseId'`, then `gh api repos/jedld/svboard/check-runs/<id>/annotations`. Verbatim
  from the v0.4.0 tag's runs: *"The job was
  not started because recent account payments have failed or your spending limit needs to be
  increased. Please check the 'Billing & plans' section in your settings."* Check the minutes and
  the payment method before debugging the workflow file.
- `runs-on` names are **retired on a schedule** and a retired name fails the same silent way: the
  job is created, gets no runner, and the run goes red in ~2 seconds. Both workflows ask for
  `ubuntu-latest` / `macos-latest`. For the Linux release job that has a real consequence — the
  glibc floor of the portable archive is the build host's floor — which is why the floor is
  *measured* off the finished binary by `tools/package.py`, printed in the packaging log and in
  the archive's README, and never assumed. To ship a lower floor again, build inside an old distro
  container; do not resurrect a retired label.
- The workflows spend minutes only where they buy something: `paths-ignore` keeps documentation
  pushes from triggering a twenty-minute gate (fixtures, examples and `src/` always run it);
  `actions/cache` covers the cargo registry, git checkouts and `target`, keyed on `Cargo.lock`
  plus the source tree; the macOS release job is an input on `workflow_dispatch` and always built
  for a tag.
- A commit that only touches CI plumbing may carry `[skip ci]`, so plumbing does not spend the
  allotment it exists to protect.
- When CI cannot run at all, a tag can still be released, but the release page has to say what was
  built where: `make package` on the current host, `gh release create`/`gh release upload` with
  `SHA256SUMS.txt`, and a note naming the build host, the measured glibc floor and the artifacts
  that host cannot honestly produce (a Linux machine does not produce a macOS bundle). The floor
  moves with the host — 0.3.0's archive stated GLIBC 2.35 (`ubuntu-22.04`), 0.4.0's states 2.39
  (built on an Ubuntu 24.04 desktop) — which is exactly why `tools/package.py` measures it off the
  finished binary instead of writing down what the last release said. Check the finished files, not
  the build step: `bin/svboard --version` must name the tag, a `--check` run against
  `share/svboard/examples/examples.f` must elaborate out of the unpacked archive, and `dpkg-deb -I`
  must show the dependency lines `dpkg-shlibdeps` read off the packaged binary.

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
| `parser.rs`  | recursive-descent parser → `ast.rs` types; parse errors keep the char span they were raised at (`errors` / `error_spans` are parallel) |
| `diag.rs` | language-neutral syntax diagnostics: `Diag` (line + message), a `Checker` trait per language, and `checker()` — the one registry mapping `editor::Lang` to its analysis; also maps parser token spans back onto the lines of the file being shown (`preproc::line_map`) |
| `ast.rs`     | AST types (`ModuleDef`, `GenItem`, `Stmt`, `Expr`, `PType`) |
| `source_resolve.rs` | opening one file: sibling dependency + package discovery, ambiguity, choosing the opened file's own top |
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
| `state.rs`  | the state of the design: `capture`/`apply` (JSON, one entry per storage element, hierarchical names), `from_vcd` (drive the design from a dump at one time), and the research note on why no standard save format exists |
| `theme.rs`   | Dark+/Light+ `Theme`, vector `Icon`s, tabs/rows/activity buttons |
| `files.rs`   | Explorer file ops (new/rename/delete, cut/copy/paste) + starter templates, `is_hdl`, `hdls_under` (the project's own sources) |
| `index.rs`   | per-file declaration index: definitions, identifier occurrences, fold regions, cross-file `goto`, the `followable` underline list, and `find_module` (a board chip's module type by name) |
| `search.rs`  | the search engine, egui-free: `Query`→`Matcher` (plain text or regex, case, whole word), `Globs` include/exclude, the bounded file walk and its caps, hits with previews and byte ranges, `Report::merge`/`order`, `board_hits` (the names a circuit board draws), and `place_callouts`/`leader` (where the boxes go) |
| `fold.rs`    | code folding: `project`/`write_back` (the shown-buffer projection that keeps hidden bodies verbatim), `toggle`, and `match_pair` (the bracket/block-keyword pair the caret is on) |
| `config.rs`  | VS Code-style JSON settings (see below) |
| `dialogs.rs` | native file/folder dialogs queued off the UI thread (`dialogs::Runner`; `App::start_dialog` / `App::apply_dialog`) |
| `pytb.rs`    | Python testbench bridge (line protocol, subprocess, SDK export); also the `diag::Checker` for `.py` (structural: brackets, quotes, block-header colons) |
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

Opening **one** file goes through `source_resolve::resolve`, which separates
*declaring* a definition from merely *mentioning* it: `Preproc` records the
output-line ranges that arrived through an `` `include ``, and
`preproc::declared_modules` turns them into the module names the requested file
declares itself. Two rules depend on that list: the top is chosen among the
opened file's own modules (so `` `include ``ing a busy helper cannot steal the
board — Johnson.v used to draw DFlipFlop.v), and a dependency is ambiguous only
between files that *declare* it (examples/verilog/RippleUp.v used to fail outright
because Johnson.v contains DFlipFlop through an include of DFlipFlop.v). A `.f`
filelist keeps the plain `pick_top` heuristic instead. On the board, port
name/value pills are painted *inside* their scope's border, so `layout::edge_w`
holds a non-leaf's child grid back from its left and right edges by its widest
pill (capped at `GATE_MARGIN`); without that lip a top-level bus pill lands on
the outermost child's port pills.

**Syntax diagnostics.** `src/diag.rs` is the reporting side of "show me what did
not parse"; the analysis side belongs to each language. `Diag { line, msg }` is
language-neutral, every analysis implements `Checker`, and `checker(Lang)` is
the *only* registration — the editor, the board overlay, the status bar and
`--check` all go through `check()`, so a new language (Tcl, `.FDC`, TOML) needs
a `Checker` next to whatever parsing that language already has plus one line in
that match arm. Verilog uses the real front end (`Parser::with_spans` over
`lexer::tokenize_spans`): `preproc` now records `line_map`, the source line each
preprocessed line came from, so token char spans become source lines and text
that arrived through an `` `include `` is blamed on the `` `include `` line — the
line the reader can act on. Two placement refinements keep the mark where the
hand goes: `expected ';'` steps back to the statement that lost the semicolon,
and `expected 'endmodule'` names the module's own header. Both apply only to
lines the file owns. Python (`pytb::SyntaxChecker`) has no grammar here — the
testbench runs in a real interpreter — so it checks structure only (unclosed /
mismatched brackets, unterminated strings, block keywords with no `:`), using
`editor::tokenize` with a code/island bitmap so brackets and colons inside
strings and comments are ignored; it deliberately reports nothing about anything
subtler. `App::diag_cache` (per open buffer, re-run after ~0.35 s of typing) is
what the editor squiggles; `App::load_diags` (computed in `install_design` and
on failed loads by `App::diagnose`) is what the board lists. The wording of the
board overlay lives in `App::notice_lines` — text, style, what a click opens and
what a copy gives — which `diag_notice` lays out and `notice_clip` /
`notice_clip_all` put on the clipboard, so the panel and the clipboard cannot
disagree and neither needs a window to test. Its rows are allocated *before*
`paint_board`, like the minimap, so a click opens that line instead of probing
the port underneath; **every** row is allocated, not just the clickable ones,
because a row must also be right-clickable to copy it. Two egui facts make that
work and are easy to break from inside: a context menu is remembered by widget id
across frames, so rows are named from their own text (`Id::unique` would be a new
id every frame, which is exactly wrong here), and `Response::context_menu` must
be called on every frame the menu is open, not only on the frame that was
right-clicked. A load that failed keeps the old board and `App::load_error` says
whose circuit that is.
Parser messages name tokens the way a person would (`'DFlipFlop'`, `end of
file`) via `parser::tok_name`, never the `Debug` form, because they are read by
users now.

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
toolchain flows are `apio` / `openfpga` / `vivado` / `custom` (literal command arrays).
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
checkerboard alpha indicator, live pixel readout with hex copy),
`svboard.markdown` (renders Markdown in a tab via `pulldown-cmark`: GFM tables
with the delimiter row's alignment, task lists, code blocks that keep their
language, block quotes, footnotes; inline images go through the same
`image`/resvg pipeline as `svboard.image`, so `Source::{size, has_alpha,
to_color_image, pixel}` are `pub` for it; local link clicks queue through
`EditorInstance::take_local_links` → `Host::take_local_links` →
`TabOp::OpenLink` → `open_file_tab`, and remote ones go to the browser) and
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
  than adding a new test harness. Note that the headless egui tests read text out
  of `FullOutput::shapes`, which carries **only the root layer**: a widget inside
  an `egui::Window` draws nothing there. Logic behind a window (or any widget a
  test cannot reach) goes in a method the test calls directly — e.g.
  `App::rebase_edit_rows`, which is what the group editor's base buttons call.
  `Config::set` also persists to disk on the spot, so a test that drives anything
  writing a setting points `cfg.user_path` at a temp folder first.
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
- **Board LOD** (`layout::board_lod`, used from `paint_board`): thresholds are
  *screen pixels per chip*, not a global zoom flag. When every direct child of
  a scope is shorter than `LodThresh::child_px` on screen, that parent
  collapses into an opaque block and its descendants are hidden; gate
  schematics and port pills follow `gate_px` / `pill_px` on the scopes that
  remain visible. Nested collapses keep the outermost block. Wires and dots
  wholly inside a collapsed rect are culled (`wire_inside_collapsed`); edge
  nets still draw. `box_at` / clicks / hover use the same plan so a
  double-click on a block dives into that block, not a hidden child. Export
  stays full detail (no LOD).
- **FSM diagrams** (`fsm.rs`): `gates::build_with` always runs `fsm::detect` and
  stores `Net.fsm` when a one- or two-process state machine is recognised.
  `Params.state_diagram` / `layout.stateDiagrams` (default on) picks whether
  paint/export/leaf size use the bubble diagram or the gate net; the board-bar
  **FSM/Gates** button flips the same setting. `--export --circuit` forces
  gates. Keep detection strict — counters and mux-only cases must stay `None`.
- A **number base** is one decision shared by three places: the read-out, the edit
  box, and the wave rows. `waves::Fmt::render_bits(w, signed, bits)` is the single
  renderer (the snapshot-taking `Fmt::render` delegates to it). Editing adds the
  layer in `values.rs`: `edit_text` renders for a box (padded to the width, digit
  runs grouped in fours, bare for decimal), `parse` reads any of those forms back,
  and `rewrite` converts what the person *typed* into a newly picked base while
  **saying** what the new text could not hold — a number too wide for the signal,
  or the signed/unsigned disagreement a set top bit means. Padding and truncation
  are never silent. `Fmt::Ascii` is display-only: `values::TYPEABLE` is what an
  editor may offer, `values::EDITABLE` what a read-out may. The choice lives in
  `inspector.numberBase`, because the base you work in is a habit, not a per-click
  accident.
- In `layout.rs::wires`, a scope's ports join their child instances' connection
  groups by **which way the value flows inside that scope**, not by the direction
  printed on the module edge: a parent **output** port wired straight to a child's
  output port (`.y (y)`, extremely common) is that child's *load*, and treating it
  as a second driver leaves the group with two sources and no target — no wire is
  drawn and the pin looks disconnected. A parent **input** port is a source for the
  child pins it feeds. `a_parent_output_port_wired_to_a_child_output_port_is_connected`
  is the regression test.
- Routing there is **scored, not first-fit**. `wire_path` enumerates candidate Manhattan
  routes (direct, one channel, channel + rail + channel) built by `channels_x` / `rails_y`
  — the lane the tidy routing asked for, the gaps beside and between the modules being
  passed, the gutters between neighbours and the rails along the scope edge, each
  staggered by the lane pitch — and `score` picks the cheapest: `cuts` (through a module
  interior) ×1000, `grazes` (riding a module border) ×60, `Occ::shares` (lying on another
  net's trace) ×40, then bends and length. Obstacles come from `scope_blockers` (a scope's
  children, reaching through generate frames): `blockers_for` hands the router every one of
  them — the chips at the wire's own pins included — so a trace never cuts back through the
  chip it is leaving (a trace lies inside a leaf only as its guest, ending there); every
  drawn trace is recorded per scope in an `Occ` bucketed by row and column so later nets are
  steered off it. Inside a leaf chip `port_stubs` does the same
  with `overlaps_stubs` — it used to cycle through four turn columns and re-use them, which
  put two nets on one line inside a chip. `tidy` drops the corners that do nothing. Do not
  simplify this back to one lane beside the target: that is the shape that cut a `sel`
  feeding a far mux through two modules that had nothing to do with it.
- The board **aims at a shape**: `Params.aspect` (`layout.aspectRatio`, default 1.4, `0` off)
  is the target width/height ratio. `best_cols` picks a scope's child column count by scoring
  each candidate's `grid_box` against it — a row of tall children gets fewer columns, a stack
  of wide ones more — and a gate schematic folds a level that stacks taller than the sheet is
  wide into several columns: `candidate_plans` shortlists plans by the `sheet_of` model,
  `layout` places the best few and re-measures, and the unfolded flow is the incumbent, so a
  fold is only taken when the sheet it actually produces is closer to the target. `place_net`
  slides each column's nodes but clamps the sheet's height to the tallest column's compact
  stack, so the model the planner ranks by and the sheet that gets drawn agree.
- Board notation: `junction_dots` marks a join of **one net's own** traces (≥3 directions,
  or ≥2 with a trace ending there) and marks nothing where two nets merely cross — dot
  means connected, no dot means not, which is only an honest convention once the router
  refuses to overlap traces. `WireNode::width` carries the bit count and `mark_buses` gives
  the mark to the one trace per net with the longest run; `paint_board` draws the tick
  across that run with the count, and hover gives `[msb:lsb] · N bits`. Both passes run
  from `post_routes`, **after** `port_stubs`, or the marks miss the stubs entirely.
- The editor draws the invisible part of a line from the **galley the `TextEdit` just laid
  out** (`out.galley`, `out.galley_pos`), never from an assumed cell size: rows are
  `PlacedRow`s whose `row.glyphs` are one per character, so a dot per space and a dash per
  tab land on the right pixel even when word wrap has cut the line. Char indices (needed by
  `renderWhitespace: "selection"`) are tracked across rows as `row.glyphs.len() +
  ends_with_newline` — epaint leaves the newline out of the glyphs, but the character still
  exists. Column width comes from the laid-out glyphs (`monospace_advance`), because guides
  and rulers are measured in columns. `ws_marks` (which characters are marked per mode) and
  `indent_cols` (columns of leading whitespace, tabs advancing to stops) are pure and
  tested; painting is `paint_whitespace` / `paint_indent_guides` / `paint_rulers`.
  `editor::Opts` (`tabSize`, `insertSpaces`, `renderWhitespace`, `rulers`) is threaded from
  `Settings` through `App::editor_opts` into `show`, and `indent` / `outdent` / `newline`
  take it: the `INDENT` constant must not come back into those paths, because a tab stop
  that is not the configured one is how an aligned port list drifts.
- The Explorer tree has the same ordering rule going the other way: the
  right-click-on-empty-space menu (`New File…` / `New Folder…` / `Open
  Containing Folder`) is a `ui.interact` of `available_rect_before_wrap()` done
  **inside** the tree's `ScrollArea`, *after* the rows, so it covers only the
  blank space below them and a right-click on a row still opens that row's
  menu. Allocating it before the `ScrollArea` (as an outer-Ui sibling) makes the
  scroll viewport swallow the click and the menu never opens — the headless
  harness does not reproduce that, so it needs the real window to notice.
- Cut/copy/paste in the Explorer is **svboard's own clipboard** (`files::Clip`,
  `files::paste`), not the desktop clipboard: pasting into a folder that already
  holds the name takes `notes (2).md` (`files::unique_name`) instead of
  overwriting, and `files::paste` refuses a folder moved inside itself and a file
  moved where it already is. `App::paste_files` then calls `App::retarget` **only
  for a cut** — a copy leaves the original in place, so re-targeting its tab to
  the copy would move the unsaved buffer out from under the person editing it.
  `files::moved_to` is the pure subtree helper; the tests pin both halves.
- The Explorer's keyboard shortcuts (`Ctrl+X/C/V` on the clicked row, `Alt+↑/↓` to
  browse) are gated on `ctx.memory(|m| m.focused().is_none())`: the editor and any
  text box own those keys, and their pass consumes them first. Never move that gate
  after the editor's pass or the tree will steal Ctrl+C from a caret.
- The tree is drawn from `App::explorer_root()` — the browse position when it is an
  ancestor of the project, otherwise the project root — so `tree_up()` can walk
  **above** the project and show the folders it sits among without touching
  `project_root`, the design, or the session. `browser_path` alone is not the root
  of what is drawn; anything that walks `expanded` or reveals a path must follow
  `explorer_root()` too.
- Tree names are never cut to fit the Explorer: rows are `theme::list_row_scroll`
  (icon + whole name + the row's buttons, wide enough to keep its open/close
  triangle clickable) inside `ScrollArea::both()`, so a long path is scrolled to,
  not ellipsised. The filter box is hidden until the header's search button is
  clicked, and clicking it again closes the box and clears the filter.
- Creating and renaming are **inline in the tree** (`App::name_row`): a name box on
  the row being renamed, or inside the folder that will hold a new file — never a
  modal dialog, never a field above the tree. The new-file box carries a `type…`
  menu over `files::KINDS`, which rewrites the typed name's extension (`set_ext`)
  so the extension and the starter template always agree. Right-clicking a
  **folder** offers **New File…/New Folder…** and the folder clicked, not the
  breadcrumb, is where they create (`App::entry_dir`); a file's menu offers file
  actions only, and blank tree space keeps the create-here menu.
- A run command always has something to run: `pytb::find_testbench` picks the
  loaded design's bench (Explorer's Python group, then `<top>_tb`/`<top>_testbench`/
  `tb_<top>`/`test_<top>` in the design's folder and the project root, then any
  `.py` that mentions the top), and when there is none the command writes the
  template beside the design and runs that, saying so in the Console.
- Every panel has a check-marked entry in the top-bar **Panels** menu
  (`App::panel_toggle`) and writes the panel's setting when it has one — the
  activity bar writes the same key. A new panel means a menu entry plus its
  setting in `config.rs` (default + README table row), not a window-only flag.
- A menu entry that opens a **list** is a `menu_button`, never a `button` whose list
  is built inside the `clicked()` branch. egui renders a popup's contents only while the
  popup is open, so that branch draws its rows for one frame and then throws them away:
  nothing in the list can ever be clicked, and the menu looks dead. egui opens a
  `SubMenuButton` when the pointer *hovers* its parent, which is what puts the rows on
  screen before the pointer has to hit one. `recent_menu` returns what was picked
  (`RecentAction`) instead of acting, so the widget is testable without an `App` — and a
  test that hovers the parent proves the shape: the old code fails it with the words
  `File, Open Recent (2)` and nothing below.
- Do not read a file while drawing a menu label. The Open Recent count came from
  `session::recent()`, called every frame the menu bar painted — a `recent.json` read per
  repaint. `App::recents` holds the list; `refresh_recents` re-reads it after
  `push_recent`/`clear_recent` and once at start-up (`App::blank` deliberately leaves it
  empty so a test never touches the developer's `recent.json`).
- The middle of the window is one `Center` value (`Board` / `Source` / `Both`),
  not a `view_source` bool; the session file still carries the two-state flag
  plus `splitView`/`boardRight`. Both views share the centre through
  `App::center_view`, which hosts the board in an `egui::Panel` so each half gets
  its own clip rect and the divider drags. Two gotchas: the board is drawn by
  `board_area(ui, ctx)` precisely so it can live in a panel instead of the whole
  centre, and the right-hand and bottom panels need **different id salts** —
  egui keys a panel's remembered size by id, so one id for both orientations
  hands the second one the first one's geometry (or nothing).
- A file that is not a design asks for the code view when it is **first**
  opened: `view_for_file(path, text)` returns `Some(Center::Source)` for
  everything except the design extensions (`.sv/.v/.svh/.vh/.f`) and a `.py`
  whose buffer contains `import svboard` / `from svboard import` (the
  annotation that marks a testbench — those two keep whatever view is up).
  `open_file_tab` applies it only while `view_modes` has no entry for the
  path, so afterwards the per-file view memory rules like every other file's.
  The text half comes from `src_cache`, which `open_file_tab` fills *before*
  calling it — read the annotation from the cached buffer, never re-read the
  file. `renders_headless` in `extensions/markdown.rs` pins the two-frame
  fact below.
- A fresh egui `Grid` hides itself in a sizing pass on its first frame
  (`request_discard("new Grid")`), so a headless test that inspects shapes
  must run **two** `ctx.run_ui` frames and inspect the second — and any id
  built from a counter must be **reset per frame** (`MarkdownView::view`
  sets `self.seq = 0` at its top), or the grid gets a different id every
  frame and stays invisible forever. Related texture facts: a `TextureHandle`
  dropped *after* its `Context` panics in its destructor (declare `ctx`
  before the holder, and drop the holder inside the block), and a
  `TexturesDelta` dropped without `out.textures_delta.clear()` trips a
  debug_assert. `ui.scope` inside a `ui.horizontal` keeps the horizontal
  layout — use `ui.vertical` to stack blocks in a column.
- Saving an HDL source re-elaborates the design on screen: `save_refresh` (a pure
  function) decides *whether* — Ignore / Rebuild / Filelist / Unsaved(n) / Busy —
  and is tested on its own; `App::refresh_board_render` does it and puts back
  what survives a rebuild **by name** (scope `path`, `sel_name`, watched signal
  names, zoom/cam), because `Loc`s and scope ids die with the old model. A failed
  rebuild must leave the old board standing (`load_files` returns whether the
  design was replaced), and a save while the design is running or while another
  of its sources is unsaved must not rebuild anything.
- Saving the state of the design is `state.rs`; the session file is *not* that
  (`session.json` is what the workspace looked like, a state file is what the
  design *holds*). Three rules:
  - Entries are keyed by **hierarchical name** and resolved with
    `vcd::resolve`, never by an index into `sims.sigs`: an index is an artefact
    of the elaboration that made it, and a state file outlives edits to the
    code. A name the design no longer has is reported per entry
    (`Report::skipped`) and a file whose `top` is another module is refused
    before anything is written — half-applying under a guess is the failure mode
    to avoid.
  - Values are text in the shape a person writes a Verilog literal (MSB first,
    `01xz`, one cell per leaf), so a state file can be hand-edited; an
    unrecognised bit is an error, not a quiet `x`.
  - Restoring is refused while `running` or a testbench owns the design
    (`App::driving_refused`) — the same reason `save_refresh` will not rebuild a
    running board — and it calls `Trace::rewind_to` on every live row, because
    events recorded after the restored instant did not happen and would put the
    trace's timestamps out of order.
  There is no shared checkpoint format to target (`vvp` has none; IEEE 1364's
  `$save`/`$restart` are unimplemented there and standardised nowhere; Questa
  and VCS write private kernel images), so the file is svboard's own and the
  interchange that *is* standard — VCD — goes in through `state::from_vcd`.
- A `Loc` path may select an unpacked array's cell *and* address bits inside it.
  `Sim::walk_loc` returns the leaf **and how many path entries the children
  consumed**, and `read_loc`/`write_loc`/`apply_net_updates` hand only the
  remaining entries to `bit_off`. Feeding the whole path to `bit_off` also
  applies the cell index as a bit offset — the cell signals copy the parent's
  packed `dims` — so every value written through a parent handle was shifted by
  its own index (`tbl[3]` holding `tbl[3] << 3`). The engine's own index
  resolution hid this by returning the cell's signal with an empty path.
  `an_array_element_named_through_its_parent_names_the_same_cell` pins it.
- A design whose memories are millions of cells deep (`reg [31:0] mem [1<<22]`
  elaborates to one `Sig` per cell — a real testbench hits 16.8M signals) is the
  stress case for every per-frame read-out, and three places had to learn to
  work on **cell 0** instead of the whole array: the Inspector's signal rows,
  the selected block (the edit box, the 0/1 buttons and the commit all speak
  the cell the row shows), and `gates::live_val` (one cell per node per
  redraw). `read_loc`'s full-array branch — what checkpoints and waveforms use
  — still concatenates every cell, but sums the bit counts first and extends
  flat cells directly into one reserved buffer, so a 4M-cell array is one
  allocation instead of 4M `SmallVec` growths. `switch_design` (the path an
  Explorer click takes through `auto_load_active_tab`) loads on the worker like
  every other interactive open — `load_file_bg`, answered by `poll_load` — with
  an in-flight guard so re-clicking the file whose load is running does not
  start a second worker; the parked-design fast path still swaps instantly when
  nothing on disk changed. The regression is
  `a_four_million_cell_memory_opens_and_stays_responsive`, which inlines the
  real testbench, pumps frames the way the window does (the first frame kicks
  the load, thousands paint while the worker elaborates, `poll_load` installs
  it) and asserts the row, the block and the step costs.
- An unpacked array at least `MEM_PANEL_MIN_CELLS` (1024) deep is a **memory**,
  and the Inspector hands it to the memory panel instead of treating it as a
  list. The signal row shows its shape — `{name}[{count} × {cw}b]`, no value —
  while a shallower array shows cell 0 (`{name}[{count}] = {value}`); double-clicking
  an array root opens the panel, and the selected block offers **Memory panel…**
  either way. `MemPanel` (in `main.rs`, riding in `SimSlot` like the waveform
  rows so a design switch carries it) holds one array's encoding (`MemEnc`: raw
  le/be at ceil(w/8) bytes per cell, one byte per cell, `$readmemh` hex with
  `_`/`//`/`/* */` skipped and `?`/`x`/`z` kept, `$readmem` bin at one char per
  bit, UTF-8 text at one code point per cell) and image layout (`MemImg`: mono,
  rgb, rgba, nchw plane-major, nhwc pixel-major) plus the grid (W/H/C), depth
  (1/2/4/8/16 bytes per cell, clamped to the cell's byte width) and zoom. Three
  facts keep it honest: the texture rebuild key is
  `(sim.generation(), sig, iw, ih, ic, depth_eff, img)`, so a step rebuilds it
  and a quiet frame does not; a load writes every cell and calls `settle()` +
  `sample_all()` so combinational logic and the waveform rows see the new
  memory; and `install_built` clears the panel because a fresh elaboration mints
  new signal ids. `mem_sample_idx` is the one place the five layouts' index
  formulas live; `mem_scale8`/`mem_scale_up` map a sample to the 8 bits a texel
  uses in both directions. The panel's file picker is `dialogs::Kind::MemFile`
  (off the UI thread like every picker — see `dialogs.rs`).
- A gate-schematic summary box is labelled with the **signal it drives**, never
  with a generic word: a board of boxes called `q`, `state`, `carry` is readable
  and a board of boxes called "logic summary" is not. The combinational/register
  story and how much logic is folded inside belong in `gates::Net::summary_note`,
  which counts the detail net the box stands for.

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
  `self` methods; closing tabs is deferred into a `to_close` / `to_ops` list
  handled after the borrow ends. Keep that pattern if you add interactions there.
- Tabs move by drag and drop carrying `TabDrag { pane, path }` (a drop in another
  pane has to know where the tab came from); the release is read with
  `dnd_release_payload::<TabDrag>()` on the tab under the pointer and on the space
  past the last tab, and the action is deferred to `TabOp::MoveTab` → `App::move_tab`
  because `draw_leaf` is under a disjoint borrow.
- **Do not use `ui.dnd_drag_source` for tabs.** Its response senses drags only and,
  being created after the tab's own widgets, it takes their clicks: with it the tab's
  right-click menu never opened and its ✕ stopped answering. Instead the rectangle is
  allocated first (`theme::tab_size` + `ui.allocate_exact_size(.., Sense::click_and_drag())`),
  the tab is painted into it (`theme::tab_at`, which layers the ✕ afterwards so the
  child keeps its clicks), and the payload is set by hand while `dnd.dragged()`. egui
  then tells a click from a drag by whether the pointer moved. `theme::paint_tab` is
  the paint-only half, used to draw the copy that follows the pointer.
- The drop index `at` counts the strip **as it was painted**, with the dragged tab
  still in it, which is what the caret the person aimed at means. When the tab lands
  in the pane it came from, `move_tab` subtracts one for indices past its old
  position; forgetting that sends a tab two places for a drag of one.
- `App.move_tab` ends with `sync_active_tab()` and `sync_open_files()`: the pane
  tree is not saved (panes are rebuilt lazily), so `open_files` — the flat list the
  session writes — has to follow the order the strips draw or a reorder is lost on
  restart.
- A name that changes on disk goes through `App::retarget(old, new)`, which
  rewrites everything keyed by path: `open_files`, each leaf's tab strip and
  active tab, `src_cache`, `dirty`/`dirty_since`, gutter/git-baseline/diagnostic/
  fold caches, `expanded`, `browser_path`, `tree_sel`, a pending delete and an
  inline rename. A move that updates only the clicked row leaves a tab pointing
  at a file that no longer exists.
- `examples/verilog/` is plain Verilog-2001 kept to test the front end against syntax
  nobody designed for svboard. It is svboard's own — each file was written from a module
  interface, not copied — and the folder's README says what each file exercises. It
  replaced a borrowed set whose provenance could not be settled; `LICENSE_AUDIT.md` keeps
  that record, including the hashes of what was removed. The rules carried over from the
  set it replaced: **never simplify a file to make a failure go away** — if the engine
  fails on it, the engine is wrong — and keep the module, port and parameter names, which
  `examples.f`, `source_resolve`'s tests and the parity vectors are written against. It was
  renaming `onehzclk.v`'s `COMPARE` parameter that made the clock-divider parity test fail,
  for a reason that had nothing to do with what it measures. Anything genuinely new from
  outside the repository goes in a folder with a `PROVENANCE.md` (URL, revision, sha256,
  licence) *before* it is committed, never as an unmarked file that happens to work.
- Behaviour is checked differentially, which is what lets a source be rewritten at all:
  `cargo test example_parity -- --ignored` (`make parity`) runs these same files through
  Icarus and compares values, so a replacement has to agree with the reference simulator,
  not merely parse. Compare the failure *set* with the recorded baseline rather than hoping
  for zero: six timing fixtures and the board blink are accepted known failures, and
  `tlfsm.v` mismatches in the specific way the `#1`-inside-`always @*` limitation predicts.
- Packaging: `make install` copies the whole `examples` tree to
  `$PREFIX/share/svboard/examples` — every example is svboard's own or redistributable with
  its notice — and installs `LICENSE-MIT`, `LICENSE-APACHE` and `THIRD_PARTY_NOTICES.md`
  beside them. A binary in `~/.local/bin` with no licence next to it is a licence nobody
  can read. `make notices-check` (part of `make ci`) compares the generated file by content
  rather than by `git diff`, so it also works from a source archive.

## The first screen (welcome card)

An empty window is a documented state, not a fallback: `App::new` loads **no** design.
`welcome_wanted(loaded, no boxes, no open tabs)` decides whether to draw the card, and
it is false the moment a board or a text tab exists — the card that keeps coming back
over someone's work is worse than no card.

- `welcome_card` returns a `Welcome` intent (`OpenFolder` / `OpenDesign` / `NewDesign` /
  `Demo(path)` / `Recent(path)`) and `App::welcome` performs it. A help screen that
  *implements* its own version of "open a folder" is a help screen that goes stale.
- `bundled_example()` looks in the source tree, the exe's dir, and
  `<exe>/../share/svboard/examples` — that is what makes "load the bundled counter" mean
  the same thing from `./run.sh` and from an installed launcher.
- Every line of prose in the card is an `egui::Label` with `.wrap()`. Galleys do not wrap
  on their own and `Label` is not inserted in `horizontal_wrapped` rows, so an unwrapped
  sentence runs past the middle panel and loses a word off the edge — the test asserts no
  galley is wider than the panel.
- `welcome_layout(width)` is pure: two columns past 700 px, one below, with the action
  rows bounded either way. Keep it a function of width, not of painted state.
- Do **not** centre a column with `vertical_centered_justified`: its `justify` flag
  stretches everything inside to the full available width, so a row asked for 460 px was
  handed a 900 px panel. Indent inside a `horizontal` row instead.

## The editor's clipboard menu and same-word marks

Text editing has two paths — egui's own keyboard Cut/Copy/Paste, and the right-click menu in
`editor::show` — and they have to agree about the buffer, so the menu does not talk to the
clipboard widget at all. It goes through three pure functions:

- `editor::copy / cut / paste`, which take the buffer and a selection and return a `ClipEdit`
  (what to hand the clipboard, the new text, where the caret lands). egui's `primary`/`secondary`
  ends are *caret and anchor*, not start and end: a selection dragged right-to-left would
  otherwise read as empty and cut nothing. `paste` folds `\r\n` and `\r` — a block copied from a
  browser or a Windows terminal is otherwise a wall of invisible characters that shows up in
  diffs — and both the menu and the keys put the caret at the same place afterwards.
- Reading the system clipboard needs `arboard`. egui never sees the clipboard: a Ctrl+V arrives
  already read, as an `Event::Paste`, by the window backend. A menu item has no event to wait
  for, so it asks — once per menu opening (`EditorState::clip_cache`, dropped when the popup
  closes), because asking the display server on every repaint of a held-open menu is a request
  per frame, and because text copied in another program between two openings has to be seen.
- The menu acts on the **shown** buffer in **shown** coordinates and is applied after the popup
  closes, so the fold write-back at the end of `show` turns it into real text exactly as a typed
  character does. Actions are collected as `ClipAct` while the popup is drawn; editing the
  buffer inside its own menu would be editing while displaying.

Same-word marks (`word_at`, `highlight_target`, `occurrence_ranges`):

- A caret with no selection marks the word under it; a selection marks what is selected. A
  selection is treated as a **whole word** only when it is one — a whole word glued to nothing
  on either side — so double-clicking `q` does not mark `q_r`, while selecting `q_` inside
  `q_r` marks it, because that is a substring search and the user meant it.
- Matching is case-sensitive, because Verilog, SystemVerilog and Python are. Marking a name
  that merely looks like the one being read misreports the design.
- Costs are capped: `MAX_MARK_CHARS` (nobody searches for a 5 kB needle) and `MAX_MARKS`.
  Marks are drawn on the shown buffer, so a name inside a collapsed fold is not marked, and a
  word occurring once is not marked at all — one box on the caret's own word says nothing.

## The bottom dock: the testbench console and the shells, in one panel

The Python testbench console and the integrated terminal are tabs of a single bottom
panel (`Panel::bottom("bottomdock")`), the way the Explorer and the search are two views
of the left dock. Two stacked panels meant two headers, two drag handles, two heights
fighting for the same window, and script output that could not be read in the same glance
as the shell that produced it.

- `BottomSel { Console, Term(usize) }` is what the dock was last asked to show, and
  `App::bottom_choice` is what it actually draws. The stored choice goes stale — a shell
  closed, a console hidden, a session that lists terminals whose `open` failed — and an
  empty panel is worse than showing what is really there, so the choice falls back.
- The tab strip walks `self.term.tabs`, so every answer is applied **after** the strip is
  drawn: killing a shell re-shuffles the list being walked, and picking a tab changes which
  controls the same header row is showing. `show_console`/`show_term` stay the visibility
  flags of the two views; the dock is drawn when either is on.
- Anything that **opens** one of the two views must also select its tab: the activity bar,
  the Panels menu, Ctrl+`, session restore, `new_terminal`, `pytb::run_script` and
  `flow::start_board_flow`. Otherwise the dock opens on the other view and the thing that
  was just opened is invisible — the same bug as the old second panel, one layer down.
- Chord order matters: Ctrl+Shift+\` (new shell) is tested **before** Ctrl+\`, or the toggle
  swallows the chord that means "another one". Both are gated on `term_focused` so a focused
  shell keeps its backticks.
- Running a testbench does not move the centre view. `run_script` used to call
  `center_on_board()` ("watch the circuit while the script runs"), which reads as the editor
  being taken away mid-edit; it brings up the console tab instead. Keep the centre as the
  reader left it — the board is Alt+B away.
- The shell cursor blinks: `term::cursor_shown(now)` (VS Code's ~1.06 s cadence) decides
  between a filled block and nothing when the shell has focus, and a steady hollow box when
  it does not. The character under a filled cursor is re-drawn in the paper colour, or the
  block swallows the letter it is sitting on. Blinking needs repaints, and the dock already
  requests one per frame while a shell is focused or dead.

## What the design prints itself

A `$display` in a testbench, or a `$error` in a range guard, is the **design** talking, and
the tool has to carry those lines without inventing or swallowing anything.

- A string literal is **one token** (`lexer::Tok::Str`, escapes resolved once). Before
  that, `$error("top: K = %0d exceeds the buffer", …)` lexed as a `%`, a word `0d`, the
  word `exceeds` and a `:` — which the parser read as an unsupported task call, two more
  task calls, and a stray ternary colon. One `"…"` produced four diagnostics and none of
  them named the actual gap, so "the design has 4 syntax problems" was a lexer problem
  wearing the design's clothes. Anything downstream that matches on tokens inherits that
  mess; fix it at the lexer.
- `Expr::Str` evaluates through `pack_str`: storage is **LSB-first**, so the *last*
  character sits in the bottom byte and `"abc"` is `24'h616263`. `fmt_value`'s `%s` walks
  bytes from the top for the same reason. Getting either backwards reads `"cba"`.
- The print family (`$display`/`$write` + `b/o/h` siblings, `$strobe`, `$monitor`) and the
  severity tasks (`$error`/`$warning`/`$info`/`$fatal`) queue into `Sim::prints` as
  `Print { level, text }`; `Level` exists so a `$error` can be drawn in the console's
  error colour instead of the reader guessing from the prose. `Sim::take_prints` empties
  the queue — the App drains it into the Testbench console tab (the bottom dock), `--check`
  prints `out:/info:/warn:/error:` lines. `MAX_PRINTS` caps one burst and appends one
  notice, because a `$display` inside a combinational loop prints per settle pass.
- A design that prints nothing is not the same as one that finished: `$finish`, `$stop`
  and `$fatal` set `Sim::finished`, the App stops the clock and says why, and `reset()`
  clears both the flag and the pending lines so the next run starts telling its own story.
- Formatting keeps unknowns unknown: `%d` of `4'b1x00` is `x`, not a value invented out of
  the digit that isn't there; `%b` keeps the `x` in place. `%0d` means minimal width (the
  `0` is a flag, not a width), which is why testbenches are full of it.
- The parser must not try to expand a `$`-led call as a user `task` (`expand_task_stmt`
  returns early on `$`): there is no body here, and "unsupported task call '$display'"
  attributed the message to **line 1** of the file because the fallback position is
  `usize::MAX`. A `$`-led name is a system task; whether svboard implements it is the
  simulator's question, answered once where the call is executed.

Still a gap, and reported as one: a `task` **with an argument list** ("task 'run_case'
with arguments is unsupported"). Task arguments mean port bindings and in/out direction
semantics, which is a larger piece than printing.

## Following a declaration (Ctrl+Click / F12)

`index::ProjectIndex` indexes text: `set(path, text, lang)` (hash-guarded) records
definitions (`module`/`function`/`task`/`class`, ports, nets, params, Python `def`s)
and every identifier occurrence.

- `goto` (the jump) and `followable` (the underline) both go through
  `ProjectIndex::candidates`, which orders the same way every time: definitions in the
  file being edited nearest the reference line, then other indexed files by path and
  line. If those two ever disagree, an underlined name would not jump — the honesty of
  the affordance depends on sharing that function.
- A declaration's **own name token** (`is_def_site`) is not a follow: clicking it moves
  the caret to where it already is. A name nothing declares is not a follow either.
- Coverage is what makes cross-file following work: `App::index_project_files` indexes
  the design's sources plus `files::hdls_under(root, 400)`, guarded by mtime+size in
  `App::disk_indexed`, and drops entries whose file is gone. It runs about twice a
  second from `App::ui` (`App::hdl_index_at`, reset to 0 by opening a folder, loading a
  design or saving). Keep the caps (400 files, 1 MiB): walking a vendor tree per frame
  is how an editor like this becomes unresponsive.
- The underline list is cached per buffer by `(text hash, index generation)`. The index
  **generation** matters: indexing a *different* file changes whether a name here is
  known, so a cache keyed on the buffer text alone goes stale. Computing it is gated on
  Ctrl being held (`editor::show` receives `follow: &[Follow]` and draws whatever it is
  given; the caller decides when).
- `editor::text_runs` maps real char ranges to shown ones (`fold::caret_real_to_shown`
  — a name inside a folded region has none) and emits one rect per visual row the range
  spans, because word wrap can break a line inside a name or between a pair. `Some(t)`
  gives a thin baseline rule (the follow underline), `None` a full-row box (a matched
  pair). The follow code and the pair code share it for that reason.

## Following a declaration off the circuit board

A chip on the board knows its module **type**, which is not a name written in any buffer,
so `ProjectIndex::find_module(name, from)` answers by name (declaration in `from` first,
otherwise first by sorted path — never HashMap order, or the same chip would jump to a
different file between runs).

- `App::board_follow: Option<(scope, GotoTarget)>` is worked out **once per paint, before
  anything is drawn**, from `App::box_at(pointer)` (the deepest non-generate box under the
  point). The chip's underline, its hover text and the Ctrl+Click all read that one value,
  so an underlined chip is always a chip the click lands on.
- Only the chip a click would act on is underlined — not every followable chip — and only
  while Ctrl is held. Top scope and generate blocks are never offered; neither is a module
  the index has never seen (the status bar says so instead of inventing a file).
- A Ctrl+held click follows instead of poking a port, selecting a wire, or diving in; a
  plain double-click still dives (`box_at` is shared, so dive and follow agree on the chip).
- `App::reveal(ctx, path, def)` is the single way a jump lands — editor Ctrl+Click, F12 and
  a board chip all end up there: open the tab if needed, focus the pane that shows it,
  `editor::jump` the caret onto the name token, say `→ file:line (kind name)` in the status
  bar. A follow from the board sets `Center::Both` first, so the code opens **beside** the
  board rather than replacing the view the click came from.
- egui decides hover against the **previous** frame's widgets, so a headless board test must
  paint twice before the canvas (or a chip) is known to be under the pointer.

## Searching the project, a folder, and the board

`search.rs` is the whole engine and it knows nothing about egui: a `Query` (text, `Mode::Plain`
or `Mode::Regex`, case, whole word, include/exclude globs) compiles once into a `Matcher`, the
matcher runs over `Source`s (a path plus its text — so an unsaved buffer is just another source),
and a `Report` comes back with per-file hits carrying `line`, `col` (1-based, columns counted in
characters not bytes), a bounded preview window and the byte range `editor::jump` selects. Plain
mode escapes regex metacharacters; whole-word mode adds word boundaries only where the query has
word characters, so a symbolic query like `+` still compiles. Globs take `*`, `?`, `**`, `{a,b}`, a
trailing `/` for folders, and a bare pattern (`*.sv`) matches a file name at any depth.
`Report::merge` exists so a worker's chunks add up; `Report::order` is the flat order Enter walks.

The board side is `board_hits(layout, &matcher, MAX_BOARD_HITS)`: chips (instance name **and**
module type), ports, net labels and gate nodes, each carrying its world rect and the anchor the
leader line aims at. Nets deduplicate by `(net_sig, label)` — a net routed in three segments is
one result whose `world` list is all three. `callout_capacity`, `place_callouts` and `leader` are
pure placement: at most two columns on the side with more room, boxes inside the view, never on a
part they name, never on each other, never on what `avoid` says (the minimap); what does not fit is
dropped and counted rather than stacked over the picture.

In `main.rs` the state is `search_query`, `search_scope`, `search_report`, `search_board`,
`search_board_on`, `search_job`, `search_gen`, `search_at`, `search_due`; the dock is the one
`Panel::left("proj")`, showing `file_browser` or `search_panel` depending on `side_view`. Rules:

- **Nothing is searched while painting.** `run_search()` compiles the matcher on the UI thread
  (so a bad pattern is reported immediately) and computes the board hits there, because the layout
  is already in memory; the files go to a worker that sends cumulative `Report`s in chunks. Each
  job carries a generation (`SearchJob::wanted`) and `poll_search()` drops answers from an older
  one, so a cancelled walk cannot land its results on top of a newer query. `search_due` debounces
  typing by 0.12 s.
- **`search_marks(rect)` runs before the board takes any click.** The callout boxes and the
  dismiss chip are hit-tested first, and when one was clicked `search_spoke` suppresses the port,
  wire, gate and double-click paths — which is what stops a click on a box from also selecting the
  wire drawn under it. The marks are recomputed (not cached) for the camera as it stands, and the
  click handling and the drawing read the same `SearchMarks`.
- **Rows in the panel collect an action and the app applies it after the list has been drawn** —
  the list is built out of the state the action would change.
- **Enter keeps the box.** Opening a match moves focus to the editor, so the panel re-requests
  focus (`search_box_id()`) and Enter can be pressed again; Enter steps through files and board
  parts in one sequence (`search_at` past `search_report.total` means a board hit).
- **Folder scope follows where the Explorer is looking**, not just the project root, and
  `Globs::dropped` feeds the panel's "N file pattern ignored" line — filters that fail to compile
  are reported, not ignored.

Tests: `cargo test search` covers the engine (matching, globs, caps and skips, previews, board
hits, placement). The panel is driven headless by the `SearchPanel` harness in `gate_detail_tests`;
because the file walk is threaded those tests call `drain_search(&mut app)` to wait for the worker.
The board-mark tests call `App::search_marks` and assert geometry — inside the canvas, off the part
named, off the minimap, leader line connected — rather than pixels.

## Documentation, and the pictures in it

`README.md` is a landing page only — logo, hero shot, captioned figures, vs-Icarus table,
install/downloads, a short feature map, and links out. How-to and reference material lives
under `docs/` (`UI.md`, `EDITOR.md`, `SETTINGS.md`, `LANGUAGE.md`, `PYTHON.md`, `FPGA.md`).
Contributor/CI/source-layout notes stay in this file and in `tests/*/README.md`. Keep the
README short: a reader deciding whether to download anything should see the program in the
first screenful; do not grow editor tutorials or language essays back into it.

**The figures are output of this program, not artwork.** `make screenshots`
(`tools/screenshots.py`) starts the built binary on a private `Xvfb` display with a private
`$HOME`, copies real sources from `examples/` into a throwaway project, stages each scene
with the program's own session file (`<project>/.svboard/session.json` — the design, the
open tabs, `viewModes` for which view each file was left in, the waveform rows by name),
drives it with real XTEST key and mouse events, and photographs the window. The two light
circuit diagrams are `svboard --export … --light` output cropped to the drawing.

- Do not add a screenshot mode, a fake panel, or a hand-drawn mock-up of the UI. A scene is
  staged the way a person would stage it, and if a scene cannot be staged that way, the
  claim in the README is the thing that is wrong.
- The scenes use the keyboard features (`2` for a pin, `Right` for a clock cycle), so a
  regression in a shortcut shows up as an unchanged, idle screenshot — the script warns when
  a scene needs keys and the window would not take focus.
- Captions name the design and the keys. Keep them true: the reader is entitled to know that
  the folded multiplexer came from `examples/verilog/2by4.v` and not from a render.
- The README and CHANGELOG state measured numbers (unit-test count, fixture counts, how many
  example comparisons agree with Icarus). When a suite changes, update those numbers in the
  same commit rather than letting the document drift into a claim about some older build.
- Screenshots go in `assets/screenshots/` and are committed; regenerate them with
  `make screenshots` when a feature changes what the README shows, and look at the results
  before committing them — an image that quietly shows an empty panel is a false statement.

## Releases / packaging bits

A release is a version number, a CHANGELOG entry and a tag — all three, in that order.
`build.rs` feeds `git describe --tags` into the binary, so the tag is what a bug report
names (`svboard --version`, the About window); a release without a tag is a build nobody
can identify later.

1. Put the work under `[Unreleased]` in `CHANGELOG.md` as it lands; say what a person can
   now do that they could not before, not which files were touched.
2. To release: move that text under `## [X.Y.Z] - YYYY-MM-DD`, bump `version` in
   `Cargo.toml` (semver: breaking API → major, new behaviour → minor, fixes → patch),
   run `make ci`, commit as `release: X.Y.Z`, then `git tag -a vX.Y.Z -m "svboard X.Y.Z"`
   and push both (`git push && git push --tags`).
3. `THIRD_PARTY_NOTICES.md` is generated (`make notices`); `make notices-check` says when
   it no longer matches the crate graph, which is what a dependency change has to clear.
   A distributed binary must carry it — the OFL/UFL font licences require the text to
   accompany the fonts compiled into the binary. That table's first row is **svboard's own
   version**, so `make notices` belongs in the same commit as the `Cargo.toml` bump: 0.3.0
   shipped with a notices file still naming 0.2.0, because nothing was running the check —
   `.github/workflows/ci.yml` had steps for the suites but not for `notices-check`, even
   though `make ci` has always included it.
4. A release archive carries everything in this repository: each tracked file is either
   svboard's own or third-party material whose terms permit redistribution with a notice
   that travels with it (`tests/capstone/picorv32` and its `COPYING`). `.gitattributes`
   explains why there is no `export-ignore` rule, and keeps that decision visible; add one
   there the moment unsettled material ever has to ship in the tree but not in an archive.
5. Downloads are built by `.github/workflows/release.yml`, which runs on a `v*` tag push:
   Linux (portable tarball + `.deb`) and macOS (`.app` + `.tar.gz` + `.dmg`) jobs build from
   the tag and a publish job attaches them to the release. Packaging lives in
   `tools/package.py` (`make package`) so a local run and a CI run produce the same shapes:
   the tarball's `bin/svboard` with `share/svboard/examples` beside it is the layout the
   binary's own example lookup expects, the `.deb`'s `Depends` come from `dpkg-shlibdeps`
   on the packaged binary, and the archive's README states the glibc floor measured off the
   binary — "generic" without a number is a claim. `SHA256SUMS.txt` is written next to them.
   The release page's notes are the CHANGELOG section for that version
   (`tools/release_notes.py`), never a separately-typed box.
   The macOS bundle is signed **ad-hoc** (Apple silicon refuses an unsigned Mach-O); a
   Developer ID signature plus notarization is what would remove the first-launch
   right-click → Open step, and that needs an Apple developer account, so the release notes
   say the caveat plainly instead of letting Gatekeeper's wording stand alone.

- `Makefile` targets: `build`, `run`, `debug`, `check`, `test`, `parity`,
  `parity-extended`, `parity-list`, `parity-random`, `gap`, `gap-check`, `gap-bless`,
  `capstone`, `ci`, `notices`, `notices-full`, `notices-check`,
  `package` (the downloadable artifacts for this host),
  `install` (`~/.local/bin`, which also installs `examples/` under
  `$PREFIX/share/svboard` so an installed binary can offer them), `desktop` (XDG menu
  entry via `run.sh` + `svboard.svg`), `uninstall`, `clean`.
- `run.sh` is the self-building launcher the desktop entry points at.
- `python/svboard.py` is the testbench SDK embedded into the binary; keep the
  API in `pytb.rs`, the SDK docstring, and `examples/python/` in sync.
