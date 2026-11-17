// -*- mode: Bluespec; -*-
/**
 * Scenarios: fixed runs of the protocol model for known failure patterns.
 * Each run must be possible step by step, and its end state must satisfy the
 * invariants and the stated outcome. Run them with `quint test`.
 *
 * Several scenarios follow the races published with the TLA+ models of the
 * Belay workflow engine (durable step replay, the ack race of a zombie worker,
 * wake-up races between instances).
 */
module scenarios {
  import protocol(
    INSTANCES = Set("a", "b"),
    EFFECT_INSTANCES = Set("a", "b"),
    SENDERS = Set("a", "b"),
    WORKERS = Set(1, 2),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 2,
    MAX_TIMERS = 1,
    DEADLINES = Set(2),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 2,
    MAX_CRASHES = 2,
    MAX_STORE_ERRORS = 1,
    WITHDRAW_PLACES = Set(),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set(),
    EXTERNAL = Set(),
    MAX_SENDS = 0,
    MAX_CATCHES = 0,
    BUGS = Set()
  ).* from "./protocol"

  /// Worker `w` begins a firing of the given kind on instance `i`; for a
  /// consumption, `place` names the inbox place.
  action beginKind(w: int, i: str, kind: str, place: str): bool = {
    nondet f = enabledFirings(i).filter(f => f.kind == kind and (place == "" or f.place == place)).oneOf()
    begin(w, i, f)
  }

  /// One complete firing by worker 1: begin, commit, reply.
  action fire(i: str, kind: str, place: str): bool =
    beginKind(1, i, kind, place).then(commit(1, "none")).then(reply(1))

  pure val a0: Id = ("a", 0)
  pure val a1: Id = ("a", 1)

  def results(i: str): List[Token] = db.store.get(i).m.inbox.get("results")
  def messages(i: str): List[Token] = db.store.get(i).m.inbox.get("messages")

  /// 1. Happy path: request an effect, hand it out, get the result, consume it,
  ///    complete.
  run happyPathTest =
    init
      .then(fire("a", "effect", ""))
      .then(issue(a0))
      .then(dispatch(a0, 1))
      .then(report(a0, 1))
      .then(fire("a", "consume", "results"))
      .then(fire("a", "complete", ""))
      .expect(and {
        Safety,
        db.store.get("a").m.done,
        answers(a0).size() == 1,
        ghost.replies.map(r => r._2) == Set(1, 3, 4),
      })

  /// 2. Crash between the commit and the dispatch: the request is not
  ///    answered, the outbox scan hands the effect out after the restart, and
  ///    exactly one result arrives (durable step replay).
  run crashBeforeDispatchTest =
    init
      .then(beginKind(1, "a", "effect", ""))
      .then(commit(1, "none"))
      .then(crash)
      .expect(shell.workers.get(1).phase == "idle")
      .then(issue(a0))
      .then(dispatch(a0, 1))
      .then(report(a0, 1))
      .expect(and {
        Safety,
        ghost.replies == Set(),
        answers(a0).size() == 1,
        db.store.get("a").journal.length() == 2,
      })

  /// 3. Zombie worker: attempt 1 expires, attempt 2 is handed out with the same
  ///    effect id, then attempt 1 reports. Its result is dropped; the result of
  ///    attempt 2 is accepted.
  run zombieWorkerTest =
    init
      .then(fire("a", "effect", ""))
      .then(issue(a0))
      .then(dispatch(a0, 1))
      .then(tick)
      .then(tick)
      .then(expire(a0))
      .then(dispatch(a0, 2))
      .then(report(a0, 1))
      .expect(and { Safety, results("a") == List(), db.outbox.get(a0).open })
      .then(report(a0, 2))
      .expect(and {
        Safety,
        results("a").length() == 1,
        results("a")[0].attempt == 2,
        env.issued == Set((a0, 1), (a0, 2)),
      })

  /// 3b. Crash after the lease is written but before the effect is handed out:
  ///     the lease expires, the effect is handed out again with the same id.
  run crashBeforeHandOutTest =
    init
      .then(fire("a", "effect", ""))
      .then(issue(a0))
      .then(crash)
      .expect(shell.toDispatch == Set() and shell.watched.contains(a0))
      .then(tick).then(tick)
      .then(expire(a0))
      .then(dispatch(a0, 2))
      .then(report(a0, 2))
      .expect(and { Safety, results("a").length() == 1, env.issued == Set((a0, 2)) })

  /// 4. The same attempt reports twice: the second report is dropped.
  run duplicateReportTest =
    init
      .then(fire("a", "effect", ""))
      .then(issue(a0))
      .then(dispatch(a0, 1))
      .then(report(a0, 1))
      .then(report(a0, 1))
      .expect(and { Safety, answers(a0).size() == 1 })

