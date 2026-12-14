//! A single vehicle transform is used for the driver and both passengers.
use super::{Server,PlayerState};

#[derive(Default)]
pub(super) struct World {}

impl Server {
    pub fn enable_trio(&mut self) {
        self.trio=Some(World::default());
        self.cfg.max_players=3;
        self.cfg.ambient=true;
    }
}

pub(super) fn align(states:&mut [(u8,u64,PlayerState)],now:u64) {
    for i in 0..states.len() {
        let (_,t,p)=states[i];
        let Some(v)=p.vehicle else {continue};
        if !(1..=16).contains(&v.seat) || v.model==0 || now.saturating_sub(t)>750_000 {continue;}
        let best=states.iter().filter_map(|(_,stamp,s)| {
            let car=s.vehicle?;
            if car.seat!=0 || car.model!=v.model || now.saturating_sub(*stamp)>750_000 {return None;}
            if matches!((car.colours,v.colours),(Some(a),Some(b)) if a!=b) {return None;}
            let delta=(car.pos[0]-v.pos[0]).hypot(car.pos[1]-v.pos[1]);
            let speed=car.vel[0].hypot(car.vel[1]).min(70.) as f64;
            let reach=3.0+speed*(0.15+stamp.abs_diff(t) as f64/1e6).min(0.55);
            (delta<reach && (car.pos[2]-v.pos[2]).abs()<4.).then_some((delta,car))
        }).min_by(|a,b|a.0.total_cmp(&b.0));
        if let Some((_,mut car))=best {
            car.seat=v.seat;
            let passenger=&mut states[i].2;
            for k in 0..3 {passenger.pos[k]+=car.pos[k]-v.pos[k];}
            passenger.vel=car.vel;
            passenger.set_vehicle(Some(car));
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
