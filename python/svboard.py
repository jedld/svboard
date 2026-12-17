"""svboard Python SDK - write testbenches for the circuit shown in svboard.

Run a script from the svboard IDE (the "Run" button on a .py tab) and it gets a live
connection to the simulated design.  Everything you do shows up on the board.

    import svboard as sb

    dut = sb.dut                      # the top module of the loaded design
    sb.apply_reset()                  # hold every pin the app reads as a reset

    dut.a.value = 3                   # drive an input
    dut.b.value = 4
    sb.step()                         # advance one clock cycle
    sb.expect(dut.sum, 7)             # check an output

    dut.uut.u_core.busy.watch()       # add a signal to the waveform panel
    sb.wait_until(dut.done, 1, timeout=500)
    sb.log("finished at cycle", sb.cycle())

    sb.view("both")                   # script beside the live board
    # sb.board_window(True)           # or float the board in its own window
    sb.run(); ...; sb.pause()         # free-run the clock at the panel rate

Signals
    dut.name                  signal on the top module (attribute access)
    dut.child.name            signal in a child instance; use dut["g_row[0]"] for generate blocks
    dut["mem"][3]             element of an unpacked array / memory
    dut.q[3] / dut.q[7:4]     bit or part-select of a packed vector (also sig[3], sig[7:4])
    sig.value                 read (unsigned int) or assign (negative ints are wrapped)
    sig.signed                value interpreted as two's complement
    sig.width, sig.path       metadata
    sig.watch() / unwatch()   add / remove a waveform row
    sig.select()              put this contact in the Inspector (board highlight)

Control
    step(n=1)                 run n full clock cycles
    half(n=1)                 run n half cycles (clock edges)
    run() / pause()           free-run / stop the panel clock
    run_to(t)                 advance until simulation time t ("100ns" or bare ns)
    rate(mhz)                 set the clock rate the free-run / panel uses
    run_until(pred, max_cycles=10000)   step until pred() is truthy
    wait_until(sig, value, timeout=10000)
    apply_reset(signal=None, cycles=2, active_low=None)
                              hold what `reset_pins` reports; `signal=` drives one
    reset_pins()            [(name, active_low)] the app itself considers resets
    sim_reset()               zero all state and restart simulation time
    cycle(), time_ns()

View
    view("board"|"source"|"both")   centre view; "both" opens the script beside the board
    board_window(True/False)        pop the board into its own window (script stays centred)

State
    state() / restore(doc)    capture / apply a state document (dict)
    save_state(path) / load_state(path)   write / read an svboard state file

Checking
    check(cond, msg)          record a pass/fail (does not stop the script)
    expect(sig_or_int, expected, msg=None)
    fail(msg)                 abort the script as failed
    log(*args)                print to the IDE console (print() works too)
"""

import atexit
import os
import sys

__all__ = [
    "dut", "Signal", "Scope", "SvboardError", "step", "half", "run", "pause", "run_to",
    "rate", "run_until", "wait_until",
    "apply_reset", "reset_pins", "sim_reset", "cycle", "time_ns",
    "view", "board_window",
    "state", "restore", "save_state", "load_state",
    "check", "expect", "fail", "log",
    "signals", "find", "watch", "unwatch", "select",
]


class SvboardError(Exception):
    """Raised for protocol errors, unknown signals and aborted testbenches."""


def _esc(s):
    return s.replace("\\", "\\\\").replace("\n", "\\n").replace("\t", "\\t")


def _unesc(s):
    out, i = [], 0
    while i < len(s):
        c = s[i]
        if c == "\\" and i + 1 < len(s):
            n = s[i + 1]
            out.append({"n": "\n", "t": "\t"}.get(n, n))
            i += 2
        else:
            out.append(c)
            i += 1
    return "".join(out)


class _Console:
    """Replacement for sys.stdout / sys.stderr that forwards lines to the IDE."""

    def __init__(self, link, op):
        self._link, self._op, self._buf = link, op, ""

    def write(self, s):
        self._buf += s
        while "\n" in self._buf:
            line, self._buf = self._buf.split("\n", 1)
            self._link.notify(self._op, _esc(line))
        return len(s)

    def flush(self):
        if self._buf:
            self._link.notify(self._op, _esc(self._buf))
            self._buf = ""

    def isatty(self):
        return False

    def fileno(self):
        raise OSError("not a real file")


