// -*- mode: Bluespec; -*-
/**
 * Mutants of the protocol model: each module enables one deliberate defect.
 * mutations.txt names the property each one must violate; check.sh runs them.
 * The modules shell_<name> serve the model-based tests of the shell (traces.sh).
 * Generated from checks.qnt and mutations.txt by gen-mutants.py; do not edit.
 */

module effects_no_version_check {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set("a"),
    SENDERS = Set("a"),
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
    WITHDRAW_PLACES = Set(),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set(),
    EXTERNAL = Set(),
    MAX_SENDS = 0,
    MAX_CATCHES = 0,
    BUGS = Set("no_version_check")
  ).* from "./protocol"
}

module shell_no_version_check {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set("a"),
    SENDERS = Set("a"),
    WORKERS = Set(1),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 2,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    WITHDRAW_PLACES = Set("results", "timers"),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set("pay"),
    EXTERNAL = Set(("pay", 0), ("pay", 1)),
    MAX_SENDS = 2,
    MAX_CATCHES = 1,
    BUGS = Set("no_version_check")
  ).* from "./protocol"
}

module effects_dispatch_before_commit {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set("a"),
    SENDERS = Set("a"),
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
    WITHDRAW_PLACES = Set(),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set(),
    EXTERNAL = Set(),
    MAX_SENDS = 0,
    MAX_CATCHES = 0,
    BUGS = Set("dispatch_before_commit")
  ).* from "./protocol"
}

module shell_dispatch_before_commit {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set("a"),
    SENDERS = Set("a"),
    WORKERS = Set(1),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 2,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    WITHDRAW_PLACES = Set("results", "timers"),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set("pay"),
    EXTERNAL = Set(("pay", 0), ("pay", 1)),
    MAX_SENDS = 2,
    MAX_CATCHES = 1,
    BUGS = Set("dispatch_before_commit")
  ).* from "./protocol"
}

module effects_reply_after_store_error {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set("a"),
    SENDERS = Set("a"),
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
    WITHDRAW_PLACES = Set(),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set(),
    EXTERNAL = Set(),
    MAX_SENDS = 0,
    MAX_CATCHES = 0,
    BUGS = Set("reply_after_store_error")
  ).* from "./protocol"
}

module shell_reply_after_store_error {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set("a"),
    SENDERS = Set("a"),
    WORKERS = Set(1),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 2,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    WITHDRAW_PLACES = Set("results", "timers"),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set("pay"),
    EXTERNAL = Set(("pay", 0), ("pay", 1)),
    MAX_SENDS = 2,
    MAX_CATCHES = 1,
    BUGS = Set("reply_after_store_error")
  ).* from "./protocol"
}

module effects_accept_stale_result {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set("a"),
    SENDERS = Set("a"),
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
    WITHDRAW_PLACES = Set(),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set(),
    EXTERNAL = Set(),
    MAX_SENDS = 0,
    MAX_CATCHES = 0,
    BUGS = Set("accept_stale_result")
  ).* from "./protocol"
}

module shell_accept_stale_result {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set("a"),
    SENDERS = Set("a"),
    WORKERS = Set(1),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 2,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    WITHDRAW_PLACES = Set("results", "timers"),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set("pay"),
    EXTERNAL = Set(("pay", 0), ("pay", 1)),
    MAX_SENDS = 2,
    MAX_CATCHES = 1,
    BUGS = Set("accept_stale_result")
  ).* from "./protocol"
}

module effects_accept_duplicate_result {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set("a"),
    SENDERS = Set("a"),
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
    WITHDRAW_PLACES = Set(),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set(),
    EXTERNAL = Set(),
    MAX_SENDS = 0,
    MAX_CATCHES = 0,
    BUGS = Set("accept_duplicate_result")
  ).* from "./protocol"
}

module shell_accept_duplicate_result {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set("a"),
    SENDERS = Set("a"),
    WORKERS = Set(1),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 2,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    WITHDRAW_PLACES = Set("results", "timers"),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set("pay"),
    EXTERNAL = Set(("pay", 0), ("pay", 1)),
    MAX_SENDS = 2,
    MAX_CATCHES = 1,
    BUGS = Set("accept_duplicate_result")
  ).* from "./protocol"
}

