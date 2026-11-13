#!/usr/bin/env bash
# Checks of the Quint protocol model.
#
#   ./check.sh quick     type check, scenarios, short simulation, mutants in the simulator
#   ./check.sh apalache  bounded model checking of all invariants with Apalache
#   ./check.sh tlc       exhaustive model checking with TLC, including terminal states
#   ./check.sh mutants   every mutant must violate its expected property under TLC
#   ./check.sh full      apalache, tlc and mutants
#
# Requirements: Node.js and `npm ci` in this directory; Java 17 or later for
# Apalache and TLC (JAVA_HOME or `java` on PATH). Apalache is downloaded by
# Quint on first use, tla2tools.jar by this script (checksum below).
set -euo pipefail

cd "$(dirname "$0")"

QUINT=(npx --no-install quint)
TLA2TOOLS_VERSION=1.7.4
TLA2TOOLS_SHA256=936a262061c914694dfd669a543be24573c45d5aa0ff20a8b96b23d01e050e88
APALACHE_STEPS=${APALACHE_STEPS:-4}
APALACHE_CONFIGS=${APALACHE_CONFIGS:-"effects full"}
SIM_STEPS=${SIM_STEPS:-40}
SIM_SAMPLES=${SIM_SAMPLES:-2000}
TLC_CONFIGS=${TLC_CONFIGS:-"effects messages"}

if [[ -n "${JAVA_HOME:-}" ]]; then
  export PATH="$JAVA_HOME/bin:$PATH"
fi

fail() { echo "FAIL: $*" >&2; exit 1; }

mutations() { grep -v '^#' mutations.txt | grep -v '^[[:space:]]*$'; }

quick() {
  echo "== type check"
  for f in protocol.qnt checks.qnt scenarios.qnt mutants.qnt; do
    "${QUINT[@]}" typecheck "$f" >/dev/null || fail "type check of $f"
  done
  echo "== scenarios"
  "${QUINT[@]}" test scenarios.qnt --main=scenarios --max-samples=1 || fail "scenarios"
  echo "== simulation"
  for m in full effects messages; do
    "${QUINT[@]}" run checks.qnt --main="$m" --invariant=Safety \
      --max-steps="$SIM_STEPS" --max-samples="$SIM_SAMPLES" >/dev/null || fail "simulation of $m"
    echo "ok $m"
  done
  echo "== mutants in the simulator"
  # A fixed seed keeps this deterministic; every mutant is found with it on its small configuration.
  while read -r name expected config; do
    [[ "$expected" == terminal ]] && { echo "skip $name (terminal states need TLC)"; continue; }
    out=$("${QUINT[@]}" run mutants.qnt --main="${config}_$name" --invariant="$expected" \
        --max-steps="$SIM_STEPS" --max-samples=5000 --seed=1 2>&1 || true)
    grep -q '^\[violation\]' <<<"$out" || { echo "$out" | tail -20; fail "mutant $name was not detected by $expected"; }
    echo "ok $name violates $expected"
  done < <(mutations)
}

apalache() {
  echo "== apalache, $APALACHE_STEPS steps"
  for m in $APALACHE_CONFIGS; do
    "${QUINT[@]}" verify checks.qnt --main="$m" --invariant=Safety --max-steps="$APALACHE_STEPS" \
      >/dev/null || fail "apalache on $m"
    echo "ok $m"
  done
}

tla2tools() {
  mkdir -p .tools
  local jar=.tools/tla2tools.jar
  if [[ ! -f "$jar" ]]; then
    curl -sSL -o "$jar" \
      "https://github.com/tlaplus/tlaplus/releases/download/v$TLA2TOOLS_VERSION/tla2tools.jar"
  fi
  echo "$TLA2TOOLS_SHA256  $jar" | shasum -a 256 -c - >/dev/null || fail "checksum of $jar"
}

# The TLA+ produced by Quint uses the Apalache and Variants modules, which ship
# inside the Apalache jar that Quint downloads.
tla_library() {
  local jar
  jar=$(ls -d "$HOME"/.quint/apalache-dist-*/apalache/lib/apalache.jar 2>/dev/null | tail -1)
  [[ -n "$jar" ]] || fail "no Apalache found; run './check.sh apalache' or 'npx quint verify' once"
  mkdir -p _tlc/lib
  (cd _tlc/lib && unzip -o -j -q "$jar" \
    'tla2sany/StandardModules/Apalache.tla' 'tla2sany/StandardModules/Variants.tla')
}

# compile <file> <module> <invariant>: write _tlc/<module>.tla and its config.
compile() {
  local file=$1 module=$2 invariant=$3
  "${QUINT[@]}" compile --target=tlaplus --main="$module" --invariant="$invariant" "$file" 2>/dev/null \
    | sed -n '/^-* MODULE /,/^=====/p' > "_tlc/$module.tla"
  [[ -s "_tlc/$module.tla" ]] || fail "compilation of $module"
  printf 'INIT q_init\nNEXT q_step\nINVARIANT q_inv\n' > "_tlc/$module.cfg"
}

# run_tlc <module> [extra TLC flags]: print the TLC output.
run_tlc() {
  local module=$1; shift
  (cd _tlc && java -XX:+UseParallelGC -DTLA-Library="$PWD/lib" -cp ../.tools/tla2tools.jar \
    tlc2.TLC -workers auto -cleanup -config "$module.cfg" "$@" "$module.tla" 2>&1) || true
}

tlc() {
  tla2tools; tla_library
  for m in $TLC_CONFIGS; do
    echo "== tlc $m (invariants and terminal states)"
    compile checks.qnt "$m" Safety
    out=$(run_tlc "$m")
    echo "$out" | grep -E 'states generated|depth of the complete' || true
    grep -q 'No error has been found' <<<"$out" || { echo "$out" | tail -40; fail "tlc on $m"; }
  done
}

mutants() {
  tla2tools; tla_library
  while read -r name expected config; do
    local module="${config}_$name"
    if [[ "$expected" == terminal ]]; then
      compile mutants.qnt "$module" Safety
      out=$(run_tlc "$module")
      grep -q 'Error: Deadlock reached' <<<"$out" || { echo "$out" | tail -20; fail "mutant $name: no unresolved terminal state"; }
    else
      compile mutants.qnt "$module" "$expected"
      out=$(run_tlc "$module" -deadlock)
      grep -q 'Error: Invariant q_inv is violated' <<<"$out" || { echo "$out" | tail -20; fail "mutant $name: $expected holds"; }
    fi
    echo "ok $name violates $expected ($(echo "$out" | grep -cE '^State [0-9]+:') states in the counterexample)"
  done < <(mutations)
}

case "${1:-quick}" in
  quick) quick ;;
  apalache) apalache ;;
  tlc) tlc ;;
  mutants) mutants ;;
  full) apalache; tlc; mutants ;;
  *) fail "unknown mode $1" ;;
esac
