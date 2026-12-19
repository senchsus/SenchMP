//! A123: objects of the world that break or get looted are the same for every player.
//!
//! The tester's smash-and-grab (c93-71/74): he broke the display cases of a jewellery store and took what
//! was in them; on the other player's game every case was whole and full, and could be robbed again. The
//! title keeps two states per object that say it all (the recorder's `rec: obj` lines): "has been broken"
//! and "fully looted".
//!
//! Every client watches the objects within [`NEAR_M`] of its player, [`EVERY_MS`] apart. One that turns
//! broken or looted here is reported (model hash, where it stands, state bits) through the server to
//! everyone else (`Event::WorldObject`), who give their own object of that model at that place the same
//! state: its fragments damaged (`_DAMAGE_OBJECT_FRAGMENT_BY_INDEX`, which c93-78-dry showed turns
//! "broken" on; `BREAK_ENTITY_GLASS` and a bullet did not) and `_SET_ENTITY_FULLY_LOOTED`. A report for
//! an object that is not loaded here waits until it is (the server also keeps them for late joiners).

use super::*;

const N_DAMAGE_OBJECT_FRAGMENT_BY_INDEX: u64 = 0x4064_66F5_5553_0CC3;
const N_SET_ENTITY_FULLY_LOOTED: u64 = 0x7001_6772_9430_A0C2;
const N_BREAK_ENTITY_GLASS: u64 = 0x091C_F70C_D19B_72E9;
const N_BREAK_ALL_OBJECT_FRAGMENT_BONES: u64 = 0xBE5A_A490_7B9D_41DC;

fn obj_bones_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("SENCHMP_OBJ_BONES").is_ok_and(|v| v == "1"))
}

const NEAR_M: f32 = 22.0;
const EVERY_MS: u64 = 400;
/// The same object stands at the same place in every game; neighbours of one model can be 0.2 m apart.
const SAME_PLACE_M: f32 = 0.12;
pub(super) const BROKEN: u8 = 1;
pub(super) const LOOTED: u8 = 2;

pub(super) static OBJ_SENT: AtomicU64 = AtomicU64::new(0);
pub(super) static OBJ_IN: AtomicU64 = AtomicU64::new(0);
pub(super) static OBJ_APPLIED: AtomicU64 = AtomicU64::new(0);
pub(super) static OBJ_ALREADY: AtomicU64 = AtomicU64::new(0);
pub(super) static OBJ_TRIES: AtomicU64 = AtomicU64::new(0);
pub(super) static OBJ_GAVE_UP: AtomicU64 = AtomicU64::new(0);
/// Objects looked at in the last pass, and the longest pass so far in microseconds.
pub(super) static OBJ_SCANNED: AtomicU64 = AtomicU64::new(0);
pub(super) static OBJ_PASS_US_MAX: AtomicU64 = AtomicU64::new(0);

/// An object's state bits read from the object itself, as the two script commands read them
/// (`HAS_OBJECT_BEEN_BROKEN`, fn 0x4C1EB80: bit 1 of the dword at +0xB0; `_IS_ENTITY_FULLY_LOOTED`,
/// fn 0x3C2C6D0: bit 0 of the byte at +0xEE), without a script handle.
///
/// c93-99-play and c93-100-play (the tester walking and driving, 0.0.70): game 1 stopped in the title's own
/// trap at image+0xD3BBEF, both times under the title's entity-to-handle function (fn 0x2A6520, the one
/// `engine::script_handle` calls), from two different callers of the title's own: the pool its handle
/// objects come from was full. This pass had asked for a handle for every object within 22 m, 2.5 times a
/// second, and the recorder for every object within 14 m: a new few hundred with every street. A handle is
/// now only made for an object a report is applied to.
///
/// # Safety
/// `o` must be a live object of the title's object pool.
pub(super) unsafe fn obj_state(o: usize) -> u8 {
    ((crate::game::mem::read::<u32>(o + 0xB0) & 2 != 0) as u8) * BROKEN | (crate::game::mem::read::<u8>(o + 0xEE) & 1) * LOOTED
}