module effects_unbounded_retry {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set("a"),
    SENDERS = Set("a"),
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
    WITHDRAW_PLACES = Set(),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set(),
    EXTERNAL = Set(),
    MAX_SENDS = 0,
    MAX_CATCHES = 0,
    BUGS = Set("unbounded_retry")
  ).* from "./protocol"
}

module shell_unbounded_retry {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set("a"),
    SENDERS = Set("a"),
    WORKERS = Set(1),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 2,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    WITHDRAW_PLACES = Set("results", "timers"),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set("pay"),
    EXTERNAL = Set(("pay", 0), ("pay", 1)),
    MAX_SENDS = 2,
    MAX_CATCHES = 1,
    BUGS = Set("unbounded_retry")
  ).* from "./protocol"
}

module effects_restart_skips_leased {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set("a"),
    SENDERS = Set("a"),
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
    WITHDRAW_PLACES = Set(),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set(),
    EXTERNAL = Set(),
    MAX_SENDS = 0,
    MAX_CATCHES = 0,
    BUGS = Set("restart_skips_leased")
  ).* from "./protocol"
}

module shell_restart_skips_leased {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set("a"),
    SENDERS = Set("a"),
    WORKERS = Set(1),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 2,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    WITHDRAW_PLACES = Set("results", "timers"),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set("pay"),
    EXTERNAL = Set(("pay", 0), ("pay", 1)),
    MAX_SENDS = 2,
    MAX_CATCHES = 1,
    BUGS = Set("restart_skips_leased")
  ).* from "./protocol"
}

module effects_new_id_on_retry {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set("a"),
    SENDERS = Set("a"),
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
    WITHDRAW_PLACES = Set(),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set(),
    EXTERNAL = Set(),
    MAX_SENDS = 0,
    MAX_CATCHES = 0,
    BUGS = Set("new_id_on_retry")
  ).* from "./protocol"
}

module shell_new_id_on_retry {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set("a"),
    SENDERS = Set("a"),
    WORKERS = Set(1),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 2,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    WITHDRAW_PLACES = Set("results", "timers"),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set("pay"),
    EXTERNAL = Set(("pay", 0), ("pay", 1)),
    MAX_SENDS = 2,
    MAX_CATCHES = 1,
    BUGS = Set("new_id_on_retry")
  ).* from "./protocol"
}

module messages_consume_any {
  import protocol(
    INSTANCES = Set("a", "b"),
    EFFECT_INSTANCES = Set("a", "b"),
    SENDERS = Set("a", "b"),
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
    WITHDRAW_PLACES = Set(),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set(),
    EXTERNAL = Set(),
    MAX_SENDS = 0,
    MAX_CATCHES = 0,
    BUGS = Set("consume_any")
  ).* from "./protocol"
}

module effects_timer_early {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set("a"),
    SENDERS = Set("a"),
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
    WITHDRAW_PLACES = Set(),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set(),
    EXTERNAL = Set(),
    MAX_SENDS = 0,
    MAX_CATCHES = 0,
    BUGS = Set("timer_early")
  ).* from "./protocol"
}

module shell_timer_early {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set("a"),
    SENDERS = Set("a"),
    WORKERS = Set(1),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 2,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    WITHDRAW_PLACES = Set("results", "timers"),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set("pay"),
    EXTERNAL = Set(("pay", 0), ("pay", 1)),
    MAX_SENDS = 2,
    MAX_CATCHES = 1,
    BUGS = Set("timer_early")
  ).* from "./protocol"
}

module effects_complete_with_open_entry {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set("a"),
    SENDERS = Set("a"),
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
    WITHDRAW_PLACES = Set(),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set(),
    EXTERNAL = Set(),
    MAX_SENDS = 0,
    MAX_CATCHES = 0,
    BUGS = Set("complete_with_open_entry")
  ).* from "./protocol"
}

module shell_complete_with_open_entry {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set("a"),
    SENDERS = Set("a"),
    WORKERS = Set(1),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 2,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    WITHDRAW_PLACES = Set("results", "timers"),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set("pay"),
    EXTERNAL = Set(("pay", 0), ("pay", 1)),
    MAX_SENDS = 2,
    MAX_CATCHES = 1,
    BUGS = Set("complete_with_open_entry")
  ).* from "./protocol"
}

