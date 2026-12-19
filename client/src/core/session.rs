//! The tick side of the client (A71 overflow for B92): everything that happens once a frame,
//! against any `GameApi` (the real game or `MockGame`). No I/O: it takes messages from the net
//! thread, returns messages for it, and keeps what the overlay (A67) and the status file need.
//!
//! M1 (ghosts) only reads the game: local state goes out at 20 Hz, remote players are
//! interpolated (senchmp-net `InterpBuffer`) and projected with the game camera. Puppets (M2) will
//! call `puppet_*` from here.

use std::collections::BTreeMap;

#[cfg(windows)]
pub(crate) static PEER_ROUNDS: [std::sync::atomic::AtomicU64;4] =
    [const { std::sync::atomic::AtomicU64::new(0) };4];
use std::fmt::Write as _;

use senchmp_net::proto::{AmbientEntity, Event, PlayerState, RefuseReason};
use senchmp_net::{InterpBuffer, SampleKind};

use crate::game::{Camera, GameApi, PuppetId};

/// A failed `puppet_create` is retried this often per player.
pub const PUPPET_RETRY_US: u64 = 1_000_000;

/// Local state goes out this often (the server relays at 20 Hz).
pub const SEND_EVERY_US: u64 = 50_000;

/// Net thread → tick.
#[derive(Clone, Debug, PartialEq)]
pub enum FromNet {
    Reconnecting(u8),
    Joined { player_id: u8, players: Vec<(u8, String)> },
    Refused { reason: RefuseReason, text: String },
    /// Other players' states, each with the server time it was taken at.
    Snapshot(Vec<(u8, u64, PlayerState)>),
    Event(Event),
    /// Server clock minus our clock (µs) and the round trip, from the net thread's ClockSync.
    Clock { offset_us: i64, rtt_us: u64 },
    /// B99: one relay message of the ambient host's entities near us.
    Ambient { server_time_us: u64, entities: Vec<AmbientEntity> },
    Closed,
}

/// Tick → net thread.
#[derive(Clone, Debug, PartialEq)]
pub enum ToNet {
    State(PlayerState),
    Chat(String),
    Mission(Event),
    /// The local outfit (A77).
    Outfit(Vec<[u32; 2]>),
    /// A shot the local player fired (B103/A78).
    Shot { origin: [f64; 3], dir: [f32; 3], weapon: u32 },
    /// B108/A79: the local player's shot hit `target`'s body for `damage` (shooter decides).
    Hit { target: u8, damage: u16 },
    /// B99: we can host ambient sync (sent once per join when the `ambient` switch is on).
    AmbientOffer(bool),
    /// B99: our ambient entities, as the host (5 Hz).
    Ambient(Vec<AmbientEntity>),
    /// B111: the outfit of our ambient ped `key`, as the host (once per ped, from game::AMBIENT_OUTFITS_OUT).
    AmbientOutfit { key: u16, items: Vec<[u32; 2]> },
    /// A110: our copy of the host's ambient ped `key` died here (from game::AMBIENT_KILLS_OUT).
    AmbientKill { key: u16, how: u8 },
    /// A114: a vehicle's parts changed: key 0 = the car we sit in, else our ambient vehicle `key` (host).
    VehicleStatus { key: u16, bits: [u8; 6] },
    /// A116: what our ambient ped `key` does with a gun (host; from game::AMBIENT_COMBAT_OUT).
    AmbientCombat { key: u16, weapon: u32, target: u8, flags: u8, shots: u8 },
    /// A116: our wanted level (from game::WANTED_OUT).
    Wanted(u8),
    /// A123: an object of the world broke / was looted here (from game::OBJECTS_OUT).
    WorldObject { model: u32, pos: [f32; 3], state: u8 },
    /// A114: the parts fitted to the car we sit in (key 0) or to our ambient vehicle `key` (host).
    VehicleLook { key: u16, items: Vec<u32> },
    /// A113: the title's weather here (every 5 s; the server uses the authority's).
    WorldWeather { prev: u32, next: u32, blend: f32 },
}

/// B99: how often the host reports its ambient entities, and the most per report.
pub const AMBIENT_REPORT_EVERY_US: u64 = 100_000;
pub const MAX_AMBIENT_REPORT: usize = 128;
/// B99: relay messages kept for the game between two ticks (36 entities per relay = 3 messages).
const MAX_AMBIENT_INBOX: usize = 36; // 3 relay ticks at 144 entities per tick
/// B111: ped outfits kept for the game between two ticks, and most taken from the game per tick as host.
const MAX_AMBIENT_OUTFIT_INBOX: usize = 128;
const MAX_AMBIENT_OUTFITS_PER_TICK: usize = 8;
/// B99: ambient sync as the session sees it.
#[derive(Debug, Default)]
pub struct AmbientSync {
    /// The `ambient` switch (senchmp.toml / SENCHMP_AMBIENT).
    pub on: bool,
    /// The host's player id, 0 = nobody.
    pub host: u8,
    offered: bool,
    /// The game hasn't heard about the newest host yet.
    host_dirty: bool,
    inbox: Vec<(u64, Vec<AmbientEntity>)>,
    /// B111: the host's ped outfits, handed to game::AMBIENT_OUTFITS_IN after the game heard of the host.
    outfit_inbox: Vec<(u16, Vec<[u32; 2]>)>,
    last_report_us: Option<u64>,
    pub reports_sent: u64,
    pub entities_sent: u64,
    pub entities_received: u64,
    pub outfits_sent: u64,
    pub outfits_received: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Connecting,
    Joined,
    Refused,
    Closed,
}

impl Phase {
    pub fn name(self) -> &'static str {
        match self {
            Phase::Connecting => "connecting",
            Phase::Joined => "joined",
            Phase::Refused => "refused",
            Phase::Closed => "closed",
        }
    }
}

/// A remote player as the overlay draws it this frame.
#[derive(Clone, Debug, PartialEq)]
pub struct GhostView {
    pub id: u8,
    pub name: String,
    pub state: PlayerState,
    pub kind: SampleKind,
    /// Metres from the camera.
    pub dist: f64,
    /// 0..1 screen coordinates (outside 0..1 = off screen); `None` behind the camera or no camera.
    pub screen: Option<[f32; 2]>,
    /// Where the name tag goes: [`TAG_HEIGHT`] above `state.pos`, same convention as `screen`.
    pub tag: Option<[f32; 2]>,
    /// Which side the player is on, 0 = far left .. 1 = far right, also when behind the camera
    /// (for edge arrows). 0.5 without a camera.
    pub side: f32,
}

/// Name tags sit this far above a player's position (the ped's position is about hip height; the
/// head is ~0.9 m above it, A66).
pub const TAG_HEIGHT: f64 = 1.25;

/// 0..1 left-to-right side of `world` as seen from `cam`, valid behind the camera too: clip x over |w|.
fn side_of(cam: &Camera, world: [f64; 3]) -> f32 {
    let rel = [(world[0] - cam.pos[0]) as f32, (world[1] - cam.pos[1]) as f32, (world[2] - cam.pos[2]) as f32, 1.0];
    let m = &cam.view_proj;
    let x: f32 = (0..4).map(|r| rel[r] * m[r][0]).sum();
    let w: f32 = (0..4).map(|r| rel[r] * m[r][3]).sum();
    if w.abs() < 1e-6 {
        return if x < 0.0 { 0.0 } else { 1.0 };
    }
    (0.5 + 0.5 * x / w.abs()).clamp(0.0, 1.0)
}

pub struct Session {
    /// B105: local shots thrown away (not joined, out of the world, or over the per-tick cap).
    pub shots_dropped: u64,
    /// B108: hits we reported, hits reported on us (and their damage), local hits thrown away.
    pub hits_sent: u64,
    pub hits_taken: u64,
    pub damage_taken: u64,
    pub hits_dropped: u64,
    outfit_sent: Vec<[u32; 2]>,
    outfit_sent_us: Option<u64>,
    pub phase: Phase,
    /// A113: when our weather was last sent.
    object_budget: ObjectBudget,
    weather_sample: Option<(u64,u32,u32,f32)>,
    pub player_id: Option<u8>,
    pub refused: Option<String>,
    names: BTreeMap<u8, String>,
    pub join_alerts: Vec<String>,
    buffers: BTreeMap<u8, InterpBuffer>,
    // Don't animate cinematic positions in another player's free-roam world.
    scenes: BTreeMap<u8,std::time::Instant>,
    send_tag:bool,
    offset_us: Option<i64>,
    pub rtt_us: Option<u64>,
    last_send_us: Option<u64>,
    pub views: Vec<GhostView>,
    pub local: Option<PlayerState>,
    pub camera: Option<Camera>,
    pub in_world: bool,
    pub states_sent: u64,
    pub snapshots: u64,
    pub chat: Vec<(u8, String)>,
    /// A68: give remote players bodies through `puppet_*` (the `puppets` switch).
    pub puppets_on: bool,
    departed: std::collections::BTreeSet<u8>,
    retiring: Vec<PuppetId>,
    puppets: BTreeMap<u8, PuppetId>,
    puppet_retry_us: BTreeMap<u8, u64>,
    corrections: BTreeMap<u8,Correction>,
    playback: Playback,
    last_tick_us: Option<u64>,
    /// Set by the entry from the game's own report (log + status file).
    pub puppet_lines: Vec<String>,
    /// B99: ambient sync (off unless `ambient.on`).
    pub ambient: AmbientSync,
}

impl Default for Session {
    fn default() -> Self {
        Self::new()
    }
}

