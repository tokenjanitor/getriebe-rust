#!/usr/bin/env bash
# Checks the requirement status table docs/spec/status.md against the specification:
#
# - every id defined in docs/spec/*.md (a line starting with `- **AREA-NNN**`) is defined once and listed once, with
#   the file that defines it;
# - every listed id is defined, and its status is one of proven, checked, tested, assumed, open;
# - a row with status proven, checked or tested names its evidence, and every evidence path exists (evidence is a
#   comma-separated list of repository paths, each optionally followed by `::item`);
# - every mention of an id elsewhere (proofs, tests, models, docs, examples) refers to a defined id. Only ids whose
#   area is used by some definition count as mentions.
#
# Usage: scripts/check-status.sh [repository root]
set -euo pipefail

ROOT="${1:-$(cd "$(dirname "$0")/.." && pwd)}"
cd "$ROOT"

STATUS=docs/spec/status.md
[ -f "$STATUS" ] || { echo "status check: $STATUS not found" >&2; exit 1; }

# Text files that may mention requirement ids, relative to the root.
list_files() {
  if git rev-parse --is-inside-work-tree >/dev/null 2>&1; then
    git ls-files --cached --others --exclude-standard
  else
    find . -type f -not -path './.git/*' -not -path './target/*' | sed 's|^\./||'
  fi
}
files=()
while IFS= read -r f; do
  [ -f "$f" ] && files+=("$f")
done < <(list_files | grep -E '\.(md|rs|toml|getriebe|qnt|sh|txt|ya?ml)$' | grep -vxF "$STATUS" | sort)

awk -v status="$STATUS" '
function trim(s) { gsub(/^[ \t`]+|[ \t`]+$/, "", s); return s }
function err(msg) { print "status check: " msg > "/dev/stderr"; errors++ }
function base(path) { sub(/.*\//, "", path); return path }
function area(id) { sub(/-.*/, "", id); return id }

BEGIN {
  valid["proven"]; valid["checked"]; valid["tested"]; valid["assumed"]; valid["open"]
  needs_evidence["proven"]; needs_evidence["checked"]; needs_evidence["tested"]
  idre = "[A-Z][A-Z0-9]*-[0-9][0-9][0-9]"
}

FILENAME == status {
  if ($0 !~ /^\|/) next
  split($0, c, "|")
  id = trim(c[2])
  if (id !~ ("^" idre "$")) next
  where = status ":" FNR
  if (id in listed) { err(where ": " id " is listed twice"); next }
  listed[id] = where; spec_in[id] = trim(c[3]); st[id] = trim(c[4]); ev[id] = trim(c[5])
  if (!(st[id] in valid)) err(where ": " id " has unknown status \"" st[id] "\"")
  next
}

# Definitions: `- **AREA-NNN** statement` in a specification file.
FILENAME ~ /^docs\/spec\/[^\/]+\.md$/ && match($0, "^- \\*\\*" idre "\\*\\*") {
  id = substr($0, 5, RLENGTH - 6)
  if (id in defined) err(FILENAME ":" FNR ": " id " is already defined at " defined[id])
  else { defined[id] = FILENAME ":" FNR; def_file[id] = base(FILENAME); areas[area(id)] }
}

# Mentions: every id-shaped token that is not part of a longer word.
{
  s = $0; off = 0
  while (match(s, idre)) {
    pre = (off + RSTART > 1) ? substr($0, off + RSTART - 1, 1) : ""; post = substr($0, off + RSTART + RLENGTH, 1)
    if (pre !~ /[A-Za-z0-9_-]/ && post !~ /[A-Za-z0-9_]/) {
      nm++; m_id[nm] = substr(s, RSTART, RLENGTH); m_at[nm] = FILENAME ":" FNR
    }
    off += RSTART + RLENGTH - 1; s = substr(s, RSTART + RLENGTH)
  }
}

END {
  for (id in defined) {
    if (!(id in listed)) err(defined[id] ": " id " is not listed in " status)
    else if (spec_in[id] != def_file[id])
      err(listed[id] ": " id " is defined in " def_file[id] ", not in " spec_in[id])
  }
  for (id in listed) {
    if (!(id in defined)) { err(listed[id] ": " id " is not defined in the specification"); continue }
    if ((st[id] in needs_evidence) && (ev[id] == "" || ev[id] == "-"))
      err(listed[id] ": " id " is " st[id] " but names no evidence")
    if (ev[id] == "" || ev[id] == "-") continue
    n = split(ev[id], items, ",")
    for (i = 1; i <= n; i++) {
      path = trim(items[i]); sub(/(::|#| ).*/, "", path)
      if (system("test -e \"" path "\"") != 0)
        err(listed[id] ": evidence " path " of " id " does not exist")
    }
  }
  for (i = 1; i <= nm; i++)
    if ((area(m_id[i]) in areas) && !(m_id[i] in defined))
      err(m_at[i] ": " m_id[i] " is not a defined requirement id")
  if (errors) { print "status check: " errors " problem(s)" > "/dev/stderr"; exit 1 }
  total = 0; for (id in defined) total++
  print "status check: " total " requirement ids, all listed"
}
' "$STATUS" ${files[@]+"${files[@]}"}
