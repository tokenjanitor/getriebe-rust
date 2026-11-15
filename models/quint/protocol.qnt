// -*- mode: Bluespec; -*-
/**
 * Protocol model of Statur: how the shell, the store, external workers, the
 * timer service, message delivery and crashes interact over time.
 *
 * The model describes the store contract, not a particular database: every
 * store transaction is one atomic and durable step (STORE-001, STORE-002), and
 * every write to a process instance checks and increments the instance version
 * (STORE-003). The net core is abstract: a firing is a choice from a small
 * catalogue that touches every path of the protocol.
 *
 * Requirement ids refer to docs/spec. The invariants and the terminal check are
 * listed at the end of this module; docs/spec/status.md points here.
 *
 * Mutations: the constant BUGS names deliberate defects. With BUGS = Set() the
 * model is the intended protocol. Each mutant module in mutants.qnt enables one
 * defect, and the check script expects a named invariant to fail.
 */
module protocol {

  // ---------------------------------------------------------------------------
  // Parameters

  /// The process instances.
  const INSTANCES: Set[str]
  /// Shell workers that may run firings at the same time, also on the same
  /// instance. The version check is the safety net (CONC-001, CONC-002).
  const WORKERS: Set[int]
  /// The instances that may request effects and the instances that may send
  /// messages; smaller sets keep a configuration small.
  const EFFECT_INSTANCES: Set[str]
  const SENDERS: Set[str]
  /// The instances that may wait for messages (catches).
  const RECEIVERS: Set[str]
  /// Budgets per instance for the firings that write outbox entries.
  const MAX_EFFECTS: int
  /// Messages per sender and receiver, over all names.
  const MAX_MESSAGES: int
  /// The names of messages between instances (CONC-006). A name with a message
  /// place at the receiver is one of MESSAGE_NAMES, a message start one of
  /// START_NAMES; any other has no place.
  const SEND_NAMES: Set[str]
  /// The names of the message start of the process (TRANS-024): a message of
  /// such a name whose key picks no instance creates one. A start has no
  /// message place (LANG-018).
  const START_NAMES: Set[str]
  /// The instances whose key is unused at the beginning (STORE-014): they do
  /// not exist until a start from outside (TRANS-002) or a message start
  /// creates them. Every instance is a key value of one process.
  const LATE: Set[str]
  /// How many attempts of a message may find no instance with its key before
  /// it is undeliverable (CONC-012, STORE-016). The retry delay is one tick.
  const MSG_ATTEMPTS: int
  const MAX_TIMERS: int
  /// Deadlines a timer firing may store. A firing never reads the clock.
  const DEADLINES: Set[int]
  /// How often an effect is handed out before a failure token is written.
  const MAX_ATTEMPTS: int
  /// Length of a lease in clock ticks.
  const LEASE: int
  /// How often an external worker may report the result of one attempt.
  const MAX_REPORTS: int
  /// Crashes of the engine process (restarts after a store error are extra).
  const MAX_CRASHES: int
  /// Commit or sync errors with unknown outcome.
  const MAX_STORE_ERRORS: int
  /// Inbox places that a firing may withdraw (NET-010): "results" for effects,
  /// "timers" for timers. Empty in the configurations without withdraw.
  const WITHDRAW_PLACES: Set[str]
  /// The inbox places that the cancel of a scope resets (NET-010, TRANS-005),
  /// besides its ordinary tokens, here the catches that wait. Empty in the
  /// configurations without cancel.
  const CANCEL_PLACES: Set[str]
  /// A cancel leaves message places alone (TRANS-023, FIRE-012).
  assume cancelLeavesMessages = CANCEL_PLACES.subseteq(Set("results", "timers"))
  /// Message places, one per message name (EXEC-006), for messages from
  /// outside and from other instances alike (STORE-012). Empty in the
  /// configurations without them.
  const MESSAGE_NAMES: Set[str]
  /// The name of a message start is no name of a catch (LANG-018).
  assume startHasNoPlace = START_NAMES.intersect(MESSAGE_NAMES) == Set()
  /// The messages from outside that a sender may send to every instance, as
  /// pairs of message name and message id.
  const EXTERNAL: Set[(str, int)]
  /// How often the sender sends one message: more than once, it retries.
  const MAX_SENDS: int
  /// Catches per instance: firings that wait for a message from outside.
  const MAX_CATCHES: int
  /// Deliberate defects, empty for the intended protocol.
  const BUGS: Set[str]

  // ---------------------------------------------------------------------------
  // Types

  /// An outbox entry id: the owning instance and a counter of that instance.
  /// Effect ids and message ids are outbox entry ids, so they are stable.
  type Id = (str, int)

  /// A token in an inbox place. `tid` is the token identity, assigned at the
  /// commit that writes the token, so it grows in commit order.
  type Token = {
    tid: int,
    kind: str,      // "result" | "failure" | "message" | "timer" | "external"
    src: Id,        // the outbox entry the token answers
    attempt: int,   // effects: the attempt whose result this is
    deadline: int,  // timers: the stored deadline
    at: int,        // timers: the clock when the token was written
    sender: str,    // messages: the sending instance
    seq: int,       // messages: the number of the message in its stream (STORE-015)
    mid: int,       // messages from outside: the message id
  }

  /// A journal record. Every write to an instance appends one: a firing
  /// ("effect", "send", "timer", "consume", "withdraw", "cancel", "await",
  /// "catch", "complete"), a token written into an inbox place ("inbox"), the
  /// creation of an instance ("create") or the closing of a message entry of
  /// the instance ("close", STORE-015).
  type JournalRecord = {
    base: int,      // the instance version the write was computed on
    kind: str,
    place: str,     // "consume", "catch", "inbox": the inbox place; "withdraw": the withdrawn place;
                    // "await": the message place it waits for; "create": the name of the start message
    token: Token,   // "consume", "catch", "inbox": the token; "create": the start message, if any
    target: str,    // "send": the receiver
    name: str,      // "send": the message name
    outcome: str,   // "close": the outcome of the entry
    deadline: int,  // "timer": the deadline
    entry: Id,      // "effect", "send", "timer": the new outbox entry; "close": the closed entry
  }

  /// The abstract marking of one instance.
  type Marking = {
    inbox: str -> List[Token],  // inbox places, tokens in commit order
    created: bool,              // the instance exists (STORE-014)
    done: bool,
    nEntries: int,              // outbox entries created so far
    nEffects: int,
    nTimers: int,
    nSent: str -> int,          // messages sent per receiver
    seqOut: (str, str) -> int,  // the highest sequence number used per receiver and name (STORE-015)
    nextTid: int,
    waiting: str -> int,        // catches waiting per message name: tokens outside the inbox places
    nCatches: int,
  }

  /// One instance in the store.
  type Inst = { version: int, journal: List[JournalRecord], m: Marking }

  /// One outbox entry in the store. Leases are kept at the entry.
  type Entry = {
    kind: str,       // "effect" | "message" | "timer"
    owner: str,
    target: str,     // messages: the receiver (the key of its instance)
    name: str,       // messages: the message name
    seq: int,        // messages: the number in the stream of owner, target and name, from 1
    deadline: int,   // timers
    open: bool,
    outcome: str,    // "" | "result" | "failed" | "delivered" | "undeliverable" | "fired" | "withdrawn"
    reason: str,     // messages: why undeliverable, "complete" | "no_place" | "key_used" | "unknown_key"
    attempt: int,    // effects: 0 = not handed out yet
    leaseUntil: int, // effects: the lease expires when the clock passes it
    tries: int,      // messages: attempts that found no instance with the key (CONC-012)
    nextTry: int,    // messages: the earliest time of the next such attempt
  }

  /// A shell worker: idle, holding a computed firing, about to reply, or
  /// checking whether an instance whose hint it cleared has work after all.
  type Worker = { phase: str, inst: str, firing: JournalRecord, version: int }

  /// Durable state: survives every crash.
  type Db = { store: str -> Inst, outbox: Id -> Entry }

  /// Volatile state of the engine process: lost at a crash.
  type Shell = {
    workers: int -> Worker,
    ready: Set[str],          // hints "instance has work"; the marking is the truth
    watched: Set[Id],         // leased entries whose expiry the shell watches
    toDispatch: Set[(Id, int)], // durable leases not yet handed to a worker
    toClose: Set[(Id, str)],  // delivered messages whose sender entry is still open
    inFlight: Set[Id],        // only for the mutant close_before_deliver
    seen: Set[(str, int)],    // only for the mutant dedup_in_memory: accepted message ids
    halted: bool,             // after a store error, until the restart
  }

  /// The environment: the clock and the external workers.
  type Env = {
    now: int,
    issued: Set[(Id, int)],    // attempts handed to external workers
    reports: (Id, int) -> int, // reports per attempt so far
    sent: (str, str, int) -> int, // sends per instance, message name and message id so far
  }

