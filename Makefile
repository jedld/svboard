# svboard — convenience targets.
#
#   make            # build a release binary
#   make run        # build (if needed) and launch the GUI
#   make ARGS=examples/16by1_hier.v run
#   make debug      # build a debug binary
#   make check      # headless elaboration self-test on the bundled examples
#   make test       # full Rust test suite
#   make parity     # required Icarus-differential parity suite (fast tier)
#   make parity-extended  # parity suite, extended tier (composed designs)
#   make parity-list      # list discovered fixtures and their tiers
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

.PHONY: all build run debug check test parity parity-extended parity-list install desktop uninstall clean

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

install: build
	@mkdir -p "$(BINDIR)"
	install -m 0755 "$(BIN)" "$(BINDIR)/svboard"
	@echo "installed $(BINDIR)/svboard"

desktop: build
	@mkdir -p "$(APPDIR)" "$(ICONDIR)"
	install -m 0644 "$(HERE)/svboard.svg" "$(ICONDIR)/svboard.svg"
	sed -e 's|__EXEC__|$(HERE)/run.sh|' \
	    -e 's|__ICON__|$(ICONDIR)/svboard.svg|' \
	    "$(HERE)/svboard.desktop" > "$(APPDIR)/svboard.desktop"
	@chmod 0644 "$(APPDIR)/svboard.desktop"
	@command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$(APPDIR)" || true
	@command -v gtk-update-icon-cache >/dev/null 2>&1 && gtk-update-icon-cache -f "$(PREFIX)/share/icons/hicolor" || true
	@echo "installed $(APPDIR)/svboard.desktop (Exec=$(HERE)/run.sh)"

uninstall:
	rm -f "$(BINDIR)/svboard"
	rm -f "$(APPDIR)/svboard.desktop"
	rm -f "$(ICONDIR)/svboard.svg"
	@echo "uninstalled svboard"

clean:
	$(CARGO) clean
