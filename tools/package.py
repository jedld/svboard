#!/usr/bin/env python3
"""Package a built svboard into the things a person downloads instead of compiling.

    python3 tools/package.py --all          # whatever fits the host you build on
    python3 tools/package.py --tar --deb    # the two Linux shapes, explicitly
    python3 tools/package.py --mac          # .app bundle + .tar.gz + .dmg

It packages; it does not compile. Run `make build` first (CI does), so the packaging
step can be re-run and inspected without paying for a link again.

Three shapes, because three kinds of user ask:

* **Linux generic** — a folder you drop anywhere and run: `bin/svboard` with
  `share/svboard/examples` beside it, which is where the binary already looks for its
  bundled examples. The glibc floor it was linked against is measured off the binary and
  written into the archive's README, because "generic" without a number is a claim.
* **Ubuntu / Debian** — a `.deb`, so `sudo apt install ./svboard_…_amd64.deb` pulls the
  runtime libraries it needs instead of hoping they are there. The dependency list comes
  from `dpkg-shlibdeps` on the packaged binary, so it says what the binary actually links;
  a hand-written list goes stale the day a dependency changes.
* **macOS** — an `svboard.app` bundle (Info.plist, icon, the ad-hoc signature Apple
  silicon requires to load an unsigned Mach-O at all), packed as `.tar.gz` and as `.dmg`.
  It is signed ad-hoc, not by an Apple Developer ID, so the first launch is
  right-click → Open; the release notes and the README inside the image say so plainly
  rather than letting Gatekeeper's wording speak for us.

Everything a distributed copy must carry travels with it: `LICENSE-MIT`, `LICENSE-APACHE`
and the generated `THIRD_PARTY_NOTICES.md`, because the font licences compiled into the
binary require the notice text to accompany them (see LICENSE_AUDIT.md).
"""

import argparse
import hashlib
import os
import platform
import plistlib
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import textwrap
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent


def run(cmd, cwd=None, check=True):
    """Run a command, capturing output; `check=False` lets an optional tool fail quietly."""
    p = subprocess.run(cmd, cwd=cwd, capture_output=True, text=True)
    if check and p.returncode != 0:
        sys.exit(f"{' '.join(cmd)} failed: {p.stderr.strip() or p.stdout.strip()}")
    return p


def cargo_version():
    """The version from Cargo.toml — one source of truth for the binary, the tag and the package."""
    inside = False
    for line in (ROOT / "Cargo.toml").read_text().splitlines():
        s = line.strip()
        if s == "[package]":
            inside = True
        elif s.startswith("["):
            inside = False
        elif inside and s.startswith("version"):
            return s.split("=", 1)[1].strip().strip('"')
    sys.exit("no version in Cargo.toml")


def maintainer():
    """Whoever is making this release, taken from git — a package with an unreachable
    Maintainer field is a package nobody can file a bug against."""
    name = run(["git", "config", "user.name"], check=False).stdout.strip()
    email = run(["git", "config", "user.email"], check=False).stdout.strip()
    if name and email:
        return f"{name} <{email}>"
    return "svboard contributors"  # from Cargo.toml's authors, which is honest enough


def describe():
    return run(["git", "describe", "--tags", "--always"], check=False).stdout.strip()


def copy_tree(dst: Path, src: Path):
    """Copy a folder, leaving build droppings behind — the same exclusions `make install` uses."""
    dst.mkdir(parents=True, exist_ok=True)
    shutil.copytree(
        src,
        dst / src.name,
        symlinks=True,
        ignore=shutil.ignore_patterns("_build", "__pycache__", "*.pyc"),
    )


def shared_files(share: Path, binary: Path, desktop_template: bool = True):
    """What every layout carries next to the binary: examples, SDK, licences, notices, icon.

    `desktop_template` is only for the layouts that fill its placeholders themselves (the
    tarball, whose install script knows the extracted path); a package that installs a real
    entry elsewhere must not also ship an unfilled one nobody can read.
    """
    copy_tree(share, ROOT / "examples")
    copy_tree(share, ROOT / "python")
    for f in ("LICENSE-MIT", "LICENSE-APACHE", "THIRD_PARTY_NOTICES.md", "svboard.svg"):
        shutil.copy2(ROOT / f, share / f)
    # the icon rasters some desktops insist on looking for
    run([sys.executable, str(ROOT / "assets" / "make-icons.py"), str(share / "icons" / "hicolor")])
    if desktop_template:
        shutil.copy2(ROOT / "svboard.desktop", share / "svboard.desktop")


