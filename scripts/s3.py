#!/usr/bin/env python3
"""Helpers of S3 (scripts/s3.sh), standard library only. Each subcommand prints Markdown.

  upstream                  pinned and latest versions of the tools, age of the pin, releases and contributors
  licenses [previous.tsv]   licenses of the Rust and npm dependencies, against an allowlist; writes deps.tsv
  bench-compare <old> <new> compares two benchmark results (docs/benchmark.md and a fresh run)

`upstream` asks the public GitHub API; GITHUB_TOKEN raises its rate limit. It prints measurements as lines
`metric <name> <value> <limit> <max|min>` on stderr, which s3.sh records.
"""

import datetime
import json
import os
import re
import subprocess
import sys
import time
import urllib.error
import urllib.request

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
NOW = datetime.datetime.now(datetime.timezone.utc)

# Thresholds of the exit criteria of the proof tool (ADR 0005).
MAX_DAYS_BEHIND = 183  # more than six months behind the current Verus release
MAX_DAYS_SINCE_RELEASE = 92  # no Verus release for three months
MIN_CONTRIBUTORS = 10  # fewer than ten active contributors in a year

# Licenses accepted without a closer look; an expression passes if one alternative of an OR passes.
ALLOWED = {
    "MIT", "MIT-0", "Apache-2.0", "BSD-2-Clause", "BSD-3-Clause", "ISC", "Zlib", "0BSD", "Unlicense", "CC0-1.0",
    "BSL-1.0", "Unicode-3.0", "Unicode-DFS-2016", "BlueOak-1.0.0",
}
ALLOWED_EXCEPTIONS = {"LLVM-exception"}
# Spellings that are not SPDX identifiers but name an allowed license.
ALIASES = {"Apache 2.0": "Apache-2.0", "Apache License 2.0": "Apache-2.0", "BSD": "BSD-3-Clause"}


def metric(name, value, limit, kind="max"):
    print(f"metric {name} {value} {limit} {kind}", file=sys.stderr)


def github(path):
    req = urllib.request.Request("https://api.github.com/" + path, headers={"Accept": "application/vnd.github+json"})
    token = os.environ.get("GITHUB_TOKEN")
    if token:
        req.add_header("Authorization", "Bearer " + token)
    for _ in range(5):
        with urllib.request.urlopen(req, timeout=20) as resp:
            if resp.status == 202:  # statistics are being computed; ask again
                time.sleep(3)
                continue
            return json.load(resp)
    return None


def days_since(stamp):
    return (NOW - datetime.datetime.fromisoformat(stamp.replace("Z", "+00:00"))).days


def read(path):
    with open(os.path.join(ROOT, path)) as f:
        return f.read()


def active_contributors(repo):
    """Contributors with a commit in the last 52 weeks (GitHub counts the top 100 contributors)."""
    stats = github(f"repos/{repo}/stats/contributors")
    if not isinstance(stats, list):
        return None
    cutoff = NOW.timestamp() - 365 * 86400
    return sum(1 for c in stats if any(w["c"] > 0 and w["w"] >= cutoff for w in c.get("weeks", [])))


def upstream():
    verus_pin = read("verus-version").strip()
    rust_pin = re.search(r'channel *= *"([^"]+)"', read("rust-toolchain.toml")).group(1)
    quint_pin = json.loads(read("models/quint/package-lock.json"))["packages"]["node_modules/@informalsystems/quint"]["version"]
    tlc_pin = re.search(r"^TLA2TOOLS_VERSION=(\S+)", read("models/quint/check.sh"), re.M).group(1)
    tools = [
        # name, repository, pinned version, tag of the pinned release (None: not looked up)
        ("Verus", "verus-lang/verus", verus_pin, "release/" + verus_pin),
        ("Rust", "rust-lang/rust", rust_pin, rust_pin),
        ("Quint", "informalsystems/quint", quint_pin, "v" + quint_pin),
        ("Apalache", "apalache-mc/apalache", os.environ.get("APALACHE_VERSION", "?"), None),
        ("TLC (tla2tools)", "tlaplus/tlaplus", tlc_pin, "v" + tlc_pin),
        ("Z3 (bundled with Verus)", "Z3Prover/z3", os.environ.get("Z3_VERSION", "?"), None),
    ]
    print("| tool | pinned | latest release | released | pin behind by | active contributors (12 months) | license |")
    print("|---|---|---|---|---|---|---|")
    for name, repo, pin, tag in tools:
        try:
            latest = github(f"repos/{repo}/releases/latest")
            pinned = github(f"repos/{repo}/releases/tags/{tag}") if tag else None
            contributors = active_contributors(repo) if repo != "rust-lang/rust" else None
            license = ((github(f"repos/{repo}") or {}).get("license") or {}).get("spdx_id") or "?"
            since = days_since(latest["published_at"])
            behind = days_since(pinned["published_at"]) - since if pinned else None
        except Exception as e:  # one tool's failure must not hide the others
            print(f"| {name} | {pin} | (GitHub API: {type(e).__name__}: {e}) | | | | |")
            continue
        print(f"| {name} | {pin} | {latest['tag_name']} | {since} days ago | "
              f"{'-' if behind is None else f'{behind} days'} | {'-' if contributors is None else contributors} | {license} |")
        if repo == "verus-lang/verus":
            metric("verus-days-behind", behind if behind is not None else -1, MAX_DAYS_BEHIND)
            metric("verus-days-since-release", since, MAX_DAYS_SINCE_RELEASE)
            metric("verus-not-mit", 0 if license == "MIT" else 1, 0)
            if contributors is not None:
                metric("verus-contributors", contributors, MIN_CONTRIBUTORS, "min")
        if repo == "informalsystems/quint" and contributors is not None:
            metric("quint-contributors", contributors, MIN_CONTRIBUTORS, "min")
    print()
    print("The thresholds come from the exit criteria of ADR 0005. A tool whose release is not looked up shows no")
    print("pin age; its pinned version comes from the tool itself.")


