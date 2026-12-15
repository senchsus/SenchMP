//! Join a configured crew after stable free roam. Never persist admission.
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

static ALLOWED: AtomicBool = AtomicBool::new(false);
pub fn allowed() -> bool { ALLOWED.load(Ordering::Acquire) }

#[derive(Default)]
pub(crate) struct Gate {
    since: Option<Instant>,
    last: Option<Instant>,
    armed: bool,
}

impl Gate {
    fn sample(&mut self, now: Instant, clear: bool, pressed: bool) -> bool {
        if self.last.replace(now).is_some_and(|t| now.duration_since(t) > Duration::from_secs(1)) {
            self.since = None;
            self.armed = false;
        }
        if !clear {
            self.since = None;
            self.armed = false;
            return false;
        }
        let ready = now.duration_since(*self.since.get_or_insert(now)) >= Duration::from_secs(5);
        let automatic = now.duration_since(self.since.unwrap()) >= Duration::from_secs(10) && !pressed && self.armed;
        let join = (ready && pressed && self.armed) || automatic;
        self.armed = !pressed;
        join
    }

    pub(crate) fn update(&mut self, clear: bool, pressed: bool) {
        if self.sample(Instant::now(), clear, pressed) {
            ALLOWED.store(true, Ordering::Release);
        }
    }
}

#[test]
fn holding_join_through_loading_or_mission_cannot_enter() {
    let mut gate = Gate::default();
    let t = Instant::now();
    let mut step = |s,clear,key| gate.sample(t+Duration::from_secs(s),clear,key);
    for i in 0..10 { assert!(!step(i,true,true)); }
    assert!(!step(10,true,false));
    assert!(!step(11,false,true));
    for i in 12..17 { assert!(!step(i,true,false)); }
    assert!(step(17,true,true));
}

#[test]
fn auto_join_requires_continuous_free_roam() {
    let mut gate = Gate::default();
    let t = Instant::now();
    for i in 0..10 { assert!(!gate.sample(t+Duration::from_secs(i),true,false)); }
    assert!(gate.sample(t+Duration::from_secs(10),true,false));
    assert!(!gate.sample(t+Duration::from_secs(90),true,true));
}
