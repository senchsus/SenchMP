//! A single vehicle transform is used for the driver and both passengers.
use super::{Server,PlayerState};
#[path="trio_save.rs"]
mod save;

#[derive(Default)]
pub(super) struct World {
    pub(super) wanted: std::collections::BTreeMap<u8,(u8,u64)>,
    pub(super) clear_since: Option<u64>,
    pub(super) signals: std::collections::BTreeMap<u8,(u64,super::Event)>,
    checkpoint: Option<[f32;3]>,
    gathering: Option<(u8,[f32;3],u64)>,
    loot:u32,
    completed:u32,
    job: Option<Job>,
}

struct Job {
    start:[f64;3],
    count:u32,
    deadline:u64,
    paused:Option<u64>,
    leaving:bool,
}

fn distance(a:[f64;3],b:[f64;3])->f64 {
    (a[0]-b[0]).hypot(a[1]-b[1]).hypot(a[2]-b[2])
}

impl World {
    pub(super) fn status(&self)->Option<String>{
        if let Some(j)=&self.job {
            Some(if j.leaving {
                "Mission: leave the area (150 m) and lose the wanted level together".into()
            } else {
                format!("Mission: loot two nearby objects ({}/2)",j.count)
            })
        } else if let Some([x,y,z])=self.checkpoint {
            Some(format!("Crew rally: {x:.0}, {y:.0}, {z:.0} | Loot: {} | Jobs: {}",self.loot,self.completed))
        } else if self.loot>0 {
            Some(format!("Crew loot: {} | Jobs completed: {}",self.loot,self.completed))
        } else {None}
    }

    fn loot_object(&mut self, pos:[f64;3], now:u64)->Option<String>{
        self.loot=self.loot.saturating_add(1);
        let job=self.job.get_or_insert(Job{paused:None,start:pos,count:0,deadline:now.saturating_add(900_000_000),leaving:false});
        if distance(job.start,pos)>65. || job.leaving {return None;}
        job.count+=1;
        job.leaving=job.count>=2;
        self.status()
    }

    fn advance(&mut self, states:&[(u8,u64,PlayerState)], now:u64)->Option<String>{
        let job=self.job.as_mut()?;
        // Never charge offline time or allow the escape streak to span a disconnect.
        let together = states.len()==3 && states.iter().all(|(_,at,_)| now.saturating_sub(*at)<1_000_000);
        if !together {
            self.clear_since=None;
            job.paused.get_or_insert(now);
            return None;
        }
        if let Some(at)=job.paused.take() {
            job.deadline=job.deadline.saturating_add(now.saturating_sub(at));
        }
        if now>=job.deadline {
            self.job=None;
            self.clear_since=None;
            return Some("Mission: time expired".into());
        }
        if !job.leaving {return None;}
        let safe=states.len()==3 && states.iter().all(|(id,t,p)| {
            now.saturating_sub(*t)<1_000_000 && p.health>0 && p.flags & revived_net::proto::flags::DEAD == 0 && distance(p.pos,job.start)>=150.
                && !self.wanted.get(id).is_some_and(|(level,_)|*level>0)
        });
        if !safe {self.clear_since=None;return None;}
        if now.saturating_sub(*self.clear_since.get_or_insert(now))<5_000_000 {return None;}
        self.completed=self.completed.saturating_add(1);
        self.job=None;
        self.clear_since=None;
        Some(format!("Mission: complete! Crew jobs: {} | Loot: {}",self.completed,self.loot))
    }
}

impl Server {
    pub(super) fn on_loot(&mut self,id:u8,pos:[f32;3],now:u64){
        let at=pos.map(f64::from);
        if !self.players.get(&id).and_then(|p|p.state).is_some_and(|(t,p)|now.saturating_sub(t)<2_000_000 && distance(p.pos,at)<30.) {return;}
        if let Some(text)=self.trio.as_mut().and_then(|w|w.loot_object(at,now)){
            self.broadcast(super::Event::Chat{id:0,text},None);
        }
    }

    pub(super) fn mission_tick(&mut self,states:&[(u8,u64,PlayerState)],now:u64){
        if let Some(text)=self.trio.as_mut().and_then(|w|w.rally(states,now)){
            self.broadcast(super::Event::Chat{id:0,text},None);
        }
        if let Some(text)=self.trio.as_mut().and_then(|w|w.advance(states,now)){
            self.broadcast(super::Event::Chat{id:0,text},None);
        }
    }
}

