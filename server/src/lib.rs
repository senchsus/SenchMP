//! senchmp-server: UDP relay and session owner (docs/protocol.md "Server rules"). Owner: Agent B (B91).
//!
//! [`Server`] does no I/O and reads no clock: `handle` takes one packet, `tick` runs the 20 Hz
//! relay, and both return the packets to send. `main.rs` wires it to a socket.

pub mod ambient;
pub mod combat;
pub mod config;
pub mod pvp;
pub mod record;
mod trio;

/// Oldest 0.0.x client this server accepts (0.0.33: Outfit event; 0.0.35: shooter id in Shot/Hit, B98;
/// 0.0.47: vehicle colours in PlayerState, B102; 0.0.50: aim direction in PlayerState, B117; 0.0.62: VehicleStatus health on the title's 0..1 scale, a 0.0.61
/// client sets every car copy to health 0; 0.0.63: vehicle presets in the ambient rot slots, AmbientCombat, Wanted;
/// 0.0.64: outfit lists end with outfit asset references and NPC copies are dressed from those alone, a wanted
/// player hosts its area: a 0.0.63 client next to 0.0.64 ones would dress and host differently;
/// 0.0.68: AmbientKill carries hits (how >= 0x80), which a host before 0.0.68 would take for a death).
/// Applies once the
/// server itself is at least this version.
pub const MIN_PATCH_0_0: u16 = 69;
/// A123: most world object states kept for joiners (B124: the least recently reported goes first).
pub const MAX_OBJECTS: usize = 2000;
/// A123: object states a joiner (or a restarted client) gets: the newest this many, through its paced backlog (B124).
pub const JOIN_OBJECTS: usize = 300;

use std::collections::hash_map::RandomState;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::hash::{BuildHasher, Hasher};
use std::net::SocketAddr;

use senchmp_net::proto::{password_hash, Event, Message, MAX_AMBIENT_PER_MSG, Packet, PlayerState, RefuseReason, SnapshotEntry, MAX_NAME};
use senchmp_net::{raw, Connection};

pub use config::Config;

/// Relay rate (docs/protocol.md: Welcome tick rate 20).
pub const TICK_RATE: u8 = 20;
pub const TICK_US: u64 = 1_000_000 / TICK_RATE as u64;
/// A player silent this long is dropped with Leave.
pub const PLAYER_TIMEOUT_US: u64 = 10_000_000;
/// Keep the session slot longer than the responsibility for streaming a street.
const WORLD_SILENCE_US: u64 = 2_000_000;
/// B106: a Hello under a joined player's name, from that player's IP, replaces that player once it has
/// been silent this long (a restarted client); a live player's name stays taken.
pub const TAKEOVER_SILENT_US: u64 = 1_000_000;
/// Clock is sent this often.
pub const CLOCK_EVERY_US: u64 = 30_000_000;
/// Most addresses holding a Challenge at once; the oldest is forgotten past this.
const MAX_PENDING: usize = 64;

/// Bye reasons sent by the server.
pub mod bye {
    pub const SHUTDOWN: u8 = 1;
}

struct Player {
    id: u8,
    name: String,
    addr: SocketAddr,
    conn: Connection,
    /// The salt this player answered, so a resent Hello (lost Welcome) is accepted without a
    /// new Challenge.
    salt: [u8; 16],
    last_heard_us: u64,
    /// Newest state and the server time it arrived.
    state: Option<(u64, PlayerState)>,
    shots: combat::Bucket,
    hits: combat::Bucket,
    /// B102: their last outfit (A77), handed to players who join later.
    outfit: Option<Vec<[u32; 2]>>,
    /// B106: who else was in when this session started. A resent Welcome (the first was lost) lists
    /// these, not today's roster: Join/Leave since then are already queued on the same session, so the
    /// current roster plus those events would announce some players twice.
    roster: Vec<(u8, String)>,
    /// B121: the ambient host's ped outfits and vehicle looks for a player who starts following it (up to
    /// 64 + 120 events of up to ~800 bytes). Fed into `conn` a few at a time by `tick` (see
    /// [`BACKLOG_IN_FLIGHT`]), so a chat, shot or hit queued after them waits ~0.2 s, not the ~8 s the whole
    /// backlog takes to drain. A live outfit or look for the same key drops the pending one.
    backlog: VecDeque<Event>,
    /// B121: AmbientCombat and Wanted from this player, rate-limited (see `combat`).
    ambient_combat: combat::Bucket,
    wanted: combat::Bucket,
    /// A123: world object states (broken, looted) this player may report.
    objects: combat::Bucket,
    /// A137: the Sench MP version this player's Hello gave (events newer than it are not sent to it).
    version: [u16; 3],
    /// A137: the PvP state of each player as last sent to this one (id -> (flags, team)).
    surroundings: Surroundings,
    pvp_known: BTreeMap<u8, (u8, u8)>,
}

/// A137: the first version that decodes [`Event::PvpState`].
const PVP_STATE_SINCE: [u16; 3] = [0, 0, 79];
/// A137: how often PvP states are checked for changes (countdowns end on their own).
const PVP_STATE_EVERY_US: u64 = 500_000;

/// B121: a player's join backlog is fed into its connection while fewer reliable events than this wait there.
pub const BACKLOG_IN_FLIGHT: usize = 4;

/// B121: the backlog event `ev` is about the same thing as `live` (an ambient ped outfit or vehicle look by key).
fn same_subject(ev: &Event, live: &Event) -> bool {
    match (ev, live) {
        (Event::AmbientOutfit { key: a, .. }, Event::AmbientOutfit { key: b, .. }) => a == b,
        (Event::VehicleLook { key: a, .. }, Event::VehicleLook { key: b, .. }) => a == b,
        (Event::VehicleStatus { id: 0, key: a, .. }, Event::VehicleStatus { id: 0, key: b, .. }) => a == b,
        _ => false,
    }
}

fn damage_event(key: u16, [doors_open, doors_broken, tyres, windows, body, engine]: [u8; 6]) -> Event {
    Event::VehicleStatus { id: 0, key, doors_open, doors_broken, tyres, windows, body, engine }
}

