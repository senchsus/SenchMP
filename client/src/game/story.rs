use std::sync::{Mutex, OnceLock};

#[derive(Default)]
struct State { active: bool, point: Option<[f32;3]> }
static STATE: Mutex<State> = Mutex::new(State { active:false, point:None });

pub fn enabled() -> bool {
    static OPT: OnceLock<bool> = OnceLock::new();
    *OPT.get_or_init(|| std::env::var("SENCH_TRIO").as_deref()==Ok("1"))
}

pub fn reset() {
    if let Ok(mut s)=STATE.lock() { *s=State::default(); }
}
pub fn active() -> bool { STATE.lock().is_ok_and(|s| s.active) }
pub fn point() -> Option<[f32;3]> { STATE.lock().ok()?.point }

fn parse_point(raw:&str) -> Option<[f32;3]> {
    let mut nums=raw.split_ascii_whitespace();
    let mut pos=[0f32;3];
    for v in &mut pos {
        *v=nums.next()?.parse().ok()?;
        if !v.is_finite() || v.abs()>=50000. {return None;}
    }
    nums.next().is_none().then_some(pos)
}

pub fn receive(text:&str) {
    if !enabled() { return; }
    let Ok(mut s)=STATE.lock() else { return; };
    match text {
        "[Story] on" => s.active=true,
        "[Story] off" => *s=State::default(),
        "[Story] clear" => s.point=None,
        _ if s.active => if let Some(raw)=text.strip_prefix("[Story] point ") {
            s.point=parse_point(raw);
        },
        _ => {}
    }
}

#[test]
fn bounds() {
    assert_eq!(parse_point("-1 3.5 0"),Some([-1.,3.5,0.]));
    for bad in ["NaN 1 1","1 inf 0","50000 0 0","1 2","1 2 3 4"] {assert!(parse_point(bad).is_none());}
}
