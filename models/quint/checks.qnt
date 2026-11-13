// -*- mode: Bluespec; -*-
/**
 * Configurations of the protocol model for the checkers. Each module fixes the
 * constants; the intended protocol has BUGS = Set().
 */

/// Two instances with every kind of outbox entry. For the simulator and for
/// Apalache with bounded depth.
module full {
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
    BUGS = Set()
  ).* from "./protocol"
}

/// One instance with an effect and a timer, two shell workers. For TLC.
module effects {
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
    BUGS = Set()
  ).* from "./protocol"
}

/// Two instances that exchange messages, one shell worker. For TLC.
module messages {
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
    BUGS = Set()
  ).* from "./protocol"
}
