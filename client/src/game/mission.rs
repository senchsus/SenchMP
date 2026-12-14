//! Replicated observations, isolated from the local game and its save files.
use std::{sync::Mutex,time::{Instant,Duration}};
use revived_proto::Event;

#[derive(Clone,Debug,Default,PartialEq)]
pub struct View {
    pub active: bool,
    pub scene: bool,
    pub points:Vec<[f32;3]>,
}

static LOCAL: Mutex<Option<View>>=Mutex::new(None);
static OTHERS: Mutex<[Option<(Instant,View)>;3]>=Mutex::new([None,None,None]);

pub fn publish(view:View) {
    if let Ok(mut slot)=LOCAL.lock(){*slot=Some(view);}
}

pub fn take()->Option<Event>{
    let View{active,scene,points}=LOCAL.lock().ok()?.take()?;
    Some(Event::Mission{id:0,active,scene,points})
}

pub fn reset(){
    let _=take();
    if let Ok(mut peers)=OTHERS.lock(){*peers=[None,None,None];}
}

pub fn remove(id:u8){
    if (1..=3).contains(&id) {
        if let Ok(mut peers)=OTHERS.lock(){peers[id as usize-1]=None;}
    }
}

pub fn receive(id:u8,view:View)->Option<String>{
    if !(1..=3).contains(&id) || !super::trio() {return None;}
    let mut peers=OTHERS.lock().ok()?;
    let slot=&mut peers[id as usize-1];
    let last=slot.replace((Instant::now(),view.clone()));
    let old=last.map(|(_,v)|v).unwrap_or_default();
    if old.active!=view.active {
        Some(format!("Story #{id}: {}",if view.active {"mission detected"} else {"mission signal ended"}))
    } else if old.scene!=view.scene {
        Some(format!("Story #{id}: {}",if view.scene {"cutscene"} else {"back in game"}))
    } else {None}
}

fn unique(out:&[[f32;3]],p:[f32;3])->bool {
    p.iter().all(|v|v.is_finite() && v.abs()<=50000.) &&
    !out.iter().any(|q|(q[0]-p[0]).hypot(q[1]-p[1])<3. && (q[2]-p[2]).abs()<4.)
}

pub fn remote_points(local:&[[f32;3]])->Vec<(u8,[f32;3])>{
    let mut out=Vec::new();
    if let Ok(mut peers)=OTHERS.lock() {
        for (i,slot) in peers.iter_mut().enumerate(){
            if slot.as_ref().is_some_and(|(t,_)|t.elapsed()>Duration::from_secs(6)){*slot=None;}
            if let Some((_,v))=slot {
                for (j,&pt) in v.points.iter().take(4).enumerate(){
                    if unique(local,pt) && out.iter().all(|&(_,q)|unique(&[q],pt)){
                        out.push((200+(i*4+j) as u8,pt));
                    }
                }
            }
        }
    }
    out
}

#[test]
fn vertical_separation_and_duplicate_filter(){
    let native=[[7.,8.,9.]];
    assert!(!unique(&native,[7.1,8.,9.]));
    assert!(unique(&native,[7.,8.,18.]));
    assert!(!unique(&[],[0.,f32::NAN,0.]));
}
