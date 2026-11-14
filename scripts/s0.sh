#!/usr/bin/env bash
# S0: the quick local gate (budget 30 s with a warm build cache). Run it before every commit. See docs/ci.md.
source "$(dirname "$0")/lib.sh"

[ $# -eq 0 ] || die "usage: scripts/s0.sh"
begin_stage S0 30
use_pinned_toolchain
quick_checks
finish_stage
