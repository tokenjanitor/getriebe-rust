#!/usr/bin/env bash
# Checks of the Quint protocol model.
#
#   ./check.sh quick     type check, scenarios, short simulation, mutants in the simulator
#   ./check.sh apalache  bounded model checking of all invariants with Apalache
#   ./check.sh tlc       exhaustive model checking with TLC: invariants, terminal states, EventuallyResolved
#   ./check.sh mutants   every mutant must violate its expected property under TLC
#   ./check.sh full      apalache, tlc and mutants
#
# Requirements: Node.js and `npm ci` in this directory, python3; for Apalache
# and TLC also Java 17 or later (JAVA_HOME or `java` on PATH), curl, unzip and
# shasum or sha256sum. Apalache is downloaded by Quint on first use,
# tla2tools.jar by this script (checksum below).
set -euo pipefail

cd "$(dirname "$0")"

QUINT=(npx --no-install quint)
TLA2TOOLS_VERSION=1.7.4
TLA2TOOLS_SHA256=936a262061c914694dfd669a543be24573c45d5aa0ff20a8b96b23d01e050e88
APALACHE_STEPS=${APALACHE_STEPS:-4}
APALACHE_CONFIGS=${APALACHE_CONFIGS:-"effects withdraw gateway"}
SIM_STEPS=${SIM_STEPS:-40}
SIM_SAMPLES=${SIM_SAMPLES:-2000}
# Mutants run in parallel in the simulator; each simulation is single-threaded.
SIM_JOBS=${SIM_JOBS:-4}
TLC_CONFIGS=${TLC_CONFIGS:-"effects messages mixed streams starts withdraw gateway timers cancel cancelmsg scope"}
# Liveness checking slows TLC down several times; by default only for the configurations where it stays affordable.
TLC_TEMPORAL_CONFIGS=${TLC_TEMPORAL_CONFIGS:-"effects streams starts withdraw gateway timers cancel cancelmsg scope"}

if [[ -n "${JAVA_HOME:-}" ]]; then
  export PATH="$JAVA_HOME/bin:$PATH"
fi

fail() { echo "FAIL: $*" >&2; exit 1; }

# MUTANT_FILTER (an extended regular expression on the line of mutations.txt) narrows a run to some mutants.
mutations() { grep -v '^#' mutations.txt | grep -v '^[[:space:]]*$' | grep -E "${MUTANT_FILTER:-.}"; }

quick() {
  echo "== mutants.qnt up to date"
  diff -q <(python3 gen-mutants.py --stdout) mutants.qnt >/dev/null \
    || fail "mutants.qnt is stale; run ./gen-mutants.py"
  echo "== type check"
  for f in protocol.qnt checks.qnt scenarios.qnt mutants.qnt; do
    "${QUINT[@]}" typecheck "$f" >/dev/null || fail "type check of $f"
  done
  echo "== scenarios"
  for m in scenarios workflowScenarios messageScenarios cancelScenarios instanceScenarios blockadeScenarios; do
    "${QUINT[@]}" test scenarios.qnt --main="$m" --max-samples=1 || fail "scenarios of $m"
  done
  echo "== simulation"
  for m in full effects messages mixed streams starts withdraw gateway timers cancel cancelmsg scope; do
    "${QUINT[@]}" run checks.qnt --main="$m" --invariant=Safety \
      --max-steps="$SIM_STEPS" --max-samples="$SIM_SAMPLES" >/dev/null || fail "simulation of $m"
    echo "ok $m"
  done
  echo "== mutants in the simulator"
  # A fixed seed keeps this deterministic; every mutant is found with it on its small configuration. The mutants run
  # $SIM_JOBS at a time, each writing its output to a file of its own; the results are read in the order of the file.
  local dir; dir=$(mktemp -d)
  trap 'kill $(jobs -p) 2>/dev/null; rm -rf "$dir"' EXIT
  while read -r name expected config; do
    [[ "$expected" == terminal ]] && continue
    while (( $(jobs -rp | wc -l) >= SIM_JOBS )); do sleep 0.2; done
    ("${QUINT[@]}" run mutants.qnt --main="${config}_$name" --invariant="$expected" \
        --max-steps="$SIM_STEPS" --max-samples=5000 --seed=1 > "$dir/$name" 2>&1 || true) &
  done < <(mutations)
  wait
  while read -r name expected config; do
    [[ "$expected" == terminal ]] && { echo "skip $name (terminal states need TLC)"; continue; }
    grep -q '^\[violation\]' "$dir/$name" \
      || { tail -20 "$dir/$name"; rm -rf "$dir"; fail "mutant $name was not detected by $expected"; }
    echo "ok $name violates $expected"
  done < <(mutations)
  rm -rf "$dir"
  trap - EXIT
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
    curl -fsSL -o "$jar.part" \
      "https://github.com/tlaplus/tlaplus/releases/download/v$TLA2TOOLS_VERSION/tla2tools.jar" \
      || fail "download of tla2tools.jar"
    mv "$jar.part" "$jar"
  fi
  local sum
  if command -v sha256sum >/dev/null; then sum=$(sha256sum "$jar"); else sum=$(shasum -a 256 "$jar"); fi
  [[ "${sum%% *}" == "$TLA2TOOLS_SHA256" ]] || { rm -f "$jar"; fail "checksum of $jar; removed it"; }
}

