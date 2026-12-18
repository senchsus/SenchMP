//! Private per-server state. Only game-world facts, never players, secrets or GTA save files.
use super::{Job, Server};
use std::io::{self,Write,Read};
use std::path::Path;
use std::fs::{File,OpenOptions};
use senchmp_net::proto::sha256;

const LIMIT:u64=128*1024;
const MAGIC:&[u8]=b"SENCH-WORLD-1";

fn invalid()->io::Error {io::Error::new(io::ErrorKind::InvalidData,"invalid SenchMP world file")}

struct Cursor<'a>(&'a [u8]);
impl Cursor<'_> {
    fn take<const N:usize>(&mut self)->io::Result<[u8;N]> {
        let v=self.0.get(..N).ok_or_else(invalid)?.try_into().unwrap();
        self.0=&self.0[N..];
        Ok(v)
    }
    fn num(&mut self)->io::Result<u32>{Ok(u32::from_le_bytes(self.take()?))}
    fn position(&mut self)->io::Result<[f32;3]> {
        let p=[self.num()?,self.num()?,self.num()?].map(f32::from_bits);
        if p.iter().all(|v|v.is_finite() && v.abs()<=50000.) {Ok(p)} else {Err(invalid())}
    }
}

impl Server {
    fn encode_world(&self,now:u64)->io::Result<Vec<u8>>{
        let w=self.trio.as_ref().ok_or_else(invalid)?;
        let mut v=MAGIC.to_vec();
        v.extend(w.loot.to_le_bytes());
        v.extend(w.completed.to_le_bytes());
        if let Some(job)=&w.job {
            v.push(job.count as u8);
            for f in job.start {v.extend((f as f32).to_le_bytes());}
            v.extend(job.deadline.saturating_sub(job.paused.unwrap_or(now)).to_le_bytes());
        } else {v.push(0);}
        let mut objects:Vec<_>=self.objects.iter().collect();
        objects.sort_unstable_by_key(|(_,(_,_,seq))|*seq);
        v.extend((objects.len() as u32).to_le_bytes());
        for ((model,_),(pos,state,_)) in objects {
            v.extend(model.to_le_bytes());
            for x in pos {v.extend(x.to_le_bytes());}
            v.push(*state);
        }
        // Leave legacy worlds byte-compatible until the first crew rally.
        if let Some(point)=w.checkpoint {
            v.extend_from_slice(b"RLY1");
            for x in point { v.extend(x.to_le_bytes()); }
        }
        if !w.progress.is_empty() {
            v.extend_from_slice(b"LOG1");
            v.push(w.progress.len() as u8);
            for (key,n) in &w.progress {
                v.extend_from_slice(key);
                v.extend(n.to_le_bytes());
            }
        }
        if w.sleep_minutes!=0 || !w.wallets.is_empty() {
            v.extend_from_slice(b"BNK1");
            v.extend(w.sleep_minutes.to_le_bytes());
            v.push(w.wallets.len() as u8);
            for (key,n) in &w.wallets {v.extend_from_slice(key);v.extend(n.to_le_bytes());}
        }
        let digest=sha256(&v);
        v.extend(digest);
        Ok(v)
    }

