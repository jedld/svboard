#!/usr/bin/env bash
# svboard launcher — build (if needed) and run, forwarding any arguments.
#
#   ./run.sh                       # fresh window: the welcome card, nothing preloaded
#   ./run.sh examples/examples.f   # open a filelist
#   ./run.sh examples/upstream/16by1_hier.v # open one source
#   ./run.sh --check examples/examples.f # headless elaboration self-test
#
# Build mode: RELEASE=1 (default) or DEBUG=1 for a debug build.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$here"

profile="release"
if [ "${DEBUG:-0}" = "1" ]; then
  profile="debug"
fi

bin="target/$profile/svboard"

# (Re)build only if the binary is missing or older than any source file.
needs_build=0
if [ ! -x "$bin" ]; then
  needs_build=1
else
  while IFS= read -r -d '' src; do
    if [ "$src" -nt "$bin" ]; then needs_build=1; break; fi
  done < <(find src -name '*.rs' -newer "$bin" -print0 2>/dev/null)
  # Cargo.toml edits should also trigger a rebuild.
  [ Cargo.toml -nt "$bin" ] && needs_build=1
fi

if [ "$needs_build" = "1" ]; then
  echo "svboard: building ($profile)…" >&2
  if [ "$profile" = "release" ]; then
    cargo build --release >&2
  else
    cargo build >&2
  fi
fi

exec "./$bin" "$@"
