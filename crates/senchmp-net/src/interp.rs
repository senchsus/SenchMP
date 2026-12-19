//! Interpolation buffer for one remote player (blueprint §6 "Smoothing").
//!
//! Remote players are drawn `delay` behind the server clock, between the two snapshots around that
//! time. Past the newest snapshot they extrapolate along their velocity for up to
//! `max_extrapolation`, then freeze.

use std::collections::VecDeque;

use senchmp_proto::{PlayerState, VehicleState};

pub const DEFAULT_DELAY_US: u64 = 100_000;
pub const DEFAULT_MAX_EXTRAPOLATION_US: u64 = 250_000;
const CAPACITY: usize = 32;

/// Where a sample came from, for logs and for dimming a tag.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SampleKind {
    /// Between two snapshots.
    Interpolated,
    /// Before the oldest snapshot we hold (just joined): the oldest one as is.
    Oldest,
    /// Past the newest snapshot, moving along its velocity.
    Extrapolated,
    /// Past the newest snapshot by more than the extrapolation limit: held still.
    Frozen,
}

pub struct InterpBuffer {
    snaps: VecDeque<(u64, PlayerState)>,
    pub delay_us: u64,
    pub max_extrapolation_us: u64,
}

impl Default for InterpBuffer {
    fn default() -> Self {
        Self::new()
    }
}

impl InterpBuffer {
    pub fn new() -> Self {
        Self {
            snaps: VecDeque::with_capacity(CAPACITY),
            delay_us: DEFAULT_DELAY_US,
            max_extrapolation_us: DEFAULT_MAX_EXTRAPOLATION_US,
        }
    }

    pub fn len(&self) -> usize {
        self.snaps.len()
    }

    pub fn is_empty(&self) -> bool {
        self.snaps.is_empty()
    }

    /// Server time of the newest snapshot held.
    pub fn newest_time(&self) -> Option<u64> {
        self.snaps.back().map(|(t, _)| *t)
    }

    /// Adds a snapshot taken at server time `t_us` (Snapshot time − age). Out-of-order snapshots
    /// are slotted in; a duplicate time, or one older than everything held when full, is dropped.
    pub fn push(&mut self, t_us: u64, state: PlayerState) {
        let i = self.snaps.partition_point(|(t, _)| *t < t_us);
        if self.snaps.get(i).is_some_and(|(t, _)| *t == t_us) {
            return;
        }
        if self.snaps.len() == CAPACITY {
            if i == 0 {
                return;
            }
            self.snaps.pop_front();
            self.snaps.insert(i - 1, (t_us, state));
        } else {
            self.snaps.insert(i, (t_us, state));
        }
    }

    /// The state to draw at `server_now_us` (the synced server clock now).
    /// Also drops snapshots no longer needed.
    pub fn sample(&mut self, server_now_us: u64) -> Option<(PlayerState, SampleKind)> {
        let t = server_now_us.saturating_sub(self.delay_us);
        // Keep exactly one snapshot at or before t.
        while self.snaps.len() >= 2 && self.snaps[1].0 <= t {
            self.snaps.pop_front();
        }
        let (t0, s0) = *self.snaps.front()?;
        if t < t0 {
            return Some((s0, SampleKind::Oldest));
        }
        if let Some(&(t1, s1)) = self.snaps.get(1) {
            let a = (t - t0) as f64 / (t1 - t0) as f64;
            // A long gap is missing data, not a slow walk through the map.
            if t1-t0 > 500_000 {
                return Some(self.after(&s0,t-t0));
            }
            return Some((blend_motion(&s0, &s1, a, (t1-t0) as f64 / 1e6), SampleKind::Interpolated));
        }
        Some(self.after(&s0,t-t0))
    }

    fn after(&self,s:&PlayerState,dt:u64)->(PlayerState,SampleKind) {
        if dt<=self.max_extrapolation_us {
            return (extrapolate(s,dt),SampleKind::Extrapolated);
        }
        let mut held=extrapolate(s,self.max_extrapolation_us);
        held.vel=[0.;3];
        held.move_mode=Default::default();
        held.set(senchmp_proto::flags::JUMPING,false);
        held.set(senchmp_proto::flags::CLIMBING,false);
        if let Some(v)=held.vehicle.as_mut() {
            v.vel=[0.;3];
            v.angvel=[0.;3];
        }
        (held,SampleKind::Frozen)
    }
}

