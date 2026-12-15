#!/usr/bin/env python3
"""Take the README's screenshots from the running program, so they cannot be a lie.

    python3 tools/screenshots.py                       # everything, into assets/screenshots/
    python3 tools/screenshots.py --out /tmp/shots waves run
    python3 tools/screenshots.py --window 1500x950

Two kinds of picture:

* **The window.** svboard is started on a private `Xvfb` display, in a private `$HOME`, with
  a throwaway project folder containing real files from `examples/`. The scene is staged the
  way the program stages its own state — a session in `<project>/.svboard/session.json`
  saying which folder is open, which file is up, which view that file was left in, which
  signals the waveform panel holds — and then real key and button events are sent through
  XTEST, the same events a keyboard produces: number keys to throw the input pins, the arrow
  key to step the clock. The window is then captured with `import`. There is no screenshot
  mode and nothing is drawn on top afterwards: what the picture shows is what typing those
  keys into the real window does.

* **The circuit, cleanly.** `svboard --export` already draws the netlist for a filelist to
  SVG/PNG, which is the same layout path the window uses. Those pictures are produced that
  way, on the light theme, and cropped to the drawing: for a reader on paper or in a browser,
  a screenshot of a dark window around a diagram is worse than the diagram.

Rerun this against a build of your own commit whenever the README's claims change: it is how
"this program shows you the circuit" stays a testable statement rather than a hope.
"""

from __future__ import annotations

import argparse
import dataclasses
import json
import os
import pathlib
import shutil
import subprocess
import sys
import tempfile
import time

ROOT = pathlib.Path(__file__).resolve().parent.parent


def run(cmd, env=None, **kw):
    """Run a tool. The environment matters: X tools must be pointed at the fake display,
    never at whatever DISPLAY the person running this happens to be sitting in front of."""
    return subprocess.run(cmd, capture_output=True, text=True, env=env, **kw)


def need(*tools: str) -> None:
    for t in tools:
        if shutil.which(t) is None:
            sys.exit(f"{t} is required to take screenshots")


class Stage:
    """A private X display, a private $HOME, and one svboard process at a time."""

    def __init__(self, width: int, height: int, keep: bool, binary: pathlib.Path):
        need("Xvfb", "import", "convert", "xwininfo", "python3")
        self.size = (width, height)
        self.keep = keep
        self.binary = binary
        self.xvfb = None
        self.display = None
        self.home = pathlib.Path(tempfile.mkdtemp(prefix="svboard-shot-home-"))
        # A settings file rather than someone's settings file: the pictures are supposed to
        # show what svboard looks like by default, and a stray panel from a real config would
        # end up in every frame.
        cfg = self.home / ".config" / "svboard"
        cfg.mkdir(parents=True)
        (cfg / "settings.json").write_text(
            json.dumps(
                {
                    "window.showExplorer": True,
                    "window.showInspector": True,
                    "window.showWaveforms": True,
                    "window.showStatusBar": True,
                    "window.showConsole": False,
                },
                indent=2,
            )
        )
        (self.home / ".local" / "share").mkdir(parents=True)
        self.env = dict(os.environ, HOME=str(self.home))
        self.env.pop("DISPLAY", None)

    def start_x(self) -> str:
        for n in range(97, 120):
            disp = f":{n}"
            p = subprocess.Popen(
                ["Xvfb", disp, "-screen", "0", f"{self.size[0]}x{self.size[1]}x24"],
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
            )
            time.sleep(1.2)
            if p.poll() is None:
                self.xvfb, self.display = p, disp
                self.env["DISPLAY"] = disp
                return disp
            p.wait()
        sys.exit("no free X display to draw into")

    def launch(self, arg: str | None, log: pathlib.Path) -> subprocess.Popen:
        """Start svboard on the fake display. `arg` is the folder or file a person would have
        put on the command line; the app opens it and, for a folder, restores that project's
        session — which is the whole staging mechanism."""
        args = [str(self.binary)]
        if arg:
            args.append(arg)
        self.env["RUST_LOG"] = os.environ.get("RUST_LOG", "warn")
        f = open(log, "w")
        p = subprocess.Popen(args, stdout=f, stderr=subprocess.STDOUT, env=self.env)
        for _ in range(80):
            time.sleep(0.25)
            win = self.window_id()
            if win:
                self.win = win
                return p
            if p.poll() is not None:
                sys.exit(f"svboard exited before drawing; log:\n{log.read_text()[-2000:]}")
        sys.exit(f"svboard never mapped a window; log:\n{log.read_text()[-2000:]}")

    def window_id(self) -> str | None:
        if not self.display:
            return None
        r = run(["xwininfo", "-root", "-children"], env=self.env)
        for line in r.stdout.splitlines():
            if "svboard" in line and "0x" in line:
                return line.strip().split()[0]
        return None

    def capture(self, out: pathlib.Path) -> None:
        """Grab the app window, not the whole screen: no window manager decorations exist on
        this display, so the client rectangle is exactly the program's own chrome."""
        r = run(["xwininfo", "-id", self.win], env=self.env)
        import re as _re

        def grab(pattern: str) -> int | None:
            m = _re.search(pattern, r.stdout, _re.M)
            return int(m.group(1)) if m else None

        geom = {
            "x": grab(r"Absolute upper-left X:\s*(-?\d+)"),
            "y": grab(r"Absolute upper-left Y:\s*(-?\d+)"),
            "width": grab(r"Width:\s*(\d+)"),
            "height": grab(r"Height:\s*(\d+)"),
        }
        crop = []
        if all(v is not None for v in geom.values()):
            crop = [
                "-crop",
                f"{geom['width']}x{geom['height']}+{geom['x']}+{geom['y']}",
            ]
        subprocess.run(["import", "-window", "root", *crop, str(out)], env=self.env, check=True)

    def quit(self, p: subprocess.Popen) -> None:
        if p.poll() is None:
            p.terminate()
            try:
                p.wait(timeout=5)
            except subprocess.TimeoutExpired:
                p.kill()
                p.wait()
        time.sleep(0.4)

    def stop(self) -> None:
        if self.xvfb:
            self.xvfb.terminate()
            self.xvfb.wait()
        if not self.keep:
            shutil.rmtree(self.home, ignore_errors=True)


