#!/usr/bin/env bash
# S1: the merge gate (budget 5 min). A pull request merges into main only when S1 passes on its head. See docs/ci.md.
#
# Runs the checks of S0, then two checks behind path filters, each only if the branch touches something it depends
# on, compared with the merge base of $S1_BASE (default origin/main):
#
#   verify  Verus verification of getriebe-core (budget 2 min); --verify forces it
#   quint   models/quint/check.sh quick (budget 2 min); --quint forces it
#
# --all forces both. A check runs as well when the merge base cannot be found.
source "$(dirname "$0")/lib.sh"

force_verify=false
force_quint=false
for arg in "$@"; do
  case "$arg" in
    --verify) force_verify=true ;;
    --quint) force_quint=true ;;
    --all) force_verify=true force_quint=true ;;
    *) die "unknown argument: $arg (usage: scripts/s1.sh [--verify] [--quint] [--all])" ;;
  esac
done

# Paths whose change can change the verification result of getriebe-core.
VERIFY_PATHS='^(crates/getriebe-core/|\.cargo/|Cargo\.toml$|Cargo\.lock$|rust-toolchain\.toml$|verus-version$|scripts/(lib|s1|verify)\.sh$)'
# Paths whose change can change the result of the quick checks of the protocol model. The model reads no Rust code.
QUINT_PATHS='^(models/quint/|scripts/(lib|s1)\.sh$)'

# reason <forced> <paths>: prints why a check is needed, or nothing.
reason() {
  local base changed
  if $1; then
    echo "forced"
    return
  fi
  if ! base="$(git merge-base HEAD "${S1_BASE:-origin/main}" 2>/dev/null)"; then
    echo "no merge base with ${S1_BASE:-origin/main}"
    return
  fi
  changed="$({ git diff --name-only --no-renames "$base"; git ls-files --others --exclude-standard; } | grep -E "$2" || true)"
  if [ -n "$changed" ]; then
    echo "changed: $(echo "$changed" | head -3 | tr '\n' ' ')"
  fi
}

begin_stage S1 300
use_pinned_toolchain
quick_checks

why="$(reason $force_verify "$VERIFY_PATHS")"
if [ -n "$why" ]; then
  echo "verification needed: $why"
  use_pinned_verus
  step --budget 120 verify cargo verus verify -p getriebe-core --quiet
else
  echo "==> verify skipped: nothing that verification depends on has changed"
fi

why="$(reason $force_quint "$QUINT_PATHS")"
if [ -n "$why" ]; then
  echo "protocol model check needed: $why"
  use_quint
  step --budget 120 quint models/quint/check.sh quick
else
  echo "==> quint skipped: the protocol model has not changed"
fi

finish_stage
