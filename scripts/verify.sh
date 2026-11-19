#!/usr/bin/env bash
# Verifies the net core (getriebe-core) with the pinned Verus release. Extra arguments go to `cargo verus verify`.
source "$(dirname "$0")/lib.sh"

use_pinned_toolchain
use_pinned_verus
cargo verus verify -p getriebe-core "$@"
