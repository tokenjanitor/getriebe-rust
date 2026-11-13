# Requirement status

One row per requirement id. Status values: proven, checked, tested, assumed, open. Evidence names the proof, model or
test as a repository path, optionally followed by `::item`. `scripts/check-status.sh` (part of every gate) checks that
every id in the specification is listed here once, that proven, checked and tested rows name existing evidence, and
that every id mentioned in a proof, test or document is defined.

| Id | Specified in | Status | Evidence |
|---|---|---|---|
| CONC-001 | concurrency.md | tested | crates/statur-store/tests/driver.rs |
| CONC-002 | concurrency.md | open | - |
| CONC-003 | concurrency.md | open | - |
| CONC-004 | concurrency.md | open | - |
| CONC-005 | concurrency.md | open | - |
| CONC-006 | concurrency.md | open | - |
| CONC-007 | concurrency.md | open | - |
| CONC-008 | concurrency.md | open | - |
| TIME-001 | concurrency.md | open | - |
| FIRE-001 | firing.md | tested | crates/statur-store/tests/differential.rs, crates/statur-store/tests/crash.rs |
| FIRE-002 | firing.md | open | - |
| FIRE-003 | firing.md | open | - |
| FIRE-004 | firing.md | proven | crates/statur-core/src/proofs.rs::lemma_replay_extends, crates/statur-core/src/proofs.rs::lemma_replay_is_marking, crates/statur-core/src/net.rs::Marking::replay, crates/statur-store/tests/crash.rs, crates/statur-store/tests/driver.rs |
| FIRE-005 | firing.md | tested | crates/statur-store/tests/crash.rs, crates/statur-store/tests/driver.rs |
| FIRE-006 | firing.md | open | - |
| FIRE-007 | firing.md | open | - |
| FIRE-008 | firing.md | open | - |
| STORE-001 | firing.md | assumed | - |
| STORE-002 | firing.md | assumed | - |
| STORE-003 | firing.md | assumed | - |
| STORE-004 | firing.md | open | - |
| STORE-005 | firing.md | open | - |
| STORE-006 | firing.md | assumed | - |
| STORE-007 | firing.md | assumed | - |
| STORE-008 | firing.md | assumed | - |
| NET-001 | net.md | proven | crates/statur-core/src/proofs.rs::lemma_initial_is_marking, crates/statur-core/src/proofs.rs::lemma_fire_fresh, crates/statur-core/src/rows.rs::lemma_rows_marking |
| NET-002 | net.md | proven | crates/statur-core/src/proofs.rs::lemma_enabled_iff_binding, crates/statur-core/src/net.rs::Marking::is_enabled, crates/statur-core/src/net.rs::Marking::lowest_binding |
| NET-003 | net.md | proven | crates/statur-core/src/proofs.rs::lemma_fire_effect, crates/statur-core/src/net.rs::Marking::fire |
| NET-004 | net.md | proven | crates/statur-core/src/proofs.rs::lemma_fire_deterministic, crates/statur-core/src/net.rs::lemma_marking_canonical, crates/statur-core/src/net.rs::Marking::fire |
| NET-005 | net.md | proven | crates/statur-core/src/proofs.rs::lemma_fire_fresh, crates/statur-core/src/proofs.rs::lemma_initial_is_marking, crates/statur-core/src/net.rs::Marking::fire |
| TRANS-001 | translation.md | open | - |
| TRANS-002 | translation.md | open | - |
| TRANS-003 | translation.md | open | - |
| TRANS-004 | translation.md | open | - |
| TRANS-005 | translation.md | open | - |
| TRANS-006 | translation.md | open | - |
| TRANS-007 | translation.md | open | - |
| LANG-001 | notation.md | open | - |
| LANG-002 | notation.md | open | - |
| LANG-003 | notation.md | open | - |
| LANG-004 | notation.md | open | - |
| LANG-005 | notation.md | open | - |
| LANG-006 | notation.md | open | - |
| LANG-007 | notation.md | open | - |
| LANG-008 | notation.md | open | - |