  /// 5. Retries exhausted: after MAX_ATTEMPTS expired leases a failure token
  ///    enters the instance instead of another attempt.
  run retriesExhaustedTest =
    init
      .then(fire("a", "effect", ""))
      .then(issue(a0))
      .then(dispatch(a0, 1))
      .then(tick).then(tick)
      .then(expire(a0))
      .then(dispatch(a0, 2))
      .then(tick).then(tick)
      .then(expire(a0))
      .expect(and {
        Safety,
        results("a").length() == 1,
        results("a")[0].kind == "failure",
        not(db.outbox.get(a0).open),
        db.outbox.get(a0).outcome == "failed",
      })
      .then(expire(a0).fail())

  /// 5b. A machine thread that lags behind at every attempt (CONC-010): the
  ///     first attempt is held back and its lease expires unused; the last
  ///     attempt is handed out although its lease has already run out, so the
  ///     effect is executed before it fails (FIRE-006).
  run lateLastAttemptTest =
    init
      .then(fire("a", "effect", ""))
      .then(issue(a0))
      .then(tick)
      .then(holdBack(a0, 1))
      .then(tick)
      .then(expire(a0))
      .then(tick).then(tick)
      .expect(env.now > db.outbox.get(a0).leaseUntil)
      .then(dispatch(a0, 2))
      .then(expire(a0))
      .expect(and {
        Safety,
        db.outbox.get(a0).outcome == "failed",
        env.issued == Set((a0, 2)),
      })

  /// 5c. A held-back attempt and a crash before the hand-out of the last one:
  ///     no attempt reaches a worker, and the effect fails. FIRE-006 allows
  ///     this only because a crash lost the last attempt (CONC-010).
  run heldBackThenCrashTest =
    init
      .then(fire("a", "effect", ""))
      .then(issue(a0))
      .then(tick)
      .then(holdBack(a0, 1))
      .then(tick)
      .then(expire(a0))
      .then(crash)
      .then(tick).then(tick)
      .then(expire(a0))
      .expect(and {
        Safety,
        db.outbox.get(a0).outcome == "failed",
        env.issued == Set(),
        ghost.lostLast == Set(a0),
      })

  /// 5d. The last attempt cannot be held back (CONC-010).
  run lastAttemptNotHeldBackTest =
    init
      .then(fire("a", "effect", ""))
      .then(issue(a0))
      .then(tick)
      .then(holdBack(a0, 1))
      .then(tick)
      .then(expire(a0))
      .then(tick).then(tick)
      .then(holdBack(a0, 2).fail())

  /// 6. Two shell workers fire on the same instance: the first commit wins, the
  ///    second fails the version check, and its retry commits on the new
  ///    version.
  run versionConflictTest =
    init
      .then(beginKind(1, "a", "effect", ""))
      .then(beginKind(2, "a", "timer", ""))
      .then(commit(1, "none"))
      .then(commit(2, "none"))
      .expect(and { Safety, db.store.get("a").version == 1, shell.workers.get(2).phase == "idle" })
      .then(beginKind(2, "a", "timer", ""))
      .then(commit(2, "none"))
      .expect(and { Safety, db.store.get("a").version == 2 })

  /// 7. A crash between the delivery of a message and the closing of the
  ///    sender's entry: the message is delivered again and dropped as a
  ///    duplicate.
  run duplicateDeliveryTest =
    init
      .then(fire("a", "send", ""))
      .then(deliver(a0))
      .then(crash)
      .then(deliver(a0))
      .then(closeDelivered(a0, "delivered"))
      .expect(and { Safety, messages("b").length() == 1, not(db.outbox.get(a0).open) })

  /// 8. Two messages of one sender, delivery of the second tried first: it
  ///    waits until the first has arrived.
  run senderOrderTest =
    init
      .then(fire("a", "send", ""))
      .then(fire("a", "send", ""))
      .expect(receiveStatus(a1) == "wait")
      .then(deliver(a0))
      .expect(receiveStatus(a1) == "accept")
      .then(deliver(a1))
      .expect(and { Safety, messages("b").length() == 2, messages("b")[0].seq == 0, messages("b")[1].seq == 1 })

  run senderOrderWaitsTest =
    init
      .then(fire("a", "send", ""))
      .then(fire("a", "send", ""))
      .then(deliver(a1).fail())

  /// 8b. A sender that set a timer before it sends: the message still carries
  ///     sequence number 0 for its receiver and is delivered.
  run sequencePerReceiverTest =
    init
      .then(fire("a", "timer", ""))
      .then(fire("a", "send", ""))
      .expect(db.outbox.get(a1).seq == 0)
      .then(deliver(a1))
      .expect(and { Safety, messages("b").length() == 1 })