impl Player {
    /// B121: a live ambient outfit or look: drop a pending backlog copy for the same key (it is older), then send.
    fn send_live(&mut self, ev: Event) {
        self.backlog.retain(|b| !same_subject(b, &ev));
        self.conn.send_event(ev);
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum LogLine {
    Joined { id: u8, name: String, addr: SocketAddr },
    Left { id: u8, name: String, why: &'static str },
    Refused { addr: SocketAddr, reason: RefuseReason, text: String },
    Chat { id: u8, text: String },
    /// A118: player `id` now gets the ambient world from `source` (its own id: it hosts its area; 0: nobody).
    AmbientSource { id: u8, source: u8 },
}

pub struct Server {
    trio: Option<trio::World>,
    cfg: Config,
    version: [u16; 3],
    players: BTreeMap<u8, Player>,
    by_addr: HashMap<SocketAddr, u8>,
    pending: Vec<(SocketAddr, [u8; 16])>,
    last_clock_us: u64,
    /// A137: when PvP states were last checked.
    last_pvp_us: u64,
    /// A139: the first time the server saw (its first tick or packet), for the uptime in status answers.
    started_us: u64,
    /// Things worth a log line, drained by the caller.
    pub log: Vec<LogLine>,
    /// Events the server doesn't relay (Enter/ExitVehicle, and anything only the server sends).
    pub dropped_events: u64,
    /// A113: the weather authority's last report (prev type, next type, blend), for relays and joiners.
    pub weather_now: Option<(u32, u32, f32)>,
    /// A123: world objects reported broken / looted: (model, the place's bits) -> (place, state bits, B124: the
    /// report's number, for dropping the oldest and sending joiners the newest).
    pub objects: std::collections::BTreeMap<(u32, [u32; 3]), ([f32; 3], u8, u64)>,
    objects_seq: u64,
    /// Shots and hits relayed or refused (B98).
    pub combat: combat::CombatStats,
    /// B99: ambient sync (host choice, the host's entities, relay).
    pub ambient: ambient::Ambient,
    rides: trio::RideHistory,
    /// B129: the PvP rule and each player's passive mode (pvp.rs).
    pub pvp: pvp::Pvp,
}

fn random_u64() -> u64 {
    // RandomState is seeded from the OS RNG; good enough for salts and session ids.
    let mut h = RandomState::new().build_hasher();
    h.write_u64(0);
    h.finish()
}

impl Server {
    /// `version` is this server's Sench MP version; clients must match its first two numbers.
    pub fn new(cfg: Config, version: [u16; 3]) -> Self {
        let rule = cfg.pvp;
        Self {
            cfg,
            version,
            trio: None,
            players: BTreeMap::new(),
            by_addr: HashMap::new(),
            pending: Vec::new(),
            last_clock_us: 0,
            last_pvp_us: 0,
            started_us: 0,
            log: Vec::new(),
            dropped_events: 0,
            weather_now: None,
            objects: std::collections::BTreeMap::new(),
            objects_seq: 0,
            combat: combat::CombatStats::default(),
            ambient: ambient::Ambient::default(),
            rides: trio::RideHistory::default(),
            pvp: pvp::Pvp::new(rule),
        }
    }

    pub fn config(&self) -> &Config {
        &self.cfg
    }

    pub fn player_count(&self) -> usize {
        self.players.len()
    }

    pub fn player_names(&self) -> Vec<(u8, String)> {
        self.players.values().map(|p| (p.id, p.name.clone())).collect()
    }

    /// B107: everyone with a state: (id, name, server time it arrived, newest state), for recording.
    pub fn states(&self) -> Vec<(u8, &str, u64, PlayerState)> {
        self.players.values().filter_map(|p| p.state.map(|(t, s)| (p.id, p.name.as_str(), t, s))).collect()
    }

    /// Game-clock minutes since midnight at server time `now_us`.
    pub fn clock_minutes(&self, now_us: u64) -> u16 {
        let mins = self.cfg.clock_start as f64 + now_us as f64 / 1e6 / self.cfg.seconds_per_minute.max(0.001);
        ((mins as u64 % 1440) as u16 + self.trio.as_ref().map_or(0,|w|w.sleep_minutes))%1440
    }

    fn refuse(&mut self, from: SocketAddr, reason: RefuseReason, text: String) -> (Packet, SocketAddr) {
        self.log.push(LogLine::Refused { addr: from, reason, text: text.clone() });
        (raw(Message::Refuse { reason, text }), from)
    }

    /// Takes in one packet from `from` at server time `now_us`.
    pub fn handle(&mut self, p: Packet, from: SocketAddr, now_us: u64) -> Vec<(Packet, SocketAddr)> {
        let mut out = Vec::new();
        if let Message::Hello { name, password_hash: hash, version, exe_sha256 } = &p.msg {
            self.hello(from, name, hash, *version, exe_sha256, now_us, &mut out);
            return out;
        }
        let Some(&id) = self.by_addr.get(&from) else {
            return out; // not joined: only Hello is answered
        };
        let Some(pl) = self.players.get_mut(&id) else { return out };
        if p.header.session != pl.conn.session {
            return out;
        }
        let Some(r) = pl.conn.receive(p) else { return out };
        pl.last_heard_us = now_us;
        match r.msg {
            Message::State { state, .. } if r.newest => pl.state = Some((now_us, state)),
            Message::Ping { t0 } => {
                let pong = pl.conn.build(Message::Pong { t0, t1: now_us });
                out.push((pong, from));
            }
            Message::Bye { .. } => {
                self.remove(id, "bye", now_us);
                return out;
            }
            Message::Ambient { time_us, entities } => {
                if self.cfg.ambient {
                    self.ambient.report(id, &entities, time_us, now_us);
                } else {
                    self.ambient.stats.not_host += 1;
                }
            }
            _ => {}
        }
        for ev in r.events {
            match ev {
                Event::Mission {active,scene,points,..} if self.trio.is_some() => {
                    let world=self.trio.as_mut().unwrap();
                    let event=Event::Mission{id,active,scene,points};
                    if let Some(update) = world.signal(id, event, now_us) {
                        self.broadcast(update, Some(id));
                    }
                }
                Event::Chat { text, .. } => {
                    if let (Some(w),Some(rgb))=(self.trio.as_mut(),text.strip_prefix("/tag ")) {
                        if rgb.len()==6 && rgb.bytes().all(|b|b.is_ascii_hexdigit()) && !w.colors.contains_key(&id) {
                            let value=u32::from_str_radix(rgb,16).unwrap();
                            w.colors.insert(id,value);
                            self.broadcast(Event::Chat{id:0,text:format!("Tag {id} {value:06X}")},None);
                        }
                        continue;
                    }
                    if self.trio.is_some() && (text.starts_with("/sleep ") || text.starts_with("/awake ")) {
                        self.rest_command(id,&text,now_us);
                        continue;
                    }
                    if self.trio.is_some() && (text=="/story" || text.starts_with("/story ")) {
                        self.story_command(id,&text,now_us);
                        continue;
                    }
                    // B129: /passive, /pvp, /team are for the server, not the chat.
                    if text.starts_with('/') {
                        let name = self.players.get(&id).map(|p| p.name.clone()).unwrap_or_default();
                        if let Some(r) = self.pvp.command(&name, &text, now_us) {
                            if let Some(p) = self.players.get_mut(&id) {
                                p.conn.send_event(Event::Chat { id: 0, text: r.to_sender });
                            }
                            if let Some(o) = r.to_others {
                                self.broadcast(Event::Chat { id: 0, text: o }, Some(id));
                            }
                            continue;
                        }
                    }
                    self.log.push(LogLine::Chat { id, text: text.clone() });
                    self.broadcast(Event::Chat { id, text }, Some(id));
                }
                // A77: relayed as is, with the sender's id.
                // B102: and kept for players who join later.
                Event::Outfit { items, .. } => {
                    if let Some(pl) = self.players.get_mut(&id) {
                        pl.outfit = Some(items.clone());
                    }
                    self.broadcast(Event::Outfit { id, items }, Some(id));
                }
                Event::Shot { origin, dir, weapon, .. } => self.shot(id, origin, dir, weapon, now_us),
                Event::Hit { target, damage, .. } => self.hit(id, target, damage, now_us),
                // B99: ignored (host stays 0) while ambient sync is off on this server.
                Event::AmbientOffer { on } if self.cfg.ambient => {
                    let changed = self.ambient.offer(id, on);
                    self.tell_sources(&changed);
                }
                // B111: the host's ped outfits, kept per key and relayed to everyone else.
                Event::AmbientOutfit { key, items } if self.cfg.ambient => {
                    if self.ambient.outfit(id, key, &items) {
                        for to in self.ambient.dependents(id) {
                            if let Some(p) = self.players.get_mut(&to) {
                                p.send_live(Event::AmbientOutfit { key, items: items.clone() });
                            }
                        }
                    }
                }
                // A114: a vehicle's parts. A player's own car (key 0) goes to everyone else under their id;
                // an ambient vehicle (key != 0) only from the ambient host, under id 0.
                Event::VehicleStatus { key, doors_open, doors_broken, tyres, windows, body, engine, .. } => {
                    if key == 0 {
                        self.broadcast(Event::VehicleStatus { id, key, doors_open, doors_broken, tyres, windows, body, engine }, Some(id));
                    } else if self.cfg.ambient && self.ambient.is_host(id) {
                        self.ambient.remember_damage(id, key, [doors_open, doors_broken, tyres, windows, body, engine]);
                        // A118: an ambient vehicle's key means something only to the players following this host.
                        for to in self.ambient.dependents(id) {
                            if let Some(p) = self.players.get_mut(&to) {
                                p.send_live(Event::VehicleStatus { id: 0, key, doors_open, doors_broken, tyres, windows, body, engine });
                            }
                        }
                    }
                }
                // A114: the parts fitted to a vehicle. A player's own car (key 0) goes to everyone else under
                // their id; a host's ambient vehicle goes to its followers under id 0 and is kept for later ones.
                Event::VehicleLook { key, items, .. } => {
                    if key == 0 {
                        self.broadcast(Event::VehicleLook { id, key, items }, Some(id));
                    } else if self.cfg.ambient && self.ambient.look(id, key, &items) {
                        for to in self.ambient.dependents(id) {
                            if let Some(p) = self.players.get_mut(&to) {
                                p.send_live(Event::VehicleLook { id: 0, key, items: items.clone() });
                            }
                        }
                    }
                }
                // A116: a host's armed ped, to the players following that host.
                Event::AmbientCombat { key, weapon, target, flags, shots } if self.cfg.ambient => {
                    use combat::{AMBIENT_COMBAT_BURST, AMBIENT_COMBAT_RATE};
                    // B121: per host, AMBIENT_COMBAT_RATE on average (see combat.rs).
                    let ok = self.ambient.is_host(id)
                        && self.players.get_mut(&id).is_some_and(|p| p.ambient_combat.take(now_us, AMBIENT_COMBAT_RATE, AMBIENT_COMBAT_BURST));
                    if !ok {
                        self.combat.ambient_combat_dropped += 1;
                    } else {
                        for to in self.ambient.dependents(id) {
                            if let Some(p) = self.players.get_mut(&to) {
                                p.conn.send_event(Event::AmbientCombat { key, weapon, target, flags, shots });
                            }
                        }
                    }
                }
                // A116: a player's wanted level, to everyone else under their id.
                Event::Wanted { level, .. } => {
                    use combat::{WANTED_BURST, WANTED_RATE};
                    // B121: a player's wanted level changes a few times a minute; WANTED_RATE caps a looping client.
                    if self.players.get_mut(&id).is_some_and(|p| p.wanted.take(now_us, WANTED_RATE, WANTED_BURST)) {
                        if let Some(world)=&mut self.trio {
                            world.wanted.insert(id,(level.min(6),now_us));
                        }
                        self.broadcast(Event::Wanted { id, level: level.min(6) }, Some(id));
                        // A116: a wanted player hosts its area (see Ambient::set_wanted).
                        if self.cfg.ambient {
                            let changed = self.ambient.set_wanted(id, level.min(6));
                            self.tell_sources(&changed);
                        }
                    } else {
                        self.combat.wanted_dropped += 1;
                    }
                }
                // A123: a world object broke or was looted on a player's game: to everyone else, and kept.
                Event::WorldObject { model, pos, state, .. } => {
                    if self.trio.is_some() && (state&3==0 || pos.iter().any(|v|v.abs()>50000.)) {
                        self.dropped_events+=1;
                        continue;
                    }
                    if pos.iter().all(|c| c.is_finite()) && self.players.get_mut(&id).is_some_and(|p| p.objects.take(now_us, combat::OBJECT_RATE, combat::OBJECT_BURST)) {
                        let key = (model, pos.map(f32::to_bits));
                        let key = if self.trio.is_some() {
                            // Match the client's 12 cm tolerance without merging adjacent cases.
                            self.objects.range((model,[0;3])..=(model,[u32::MAX;3]))
                                .filter_map(|(k,(at,_,_))| {
                                    let d=(at[0]-pos[0]).powi(2)+(at[1]-pos[1]).powi(2)+(at[2]-pos[2]).powi(2);
                                    (d<0.12*0.12).then_some((*k,d))
                                }).min_by(|a,b|a.1.total_cmp(&b.1)).map_or(key,|x|x.0)
                        } else {key};
                        // Validate before setting the permanent loot bit. A distant
                        // report must not prevent a later legitimate collection.
                        let mut state = state;
                        if self.trio.is_some() && state & 2 != 0 {
                            let at = self.objects.get(&key).map_or(pos, |entry| entry.0);
                            if !self.can_loot(id, at, now_us) {
                                state &= !2;
                                self.dropped_events += 1;
                                if state & 3 == 0 { continue; }
                            }
                        }
                        let s = self.objects.entry(key).or_insert((pos, 0, 0));
                        let old=s.1;
                        s.1 |= state & 3;
                        let merged=s.1;
                        let canonical=s.0;
                        if self.trio.is_some() && old==merged {continue;}
                        self.objects_seq += 1;
                        s.2 = self.objects_seq;
                        // B124: drop the least recently reported (the map's own order is by model hash, so its
                        // first entry could be the one just added).
                        if self.objects.len() > MAX_OBJECTS {
                            if let Some(old) = self.objects.iter().min_by_key(|(_, v)| v.2).map(|(k, _)| *k) {
                                self.objects.remove(&old);
                            }
                        }
                        if self.trio.is_some() {
                            self.broadcast(Event::WorldObject {id,model,pos:canonical,state:merged},None);
                            if old & 2 == 0 && merged & 2 != 0 {
                                self.on_loot(canonical, now_us);
                            }
                        } else {
                            self.broadcast(Event::WorldObject { id, model, pos, state: state & 3 }, Some(id));
                        }
                    } else {
                        self.dropped_events += 1;
                    }
                }
                // A113: the weather. Every client reports its own; only the authority's counts (the ambient
                // host, else the lowest player id) and goes to everyone else.
                Event::WorldWeather { prev, next, blend } => {
                    let authority = self.weather_authority(now_us);
                    if id == authority && blend.is_finite() {
                        let blend = blend.clamp(0.0, 1.0);
                        self.weather_now = Some((prev, next, blend));
                        self.broadcast(Event::WorldWeather { prev, next, blend }, Some(id));
                    }
                }
                // A110: a player's copy of the host's ped died there: tell the host (only), who kills the ped.
                // P4.7 (0.0.90): how 4, "I threaten store staff": the sender takes its area over (Ambient::rob);
                // nothing goes to the host.
                Event::AmbientKill { how: 4, .. } if self.cfg.ambient => {
                    let changed = self.ambient.rob(id, now_us);
                    self.tell_sources(&changed);
                }
                Event::AmbientKill { key, how } if self.cfg.ambient => {
                    // B119/B120: only for a ped the sender's host holds, rate-limited per player.
                    if let Some(host) = self.ambient.kill(id, key, how, now_us) {
                        if let Some(h) = self.players.get_mut(&host) {
                            // 0.0.87: "threatened" (3) only to a host that knows it; an older one would kill the ped.
                            if how != 3 || h.version >= [0, 0, 87] {
                                h.conn.send_event(Event::AmbientKill { key, how });
                            }
                        }
                    }
                }
                _ => self.dropped_events += 1,
            }
        }
        out
    }

    fn weather_authority(&self, now_us: u64) -> u8 {
        let host = self.ambient.host();
        self.players.values()
            .filter(|p| self.trio.is_none() ||
                (now_us.saturating_sub(p.last_heard_us) < WORLD_SILENCE_US &&
                 !self.ambient.suspended.contains(&p.id)))
            .min_by_key(|p| (p.id != host, p.id))
            .map_or(0, |p| p.id)
    }

    // A replacement connection has lost the same environment as a fresh join.
    fn queue_environment(&self, conn: &mut Connection, joining: u8, now_us: u64) {
        conn.send_event(Event::Clock { minutes: self.clock_minutes(now_us) });
        if self.cfg.weather != 0 {
            conn.send_event(Event::Weather { hash: self.cfg.weather, blend: 1.0 });
        }
        if let Some((prev, next, blend)) = self.weather_now {
            conn.send_event(Event::WorldWeather { prev, next, blend });
        }
        if let Some(world) = &self.trio {
            for (&id, &(level, _)) in &world.wanted {
                if id != joining && level > 0 && self.players.contains_key(&id) {
                    conn.send_event(Event::Wanted { id, level });
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn hello(
        &mut self,
        from: SocketAddr,
        name: &str,
        hash: &[u8; 32],
        version: [u16; 3],
        exe: &[u8; 32],
        now_us: u64,
        out: &mut Vec<(Packet, SocketAddr)>,
    ) {
        // Checks that need no password first, so a wrong build hears why straight away.
        // 0.0.33 added the Outfit event: older clients can't read it, so they're told to update.
        if version[0] == 0 && version[1] == 0 && version[2] < MIN_PATCH_0_0 && self.version == [0, 0, self.version[2]] && self.version[2] >= MIN_PATCH_0_0 {
            let text = format!(
                "this server needs Sench MP 0.0.{MIN_PATCH_0_0} or newer, you have {}.{}.{}: please update",
                version[0], version[1], version[2]
            );
            out.push(self.refuse(from, RefuseReason::WrongVersion, text));
            return;
        }
        if version[0] != self.version[0] || version[1] != self.version[1] {
            let text = format!(
                "server runs Sench MP {}.{}.x, you have {}.{}.{}",
                self.version[0], self.version[1], version[0], version[1], version[2]
            );
            out.push(self.refuse(from, RefuseReason::WrongVersion, text));
            return;
        }
        if let Some(want) = self.cfg.exe_sha256 {
            if *exe != want {
                let text = "your larp.exe differs from the server's (SHA-256)".to_string();
                out.push(self.refuse(from, RefuseReason::WrongBuild, text));
                return;
            }
        }
        let mut joined_salt = [0u8; 16];
        if !self.cfg.password.is_empty() {
            let pending = self.pending.iter().find(|(a, _)| *a == from).map(|(_, s)| *s);
            let salt = pending.or_else(|| self.by_addr.get(&from).map(|id| self.players[id].salt));
            let no_hash = *hash == [0; 32];
            match salt {
                Some(salt) if password_hash(&self.cfg.password, &salt) == *hash => {
                    self.pending.retain(|(a, _)| *a != from);
                    joined_salt = salt;
                }
                // No hash yet and a Challenge is out (it was lost): send the same one again.
                Some(salt) if no_hash && pending.is_some() => {
                    out.push((raw(Message::Challenge { salt }), from));
                    return;
                }
                Some(_) if !no_hash => {
                    self.pending.retain(|(a, _)| *a != from);
                    out.push(self.refuse(from, RefuseReason::Password, "wrong password".into()));
                    return;
                }
                // A new address, or a restarted client at a joined one: new Challenge.
                _ => {
                    let mut salt = [0u8; 16];
                    salt[..8].copy_from_slice(&random_u64().to_le_bytes());
                    salt[8..].copy_from_slice(&random_u64().to_le_bytes());
                    if self.pending.len() >= MAX_PENDING {
                        self.pending.remove(0);
                    }
                    self.pending.push((from, salt));
                    out.push((raw(Message::Challenge { salt }), from));
                    return;
                }
            }
        }

        let name = clean_name(name);
        // Hello from an address already in. If we've heard nothing from it since Welcome, the
        // Welcome was lost: send it again on the same connection. Otherwise the client restarted
        // (or a late copy of its Hello arrived): start a new session, so both ends begin fresh.
        if let Some(&id) = self.by_addr.get(&from) {
            if self.players[&id].name == name || name.is_empty() {
                if self.players[&id].conn.heard_from_peer() {
                    if self.trio.is_some() {
                        self.reset_street_peer(id);
                    }
                    let session = self.new_session();
                    let mut conn = Connection::new(session);
                    self.queue_environment(&mut conn, id, now_us);
                    let mut backlog = self.queue_outfits(&mut conn, id);
                    // B124: a restarted game is a fresh world: its broken and looted objects again.
                    self.prepend_objects(&mut backlog);
                    let roster = self.roster_for(id);
                    let pl = self.players.get_mut(&id).unwrap();
                    pl.conn = conn;
                    pl.roster = roster;
                    pl.backlog = backlog;
                    pl.pvp_known.clear();
                    pl.surroundings = Surroundings::default();
                    if let Some(world)=self.trio.as_mut() {
                        pl.state=None;
                        world.roster_changed(); world.colors.remove(&id); world.forget_signal(id);
                        for (t,ev) in world.signals.values() {
                            if now_us.saturating_sub(*t)<6_000_000 {pl.conn.send_event(ev.clone());}
                        }

                        world.clear_since=None;
                        for text in world.status().into_iter().chain(world.rally_status()) {
                            pl.conn.send_event(Event::Chat{id:0,text});
                        }
                    }
                }
                let pl = self.players.get_mut(&id).unwrap();
                pl.salt = joined_salt;
                pl.last_heard_us = now_us;
                out.push(self.welcome(id, now_us));
                return;
            }
            self.remove(id, "rejoined under a new name", now_us);
        }
        // B106: a client that crashed (larp killed, no Bye) and restarted comes back from a new port under
        // the same name while its old self is still waiting out PLAYER_TIMEOUT_US. Same IP and the old one
        // silent for TAKEOVER_SILENT_US: that's the same player, so the new Hello replaces the old one
        // instead of hearing NameTaken (or Full) for up to 10 s.
        if !name.is_empty() {
            let stale = self.players.values().find(|p| {
                p.name.eq_ignore_ascii_case(&name)
                    && p.addr.ip() == from.ip()
                    && now_us.saturating_sub(p.last_heard_us) >= TAKEOVER_SILENT_US
            });
            if let Some(id) = stale.map(|p| p.id) {
                self.remove(id, "restarted (same name, same IP)", now_us);
            }
        }
        if self.players.len() >= self.cfg.max_players as usize {
            let text = format!("server is full ({} players)", self.cfg.max_players);
            out.push(self.refuse(from, RefuseReason::Full, text));
            return;
        }
        let Some(id) = (1..=u8::MAX).find(|i| !self.players.contains_key(i)) else { return };
        let name = if name.is_empty() { format!("player{id}") } else { name };
        if self.players.values().any(|p| p.name.eq_ignore_ascii_case(&name)) {
            out.push(self.refuse(from, RefuseReason::NameTaken, format!("the name {name:?} is taken")));
            return;
        }
        let session = self.new_session();
        let mut conn = Connection::new(session);
        // What a new player should know, reliably: motd, clock, weather.
        if !self.cfg.motd.is_empty() {
            conn.send_event(Event::Chat { id: 0, text: self.cfg.motd.clone() });
        }
        self.queue_environment(&mut conn, id, now_us);
        // A118: known to ambient sync from now on (it follows the first host until its first State says where
        // it is); queue_outfits tells it.
        if self.cfg.ambient {
            for (p, source) in self.ambient.join(id) {
                self.log.push(LogLine::AmbientSource { id: p, source });
            }
        }
        let mut backlog = self.queue_outfits(&mut conn, id);
        self.prepend_objects(&mut backlog);
        self.broadcast(Event::Join { id, name: name.clone() }, None);
        let roster = self.roster_for(id);
        if let Some(w)=&mut self.trio {w.roster_changed();}
        self.players.insert(id, Player { id, name: name.clone(), addr: from, conn, salt: joined_salt, last_heard_us: now_us, state: None, shots: combat::Bucket::new(combat::SHOT_BURST), hits: combat::Bucket::new(combat::HIT_BURST), outfit: None, roster, backlog, ambient_combat: combat::Bucket::new(combat::AMBIENT_COMBAT_BURST), wanted: combat::Bucket::new(combat::WANTED_BURST), objects: combat::Bucket::new(combat::OBJECT_BURST), version, surroundings: Surroundings::default(), pvp_known: BTreeMap::new() });
        self.by_addr.insert(from, id);
        if let Some(world)=&self.trio {
            for (t,ev) in world.signals.values() {
                if now_us.saturating_sub(*t)<6_000_000 {
                    self.players.get_mut(&id).unwrap().conn.send_event(ev.clone());
                }
            }
            for text in world.status().into_iter().chain(world.rally_status()) {
                self.players.get_mut(&id).unwrap().conn.send_event(Event::Chat{id:0,text});
            }
        }
        self.pvp.join(&name, now_us);
        self.log.push(LogLine::Joined { id, name, addr: from });
        out.push(self.welcome(id, now_us));
    }

    /// B102: the outfits everyone else has sent so far, queued (reliable) on a new or restarted
    /// session of player `id`, so they don't wait for the next 10 s resend. B111: then the ambient host
    /// (restarted sessions too) and, if `id` isn't it, the host's ped outfits for peds still held.
    /// B121: returns the host's outfits and looks as the player's backlog instead of queuing them.
    fn queue_outfits(&self, conn: &mut Connection, id: u8) -> VecDeque<Event> {
        let mut backlog = VecDeque::new();
        for p in self.players.values().filter(|p| p.id != id) {
            if let Some(items) = &p.outfit {
                conn.send_event(Event::Outfit { id: p.id, items: items.clone() });
            }
        }
        let host = self.ambient.source_of(id);
        if host != 0 {
            conn.send_event(Event::AmbientHost { id: host });
            if host != id {
                backlog.extend(self.damage_snapshot(host));
                for (key, items) in self.ambient.outfits_for_joiner(host) {
                    backlog.push_back(Event::AmbientOutfit { key, items });
                }
                for (key, items) in self.ambient.looks_for_joiner(host) {
                    backlog.push_back(Event::VehicleLook { id: 0, key, items });
                }
            }
        }
        backlog
    }

    /// A123/B124: what was broken or looted before a player came (the newest [`JOIN_OBJECTS`], oldest first),
    /// ahead of its backlog. Sent through the paced backlog, not straight into the connection: WorldObject is
    /// an urgent event (it jumps queued bulk), so 300 of them queued at once would hold up every other player's
    /// outfit, chat, shot and hit to this player until they drained.
    fn prepend_objects(&self, backlog: &mut VecDeque<Event>) {
        let mut newest: Vec<_> = self.objects.iter().collect();
        newest.sort_by_key(|(_, v)| std::cmp::Reverse(v.2));
        for ((model, _), (pos, state, _)) in newest.into_iter().take(JOIN_OBJECTS) {
            backlog.push_front(Event::WorldObject { id: 0, model: *model, pos: *pos, state: *state });
        }
    }

    /// A118: tell each player in `changed` (player, its new ambient source) who it gets the world from now
    /// (its own id: it hosts its area), with that host's ped outfits when it starts following one.
    fn tell_sources(&mut self, changed: &[(u8, u8)]) {
        for (id, source) in changed {
            let following = *source != 0 && source != id;
            let damage = if following { self.damage_snapshot(*source) } else { Vec::new() };
            let outfits = if following { self.ambient.outfits_for_joiner(*source) } else { Vec::new() };
            let looks = if following { self.ambient.looks_for_joiner(*source) } else { Vec::new() };
            if let Some(p) = self.players.get_mut(id) {
                p.conn.send_event(Event::AmbientHost { id: *source });
                // B121: a new source makes the old one's keys meaningless, pending ones too. B124: object
                // states name their object by model and place, so they stay.
                p.backlog.retain(|e| matches!(e, Event::WorldObject { .. }));
                p.backlog.extend(damage);
                p.backlog.extend(outfits.into_iter().map(|(key, items)| Event::AmbientOutfit { key, items }));
                p.backlog.extend(looks.into_iter().map(|(key, items)| Event::VehicleLook { id: 0, key, items }));
            }
            self.log.push(LogLine::AmbientSource { id: *id, source: *source });
        }
    }

    fn damage_snapshot(&self, host: u8) -> Vec<Event> {
        self.ambient.damaged_keys(host).into_iter().filter_map(|key| {
            self.ambient.vehicle_damage(host, key).map(|parts| damage_event(key, parts))
        }).collect()
    }

    fn new_session(&self) -> u32 {
        loop {
            let s = random_u64() as u32;
            if s != 0 && self.players.values().all(|p| p.conn.session != s) {
                return s;
            }
        }
    }

    fn roster_for(&self, id: u8) -> Vec<(u8, String)> {
        self.players.values().filter(|p| p.id != id).map(|p| (p.id, p.name.clone())).collect()
    }

    fn welcome(&mut self, id: u8, now_us: u64) -> (Packet, SocketAddr) {
        let pl = self.players.get_mut(&id).unwrap();
        let players = pl.roster.clone();
        let p = pl.conn.build(Message::Welcome { player_id: id, tick_rate: TICK_RATE, server_time_us: now_us, players });
        (p, pl.addr)
    }

    /// Queues a reliable event for every player but `except`.
    fn pos(&self, id: u8) -> Option<[f64; 3]> {
        self.players.get(&id)?.state.map(|(_, s)| s.pos)
    }

    /// B98: relay a shot to the players in range (see `combat`).
    fn shot(&mut self, id: u8, origin: [f64; 3], dir: [f32; 3], weapon: u32, now_us: u64) {
        use combat::*;
        let near_shooter = self.pos(id).is_none_or(|p| dist(p, origin) <= SHOT_ORIGIN_SLACK_M);
        let ok = shot_ok(origin, dir)
            && near_shooter
            && self.players.get_mut(&id).is_some_and(|p| p.shots.take(now_us, SHOT_RATE, SHOT_BURST));
        if !ok {
            self.combat.shots_dropped += 1;
            return;
        }
        self.combat.shots_relayed += 1;
        let ev = Event::Shot { id, origin, dir, weapon };
        for p in self.players.values_mut().filter(|p| p.id != id) {
            if p.state.is_none_or(|(_, s)| dist(s.pos, origin) <= SHOT_RANGE_M) {
                p.conn.send_event(ev.clone());
            }
        }
    }

    /// B98: deliver a shooter-reported hit to its target only (see `combat`).
    fn hit(&mut self, id: u8, target: u8, damage: u16, now_us: u64) {
        use combat::*;
        let in_range = match (self.pos(id), self.pos(target)) {
            (Some(a), Some(b)) => dist(a, b) <= HIT_RANGE_M,
            _ => true,
        };
        let ok = target != id
            && self.players.contains_key(&target)
            && in_range
            && self.players.get_mut(&id).is_some_and(|p| p.hits.take(now_us, HIT_RATE, HIT_BURST));
        if !ok {
            self.combat.hits_dropped += 1;
            return;
        }
        // B129: both players must be PvP-active (rule, passive mode, teams).
        let (shooter, victim) = (self.players[&id].name.clone(), self.players[&target].name.clone());
        if self.pvp.may_damage(&shooter, &victim, now_us).is_err() {
            self.combat.hits_dropped += 1;
            return;
        }
        self.pvp.hurt_someone(&shooter, now_us);
        if damage > DAMAGE_CAP {
            self.combat.damage_capped += 1;
        }
        self.combat.hits_delivered += 1;
        if let Some(t) = self.players.get_mut(&target) {
            t.conn.send_event(Event::Hit { id, target, damage: damage.min(DAMAGE_CAP) });
        }
    }

    /// A137: every player's PvP state, to each player (0.0.79+) that doesn't have it yet or has an older one.
    fn send_pvp_states(&mut self, now_us: u64) {
        let names: Vec<(u8, String)> = self.players.values().map(|p| (p.id, p.name.clone())).collect();
        let states: Vec<(u8, (u8, u8))> = names.iter().map(|(id, name)| (*id, self.pvp.flags(name, now_us))).collect();
        for p in self.players.values_mut().filter(|p| p.version >= PVP_STATE_SINCE) {
            p.pvp_known.retain(|id, _| states.iter().any(|(s, _)| s == id));
            for &(id, st) in &states {
                if p.pvp_known.get(&id) != Some(&st) {
                    p.pvp_known.insert(id, st);
                    p.conn.send_event(Event::PvpState { id, flags: st.0, team: st.1 });
                }
            }
        }
    }

    fn broadcast(&mut self, ev: Event, except: Option<u8>) {
        for p in self.players.values_mut().filter(|p| Some(p.id) != except) {
            p.conn.send_event(ev.clone());
        }
    }

    // A restarted game keeps the network slot but has a new entity pool.
    // Wait for a fresh offer before it can become a traffic authority again.
    fn reset_street_peer(&mut self, id: u8) {
        self.rides.forget(id);
        self.clear_peer_wanted(id);
        // Story priority belongs to the old game session. Its mission
        // signal is cleared on restart, so its NPC keys must expire too.
        if self.cfg.ambient {
            let changes = self.ambient.remove(id);
            self.tell_sources(&changes);
            let changes = self.ambient.join(id);
            self.tell_sources(&changes);
        }
    }

    fn clear_peer_wanted(&mut self, id: u8) {
        if self.trio.as_mut().and_then(|w| w.wanted.remove(&id)).is_some_and(|(level,_)| level > 0) {
            self.broadcast(Event::Wanted { id, level: 0 }, Some(id));
        }
    }

    fn remove(&mut self, id: u8, why: &'static str, now_us: u64) {
        self.rides.forget(id);
        if let Some(p) = self.players.remove(&id) {
            self.clear_peer_wanted(id);
            if let Some(world)=&mut self.trio {
                world.roster_changed(); world.colors.remove(&id); world.forget_signal(id);

                world.clear_since=None;
            }
            self.by_addr.remove(&p.addr);
            self.pvp.leave(&p.name, now_us);
            self.log.push(LogLine::Left { id, name: p.name, why });
            self.broadcast(Event::Leave { id }, None);
            let changed = self.ambient.remove(id);
            self.tell_sources(&changed);
        }
    }

    /// The 20 Hz relay: drops silent players, sends Clock every 30 s, and one or more Snapshots to every
    /// player with the newest state of everyone else.
    /// A139: what a status query is answered with (the launcher's server list).
    pub fn info(&mut self, now_us: u64) -> senchmp_net::proto::info::ServerInfo {
        if self.started_us == 0 {
            self.started_us = now_us;
        }
        let rule = match self.pvp.rule {
            pvp::Rule::Off => 0,
            pvp::Rule::OptIn => 1,
            pvp::Rule::On => 2,
            pvp::Rule::Teams => 3,
        };
        senchmp_net::proto::info::ServerInfo {
            name: if self.cfg.name.is_empty() { "Sench MP server".into() } else { self.cfg.name.clone() },
            description: self.cfg.description.clone(),
            tags: self.cfg.tags.clone(),
            players: self.players.len().min(255) as u8,
            max_players: self.cfg.max_players,
            uptime_s: (now_us.saturating_sub(self.started_us) / 1_000_000).min(u32::MAX as u64) as u32,
            version: self.version,
            lobby: self.cfg.lobby,
            password: !self.cfg.password.is_empty(),
            pvp: rule,
            ambient: self.cfg.ambient,
            player_names: self.players.values().map(|p| p.name.clone()).collect(),
        }
    }

    pub fn tick(&mut self, now_us: u64) -> Vec<(Packet, SocketAddr)> {
        if self.started_us == 0 {
            self.started_us = now_us;
        }
        let silent: Vec<u8> = self
            .players
            .values()
            .filter(|p| now_us.saturating_sub(p.last_heard_us) > PLAYER_TIMEOUT_US)
            .map(|p| p.id)
            .collect();
        for id in silent {
            self.remove(id, "timed out", now_us);
        }
        if now_us.saturating_sub(self.last_pvp_us) >= PVP_STATE_EVERY_US {
            self.last_pvp_us = now_us;
            self.send_pvp_states(now_us);
        }
        if now_us.saturating_sub(self.last_clock_us) >= CLOCK_EVERY_US {
            self.last_clock_us = now_us;
            let minutes = self.clock_minutes(now_us);
            self.broadcast(Event::Clock { minutes }, None);
        }
        let mut states: Vec<(u8, u64, PlayerState)> =
            self.players.values().filter_map(|p| p.state.map(|(t, s)| (p.id, t, s))).collect();
        if self.trio.is_some() {
            self.rides.align(&mut states,now_us);
            self.mission_tick(&states,now_us);
        }
        let mut out = Vec::with_capacity(self.players.len());
        // B99: the host's ambient entities near each other player, at 5 Hz.
        // A118: who hosts where follows the players' places.
        if self.cfg.ambient {
            let places: Vec<(u8, [f64; 3])> = states.iter().map(|(id, _, s)| (*id, s.pos)).collect();
            if let Some(world)=&self.trio {
                // Change eligibility in one batch before assigning areas. A delayed
                // ping alone must not put a silent host back in charge.
                for p in self.players.values() {
                    if now_us.saturating_sub(p.last_heard_us) >= WORLD_SILENCE_US {
                        self.ambient.suspended.insert(p.id);
                    } else if p.state.is_some_and(|(t, _)| now_us.saturating_sub(t) < WORLD_SILENCE_US) {
                        self.ambient.suspended.remove(&p.id);
                    }
                }
                self.ambient.story.clear();
                for (&id,(when,event)) in &world.signals {
                    if now_us.saturating_sub(*when)<6_000_000
                        && matches!(event,Event::Mission{active:true,..})
                        && self.players.get(&id).and_then(|p|p.state).is_some_and(|(t,_)|now_us.saturating_sub(t)<2_000_000) {
                        self.ambient.story.insert(id);
                    }
                }
            }
            let changed = self.ambient.place(&places, now_us);
            self.tell_sources(&changed);
        }
        if self.cfg.ambient && self.ambient.relay_due(now_us) {
            for p in self.players.values_mut() {
                let Some((_, s)) = p.state else { continue };
                let near = self.ambient.near(p.id, s.pos);
                for chunk in near.chunks(MAX_AMBIENT_PER_MSG) {
                    out.push((p.conn.build(Message::Ambient { time_us: now_us, entities: chunk.to_vec() }), p.addr));
                }
            }
        }
        for p in self.players.values_mut() {
            if self.trio.is_some() {
                if let Some((_, state)) = p.state {
                    p.surroundings.refresh(state.pos, now_us, &self.objects, &mut p.backlog);
                }
            }
            // B121: the join backlog, a few events at a time.
            while p.conn.unacked_events() < BACKLOG_IN_FLIGHT {
                let Some(ev) = p.backlog.pop_front() else { break };
                if let Some(current) = pending_world_event(ev, &self.objects, &self.ambient, p.id) {
                    p.conn.send_event(current);
                }
            }
            let players: Vec<_> = states
                .iter()
                .filter(|(id, _, _)| *id != p.id)
                .map(|(id, t, s)| SnapshotEntry {
                    id: *id,
                    age_ms: snapshot_age(now_us,*t),
                    state: *s,
                })
                .collect();
            // Seven entries always fit, even with vehicle state. Preserve a heartbeat
            // when no peer has published state yet.
            if players.is_empty() {
                out.push((p.conn.build(Message::Snapshot { server_time_us: now_us / 1000 * 1000, players }), p.addr));
            } else {
                for batch in players.chunks(7) {
                    let msg = Message::Snapshot { server_time_us: now_us / 1000 * 1000, players: batch.to_vec() };
                    out.push((p.conn.build(msg), p.addr));
                }
            }
            // Reliable events still waiting (e.g. a 515-byte Outfit that doesn't fit beside a full
            // in-vehicle batch): give them a packet of their own each tick until acked (B100).
            if p.conn.unacked_events() > 0 {
                out.push((p.conn.build(Message::Events), p.addr));
            }
        }
        out
    }

    /// Bye to everyone, for a clean shutdown.
    pub fn shutdown(&mut self) -> Vec<(Packet, SocketAddr)> {
        let out = self.players.values_mut().map(|p| (p.conn.build(Message::Bye { reason: bye::SHUTDOWN }), p.addr)).collect();
        self.players.clear();
        self.by_addr.clear();
        out
    }
}

/// Trims, drops control characters and cuts to `MAX_NAME` bytes on a char boundary.
fn clean_name(name: &str) -> String {
    let mut s: String = name.trim().chars().filter(|c| !c.is_control()).collect();
    while s.len() > MAX_NAME {
        s.pop();
    }
    s
}

type ObjectKey = (u32, [u32; 3]);
type ObjectMap = BTreeMap<ObjectKey, ([f32; 3], u8, u64)>;

#[derive(Default)]
struct Surroundings {
    next_us: u64,
    inside: std::collections::BTreeSet<ObjectKey>,
}

// A join queue can take seconds to drain. Never replay a superseded state
// or dress a replacement entity with data from the previous model.
fn pending_world_event(ev: Event, objects: &ObjectMap, street: &ambient::Ambient, player: u8) -> Option<Event> {
    let source = || street.source_of(player);
    Some(match ev {
        Event::WorldObject { id, model, pos, .. } => {
            let &(pos, state, _) = objects.get(&(model, pos.map(f32::to_bits)))?;
            Event::WorldObject { id, model, pos, state }
        }
        Event::VehicleStatus { id: 0, key, .. } =>
            damage_event(key, street.vehicle_damage(source(), key)?),
        Event::AmbientOutfit { key, .. } =>
            Event::AmbientOutfit { key, items: street.current_outfit(source(), key)?.to_vec() },
        Event::VehicleLook { id: 0, key, .. } =>
            Event::VehicleLook { id: 0, key, items: street.current_look(source(), key)?.to_vec() },
        other => other,
    })
}

#[test]
fn queued_loot_cannot_revert_or_resurrect_objects() {
    let street = ambient::Ambient::default();
    let mut objects = ObjectMap::new();
    let pos = [2.0_f32, 1., 0.];
    let queued = || Event::WorldObject { id: 0, model: 17, pos, state: 1 };
    objects.insert((17, pos.map(f32::to_bits)), (pos, 3, 5));
    assert!(matches!(pending_world_event(queued(), &objects, &street, 2),
        Some(Event::WorldObject { state: 3, .. })));
    objects.clear();
    objects.insert((18, pos.map(f32::to_bits)), (pos, 1, 6));
    assert!(pending_world_event(queued(), &objects, &street, 2).is_none());
}

impl Surroundings {
    // Preload before the client's 22 m scan. A wider exit radius prevents
    // repeated sends when a player stands on the streaming boundary.
    fn refresh(&mut self, player: [f64; 3], now: u64, objects: &ObjectMap, queue: &mut VecDeque<Event>) {
        if now < self.next_us { return; }
        self.next_us = now.saturating_add(500_000);
        self.inside.retain(|key| objects.contains_key(key));
        let mut entering = Vec::new();
        for (&key, &(pos, state, _)) in objects {
            let distance = combat::dist(player, pos.map(f64::from));
            if distance > 64.0 {
                self.inside.remove(&key);
            } else if distance <= 42.0 && state != 0 && self.inside.insert(key) {
                entering.push((distance, key, pos, state));
            }
        }
        if entering.is_empty() { return; }
        // Replace older pending entries, keeping unrelated join data intact.
        let keys: std::collections::BTreeSet<_> = entering.iter().map(|e| e.1).collect();
        queue.retain(|event| match event {
            Event::WorldObject { model, pos, .. } => objects.contains_key(&(*model, pos.map(f32::to_bits)))
                && !keys.contains(&(*model, pos.map(f32::to_bits))),
            _ => true,
        });
        entering.sort_by(|a,b| b.0.total_cmp(&a.0));
        for (_, (model, _), pos, state) in entering {
            queue.push_front(Event::WorldObject { id: 0, model, pos, state });
        }
    }
}

#[test]
fn returning_to_a_block_replays_loot_once_and_prioritizes_nearby_objects() {
    let mut area = Surroundings::default();
    let mut objects = ObjectMap::new();
    let mut queue = VecDeque::new();
    for model in 1..=2 {
        let pos = [model as f32,0.,0.];
        objects.insert((model,pos.map(f32::to_bits)),(pos,3,1));
    }
    queue.push_back(Event::WorldObject { id: 0, model: 1, pos: [1.,0.,0.], state: 1 });
    area.refresh([0.;3],0,&objects,&mut queue);
    assert_eq!(queue.len(),2);
    assert!(matches!(queue.front(),Some(Event::WorldObject { model: 1, state: 3, .. })));
    queue.clear();
    for (i,x) in [50.,0.,100.].into_iter().enumerate() {
        area.refresh([x,0.,0.],(i as u64+1)*500_000,&objects,&mut queue);
        assert!(queue.is_empty());
    }
    area.refresh([0.;3],2_000_000,&objects,&mut queue);
    assert_eq!(queue.len(),2);
}

#[test]
fn restarting_a_wanted_host_releases_traffic_in_duo_and_trio() {
    for (duo, story) in [(true, false), (false, false), (true, true), (false, true)] {
        let mut server = Server::new(Config::default(),[0,0,1]);
        if duo { server.enable_duo(); } else { server.enable_trio(); }
        server.ambient.offer(1,true);
        server.ambient.offer(2,true);
        server.ambient.set_wanted(1,4);
        server.trio.as_mut().unwrap().wanted.insert(1,(4,1));
        assert!(server.ambient.report(1,&[senchmp_net::proto::AmbientEntity {
            key: 12, model: 3, ..Default::default()
        }],1,1));
        assert_eq!(server.ambient.stored(),1);
        if story { server.ambient.story.insert(1); }
        server.reset_street_peer(1);
        assert!(!server.ambient.story.contains(&1));
        assert!(server.trio.as_ref().unwrap().wanted.is_empty());
        assert_eq!(server.ambient.stored(),0);
        assert_eq!(server.ambient.source_of(1),2);
        assert!(server.ambient.is_host(2));
        assert!(!server.ambient.report(1,&[],2,2));
    }
}

#[test]
fn free_roam_packets_split_and_reunite_without_crossing_area_keys() {
    use senchmp_net::proto::{AmbientEntity, AmbientKind};
    for count in [2u8,3] {
        let version = [0,0,100];
        let mut srv = Server::new(Config::default(),version);
        if count == 2 { srv.enable_duo(); } else { srv.enable_trio(); }
        let mut ids = Vec::new();
        for n in 1..=count {
            let addr = SocketAddr::from(([127,0,0,1],9000 + n as u16));
            srv.hello(addr,&format!("street{n}"),&[0;32],version,&[0;32],0,&mut Vec::new());
            let id = srv.by_addr[&addr];
            ids.push(id);
            let changed = srv.ambient.offer(id,true);
            srv.tell_sources(&changed);
        }
        let home = ids[0];
        let visitor = ids[1];
        let frame = |srv: &mut Server, now: u64, x: f64| {
            for (&id,p) in srv.players.iter_mut() {
                p.last_heard_us = now;
                p.state = Some((now,PlayerState {
                    pos: [if id == visitor { x } else { 0. },0.,0.],
                    health: 100, ..Default::default()
                }));
            }
            srv.tick(now).into_iter().filter_map(|(packet,addr)| {
                if let Message::Ambient { entities, .. } = packet.msg {
                    Some((srv.by_addr[&addr],entities))
                } else { None }
            }).collect::<Vec<_>>()
        };
        let car = |model,x| AmbientEntity {
            key: 42, kind: AmbientKind::Vehicle, model, pos: [x,0.,0.], ..Default::default()
        };
        frame(&mut srv,100_000,10.);
        assert!(srv.ambient.report(home,&[car(11,0.)],200_000,200_000));
        let close = frame(&mut srv,200_000,10.);
        assert_eq!(close.len(),count as usize - 1);
        assert!(close.iter().all(|(id,v)| *id != home && v.len()==1 && v[0].model==11));
        frame(&mut srv,1_000_000,500.);
        assert!(srv.ambient.is_host(visitor));
        for now in [1_200_000,7_000_000,13_000_000] {
            assert!(srv.ambient.report(home,&[car(11,0.)],now,now));
            assert!(srv.ambient.report(visitor,&[car(22,500.)],now,now));
            let far = frame(&mut srv,now,500.);
            assert!(far.iter().all(|(id,v)| *id != visitor && v.iter().all(|e| e.model == 11)));
        }
        frame(&mut srv,14_000_000,10.);
        let source = srv.ambient.source_of(visitor);
        assert_eq!(source,home);
        assert!(srv.ambient.report(home,&[car(11,0.)],14_200_000,14_200_000));
        let back = frame(&mut srv,14_200_000,10.);
        assert_eq!(back.len(),count as usize - 1);
        assert!(back.iter().any(|(id,v)| *id == visitor && v.len()==1 && v[0].model==11));
        assert_eq!(srv.ambient.stored(),1);
    }
}

// Ages travel in milliseconds. Use one time grid at both ends so copying
// an old state into a heartbeat cannot turn it into a new motion sample.
fn snapshot_age(now:u64, stamp:u64) -> u16 {
    (now/1000).saturating_sub(stamp/1000).min(u16::MAX as u64) as u16
}

#[test]
fn irregular_heartbeats_do_not_refresh_unchanged_player_positions() {
    let stamp=1_023_915;
    for now in [1_024_002,1_075_900,1_125_456,1_180_999,2_000_001] {
        let age=snapshot_age(now,stamp);
        assert_eq!(now/1000*1000-u64::from(age)*1000,1_023_000);
    }
    assert_eq!(snapshot_age(42,1001),0);
    assert_eq!(snapshot_age(100_000_000,0),u16::MAX);
}

#[test]
fn silent_area_handover_keeps_slots_and_recovers_without_reusing_old_traffic() {
    use senchmp_net::proto::AmbientEntity;
    for count in [2u8, 3] {
        let version = [0, 0, 100];
        let mut srv = Server::new(Config::default(), version);
        if count == 2 { srv.enable_duo(); } else { srv.enable_trio(); }
        let mut ids = Vec::new();
        for n in 1..=count {
            let addr = SocketAddr::from(([127, 0, 0, 1], 9100 + n as u16));
            srv.hello(addr, &format!("area{n}"), &[0;32], version, &[0;32], 0, &mut Vec::new());
            let id = srv.by_addr[&addr];
            ids.push(id);
            let changes = srv.ambient.offer(id, true);
            srv.tell_sources(&changes);
        }
        let (first, backup) = (ids[0], ids[1]);
        let frame = |srv: &mut Server, now: u64, active: &[u8]| {
            for id in active {
                let p = srv.players.get_mut(id).unwrap();
                p.last_heard_us = now;
                p.state = Some((now, PlayerState { health: 100, ..Default::default() }));
            }
            srv.tick(now);
        };
        let car = |model| AmbientEntity { key: 7, model, ..Default::default() };
        frame(&mut srv, 0, &ids);
        let t = WORLD_SILENCE_US;
        frame(&mut srv, t - 1, &ids[1..]);
        assert_eq!(srv.ambient.host(), first);
        assert!(srv.ambient.report(first, &[car(11)], 1, t-1));
        frame(&mut srv, t, &ids[1..]);
        assert_eq!(srv.players.len(), count as usize);
        assert_eq!(srv.weather_authority(t), backup);
        assert_eq!(srv.ambient.host(), backup);
        assert_eq!(srv.ambient.stored(), 0);
        assert!(!srv.ambient.report(first, &[car(11)], 2, t));
        assert!(srv.ambient.report(backup, &[car(22)], 1, t));
        srv.players.get_mut(&first).unwrap().last_heard_us = t+1;
        frame(&mut srv, t+1, &ids[1..]);
        assert!(srv.ambient.suspended.contains(&first));
        frame(&mut srv, t+2, &ids);
        assert!(srv.ambient.suspended.is_empty());
        assert_eq!(srv.ambient.source_of(first), backup);
        assert_eq!(srv.ambient.near(first, [0.;3])[0].model, 22);
        frame(&mut srv, 2*t+2, &[]);
        assert_eq!(srv.ambient.host(), 0);
        assert_eq!(srv.weather_authority(2*t+2), 0);
        assert_eq!(srv.ambient.stored(), 0);
        frame(&mut srv, 2*t+3, &[first]);
        assert_eq!(srv.ambient.host(), first);
        assert_eq!(srv.weather_authority(2*t+3), first);
        assert_eq!(srv.players.len(), count as usize);
    }
}
