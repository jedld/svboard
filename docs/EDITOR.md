# Editor and Explorer

File tree, diagnostics, folding, panes, search, git marks, extensions, and spacing.

## Git "changed lines" gutters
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

## Git marks in the Explorer tree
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

## Creating and editing files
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
| Ctrl+Space | completion list on demand; it also appears on its own once two letters are typed (Verilog) |
| Enter / Tab (list open) | accept the highlighted completion; ↑ ↓ pick, Esc closes |
| Right-click the text | **Cut / Copy / Paste**, Select All, Find, Replace, Toggle Comment, Go to Definition |
| Double-click a word | select the word — and mark every other place it occurs |
| Tab / Shift+Tab | indent / outdent (multi-line aware) |
| Ctrl+D | duplicate line |
| Alt+↑ / Alt+↓ | move line up / down (editor); Explorer up one level / back to the project, when nothing has the keyboard |
| Ctrl+X / Ctrl+C / Ctrl+V | cut / copy / paste the selected Explorer rows (when nothing has the keyboard) |
| Ctrl+Click / Shift+Click a tree row | add that row to the selection / take it and every row between it and the first click |
| Ctrl+A (nothing focused) | select every row the Explorer is showing |

### Completion (Verilog)

No language server, no network — completion reads the same declaration index that
Ctrl+Click follows. Once you type two letters a list appears under the caret
(`editor.intellisense`, default on); **Ctrl+Space** asks for it at any point,
including when no word is under the caret yet. It offers the language's keywords,
the names in the buffer, and the modules and declarations of the project. A
**module** completes to a whole instantiation, `counter inst ()` with the instance
name selected so the next keystrokes rename it. Inside an instantiation's
connection list — `DFlipFlop ff0 (.` — it offers that module's **ports and
parameters that you have not connected yet**, each inserting `.name()` with the
caret between the parens. A module header's own port list and a hierarchical name
(`dut.q`) are deliberately left alone: the first is not a connection, and honestly
completing the second means understanding the object before the dot.
Enter or Tab accepts, ↑ ↓ pick, hover follows the pointer, Esc closes and stays
closed until you change the question or press Ctrl+Space again.
| Delete (nothing focused) | delete the selected rows — the tree asks first |
| Drag tree rows onto a folder | move them there (hold Ctrl while dropping to copy instead) |
| Drag an editor tab | reorder it in the strip, or drop it into the other pane |
| Ctrl+= / Ctrl+- / Ctrl+0 | editor font size |
| Ctrl+\ | split the focused pane **right** (side by side) |
| Ctrl+Alt+\ | split the focused pane **down** (stacked) |
| Ctrl+1 … Ctrl+4 | focus editor pane 1…4 (left→right / top→bottom) |
| Alt+B | the code and its **circuit board** in one window (again to close it) |
| Alt+Shift+B | move the board between the right side and the bottom |

## Syntax errors are marked where they are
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

## Folding, and the pair the caret is on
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

## Whitespace, indentation and margins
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

## Pane splitting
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

## Following a declaration (Ctrl+Click)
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

## A bad file, coloured where it is listed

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

## Searching — the project, a folder, and the board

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

## Opening PDFs (and other file types) — the extension framework
Some files aren't text and need a dedicated viewer. **PDFs open rendered inside an
editor tab** (page navigation, zoom / fit-width, reload) — the same machinery a
VS Code *custom editor* uses. It is not special-cased in the app: it ships as a
built-in **extension**, and the framework it plugs into is the general way svboard
gains new file types and background features.

- **Built-in extensions**: `svboard.pdf` (renders `.pdf` via a pure-Rust rasterizer),
  `svboard.image` (raster images with zoom/pan and a per-pixel readout),
  `svboard.markdown` (see below) and `svboard.filewatch` (auto-reverts clean
  buffers when a file changes on disk).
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

## Markdown previews
`.md` / `.markdown` files open **rendered**, in a reading column rather than a full-width
pane: styled headings, inline code on its own background, tables that carry the alignment
the delimiter row asked for (`|:--|:-:|--:|`), task lists with checkboxes, block quotes
with an accent bar, code blocks that keep their language, footnotes, and strikethrough.
Parsing is `pulldown-cmark` with GFM.

- **Images render beside the text they belong to.** `![diagram](img/plan.svg)` goes through
  the same decoder as the image viewer — png/jpg/gif/webp/… raster, `.svg` rasterized — so
  READMEs with figures read like figures. Destinations may be relative to the Markdown
  file, absolute, or `file://` (spaces written `%20` are decoded); remote `http(s)` images
  appear as a link the browser opens. An image too wide for the column shrinks to it; a
  small icon is never blown up.
- **Links follow.** `http(s)`/`mailto` links open in the system browser; a link to a local
  file opens that file in the editor, exactly like picking it in the Explorer.
- The file is re-read when it changes on disk (the same guard the PDF and image viewers
  use), so editing in another tool — or disabling `svboard.markdown` in the Extensions
  panel, which hands `.md` back to the text editor — takes effect without reopening.

## Which view a file opens in
The middle of the window is one view: **board**, **code**, or the two side by side, and
every file remembers the view it was last left in. A file that is *not* a design asks for
the code view the first time you open it, so looking at a README, a JSON file or a scratch
script never leaves the circuit board sitting in the way:

- **Designs keep the board**: `.sv`, `.v`, `.svh`, `.vh` and `.f` filelists, plus any
  `.py` whose text contains `import svboard` or `from svboard import` — the annotation
  that marks a testbench. These keep whatever view was up, board included.
- **Everything else lands in code**: docs, configs, notes, plain scripts, and the
  rendered previews above.
- Once a file has a view of its own recorded, that memory rules — put a note into the
  split view and coming back to it brings the split back.

## Look & feel
The UI follows VS Code: an activity bar (Explorer, Testbench console, Warnings, theme toggle,
Settings), tabbed editor with Python/SystemVerilog syntax highlighting, a blue status bar, and
**Dark+ / Light+** themes (sun/moon button at the bottom of the activity bar; the choice is remembered
in `~/.config/svboard/theme`). Along the bottom, one dock holds the **Testbench console** and the
integrated **terminal** as tabs rather than as two panels stacked over each other. All icons are
drawn as vectors, so they scale with the display.

## Spacing
**⚙ Settings** (gear, or **Ctrl+,**) opens a VS Code–style settings window. The
**Settings** tab has User / Workspace scope tabs, a search box, grouped rows
(Appearance, Text Editor, Simulation, Layout) and per-row **reset**. The
**{ } Settings (JSON)** tab edits the raw JSON. Layout-only controls (component
gap, pin spacing, wire spacing, logic gates) apply live.