module effects_lose_last_commit {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set("a"),
    SENDERS = Set("a"),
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
    WITHDRAW_PLACES = Set(),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set(),
    EXTERNAL = Set(),
    MAX_SENDS = 0,
    MAX_CATCHES = 0,
    BUGS = Set("lose_last_commit")
  ).* from "./protocol"
}

module shell_lose_last_commit {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set("a"),
    SENDERS = Set("a"),
    WORKERS = Set(1),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 2,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    WITHDRAW_PLACES = Set("results", "timers"),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set("pay"),
    EXTERNAL = Set(("pay", 0), ("pay", 1)),
    MAX_SENDS = 2,
    MAX_CATCHES = 1,
    BUGS = Set("lose_last_commit")
  ).* from "./protocol"
}

module effects_inbox_unjournaled {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set("a"),
    SENDERS = Set("a"),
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
    WITHDRAW_PLACES = Set(),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set(),
    EXTERNAL = Set(),
    MAX_SENDS = 0,
    MAX_CATCHES = 0,
    BUGS = Set("inbox_unjournaled")
  ).* from "./protocol"
}

module shell_inbox_unjournaled {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set("a"),
    SENDERS = Set("a"),
    WORKERS = Set(1),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 2,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    WITHDRAW_PLACES = Set("results", "timers"),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set("pay"),
    EXTERNAL = Set(("pay", 0), ("pay", 1)),
    MAX_SENDS = 2,
    MAX_CATCHES = 1,
    BUGS = Set("inbox_unjournaled")
  ).* from "./protocol"
}

module messages_close_before_deliver {
  import protocol(
    INSTANCES = Set("a", "b"),
    EFFECT_INSTANCES = Set("a", "b"),
    SENDERS = Set("a", "b"),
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
    WITHDRAW_PLACES = Set(),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set(),
    EXTERNAL = Set(),
    MAX_SENDS = 0,
    MAX_CATCHES = 0,
    BUGS = Set("close_before_deliver")
  ).* from "./protocol"
}

module messages_no_dedup {
  import protocol(
    INSTANCES = Set("a", "b"),
    EFFECT_INSTANCES = Set("a", "b"),
    SENDERS = Set("a", "b"),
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
    WITHDRAW_PLACES = Set(),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set(),
    EXTERNAL = Set(),
    MAX_SENDS = 0,
    MAX_CATCHES = 0,
    BUGS = Set("no_dedup")
  ).* from "./protocol"
}

module messages_no_order_check {
  import protocol(
    INSTANCES = Set("a", "b"),
    EFFECT_INSTANCES = Set("a", "b"),
    SENDERS = Set("a", "b"),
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
    WITHDRAW_PLACES = Set(),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set(),
    EXTERNAL = Set(),
    MAX_SENDS = 0,
    MAX_CATCHES = 0,
    BUGS = Set("no_order_check")
  ).* from "./protocol"
}

module messages_no_restart_scan {
  import protocol(
    INSTANCES = Set("a", "b"),
    EFFECT_INSTANCES = Set("a", "b"),
    SENDERS = Set("a", "b"),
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
    WITHDRAW_PLACES = Set(),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set(),
    EXTERNAL = Set(),
    MAX_SENDS = 0,
    MAX_CATCHES = 0,
    BUGS = Set("no_restart_scan")
  ).* from "./protocol"
}

module effects_reply_before_commit {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set("a"),
    SENDERS = Set("a"),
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
    WITHDRAW_PLACES = Set(),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set(),
    EXTERNAL = Set(),
    MAX_SENDS = 0,
    MAX_CATCHES = 0,
    BUGS = Set("reply_before_commit")
  ).* from "./protocol"
}

module shell_reply_before_commit {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set("a"),
    SENDERS = Set("a"),
    WORKERS = Set(1),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 2,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    WITHDRAW_PLACES = Set("results", "timers"),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set("pay"),
    EXTERNAL = Set(("pay", 0), ("pay", 1)),
    MAX_SENDS = 2,
    MAX_CATCHES = 1,
    BUGS = Set("reply_before_commit")
  ).* from "./protocol"
}

