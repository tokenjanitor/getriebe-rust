//! The cancel of a scope (NET-010, FIRE-012, EXEC-004, STORE-010) on the scope of `common::scope`: a firing that resets
//! ordinary places and the result and failure places of the tasks in the scope removes their tokens and closes the
//! entries of the effects still open, also with an attempt running, in its transaction; later answers and leases to
//! them are refused; a result that came first keeps its outcome and loses its token; a cancel computed before that
//! result is stale. Each test runs against both stores, and next to each store the reference stepper takes the same
//! steps: after every write the store holds the state the stepper reached (marking, instance data, version, entries
//! and completion), so both produce the same sequence of states. Every instance passes `driver::check` at the end,
//! which replays the journal, the resets included (FIRE-004).

mod common;

use common::Scratch;
use common::scope::{
    self, A_FAILED, A_OK, ACTIVE, B_OK, BUSY_A, BUSY_B, CANCEL, END, ENTER, EXIT, FAILURE_A, LEAVE,
    READY_B, RESULT_A, SCOPE, START_B, TIMER,
};
use getriebe_core::net::Token;
use getriebe_store::driver::{self, Description};
use getriebe_store::exec::{self, Inbox, Refusal, Reply, State, Step};
use getriebe_store::{
    Answer, Commit, Data, EntryKind, EntryState, Instance, InstanceId, ModelStore, OutboxEntry,
    OutboxId, Outcome, Profile, Record, SqliteStore, Store, StoreError, Value,
};

/// The start time of the instances.
const T0: u64 = 1_000;

/// Runs `test` on the model store and on a SQLite store, then checks every instance of both and compares them.
fn both(name: &str, test: impl Fn(&mut Twin)) {
    let mut model = ModelStore::new();
    test(&mut Twin::new(&mut model));
    let scratch = Scratch::new(name);
    let mut sqlite = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
    test(&mut Twin::new(&mut sqlite));
    for id in model.instances().unwrap() {
        driver::check(&mut model, id).unwrap();
        driver::check(&mut sqlite, id).unwrap();
        assert_eq!(sqlite.load(id).unwrap(), model.load(id).unwrap());
        assert_eq!(sqlite.journal(id).unwrap(), model.journal(id).unwrap());
        assert_eq!(sqlite.outbox(id).unwrap(), model.outbox(id).unwrap());
    }
}

/// An instance of the scope in a store, and the state the reference stepper reaches with the same steps.
struct Twin<'a> {
    store: &'a mut dyn Store,
    id: InstanceId,
    net: getriebe_core::net::Net,
    description: Description,
    inbox: Inbox,
    state: State,
}