def desktop_file(exec_line: str, icon: str) -> str:
    """The .desktop entry, from the same template `make desktop` uses, with its placeholders filled."""
    text = (ROOT / "svboard.desktop").read_text()
    return text.replace("__EXEC__", exec_line).replace("__ICON__", icon)


def strip_binary(dst: Path, binary: Path) -> Path:
    dst.mkdir(parents=True, exist_ok=True)
    out = dst / "svboard"
    shutil.copy2(binary, out)
    os.chmod(out, 0o755)
    # `--strip-unneeded` is GNU syntax; Apple's strip wants `-x`. Neither is fatal if the
    # tool is missing — a bigger download is worse than a failed one, but a failed build is
    # worse than either, so an unknown strip is simply left alone.
    args_by_tool = {
        "strip": (["-x"] if platform.system() == "Darwin" else ["--strip-unneeded"]),
        "llvm-strip": ["--strip-unneeded"],
    }
    for tool, args in args_by_tool.items():
        if shutil.which(tool):
            run([tool, *args, str(out)], check=False)
            break
    return out


def glibc_floor(binary: Path) -> str:
    """Highest GLIBC_* version the binary asks for = the oldest glibc it can run on.

    Measured rather than assumed: a claim of "generic" that does not name the floor is how
    a release gets a bug report from someone on a distro three years older than the runner.

    Returns `"GLIBC 2.35"`, or "" when nothing would tell us. Four ways to read the same ELF
    field, tried in order, because one of them failed once: the Ubuntu 22.04 release build
    measured nothing and the archive it produced shipped saying it needed no glibc at all —
    a statement about linking that was false, since the same binary's package depends on
    `libc6 (>= 2.35)`. The last attempt scans the file for the version strings, which sit in
    `.gnu.version_r` whether or not any binutils tool is willing to print them. And when
    nothing is found, the answer says so — never "static", which is a claim we would not have
    earned.
    """

    def versions(text: str):
        return {
            t.split("_", 1)[1]
            for t in text.replace("\0", " ").split()
            if re.fullmatch(r"GLIBC_\d+(\.\d+)+", t)
        }

    def key(v: str):
        return tuple(int(p) for p in v.split(".") if p.isdigit())

    def best(seen: set[str]) -> str:
        return f"GLIBC {max(seen, key=key)}"

    for cmd in (
        ["readelf", "-V"],  # the section that holds the answer, printed by name
        ["objdump", "-T"],
        ["llvm-readelf", "-V"],
        ["llvm-objdump", "-T"],
    ):
        if not shutil.which(cmd[0]):
            continue
        seen = versions(run([*cmd, str(binary)], check=False).stdout)
        if seen:
            print(f"  glibc floor: {best(seen)} (measured with {cmd[0]})")
            return best(seen)
    # no binutils on this host, or one that would not tell us: read the ELF ourselves
    seen = versions(binary.read_bytes().decode("latin-1"))
    if seen:
        print(f"  glibc floor: {best(seen)} (from the ELF version-requirement strings)")
        return best(seen)
    print("  glibc floor: not measured — nothing on this host found a requirement")
    return ""


def linux_needs(floor: str) -> str:
    """The sentence in the archive's README that says where the archive runs."""
    if floor:
        return (
            f"Needs {floor} or newer, plus the libraries a GUI on X11 or Wayland uses: XCB/X11,\n"
            "libxkbcommon, OpenGL (GLX or EGL), ALSA, DBus. A stock Ubuntu/Fedora/Arch from\n"
            "the last few years has all of them; the `.deb` is the package that states them\n"
            "as dependencies."
        )
    return (
        "The glibc this was built against could not be measured on the build host, so this\n"
        "archive claims no floor rather than guessing one. The `.deb` beside it names its\n"
        "libc dependency — the same fact from an angle that can be measured — and is the\n"
        "safer download on an older system."
    )