module effects_dispatch_before_lease {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set("a"),
    SENDERS = Set("a"),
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
    WITHDRAW_PLACES = Set(),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set(),
    EXTERNAL = Set(),
    MAX_SENDS = 0,
    MAX_CATCHES = 0,
    BUGS = Set("dispatch_before_lease")
  ).* from "./protocol"
}

module shell_dispatch_before_lease {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set("a"),
    SENDERS = Set("a"),
    WORKERS = Set(1),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 2,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    WITHDRAW_PLACES = Set("results", "timers"),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set("pay"),
    EXTERNAL = Set(("pay", 0), ("pay", 1)),
    MAX_SENDS = 2,
    MAX_CATCHES = 1,
    BUGS = Set("dispatch_before_lease")
  ).* from "./protocol"
}

module effects_check_then_clear {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set("a"),
    SENDERS = Set("a"),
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
    WITHDRAW_PLACES = Set(),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set(),
    EXTERNAL = Set(),
    MAX_SENDS = 0,
    MAX_CATCHES = 0,
    BUGS = Set("check_then_clear")
  ).* from "./protocol"
}

module shell_check_then_clear {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set("a"),
    SENDERS = Set("a"),
    WORKERS = Set(1),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 2,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    WITHDRAW_PLACES = Set("results", "timers"),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set("pay"),
    EXTERNAL = Set(("pay", 0), ("pay", 1)),
    MAX_SENDS = 2,
    MAX_CATCHES = 1,
    BUGS = Set("check_then_clear")
  ).* from "./protocol"
}

module effects_discard_on_conflict {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set("a"),
    SENDERS = Set("a"),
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
    WITHDRAW_PLACES = Set(),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set(),
    EXTERNAL = Set(),
    MAX_SENDS = 0,
    MAX_CATCHES = 0,
    BUGS = Set("discard_on_conflict")
  ).* from "./protocol"
}

module shell_discard_on_conflict {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set("a"),
    SENDERS = Set("a"),
    WORKERS = Set(1),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 2,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    WITHDRAW_PLACES = Set("results", "timers"),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set("pay"),
    EXTERNAL = Set(("pay", 0), ("pay", 1)),
    MAX_SENDS = 2,
    MAX_CATCHES = 1,
    BUGS = Set("discard_on_conflict")
  ).* from "./protocol"
}

module effects_hold_back_last {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set("a"),
    SENDERS = Set("a"),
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
    WITHDRAW_PLACES = Set(),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set(),
    EXTERNAL = Set(),
    MAX_SENDS = 0,
    MAX_CATCHES = 0,
    BUGS = Set("hold_back_last")
  ).* from "./protocol"
}

module shell_hold_back_last {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set("a"),
    SENDERS = Set("a"),
    WORKERS = Set(1),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 2,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    WITHDRAW_PLACES = Set("results", "timers"),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set("pay"),
    EXTERNAL = Set(("pay", 0), ("pay", 1)),
    MAX_SENDS = 2,
    MAX_CATCHES = 1,
    BUGS = Set("hold_back_last")
  ).* from "./protocol"
}

module mixed_close_without_hint {
  import protocol(
    INSTANCES = Set("a", "b"),
    EFFECT_INSTANCES = Set("a"),
    SENDERS = Set("a"),
    WORKERS = Set(1, 2),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 2,
    MAX_TIMERS = 0,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 1,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 0,
    WITHDRAW_PLACES = Set(),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set(),
    EXTERNAL = Set(),
    MAX_SENDS = 0,
    MAX_CATCHES = 0,
    BUGS = Set("close_without_hint")
  ).* from "./protocol"
}

module withdraw_withdraw_keeps_entries {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set("a"),
    SENDERS = Set("a"),
    WORKERS = Set(1),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 1,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    WITHDRAW_PLACES = Set("results", "timers"),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set(),
    EXTERNAL = Set(),
    MAX_SENDS = 0,
    MAX_CATCHES = 0,
    BUGS = Set("withdraw_keeps_entries")
  ).* from "./protocol"
}

module shell_withdraw_keeps_entries {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set("a"),
    SENDERS = Set("a"),
    WORKERS = Set(1),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 2,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    WITHDRAW_PLACES = Set("results", "timers"),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set("pay"),
    EXTERNAL = Set(("pay", 0), ("pay", 1)),
    MAX_SENDS = 2,
    MAX_CATCHES = 1,
    BUGS = Set("withdraw_keeps_entries")
  ).* from "./protocol"
}