  /// 9. Wake-up race: a message for b arrives, then the process crashes and the
  ///    hint that b has work is lost. The restart scan finds b again, and b
  ///    consumes the message.
  run wakeRaceTest =
    init
      .then(fire("a", "send", ""))
      .then(deliver(a0))
      .then(crash)
      .expect(shell.ready.contains("b"))
      .then(fire("b", "consume", "messages"))
      .expect(and { Safety, messages("b") == List() })

  /// 10. A commit error with unknown outcome: the engine stops, answers nothing
  ///     and dispatches nothing until the restart; both outcomes are consistent.
  run storeErrorDurableTest =
    init
      .then(beginKind(1, "a", "effect", ""))
      .then(commit(1, "durable"))
      .expect(shell.halted)
      .then(crash)
      .then(issue(a0))
      .then(dispatch(a0, 1))
      .expect(and { Safety, ghost.replies == Set(), db.store.get("a").version == 1 })

  run storeErrorHaltsDispatchTest =
    init
      .then(beginKind(1, "a", "effect", ""))
      .then(commit(1, "durable"))
      .then(issue(a0).fail())

  run storeErrorHaltsFiringTest =
    init
      .then(beginKind(1, "a", "effect", ""))
      .then(commit(1, "durable"))
      .then(beginKind(2, "a", "timer", "").fail())

  run storeErrorLostTest =
    init
      .then(beginKind(1, "a", "effect", ""))
      .then(commit(1, "lost"))
      .then(crash)
      .expect(and { Safety, ghost.replies == Set(), db.store.get("a").version == 0, db.outbox.keys() == Set() })

  /// 11. Timer: the deadline is stored as data; the token is written once, and
  ///     not before the deadline.
  run timerTest =
    init
      .then(fire("a", "timer", ""))
      .then(tick)
      .then(tick)
      .then(timerFire(a0))
      .expect(and {
        Safety,
        db.store.get("a").m.inbox.get("timers").length() == 1,
        db.store.get("a").m.inbox.get("timers")[0].at == 2,
      })

  run timerNotBeforeDeadlineTest =
    init
      .then(fire("a", "timer", ""))
      .then(tick)
      .then(timerFire(a0).fail())

  run timerOnceTest =
    init
      .then(fire("a", "timer", ""))
      .then(tick)
      .then(tick)
      .then(timerFire(a0))
      .then(timerFire(a0).fail())
}

/**
 * Scenarios of withdraw (NET-010, FIRE-012), messages from outside (STORE-012,
 * EXEC-006) and completion with a message left in its place (FIRE-008,
 * EXEC-007). They are kept apart from `scenarios`, whose runs the model-based
 * tests of the shell replay: the shell does not take these steps yet.
 */
