//! Replicated observations, isolated from the local game and its save files.
use std::{sync::Mutex,time::{Instant,Duration}};
use senchmp_proto::Event;

#[derive(Clone,Debug,Default,PartialEq)]
pub struct View {
    pub active: bool,
    pub scene: bool,
    pub points:Vec<[f32;3]>,
}

static CURRENT: Mutex<Option<(Instant,View)>>=Mutex::new(None);
static JOB:Mutex<Option<String>>=Mutex::new(None);
static LOCAL: Mutex<Option<View>>=Mutex::new(None);
static OTHERS: Mutex<[Option<(Instant,View)>;3]>=Mutex::new([None,None,None]);

pub fn publish(view:View) {
    if let Ok(mut slot)=CURRENT.lock(){*slot=Some((Instant::now(),view.clone()));}
    if let Ok(mut slot)=LOCAL.lock(){*slot=Some(view);}
}

pub fn take()->Option<Event>{
    let View{active,scene,points}=LOCAL.lock().ok()?.take()?;
    Some(Event::Mission{id:0,active,scene,points})
}

static SIZE:std::sync::atomic::AtomicUsize=std::sync::atomic::AtomicUsize::new(3);
pub fn crew_size()->usize { SIZE.load(std::sync::atomic::Ordering::Relaxed) }

