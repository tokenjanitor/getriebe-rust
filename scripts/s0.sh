#!/usr/bin/env bash
# S0: the quick local gate (budget 30 s with a warm build cache). Run it before every commit.
source "$(dirname "$0")/lib.sh"

use_pinned_toolchain
quick_checks
report S0 30
