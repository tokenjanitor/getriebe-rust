#!/usr/bin/env bash
# Lists the trusted shortcuts of the net core: places where Verus assumes instead of proving (ADR 0005). Each is
# printed with its location and the comment above it, which must say why it is needed. `--count` prints the number.
set -euo pipefail
cd "$(dirname "$0")/.."

SRC="${CORE_SRC:-crates/getriebe-core/src}"
# Attributes in both spellings (`#[verifier::x]`, `#[verifier(x)]`) and the proof functions that assume a fact.
PATTERN='#\[verifier(::|\()(external_body|external|external_fn_specification|external_type_specification)[])]|assume_specification|(^|[^A-Za-z0-9_])(assume|admit)[[:space:]]*\('

# file:line:text of every shortcut, ignoring what stands in a `//` comment.
matches() {
  find "$SRC" -name '*.rs' -print0 | sort -z | RE="$PATTERN" xargs -0 awk '
    { code = $0; sub(/\/\/.*/, "", code) }
    code ~ ENVIRON["RE"] { print FILENAME ":" FNR ":" $0 }'
}

case "${1:-}" in
  --count)
    matches | grep -c . || true
    ;;
  '')
    found="$(matches)"
    if [ -z "$found" ]; then
      echo "No trusted shortcuts in $SRC."
      exit 0
    fi
    echo "| place | shortcut | reason (comment above) |"
    echo "|---|---|---|"
    while IFS=: read -r file line text; do
      reason="$(awk -v n="$line" 'NR < n { if ($0 ~ /^[[:space:]]*\/\//) { sub(/^[[:space:]]*\/\/+ ?/, ""); c = (c == "" ? $0 : c " " $0) } else c = "" } NR == n { print c; exit }' "$file")"
      text="$(echo "$text" | sed 's/^[[:space:]]*//; s/|/\\|/g')"
      echo "| \`$file:$line\` | \`$text\` | ${reason:-**no comment**} |"
    done <<< "$found"
    ;;
  *)
    echo "usage: scripts/trusted.sh [--count]" >&2
    exit 1
    ;;
esac