pub(crate) static OBJECT_EPOCH: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn reset_object_stream() {
    // The game can keep the same local player number across servers.
    if let Ok(mut incoming) = crate::game::OBJECTS_IN.lock() {
        if let Ok(mut outgoing) = crate::game::OBJECTS_OUT.lock() {
            incoming.clear();
            outgoing.clear();
            OBJECT_EPOCH.fetch_add(1, std::sync::atomic::Ordering::Release);
        }
    }
}

// The server accepts 20 changes/s with an 80-event burst. Leave room for
// reliable events that arrive together after network stalls.
#[derive(Debug, Clone, Copy, Default)]
struct ObjectBudget {
    last: Option<u64>,
    credit_us: u64,
}

impl ObjectBudget {
    fn take(&mut self, now: u64, queued: usize) -> usize {
        const COST: u64 = 62_500;
        const CAP: u64 = 32 * COST;
        let elapsed = self.last.map_or(CAP, |at| now.saturating_sub(at));
        self.last = Some(now);
        self.credit_us = self.credit_us.saturating_add(elapsed).min(CAP);
        let n = queued.min(8).min((self.credit_us / COST) as usize);
        self.credit_us -= n as u64 * COST;
        n
    }
}

#[test]
fn destruction_bursts_drain_without_exceeding_server_budget() {
    let mut budget = ObjectBudget::default();
    let mut remaining = 512;
    for tick in 0..=3000u64 {
        let now = tick * 10_000;
        let n = budget.take(now, remaining);
        assert!(n <= 8);
        remaining -= n;
        assert!(512 - remaining <= 32 + (now/62_500) as usize);
    }
    assert_eq!(remaining,0);
    assert_eq!(budget.take(30_000_000,8),0);
    assert_eq!(budget.take(30_062_500,8),1);
}

// Correct small prediction errors in render space only. Never feed an
// adjusted position back into the interpolation buffer or outgoing state.
#[derive(Default)]
struct Correction {
    last: Option<(PlayerState,SampleKind,u64,u64)>,
    offset: [f64;3],
    started: u64,
}

impl Correction {
    fn apply(&mut self, state:&mut PlayerState, kind:SampleKind, stamp:u64, clock:u64) {
        use senchmp_proto::flags;
        let ride=|p:&PlayerState|p.vehicle.map(|v|(v.model,v.seat,p.driver()));
        if let Some((old,old_kind,old_stamp,then))=self.last {
            let elapsed=clock.saturating_sub(then);
            let continuous=elapsed<=100_000 && clock>=then && old.model==state.model
                && ride(&old)==ride(state) && !old.has(flags::DEAD) && !state.has(flags::DEAD)
                && old.has(flags::IN_INTERIOR)==state.has(flags::IN_INTERIOR);
            if !continuous {
                self.offset=[0.;3];
            } else if stamp.saturating_sub(old_stamp)>=80_000 && matches!(old_kind,SampleKind::Frozen|SampleKind::Extrapolated)
                && then.saturating_sub(old_stamp)>=180_000 {
                let vel=old.vehicle.map_or(old.vel,|v|v.vel);
                let error:[f64;3]=std::array::from_fn(|i|
                    old.pos[i]+vel[i] as f64*(elapsed as f64/1e6)-state.pos[i]);
                let distance=error[0].hypot(error[1]).hypot(error[2]);
                let limit=if state.vehicle.is_some(){6.0}else{1.5};
                self.offset=if distance>=0.03 && distance<=limit {error} else {[0.;3]};
                self.started=clock;
            }
        }
        let remaining=1.-(clock.saturating_sub(self.started) as f64/150_000.).min(1.);
        for i in 0..3 {
            let d=self.offset[i]*remaining*remaining;
            state.pos[i]+=d;
            if let Some(car)=state.vehicle.as_mut(){car.pos[i]+=d;}
        }
        self.last=Some((*state,kind,stamp,clock));
    }
}

#[test]
fn packet_recovery_converges_without_moving_a_rider_out_of_the_car() {
    let ride=|x:f64| {
        let mut p=PlayerState{pos:[x+0.5,0.,0.],..Default::default()};
        p.set_vehicle(Some(senchmp_proto::VehicleState{model:7,pos:[x,0.,0.],..Default::default()}));
        p
    };
    let mut c=Correction::default();
    c.apply(&mut ride(10.),SampleKind::Frozen,0,500_000);
    for (time,x) in [(520_000,10.),(595_000,13.),(670_000,14.)] {
        let mut p=ride(14.);
        c.apply(&mut p,SampleKind::Interpolated,510_000,time);
        assert_eq!(p.pos[0],x+0.5);
        assert_eq!(p.vehicle.unwrap().pos[0],x);
    }
    let mut p=ride(100.);
    c.apply(&mut p,SampleKind::Frozen,510_000,900_000);
    let mut next=ride(300.);
    c.apply(&mut next,SampleKind::Interpolated,910_000,920_000);
    assert_eq!(next.pos[0],300.5);
}

#[test]
fn correction_is_cancelled_on_exit_and_respawn() {
    for exit in [true,false] {
        let mut c=Correction::default();
        let mut p=PlayerState::default();
        p.set_vehicle(Some(senchmp_proto::VehicleState::default()));
        c.apply(&mut p,SampleKind::Frozen,0,400_000);
        p.pos[0]=1.;
        c.apply(&mut p,SampleKind::Interpolated,410_000,420_000);
        assert_eq!(p.pos[0],0.);
        if exit {p.set_vehicle(None);} else {p.set(senchmp_proto::flags::DEAD,true);}
        p.pos[0]=2.;
        c.apply(&mut p,SampleKind::Interpolated,430_000,440_000);
        assert_eq!(p.pos[0],2.);
    }
}

// All occupants share one playback clock. InterpBuffer already holds 100 ms.
// Add at most another 100 ms when incoming server snapshots run late.
// Keep freshness checks on the actual server clock, not the delayed one.
#[derive(Default, Debug)]
struct Playback {
    last: Option<(u64,u64)>,
    newest: Option<u64>,
    extra: u64,
    target: u64,
}

impl Playback {
    fn advance(&mut self, local:u64, server:u64, newest:Option<u64>) -> u64 {
        let Some(stamp) = newest else { *self=Self::default(); return server };
        let (before,previous) = self.last.unwrap_or((local,server));
        let dt=local.saturating_sub(before);
        if dt > 500_000 || server.abs_diff(previous.saturating_add(dt)) > 1_000_000 {
            *self=Self::default();
            self.last=Some((local,server));
            return server;
        }
        if self.newest != Some(stamp) {
            self.newest=Some(stamp);
            let age=server.saturating_sub(stamp);
            // Reserve one 50 ms server tick. Decay only on fresh arrivals.
            self.target=if age>350_000 {0} else {
                age.saturating_sub(50_000).min(100_000).max(self.target.saturating_sub(5_000))
            };
        }
        if self.extra < self.target {
            self.extra=(self.extra+dt/5).min(self.target);
        } else {
            self.extra=self.extra.saturating_sub(dt/10).max(self.target);
        }
        let desired=server.saturating_sub(self.extra);
        let sample=desired.clamp(previous,previous.saturating_add(dt+dt/4));
        self.last=Some((local,sample));
        sample
    }
}

#[test]
fn shared_playback_absorbs_jitter_without_rewinding_or_staying_delayed() {
    let mut clock=Playback::default();
    let mut prev=0;
    for frame in 0..=100 {
        let t=1_000_000+frame*50_000;
        let age=if frame<30 {150_000} else {30_000};
        let now=clock.advance(t,t,Some(t-age));
        assert!(now>=prev && now<=t && t-now<=100_000);
        if frame==25 {assert_eq!(t-now,100_000);}
        prev=now;
    }
    assert_eq!(prev,6_000_000);
    assert_eq!(clock.advance(6_050_000,5_970_000,Some(5_940_000)),prev);
    assert_eq!(clock.advance(7_000_000,7_000_000,None),7_000_000);
}

// Independent interpolation can move riders ahead of their vehicle.
// Use only the server-confirmed driver, preserving the passenger's seat.
fn align_rendered_ride(p: &mut PlayerState, drivers: &[Option<(senchmp_proto::VehicleState,SampleKind)>;4]) -> Option<SampleKind> {
    let driver = p.driver();
    let own = p.vehicle?;
    if driver == 0 || !(1..=16).contains(&own.seat) || own.model == 0 { return None; }
    let (mut car, kind) = drivers.get(driver as usize).copied().flatten()?;
    if car.seat != 0 || car.model != own.model { return None; }
    let delta = [car.pos[0]-own.pos[0],car.pos[1]-own.pos[1],car.pos[2]-own.pos[2]];
    if !(delta[0].hypot(delta[1]) < 80. && delta[2].abs() < 12.) { return None; }
    for (x,d) in p.pos.iter_mut().zip(delta) { *x += d; }
    car.seat = own.seat;
    p.vel = car.vel;
    p.set_vehicle(Some(car));
    p.bind_driver(driver);
    Some(kind)
}

fn merge_object(q: &mut Vec<(u32, [f32; 3], u8)>, model: u32, pos: [f32; 3], state: u8) {
    if !pos.iter().all(|v| v.is_finite()) || state & 3 == 0 { return; }
    if let Some((_, _, bits)) = q.iter_mut().find(|(m, at, _)| *m == model && *at == pos) {
        *bits |= state & 3;
    } else if q.len() < 2048 {
        q.push((model, pos, state & 3));
    }
}