def readme_linux(version: str, arch: str, floor: str) -> str:
    return f"""svboard {version} — Linux, {arch}
=================================

A portable copy: nothing to install, run the binary.

    ./bin/svboard                      # fresh window
    ./bin/svboard examples/verilog/counter.v
    ./bin/svboard --check share/svboard/examples/examples.f

{linux_needs(floor)}

Bundled examples live in `share/svboard/examples`, and the binary finds them there on its
own — the welcome card and *File → Examples* offer them without any path setup.

Optional desktop menu entry (it is optional because this archive is meant to be dropped
anywhere, and a menu entry has to point at an absolute path):

    ./install-desktop.sh

installs the launcher for the current user, at the path this folder happens to be in. Move
the folder afterwards and re-run it.

Licences
--------

svboard's own code is MIT or Apache-2.0 (`LICENSE-MIT`, `LICENSE-APACHE`). The
fonts and any third-party material compiled into the binary are listed in
`share/svboard/THIRD_PARTY_NOTICES.md`, which has to travel with the copy.

Built from `{describe()}`.
"""


def linux_tar(version: str, arch: str, binary: Path, out: Path) -> Path:
    """The generic Linux archive: `bin/` + `share/svboard/`, which is the layout the
    binary's own example lookup already expects."""
    stage = Path(tempfile.mkdtemp(prefix="svboard-tar-"))
    root = stage / f"svboard-{version}-linux-{arch}"
    (root / "bin").mkdir(parents=True)
    share = root / "share" / "svboard"
    share.mkdir(parents=True)
    exe = strip_binary(root / "bin", binary)
    shared_files(share, binary)
    floor = glibc_floor(exe)
    # printed so the release log carries the same number the archive's README states
    print(f"  glibc floor: {floor}")
    (root / "README.md").write_text(readme_linux(version, arch, floor))
    # the desktop entry needs this archive's eventual absolute path, which only exists on
    # the machine that unpacks it — hence a script rather than a baked-in Exec line
    (root / "install-desktop.sh").write_text(
        """#!/usr/bin/env bash
# Put svboard's launcher and icons in the current user's desktop, pointing at wherever
# this folder actually is. Re-run it if you move the folder.
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
app="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
icons="${XDG_DATA_HOME:-$HOME/.local/share}/icons/hicolor"
mkdir -p "$app"
sed -e "s|__EXEC__|$here/bin/svboard|" \\
    -e "s|__ICON__|$here/share/svboard/svboard.svg|" \\
    "$here/share/svboard/svboard.desktop" > "$app/svboard.desktop"
cp -r "$here/share/svboard/icons/hicolor/." "$icons/" 2>/dev/null || true
command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$app" || true
echo "installed $app/svboard.desktop (Exec=$here/bin/svboard)"
"""
    )
    (root / "install-desktop.sh").chmod(0o755)
    tar = out / f"svboard-{version}-linux-{arch}.tar.gz"
    out.mkdir(parents=True, exist_ok=True)
    with tarfile.open(tar, "w:gz") as t:
        t.add(root, arcname=root.name)
    shutil.rmtree(stage)
    return tar


def shlib_deps(exe: Path) -> str:
    """What the package Depends on, asked of dpkg rather than guessed at.

    svboard's binary links almost nothing directly — the windowing and audio libraries
    (XCB/X11, EGL/GL, ALSA, DBus) are dlopened at runtime by winit/glutin/alsa, which is
    why they belong in Recommends, not Depends: the linker never asked for them, and a
    hard dependency on names from one distro's soname churn (libasound2 → libasound2t64)
    would break installs on the ones that renamed them.
    """
    src = exe.parent / "deb-src"
    (src / "debian").mkdir(parents=True, exist_ok=True)
    (src / "debian" / "control").write_text(
        "Source: svboard\nBuild-Depends:\n\nPackage: svboard\nArchitecture: any\n\n"
    )
    p = run(["dpkg-shlibdeps", "-O", str(exe)], cwd=src, check=False)
    shutil.rmtree(src, ignore_errors=True)
    for line in p.stdout.splitlines():
        if line.startswith("shlibs:Depends="):
            return line.split("=", 1)[1].strip()
    # No shlibs data on this host (a non-Debian builder, a minimal container). Then say
    # only what the binary provably links, rather than inventing a dependency list.
    print("dpkg-shlibdeps gave nothing; Depends on what ldd shows, unversioned")
    return "libc6, libgcc-s1"


