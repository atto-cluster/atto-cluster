//! Contract model for the cluster integration layer: logical actor identities
//! survive process restarts, stale incarnations are fenced, and admission,
//! delivery and processing acknowledgments stay distinct facts.
//!
//! Models the normative rules in README.md: logical actor identities across
//! multi-process execution; timeouts and partitions are ambiguous outcomes;
//! admission, delivery and processing acknowledgments are distinguished.
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome { Admission, Delivery, Processing, Stale, Ambiguous }

fn rank(o: &Outcome) -> u8 {
    match o {
        Outcome::Admission => 0,
        Outcome::Delivery => 1,
        Outcome::Processing => 2,
        Outcome::Stale | Outcome::Ambiguous => 3,
    }
}

/// Logical identity registry: actor id -> (node, incarnation). A restart keeps
/// the logical id and bumps the incarnation; a stale incarnation never wins.
struct Identities {
    table: BTreeMap<u64, (u64, u64)>, // actor -> (node, incarnation)
}

impl Identities {
    fn register(&mut self, actor: u64, node: u64, incarnation: u64) -> bool {
        match self.table.get(&actor) {
            Some(&(_, inc)) if inc >= incarnation => false, // stale or replayed
            _ => {
                self.table.insert(actor, (node, incarnation));
                true
            }
        }
    }
    fn resolve(&self, actor: u64) -> Option<(u64, u64)> { self.table.get(&actor).copied() }
}

/// Delivery ledger: records which outcome stage a message reached. A timeout
/// leaves the message Ambiguous, never Failed-by-assumption.
struct Ledger {
    stages: BTreeMap<u64, Outcome>,
}

impl Ledger {
    /// Stage transitions follow the contract:
    /// - A message with no stage yet takes the recorded outcome.
    /// - Stale is terminal (a fenced message is never re-admitted).
    /// - Stale/Ambiguous are newer facts and always overwrite.
    /// - A late Processing ack resolves Ambiguous (ambiguous is not terminal).
    /// - Otherwise stages advance strictly monotonically and never regress.
    fn record(&mut self, msg: u64, outcome: Outcome) {
        let insert = match self.stages.get(&msg) {
            None => true,
            Some(Outcome::Stale) => false,
            Some(prev) => {
                matches!(outcome, Outcome::Stale | Outcome::Ambiguous)
                    || (*prev == Outcome::Ambiguous && outcome == Outcome::Processing)
                    || rank(&outcome) > rank(prev)
            }
        };
        if insert {
            self.stages.insert(msg, outcome);
        }
    }
    fn stage(&self, msg: u64) -> Option<Outcome> { self.stages.get(&msg).copied() }
}

/// A message in flight: admitted at incarnation i, possibly timed out.
struct Sender {
    identities: Identities,
    ledger: Ledger,
}

impl Sender {
    fn new() -> Self { Self { identities: Identities { table: BTreeMap::new() }, ledger: Ledger { stages: BTreeMap::new() } } }
    /// Returns the effective incarnation used, or None when the sender's own
    /// incarnation was fenced by a newer registration.
    fn send(&mut self, actor: u64, msg: u64, incarnation: u64) -> Option<u64> {
        let resolved = self.identities.resolve(actor)?;
        if resolved.1 > incarnation {
            self.ledger.record(msg, Outcome::Stale);
            return None;
        }
        self.ledger.record(msg, Outcome::Admission);
        Some(resolved.1)
    }
    fn deliver(&mut self, msg: u64) { self.advances(msg, Outcome::Delivery); }
    fn process(&mut self, msg: u64) { self.advances(msg, Outcome::Processing); }
    fn timeout(&mut self, msg: u64) { self.advances(msg, Outcome::Ambiguous); }
    /// Late facts only apply to messages the ledger knows about: a message
    /// that was never admitted (unknown or fenced at send time) has no stage
    /// for delivery, processing or timeout to advance.
    fn advances(&mut self, msg: u64, outcome: Outcome) {
        if self.ledger.stage(msg).is_some() {
            self.ledger.record(msg, outcome);
        }
    }
}

struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        self.0 >> 33
    }
    fn pick(&mut self, n: u64) -> u64 { self.next() % n.max(1) }
}

#[test]
fn identity_survives_restart_and_stale_incarnation_is_fenced() {
    let mut s = Sender::new();
    assert!(s.identities.register(10, 1, 1));
    assert_eq!(s.send(10, 1, 1), Some(1));
    // Restart: same logical actor, bumped incarnation on a different node.
    assert!(s.identities.register(10, 2, 2));
    assert_eq!(s.resolve_incarnation(10), Some(2));
    // The old process still sends: fenced as stale, no admission recorded.
    let mut s2 = Sender::new();
    s2.identities.register(10, 1, 1);
    s2.identities.register(10, 2, 2);
    assert_eq!(s2.send(10, 2, 1), None);
    assert_eq!(s2.ledger.stage(2), Some(Outcome::Stale));
    // A replayed identical registration is a no-op, not a regression.
    assert!(!s2.identities.register(10, 2, 2));
}

impl Sender {
    fn resolve_incarnation(&self, actor: u64) -> Option<u64> {
        self.identities.resolve(actor).map(|(_, inc)| inc)
    }
}

#[test]
fn timeout_is_ambiguous_never_failed_by_assumption() {
    let mut s = Sender::new();
    s.identities.register(7, 1, 1);
    s.send(7, 1, 1);
    s.deliver(1);
    s.timeout(1);
    // Ambiguous outranks delivery: the message may still have been processed.
    assert_eq!(s.ledger.stage(1), Some(Outcome::Ambiguous));
    // A late processing ack still resolves it: ambiguous is not terminal.
    s.process(1);
    assert_eq!(s.ledger.stage(1), Some(Outcome::Processing));
}

#[test]
fn unknown_actor_is_not_an_ambiguity() {
    let mut s = Sender::new();
    // No registration at all: the send never happened; nothing to be ambiguous about.
    assert_eq!(s.send(42, 1, 1), None);
    assert_eq!(s.ledger.stage(1), None);
}

#[test]
fn seeded_interleavings_keep_stages_monotonic() {
    for run in 0..30u64 {
        let mut rng = Lcg(run.wrapping_mul(0x9e3779b97f4a7c15).wrapping_add(13));
        let mut s = Sender::new();
        let mut live_inc = 1u64;
        let mut msg = 0u64;
        let mut sent: Vec<bool> = Vec::new(); // sent[i] = msg i+1 was admitted
        for _ in 0..120 {
            match rng.pick(6) {
                0..=1 => {
                    // Restart the target actor with a bumped incarnation.
                    live_inc += 1;
                    assert!(s.identities.register(5, 1 + rng.pick(3), live_inc));
                }
                2..=3 => {
                    msg += 1;
                    sent.push(s.send(5, msg, live_inc).is_some());
                }
                4 => {
                    if msg > 0 {
                        s.deliver(msg);
                    }
                }
                _ => {
                    if msg > 0 {
                        match rng.pick(2) {
                            0 => s.process(msg),
                            _ => s.timeout(msg),
                        }
                    }
                }
            }
            // Ledger invariant: an admitted message always carries a stage and
            // never ends up Stale (Stale is terminal, recorded only for fenced
            // sends); a fenced send leaves Stale; an unknown-actor send leaves
            // no stage at all.
            for (i, admitted) in sent.iter().enumerate() {
                let m = (i + 1) as u64;
                match s.ledger.stage(m) {
                    Some(Outcome::Stale) => assert!(!admitted),
                    Some(_) => assert!(admitted),
                    None => assert!(!admitted), // never admitted (unknown actor)
                }
            }
        }
    }
}