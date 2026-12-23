use super::multiplayer_trace;
use senchmp_launcher::{config, servers::{query_round, Source}, VERSION};
use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom, Write},
    net::SocketAddrV4,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, mpsc::{self, RecvTimeoutError}},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub fn folder() -> PathBuf { config::dir().join("DuoTests") }

fn now() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis()
}

pub struct Test {
    pub addr: SocketAddrV4,
    pub can_start_bot: Arc<std::sync::atomic::AtomicBool>,
    pub status: Arc<Mutex<String>>,
    pub mark: mpsc::Sender<u128>,
    pub worker: std::thread::JoinHandle<io::Result<String>>,
}

#[derive(Default)]
struct Stats {
    probes: u32,
    missed: u32,
    peak: u32,
    last: Option<u32>,
    delta: u32,
}

impl Stats {
    fn sample(&mut self, ping: Option<u32>) {
        self.probes += 1;
        self.delta = 0;
        if let Some(ms) = ping {
            self.peak = self.peak.max(ms);
            self.delta = ms.abs_diff(self.last.unwrap_or(ms));
        } else {
            self.missed += 1;
        }
        self.last = ping;
    }
}

// Read only new complete lines. Compare a short suffix to detect a rewritten log.
#[derive(Default)]
struct Tail {
    pos: u64,
    suffix: Vec<u8>,
    pending: Vec<u8>,
}

impl Tail {
    fn read(&mut self, path: &Path, baseline: bool) -> io::Result<String> {
        let mut f = File::open(path)?;
        let end = f.metadata()?.len();
        let mut check = vec![0; self.suffix.len()];
        f.seek(SeekFrom::Start(self.pos - check.len() as u64))?;
        if end < self.pos || f.read_exact(&mut check).is_err() || check != self.suffix {
            self.pos = 0;
            self.pending.clear();
        }
        if baseline { self.pos = end; }
        let skipped = end - self.pos > 65536;
        if skipped {
            self.pos = end - 65536;
            self.pending.clear();
        }
        f.seek(SeekFrom::Start(self.pos))?;
        let n = (&mut f).take(end - self.pos).read_to_end(&mut self.pending)?;
        self.pos += n as u64;
        let len = self.pos.min(48);
        f.seek(SeekFrom::Start(self.pos - len))?;
        self.suffix.resize(len as usize, 0);
        f.read_exact(&mut self.suffix)?;
        let split = self.pending.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
        let raw = String::from_utf8_lossy(&self.pending[..split]);
        let mut trace = multiplayer_trace(&raw);
        let stats = senchmp_launcher::sessions::parse_log(&raw);
        if stats.error_count > 0 || stats.ping_samples > 0 || stats.sync.iter().any(|c| c.n > 0 || c.of.unwrap_or(0) > 0) {
            use std::fmt::Write as _;
            let _ = write!(trace, "\nwindow errors={} refused={} dropped={} rtt_samples={} avg_ms={:.2}",
                stats.error_count, stats.refused.is_some(), stats.dropped, stats.ping_samples, stats.ping_avg.unwrap_or_default());
            for count in stats.sync {
                let _ = write!(trace, " {}={}", count.what.replace(' ', "_"), count.n);
                if let Some(total) = count.of { let _ = write!(trace, "/{total}"); }
            }
        }
        self.pending.drain(..split);
        if self.pending.len() > 65536 { self.pending.clear(); }
        Ok(if skipped { format!("gap=read_limit\n{trace}") } else { trace })
    }
}

pub fn start(addr: SocketAddrV4, host: bool, root: &Path) -> io::Result<Test> {
    std::fs::create_dir_all(folder())?;
    let role = if host { "host" } else { "guest" };
    let id = now();
    let mut out = File::create_new(folder().join(format!("{id}-{role}.log")))?;
    let path = root.join("mods/senchmp.log");
    let mut tail = Tail::default();
    match tail.read(&path, true) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    writeln!(out, "utc_ms={id} role={role} launcher={VERSION} mode=duo")?;
    let (mark, rx) = mpsc::channel();
    let status = Arc::new(Mutex::new(String::from("Проверяю сервер Duo…")));
    let display = status.clone();
    let can_start_bot = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let ready = can_start_bot.clone();
    let worker = std::thread::Builder::new().spawn(move || {
        let target = [(addr.ip().to_string(), addr.port(), Source::Recent)];
        let mut stats = Stats::default();
        let mut marks = 0;
        let mut confirmed = false;
        let reason = 'session: loop {
            let row = query_round(&target, None, Duration::from_millis(650))
                .into_iter().find(|r| r.info.is_some());
            let stamp = now();
            let ping = row.as_ref().and_then(|r| r.ping_ms);
            stats.sample(ping);
            ready.store(host && row.as_ref().and_then(|r| r.info.as_ref()).is_some_and(|i| i.max_players == 2 && i.players == 1), std::sync::atomic::Ordering::Relaxed);
            let state = match row.and_then(|r| r.info) {
                Some(info) if info.max_players != 2 => break "Сервер не Duo",
                Some(info) => {
                    confirmed = true;
                    format!("players={}/2", info.players)
                }
                None if !confirmed && stats.probes >= 5 => break "Duo не подтверждён",
                None => "timeout".into(),
            };
            let ms = ping.map_or_else(|| "-".into(), |v| v.to_string());
            writeln!(out, "utc_ms={stamp} {state} udp_ms={ms} delta_ms={} peak_ms={} missed={}/{}",
                stats.delta, stats.peak, stats.missed, stats.probes)?;
            if confirmed {
                match tail.read(&path, false) {
                    Ok(trace) => for line in trace.lines() {
                        writeln!(out, "utc_ms={stamp} {line}")?;
                    },
                    Err(e) => writeln!(out, "utc_ms={stamp} client_log={:?}", e.kind())?,
                }
            }
            *display.lock().unwrap() = format!("{state} · UDP {ms} мс · пик {} мс · без ответа {}/{} · меток {marks}",
                stats.peak, stats.missed, stats.probes);
            if out.stream_position()? >= 16 * 1024 * 1024 { break "Достигнут лимит 16 МиБ"; }
            loop {
                match rx.recv_timeout(Duration::from_secs(2)) {
                    Ok(time) => {
                        marks += 1;
                        writeln!(out, "utc_ms={time} marker={marks}")?;
                    }
                    Err(RecvTimeoutError::Disconnected) => break 'session "Запись остановлена",
                    Err(RecvTimeoutError::Timeout) => break,
                }
            }
        };
        writeln!(out, "utc_ms={} end={reason} probes={} missed={} peak_ms={} markers={marks}",
            now(), stats.probes, stats.missed, stats.peak)?;
        Ok(reason.to_string())
    })?;
    Ok(Test { addr, can_start_bot, status, mark, worker })
}