fn weather_due(last: Option<(u64,u32,u32,f32)>, now: u64, prev: u32, next: u32, blend: f32) -> bool {
    blend.is_finite() && last.is_none_or(|(at,p,n,b)| {
        let age = now.saturating_sub(at);
        age >= 5_000_000 || (age >= 1_000_000 && (p != prev || n != next || (b-blend).abs() > 0.03))
    })
}

#[test]
fn weather_transition_respects_game_sampling_and_heartbeat() {
    let old = Some((0,1,2,0.2));
    assert!(weather_due(None,0,1,2,0.2));
    assert!(!weather_due(old,999_999,1,3,0.5));
    assert!(weather_due(old,1_000_000,1,3,0.2));
    assert!(weather_due(old,1_000_000,1,2,0.4));
    assert!(!weather_due(old,4_000_000,1,2,0.21));
    assert!(weather_due(old,5_000_000,1,2,0.21));
    assert!(!weather_due(old,5_000_000,1,2,f32::NAN));
}

impl Session {
    pub fn new() -> Self {
        Self {
            shots_dropped: 0,
            hits_sent: 0,
            hits_taken: 0,
            damage_taken: 0,
            hits_dropped: 0,
            phase: Phase::Connecting,
            object_budget: ObjectBudget::default(),
            weather_sample: None,
            player_id: None,
            refused: None,
            names: BTreeMap::new(),
            join_alerts: Vec::new(),
            buffers: BTreeMap::new(),
            scenes: BTreeMap::new(),
            send_tag:false,
            offset_us: None,
            rtt_us: None,
            last_send_us: None,
            outfit_sent: Vec::new(),
            outfit_sent_us: None,
            views: Vec::new(),
            local: None,
            camera: None,
            in_world: false,
            states_sent: 0,
            snapshots: 0,
            chat: Vec::new(),
            puppets_on: false,
            departed: Default::default(),
            retiring: Vec::new(),
            puppets: BTreeMap::new(),
            puppet_retry_us: BTreeMap::new(),
            corrections: BTreeMap::new(),
            playback: Playback::default(),
            last_tick_us: None,
            puppet_lines: Vec::new(),
            ambient: AmbientSync::default(),
        }
    }

    /// Takes in one message from the net thread. Returns a line for the log, if it's worth one.
    pub fn on_net(&mut self, m: FromNet) -> Option<String> {
        // A slot may be reused before the next game tick. Retire the old
        // body even if a new snapshot for the same number is already queued.
        if matches!(&m, FromNet::Joined {..} | FromNet::Closed) {
            self.departed.clear();
            #[cfg(windows)]
            for round in &PEER_ROUNDS { round.fetch_add(1,std::sync::atomic::Ordering::Release); }
            self.retiring.extend(std::mem::take(&mut self.puppets).into_values());
            self.puppet_retry_us.clear();
            self.names.clear();
            self.views.clear();
            self.player_id = None;
            self.rtt_us = None;
            self.offset_us = None;
            self.last_send_us = None;
            self.last_tick_us = None;
            self.corrections.clear();
            self.playback = Playback::default();
            self.ambient.last_report_us = None;
            self.refused = None;
        }
        match m {
            FromNet::Joined { player_id, players } => {
                reset_object_stream();
                crate::game::mission::reset();
                self.phase = Phase::Joined;
                self.send_tag=crate::game::trio();
                if let Ok(mut t)=crate::game::TAGS.lock(){*t=[None;4];}
                self.player_id = Some(player_id);
                // Slot numbers belong to this connection only.
                if let Ok(mut outfits) = crate::game::REMOTE_OUTFITS.lock() {
                    outfits.clear();
                }
                self.outfit_sent_us = None;
                crate::game::LOCAL_ID.store(player_id, std::sync::atomic::Ordering::Relaxed);
                // A137: a new session: PvP states come again from this server.
                if let Ok(mut m) = crate::game::PVP_IN.lock() {
                    m.clear();
                }
                self.names = players.iter().cloned().collect();
                self.scenes.clear();
                self.buffers.clear();
                self.join_alerts.clear();
                self.join_alerts.push(format!("Connected  |  {}/16 players", self.names.len() + 1));
                // B99: a new session: offer again; the server says who hosts (nobody until it does).
                self.object_budget = ObjectBudget::default();
                self.weather_sample = None;
                self.ambient.offered = false;
                self.set_ambient_host(0);
                Some(format!("joined as #{player_id}; already in: {players:?}"))
            }
            FromNet::Refused { reason, text } => {
                self.phase = Phase::Refused;
                self.refused = Some(format!("{reason:?}: {text}"));
                Some(format!("refused by the server: {reason:?}: {text}"))
            }
            FromNet::Snapshot(players) => {
                self.snapshots += 1;
                self.scenes.retain(|_,at|at.elapsed()<std::time::Duration::from_secs(6));
                for (id, t, state) in players {
                    if Some(id) != self.player_id && !self.departed.contains(&id) && !self.scenes.contains_key(&id) {
                        self.buffers.entry(id).or_default().push(t, state);
                    }
                }
                None
            }
            FromNet::Event(Event::Join { id, name }) => {
                self.departed.remove(&id);
                let line = format!("#{id} {name:?} joined");
                if Some(id) != self.player_id && self.names.insert(id, name.clone()).is_none() {
                    if self.join_alerts.len() == 16 { self.join_alerts.remove(0); }
                    self.join_alerts.push(format!("{name} connected  |  {}/16 players", self.names.len() + 1));
                }
                Some(line)
            }
            FromNet::Event(Event::Outfit { id, items }) => {
                if id == 0 || Some(id) == self.player_id || items.is_empty() { return None; }
                let n = items.len();
                if let Ok(mut m) = crate::game::REMOTE_OUTFITS.lock() {
                    m.insert(id, items);
                }
                Some(format!("#{id} outfit: {n} items"))
            }
            FromNet::Event(Event::Shot { id, origin, dir, weapon }) => {
                if let Ok(mut q) = crate::game::REMOTE_SHOTS.lock() {
                    if q.len() < 64 {
                        q.push((id, origin, dir, weapon));
                    }
                }
                None
            }
            FromNet::Event(Event::Hit { id, damage, .. }) => {
                // B108: the server only delivers hits meant for us (target = us).
                self.hits_taken += 1;
                self.damage_taken += u64::from(damage);
                if let Ok(mut q) = crate::game::REMOTE_HITS.lock() {
                    if q.len() < MAX_REMOTE_HITS {
                        q.push((id, damage));
                    }
                }
                Some(format!("hit by #{id} for {damage}"))
            }
            FromNet::Event(Event::Leave { id }) => {
                self.departed.insert(id);
                #[cfg(windows)]
                if let Some(round)=PEER_ROUNDS.get(id as usize) {
                    round.fetch_add(1,std::sync::atomic::Ordering::Release);
                }
                if let Some(body) = self.puppets.remove(&id) { self.retiring.push(body); }
                self.puppet_retry_us.remove(&id);
                crate::game::mission::remove(id);
                self.scenes.remove(&id);
                if let Ok(mut t)=crate::game::TAGS.lock(){if let Some(c)=t.get_mut(id as usize){*c=None;}}
                self.corrections.remove(&id);
                self.buffers.remove(&id);
                if let Ok(mut m) = crate::game::PVP_IN.lock() {
                    m.remove(&id);
                }
                if let Ok(mut m) = crate::game::REMOTE_OUTFITS.lock() {
                    m.remove(&id);
                }
                Some(format!("#{id} {:?} left", self.names.remove(&id).unwrap_or_default()))
            }
            FromNet::Event(Event::PvpState { id, flags, team }) => {
                if let Ok(mut m) = crate::game::PVP_IN.lock() {
                    m.insert(id, (flags, team));
                }
                Some(format!("pvp #{id}: flags={flags:#04x} team={team}"))
            }
            FromNet::Event(Event::Mission{id,active,scene,points}) => {
                if (1..=3).contains(&id) && self.player_id!=Some(id) {
                    if scene {
                        self.scenes.insert(id,std::time::Instant::now());
                        self.corrections.remove(&id);
                        self.buffers.remove(&id);
                    } else {
                        self.scenes.remove(&id);
                    }
                }
                let note=crate::game::mission::receive(id,crate::game::mission::View{active,scene,points});
                #[cfg(windows)]
                if let Some(line)=&note {crate::game::dedicated::announce(std::iter::once(line.clone()));}
                note
            }
            FromNet::Event(Event::Chat { id, text }) => {
                if id==0 && crate::game::trio() {
                    if crate::game::receive_color(&text){return None;}
                    if text.starts_with("Crew driver: ") {
                        let summary=crate::game::mission::receive_driver(&text)?;
                        #[cfg(windows)]
                        crate::game::dedicated::announce(std::iter::once(summary.clone()));
                        return Some(summary);
                    }
                    if text.starts_with("Crew bank: ") {
                        let summary=crate::game::mission::receive_bank(&text)?;
                        #[cfg(windows)]
                        crate::game::dedicated::announce(std::iter::once(summary.clone()));
                        return Some(summary);
                    }
                    if text.starts_with("Crew sync: ") {
                        let summary=crate::game::mission::receive_sync(&text)?;
                        #[cfg(windows)]
                        crate::game::dedicated::announce(std::iter::once(summary.clone()));
                        return Some(summary);
                    }
                    if text.starts_with("Crew scene: ") {
                        #[cfg(windows)]
                        crate::game::dedicated::announce(std::iter::once(text.clone()));
                        return Some(text);
                    }
                    if let Some(summary)=crate::game::mission::receive_story(&text) {
                        #[cfg(windows)]
                        crate::game::dedicated::announce(std::iter::once(summary.clone()));
                        return Some(summary);
                    }
                }
                if id==0 && crate::game::trio() && crate::game::mission::receive_rally(&text) {
                    #[cfg(windows)]
                    crate::game::dedicated::announce(std::iter::once("Crew rally complete - GPS in Crew Missions".to_owned()));
                }
                if id==0 && (text.starts_with("Crew loot:") || text.starts_with("Mission:")) {
                    crate::game::mission::set_job(&text);
                    #[cfg(windows)]
                    crate::game::dedicated::announce(std::iter::once(text.clone()));
                }
                let line = format!("chat #{id}: {text}");
                if let Ok(mut q) = crate::game::CHAT_LINES.lock() {
                    q.push_back((id, text.clone()));
                    while q.len() > 8 {
                        q.pop_front();
                    }
                }
                self.chat.push((id, text));
                if self.chat.len() > 50 {
                    self.chat.remove(0);
                }
                Some(line)
            }
            FromNet::Event(Event::AmbientHost { id }) => {
                self.set_ambient_host(id);
                Some(match id {
                    0 => "ambient: no host (ambient sync off)".to_string(),
                    id if Some(id) == self.player_id => "ambient: we are the host".to_string(),
                    id => format!("ambient: host is #{id}"),
                })
            }
            FromNet::Event(Event::AmbientKill { key, how }) => {
                // A110: only the host acts on it (the server sends it to the host only).
                if self.ambient.on && self.ambient.host != 0 && Some(self.ambient.host) == self.player_id {
                    if let Ok(mut q) = crate::game::AMBIENT_KILLS_IN.lock() {
                        if q.len() < 64 {
                            q.push((key, how));
                        }
                    }
                }
                None
            }
            FromNet::Event(Event::AmbientOutfit { key, items }) => {
                // B111: same rule as relays. Kept until the tick, so a host change in the same batch (the game
                // clears its outfits on it) can't wipe them.
                if self.ambient.on && self.ambient.host != 0 && Some(self.ambient.host) != self.player_id {
                    self.ambient.outfits_received += 1;
                    if self.ambient.outfit_inbox.len() >= MAX_AMBIENT_OUTFIT_INBOX {
                        self.ambient.outfit_inbox.remove(0);
                    }
                    self.ambient.outfit_inbox.push((key, items));
                }
                None
            }
            FromNet::Ambient { server_time_us, entities } => {
                // Only while someone else hosts; a late relay after a host change is dropped.
                if self.ambient.on && self.ambient.host != 0 && Some(self.ambient.host) != self.player_id {
                    self.ambient.entities_received += entities.len() as u64;
                    if self.ambient.inbox.len() >= MAX_AMBIENT_INBOX {
                        self.ambient.inbox.remove(0);
                    }
                    self.ambient.inbox.push((server_time_us, entities));
                }
                None
            }
            FromNet::Event(Event::AmbientCombat { key, weapon, target, flags, shots }) => {
                // A116: only while someone else hosts (keys are that host's).
                if self.ambient.on && self.ambient.host != 0 && Some(self.ambient.host) != self.player_id {
                    if let Ok(mut q) = crate::game::AMBIENT_COMBAT_IN.lock() {
                        if q.len() < 256 {
                            q.push((key, weapon, target, flags, shots));
                        }
                    }
                }
                None
            }
            FromNet::Event(Event::VehicleLook { id, key, items }) => {
                if let Ok(mut q) = crate::game::VEHICLE_LOOK_IN.lock() {
                    if q.len() < 256 {
                        q.push((id, key, items));
                    }
                }
                None
            }
            FromNet::Event(Event::WorldObject { model, pos, state, .. }) => {
                if let Ok(mut q) = crate::game::OBJECTS_IN.lock() {
                    merge_object(&mut q, model, pos, state);
                }
                None
            }
            FromNet::Event(Event::Wanted { id, level }) => {
                if let Ok(mut q) = crate::game::WANTED_IN.lock() {
                    q.retain(|(other, _)| *other != id);
                    if q.len() < 64 {
                        q.push((id, level));
                    }
                }
                None
            }
            FromNet::Event(Event::VehicleStatus { id, key, doors_open, doors_broken, tyres, windows, body, engine }) => {
                // A114: for the game side to apply to that player's car or to the host's vehicle copy.
                if let Ok(mut q) = crate::game::VEHICLE_STATUS_IN.lock() {
                    if q.len() < 256 {
                        q.push((id, key, [doors_open, doors_broken, tyres, windows, body, engine]));
                    }
                }
                None
            }
            FromNet::Event(Event::WorldWeather { prev, next, blend }) => {
                // A113: the authority's weather, for the game side to set.
                if let Ok(mut w) = crate::game::WEATHER_IN.lock() {
                    *w = Some((prev, next, blend));
                }
                None
            }
            FromNet::Event(Event::Clock { minutes }) => {
                // A100 (Agent A, see B115): hand the server's game clock to the game side, which sets the title's clock.
                use std::sync::atomic::Ordering::Relaxed;
                let n = (crate::game::SERVER_CLOCK.load(Relaxed) >> 16) + 1;
                crate::game::SERVER_CLOCK.store(n << 16 | u64::from(minutes % 1440), Relaxed);
                None
            }
            FromNet::Event(e) => Some(format!("event: {e:?}")),
            FromNet::Clock { offset_us, rtt_us } => {
                self.offset_us = Some(offset_us);
                self.rtt_us = Some(rtt_us);
                None
            }
            FromNet::Reconnecting(attempt) => {
                self.on_net(FromNet::Closed);
                self.phase = Phase::Connecting;
                self.join_alerts.push(format!("Connection lost | Reconnecting {attempt}/3"));
                Some(format!("connection timed out, retry {attempt}/3"))
            }
            FromNet::Closed => {
                reset_object_stream();
                crate::game::mission::reset();
                self.phase = Phase::Closed;
                crate::game::LOCAL_ID.store(0, std::sync::atomic::Ordering::Relaxed);
                self.set_ambient_host(0);
                self.join_alerts.clear();
                self.scenes.clear();
                self.buffers.clear();
                self.views.clear();
                Some("server closed the session or went silent".into())
            }
        }
    }

