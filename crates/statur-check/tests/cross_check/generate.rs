//! Small random nets with a fixed seed: a seeded generator (SplitMix64) and two families of nets.
//!
//! - [`random`]: places and transitions with arcs at random, some transitions with an effect or a timer, message
//!   places and resets. Most of these nets are wrong in some way, many unsafe; some have a state space larger than
//!   the budget (a loop that opens requests without end).
//! - [`structured`]: a process built from blocks (task, task with an effect and maybe a catcher, sequence, and-split
//!   with join, xor-split with merge, loop, event-based gateway between a message and a timer with a withdraw), with a
//!   chance of the known flaws: the wrong join, a loop without exit, a transition that waits for a place no one marks.
//!   Most of these nets are sound.

use super::net::{Net, PlaceKind, Request};

/// A small seeded generator (SplitMix64).
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed)
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// An index in `0..n`; `n` must be positive.
    pub fn index(&mut self, n: usize) -> usize {
        (self.next_u64() % n as u64) as usize
    }

    /// A number in `lo..=hi`.
    pub fn range(&mut self, lo: usize, hi: usize) -> usize {
        lo + self.index(hi - lo + 1)
    }

    /// True with probability `percent` / 100.
    pub fn chance(&mut self, percent: u64) -> bool {
        self.next_u64() % 100 < percent
    }
}

/// A net with arcs at random.
pub fn random(rng: &mut Rng) -> Net {
    let mut net = Net::default();
    let plain = rng.range(2, 6);
    for p in 0..plain {
        let capacity = if rng.chance(10) { 2 } else { 1 };
        let initial = match p {
            0 if rng.chance(3) => 2,
            0 => 1,
            _ if rng.chance(8) => 1,
            _ => 0,
        };
        net.place(PlaceKind::Plain { capacity }, initial);
    }
    for m in 0..rng.range(0, 2) {
        if rng.chance(50) {
            net.place(PlaceKind::Message(format!("m{m}")), 0);
        }
    }
    let count = rng.range(1, 6);
    for _ in 0..count {
        let places = net.places.len();
        let inputs = match rng.index(100) {
            0..=2 => 0,
            3..=72 => 1,
            _ => 2,
        };
        let pre: Vec<usize> = (0..inputs).map(|_| rng.index(places)).collect();
        let outputs = match rng.index(100) {
            0..=19 => 0,
            20..=74 => 1,
            _ => 2,
        };
        let post: Vec<usize> = (0..outputs).map(|_| rng.index(plain)).collect();
        let t = net.transition(pre, post);
        if rng.chance(20) {
            let result = net.place(PlaceKind::Answer, 0);
            let failure = net.place(PlaceKind::Answer, 0);
            net.transitions[t]
                .requests
                .push(Request::Effect { result, failure });
        } else if rng.chance(12) {
            let place = net.place(PlaceKind::Answer, 0);
            net.transitions[t].requests.push(Request::Timer { place });
        }
    }
    // Most inbox places get a transition that takes their tokens.
    for p in 0..net.places.len() {
        if matches!(net.places[p].kind, PlaceKind::Plain { .. })
            || net.consumed(p)
            || !rng.chance(80)
        {
            continue;
        }
        if rng.chance(50) {
            let t = rng.index(net.transitions.len());
            net.transitions[t].pre.push(p);
        } else {
            let post = if rng.chance(70) {
                vec![rng.index(plain)]
            } else {
                Vec::new()
            };
            net.transition(vec![p], post);
        }
    }
    // Resets: of places with no arc from the transition and that no request of it answers into (NET-010).
    for t in 0..net.transitions.len() {
        if !rng.chance(15) {
            continue;
        }
        for _ in 0..rng.range(1, 2) {
            let p = rng.index(net.places.len());
            let tr = &net.transitions[t];
            let answered = tr.requests.iter().any(|r| r.places().contains(&p));
            if !tr.post.contains(&p) && !answered && !tr.reset.contains(&p) {
                net.transitions[t].reset.push(p);
            }
        }
    }
    net
}

/// Whether the flaws are drawn at all, and how often.
struct Flaws {
    percent: u64,
}