fn lerp(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

fn lerp3_f64(a: [f64; 3], b: [f64; 3], t: f64) -> [f64; 3] {
    [lerp(a[0], b[0], t), lerp(a[1], b[1], t), lerp(a[2], b[2], t)]
}

fn lerp3_f32(a: [f32; 3], b: [f32; 3], t: f64) -> [f32; 3] {
    let t = t as f32;
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

/// Heading the short way round, result in (-π, π].
fn lerp_angle(a: f32, b: f32, t: f64) -> f32 {
    use std::f32::consts::{PI, TAU};
    let mut d = (b - a) % TAU;
    if d > PI {
        d -= TAU;
    } else if d < -PI {
        d += TAU;
    }
    let mut r = (a + d * t as f32) % TAU;
    if r > PI {
        r -= TAU;
    } else if r <= -PI {
        r += TAU;
    }
    r
}

/// Normalised lerp, flipping `b` onto `a`'s hemisphere.
fn nlerp_quat(a: [f32; 4], b: [f32; 4], t: f64) -> [f32; 4] {
    let dot: f32 = (0..4).map(|i| a[i] * b[i]).sum();
    let sign = if dot < 0.0 { -1.0 } else { 1.0 };
    let t = t as f32;
    let mut q = [0.0f32; 4];
    for i in 0..4 {
        q[i] = a[i] + (b[i] * sign - a[i]) * t;
    }
    let n = q.iter().map(|x| x * x).sum::<f32>().sqrt();
    if n < 1e-6 {
        return a;
    }
    q.map(|x| x / n)
}

/// Continuous fields blend; discrete ones (flags, model, move mode, ...) come from the older
/// snapshot until the newer one is reached. A vehicle part blends only if both sides have one.
#[cfg(test)]
fn lerp_state(a: &PlayerState, b: &PlayerState, t: f64) -> PlayerState {
    blend_motion(a,b,t,0.05)
}

// Monotone cubic Hermite interpolation. Limit each tangent so a stale
// velocity cannot carry a braking car past either endpoint.
fn motion_axis(a:f64,b:f64,va:f32,vb:f32,t:f64,dt:f64) -> f64 {
    let line = lerp(a,b,t);
    if !a.is_finite() || !b.is_finite() { return line; }
    let span = b-a;
    if span.abs()<0.001 || !va.is_finite() || !vb.is_finite() || !(0.01..=0.3).contains(&dt) {
        return line;
    }
    let slope = |v:f32| (v as f64 * dt / span).clamp(0.,3.);
    let (u,v) = (slope(va),slope(vb));
    if u+v < 0.05 { return line; }
    let scale = (3.0/u.hypot(v)).min(1.);
    let correction = t*(1.-t)*span*((1.-t)*(u*scale-1.)-t*(v*scale-1.));
    (line+correction).clamp(a.min(b),a.max(b))
}

fn blend_motion(a: &PlayerState, b: &PlayerState, t: f64, dt:f64) -> PlayerState {
    // A respawn starts a new trajectory. Keep the last corpse state until its
    // replacement reaches the render clock, even if the spawn is across town.
    if a.has(senchmp_proto::flags::DEAD) && !b.has(senchmp_proto::flags::DEAD) {
        return *a;
    }
    let seat=|p:&PlayerState|p.vehicle.map(|v|(v.model,v.seat,p.driver()));
    let gap=(a.pos[0]-b.pos[0]).hypot(a.pos[1]-b.pos[1]).hypot(a.pos[2]-b.pos[2]);
    if seat(a)!=seat(b) || a.model!=b.model ||
        a.has(senchmp_proto::flags::IN_INTERIOR)!=b.has(senchmp_proto::flags::IN_INTERIOR) ||
        gap>if a.vehicle.is_some() {100.} else {30.} {
        return *a;
    }
    let mut s = *a;
    s.pos = std::array::from_fn(|i| motion_axis(a.pos[i],b.pos[i],a.vel[i],b.vel[i],t,dt));
    s.heading = lerp_angle(a.heading, b.heading, t);
    s.vel = lerp3_f32(a.vel, b.vel, t);
    // B117: the aim direction blends only if both sides have one (yaw the short way).
    if let (Some([ya, pa]), Some([yb, pb])) = (a.aim, b.aim) {
        s.aim = Some([lerp_angle(ya, yb, t), pa + (pb - pa) * t as f32]);
    }
    if let (Some(va), Some(vb)) = (&a.vehicle, &b.vehicle) {
        let pos = std::array::from_fn(|i| motion_axis(va.pos[i],vb.pos[i],va.vel[i],vb.vel[i],t,dt));
        let body = lerp3_f64(a.pos,b.pos,t);
        let center = lerp3_f64(va.pos,vb.pos,t);
        s.pos = std::array::from_fn(|i| pos[i]+(body[i]-center[i]));
        s.vehicle = Some(VehicleState {
            pos,
            rot: nlerp_quat(va.rot, vb.rot, t),
            vel: lerp3_f32(va.vel, vb.vel, t),
            angvel: lerp3_f32(va.angvel, vb.angvel, t),
            steer: va.steer + (vb.steer - va.steer) * t as f32,
            ..*va
        });
    }
    s
}

fn extrapolate(s: &PlayerState, dt_us: u64) -> PlayerState {
    let dt = dt_us as f64 / 1e6;
    let mut out = *s;
    let velocity = s.vehicle.map_or(s.vel,|v| v.vel);
    for i in 0..3 {
        out.pos[i] += velocity[i] as f64 * dt;
    }
    if let Some(v) = out.vehicle.as_mut() {
        for i in 0..3 {
            v.pos[i] += v.vel[i] as f64 * dt;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(x: f64, vx: f32) -> PlayerState {
        PlayerState { pos: [x, 0.0, 0.0], vel: [vx, 0.0, 0.0], ..Default::default() }
    }

    #[test]
    fn interpolates_between_snapshots_100ms_behind() {
        let mut b = InterpBuffer::new();
        b.push(1_000_000, at(0.0, 10.0));
        b.push(1_050_000, at(0.5, 10.0));
        b.push(1_100_000, at(1.0, 10.0));
        let (s, k) = b.sample(1_125_000).unwrap(); // render time 1.025 s
        assert_eq!(k, SampleKind::Interpolated);
        assert!((s.pos[0] - 0.25).abs() < 1e-9);
        let (s, _) = b.sample(1_175_000).unwrap();
        assert!((s.pos[0] - 0.75).abs() < 1e-9);
        assert_eq!(b.len(), 2, "the oldest is dropped once passed");
    }

    #[test]
    fn extrapolates_then_freezes() {
        let mut b = InterpBuffer::new();
        b.push(1_000_000, at(0.0, 10.0));
        let (s, k) = b.sample(1_200_000).unwrap(); // 100 ms past the only snapshot
        assert_eq!(k, SampleKind::Extrapolated);
        assert!((s.pos[0] - 1.0).abs() < 1e-9);
        let (s, k) = b.sample(2_000_000).unwrap();
        assert_eq!(k, SampleKind::Frozen);
        assert!((s.pos[0] - 2.5).abs() < 1e-9, "capped at 250 ms of motion");
        let (_, k) = b.sample(900_000).unwrap();
        assert_eq!(k, SampleKind::Oldest);
    }

    #[test]
    fn out_of_order_and_duplicates() {
        let mut b = InterpBuffer::new();
        b.push(1_100_000, at(1.0, 0.0));
        b.push(1_000_000, at(0.0, 0.0));
        b.push(1_050_000, at(0.5, 0.0));
        b.push(1_050_000, at(99.0, 0.0));
        assert_eq!(b.len(), 3);
        let (s, _) = b.sample(1_175_000).unwrap();
        assert!((s.pos[0] - 0.75).abs() < 1e-9);
    }

    #[test]
    fn capacity_keeps_the_newest() {
        let mut b = InterpBuffer::new();
        for i in 0..100u64 {
            b.push(i * 1000, at(i as f64, 0.0));
        }
        assert_eq!(b.len(), CAPACITY);
        b.push(0, at(-1.0, 0.0)); // older than all held: dropped
        assert_eq!(b.newest_time(), Some(99_000));
        assert_eq!(b.len(), CAPACITY);
    }

    #[test]
    fn heading_takes_the_short_way() {
        let a = 3.0f32;
        let b = -3.0f32; // 0.28 rad apart across ±π
        let mid = lerp_angle(a, b, 0.5);
        assert!((mid.abs() - std::f32::consts::PI).abs() < 1e-5, "mid = {mid}");
        assert!((lerp_angle(0.1, 0.3, 0.5) - 0.2).abs() < 1e-6);
    }

    #[test]
    fn distant_respawn_starts_at_the_first_live_snapshot() {
        let mut buffer = InterpBuffer::new();
        let mut corpse = at(0.0, 0.0);
        corpse.set(senchmp_proto::flags::DEAD, true);
        let respawn = at(1000.0, 0.0);
        buffer.push(1_000_000, corpse);
        buffer.push(1_050_000, respawn);
        let delay = buffer.delay_us;
        let (before, _) = buffer.sample(1_025_000 + delay).unwrap();
        assert!(before.has(senchmp_proto::flags::DEAD));
        assert_eq!(before.pos, corpse.pos);
        let (after, _) = buffer.sample(1_050_000 + delay).unwrap();
        assert!(!after.has(senchmp_proto::flags::DEAD));
        assert_eq!(after.pos, respawn.pos);
    }

    #[test]
    fn vehicle_rotation_stays_unit_length() {
        let va = VehicleState { rot: [0.0, 0.0, 0.0, 1.0], ..Default::default() };
        let vb = VehicleState { rot: [0.0, 0.0, -std::f32::consts::FRAC_1_SQRT_2, -std::f32::consts::FRAC_1_SQRT_2], ..Default::default() };
        let mut a = PlayerState::default();
        a.set_vehicle(Some(va));
        let mut b2 = PlayerState::default();
        b2.set_vehicle(Some(vb));
        let s = lerp_state(&a, &b2, 0.5);
        let q = s.vehicle.unwrap().rot;
        let n: f32 = q.iter().map(|x| x * x).sum();
        assert!((n - 1.0).abs() < 1e-5);
        assert!(q[3] > 0.0, "took the short way (hemisphere flip)");
    }

    #[test]
    fn aim_blends_the_short_way_only_when_both_have_it() {
        let a = PlayerState { aim: Some([3.0, 0.0]), ..Default::default() };
        let b = PlayerState { aim: Some([-3.0, 0.4]), ..Default::default() };
        let m = lerp_state(&a, &b, 0.5).aim.unwrap();
        assert!((m[0].abs() - std::f32::consts::PI).abs() < 0.01, "through ±π, not 0: {m:?}");
        assert!((m[1] - 0.2).abs() < 1e-6);
        let none = PlayerState::default();
        assert_eq!(lerp_state(&a, &none, 0.5).aim, a.aim, "from the older one");
    }
}

#[test]
fn lost_jump_stops_and_recovers_without_sliding_through_scene_change() {
    let mut b=InterpBuffer::new();
    let mut old=PlayerState{vel:[2.,0.,0.],..Default::default()};
    old.set(senchmp_proto::flags::JUMPING,true);
    let next=PlayerState{pos:[500.,0.,0.],..Default::default()};
    b.push(0,old);
    b.push(1_000_000,next);
    let (held,kind)=b.sample(700_000).unwrap();
    assert_eq!(kind,SampleKind::Frozen);
    assert!(!held.has(senchmp_proto::flags::JUMPING));
    assert_eq!(held.vel,[0.;3]);
    assert_eq!(held.pos[0],0.5);
    assert_eq!(b.sample(1_100_000).unwrap().0.pos,next.pos);
    assert_eq!(lerp_state(&old,&next,0.5).pos,old.pos);
}

#[test]
fn seat_changes_do_not_blend_walk_and_ride_velocity() {
    let a=PlayerState::default();
    let mut b=a;
    b.set_vehicle(Some(VehicleState::default()));
    b.vel=[10.,0.,0.];
    assert_eq!(lerp_state(&a,&b,0.5).vel,a.vel);
}

#[test]
fn braking_and_turns_keep_the_seat_on_the_car() {
    let ride=|x,y,vel| {
        let mut p=PlayerState{pos:[x+0.5,y,1.],..Default::default()};
        p.set_vehicle(Some(VehicleState{model:7,seat:2,pos:[x,y,0.],vel,..Default::default()}));
        p.bind_driver(1);
        p
    };
    let a=ride(0.,0.,[20.,0.,0.]);
    let b=ride(2.,2.,[0.,20.,0.]);
    let mut buffer=InterpBuffer::new();
    buffer.push(0,a);
    buffer.push(200_000,b);
    let mid=buffer.sample(200_000).unwrap().0;
    assert_eq!(mid.vehicle.unwrap().pos,[1.5,0.5,0.]);
    assert_eq!(mid.pos,[2.,0.5,1.]);
    assert_eq!(mid.driver(),1);
    let held=buffer.sample(900_000).unwrap().0;
    assert_eq!(held.pos[1],held.vehicle.unwrap().pos[1]);
    assert_eq!(held.vehicle.unwrap().vel,[0.;3]);
}

#[test]
fn braking_never_overshoots_even_with_conflicting_speed_samples() {
    for (a,b) in [(0.,1.),(1.,0.)] {
        for (u,v) in [(120.,-20.),(-10.,75.),(70.,80.),(0.,0.)] {
            let mut last=a;
            for step in 0..=100 {
                let x=motion_axis(a,b,u,v,step as f64/100.,0.2);
                assert!((0.0..=1.0).contains(&x));
                assert!((x-last)*(b-a)>=-1e-10);
                last=x;
            }
        }
    }
}