module withdraw_timer_after_withdraw {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set("a"),
    SENDERS = Set("a"),
    WORKERS = Set(1),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 1,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    WITHDRAW_PLACES = Set("results", "timers"),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set(),
    EXTERNAL = Set(),
    MAX_SENDS = 0,
    MAX_CATCHES = 0,
    BUGS = Set("timer_after_withdraw")
  ).* from "./protocol"
}

module shell_timer_after_withdraw {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set("a"),
    SENDERS = Set("a"),
    WORKERS = Set(1),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 2,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    WITHDRAW_PLACES = Set("results", "timers"),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set("pay"),
    EXTERNAL = Set(("pay", 0), ("pay", 1)),
    MAX_SENDS = 2,
    MAX_CATCHES = 1,
    BUGS = Set("timer_after_withdraw")
  ).* from "./protocol"
}

module gateway_no_message_dedup {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set(),
    SENDERS = Set("a"),
    WORKERS = Set(1),
    MAX_EFFECTS = 0,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 1,
    LEASE = 1,
    MAX_REPORTS = 1,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    WITHDRAW_PLACES = Set("timers"),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set("pay"),
    EXTERNAL = Set(("pay", 0), ("pay", 1)),
    MAX_SENDS = 2,
    MAX_CATCHES = 1,
    BUGS = Set("no_message_dedup")
  ).* from "./protocol"
}

module shell_no_message_dedup {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set("a"),
    SENDERS = Set("a"),
    WORKERS = Set(1),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 2,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    WITHDRAW_PLACES = Set("results", "timers"),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set("pay"),
    EXTERNAL = Set(("pay", 0), ("pay", 1)),
    MAX_SENDS = 2,
    MAX_CATCHES = 1,
    BUGS = Set("no_message_dedup")
  ).* from "./protocol"
}

module gateway_dedup_in_memory {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set(),
    SENDERS = Set("a"),
    WORKERS = Set(1),
    MAX_EFFECTS = 0,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 1,
    LEASE = 1,
    MAX_REPORTS = 1,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    WITHDRAW_PLACES = Set("timers"),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set("pay"),
    EXTERNAL = Set(("pay", 0), ("pay", 1)),
    MAX_SENDS = 2,
    MAX_CATCHES = 1,
    BUGS = Set("dedup_in_memory")
  ).* from "./protocol"
}

module shell_dedup_in_memory {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set("a"),
    SENDERS = Set("a"),
    WORKERS = Set(1),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 2,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    WITHDRAW_PLACES = Set("results", "timers"),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set("pay"),
    EXTERNAL = Set(("pay", 0), ("pay", 1)),
    MAX_SENDS = 2,
    MAX_CATCHES = 1,
    BUGS = Set("dedup_in_memory")
  ).* from "./protocol"
}

module gateway_no_busy_check {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set(),
    SENDERS = Set("a"),
    WORKERS = Set(1),
    MAX_EFFECTS = 0,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 1,
    LEASE = 1,
    MAX_REPORTS = 1,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    WITHDRAW_PLACES = Set("timers"),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set("pay"),
    EXTERNAL = Set(("pay", 0), ("pay", 1)),
    MAX_SENDS = 2,
    MAX_CATCHES = 1,
    BUGS = Set("no_busy_check")
  ).* from "./protocol"
}

module shell_no_busy_check {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set("a"),
    SENDERS = Set("a"),
    WORKERS = Set(1),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 2,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    WITHDRAW_PLACES = Set("results", "timers"),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set("pay"),
    EXTERNAL = Set(("pay", 0), ("pay", 1)),
    MAX_SENDS = 2,
    MAX_CATCHES = 1,
    BUGS = Set("no_busy_check")
  ).* from "./protocol"
}

module gateway_message_after_complete {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set(),
    SENDERS = Set("a"),
    WORKERS = Set(1),
    MAX_EFFECTS = 0,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 1,
    LEASE = 1,
    MAX_REPORTS = 1,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    WITHDRAW_PLACES = Set("timers"),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set("pay"),
    EXTERNAL = Set(("pay", 0), ("pay", 1)),
    MAX_SENDS = 2,
    MAX_CATCHES = 1,
    BUGS = Set("message_after_complete")
  ).* from "./protocol"
}