impl Test {
    pub fn marker(&self) { let _ = self.mark.send(now()); }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn loss_breaks_delta_chain() {
        let mut s = Stats::default();
        s.sample(Some(50));
        s.sample(Some(20));
        assert_eq!(s.delta, 30);
        s.sample(None);
        s.sample(Some(7));
        assert_eq!((s.probes, s.missed, s.peak, s.delta), (4, 1, 50, 0));
    }
    #[test]
    fn session_boundary_partial_lines_and_rotation() {
        let path = std::env::temp_dir().join(format!("duo-{}-{}.log", std::process::id(), now()));
        let mut file = File::create_new(&path).unwrap();
        let mut t = Tail::default();
        writeln!(file, "[1] joined as #77").unwrap();
        assert_eq!(t.read(&path, true).unwrap(), "");
        write!(file, "[2] joined as #3 secret").unwrap();
        assert_eq!(t.read(&path, false).unwrap(), "");
        writeln!(file, " password=private").unwrap();
        assert_eq!(t.read(&path, false).unwrap(), "t=2.000 player=3");
        assert_eq!(t.read(&path, false).unwrap(), "");
        drop(file);
        std::fs::write(&path, "[3] dedicated: home=private ticks=21 cars=1 password=hidden\n").unwrap();
        assert_eq!(t.read(&path, false).unwrap(), "t=3.000 ticks=21 cars=1");
        std::fs::write(&path, "[4.000] budget: 296 ticks, avg 29.3 us, max 4366.2 us, 2 over 300 us (held)\n").unwrap();
        assert!(t.read(&path, false).unwrap().contains("Slow_ticks=2/296"));
        std::fs::remove_file(path).unwrap();
    }
}

pub struct Bot(std::process::Child);

impl Bot {
    pub fn spawn(release: &Path, config: &Path, addr: SocketAddrV4, lag: bool) -> io::Result<Self> {
        use std::process::{Command, Stdio};
        let exe = release.join("server/senchmp-bot.exe");
        if !exe.is_file() { return Err(io::Error::other("Нет server/senchmp-bot.exe из тестовой сборки")); }
        let cfg: toml::Value = toml::from_str(&std::fs::read_to_string(config)?)
            .map_err(|_| io::Error::other("Ошибка настроек сервера"))?;
        let password = cfg.get("password").and_then(|v| v.as_str()).ok_or_else(|| io::Error::other("Нет пароля"))?;
        let mut cmd = Command::new(exe);
        let mut out = File::create_new(folder().join(format!("{}-bot.log", now())))?;
        writeln!(out, "utc_ms={} simulated_lag={lag}", now())?;
        cmd.arg("--duo-test").arg("--server").arg(addr.to_string())
            .args(["--name", "SenchBot", "--seconds", "1800"])
            .stdin(Stdio::piped()).stdout(out).stderr(Stdio::null());
        if lag { cmd.args(["--latency-ms", "80", "--jitter-ms", "20", "--loss", "0.03"]); }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
        }
        let mut bot = Self(cmd.spawn()?);
        writeln!(bot.0.stdin.as_mut().unwrap(), "{password}")?;
        Ok(bot)
    }

    pub fn exited(&mut self) -> Option<i32> {
        self.0.try_wait().ok().flatten().map(|s| s.code().unwrap_or(-1))
    }
}

impl Drop for Bot {
    fn drop(&mut self) {
        drop(self.0.stdin.take());
        for _ in 0..20 {
            if self.exited().is_some() { return; }
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