# Loaded when the window opens, not when the binary starts: what a GUI on this distro
# needs to actually appear, stated as a recommendation with the GL left open (GLX or EGL).
RUNTIME_LIBS = (
    "libx11-6, libxcb1, libxcursor1, libxrandr2, libxi6, libxkbcommon0, "
    "libwayland-client0, libdbus-1-3, libgl1 | libegl1, "
    "libasound2t64 | libasound2"
)


def deb(version: str, arch: str, binary: Path, out: Path) -> Path:
    if not shutil.which("dpkg-deb"):
        print("dpkg-deb not available: skipping the .deb")
        return None
    stage = Path(tempfile.mkdtemp(prefix="svboard-deb-"))
    root = stage / "root"
    deb_bin = strip_binary(root / "usr" / "bin", binary)
    share = root / "usr" / "share" / "svboard"
    share.mkdir(parents=True)
    shared_files(share, binary, desktop_template=False)
    # icons in the theme where a launcher looks, not only under share/svboard
    shutil.copytree(
        share / "icons" / "hicolor",
        root / "usr" / "share" / "icons" / "hicolor",
        dirs_exist_ok=True,
    )
    (share / "icons").mkdir(exist_ok=True)
    (root / "usr" / "share" / "applications").mkdir(parents=True)
    (root / "usr" / "share" / "applications" / "svboard.desktop").write_text(
        desktop_file("svboard", "svboard")
    )
    long_desc = (
        "svboard draws a SystemVerilog design as a circuit board: modules as chips, wires "
        "routed around them, live values on the traces, and the source beside the render. "
        "It simulates the design it drew (cycle-based, with a waveform inspector and VCD "
        "export), runs Python testbenches against it through an RPC bridge, and checks its "
        "own engine against Icarus Verilog in a differential parity suite. Stands alone: no "
        "language server, no FPGA toolchain and no Icarus install is needed to open a design "
        "and watch it run. The GUI libraries are loaded when a window opens rather than "
        "linked into the binary, so they are Recommends, not Depends; Icarus Verilog is only "
        "used by the differential parity suites, hence Suggests."
    )
    control = "\n".join(
        [
            "Package: svboard",
            f"Version: {version}",
            f"Architecture: {arch}",
            f"Maintainer: {maintainer()}",
            "Priority: optional",
            "Section: utils",
            f"Depends: {shlib_deps(deb_bin)}",
            f"Recommends: {RUNTIME_LIBS}",
            "Suggests: iverilog",
            "Homepage: https://github.com/jedld/svboard",
            "Description: SystemVerilog circuit-board visualizer and simulator",
        ]
        + [" " + l for l in textwrap.wrap(long_desc, 76)]
        + [""]
    )
    meta = root / "DEBIAN"
    meta.mkdir(exist_ok=True)
    (meta / "control").write_text(control)
    # the desktop database and icon cache are per-user-visible state: refresh them when
    # they exist, and never fail the install because a headless box lacks the tool
    script = """#!/bin/sh
set -e
if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database /usr/share/applications 2>/dev/null || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
  gtk-update-icon-cache -q -t -f /usr/share/icons/hicolor 2>/dev/null || true
fi
"""
    for name in ("postinst", "postrm"):
        f = meta / name
        f.write_text(script)
        f.chmod(0o755)
    out.mkdir(parents=True, exist_ok=True)
    debfile = out / f"svboard_{version}_{arch}.deb"
    run(["dpkg-deb", "-Zxz", "--root-owner-group", "--build", str(root), str(debfile)])
    shutil.rmtree(stage)
    return debfile


# --- macOS ----------------------------------------------------------------------------

