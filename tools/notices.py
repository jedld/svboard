#!/usr/bin/env python3
"""Regenerate THIRD_PARTY_NOTICES.md from the crates this build actually links.

    python3 tools/notices.py                 # rewrite THIRD_PARTY_NOTICES.md
    python3 tools/notices.py --full DIR      # also drop every crate's own licence text in DIR

Why generated: the graph is 555 packages deep, it moves with every `cargo update`, and
a notices file that drifts from what is actually linked is worse than none — it claims
a licence was honoured when it was not. `make notices` regenerates the summary; a
release should also run `make notices-full`, which writes each crate's own text beside
the artifact.

The file is organised the way a redistribution question is asked: what is linked, under
what licence; the text of each distinct licence once (the Apache/MIT/BSD/ISC/OFL/UFL/
Unicode wordings are identical across crates, so pasting Apache-2.0 out 220 times tells
nobody anything new); and then the copyright lines each crate carries, which is the part
the BSD/ISC/MIT/OFL clauses actually require to be reproduced.

Nothing here is legal advice; LICENSE_AUDIT.md records the judgement calls.
"""

from __future__ import annotations

import argparse
import datetime
import hashlib
import json
import pathlib
import re
import subprocess
import sys

# Licence families whose text has to travel with the binary, plus the ones people ask
# for by name. Families are recognised from the file name or the wording inside.
INTERESTING = {
    "apache": "Apache License 2.0",
    "mit": "MIT License",
    "isc": "ISC License",
    "bsd2": "BSD 2-Clause",
    "bsd3": "BSD 3-Clause",
    "zlib": "zlib License",
    "bsl": "Boost Software License 1.0",
    "ofl": "SIL Open Font License 1.1",
    "ufl": "Ubuntu Font Licence 1.0",
    "unicode": "Unicode Terms of Use / Licence",
    "cc0": "Creative Commons Zero 1.0",
    "llvm": "Apache-2.0 with LLVM exception (notice)",
    "ncsa": "University of Illinois/NCSA Open Source License",
    "ufl-or-ofl": "SIL Open Font License 1.1",
}

BY_NAME = {
    "LICENSE-APACHE": "apache",
    "LICENSE-APACHE.md": "apache",
    "LICENSE-APACHE-2.0": "apache",
    "LICENSE-MIT": "mit",
    "LICENSE-MIT.md": "mit",
    "LICENSE-UNICODE": "unicode",
    "LICENSE-OFL": "ofl",
    "LICENSE": None,  # sniff the wording
    "COPYING": None,
    "COPYRIGHT": None,
    "OFL.TXT": "ofl",
    "UFL.TXT": "ufl",
    "EMOJI-ICON-FONT-MIT-LICENSE.TXT": "mit",
    "LICENSE-CC0": "cc0",
    "LICENSE-BSD": "bsd3",
}

COPY_RE = re.compile(r"(?i)\bcopyright\b|\u00a9|\(c\)")


def metadata() -> dict:
    out = subprocess.run(
        ["cargo", "metadata", "--format-version", "1"],
        capture_output=True,
        text=True,
        check=True,
    )
    return json.loads(out.stdout)


def crate_dir(pkg: dict) -> pathlib.Path:
    return pathlib.Path(pkg["manifest_path"]).parent


def license_files(pkg: dict) -> list[pathlib.Path]:
    d = crate_dir(pkg)
    found = sorted(
        p
        for p in d.iterdir()
        if p.is_file()
        and re.match(r"(?i)^(license|copying|copyright|notice)", p.name)
    )
    # font crates keep their licence texts beside the fonts, not at the crate root
    fonts = d / "fonts"
    if fonts.is_dir():
        found += sorted(p for p in fonts.iterdir() if p.suffix.lower() == ".txt")
    return found


def read(p: pathlib.Path, limit: int = 120_000) -> str:
    try:
        return p.read_text(encoding="utf-8", errors="replace")[:limit].rstrip()
    except OSError:
        return ""


def family(name: str, body: str) -> str | None:
    # a name we know maps straight to a family; "LICENSE"/"COPYING" and anything else
    # is judged by the wording inside, which is the only honest way to tell an
    # Apache-2.0 from a BSD when the file name says nothing
    key = BY_NAME.get(name.upper())
    if key:
        return key
    b = body[:4000]
    bl = b.lower()
    if "apache license" in bl and "version 2.0" in bl:
        return "apache"
    if "llvm exception" in bl:
        return "llvm"
    if "sil open font license" in bl:
        return "ofl"
    if "ubuntu font licence" in bl or "ubuntu font license" in bl:
        return "ufl"
    if "unicode, inc" in bl or "unicode terms of use" in bl or "unicode license" in bl:
        return "unicode"
    if "boost software license" in bl:
        return "bsl"
    if "creative commons zero" in bl or "cc0 1.0 universal" in bl:
        return "cc0"
    if "university of illinois" in bl:
        return "ncsa"
    if "permission to use, copy, modify" in bl and "and/or distribute" in bl:
        return "isc"
    if "this software is provided" in bl and "as is" in bl and "permission is hereby granted" in bl:
        return "mit"
    if "redistribution and use in source and binary forms" in bl:
        return "bsd3" if " Neither the name" in b or "neither the name" in bl else "bsd2"
    if "altered version must be marked" in bl or "origin of this software" in bl:
        return "zlib"
    if "permission is hereby granted, free of charge" in bl:
        return "mit"
    return None