    /// The once-a-frame work. `now_us` is the shared client clock (the one the net thread uses).
    /// Returns messages for the net thread.
    fn set_ambient_host(&mut self, id: u8) {
        if self.ambient.host != id {
            // Ambient keys are local to the old host. Keep player cars (key 0)
            // and world objects, whose identities survive a change of area.
            use crate::game::*;
            if let Ok(mut q) = AMBIENT_COMBAT_IN.lock() { q.clear(); }
            if let Ok(mut q) = AMBIENT_COMBAT_OUT.lock() { q.clear(); }
            if let Ok(mut q) = AMBIENT_KILLS_IN.lock() { q.clear(); }
            if let Ok(mut q) = AMBIENT_KILLS_OUT.lock() { q.retain(|(_, how)| *how == 4 && id != 0); }
            if let Ok(mut q) = AMBIENT_OUTFITS_OUT.lock() { q.clear(); }
            if let Ok(mut q) = VEHICLE_LOOK_IN.lock() { q.retain(|(owner, _, _)| *owner != 0); }
            if let Ok(mut q) = VEHICLE_STATUS_IN.lock() { q.retain(|(owner, _, _)| *owner != 0); }
            if let Ok(mut q) = VEHICLE_LOOK_OUT.lock() { q.retain(|(key, _)| *key == 0); }
            if let Ok(mut q) = VEHICLE_STATUS_OUT.lock() { q.retain(|(key, _)| *key == 0); }
            self.weather_sample = None;
            self.ambient.host = id;
            self.ambient.host_dirty = true;
            self.ambient.inbox.clear();
            self.ambient.outfit_inbox.clear();
        }
    }

    /// B99: offer once per join, tell the game about host changes, hand it the relays, and report
    /// our entities at 5 Hz when we host.
    fn ambient_tick<G: GameApi>(&mut self, game: &mut G, now_us: u64, out: &mut Vec<ToNet>) {
        let a = &mut self.ambient;
        if !a.on {
            return;
        }
        if self.phase == Phase::Joined && !a.offered {
            a.offered = true;
            out.push(ToNet::AmbientOffer(true));
        }
        let me = self.player_id.is_some_and(|p| p == a.host);
        if a.host_dirty {
            a.host_dirty = false;
            game.ambient_host(a.host, me);
        }
        if !a.outfit_inbox.is_empty() {
            if let Ok(mut m) = crate::game::AMBIENT_OUTFITS_IN.lock() {
                m.extend(a.outfit_inbox.drain(..));
            }
        }
        for (t, entities) in a.inbox.drain(..) {
            game.ambient_apply(t, &entities);
        }
        // A110: not the host: report copies of the host's peds that died here (a few per tick).
        if !me && a.host != 0 && self.phase == Phase::Joined {
            if let Ok(mut q) = crate::game::AMBIENT_KILLS_OUT.lock() {
                let n = q.len().min(4);
                for (key, how) in q.drain(..n) {
                    out.push(ToNet::AmbientKill { key, how });
                }
            }
        }
        // B111: as host, send the game's captured ped outfits (a few per tick; the rest wait in the queue).
        if me && self.phase == Phase::Joined {
            if let Ok(mut q) = crate::game::AMBIENT_OUTFITS_OUT.lock() {
                let n = q.len().min(MAX_AMBIENT_OUTFITS_PER_TICK);
                for (key, items) in q.drain(..n) {
                    a.outfits_sent += 1;
                    out.push(ToNet::AmbientOutfit { key, items });
                }
            }
        }
        if me && self.phase == Phase::Joined && a.last_report_us.is_none_or(|t| now_us.saturating_sub(t) >= AMBIENT_REPORT_EVERY_US) {
            a.last_report_us = Some(now_us);
            let mut v = game.ambient_report();
            v.truncate(MAX_AMBIENT_REPORT);
            if !v.is_empty() {
                a.reports_sent += 1;
                a.entities_sent += v.len() as u64;
                out.push(ToNet::Ambient(v));
            }
        }
    }

