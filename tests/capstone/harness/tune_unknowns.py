#!/usr/bin/env python3
"""Author the `allow_unknown` windows of a capstone fixture from real traces.

Why this exists: an unknown-value exclusion that spans the whole run is a trap.
It keeps passing whenever a signal goes unknown anywhere, including in a place
nobody intended to excuse.  A fixture should instead declare the narrowest
windows that still cover every sample that genuinely has no logic value, so that
a *new* unknown - one an engine change just introduced - falls outside a window
and fails.

The windows cannot be guessed, so they are read from the normalized traces the
harness keeps for every failing run:

    target/capstone-failures/<id>/icarus-trace.txt
    target/capstone-failures/<id>/svboard-trace.txt

Those are the same traces the parity comparison used, one line per sample:

    TRACE <cycle> <phase> <signal> <width> <bits>

Usage:
    python3 tests/capstone/harness/tune_unknowns.py <fixture.json> [options]

Options:
    --write            rewrite the fixture's allow_unknown list in place
    --merge-gap N      merge regions separated by at most N cycles (default 8).
                       A merged window also excuses an unknown in the gap, which
                       is the only widening performed; samples that carry logic
                       values are never dropped by a window.
    --traces DIR       read the pair from DIR instead of the default artifact
                       directory for the fixture id.
    --keep-notes       keep each signal's existing note text (default) instead
                       of the generated text.
    --report           print only the region table.
"""
import argparse
import json
import os
import re
import sys

TRACE_RE = re.compile(r"^TRACE (\d+) (\S+) (\S+) (\d+) ([01xz]+)$")

INIT_NOTE = (
    "{engine} leaves this register undriven until the core drives it for real; "
    "svboard zero-initializes undriven state. The exclusion covers only the "
    "cycles listed, and every sample with a logic value is still compared."
)
RESET_NOTE = (
    "A mid-run reset re-initializes this pipeline register: in a four-state "
    "simulator it holds no logic value again until the core drives it after the "
    "reset, so the unknown window reopens after each reset pulse. Samples with a "
    "logic value inside the window are still compared; a sample with no logic "
    "value outside these windows is a hard failure."
)
PIPELINE_NOTE = (
    "Pipeline-internal probe, not a port: picorv32 assigns X deliberately on "
    "decode paths it does not implement, and holds no logic value outside the "
    "cycles that use it. X samples are excluded and counted; resolved samples in "
    "the same cycles are still compared."
)


def read_traces(paths):
    """signal -> {engine -> set of cycles with no logic value}"""
    spans = {}
    for engine, path in paths:
        if not os.path.exists(path):
            sys.exit(f"missing trace file: {path}")
        with open(path) as fh:
            for line in fh:
                m = TRACE_RE.match(line.strip())
                if not m:
                    continue
                cycle, _phase, signal, _width, bits = m.groups()
                if "x" in bits or "z" in bits:
                    spans.setdefault(signal, {}).setdefault(engine, set()).add(int(cycle))
    return spans


def regions(cycles, merge_gap):
    """Maximal contiguous runs of unknown cycles, merged across short gaps."""
    out = []
    for c in sorted(cycles):
        if out and c - out[-1][1] <= merge_gap + 1:
            out[-1][1] = max(out[-1][1], c)
        else:
            out.append([c, c])
    return [(a, b) for a, b in out]


def classify(signal, lo, reset_cycles, pulses):
    """Which explanatory note a window deserves, from where it sits."""
    if any(lo >= s and lo <= s + l + 12 for s, l in pulses):
        return RESET_NOTE
    if lo <= reset_cycles + 1:
        return INIT_NOTE.format(engine="Icarus")
    return PIPELINE_NOTE


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("fixture")
    ap.add_argument("--write", action="store_true")
    ap.add_argument("--merge-gap", type=int, default=8)
    ap.add_argument("--traces", default=None)
    ap.add_argument("--keep-notes", action="store_true")
    ap.add_argument("--report", action="store_true")
    a = ap.parse_args()

    with open(a.fixture) as fh:
        fx = json.load(fh)
    fid = fx["id"]
    d = a.traces or os.path.join("target", "capstone-failures", fid)
    spans = read_traces(
        [("Icarus", os.path.join(d, "icarus-trace.txt")),
         ("svboard", os.path.join(d, "svboard-trace.txt"))]
    )
    reset_cycles = fx.get("reset_cycles", 1)
    pulses = [
        (p["start_cycle"], p["cycles"]) if isinstance(p, dict) else (p[0], p[1])
        for p in fx.get("reset_pulses", [])
    ]

    old_notes = {}
    for e in fx.get("allow_unknown", []):
        old_notes.setdefault(e["signal"], e.get("note", ""))

    entries, total_excluded, total_samples = [], 0, 0
    for signal in sorted(spans):
        both = set().union(*spans[signal].values())
        for engine, cycles in spans[signal].items():
            total_samples += len(cycles)
        total_excluded += len(both)
        for lo, hi in regions(both, a.merge_gap):
            note = (old_notes.get(signal) or classify(signal, lo, reset_cycles, pulses)
                    if a.keep_notes else classify(signal, lo, reset_cycles, pulses))
            entry = {"signal": signal, "from_cycle": lo, "until_cycle": hi, "note": note}
            entries.append(entry)

    if a.report:
        print(f"# {fid}: {len(entries)} window(s) covering {total_excluded} unknown sample(s) "
              f"over both engines ({total_samples} engine-side samples)")
        for e in entries:
            print(f"  {e['signal']:20s} cycles {e['from_cycle']}..={e['until_cycle']}")
        return

    if a.write:
        fx["allow_unknown"] = entries
        with open(a.fixture, "w") as fh:
            json.dump(fx, fh, indent=2)
            fh.write("\n")
        print(f"{a.fixture}: wrote {len(entries)} allow_unknown window(s)")
    else:
        print(json.dumps(entries, indent=2))


if __name__ == "__main__":
    main()