def copyright_lines(body: str) -> list[str]:
    """The notice lines a redistribution has to carry: copyright statements only."""
    out: list[str] = []
    for raw in body.splitlines():
        line = raw.strip().replace("\u00a9", "(c)")
        # three notices per crate, kept short: enough to reproduce the attribution,
        # without a crate that quotes "copyright" in prose adding a page to the file
        if not line or len(line) > 110 or "http" in line.lower():
            continue
        # an actual notice, not prose that mentions copyright: it has to name a year
        if (
            COPY_RE.search(line)
            and re.search(r"\b(19|20)\d{2}\b", line)
            and not line.lower().startswith(("copyright (c) year", "copyright (c) <"))
        ):
            clean = re.sub(r"\s+", " ", line).lstrip("#*-> ")
            if clean and clean not in out:
                out.append(clean)
        if len(out) >= 3:
            break
    return out


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--full", metavar="DIR", help="write every crate licence text into DIR")
    ap.add_argument(
        "--check",
        action="store_true",
        help="fail if THIRD_PARTY_NOTICES.md does not match the current graph",
    )
    args = ap.parse_args()

    meta = metadata()
    resolved = {n["id"] for n in meta["resolve"]["nodes"]}
    pkgs = [p for p in meta["packages"] if p["id"] in resolved]
    workspace = set(meta["workspace_members"])
    pkgs.sort(key=lambda p: (p["name"], p["version"]))
    own = {p["name"] for p in meta["packages"] if p["id"] in workspace}

    # one copy of each distinct licence text, plus every crate's copyright lines
    texts: dict[str, tuple[str, list[str]]] = {}
    notices: list[tuple[str, list[str]]] = []
    seen_hash: dict[str, str] = {}
    for p in pkgs:
        for f in license_files(p):
            body = read(f)
            if not body:
                continue
            fam = family(f.name, body)
            # the notice lines are collected from whatever the crate shipped, even when
            # the wording of the licence itself is already in the canonical section
            lines = copyright_lines(body)
            if lines:
                notices.append((f"{p['name']} {p['version']}", lines))
            if fam is None:
                continue
            h = hashlib.sha256(re.sub(r"\s+", " ", body).encode()).hexdigest()
            if h in seen_hash:
                texts[fam][1].append(f"{p['name']} {p['version']}")
                continue
            seen_hash[h] = fam
            if fam not in texts:
                texts[fam] = (body, [f"{p['name']} {p['version']}"])
            else:
                texts[fam][1].append(f"{p['name']} {p['version']}")

    lines: list[str] = []
    w = lines.append
    w("# Third-party notices")
    w("")
    w("Generated by `tools/notices.py` on " + datetime.date.today().isoformat() + " —")
    w("do not hand-edit. `make notices` rewrites this file; `make notices-full` also")
    w("writes each crate's own licence text, which is what a distributed binary should")
    w("carry alongside it.")
    w("")
    w("svboard's own code is dual-licensed MIT / Apache-2.0 (`LICENSE-MIT`,")
    w("`LICENSE-APACHE`). Everything named here belongs to someone else and stays under")
    w("its own terms.")
    w("")

    w("## 1. What the binary links")
    w("")
    w(
        f"{len(pkgs)} packages, from `cargo metadata`. The crate svboard asks for "
        "directly is in the first column in **bold**; the licence string is what the"
    )
    w("crate's own manifest declares.")
    w("")
    w("| crate | version | declared licence |")
    w("| --- | --- | --- |")
    for p in pkgs:
        name = f"**{p['name']}**" if p["name"] in own else f"`{p['name']}`"
        w(f"| {name} | {p['version']} | `{p.get('license') or 'unspecified'}` |")
    w("")

    w("## 2. The licence texts")
    w("")
    w("One copy of each distinct wording, named by the crates that ship it. The")
    w("per-crate copyright lines — the part the MIT, BSD, ISC and OFL clauses ask you to")
    w("reproduce — are in section 3; `--full` writes the files verbatim if a distributor")
    w("wants them crate by crate.")
    w("")
    for fam in sorted(texts, key=lambda k: (list(INTERESTING).index(k) if k in INTERESTING else 99, k)):
        body, who = texts[fam]
        title = INTERESTING.get(fam, fam)
        w(f"### {title}")
        w("")
        w(f"Shipped by {len(who)} package(s): " + ", ".join(f"`{x}`" for x in who[:12]) + (" …" if len(who) > 12 else ""))
        w("")
        w("```")
        w(body)
        w("```")
        w("")

    w("## 3. Copyright notices carried by those licences")
    w("")
    w("Per the MIT / BSD / ISC / OFL conditions: the copyright notice and this")
    w("permission notice must appear in copies of the software. Those notices are below;")
    w("the licence wording they belong to is in section 2.")
    w("")
    for who, ls in notices:
        w(f"- `{who}` — " + "; ".join(ls))
    w("")

    w("## 4. Material in this repository that is not a crate")
    w("")
    w("| what | terms | where the notice lives |")
    w("| --- | --- | --- |")
    w(
        "| `tests/capstone/picorv32/picorv32.v` (PicoRV32) | ISC, (c) 2015-2021 Claire "
        "Xenia Wolf | `COPYING` and `PROVENANCE.md` beside the file (pinned upstream "
        "revision, sha256) |"
    )
    w(
        "| `examples/verilog/*.v` | svboard's own — written from module interfaces, not "
        "copied; they replace a borrowed set whose provenance could not be settled | "
        "`examples/verilog/README.md` and the *Closed* item in `LICENSE_AUDIT.md` |"
    )
    w(
        "| `boards/microphase-a7-lite.json` | svboard's own board description; the pin "
        "table it transcribes should have its source recorded | `LICENSE_AUDIT.md` |"
    )
    w(
        "| `svboard.svg`, `assets/icon.rgba`, `assets/make-icons.py`, "
        "`python/svboard.py`, `examples/python/*`, `examples/cntclk.v`, "
        "`examples/boards/*` | svboard's own | `LICENSE-MIT` / `LICENSE-APACHE` |"
    )
    w("")
    w("iverilog, vvp, yosys/nextpnr (driven through apio) and python3 are started as")
    w("separate programs at run time — nothing of theirs is linked into svboard, so")
    w("their licences (Icarus is GPL-2.0-or-later) govern those programs and not")
    w("svboard's source. `make parity`, the Build buttons and the terminal do nothing")
    w("but ask for them.")
    w("")

    dest = pathlib.Path("THIRD_PARTY_NOTICES.md")
    generated = "\n".join(lines) + "\n"
    if args.check:
        # compared by content, not by `git diff`: the check also has to work from a
        # source archive, where the file is there but no git history is
        on_disk = dest.read_text(encoding="utf-8") if dest.exists() else ""

        def substantive(text: str) -> str:
            # The generation date is a note about when the file was last written, not part
            # of what it claims. Comparing it would make the check go red the day after
            # anyone regenerates the file, and a check that cries wolf gets ignored — which
            # is exactly how a real dependency change slips past it.
            return re.sub(
                r"^(Generated by `tools/notices\.py`) on \d{4}-\d{2}-\d{2}",
                r"\1 on <date>",
                text,
                flags=re.M,
            )

        if substantive(on_disk) != substantive(generated):
            a, b = substantive(on_disk).splitlines(), substantive(generated).splitlines()
            where = next(
                (i for i, (x, y) in enumerate(zip(a, b), 1) if x != y),
                min(len(a), len(b)) + 1,
            )
            print(
                f"{dest} is stale: run `make notices` "
                f"({len(on_disk.splitlines())} lines committed, "
                f"{len(generated.splitlines())} generated)",
                file=sys.stderr,
            )
            # a 1700-line file is not reviewable as a diff; point at the first line where
            # the committed copy and the crate graph disagree instead
            if where <= max(len(a), len(b)):
                print(
                    f"  first difference, line {where}:\n"
                    f"    committed: {(a[where - 1] if where <= len(a) else '<missing>')[:120]}\n"
                    f"    generated: {(b[where - 1] if where <= len(b) else '<missing>')[:120]}",
                    file=sys.stderr,
                )
            return 1
        print(f"{dest} matches the current dependency graph")
        return 0
    dest.write_text(generated, encoding="utf-8")
    print(
        f"wrote {dest} ({dest.stat().st_size // 1024} KiB, {len(pkgs)} packages, "
        f"{len(texts)} distinct licence texts, {len(notices)} copyright blocks)"
    )

    if args.full:
        out = pathlib.Path(args.full)
        out.mkdir(parents=True, exist_ok=True)
        n = 0
        for p in pkgs:
            for f in license_files(p):
                body = read(f)
                if not body:
                    continue
                (out / f"{p['name']}-{p['version']}-{f.name}.txt").write_text(
                    body + "\n", encoding="utf-8"
                )
                n += 1
        print(f"wrote {n} licence texts into {out}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
