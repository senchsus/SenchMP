//! Crew decisions are session-only. They never impersonate a game script event.
use std::collections::BTreeSet;

#[derive(Default, Debug, PartialEq, Eq, Clone, Copy)]
enum Phase { #[default] Waiting, Playing, Retry }

#[derive(Default)]
pub(super) struct Coordination {
    phase: Phase,
    pub(super) epoch: u64,
    ready: BTreeSet<u8>,
    skip: BTreeSet<u8>,
    all_watching: bool,
    since: Option<u64>,
}

impl Coordination {
    pub(super) fn reset(&mut self) {
        *self = Self { epoch: self.epoch.wrapping_add(1), ..Self::default() };
    }

    pub(super) fn legacy_vote(&self) -> bool { self.phase == Phase::Waiting }

    pub(super) fn can_finish(&self) -> bool {
        self.phase != Phase::Retry && self.ready.is_empty()
    }

    pub(super) fn tick(&mut self, viewers: usize, size: usize, now: u64) -> bool {
        let all = viewers == size;
        let expired = self.since.is_some_and(|t| now.saturating_sub(t) >= 120_000_000);
        if all == self.all_watching && !expired && (viewers == 0 || self.ready.is_empty()) {
            return false;
        }
        self.all_watching = all;
        self.ready.clear();
        self.skip.clear();
        self.since = None;
        self.epoch = self.epoch.wrapping_add(1);
        true
    }

    pub(super) fn act(&mut self, id:u8, action:&str, epoch:u64, size:usize, viewers:usize, now:u64) -> bool {
        if self.epoch != epoch { return false; }
        match action {
            "ready" if viewers == 0 && self.phase != Phase::Playing => {
                if !self.ready.insert(id) { return false; }
                self.since.get_or_insert(now);
                if self.ready.len() == size {
                    self.reset();
                    self.phase = Phase::Playing;
                }
            }
            "fail" if self.phase == Phase::Playing => {
                self.reset();
                self.phase = Phase::Retry;
            }
            "skip" if self.all_watching && viewers == size => return self.skip.insert(id),
            "withdraw" if self.ready.remove(&id) => {
                if self.ready.is_empty() { self.since = None; }
            }
            _ => return false,
        }
        true
    }

    pub(super) fn message(&self) -> String {
        let phase = match self.phase { Phase::Waiting => 0, Phase::Playing => 1, Phase::Retry => 2 };
        format!("Crew sync: {} {phase} {} {} {}", self.epoch, self.ready.len(),
            self.all_watching as u8, self.skip.len())
    }
}

#[test]
fn retry_rejects_delayed_votes_and_resets_on_rejoin() {
    for size in [2,3] {
        let mut c = Coordination::default();
        for id in (1..=size as u8).rev() {
            assert!(c.act(id,"ready",0,size,0,1));
            assert!(!c.act(id,"ready",0,size,0,1));
        }
        assert_eq!(c.phase,Phase::Playing);
        assert!(c.act(2,"fail",1,size,0,2));
        assert!(!c.can_finish());
        assert!(!c.act(1,"ready",0,size,0,3));
        for id in 1..=size as u8 { assert!(c.act(id,"ready",2,size,0,4)); }
        assert_eq!(c.phase,Phase::Playing);
        assert!(!c.act(2,"fail",1,size,0,5));
        c.reset();
        assert_eq!(c.phase,Phase::Waiting);
        assert!(c.act(1,"ready",4,size,0,6));
        assert!(c.tick(0,size,120_000_006));
        assert!(c.ready.is_empty());
    }
}

#[test]
fn skip_needs_every_viewer_and_expires_with_scene() {
    let mut c = Coordination::default();
    assert!(!c.act(1,"skip",0,3,2,1));
    assert!(c.tick(3,3,2));
    for id in [3,1,2] { assert!(c.act(id,"skip",1,3,3,3)); }
    assert_eq!(c.message(),"Crew sync: 1 0 0 1 3");
    assert!(c.tick(2,3,4));
    assert!(c.skip.is_empty());
    assert!(c.tick(3,3,5));
    assert!(!c.act(1,"skip",1,3,3,6));
}
