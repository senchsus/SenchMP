//! Private, opt-in trio. Only server-origin messages (id 0) control the UI.
//! This channel never carries file paths, executable commands or save data.
use super::{Event, Server};

#[derive(Default)]
pub(super) struct Trio {
    votes: u8,
    active: bool,
    stage: u32,
    phase: Option<u8>,
    last_sample: Option<u64>,
    last_mark: Option<u64>,
}

impl Server {
    pub(super) fn story_notice(&mut self, msg: &str) {
        self.broadcast(Event::Chat { id: 0, text: format!("[Story] {msg}") }, None);
    }

    pub(super) fn story_command(&mut self, id: u8, text: &str, now: u64) -> bool {
        if id == 0 || id > 3 { return false; }
        let bit = 1u8 << (id - 1);
        match text {
            "/ready" if self.players.len()==3 => {
                if self.story.votes & bit != 0 { return true; }
                self.story.votes |= bit;
                let count = self.story.votes.count_ones();
                self.story_notice(&format!("Ready {count}/3"));
                if count==3 && !self.story.active {
                    self.story.active=true;
                    self.story_notice("on");
                    self.story_notice("Player #1 leads. /mark = rally here, /next = advance, /stopstory = exit");
                }
            }
            "/ready" => self.story_notice("Waiting for three players."),
            "/stopstory" => {
                self.story=Trio::default();
                self.story_notice("off");
            }
            "/next" | "/mark" if !self.story.active || id != 1 => return true,
            "/next" => {
                if self.story.votes != 7 {
                    self.story_notice("All three must send /ready before advancing.");
                } else {
                    self.story.stage=self.story.stage.saturating_add(1);
                    self.story.votes=0;
                    self.story_notice("clear");
                    self.story_notice(&format!("Stage {}. Send /ready when done.", self.story.stage));
                }
            }
            "/mark" => {
                if self.story.last_mark.is_some_and(|t| now.saturating_sub(t)<1_000_000) {return true;}
                let Some((at,state))=self.players.get(&id).and_then(|p| p.state) else {return true;};
                if now.saturating_sub(at)>2_000_000 || !state.pos.iter().all(|v| v.is_finite() && v.abs()<50000.) {return true;}
                let [x,y,z]=state.pos;
                self.story.last_mark=Some(now);
                self.story_notice(&format!("point {x:.1} {y:.1} {z:.1}"));
            }
            s if s.starts_with("/sench-phase ") => {
                if id!=1 || !self.story.active || self.story.last_sample.is_some_and(|t| now.saturating_sub(t)<200_000) {return true;}
                let phase=match s {"/sench-phase 0"=>0, "/sench-phase 1"=>1, "/sench-phase 2"=>2, _=>return true};
                self.story.last_sample=Some(now);
                if self.story.phase!=Some(phase) {
                    self.story.phase=Some(phase);
                    self.story_notice(["Host: mission HUD hidden","Host: mission HUD active","Host: cutscene"][phase as usize]);
                }
            }
            _ => return false,
        }
        true
    }
}