  /// Ghost state for the properties; not part of the system.
  type Ghost = {
    history: str -> List[JournalRecord], // every record ever committed, per instance
    replies: Set[(str, int, JournalRecord)], // replies: instance, version, the firing
    crashes: int,
    storeErrors: int,
    lostLast: Set[Id],         // effects whose last attempt a crash or store error kept from its hand-out
    errorSinceRestart: bool,
    visibleAfterError: bool,   // a reply or dispatch happened after a store error
    answered: Set[(str, str, int, str)], // answers to the sender of a message: instance, name, id, outcome
    stale: Set[(Id, int, bool)], // attempts handed out for a closed (withdrawn) entry: entry, attempt, closing already seen
  }

  // ---------------------------------------------------------------------------
  // Constants and helpers

  /// The inbox places that count for completion: results and failures of
  /// effects, timers. Messages, from outside or from other instances, wait in
  /// the message place of their name, which does not count (FIRE-008).
  pure val BASE_PLACES: Set[str] = Set("results", "timers")
  pure val PLACES: Set[str] = BASE_PLACES.union(MESSAGE_NAMES)
  pure val noId: Id = ("", -1)
  pure val noToken: Token =
    { tid: -1, kind: "", src: noId, attempt: -1, deadline: -1, at: -1, sender: "", seq: -1, mid: -1 }
  pure val noEntry: Entry =
    { kind: "", owner: "", target: "", name: "", seq: -1, deadline: -1, open: false, outcome: "", reason: "",
      attempt: -1, leaseUntil: -1, tries: -1, nextTry: -1 }
  pure val idle: Worker = { phase: "idle", inst: "", firing: mkRec(-1, "", "", noToken, "", -1, noId), version: -1 }

  /// The outcomes of a delivery that close the entry as undeliverable, which
  /// are also its reasons (STORE-016). "occupied" only for the mutant
  /// busy_undeliverable.
  pure val UNDELIVERABLE: Set[str] = Set("complete", "no_place", "key_used", "unknown_key", "occupied")

  pure def bug(name: str): bool = BUGS.contains(name)

  pure def others(i: str): Set[str] = INSTANCES.exclude(Set(i))

  /// The name that numbers a message in its stream: the stream is the sender,
  /// the receiver and the name (CONC-007, STORE-015). Defect seq_per_receiver:
  /// one stream per sender and receiver, as before names were part of it.
  pure def streamName(n: str): str = if (bug("seq_per_receiver")) "" else n

  pure def nWaiting(m: Marking): int = MESSAGE_NAMES.fold(0, (s, n) => s + m.waiting.get(n))

  /// The inbox place of its owner that an outbox entry answers into; a
  /// message between instances answers into the receiver, not the owner.
  pure def answerPlace(e: Entry): str =
    if (e.kind == "effect") "results" else if (e.kind == "timer") "timers" else ""

  pure def mkRec(base: int, kind: str, place: str, token: Token, target: str, deadline: int, entry: Id): JournalRecord =
    { base: base, kind: kind, place: place, token: token, target: target, name: "", outcome: "", deadline: deadline,
      entry: entry }

  pure def initMarking(i: str): Marking = {
    inbox: PLACES.mapBy(p => List()),
    created: not(LATE.contains(i)),
    done: false,
    nEntries: 0,
    nEffects: 0,
    nTimers: 0,
    nSent: others(i).mapBy(j => 0),
    seqOut: tuples(others(i), SEND_NAMES.map(n => streamName(n))).mapBy(k => 0),
    nextTid: 0,
    waiting: MESSAGE_NAMES.mapBy(n => 0),
    nCatches: 0,
  }

  /// The inbox places after the cancel of a scope: the places of the scope are
  /// empty (NET-010), the others are as before.
  pure def cancelInbox(ib: str -> List[Token]): str -> List[Token] = {
    val reset = if (bug("cancel_keeps_tokens")) ib else CANCEL_PLACES.fold(ib, (x, p) => x.set(p, List()))
    if (bug("cancel_drops_messages")) MESSAGE_NAMES.fold(reset, (x, p) => x.set(p, List())) else reset
  }

  /// The inbox places that a firing record resets: the withdrawn place, or the
  /// places of the cancelled scope (NET-010).
  pure def resetPlaces(r: JournalRecord): Set[str] =
    if (r.kind == "withdraw") Set(r.place) else if (r.kind == "cancel") CANCEL_PLACES else Set()

  pure def isReset(r: JournalRecord): bool = r.kind == "withdraw" or r.kind == "cancel"

  /// The effect of one journal record on the marking. Used both when a write
  /// commits and when the journal is replayed (FIRE-004).
  pure def applyRec(m: Marking, r: JournalRecord): Marking =
    if (r.kind == "effect") { ...m, nEntries: m.nEntries + 1, nEffects: m.nEffects + 1 }
    else if (r.kind == "send")
      { ...m, nEntries: m.nEntries + 1, nSent: m.nSent.setBy(r.target, n => n + 1),
              seqOut: m.seqOut.setBy((r.target, streamName(r.name)), n => n + 1) }
    else if (r.kind == "timer") { ...m, nEntries: m.nEntries + 1, nTimers: m.nTimers + 1 }
    else if (r.kind == "consume") { ...m, inbox: m.inbox.setBy(r.place, l => l.select(t => t.tid != r.token.tid)) }
    // NET-010: a withdraw empties the place, in the live marking and in replay.
    else if (r.kind == "withdraw") { ...m, inbox: m.inbox.set(r.place, List()) }
    // NET-010, NET-011, TRANS-005: the cancel of a scope resets its inbox places and
    // its ordinary tokens (the catches that wait), and nothing else. Message
    // places stay (TRANS-023). Defects: cancel_keeps_tokens leaves the inbox
    // places, cancel_keeps_waiting the waiting catches, cancel_drops_messages
    // also empties the message places.
    else if (r.kind == "cancel")
      { ...m, waiting: if (bug("cancel_keeps_waiting")) m.waiting else MESSAGE_NAMES.mapBy(n => 0),
              inbox: cancelInbox(m.inbox) }
    else if (r.kind == "await") { ...m, waiting: m.waiting.setBy(r.place, n => n + 1), nCatches: m.nCatches + 1 }
    else if (r.kind == "catch")
      { ...m, waiting: m.waiting.setBy(r.place, n => n - 1),
              inbox: m.inbox.setBy(r.place, l => l.select(t => t.tid != r.token.tid)) }
    // STORE-014, TRANS-024: the creation of an instance gives it its initial
    // marking; a message start keeps the id of its message in the record.
    else if (r.kind == "create") { ...m, created: true }
    // STORE-015: closing a message entry changes the marking of the sender in
    // nothing; the record keeps the closing in the journal.
    else if (r.kind == "close") m
    // FIRE-008: tokens in message places stay. Defect complete_drops_messages: completion discards them.
    else if (r.kind == "complete")
      { ...m, done: true,
              inbox: if (bug("complete_drops_messages")) MESSAGE_NAMES.fold(m.inbox, (ib, n) => ib.set(n, List()))
                     else m.inbox }
    else {
      ...m,
      inbox: m.inbox.setBy(r.place, l => l.append(r.token)),
      nextTid: m.nextTid + 1,
    }

  pure def replay(i: str, journal: List[JournalRecord]): Marking =
    journal.foldl(initMarking(i), (m, r) => applyRec(m, r))

  /// Commit one record to an instance: version + 1, journal, marking.
  pure def appendRec(s: Inst, r: JournalRecord): Inst =
    { version: s.version + 1, journal: s.journal.append(r), m: applyRec(s.m, r) }

  /// The outbox entry a firing of instance `s` creates, if any. A message gets
  /// the next sequence number of its stream, from 1 (STORE-015), and no
  /// attempt yet.
  pure def entryFor(s: Inst, i: str, r: JournalRecord): Entry =
    if (r.kind == "effect") { ...noEntry, kind: "effect", owner: i, open: true, attempt: 0 }
    else if (r.kind == "send")
      { ...noEntry, kind: "message", owner: i, target: r.target, name: r.name, open: true,
                    seq: s.m.seqOut.get((r.target, streamName(r.name))) + 1, tries: 0, nextTry: 0 }
    else { ...noEntry, kind: "timer", owner: i, deadline: r.deadline, open: true }

  pure def createsEntry(r: JournalRecord): bool = Set("effect", "send", "timer").contains(r.kind)

  /// The record that writes token `t` into inbox place `p` of instance `s`.
  pure def inboxRec(s: Inst, p: str, t: Token): JournalRecord =
    mkRec(s.version, "inbox", p, { ...t, tid: s.m.nextTid }, "", -1, noId)

  // ---------------------------------------------------------------------------
  // State

  var db: Db
  var shell: Shell
  var env: Env
  var ghost: Ghost

  def entryOf(id: Id): Entry =
    if (db.outbox.keys().contains(id)) db.outbox.get(id) else noEntry

  def openEntries(i: str): Set[Id] =
    db.outbox.keys().filter(id => db.outbox.get(id).owner == i and db.outbox.get(id).open)

  /// The instance `i`, or an empty one for a name that is not an instance.
  def instOf(i: str): Inst =
    if (INSTANCES.contains(i)) db.store.get(i) else { version: -1, journal: List(), m: initMarking(i) }

