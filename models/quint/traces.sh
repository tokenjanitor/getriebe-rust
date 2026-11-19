#!/usr/bin/env bash
# Traces of the protocol model for the model-based tests of the shell (crates/getriebe-shell/tests/model_based.rs).
#
#   ./traces.sh fixed          rewrite the fixed set in crates/getriebe-shell/tests/traces
#   ./traces.sh check          check that the fixed set is what `fixed` would write (it is when the model is unchanged)
#   ./traces.sh <dir> [seed]   write fresh traces into <dir> (a random seed unless given)
#
# Each set has three folders: `scenarios` (the scenarios of scenarios.qnt that the shell can run), `simulation`
# (runs of the simulator on `shell`, `cancel`, `cancelmsg` and `scope`) and `mutants` (one counterexample per supported invariant mutant that
# violates an invariant). Requirements: Node.js and `npm ci` in this directory, python3.
set -euo pipefail

cd "$(dirname "$0")"

QUINT=(npx --no-install quint)
FIXED=../../crates/getriebe-shell/tests/traces
# The fixed set: its seed and number of simulated runs, chosen so that it takes every kind of step the tests require.
FIXED_SEED=1
FIXED_SIM_TRACES=10
SIM_TRACES=${SIM_TRACES:-6}
SIM_STEPS=40

# The scenarios that the shell can run, by module of scenarios.qnt: none with messages between instances (not part of
# the shell yet) and none with two shell workers on one instance (the shell has one at a time, CONC-001):
# versionConflictTest has two. The scenarios of withdraw, messages from outside and the event-based gateway have one.
# Scope cancel scenarios also run on this single-worker driver.
SCENARIOS=(
  happyPathTest crashBeforeDispatchTest zombieWorkerTest crashBeforeHandOutTest duplicateReportTest
  retriesExhaustedTest lateLastAttemptTest heldBackThenCrashTest lastAttemptNotHeldBackTest
  storeErrorDurableTest storeErrorHaltsDispatchTest storeErrorHaltsFiringTest storeErrorLostTest
  timerTest timerNotBeforeDeadlineTest timerOnceTest
)
WORKFLOW_SCENARIOS=(
  timerWinsRaceTest withdrawWinsRaceTest withdrawBeforeDeadlineTest crashAfterWithdrawTest
  crashBeforeWithdrawRetryTest effectWithdrawnTest timerAfterWithdrawTest leasedBeforeWithdrawTest
  messageBufferedTest messageDuplicateTest messageBusyTest messageAfterCompletionTest completeWithMessageTest
  messageIdsDurableTest messageIdAcrossNamesTest messageAgainAfterCompletionTest
  gatewayMessageWinsTest gatewayTimerWinsTest
)
MESSAGE_SCENARIOS=(messageWakesTest)
CANCEL_SCENARIOS=(
  cancelRunningEffectTest cancelLastAttemptTest resultBeforeCancelTest resultWinsRaceTest
  cancelWinsTimerTest timerWinsCancelTest staleHandOutTest noHandOutAfterSeenTest
  crashAfterCancelTest crashBeforeCancelTest cancelWaitingCatchTest cancelKeepsMessagesTest
  messageAfterCancelTest cancelNothingTest goOnAfterCancelTest
)

fail() { echo "FAIL: $*" >&2; exit 1; }

check=false
case "${1:-}" in
  fixed) out=$FIXED; seed=$FIXED_SEED; SIM_TRACES=$FIXED_SIM_TRACES ;;
  check) out=$(mktemp -d); seed=$FIXED_SEED; SIM_TRACES=$FIXED_SIM_TRACES; check=true ;;
  "") fail "usage: $0 fixed | check | <dir> [seed]" ;;
  *) out=$1; seed=${2:-$RANDOM$RANDOM} ;;
esac
echo "traces into $out, seed $seed"
rm -rf "$out/scenarios" "$out/simulation" "$out/mutants"
mkdir -p "$out/scenarios" "$out/simulation" "$out/mutants"
raw=$(mktemp -d)
trap 'rm -rf "$raw"' EXIT