    fn decode_world(&mut self,data:&[u8],now:u64)->io::Result<()> {
        if data.len()<MAGIC.len()+32 || !data.starts_with(MAGIC){return Err(invalid());}
        let (body,digest)=data.split_at(data.len()-32);
        if sha256(body).as_slice()!=digest {return Err(invalid());}
        let mut c=Cursor(&body[MAGIC.len()..]);
        let loot=c.num()?;
        let completed=c.num()?;
        let count=c.take::<1>()?[0] as u32;
        let job=match count {
            0=>None,
            1|2=>{
                let start=c.position()?.map(f64::from);
                let remaining=u64::from_le_bytes(c.take()?);
                if remaining>900_000_000{return Err(invalid());}
                Some(Job{paused:Some(now),start,count,leaving:count==2,deadline:now.saturating_add(remaining)})
            }
            _=>return Err(invalid())
        };
        let n=c.num()? as usize;
        if n>crate::MAX_OBJECTS{return Err(invalid());}
        let mut objs=std::collections::BTreeMap::new();
        for seq in 1..=n {
            let model=c.num()?;
            let pos=c.position()?;
            let state=c.take::<1>()?[0];
            if !(1..=3).contains(&state) || objs.insert((model,pos.map(f32::to_bits)),(pos,state,seq as u64)).is_some(){return Err(invalid());}
        }
        let checkpoint = if !c.0.starts_with(b"RLY1") { None } else {
            if c.take::<4>()? != *b"RLY1" { return Err(invalid()); }
            Some(c.position()?)
        };
        let mut progress=std::collections::BTreeMap::new();
        if c.0.starts_with(b"LOG1") {
            if c.take::<4>()? != *b"LOG1" {return Err(invalid());}
            let count=c.take::<1>()?[0];
            if !(1..=128).contains(&count) {return Err(invalid());}
            for _ in 0..count {
                let key=c.take::<32>()?;
                let n=c.num()?;
                if n==0 || progress.insert(key,n).is_some() {return Err(invalid());}
            }
        }
        let mut wallets=std::collections::BTreeMap::new();
        let mut sleep_minutes=0;
        if c.0.starts_with(b"BNK1") {
            c.take::<4>()?;
            sleep_minutes=u16::from_le_bytes(c.take()?);
            let count=c.take::<1>()?[0];
            if sleep_minutes>=1440 || count>128 {return Err(invalid());}
            for _ in 0..count {
                let key=c.take::<32>()?;
                if wallets.insert(key,c.num()?).is_some(){return Err(invalid());}
            }
        }
        if !c.0.is_empty(){return Err(invalid());}
        let w=self.trio.as_mut().ok_or_else(invalid)?;
        w.wallets=wallets;
        w.sleep_minutes=sleep_minutes;
        w.rest.cancel();
        w.progress=progress;
        w.clear_votes();
        w.checkpoint=checkpoint;
        w.gathering=None;
        w.loot=loot;
        w.completed=completed;
        w.job=job;
        w.clear_since=None;
        self.objects=objs;
        self.objects_seq=n as u64;
        Ok(())
    }

    pub fn load_world(&mut self,path:&Path,now:u64)->io::Result<bool>{
        let file=match File::open(path) {
            Ok(f)=>f,
            Err(e) if e.kind()==io::ErrorKind::NotFound=>return Ok(false),
            Err(e)=>return Err(e)
        };
        let mut buf=Vec::new();
        file.take(LIMIT+1).read_to_end(&mut buf)?;
        if buf.len() as u64>LIMIT{return Err(invalid());}
        self.decode_world(&buf,now)?;
        Ok(true)
    }

    /// Restore a missing primary only. Never replace an existing world or
    /// treat an invalid backup as permission to begin an empty session.
    pub fn resume_world(&mut self,path:&Path,now:u64)->io::Result<Option<bool>> {
        if self.load_world(path,now)? {return Ok(Some(false));}
        let backup=path.with_extension("world.bak");
        if !self.load_world(&backup,now)? {return Ok(None);}
        let data=self.encode_world(now)?;
        let stage=path.with_extension(format!("{}.recover.tmp",std::process::id()));
        let mut f=OpenOptions::new().write(true).create_new(true).open(&stage)?;
        let written=f.write_all(&data).and_then(|_|f.sync_all());
        drop(f);
        // Link instead of replacing a primary created concurrently.
        let result=written.and_then(|_|std::fs::hard_link(&stage,path));
        let _=std::fs::remove_file(stage);
        result?;
        Ok(Some(true))
    }

    pub fn world_stamp(&self)->(u64,u32,u32,bool,Option<[u32;3]>,u64){
        self.trio.as_ref().map(|w|(self.objects_seq,w.loot,w.completed,w.job.is_some(),w.checkpoint.map(|p|p.map(f32::to_bits)),w.revision)).unwrap_or_default()
    }