# The TLA+ produced by Quint uses the Apalache and Variants modules, which ship
# inside the Apalache jar that Quint downloads (the version Quint uses by default).
tla_library() {
  local version jar
  version=$("${QUINT[@]}" verify --help | sed -n 's/.*\[default: "\([0-9][0-9.]*\)"\].*/\1/p' | tail -1)
  jar="$HOME/.quint/apalache-dist-$version/apalache/lib/apalache.jar"
  [[ -n "$version" && -f "$jar" ]] || fail "Apalache $version not found; run './check.sh apalache' once"
  mkdir -p _tlc/lib
  (cd _tlc/lib && unzip -o -j -q "$jar" \
    'tla2sany/StandardModules/Apalache.tla' 'tla2sany/StandardModules/Variants.tla')
}

# compile <file> <module> <invariant> [temporal]: write _tlc/<module>.tla and its config. Quint compiles through
# the Apalache server, and under load a call can fail or end early with a module cut off at 64 KiB; the output is
# therefore checked for a complete module, and the call is repeated up to three times.
compile() {
  local file=$1 module=$2 invariant=$3 temporal=${4:-} attempt
  for attempt in 1 2 3; do
    if "${QUINT[@]}" compile --target=tlaplus --main="$module" --invariant="$invariant" \
        ${temporal:+--temporal="$temporal"} "$file" > "_tlc/$module.out" 2>/dev/null; then
      sed -n '/^-* MODULE /,/^=====/p' "_tlc/$module.out" > "_tlc/$module.tla"
      grep -q '^=====' "_tlc/$module.tla" && break
    fi
    echo "compilation of $module failed or ended early (attempt $attempt of 3)" >&2
    : > "_tlc/$module.tla"
  done
  rm -f "_tlc/$module.out"
  grep -q '^=====' "_tlc/$module.tla" || fail "compilation of $module"
  printf 'INIT q_init\nNEXT q_step\nINVARIANT q_inv\n' > "_tlc/$module.cfg"
  [[ -z "$temporal" ]] || printf 'PROPERTY q_temporalProps\n' >> "_tlc/$module.cfg"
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
    if [[ " $TLC_TEMPORAL_CONFIGS " == *" $m "* ]]; then
      echo "== tlc $m (invariants, terminal states, EventuallyResolved)"
      compile checks.qnt "$m" Safety EventuallyResolved
    else
      echo "== tlc $m (invariants, terminal states)"
      compile checks.qnt "$m" Safety
    fi
    out=$(run_tlc "$m")
    echo "$out" | grep -E 'states generated|depth of the complete' || true
    grep -q 'No error has been found' <<<"$out" || { echo "$out" | tail -40; fail "tlc on $m"; }
  done
}

# The module of one mutant, alone in a file of _tlc: `quint compile` serializes every module of its file, and the
# whole of mutants.qnt is too big for that. gen-mutants.py writes every module with its closing brace alone in a line.
mutant_file() {
  local module=$1
  awk -v m="module $module {" '$0 == m { p = 1 } p { print } p && $0 == "}" { exit }' mutants.qnt \
    | sed 's#"\./protocol"#"../protocol"#' > "_tlc/$module.qnt"
  [[ -s "_tlc/$module.qnt" ]] || { echo "FAIL: mutant $module not in mutants.qnt" >&2; return 1; }
  echo "_tlc/$module.qnt"
}

mutants() {
  tla2tools; tla_library
  [[ -n "$(mutations)" ]] || fail "no mutant matches MUTANT_FILTER=${MUTANT_FILTER:-}"
  while read -r name expected config; do
    local module="${config}_$name" file
    file=$(mutant_file "$module") || exit 1
    if [[ "$expected" == terminal ]]; then
      compile "$file" "$module" Safety
      out=$(run_tlc "$module")
      grep -q 'Error: Deadlock reached' <<<"$out" || { echo "$out" | tail -20; fail "mutant $name: no unresolved terminal state"; }
    else
      compile "$file" "$module" "$expected"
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
