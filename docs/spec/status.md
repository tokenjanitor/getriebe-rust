# Requirement status

One row per requirement id. Status values: proven, checked, tested, assumed, open. A row takes the status of its
weakest part: a requirement that is proven in the net core and tested in the store is tested. A part that is not
implemented yet is open, so a checked model of the design alone does not make a row checked; the model stays in the
evidence column until the implementation catches up. An assumed row may name
tests that exercise our use of the assumption. Evidence names the proof, model or test as a repository path,
optionally followed by `::item`. `scripts/check-status.sh` (part of every gate) checks that every id in the
specification is listed here once, that proven, checked and tested rows name existing evidence, and that every id
mentioned in a proof, test or document is defined. That every proof or test is listed as evidence for the ids it
names is checked in review.

| Id | Specified in | Status | Evidence |
|---|---|---|---|
| CONC-001 | concurrency.md | tested | crates/statur-shell/tests/machine.rs, crates/statur-shell/tests/engine.rs, crates/statur-store/tests/driver.rs, crates/statur-store/tests/thread.rs, crates/statur-store/tests/differential.rs, models/quint/protocol.qnt::FiringsFormChain, crates/statur-shell/tests/model_based.rs |
| CONC-002 | concurrency.md | tested | crates/statur-shell/tests/machine.rs, models/quint/protocol.qnt::EventuallyResolved, crates/statur-shell/tests/model_based.rs |
| CONC-003 | concurrency.md | tested | crates/statur-shell/src/choice.rs, crates/statur-shell/tests/machine.rs, models/quint/protocol.qnt::enabledFirings, models/quint/protocol.qnt::Safety, crates/statur-shell/tests/guards.rs, crates/statur-shell/tests/model_based.rs |
| CONC-004 | concurrency.md | open | crates/statur-shell/src/choice.rs, crates/statur-shell/tests/machine.rs, crates/statur-shell/tests/engine.rs, crates/statur-shell/tests/guards.rs |
| CONC-005 | concurrency.md | tested | crates/statur-shell/tests/machine.rs, crates/statur-shell/tests/engine.rs |
| CONC-006 | concurrency.md | open | models/quint/protocol.qnt::MessagesOnceInSenderOrder, models/quint/protocol.qnt::quiescent, models/quint/protocol.qnt::EventuallyResolved |
| CONC-007 | concurrency.md | open | models/quint/protocol.qnt::InboxConsumedInCommitOrder, models/quint/protocol.qnt::MessagesOnceInSenderOrder |
| CONC-008 | concurrency.md | tested | crates/statur-store/tests/driver.rs, crates/statur-shell/tests/effects.rs, crates/statur-shell/tests/engine.rs, models/quint/protocol.qnt::AttemptsBounded, models/quint/protocol.qnt::EffectIdStable, models/quint/protocol.qnt::EventuallyResolved, crates/statur-shell/tests/crash_recovery.rs, crates/statur-shell/tests/model_based.rs |
| CONC-009 | concurrency.md | tested | crates/statur-shell/tests/machine.rs, crates/statur-shell/tests/engine.rs, crates/statur-shell/tests/timers.rs, crates/statur-shell/tests/effects.rs, models/quint/protocol.qnt::quiescent, crates/statur-shell/tests/guards.rs, crates/statur-shell/tests/model_based.rs |
| CONC-010 | concurrency.md | open | crates/statur-shell/tests/effects.rs, crates/statur-shell/tests/engine.rs, models/quint/protocol.qnt::EffectHandedOutBeforeFailure, models/quint/scenarios.qnt::lateLastAttemptTest, models/quint/scenarios.qnt::heldBackThenCrashTest, models/quint/scenarios.qnt::lastAttemptNotHeldBackTest, crates/statur-shell/tests/model_based.rs |
| CONC-011 | concurrency.md | open | - |
| CONC-012 | concurrency.md | open | - |
| TIME-001 | concurrency.md | open | crates/statur-shell/tests/timers.rs, crates/statur-shell/tests/effects.rs, crates/statur-shell/tests/engine.rs, models/quint/protocol.qnt::TimerNotEarly, crates/statur-shell/tests/model_based.rs |
| TIME-002 | concurrency.md | tested | crates/statur-shell/tests/timers.rs, crates/statur-store/tests/driver.rs, models/quint/protocol.qnt::TimerNotEarly |
| TIME-003 | concurrency.md | open | crates/statur-shell/tests/timers.rs, crates/statur-store/tests/driver.rs, crates/statur-shell/tests/engine.rs |
| FIRE-001 | firing.md | tested | crates/statur-store/tests/differential.rs, crates/statur-store/tests/crash.rs, crates/statur-store/src/sqlite.rs, models/quint/protocol.qnt::FiringsFormChain |
| FIRE-002 | firing.md | open | crates/statur-store/tests/differential.rs, crates/statur-store/tests/driver.rs, crates/statur-store/tests/crash.rs, crates/statur-store/tests/thread.rs, models/quint/protocol.qnt::FiringsFormChain, models/quint/protocol.qnt::ReplayEqualsMarking, crates/statur-shell/tests/model_based.rs |
| FIRE-003 | firing.md | tested | crates/statur-shell/tests/effects.rs, crates/statur-shell/tests/engine.rs, models/quint/protocol.qnt::NothingUncommittedVisible, crates/statur-shell/tests/model_based.rs |
| FIRE-004 | firing.md | tested | crates/statur-core/src/proofs.rs::lemma_replay_extends, crates/statur-core/src/proofs.rs::lemma_replay_extends_inbox, crates/statur-core/src/proofs.rs::lemma_replay_is_marking, crates/statur-core/src/net.rs::Marking::replay, crates/statur-core/src/net.rs::Marking::write_inbox, crates/statur-store/tests/crash.rs, crates/statur-store/tests/driver.rs, crates/statur-core/tests/net.rs, crates/statur-store/tests/differential.rs, models/quint/protocol.qnt::ReplayEqualsMarking, crates/statur-shell/tests/engine.rs, crates/statur-store/tests/completion.rs, crates/statur-shell/tests/crash_recovery.rs |
| FIRE-005 | firing.md | tested | crates/statur-store/tests/crash.rs, models/quint/protocol.qnt::NoCommittedFiringLost, models/quint/protocol.qnt::NothingUncommittedVisible, crates/statur-shell/tests/engine.rs, crates/statur-shell/tests/crash_recovery.rs |
| FIRE-006 | firing.md | open | crates/statur-shell/tests/machine.rs, crates/statur-shell/tests/timers.rs, crates/statur-store/tests/crash.rs, crates/statur-store/tests/differential.rs, crates/statur-store/tests/driver.rs, crates/statur-shell/tests/effects.rs, crates/statur-shell/tests/engine.rs, models/quint/protocol.qnt::OutboxEntryRecoverable, models/quint/protocol.qnt::EffectHandedOutBeforeFailure, models/quint/protocol.qnt::EventuallyResolved, models/quint/scenarios.qnt::lateLastAttemptTest, models/quint/scenarios.qnt::heldBackThenCrashTest, crates/statur-shell/tests/crash_recovery.rs, crates/statur-shell/tests/model_based.rs |
| FIRE-007 | firing.md | tested | crates/statur-store/tests/differential.rs, crates/statur-store/tests/driver.rs, crates/statur-store/tests/crash.rs, crates/statur-shell/tests/effects.rs, crates/statur-shell/tests/engine.rs, models/quint/protocol.qnt::AtMostOneResultPerEffect, models/quint/protocol.qnt::EffectIdStable, crates/statur-shell/tests/crash_recovery.rs, crates/statur-shell/tests/model_based.rs |
| FIRE-008 | firing.md | open | crates/statur-store/tests/completion.rs, crates/statur-store/tests/differential.rs, crates/statur-store/tests/crash.rs, crates/statur-store/src/driver.rs::check, crates/statur-shell/tests/read.rs, crates/statur-shell/tests/machine.rs, crates/statur-shell/tests/engine.rs, crates/statur-shell/tests/timers.rs, crates/statur-shell/tests/effects.rs, models/quint/protocol.qnt::CompleteMeansQuiet, crates/statur-shell/tests/crash_recovery.rs, crates/statur-shell/tests/model_based.rs, models/quint/protocol.qnt::MessageKeptUntilConsumed |
| FIRE-009 | firing.md | tested | crates/statur-store/src/store.rs, crates/statur-store/tests/driver.rs, crates/statur-store/tests/differential.rs, models/quint/protocol.qnt::EffectIdStable |
| FIRE-010 | firing.md | open | crates/statur-store/tests/driver.rs, crates/statur-store/tests/differential.rs, crates/statur-store/tests/crash.rs, crates/statur-shell/tests/effects.rs, crates/statur-shell/tests/engine.rs, crates/statur-shell/tests/crash_recovery.rs, crates/statur-store/tests/data.rs |
| FIRE-011 | firing.md | open | crates/statur-store/tests/driver.rs, crates/statur-store/tests/differential.rs, crates/statur-store/tests/crash.rs, crates/statur-shell/tests/effects.rs, crates/statur-shell/tests/engine.rs, crates/statur-store/tests/data.rs, crates/statur-shell/tests/guards.rs |
| FIRE-012 | firing.md | open | models/quint/protocol.qnt::WithdrawTakesBack, models/quint/scenarios.qnt::workflowScenarios |
| STORE-001 | firing.md | assumed | crates/statur-store/tests/differential.rs, crates/statur-store/tests/crash.rs, crates/statur-store/src/sqlite.rs |
| STORE-002 | firing.md | assumed | crates/statur-store/tests/crash.rs, crates/statur-store/tests/differential.rs |
| STORE-003 | firing.md | tested | crates/statur-store/tests/differential.rs, crates/statur-store/tests/driver.rs, crates/statur-store/tests/thread.rs |
| STORE-004 | firing.md | open | crates/statur-store/tests/thread.rs, crates/statur-store/tests/differential.rs, crates/statur-store/tests/crash.rs, models/quint/protocol.qnt::NothingUncommittedVisible, crates/statur-shell/tests/model_based.rs |
| STORE-005 | firing.md | tested | crates/statur-shell/tests/engine.rs, crates/statur-shell/tests/machine.rs, crates/statur-shell/tests/timers.rs, crates/statur-store/tests/differential.rs, crates/statur-store/src/fault.rs, crates/statur-store/tests/thread.rs, models/quint/protocol.qnt::NoReplyAfterStoreError, crates/statur-shell/tests/model_based.rs |
| STORE-006 | firing.md | assumed | crates/statur-store/tests/profile.rs |
| STORE-007 | firing.md | assumed | - |
| STORE-008 | firing.md | assumed | crates/statur-store/tests/driver.rs |
| STORE-009 | firing.md | tested | crates/statur-store/tests/driver.rs, crates/statur-store/tests/differential.rs, crates/statur-store/tests/crash.rs, crates/statur-store/tests/thread.rs |
| STORE-010 | firing.md | open | crates/statur-store/tests/driver.rs, crates/statur-store/tests/differential.rs, crates/statur-store/tests/crash.rs, crates/statur-store/tests/thread.rs, crates/statur-shell/tests/timers.rs, models/quint/protocol.qnt::AtMostOneResultPerEffect, models/quint/protocol.qnt::WithdrawTakesBack |
| STORE-011 | firing.md | open | crates/statur-store/tests/completion.rs, crates/statur-store/tests/differential.rs, crates/statur-store/tests/crash.rs, crates/statur-store/src/driver.rs::check, crates/statur-shell/tests/machine.rs, crates/statur-shell/tests/engine.rs, models/quint/protocol.qnt::CompleteMeansQuiet |
| STORE-012 | firing.md | open | models/quint/protocol.qnt::MessageAcceptedOnce, models/quint/protocol.qnt::OneMessageWaits, models/quint/protocol.qnt::MessageAnswersTrue, models/quint/protocol.qnt::CompleteMeansQuiet, models/quint/scenarios.qnt::workflowScenarios |
| STORE-013 | firing.md | open | crates/statur-store/tests/deploy.rs, crates/statur-store/tests/differential.rs, crates/statur-store/tests/crash.rs, crates/statur-store/src/sqlite.rs, crates/statur-shell/tests/crash_recovery.rs |
| STORE-014 | firing.md | open | - |
| STORE-015 | firing.md | open | - |
| STORE-016 | firing.md | open | - |
| DATA-001 | data.md | tested | crates/statur-store/tests/driver.rs, crates/statur-store/tests/differential.rs, crates/statur-compiler/tests/diagnostics.rs::data_type, crates/statur-compiler/tests/diagnostics.rs::data_unknown, crates/statur-store/tests/data.rs |
| DATA-002 | data.md | tested | crates/statur-store/tests/driver.rs, crates/statur-store/tests/differential.rs, crates/statur-shell/tests/effects.rs, crates/statur-store/tests/data.rs, crates/statur-store/tests/deploy.rs |
| DATA-003 | data.md | open | crates/statur-store/tests/driver.rs, crates/statur-store/tests/differential.rs, crates/statur-store/tests/crash.rs, crates/statur-shell/tests/machine.rs, crates/statur-store/src/expr.rs, crates/statur-store/tests/data.rs, crates/statur-shell/tests/guards.rs, crates/statur-store/src/driver.rs::check, crates/statur-store/tests/deploy.rs, crates/statur-compiler/tests/translate.rs::a_call_starts_from_unset_variables |
| DATA-004 | data.md | open | crates/statur-store/src/driver.rs::check, crates/statur-store/tests/driver.rs, crates/statur-store/tests/differential.rs, crates/statur-store/tests/crash.rs, crates/statur-shell/tests/crash_recovery.rs, crates/statur-store/tests/data.rs, crates/statur-store/tests/deploy.rs |
| DATA-005 | data.md | tested | crates/statur-store/tests/data.rs, crates/statur-store/tests/differential.rs, crates/statur-store/src/driver.rs::check, crates/statur-shell/tests/guards.rs, crates/statur-store/src/expr.rs, crates/statur-store/tests/deploy.rs |
| DATA-006 | data.md | tested | crates/statur-compiler/src/expr.rs, crates/statur-compiler/tests/diagnostics.rs::expr_type, crates/statur-store/src/expr.rs, crates/statur-store/tests/data.rs, crates/statur-store/tests/differential.rs, crates/statur-compiler/tests/translate.rs::conditions_compare_enum_values |
| DATA-007 | data.md | open | crates/statur-compiler/tests/diagnostics.rs::msg_out, crates/statur-store/tests/deploy.rs, crates/statur-store/tests/differential.rs, crates/statur-compiler/tests/translate.rs::messages_agree_after_the_naming_of_calls, crates/statur-compiler/tests/diagnostics.rs::msg_data |
| DATA-008 | data.md | open | - |
| DATA-009 | data.md | open | - |
| NET-001 | net.md | proven | crates/statur-core/src/proofs.rs::lemma_initial_is_marking, crates/statur-core/src/net.rs::Net::new, crates/statur-core/src/proofs.rs::lemma_fire_fresh, crates/statur-core/src/rows.rs::lemma_rows_marking, crates/statur-core/tests/net.rs |
| NET-002 | net.md | proven | crates/statur-core/src/proofs.rs::lemma_enabled_iff_binding, crates/statur-core/src/net.rs::Marking::is_enabled, crates/statur-core/src/net.rs::Marking::lowest_binding, crates/statur-core/tests/net.rs |
| NET-003 | net.md | proven | crates/statur-core/src/proofs.rs::lemma_fire_effect, crates/statur-core/src/proofs.rs::lemma_fire_reset, crates/statur-core/src/net.rs::Marking::fire, crates/statur-core/tests/net.rs, crates/statur-store/tests/differential.rs |
| NET-004 | net.md | proven | crates/statur-core/src/proofs.rs::lemma_fire_deterministic, crates/statur-core/src/net.rs::lemma_marking_canonical, crates/statur-core/src/net.rs::Marking::fire, crates/statur-core/tests/net.rs |
| NET-005 | net.md | proven | crates/statur-core/src/proofs.rs::lemma_fire_fresh, crates/statur-core/src/proofs.rs::lemma_ids_never_reused, crates/statur-core/src/proofs.rs::lemma_reset_ids, crates/statur-core/src/proofs.rs::lemma_initial_is_marking, crates/statur-core/src/proofs.rs::lemma_write_inbox, crates/statur-core/src/net.rs::Marking::fire, crates/statur-core/src/net.rs::Marking::write_inbox, crates/statur-core/tests/net.rs |
| NET-006 | net.md | proven | crates/statur-core/src/proofs.rs::lemma_fire_spares_inbox, crates/statur-core/src/net.rs::Net::new, crates/statur-core/tests/net.rs |
| NET-007 | net.md | proven | crates/statur-core/src/proofs.rs::lemma_outputs, crates/statur-core/src/net.rs::Net::new, crates/statur-core/src/net.rs::Marking::fire, crates/statur-core/tests/net.rs |
| NET-008 | net.md | proven | crates/statur-core/src/proofs.rs::lemma_fire_times, crates/statur-core/src/proofs.rs::lemma_initial_is_marking, crates/statur-core/src/net.rs::Marking::initial, crates/statur-core/src/net.rs::Marking::fire, crates/statur-core/tests/net.rs, crates/statur-shell/tests/timers.rs |
| NET-009 | net.md | proven | crates/statur-core/src/proofs.rs::lemma_write_inbox, crates/statur-core/src/proofs.rs::lemma_ids_never_reused, crates/statur-core/src/net.rs::Marking::write_inbox, crates/statur-core/tests/net.rs |
| NET-010 | net.md | open | crates/statur-core/src/proofs.rs::lemma_fire_reset, crates/statur-core/src/proofs.rs::lemma_reset_marking, crates/statur-core/src/proofs.rs::lemma_reset_places, crates/statur-core/src/proofs.rs::lemma_fire_without_reset, crates/statur-core/src/proofs.rs::lemma_fire_spares_unfed, crates/statur-core/src/proofs.rs::lemma_replay_extends, crates/statur-core/src/net.rs::Net::new, crates/statur-core/src/net.rs::Marking::fire, crates/statur-core/src/net.rs::Marking::replay, crates/statur-core/tests/net.rs, models/quint/protocol.qnt::WithdrawTakesBack, models/quint/scenarios.qnt::workflowScenarios, crates/statur-compiler/tests/translate.rs::the_first_timer_withdraws_the_others |
| NET-011 | net.md | proven | crates/statur-core/src/proofs.rs::lemma_reset_places, crates/statur-core/src/proofs.rs::lemma_reset_shrinks, crates/statur-core/src/proofs.rs::lemma_reset_ids, crates/statur-core/src/proofs.rs::lemma_fire_without_reset, crates/statur-core/src/proofs.rs::lemma_replay_extends, crates/statur-core/tests/net.rs |
| NET-012 | net.md | open | - |
| TRANS-001 | translation.md | tested | crates/statur-store/tests/deploy.rs, crates/statur-compiler/src/translate.rs, crates/statur-compiler/tests/translate.rs::places_and_transitions_are_named_after_their_nodes, crates/statur-compiler/tests/translate.rs::a_call_keeps_its_names |
| TRANS-002 | translation.md | open | crates/statur-store/tests/deploy.rs, crates/statur-store/tests/differential.rs, crates/statur-store/tests/crash.rs, crates/statur-compiler/tests/translate.rs::the_examples_compile_and_deploy |
| TRANS-003 | translation.md | tested | crates/statur-compiler/src/translate.rs, crates/statur-compiler/tests/translate.rs::an_exclusive_split_takes_the_edge_of_its_condition, crates/statur-compiler/tests/translate.rs::exclusive_conditions_apply_in_file_order, crates/statur-compiler/tests/translate.rs::conditions_compare_enum_values |
| TRANS-004 | translation.md | open | - |
| TRANS-005 | translation.md | open | - |
| TRANS-006 | translation.md | open | - |
| TRANS-007 | translation.md | open | - |
| TRANS-008 | translation.md | open | crates/statur-compiler/src/translate.rs, crates/statur-compiler/tests/translate.rs::a_sequence_runs_to_its_end, crates/statur-compiler/tests/translate.rs::edges_from_the_start_node_start_parallel_branches, crates/statur-compiler/tests/translate.rs::several_incoming_edges_get_one_transition_each, crates/statur-compiler/tests/diagnostics.rs::flow_start_end, crates/statur-compiler/tests/diagnostics.rs::flow_orphan |
| TRANS-009 | translation.md | open | crates/statur-compiler/src/translate.rs, crates/statur-compiler/tests/translate.rs::a_sequence_runs_to_its_end, crates/statur-compiler/tests/translate.rs::every_task_kind_is_an_effect, crates/statur-compiler/tests/translate.rs::effects_take_their_settings_from_the_task_the_process_and_the_defaults, crates/statur-compiler/tests/translate.rs::several_incoming_edges_get_one_transition_each |
| TRANS-010 | translation.md | open | crates/statur-compiler/src/translate.rs, crates/statur-compiler/tests/translate.rs::a_failed_task_leaves_the_instance_stuck |
| TRANS-011 | translation.md | open | crates/statur-compiler/src/translate.rs, crates/statur-compiler/tests/translate.rs::a_parallel_split_and_join |
| TRANS-012 | translation.md | tested | crates/statur-compiler/src/translate.rs, crates/statur-compiler/tests/translate.rs::a_cycle_through_exclusive_gateways, crates/statur-compiler/tests/translate.rs::a_standard_loop_tests_after_each_run |
| TRANS-013 | translation.md | open | crates/statur-compiler/src/translate.rs, crates/statur-compiler/tests/translate.rs::a_timer_catch_waits_for_its_timer, crates/statur-compiler/tests/translate.rs::message_catches_share_the_place_of_their_name, crates/statur-compiler/tests/translate.rs::several_incoming_edges_get_one_transition_each |
| TRANS-014 | translation.md | open | crates/statur-compiler/src/translate.rs, crates/statur-compiler/tests/translate.rs::an_event_based_gateway_takes_the_timer_when_no_message_comes, crates/statur-compiler/tests/translate.rs::the_first_timer_withdraws_the_others, crates/statur-compiler/tests/translate.rs::several_incoming_edges_get_one_transition_each, crates/statur-compiler/tests/diagnostics.rs::eventgw_target |
| TRANS-015 | translation.md | open | crates/statur-compiler/src/translate.rs, crates/statur-compiler/tests/translate.rs::an_embedded_sub_process_runs_in_place, crates/statur-compiler/tests/translate.rs::a_standard_loop_tests_after_each_run |
| TRANS-016 | translation.md | open | crates/statur-compiler/tests/diagnostics.rs::call_missing, crates/statur-compiler/tests/diagnostics.rs::call_data, crates/statur-compiler/src/translate.rs, crates/statur-compiler/tests/translate.rs::a_call_activity_copies_its_data_in_and_out, crates/statur-compiler/tests/translate.rs::a_call_starts_from_unset_variables, crates/statur-compiler/tests/translate.rs::messages_agree_after_the_naming_of_calls, crates/statur-compiler/tests/translate.rs::a_call_keeps_its_names, crates/statur-compiler/tests/diagnostics.rs::msg_target, crates/statur-compiler/tests/diagnostics.rs::message_start_name |
| TRANS-017 | translation.md | open | - |
| TRANS-018 | translation.md | open | - |
| TRANS-019 | translation.md | open | - |
| TRANS-020 | translation.md | open | - |
| TRANS-021 | translation.md | open | - |
| TRANS-022 | translation.md | open | - |
| TRANS-023 | translation.md | open | - |
| TRANS-024 | translation.md | open | crates/statur-compiler/tests/diagnostics.rs::msg_target |
| TRANS-025 | translation.md | open | - |
| TRANS-026 | translation.md | open | - |
| TRANS-027 | translation.md | open | - |
| TRANS-028 | translation.md | open | - |
| TRANS-029 | translation.md | open | - |
| TRANS-030 | translation.md | open | - |
| TRANS-031 | translation.md | open | - |
| TRANS-032 | translation.md | open | - |
| TRANS-033 | translation.md | open | - |
| EXEC-001 | execution.md | open | crates/statur-store/src/exec.rs, crates/statur-store/tests/deploy.rs, crates/statur-store/tests/differential.rs |
| EXEC-002 | execution.md | open | crates/statur-store/src/exec.rs |
| EXEC-003 | execution.md | tested | crates/statur-store/src/exec.rs, crates/statur-store/tests/exec.rs, crates/statur-shell/src/choice.rs, crates/statur-shell/tests/guards.rs, crates/statur-store/tests/data.rs, crates/statur-store/tests/differential.rs, crates/statur-store/src/driver.rs::check, crates/statur-store/tests/completion.rs, crates/statur-store/tests/deploy.rs |
| EXEC-004 | execution.md | open | crates/statur-store/src/exec.rs, crates/statur-store/tests/exec.rs, crates/statur-store/tests/differential.rs |
| EXEC-005 | execution.md | tested | crates/statur-store/src/exec.rs, crates/statur-store/tests/exec.rs, crates/statur-store/tests/differential.rs, crates/statur-store/src/driver.rs::check |
| EXEC-006 | execution.md | open | models/quint/protocol.qnt::MessageAcceptedOnce, models/quint/protocol.qnt::OneMessageWaits, models/quint/protocol.qnt::MessageKeptUntilConsumed, models/quint/scenarios.qnt::workflowScenarios |
| EXEC-007 | execution.md | open | crates/statur-store/src/exec.rs, crates/statur-store/tests/exec.rs, crates/statur-store/tests/differential.rs, crates/statur-store/tests/completion.rs, models/quint/protocol.qnt::MessageKeptUntilConsumed, models/quint/protocol.qnt::CompleteMeansQuiet, models/quint/scenarios.qnt::workflowScenarios |
| EXEC-008 | execution.md | open | crates/statur-store/src/exec.rs, crates/statur-store/tests/exec.rs, crates/statur-store/tests/deploy.rs, crates/statur-store/tests/differential.rs |
| EXEC-009 | execution.md | open | - |
| EXEC-010 | execution.md | open | - |
| SOUND-001 | soundness.md | open | crates/statur-check/src/lib.rs, crates/statur-check/tests/model_check.rs::the_report_is_deterministic, crates/statur-check/tests/model_check.rs::input_the_check_cannot_take_is_an_error |
| SOUND-002 | soundness.md | open | crates/statur-check/src/explore.rs, crates/statur-check/tests/model_check.rs |
| SOUND-003 | soundness.md | open | crates/statur-check/src/explore.rs, crates/statur-check/tests/model_check.rs::the_environment_answers_effects_and_expires_timers_in_any_order |
| SOUND-004 | soundness.md | open | crates/statur-check/src/guard.rs, crates/statur-check/tests/model_check.rs::control_data_are_exact_and_other_data_are_free, crates/statur-check/tests/model_check.rs::a_control_variable_written_from_unknown_data_takes_every_value, crates/statur-check/tests/model_check.rs::a_guard_on_an_unset_control_variable_is_not_enabled, crates/statur-check/tests/model_check.rs::a_known_write_outside_the_domain_is_not_enabled, crates/statur-check/tests/model_check.rs::every_combination_of_start_values_is_an_initial_state |
| SOUND-005 | soundness.md | open | crates/statur-check/src/properties.rs, crates/statur-check/tests/model_check.rs::an_xor_split_into_an_and_join_is_stuck, crates/statur-check/tests/model_check.rs::a_loop_without_exit_is_stuck, crates/statur-check/tests/model_check.rs::the_counterexample_is_the_shortest_run_to_a_hang |
| SOUND-006 | soundness.md | open | crates/statur-check/src/properties.rs, crates/statur-check/tests/model_check.rs::an_and_split_into_an_xor_merge_is_unsafe, crates/statur-check/tests/model_check.rs::two_tokens_in_a_place_are_a_finding, crates/statur-check/tests/model_check.rs::an_unsafe_state_and_a_hang_are_both_findings |
| SOUND-007 | soundness.md | tested | crates/statur-check/src/properties.rs, crates/statur-check/tests/model_check.rs::an_xor_split_into_an_and_join_is_stuck, crates/statur-check/tests/model_check.rs::control_data_are_exact_and_other_data_are_free |
| SOUND-008 | soundness.md | tested | crates/statur-check/src/properties.rs, crates/statur-check/tests/model_check.rs::the_budget_makes_verdicts_unknown_and_keeps_certain_findings, crates/statur-check/tests/model_check.rs::a_budget_that_just_suffices_decides, crates/statur-check/tests/model_check.rs::an_and_split_into_an_xor_merge_is_unsafe, crates/statur-check/tests/model_check.rs::a_small_budget_decides_nothing |
| SOUND-009 | soundness.md | open | crates/statur-check/src/config.rs, crates/statur-check/tests/model_check.rs::the_budget_makes_verdicts_unknown_and_keeps_certain_findings |
| SOUND-010 | soundness.md | open | crates/statur-check/src/config.rs, crates/statur-check/tests/model_check.rs::a_skipped_property_is_not_checked |
| SOUND-011 | soundness.md | open | crates/statur-check/src/explore.rs, crates/statur-check/tests/model_check.rs::an_xor_split_into_an_and_join_is_stuck, crates/statur-check/tests/model_check.rs::a_counterexample_records_its_start_data |
| SOUND-012 | soundness.md | open | crates/statur-check/src/report.rs, crates/statur-check/tests/model_check.rs::the_report_names_assumptions_properties_and_text, crates/statur-check/tests/model_check.rs::the_report_is_deterministic |
| SOUND-013 | soundness.md | open | - |
| SOUND-014 | soundness.md | open | crates/statur-check/src/config.rs, crates/statur-check/tests/model_check.rs::the_report_names_assumptions_properties_and_text |
| LANG-001 | notation.md | open | crates/statur-compiler/tests/diagnostics.rs::eventgw_target, crates/statur-compiler/tests/diagnostics.rs::id_dup, crates/statur-compiler/tests/diagnostics.rs::attr, crates/statur-compiler/tests/diagnostics.rs::empty_message_name |
| LANG-002 | notation.md | open | crates/statur-compiler/src/expr.rs, crates/statur-compiler/tests/diagnostics.rs::expr_type, crates/statur-check/src/guard.rs |
| LANG-003 | notation.md | tested | crates/statur-compiler/src/diagram.rs, crates/statur-compiler/tests/diagram.rs, scripts/diagrams.sh, examples/README.md |
| LANG-004 | notation.md | tested | crates/statur-compiler/tests/diagnostics.rs::gateway_mixed |
| LANG-005 | notation.md | open | crates/statur-compiler/src/check.rs::exhaustive, crates/statur-compiler/tests/diagnostics.rs::xor_without_default, crates/statur-compiler/tests/diagnostics.rs::edge_cond |
| LANG-006 | notation.md | tested | crates/statur-compiler/tests/diagnostics.rs::flow_cross_scope |
| LANG-007 | notation.md | tested | crates/statur-compiler/src/diag.rs, crates/statur-compiler/tests/diagnostics.rs::every_diagnostic_has_code_file_line_sentence_and_hint, crates/statur-compiler/tests/diagnostics.rs::several_diagnostics_per_run, crates/statur-compiler/tests/examples.rs::staturc_checks_files |
| LANG-008 | notation.md | tested | crates/statur-compiler/tests/diagnostics.rs::call_cycle |
| LANG-009 | notation.md | open | crates/statur-compiler/tests/diagnostics.rs::duration, crates/statur-compiler/tests/diagnostics.rs::attr, crates/statur-compiler/tests/translate.rs::effects_take_their_settings_from_the_task_the_process_and_the_defaults |
| LANG-010 | notation.md | tested | crates/statur-compiler/src/graph.rs, crates/statur-compiler/src/diagram.rs, crates/statur-compiler/tests/examples.rs::examples_round_trip, crates/statur-compiler/tests/examples.rs::whole_grammar_round_trips, crates/statur-compiler/tests/diagnostics.rs::syntax, crates/statur-compiler/tests/diagnostics.rs::node_unknown, crates/statur-compiler/tests/examples.rs::checks_work_on_graphs, crates/statur-compiler/tests/examples.rs::introductory_examples_pass_the_checks, crates/statur-compiler/tests/translate.rs::the_translation_works_on_graphs |
| LANG-011 | notation.md | open | crates/statur-compiler/tests/diagnostics.rs::not_yet, crates/statur-compiler/tests/examples.rs::whole_grammar_round_trips, crates/statur-compiler/tests/examples.rs::drafts_wait_for_their_constructs |
| LANG-012 | notation.md | open | crates/statur-compiler/tests/diagnostics.rs::block_split, crates/statur-compiler/tests/diagnostics.rs::eventgw_parallel, crates/statur-compiler/tests/diagnostics.rs::start_many, crates/statur-compiler/tests/diagnostics.rs::start_missing, crates/statur-compiler/tests/diagnostics.rs::flow_dangling, crates/statur-compiler/tests/diagnostics.rs::loop_out, crates/statur-compiler/tests/examples.rs::introductory_examples_pass_the_checks, crates/statur-compiler/tests/diagnostics.rs::flow_start_end, crates/statur-compiler/tests/diagnostics.rs::flow_orphan |
| LANG-013 | notation.md | open | - |
| LANG-014 | notation.md | open | - |
| LANG-015 | notation.md | open | - |
| LANG-016 | notation.md | open | crates/statur-compiler/tests/examples.rs::whole_grammar_round_trips, crates/statur-compiler/tests/diagnostics.rs::not_yet, crates/statur-compiler/tests/diagnostics.rs::corr_type, crates/statur-compiler/tests/diagnostics.rs::corr_many, crates/statur-compiler/tests/diagnostics.rs::corr_write |
| LANG-017 | notation.md | open | crates/statur-compiler/tests/examples.rs::whole_grammar_round_trips, crates/statur-compiler/tests/diagnostics.rs::not_yet, crates/statur-compiler/tests/diagnostics.rs::message_attributes, crates/statur-compiler/tests/diagnostics.rs::msg_target, crates/statur-compiler/tests/diagnostics.rs::msg_key, crates/statur-compiler/tests/diagnostics.rs::msg_data, crates/statur-compiler/tests/examples.rs::drafts_wait_for_their_constructs |
| LANG-018 | notation.md | open | crates/statur-compiler/tests/examples.rs::whole_grammar_round_trips, crates/statur-compiler/tests/diagnostics.rs::not_yet, crates/statur-compiler/tests/diagnostics.rs::corr_write, crates/statur-compiler/tests/diagnostics.rs::corr_missing, crates/statur-compiler/tests/diagnostics.rs::message_start_name |
| LANG-019 | notation.md | open | - |
| LANG-020 | notation.md | open | - |
| LANG-021 | notation.md | open | - |
