// -*- mode: Bluespec; -*-
/**
 * Mutants of the protocol model: each module enables one deliberate defect.
 * mutations.txt names the property each one must violate; check.sh runs them.
 * Generated from checks.qnt and mutations.txt by gen-mutants.py; do not edit.
 */

module full_no_version_check {
  import protocol(
    INSTANCES = Set("a", "b"),
    WORKERS = Set(1, 2),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 2,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 2,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    BUGS = Set("no_version_check")
  ).* from "./protocol"
}

module effects_no_version_check {
  import protocol(
    INSTANCES = Set("a"),
    WORKERS = Set(1, 2),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 2,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    BUGS = Set("no_version_check")
  ).* from "./protocol"
}

module full_dispatch_before_commit {
  import protocol(
    INSTANCES = Set("a", "b"),
    WORKERS = Set(1, 2),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 2,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 2,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    BUGS = Set("dispatch_before_commit")
  ).* from "./protocol"
}

module effects_dispatch_before_commit {
  import protocol(
    INSTANCES = Set("a"),
    WORKERS = Set(1, 2),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 2,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    BUGS = Set("dispatch_before_commit")
  ).* from "./protocol"
}

module full_reply_after_store_error {
  import protocol(
    INSTANCES = Set("a", "b"),
    WORKERS = Set(1, 2),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 2,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 2,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    BUGS = Set("reply_after_store_error")
  ).* from "./protocol"
}

module effects_reply_after_store_error {
  import protocol(
    INSTANCES = Set("a"),
    WORKERS = Set(1, 2),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 2,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    BUGS = Set("reply_after_store_error")
  ).* from "./protocol"
}

module full_accept_stale_result {
  import protocol(
    INSTANCES = Set("a", "b"),
    WORKERS = Set(1, 2),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 2,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 2,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    BUGS = Set("accept_stale_result")
  ).* from "./protocol"
}

module effects_accept_stale_result {
  import protocol(
    INSTANCES = Set("a"),
    WORKERS = Set(1, 2),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 2,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    BUGS = Set("accept_stale_result")
  ).* from "./protocol"
}

module full_accept_duplicate_result {
  import protocol(
    INSTANCES = Set("a", "b"),
    WORKERS = Set(1, 2),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 2,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 2,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    BUGS = Set("accept_duplicate_result")
  ).* from "./protocol"
}

module effects_accept_duplicate_result {
  import protocol(
    INSTANCES = Set("a"),
    WORKERS = Set(1, 2),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 2,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    BUGS = Set("accept_duplicate_result")
  ).* from "./protocol"
}

module full_unbounded_retry {
  import protocol(
    INSTANCES = Set("a", "b"),
    WORKERS = Set(1, 2),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 2,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 2,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    BUGS = Set("unbounded_retry")
  ).* from "./protocol"
}

module effects_unbounded_retry {
  import protocol(
    INSTANCES = Set("a"),
    WORKERS = Set(1, 2),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 2,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    BUGS = Set("unbounded_retry")
  ).* from "./protocol"
}

module full_restart_skips_leased {
  import protocol(
    INSTANCES = Set("a", "b"),
    WORKERS = Set(1, 2),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 2,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 2,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    BUGS = Set("restart_skips_leased")
  ).* from "./protocol"
}

module effects_restart_skips_leased {
  import protocol(
    INSTANCES = Set("a"),
    WORKERS = Set(1, 2),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 2,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    BUGS = Set("restart_skips_leased")
  ).* from "./protocol"
}

module full_new_id_on_retry {
  import protocol(
    INSTANCES = Set("a", "b"),
    WORKERS = Set(1, 2),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 2,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 2,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    BUGS = Set("new_id_on_retry")
  ).* from "./protocol"
}

module effects_new_id_on_retry {
  import protocol(
    INSTANCES = Set("a"),
    WORKERS = Set(1, 2),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 2,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    BUGS = Set("new_id_on_retry")
  ).* from "./protocol"
}

module full_consume_any {
  import protocol(
    INSTANCES = Set("a", "b"),
    WORKERS = Set(1, 2),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 2,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 2,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    BUGS = Set("consume_any")
  ).* from "./protocol"
}

module messages_consume_any {
  import protocol(
    INSTANCES = Set("a", "b"),
    WORKERS = Set(1),
    MAX_EFFECTS = 0,
    MAX_MESSAGES = 2,
    MAX_TIMERS = 0,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 1,
    LEASE = 1,
    MAX_REPORTS = 1,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    BUGS = Set("consume_any")
  ).* from "./protocol"
}