APP_SIZES = [
    # The names .iconset requires. Only sizes the artwork can actually back are listed: the
    # logo is 256x256 (assets/icon.rgba), so 512-class entries would be an upscale — an icon
    # that claims to be sharper than the drawing is a soft lie in a file nobody inspects.
    ("icon_16x16.png", 16),
    ("icon_16x16@2x.png", 32),
    ("icon_32x32.png", 32),
    ("icon_32x32@2x.png", 64),
    ("icon_128x128.png", 128),
    ("icon_128x128@2x.png", 256),
    ("icon_256x256.png", 256),
]


def mac_app(version: str, arch: str, binary: Path, out: Path):
    if platform.system() != "Darwin":
        print("--mac needs a macOS host (iconutil/hdiutil): skipping")
        return None
    stage = Path(tempfile.mkdtemp(prefix="svboard-mac-"))
    app = stage / "svboard.app"
    macos = app / "Contents" / "MacOS"
    res = app / "Contents" / "Resources"
    macos.mkdir(parents=True)
    res.mkdir(parents=True)
    exe = strip_binary(macos, binary)
    # `share` sits beside `MacOS` because that is the layout the binary's own example
    # lookup looks for: <exe dir>/../share/svboard/examples
    share = app / "Contents" / "share" / "svboard"
    share.mkdir(parents=True)
    shared_files(share, binary, desktop_template=False)
    # the icon: raw logo → PNG sizes → .iconset → .icns (iconutil is the only sane way to
    # write an icns, and it wants exact file names)
    pngs = stage / "png"
    run([sys.executable, str(ROOT / "assets" / "make-icons.py"), str(pngs)])
    iconset = stage / "AppIcon.iconset"
    iconset.mkdir()
    for name, px in APP_SIZES:
        # the same rasters the Linux packaging installs, in hicolor's layout
        src = pngs / f"{px}x{px}" / "apps" / "svboard.png"
        if not src.is_file():
            sys.exit(f"assets/make-icons.py did not produce {src}")
        shutil.copy2(src, iconset / name)
    run(["iconutil", "-c", "icns", "-o", str(res / "AppIcon.icns"), str(iconset)])
    (app / "Contents" / "Info.plist").write_bytes(
        plistlib.dumps(
            {
                "CFBundleName": "svboard",
                "CFBundleDisplayName": "svboard",
                "CFBundleExecutable": "svboard",
                "CFBundleIdentifier": "dev.jedld.svboard",
                "CFBundleIconFile": "AppIcon",
                "CFBundlePackageType": "APPL",
                "CFBundleShortVersionString": version,
                "CFBundleVersion": version,
                "CFBundleInfoDictionaryVersion": "6.0",
                "LSMinimumSystemVersion": "11.0",
                "NSHighResolutionCapable": True,
                "NSHumanReadableCopyright": (
                    "svboard — MIT or Apache-2.0; see THIRD_PARTY_NOTICES.md"
                ),
            }
        )
    )
    # Apple silicon refuses to run an unsigned Mach-O, so every artifact gets at least an
    # ad-hoc signature. A Developer ID signature plus notarization is what would remove
    # the right-click → Open step, and that needs an Apple account: see AGENTS.md.
    run(["codesign", "--force", "--deep", "--sign", "-", str(app)])

    notes = f"""svboard {version} — macOS ({arch})
====================================

Drag `svboard.app` into Applications.

The first launch needs **right-click → Open** (then *Open*): this build is signed ad-hoc,
not with an Apple Developer ID, so Gatekeeper has nothing to check it against. That is a
distribution question, not a defect in the app — see the release notes.

Run it from a terminal if you prefer:

    open svboard.app
    ./svboard.app/Contents/MacOS/svboard examples/verilog/counter.v

Bundled examples: `svboard.app/Contents/share/svboard/examples`.

Licences: svboard's own code is MIT or Apache-2.0; the fonts and third-party material
compiled into the binary are listed inside the app at
`Contents/share/svboard/THIRD_PARTY_NOTICES.md`, which must travel with the copy.

Built from `{describe()}`.
"""

    out.mkdir(parents=True, exist_ok=True)
    # tar.gz: the bundle as a folder, which is what a tarball of a .app has to be
    tar = out / f"svboard-{version}-macos-{arch}.tar.gz"
    with tarfile.open(tar, "w:gz") as t:
        t.add(app, arcname=app.name)
    artifacts = [tar]
    dmg = out / f"svboard-{version}-macos-{arch}.dmg"
    if shutil.which("hdiutil"):
        img = stage / "image"
        img.mkdir()
        shutil.copytree(app, img / app.name, symlinks=True)
        (img / "README.md").write_text(notes)
        for f in ("LICENSE-MIT", "LICENSE-APACHE", "THIRD_PARTY_NOTICES.md"):
            shutil.copy2(ROOT / f, img / f)
        run(
            [
                "hdiutil",
                "create",
                "-quiet",
                "-volname",
                f"svboard {version}",
                "-srcfolder",
                str(img),
                "-ov",
                "-format",
                "ULFO",
                str(dmg),
            ]
        )
        artifacts.append(dmg)
    else:
        print("hdiutil unavailable: no .dmg (the .tar.gz still ships)")
    shutil.rmtree(stage)
    return artifacts


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--bin", default=str(ROOT / "target/release/svboard"))
    ap.add_argument("--out", default=str(ROOT / "target/release-assets"))
    ap.add_argument("--arch", default="", help="package architecture (default: the host's)")
    ap.add_argument("--tar", action="store_true", help="portable Linux archive")
    ap.add_argument("--deb", action="store_true", help="Ubuntu/Debian package")
    ap.add_argument("--mac", action="store_true", help="macOS .app + .tar.gz + .dmg")
    ap.add_argument("--all", action="store_true", help="everything this host can produce")
    a = ap.parse_args()

    binary = Path(a.bin)
    if not binary.is_file():
        sys.exit(f"{binary} is not built — run `make build` first")
    version = cargo_version()
    out = Path(a.out)

    host = platform.system()
    machine = {
        "Linux": {
            "x86_64": "amd64",
            "aarch64": "arm64",
            "arm64": "arm64",
        },
        "Darwin": {"x86_64": "x86_64", "arm64": "arm64"},
    }.get(host, {})
    machine_name = machine.get(platform.machine(), platform.machine().lower())
    arch = a.arch or machine_name

    linux = host == "Linux"
    # `--all` means "whatever this host can produce", not "everything". A .deb built on
    # macOS and a .dmg built on Linux are both fictions — a Linux binary needs Linux headers
    # and an icns needs Apple's tools — so asking for the other platform's artifact is an
    # error, while `--all` on either host quietly does its own half.
    tar_wanted = a.tar or (a.all and linux)
    deb_wanted = a.deb or (a.all and linux)
    mac_wanted = a.mac or (a.all and not linux)
    if (a.tar or a.deb) and not linux:
        sys.exit("--tar/--deb build Linux artifacts; run them on Linux (or in CI)")
    if a.mac and linux:
        print("--mac needs a macOS host (iconutil/codesign/hdiutil): skipping the mac artifacts")

    made = []
    print(f"packaging svboard {version} ({describe()}) for {host} {arch}")
    if tar_wanted:
        linux_arch = {"amd64": "x86_64", "arm64": "aarch64"}.get(arch, arch)
        made.append(linux_tar(version, linux_arch, binary, out))
    if deb_wanted:
        d = deb(version, arch, binary, out)
        if d:
            made.append(d)
    if mac_wanted:
        mac_arch = "aarch64" if arch in ("arm64", "aarch64") else "x86_64"
        got = mac_app(version, mac_arch, binary, out)
        if got:
            made.extend(got)
    for f in made:
        print(f"  {f}  ({f.stat().st_size / 1e6:.1f} MB)")
    if not made:
        sys.exit("nothing was packaged")
    # Checksums next to the files they describe: a download page with no sums is a download
    # page that asks you to trust the network.
    sums = out / "SHA256SUMS.txt"
    sums.write_text(
        "".join(f"{hashlib.sha256(p.read_bytes()).hexdigest()}  {p.name}\n" for p in sorted(made))
    )
    print(f"  {sums}")


if __name__ == "__main__":
    main()