    pub fn tick<G: GameApi>(&mut self, game: &mut G, now_us: u64) -> Vec<ToNet> {
        let mut out = Vec::new();
        for body in self.retiring.drain(..) { game.puppet_remove(body); }
        self.ambient_tick(game, now_us, &mut out);
        // A114: vehicle part changes the game side found (a few per tick).
        if self.phase == Phase::Joined {
            if let Ok(mut q) = crate::game::VEHICLE_STATUS_OUT.lock() {
                let n = q.len().min(6);
                for (key, bits) in q.drain(..n) {
                    out.push(ToNet::VehicleStatus { key, bits });
                }
            }
        }
        // A116: our armed NPCs (as a host) and our own wanted level.
        if self.phase == Phase::Joined {
            if let Ok(mut q) = crate::game::AMBIENT_COMBAT_OUT.lock() {
                let n = q.len().min(12);
                for (key, weapon, target, flags, shots) in q.drain(..n) {
                    out.push(ToNet::AmbientCombat { key, weapon, target, flags, shots });
                }
            }
            if crate::game::trio() {
                if std::mem::take(&mut self.send_tag) {
                    if let Some((_,rgb))=crate::game::IDENTITY.get(){out.push(ToNet::Chat(format!("/tag {rgb:06X}")));}
                }
                if let Some(ev)=crate::game::mission::take(){out.push(ToNet::Mission(ev));}
            }
            // A137: chat and server commands from the F8 menu (a few per tick).
            if let Ok(mut q) = crate::game::CHAT_OUT.lock() {
                let n = q.len().min(4);
                for text in q.drain(..n) {
                    out.push(ToNet::Chat(text));
                }
            }
            if let Some(level) = crate::game::WANTED_OUT.lock().ok().and_then(|mut w| w.take()) {
                out.push(ToNet::Wanted(level));
            }
            if let Ok(mut q) = crate::game::OBJECTS_OUT.lock() {
                let n = self.object_budget.take(now_us, q.len());
                for (model, pos, state) in q.drain(..n) {
                    out.push(ToNet::WorldObject { model, pos, state });
                }
            }
            // A114: vehicle looks the game side read (a few per tick: each is up to 800 bytes).
            if let Ok(mut q) = crate::game::VEHICLE_LOOK_OUT.lock() {
                let n = q.len().min(3);
                for (key, items) in q.drain(..n) {
                    out.push(ToNet::VehicleLook { key, items });
                }
            }
        }
        // Poll at the game's sampling cadence, with a five-second heartbeat.
        if self.phase == Phase::Joined && self.weather_sample.is_none_or(|(t,..)| now_us.saturating_sub(t) >= 1_000_000) {
            if let Some((prev, next, blend)) = crate::game::LOCAL_WEATHER.lock().ok().and_then(|w| *w) {
                if weather_due(self.weather_sample, now_us, prev, next, blend) {
                    self.weather_sample = Some((now_us,prev,next,blend));
                    out.push(ToNet::WorldWeather { prev, next, blend });
                }
            }
        }
        let dt = self.last_tick_us.map_or(0.0, |t| now_us.saturating_sub(t) as f32 / 1e6);
        self.last_tick_us = Some(now_us);
        // Players who left (or a closed session): hand their peds back.
        let gone: Vec<u8> = self.puppets.keys().filter(|id| !self.buffers.contains_key(id)).copied().collect();
        for id in gone {
            if let Some(p) = self.puppets.remove(&id) {
                game.puppet_remove(p);
            }
            self.puppet_retry_us.remove(&id);
        }
        self.in_world = game.in_world();
        // B103/B105: take the game's shots every tick, so none pile up before the join or during loading
        // and go out later as a burst from old positions. Sent below only when joined.
        let shots: Vec<([f64; 3], [f32; 3], u32)> =
            crate::game::LOCAL_SHOTS.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default();
        // B108: hits too, for the same reason.
        let hits: Vec<(u8, u16)> = crate::game::LOCAL_HITS.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default();
        // The death camera isn't the gameplay camera, so in_world is false while the local player is
        // dead. Keep sending (others must see the death for as long as it lasts) and keep the
        // others' bodies (A74).
        let local = game.local_state();
        let dead = local.is_some_and(|s| s.has(senchmp_proto::flags::DEAD));
        if !self.in_world && !dead {
            self.shots_dropped += shots.len() as u64;
            self.hits_dropped += hits.len() as u64;
            self.views.clear();
            return out;
        }
        self.local = local;
        self.camera = game.camera();
        let joined = self.phase == Phase::Joined && self.local.is_some();
        self.shots_dropped += queue_shots(shots, joined, &mut out);
        let before = out.len();
        self.hits_dropped += queue_hits(hits, if joined { self.player_id } else { None }, &mut out);
        self.hits_sent += (out.len() - before) as u64;
        if self.phase == Phase::Joined {
            if let Some(s) = self.local {
                // A77: our outfit, when it changes and every 10 s (late joiners get it within 10 s).
                let outfit = crate::game::LOCAL_OUTFIT.lock().map(|o| o.clone()).unwrap_or_default();
                if !outfit.is_empty()
                    && (outfit != self.outfit_sent || self.outfit_sent_us.is_none_or(|t| now_us.saturating_sub(t) >= 10_000_000))
                {
                    self.outfit_sent_us = Some(now_us);
                    self.outfit_sent = outfit.clone();
                    out.push(ToNet::Outfit(outfit));
                }
                if self.last_send_us.is_none_or(|t| now_us.saturating_sub(t) >= SEND_EVERY_US) {
                    self.last_send_us = Some(now_us);
                    self.states_sent += 1;
                    out.push(ToNet::State(s));
                }
            }
        }
        self.views.clear();
        // A lost initial Pong must not hide peers. Until the clock is ready
        // use the most recent snapshot time without predicting into the future.
        let server_now = self.offset_us.map(|off| (now_us as i64).saturating_add(off).max(0) as u64)
            .or_else(|| self.buffers.values().filter_map(|b| b.newest_time()).max())
            .unwrap_or(0);
        let newest = self.buffers.values().filter_map(|b| b.newest_time()).max();
        let sample_clock = if self.offset_us.is_some() {
            self.playback.advance(now_us,server_now,newest)
        } else { server_now };
        let mut drivers = [None;4];
        if let (Some(id),Some(local)) = (self.player_id,self.local) {
            if let Some(slot) = drivers.get_mut(id as usize) {
                *slot = local.vehicle.filter(|v|v.seat==0).map(|v|(v,SampleKind::Interpolated));
            }
        }
        let mut samples = Vec::with_capacity(self.buffers.len());
        for (&id, buf) in self.buffers.iter_mut() {
            let Some((mut state,kind)) = buf.sample(sample_clock) else { continue };
            let stamp=buf.newest_time().unwrap_or(0);
            let age=server_now.saturating_sub(stamp);
            self.corrections.entry(id).or_default().apply(&mut state,kind,stamp,sample_clock);
            if age <= 750_000 {
                if let Some(slot) = drivers.get_mut(id as usize) {
                    *slot = state.vehicle.filter(|v|v.seat==0).map(|v|(v,kind));
                }
            }
            samples.push((id,state,kind,age));
        }
        for (id,mut state,mut kind,age) in samples {
            if age <= 750_000 {
                if let Some(car_kind)=align_rendered_ride(&mut state,&drivers) {
                    // The game stops vehicles marked Frozen. The driver owns
                    // motion while the passenger's seat is still current.
                    kind=car_kind;
                }
            }
            let head = [state.pos[0], state.pos[1], state.pos[2] + TAG_HEIGHT];
            let (dist, screen, tag, side) = match &self.camera {
                Some(c) => (c.distance(state.pos), c.project(state.pos), c.project(head), side_of(c, state.pos)),
                None => (f64::NAN, None, None, 0.5),
            };
            let name = self.names.get(&id).cloned().unwrap_or_else(|| format!("#{id}"));
            self.views.push(GhostView { id, name, state, kind, dist, screen, tag, side });
        }
        if self.puppets_on {
            for v in &self.views {
                let id = match self.puppets.get(&v.id) {
                    Some(&p) => p,
                    None => {
                        if self.puppet_retry_us.get(&v.id).is_some_and(|&t| now_us < t) {
                            continue;
                        }
                        match game.puppet_create(v.state.model) {
                            Some(p) => {
                                self.puppets.insert(v.id, p);
                                p
                            }
                            None => {
                                self.puppet_retry_us.insert(v.id, now_us + PUPPET_RETRY_US);
                                continue;
                            }
                        }
                    }
                };
                game.puppet_apply(id, &v.state, dt);
            }
        }
        out
    }

    /// Remote players that have a puppet now.
    pub fn puppet_count(&self) -> usize {
        self.puppets.len()
    }

    /// The local player's state as a senchmp-bot path line (`t x y z heading move`), for recording a
    /// real walk that follows the ground (`SENCHMP_RECORD_PATH`). `None` outside the world.
    pub fn path_line(&self, t_s: f64) -> Option<String> {
        let l = self.local.filter(|_| self.in_world)?;
        Some(format!("{t_s:.2} {:.3} {:.3} {:.3} {:.4} {}", l.pos[0], l.pos[1], l.pos[2], l.heading, l.move_mode as u8))
    }

