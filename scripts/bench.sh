#!/usr/bin/env bash
# The reference benchmark (docs/benchmark.md), outside the gates. Prints the machine and the versions, then the
# results as Markdown tables. Options go to the benchmark; `scripts/bench.sh --help` lists them.
source "$(dirname "$0")/lib.sh"

use_pinned_toolchain

bench() {
  cargo bench --quiet -p getriebe-store --bench reference -- "$@"
}

for arg in "$@"; do
  if [ "$arg" = "--help" ]; then
    bench --help
    exit
  fi
done

print_machine

bench "$@"