  /// The firings the net core may choose for instance `i` in the current store.
  /// Every property must hold for every choice (CONC-003).
  def enabledFirings(i: str): Set[JournalRecord] = {
    val s = db.store.get(i)
    val v = s.version
    val newId = (i, s.m.nEntries)
    val effects =
      if (EFFECT_INSTANCES.contains(i) and s.m.nEffects < MAX_EFFECTS)
        Set(mkRec(v, "effect", "", noToken, "", -1, newId))
      else Set()
    // CONC-006: a message to another instance, of any name; the sender does not wait.
    val sends = others(i).filter(j => SENDERS.contains(i) and s.m.nSent.get(j) < MAX_MESSAGES)
      .map(j => SEND_NAMES.map(n => { ...mkRec(v, "send", "", noToken, j, -1, newId), name: n })).flatten()
    val timers =
      if (s.m.nTimers < MAX_TIMERS) DEADLINES.map(d => mkRec(v, "timer", "", noToken, "", d, newId)) else Set()
    val consumes =
      if (bug("consume_any"))
        BASE_PLACES.map(p => s.m.inbox.get(p).indices().map(k => mkRec(v, "consume", p, s.m.inbox.get(p)[k], "", -1, noId))).flatten()
      else
        BASE_PLACES.filter(p => s.m.inbox.get(p).length() > 0)
          .map(p => mkRec(v, "consume", p, s.m.inbox.get(p).head(), "", -1, noId))
    // NET-010: a withdraw of a place that holds a token or awaits an answer.
    // Withdrawing nothing is a firing without effect on the protocol.
    val withdraws = WITHDRAW_PLACES
      .filter(p => s.m.inbox.get(p).length() > 0 or openEntries(i).exists(id => answerPlace(db.outbox.get(id)) == p))
      .map(p => mkRec(v, "withdraw", p, noToken, "", -1, noId))
    // TRANS-005: the cancel of a scope resets its inbox places and its waiting
    // catches. Cancelling nothing is a firing without effect on the protocol.
    val cancels =
      if (CANCEL_PLACES != Set()
          and (CANCEL_PLACES.exists(p => s.m.inbox.get(p).length() > 0)
               or openEntries(i).exists(id => CANCEL_PLACES.contains(answerPlace(db.outbox.get(id))))
               or nWaiting(s.m) > 0))
        Set(mkRec(v, "cancel", "", noToken, "", -1, noId))
      else Set()
    // A catch first waits for a message of one name (a token outside the inbox
    // places), then consumes the token of that message place. A message may
    // come before or after.
    val awaits =
      if (RECEIVERS.contains(i) and s.m.nCatches < MAX_CATCHES)
        MESSAGE_NAMES.map(n => mkRec(v, "await", n, noToken, "", -1, noId))
      else Set()
    val catches =
      MESSAGE_NAMES.filter(n => s.m.waiting.get(n) > 0 and s.m.inbox.get(n).length() > 0)
        .map(n => mkRec(v, "catch", n, s.m.inbox.get(n).head(), "", -1, noId))
    // FIRE-008, EXEC-007: tokens in message places do not count. Defect
    // complete_blocked_by_message: they do.
    val quiet = BASE_PLACES.forall(p => s.m.inbox.get(p).length() == 0)
      and nWaiting(s.m) == 0
      and (not(bug("complete_blocked_by_message")) or MESSAGE_NAMES.forall(n => s.m.inbox.get(n).length() == 0))
      and (openEntries(i) == Set() or bug("complete_with_open_entry"))
    val complete = if (quiet) Set(mkRec(v, "complete", "", noToken, "", -1, noId)) else Set()
    // An instance that does not exist yet has nothing to fire.
    if (s.m.done or not(s.m.created)) Set()
    else effects.union(sends).union(timers).union(consumes).union(withdraws).union(cancels).union(awaits).union(catches).union(complete)
  }

  /// Write token `t` into place `p` of instance `i` as one store transaction.
  /// Returns the new store and the new history.
  def writeInbox(i: str, p: str, t: Token): (str -> Inst, str -> List[JournalRecord]) = {
    val s = instOf(i)
    val r = inboxRec(s, p, t)
    if (not(INSTANCES.contains(i))) (db.store, ghost.history)
    else if (bug("inbox_unjournaled"))
      (db.store.set(i, { ...s, m: applyRec(s.m, r) }), ghost.history)
    else
      (db.store.set(i, appendRec(s, r)), ghost.history.setBy(i, h => h.append(r)))
  }

  def closeEntry(id: Id, outcome: str): Id -> Entry =
    db.outbox.setBy(id, e => { ...e, open: false, outcome: outcome })

  /// Append record `r` to instance `i` as one store transaction, on the version
  /// current in it. Returns the new store and the new history.
  def writeRec(i: str, r: JournalRecord): (str -> Inst, str -> List[JournalRecord]) = {
    val s = db.store.get(i)
    val rr = { ...r, base: s.version }
    (db.store.set(i, appendRec(s, rr)), ghost.history.setBy(i, h => h.append(rr)))
  }

  /// STORE-015: close message entry `id` with an outcome and a reason. The
  /// closing appends a record to the sender's journal and increments its
  /// version, without checking a version a firing was computed on.
  def closeMessage(id: Id, outcome: str, reason: str, tries: int): (Db, str -> List[JournalRecord]) = {
    val e = entryOf(id)
    val w = writeRec(e.owner, { ...mkRec(-1, "close", "", noToken, "", -1, id), outcome: outcome })
    ({ store: w._1, outbox: db.outbox.set(id, { ...e, open: false, outcome: outcome, reason: reason, tries: tries }) },
     w._2)
  }

  /// FIRE-012: a firing of instance `i` that resets inbox places (a withdraw of
  /// one place, the cancel of a scope) closes every entry of `i` that is open
  /// and answers into one of them. The version check makes
  /// "open in the transaction" the same as "open before the firing": an entry
  /// that answers into the instance closes only with a write to it.
  def resetEntries(i: str, r: JournalRecord): Id -> Entry =
    db.outbox.keys().mapBy(id => {
      val e = db.outbox.get(id)
      // Defects withdraw_closes_all and cancel_closes_all: every open entry of
      // the instance is closed.
      val closeAll = (r.kind == "withdraw" and bug("withdraw_closes_all")) or (r.kind == "cancel" and bug("cancel_closes_all"))
      if (e.owner == i and e.open and (resetPlaces(r).contains(answerPlace(e)) or closeAll))
        { ...e, open: false, outcome: "withdrawn" }
      else e
    })

  def nReports(k: (Id, int)): int =
    if (env.reports.keys().contains(k)) env.reports.get(k) else 0

  /// Whether instance `i` has accepted the message of entry `id`, as a token
  /// or as the message that created it. The ids are read from the journal, so
  /// they stay with the instance after it is complete (STORE-012).
  def holdsMessage(i: str, id: Id): bool =
    journalOf(i).select(r => (r.kind == "inbox" or r.kind == "create") and r.token.kind == "message" and r.token.src == id)
      .length() > 0

  /// An entry of the same stream as entry `e` with a lower number is still
  /// open. The stream is that of `streamName`.
  def earlierOpen(e: Entry): bool = db.outbox.keys().exists(k => {
    val x = db.outbox.get(k)
    x.kind == "message" and x.open and x.owner == e.owner and x.target == e.target
      and streamName(x.name) == streamName(e.name) and x.seq < e.seq
  })

  /// What a delivery of message entry `id` does, by the first rule of
  /// STORE-016 that applies: "wait" (nothing changes), "duplicate" (delivered
  /// before, nothing changes), "accept" (the token is written), "start" (the
  /// message creates the instance), "retry" (an attempt is counted), or the
  /// reason for which the entry is closed as undeliverable.
  def deliveryStatus(id: Id): str = {
    val e = entryOf(id)
    val r = instOf(e.target)
    // Defect no_dedup: the id of the message is not looked up. Defect
    // late_dedup: it is looked up only after the checks that close the entry.
    val held = not(bug("no_dedup")) and holdsMessage(e.target, id)
    if (e.kind != "message" or not(INSTANCES.contains(e.target))) "wait"
    // Rule 1. Defect no_order_check: the stream is not looked at.
    else if (earlierOpen(e) and not(bug("no_order_check"))) "wait"
    // Rule 2: the key names an instance.
    else if (r.m.created and held and not(bug("late_dedup"))) "duplicate"
    else if (r.m.created and START_NAMES.contains(e.name)) "key_used"
    else if (r.m.created and r.m.done) "complete"
    else if (r.m.created and not(MESSAGE_NAMES.contains(e.name))) "no_place"
    else if (r.m.created and held) "duplicate"
    // Rule 2.5: the place is occupied, try again later. Defect busy_undeliverable: give up.
    else if (r.m.created and r.m.inbox.get(e.name).length() > 0)
      (if (bug("busy_undeliverable")) "occupied" else "wait")
    else if (r.m.created) "accept"
    // Rule 3: no instance has the key, and the name is that of the message start.
    else if (START_NAMES.contains(e.name)) "start"
    // Rule 4: unknown key, an attempt not before the next one is due.
    else if (env.now < e.nextTry) "wait"
    else if (e.tries + 1 >= MSG_ATTEMPTS) "unknown_key"
    else "retry"
  }