    /// The overlay's one-line HUD.
    pub fn hud(&self, version: &str) -> String {
        let mut s = format!("Sench MP {version} | {}", self.phase.name());
        if let Some(p) = self.player_id {
            let others = self.names.keys().filter(|&&id| id != p).count();
            let _ = write!(s, " as #{p} | {others} other{}", if others == 1 { "" } else { "s" });
        }
        if let Some(r) = self.rtt_us {
            let _ = write!(s, " | {:.0} ms", r as f64 / 1000.0);
        }
        s
    }

    /// One log line on where things stand.
    pub fn summary(&self) -> String {
        let mut s = format!(
            "{}{}, in world {}, sent {}, snapshots {}, rtt {}",
            self.phase.name(),
            self.player_id.map(|p| format!(" as #{p}")).unwrap_or_default(),
            self.in_world,
            self.states_sent,
            self.snapshots,
            self.rtt_us.map(|r| format!("{:.1} ms", r as f64 / 1000.0)).unwrap_or("-".into())
        );
        if let Some(l) = &self.local {
            let _ = write!(s, ", me at ({:.1}, {:.1}, {:.1}) heading {:.0} deg", l.pos[0], l.pos[1], l.pos[2], l.heading.to_degrees());
        }
        if self.shots_dropped > 0 {
            let _ = write!(s, ", local shots dropped {}", self.shots_dropped);
        }
        if self.hits_sent + self.hits_taken + self.hits_dropped > 0 {
            let _ = write!(
                s,
                ", hits sent {} taken {} (damage {}) dropped {}",
                self.hits_sent, self.hits_taken, self.damage_taken, self.hits_dropped
            );
        }
        if self.ambient.on {
            let a = &self.ambient;
            let _ = write!(s, ", ambient host #{} (sent {} in {} reports, received {})", a.host, a.entities_sent, a.reports_sent, a.entities_received);
            let _ = write!(s, ", ped outfits sent {} received {}", a.outfits_sent, a.outfits_received);
        }
        for v in &self.views {
            let _ = write!(
                s,
                "; {} at ({:.1}, {:.1}, {:.1}) {:.1} m {:?} screen {}",
                v.name,
                v.state.pos[0],
                v.state.pos[1],
                v.state.pos[2],
                v.dist,
                v.kind,
                v.screen.map(|p| format!("({:.3}, {:.3})", p[0], p[1])).unwrap_or("behind".into())
            );
        }
        s
    }

    /// The status file for the runner (JSON, written by the entry thread about once a second).
    pub fn status_json(&self, version: &str, budget: Option<&super::budget::BudgetReport>) -> String {
        let mut j = format!(
            "{{\"senchmp\":\"{version}\",\"phase\":\"{}\",\"player_id\":{},\"in_world\":{},\"states_sent\":{},\"snapshots\":{},\"rtt_ms\":{}",
            self.phase.name(),
            self.player_id.map_or("null".into(), |p| p.to_string()),
            self.in_world,
            self.states_sent,
            self.snapshots,
            self.rtt_us.map_or("null".into(), |r| format!("{:.2}", r as f64 / 1000.0)),
        );
        if let Some(r) = &self.refused {
            let _ = write!(j, ",\"refused\":\"{}\"", esc(r));
        }
        match &self.local {
            Some(l) => {
                let _ = write!(j, ",\"me\":[{:.2},{:.2},{:.2}]", l.pos[0], l.pos[1], l.pos[2]);
            }
            None => j.push_str(",\"me\":null"),
        }
        j.push_str(",\"ghosts\":[");
        for (i, v) in self.views.iter().enumerate() {
            if i > 0 {
                j.push(',');
            }
            let _ = write!(
                j,
                "{{\"id\":{},\"name\":\"{}\",\"pos\":[{:.2},{:.2},{:.2}],\"dist\":{},\"kind\":\"{:?}\",\"screen\":{}}}",
                v.id,
                esc(&v.name),
                v.state.pos[0],
                v.state.pos[1],
                v.state.pos[2],
                if v.dist.is_finite() { format!("{:.2}", v.dist) } else { "null".into() },
                v.kind,
                v.screen.map_or("null".into(), |p| format!("[{:.4},{:.4}]", p[0], p[1]))
            );
        }
        j.push(']');
        if self.puppets_on {
            j.push_str(",\"puppets\":[");
            for (i, l) in self.puppet_lines.iter().enumerate() {
                if i > 0 {
                    j.push(',');
                }
                let _ = write!(j, "\"{}\"", esc(l));
            }
            j.push(']');
        }
        if let Some(b) = budget {
            let _ = write!(j, ",\"budget\":{{\"ticks\":{},\"avg_us\":{:.1},\"max_us\":{:.1},\"over\":{}}}", b.ticks, b.avg_us, b.max_us, b.over);
        }
        j.push('}');
        j
    }
}

fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            c if (c as u32) < 0x20 => {
                let _ = write!(o, "\\u{:04x}", c as u32);
            }
            c => o.push(c),
        }
    }
    o
}

/// Most local shots sent per tick (B103); a tick is 16-50 ms, so this only bites on a backlog.
pub const MAX_SHOTS_PER_TICK: usize = 16;

/// B105: queues `shots` as `ToNet::Shot` when `send`, at most [`MAX_SHOTS_PER_TICK`]. Returns how many
/// were dropped.
fn queue_shots(shots: Vec<([f64; 3], [f32; 3], u32)>, send: bool, out: &mut Vec<ToNet>) -> u64 {
    let n = shots.len();
    if !send {
        return n as u64;
    }
    let keep = n.min(MAX_SHOTS_PER_TICK);
    out.extend(shots.into_iter().take(keep).map(|(origin, dir, weapon)| ToNet::Shot { origin, dir, weapon }));
    (n - keep) as u64
}

/// B108: most hits sent per tick (the server allows 20/s, burst 30), and most kept for the game.
pub const MAX_HITS_PER_TICK: usize = 16;
const MAX_REMOTE_HITS: usize = 64;

