#!/usr/bin/env bash
# The reference benchmark (docs/benchmark.md), outside the gates. Prints the machine and the versions, then the
# results as Markdown tables. Options go to the benchmark; `scripts/bench.sh --help` lists them.
source "$(dirname "$0")/lib.sh"

use_pinned_toolchain

bench() {
  cargo bench --quiet -p statur-store --bench reference -- "$@"
}

for arg in "$@"; do
  if [ "$arg" = "--help" ]; then
    bench --help
    exit
  fi
done

echo "## Machine"
echo
case "$(uname -s)" in
  Darwin)
    echo "- $(sysctl -n machdep.cpu.brand_string), $(sysctl -n hw.ncpu) cores, $(($(sysctl -n hw.memsize) / 1073741824)) GiB"
    echo "- macOS $(sw_vers -productVersion) ($(sw_vers -buildVersion)), $(uname -m)"
    ;;
  Linux)
    cpu="$(sed -n 's/^model name[[:space:]]*: //p' /proc/cpuinfo | head -1)"
    echo "- ${cpu:-$(uname -m) CPU}, $(nproc) cores, $(awk '/^MemTotal:/ { print int($2 / 1048576 + 0.5) }' /proc/meminfo) GiB"
    echo "- $(uname -sr), $(uname -m)"
    ;;
  *)
    echo "- $(uname -srm)"
    ;;
esac
echo "- $(rustc --version)"
echo "- commit $(git rev-parse --short HEAD)$([ -z "$(git status --porcelain)" ] || echo ' (with local changes)')"
echo

bench "$@"
