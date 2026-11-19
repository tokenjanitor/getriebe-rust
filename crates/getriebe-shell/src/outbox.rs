//! The outbox as the shell sees it: the open outbox entries, handed by kind to the part that carries them out, the
//! effect worker ([`crate::effects`]) or the timer service ([`crate::timers`]).
//!
//! Entries reach it in two ways: from the outbox scan at start, which finds every open entry (FIRE-006, CONC-009),
//! and from the commits of firings, which create them. Both go through [`Outbox::admit`], so the effect worker and
//! the timer service see one stream of open entries and need not know where an entry came from. An entry may arrive
//! twice; the parts keep it once. Closed entries are not handed on, and an entry that a token or a withdraw closes
//! leaves its part (`Outbox::close`).

use crate::effects::{self, Effects};
use crate::timers::{self, Timer, Timers};
use getriebe_store::{EntryKind, EntryState, OutboxEntry, OutboxId};

/// A command of the effect worker or the timer service.
#[derive(Debug)]
pub enum Command {
    Effects(effects::Command),
    Timers(timers::Command),
}

/// The parts of the shell that carry out outbox entries.
#[derive(Debug, Default)]
pub struct Outbox {
    pub effects: Effects,
    pub timers: Timers,
}

impl Outbox {
    /// Hands every open entry of `entries` to the part for its kind.
    pub fn admit(&mut self, entries: impl IntoIterator<Item = OutboxEntry>) -> Vec<Command> {
        let mut commands = Vec::new();
        for entry in entries {
            if entry.state != EntryState::Open {
                continue;
            }
            match entry.kind {
                EntryKind::Effect(effect) => commands.extend(
                    self.effects
                        .admit(entry.id, effect)
                        .into_iter()
                        .map(Command::Effects),
                ),
                EntryKind::Timer { place, deadline } => commands.extend(
                    self.timers
                        .admit(entry.id, Timer { place, deadline })
                        .into_iter()
                        .map(Command::Timers),
                ),
            }
        }
        commands
    }

    /// Drops entry `id`, which a token or a withdraw has closed, from the part that holds it.
    pub fn close(&mut self, id: OutboxId) {
        self.effects.close(id);
        self.timers.close(id);
    }

    /// Whether neither part waits for anything that the driver must deliver.
    pub fn is_quiet(&self) -> bool {
        self.effects.is_quiet() && self.timers.is_quiet()
    }
}