module full_timer_early {
  import protocol(
    INSTANCES = Set("a", "b"),
    WORKERS = Set(1, 2),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 2,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 2,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    BUGS = Set("timer_early")
  ).* from "./protocol"
}

module effects_timer_early {
  import protocol(
    INSTANCES = Set("a"),
    WORKERS = Set(1, 2),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 2,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    BUGS = Set("timer_early")
  ).* from "./protocol"
}

module full_complete_with_open_entry {
  import protocol(
    INSTANCES = Set("a", "b"),
    WORKERS = Set(1, 2),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 2,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 2,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    BUGS = Set("complete_with_open_entry")
  ).* from "./protocol"
}

module effects_complete_with_open_entry {
  import protocol(
    INSTANCES = Set("a"),
    WORKERS = Set(1, 2),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 2,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    BUGS = Set("complete_with_open_entry")
  ).* from "./protocol"
}

module full_lose_last_commit {
  import protocol(
    INSTANCES = Set("a", "b"),
    WORKERS = Set(1, 2),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 2,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 2,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    BUGS = Set("lose_last_commit")
  ).* from "./protocol"
}

module effects_lose_last_commit {
  import protocol(
    INSTANCES = Set("a"),
    WORKERS = Set(1, 2),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 2,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    BUGS = Set("lose_last_commit")
  ).* from "./protocol"
}

module full_inbox_unjournaled {
  import protocol(
    INSTANCES = Set("a", "b"),
    WORKERS = Set(1, 2),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 2,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 2,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    BUGS = Set("inbox_unjournaled")
  ).* from "./protocol"
}

module effects_inbox_unjournaled {
  import protocol(
    INSTANCES = Set("a"),
    WORKERS = Set(1, 2),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 2,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    BUGS = Set("inbox_unjournaled")
  ).* from "./protocol"
}

module full_close_before_deliver {
  import protocol(
    INSTANCES = Set("a", "b"),
    WORKERS = Set(1, 2),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 2,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 2,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    BUGS = Set("close_before_deliver")
  ).* from "./protocol"
}

module messages_close_before_deliver {
  import protocol(
    INSTANCES = Set("a", "b"),
    WORKERS = Set(1),
    MAX_EFFECTS = 0,
    MAX_MESSAGES = 2,
    MAX_TIMERS = 0,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 1,
    LEASE = 1,
    MAX_REPORTS = 1,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    BUGS = Set("close_before_deliver")
  ).* from "./protocol"
}

module full_no_dedup {
  import protocol(
    INSTANCES = Set("a", "b"),
    WORKERS = Set(1, 2),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 2,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 2,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    BUGS = Set("no_dedup")
  ).* from "./protocol"
}

module messages_no_dedup {
  import protocol(
    INSTANCES = Set("a", "b"),
    WORKERS = Set(1),
    MAX_EFFECTS = 0,
    MAX_MESSAGES = 2,
    MAX_TIMERS = 0,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 1,
    LEASE = 1,
    MAX_REPORTS = 1,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    BUGS = Set("no_dedup")
  ).* from "./protocol"
}

module full_no_order_check {
  import protocol(
    INSTANCES = Set("a", "b"),
    WORKERS = Set(1, 2),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 2,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 2,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    BUGS = Set("no_order_check")
  ).* from "./protocol"
}

module messages_no_order_check {
  import protocol(
    INSTANCES = Set("a", "b"),
    WORKERS = Set(1),
    MAX_EFFECTS = 0,
    MAX_MESSAGES = 2,
    MAX_TIMERS = 0,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 1,
    LEASE = 1,
    MAX_REPORTS = 1,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    BUGS = Set("no_order_check")
  ).* from "./protocol"
}

module full_no_restart_scan {
  import protocol(
    INSTANCES = Set("a", "b"),
    WORKERS = Set(1, 2),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 2,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 2,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    BUGS = Set("no_restart_scan")
  ).* from "./protocol"
}

module messages_no_restart_scan {
  import protocol(
    INSTANCES = Set("a", "b"),
    WORKERS = Set(1),
    MAX_EFFECTS = 0,
    MAX_MESSAGES = 2,
    MAX_TIMERS = 0,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 1,
    LEASE = 1,
    MAX_REPORTS = 1,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    BUGS = Set("no_restart_scan")
  ).* from "./protocol"
}