module workflowScenarios {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set("a"),
    SENDERS = Set("a"),
    WORKERS = Set(1),
    MAX_EFFECTS = 1,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 2,
    DEADLINES = Set(2),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 2,
    MAX_CRASHES = 2,
    MAX_STORE_ERRORS = 1,
    WITHDRAW_PLACES = Set("results", "timers"),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set("pay", "ship"),
    EXTERNAL = Set(("pay", 0), ("pay", 1), ("ship", 0)),
    MAX_SENDS = 2,
    MAX_CATCHES = 1,
    BUGS = Set()
  ).* from "./protocol"

  action beginKind(w: int, i: str, kind: str, place: str): bool = {
    nondet f = enabledFirings(i).filter(f => f.kind == kind and (place == "" or f.place == place)).oneOf()
    begin(w, i, f)
  }

  action fire(i: str, kind: str, place: str): bool =
    beginKind(1, i, kind, place).then(commit(1, "none")).then(reply(1))

  pure val a0: Id = ("a", 0)

  def inbox(p: str): List[Token] = db.store.get("a").m.inbox.get(p)
  def answeredWith(mid: int, outcome: str): bool = ghost.answered.contains(("a", "pay", mid, outcome))
  def answeredAs(n: str, mid: int, outcome: str): bool = ghost.answered.contains(("a", n, mid, outcome))

  /// W1. The timer answers between the read and the commit of the firing that
  ///     withdraws it: the commit fails the version check, and the retry
  ///     withdraws the timer token instead of the entry.
  run timerWinsRaceTest =
    init
      .then(fire("a", "timer", ""))
      .then(tick).then(tick)
      .then(beginKind(1, "a", "withdraw", "timers"))
      .then(timerFire(a0))
      .then(commit(1, "none"))
      .expect(and { Safety, shell.workers.get(1).phase == "idle", inbox("timers").length() == 1 })
      .then(fire("a", "withdraw", "timers"))
      .then(fire("a", "complete", ""))
      .expect(and {
        Safety,
        db.store.get("a").m.done,
        inbox("timers") == List(),
        db.outbox.get(a0).outcome == "fired",
      })

  /// W2. The timer is due, but the withdrawing firing commits first: the entry
  ///     is closed as withdrawn, and the timer service writes no token.
  run withdrawWinsRaceTest =
    init
      .then(fire("a", "timer", ""))
      .then(tick).then(tick)
      .then(fire("a", "withdraw", "timers"))
      .expect(and { Safety, db.outbox.get(a0).outcome == "withdrawn", env.now >= db.outbox.get(a0).deadline })
      .then(fire("a", "complete", ""))
      .expect(and { Safety, db.store.get("a").m.done })
      .then(timerFire(a0).fail())

  /// W2b. A withdraw before the deadline lets the instance complete at once.
  run withdrawBeforeDeadlineTest =
    init
      .then(fire("a", "timer", ""))
      .then(fire("a", "withdraw", "timers"))
      .then(fire("a", "complete", ""))
      .expect(and { Safety, db.store.get("a").m.done, env.now == 0 })

  /// W3. A crash after the commit of the withdraw and before its reply: the
  ///     withdraw is durable, the restart does not bring the timer back.
  run crashAfterWithdrawTest =
    init
      .then(fire("a", "timer", ""))
      .then(tick).then(tick)
      .then(beginKind(1, "a", "withdraw", "timers"))
      .then(commit(1, "none"))
      .then(crash)
      .expect(and { Safety, ghost.replies.map(r => r._2) == Set(1), not(db.outbox.get(a0).open) })
      .then(fire("a", "complete", ""))
      .then(timerFire(a0).fail())

  /// W4. The timer token commits while the withdraw is computed, then the
  ///     engine crashes: the computed firing is lost, the restart scan finds
  ///     the instance, and the withdraw takes the token.
  run crashBeforeWithdrawRetryTest =
    init
      .then(fire("a", "timer", ""))
      .then(tick).then(tick)
      .then(beginKind(1, "a", "withdraw", "timers"))
      .then(timerFire(a0))
      .then(crash)
      .expect(shell.ready.contains("a"))
      .then(fire("a", "withdraw", "timers"))
      .then(fire("a", "complete", ""))
      .expect(and { Safety, db.store.get("a").m.done, inbox("timers") == List() })

  /// W5. An effect withdrawn while its attempt runs: the late result is
  ///     dropped (STORE-010), and no further attempt is leased.
  run effectWithdrawnTest =
    init
      .then(fire("a", "effect", ""))
      .then(issue(a0))
      .then(dispatch(a0, 1))
      .then(tick).then(tick)
      .then(fire("a", "withdraw", "results"))
      .then(report(a0, 1))
      .expect(and { Safety, inbox("results") == List(), answers(a0) == Set(), db.outbox.get(a0).outcome == "withdrawn" })
      .then(fire("a", "complete", ""))
      .expect(env.now > db.outbox.get(a0).leaseUntil)
      .then(expire(a0).fail())

  /// W6. A timer set after a withdraw of its place answers as usual, and its
  ///     token is the next one consumed there.
  run timerAfterWithdrawTest =
    init
      .then(fire("a", "timer", ""))
      .then(tick).then(tick)
      .then(timerFire(a0))
      .then(fire("a", "withdraw", "timers"))
      .then(fire("a", "timer", ""))
      .then(timerFire(("a", 1)))
      .then(fire("a", "consume", "timers"))
      .then(fire("a", "complete", ""))
      .expect(and {
        Safety,
        db.store.get("a").m.done,
        db.outbox.get(("a", 1)).outcome == "fired",
        journalOf("a").select(r => r.kind == "consume")[0].token.src == ("a", 1),
      })

  /// W7. The lease of an attempt commits before the withdraw, and the shell
  ///     hands the attempt out before it has seen the withdraw: the attempt
  ///     goes to its handler once, its result is dropped (STORE-010), and no
  ///     further lease is written (FIRE-012, CONC-010). The hand-out comes
  ///     after the lease has run out, which the model allows for every
  ///     attempt (see dispatch); the ticks are there for the final expire.
  run leasedBeforeWithdrawTest =
    init
      .then(fire("a", "effect", ""))
      .then(issue(a0))
      .then(tick).then(tick)
      .then(beginKind(1, "a", "withdraw", "results"))
      .then(commit(1, "none"))
      .then(dispatch(a0, 1))
      .expect(and {
        Safety,
        env.issued.contains((a0, 1)),
        db.outbox.get(a0).outcome == "withdrawn",
        ghost.stale == Set((a0, 1, false)),
      })
      .then(reply(1))
      .then(report(a0, 1))
      .expect(and { Safety, answers(a0) == Set(), db.outbox.get(a0).attempt == 1 })
      .then(fire("a", "complete", ""))
      .expect(env.now > db.outbox.get(a0).leaseUntil)
      .then(expire(a0).fail())

  /// M1. A message that comes before its catch waits in its place until the
  ///     catch consumes it.
  run messageBufferedTest =
    init
      .then(receiveMessage("a", "pay", 0))
      .expect(and { answeredWith(0, "accepted"), inbox("pay").length() == 1 })
      .then(fire("a", "await", ""))
      .then(fire("a", "catch", "pay"))
      .then(fire("a", "complete", ""))
      .expect(and { Safety, db.store.get("a").m.done, inbox("pay") == List() })

  /// M2. The same message twice: the second is answered as already accepted,
  ///     and the instance holds it once.
  run messageDuplicateTest =
    init
      .then(receiveMessage("a", "pay", 0))
      .then(receiveMessage("a", "pay", 0))
      .expect(and { Safety, answeredWith(0, "already"), inbox("pay").length() == 1 })

  /// M3. A second message of the name while the first waits is rejected as
  ///     busy and accepted once the first is consumed.
  run messageBusyTest =
    init
      .then(receiveMessage("a", "pay", 0))
      .then(receiveMessage("a", "pay", 1))
      .expect(and { Safety, answeredWith(1, "busy"), inbox("pay").length() == 1, inbox("pay")[0].mid == 0 })
      .then(fire("a", "await", ""))
      .then(fire("a", "catch", "pay"))
      .then(receiveMessage("a", "pay", 1))
      .expect(and { Safety, answeredWith(1, "accepted"), inbox("pay").length() == 1, inbox("pay")[0].mid == 1 })

  /// M4. A message to a complete instance is rejected and changes nothing.
  run messageAfterCompletionTest =
    init
      .then(fire("a", "complete", ""))
      .then(receiveMessage("a", "pay", 0))
      .expect(and { Safety, answeredWith(0, "complete"), db.store.get("a").version == 1 })

  /// M5. A message that no catch consumes does not keep the instance from
  ///     completing, and stays in its place.
  run completeWithMessageTest =
    init
      .then(fire("a", "await", ""))
      .then(receiveMessage("a", "pay", 0))
      .then(fire("a", "catch", "pay"))
      .then(receiveMessage("a", "pay", 1))
      .then(fire("a", "complete", ""))
      .expect(and { Safety, db.store.get("a").m.done, inbox("pay").length() == 1, inbox("pay")[0].mid == 1 })

  /// M7. The message ids survive a crash: a sender that sends again after the
  ///     restart learns that the message was accepted, also after its catch.
  run messageIdsDurableTest =
    init
      .then(receiveMessage("a", "pay", 0))
      .then(fire("a", "await", ""))
      .then(fire("a", "catch", "pay"))
      .then(crash)
      .then(receiveMessage("a", "pay", 0))
      .expect(and { Safety, answeredWith(0, "already"), inbox("pay") == List() })

  /// M8. Message ids count per instance across names: an id accepted under
  ///     one name is answered as already accepted under another, and its
  ///     place stays empty.
  run messageIdAcrossNamesTest =
    init
      .then(receiveMessage("a", "pay", 0))
      .then(receiveMessage("a", "ship", 0))
      .expect(and { Safety, answeredAs("ship", 0, "already"), inbox("ship") == List(), db.store.get("a").version == 1 })

  /// M9. After the completion, a sender that sends again learns that its
  ///     message was accepted; a message never accepted is rejected as
  ///     complete.
  run messageAgainAfterCompletionTest =
    init
      .then(receiveMessage("a", "pay", 0))
      .then(fire("a", "complete", ""))
      .then(receiveMessage("a", "pay", 0))
      .then(receiveMessage("a", "pay", 1))
      .expect(and {
        Safety,
        db.store.get("a").m.done,
        answeredWith(0, "already"),
        not(answeredWith(0, "complete")),
        answeredWith(1, "complete"),
        inbox("pay").length() == 1,
      })

  /// G1. Event-based gateway, the message wins: the catch consumes it, and the
  ///     timer is withdrawn before its deadline.
  run gatewayMessageWinsTest =
    init
      .then(fire("a", "timer", ""))
      .then(fire("a", "await", ""))
      .then(receiveMessage("a", "pay", 0))
      .then(fire("a", "catch", "pay"))
      .then(fire("a", "withdraw", "timers"))
      .then(fire("a", "complete", ""))
      .expect(and { Safety, db.store.get("a").m.done, db.outbox.get(a0).outcome == "withdrawn" })

  /// G2. Event-based gateway, the timer wins: the instance completes, the
  ///     message that comes late stays in its place, and a later one is
  ///     rejected.
  run gatewayTimerWinsTest =
    init
      .then(fire("a", "timer", ""))
      .then(tick).then(tick)
      .then(timerFire(a0))
      .then(fire("a", "consume", "timers"))
      .then(receiveMessage("a", "pay", 0))
      .then(fire("a", "complete", ""))
      .then(receiveMessage("a", "pay", 1))
      .expect(and {
        Safety,
        db.store.get("a").m.done,
        inbox("pay").length() == 1,
        answeredWith(0, "accepted"),
        answeredWith(1, "complete"),
      })
}

