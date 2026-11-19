//! Messages from outside (STORE-012, EXEC-006, DATA-007) and firings that withdraw requests (NET-010, FIRE-002,
//! FIRE-012) on the event-based gateway of `common::gateway`: what is accepted, what is refused and why, what a
//! withdraw closes, and how completion treats a message left in its place (FIRE-008, EXEC-007). Each test runs against
//! both stores; every instance passes `driver::check` at the end.

mod common;

use common::Scratch;
use common::gateway::{self, END, FAILURE, GATE, LATE, OPEN, PAID, PAY, REPLIED, TIMER};
use getriebe_store::driver;
use getriebe_store::{
    Answer, Data, DataError, EntryState, FireArgs, InstanceId, Message, ModelStore, OutboxId,
    Outcome, Profile, Record, SqliteStore, Store, StoreError, Value,
};

/// The start time of the instances.
const T0: u64 = 1_000;

/// Runs `test` on the model store and on a SQLite store, then checks every instance of both.
fn both(name: &str, test: impl Fn(&mut dyn Store)) {
    let mut model = ModelStore::new();
    test(&mut model);
    let scratch = Scratch::new(name);
    let mut sqlite = SqliteStore::open(&scratch.db(), Profile::Dev).unwrap();
    test(&mut sqlite);
    for id in model.instances().unwrap() {
        driver::check(&mut model, id).unwrap();
        driver::check(&mut sqlite, id).unwrap();
        assert_eq!(sqlite.load(id).unwrap(), model.load(id).unwrap());
        assert_eq!(sqlite.journal(id).unwrap(), model.journal(id).unwrap());
        assert_eq!(sqlite.outbox(id).unwrap(), model.outbox(id).unwrap());
    }
}

/// A new instance of the gateway.
fn instance(store: &mut dyn Store) -> InstanceId {
    let process = gateway::deploy(store);
    store.create(process, T0, &Data::new()).unwrap()
}

/// Fires `t` with its lowest binding at the current version, with the effect specs of the description.
fn fire(
    store: &mut dyn Store,
    id: InstanceId,
    t: usize,
) -> Result<getriebe_store::Commit, StoreError> {
    let instance = store.load(id)?;
    let net = gateway::net();
    let binding = instance
        .marking
        .lowest_binding(&net, t)
        .ok_or(StoreError::NotEnabled)?;
    store.fire(
        id,
        &FireArgs {
            version: instance.version,
            transition: t,
            binding,
            effects: gateway::description().effects(t).to_vec(),
            writes: Default::default(),
        },
    )
}

/// The timer and the effect entry that `open` creates at version 1.
fn requested(id: InstanceId) -> (OutboxId, OutboxId) {
    let entry = |index| OutboxId {
        instance: id,
        position: 1,
        index,
    };
    (entry(0), entry(1))
}

/// The tokens of instance `id` in place `p`.
fn tokens_in(store: &mut dyn Store, id: InstanceId, p: usize) -> usize {
    let m = store.load(id).unwrap().marking;
    m.token_slice().iter().filter(|k| k.place == p).count()
}

/// The state of outbox entry `entry`.
fn state_of(store: &mut dyn Store, entry: OutboxId) -> EntryState {
    let outbox = store.outbox(entry.instance).unwrap();
    outbox.iter().find(|e| e.id == entry).unwrap().state
}

