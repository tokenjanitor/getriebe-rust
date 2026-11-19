# Shared helpers for the stage scripts (docs/ci.md). Sourced, not executed.

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

die() {
  echo "error: $*" >&2
  exit 1
}

# Puts the toolchain pinned in rust-toolchain.toml first on PATH. A cargo that is not a rustup proxy (for example
# one from a system package manager) ignores rust-toolchain.toml, so we resolve the pinned binaries through rustup.
use_pinned_toolchain() {
  local want cargo_path
  want="$(sed -n 's/^channel *= *"\(.*\)"/\1/p' rust-toolchain.toml)"
  if command -v rustup >/dev/null 2>&1; then
    cargo_path="$(rustup which cargo)" || die "rustup cannot find cargo for toolchain $want (run: rustup toolchain install $want)"
    PATH="$(dirname "$cargo_path"):$PATH"
    export PATH
  fi
  cargo --version | grep -q "^cargo $want " || die "cargo $want is required (rust-toolchain.toml), found: $(cargo --version)"
}

# Prints the machine, the toolchain and the commit as a Markdown list, for the reports of the benchmarks.
print_machine() {
  echo "## Machine"
  echo
  case "$(uname -s)" in
    Darwin)
      echo "- $(sysctl -n machdep.cpu.brand_string), $(sysctl -n hw.ncpu) cores, $(($(sysctl -n hw.memsize) / 1073741824)) GiB"
      echo "- macOS $(sw_vers -productVersion) ($(sw_vers -buildVersion)), $(uname -m)"
      ;;
    Linux)
      local cpu
      cpu="$(sed -n 's/^model name[[:space:]]*: //p' /proc/cpuinfo | head -1)"
      echo "- ${cpu:-$(uname -m) CPU}, $(nproc) cores, $(awk '/^MemTotal:/ { print int($2 / 1048576 + 0.5) }' /proc/meminfo) GiB"
      echo "- $(uname -sr), $(uname -m)"
      ;;
    *)
      echo "- $(uname -srm)"
      ;;
  esac
  echo "- $(rustc --version)"
  echo "- commit $(git rev-parse --short HEAD)$([ -z "$(git status --porcelain)" ] || echo ' (with local changes)')"
  echo
}

# Puts Verus on PATH (from $VERUS_DIR if set) and checks that its version matches verus-version.
use_pinned_verus() {
  local want have
  if [ -n "${VERUS_DIR:-}" ]; then
    PATH="$VERUS_DIR:$PATH"
    export PATH
  fi
  want="$(tr -d '[:space:]' < verus-version)"
  command -v verus >/dev/null 2>&1 && command -v cargo-verus >/dev/null 2>&1 ||
    die "verus and cargo-verus $want must be on PATH, or VERUS_DIR must point to the Verus release folder"
  have="$(verus --version 2>/dev/null | sed -n 's/^ *Version: *//p')" || have=""
  [ "$have" = "$want" ] || die "Verus $want is required (verus-version), found: ${have:-none (does verus --version run?)}"
}

# Installs the Node packages of the protocol model, pinned in models/quint/package-lock.json, when they are missing
# or older than the lock file.
use_quint() {
  local dir=models/quint
  command -v npm >/dev/null 2>&1 || die "Node.js with npm is required for the protocol model (models/quint/README.md)"
  if [ ! -d "$dir/node_modules" ] || [ "$dir/package-lock.json" -nt "$dir/node_modules" ]; then
    echo "==> npm ci in $dir"
    (cd "$dir" && npm ci --prefer-offline --no-audit --no-fund --loglevel=error) || die "npm ci in $dir failed"
    touch "$dir/node_modules"
  fi
}

# --- Runs and their records -----------------------------------------------------------------------------------------
#
# Every stage records its steps and measurements in $GETRIEBE_STATE/history.tsv, one line each, so that budgets can be
# followed over time. S2 and S3 also write a report folder per run, with report.md and one log per step, and point
# $GETRIEBE_STATE/reports/latest-<stage> at it. GETRIEBE_STATE=none records nothing.

GETRIEBE_STATE="${GETRIEBE_STATE:-${XDG_STATE_HOME:-$HOME/.local/state}/getriebe}"
STAGE=""
STAGE_BUDGET=0
RUN_ID=""
RUN_DIR=""
RUN_TMP=""
STARTED=""
COMMIT=""
KEEP_GOING=false
GATE_STEPS=() # name<TAB>result<TAB>seconds<TAB>budget
FAILED=()

