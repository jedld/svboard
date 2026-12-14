# svboard — convenience targets.
#
#   make            # build a release binary
#   make run        # build (if needed) and launch the GUI
#   make ARGS=examples/verilog/16by1_hier.v run
#   make debug      # build a debug binary
#   make check      # headless elaboration self-test on the bundled examples
#   make test       # full Rust test suite
#   make parity     # required Icarus-differential parity suite (fast tier)
#   make parity-extended  # parity suite, extended tier (composed designs)
#   make parity-list      # list discovered fixtures and their tiers
#   make capstone   # pinned-CPU capstone: RTL parity + architectural oracle
#   make gap        # the language-gap scoreboard: one construct per probe, judged vs Icarus
#   make capstone-list    # list capstone fixtures
#   make parity-random    # seeded random differential fixtures (SEED=, N=, VECTORS=)
#   make stats FILE=… CYCLES=…  # elaboration/simulation/schematic/memory numbers
#   make bench        # measured engine/layout numbers (PERFORMANCE_PLAN.md; not in CI)
#   make ci           # the full required gate sequence, exactly as CI runs it
#   make notices      # regenerate THIRD_PARTY_NOTICES.md from the crate graph
#   make package      # build the downloadable artifacts for this host (tarball/.deb, or
#                     # .app/.dmg on macOS) — see tools/package.py and .github/workflows/release.yml
#   make screenshots  # the README's figures, taken from the running program
#                     # (Xvfb + real key events); SCREENS="waves run" for a subset
#   make install    # copy the binary into ~/.local/bin (override: PREFIX=…)
#   make desktop    # install an app-menu entry (GNOME/KDE) pointing at run.sh
#   make uninstall  # remove installed binary + desktop entry
#   make clean

SHELL   := /usr/bin/env bash
CARGO   ?= cargo
PREFIX  ?= $(HOME)/.local
BINDIR  := $(PREFIX)/bin
APPDIR  := $(PREFIX)/share/applications
ICONDIR := $(PREFIX)/share/icons/hicolor/scalable/apps

HERE := $(abspath $(dir $(lastword $(MAKEFILE_LIST))))
BIN  := $(HERE)/target/release/svboard

.PHONY: all build run debug check test parity parity-extended parity-list parity-random gap gap-check gap-bless capstone capstone-list stats bench vcd ci package screenshots install desktop uninstall clean

all: build

build:
	$(CARGO) build --release

debug:
	$(CARGO) build

# Launch via the self-building launcher; forward extra args with ARGS="…".
run:
	./run.sh $(ARGS)

check: build
	$(BIN) --check examples/examples.f

# Rust unit/integration tests (includes the parity-harness self-tests).
test:
	$(CARGO) test

# Differential Icarus parity suite. The required job fails on any mismatch,
# skip, unexpected pass, or missing tool (iverilog/vvp); without Icarus the
# local run skips visibly instead of failing.
parity: build
	SVBOARD_PARITY_REQUIRED=1 $(BIN) --parity --tier fast

parity-extended: build
	SVBOARD_PARITY_REQUIRED=1 $(BIN) --parity --tier extended

parity-list: build
	$(BIN) --parity --list --tier extended

# The gap scoreboard: one small design per language construct, each judged against Icarus,
# each with a claimed class in tests/gap/gap.json that the suite ratchets. Informational by
# default; `gap-check` fails on anything the project has not admitted. See gap.rs.
gap: build
	$(BIN) --gap

gap-check: build
	SVBOARD_GAP_REQUIRED=1 $(BIN) --gap

gap-bless: build
	$(BIN) --gap --bless

# Seeded random differential fixtures.  This is a search tool, not a coverage
# claim: it looks for expression shapes the two engines disagree about.  The
# generated RTL lives in target/random/ and reproduces from the seed alone
# (make parity-random SEED=100 N=24 VECTORS=6); whatever it finds gets
# minimized into tests/parity/fixtures/ and pinned by a unit test.
parity-random: build
	$(BIN) --parity --random $(or $(N),24) --seed $(or $(SEED),100) \
	    --vectors $(or $(VECTORS),6)

# The required gate sequence, run exactly as .github/workflows/ci.yml runs it, so
# a green local run means the same commands were green in CI.  Nothing here is
# optional: the parity and capstone suites set *_REQUIRED=1 and exit non-zero on
# a skipped tool, a mismatch, or an unexpected pass.
ci: build
	$(MAKE) test
	$(MAKE) notices-check
	$(MAKE) parity
	$(MAKE) parity-extended
	$(MAKE) capstone
	$(MAKE) capstone-list
	@echo "-- make gap is informational above: it exits 0 and reports its own cells"
	$(MAKE) gap

# The README's figures.  Nothing is drawn on afterwards: this starts the program on a
# private X display with a throwaway project built from examples/, sends it real key and
# mouse events through XTEST, and photographs the window — so a screenshot is a claim
# about *this* build that anyone can re-check.  Circuit diagrams come out of --export.
#   make screenshots                     # all scenes, into assets/screenshots/
#   make screenshots SCREENS="waves run" # a subset
screenshots: build
	@python3 tools/screenshots.py $(SCREENS)