// STORE-012, EXEC-006, DATA-007, DATA-004, TIME-003: a message is accepted into the message place of its name with
// the time it carries and its values, journaled with its name and id, and the version grows; it is refused, changing
// nothing, for an unknown instance, an id accepted before (whatever its name and its time, before anything else), a
// time above the range of the store, an unknown name, a place that holds a message (at most one waits), and values its
// name does not write or of the wrong type. After the waiting message has been consumed, the next one of the name is
// accepted.
#[test]
fn a_message_is_accepted_once_and_waits_alone() {
    both("a_message_is_accepted_once_and_waits_alone", |store| {
        let id = instance(store);
        let accepted = store.message(id, &gateway::paid("m1", T0 + 5, 7)).unwrap();
        assert_eq!(accepted.version, 1);
        assert_eq!((accepted.token.place, accepted.token.time), (PAID, T0 + 5));
        let loaded = store.load(id).unwrap();
        assert_eq!(loaded.data.get("amount"), Some(&Value::Int(7)));
        assert_eq!(loaded.messages, vec![(accepted.token.id, "m1".to_string())]);
        assert!(loaded.answers.is_empty());
        assert_eq!(
            store.journal(id).unwrap(),
            vec![Record::Message {
                place: PAID,
                time: T0 + 5,
                name: gateway::NAME.to_string(),
                message: "m1".to_string(),
                values: common::data(&[("amount", Value::Int(7))]),
            }]
        );

        let before = (store.load(id).unwrap(), store.journal(id).unwrap());
        let refusals: Vec<(Message, &str)> = vec![
            (gateway::paid("m1", u64::MAX, 1), "Duplicate"),
            (gateway::paid("m2", u64::MAX, 1), "OutOfRange"),
            (gateway::paid("m1", T0 + 6, 8), "Duplicate"),
            (
                Message {
                    name: "other".to_string(),
                    ..gateway::paid("m1", T0 + 6, 8)
                },
                "Duplicate",
            ),
            (
                Message {
                    name: "other".to_string(),
                    ..gateway::paid("m2", T0 + 6, 8)
                },
                "NoMessagePlace",
            ),
            (gateway::paid("m2", T0 + 6, 8), "MessageWaiting"),
        ];
        for (message, why) in refusals {
            let refused = common::kind(&store.message(id, &message).unwrap_err());
            assert_eq!(
                refused.split(['(', ' ']).next(),
                Some(why),
                "{message:?}: {refused}"
            );
        }
        assert!(matches!(
            store.message(id + 1, &gateway::paid("m2", T0, 1)),
            Err(StoreError::NoInstance(_))
        ));
        assert_eq!(
            (store.load(id).unwrap(), store.journal(id).unwrap()),
            before
        );

        // The waiting message is consumed by `pay`; then the place is free again, and the values are checked.
        fire(store, id, OPEN).unwrap();
        fire(store, id, PAY).unwrap();
        assert_eq!(tokens_in(store, id, PAID), 0);
        let note = Message {
            values: common::data(&[("note", Value::Text("n".to_string()))]),
            ..gateway::paid("m2", T0 + 7, 0)
        };
        assert!(matches!(
            store.message(id, &note),
            Err(StoreError::Data(DataError::NotMessage(n))) if n == "note"
        ));
        let wrong = Message {
            values: common::data(&[("amount", Value::Bool(true))]),
            ..gateway::paid("m2", T0 + 7, 0)
        };
        assert!(matches!(
            store.message(id, &wrong),
            Err(StoreError::Data(DataError::WrongType(_)))
        ));
        let again = store.message(id, &gateway::paid("m2", T0 + 7, 9)).unwrap();
        assert_eq!(again.token.place, PAID);
        // A message never completes an instance (FIRE-008): the done token is still there.
        assert!(!store.load(id).unwrap().completed);
    });
}

// FIRE-002, FIRE-012, NET-010, EXEC-004, STORE-010, STORE-009: `pay` consumes the message and resets the timer, result
// and failure places in its transaction: it closes the open timer and the open effect entry with the outcome
// `withdrawn`, also with a lease committed before, and reports them in the commit. A later timer token, result or lease
// for them is refused, changing nothing. The instance completes after `end`.
#[test]
fn a_withdrawing_firing_closes_the_open_entries_in_its_transaction() {
    both(
        "a_withdrawing_firing_closes_the_open_entries_in_its_transaction",
        |store| {
            let id = instance(store);
            let (timer, effect) = requested(id);
            fire(store, id, OPEN).unwrap();
            store.lease(effect, 0, T0).unwrap();
            store.message(id, &gateway::paid("m1", T0 + 1, 3)).unwrap();
            let commit = fire(store, id, PAY).unwrap();
            assert_eq!(commit.withdrawn, vec![timer, effect]);
            assert!(
                commit.firing.withdrawn.is_empty(),
                "no token was there to remove"
            );
            assert!(!commit.completed);
            for e in [timer, effect] {
                assert_eq!(state_of(store, e), EntryState::Closed(Outcome::Withdrawn));
            }
            let open = store.open_entries().unwrap();
            assert!(open.iter().all(|e| e.id.instance != id), "{open:?}");

            let before = (store.load(id).unwrap(), store.outbox(id).unwrap());
            assert!(matches!(
                store.answer(timer, Answer::Timer),
                Err(StoreError::EntryClosed(e)) if e == timer
            ));
            let result = Answer::Result {
                attempt: 1,
                time: T0 + 2,
                values: Data::new(),
            };
            assert!(matches!(
                store.answer(effect, result),
                Err(StoreError::EntryClosed(_))
            ));
            assert!(matches!(
                store.lease(effect, 1, T0 + 2),
                Err(StoreError::EntryClosed(_))
            ));
            assert_eq!((store.load(id).unwrap(), store.outbox(id).unwrap()), before);

            let commit = fire(store, id, END).unwrap();
            assert!(commit.completed);
        },
    );
}