/// A process from blocks, with place 0 as its start and a transition that ends it.
pub fn structured(rng: &mut Rng) -> Net {
    let mut net = Net::default();
    let flaws = Flaws {
        percent: if rng.chance(50) { 0 } else { 12 },
    };
    let start = net.plain(1);
    let mut messages = 0;
    let end = block(rng, &mut net, &flaws, start, 3, &mut messages);
    net.transition(vec![end], Vec::new());
    if rng.chance(flaws.percent) {
        // A transition that waits for a place no one marks: dead.
        let nowhere = net.plain(0);
        let t = rng.index(net.transitions.len());
        let post = net.transitions[t].post.clone();
        net.transition(vec![nowhere], post);
    }
    net
}

/// A block from place `from`; returns the place it ends in.
fn block(
    rng: &mut Rng,
    net: &mut Net,
    flaws: &Flaws,
    from: usize,
    depth: usize,
    messages: &mut usize,
) -> usize {
    let choice = if depth == 0 {
        rng.index(2)
    } else {
        rng.index(8)
    };
    match choice {
        // A task.
        0 => {
            let to = net.plain(0);
            net.transition(vec![from], vec![to]);
            to
        }
        // A task with an effect; its result continues, its failure maybe has a catcher.
        1 => {
            let to = net.plain(0);
            let result = net.place(PlaceKind::Answer, 0);
            let failure = net.place(PlaceKind::Answer, 0);
            let wait = net.plain(0);
            let t = net.transition(vec![from], vec![wait]);
            net.transitions[t]
                .requests
                .push(Request::Effect { result, failure });
            net.transition(vec![wait, result], vec![to]);
            if rng.chance(50) {
                net.transition(vec![wait, failure], vec![to]);
            }
            to
        }
        // A sequence.
        2 | 3 => {
            let mid = block(rng, net, flaws, from, depth - 1, messages);
            block(rng, net, flaws, mid, depth - 1, messages)
        }
        // An and-split with its join; the flaw is a merge of the branches.
        4 => {
            let (a, b) = (net.plain(0), net.plain(0));
            net.transition(vec![from], vec![a, b]);
            let a2 = block(rng, net, flaws, a, depth - 1, messages);
            let b2 = block(rng, net, flaws, b, depth - 1, messages);
            let to = net.plain(0);
            if rng.chance(flaws.percent) {
                net.transition(vec![a2], vec![to]);
                net.transition(vec![b2], vec![to]);
            } else {
                net.transition(vec![a2, b2], vec![to]);
            }
            to
        }
        // An xor-split with its merge; the flaw is a join of the branches.
        5 => {
            let (a, b) = (net.plain(0), net.plain(0));
            net.transition(vec![from], vec![a]);
            net.transition(vec![from], vec![b]);
            let a2 = block(rng, net, flaws, a, depth - 1, messages);
            let b2 = block(rng, net, flaws, b, depth - 1, messages);
            let to = net.plain(0);
            if rng.chance(flaws.percent) {
                net.transition(vec![a2, b2], vec![to]);
            } else {
                net.transition(vec![a2], vec![to]);
                net.transition(vec![b2], vec![to]);
            }
            to
        }
        // A loop: the body, then back or out; the flaw is a loop without exit.
        6 => {
            let body = block(rng, net, flaws, from, depth - 1, messages);
            net.transition(vec![body], vec![from]);
            let to = net.plain(0);
            if !rng.chance(flaws.percent) {
                net.transition(vec![body], vec![to]);
            }
            to
        }
        // An event-based gateway between a message and a timer: the first to arrive wins and withdraws the other.
        _ => {
            let name = format!("m{messages}");
            *messages += 1;
            let message = net.place(PlaceKind::Message(name), 0);
            let timer = net.place(PlaceKind::Answer, 0);
            let wait = net.plain(0);
            let g = net.transition(vec![from], vec![wait]);
            net.transitions[g]
                .requests
                .push(Request::Timer { place: timer });
            let (a, b) = (net.plain(0), net.plain(0));
            let on_message = net.transition(vec![wait, message], vec![a]);
            let on_timer = net.transition(vec![wait, timer], vec![b]);
            // The flaw: the message branch does not withdraw the timer.
            if !rng.chance(flaws.percent) {
                net.transitions[on_message].reset.push(timer);
            }
            if rng.chance(50) {
                net.transitions[on_timer].reset.push(message);
            }
            let a2 = block(rng, net, flaws, a, depth - 1, messages);
            let b2 = block(rng, net, flaws, b, depth - 1, messages);
            let to = net.plain(0);
            net.transition(vec![a2], vec![to]);
            net.transition(vec![b2], vec![to]);
            to
        }
    }
}