#[derive(Default)]
pub(super) struct ObjSync {
    epoch: u64,
    confirmed: BTreeMap<(usize,u32),u8>,
    last: Option<Instant>,
    /// (object, pool generation) -> state bits as last seen here.
    seen: BTreeMap<(usize, u32), u8>,
    /// Reports from other players whose object is not loaded here yet: (model, place, bits, since).
    pub pending: Vec<(u32, [f32; 3], u8, Instant)>,
    /// Objects a report is being applied to: (last try, tries).
    tried: BTreeMap<(usize, u32), (Instant, u32)>,
    /// State bits other players' reports asked for, per object here.
    theirs: BTreeMap<(usize, u32), u8>,
    /// Where each object stood when it was first seen here. Reports name an object by its model and this
    /// place, and are matched against it: a necklace stand a player loots falls over (c93-106-dry: the
    /// host's stands lay on their sides), so where it lies when its state changes is not where the other
    /// game has it (the tester: "loot sync happens like a good 80% of the time"; 6 of 39 reports never
    /// found their object).
    origin: BTreeMap<(usize, u32), Vec3>,
}

fn sync_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("SENCHMP_OBJECT_SYNC").map_or(true, |v| v != "0"))
}

impl World {
    pub(super) fn objects_tick(&mut self, local: usize) {
        if !sync_on() || local == 0 || self.objs.last.is_some_and(|t| t.elapsed() < Duration::from_millis(EVERY_MS)) {
            return;
        }

        if let Ok(mut q) = crate::game::OBJECTS_IN.lock() {
            let epoch = crate::core::session::OBJECT_EPOCH.load(std::sync::atomic::Ordering::Acquire);
            self.objs.begin_epoch(epoch);
            self.objs.last = Some(Instant::now());
            for (model, pos, bits) in q.drain(..) {
                OBJ_IN.fetch_add(1, Relaxed);
                match self.objs.pending.iter_mut().find(|(m, p, _, _)| *m == model && *p == pos) {
                    Some(p) => { p.2 |= bits; p.3 = Instant::now(); },
                    None => self.objs.pending.push((model, pos, bits, Instant::now())),
                }
            }
        }
        // Reports wait half an hour at most for their object to load here.
        self.objs.pending.retain(|(_, _, _, since)| since.elapsed() < Duration::from_secs(1800));
        if self.objs.pending.len() > 2048 {
            self.objs.pending.sort_by_key(|r| r.3);
            let cut = self.objs.pending.len() - 2048;
            self.objs.pending.drain(..cut);
        }
        let (n_frag, n_set_looted) = (self.native(N_DAMAGE_OBJECT_FRAGMENT_BY_INDEX), self.native(N_SET_ENTITY_FULLY_LOOTED));
        let n_glass = self.native(N_BREAK_ENTITY_GLASS);
        let n_bones = self.native(N_BREAK_ALL_OBJECT_FRAGMENT_BONES);
        // SAFETY: live objects of the title's pool, script commands as its own scripts call them.
        unsafe {
            let me = engine::position(local);
            let mut now: BTreeMap<(usize, u32), u8> = BTreeMap::new();
            let mut out = Vec::new();
            let mut candidates = Vec::new();
            for o in engine::Pool::Objects.live() {
                if candidates.len() >= 5000 {
                    break;
                }
                let at = engine::position(o);
                if at.distance(me) > NEAR_M {
                    continue;
                }
                let Some(generation) = engine::Pool::Objects.slot_of(o) else { continue };
                let at = *self.objs.origin.entry((o, generation)).or_insert(at);
                candidates.push((o, generation, engine::model_of(o) as u32, [at.x,at.y,at.z]));
            }
            let matches = match_objects(&candidates, &self.objs.pending);
            for ((o,generation,model,xyz), matched) in candidates.into_iter().zip(matches) {
                if engine::Pool::Objects.slot_of(o) != Some(generation) || engine::model_of(o) as u32 != model { continue; }
                let at = Vec3::new(xyz[0],xyz[1],xyz[2]);
                let state = obj_state(o);
                let real = state;

                // Another player's report for this object: the same state here. The report stays until the
                // title itself says so (c93-92-dry: a case that had only just loaded took "looted" but not
                // the fragment damage: its fragments were not there yet, frag=0), asked again every 2 s.
                if let Some(i) = matched {
                    let bits = self.objs.pending[i].2;
                    let todo = bits & !state;
                    let key = (o, generation);
                    if todo == 0 {
                        // Retain the report for the next streaming generation.
                        if self.objs.tried.remove(&key).is_some() {
                            OBJ_APPLIED.fetch_add(1, Relaxed);
                        } else if self.objs.confirmed.get(&key) != Some(&bits) {
                            OBJ_ALREADY.fetch_add(1, Relaxed);
                        }
                        self.objs.confirmed.insert(key,bits);
                    } else {
                        self.objs.confirmed.remove(&key);
                        let t = self.objs.tried.entry(key).or_insert((Instant::now() - Duration::from_secs(10), 0));
                        if t.1 < 30 && t.0.elapsed() >= Duration::from_secs(2) {
                            // A handle only for the few objects a report is applied to (see `obj_state`).
                            let ho = Handle(engine::script_handle(o));
                            *t = (Instant::now(), t.1 + 1);
                            OBJ_TRIES.fetch_add(1, Relaxed);
                            if todo & BROKEN != 0 {
                                // Every fragment the object has (the command refuses an index past the last one,
                                // fn 0x4C20410). Up to 16 left a counter case's pane at fragment health 98 where
                                // the player's own smash leaves 88 (c93-105/106), and "SMASH" still on offer.
                                if let Some(n) = n_frag {
                                    for i in 0..96 {
                                        cmd::invoke(n, Args::new().handle(ho).i32(i), 0);
                                    }
                                }
                                // Glass (a display case's pane, 0bf59581) does not take fragment damage: the
                                // tester's c93-102-play, neither way; c93-104-dry: fragment damage left it
                                // whole, BREAK_ENTITY_GLASS turned "broken" on with fragment health 99, as his
                                // own smash had. Both are given; each kind takes its own.
                                if let Some(n) = n_glass {
                                    cmd::invoke(n, Args::new().handle(ho).vec3(at).f32(3.0).vec3(Vec3::new(0.0, 0.0, -1.0)).f32(1000.0).i32(0).bool(true), 0);
                                }
                                // 0.0.87 test (`SENCHMP_OBJ_BONES=1`): the counter case's glass top, which neither of the
                                // two above breaks (tester 2026-12-09: "glass breaking on the table top glass did not
                                // synch").
                                if let Some(n) = n_bones.filter(|_| obj_bones_on()) {
                                    cmd::invoke(n, Args::new().handle(ho), 0);
                                }
                            }
                            if todo & LOOTED != 0 {
                                if let Some(n) = n_set_looted {
                                    cmd::invoke(n, Args::new().handle(ho).bool(true), 0);
                                }
                            }
                            // Given up after a minute of tries: the object does not take it.
                            if t.1 >= 30 {
                                // A new pool generation gets a fresh retry budget.
                                OBJ_GAVE_UP.fetch_add(1, Relaxed);
                            }
                        }
                        // What a report asked for is theirs, not ours to report back when it shows.
                        *self.objs.theirs.entry(key).or_insert(0) |= bits;
                    }
                }
                // Turned broken or looted here since the last look: tell the others. An object first seen
                // already broken is not news (it loaded that way).
                if let Some(old) = self.objs.seen.get(&(o, generation)) {
                    let new = real & !old & !self.objs.theirs.get(&(o, generation)).copied().unwrap_or(0);
                    if new != 0 {
                        out.push(((o,generation), (model, [at.x, at.y, at.z], new)));
                    }
                }
                now.insert((o, generation), state);
            }
            OBJ_SCANNED.store(now.len() as u64, Relaxed);
            OBJ_PASS_US_MAX.fetch_max(self.objs.last.map_or(0, |t| t.elapsed().as_micros() as u64), Relaxed);
            self.objs.confirmed.retain(|k,_| now.contains_key(k));
            self.objs.tried.retain(|k, _| now.contains_key(k));
            self.objs.theirs.retain(|k, _| now.contains_key(k));
            self.objs.origin.retain(|k, _| now.contains_key(k));
            self.objs.seen = now;
            if !out.is_empty() {
                if let Ok(mut q) = crate::game::OBJECTS_OUT.lock() {
                    if self.objs.epoch != crate::core::session::OBJECT_EPOCH.load(std::sync::atomic::Ordering::Acquire) { return; }
                    for (key, report) in out {
                        if queue_change(&mut q, report) {
                            OBJ_SENT.fetch_add(1, Relaxed);
                        } else if let Some(state) = self.objs.seen.get_mut(&key) {
                            // Retry on the next scan while the same generation is loaded.
                            *state &= !report.2;
                        }
                    }
                }
            }
        }
    }
}