module shell_message_after_complete {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set("a"),
    SENDERS = Set("a"),
    WORKERS = Set(1),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 2,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    WITHDRAW_PLACES = Set("results", "timers"),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set("pay"),
    EXTERNAL = Set(("pay", 0), ("pay", 1)),
    MAX_SENDS = 2,
    MAX_CATCHES = 1,
    BUGS = Set("message_after_complete")
  ).* from "./protocol"
}

module gateway_complete_drops_messages {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set(),
    SENDERS = Set("a"),
    WORKERS = Set(1),
    MAX_EFFECTS = 0,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 1,
    LEASE = 1,
    MAX_REPORTS = 1,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    WITHDRAW_PLACES = Set("timers"),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set("pay"),
    EXTERNAL = Set(("pay", 0), ("pay", 1)),
    MAX_SENDS = 2,
    MAX_CATCHES = 1,
    BUGS = Set("complete_drops_messages")
  ).* from "./protocol"
}

module shell_complete_drops_messages {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set("a"),
    SENDERS = Set("a"),
    WORKERS = Set(1),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 2,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    WITHDRAW_PLACES = Set("results", "timers"),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set("pay"),
    EXTERNAL = Set(("pay", 0), ("pay", 1)),
    MAX_SENDS = 2,
    MAX_CATCHES = 1,
    BUGS = Set("complete_drops_messages")
  ).* from "./protocol"
}

module gateway_complete_blocked_by_message {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set(),
    SENDERS = Set("a"),
    WORKERS = Set(1),
    MAX_EFFECTS = 0,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 1,
    LEASE = 1,
    MAX_REPORTS = 1,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    WITHDRAW_PLACES = Set("timers"),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set("pay"),
    EXTERNAL = Set(("pay", 0), ("pay", 1)),
    MAX_SENDS = 2,
    MAX_CATCHES = 1,
    BUGS = Set("complete_blocked_by_message")
  ).* from "./protocol"
}

module shell_complete_blocked_by_message {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set("a"),
    SENDERS = Set("a"),
    WORKERS = Set(1),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 2,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    WITHDRAW_PLACES = Set("results", "timers"),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set("pay"),
    EXTERNAL = Set(("pay", 0), ("pay", 1)),
    MAX_SENDS = 2,
    MAX_CATCHES = 1,
    BUGS = Set("complete_blocked_by_message")
  ).* from "./protocol"
}

module gateway_message_without_hint {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set(),
    SENDERS = Set("a"),
    WORKERS = Set(1),
    MAX_EFFECTS = 0,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 1,
    LEASE = 1,
    MAX_REPORTS = 1,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    WITHDRAW_PLACES = Set("timers"),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set("pay"),
    EXTERNAL = Set(("pay", 0), ("pay", 1)),
    MAX_SENDS = 2,
    MAX_CATCHES = 1,
    BUGS = Set("message_without_hint")
  ).* from "./protocol"
}

module shell_message_without_hint {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set("a"),
    SENDERS = Set("a"),
    WORKERS = Set(1),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 2,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    WITHDRAW_PLACES = Set("results", "timers"),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set("pay"),
    EXTERNAL = Set(("pay", 0), ("pay", 1)),
    MAX_SENDS = 2,
    MAX_CATCHES = 1,
    BUGS = Set("message_without_hint")
  ).* from "./protocol"
}

module withdraw_withdraw_closes_all {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set("a"),
    SENDERS = Set("a"),
    WORKERS = Set(1),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 1,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    WITHDRAW_PLACES = Set("results", "timers"),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set(),
    EXTERNAL = Set(),
    MAX_SENDS = 0,
    MAX_CATCHES = 0,
    BUGS = Set("withdraw_closes_all")
  ).* from "./protocol"
}

module shell_withdraw_closes_all {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set("a"),
    SENDERS = Set("a"),
    WORKERS = Set(1),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 2,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    WITHDRAW_PLACES = Set("results", "timers"),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set("pay"),
    EXTERNAL = Set(("pay", 0), ("pay", 1)),
    MAX_SENDS = 2,
    MAX_CATCHES = 1,
    BUGS = Set("withdraw_closes_all")
  ).* from "./protocol"
}