class _Link:
    def __init__(self):
        if not os.environ.get("SVBOARD_RPC"):
            raise SvboardError(
                "this script must be started from svboard (Run button) or "
                "`svboard --run script.py design.f`")
        # keep private handles to the real pipes, then divert fd 1 so stray native
        # writes cannot corrupt the protocol
        self._out = os.fdopen(os.dup(1), "w", buffering=1, encoding="utf-8")
        self._in = os.fdopen(os.dup(0), "r", encoding="utf-8")
        os.dup2(2, 1)
        sys.stdout = _Console(self, "print")
        sys.stderr = _Console(self, "printerr")
        self._id = 0

    def notify(self, op, *args):
        self._out.write("0\t%s\t%s\n" % (op, "\t".join(args)))
        self._out.flush()

    def call(self, op, *args):
        self._id += 1
        self._out.write("%d\t%s\t%s\n" % (self._id, op, "\t".join(str(a) for a in args)))
        self._out.flush()
        line = self._in.readline()
        if not line:
            raise SvboardError("connection to svboard closed")
        parts = line.rstrip("\n").split("\t")
        if parts[0] != str(self._id):
            raise SvboardError("protocol desync: %r" % line)
        if parts[1] != "ok":
            raise SvboardError(_unesc(parts[2]) if len(parts) > 2 else "request failed")
        return parts[2:]


_link = None
_state = {"passed": 0, "failed": 0, "index": None}


def _get_link():
    global _link
    if _link is None:
        _link = _Link()
        atexit.register(_finish)
    return _link


def _finish():
    if _link is not None:
        sys.stdout.flush()
        sys.stderr.flush()
        _link.notify("result", str(_state["passed"]), str(_state["failed"]))


class _Index:
    def __init__(self, items):
        self.scopes = set()
        self.sigs = {}
        for it in items:
            f = it.split("|")
            if f[0] == "S":
                self.scopes.add(f[1])
            else:
                self.sigs[f[1]] = (int(f[2]), f[3] == "1", f[4], int(f[5]))


def _index():
    if _state["index"] is None:
        _state["index"] = _Index(_get_link().call("list"))
    return _state["index"]


def _join(base, name):
    return name if not base else base + "." + name


class Signal:
    """A reference to one signal in the design."""

    def __init__(self, path, width, signed, direction="-", count=0):
        self.path, self.width, self._signed, self.direction, self.count = path, width, signed, direction, count

    @property
    def name(self):
        return self.path.rsplit(".", 1)[-1]

    def _read(self):
        hexv, w, s = _get_link().call("get", _esc(self.path))
        return int(hexv, 16), int(w), s == "1"

    @property
    def value(self):
        return self._read()[0]

    @value.setter
    def value(self, v):
        self.set(v)

    @property
    def signed(self):
        v, w, _ = self._read()
        return v - (1 << w) if v >> (w - 1) & 1 else v

    def set(self, v):
        v = int(v) & ((1 << self.width) - 1)
        _get_link().call("set", _esc(self.path), format(v, "x"))

    def watch(self):
        """Add this signal (or bit/part-select) to the waveform panel."""
        _get_link().call("watch", _esc(self.path))
        return self

    def unwatch(self):
        """Remove this contact from the waveform panel."""
        _get_link().call("unwatch", _esc(self.path))
        return self

    def select(self):
        """Highlight this contact on the board and open it in the Inspector."""
        _get_link().call("select", _esc(self.path))
        return self

    def __getitem__(self, i):
        # Packed bit / part-select: dut.q[3] or dut.q[7:4] (slice start:stop).
        if isinstance(i, slice):
            if i.step is not None:
                raise SvboardError("bit slices do not take a step")
            if i.start is None or i.stop is None:
                raise SvboardError("bit slice needs both ends, e.g. q[7:4]")
            hi, lo = int(i.start), int(i.stop)
            if hi < lo:
                hi, lo = lo, hi
            return Signal("%s[%d:%d]" % (self.path, hi, lo), hi - lo + 1, False)
        if self.count > 0:
            if not 0 <= i < self.count:
                raise IndexError("%s[%d] out of range (size %d)" % (self.path, i, self.count))
            return Signal("%s[%d]" % (self.path, i), self.width, self._signed)
        # Packed vector bit-select (width collapses to 1).
        i = int(i)
        if not 0 <= i < self.width:
            raise IndexError("%s[%d] out of range (width %d)" % (self.path, i, self.width))
        return Signal("%s[%d]" % (self.path, i), 1, False)

    def __len__(self):
        return self.count

    def __int__(self):
        return self.value

    __index__ = __int__

    def __eq__(self, other):
        return self.value == int(other)

    def __hash__(self):
        return hash(self.path)

    def __repr__(self):
        return "Signal(%s, %d bits)" % (self.path, self.width)


