//! senchmp-server: UDP relay and session owner. Owner: Agent B (B91).
//!
//! ```text
//! senchmp-server [--config senchmp-server.toml] [--port N] [--bind ADDR] [--password PW] [--ambient] [--record DIR] [--pvp off|opt-in|on|teams]
//! ```
//! With no `--config`, `senchmp-server.toml` next to the working directory is read if it exists.
//! Logs go to stdout, one line each, prefixed with seconds since start.

use std::net::SocketAddr;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use senchmp_net::Socket;
use senchmp_server::record::{Rec, Recorder};
use senchmp_server::{Config, LogLine, Server, TICK_US};

const USAGE: &str = "usage: senchmp-server [--trio|--duo] [--config FILE] [--port N] [--bind ADDR] [--password PW] [--ambient] [--record DIR] [--pvp off|opt-in|on|teams]";

static STOP: AtomicBool = AtomicBool::new(false);

fn version() -> [u16; 3] {
    let v: Vec<u16> = env!("CARGO_PKG_VERSION").split('.').map(|x| x.parse().unwrap_or(0)).collect();
    [v[0], v[1], v[2]]
}

fn load_config(args: &[String]) -> Result<Config, String> {
    let mut path = None;
    let mut over: Vec<(&str, &str)> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let flag = args[i].as_str();
        let val = || args.get(i + 1).map(|s| s.as_str()).ok_or(format!("{flag} needs a value\n{USAGE}"));
        match flag {
            "--config" => path = Some(val()?.to_string()),
            // B99: switch ambient sync on (takes no value).
            "--ambient" => {
                over.push((flag, "true"));
                i += 1;
                continue;
            }
            "--port" | "--bind" | "--password" | "--record" | "--pvp" => over.push((flag, val()?)),
            "-h" | "--help" => return Err(USAGE.into()),
            _ => return Err(format!("unknown argument {flag:?}\n{USAGE}")),
        }
        i += 2;
    }
    let mut cfg = match &path {
        Some(p) => {
            let text = std::fs::read_to_string(p).map_err(|e| format!("can't read {p}: {e}"))?;
            Config::parse(&text).map_err(|e| e.to_string())?
        }
        None => match std::fs::read_to_string("senchmp-server.toml") {
            Ok(text) => Config::parse(&text).map_err(|e| e.to_string())?,
            Err(_) => Config::default(),
        },
    };
    for (flag, v) in over {
        match flag {
            "--port" => cfg.port = v.parse().map_err(|_| format!("--port: {v:?} is not a port"))?,
            "--bind" => cfg.bind = v.to_string(),
            "--password" => cfg.password = v.to_string(),
            "--record" => cfg.record = v.to_string(),
            "--pvp" => cfg.pvp = senchmp_server::pvp::Rule::parse(v).ok_or(format!("--pvp: {v:?} is not off, opt-in, on or teams"))?,
            "--ambient" => cfg.ambient = true,
            _ => unreachable!(),
        }
    }
    Ok(cfg)
}

#[allow(dead_code)]
#[path = "../../bot/src/main.rs"]
mod test_peer;

