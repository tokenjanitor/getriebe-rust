#!/usr/bin/env bash
# S2: the nightly stage (budget 1 h), or with --weekly the weekly one (budget 3 h). See docs/ci.md.
#
# Checks the checkout it runs in and blocks nothing. A failed step does not stop the stage; every step is run, the
# report shows what failed, and the exit code is 1 if anything did. Scheduling and the reaction to a failure are up
# to whoever runs it.
#
# Options:
#   --weekly     check the protocol model exhaustively with TLC on all configurations (models/quint/check.sh full)
#   --seeds <n>  number of verification runs with other solver seeds (default 5)
source "$(dirname "$0")/lib.sh"

weekly=false
seeds=5
while [ $# -gt 0 ]; do
  case "$1" in
    --weekly) weekly=true ;;
    --seeds)
      [ $# -ge 2 ] || die "--seeds needs a number"
      seeds="$2"
      shift
      ;;
    *) die "unknown argument: $1 (usage: scripts/s2.sh [--weekly] [--seeds <n>])" ;;
  esac
  shift
done
case "$seeds" in '' | *[!0-9]*) die "--seeds needs a number" ;; esac

# Thresholds of the exit criteria of the proof tool (ADR 0005).
MAX_TRUSTED=5
MAX_VERIFY_SECONDS=60

# Verification in a target folder of its own, so that the cache of the developer's builds is not used or touched.
VERIFY_TARGET="$ROOT/target/s2-verify"

# Verifies getriebe-core and vstd from nothing, as after a fresh clone.
verify_fresh() {
  cargo clean --quiet --target-dir "$VERIFY_TARGET" &&
    CARGO_TARGET_DIR="$VERIFY_TARGET" cargo verus verify -p getriebe-core
}

# Verifies getriebe-core again with other solver seeds. Verus caches results regardless of its arguments, so each run
# first removes the results of getriebe-core. A run that fails, where the default seed passed, is an unstable proof.
verify_seeds() {
  local s t0 secs slowest=0 failed=0
  for s in $(seq 1 "$seeds"); do
    cargo clean --quiet --target-dir "$VERIFY_TARGET" -p getriebe-core || return 1
    t0=$SECONDS
    if CARGO_TARGET_DIR="$VERIFY_TARGET" cargo verus verify -p getriebe-core -- --smt-option smt.random_seed="$s"; then
      echo "seed $s: verified in $((SECONDS - t0)) s"
    else
      echo "seed $s: FAILED"
      failed=$((failed + 1))
    fi
    secs=$((SECONDS - t0))
    [ "$secs" -le "$slowest" ] || slowest=$secs
  done
  metric verify-seconds "$slowest" "$MAX_VERIFY_SECONDS"
  metric unstable-seeds "$failed" 0
  [ "$failed" -eq 0 ]
}

# Counts the trusted shortcuts of the net core: code that Verus assumes instead of proving.
count_trusted() {
  local n
  n="$(scripts/trusted.sh --count)" || return 1
  metric trusted-shortcuts "$n" "$MAX_TRUSTED"
}

quint() {
  (cd models/quint && "$@")
}

# Checks that the fixed traces of the model-based tests (crates/getriebe-shell/tests/traces, run in S0) are current with
# the model, then replays fresh traces against the shell: the scenarios, simulated runs with a random seed and
# counterexamples of the mutants (models/quint/traces.sh, which prints the seed).
fresh_traces() {
  local dir="$RUN_TMP/traces"
  quint ./traces.sh check || return 1
  SIM_TRACES=40 quint ./traces.sh "$dir" || return 1
  GETRIEBE_TRACES="$dir" cargo test --quiet -p getriebe-shell --test model_based
}

if $weekly; then
  begin_stage S2-weekly 10800 --report
else
  begin_stage S2 3600 --report
fi
step --budget 30 doctor scripts/doctor.sh s2
[ ${#FAILED[@]} -eq 0 ] || finish_stage
use_pinned_toolchain
use_pinned_verus
use_quint

quick_checks
step --budget 120 verify-fresh verify_fresh
if [[ " ${FAILED[*]-} " == *" verify-fresh "* ]]; then
  echo "==> verify-seeds skipped: the verification fails with the default seed already"
else
  step --budget 300 verify-seeds verify_seeds
fi
step --budget 10 trusted count_trusted
step --budget 30 diagrams scripts/diagrams.sh --check
step --budget 600 slow-tests cargo test --workspace --release --quiet -- --ignored
step --budget 120 quint-quick quint ./check.sh quick
step --budget 180 model-based-fresh fresh_traces
step --budget 600 quint-apalache quint ./check.sh apalache
if $weekly; then
  step --budget 7200 quint-tlc quint ./check.sh tlc
else
  step --budget 1800 quint-tlc quint env TLC_CONFIGS=effects ./check.sh tlc
fi
step --budget 1500 quint-mutants quint ./check.sh mutants
step --budget 120 bench scripts/bench.sh --quick
if [ -n "$RUN_DIR" ] && grep -E '^(#|-|\||$)' "$RUN_DIR/bench.log" > "$RUN_TMP/bench.md"; then
  section "Benchmark (quick run, for the trend only)" "$RUN_TMP/bench.md"
fi
finish_stage