class Scope:
    """A module instance. Attribute / item access returns signals or child scopes."""

    def __init__(self, path=""):
        object.__setattr__(self, "_path", path)

    def _lookup(self, name):
        idx = _index()
        full = _join(self._path, name)
        if full in idx.sigs:
            w, s, d, n = idx.sigs[full]
            return Signal(full, w, s, d, n)
        if full in idx.scopes:
            return Scope(full)
        near = [k for k in list(idx.sigs) + list(idx.scopes)
                if k.rsplit(".", 1)[0] == self._path or (not self._path and "." not in k)]
        hint = ", ".join(sorted(k.rsplit(".", 1)[-1] for k in near if k)[:12])
        raise SvboardError("no signal or instance '%s' in '%s' (available: %s)" %
                           (name, self._path or "top", hint))

    def __getattr__(self, name):
        if name.startswith("_"):
            raise AttributeError(name)
        return self._lookup(name)

    def __getitem__(self, name):
        return self._lookup(name)

    def __setattr__(self, name, value):
        sig = self._lookup(name)
        if not isinstance(sig, Signal):
            raise SvboardError("'%s' is an instance, not a signal" % name)
        sig.set(value)

    def __dir__(self):
        idx = _index()
        pre = self._path + "." if self._path else ""
        names = set()
        for k in list(idx.sigs) + list(idx.scopes):
            if k.startswith(pre) and k != self._path:
                names.add(k[len(pre):].split(".")[0])
        return sorted(names)

    def signals(self):
        """Signals declared directly in this scope."""
        idx = _index()
        pre = self._path + "." if self._path else ""
        return [Signal(k, *idx.sigs[k][:3], count=idx.sigs[k][3]) for k in sorted(idx.sigs)
                if k.startswith(pre) and "." not in k[len(pre):]]

    def __repr__(self):
        return "Scope(%s)" % (self._path or "<top>")


class _Top(Scope):
    """Lazy handle for the top module (the connection is made on first use)."""

    def __init__(self):
        Scope.__init__(self, "")


dut = _Top()


def signals(pattern="*"):
    """All signals whose hierarchical path matches a glob pattern."""
    import fnmatch
    idx = _index()
    return [Signal(k, *idx.sigs[k][:3], count=idx.sigs[k][3]) for k in sorted(idx.sigs)
            if fnmatch.fnmatch(k, pattern)]


def find(path):
    """Look up a signal by dotted path, e.g. find('uut.u_ctrl.state')."""
    s = Scope("")
    for part in path.split("."):
        s = s._lookup(part) if isinstance(s, Scope) else s[part]
    return s


def watch(*sigs):
    for s in sigs:
        (find(s) if isinstance(s, str) else s).watch()


def unwatch(*sigs):
    for s in sigs:
        (find(s) if isinstance(s, str) else s).unwatch()


def select(*sigs):
    """Put the last named contact in the Inspector (board highlight)."""
    last = None
    for s in sigs:
        last = (find(s) if isinstance(s, str) else s).select()
    return last


def step(n=1):
    """Run n full clock cycles."""
    _get_link().call("step", int(n))


def half(n=1):
    """Run n half clock cycles."""
    _get_link().call("half", int(n))


def run():
    """Free-run the clock at the panel rate. Call pause() (or run_to) to stop.

    The UI advances between RPC calls, so a script that free-runs should poll
    with cycle() / time_ns() (or sleep briefly) until its condition holds.
    """
    _get_link().call("run")


def pause():
    """Stop a free-run started with run()."""
    _get_link().call("pause")


def run_to(t):
    """Advance until simulation time reaches t. Bare numbers are ns; '100ns', '1us' ok."""
    _get_link().call("run_to", _esc(str(t)))


def rate(mhz):
    """Set the clock rate (MHz) used by free-run and the panel. Returns the rate."""
    return float(_get_link().call("rate", float(mhz))[0])


def view(mode):
    """Set the centre view: 'board', 'source', or 'both' (script beside the board)."""
    _get_link().call("view", str(mode).lower())


def board_window(on=True):
    """Show the circuit board in its own window (True) or dock it again (False)."""
    _get_link().call("board_window", "true" if on else "false")


def state():
    """Capture the design's storage as a dict (same shape as a state file)."""
    import json
    return json.loads(_unesc(_get_link().call("state_get")[0]))


