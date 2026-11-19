#!/usr/bin/env bash
# S3: the data for a checkpoint (budget 15 min, plus 5 min for a Verus probe and 10 min for a Rust probe). See
# docs/ci.md.
#
# Writes a report with the trusted shortcuts, the pinned tools against their latest releases, the licenses of the
# dependencies and the full benchmark compared with docs/benchmark.md. The report is the basis of a decision, which a
# person (or an agent) writes; S3 itself passes or fails only on whether it could collect the data.
#
# Options:
#   --verus <dir>        probe update: verify getriebe-core with the Verus release in <dir>, already installed
#   --toolchain <name>   probe update: build, lint and test with this Rust toolchain, already installed with rustup
#   --no-bench           leave out the benchmark (about five minutes)
#
# S3 downloads nothing and changes no pinned version; a probe runs in a target folder of its own.
source "$(dirname "$0")/lib.sh"

probe_verus=""
probe_toolchain=""
bench=true
while [ $# -gt 0 ]; do
  case "$1" in
    --verus)
      [ $# -ge 2 ] || die "--verus needs a folder"
      probe_verus="$2"
      shift
      ;;
    --toolchain)
      [ $# -ge 2 ] || die "--toolchain needs a toolchain name"
      probe_toolchain="$2"
      shift
      ;;
    --no-bench) bench=false ;;
    *) die "unknown argument: $1 (usage: scripts/s3.sh [--verus <dir>] [--toolchain <name>] [--no-bench])" ;;
  esac
  shift
done
[ -z "$probe_verus" ] || [ -x "$probe_verus/verus" ] || die "--verus: no verus in $probe_verus"

MAX_TRUSTED=5
PROBE_TARGET="$ROOT/target/s3-probe"

# Runs a helper of scripts/s3.py, puts its Markdown into the report and records the measurements it prints.
helper() {
  local title="$1" out="$RUN_TMP/$2.md" err="$RUN_TMP/$2.err" rc=0 tag name value limit kind
  shift 2
  python3 -I scripts/s3.py "$@" > "$out" 2> "$err" || rc=$?
  cat "$out"
  while read -r tag name value limit kind; do
    if [ "$tag" = metric ]; then metric "$name" "$value" "$limit" "$kind"; else echo "$tag $name $value $limit $kind" >&2; fi
  done < "$err"
  section "$title" "$out"
  return $rc
}

trusted() {
  local n
  scripts/trusted.sh > "$RUN_TMP/trusted.md" || return 1
  cat "$RUN_TMP/trusted.md"
  section "Trusted shortcuts in the net core" "$RUN_TMP/trusted.md"
  n="$(scripts/trusted.sh --count)" || return 1
  metric trusted-shortcuts "$n" "$MAX_TRUSTED"
}

upstream() {
  export APALACHE_VERSION Z3_VERSION
  APALACHE_VERSION="$(cd models/quint && npx --no-install quint verify --help 2>/dev/null |
    sed -n 's/.*\[default: "\([0-9][0-9.]*\)"\].*/\1/p' | tail -1)" || true
  Z3_VERSION="$(z3 --version 2>/dev/null | awk '{ print $3 }')" || true
  [ -n "$Z3_VERSION" ] || Z3_VERSION="$("${VERUS_DIR:-.}/z3" --version 2>/dev/null | awk '{ print $3 }')" || true
  helper "Tools: pinned and latest releases" upstream upstream
}

licenses() {
  local previous=""
  [ ! -f "$GETRIEBE_STATE/reports/latest-S3/deps.tsv" ] || previous="$GETRIEBE_STATE/reports/latest-S3/deps.tsv"
  DEPS_TSV="${RUN_DIR:-$RUN_TMP}/deps.tsv" helper "Dependencies and licenses" licenses licenses $previous
}

benchmark() {
  scripts/bench.sh > "$RUN_TMP/bench-full.md" || return 1
  cat "$RUN_TMP/bench-full.md"
  section "Benchmark (full run)" "$RUN_TMP/bench-full.md"
  helper "Benchmark against docs/benchmark.md" bench-compare bench-compare docs/benchmark.md "$RUN_TMP/bench-full.md"
}

# Verifies getriebe-core with another Verus release and the Rust toolchain it names, without touching the pins.
probe_verus() {
  local toolchain version
  version="$(sed -n 's/.*"version": *"\([^"]*\)".*/\1/p' "$probe_verus/version.json" | head -1)"
  toolchain="$(sed -n 's/.*"toolchain": *"\([^" ]*\).*/\1/p' "$probe_verus/version.json" | head -1)"
  echo "probe: Verus $version with Rust toolchain $toolchain (pinned: $(cat verus-version))"
  rustup which --toolchain "$toolchain" cargo >/dev/null 2>&1 ||
    { echo "toolchain $toolchain is not installed (rustup toolchain install $toolchain --component rustc-dev,rust-src,llvm-tools)"; return 1; }
  PATH="$probe_verus:$PATH" RUSTUP_TOOLCHAIN="$toolchain" CARGO_TARGET_DIR="$PROBE_TARGET-verus" \
    "$(dirname "$(rustup which --toolchain "$toolchain" cargo)")/cargo" verus verify -p getriebe-core
}

probe_toolchain() {
  local cargo
  cargo="$(rustup which --toolchain "$probe_toolchain" cargo)" || { echo "toolchain $probe_toolchain is not installed"; return 1; }
  echo "probe: Rust toolchain $probe_toolchain (pinned: $(sed -n 's/^channel *= *"\(.*\)"/\1/p' rust-toolchain.toml))"
  export CARGO_TARGET_DIR="$PROBE_TARGET-rust"
  "$cargo" clippy --workspace --all-targets --quiet -- -D warnings &&
    "$cargo" test --workspace --quiet
}

budget=900
[ -z "$probe_verus" ] || budget=$((budget + 300))
[ -z "$probe_toolchain" ] || budget=$((budget + 600))
begin_stage S3 "$budget" --report
step --budget 30 doctor scripts/doctor.sh s3
[ ${#FAILED[@]} -eq 0 ] || finish_stage
use_pinned_toolchain
use_pinned_verus
use_quint

step --budget 10 trusted trusted
step --budget 120 upstream upstream
step --budget 60 licenses licenses
if $bench; then
  step --budget 600 bench benchmark
fi
[ -z "$probe_verus" ] || step --budget 300 probe-verus probe_verus
[ -z "$probe_toolchain" ] || step --budget 600 probe-rust probe_toolchain
finish_stage
