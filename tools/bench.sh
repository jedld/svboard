#!/usr/bin/env bash
# Measured performance numbers for PERFORMANCE_PLAN.md.
# Stages capstone-1 firmware next to the harness copy so `include finds it
# ( --sim has no -I; include resolves against each source file's directory).
# Not part of `make ci` — local / agent use only.
set -euo pipefail

HERE="$(cd "$(dirname "$0")/.." && pwd)"
BIN="${SVBOARD_BIN:-$HERE/target/release/svboard}"

if [[ ! -x "$BIN" ]]; then
  echo "bench: missing $BIN — run \`make build\` first" >&2
  exit 1
fi

STAGE="$(mktemp -d "${TMPDIR:-/tmp}/svboard-bench.XXXXXX")"
cleanup() { rm -rf "$STAGE"; }
trap cleanup EXIT

mkdir -p "$STAGE/picorv32" "$STAGE/harness" "$STAGE/bench"
cp "$HERE/tests/capstone/picorv32/picorv32.v" "$STAGE/picorv32/"
cp "$HERE/tests/capstone/harness/cpu_top.v" "$STAGE/harness/"
cp "$HERE/tests/capstone/firmware/capstone-1/cpu_firmware.svh" "$STAGE/harness/"
cp "$HERE/tests/bench/picorv32_bench.v" "$STAGE/bench/"
cat >"$STAGE/bench/picorv32_bench.f" <<'EOF'
../picorv32/picorv32.v
../harness/cpu_top.v
picorv32_bench.v
EOF

# --sim exits 3 when the cycle budget ends without $finish (expected here).
run_sim() {
  set +e
  OUT="$("$@" 2>&1)"
  ec=$?
  set -e
  if [[ "$ec" -ne 0 && "$ec" -ne 3 ]]; then
    printf '%s\n' "$OUT" >&2
    echo "bench: command failed (exit $ec): $*" >&2
    exit 1
  fi
  printf '%s\n' "$OUT"
}

# Sanity: PC must advance once out of reset (task 0.1 check).
echo "== probe (reg_pc must advance) =="
PROBE_OUT="$(run_sim "$BIN" --sim "$STAGE/bench/picorv32_bench.f" --top bench_top \
  --cycles 3000 --probe dut.core.reg_pc --probe-every 500)"
printf '%s\n' "$PROBE_OUT"
if ! printf '%s\n' "$PROBE_OUT" | grep -q 'PROBE cyc=500'; then
  echo "bench: probe lines missing — elaboration or --probe failed" >&2
  exit 1
fi
# Collect distinct PC values after reset window; need more than one.
PCS="$(printf '%s\n' "$PROBE_OUT" | sed -n 's/^PROBE cyc=[0-9]* dut.core.reg_pc=//p' | sort -u | wc -l)"
if [[ "$PCS" -lt 2 ]]; then
  echo "bench: reg_pc did not advance (unique values=$PCS) — firmware missing or stuck in reset" >&2
  exit 1
fi

echo
echo "== PicoRV32 running (bench_top, 20000 cycles) =="
run_sim env SVBOARD_PROF=1 "$BIN" --sim "$STAGE/bench/picorv32_bench.f" --top bench_top --cycles 20000 \
  | grep -E '^--sim:|^--sim prof'

echo
echo "== tiny counter overhead (cntclk, 200000 cycles) =="
"$BIN" --stats "$HERE/examples/cntclk.v" --cycles 200000 2>&1 | grep -E 'simulate'

echo
echo "== export cpu_top.f =="
/usr/bin/time -f 'export: %es %MKB' \
  "$BIN" --export "$STAGE/b.svg" "$HERE/tests/capstone/cpu_top.f" >/dev/null

echo
echo "== check cpu_top.f =="
/usr/bin/time -f 'check: %es %MKB' \
  "$BIN" --check "$HERE/tests/capstone/cpu_top.f" >/dev/null
