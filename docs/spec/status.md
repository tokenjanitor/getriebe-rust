# Requirement status

One row per requirement id. Status values: proven, checked, tested, assumed, open. Evidence names the proof, model or
test as a repository path, optionally followed by `::item`. `scripts/check-status.sh` (part of every gate) checks that
every id in the specification is listed here once, that proven, checked and tested rows name existing evidence, and
that every id mentioned in a proof, test or document is defined.

| Id | Specified in | Status | Evidence |
|---|---|---|---|
| CONC-001 | concurrency.md | checked | models/quint/protocol.qnt::FiringsFormChain |
| CONC-002 | concurrency.md | checked | models/quint/protocol.qnt::EventuallyResolved |
| CONC-003 | concurrency.md | checked | models/quint/protocol.qnt::enabledFirings, models/quint/protocol.qnt::Safety |
| CONC-004 | concurrency.md | open | - |
| CONC-005 | concurrency.md | open | - |
| CONC-006 | concurrency.md | checked | models/quint/protocol.qnt::MessagesOnceInSenderOrder, models/quint/protocol.qnt::quiescent, models/quint/protocol.qnt::EventuallyResolved |
| CONC-007 | concurrency.md | checked | models/quint/protocol.qnt::InboxConsumedInCommitOrder, models/quint/protocol.qnt::MessagesOnceInSenderOrder |
| CONC-008 | concurrency.md | checked | models/quint/protocol.qnt::AttemptsBounded, models/quint/protocol.qnt::EffectIdStable, models/quint/protocol.qnt::EventuallyResolved |
| TIME-001 | concurrency.md | open | - |
| FIRE-001 | firing.md | checked | models/quint/protocol.qnt::FiringsFormChain |
| FIRE-002 | firing.md | checked | models/quint/protocol.qnt::FiringsFormChain, models/quint/protocol.qnt::ReplayEqualsMarking |
| FIRE-003 | firing.md | checked | models/quint/protocol.qnt::NothingUncommittedVisible |
| FIRE-004 | firing.md | open | - |
| FIRE-005 | firing.md | checked | models/quint/protocol.qnt::NoCommittedFiringLost, models/quint/protocol.qnt::NothingUncommittedVisible |
| FIRE-006 | firing.md | checked | models/quint/protocol.qnt::OutboxEntryRecoverable, models/quint/protocol.qnt::EffectHandedOutBeforeFailure, models/quint/protocol.qnt::EventuallyResolved |
| FIRE-007 | firing.md | checked | models/quint/protocol.qnt::AtMostOneResultPerEffect, models/quint/protocol.qnt::EffectIdStable |
| FIRE-008 | firing.md | checked | models/quint/protocol.qnt::CompleteMeansQuiet |
| STORE-001 | firing.md | assumed | - |
| STORE-002 | firing.md | assumed | - |
| STORE-003 | firing.md | assumed | - |
| STORE-004 | firing.md | checked | models/quint/protocol.qnt::NothingUncommittedVisible |
| STORE-005 | firing.md | checked | models/quint/protocol.qnt::NoReplyAfterStoreError |
| STORE-006 | firing.md | assumed | - |
| STORE-007 | firing.md | assumed | - |
| STORE-008 | firing.md | assumed | - |
| NET-001 | net.md | open | - |
| NET-002 | net.md | open | - |
| NET-003 | net.md | open | - |
| NET-004 | net.md | open | - |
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