impl ObjSync {
    fn begin_epoch(&mut self, epoch: u64) {
        if self.epoch != epoch {
            *self = Self { epoch, ..Default::default() };
        }
    }
}

// One server record can affect at most one local object per pass.
// Index by model and X, then resolve competing matches by 3D distance.
fn match_objects(local: &[(usize,u32,u32,[f32;3])], records: &[(u32,[f32;3],u8,Instant)]) -> Vec<Option<usize>> {
    let mut index: BTreeMap<u32,Vec<usize>> = BTreeMap::new();
    for (i,(model,pos,_,_)) in records.iter().enumerate() {
        if pos.iter().all(|v| v.is_finite()) { index.entry(*model).or_default().push(i); }
    }
    for ids in index.values_mut() {
        ids.sort_by(|a,b| records[*a].1[0].total_cmp(&records[*b].1[0]));
    }
    let mut best = vec![None::<(f32,usize)>;records.len()];
    for (slot,(_,_,model,p)) in local.iter().enumerate() {
        let Some(ids) = index.get(model) else { continue };
        let start = ids.partition_point(|&i| records[i].1[0] < p[0]-SAME_PLACE_M);
        for &i in &ids[start..] {
            let at = records[i].1;
            if at[0] > p[0]+SAME_PLACE_M { break; }
            let d = (at[0]-p[0]).powi(2)+(at[1]-p[1]).powi(2)+(at[2]-p[2]).powi(2);
            if d <= SAME_PLACE_M*SAME_PLACE_M && best[i].is_none_or(|(old,_)| d < old) {
                best[i] = Some((d,slot));
            }
        }
    }
    let mut chosen = vec![None::<(f32,usize)>;local.len()];
    for (i,entry) in best.into_iter().enumerate() {
        if let Some((d,slot)) = entry {
            if chosen[slot].is_none_or(|(old,_)| d < old) { chosen[slot] = Some((d,i)); }
        }
    }
    chosen.into_iter().map(|e| e.map(|(_,i)| i)).collect()
}