# begin_stage <stage> <budget in seconds> [--report]: starts the record of a run. With --report the run gets a report
# folder, and a failed step no longer stops the stage: the stage goes on and fails at the end.
begin_stage() {
  STAGE="$1"
  STAGE_BUDGET="$2"
  STARTED="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
  RUN_ID="$STAGE-$(date +%Y%m%d-%H%M%S)"
  COMMIT="$(git rev-parse --short HEAD 2>/dev/null || echo unknown)"
  [ -z "$(git status --porcelain 2>/dev/null)" ] || COMMIT="$COMMIT+"
  RUN_TMP="$(mktemp -d "${TMPDIR:-/tmp}/getriebe-$STAGE.XXXXXX")"
  trap 'rm -rf "$RUN_TMP"' EXIT
  : > "$RUN_TMP/metrics"
  if [ "${3:-}" = --report ]; then
    KEEP_GOING=true
    if [ "$GETRIEBE_STATE" != none ]; then
      RUN_DIR="$GETRIEBE_STATE/reports/$RUN_ID"
      mkdir -p "$RUN_DIR"
      echo "==> $STAGE: report in $RUN_DIR"
    fi
  fi
}

# step [--budget <seconds>] <name> <command...>: runs one check and records its result and time. A failed step stops
# the stage, unless the stage has a report (then it goes on). With a report folder the output also goes to
# <name>.log there and the command runs in a subshell, so it reports measurements with `metric`, not with variables.
# The command runs where `set -e` does not apply: a shell function given as a step must check its own commands.
step() {
  local budget=0 name rc=0 t0 secs result
  if [ "$1" = --budget ]; then
    budget="$2"
    shift 2
  fi
  name="$1"
  shift
  echo "==> $name"
  t0=$SECONDS
  if [ -n "$RUN_DIR" ]; then
    set +e
    "$@" 2>&1 | tee "$RUN_DIR/$name.log"
    rc=${PIPESTATUS[0]}
    set -e
  else
    "$@" || rc=$?
  fi
  secs=$((SECONDS - t0))
  result=ok
  [ "$rc" -eq 0 ] || result=fail
  GATE_STEPS+=("$(printf '%s\t%s\t%s\t%s' "$name" "$result" "$secs" "$budget")")
  if [ "$budget" -gt 0 ] && [ "$secs" -gt "$budget" ]; then
    echo "warning: $name took ${secs}s, over its budget of ${budget}s" >&2
  fi
  if [ "$result" = fail ]; then
    FAILED+=("$name")
    echo "error: $name failed (exit code $rc)" >&2
    $KEEP_GOING || finish_stage
  fi
  return 0
}

# metric <name> <value> <limit> [max|min]: records a measurement. A value above a max limit, or below a min limit, is
# a finding that the report shows; it does not fail the stage.
metric() {
  local name="$1" value="$2" limit="$3" kind="${4:-max}" result=ok
  if [ "$kind" = max ]; then
    awk -v v="$value" -v l="$limit" 'BEGIN { exit !(v > l) }' && result=over
  else
    awk -v v="$value" -v l="$limit" 'BEGIN { exit !(v < l) }' && result=under
  fi
  printf '%s\t%s\t%s %s\t%s\n' "$name" "$value" "$kind" "$limit" "$result" >> "$RUN_TMP/metrics"
  printf '    %s = %s (%s %s)%s\n' "$name" "$value" "$kind" "$limit" "$([ $result = ok ] || echo ", $result")"
}

# section <title> <file>: adds a Markdown section to the report, the file's content as it is.
section() {
  [ -n "$RUN_DIR" ] || return 0
  { echo "## $1"; echo; cat "$2"; echo; } >> "$RUN_DIR/sections.md"
}

