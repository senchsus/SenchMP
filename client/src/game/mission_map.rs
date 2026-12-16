//! Read-only objective discovery for validated 1.0.2.1 sessions.
//! Layout references: LuzLink docs/research/{mission,story-coop}.md and VIper.
//! No network-provided address, handle or native is used for discovery.
use super::{World,Instant,Duration,cmd,Args};
use crate::game::{mission::{self,View},mem};
use viper_rt::layout::game::{self as g,blip};

#[derive(Default)]
pub(super) struct Probe {
    poll:Option<Instant>,
    sent:Option<Instant>,
    seen:Option<Instant>,
    candidate:Option<Instant>,
    view:View,
}

impl Probe {
    pub(super) fn active(&self)->bool { self.view.active && !self.view.scene }
    pub(super) fn scripted(&self)->bool {self.view.active || self.view.scene}
    pub(super) fn protect(&self)->bool { self.view.active || self.view.scene || self.candidate.is_some() }
    pub(super) fn local_points(&self)->&[[f32;3]] {&self.view.points}
}

impl World {
    // These are current activity signals only. The player confirms chapter completion.
    pub(super) fn free_roam_sample(&mut self) -> bool {
        let mut flag = [0u8;1];
        if !mem::read_into(mem::base()+0x98F84A8,&mut flag) || flag[0] != 0 { return false; }
        // The game can expose a live ped before its scene subsystem exists.
        // Admission already requires sustained interactive frames and a fresh chord.
        true
    }

    pub(super) fn observe_mission(&mut self){
        if self.mission_probe.poll.is_some_and(|t|t.elapsed()<Duration::from_millis(500)){return;}
        let now=Instant::now();
        self.mission_probe.poll=Some(now);
        // Never call the scene or HUD queries here. The scene query crashed
        // inside VODKA during world initialization (read at null + 0x248).
        // Treat non-interactive transitions as a pause, including loading.
        let scene = !super::INTERACTIVE.load(std::sync::atomic::Ordering::Relaxed);
        let mut flag=[0u8;1];
        let signal=(mem::read_into(mem::base()+0x98F84A8,&mut flag) && flag[0]==1);
        let coords=if !scene && (signal || self.mission_probe.view.active) {
            self.native(0x684259FCDFE3CE68)
        } else {None};
        let probe=&mut self.mission_probe;
        if signal {
            probe.seen=Some(now);
            probe.candidate.get_or_insert(now);
        } else {probe.candidate=None;}
        let active=probe.candidate.is_some_and(|t|t.elapsed()>=Duration::from_millis(600))
            || (probe.view.active && (scene || probe.seen.is_some_and(|t|t.elapsed()<Duration::from_secs(4))));
        let points=if active && !scene {
            objectives(&self.blips.own_handles(),coords).unwrap_or_default()
        } else {Vec::new()};
        let next=View{active,scene,points};
        if next!=probe.view || ((active||scene) && probe.sent.is_none_or(|t|t.elapsed()>=Duration::from_secs(2))) {
            probe.view=next;
            probe.sent=Some(now);
            mission::publish(probe.view.clone());
        }
    }
}

fn bytes<const N:usize>(at:usize)->Option<[u8;N]> {
    let mut b=[0;N];
    mem::read_into(at,&mut b).then_some(b)
}
fn ptr(at:usize)->Option<usize>{
    let p=usize::from_le_bytes(bytes(at)?);
    (mem::ptr_ok(p) && p<0x0000_8000_0000_0000).then_some(p)
}
fn word(at:usize)->Option<u32>{Some(u32::from_le_bytes(bytes(at)?))}

fn objectives(own:&[u32],coords:Option<usize>)->Option<Vec<[f32;3]>>{
    let base=mem::base();
    let pool=ptr(base+g::BLIP_POOL as usize)?;
    let data=ptr(pool)?;
    let stride=word(pool+8)? as usize;
    let n=word(pool+12)? as usize;
    let generations=ptr(pool+40)?;
    let mask=word(pool+48)?;
    if !(0x150..=0x2000).contains(&stride) || !(1..=4096).contains(&n) || mask==0 {return None;}
    let mut flags=vec![0u8;n*4];
    if !mem::read_into(generations,&mut flags){return None;}
    let mut out=Vec::new();
    for (i,f) in flags.chunks_exact(4).enumerate(){
        let generation=u32::from_le_bytes(f.try_into().ok()?);
        if (!generation & mask)!=0 {continue;}
        let b=data+stride*i;
        let Some(id)=word(b+0x140) else {continue};
        if id==0 || id>>8!=i as u32 || id&127!=(generation>>24)&127 || own.contains(&id)
            || bytes::<2>(b+0x14A)!=Some([0,1]) {continue;}
        let kind=word(b+blip::TYPE as usize);
        let style=if matches!(word(b+0x44),Some(1..=64)){ptr(b+0x48).and_then(word)}else{None};
        if kind!=Some(0x1857A152) && style!=Some(0x1857A152) {continue;}
        let Some(provider)=ptr(b+blip::PROVIDER as usize) else {continue};
        let pos:[f32;3]=if ptr(provider)==Some(base+g::BLIP_POINT_VTABLE as usize){
            let Some(raw)=bytes::<12>(provider+blip::POINT_POS as usize) else {continue};
            std::array::from_fn(|j|f32::from_le_bytes(raw[j*4..j*4+4].try_into().unwrap()))
        } else {
            // Moving objectives use a live entity provider. Resolve the local handle
            // on the game thread. No remote entity address is accepted.
            let Some(handler)=coords else {continue};
            if word(b+0x140)!=Some(id) || word(generations+4*i)!=Some(generation) {continue;}
            // SAFETY: GET_BLIP_COORDS(Blip) returns a vector in two VIper result slots.
            let at=unsafe{cmd::invoke(handler,Args::new().u32(id),2).vec3()};
            [at.x,at.y,at.z]
        };
        if !pos.iter().all(|v|v.is_finite() && v.abs()<=50000.) || pos[0].hypot(pos[1])<0.1 {continue;}
        if word(b+0x140)!=Some(id) || ptr(b+blip::PROVIDER as usize)!=Some(provider){continue;}
        out.push(pos);
        if out.len()==4 {break;}
    }
    Some(out)
}