#[test]
fn nearby_cases_and_floors_stay_distinct_after_interior_reload() {
    let mut sync = ObjSync::default();
    sync.begin_epoch(1);
    sync.pending.push((7,[0.09,0.,0.],BROKEN,Instant::now()));
    sync.pending.push((7,[0.21,0.,0.],LOOTED,Instant::now()));
    let mut local = [(1,1,7,[0.2,0.,0.]),(2,1,7,[0.;3]),(3,1,7,[0.,0.,3.]),(4,1,8,[0.09,0.,0.])];
    assert_eq!(match_objects(&local,&sync.pending),vec![Some(1),Some(0),None,None]);
    assert!(match_objects(&[],&sync.pending).is_empty());
    local[1].1 = 2;
    sync.begin_epoch(1);
    assert_eq!(match_objects(&local,&sync.pending)[1],Some(0));
    sync.begin_epoch(2);
    assert!(match_objects(&local,&sync.pending).iter().all(Option::is_none));
}

fn queue_change(queue: &mut Vec<(u32,[f32;3],u8)>, report: (u32,[f32;3],u8)) -> bool {
    if let Some(existing) = queue.iter_mut().find(|r| r.0 == report.0 && r.1 == report.1) {
        existing.2 |= report.2;
        return true;
    }
    if queue.len() >= 512 { return false; }
    queue.push(report);
    true
}

#[test]
fn full_queue_still_merges_loot_and_accepts_retries() {
    let mut queue: Vec<_> = (0..512u32).map(|id| (id,[0.;3],BROKEN)).collect();
    assert!(queue_change(&mut queue,(3,[0.;3],LOOTED)));
    assert_eq!(queue[3].2,BROKEN | LOOTED);
    let next = (3,[0.,1.,0.],BROKEN);
    assert!(!queue_change(&mut queue,next));
    queue.remove(0);
    assert!(queue_change(&mut queue,next));
    assert_eq!(queue.last(),Some(&next));
}
