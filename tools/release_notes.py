#!/usr/bin/env python3
"""The release notes for one version, taken out of CHANGELOG.md.

    python3 tools/release_notes.py 0.3.0

Prints the section between `## [0.3.0] - …` and the next `## [`, so the entry a release
was cut from is the entry the release page shows — no second copy of the same text to
drift.  Exits non-zero if that section does not exist: a release published with nothing to
read is a tag nobody can use, and AGENTS.md requires the CHANGELOG entry before the tag.

A short note about the downloads themselves is appended, because the artifacts are the
part a person actually clicks on and the caveats around them (an ad-hoc signed macOS app,
a glibc floor measured at build time) are not in the changelog.
"""

import re
import sys
from pathlib import Path

CHANGELOG = Path(__file__).resolve().parent.parent / "CHANGELOG.md"

DOWNLOADS = """
---

**Downloads**

* `svboard-<ver>-linux-<arch>.tar.gz` — portable Linux build. Unpack and run `bin/svboard`;
  the archive's `README.md` names the glibc floor, which is measured off the finished
  binary rather than assumed. `install-desktop.sh` adds a menu entry pointing at wherever
  you unpacked it.
* `svboard_<ver>_amd64.deb` — Ubuntu/Debian package: `sudo apt install ./svboard_<ver>_amd64.deb`.
  The dependencies are taken from the binary itself (`dpkg-shlibdeps`); the windowing and
  audio libraries are loaded when a window opens, so they are Recommends, not Depends.
* `svboard-<ver>-macos-<arch>.dmg` / `.tar.gz` — an `svboard.app` bundle for Apple silicon,
  signed **ad-hoc** because there is no Apple Developer ID signing this. The first launch
  therefore needs right-click → Open; Gatekeeper's warning is about the missing Developer
  ID, not about the app.
* `SHA256SUMS.txt` — checksums of the files above.
"""


def section(version: str) -> str:
    text = CHANGELOG.read_text()
    # `## [0.3.0] - 2026-11-11` — the dash and date are what mark a cut release, as opposed
    # to the `## [Unreleased]` heading work sits in before it.
    start = re.search(rf"^## \[{re.escape(version)}\] - .*$", text, re.M)
    if not start:
        sys.exit(
            f"CHANGELOG.md has no '## [{version}] - YYYY-MM-DD' section. A release is a "
            "version, a changelog entry and a tag — all three (AGENTS.md)."
        )
    rest = text[start.end() :]
    nxt = re.search(r"^## \[", rest, re.M)
    body = rest if nxt is None else rest[: nxt.start()]
    body = body.strip()
    if not body:
        sys.exit(f"the [{version}] section is empty")
    return body


def main():
    if len(sys.argv) != 2:
        sys.exit("usage: release_notes.py <version, without the leading v>")
    print(section(sys.argv[1].lstrip("v")))
    print(DOWNLOADS.strip())


if __name__ == "__main__":
    main()
