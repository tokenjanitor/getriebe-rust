#!/usr/bin/env bash
# The measurement of the model check (docs/benchmark.md), outside the gates. Prints the machine and the versions, then
# the results as Markdown tables. Options go to the benchmark; `scripts/bench-check.sh --help` lists them.
source "$(dirname "$0")/lib.sh"

use_pinned_toolchain

print_machine

cargo bench --quiet -p getriebe-check --bench states -- "$@"