/// Messages from outside alone: a catch that waits has nothing else to fire.
module messageScenarios {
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
    MAX_STORE_ERRORS = 0,
    WITHDRAW_PLACES = Set(),
    CANCEL_PLACES = Set(),
    MESSAGE_NAMES = Set("pay"),
    EXTERNAL = Set(("pay", 0), ("pay", 1)),
    MAX_SENDS = 2,
    MAX_CATCHES = 1,
    BUGS = Set()
  ).* from "./protocol"

  action fire(i: str, kind: str, place: str): bool = {
    nondet f = enabledFirings(i).filter(f => f.kind == kind and (place == "" or f.place == place)).oneOf()
    begin(1, i, f).then(commit(1, "none")).then(reply(1))
  }

  def inbox(p: str): List[Token] = db.store.get("a").m.inbox.get(p)

  /// M6. A catch that waits clears the ready hint; the message sets it again.
  run messageWakesTest =
    init
      .then(fire("a", "await", ""))
      .then(clearHint(1, "a"))
      .then(recheck(1))
      .expect(not(shell.ready.contains("a")))
      .then(receiveMessage("a", "pay", 0))
      .expect(shell.ready.contains("a"))
      .then(fire("a", "catch", "pay"))
      .expect(and { Safety, inbox("pay") == List() })

}

