//! A single vehicle transform is used for the driver and both passengers.
use super::{Server,PlayerState};
#[path="trio_save.rs"]
mod save;
#[path="coordination.rs"]
mod coordination;

#[derive(Default)]
pub(super) struct World {
    pub(super) wanted: std::collections::BTreeMap<u8,(u8,u64)>,
    pub(super) clear_since: Option<u64>,
    pub(super) signals: std::collections::BTreeMap<u8,(u64,super::Event)>,
    pending_signals: std::collections::BTreeMap<u8,(u64,super::Event)>,
    duo: bool,
    pub(super) colors: std::collections::BTreeMap<u8,u32>,
    watching: usize,
    wallets:std::collections::BTreeMap<[u8;32],u32>,
    rest:Rest,
    pub(super) sleep_minutes:u16,
    sync: coordination::Coordination,
    roster_changed: bool,
    rest_interrupted: bool,
    progress: std::collections::BTreeMap<[u8;32],u32>,
    revision: u64,
    votes: std::collections::BTreeSet<u8>,
    vote_start: Option<u64>,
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
    // Coalesce rapid GPS changes, but never delay scene or mission transitions.
    pub(super) fn signal(&mut self, id:u8, event:super::Event, now:u64) -> Option<super::Event> {
        self.pending_signals.remove(&id);
        if let Some((at, previous)) = self.signals.get(&id) {
            if now.saturating_sub(*at) < 200_000 &&
                matches!((previous, &event),
                    (super::Event::Mission {active:a, scene:b, ..},
                     super::Event::Mission {active:c, scene:d, ..}) if a == c && b == d) {
                if previous != &event {
                    self.pending_signals.insert(id, (now, event));
                }
                return None;
            }
        }
        self.signals.insert(id, (now, event.clone()));
        Some(event)
    }

    pub(super) fn forget_signal(&mut self, id:u8) {
        self.pending_signals.remove(&id);
        self.signals.remove(&id);
    }

    fn flush_signals(&mut self, now:u64) -> Vec<(u8,super::Event)> {
        let mut due = Vec::new();
        let signals = &mut self.signals;
        self.pending_signals.retain(|&id, (at, event)| {
            let Some((last, previous)) = signals.get_mut(&id) else { return false };
            if now.saturating_sub(*last) < 200_000 { return true; }
            if now.saturating_sub(*at) < 6_000_000 {
                *last = *at;
                *previous = event.clone();
                due.push((id, event.clone()));
            }
            false
        });
        due
    }

    fn size(&self)->usize { if self.duo {2} else {3} }

    fn viewers(&self,now:u64)->usize {
        self.signals.values().filter(|(at,ev)| now.saturating_sub(*at)<6_000_000 &&
            matches!(ev,super::Event::Mission{scene:true,..})).count()
    }

    pub(super) fn roster_changed(&mut self){
        self.clear_votes();
        self.sync.reset();
        self.rest_interrupted |= self.rest.start.is_some();
        self.rest.cancel();
        self.gathering=None;
        self.roster_changed=true;
    }