# Model, elaboration, simulation, schematic and memory measurements for one
# design: make stats FILE=tests/capstone/cpu_top.f CYCLES=200
stats: build
	$(BIN) --stats $(FILE) --cycles $(or $(CYCLES),200)

# Local performance numbers (PERFORMANCE_PLAN.md). Stages firmware so the
# PicoRV32 bench actually runs instructions. Not part of `make ci`.
bench: build
	@bash tools/bench.sh

# Write a VCD of a design run on the engine's own stepper (see vcd.rs):
#   make vcd FILE=tests/capstone/picorv32.f CYCLES=200 [OUT=t.vcd] [TOP=] [ALL=1] [WATCH=a,b]
vcd: build
	$(BIN) --vcd $(FILE) -o $(or $(OUT),$(FILE).vcd) $(if $(TOP),--top $(TOP),) \
	       --cycles $(or $(CYCLES),200) $(if $(ALL),--all,) $(if $(WATCH),--watch $(WATCH),)

# CPU capstone (Milestone 4): pinned PicoRV32 RTL runs identically in both
# engines (rtl-parity) and is checked against the independently authored RV32I
# ISS (oracle) and, with --image-oracle, against external software tools for
# the program image and the ISS decoder. Results are reported separately.
capstone: build
	SVBOARD_CAPSTONE_REQUIRED=1 $(BIN) --capstone --tier extended --image-oracle

capstone-list: build
	$(BIN) --capstone --list --tier all

# Third-party notices: what the binary links and whose licences it must carry. The
# file is generated because a hand-written one drifts from the dependency graph, and a
# notices file that lies about a crate is worse than none. Regenerate whenever a
# dependency changes; `notices-check` fails if the committed copy is stale.
notices:
	@python3 tools/notices.py

notices-full:
	@python3 tools/notices.py --full target/notices

notices-check:
	@python3 tools/notices.py --check

# The things a person downloads instead of compiling: a portable Linux folder, an Ubuntu
# .deb, and on macOS an .app bundle with a .dmg. Packaging is separate from compiling so
# the same script runs here and in the release workflow, and a package can be rebuilt
# without paying for a link again. The glibc floor and the .deb's dependencies are measured
# off the binary, not written down by hand.
package: build
	@python3 tools/package.py --all

install: build
	@mkdir -p "$(BINDIR)"
	install -m 0755 "$(BIN)" "$(BINDIR)/svboard"
	@# the bundled examples go under $PREFIX/share so a GUI started from the launcher
	@# can still offer them (see `bundled_example`); build droppings are not copied.
	@# Everything under examples/ is svboard's own or redistributable with its notice,
	@# so the whole folder ships (LICENSE_AUDIT.md).
	@mkdir -p "$(PREFIX)/share/svboard"
	@tar -C "$(HERE)" --exclude='*/_build' --exclude=__pycache__ -cf - examples | tar -C "$(PREFIX)/share/svboard" -xf -
	@# an installed copy carries its own licence terms: a binary in ~/.local/bin with no
	@# licence beside it is a licence nobody can read
	install -m 0644 "$(HERE)/LICENSE-MIT" "$(HERE)/LICENSE-APACHE" "$(PREFIX)/share/svboard/"
	install -m 0644 "$(HERE)/THIRD_PARTY_NOTICES.md" "$(PREFIX)/share/svboard/"
	@echo "installed $(BINDIR)/svboard and $(PREFIX)/share/svboard/examples"

# The launcher is also what puts the right picture in the taskbar: a Wayland
# session looks up the app id (set by the app to "svboard") in the installed
# .desktop file, and with none installed it draws its own generic icon no matter
# what the window asks for. X11 gets the logo from the window icon instead.
ICONDIRS := 16x16 24x24 32x32 48x48 64x64 128x128 256x256
desktop: build
	@mkdir -p "$(APPDIR)" "$(ICONDIR)"
	install -m 0644 "$(HERE)/svboard.svg" "$(ICONDIR)/svboard.svg"
	@# rasters too: some desktops only look at a sized hicolor png
	@python3 "$(HERE)/assets/make-icons.py" "$(PREFIX)/share/icons/hicolor"
	sed -e 's|__EXEC__|$(HERE)/run.sh|' \
	    -e 's|__ICON__|$(ICONDIR)/svboard.svg|' \
	    "$(HERE)/svboard.desktop" > "$(APPDIR)/svboard.desktop"
	@chmod 0644 "$(APPDIR)/svboard.desktop"
	@command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$(APPDIR)" || true
	@command -v gtk-update-icon-cache >/dev/null 2>&1 && gtk-update-icon-cache -f "$(PREFIX)/share/icons/hicolor" || true
	@echo "installed $(APPDIR)/svboard.desktop (Exec=$(HERE)/run.sh)"
	@echo "log in again (or restart the shell) if the taskbar icon does not change"

uninstall:
	rm -f "$(BINDIR)/svboard"
	rm -rf "$(PREFIX)/share/svboard"
	rm -f "$(APPDIR)/svboard.desktop"
	rm -f "$(ICONDIR)/svboard.svg"
	@for d in $(ICONDIRS); do rm -f "$(PREFIX)/share/icons/hicolor/$$d/apps/svboard.png"; done
	@echo "uninstalled svboard"

clean:
	$(CARGO) clean
