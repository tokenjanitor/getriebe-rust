#!/usr/bin/env bash
# The reference benchmark (docs/benchmark.md), outside the gates. Prints the machine and the versions, then the
# results as Markdown tables. Options go to the benchmark; `scripts/bench.sh --help` lists them.
source "$(dirname "$0")/lib.sh"

use_pinned_toolchain

echo "## Machine"
echo
case "$(uname -s)" in
  Darwin)
    echo "- $(sysctl -n machdep.cpu.brand_string), $(sysctl -n hw.ncpu) cores, $(($(sysctl -n hw.memsize) / 1073741824)) GiB"
    echo "- macOS $(sw_vers -productVersion) ($(sw_vers -buildVersion)), $(uname -m)"
    ;;
  Linux)
    echo "- $(sed -n 's/^model name[[:space:]]*: //p' /proc/cpuinfo | head -1), $(nproc) cores"
    echo "- $(uname -sr), $(uname -m)"
    ;;
  *)
    echo "- $(uname -srm)"
    ;;
esac
echo "- $(rustc --version)"
echo "- commit $(git rev-parse --short HEAD)$(git diff --quiet HEAD -- || echo ' (with local changes)')"
echo

cargo bench --quiet -p statur-store --bench reference -- "$@"