def license_ok(expr):
    """Whether an SPDX license expression is acceptable: WITH binds tighter than AND, AND tighter than OR; an OR
    passes if one side passes, an AND if both do. Anything that does not parse is not acceptable."""
    expr = ALIASES.get(expr.strip(), expr.strip()) if expr else ""
    tokens = re.findall(r"\(|\)|[^\s()]+", expr.replace("/", " OR "))
    pos = 0

    def peek():
        return tokens[pos] if pos < len(tokens) else None

    def take():
        nonlocal pos
        pos += 1
        return tokens[pos - 1]

    def primary():
        if peek() == "(":
            take()
            value = disjunction()
            if take() != ")":
                raise ValueError(expr)
            return value
        name = take()
        if name in ("AND", "OR", "WITH", ")"):
            raise ValueError(expr)
        if peek() == "WITH":
            take()
            exception = take()
            return name in ALLOWED and exception in ALLOWED_EXCEPTIONS
        return name in ALLOWED

    def conjunction():
        value = primary()
        while peek() == "AND":
            take()
            value = primary() and value
        return value

    def disjunction():
        value = conjunction()
        while peek() == "OR":
            take()
            value = conjunction() or value
        return value

    try:
        value = disjunction()
        return value and pos == len(tokens)
    except (IndexError, ValueError):
        return False


def licenses(previous=None):
    meta = json.loads(subprocess.run(
        ["cargo", "metadata", "--format-version", "1", "--locked", "--offline"],
        cwd=ROOT, check=True, capture_output=True, text=True).stdout)
    workspace = set(meta["workspace_members"])
    deps = [("crate", p["name"], p["version"], p.get("license") or "") for p in meta["packages"] if p["id"] not in workspace]
    lock = json.loads(read("models/quint/package-lock.json"))
    for path, p in lock["packages"].items():
        if path:
            deps.append(("npm", path.rsplit("node_modules/", 1)[-1], p.get("version", ""), p.get("license") or ""))
    deps.sort()
    out = os.environ.get("DEPS_TSV")
    if out:
        with open(out, "w") as f:
            for d in deps:
                f.write("\t".join(d) + "\n")
    known = set()
    if previous and os.path.exists(previous):
        with open(previous) as f:
            known = {tuple(line.rstrip("\n").split("\t")[:2]) for line in f}
    crates = sum(1 for d in deps if d[0] == "crate")
    print(f"{crates} crates and {len(deps) - crates} npm packages (with their dependencies).")
    print()
    flagged = [d for d in deps if not license_ok(d[3])]
    if flagged:
        print("Licenses outside the allowlist (look at them):")
        print()
        print("| kind | package | version | license |")
        print("|---|---|---|---|")
        for d in flagged:
            print(f"| {d[0]} | {d[1]} | {d[2]} | {d[3] or '(none given)'} |")
    else:
        print("All licenses are on the allowlist.")
    print()
    if known:
        new = [d for d in deps if (d[0], d[1]) not in known]
        print(f"New since the previous checkpoint: {', '.join(f'{d[1]} {d[2]}' for d in new) if new else 'none'}.")
    else:
        print("No previous checkpoint to compare with.")
    metric("licenses-outside-allowlist", len(flagged), 0)


ROW = re.compile(r"^\| (durable|dev) \| (on|off) \| (\d+) \| (\d+) ")


def bench_rows(path):
    rows = {}
    with open(path) as f:
        for line in f:
            m = ROW.match(line)
            if m:
                rows[m.group(1, 2, 3)] = int(m.group(4))
    return rows


def bench_compare(old, new):
    a, b = bench_rows(old), bench_rows(new)
    if not a or not b:
        print("No engine results to compare.")
        return
    print("Firings per second (median), recorded result against this run:")
    print()
    print("| profile | group commit | workers | recorded | now | change |")
    print("|---|---|---|---|---|---|")
    for key in sorted(a, key=lambda k: (k[0], k[1], int(k[2]))):
        if key in b:
            change = (b[key] - a[key]) * 100 / a[key]
            print(f"| {key[0]} | {key[1]} | {key[2]} | {a[key]} | {b[key]} | {change:+.0f} % |")
    print()
    print("The recorded result may come from another machine; compare only results of the same machine.")


def main(argv):
    if not argv:
        print(__doc__, file=sys.stderr)
        return 2
    cmd, args = argv[0], argv[1:]
    if cmd == "upstream":
        upstream()
    elif cmd == "licenses":
        licenses(args[0] if args else None)
    elif cmd == "bench-compare" and len(args) == 2:
        bench_compare(*args)
    else:
        print(__doc__, file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
