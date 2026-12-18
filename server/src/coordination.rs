//! Crew decisions are session-only. They never impersonate a game script event.
use std::collections::BTreeSet;

#[derive(Default, Debug, PartialEq, Eq, Clone, Copy)]
enum Phase { #[default] Waiting, Playing, Retry }

#[derive(Default)]
pub(super) struct Coordination {
    phase: Phase,
    pub(super) epoch: u64,
    ready: BTreeSet<u8>,
    choices: std::collections::BTreeMap<u8,u8>,
    driver:u8,
    tied:bool,
    skip: BTreeSet<u8>,
    all_watching: bool,
    since: Option<u64>,
}

impl Coordination {
    pub(super) fn reset(&mut self) {
        *self = Self { epoch: self.epoch.wrapping_add(1), ..Self::default() };
    }

    pub(super) fn invalidate_ballot(&mut self) {
        self.epoch=self.epoch.wrapping_add(1);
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
        self.choices.clear();
        self.tied=false;
        self.skip.clear();
        self.since = None;
        self.epoch = self.epoch.wrapping_add(1);
        true
    }

    pub(super) fn act(&mut self, id:u8, action:&str, epoch:u64, size:usize, viewers:usize, now:u64) -> bool {
        if self.epoch != epoch { return false; }
        match action {
            "ready" if self.choices.is_empty() && viewers == 0 && self.phase != Phase::Playing => {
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
                self.choices.remove(&id);
                self.invalidate_ballot();
                if self.ready.is_empty() { self.since = None; }
            }
            _ => return false,
        }
        true
    }

    pub(super) fn pick(&mut self,id:u8,candidate:u8,epoch:u64,crew:&[u8],now:u64)->bool {
        if self.epoch!=epoch || self.phase==Phase::Playing || self.all_watching ||
            !crew.contains(&id) || !crew.contains(&candidate) || !(1..=3).contains(&candidate) ||
            self.choices.get(&id)==Some(&candidate) {return false;}
        if self.choices.is_empty(){self.ready.clear();self.since=None;}
        self.since.get_or_insert(now);
        self.tied=false;
        self.choices.insert(id,candidate);
        self.ready.insert(id);
        if self.choices.len()==crew.len(){
            let winner=crew.iter().copied().find(|c|self.choices.values().filter(|v|*v==c).count()*2>crew.len());
            let phase=self.phase;
            self.reset();
            if let Some(w)=winner {
                self.driver=w;
                self.phase=Phase::Playing;
            }else{
                self.phase=phase;
                self.tied=true;
            }
        }
        true
    }

    pub(super) fn ballot(&self)->String {
        let n=|id:u8|self.choices.values().filter(|&&v|v==id).count();
        format!("Crew driver: {} {} {} {} {} {}",self.epoch,self.driver,n(1),n(2),n(3),self.tied as u8)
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

#[test]
fn driver_revote_after_tie_and_failure() {
    let mut c=Coordination::default();
    let duo=&[1,2];
    assert!(!c.pick(1,3,0,duo,0));
    assert!(c.pick(1,1,0,duo,0));
    assert!(!c.pick(1,1,0,duo,0));
    assert!(c.pick(2,2,0,duo,1));
    assert!(c.tied);
    assert!(!c.pick(1,1,0,duo,2));
    assert!(c.pick(1,2,1,duo,3));
    assert!(c.pick(2,2,1,duo,4));
    assert_eq!(c.driver,2);
    assert!(c.act(2,"fail",2,2,0,5));
    assert_eq!(c.driver,0);
    for id in duo {assert!(c.pick(*id,1,3,duo,6));}
    assert_eq!(c.driver,1);
    c.reset();
    for (id,v) in [(1,3),(2,2),(3,3)] {assert!(c.pick(id,v,c.epoch,&[1,2,3],7));}
    assert_eq!(c.driver,3);
    c.tick(3,3,8);
    c.tick(0,3,9);
    assert_eq!(c.driver,3);
}

#[test]
fn withdrawal_invalidates_old_packets_and_keeps_other_votes(){
    let mut c=Coordination::default();
    let crew=&[1,2,3];
    assert!(c.pick(1,2,0,crew,10));
    assert!(c.pick(2,2,0,crew,20));
    assert!(c.act(2,"withdraw",0,3,0,30));
    assert!(!c.pick(2,2,0,crew,40));
    assert!(c.pick(2,1,1,crew,50));
    assert!(c.pick(3,2,1,crew,60));
    assert_eq!(c.driver,2);
    c.invalidate_ballot();
    assert_eq!(c.driver,2);
    assert!(!c.act(1,"fail",2,3,0,70));
}

#[test]
fn new_driver_ballot_has_its_own_timeout(){
    let mut c=Coordination::default();
    assert!(c.act(1,"ready",0,2,0,0));
    assert!(c.pick(1,2,0,&[1,2],119_000_000));
    assert!(!c.tick(0,2,121_000_000));
    assert!(c.pick(2,2,0,&[1,2],122_000_000));
    assert_eq!(c.driver,2);
}
