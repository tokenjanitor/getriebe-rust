#!/usr/bin/env bash
# Writes the diagrams of the example files into examples/README.md (LANG-003). Each diagram stands between two
# markers, the first naming the file under examples/:
#
#   <!-- diagram: intro/approval.getriebe -->
#   ...generated Mermaid block...
#   <!-- end diagram -->
#
# The script replaces what is between the markers with the output of `getriebec diagram <file>`. With --check it
# changes nothing and fails if a diagram is out of date or cannot be drawn; S2 runs it with --check (docs/ci.md).
# A line that starts like a marker but is not one is an error, so that a typo cannot hide a diagram from the check.
# Markers are recognised anywhere in the file, also inside fenced code blocks.
#
# Options:
#   --check       compare only; exit code 1 if examples/README.md would change
#   --root <dir>  work on <dir>/examples instead of the examples of this repository
#
# GETRIEBEC names the compiler binary to use; without it, the script builds getriebec with the pinned toolchain.
# Relative paths in --root and GETRIEBEC are taken from the directory the script is called in.
caller="$PWD"
source "$(dirname "$0")/lib.sh"

absolute() {
  case "$1" in
    /*) printf '%s\n' "$1" ;;
    *) printf '%s\n' "$caller/$1" ;;
  esac
}

check=false
root="$ROOT"
while [ $# -gt 0 ]; do
  case "$1" in
    --check) check=true ;;
    --root)
      [ $# -ge 2 ] || die "--root needs a directory"
      root="$(absolute "$2")"
      shift
      ;;
    *) die "unknown argument: $1 (usage: scripts/diagrams.sh [--check] [--root <dir>])" ;;
  esac
  shift
done

readme="$root/examples/README.md"
[ -f "$readme" ] || die "$readme not found"

if [ -z "${GETRIEBEC:-}" ]; then
  use_pinned_toolchain
  cargo build --quiet -p getriebe-compiler --bin getriebec
  GETRIEBEC="${CARGO_TARGET_DIR:-$ROOT/target}/debug/getriebec"
else
  GETRIEBEC="$(absolute "$GETRIEBEC")"
fi

BEGIN_PREFIX='<!-- diagram: '
END_MARKER='<!-- end diagram -->'

out="$(mktemp "${TMPDIR:-/tmp}/getriebe-diagrams.XXXXXX")"
trap 'rm -f "$out"' EXIT

failed=0
inside=false
number=0
start=0
while IFS= read -r line || [ -n "$line" ]; do
  number=$((number + 1))
  # Markers are matched without a carriage return and blanks at the end of the line.
  marker="${line%$'\r'}"
  while [ "${marker% }" != "$marker" ]; do marker="${marker% }"; done
  case "$marker" in
    "$END_MARKER")
      if $inside; then
        inside=false
      else
        echo "error: examples/README.md:$number: end marker outside a diagram" >&2
        failed=1
      fi
      printf '%s\n' "$line"
      continue
      ;;
    "<!-- diagram"*)
      if $inside; then
        echo "error: examples/README.md:$number: diagram marker inside the diagram of line $start" >&2
        failed=1
        continue
      fi
      file="${marker#"$BEGIN_PREFIX"}"
      file="${file%" -->"}"
      case "$marker" in
        "$BEGIN_PREFIX"*" -->") ;;
        *) file="" ;;
      esac
      case "$file" in
        "" | *" "*)
          echo "error: examples/README.md:$number: malformed marker, write \"$BEGIN_PREFIX<file> -->\"" >&2
          failed=1
          printf '%s\n' "$line"
          continue
          ;;
      esac
      printf '%s\n' "$line"
      inside=true
      start=$number
      echo '```mermaid'
      if ! "$GETRIEBEC" diagram "$root/examples/$file"; then
        echo "error: examples/README.md:$number: cannot draw $file" >&2
        failed=1
      fi
      echo '```'
      continue
      ;;
  esac
  $inside || printf '%s\n' "$line"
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