module gateway_busy_answered_as_already {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set(),
    SENDERS = Set("a"),
    WORKERS = Set(1),
    MAX_EFFECTS = 0,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 1,
    LEASE = 1,
    MAX_REPORTS = 1,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    WITHDRAW_PLACES = Set("timers"),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set("pay"),
    EXTERNAL = Set(("pay", 0), ("pay", 1)),
    MAX_SENDS = 2,
    MAX_CATCHES = 1,
    BUGS = Set("busy_answered_as_already")
  ).* from "./protocol"
}

module shell_busy_answered_as_already {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set("a"),
    SENDERS = Set("a"),
    WORKERS = Set(1),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 2,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    WITHDRAW_PLACES = Set("results", "timers"),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set("pay"),
    EXTERNAL = Set(("pay", 0), ("pay", 1)),
    MAX_SENDS = 2,
    MAX_CATCHES = 1,
    BUGS = Set("busy_answered_as_already")
  ).* from "./protocol"
}

module cancel_cancel_keeps_entries {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set("a"),
    SENDERS = Set("a"),
    WORKERS = Set(1),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 1,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 0,
    WITHDRAW_PLACES = Set(),
    CANCEL_PLACES = Set("results", "timers"),
    MESSAGE_NAMES = Set(),
    EXTERNAL = Set(),
    MAX_SENDS = 0,
    MAX_CATCHES = 0,
    BUGS = Set("cancel_keeps_entries")
  ).* from "./protocol"
}

module scope_cancel_closes_all {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set("a"),
    SENDERS = Set("a"),
    WORKERS = Set(1),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 1,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    WITHDRAW_PLACES = Set("timers"),
    CANCEL_PLACES = Set("results"),
    MESSAGE_NAMES = Set(),
    EXTERNAL = Set(),
    MAX_SENDS = 0,
    MAX_CATCHES = 0,
    BUGS = Set("cancel_closes_all")
  ).* from "./protocol"
}

module cancel_cancel_keeps_tokens {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set("a"),
    SENDERS = Set("a"),
    WORKERS = Set(1),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 1,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 0,
    WITHDRAW_PLACES = Set(),
    CANCEL_PLACES = Set("results", "timers"),
    MESSAGE_NAMES = Set(),
    EXTERNAL = Set(),
    MAX_SENDS = 0,
    MAX_CATCHES = 0,
    BUGS = Set("cancel_keeps_tokens")
  ).* from "./protocol"
}

module cancelmsg_cancel_keeps_waiting {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set(),
    SENDERS = Set("a"),
    WORKERS = Set(1),
    MAX_EFFECTS = 0,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 1,
    LEASE = 1,
    MAX_REPORTS = 1,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 0,
    WITHDRAW_PLACES = Set(),
    CANCEL_PLACES = Set("results", "timers"),
    MESSAGE_NAMES = Set("pay"),
    EXTERNAL = Set(("pay", 0)),
    MAX_SENDS = 1,
    MAX_CATCHES = 1,
    BUGS = Set("cancel_keeps_waiting")
  ).* from "./protocol"
}

module cancelmsg_cancel_drops_messages {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set(),
    SENDERS = Set("a"),
    WORKERS = Set(1),
    MAX_EFFECTS = 0,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 1,
    LEASE = 1,
    MAX_REPORTS = 1,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 0,
    WITHDRAW_PLACES = Set(),
    CANCEL_PLACES = Set("results", "timers"),
    MESSAGE_NAMES = Set("pay"),
    EXTERNAL = Set(("pay", 0)),
    MAX_SENDS = 1,
    MAX_CATCHES = 1,
    BUGS = Set("cancel_drops_messages")
  ).* from "./protocol"
}

module cancel_accept_withdrawn_result {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set("a"),
    SENDERS = Set("a"),
    WORKERS = Set(1),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 1,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 0,
    WITHDRAW_PLACES = Set(),
    CANCEL_PLACES = Set("results", "timers"),
    MESSAGE_NAMES = Set(),
    EXTERNAL = Set(),
    MAX_SENDS = 0,
    MAX_CATCHES = 0,
    BUGS = Set("accept_withdrawn_result")
  ).* from "./protocol"
}