/// B108: queues `hits` as `ToNet::Hit` when joined as `me`, at most [`MAX_HITS_PER_TICK`]; hits on
/// ourselves or with no damage are dropped. Returns how many were dropped.
fn queue_hits(hits: Vec<(u8, u16)>, me: Option<u8>, out: &mut Vec<ToNet>) -> u64 {
    let n = hits.len();
    let Some(me) = me else { return n as u64 };
    let before = out.len();
    out.extend(
        hits.into_iter()
            .filter(|&(target, damage)| target != me && target != 0 && damage > 0)
            .take(MAX_HITS_PER_TICK)
            .map(|(target, damage)| ToNet::Hit { target, damage }),
    );
    (n - (out.len() - before)) as u64
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::mock::MockGame;

    fn at(x: f64, y: f64) -> PlayerState {
        PlayerState { pos: [x, y, 0.0], ..Default::default() }
    }

    #[test]
    fn join_alerts_count_the_local_player_and_ignore_duplicate_joins() {
        let mut session = Session::new();
        session.on_net(FromNet::Joined { player_id: 1, players: vec![(2, "already here".into())] });
        let join = Event::Join { id: 3, name: "bot1".into() };
        session.on_net(FromNet::Event(join.clone()));
        session.on_net(FromNet::Event(join));
        assert_eq!(session.join_alerts, [
            "Connected  |  2/16 players",
            "bot1 connected  |  3/16 players",
        ]);
    }

    #[test]
    fn nothing_goes_out_before_joining_or_outside_the_world() {
        let mut s = Session::new();
        let mut g = MockGame::new();
        assert!(s.tick(&mut g, 0).is_empty());
        s.on_net(FromNet::Joined { player_id: 1, players: vec![] });
        let mut l = MockGame::loading();
        assert!(s.tick(&mut l, 1_000_000).is_empty());
        assert!(!s.in_world);
    }

    #[test]
    fn state_goes_out_at_20_hz() {
        let mut s = Session::new();
        let mut g = MockGame::new();
        s.on_net(FromNet::Joined { player_id: 1, players: vec![(2, "bot".into())] });
        let mut sent = 0;
        for f in 0..60u64 {
            g.advance(1.0 / 60.0);
            sent += s.tick(&mut g, f * 16_667).iter().filter(|m| matches!(m, ToNet::State(_))).count();
        }
        assert!((19..=21).contains(&sent), "{sent}");
    }

    #[test]
    fn server_clock_event_reaches_the_game_side_with_a_new_count() {
        // B115: Agent A's A100 hook. The only test that writes SERVER_CLOCK, so the count is ours.
        use std::sync::atomic::Ordering::Relaxed;
        let mut s = Session::new();
        let before = crate::game::SERVER_CLOCK.load(Relaxed) >> 16;
        assert_eq!(s.on_net(FromNet::Event(Event::Clock { minutes: 1439 })), None);
        let v = crate::game::SERVER_CLOCK.load(Relaxed);
        assert_eq!((v >> 16, v & 0xffff), (before + 1, 1439));
        // A bad value from a newer/buggy server stays a valid time of day.
        s.on_net(FromNet::Event(Event::Clock { minutes: 1440 + 5 }));
        let v = crate::game::SERVER_CLOCK.load(Relaxed);
        assert_eq!((v >> 16, v & 0xffff), (before + 2, 5));
    }

    #[test]
    fn cutscene_positions_are_not_interpolated_into_free_roam() {
        let mut s=Session::new();
        s.on_net(FromNet::Joined{player_id:1,players:vec![(2,"peer".into())]});
        let scene=|scene| FromNet::Event(Event::Mission{id:2,active:true,scene,points:vec![]});
        s.on_net(FromNet::Snapshot(vec![(2,1,at(1.,0.))]));
        s.on_net(scene(true));
        s.on_net(FromNet::Snapshot(vec![(2,2,at(900.,0.))]));
        assert!(!s.buffers.contains_key(&2));
        s.on_net(scene(false));
        s.on_net(FromNet::Snapshot(vec![(2,3,at(2.,0.))]));
        assert_eq!(s.buffers[&2].len(),1);
        s.on_net(scene(true));
        s.scenes.insert(2,std::time::Instant::now()-std::time::Duration::from_secs(7));
        s.on_net(FromNet::Snapshot(vec![(2,4,at(3.,0.))]));
        assert_eq!(s.buffers[&2].len(),1);
    }

    #[test]
    fn ghosts_are_interpolated_named_projected_and_leave() {
        let mut s = Session::new();
        let mut g = MockGame::new();
        s.on_net(FromNet::Joined { player_id: 1, players: vec![(2, "bot".into())] });
        // Server clock = ours + 1 s.
        s.on_net(FromNet::Clock { offset_us: 1_000_000, rtt_us: 2_000 });
        let me = g.local_state().unwrap().pos;
        // The bot 10 m in front of the mock's chase camera, moving +x; a snapshot of mine is ignored.
        let ahead = |dx: f64| at(me[0] + dx, me[1] + 10.0);
        s.on_net(FromNet::Snapshot(vec![(2, 1_000_000, ahead(0.0)), (1, 1_000_000, at(0.0, 0.0))]));
        s.on_net(FromNet::Snapshot(vec![(2, 1_050_000, ahead(1.0))]));
        // Local 150 ms → server 1.15 s, drawn 100 ms behind = 1.05 s: the second snapshot.
        s.tick(&mut g, 125_000);
        assert_eq!(s.views.len(), 1);
        let v = &s.views[0];
        assert_eq!((v.id, v.name.as_str()), (2, "bot"));
        assert!((v.state.pos[0] - (me[0] + 0.5)).abs() < 1e-6, "{:?}", v.state.pos);
        assert!(v.dist > 5.0 && v.screen.is_some());
        let tag = v.tag.unwrap();
        assert!(tag[1] < v.screen.unwrap()[1], "tag above the feet");
        assert!(v.side > 0.5, "a bit right of centre: {}", v.side);
        assert_eq!(s.hud("0.0.4"), "Sench MP 0.0.4 | joined as #1 | 1 other | 2 ms");
        let line = s.summary();
        assert!(line.contains("joined as #1") && line.contains("bot at"), "{line}");
        let json = s.status_json("0.0.2", None);
        assert!(json.contains("\"phase\":\"joined\"") && json.contains("\"name\":\"bot\""), "{json}");
        s.on_net(FromNet::Event(Event::Leave { id: 2 }));
        s.tick(&mut g, 200_000);
        assert!(s.views.is_empty());
    }

    #[test]
    fn side_works_behind_the_camera() {
        let g = MockGame::new();
        let cam = g.camera().unwrap();
        // The mock camera looks along +y from (0, -5, 2): +x is to the right.
        assert!(side_of(&cam, [3.0, 5.0, 0.0]) > 0.5);
        assert!(side_of(&cam, [-3.0, 5.0, 0.0]) < 0.5);
        assert!(cam.project([3.0, -20.0, 0.0]).is_none());
        assert!(side_of(&cam, [3.0, -20.0, 0.0]) > 0.5, "behind and to the right");
        assert!(side_of(&cam, [-3.0, -20.0, 0.0]) < 0.5);
    }

    #[test]
    fn first_snapshot_visible_without_pong_and_third_driver_aligns_after_jitter() {
        let mut s = Session::new();
        let mut g = MockGame::new();
        s.on_net(FromNet::Joined {player_id:1,players:vec![(2,"rider".into()),(3,"driver".into())]});
        let mut passenger=at(1.,10.);
        let mut driver=at(8.,10.);
        let mut car=senchmp_proto::VehicleState{model:7,seat:2,pos:[0.,10.,0.],..Default::default()};
        passenger.set_vehicle(Some(car));
        passenger.bind_driver(3);
        car.pos[0]=8.;
        car.seat=0;
        car.vel=[20.,0.,0.];
        driver.set_vehicle(Some(car));
        s.on_net(FromNet::Snapshot(vec![(2,100_000,passenger),(3,200_000,driver)]));
        s.tick(&mut g,4_000_000);
        assert_eq!(s.views.len(),2);
        let rider=s.views.iter().find(|v|v.id==2).unwrap().state;
        assert_eq!(rider.driver(),3);
        assert_eq!(rider.vehicle.unwrap().seat,2);
        assert_eq!(rider.pos[0],9.);
        s.on_net(FromNet::Clock{offset_us:-3_750_000,rtt_us:40_000});
        s.tick(&mut g,4_100_000);
        let vehicles:Vec<_>=s.views.iter().map(|v|v.state.vehicle.unwrap()).collect();
        assert_eq!(vehicles[0].pos,vehicles[1].pos);
        assert_eq!(vehicles[0].vel,vehicles[1].vel);
    }

    #[test]
    fn only_a_live_driver_can_carry_a_temporarily_frozen_passenger() {
        let mut s=Session::new();
        let mut g=MockGame::new();
        s.on_net(FromNet::Joined{player_id:1,players:vec![(2,"driver".into()),(3,"rider".into())]});
        s.on_net(FromNet::Clock{offset_us:0,rtt_us:40_000});
        let mut car=senchmp_proto::VehicleState{model:8,seat:0,vel:[10.,0.,0.],..Default::default()};
        let mut driver=at(0.,0.);
        driver.set_vehicle(Some(car));
        let mut rider=at(0.,0.);
        car.seat=2;
        rider.set_vehicle(Some(car));
        rider.bind_driver(2);
        s.on_net(FromNet::Snapshot(vec![(2,500_000,driver),(3,100_000,rider)]));
        s.tick(&mut g,600_000);
        let view=s.views.iter().find(|p|p.id==3).unwrap();
        assert_ne!(view.kind,SampleKind::Frozen);
        assert_eq!(view.state.vehicle.unwrap().vel,[10.,0.,0.]);
        s.on_net(FromNet::Snapshot(vec![(3,900_000,rider)]));
        s.tick(&mut g,1_000_000);
        let view=s.views.iter().find(|p|p.id==3).unwrap();
        assert_eq!(view.kind,SampleKind::Frozen);
        assert_eq!(view.state.vehicle.unwrap().vel,[0.;3]);
    }

    #[test]
    fn puppets_follow_ghosts_only_when_on() {
        use crate::core::mock::Call;
        let mut s = Session::new();
        let mut g = MockGame::new();
        s.on_net(FromNet::Joined { player_id: 1, players: vec![(2, "bot".into())] });
        s.on_net(FromNet::Clock { offset_us: 0, rtt_us: 1 });
        s.on_net(FromNet::Snapshot(vec![(2, 0, at(0.0, 10.0))]));
        s.tick(&mut g, 200_000);
        assert_eq!(s.views.len(), 1);
        assert!(g.take_calls().iter().all(|c| !matches!(c, Call::PuppetCreate { .. })), "off by default");
        s.puppets_on = true;
        s.tick(&mut g, 216_000);
        s.tick(&mut g, 232_000);
        let calls = g.take_calls();
        assert_eq!(calls.iter().filter(|c| matches!(c, Call::PuppetCreate { .. })).count(), 1, "{calls:?}");
        assert_eq!(calls.iter().filter(|c| matches!(c, Call::PuppetApply { .. })).count(), 2, "{calls:?}");
        assert_eq!(s.puppet_count(), 1);
        s.on_net(FromNet::Event(Event::Leave { id: 2 }));
        s.tick(&mut g, 248_000);
        assert!(g.take_calls().iter().any(|c| matches!(c, Call::PuppetRemove { .. })));
        assert_eq!(s.puppet_count(), 0);
    }

    #[test]
    fn reconnect_replaces_the_body_even_when_the_slot_is_reused_in_one_tick() {
        use crate::core::mock::Call;
        let mut s = Session::new();
        s.puppets_on = true;
        let mut game = MockGame::new();
        for n in 0..2 {
            s.on_net(FromNet::Joined {player_id:1,players:vec![(2,format!("peer{n}"))]});
            s.on_net(FromNet::Clock {offset_us:0,rtt_us:100});
            s.on_net(FromNet::Snapshot(vec![(2,0,at(0.,10.))]));
            s.tick(&mut game,200_000+n*20_000);
            assert_eq!(s.puppet_count(),1);
            let calls = game.take_calls();
            assert_eq!(calls.iter().filter(|c|matches!(c,Call::PuppetCreate{..})).count(),1);
            if n==0 {
                s.on_net(FromNet::Reconnecting(1));
                assert_eq!(s.phase,Phase::Connecting);
                assert!(s.player_id.is_none() && s.rtt_us.is_none() && s.views.is_empty());
            } else {
                assert_eq!(calls.iter().filter(|c|matches!(c,Call::PuppetRemove{..})).count(),1);
            }
        }
    }

    #[test]
    fn delayed_snapshot_cannot_resurrect_a_departed_player() {
        let mut s=Session::new();
        s.on_net(FromNet::Joined{player_id:1,players:vec![(2,"peer".into())]});
        s.on_net(FromNet::Event(Event::Leave{id:2}));
        s.on_net(FromNet::Snapshot(vec![(2,10,at(1.,2.))]));
        assert!(!s.buffers.contains_key(&2));
        s.on_net(FromNet::Event(Event::Join{id:2,name:"new".into()}));
        s.on_net(FromNet::Snapshot(vec![(2,20,at(3.,4.))]));
        assert!(s.buffers.contains_key(&2));
    }

    #[test]
    fn refused_and_closed() {
        let mut s = Session::new();
        s.on_net(FromNet::Refused { reason: RefuseReason::Password, text: "no".into() });
        assert_eq!(s.phase, Phase::Refused);
        assert!(s.status_json("v", None).contains("\"refused\":\"Password: no\""));
        s.on_net(FromNet::Closed);
        assert_eq!(s.phase, Phase::Closed);
    }

    #[test]
    fn json_escapes() {
        assert_eq!(esc("a\"b\\c\n"), "a\\\"b\\\\c\\u000a");
    }

    #[test]
    fn local_shots_go_out_only_when_joined_and_capped() {
        let shot = ([1.0, 2.0, 3.0], [0.0, 1.0, 0.0], 7u32);
        let mut out = Vec::new();
        assert_eq!(queue_shots(vec![shot; 3], false, &mut out), 3, "not joined: all dropped");
        assert!(out.is_empty());
        assert_eq!(queue_shots(vec![shot; 2], true, &mut out), 0);
        assert_eq!(out.len(), 2);
        assert!(matches!(out[0], ToNet::Shot { weapon: 7, .. }));
        out.clear();
        assert_eq!(queue_shots(vec![shot; MAX_SHOTS_PER_TICK + 4], true, &mut out), 4, "backlog over the cap");
        assert_eq!(out.len(), MAX_SHOTS_PER_TICK);
    }

    #[test]
    fn local_hits_go_out_only_when_joined_skip_self_and_are_capped() {
        let mut out = Vec::new();
        assert_eq!(queue_hits(vec![(2, 30); 3], None, &mut out), 3, "not joined: all dropped");
        assert!(out.is_empty());
        assert_eq!(queue_hits(vec![(2, 30), (1, 30), (3, 0), (0, 5), (4, 12)], Some(1), &mut out), 3, "self, zero damage, id 0");
        assert_eq!(out, vec![ToNet::Hit { target: 2, damage: 30 }, ToNet::Hit { target: 4, damage: 12 }]);
        out.clear();
        assert_eq!(queue_hits(vec![(2, 1); MAX_HITS_PER_TICK + 5], Some(1), &mut out), 5, "backlog over the cap");
        assert_eq!(out.len(), MAX_HITS_PER_TICK);
    }

    #[test]
    fn hits_on_us_reach_the_game() {
        let mut s = Session::new();
        s.on_net(FromNet::Joined { player_id: 1, players: vec![(2, "shooter".into())] });
        crate::game::REMOTE_HITS.lock().unwrap().clear();
        s.on_net(FromNet::Event(Event::Hit { id: 2, target: 1, damage: 40 }));
        s.on_net(FromNet::Event(Event::Hit { id: 2, target: 1, damage: 25 }));
        assert_eq!((s.hits_taken, s.damage_taken), (2, 65));
        let q: Vec<(u8, u16)> = std::mem::take(&mut *crate::game::REMOTE_HITS.lock().unwrap());
        assert_eq!(q, vec![(2, 40), (2, 25)]);
        assert!(s.summary().contains("hits sent 0 taken 2 (damage 65) dropped 0"));
    }

    fn car(key: u16) -> AmbientEntity {
        AmbientEntity { key, rot: [0.0, 0.0, 0.0, 1.0], ..Default::default() }
    }

    /// B111: the ambient outfit queues are process-wide statics; tests that touch them take turns.
    static AMBIENT_STATICS: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn ambient_outfits_go_out_as_host_and_reach_the_game_after_a_host_change() {
        let _turn = AMBIENT_STATICS.lock().unwrap_or_else(|e| e.into_inner());
        crate::game::AMBIENT_OUTFITS_IN.lock().unwrap().clear();
        let mut s = Session::new();
        s.ambient.on = true;
        let mut g = MockGame::new();
        s.on_net(FromNet::Joined { player_id: 1, players: vec![] });
        s.on_net(FromNet::Event(Event::AmbientHost { id: 1 }));
        crate::game::AMBIENT_OUTFITS_OUT.lock().unwrap().extend((0..10u16).map(|k| (k, vec![[k as u32, 0]])));
        let sent = |out: &[ToNet]| out.iter().filter(|m| matches!(m, ToNet::AmbientOutfit { .. })).count();
        assert_eq!(sent(&s.tick(&mut g, 10_000)), MAX_AMBIENT_OUTFITS_PER_TICK, "a few per tick");
        assert_eq!(sent(&s.tick(&mut g, 20_000)), 2, "then the rest");
        // #2 takes over, and its first outfits arrive in the same batch as the AmbientHost event.
        s.on_net(FromNet::Event(Event::AmbientHost { id: 2 }));
        s.on_net(FromNet::Event(Event::AmbientOutfit { key: 7, items: vec![[1, 2]] }));
        crate::game::AMBIENT_OUTFITS_IN.lock().unwrap().insert(99, vec![]); // stale, from host #1's time
        s.tick(&mut g, 30_000);
        let inn = crate::game::AMBIENT_OUTFITS_IN.lock().unwrap().clone();
        assert_eq!(inn.get(&7), Some(&vec![[1, 2]]), "{inn:?}");
        assert!(s.summary().contains("ped outfits sent 10 received 1"), "{}", s.summary());
        // Not the host: our game's captures aren't sent.
        crate::game::AMBIENT_OUTFITS_OUT.lock().unwrap().push((3, vec![]));
        assert_eq!(sent(&s.tick(&mut g, 40_000)), 0);
        crate::game::AMBIENT_OUTFITS_OUT.lock().unwrap().clear();
        crate::game::AMBIENT_OUTFITS_IN.lock().unwrap().clear();
    }

    #[test]
    fn object_backlog_cannot_undo_live_loot_or_merge_adjacent_cases() {
        let mut q = Vec::new();
        for state in [2,1,1] { merge_object(&mut q, 7, [0.;3], state); }
        merge_object(&mut q, 7, [0.2,0.,0.], 1);
        merge_object(&mut q, 8, [0.;3], 2);
        assert_eq!(q, vec![(7,[0.;3],3),(7,[0.2,0.,0.],1),(8,[0.;3],2)]);
    }

    #[test]
    fn ambient_host_offers_once_reports_at_10_hz_and_hears_handover() {
        let _turn = AMBIENT_STATICS.lock().unwrap_or_else(|e| e.into_inner());
        use crate::core::mock::Call;
        let mut s = Session::new();
        s.ambient.on = true;
        let mut g = MockGame::new();
        g.ambient = (0..MAX_AMBIENT_REPORT as u16 + 24).map(car).collect();
        assert!(!s.tick(&mut g, 0).iter().any(|m| matches!(m, ToNet::AmbientOffer(_))), "not joined yet");
        s.on_net(FromNet::Joined { player_id: 1, players: vec![] });
        let out = s.tick(&mut g, 10_000);
        assert_eq!(out.iter().filter(|m| matches!(m, ToNet::AmbientOffer(true))).count(), 1);
        assert!(!s.tick(&mut g, 20_000).iter().any(|m| matches!(m, ToNet::AmbientOffer(_))), "once per join");
        // The server picks us.
        s.on_net(FromNet::Event(Event::AmbientHost { id: 1 }));
        let mut reports = 0;
        for t in (100_000..1_100_000).step_by(16_000) {
            for m in s.tick(&mut g, t) {
                if let ToNet::Ambient(v) = m {
                    assert_eq!(v.len(), MAX_AMBIENT_REPORT, "capped");
                    reports += 1;
                }
            }
        }
        assert_eq!(reports, 9, "every 100 ms, on a 16 ms tick: 9 in 1 s");
        assert!(g.calls.contains(&Call::AmbientHost { host: 1, is_me: true }));
        // Handover to #2: we stop reporting and pass #2's relays to the game.
        s.on_net(FromNet::Event(Event::AmbientHost { id: 2 }));
        s.on_net(FromNet::Ambient { server_time_us: 5, entities: vec![car(1), car(2)] });
        let out = s.tick(&mut g, 2_000_000);
        assert!(!out.iter().any(|m| matches!(m, ToNet::Ambient(_))));
        assert!(g.calls.contains(&Call::AmbientHost { host: 2, is_me: false }));
        assert_eq!(g.ambient_seen.len(), 2);
        // A new session: offer again, host unknown until the server says.
        s.on_net(FromNet::Joined { player_id: 3, players: vec![] });
        let out = s.tick(&mut g, 2_100_000);
        assert!(out.iter().any(|m| matches!(m, ToNet::AmbientOffer(true))));
        assert!(g.calls.ends_with(&[Call::AmbientHost { host: 0, is_me: false }]));
    }

    #[test]
    fn ambient_off_sends_nothing_and_ignores_relays() {
        let mut s = Session::new();
        let mut g = MockGame::new();
        g.ambient = vec![car(1)];
        s.on_net(FromNet::Joined { player_id: 1, players: vec![] });
        s.on_net(FromNet::Event(Event::AmbientHost { id: 1 }));
        s.on_net(FromNet::Ambient { server_time_us: 1, entities: vec![car(2)] });
        for t in (0..1_000_000).step_by(16_000) {
            assert!(!s.tick(&mut g, t).iter().any(|m| matches!(m, ToNet::Ambient(_) | ToNet::AmbientOffer(_))));
        }
        assert!(g.ambient_seen.is_empty());
    }
}