class Keys:
    """XTEST fake input: real KeyPress/KeyRelease and ButtonPress events, the same ones a
    keyboard and mouse produce — not a drawn-on overlay."""

    MODS = {"ctrl": "Control_L", "shift": "Shift_L", "alt": "Alt_L", "super": "Super_L"}

    def __init__(self, display: str):
        from Xlib import X, XK, display as xdisplay
        from Xlib.ext import xtest

        self._X, self._xtest, self._XK = X, xtest, XK
        self.d = xdisplay.Display(display)
        # X reports failed requests asynchronously on stderr. SetInputFocus can fail with
        # BadMatch while the window is still being mapped; whether the app actually has the
        # focus is checked afterwards with get_input_focus, which is the fact that matters, so
        # the protocol chatter is silenced rather than printed six times per scene.
        self.d.set_error_handler(lambda err, request: None)

    def code(self, name: str) -> int:
        ks = self._XK.string_to_keysym(self.MODS.get(name, name))
        if ks == 0:
            sys.exit(f"unknown keysym {name!r}")
        return self.d.keysym_to_keycode(ks)

    def key(self, name: str, mods: tuple[str, ...] = ()):
        kc = self.code(name)
        for m in mods:
            self._xtest.fake_input(self.d, self._X.KeyPress, self.code(m))
        self._xtest.fake_input(self.d, self._X.KeyPress, kc)
        self._xtest.fake_input(self.d, self._X.KeyRelease, kc)
        for m in reversed(mods):
            self._xtest.fake_input(self.d, self._X.KeyRelease, self.code(m))
        self.d.sync()

    def focus(self, window_id: str) -> bool:
        """Give the app the input focus. A fake display has no window manager, and XTEST
        delivers keys to whatever already holds focus — without this, a scene that clocks the
        design quietly clocks nothing.

        Returns whether the X server agrees, so a scene that needs keys can say so out loud
        instead of photographing an idle design and calling it a run.
        """
        win = self.d.create_resource_object("window", int(window_id, 16))
        for attempt in range(6):
            try:
                # revert-to Parent: the focus stays with the app until something else takes it
                self.d.set_input_focus(win, self._X.RevertToParent, 0)
                self.d.sync()
            except Exception:
                try:
                    win.set_input_focus(self._X.RevertToParent)
                    self.d.sync()
                except Exception:
                    pass
            time.sleep(0.25 + 0.15 * attempt)
            try:
                got = self.d.get_input_focus().focus
                self.d.sync()
                if got is not None and got.id == win.id:
                    return True
            except Exception:
                pass
        return False

    def warp(self, x: int, y: int):
        self.d.screen().root.warp_pointer(x, y)
        self.d.sync()

    def button(self, which: int, x: int, y: int, presses: int = 1):
        self.warp(x, y)
        for _ in range(presses):
            self._xtest.fake_input(self.d, self._X.ButtonPress, which)
            time.sleep(0.05)
            self._xtest.fake_input(self.d, self._X.ButtonRelease, which)
        self.d.sync()

    def wheel(self, x: int, y: int, clicks: int):
        """Scroll-wheel zoom over the board; buttons 4 and 5 are up and down."""
        self.button(4 if clicks > 0 else 5, x, y, abs(clicks))

    def wait(self, secs: float):
        time.sleep(secs)
        self.d.sync()