// NET-010, FIRE-012, FIRE-002, FIRE-007: with the timer token and the result both in, a firing of `replied` removes the
// timer token, keeps the timer entry as `fired` and withdraws nothing, since nothing is open any more. The removed
// token is gone from the marking and from the answered tokens.
#[test]
fn a_withdraw_removes_tokens_that_answered_before() {
    both("a_withdraw_removes_tokens_that_answered_before", |store| {
        let id = instance(store);
        let (timer, effect) = requested(id);
        fire(store, id, OPEN).unwrap();
        let timer_token = store.answer(timer, Answer::Timer).unwrap().token;
        store.lease(effect, 0, T0).unwrap();
        store
            .answer(
                effect,
                Answer::Result {
                    attempt: 1,
                    time: T0 + 3,
                    values: Data::new(),
                },
            )
            .unwrap();
        assert_eq!(store.load(id).unwrap().answers.len(), 2);
        let commit = fire(store, id, REPLIED).unwrap();
        assert!(commit.withdrawn.is_empty());
        assert_eq!(commit.firing.withdrawn, vec![timer_token]);
        assert_eq!(tokens_in(store, id, TIMER), 0);
        assert!(store.load(id).unwrap().answers.is_empty());
        assert_eq!(state_of(store, timer), EntryState::Closed(Outcome::Fired));
        assert!(fire(store, id, END).unwrap().completed);
    });
}

// FIRE-008, EXEC-007, STORE-011, STORE-012: after `late`, which resets the result and failure places but not the
// message place, a message is still accepted and waits; the firing of `end` completes the instance with the message
// left in its place, kept in the marking and the journal. A complete instance refuses every new message; the id of the
// one it accepted is answered as accepted before (STORE-012).
#[test]
fn completion_leaves_an_unconsumed_message_and_refuses_later_ones() {
    both(
        "completion_leaves_an_unconsumed_message_and_refuses_later_ones",
        |store| {
            let id = instance(store);
            let (timer, effect) = requested(id);
            fire(store, id, OPEN).unwrap();
            store.answer(timer, Answer::Timer).unwrap();
            let commit = fire(store, id, LATE).unwrap();
            assert_eq!(commit.withdrawn, vec![effect]);
            store
                .message(id, &gateway::paid("late", T0 + 60, 1))
                .unwrap();
            let commit = fire(store, id, END).unwrap();
            assert!(commit.completed);
            let loaded = store.load(id).unwrap();
            assert!(loaded.completed);
            assert_eq!(loaded.messages.len(), 1);
            assert_eq!(tokens_in(store, id, PAID), 1);
            assert_eq!(
                tokens_in(store, id, GATE) + tokens_in(store, id, FAILURE),
                0
            );
            assert_eq!(store.journal(id).unwrap().last(), Some(&Record::Complete));
            assert!(matches!(
                store.message(id, &gateway::paid("next", T0 + 70, 2)),
                Err(StoreError::Completed(i)) if i == id
            ));
            // Complete comes before the check of the name.
            let unknown = Message {
                name: "other".to_string(),
                ..gateway::paid("next", T0 + 70, 2)
            };
            assert!(matches!(
                store.message(id, &unknown),
                Err(StoreError::Completed(_))
            ));
            // The id of the message it accepted is answered as accepted before, also now.
            assert!(matches!(
                store.message(id, &gateway::paid("late", T0 + 70, 2)),
                Err(StoreError::Duplicate(m)) if m == "late"
            ));
        },
    );
}

// FIRE-008, EXEC-008: an instance whose initial marking has only a token in a message place starts complete.
#[test]
fn a_message_token_alone_does_not_keep_an_instance_open() {
    both(
        "a_message_token_alone_does_not_keep_an_instance_open",
        |store| {
            let bundle = getriebe_store::Bundle::of(vec![gateway::process(&[0, 0, 0, 1, 0, 0, 0])]);
            let process = store.deploy(&bundle).unwrap().processes[0].id;
            let id = store.create(process, T0, &Data::new()).unwrap();
            let loaded = store.load(id).unwrap();
            assert!(loaded.completed);
            assert_eq!(loaded.version, 1);
            // The token of the initial marking was written by no message.
            assert!(loaded.messages.is_empty());
            assert!(store.outbox(id).unwrap().is_empty());
        },
    );
}