pub fn reset(){
    SIZE.store(3,std::sync::atomic::Ordering::Relaxed);
    let _=take();
    if let Ok(mut slot)=DRIVER.lock(){*slot=None;}
    if let Ok(mut state)=BANK.lock(){*state=None;}
    if let Ok(mut state)=SYNC.lock(){*state=None;}
    if let Ok(mut log)=STORY.lock(){*log=None;}
    if let Ok(mut point)=RALLY.lock(){*point=None;}
    if let Ok(mut slot)=CURRENT.lock(){*slot=None;}
    if let Ok(mut slot)=JOB.lock(){*slot=None;}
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
    if old.scene!=view.scene {
        Some(format!("Story #{id}: {}",if view.scene {"cutscene"} else {"back in game"}))
    } else if old.active!=view.active {
        Some(format!("Story #{id}: {}",if view.active {"mission detected"} else {"mission signal ended"}))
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

pub fn set_job(text:&str) {
    if let Ok(mut j)=JOB.lock(){*j=Some(text.to_owned());}
}
pub fn job()->Option<String>{JOB.lock().ok()?.clone()}

pub fn views()->Vec<(u8,View)> {
    let me=super::LOCAL_ID.load(std::sync::atomic::Ordering::Relaxed);
    let mut list=Vec::new();
    if let Ok(current)=CURRENT.lock(){
        if let Some((at,v))=current.as_ref(){
            if me!=0 && at.elapsed()<Duration::from_secs(6) {list.push((me,v.clone()));}
        }
    }
    if let Ok(peers)=OTHERS.lock(){
        for (i,slot) in peers.iter().enumerate(){
            if let Some((at,v))=slot {
                if at.elapsed()<Duration::from_secs(6){list.push((i as u8+1,v.clone()));}
            }
        }
    }
    list
}

pub fn near_objective(player:[f32;3],p:[f32;3])->bool {
    (p[0]-player[0]).hypot(p[1]-player[1])<=15. && (p[2]-player[2]).abs()<=5.
}

#[test]
fn different_floors_are_not_the_same_objective(){
    let p=[11.,2.,3.];
    assert!(near_objective([12.,1.,3.],p));
    assert!(!near_objective([11.,2.,15.],p));
    assert!(!near_objective([40.,2.,3.],p));
}

static RALLY: Mutex<Option<[f32;3]>> = Mutex::new(None);

fn parse_rally(text:&str) -> Option<[f32;3]> {
    let mut fields=text.strip_prefix("Crew rally 3/3: ").or_else(||text.strip_prefix("Crew rally 2/2: "))?.split_ascii_whitespace();
    let mut point=[0f32;3];
    for v in &mut point {
        *v=fields.next()?.parse().ok()?;
        if !v.is_finite() || v.abs()>50000. {return None;}
    }
    fields.next().is_none().then_some(point)
}

pub fn receive_rally(text:&str) -> bool {
    let Some(point)=parse_rally(text) else {return false;};
    let Ok(mut slot)=RALLY.lock() else {return false;};
    *slot=Some(point);
    true
}

pub fn rally() -> Option<[f32;3]> {
    *RALLY.lock().ok()?
}

#[test]
fn rally_coordinates_are_bounded_and_complete() {
    assert_eq!(parse_rally("Crew rally 3/3: 12.25 -1.50 0.00"), Some([12.25,-1.5,0.]));
    for bad in ["1 2","1 NaN 3","50001 0 0","1 2 3 extra","1 2 inf"] {
        assert!(parse_rally(&format!("Crew rally 3/3: {bad}")).is_none());
    }
}

static STORY:Mutex<Option<(Instant,[u32;3])>>=Mutex::new(None);

pub fn receive_story(text:&str)->Option<String>{
    let (size,body)=if let Some(body)=text.strip_prefix("Duo log: ") {
        (2,body)
    } else {(3,text.strip_prefix("Story log: ")?)};
    let mut fields=body.split_ascii_whitespace();
    let mut values=[0u32;3];
    for v in &mut values {*v=fields.next()?.parse().ok()?;}
    let [personal,next,votes]=values;
    if fields.next().is_some() || votes>=size as u32 {return None;}
    SIZE.store(size,std::sync::atomic::Ordering::Relaxed);
    *STORY.lock().ok()?=Some((Instant::now(),values));
    Some(if next==0 {format!("Story log: {personal} saved. Waiting for {size} players.")}
        else {format!("Story log: personal {personal} / next {next} / votes {votes}/{size}")})
}

pub fn story()->Option<[u32;3]> {
    let (at,v)=(*STORY.lock().ok()?)?;
    (at.elapsed()<Duration::from_secs(30) || coordination().is_some()).then_some(v)
}

#[test]
fn duo_rally_is_valid_but_partial_groups_are_not() {
    assert_eq!(parse_rally("Crew rally 2/2: 5 6 7"),Some([5.,6.,7.]));
    assert!(parse_rally("Crew rally 1/2: 5 6 7").is_none());
}

static SYNC:Mutex<Option<[u64;5]>>=Mutex::new(None);

fn parse_sync(text:&str)->Option<[u64;5]> {
    let mut fields=text.strip_prefix("Crew sync: ")?.split_ascii_whitespace();
    let mut v=[0;5];
    for x in &mut v { *x=fields.next()?.parse().ok()?; }
    let [_,phase,ready,scene,skip]=v;
    (fields.next().is_none() && phase<=2 && ready<3 && scene<=1 && skip<=3 && (scene==1 || skip==0)).then_some(v)
}

pub fn coordination()->Option<[u64;5]> { *SYNC.lock().ok()? }

pub fn receive_sync(text:&str)->Option<String>{
    let state=parse_sync(text)?;
    let mut slot=SYNC.lock().ok()?;
    if slot.is_some_and(|old|old[0]>state[0]) {return None;}
    let old=slot.replace(state);
    if old==Some(state){return None;}
    let [_,phase,ready,scene,skip]=state;
    let size=crew_size();
    if scene==1 && skip>0 {
        return Some(if skip==size as u64 {"Все согласны. Пропустите ролик в игре.".into()}
            else {format!("Пропуск ролика: {skip}/{size}")});
    }
    if ready>0 {return Some(format!("Готовы: {ready}/{size}"));}
    if old.map(|s|s[1])==Some(phase) {return None;}
    match phase {
        1=>Some("Все готовы. Начинайте задание.".into()),
        2=>Some("Провал. Подтвердите повтор в F8.".into()),
        _=>None,
    }
}

#[test]
fn crew_sync_bounds() {
    assert_eq!(parse_sync("Crew sync: 7 1 0 1 3"),Some([7,1,0,1,3]));
    for bad in ["7 3 0 1 1","7 0 0 0 2","7 1 1 1","7 0 0 1 4","7 0 0 0 0 1"] {
        assert!(parse_sync(&format!("Crew sync: {bad}")).is_none());
    }
}

static BANK:Mutex<Option<[u64;4]>>=Mutex::new(None);
pub fn bank()->Option<[u64;4]> { *BANK.lock().ok()? }
pub fn receive_bank(text:&str)->Option<String> {
    let mut fields=text.strip_prefix("Crew bank: ")?.split_ascii_whitespace();
    let mut state=[0u64;4];
    for x in &mut state {*x=fields.next()?.parse().ok()?;}
    let [balance,epoch,votes,size]=state;
    if fields.next().is_some() || !(2..=3).contains(&size) || votes>=size {return None;}
    let mut slot=BANK.lock().ok()?;
    if slot.is_some_and(|s|s[1]>epoch || s==state){return None;}
    let old=slot.replace(state)?;
    if balance>old[0] {Some(format!("Награда SenchMP +{} · Баланс {balance}",balance-old[0]))}
    else if votes>0 {Some(format!("Сон на 8 часов · {votes}/{size} · Ответь в F8"))}
    else {None}
}

static DRIVER:Mutex<Option<[u64;6]>>=Mutex::new(None);
pub fn ballot()->Option<[u64;6]>{*DRIVER.lock().ok()?}
pub fn elected()->u8 {
    match (coordination(),ballot()) {
        (Some([epoch,1,..]),Some([e,id,..])) if epoch==e=>id as u8,
        _=>0,
    }
}
pub fn receive_driver(text:&str)->Option<String>{
    let mut fields=text.strip_prefix("Crew driver: ")?.split_ascii_whitespace();
    let mut values=[0u64;6];
    for v in &mut values {*v=fields.next()?.parse().ok()?;}
    let [epoch,id,a,b,c,tied]=values;
    if fields.next().is_some() || id>3 || a>3 || b>3 || c>3 || a+b+c>3 || tied>1{return None;}
    let mut slot=DRIVER.lock().ok()?;
    if slot.is_some_and(|s|s[0]>epoch || s==values){return None;}
    let old=slot.replace(values);
    if tied==1{return Some("Ничья. Выберите водителя заново в F8.".into());}
    if id!=0 && old.is_none_or(|v|v[1]!=id){return Some(format!("Водитель №{id}. Можно начинать."));}
    if a+b+c>0 {return Some(format!("Голосование за водителя в F8 · {}/{}",a+b+c,crew_size()));}
    None
}

pub fn same_cockpit(pilot:u8,me:u8,peer:u8,seat:u8,model:u32,local_model:u32,distance:f32,lost:bool)->bool {
    pilot!=0 && me!=0 && me!=peer && !lost && seat==0 && model!=0 && model==local_model
        && distance.is_finite() && distance<=12.
}

#[test]
fn shared_seat_rejects_normal_passengers_and_unrelated_vehicles(){
    assert!(same_cockpit(1,2,1,0,9,9,2.,false));
    assert!(same_cockpit(1,1,2,0,9,9,2.,false));
    assert!(!same_cockpit(0,1,2,0,9,9,2.,false));
    assert!(!same_cockpit(1,1,2,2,9,9,2.,false));
    assert!(!same_cockpit(1,1,2,0,8,9,2.,false));
    assert!(!same_cockpit(1,1,2,0,9,9,15.,false));
    assert!(!same_cockpit(1,1,2,0,9,9,2.,true));
}