    pub fn save_world(&self,path:&Path,now:u64)->io::Result<()>{
        let data=self.encode_world(now)?;
        let temp=path.with_extension(format!("{}.tmp",std::process::id()));
        let mut f=OpenOptions::new().write(true).create_new(true).open(&temp)?;
        let result=f.write_all(&data).and_then(|_|f.sync_all());
        drop(f);
        // Keep one verified generation. Neither a damaged source nor a failed
        // backup write may replace a known-good recovery file.
        let result=result.and_then(|_| {
            if path.try_exists()? {
                let mut old=Vec::new();
                File::open(path)?.take(LIMIT+1).read_to_end(&mut old)?;
                if old.len() as u64>LIMIT || old.len()<MAGIC.len()+32 || !old.starts_with(MAGIC) {
                    return Err(invalid());
                }
                let (body,digest)=old.split_at(old.len()-32);
                if sha256(body).as_slice()!=digest {return Err(invalid());}
                if old!=data {
                    let backup=path.with_extension("world.bak");
                    let stage=path.with_extension(format!("{}.bak.tmp",std::process::id()));
                    let mut file=OpenOptions::new().write(true).create_new(true).open(&stage)?;
                    let saved=file.write_all(&old).and_then(|_|file.sync_all());
                    drop(file);
                    if let Err(e)=saved.and_then(|_|std::fs::rename(&stage,&backup)){
                        let _=std::fs::remove_file(stage);
                        return Err(e);
                    }
                }
            }
            std::fs::rename(&temp,path)
        });
        if result.is_err(){let _=std::fs::remove_file(temp);}
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn server()->Server {
        let mut s=Server::new(crate::Config::default(),[0,2,0]);
        s.enable_trio();
        s
    }
    #[test]
    fn solo_break_and_server_restart_preserve_remaining_crew_time() {
        let mut s=server();
        let w=s.trio.as_mut().unwrap();
        w.loot_object([0.;3],0);
        let players=|now| [1,2,3].map(|id|(id,now,crate::PlayerState::default()));
        w.advance(&players(10_000_000)[..2],10_000_000);
        w.advance(&[],3_600_000_000);
        let data=s.encode_world(3_600_000_001).unwrap();
        let mut restored=server();
        restored.decode_world(&data,0).unwrap();
        let w=restored.trio.as_mut().unwrap();
        let back=7_200_000_000u64;
        assert!(w.advance(&players(back),back).is_none());
        assert_eq!(w.job.as_ref().unwrap().deadline,back+890_000_000);
        let end=back+890_000_000;
        assert!(w.advance(&players(end),end).unwrap().contains("expired"));
    }
    #[test]
    fn story_log_round_trip_with_and_without_rally() {
        for point in [None,Some([1.,2.,3.])] {
            let mut s=server();
            let key=super::super::profile("name");
            let w=s.trio.as_mut().unwrap();
            w.progress.insert(key,5);
            w.pay(key);
            w.sleep_minutes=480;
            w.votes.insert(1);
            w.checkpoint=point;
            let data=s.encode_world(0).unwrap();
            let mut fresh=server();
            fresh.decode_world(&data,0).unwrap();
            let loaded=fresh.trio.unwrap();
            assert_eq!(loaded.progress[&key],5);
            assert_eq!(loaded.wallets[&key],100);
            assert_eq!(loaded.sleep_minutes,480);
            assert!(loaded.votes.is_empty());
            assert_eq!(loaded.checkpoint,point);
        }
    }

    #[test]
    fn rally_survives_restart_and_rejects_invalid_coordinates() {
        let mut s=server();
        let legacy=s.encode_world(0).unwrap();
        let stamp=s.world_stamp();
        let point=[15.,-20.,4.];
        s.trio.as_mut().unwrap().checkpoint=Some(point);
        assert_ne!(stamp,s.world_stamp());
        let data=s.encode_world(0).unwrap();
        let mut second=server();
        second.decode_world(&data,0).unwrap();
        assert_eq!(second.trio.as_ref().unwrap().checkpoint,Some(point));
        s.trio.as_mut().unwrap().checkpoint=Some([f32::NAN;3]);
        assert!(second.decode_world(&s.encode_world(0).unwrap(),0).is_err());
        assert_eq!(second.trio.as_ref().unwrap().checkpoint,Some(point));
        second.decode_world(&legacy,0).unwrap();
        assert_eq!(second.trio.as_ref().unwrap().checkpoint,None);
    }

    #[test]
    fn restores_time_left_loot_and_broken_objects_without_partial_load(){
        let mut s=server();
        let pos=[4f32,5.,6.];
        s.objects.insert((9,pos.map(f32::to_bits)),(pos,3,7));
        let w=s.trio.as_mut().unwrap();
        w.completed=5;
        w.loot_object(pos.map(f64::from),100);
        let mut data=s.encode_world(1_000_100).unwrap();
        let mut restored=server();
        restored.decode_world(&data,200).unwrap();
        let w=restored.trio.as_ref().unwrap();
        assert_eq!((w.completed,w.loot),(5,1));
        assert_eq!(w.job.as_ref().unwrap().deadline,899_000_200);
        assert_eq!(restored.objects.len(),1);
        data[16]^=1;
        assert!(restored.decode_world(&data,0).is_err());
        assert_eq!(restored.objects.len(),1);
        assert!(restored.decode_world(&data[..8],0).is_err());
    }
}

#[cfg(test)]
mod disk_tests {
    use super::*;
    #[test]
    fn overwrites_atomically_and_resumes_after_two_restarts(){
        let dir=std::env::temp_dir().join(format!("sench-trio-test-{}",std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let path=dir.join("session.world");
        let open=||{
            let mut s=Server::new(crate::Config::default(),[0,2,0]);
            s.enable_trio();
            s
        };
        let mut a=open();
        assert!(!a.load_world(&path,0).unwrap());
        a.trio.as_mut().unwrap().loot_object([1.,2.,3.],1);
        a.save_world(&path,2).unwrap();
        let mut b=open();
        assert!(b.load_world(&path,0).unwrap());
        b.trio.as_mut().unwrap().loot_object([5.,6.,7.],10);
        b.save_world(&path,100).unwrap();
        let mut c=open();
        assert!(c.load_world(&path,0).unwrap());
        assert!(c.trio.unwrap().job.unwrap().leaving);
        let backup=path.with_extension("world.bak");
        let mut previous=open();
        assert!(previous.load_world(&backup,0).unwrap());
        assert!(!previous.trio.as_ref().unwrap().job.as_ref().unwrap().leaving);
        let before=std::fs::read(&backup).unwrap();
        std::fs::write(&path,b"broken").unwrap();
        assert!(previous.save_world(&path,0).is_err());
        assert_eq!(std::fs::read(&backup).unwrap(),before);
        assert!(open().resume_world(&path,0).is_err());
        assert_eq!(std::fs::read(&path).unwrap(),b"broken");
        std::fs::remove_file(&path).unwrap();
        let mut recovered=open();
        assert_eq!(recovered.resume_world(&path,10).unwrap(),Some(true));
        assert_eq!(open().resume_world(&path,20).unwrap(),Some(false));
        assert_eq!(std::fs::read(&backup).unwrap(),before);
        assert_eq!(recovered.trio.unwrap().loot,1);
        std::fs::remove_file(&path).unwrap();
        std::fs::write(&backup,b"broken").unwrap();
        assert!(open().resume_world(&path,30).is_err());
        assert!(!path.exists());
        std::fs::remove_file(backup).unwrap();
        assert_eq!(open().resume_world(&path,40).unwrap(),None);
        std::fs::remove_dir(dir).unwrap();
    }
}