  def messageToken(id: Id): Token = {
    val e = entryOf(id)
    { ...noToken, kind: "message", src: id, sender: e.owner, seq: e.seq }
  }

  def markVisible(g: Ghost): Ghost = { ...g, visibleAfterError: g.visibleAfterError or g.errorSinceRestart }

  // ---------------------------------------------------------------------------
  // Initial state

  action init = all {
    db' = {
      store: INSTANCES.mapBy(i => { version: 0, journal: List(), m: initMarking(i) }),
      outbox: Map(),
    },
    shell' = {
      workers: WORKERS.mapBy(w => idle),
      ready: INSTANCES,
      watched: Set(),
      toDispatch: Set(),
      toClose: Set(),
      inFlight: Set(),
      seen: Set(),
      halted: false,
    },
    env' = { now: 0, issued: Set(), reports: Map(), sent: Map() },
    ghost' = {
      history: INSTANCES.mapBy(i => List()),
      replies: Set(),
      crashes: 0,
      storeErrors: 0,
      lostLast: Set(),
      errorSinceRestart: false,
      visibleAfterError: false,
      answered: Set(),
      stale: Set(),
    },
  }

  // ---------------------------------------------------------------------------
  // Shell workers: a firing is read and computed, then committed with the
  // version check, then answered (FIRE-001, FIRE-002, CONC-001, CONC-002).

  /// Worker `w` reads instance `i` and computes firing `f`.
  action begin(w: int, i: str, f: JournalRecord): bool = all {
    not(shell.halted),
    shell.workers.get(w).phase == "idle",
    shell.ready.contains(i),
    enabledFirings(i).contains(f),
    db' = db,
    // Defect reply_before_commit: answer the request before the commit.
    shell' = { ...shell,
               workers: shell.workers.set(w,
                 if (bug("reply_before_commit")) { phase: "replying", inst: i, firing: f, version: f.base + 1 }
                 else { phase: "fired", inst: i, firing: f, version: -1 }) },
    // Defect dispatch_before_commit: hand the effect to a worker before the commit.
    env' = if (bug("dispatch_before_commit") and f.kind == "effect")
             { ...env, issued: env.issued.union(Set((f.entry, 1))) }
           else env,
    ghost' = ghost,
  }

  /// A worker that finds nothing to fire for instance `i` clears its hint and
  /// then reads the instance again; if work arrived in between, it sets the
  /// hint again. Clearing first closes the window in which a token written
  /// between the read and the clearing would leave the instance without a hint.
  action clearHint(w: int, i: str): bool = all {
    not(shell.halted),
    shell.workers.get(w).phase == "idle",
    shell.ready.contains(i),
    enabledFirings(i) == Set(),
    db' = db,
    shell' = { ...shell,
               // Defect check_then_clear: keep the hint now, clear it in the second step.
               ready: if (bug("check_then_clear")) shell.ready else shell.ready.exclude(Set(i)),
               workers: shell.workers.set(w, { ...idle, phase: "checking", inst: i }) },
    env' = env,
    ghost' = ghost,
  }

  action recheck(w: int): bool = {
    val i = shell.workers.get(w).inst
    all {
      not(shell.halted),
      shell.workers.get(w).phase == "checking",
      db' = db,
      shell' = { ...shell,
                 ready: if (bug("check_then_clear")) shell.ready.exclude(Set(i))
                        else if (enabledFirings(i) != Set()) shell.ready.union(Set(i))
                        else shell.ready,
                 workers: shell.workers.set(w, idle) },
      env' = env,
      ghost' = ghost,
    }
  }

  /// Worker `w` commits its firing. `err` is "none", or a commit or sync error
  /// whose outcome is unknown: the transaction is "lost" or "durable".
  /// After an error the engine stops until the restart (STORE-005).
  action commit(w: int, err: str): bool = {
    val wk = shell.workers.get(w)
    val i = wk.inst
    val r = wk.firing
    val s = instOf(i)
    val versionOk = s.version == r.base or bug("no_version_check")
    val applied = versionOk and err != "lost"
    val replying = { ...wk, phase: "replying", version: s.version + 1 }
    val keepsGoing = bug("reply_after_store_error")
    all {
      not(shell.halted),
      wk.phase == "fired",
      err == "none" or ghost.storeErrors < MAX_STORE_ERRORS,
      db' = if (applied)
              { store: db.store.set(i, appendRec(s, r)),
                outbox: if (createsEntry(r)) db.outbox.put(r.entry, entryFor(s, i, r))
                        // FIRE-012. Defects withdraw_keeps_entries and cancel_keeps_entries: the entries stay open.
                        else if (isReset(r) and not(bug("withdraw_keeps_entries") and r.kind == "withdraw")
                                 and not(bug("cancel_keeps_entries") and r.kind == "cancel")) resetEntries(i, r)
                        else db.outbox }
            else db,
      env' = env,
      if (err == "none") all {
        // A conflict sends the worker back; the instance stays ready, so the
        // firing is retried on the new version (CONC-002).
        shell' = { ...shell,
                   workers: shell.workers.set(w, if (versionOk) replying else idle),
                   // Defect discard_on_conflict: drop the work instead of retrying it.
                   ready: if (not(versionOk) and bug("discard_on_conflict")) shell.ready.exclude(Set(i))
                          else shell.ready },
        ghost' = { ...ghost, history: if (applied) ghost.history.setBy(i, h => h.append(r)) else ghost.history },
      } else all {
        shell' = { ...shell,
                   halted: not(keepsGoing),
                   workers: shell.workers.set(w, if (keepsGoing and versionOk) replying else idle) },
        ghost' = { ...ghost,
                   history: if (applied) ghost.history.setBy(i, h => h.append(r)) else ghost.history,
                   storeErrors: ghost.storeErrors + 1,
                   errorSinceRestart: true },
      },
    }
  }

  /// Worker `w` answers the firing request after the commit (STORE-004).
  action reply(w: int): bool = {
    val wk = shell.workers.get(w)
    // CONC-010: once the shell has seen that a firing closed entries, it hands
    // out no attempt for them. Defect keep_handouts_after_close: it still does.
    val seesClosing = isReset(wk.firing) and not(bug("keep_handouts_after_close"))
    all {
      not(shell.halted),
      wk.phase == "replying",
      db' = db,
      shell' = { ...shell,
                 workers: shell.workers.set(w, idle),
                 toDispatch: if (seesClosing)
                               shell.toDispatch.filter(k =>
                                 not(entryOf(k._1).owner == wk.inst and entryOf(k._1).outcome == "withdrawn"))
                             else shell.toDispatch },
      env' = env,
      ghost' = markVisible({ ...ghost, replies: ghost.replies.union(Set((wk.inst, wk.version, wk.firing))) }),
    }
  }

  // ---------------------------------------------------------------------------
  // Effects: leases, external workers, results (FIRE-006, FIRE-007, CONC-008)

  /// The shell writes a lease for an effect that was never handed out. It reads
  /// the durable outbox, so this is also the outbox scan. The effect is handed
  /// to a worker in a second step, after the lease is durable.
  action issue(id: Id): bool = {
    val e = entryOf(id)
    all {
      not(shell.halted),
      e.kind == "effect", e.open, e.attempt == 0,
      if (bug("dispatch_before_lease")) all {
        // Defect: hand the effect out first; the lease is not written yet.
        db' = db,
        shell' = shell,
        env' = { ...env, issued: env.issued.union(Set((id, 1))) },
        ghost' = markVisible(ghost),
      } else all {
        db' = { ...db, outbox: db.outbox.set(id, { ...e, attempt: 1, leaseUntil: env.now + LEASE }) },
        shell' = { ...shell,
                   watched: shell.watched.union(Set(id)),
                   toDispatch: shell.toDispatch.union(Set((id, 1))) },
        env' = env,
        ghost' = ghost,
      },
    }
  }

  /// The shell hands attempt `a` of an effect to an external worker. It may
  /// do so at any time before it watches the expiry, also after the lease has
  /// run out. The shell does the latter only for the last attempt (CONC-010);
  /// allowing it for every attempt is a deliberate over-approximation.
  action dispatch(id: Id, a: int): bool = all {
    not(shell.halted),
    shell.toDispatch.contains((id, a)),
    db' = db,
    shell' = { ...shell, toDispatch: shell.toDispatch.exclude(Set((id, a))) },
    env' = { ...env, issued: env.issued.union(Set((id, a))) },
    // CONC-010, FIRE-012: an attempt for an entry that a reset has closed is
    // stale; the shell may hand out one, and not after it has seen the closing.
    ghost' = markVisible({ ...ghost,
                           stale: if (entryOf(id).outcome == "withdrawn")
                                    ghost.stale.union(Set((id, a, closingSeen(id))))
                                  else ghost.stale }),
  }

  /// CONC-010: the shell holds attempt `a` back and lets its lease expire
  /// unused. It does so only after time has passed since the lease was written
  /// (less than the margin is left), and never for the last attempt. Any
  /// margin holds back no more often than this.
  action holdBack(id: Id, a: int): bool = all {
    not(shell.halted),
    shell.toDispatch.contains((id, a)),
    a < MAX_ATTEMPTS or bug("hold_back_last"),
    env.now > entryOf(id).leaseUntil - LEASE,
    db' = db,
    shell' = { ...shell, toDispatch: shell.toDispatch.exclude(Set((id, a))) },
    env' = env,
    ghost' = ghost,
  }

  /// A lease has expired: hand the effect out again with the same id, or, after
  /// the last attempt, write a failure token and close the entry.
  action expire(id: Id): bool = {
    val e = entryOf(id)
    val o = e.owner
    val retry = e.attempt < MAX_ATTEMPTS or bug("unbounded_retry")
    val issuedId = if (bug("new_id_on_retry")) (id._1, id._2 + 100) else id
    val failure = { ...noToken, kind: "failure", src: id, attempt: e.attempt }
    val written = writeInbox(o, "results", failure)
    all {
      not(shell.halted),
      e.kind == "effect", e.open or (bug("lease_after_withdraw") and e.outcome == "withdrawn"), e.attempt >= 1,
      env.now > e.leaseUntil,
      shell.watched.contains(id),
      // The shell decides on the hand-out when it takes the reply to the
      // lease, before it watches the expiry.
      not(shell.toDispatch.contains((id, e.attempt))),
      if (retry) all {
        db' = { ...db, outbox: db.outbox.set(id, { ...e, attempt: e.attempt + 1, leaseUntil: env.now + LEASE }) },
        shell' = { ...shell, toDispatch: shell.toDispatch.union(Set((issuedId, e.attempt + 1))) },
        env' = env,
        ghost' = ghost,
      } else all {
        db' = { store: written._1, outbox: closeEntry(id, "failed") },
        shell' = { ...shell, watched: shell.watched.exclude(Set(id)), ready: shell.ready.union(Set(o)) },
        env' = env,
        ghost' = { ...ghost, history: written._2 },
      },
    }
  }

  /// An external worker reports the result of attempt `a`. The engine accepts
  /// it only for an open entry and the current attempt; otherwise it is dropped.
  action report(id: Id, a: int): bool = {
    val k = (id, a)
    val e = entryOf(id)
    val o = e.owner
    val accept = e.kind == "effect"
      and (e.open or bug("accept_duplicate_result") or (bug("accept_withdrawn_result") and e.outcome == "withdrawn"))
      and (e.attempt == a or bug("accept_stale_result"))
    val result = { ...noToken, kind: "result", src: id, attempt: a }
    val written = writeInbox(o, "results", result)
    all {
      not(shell.halted),
      env.issued.contains(k),
      nReports(k) < MAX_REPORTS,
      env' = { ...env, reports: env.reports.put(k, nReports(k) + 1) },
      if (accept) all {
        // Defect accept_withdrawn_result keeps the outcome: the entry is still withdrawn.
        db' = { store: written._1, outbox: if (e.outcome == "withdrawn") db.outbox else closeEntry(id, "result") },
        shell' = { ...shell, watched: shell.watched.exclude(Set(id)), ready: shell.ready.union(Set(o)) },
        ghost' = { ...ghost, history: written._2 },
      } else all {
        db' = db,
        shell' = shell,
        ghost' = ghost,
      },
    }
  }

  // ---------------------------------------------------------------------------
  // Timers (TIME-001)

  /// The timer service writes a due timer as a token and closes the entry.
  action timerFire(id: Id): bool = {
    val e = entryOf(id)
    val o = e.owner
    val t = { ...noToken, kind: "timer", src: id, deadline: e.deadline, at: env.now }
    val written = writeInbox(o, "timers", t)
    all {
      not(shell.halted),
      e.kind == "timer",
      // STORE-010: only for an open entry. Defect timer_after_withdraw: also for a withdrawn one.
      e.open or (bug("timer_after_withdraw") and e.outcome == "withdrawn"),
      env.now >= e.deadline or bug("timer_early"),
      db' = { store: written._1, outbox: closeEntry(id, "fired") },
      shell' = { ...shell, ready: shell.ready.union(Set(o)) },
      env' = env,
      ghost' = { ...ghost, history: written._2 },
    }
  }

  /// The clock advances only while a lease, a timer or the next attempt of a
  /// message is still pending, so the state space stays finite. It may also
  /// advance between a durable lease and its hand-out, as a machine thread that
  /// lags behind (CONC-010).
  action tick: bool = all {
    db.outbox.keys().exists(id => {
      val e = db.outbox.get(id)
      e.open and ((e.kind == "timer" and e.deadline > env.now)
                  or (e.kind == "effect" and e.attempt >= 1 and e.leaseUntil >= env.now)
                  or (e.kind == "message" and e.nextTry > env.now))
    }),
    db' = db,
    shell' = shell,
    env' = { ...env, now: env.now + 1 },
    ghost' = ghost,
  }

  // ---------------------------------------------------------------------------
  // Messages between instances (CONC-006, CONC-007)

  /// The transaction that creates instance `i`, by a start from outside or by a
  /// message start whose token `t` it keeps (STORE-014, TRANS-024).
  def writeCreate(i: str, name: str, t: Token): (str -> Inst, str -> List[JournalRecord]) =
    writeRec(i, mkRec(-1, "create", name, t, "", -1, noId))

  /// A delivery worker tries to bring message `id` to its receiver in one
  /// transaction (STORE-016). An accepted message is written into the place of
  /// its name and a message start creates the receiver, both in the receiver's
  /// transaction; the sender entry is closed in a transaction of its own
  /// afterwards (CONC-006). An undeliverable message closes the entry in the
  /// delivery transaction, which writes nothing to the receiver. Unknown key:
  /// the attempt is counted at the entry, which changes no instance.
  action deliver(id: Id): bool = {
    val e = entryOf(id)
    val st = deliveryStatus(id)
    val written = if (st == "start") writeCreate(e.target, e.name, messageToken(id))
                  else if (MESSAGE_NAMES.contains(e.name)) writeInbox(e.target, e.name, messageToken(id))
                  else (db.store, ghost.history)
    val tries = if (st == "unknown_key") e.tries + 1 else e.tries
    val closed = closeMessage(id, "undeliverable", st, tries)
    all {
      not(shell.halted),
      e.kind == "message", e.open,
      not(shell.toClose.exists(c => c._1 == id)),
      not(shell.inFlight.contains(id)),
      st != "wait",
      env' = env,
      if (bug("close_before_deliver") and Set("accept", "start").contains(st)) all {
        // Defect: close the sender entry first, keep the message in memory.
        val early = closeMessage(id, "delivered", "", e.tries)
        all {
          db' = early._1,
          shell' = { ...shell, inFlight: shell.inFlight.union(Set(id)), ready: shell.ready.union(Set(e.owner)) },
          ghost' = { ...ghost, history: early._2 },
        }
      } else if (st == "accept" or st == "start") all {
        db' = { ...db, store: written._1 },
        shell' = { ...shell,
                   toClose: shell.toClose.union(Set((id, "delivered"))),
                   ready: shell.ready.union(Set(e.target)) },
        ghost' = { ...ghost, history: written._2 },
      } else if (st == "duplicate") all {
        db' = db,
        shell' = { ...shell, toClose: shell.toClose.union(Set((id, "delivered"))) },
        ghost' = ghost,
      } else if (st == "retry") all {
        db' = { ...db, outbox: db.outbox.set(id, { ...e, tries: e.tries + 1, nextTry: env.now + 1 }) },
        shell' = shell,
        ghost' = ghost,
      } else all {
        // Undeliverable: the closing is part of the delivery transaction and
        // wakes the sender, whose completion the entry may have held up.
        db' = closed._1,
        shell' = { ...shell, ready: shell.ready.union(Set(e.owner)) },
        ghost' = { ...ghost, history: closed._2 },
      },
    }
  }

  /// The delivery worker closes the sender entry of a delivered message. The
  /// last open entry of the sender may have kept it from completing, so the
  /// sender gets a ready hint (CONC-009). The closing is conditional on the
  /// entry being open (STORE-015).
  action closeDelivered(id: Id, outcome: str): bool = {
    val closed = closeMessage(id, outcome, "", entryOf(id).tries)
    all {
      not(shell.halted),
      shell.toClose.contains((id, outcome)),
      db' = if (entryOf(id).open) closed._1 else db,
      shell' = { ...shell,
                 toClose: shell.toClose.exclude(Set((id, outcome))),
                 // Defect close_without_hint: the sender is not woken.
                 ready: if (bug("close_without_hint")) shell.ready else shell.ready.union(Set(entryOf(id).owner)) },
      env' = env,
      ghost' = if (entryOf(id).open) { ...ghost, history: closed._2 } else ghost,
    }
  }

  /// Only for the mutant close_before_deliver: write the message from memory.
  action arrive(id: Id): bool = {
    val e = entryOf(id)
    val st = deliveryStatus(id)
    val written = if (st == "start") writeCreate(e.target, e.name, messageToken(id))
                  else if (MESSAGE_NAMES.contains(e.name)) writeInbox(e.target, e.name, messageToken(id))
                  else (db.store, ghost.history)
    val writes = st == "accept" or st == "start"
    all {
      not(shell.halted),
      shell.inFlight.contains(id),
      st != "wait",
      db' = if (writes) { ...db, store: written._1 } else db,
      shell' = { ...shell,
                 inFlight: shell.inFlight.exclude(Set(id)),
                 ready: if (writes) shell.ready.union(Set(e.target)) else shell.ready },
      env' = env,
      ghost' = if (writes) { ...ghost, history: written._2 } else ghost,
    }
  }

  /// A start from outside with data that name the key of a late instance
  /// (TRANS-002, STORE-014). A second start with the key is rejected and
  /// changes nothing, so it is no step.
  action startOutside(i: str): bool = {
    val written = writeCreate(i, "", noToken)
    all {
      not(shell.halted),
      LATE.contains(i),
      not(db.store.get(i).m.created),
      db' = { ...db, store: written._1 },
      shell' = { ...shell, ready: shell.ready.union(Set(i)) },
      env' = env,
      ghost' = { ...ghost, history: written._2 },
    }
  }

  // ---------------------------------------------------------------------------
  // Messages from outside (STORE-012, EXEC-006)

  def nSent(k: (str, str, int)): int =
    if (env.sent.keys().contains(k)) env.sent.get(k) else 0

  /// Whether instance `i` has accepted a message with id `mid`. The store keeps
  /// the ids with the instance (the journal holds them); the defect
  /// dedup_in_memory keeps them in the memory of the engine instead.
  def accepted(i: str, mid: int): bool =
    if (bug("dedup_in_memory")) shell.seen.contains((i, mid))
    else inboxRecs(i).select(r => r.token.kind == "external" and r.token.mid == mid).length() > 0

  /// What the store answers to message `mid` of name `n` for instance `i`.
  def messageOutcome(i: str, n: str, mid: int): str = {
    val s = instOf(i)
    if (not(s.m.created)) "unknown"
    else if (s.m.done and not(bug("message_after_complete"))) "complete"
    else if (accepted(i, mid) and not(bug("no_message_dedup"))) "already"
    // Defect busy_answered_as_already: a busy place is answered as already accepted.
    else if (s.m.inbox.get(n).length() > 0 and bug("busy_answered_as_already")) "already"
    else if (s.m.inbox.get(n).length() > 0 and not(bug("no_busy_check"))) "busy"
    else "accepted"
  }

  /// A sender outside the engine sends message `mid` of name `n` to instance
  /// `i`, at least once: it may send again, for example after a lost answer.
  /// The store accepts it in one transaction of the instance, or rejects it and
  /// changes nothing (STORE-012); the answer leaves after the commit
  /// (STORE-004). An accepted message is an inbox token, so it sets the ready
  /// hint (CONC-009).
  action receiveMessage(i: str, n: str, mid: int): bool = {
    val k = (i, n, mid)
    val outcome = messageOutcome(i, n, mid)
    val t = { ...noToken, kind: "external", mid: mid }
    val written = writeInbox(i, n, t)
    val answered = ghost.answered.union(Set((i, n, mid, outcome)))
    all {
      not(shell.halted),
      EXTERNAL.contains((n, mid)),
      nSent(k) < MAX_SENDS,
      env' = { ...env, sent: env.sent.put(k, nSent(k) + 1) },
      if (outcome == "accepted") all {
        db' = { ...db, store: written._1 },
        shell' = { ...shell,
                   // Defect message_without_hint: the instance is not woken.
                   ready: if (bug("message_without_hint")) shell.ready else shell.ready.union(Set(i)),
                   seen: if (bug("dedup_in_memory")) shell.seen.union(Set((i, mid))) else shell.seen },
        ghost' = { ...ghost, history: written._2, answered: answered },
      } else all {
        db' = db,
        shell' = shell,
        ghost' = { ...ghost, answered: answered },
      },
    }
  }

  // ---------------------------------------------------------------------------
  // Crash and restart

  /// The engine process dies at any point and restarts. Volatile state is lost;
  /// the restart scans the outbox and the instances. A restart after a store
  /// error does not count as a crash.
  action crash: bool = {
    val leased = db.outbox.keys().filter(id => {
      val e = db.outbox.get(id)
      e.kind == "effect" and e.open and e.attempt >= 1
    })
    val lost =
      if (bug("lose_last_commit"))
        db.store.keys().mapBy(i => {
          val s = db.store.get(i)
          val n = s.journal.length()
          if (n == 0) s
          else { version: s.version - 1, journal: s.journal.slice(0, n - 1), m: replay(i, s.journal.slice(0, n - 1)) }
        })
      else db.store
    all {
      shell.halted or ghost.crashes < MAX_CRASHES,
      db' = { ...db, store: lost },
      shell' = {
        workers: WORKERS.mapBy(w => idle),
        ready: if (bug("no_restart_scan")) Set() else INSTANCES.filter(i => enabledFirings(i) != Set()),
        watched: if (bug("restart_skips_leased")) Set() else leased,
        toDispatch: Set(),
        toClose: Set(),
        inFlight: Set(),
        seen: Set(),
        halted: false,
      },
      env' = env,
      ghost' = { ...ghost,
                 crashes: if (shell.halted) ghost.crashes else ghost.crashes + 1,
                 errorSinceRestart: false,
                 lostLast: ghost.lostLast.union(
                   shell.toDispatch.filter(k => k._2 == MAX_ATTEMPTS).map(k => k._1)) },
    }
  }

  // ---------------------------------------------------------------------------
  // Terminal states

  /// CONC-012: an open message entry that waits for its own stream, not for
  /// another: an earlier message of the same sender, receiver and name is open,
  /// or the place of its name at the receiver holds a token. It stays open for
  /// good only if the receiver never consumes that token, which the
  /// specification allows; a message that waits for a message of another name
  /// is never stuck this way.
  def waitsForOwnStream(id: Id): bool = {
    val e = db.outbox.get(id)
    val r = instOf(e.target)
    e.kind == "message" and e.open and deliveryStatus(id) == "wait" and (
      db.outbox.keys().exists(k => {
        val x = db.outbox.get(k)
        x.kind == "message" and x.open and x.owner == e.owner and x.target == e.target and x.name == e.name
          and x.seq < e.seq
      })
      or (r.m.created and MESSAGE_NAMES.contains(e.name) and r.m.inbox.get(e.name).length() > 0))
  }

  /// Every entry is closed, or it is a message that waits for its own stream.
  val allEntriesSettled: bool =
    db.outbox.keys().forall(id => not(db.outbox.get(id).open) or waitsForOwnStream(id))
  /// Message places may keep a token for good (FIRE-008).
  val allInboxesEmpty: bool =
    INSTANCES.forall(i => BASE_PLACES.forall(p => db.store.get(i).m.inbox.get(p).length() == 0))
  val noWorkInProgress: bool =
    WORKERS.forall(w => shell.workers.get(w).phase == "idle")
      and shell.toClose == Set() and shell.inFlight == Set() and shell.toDispatch == Set()
      and not(shell.halted)

  /// Everything committed has been carried out and answered, except messages
  /// that their receiver does not consume.
  val resolved: bool = allEntriesSettled and allInboxesEmpty and noWorkInProgress

  /// Resolved, and no instance has anything left to fire: every instance has
  /// done all its work, so no ready hint can have been lost on the way. Each
  /// instance is complete, waits for a message that may never come, holds a
  /// message that its receiver does not consume (CONC-012), or has not been
  /// created.
  val final: bool = resolved and INSTANCES.forall(i => enabledFirings(i) == Set())
    and INSTANCES.forall(i => {
      val m = db.store.get(i).m
      m.done or nWaiting(m) > 0 or openEntries(i) != Set() or not(m.created)
    })

  /// Stuttering is allowed only in a final state. A state in which no other
  /// action is enabled and that is not final is therefore a deadlock, which TLC
  /// reports (FIRE-006, CONC-002, CONC-006, CONC-008).
  action quiescent: bool = all { final, db' = db, shell' = shell, env' = env, ghost' = ghost }

  // ---------------------------------------------------------------------------
  // Next-state relation

  pure val ERRORS: Set[str] = Set("none", "lost", "durable")

  action step = any {
    nondet w = WORKERS.oneOf()
    nondet i = INSTANCES.oneOf()
    nondet f = enabledFirings(i).oneOf()
    begin(w, i, f),
    nondet w = WORKERS.oneOf()
    nondet i = INSTANCES.oneOf()
    clearHint(w, i),
    nondet w = WORKERS.oneOf()
    recheck(w),
    nondet w = WORKERS.oneOf()
    nondet err = ERRORS.oneOf()
    commit(w, err),
    nondet w = WORKERS.oneOf()
    reply(w),
    nondet id = db.outbox.keys().oneOf()
    issue(id),
    nondet k = shell.toDispatch.oneOf()
    dispatch(k._1, k._2),
    nondet k = shell.toDispatch.oneOf()
    holdBack(k._1, k._2),
    nondet id = db.outbox.keys().oneOf()
    expire(id),
    nondet k = env.issued.oneOf()
    report(k._1, k._2),
    nondet id = db.outbox.keys().oneOf()
    timerFire(id),
    tick,
    nondet id = db.outbox.keys().oneOf()
    deliver(id),
    nondet c = shell.toClose.oneOf()
    closeDelivered(c._1, c._2),
    nondet id = shell.inFlight.oneOf()
    arrive(id),
    nondet i = INSTANCES.oneOf()
    startOutside(i),
    nondet i = INSTANCES.oneOf()
    nondet x = EXTERNAL.oneOf()
    receiveMessage(i, x._1, x._2),
    crash,
    quiescent,
  }

  // ---------------------------------------------------------------------------
  // Invariants

  def journalOf(i: str): List[JournalRecord] = db.store.get(i).journal

  def inboxRecs(i: str): List[JournalRecord] = journalOf(i).select(r => r.kind == "inbox")

  /// Records of all instances that wrote a token answering entry `id`, or that
  /// a message of entry `id` created.
  def answers(id: Id): Set[JournalRecord] =
    INSTANCES.map(i => journalOf(i).indices().map(k => journalOf(i)[k])).flatten()
      .filter(r => (r.kind == "inbox" or r.kind == "create") and r.token.src == id)

  /// CONC-001, STORE-003, FIRE-001: the writes to each instance form a chain;
  /// the k-th record was computed on version k, and the version counts them.
  val FiringsFormChain: bool = INSTANCES.forall(i => {
    val s = db.store.get(i)
    s.version == s.journal.length() and s.journal.indices().forall(k => s.journal[k].base == k)
  })

  /// FIRE-005: the durable journal always equals everything ever committed.
  val NoCommittedFiringLost: bool = INSTANCES.forall(i => journalOf(i) == ghost.history.get(i))

  /// FIRE-003, FIRE-005, STORE-004: a reply refers to the durable journal
  /// record of exactly the firing it answers, and an attempt is handed to a
  /// worker only after its effect and its lease are durable.
  val NothingUncommittedVisible: bool = and {
    ghost.replies.forall(r => {
      val j = journalOf(r._1)
      1 <= r._2 and r._2 <= j.length() and j[r._2 - 1] == r._3
    }),
    env.issued.forall(k => db.outbox.keys().contains(k._1) and db.outbox.get(k._1).attempt >= k._2),
  }

  /// STORE-005: no reply and no dispatch between a store error and the restart.
  val NoReplyAfterStoreError: bool = not(ghost.visibleAfterError)

  /// FIRE-004, FIRE-002: replaying the durable journal yields the marking.
  val ReplayEqualsMarking: bool = INSTANCES.forall(i => replay(i, journalOf(i)) == db.store.get(i).m)

  /// FIRE-006: no durable outbox entry is orphaned. An open effect either has
  /// no lease yet (the scan finds it) or the shell watches its lease, so a lost
  /// or hanging attempt is handed out again. A closed entry has arrived where it
  /// belongs.
  val OutboxEntryRecoverable: bool = db.outbox.keys().forall(id => {
    val e = db.outbox.get(id)
    if (e.kind == "effect" and e.open)
      e.attempt == 0 or shell.watched.contains(id) or shell.halted
    // FIRE-012: a withdrawn entry is no longer awaited.
    else if (e.outcome == "withdrawn") true
    else if (e.kind == "message" and not(e.open))
      e.outcome == "undeliverable" or answers(id) != Set()
    else if (not(e.open))
      answers(id) != Set()
    else true
  })

  /// FIRE-007, CONC-008: every effect id was created by exactly one firing, and
  /// every attempt handed out uses that id.
  val EffectIdStable: bool = and {
    env.issued.forall(k => entryOf(k._1).kind == "effect" and k._2 <= entryOf(k._1).attempt),
    INSTANCES.forall(i =>
      journalOf(i).indices().forall(a => journalOf(i).indices().forall(b =>
        (createsEntry(journalOf(i)[a]) and createsEntry(journalOf(i)[b])
          and journalOf(i)[a].entry == journalOf(i)[b].entry) implies a == b))),
  }

  /// FIRE-006, CONC-010: an effect fails only after at least one attempt was
  /// handed to a worker, unless a crash or a store error came between the
  /// lease of its last attempt and the hand-out (the restart only watches that
  /// lease). The last attempt is never held back.
  val EffectHandedOutBeforeFailure: bool = db.outbox.keys().forall(id => {
    val e = db.outbox.get(id)
    (e.kind == "effect" and e.outcome == "failed") implies
      (env.issued.exists(k => k._1 == id) or ghost.lostLast.contains(id))
  })

  /// FIRE-007: at most one result or failure token per effect, from the attempt
  /// that was current when it was accepted.
  val AtMostOneResultPerEffect: bool = db.outbox.keys().forall(id => {
    val e = db.outbox.get(id)
    val rs = answers(id)
    e.kind != "effect" or (rs.size() <= 1 and rs.forall(r => r.token.attempt == e.attempt))
  })

  /// CONC-008: no effect is handed out more often than MAX_ATTEMPTS.
  val AttemptsBounded: bool = and {
    db.outbox.keys().forall(id => db.outbox.get(id).attempt <= MAX_ATTEMPTS),
    env.issued.forall(k => k._2 <= MAX_ATTEMPTS),
  }

  /// CONC-007: the tokens of each inbox place are consumed in commit order.
  /// Replaying the journal of a place as a queue of token ids, every firing
  /// that consumes from it takes the head; a withdraw or the cancel of a scope
  /// that resets the place empties the queue (NET-010).
  val InboxConsumedInCommitOrder: bool = INSTANCES.forall(i => PLACES.forall(p => {
    val res = journalOf(i).select(r => r.place == p or resetPlaces(r).contains(p)).foldl((List(), true), (acc, r) => {
      val q = acc._1
      if (r.kind == "inbox") (q.append(r.token.tid), acc._2)
      else if (r.kind == "consume" or r.kind == "catch")
        (if (q.length() > 0) q.tail() else q, acc._2 and q.length() > 0 and q.head() == r.token.tid)
      else if (isReset(r)) (List(), acc._2)
      else acc
    })
    res._2
  }))

  /// The records of instance `r` that accepted a message of sender `s` with
  /// name `n`: a token in its place, or the creation by a message start.
  def acceptedOf(r: str, s: str, n: str): List[JournalRecord] =
    journalOf(r).select(x => (x.kind == "inbox" or x.kind == "create") and x.token.kind == "message"
                             and x.token.sender == s and x.place == n)

  /// CONC-006, CONC-007, STORE-016: each message reaches the receiver at most
  /// once, and the messages of one stream (sender, receiver, name) arrive in
  /// the sender's order. A message of the stream that is undeliverable leaves
  /// a gap. Nothing is said about the order of different names.
  val MessagesOnceInStreamOrder: bool = INSTANCES.forall(r => others(r).forall(s => SEND_NAMES.forall(n => {
    val got = acceptedOf(r, s, n)
    got.indices().forall(k => k == 0 or got[k - 1].token.seq < got[k].token.seq)
  })))

  /// CONC-006, CONC-012, STORE-016: a message is closed as undeliverable only
  /// if its receiver never takes it: the receiver is complete, has no place
  /// for the name, or exists already for a message start (the key is used),
  /// or no instance had the key at the last of the allowed attempts. A message
  /// that only waits (an earlier message of its stream is open, or the place
  /// is occupied) is not given up, and an undeliverable message never reached
  /// the receiver.
  val UndeliverableOnlyForGood: bool = db.outbox.keys().forall(id => {
    val e = db.outbox.get(id)
    val r = db.store.get(e.target).m
    (e.kind == "message" and e.outcome == "undeliverable") implies and {
      answers(id) == Set(),
      if (e.reason == "complete") r.created and r.done
      else if (e.reason == "no_place") r.created and not(MESSAGE_NAMES.contains(e.name)) and not(START_NAMES.contains(e.name))
      else if (e.reason == "key_used") r.created and START_NAMES.contains(e.name)
      else if (e.reason == "unknown_key") e.tries == MSG_ATTEMPTS
      else false,
    }
  })

  /// CONC-012: an attempt is counted only when no instance had the key, and
  /// no more than the limit.
  val MessageTriesBounded: bool = db.outbox.keys().forall(id => {
    val e = db.outbox.get(id)
    e.kind == "message" implies (0 <= e.tries and e.tries <= MSG_ATTEMPTS)
  })

  /// STORE-014, TRANS-024: an instance is created once, by its first journal
  /// record, and exists from then on; an instance whose key was used from the
  /// beginning has no creation record.
  val CreatedOnce: bool = INSTANCES.forall(i => {
    val j = journalOf(i)
    val creates = j.indices().filter(k => j[k].kind == "create")
    and {
      creates.size() <= 1,
      creates.forall(k => k == 0),
      LATE.contains(i) or creates == Set(),
      db.store.get(i).m.created == (not(LATE.contains(i)) or creates.size() == 1),
    }
  })

  /// TIME-001: a timer token is written only when the clock has reached the
  /// stored deadline.
  val TimerNotEarly: bool = INSTANCES.forall(i =>
    inboxRecs(i).select(r => r.token.kind == "timer").foldl(true, (ok, r) => ok and r.token.at >= r.token.deadline))

  /// FIRE-008, EXEC-007, STORE-011, STORE-012: a completed instance has no
  /// token outside its message places, no waiting catch and no open outbox
  /// entry, and nothing is committed to it after the completion, also no
  /// message.
  val CompleteMeansQuiet: bool = INSTANCES.forall(i => {
    val s = db.store.get(i)
    s.m.done implies and {
      BASE_PLACES.forall(p => s.m.inbox.get(p).length() == 0),
      nWaiting(s.m) == 0,
      openEntries(i) == Set(),
      s.journal.length() > 0 and s.journal[s.journal.length() - 1].kind == "complete",
    }
  })

  /// The number of outbox entries that instance `i` created before journal
  /// position `k`. Entry ids count the entries of their owner, so entry
  /// (i, n) was created before position `k` exactly when n is smaller.
  def entriesBefore(i: str, k: int): int = journalOf(i).slice(0, k).select(r => createsEntry(r)).length()

  /// NET-010, FIRE-012, STORE-010: a reset takes back what it names. After a
  /// firing of instance `i` resets inbox places (a withdraw of one place, the
  /// cancel of a scope), every entry of `i` created before it that answers
  /// into one of them is closed (answered before, or withdrawn), and no token
  /// that answers such an entry enters one of the places later. An entry is
  /// closed as withdrawn only by a reset of the place it answers into, after
  /// its creation.
  val ResetTakesBack: bool = and {
    INSTANCES.forall(i => {
      val j = journalOf(i)
      j.indices().forall(k => isReset(j[k]) implies {
        val before = entriesBefore(i, k)
        and {
          db.outbox.keys().forall(id => {
            val e = db.outbox.get(id)
            (id._1 == i and id._2 < before and resetPlaces(j[k]).contains(answerPlace(e))) implies not(e.open)
          }),
          j.indices().forall(x =>
            (x > k and j[x].kind == "inbox" and resetPlaces(j[k]).contains(j[x].place) and j[x].token.src._1 == i)
              implies j[x].token.src._2 >= before),
        }
      })
    }),
    // Only the entries that a reset names are closed as withdrawn.
    db.outbox.keys().forall(id => {
      val j = journalOf(id._1)
      db.outbox.get(id).outcome == "withdrawn" implies j.indices().exists(k =>
        isReset(j[k]) and resetPlaces(j[k]).contains(answerPlace(db.outbox.get(id))) and id._2 < entriesBefore(id._1, k))
    }),
  }

  /// FIRE-012, STORE-010: no answer is accepted for an entry closed as
  /// withdrawn: no result, failure or timer token of it is in any journal.
  val NoAnswerAfterWithdrawn: bool =
    db.outbox.keys().forall(id => db.outbox.get(id).outcome == "withdrawn" implies answers(id) == Set())

  /// NET-010, NET-011: a reset only removes tokens. After a firing of a
  /// withdraw or a cancel, the reset places are empty (for a cancel also its
  /// ordinary tokens, the waiting catches), and everything else of the marking
  /// is as before.
  val ResetEmptiesPlaces: bool = INSTANCES.forall(i => {
    val j = journalOf(i)
    j.indices().forall(k => isReset(j[k]) implies {
      val before = replay(i, j.slice(0, k))
      val after = replay(i, j.slice(0, k + 1))
      and {
        resetPlaces(j[k]).forall(p => after.inbox.get(p).length() == 0),
        PLACES.exclude(resetPlaces(j[k])).forall(p => after.inbox.get(p) == before.inbox.get(p)),
        after.waiting == (if (j[k].kind == "cancel") MESSAGE_NAMES.mapBy(n => 0) else before.waiting),
        { ...after, inbox: before.inbox, waiting: before.waiting } == before,
      }
    })
  })

  /// TRANS-005: the instance completes after the cancel. What the cancel took
  /// back no longer keeps the instance from completing: an instance that was
  /// cancelled and has awaited nothing since has no catch that waits (a catch
  /// that waits would count as "waits for a message" in a final state, and the
  /// terminal check would pass). Together with `ResetTakesBack` (no entry of the
  /// scope is left open) and the terminal check (every run reaches a final
  /// state), the instance completes.
  val CancelledScopeCompletes: bool = INSTANCES.forall(i => {
    val j = journalOf(i)
    val lastCancel = j.indices().filter(k => j[k].kind == "cancel").fold(-1, (a, b) => if (a > b) a else b)
    (lastCancel >= 0 and j.slice(lastCancel + 1, j.length()).select(r => r.kind == "await").length() == 0)
      implies nWaiting(db.store.get(i).m) == 0
  })

  /// Whether the shell has seen the firing that closed entry `id`: it has
  /// replied to a reset that names the entry's place, after the entry existed.
  def closingSeen(id: Id): bool = {
    val j = journalOf(id._1)
    j.indices().exists(k =>
      isReset(j[k]) and resetPlaces(j[k]).contains(answerPlace(entryOf(id)))
        and id._2 < entriesBefore(id._1, k) and ghost.replies.contains((id._1, k + 1, j[k])))
  }

  /// CONC-010, FIRE-012: the handler gets at most one call for an entry that is
  /// closed by then: the attempt whose lease had committed before the closing.
  val AtMostOneStaleHandOut: bool =
    db.outbox.keys().forall(id => ghost.stale.filter(t => t._1 == id).size() <= 1)

  /// CONC-010: the shell hands out no attempt for an entry after it has seen
  /// the firing that closed it.
  val NoHandOutAfterClosingSeen: bool = ghost.stale.forall(t => not(t._3))

  def externalRecs(i: str): List[JournalRecord] = inboxRecs(i).select(r => r.token.kind == "external")

  /// STORE-012, EXEC-006: an instance accepts each message id at most once.
  val MessageAcceptedOnce: bool = INSTANCES.forall(i => {
    val got = externalRecs(i)
    got.indices().forall(a => got.indices().forall(b => got[a].token.mid == got[b].token.mid implies a == b))
  })

  /// EXEC-006, STORE-012: at most one message of a name waits at a time, so
  /// the values a catch reads are those of the message it consumes.
  val OneMessageWaits: bool =
    INSTANCES.forall(i => MESSAGE_NAMES.forall(n => db.store.get(i).m.inbox.get(n).length() <= 1))

  /// EXEC-006, EXEC-007, FIRE-008: an accepted message, from outside or from
  /// another instance, stays in its place until a catch consumes it, also when
  /// the instance completes without it.
  val MessageKeptUntilConsumed: bool = INSTANCES.forall(i => {
    val s = db.store.get(i)
    inboxRecs(i).select(r => MESSAGE_NAMES.contains(r.place)).foldl(true, (ok, r) => ok and (
      s.m.inbox.get(r.place).select(t => t.tid == r.token.tid).length() == 1
        or journalOf(i).select(x => x.kind == "catch" and x.token.tid == r.token.tid).length() == 1))
  })

  /// STORE-012: the answers to a sender are true. Accepted and already
  /// accepted name a message id that the instance holds in its durable
  /// journal (ids are unique per instance, not per name); complete names a
  /// complete instance.
  val MessageAnswersTrue: bool = ghost.answered.forall(a => {
    val held = externalRecs(a._1).select(r => r.token.mid == a._3).length() == 1
    if (a._4 == "accepted" or a._4 == "already") held
    else if (a._4 == "complete") db.store.get(a._1).m.done
    else true
  })

  /// FIRE-006, CONC-002, CONC-006, CONC-008: under weak fairness, every run
  /// ends in a final state and stays there. TLC checks this; it also rules
  /// out cycles that the deadlock check alone would miss.
  temporal EventuallyResolved = weakFair(step, (db, shell, env, ghost)) implies eventually(always(final))

  /// All invariants together.
  val Safety: bool = and {
    FiringsFormChain,
    NoCommittedFiringLost,
    NothingUncommittedVisible,
    NoReplyAfterStoreError,
    ReplayEqualsMarking,
    OutboxEntryRecoverable,
    EffectHandedOutBeforeFailure,
    EffectIdStable,
    AtMostOneResultPerEffect,
    AttemptsBounded,
    InboxConsumedInCommitOrder,
    MessagesOnceInStreamOrder,
    UndeliverableOnlyForGood,
    MessageTriesBounded,
    CreatedOnce,
    TimerNotEarly,
    CompleteMeansQuiet,
    ResetTakesBack,
    NoAnswerAfterWithdrawn,
    ResetEmptiesPlaces,
    CancelledScopeCompletes,
    AtMostOneStaleHandOut,
    NoHandOutAfterClosingSeen,
    MessageAcceptedOnce,
    OneMessageWaits,
    MessageKeptUntilConsumed,
    MessageAnswersTrue,
  }
}