# finish_stage: prints the summary, records the run and ends the script, with exit code 1 if a step failed.
finish_stage() {
  local total=$SECONDS result=passed line name res secs budget
  [ ${#FAILED[@]} -eq 0 ] || result=failed
  echo "==> $STAGE $result"
  for line in ${GATE_STEPS[@]+"${GATE_STEPS[@]}"}; do
    IFS=$'\t' read -r name res secs budget <<< "$line"
    printf '    %-16s %4ss%s\n' "$name" "$secs" "$([ "$res" = ok ] || echo "  FAILED")"
  done
  printf '    %-16s %4ss (budget %ss)\n' total "$total" "$STAGE_BUDGET"
  if [ "$total" -gt "$STAGE_BUDGET" ]; then
    echo "warning: $STAGE took ${total}s, over its budget of ${STAGE_BUDGET}s" >&2
  fi
  if [ "$GETRIEBE_STATE" != none ]; then
    record_history "$total" "$result"
    [ -z "$RUN_DIR" ] || write_report "$total" "$result"
  fi
  [ "$result" = passed ] || exit 1
  exit 0
}

record_history() {
  local file="$GETRIEBE_STATE/history.tsv" line name res secs budget value limit
  mkdir -p "$GETRIEBE_STATE"
  [ -s "$file" ] || printf 'started\tstage\trun\tcommit\tkind\tname\tvalue\tlimit\tresult\n' > "$file"
  {
    for line in ${GATE_STEPS[@]+"${GATE_STEPS[@]}"}; do
      IFS=$'\t' read -r name res secs budget <<< "$line"
      printf '%s\t%s\t%s\t%s\tstep\t%s\t%s\t%s\t%s\n' "$STARTED" "$STAGE" "$RUN_ID" "$COMMIT" "$name" "$secs" "$budget" "$res"
    done
    while IFS=$'\t' read -r name value limit res; do
      printf '%s\t%s\t%s\t%s\tmetric\t%s\t%s\t%s\t%s\n' "$STARTED" "$STAGE" "$RUN_ID" "$COMMIT" "$name" "$value" "$limit" "$res"
    done < "$RUN_TMP/metrics"
    printf '%s\t%s\t%s\t%s\ttotal\t%s\t%s\t%s\t%s\n' "$STARTED" "$STAGE" "$RUN_ID" "$COMMIT" "$STAGE" "$1" "$STAGE_BUDGET" "$2"
  } >> "$file"
}

write_report() {
  local total="$1" result="$2" file="$RUN_DIR/report.md" line name res secs budget value limit f
  {
    echo "# $STAGE $result"
    echo
    echo "- run \`$RUN_ID\`, started $STARTED, on $(hostname -s) ($(uname -sm))"
    echo "- commit \`$COMMIT\`$(case "$COMMIT" in (*+) echo " (with local changes)" ;; esac)"
    echo "- took $(fmt_secs "$total") of a budget of $(fmt_secs "$STAGE_BUDGET")"
    echo
    echo "## Steps"
    echo
    echo "| step | result | time | budget |"
    echo "|---|---|---|---|"
    for line in ${GATE_STEPS[@]+"${GATE_STEPS[@]}"}; do
      IFS=$'\t' read -r name res secs budget <<< "$line"
      echo "| $name | $res | $(fmt_secs "$secs") | $(if [ "$budget" -gt 0 ]; then fmt_secs "$budget"; else echo -; fi) |"
    done
    if [ -s "$RUN_TMP/metrics" ]; then
      echo
      echo "## Measurements"
      echo
      echo "| measurement | value | limit | result |"
      echo "|---|---|---|---|"
      while IFS=$'\t' read -r name value limit res; do
        echo "| $name | $value | $limit | $res |"
      done < "$RUN_TMP/metrics"
    fi
    for f in ${FAILED[@]+"${FAILED[@]}"}; do
      echo
      echo "## Failed: $f"
      echo
      echo "Last lines of \`$f.log\`:"
      echo
      echo '```text'
      tail -40 "$RUN_DIR/$f.log" 2>/dev/null || true
      echo '```'
    done
    if [ -f "$RUN_DIR/sections.md" ]; then
      echo
      cat "$RUN_DIR/sections.md"
    fi
  } > "$file"
  ln -sfn "$RUN_ID" "$GETRIEBE_STATE/reports/latest-$STAGE"
  echo "==> report: $file"
}

fmt_secs() {
  if [ "$1" -lt 120 ]; then echo "$1 s"; else echo "$((($1 + 30) / 60)) min"; fi
}

# The checks of S0; S1 and S2 run them too. Slow tests are marked #[ignore] and run in S2.
quick_checks() {
  step status scripts/check-status.sh
  step fmt cargo fmt --all --check
  step clippy cargo clippy --workspace --all-targets --quiet -- -D warnings
  step build cargo build --workspace --quiet
  step test cargo test --workspace --quiet
}