    pub(super) fn status(&self)->Option<String>{
        if let Some(j)=&self.job {
            Some(if j.leaving {
                "Mission: leave the area (150 m) and lose the wanted level together".into()
            } else {
                format!("Mission: loot two nearby objects ({}/2)",j.count)
            })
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
        let required=self.size();
        let watching=self.viewers(now)>0;
        let job=self.job.as_mut()?;
        // Never charge offline time or allow the escape streak to span a disconnect.
        let together = !watching && states.len()==required && states.iter().all(|(_,at,_)| now.saturating_sub(*at)<1_000_000);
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
        let safe=states.len()==required && states.iter().all(|(id,t,p)| {
            now.saturating_sub(*t)<1_000_000 && p.health>0 && p.flags & senchmp_net::proto::flags::DEAD == 0 && distance(p.pos,job.start)>=150.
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
    pub(super) fn can_loot(&self, id:u8, pos:[f32;3], now:u64) -> bool {
        self.players.get(&id).and_then(|p|p.state).is_some_and(|(t,p)|
            now.saturating_sub(t)<2_000_000 && p.health>0 &&
            p.flags & senchmp_net::proto::flags::DEAD == 0 &&
            distance(p.pos,pos.map(f64::from))<30.)
    }

    pub(super) fn on_loot(&mut self,pos:[f32;3],now:u64){
        let at=pos.map(f64::from);
        if let Some(text)=self.trio.as_mut().and_then(|w|w.loot_object(at,now)){
            self.broadcast(super::Event::Chat{id:0,text},None);
        }
    }

    pub(super) fn mission_tick(&mut self,states:&[(u8,u64,PlayerState)],now:u64){
        let Some(world)=self.trio.as_mut() else {return;};
        let due = world.flush_signals(now);
        for (id, event) in due { self.broadcast(event, Some(id)); }
        let world = self.trio.as_mut().unwrap();
        let allowed=world.rest_allowed(states,now);
        let roster_cancelled=std::mem::take(&mut world.rest_interrupted);
        let cancelled=world.rest.poll(allowed,now);
        let completed=world.completed;
        let count=world.viewers(now);
        let changed=count!=world.watching;
        let interrupted=!world.votes.is_empty() && (count>0 || states.len()!=world.size()
            || states.iter().any(|(_,t,_)|now.saturating_sub(*t)>=2_000_000));
        let expired=world.vote_start.is_some_and(|t|now.saturating_sub(t)>=120_000_000);
        if interrupted || expired {world.clear_votes();world.sync.invalidate_ballot();}
        let refresh=std::mem::take(&mut world.roster_changed) || expired || interrupted;
        let size=world.size();
        let sync_changed = world.sync.tick(count,size,now);
        world.watching=count;

        if changed || (refresh && count>0) {
            let text=if count==0 {"Crew scene: timer released".to_owned()}
                else {format!("Crew scene: {count}/{size} watching - crew timer paused")};
            self.broadcast(super::Event::Chat{id:0,text},None);
        }
        if cancelled || roster_cancelled {
            let reason=if roster_cancelled {"Сон отменён: состав группы изменился"}
                else if allowed {"Сон отменён: истекли 30 секунд ожидания"}
                else {"Сон отменён: группа больше не может отдыхать"};
            self.broadcast(super::Event::Chat{id:0,text:reason.into()},None);
            self.crew_status();
        }
        if refresh || sync_changed {
            self.story_command(0,"/story",now);
            let colors=self.trio.as_ref().unwrap().colors.clone();
            for (id,rgb) in colors { self.broadcast(super::Event::Chat{id:0,text:format!("Tag {id} {rgb:06X}")},None); }
        }
        if let Some(text)=self.trio.as_mut().and_then(|w|w.rally(states,now)){
            self.broadcast(super::Event::Chat{id:0,text},None);
        }
        if let Some(text)=self.trio.as_mut().and_then(|w|w.advance(states,now)){
            let w=self.trio.as_mut().unwrap();
            if w.completed!=completed {
                let keys:std::collections::BTreeSet<_>=self.players.values().map(|p|profile(&p.name)).collect();
                for key in keys {w.pay(key);}
                self.crew_status();
            }
            self.broadcast(super::Event::Chat{id:0,text},None);
        }
    }
}

impl Server {
    pub fn enable_duo(&mut self) {
        self.enable_trio();
        self.cfg.max_players=2;
        self.trio.as_mut().unwrap().duo=true;
    }

    pub fn enable_trio(&mut self) {
        self.trio=Some(World::default());
        self.cfg.max_players=3;
        self.cfg.ambient=true;
    }
}

#[cfg(test)]
fn align(states:&mut [(u8,u64,PlayerState)],now:u64) {
    RideHistory::default().align(states,now);
}

#[derive(Default)]
pub(super) struct RideHistory {
    // passenger -> (driver, model, assigned seat)
    seats: std::collections::BTreeMap<u8,(u8,u32,u8)>,
}

impl RideHistory {
    pub(super) fn forget(&mut self, id:u8) {
        self.seats.retain(|p,(driver,_,_)| *p!=id && *driver!=id);
    }

    pub(super) fn align(&mut self, states:&mut [(u8,u64,PlayerState)],now:u64) {
    let previous=std::mem::take(&mut self.seats);
    let mut seats=[0u32;4];
    // An incumbent keeps the requested seat even if a lower ID boards later.
    let mut order:Vec<_>=(0..states.len()).collect();
    order.sort_by_key(|&i| {
        let (id,_,p)=states[i];
        let held=previous.get(&id).is_some_and(|&(driver,model,seat)| {
            p.vehicle.is_some_and(|v|v.model==model && v.seat==seat)
                && (p.driver()==0 || p.driver()==driver)
        });
        (!held,id)
    });
    for i in order {
        let passenger_id=states[i].0;
        let (_,t,p)=states[i];
        let Some(v)=p.vehicle else {continue};
        if !(1..=16).contains(&v.seat) || v.model==0 || now.saturating_sub(t)>750_000 {continue;}
        // A passenger may still report the old driver after a seat swap.
        // Require fresh evidence of an exit. A silent driver may simply be lagging.
        let released = p.driver()!=0 && states.iter().any(|(id,stamp,s)| {
            *id==p.driver() && now.saturating_sub(*stamp)<=350_000 &&
                s.vehicle.is_none_or(|car|car.model!=v.model || (1..=16).contains(&car.seat))
        });
        if released { states[i].2.bind_driver(0); }
        let best=states.iter().filter_map(|(id,stamp,s)| {
            if !(1..=3).contains(id) { return None; }
            if released {
                // Only a known occupant of this ride can take over, never
                // a stranger passing in a matching car.
                let known=previous.get(&passenger_id).is_some_and(|&(driver,model,_)|
                    model==v.model && driver==*id);
                let boarded=previous.get(id).is_some_and(|&(driver,model,_)|
                    model==v.model && driver==p.driver());
                let together=previous.get(&passenger_id).is_some_and(|&(driver,model,_)|
                    driver==p.driver() && model==v.model);
                if !known && !(boarded && together) { return None; }
            } else if p.driver()!=0 && p.driver()!=*id { return None; }
            let car=s.vehicle?;
            if car.seat!=0 || car.model!=v.model || now.saturating_sub(*stamp)>750_000 {return None;}
            if (released || p.driver()==0) && matches!((car.colours,v.colours),(Some(a),Some(b)) if a!=b) {return None;}
            let delta=(car.pos[0]-v.pos[0]).hypot(car.pos[1]-v.pos[1]);
            let speed=car.vel[0].hypot(car.vel[1]).min(70.) as f64;
            let reach=3.0+speed*(0.15+stamp.abs_diff(t) as f64/1e6).min(0.55);
            let dz=(car.pos[2]-v.pos[2]).abs();
            let close=if p.driver()==*id {delta<80. && dz<12.} else {delta<reach && dz<4.};
            // Compare both observations at the passenger's timestamp. A car
            // one lane over can be closer to an old sample on a fast road.
            let dt=((t as f64-*stamp as f64)/1e6).clamp(-0.35,0.35);
            let error=|axis:usize| car.pos[axis]+dt*car.vel[axis] as f64-v.pos[axis];
            let separation=error(0).hypot(error(1)).hypot(error(2));
            let dv=(car.vel[0]-v.vel[0]).hypot(car.vel[1]-v.vel[1]) as f64;
            // Keep an inferred driver through small distance fluctuations.
            // Explicit bindings and all distance/age checks still take precedence.
            let same=previous.get(&passenger_id).is_some_and(|&(old,model,_)|old==*id && model==v.model);
            let score=separation+0.08*dv.min(50.)-if same {1.25} else {0.};
            close.then_some((score,car,*id))
        }).min_by(|a,b|a.0.total_cmp(&b.0));
        if let Some((_,mut car,driver))=best {
            let used=&mut seats[driver as usize];
            car.seat=if *used & (1u32<<v.seat)==0 {v.seat} else {
                (2u8..=16).find(|&slot|*used & (1u32<<slot)==0).unwrap_or(v.seat)
            };
            *used |= 1u32<<car.seat;
            self.seats.insert(passenger_id,(driver,car.model,car.seat));
            let passenger=&mut states[i].2;
            for k in 0..3 {passenger.pos[k]+=car.pos[k]-v.pos[k];}
            passenger.vel=car.vel;
            passenger.set_vehicle(Some(car));
            passenger.bind_driver(driver);
        }
    }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use senchmp_net::proto::VehicleState;
    fn rider(id:u8,seat:u8,x:f64)->(u8,u64,PlayerState){
        let mut p=PlayerState::default();
        p.pos=[x,0.,0.];
        p.set_vehicle(Some(VehicleState{model:7,seat,pos:p.pos,vel:[25.,0.,0.],..Default::default()}));
        (id,100_000,p)
    }
    #[test]
    fn incumbent_keeps_seat_until_exit_even_if_lower_id_boards() {
        let mut history=RideHistory::default();
        let mut pair=[rider(2,2,1.),rider(3,0,1.)];
        history.align(&mut pair,120_000);
        let mut trio=[rider(1,2,1.),rider(2,2,1.),rider(3,0,1.)];
        history.align(&mut trio,150_000);
        assert_eq!(trio.map(|e|e.2.vehicle.unwrap().seat),[3,2,0]);
        history.forget(3);
        assert!(history.seats.is_empty());
    }

    #[test]
    fn inferred_driver_stays_stable_in_traffic_but_explicit_switch_wins() {
        let mut history=RideHistory::default();
        for (x,expected) in [(0.1,1),(0.7,1),(1.0,3)] {
            let mut cars=[rider(1,0,0.),rider(2,2,x),rider(3,0,1.)];
            if x==1.0 { cars[1].2.bind_driver(3); }
            history.align(&mut cars,120_000);
            assert_eq!(cars[1].2.driver(),expected);
        }
    }

    #[test]
    fn delayed_passenger_prefers_car_on_the_same_trajectory() {
        let mut s=[rider(1,0,10.),rider(2,2,5.),rider(3,0,5.1)];
        s[0].1=300_000;
        s[2].1=300_000;
        align(&mut s,310_000);
        assert_eq!(s[1].2.driver(),1);
        assert_eq!(s[1].2.pos[0],10.);
    }

    #[test]
    fn parallel_roads_favor_the_same_floor_and_direction() {
        let mut s=[rider(1,0,1.),rider(2,2,1.),rider(3,0,1.4)];
        s[0].2.vehicle.as_mut().unwrap().pos[2]=3.;
        align(&mut s,120_000);
        assert_eq!(s[1].2.driver(),3);
        let mut s=[rider(1,0,1.),rider(2,2,1.),rider(3,0,1.4)];
        s[0].2.vehicle.as_mut().unwrap().vel[0]=-25.;
        align(&mut s,120_000);
        assert_eq!(s[1].2.driver(),3);
    }

    #[test]
    fn third_rider_follows_the_new_driver_despite_a_late_seat_report() {
        let mut history=RideHistory::default();
        let mut crew=[rider(1,0,1.),rider(2,2,1.),rider(3,3,1.)];
        history.align(&mut crew,110_000);
        assert_eq!(crew[2].2.driver(),1);
        for now in [150_000,200_000] {
            crew=[rider(1,2,2.),rider(2,0,2.),rider(3,3,1.)];
            crew[2].2.bind_driver(1);
            history.align(&mut crew,now);
            assert_eq!(crew[2].2.driver(),2);
            assert_eq!(crew[2].2.vehicle.unwrap().seat,3);
            assert_eq!(crew[2].2.pos[0],2.);
        }
    }

    #[test]
    fn exit_does_not_transfer_a_rider_to_unrelated_traffic() {
        let mut crew=[rider(1,0,1.),rider(2,2,1.),rider(3,0,1.1)];
        crew[1].2.bind_driver(1);
        crew[0].2.set_vehicle(None);
        align(&mut crew,150_000);
        assert_eq!(crew[1].2.driver(),0);
        assert_eq!(crew[1].2.pos[0],1.);
    }

    #[test]
    fn delayed_passenger_sticks_to_confirmed_driver_only(){
        let mut s=[rider(1,0,31.),rider(2,2,1.),rider(3,0,1.1)];
        s[1].2.bind_driver(1);
        align(&mut s,200_000);
        assert_eq!(s.map(|r|r.2.pos[0]),[31.,31.,1.1]);
        assert_eq!(s.map(|r|r.2.driver()),[0,1,0]);
    }
    #[test]
    fn separate_drivers_never_merge(){
        let mut s=[rider(1,0,1.),rider(2,0,2.)];
        align(&mut s,200_000);
        assert_eq!(s.map(|r|r.2.pos[0]),[1.,2.]);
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
    pub(super) fn rally_status(&self) -> Option<String> {
        let [x,y,z] = self.checkpoint?;
        let n=self.size();
        Some(format!("Crew rally {n}/{n}: {x:.2} {y:.2} {z:.2}"))
    }

    fn rally(&mut self, states: &[(u8,u64,PlayerState)], now: u64) -> Option<String> {
        let pending = self.gathering.take();
        if states.len() != self.size() || states.iter().any(|(_,t,p)| {
            now.saturating_sub(*t) >= 1_000_000 || p.health == 0 || p.flags & senchmp_net::proto::flags::DEAD != 0
        }) {
            return None;
        }
        let mut source = None;
        for (&id,(t,event)) in &self.signals {
            if now.saturating_sub(*t) >= 6_000_000 { continue; }
            if let super::Event::Mission {active,scene,points,..} = event {
                if *scene { return None; }
                if *active {
                    if source.is_none() { source = Some((id,points)); }
                }
            }
        }
        let (id,points) = source?;
        let &goal = points.iter().find(|&&p| {
            p.iter().all(|v| v.is_finite() && v.abs() <= 50000.) &&
            // If several games report missions, require the same destination on each.
            self.signals.values().all(|(at,ev)| {
                if now.saturating_sub(*at) >= 6_000_000 { return true; }
                match ev {
                    super::Event::Mission {active:true,points:other,..} =>
                        other.iter().any(|q| distance(q.map(f64::from),p.map(f64::from)) < 3.),
                    _ => true,
                }
            }) && states.iter().all(|(_,_,s)| {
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
        self.rally_status()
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

// These are voluntary crew milestones, never native game completion events.
fn profile(name: &str) -> [u8;32] {
    senchmp_net::proto::sha256(name.to_ascii_lowercase().as_bytes())
}

impl World {
    pub(super) fn clear_votes(&mut self) {
        self.votes.clear();
        self.vote_start=None;
    }

    fn stage(&self, crew:&[(u8,[u8;32])]) -> Option<u32> {
        if crew.len()!=self.size() {return None;}
        crew.iter().map(|(_,key)|self.progress.get(key).copied().unwrap_or(0)).min()
    }

    fn vote(&mut self, crew:&[(u8,[u8;32])], id:u8, next:u32, now:u64) -> bool {
        if self.viewers(now)>0 { self.clear_votes(); return false; }
        if self.vote_start.is_some_and(|t|now.saturating_sub(t)>=120_000_000) {
            self.clear_votes();
        }
        if self.stage(crew).and_then(|n|n.checked_add(1))!=Some(next)
            || !crew.iter().any(|(i,_)|*i==id) {return false;}
        let missing=crew.iter().filter(|(_,key)|!self.progress.contains_key(key)).count();
        let new_accounts=crew.iter().filter(|(_,key)|self.progress.get(key).copied().unwrap_or(0)<next
            && !self.wallets.contains_key(key)).count();
        // Never advance story progress if any earned reward cannot be stored.
        if self.progress.len()+missing>128 || self.wallets.len()+new_accounts>128 {return false;}
        self.vote_start.get_or_insert(now);
        self.votes.insert(id);
        if !crew.iter().all(|(i,_)|self.votes.contains(i)) {return false;}
        for (_,key) in crew {
            if self.progress.get(key).copied().unwrap_or(0)<next {self.pay(*key);}
            let value=self.progress.entry(*key).or_default();
            *value=(*value).max(next);
        }
        self.revision=self.revision.wrapping_add(1);
        self.clear_votes();
        true
    }
}

impl Server {
    pub(super) fn story_command(&mut self,id:u8,text:&str,now:u64) {
        let Some(w)=self.trio.as_mut() else {return;};
        let crew:Vec<_>=self.players.iter().map(|(&i,p)|(i,profile(&p.name))).collect();
        let size=w.size();
        let viewers=w.viewers(now);
        let mut notify=w.sync.tick(viewers,size,now) || id==0;
        if let Some((who,token))=text.strip_prefix("/story drive ").and_then(|v|v.split_once(' ')) {
            if let (Ok(candidate),Ok(epoch))=(who.parse::<u8>(),token.parse::<u64>()){
                let ids:Vec<_>=crew.iter().map(|(i,_)|*i).collect();
                if ids.len()==size && viewers==0 && w.sync.pick(id,candidate,epoch,&ids,now){
                    w.clear_votes();
                    notify=true;
                }
            }
        }
        if let Some((action,token)) = text.strip_prefix("/story ").and_then(|s|s.split_once(' ')) {
            if let Ok(epoch)=token.parse::<u64>() {
                if crew.iter().any(|(i,_)|*i==id) && w.stage(&crew).is_some()
                    && w.sync.act(id,action,epoch,size,viewers,now) {
                    if action!="skip" { w.clear_votes(); }
                    notify=true;
                }
            }
        }
        if text=="/story cancel" || w.vote_start.is_some_and(|t|now.saturating_sub(t)>=120_000_000) {
            if w.vote_start.is_some(){w.sync.invalidate_ballot();}
            w.clear_votes();
            notify=true;
        }
        if let Some(n)=text.strip_prefix("/story confirm ").and_then(|body| {
            match body.split_once(' ') {
                Some((n,token)) if token.parse::<u64>().ok()==Some(w.sync.epoch) => n.parse::<u32>().ok(),
                None if w.sync.legacy_vote() => body.parse::<u32>().ok(),
                _ => None,
            }
        }) {
            let old=w.votes.len();
            let fresh=crew.len()==size && self.players.values().all(|p|
                p.state.is_some_and(|(t,_)|now.saturating_sub(t)<2_000_000));
            if !fresh {
                w.clear_votes();
                w.sync.invalidate_ballot();
                notify=true;
                if let Some(p)=self.players.get_mut(&id) {
                    p.conn.send_event(super::Event::Chat{id:0,text:"Ждём подключения всей группы для зачёта задания".into()});
                }
            } else if w.sync.can_finish() && w.vote(&crew,id,n,now) {
                w.sync.reset();
                notify=true;
            }
            notify |= old!=w.votes.len();
        }
        let next=w.stage(&crew).and_then(|n|n.checked_add(1)).unwrap_or(0);
        for (i,key) in crew {
            if !notify && i!=id {continue;}
            let personal=w.progress.get(&key).copied().unwrap_or(0);
            let prefix=if w.duo {"Duo log"} else {"Story log"};
            let text=format!("{prefix}: {personal} {next} {}",w.votes.len());
            if let Some(p)=self.players.get_mut(&i) {
                p.conn.send_event(super::Event::Chat{id:0,text});
                p.conn.send_event(super::Event::Chat{id:0,text:w.sync.message()});
                p.conn.send_event(super::Event::Chat{id:0,text:w.sync.ballot()});
            }
        }
        self.crew_status();
    }
}

#[test]
fn crew_replay_never_rewinds_personal_progress() {
    let mut w=World::default();
    let crew=[(1,profile("Alpha")),(2,profile("B")),(3,profile("C"))];
    w.progress.insert(profile("alpha"),7);
    assert_eq!(w.stage(&crew),Some(0));
    assert!(!w.vote(&crew[..2],1,1,0));
    assert!(!w.vote(&crew,1,2,0));
    assert!(!w.vote(&crew,1,1,0));
    assert!(!w.vote(&crew,1,1,1));
    assert!(!w.vote(&crew,2,1,2));
    assert!(!w.vote(&crew,3,1,120_000_000));
    assert_eq!(w.votes.len(),1);
    assert!(!w.vote(&crew,2,1,120_000_001));
    assert!(w.vote(&crew,1,1,120_000_002));
    assert_eq!(w.stage(&crew),Some(1));
    assert_eq!(w.progress[&profile("Alpha")],7);
    assert!(!w.wallets.contains_key(&profile("Alpha")));
    assert_eq!(w.wallets[&profile("B")],100);
    assert_eq!(w.wallets[&profile("C")],100);
    assert!(!w.vote(&crew,3,1,120_000_003));
    assert!(w.votes.is_empty());
}

#[test]
fn duo_pauses_during_cutscene_and_does_not_count_stale_signals() {
    let mut w=World{duo:true,..Default::default()};
    w.loot_object([1.,2.,3.],0);
    let team=|t|[1,2].map(|id|(id,t,PlayerState{health:100,..Default::default()}));
    w.signals.insert(1,(10,super::Event::Mission{id:1,scene:true,active:true,points:vec![]}));
    w.advance(&team(10),10);
    assert_eq!(w.job.as_ref().unwrap().paused,Some(10));
    w.advance(&team(6_000_010),6_000_010);
    assert_eq!(w.job.as_ref().unwrap().deadline,906_000_000);
    w.advance(&team(7_000_000)[..1],7_000_000);
    assert!(w.job.as_ref().unwrap().paused.is_some());
}

#[test]
fn no_stage_confirmation_during_a_scene_even_if_only_one_peer_is_watching() {
    let mut w=World{duo:true,..Default::default()};
    let party=[(1,profile("one")),(2,profile("two"))];
    assert!(!w.vote(&party,1,1,1));
    w.signals.insert(1,(2,super::Event::Mission{id:1,scene:true,active:true,points:vec![]}));
    assert!(!w.vote(&party,2,1,3));
    assert!(w.votes.is_empty());
    w.signals.clear();
    assert!(!w.vote(&party,2,1,4));
    assert!(w.vote(&party,1,1,5));
}

#[test]
fn duo_rally_accepts_matching_missions_but_not_different_floors() {
    let mut w=World::default();
    w.duo=true;
    let team=|t| [1,2].map(|id|(id,t,PlayerState{pos:[1.,2.,3.],health:100,..Default::default()}));
    let signal=|id,z| (0,super::Event::Mission{id,active:true,scene:false,points:vec![[1.,2.,z]]});
    w.signals.insert(1,signal(1,3.));
    w.signals.insert(2,signal(2,8.));
    assert!(w.rally(&team(0),0).is_none());
    assert!(w.rally(&team(2_000_000),2_000_000).is_none());
    w.signals.insert(2,signal(2,3.1));
    assert!(w.rally(&team(2_100_000),2_100_000).is_none());
    assert!(w.rally(&team(4_100_000),4_100_000).is_some());
}

// Rest is a server-clock vote, never a request to change a local save.
#[derive(Default)]
struct Rest {
    generation:u64,
    votes:std::collections::BTreeSet<u8>,
    start:Option<u64>,
}
impl Rest {
    fn cancel(&mut self) {
        self.generation=self.generation.wrapping_add(1);
        self.votes.clear();
        self.start=None;
    }
    fn poll(&mut self, allowed:bool, now:u64)->bool {
        if self.start.is_some_and(|start| !allowed || now.saturating_sub(start)>=30_000_000) {
            self.cancel();
            return true;
        }
        false
    }
    fn vote(&mut self, id:u8, size:usize, generation:u64, now:u64)->bool {
        if generation!=self.generation || self.poll(true,now) {return false;}
        self.start.get_or_insert(now);
        self.votes.insert(id);
        if self.votes.len()!=size {return false;}
        self.cancel();
        true
    }
}

impl World {
    fn rest_allowed(&self, states:&[(u8,u64,PlayerState)],now:u64)->bool {
        states.len()==self.size() && self.job.is_none() && self.votes.is_empty()
        && self.sync.legacy_vote() && self.sync.can_finish()
        && states.iter().all(|(id,t,p)| now.saturating_sub(*t)<1_000_000 && p.health>0
            && p.flags & senchmp_net::proto::flags::DEAD==0 && p.vehicle.is_none()
            && !self.wanted.get(id).is_some_and(|(level,_)|*level>0))
        && !self.signals.values().any(|(t,e)| now.saturating_sub(*t)<6_000_000 &&
            matches!(e,super::Event::Mission{scene:true,..}|super::Event::Mission{active:true,..}))
    }

    fn pay(&mut self,key:[u8;32]) {
        if self.wallets.len()>=128 && !self.wallets.contains_key(&key) {return;}
        let balance=self.wallets.entry(key).or_default();
        *balance=balance.saturating_add(100);
        self.revision=self.revision.wrapping_add(1);
    }
}

impl Server {
    fn crew_status(&mut self) {
        let Some(w)=&self.trio else {return;};
        for p in self.players.values_mut() {
            let balance=w.wallets.get(&profile(&p.name)).copied().unwrap_or(0);
            let text=format!("Crew bank: {balance} {} {} {}",w.rest.generation,w.rest.votes.len(),w.size());
            p.conn.send_event(super::Event::Chat{id:0,text});
        }
    }

    pub(super) fn rest_command(&mut self,id:u8,line:&str,now:u64) {
        let Some((action,token))=line.split_once(' ') else {return;};
        let Ok(generation)=token.parse::<u64>() else {return;};
        let states:Vec<_>=self.players.values().filter_map(|p|p.state.map(|(t,s)|(p.id,t,s))).collect();
        let Some(w)=self.trio.as_mut() else { return; };
        if !self.players.contains_key(&id) || generation!=w.rest.generation {return;}
        let allowed=w.rest_allowed(&states,now);
        if w.rest.poll(allowed,now) || (action=="/awake" && w.rest.start.is_some()) {
            if w.rest.start.is_some() {w.rest.cancel();}
            self.broadcast(super::Event::Chat{id:0,text:"Сон отменён".into()},None);
        } else if action=="/sleep" && allowed {
            if w.rest.votes.contains(&id) {return;}
            if w.rest.vote(id,w.size(),generation,now) {
                w.sleep_minutes=(w.sleep_minutes+480)%1440;
                w.revision=w.revision.wrapping_add(1);
                let minutes=self.clock_minutes(now);
                self.broadcast(super::Event::Clock{minutes},None);
                self.broadcast(super::Event::Chat{id:0,text:"Группа отдохнула 8 часов".into()},None);
            }
        } else {
            if let Some(p)=self.players.get_mut(&id) {
                p.conn.send_event(super::Event::Chat{id:0,text:"Сон доступен всей группе пешком вне заданий и розыска".into()});
            }
            return;
        }
        self.crew_status();
    }
}

#[test]
fn sleep_requires_unanimity_and_expires() {
    for size in [2,3] {
        let mut r=Rest::default();
        assert!(!r.vote(1,size,0,0));
        assert!(!r.vote(1,size,0,1));
        assert!(r.poll(true,30_000_000));
        assert!(!r.vote(2,size,0,31_000_000));
        for id in 1..=size as u8 {assert_eq!(r.vote(id,size,1,32_000_000),id==size as u8);}
        assert!(!r.vote(1,size,1,33_000_000));
    }
}

#[test]
fn roster_change_invalidates_sleep_and_pending_reward(){
    let mut w=World{duo:true,..Default::default()};
    let party=[(1,profile("one")),(2,profile("two"))];
    assert!(!w.rest.vote(1,2,0,0));
    w.roster_changed();
    assert!(w.rest_interrupted);
    assert!(!w.rest.vote(2,2,0,10));
    assert!(w.rest.votes.is_empty());
    assert!(!w.vote(&party,1,1,20));
    w.roster_changed();
    assert!(!w.vote(&party,2,1,30));
    assert!(w.wallets.is_empty());
    assert!(w.vote(&party,1,1,40));
    assert!(!w.vote(&party,1,1,50));
    assert_eq!(w.wallets[&party[0].1],100);
    assert_eq!(w.wallets[&party[1].1],100);
}

#[test]
fn insufficient_wallet_room_never_commits_partial_reward(){
    let mut w=World{duo:true,..Default::default()};
    let party=[(1,profile("one")),(2,profile("two"))];
    for i in 0..127u8 {w.wallets.insert([i;32],50);}
    assert!(!w.vote(&party,1,1,10));
    assert!(!w.vote(&party,2,1,20));
    assert!(w.progress.is_empty() && w.votes.is_empty());
    assert_eq!(w.wallets.len(),127);
}

#[test]
fn queued_goal_cannot_outlive_a_scene_change_or_reconnect() {
    let mut w = World::default();
    let goal = |x| super::Event::Mission { id:2, active:true, scene:false, points:vec![[x,0.,0.]] };
    let end = super::Event::Mission { id:2, active:false, scene:false, points:vec![] };
    assert!(w.signal(2, goal(1.), 0).is_some());
    assert!(w.signal(2, goal(2.), 50_000).is_none());
    assert!(w.signal(2, goal(3.), 100_000).is_none());
    assert!(w.flush_signals(199_999).is_empty());
    assert_eq!(w.flush_signals(200_000), vec![(2,goal(3.))]);
    assert!(w.signal(2, goal(4.), 210_000).is_none());
    assert_eq!(w.signal(2, end.clone(), 220_000), Some(end));
    assert!(w.flush_signals(500_000).is_empty());
    assert!(w.signal(2, goal(5.), 600_000).is_some());
    assert!(w.signal(2, goal(6.), 610_000).is_none());
    w.forget_signal(2);
    assert!(w.flush_signals(900_000).is_empty());
    assert!(w.signals.is_empty());
}