/**
 * Scenarios of the cancel of a scope with running effects (NET-010, FIRE-012,
 * CONC-010, TRANS-005, TRANS-023): the cancel against a result, a timer and an
 * expiring lease, a crash around it, an attempt that is handed out after the
 * entry was closed, and messages that the cancel leaves alone.
 */
module cancelScenarios {
  import protocol(
    INSTANCES = Set("a"),
    EFFECT_INSTANCES = Set("a"),
    SENDERS = Set("a"),
    WORKERS = Set(1),
    MAX_EFFECTS = 2,
    MAX_MESSAGES = 0,
    MAX_TIMERS = 1,
    DEADLINES = Set(2),
    MAX_ATTEMPTS = 2,
    LEASE = 1,
    MAX_REPORTS = 2,
    MAX_CRASHES = 2,
    MAX_STORE_ERRORS = 0,
    WITHDRAW_PLACES = Set(),
    CANCEL_PLACES = Set("results", "timers"),
    MESSAGE_NAMES = Set("pay"),
    EXTERNAL = Set(("pay", 0), ("pay", 1)),
    MAX_SENDS = 2,
    MAX_CATCHES = 1,
    BUGS = Set()
  ).* from "./protocol"

  action beginKind(w: int, i: str, kind: str, place: str): bool = {
    nondet f = enabledFirings(i).filter(f => f.kind == kind and (place == "" or f.place == place)).oneOf()
    begin(w, i, f)
  }

  action fire(i: str, kind: str, place: str): bool =
    beginKind(1, i, kind, place).then(commit(1, "none")).then(reply(1))

  pure val a0: Id = ("a", 0)
  pure val a1: Id = ("a", 1)

  def inbox(p: str): List[Token] = db.store.get("a").m.inbox.get(p)
  def outcome(id: Id): str = db.outbox.get(id).outcome

  /// C1. An attempt that runs while the scope is cancelled: the entry is
  ///     withdrawn, the late result is rejected (STORE-010), no further lease
  ///     is written, and the instance completes.
  run cancelRunningEffectTest =
    init
      .then(fire("a", "effect", ""))
      .then(issue(a0))
      .then(dispatch(a0, 1))
      .then(tick).then(tick)
      .then(fire("a", "cancel", ""))
      .expect(and { Safety, outcome(a0) == "withdrawn", ghost.stale == Set() })
      .then(report(a0, 1))
      .expect(and { Safety, inbox("results") == List(), answers(a0) == Set(), outcome(a0) == "withdrawn" })
      .then(fire("a", "complete", ""))
      .expect(and { Safety, db.store.get("a").m.done })
      .then(expire(a0).fail())

