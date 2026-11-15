#!/usr/bin/env bash
# Writes the diagrams of the example files into examples/README.md (LANG-003). Each diagram stands between two
# markers, the first naming the file under examples/:
#
#   <!-- diagram: intro/approval.statur -->
#   ...generated Mermaid block...
#   <!-- end diagram -->
#
# The script replaces what is between the markers with the output of `staturc diagram <file>`. With --check it
# changes nothing and fails if a diagram is out of date or cannot be drawn; S2 runs it so (docs/ci.md).
#
# Options:
#   --check       compare only; exit code 1 if examples/README.md would change
#   --root <dir>  work on <dir>/examples instead of the examples of this repository
#
# STATURC names the compiler binary to use; without it, the script builds staturc with the pinned toolchain.
source "$(dirname "$0")/lib.sh"

check=false
root="$ROOT"
while [ $# -gt 0 ]; do
  case "$1" in
    --check) check=true ;;
    --root)
      [ $# -ge 2 ] || die "--root needs a directory"
      root="$2"
      shift
      ;;
    *) die "unknown argument: $1 (usage: scripts/diagrams.sh [--check] [--root <dir>])" ;;
  esac
  shift
done

readme="$root/examples/README.md"
[ -f "$readme" ] || die "$readme not found"

if [ -z "${STATURC:-}" ]; then
  use_pinned_toolchain
  cargo build --quiet -p statur-compiler --bin staturc
  STATURC="${CARGO_TARGET_DIR:-$ROOT/target}/debug/staturc"
fi

BEGIN_PREFIX='<!-- diagram: '
END_MARKER='<!-- end diagram -->'

out="$(mktemp "${TMPDIR:-/tmp}/statur-diagrams.XXXXXX")"
trap 'rm -f "$out"' EXIT

failed=0
inside=false
number=0
start=0
while IFS= read -r line || [ -n "$line" ]; do
  number=$((number + 1))
  if $inside; then
    case "$line" in
      "$END_MARKER")
        inside=false
        printf '%s\n' "$line"
        ;;
      "$BEGIN_PREFIX"*)
        echo "error: examples/README.md:$number: diagram marker inside the diagram of line $start" >&2
        failed=1
        ;;
    esac
    continue
  fi
  printf '%s\n' "$line"
  case "$line" in
    "$BEGIN_PREFIX"*" -->")
      file="${line#"$BEGIN_PREFIX"}"
      file="${file%" -->"}"
      inside=true
      start=$number
      echo '```mermaid'
      if ! "$STATURC" diagram "$root/examples/$file"; then
        echo "error: examples/README.md:$number: cannot draw $file" >&2
        failed=1
      fi
      echo '```'
      ;;
  esac
done < "$readme" > "$out"
if $inside; then
  echo "error: examples/README.md:$start: the diagram has no end marker \"$END_MARKER\"" >&2
  failed=1
fi
[ "$failed" -eq 0 ] || exit 1

if cmp -s "$out" "$readme"; then
  echo "diagrams: examples/README.md is up to date"
elif $check; then
  echo "error: diagrams in examples/README.md are out of date; run scripts/diagrams.sh" >&2
  diff -u "$readme" "$out" | sed "s|$out|generated|; s|$readme|examples/README.md|" >&2 || true
  exit 1
else
  cp "$out" "$readme"
  echo "diagrams: examples/README.md updated"
fi