impl<'a> Twin<'a> {
    /// Deploys the scope and creates an instance at `T0`, in the store and in the stepper (EXEC-008).
    fn new(store: &'a mut dyn Store) -> Twin<'a> {
        let process = scope::deploy(store);
        let id = store.create(process, T0, &Data::new()).unwrap();
        let (net, description) = (scope::net(), scope::description());
        let inbox = Inbox::new();
        let state = State::create(
            &net,
            &description,
            &inbox,
            id,
            &scope::counts(),
            T0,
            &Data::new(),
        )
        .unwrap();
        let mut twin = Twin {
            store,
            id,
            net,
            description,
            inbox,
            state,
        };
        twin.same();
        twin
    }

    /// Fires `t` with its lowest binding in the store and in the stepper (EXEC-004); both must agree on what the
    /// firing created, closed and removed.
    fn fire(&mut self, t: usize) -> Commit {
        let instance = self.store.load(self.id).unwrap();
        let args = scope::args(&instance, t).unwrap_or_else(|| panic!("{t} is not enabled"));
        let commit = self.store.fire(self.id, &args).unwrap();
        let step = Step::Fire {
            transition: t,
            binding: args.binding,
        };
        let exec::Change::Fired(fired) = self
            .state
            .apply(&self.net, &self.description, &self.inbox, &step)
            .unwrap()
        else {
            unreachable!()
        };
        assert_eq!(fired.firing, commit.firing);
        assert_eq!(
            fired.entries,
            commit.entries.iter().map(|e| e.id).collect::<Vec<_>>()
        );
        assert_eq!(fired.withdrawn, commit.withdrawn);
        assert_eq!(fired.completed, commit.completed);
        self.same();
        commit
    }

    /// Writes the lease of attempt `attempt + 1` of `entry`; the stepper knows no leases (STORE-009).
    fn lease(&mut self, entry: OutboxId, attempt: u32) -> Result<(), StoreError> {
        let r = self.store.lease(entry, attempt, T0).map(|_| ());
        self.same();
        r
    }

    /// Answers `entry` in the store and in the stepper (EXEC-005). An answer the store refuses because the entry is
    /// closed the stepper refuses too; either way both change nothing.
    fn answer(&mut self, entry: OutboxId, answer: Answer) -> Result<Token, StoreError> {
        let reply = match &answer {
            Answer::Result { time, values, .. } => Reply::Result {
                time: *time,
                values: values.clone(),
            },
            Answer::Failure { time, .. } => Reply::Failure { time: *time },
            Answer::Timer => Reply::Timer,
        };
        let r = self.store.answer(entry, answer).map(|a| a.token);
        let stepped = self
            .state
            .answer(&self.net, &self.description, entry, &reply);
        match (&r, &stepped) {
            (Ok(token), Ok(answered)) => assert_eq!(*token, answered.token),
            (Err(StoreError::EntryClosed(e)), Err(Refusal::EntryClosed(f))) => assert_eq!(e, f),
            other => panic!("the store and the stepper disagree: {other:?}"),
        }
        self.same();
        r
    }

    /// Asserts that the store holds the state of the stepper.
    fn same(&mut self) {
        let instance = self.store.load(self.id).unwrap();
        assert_eq!(instance.marking.token_slice(), &self.state.tokens[..]);
        assert_eq!(instance.data, self.state.data);
        assert_eq!(instance.version, self.state.position);
        assert_eq!(instance.completed, self.state.complete);
        let outbox = self.store.outbox(self.id).unwrap();
        let stored: Vec<(OutboxId, EntryState)> = outbox.iter().map(|e| (e.id, e.state)).collect();
        let stepped: Vec<(OutboxId, EntryState)> = self
            .state
            .entries
            .iter()
            .map(|(id, e)| (*id, e.state))
            .collect();
        assert_eq!(stored, stepped);
    }

    /// The tokens of the instance in place `p`.
    fn tokens_in(&mut self, p: usize) -> Vec<Token> {
        let m = self.store.load(self.id).unwrap().marking;
        m.token_slice()
            .iter()
            .filter(|k| k.place == p)
            .cloned()
            .collect()
    }

    /// The state of outbox entry `entry`.
    fn state_of(&mut self, entry: OutboxId) -> EntryState {
        self.entry(entry).state
    }

    fn entry(&mut self, entry: OutboxId) -> OutboxEntry {
        let outbox = self.store.outbox(entry.instance).unwrap();
        outbox.into_iter().find(|e| e.id == entry).unwrap()
    }

    /// What a write may not change: the instance, its journal and its outbox.
    fn snapshot(&mut self) -> (Instance, Vec<Record>, Vec<OutboxEntry>) {
        (
            self.store.load(self.id).unwrap(),
            self.store.journal(self.id).unwrap(),
            self.store.outbox(self.id).unwrap(),
        )
    }
}

/// The entry of the effect of task B, which `start_b` creates as the second firing.
fn effect_b(id: InstanceId) -> OutboxId {
    OutboxId {
        instance: id,
        position: 2,
        index: 0,
    }
}

// NET-010, FIRE-002, FIRE-012, EXEC-004, STORE-009, STORE-010, CONC-011: with both effects under lease, A at its last
// attempt, the cancel of the scope removes the busy tokens of both tasks (ordinary places) in its firing and closes
// both effect entries with the outcome `withdrawn`, in id order, in its transaction; the timer it consumed stays
// `fired`. The instance data stay as they were before the cancel. Afterwards the scope is empty, no entry of the
// instance is open, and every late answer is refused as closed and changes nothing: the result and the failure of the
// last attempt of A, the result of its earlier attempt (closed comes before stale), a lease and a result of B, the
// timer again. The instance completes after `end`.
#[test]
fn a_cancel_resets_the_scope_and_closes_the_running_effects() {
    both(
        "a_cancel_resets_the_scope_and_closes_the_running_effects",
        |twin| {
            let id = twin.id;
            let (timer, a) = scope::entered(id);
            let b = effect_b(id);
            twin.fire(ENTER);
            twin.fire(START_B);
            twin.lease(a, 0).unwrap();
            twin.lease(a, 1).unwrap();
            twin.lease(b, 0).unwrap();
            twin.answer(timer, Answer::Timer).unwrap();
            let busy: Vec<Token> = [twin.tokens_in(BUSY_A), twin.tokens_in(BUSY_B)].concat();
            let data = twin.store.load(id).unwrap().data;
            let commit = twin.fire(CANCEL);
            assert_eq!(commit.withdrawn, vec![a, b]);
            assert_eq!(commit.firing.withdrawn, busy);
            assert!(!commit.completed);
            for p in SCOPE.into_iter().chain([ACTIVE, TIMER]) {
                assert!(twin.tokens_in(p).is_empty(), "place {p}");
            }
            assert_eq!(twin.tokens_in(EXIT).len(), 1);
            for e in [a, b] {
                assert_eq!(twin.state_of(e), EntryState::Closed(Outcome::Withdrawn));
            }
            assert_eq!(twin.state_of(timer), EntryState::Closed(Outcome::Fired));
            // The entry of A keeps the last attempt and its lease, as they were written.
            match twin.entry(a).kind {
                EntryKind::Effect(e) => {
                    assert_eq!(e.attempt, scope::ATTEMPTS);
                    assert!(e.expiry.is_some());
                }
                other => panic!("{other:?}"),
            }
            let instance = twin.store.load(id).unwrap();
            assert_eq!(
                instance.data.get("note"),
                Some(&Value::Text("entered".into()))
            );
            assert_eq!(instance.data, data);
            let open = twin.store.open_entries().unwrap();
            assert!(open.iter().all(|e| e.id.instance != id), "{open:?}");

            let before = twin.snapshot();
            let closed = |r: Result<Token, StoreError>, e: OutboxId| {
                assert!(
                    matches!(r, Err(StoreError::EntryClosed(x)) if x == e),
                    "{r:?}"
                );
            };
            let r = twin.answer(a, scope::result(a, 2, T0 + 5));
            closed(r, a);
            let r = twin.answer(
                a,
                Answer::Failure {
                    attempt: 2,
                    time: T0 + 5,
                },
            );
            closed(r, a);
            let r = twin.answer(a, scope::result(a, 1, T0 + 5));
            closed(r, a);
            assert!(matches!(twin.lease(b, 1), Err(StoreError::EntryClosed(x)) if x == b));
            let r = twin.answer(b, scope::result(b, 1, T0 + 5));
            closed(r, b);
            let r = twin.answer(timer, Answer::Timer);
            closed(r, timer);
            assert_eq!(twin.snapshot(), before);

            assert!(twin.fire(END).completed);
        },
    );
}

// CONC-011, FIRE-012, NET-010, FIRE-011, STORE-010, EXEC-004: the result of A wins the race against the cancel: it is
// accepted first, writes its value and closes its entry as `result`. The cancel that follows (while `a_ok` would be
// enabled too) removes the result token with the busy tokens and closes only the entry of B; the entry of A keeps its
// outcome, the value of the result stays in the data, and no token names an entry any more.
#[test]
fn a_result_before_the_cancel_keeps_its_outcome_and_loses_its_token() {
    both(
        "a_result_before_the_cancel_keeps_its_outcome_and_loses_its_token",
        |twin| {
            let id = twin.id;
            let (timer, a) = scope::entered(id);
            let b = effect_b(id);
            twin.fire(ENTER);
            twin.fire(START_B);
            twin.lease(a, 0).unwrap();
            twin.lease(b, 0).unwrap();
            let result = twin.answer(a, scope::result(a, 1, T0 + 3)).unwrap();
            twin.answer(timer, Answer::Timer).unwrap();
            let instance = twin.store.load(id).unwrap();
            assert!(instance.marking.is_enabled(&scope::net(), A_OK));
            let removed: Vec<Token> =
                [twin.tokens_in(BUSY_A), twin.tokens_in(BUSY_B), vec![result]].concat();
            let commit = twin.fire(CANCEL);
            assert_eq!(commit.withdrawn, vec![b]);
            let mut withdrawn = commit.firing.withdrawn.clone();
            withdrawn.sort_by_key(|k| k.id);
            let mut removed = removed;
            removed.sort_by_key(|k| k.id);
            assert_eq!(withdrawn, removed);
            assert!(twin.tokens_in(RESULT_A).is_empty());
            assert_eq!(twin.state_of(a), EntryState::Closed(Outcome::Result));
            assert_eq!(twin.state_of(b), EntryState::Closed(Outcome::Withdrawn));
            let instance = twin.store.load(id).unwrap();
            assert_eq!(
                instance.data.get("reply"),
                Some(&Value::Text(format!("reply {id}")))
            );
            assert!(instance.answers.is_empty(), "{:?}", instance.answers);
            assert!(twin.fire(END).completed);
        },
    );
}

// STORE-003, CONC-011, FIRE-012, STORE-010: a cancel computed on the version before the result of A commits is
// refused as stale and changes nothing; computed again, it removes the result token with the scope and closes nothing
// (A has its result, B never started), and it removes the ready token of B, so B never starts.
#[test]
fn a_cancel_computed_before_a_result_is_stale_and_the_next_takes_the_result_token() {
    both(
        "a_cancel_computed_before_a_result_is_stale_and_the_next_takes_the_result_token",
        |twin| {
            let id = twin.id;
            let (timer, a) = scope::entered(id);
            twin.fire(ENTER);
            twin.lease(a, 0).unwrap();
            twin.answer(timer, Answer::Timer).unwrap();
            let early = scope::args(&twin.store.load(id).unwrap(), CANCEL).unwrap();
            twin.answer(a, scope::result(a, 1, T0 + 3)).unwrap();
            let before = twin.snapshot();
            assert!(matches!(
                twin.store.fire(id, &early),
                Err(StoreError::Stale { .. })
            ));
            assert_eq!(twin.snapshot(), before);
            twin.same();
            let ready = twin.tokens_in(READY_B);
            let commit = twin.fire(CANCEL);
            assert!(commit.withdrawn.is_empty());
            assert_eq!(commit.firing.withdrawn.len(), 3);
            assert!(commit.firing.withdrawn.contains(&ready[0]));
            assert!(twin.tokens_in(RESULT_A).is_empty());
            assert_eq!(twin.state_of(a), EntryState::Closed(Outcome::Result));
            let instance = twin.store.load(id).unwrap();
            assert!(!instance.marking.is_enabled(&scope::net(), START_B));
            assert_eq!(twin.store.outbox(id).unwrap().len(), 2);
            assert!(twin.fire(END).completed);
        },
    );
}

// FIRE-012, NET-010, STORE-009, STORE-010, EXEC-004: a cancel before task B has started removes its ready token and
// closes the entry of A, which has no attempt yet; its first lease and a result without a lease are refused as closed
// (closed comes before the missing attempt), and the instance completes.
#[test]
fn a_cancel_before_the_second_task_removes_its_ready_token() {
    both(
        "a_cancel_before_the_second_task_removes_its_ready_token",
        |twin| {
            let id = twin.id;
            let (timer, a) = scope::entered(id);
            twin.fire(ENTER);
            twin.answer(timer, Answer::Timer).unwrap();
            let removed: Vec<Token> = [twin.tokens_in(READY_B), twin.tokens_in(BUSY_A)].concat();
            let mut removed = removed;
            removed.sort_by_key(|k| k.id);
            let commit = twin.fire(CANCEL);
            assert_eq!(commit.withdrawn, vec![a]);
            assert_eq!(commit.firing.withdrawn, removed);
            assert!(matches!(twin.lease(a, 0), Err(StoreError::EntryClosed(x)) if x == a));
            let r = twin.answer(a, scope::result(a, 1, T0 + 5));
            assert!(
                matches!(r, Err(StoreError::EntryClosed(x)) if x == a),
                "{r:?}"
            );
            assert!(twin.fire(END).completed);
        },
    );
}

// CONC-011, FIRE-012, NET-010, FIRE-007, STORE-010: the failure of A after its last attempt wins the race against the
// cancel: its entry is closed `failed`, and the cancel that follows (while `a_failed` would be enabled too) removes the
// failure token with the scope and closes only the entry of B.
#[test]
fn a_failure_before_the_cancel_keeps_its_outcome_and_loses_its_token() {
    both(
        "a_failure_before_the_cancel_keeps_its_outcome_and_loses_its_token",
        |twin| {
            let id = twin.id;
            let (timer, a) = scope::entered(id);
            let b = effect_b(id);
            twin.fire(ENTER);
            twin.fire(START_B);
            twin.lease(a, 0).unwrap();
            twin.lease(a, 1).unwrap();
            let failure = twin
                .answer(
                    a,
                    Answer::Failure {
                        attempt: scope::ATTEMPTS,
                        time: T0 + 4,
                    },
                )
                .unwrap();
            twin.answer(timer, Answer::Timer).unwrap();
            let instance = twin.store.load(id).unwrap();
            assert!(instance.marking.is_enabled(&scope::net(), A_FAILED));
            let commit = twin.fire(CANCEL);
            assert_eq!(commit.withdrawn, vec![b]);
            assert!(commit.firing.withdrawn.contains(&failure));
            assert!(twin.tokens_in(FAILURE_A).is_empty());
            assert_eq!(twin.state_of(a), EntryState::Closed(Outcome::Failed));
            assert_eq!(twin.state_of(b), EntryState::Closed(Outcome::Withdrawn));
            assert!(twin.fire(END).completed);
        },
    );
}

// FIRE-012, NET-010, STORE-010, FIRE-008: the normal end of the scope, after both tasks, withdraws only the boundary
// timer; its late token is refused, the outcomes of both effects stay `result`, and the instance completes.
#[test]
fn the_end_of_the_scope_withdraws_only_its_timer() {
    both("the_end_of_the_scope_withdraws_only_its_timer", |twin| {
        let id = twin.id;
        let (timer, a) = scope::entered(id);
        let b = effect_b(id);
        twin.fire(ENTER);
        twin.fire(START_B);
        for e in [a, b] {
            twin.lease(e, 0).unwrap();
            twin.answer(e, scope::result(e, 1, T0 + 2)).unwrap();
        }
        twin.fire(A_OK);
        twin.fire(B_OK);
        let commit = twin.fire(LEAVE);
        assert_eq!(commit.withdrawn, vec![timer]);
        assert!(commit.firing.withdrawn.is_empty());
        let r = twin.answer(timer, Answer::Timer);
        assert!(matches!(r, Err(StoreError::EntryClosed(x)) if x == timer));
        for e in [a, b] {
            assert_eq!(twin.state_of(e), EntryState::Closed(Outcome::Result));
        }
        let instance = twin.store.load(id).unwrap();
        assert_eq!(
            instance.data.get("outcome"),
            Some(&Value::Text("left".into()))
        );
        assert!(twin.fire(END).completed);
    });
}
