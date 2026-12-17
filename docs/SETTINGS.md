# Settings

VS Code-style JSON settings (user and workspace scopes).

Settings are flat, dotted-key JSON, exactly like VS Code `settings.json`:

| Scope | File | Notes |
|---|---|---|
| User | `~/.config/svboard/settings.json` | applies to every project |
| Workspace | `<folder>/.svboard/settings.json` | overrides User for that folder |

Workspace settings are only used while a folder is open. Both are normal text
files: use **View → Open Settings (JSON)…** / **Open Workspace Settings (JSON)…**
to edit them in the source editor; **Ctrl+S** re-applies them immediately.

Example `settings.json`:

```json
{
  "window.theme": "dark",
  "window.showExplorer": true,
  "window.showInspector": true,
  "window.showWaveforms": true,
  "window.showConsole": false,
  "editor.fontSize": 14,
  "editor.tabSize": 4,
  "editor.insertSpaces": true,
  "editor.renderWhitespace": "all",
  "editor.rulers": "40, 80",
  "inspector.numberBase": "hex",
  "files.autoSave": "afterDelay",
  "files.autoSaveDelay": 1000,
  "simulation.clockRateMHz": 1.0,
  "simulation.resetBeforeRun": true,
  "layout.componentGap": 60.0,
  "layout.pinSpacing": 24.0,
  "layout.wireSpacing": 7.0,
  "layout.innerMargin": 110.0,
  "layout.innerPad": 12.0,
  "layout.foldCaseMuxes": true,
  "layout.showLogicGates": true,
  "layout.aspectRatio": 1.4
}
```

| Key | Type | Meaning |
|---|---|---|
| `window.theme` | `dark` \| `light` | color theme |
| `window.showExplorer/showConsole/showInspector/showWaveforms/showBoard` | bool | panel visibility |
| `window.showStatusBar` | bool | the bar along the bottom (also the **Panels** menu) |
| `inspector.numberBase` | `auto` \| `bin` \| `oct` \| `dec` \| `signed` \| `hex` \| `ascii` | base the Inspector shows and types values in (its base buttons also convert what is in the edit box) |
| `editor.fontSize` | 8–32 | editor font size |
| `editor.tabSize` | 1–16 | columns a tab is worth, and how deep one indent level is |
| `editor.insertSpaces` | bool | Tab types spaces rather than a tab character |
| `editor.renderWhitespace` | `none` \| `boundary` \| `all` \| `selection` | how whitespace is drawn: dots for spaces, dashes for tabs |
| `editor.rulers` | `80, 120` | columns to draw a faint margin rule at |
| `editor.intellisense` | `true` \| `false` | Verilog completion: keywords, names from the file and the project, and the ports of an instantiation |
| `files.autoSave` | `off` \| `afterDelay` \| `onFocusChange` \| `onWindowChange` | autosave mode |
| `files.autoSaveDelay` | ms | delay for `afterDelay` |
| `simulation.clockRateMHz` | 0.001–500 | starting clock rate |
| `simulation.resetBeforeRun` | bool | reset the design before a testbench |
| `sim.resetHoldCycles` | number | clock cycles the Reset button holds a detected reset pin at its active level (`0` = no cycle between) |
| `layout.componentGap / pinSpacing / wireSpacing` | number | board layout spacing |
| `layout.innerMargin / innerPad` | number | room a chip keeps inside its own edges, for its written port labels |
| `layout.foldCaseMuxes` | bool | draw a case (or an if ladder) as the one multiplexer it is |
| `layout.showLogicGates` | bool | draw internal gate schematics |
| `layout.aspectRatio` | number | the width/height ratio the board aims for: a scope picks its child columns, and a schematic how many columns a logic level folds into, to land nearest this shape (`0` keeps the old count-only grid) |
| `board.valueLines` | 1–8 | lines the circuit board may break a value across (1 = one line, shortened) |
| `board.valueWrapCols` | 4–60 | characters of a value per line before the board breaks it |
| `board.autoDetect` | bool | detect the board from apio.ini / a boards/ folder in the project |
| `board.dragToMove` | bool | dragging a chip's body moves it and records the offset as a `// svboard: place` comment in the source; dragging a gate-schematic symbol records `// svboard: gplace <id>` (off = every drag pans) |

## Auto save
`files.autoSave` controls when dirty files are written automatically:

- **`afterDelay`** — a file is saved once it has been idle for `files.autoSaveDelay` ms (the timer restarts on each edit, like VS Code).
- **`onFocusChange`** — a file is saved when you switch to a different editor tab.
- **`onWindowChange`** — all dirty files are saved when the svboard window loses focus.

Dirty files still show the unsaved-dot in their tab and `●` in the explorer.