  /// C2. The last attempt runs when the scope is cancelled: neither its
  ///     result nor a failure token of the expired lease reaches the instance.
  run cancelLastAttemptTest =
    init
      .then(fire("a", "effect", ""))
      .then(issue(a0))
      .then(dispatch(a0, 1))
      .then(tick).then(tick)
      .then(expire(a0))
      .then(dispatch(a0, 2))
      .then(tick).then(tick)
      .then(fire("a", "cancel", ""))
      .then(report(a0, 2))
      .then(report(a0, 1))
      .then(fire("a", "complete", ""))
      .expect(and {
        Safety,
        db.store.get("a").m.done,
        outcome(a0) == "withdrawn",
        answers(a0) == Set(),
        journalOf("a").select(r => r.kind == "inbox") == List(),
      })
      .then(expire(a0).fail())

  /// C3. The result is there before the cancel: the entry stays closed with
  ///     its result, and the cancel takes the token (NET-010).
  run resultBeforeCancelTest =
    init
      .then(fire("a", "effect", ""))
      .then(issue(a0))
      .then(dispatch(a0, 1))
      .then(report(a0, 1))
      .then(fire("a", "cancel", ""))
      .then(fire("a", "complete", ""))
      .expect(and {
        Safety,
        db.store.get("a").m.done,
        outcome(a0) == "result",
        answers(a0).size() == 1,
        inbox("results") == List(),
      })

  /// C4. The result commits while the cancel is computed: the commit of the
  ///     cancel fails the version check, and the retry takes the token.
  run resultWinsRaceTest =
    init
      .then(fire("a", "effect", ""))
      .then(issue(a0))
      .then(dispatch(a0, 1))
      .then(beginKind(1, "a", "cancel", ""))
      .then(report(a0, 1))
      .then(commit(1, "none"))
      .expect(and { Safety, shell.workers.get(1).phase == "idle", inbox("results").length() == 1 })
      .then(fire("a", "cancel", ""))
      .then(fire("a", "complete", ""))
      .expect(and { Safety, db.store.get("a").m.done, inbox("results") == List(), outcome(a0) == "result" })

  /// C5. The timer is due, but the cancel commits first: the entry is closed
  ///     as withdrawn, and the timer service writes nothing.
  run cancelWinsTimerTest =
    init
      .then(fire("a", "timer", ""))
      .then(tick).then(tick)
      .then(fire("a", "cancel", ""))
      .expect(and { Safety, outcome(a0) == "withdrawn" })
      .then(fire("a", "complete", ""))
      .expect(and { Safety, db.store.get("a").m.done, inbox("timers") == List() })
      .then(timerFire(a0).fail())

  /// C6. The timer token commits while the cancel is computed: the retry of
  ///     the cancel takes it.
  run timerWinsCancelTest =
    init
      .then(fire("a", "timer", ""))
      .then(tick).then(tick)
      .then(beginKind(1, "a", "cancel", ""))
      .then(timerFire(a0))
      .then(commit(1, "none"))
      .expect(and { Safety, inbox("timers").length() == 1 })
      .then(fire("a", "cancel", ""))
      .then(fire("a", "complete", ""))
      .expect(and { Safety, db.store.get("a").m.done, inbox("timers") == List(), outcome(a0) == "fired" })

  /// C7. A lease commits and the scope is cancelled before the attempt is
  ///     handed out: the shell may still hand it out once, before it has seen
  ///     the closing (CONC-010); its result is rejected.
  run staleHandOutTest =
    init
      .then(fire("a", "effect", ""))
      .then(issue(a0))
      .then(beginKind(1, "a", "cancel", ""))
      .then(commit(1, "none"))
      .then(dispatch(a0, 1))
      .expect(and { Safety, ghost.stale == Set((a0, 1, false)) })
      .then(reply(1))
      .then(report(a0, 1))
      .then(fire("a", "complete", ""))
      .expect(and { Safety, db.store.get("a").m.done, answers(a0) == Set(), shell.toDispatch == Set() })

  /// C8. After the shell has seen the closing, it hands out no attempt for the
  ///     entry.
  run noHandOutAfterSeenTest =
    init
      .then(fire("a", "effect", ""))
      .then(issue(a0))
      .then(fire("a", "cancel", ""))
      .expect(and { Safety, shell.toDispatch == Set(), outcome(a0) == "withdrawn" })
      .then(fire("a", "complete", ""))
      .expect(and { Safety, ghost.stale == Set(), env.issued == Set() })
      .then(dispatch(a0, 1).fail())

  /// C9. A crash after the cancel committed and before its reply: the closing
  ///     is durable, the attempt that was waiting for its hand-out is gone, and
  ///     the restart watches no lease for the entry.
  run crashAfterCancelTest =
    init
      .then(fire("a", "effect", ""))
      .then(issue(a0))
      .then(beginKind(1, "a", "cancel", ""))
      .then(commit(1, "none"))
      .then(crash)
      .expect(and { Safety, outcome(a0) == "withdrawn", shell.toDispatch == Set(), shell.watched == Set(),
                    shell.ready.contains("a") })
      .then(fire("a", "complete", ""))
      .expect(and { Safety, db.store.get("a").m.done, env.issued == Set() })
      .then(dispatch(a0, 1).fail())

