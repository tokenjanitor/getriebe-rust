// -*- mode: Bluespec; -*-
/**
 * Configurations of the protocol model for the checkers. Each module fixes the
 * constants; the intended protocol has BUGS = Set().
 */

/// Two instances with every kind of outbox entry, withdraw and messages from
/// outside. For the simulator and for Apalache with bounded depth.
module full {
  import protocol(
    INSTANCES = Set("a", "b"),
    EFFECT_INSTANCES = Set("a", "b"),
    SENDERS = Set("a", "b"),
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
    WITHDRAW_PLACES = Set("results", "timers"),
    CANCEL_PLACES = Set("results", "timers"),
    MESSAGE_NAMES = Set("pay", "ship"),
    EXTERNAL = Set(("pay", 0), ("pay", 1), ("ship", 1)),
    MAX_SENDS = 2,
    MAX_CATCHES = 1,
    BUGS = Set()
  ).* from "./protocol"
}

/// One instance with an effect and a timer, two shell workers. For TLC.
module effects {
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
    BUGS = Set()
  ).* from "./protocol"
}

/// `effects` with one shell worker, withdraw and a message from outside, for the model-based tests of the shell: the
/// shell works on an instance with one firing worker at a time (CONC-001), so two workers on the one instance are not
/// a run of the shell. The version check still meets conflicts: an inbox token or a message may commit between the
/// read of a firing and its commit. Firings may withdraw the effect and the timer (NET-010, FIRE-012); one catch waits
/// for a message `pay`, of which the sender sends two, each up to twice, so that the store answers accepted, already
/// accepted, busy and complete (STORE-012, EXEC-006). The cancel of a scope is left out.
module shell {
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
    BUGS = Set()
  ).* from "./protocol"
}

/// Two instances that exchange messages, one shell worker. For TLC.
module messages {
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
    BUGS = Set()
  ).* from "./protocol"
}

/// Two instances; one requests an effect and sends two messages, so that an
/// effect result races message deliveries, with two shell workers. For TLC.
module mixed {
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
    BUGS = Set()
  ).* from "./protocol"
}

/// One instance with an effect and a timer that firings may withdraw (NET-010,
/// FIRE-012): an answer races the withdrawing firing, also across a crash.
/// One shell worker; the version check meets the answers. For TLC.
module withdraw {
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
    BUGS = Set()
  ).* from "./protocol"
}

/// An event-based gateway: one instance sets a timer and waits for a message
/// from outside, and a firing may withdraw the timer. The sender sends two
/// messages of one name, each up to twice (EXEC-006, STORE-012); one catch, so
/// a message may stay when the instance completes (FIRE-008, EXEC-007). For TLC.
module gateway {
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
    BUGS = Set()
  ).* from "./protocol"
}

/// One instance with two timers that firings may withdraw, two shell workers:
/// a timer set after a withdraw of its place, and firings that race each other
/// and the timer service around a withdraw. For TLC.
module timers {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set(),
    SENDERS = Set("a"),
    WORKERS = Set(1, 2),
    MAX_EFFECTS = 0,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 2,
    DEADLINES = Set(1),
    MAX_ATTEMPTS = 1,
    LEASE = 1,
    MAX_REPORTS = 1,
    MAX_CRASHES = 1,
    MAX_STORE_ERRORS = 1,
    WITHDRAW_PLACES = Set("timers"),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set(),
    EXTERNAL = Set(),
    MAX_SENDS = 0,
    MAX_CATCHES = 0,
    BUGS = Set()
  ).* from "./protocol"
}

/// The cancel of a scope (NET-010, FIRE-012, TRANS-005): one instance with an
/// effect and a timer in the scope. The cancel resets the results and the
/// timers in one firing, so an answer, a timer, a late hand-out and a crash
/// race it. One shell worker. For TLC.
module cancel {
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
    BUGS = Set()
  ).* from "./protocol"
}

/// The cancel of a scope with a catch that waits for a message from outside:
/// the message may come before or after the cancel. The cancel takes the
/// waiting catch back and leaves the message places alone (TRANS-023). One timer in
/// the scope, no effect. For TLC.
module cancelmsg {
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
    BUGS = Set()
  ).* from "./protocol"
}

/// A scope that does not hold everything of its instance: the cancel resets
/// the results of its effects, the timer lies outside and only a withdraw takes
/// it back. The cancel must not close the timer's entry. One shell worker, one
/// timer. For TLC.
module scope {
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
    BUGS = Set()
  ).* from "./protocol"
}

/// Two message names whose messages share their ids (STORE-012): a message id
/// accepted under one name is answered as already accepted under the other.
/// Two catches, one shell worker. For TLC.
module names {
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
    BUGS = Set()
  ).* from "./protocol"
}