impl Server {
    pub fn enable_trio(&mut self) {
        self.trio=Some(World::default());
        self.cfg.max_players=3;
        self.cfg.ambient=true;
    }
}

pub(super) fn align(states:&mut [(u8,u64,PlayerState)],now:u64) {
    let mut seats=[0u32;4];
    // Stable order (player id) gives two concurrent boarders different slots.
    for i in 0..states.len() {
        let (_,t,p)=states[i];
        let Some(v)=p.vehicle else {continue};
        if !(1..=16).contains(&v.seat) || v.model==0 || now.saturating_sub(t)>750_000 {continue;}
        let best=states.iter().filter_map(|(id,stamp,s)| {
            if !(1..=3).contains(id) || (p.driver()!=0 && p.driver()!=*id) {return None;}
            let car=s.vehicle?;
            if car.seat!=0 || car.model!=v.model || now.saturating_sub(*stamp)>750_000 {return None;}
            if p.driver()==0 && matches!((car.colours,v.colours),(Some(a),Some(b)) if a!=b) {return None;}
            let delta=(car.pos[0]-v.pos[0]).hypot(car.pos[1]-v.pos[1]);
            let speed=car.vel[0].hypot(car.vel[1]).min(70.) as f64;
            let reach=3.0+speed*(0.15+stamp.abs_diff(t) as f64/1e6).min(0.55);
            (delta<reach && (car.pos[2]-v.pos[2]).abs()<4.).then_some((delta,car,*id))
        }).min_by(|a,b|a.0.total_cmp(&b.0));
        if let Some((_,mut car,driver))=best {
            let used=&mut seats[driver as usize];
            car.seat=if *used & (1u32<<v.seat)==0 {v.seat} else {
                (2u8..=16).find(|&slot|*used & (1u32<<slot)==0).unwrap_or(v.seat)
            };
            *used |= 1u32<<car.seat;
            let passenger=&mut states[i].2;
            for k in 0..3 {passenger.pos[k]+=car.pos[k]-v.pos[k];}
            passenger.vel=car.vel;
            passenger.set_vehicle(Some(car));
            passenger.bind_driver(driver);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use revived_net::proto::VehicleState;
    fn rider(id:u8,seat:u8,x:f64)->(u8,u64,PlayerState){
        let mut p=PlayerState::default();
        p.pos=[x,0.,0.];
        p.set_vehicle(Some(VehicleState{model:7,seat,pos:p.pos,vel:[25.,0.,0.],..Default::default()}));
        (id,100_000,p)
    }
    #[test]
    fn same_model_adjacent_cars_keep_correct_driver(){
        let mut s=[rider(1,0,1.),rider(2,2,1.1),rider(3,0,2.)];
        s[1].2.bind_driver(3);
        align(&mut s,200_000);
        assert_eq!(s[1].2.vehicle.unwrap().pos[0],2.);
        assert_eq!(s[1].2.driver(),3);
        s[1].2.set_vehicle(None);
        assert_eq!(s[1].2.driver(),0);
    }
    #[test]
    fn concurrent_passengers_share_a_transform_but_not_a_seat(){
        let mut s=[rider(1,2,1.),rider(2,2,1.),rider(3,0,2.)];
        align(&mut s,200_000);
        assert_eq!(s.map(|r|r.2.driver()),[3,3,0]);
        assert_eq!(s.map(|r|r.2.vehicle.unwrap().seat),[2,3,0]);
    }
    #[test]
    fn stale_driver_does_not_move_a_passenger(){
        let mut s=[rider(1,0,3.),rider(2,2,2.)];
        s[1].1=990_000;
        align(&mut s,1_000_000);
        assert_eq!(s[1].2.pos[0],2.);
    }
    #[test]
    fn driver_can_be_third_and_passengers_keep_their_seats(){
        let mut s=[rider(1,2,1.),rider(2,3,2.),rider(3,0,6.)];
        align(&mut s,200_000);
        assert_eq!(s.map(|r|r.2.vehicle.unwrap().seat),[2,3,0]);
        assert!(s.iter().all(|r|r.2.vehicle.unwrap().pos[0]==6.));
        s[2]=rider(3,0,9.);
        s[2].2.vehicle.as_mut().unwrap().model=8;
        align(&mut s,300_000);
        assert_eq!(s[0].2.pos[0],6.);
    }
}

#[test]
fn escape_requires_five_uninterrupted_seconds_for_everyone() {
    let mut world = World::default();
    world.loot_object([0.;3], 0);
    world.loot_object([10.,0.,0.], 1);
    let mut tick = |t:u64, health, wanted:Option<u8>| {
        let now = t * 1_000_000;
        if let Some(level) = wanted { world.wanted.insert(2, (level,now)); }
        let states = [1,2,3].map(|id| (id,now,PlayerState{
            health: if id==3 {health} else {100}, pos:[160.,0.,0.], ..Default::default()
        }));
        world.advance(&states,now)
    };
    assert!(tick(1,100,Some(2)).is_none());
    // An unchanged wanted level may not be reported again for minutes.
    for t in 2..30 { assert!(tick(t,100,None).is_none()); }
    assert!(tick(30,100,Some(0)).is_none());
    for t in 31..35 { assert!(tick(t,100,None).is_none()); }
    assert!(tick(35,0,None).is_none());
    for t in 36..41 { assert!(tick(t,100,None).is_none()); }
    assert!(tick(41,100,None).unwrap().contains("complete!"));
    assert!(tick(42,100,None).is_none());
}


// Only records a rendezvous. A disappearing marker cannot prove story success.
impl World {
    fn rally(&mut self, states: &[(u8,u64,PlayerState)], now: u64) -> Option<String> {
        let pending = self.gathering.take();
        if states.len() != 3 || states.iter().any(|(_,t,p)| {
            now.saturating_sub(*t) >= 1_000_000 || p.health == 0 || p.flags & revived_net::proto::flags::DEAD != 0
        }) {
            return None;
        }
        let mut source = None;
        for (&id,(t,event)) in &self.signals {
            if now.saturating_sub(*t) >= 6_000_000 { continue; }
            if let super::Event::Mission {active,scene,points,..} = event {
                if *scene { return None; }
                if *active {
                    // Simultaneous local missions may have unrelated destinations.
                    if source.is_some() { return None; }
                    source = Some((id,points));
                }
            }
        }
        let (id,points) = source?;
        let &goal = points.iter().find(|&&p| {
            p.iter().all(|v| v.is_finite() && v.abs() <= 50000.) &&
            states.iter().all(|(_,_,s)| {
                let [x,y,z] = p.map(f64::from);
                (x-s.pos[0]).hypot(y-s.pos[1]) <= 15. && (z-s.pos[2]).abs() <= 5.
            })
        })?;
        let close = |p:[f32;3]| distance(p.map(f64::from),goal.map(f64::from)) < 3.;
        if self.checkpoint.is_some_and(close) { return None; }
        let start = pending.filter(|(owner,p,_)| *owner == id && close(*p))
            .unwrap_or((id,goal,now));
        if now.saturating_sub(start.2) < 2_000_000 {
            self.gathering = Some(start);
            return None;
        }
        self.checkpoint = Some(goal);
        Some(format!("Crew rally 3/3 at player #{id}'s objective"))
    }
}

#[test]
fn rally_requires_three_fresh_players_and_resets_on_scene() {
    let mut w = World::default();
    let signal = |scene| super::Event::Mission {
        id:3, active:true, scene, points:vec![[10.,20.,30.]]
    };
    let team = |now| [1,2,3].map(|id| (id,now,PlayerState {
        pos:[10.,20.,30.], health:100, ..Default::default()
    }));
    w.signals.insert(3,(0,signal(false)));
    assert!(w.rally(&team(0)[..2],0).is_none());
    assert!(w.rally(&team(0),0).is_none());
    w.signals.insert(3,(1,signal(true)));
    assert!(w.rally(&team(1),1).is_none());
    w.signals.insert(3,(2,signal(false)));
    assert!(w.rally(&team(2_000_000),2_000_000).is_none());
    assert!(w.rally(&team(2_000_000),3_000_000).is_none());
    assert!(w.rally(&team(3_000_001),3_000_001).is_none());
    assert!(w.rally(&team(5_000_001),5_000_001).is_some());
    assert!(w.rally(&team(5_000_002),5_000_002).is_none());
    assert!(w.gathering.is_none());
}
