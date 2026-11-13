#!/usr/bin/env bash
# S1: the merge gate (budget 5 min, of which 2 min for verification). A pull request merges into main only when S1
# passes on its head.
#
# Runs the checks of S0, then verifies statur-core if the branch touches anything verification depends on, compared
# with the merge base of $S1_BASE (default origin/main). `--verify` forces the verification.
source "$(dirname "$0")/lib.sh"

force_verify=false
for arg in "$@"; do
  case "$arg" in
    --verify) force_verify=true ;;
    *) die "unknown argument: $arg (usage: scripts/s1.sh [--verify])" ;;
  esac
done

# Paths whose change can change the verification result of statur-core.
VERIFY_PATHS='^(crates/statur-core/|\.cargo/|Cargo\.toml$|Cargo\.lock$|rust-toolchain\.toml$|verus-version$|scripts/(lib|s1|verify)\.sh$)'

# Prints why verification is needed, or nothing. Verification is needed when the merge base cannot be found.
verify_reason() {
  local base changed
  if $force_verify; then
    echo "forced with --verify"
    return
  fi
  if ! base="$(git merge-base HEAD "${S1_BASE:-origin/main}" 2>/dev/null)"; then
    echo "no merge base with ${S1_BASE:-origin/main}"
    return
  fi
  changed="$({ git diff --name-only "$base"; git ls-files --others --exclude-standard; } | grep -E "$VERIFY_PATHS" || true)"
  if [ -n "$changed" ]; then
    echo "changed: $(echo "$changed" | head -3 | tr '\n' ' ')"
  fi
}

use_pinned_toolchain
quick_checks
reason="$(verify_reason)"
if [ -n "$reason" ]; then
  echo "verification needed: $reason"
  use_pinned_verus
  t0=$SECONDS
  step verify cargo verus verify -p statur-core --quiet
  if [ $((SECONDS - t0)) -gt 120 ]; then
    echo "warning: verification took $((SECONDS - t0))s, over its budget of 120s" >&2
  fi
else
  echo "==> verify skipped: nothing that verification depends on has changed"
fi
report S1 300