module shell_accept_withdrawn_result {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set("a"),
    SENDERS = Set("a"),
    WORKERS = Set(1),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 2,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    WITHDRAW_PLACES = Set("results", "timers"),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set("pay"),
    EXTERNAL = Set(("pay", 0), ("pay", 1)),
    MAX_SENDS = 2,
    MAX_CATCHES = 1,
    BUGS = Set("accept_withdrawn_result")
  ).* from "./protocol"
}

module cancel_lease_after_withdraw {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set("a"),
    SENDERS = Set("a"),
    WORKERS = Set(1),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 1,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 0,
    WITHDRAW_PLACES = Set(),
    CANCEL_PLACES = Set("results", "timers"),
    MESSAGE_NAMES = Set(),
    EXTERNAL = Set(),
    MAX_SENDS = 0,
    MAX_CATCHES = 0,
    BUGS = Set("lease_after_withdraw")
  ).* from "./protocol"
}

module shell_lease_after_withdraw {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set("a"),
    SENDERS = Set("a"),
    WORKERS = Set(1),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 2,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    WITHDRAW_PLACES = Set("results", "timers"),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set("pay"),
    EXTERNAL = Set(("pay", 0), ("pay", 1)),
    MAX_SENDS = 2,
    MAX_CATCHES = 1,
    BUGS = Set("lease_after_withdraw")
  ).* from "./protocol"
}

module cancel_keep_handouts_after_close {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set("a"),
    SENDERS = Set("a"),
    WORKERS = Set(1),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 1,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 0,
    WITHDRAW_PLACES = Set(),
    CANCEL_PLACES = Set("results", "timers"),
    MESSAGE_NAMES = Set(),
    EXTERNAL = Set(),
    MAX_SENDS = 0,
    MAX_CATCHES = 0,
    BUGS = Set("keep_handouts_after_close")
  ).* from "./protocol"
}

module shell_keep_handouts_after_close {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set("a"),
    SENDERS = Set("a"),
    WORKERS = Set(1),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 2,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    WITHDRAW_PLACES = Set("results", "timers"),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set("pay"),
    EXTERNAL = Set(("pay", 0), ("pay", 1)),
    MAX_SENDS = 2,
    MAX_CATCHES = 1,
    BUGS = Set("keep_handouts_after_close")
  ).* from "./protocol"
}

module gateway_complete_before_already {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set(),
    SENDERS = Set("a"),
    WORKERS = Set(1),
    MAX_EFFECTS = 0,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 1,
    LEASE = 1,
    MAX_REPORTS = 1,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    WITHDRAW_PLACES = Set("timers"),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set("pay"),
    EXTERNAL = Set(("pay", 0), ("pay", 1)),
    MAX_SENDS = 2,
    MAX_CATCHES = 1,
    BUGS = Set("complete_before_already")
  ).* from "./protocol"
}

module shell_complete_before_already {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set("a"),
    SENDERS = Set("a"),
    WORKERS = Set(1),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 1,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 2,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    WITHDRAW_PLACES = Set("results", "timers"),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set("pay"),
    EXTERNAL = Set(("pay", 0), ("pay", 1)),
    MAX_SENDS = 2,
    MAX_CATCHES = 1,
    BUGS = Set("complete_before_already")
  ).* from "./protocol"
}

module names_ids_per_name {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set(),
    SENDERS = Set("a"),
    WORKERS = Set(1),
    MAX_EFFECTS = 0,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 0,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 1,
    LEASE = 1,
    MAX_REPORTS = 1,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    WITHDRAW_PLACES = Set(),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set("pay", "ship"),
    EXTERNAL = Set(("pay", 0), ("ship", 0), ("ship", 1)),
    MAX_SENDS = 2,
    MAX_CATCHES = 2,
    BUGS = Set("ids_per_name")
  ).* from "./protocol"
}

module messages_complete_before_duplicate {
  import protocol(
    INSTANCES = Set("a", "b"),
    EFFECT_INSTANCES = Set("a", "b"),
    SENDERS = Set("a", "b"),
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
    WITHDRAW_PLACES = Set(),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set(),
    EXTERNAL = Set(),
    MAX_SENDS = 0,
    MAX_CATCHES = 0,
    BUGS = Set("complete_before_duplicate")
  ).* from "./protocol"
}