def restore(doc):
    """Apply a state dict previously returned by state() / load_state()."""
    import json
    if not isinstance(doc, dict):
        raise SvboardError("restore expects a state dict from state() or load_state()")
    _get_link().call("state_set", _esc(json.dumps(doc, separators=(",", ":"))))


def save_state(path):
    """Write the current design state to an svboard state JSON file."""
    _get_link().call("state_save", _esc(str(path)))


def load_state(path):
    """Load a state JSON file into the design on screen."""
    _get_link().call("state_load", _esc(str(path)))


def cycle():
    return int(_get_link().call("time")[0])


def time_ns():
    return float(_get_link().call("time")[1])


def sim_reset():
    """Zero all state and restart simulation time (not the design's reset signal)."""
    _get_link().call("reset")
    _get_link().call("pause")


def reset_pins():
    """The pins svboard reads as resets: a list of (name, active_low).

    The app decides, because it is the same answer the Reset button uses: `nrst`,
    `rst_n`, `resetn`, `por_rst_n` are held low; `rst`, `reset`, `areset` are held high.
    Returns None when the app is too old to have the `reset_pins` operation.
    """
    try:
        out = _get_link().call("reset_pins")
    except SvboardError:
        return None
    pins = []
    for item in out:
        name, _, level = item.partition(":")
        pins.append((name, level == "low"))
    return pins


def _name_says_low(name):
    n = name.lower()
    return n.startswith("n") or n.endswith("n") or n.endswith("_n") or "_n_" in n


def apply_reset(signal=None, cycles=2, active_low=None):
    """Hold every detected reset pin at its active level for `cycles` clock cycles,
    then release it and step one more cycle.

    Which pins, and which level, is the app's answer (see `reset_pins`), so a script and
    the Reset button drive the same pins in the same way. Pass `signal=dut.my_rst` -- a
    signal or its name -- to drive one pin instead, and `active_low=` to override the
    level its name implies.
    """
    if isinstance(signal, str):
        signal = find(signal)
    if signal is not None:
        low = _name_says_low(signal.name) if active_low is None else active_low
        pins = [(signal, low)]
    else:
        found = reset_pins()
        if found is None:
            # an app that cannot say: look for the names ourselves
            found = [
                (cand, True)
                for cand in ("nrst", "rst_n", "rstn", "resetn", "areset_n")
                if cand in _index().sigs
            ] + [
                (cand, False)
                for cand in ("rst", "reset", "areset")
                if cand in _index().sigs
            ]
        if not found:
            raise SvboardError("no reset pin found; pass apply_reset(signal=dut.my_rst)")
        pins = [
            (dut[name], active_low if active_low is not None else low)
            for (name, low) in found
        ]

    def hold(asserted):
        for sig, low in pins:
            sig.value = (0 if asserted else 1) if low else (1 if asserted else 0)

    hold(True)
    step(cycles)
    hold(False)
    step(1)


def run_until(pred, max_cycles=10000):
    """Step one cycle at a time until pred() is truthy. Returns cycles used."""
    for i in range(max_cycles + 1):
        if pred():
            return i
        if i < max_cycles:
            step(1)
    raise SvboardError("run_until: condition not met within %d cycles" % max_cycles)


def wait_until(sig, value=1, timeout=10000):
    """Step until sig == value. Returns cycles used; raises on timeout."""
    try:
        return run_until(lambda: sig.value == value, timeout)
    except SvboardError:
        raise SvboardError("timeout: %s != %d after %d cycles" % (sig.path, value, timeout)) from None


def log(*args):
    print(*args)


def check(cond, msg="check"):
    """Record a pass/fail without stopping the script. Returns cond."""
    if cond:
        _state["passed"] += 1
        print("PASS:", msg)
    else:
        _state["failed"] += 1
        print("FAIL:", msg)
    return bool(cond)


def expect(actual, expected, msg=None):
    """Compare a signal (or int) with an expected value."""
    label = msg or (actual.path if isinstance(actual, Signal) else "value")
    a = actual.value if isinstance(actual, Signal) else int(actual)
    ok = a == expected
    if ok:
        return check(True, "%s == %d" % (label, expected))
    print("FAIL: %s: got 0x%x (%d), expected 0x%x (%d)" % (label, a, a, expected, expected))
    _state["failed"] += 1
    return False


def fail(msg="testbench failed"):
    _state["failed"] += 1
    raise SvboardError(msg)
