# Shared helpers for the gate scripts. Sourced, not executed.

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

GATE_STEPS=()

# step <name> <command...>: runs one check, stops the gate on failure, records the time.
step() {
  local name="$1" t0=$SECONDS
  shift
  echo "==> $name"
  "$@" || die "$name failed"
  GATE_STEPS+=("$(printf '%-12s %4ss' "$name" $((SECONDS - t0)))")
}

# The checks of S0; S1 runs them too. Slow tests are marked #[ignore] and run outside S0 and S1.
quick_checks() {
  step status scripts/check-status.sh
  step fmt cargo fmt --all --check
  step clippy cargo clippy --workspace --all-targets --quiet -- -D warnings
  step build cargo build --workspace --quiet
  step test cargo test --workspace --quiet
}

# report <gate> <budget in seconds>: prints the step times and warns if the gate is over its budget.
report() {
  local gate="$1" budget="$2" line
  echo "==> $gate passed"
  for line in "${GATE_STEPS[@]}"; do
    echo "    $line"
  done
  printf '    %-12s %4ss (budget %ss)\n' total "$SECONDS" "$budget"
  if [ "$SECONDS" -gt "$budget" ]; then
    echo "warning: $gate took ${SECONDS}s, over its budget of ${budget}s" >&2
  fi
}