fn main() -> ExitCode {
    if std::env::args().nth(1).as_deref() == Some("--local-peer") {
        let mut password = String::new();
        if std::io::stdin().read_line(&mut password).is_err() { return ExitCode::from(2); }
        let args = ["--server", "127.0.0.1:17777", "--name", "SenchTest", "--seconds", "3600"];
        return test_peer::run_peer(&args.map(String::from), Some(password.trim_end().to_owned()));
    }
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let duo = args.first().is_some_and(|s| s == "--duo");
    let trio = duo || args.first().is_some_and(|s| s == "--trio");
    if trio { args.remove(0); }
    let mut cfg = match load_config(&args) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };
    if trio {
        if cfg.password.trim().is_empty() {
            eprintln!("Private co-op needs a password in the config");
            return ExitCode::from(2);
        }
        cfg.max_players=if duo {2} else {3};
        cfg.ambient=true;
        cfg.pvp=senchmp_server::pvp::Rule::parse("off").unwrap();
    }
    let addr = format!("{}:{}", cfg.bind, cfg.port);
    let mut sock = match Socket::bind(&addr) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("can't listen on udp {addr}: {e}");
            return ExitCode::from(1);
        }
    };
    let start = Instant::now();
    let now_us = || start.elapsed().as_micros() as u64;
    let log = |msg: String| println!("[{:9.3}] {msg}", start.elapsed().as_secs_f64());
    log(format!(
        "senchmp-server {} listening on udp {} (proto {}, max {} players, password {}, build check {})",
        env!("CARGO_PKG_VERSION"),
        sock.local_addr().map(|a| a.to_string()).unwrap_or(addr),
        senchmp_net::proto::PROTO,
        cfg.max_players,
        if cfg.password.is_empty() { "off" } else { "on" },
        if cfg.exe_sha256.is_some() { "on" } else { "off" },
    ));
    let _ = stdin_quit();
    let mut rec = match Recording::start(&cfg.record, now_us()) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(1);
        }
    };
    if let Some(r) = &rec {
        log(format!("recording every player's path into {} (B107)", r.dir.display()));
    }
    let prefix=if duo {"sench-duo"} else {"sench"};
    let world_path=std::path::PathBuf::from(format!("{prefix}-{}.world",cfg.port));
    let mut server = Server::new(cfg, version());
    if trio {
        if duo {server.enable_duo();} else {server.enable_trio();}
        match server.resume_world(&world_path,now_us()) {
            Ok(Some(true))=>log(format!("restored missing {} from verified backup",world_path.display())),
            Ok(Some(false))=>log(format!("resumed {}",world_path.display())),
            Ok(None)=>log(format!("new world {}",world_path.display())),
            Err(e)=>{
                eprintln!("Cannot read {}: {e}. Original left intact.",world_path.display());
                return ExitCode::from(1);
            }
        }
    }
    let mut saved=server.world_stamp();
    let mut next_save=0;
    let mut attempted_revision=saved.5;
    let mut last_save=now_us();
    let send = |sock: &Socket, out: Vec<(senchmp_net::proto::Packet, SocketAddr)>| {
        for (p, to) in out {
            if let Err(e) = sock.send(&p, to) {
                // Over-size or a dead address: worth a line, never fatal.
                println!("[{:9.3}] send to {to} failed: {e}", start.elapsed().as_secs_f64());
            }
        }
    };
    let mut next_tick = now_us();
    let mut next_status = 60_000_000;
    let (mut query_window, mut query_seen): ((u64, u32), Vec<SocketAddr>) = ((0, 0), Vec::new());
    while !STOP.load(Ordering::Relaxed) {
        loop {
            match sock.recv() {
                Ok(Some((p, from))) => {
                    let out = server.handle(p, from, now_us());
                    send(&sock, out);
                }
                Ok(None) => break,
                Err(e) => {
                    log(format!("recv error: {e}"));
                    break;
                }
            }
        }
        // A139: status queries (the launcher's server list), at most 20 answers a second in all, one per address
        // per second.
        if !sock.queries.is_empty() {
            let t = now_us();
            if t.saturating_sub(query_window.0) >= 1_000_000 {
                query_window = (t, 0);
                query_seen.clear();
            }
            let info = server.info(t);
            for (nonce, from) in std::mem::take(&mut sock.queries) {
                if query_window.1 >= 20 || query_seen.contains(&from) {
                    continue;
                }
                query_window.1 += 1;
                query_seen.push(from);
                let _ = sock.send_raw(&info.answer(nonce), from);
            }
        }
        let t = now_us();
        if t >= next_tick {
            let out = server.tick(t);
            send(&sock, out);
            if trio && (t>=next_save || server.world_stamp().5!=attempted_revision) {
                next_save=t+1_000_000;
                let stamp=server.world_stamp();
                attempted_revision=stamp.5;
                if stamp!=saved || (stamp.3 && t.saturating_sub(last_save)>=10_000_000) {
                    match server.save_world(&world_path,t) {
                        Ok(())=>{saved=stamp;last_save=t;}
                        Err(e)=>{log(format!("world save failed: {e}"));next_save=t+10_000_000;}
                    }
                }
            }
            if let Some(r) = &mut rec {
                let recs = r.rec.feed(server.states());
                if let Err(e) = r.write(recs) {
                    log(format!("recording stopped: {e}"));
                    rec = None;
                }
            }
            next_tick += TICK_US;
            if next_tick < t {
                next_tick = t + TICK_US; // fell behind (suspend): don't burst
            }
        }
        for l in server.log.drain(..) {
            log(match l {
                LogLine::Joined { id, name, addr } => format!("join  #{id} {name:?} from {addr}"),
                LogLine::Left { id, name, why } => format!("leave #{id} {name:?} ({why})"),
                LogLine::Refused { addr, reason, text } => format!("refused {addr}: {reason:?}: {text}"),
                LogLine::Chat { id, text } => format!("chat  #{id}: {text}"),
                LogLine::AmbientSource { id, source } if id == source => format!("world #{id} hosts its own area"),
                LogLine::AmbientSource { id, source: 0 } => format!("world #{id} has no host in reach"),
                LogLine::AmbientSource { id, source } => format!("world #{id} follows #{source}"),
            });
        }
        if t >= next_status {
            next_status = t + 60_000_000;
            log(format!(
                "status: {} players {:?}, {} bad datagrams, {} unrelayed events",
                server.player_count(),
                server.player_names(),
                sock.rejected,
                server.dropped_events
            ));
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    send(&sock, server.shutdown());
    if trio {
        if let Err(e)=server.save_world(&world_path,now_us()){
            eprintln!("World save failed: {e}");
            return ExitCode::from(1);
        }
    }
    log("stopped".into());
    ExitCode::SUCCESS
}

/// B107: `--record DIR` / `record = "DIR"`: the recorder plus its open files.
struct Recording {
    dir: std::path::PathBuf,
    rec: Recorder,
    files: std::collections::HashMap<String, std::fs::File>,
}

impl Recording {
    fn start(dir: &str, now_us: u64) -> Result<Option<Self>, String> {
        if dir.is_empty() {
            return Ok(None);
        }
        // A folder per run, so a restart never overwrites an earlier recording.
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let dir = std::path::Path::new(dir).join(format!("session-{stamp}"));
        std::fs::create_dir_all(&dir).map_err(|e| format!("can't create recording folder {}: {e}", dir.display()))?;
        Ok(Some(Self { dir, rec: Recorder::new(now_us, env!("CARGO_PKG_VERSION")), files: Default::default() }))
    }

    fn write(&mut self, recs: Vec<Rec>) -> std::io::Result<()> {
        use std::io::Write;
        for r in recs {
            match r {
                Rec::Open { file, header } => {
                    let mut f = std::fs::File::create(self.dir.join(&file))?;
                    f.write_all(header.as_bytes())?;
                    self.files.insert(file, f);
                }
                Rec::Line { file, line } => {
                    if let Some(f) = self.files.get_mut(&file) {
                        writeln!(f, "{line}")?;
                    }
                }
                Rec::Close { file } => {
                    self.files.remove(&file);
                }
            }
        }
        Ok(())
    }
}

/// A stdin line "quit" stops the server cleanly (Bye to everyone). Ctrl+C or killing the process
/// also works; players then time out after 10 s.
fn stdin_quit() -> std::io::Result<()> {
    std::thread::Builder::new().name("stdin".into()).spawn(|| {
        let mut line = String::new();
        while std::io::stdin().read_line(&mut line).map(|n| n > 0).unwrap_or(false) {
            if line.trim() == "quit" {
                STOP.store(true, Ordering::Relaxed);
                return;
            }
            line.clear();
        }
    })?;
    Ok(())
}