# Drops the empty state that ends a scenario whose last step must fail (`.fail()`), the stuttering at the end of a
# run (the action `quiescent` repeats a final state), the metadata of the tool (it carries the time of the run) and
# the whitespace. Adds to the metadata the constants of the module the trace comes from that the driver of the tests
# needs for its net (`constants`): the instances that may request effects, the budgets of effects, timers and
# catches, the places that firings may withdraw, the message names, and the attempts and the lease of an effect.
tidy() {
  python3 - "$1" "$2" <<'EOF'
import json, re, sys
src, dst = sys.argv[1], sys.argv[2]
t = json.load(open(src))
states = t["states"]
while states and not any(k != "#meta" for k in states[-1]):
    states.pop()
for s in states:
    s.pop("#meta", None)
while len(states) > 1 and states[-1] == states[-2]:
    states.pop()
module = t["vars"][0].split("::")[0]
blocks = {}
for f in ["checks.qnt", "scenarios.qnt", "mutants.qnt"]:
    for name, block in re.findall(r'module (\w+) \{\n  import protocol\((.*?)\)\.\* from', open(f).read(), re.S):
        assert name not in blocks, f"module {name} twice"
        blocks[name] = block
# One constant per line, `NAME = value,`: an integer or a set of strings.
consts = dict(re.findall(r'^ *(\w+) = (.*?),?$', blocks[module], re.M))
def number(k):
    assert re.fullmatch(r'\d+', consts[k]), f"{module}: {k} = {consts[k]}"
    return int(consts[k])
def names(k):
    assert re.fullmatch(r'Set\(("\w+"(, "\w+")*)?\)', consts[k]), f"{module}: {k} = {consts[k]}"
    return re.findall(r'"(\w+)"', consts[k])
constants = {k: number(k) for k in ["MAX_EFFECTS", "MAX_TIMERS", "MAX_CATCHES", "MAX_ATTEMPTS", "LEASE"]}
constants.update({k: names(k) for k in ["EFFECT_INSTANCES", "WITHDRAW_PLACES", "CANCEL_PLACES", "MESSAGE_NAMES"]})
t["#meta"] = {"format": "ITF", "source": t["#meta"].get("source", ""), "constants": constants}
json.dump(t, open(dst, "w"), separators=(",", ":"), sort_keys=True)
EOF
}

echo "== scenarios"
# Writes the traces of the scenarios of module $1, named in the remaining arguments.
scenarios() {
  local module=$1
  shift
  local match="^($(IFS='|'; echo "$*"))\$"
  "${QUINT[@]}" test scenarios.qnt --main="$module" --match="$match" --max-samples=1 --seed="$seed" \
    --out-itf="$raw/{test}.itf.json" >/dev/null || fail "scenarios of $module"
  for t in "$@"; do
    [[ -f "$raw/$t.itf.json" ]] || fail "no trace of $t"
    tidy "$raw/$t.itf.json" "$out/scenarios/$t.itf.json"
  done
}
scenarios scenarios "${SCENARIOS[@]}"
scenarios workflowScenarios "${WORKFLOW_SCENARIOS[@]}"
scenarios messageScenarios "${MESSAGE_SCENARIOS[@]}"
scenarios cancelScenarios "${CANCEL_SCENARIOS[@]}"
scenarios scopeScenarios cancelLeavesOutsideTimerTest
echo "$((${#SCENARIOS[@]} + ${#WORKFLOW_SCENARIOS[@]} + ${#MESSAGE_SCENARIOS[@]} + ${#CANCEL_SCENARIOS[@]} + 1)) scenarios"

echo "== simulation"
for config in shell cancel cancelmsg scope; do
  "${QUINT[@]}" run checks.qnt --main="$config" --invariant=Safety --max-steps="$SIM_STEPS" \
    --max-samples="$SIM_TRACES" --n-traces="$SIM_TRACES" --seed="$seed" \
    --out-itf="$raw/${config}_{seq}.itf.json" >/dev/null || fail "simulation of $config"
  for f in "$raw"/"${config}"_*.itf.json; do
    tidy "$f" "$out/simulation/$(basename "$f")"
  done
done
echo "$((4 * SIM_TRACES)) runs"

echo "== mutants"
# The mutants that have a module for `shell` (gen-mutants.py) and must violate an invariant run MUTANT_JOBS at a
# time, each writing its counterexample to a file of its own; they are read in the order of mutations.txt.
MUTANT_JOBS=${MUTANT_JOBS:-4}
trap 'kill $(jobs -p) 2>/dev/null; rm -rf "$raw"' EXIT
shell_mutants() {
  grep -v '^#' mutations.txt | grep -v '^[[:space:]]*$' \
    | while read -r name expected config; do
        if [[ "$expected" != terminal ]]; then
          if [[ "$name" == cancel_* ]]; then
            echo "$name $expected ${config}_$name"
          elif grep -q "^module shell_$name {" mutants.qnt; then
            echo "$name $expected shell_$name"
          fi
        fi
      done
}
while read -r name expected module; do
  while (( $(jobs -rp | wc -l) >= MUTANT_JOBS )); do sleep 0.2; done
  ("${QUINT[@]}" run mutants.qnt --main="$module" --invariant="$expected" --max-steps="$SIM_STEPS" \
      --max-samples=5000 --seed="$seed" --out-itf="$raw/mutant_$name.itf.json" >/dev/null 2>&1 \
    && touch "$raw/mutant_$name.none" || true) &
done < <(shell_mutants)
wait
n=0
while read -r name expected module; do
  if [[ -f "$raw/mutant_$name.none" ]]; then
    echo "skip $name (no violation of $expected found)"
    continue
  fi
  [[ -f "$raw/mutant_$name.itf.json" ]] || fail "no counterexample of $name"
  tidy "$raw/mutant_$name.itf.json" "$out/mutants/$name.itf.json"
  n=$((n + 1))
done < <(shell_mutants)
trap 'rm -rf "$raw"' EXIT
echo "$n counterexamples"

if $check; then
  diff -r -q "$out" "$FIXED" || fail "the fixed traces are stale; run ./traces.sh fixed"
  rm -rf "$out"
  echo "the fixed traces are current"
fi