@dataclasses.dataclass
class Window:
    """One GUI screenshot: a staged project, the keystrokes a person would type in it, and
    where the mouse should be resting when the frame is grabbed."""

    project: pathlib.Path
    keys: tuple[str, ...] = ()
    wheel: tuple[float, float, int] = (0.0, 0.0, 0)  # fx, fy of the canvas, wheel clicks
    at: tuple[float, float] = (0.5, 0.5)  # where the pointer parks for the shot


@dataclasses.dataclass
class Export:
    """One circuit diagram, through `--export`, on a light background.

    `circuit=True` passes `--circuit` so an FSM leaf is drawn as gates/muxes
    instead of the state diagram (the default when recognition succeeds).
    """

    src: str
    light: bool = True
    circuit: bool = False


def project(name: str, files: list[str], session: dict, scratch: pathlib.Path) -> pathlib.Path:
    """Copy real example sources into a throwaway project folder and seed its session. The
    session is svboard's own restore mechanism, so staging a scene uses the same state the
    program would have written itself — not a private protocol invented for the camera.

    The folder name is part of the picture: the Explorer shows the project path in its
    breadcrumb, so a random `mkdtemp` suffix would make every run a different image and put
    noise in the frame. Scenes live in `<scratch>/<name>`, which is also the path a reader
    can make themselves.
    """
    root = scratch / name
    if root.exists():
        shutil.rmtree(root)
    root.mkdir(parents=True)
    for f in files:
        shutil.copy2(ROOT / f, root / pathlib.Path(f).name)
    # A session names things the way the program left them: absolute paths, and the whole
    # filelist of a multi-file design — not the short spellings this file writes for legibility.
    def where(f: str) -> str:
        q = pathlib.Path(f)
        return str(q if q.is_absolute() else (root / q).resolve())

    sess = dict(session)
    for key in ("design", "openFiles"):
        if key in sess:
            sess[key] = [where(f) for f in sess[key]]
    if sess.get("activeFile"):
        sess["activeFile"] = where(sess["activeFile"])
    if sess.get("viewModes"):
        sess["viewModes"] = {where(k): v for k, v in sess["viewModes"].items()}
    (root / ".svboard").mkdir()
    (root / ".svboard" / "session.json").write_text(json.dumps(sess, indent=2))
    return root