  /// C10. A crash between the lease and the cancel: the restart watches the
  ///      lease, the cancel closes the entry, and the lease that expires
  ///      afterwards changes nothing.
  run crashBeforeCancelTest =
    init
      .then(fire("a", "effect", ""))
      .then(issue(a0))
      .then(tick).then(tick)
      .then(crash)
      .expect(and { Safety, shell.watched == Set(a0), shell.toDispatch == Set() })
      .then(fire("a", "cancel", ""))
      .then(fire("a", "complete", ""))
      .expect(and { Safety, db.store.get("a").m.done, outcome(a0) == "withdrawn", db.outbox.get(a0).attempt == 1 })
      .then(expire(a0).fail())

  /// C11. A catch that waits is part of the scope: the cancel takes it back, and
  ///      the instance completes although no message ever came.
  run cancelWaitingCatchTest =
    init
      .then(fire("a", "await", ""))
      .then(fire("a", "cancel", ""))
      .expect(db.store.get("a").m.waiting == 0)
      .then(fire("a", "complete", ""))
      .expect(and { Safety, db.store.get("a").m.done })

  /// C12. A message is no part of the scope (TRANS-023): one that came before
  ///      the cancel stays in its place and does not keep the instance from
  ///      completing.
  run cancelKeepsMessagesTest =
    init
      .then(receiveMessage("a", "pay", 0))
      .then(fire("a", "await", ""))
      .then(fire("a", "cancel", ""))
      .expect(and { Safety, inbox("pay").length() == 1, db.store.get("a").m.waiting == 0 })
      .then(fire("a", "complete", ""))
      .expect(and { Safety, db.store.get("a").m.done, inbox("pay").length() == 1 })

  /// C12b. A message that comes after the cancel is accepted (TRANS-023): its
  ///       place is free again, and it stays there when the instance completes.
  run messageAfterCancelTest =
    init
      .then(fire("a", "await", ""))
      .then(fire("a", "cancel", ""))
      .then(receiveMessage("a", "pay", 0))
      .expect(and { Safety, inbox("pay").length() == 1, db.store.get("a").m.waiting == 0 })
      .then(fire("a", "complete", ""))
      .expect(and { Safety, db.store.get("a").m.done, inbox("pay").length() == 1 })

  /// C13. Cancelling nothing is no firing: an instance with no token in the
  ///      scope, no open entry in it and no waiting catch has no cancel to fire.
  run cancelNothingTest =
    init
      .then(fire("a", "effect", ""))
      .then(issue(a0))
      .then(dispatch(a0, 1))
      .then(report(a0, 1))
      .then(fire("a", "consume", "results"))
      .expect(enabledFirings("a").filter(f => f.kind == "cancel") == Set())

  /// C14. After a cancel the process goes on: a request after it gets an entry
  ///      of its own, which answers as usual.
  run goOnAfterCancelTest =
    init
      .then(fire("a", "effect", ""))
      .then(issue(a0))
      .then(dispatch(a0, 1))
      .then(fire("a", "cancel", ""))
      .then(fire("a", "effect", ""))
      .then(issue(a1))
      .then(dispatch(a1, 1))
      .then(report(a0, 1))
      .then(report(a1, 1))
      .then(fire("a", "consume", "results"))
      .then(fire("a", "complete", ""))
      .expect(and {
        Safety,
        db.store.get("a").m.done,
        outcome(a0) == "withdrawn",
        outcome(a1) == "result",
        answers(a0) == Set(),
        answers(a1).size() == 1,
      })
}

/// A timer outside the scope survives cancel of the effect (FIRE-012, TRANS-005).
module scopeScenarios {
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

  action fire(kind: str, place: str): bool = {
    nondet f = enabledFirings("a").filter(f => f.kind == kind and f.place == place).oneOf()
    begin(1, "a", f).then(commit(1, "none")).then(reply(1))
  }

  run cancelLeavesOutsideTimerTest =
    init
      .then(fire("timer", ""))
      .then(fire("effect", ""))
      .then(fire("cancel", ""))
      .expect(and {
        Safety,
        db.outbox.get(("a", 0)).open,
        db.outbox.get(("a", 1)).outcome == "withdrawn",
      })
      .then(tick)
      .then(timerFire(("a", 0)))
      .then(fire("consume", "timers"))
      .then(fire("complete", ""))
      .expect(and { Safety, db.store.get("a").m.done })
}
