#!/usr/bin/env bash
# Checks that everything a stage needs is installed, and says how to fix what is missing. Installs nothing.
#
#   scripts/doctor.sh [s0|s1|s2|s3]   (default s1; each stage needs what the one before needs)
#
# Lines start with `ok`, `FAIL` (the stage cannot run) or `note` (it runs, but downloads or skips something).
set -euo pipefail
cd "$(dirname "$0")/.."

stage="${1:-s1}"
case "$stage" in s0 | s1 | s2 | s3) ;; *) echo "usage: scripts/doctor.sh [s0|s1|s2|s3]" >&2; exit 2 ;; esac
level="${stage#s}"

failures=0
ok() { printf 'ok    %s\n' "$*"; }
fail() { printf 'FAIL  %s\n' "$*"; failures=$((failures + 1)); }
note() { printf 'note  %s\n' "$*"; }
have() { command -v "$1" >/dev/null 2>&1; }

# --- S0: Rust ---
have git && ok "git" || fail "git is not on PATH"
want="$(sed -n 's/^channel *= *"\(.*\)"/\1/p' rust-toolchain.toml)"
components="$(sed -n 's/^components *= *\[\(.*\)\]/\1/p' rust-toolchain.toml | tr -d '" ' | tr ',' ' ')"
if ! have rustup; then
  fail "rustup is not on PATH (https://rustup.rs); the scripts take the pinned toolchain $want from it"
elif ! rustup which --toolchain "$want" cargo >/dev/null 2>&1; then
  fail "Rust toolchain $want is not installed; fix: rustup toolchain install $want"
else
  installed="$(rustup component list --installed --toolchain "$want" 2>/dev/null)"
  missing=""
  for c in $components; do
    grep -q "^$c\(-\|$\)" <<< "$installed" || missing="$missing $c"
  done
  if [ -n "$missing" ]; then
    fail "toolchain $want lacks:$missing; fix: rustup component add --toolchain $want$missing"
  else
    ok "Rust toolchain $want with $components"
  fi
fi

# --- S1: Verus and the protocol model ---
if [ "$level" -ge 1 ]; then
  verus_want="$(tr -d '[:space:]' < verus-version)"
  verus_bin="${VERUS_DIR:+$VERUS_DIR/}verus"
  if ! have "$verus_bin" || ! have "${VERUS_DIR:+$VERUS_DIR/}cargo-verus"; then
    fail "Verus $verus_want: verus and cargo-verus are not on PATH and VERUS_DIR is not set to the release folder" \
      "(https://github.com/verus-lang/verus/releases/tag/release/$verus_want)"
  else
    verus_have="$("$verus_bin" --version 2>/dev/null | sed -n 's/^ *Version: *//p')" || verus_have=""
    if [ "$verus_have" = "$verus_want" ]; then
      ok "Verus $verus_want"
    else
      fail "Verus $verus_want is required (verus-version), found ${verus_have:-none}"
    fi
  fi
  if have node && have npm; then
    node_major="$(node --version | sed 's/^v\([0-9]*\).*/\1/')"
    if [ "$node_major" -ge 18 ]; then ok "Node.js $(node --version)"; else fail "Node.js 18 or later is required, found $(node --version)"; fi
    if [ -d models/quint/node_modules ]; then
      ok "packages of models/quint installed"
    else
      note "packages of models/quint are not installed; S1 runs npm ci there when it checks the model"
    fi
  else
    fail "Node.js with npm is not on PATH (needed for the protocol model, models/quint/README.md)"
  fi
  have python3 && ok "python3" || fail "python3 is not on PATH (needed for the protocol model)"
fi

# --- S2: model checkers ---
if [ "$level" -ge 2 ]; then
  java_bin="${JAVA_HOME:+$JAVA_HOME/bin/}java"
  if java_version="$("$java_bin" -version 2>&1 | sed -n 's/.*version "\([0-9]*\).*/\1/p' | head -1)" && [ -n "$java_version" ]; then
    if [ "$java_version" -ge 17 ]; then ok "Java $java_version"; else fail "Java 17 or later is required, found $java_version"; fi
  else
    fail "Java 17 or later is not found (set JAVA_HOME or put java on PATH)"
  fi
  for tool in curl unzip; do
    have "$tool" && ok "$tool" || fail "$tool is not on PATH"
  done
  have sha256sum || have shasum && ok "sha256sum or shasum" || fail "neither sha256sum nor shasum is on PATH"
  free_gb="$(df -Pk models/quint | awk 'NR == 2 { print int($4 / 1048576) }')"
  if [ "$free_gb" -ge 20 ]; then
    ok "$free_gb GB free for the states of TLC"
  else
    fail "only $free_gb GB free under models/quint; TLC needs about 20 GB for its states"
  fi
  if ls "$HOME"/.quint/apalache-dist-*/apalache/lib/apalache.jar >/dev/null 2>&1; then
    ok "Apalache (downloaded by Quint)"
  else
    note "Apalache is not downloaded yet; Quint downloads it on the first model check"
  fi
  [ -f models/quint/.tools/tla2tools.jar ] && ok "tla2tools.jar" ||
    note "tla2tools.jar is not downloaded yet; models/quint/check.sh downloads it and checks its checksum"
fi

# --- S3: checkpoint data ---
if [ "$level" -ge 3 ]; then
  have curl && ok "curl" || fail "curl is not on PATH (S3 asks the GitHub API about the tools)"
  if [ -n "${GITHUB_TOKEN:-}" ]; then
    ok "GITHUB_TOKEN is set"
  else
    note "GITHUB_TOKEN is not set; S3 uses the GitHub API without it (60 requests per hour)"
  fi
fi

if [ "$failures" -gt 0 ]; then
  echo "$failures problem(s): $stage cannot run"
  exit 1
fi
echo "$stage can run"