def scenes(scratch: pathlib.Path) -> dict[str, object]:
    """Name -> what to stage. The name is also the output file name, so `waves` in the
    command line means `assets/screenshots/waves.png`."""
    hier = [
        "examples/verilog/16by1_hier.v",
        "examples/verilog/4by1.v",
        "examples/verilog/2by4.v",
    ]
    hier_session = {
        # three files, the way a person would open them: the hierarchy lives in
        # 16by1_hier.v and the cells it instantiates live in the other two
        "design": ["16by1_hier.v", "4by1.v", "2by4.v"],
        "openFiles": ["16by1_hier.v"],
        "activeFile": "16by1_hier.v",
        "waveforms": [],
        "terminals": [],
    }

    def staged(extra: dict) -> pathlib.Path:
        return project("hier", hier, dict(hier_session, **extra), scratch)

    return {
        # The whole board: three chips at their real places, the bus ticks and counts, the
        # traces that go round — not through — the module between them, the Explorer on the
        # left and the Inspector on the right.
        "board": Window(
            project(
                "board",
                hier,
                dict(
                    hier_session,
                    viewModes={"16by1_hier.v": "board"},
                ),
                scratch,
            ),
            at=(0.02, 0.98),
        ),
        # The code and the board of the same design, in one middle panel: source left,
        # circuit right, the file open in the tab between them.
        "split": Window(
            project(
                "split",
                hier,
                dict(
                    hier_session,
                    viewModes={"16by1_hier.v": "both"},
                    boardRight=True,
                ),
                scratch,
            ),
            # zoom the board half out: in the split the board pane is narrower than the
            # canvas the design was fitted to, so the fit that happened on opening is now
            # too far in, and a person scrolling out twice is what fixes it.
            wheel=(0.68, 0.42, -3),
            at=(0.02, 0.98),
        ),
        # The waveform panel with history in it: the Johnson counter's 4-bit state after the
        # ring was cleared and then clocked. `2` is the reset pin, `Right` is a clock cycle.
        "waves": Window(
            project(
                "johnson",
                ["examples/verilog/Johnson.v", "examples/verilog/DFlipFlop.v"],
                {
                    "design": ["Johnson.v", "DFlipFlop.v"],
                    "openFiles": ["Johnson.v"],
                    "activeFile": "Johnson.v",
                    "viewModes": {"Johnson.v": "board"},
                    "waveforms": [
                        {"name": "clk"},
                        {"name": "outBus", "base": "bin"},
                    ],
                    "terminals": [],
                },
                scratch,
            ),
            # reset low, low (an undriven pin starts unknown: the first press drives it high,
            # the second brings it to 0), one cycle to clear, released, then four cycles.
            keys=("2", "2", "Right", "2", "Right", "Right", "Right", "Right"),
            at=(0.02, 0.98),
        ),
        # A run in progress: the 8-bit counter enabled and out of reset, its state in hex in
        # both the Inspector and the waveform panel, and the status line saying what the last
        # key did.
        "run": Window(
            project(
                "counter",
                ["examples/python/counter.sv"],
                {
                    "design": ["counter.sv"],
                    "openFiles": ["counter.sv"],
                    "activeFile": "counter.sv",
                    "viewModes": {"counter.sv": "board"},
                    "waveforms": [
                        {"name": "clk"},
                        {"name": "q", "base": "hex"},
                        {"name": "wrap"},
                    ],
                    "terminals": [],
                },
                scratch,
            ),
            keys=("2", "2", "Right", "2", "3", "Right", "Right", "Right"),
            at=(0.02, 0.98),
        ),
        # A four-arm `case` with a default, folded into the one multiplexer synthesis would
        # build, the select values written on the inputs it chooses between. The decoder in
        # this example also drives a 7-segment display, which is why a `7` symbol is hanging
        # off the end of it.
        "muxfold": Export("examples/verilog/2by4.v"),
        # What the front end makes of gate primitives and continuous assignments: two XORs,
        # two ANDs and an OR, with the carry chain named after the nets the source names.
        "adder": Export("examples/verilog/full_adder.v"),
        # Recognisable one-process FSM: bubbles and arcs (default), then the same leaf
        # forced to the gate/mux view so the README can show both sides of the toggle.
        "fsm": Export("examples/fsm_light.sv"),
        "fsm_circuit": Export("examples/fsm_light.sv", circuit=True),
    }


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("names", nargs="*", help="scene names (default: all)")
    ap.add_argument(
        "--out",
        default=str(ROOT / "assets" / "screenshots"),
        help="where to write the PNGs (default: assets/screenshots)",
    )
    ap.add_argument(
        "--binary",
        default=str(ROOT / "target" / "release" / "svboard"),
        help="which svboard to run (default: target/release/svboard)",
    )
    ap.add_argument("--window", default="1280x800", help="Xvfb screen, WxH")
    ap.add_argument(
        "--keep",
        action="store_true",
        help="leave the throwaway $HOME and project folders in place",
    )
    ap.add_argument(
        "--optimize",
        action="store_true",
        help="run pngquant/optipng over the results, if installed",
    )
    a = ap.parse_args()
    w, h = (int(x) for x in a.window.lower().split("x"))

    binary = pathlib.Path(a.binary)
    if not binary.exists():
        sys.exit(
            f"{binary} is not there. Build first:\n"
            "    make build            # or: cargo build --release"
        )

    scratch = pathlib.Path(tempfile.gettempdir()) / "svboard-shots"
    scratch.mkdir(parents=True, exist_ok=True)
    all_scenes = scenes(scratch)
    chosen = a.names or list(all_scenes)
    for name in chosen:
        if name not in all_scenes:
            sys.exit(
                f"unknown scene {name!r}; there are {', '.join(all_scenes)}"
            )

    out = pathlib.Path(a.out).expanduser().resolve()
    out.mkdir(parents=True, exist_ok=True)
    tmp = pathlib.Path(tempfile.mkdtemp(prefix="svboard-shot-tmp-"))
    need("convert")

    gui = [n for n in chosen if isinstance(all_scenes[n], Window)]
    done: list[str] = []

    if gui:
        stage = Stage(w, h, a.keep, binary)
        disp = stage.start_x()
        keys = Keys(disp)
        try:
            for name in gui:
                sc: Window = all_scenes[name]  # type: ignore[assignment]
                log = tmp / f"{name}.log"
                # The folder is what a person would type: opening a folder restores that
                # project's session, and the session is what puts the right file in the right
                # view with the right waveform rows — no screenshot-only mode anywhere.
                proc = stage.launch(str(sc.project), log)
                if sc.keys and not keys.focus(stage.win):
                    print(
                        f"  !! {name}: the scene needs keys and the window would not take "
                        "focus; the picture will show an idle design"
                    )
                keys.wait(1.6)
                for k in sc.keys:
                    keys.key(k)
                    keys.wait(0.14)
                if sc.wheel[2]:
                    keys.wheel(int(sc.wheel[0] * w), int(sc.wheel[1] * h), sc.wheel[2])
                    keys.wait(0.4)
                # Park the pointer where a resting hand would keep it, so the shot is not
                # holding a tooltip open over something important.
                keys.warp(int(sc.at[0] * w), int(sc.at[1] * h))
                keys.wait(0.7)
                stage.capture(out / f"{name}.png")
                done.append(f"{name}.png")
                stage.quit(proc)
        finally:
            stage.stop()

    for name in chosen:
        sc = all_scenes[name]
        if not isinstance(sc, Export):
            continue
        svg = tmp / f"{name}.svg"
        r = run(
            [
                str(binary),
                "--export",
                str(svg),
                str(ROOT / sc.src),
                *(["--light"] if sc.light else []),
                *(["--circuit"] if sc.circuit else []),
            ]
        )
        if r.returncode != 0:
            print(f"  !! {name}: --export said:\n{r.stderr.strip()[:500]}")
            continue
        full = out / f"{name}-full.png"
        if run(["convert", str(svg), str(full)]).returncode != 0:
            print(f"  !! {name}: ImageMagick could not convert {svg}")
            continue
        cmd = ["convert", str(full)]
        if sc.light:
            # Trim the blank paper around the drawing, then let it keep a margin.
            cmd += ["-trim", "-bordercolor", "#fcfcf9", "-border", "14"]
        cmd += [str(out / f"{name}.png")]
        subprocess.run(cmd, check=True)
        full.unlink()
        done.append(f"{name}.png")

    if a.optimize:
        for f in out.glob("*.png"):
            if shutil.which("pngquant"):
                subprocess.run(
                    ["pngquant", "--speed", "1", "--strip", "--ext", ".png", "--force", "-o", str(f), str(f)],
                    check=False,
                )
            if shutil.which("optipng"):
                subprocess.run(["optipng", "-quiet", "-fix", "-force", str(f)], check=False)

    if not a.keep:
        shutil.rmtree(tmp, ignore_errors=True)
    print("wrote, from the real program:")
    for name in done:
        p = out / name
        size = f"{p.stat().st_size / 1024:.0f} KB" if p.exists() else "missing"
        dim = ""
        if shutil.which("identify"):
            dim = run(["identify", "-format", "%wx%h", str(p)]).stdout.strip()
        print(f"  {name:<10} {dim:<11} {size:>8}")
    print(f"  in {out.relative_to(ROOT) if out.is_relative_to(ROOT) else out}")


if __name__ == "__main__":
    main()
