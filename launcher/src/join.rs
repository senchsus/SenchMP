//! Joining a session: what LAUNCH does, step by step, as `tools/tester-release/Join-Larp.ps1` does it.
//!
//! 1. The Sench MP client DLL goes into `Larp\mods` (larp loads every DLL there itself). Other Sench MP client DLLs
//!    there are moved to `Larp\mods-off` (never deleted), so only this build loads.
//! 2. Optionally a chosen save replaces `Larp\data\7952987A\saves\0009000000000001`; the current one is moved to
//!    `Larp\save-backups\<time>\` first.
//! 3. larp starts through its own `series-s.cmd` / `series-x.cmd` with the `SENCHMP_*` settings in the
//!    environment (larp's `bin\launch.ps1` clears inherited `LARP_*` settings only).

use crate::larp::{self, Console};
use crate::saves;
use std::io;
use std::path::{Path, PathBuf};

pub const DEFAULT_PORT: u16 = 7777;

/// Everything the Play page sets.
#[derive(Clone, Debug, Default)]
pub struct JoinRequest {
    pub larp_root: PathBuf,
    pub console: Console,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub password: String,
    /// None: keep the save larp has now.
    pub save: Option<PathBuf>,
    /// The client DLL to install (from the release's `mods\`).
    pub dll: Option<PathBuf>,
    /// `presets\locations.tsv` for the F8 menu's places, when the release has it.
    pub presets: Option<PathBuf>,
    /// Extra `SENCHMP_*=value` lines (advanced).
    pub extra: String,
}

/// The server's rule for names: 1 to 24 bytes of UTF-8, no control characters.
pub fn check_name(name: &str) -> Result<(), String> {
    let n = name.trim();
    if n.is_empty() {
        return Err("Введи ник.".into());
    }
    if n.len() > 24 {
        return Err(format!("Ник занимает {} байт. Максимум 24.", n.len()));
    }
    if n.chars().any(char::is_control) {
        return Err("Убери управляющие символы из ника.".into());
    }
    Ok(())
}

/// The host as typed: an IPv4 address or a host name, maybe with `:port` (which then wins over the port field).
pub fn parse_host(text: &str, port: u16) -> Result<(String, u16), String> {
    let t = text.trim();
    if t.is_empty() {
        return Err("Введи IP ведущего из Radmin VPN или Hamachi.".into());
    }
    let (h, p) = match t.rsplit_once(':') {
        Some((h, p)) if !h.contains(':') => {
            (h, p.parse::<u16>().map_err(|_| format!("«{p}» не является номером порта."))?)
        }
        _ => (t, port),
    };
    if p == 0 {
        return Err("Порт от 1 до 65535. По умолчанию 7777.".into());
    }
    if h.chars().any(|c| c.is_whitespace() || c == '/' || c == '\\') {
        return Err(format!("Неверный адрес «{h}»."));
    }
    if h.chars().all(|c| c.is_ascii_digit() || c == '.') && h.parse::<std::net::Ipv4Addr>().is_err() {
        return Err(format!("«{h}» не является IPv4. Пример — 26.12.34.56."));
    }
    Ok((h.to_string(), p))
}

/// Extra settings: `SENCHMP_NAME=value` lines; blank lines and `#` comments are skipped.
pub fn parse_extra(text: &str) -> Result<Vec<(String, String)>, String> {
    let mut out = Vec::new();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        let (k, v) = line.split_once('=').ok_or_else(|| format!("Неверный формат «{line}». Нужен NAME=value."))?;
        let k = k.trim();
        if !k.starts_with("SENCHMP_") || !k[8..].chars().all(|c| c.is_ascii_alphanumeric() || c == '_') || k.len() == 8 {
            return Err(format!("Допустимы только настройки SENCHMP_*. Проверь «{k}»."));
        }
        out.push((k.to_string(), v.trim().to_string()));
    }
    Ok(out)
}

/// The settings larp starts with: the same set as `Join-Larp.ps1` (0.0.65), then the extra ones (which win).
pub fn environment(req: &JoinRequest, host: &str, port: u16) -> Result<Vec<(String, String)>, String> {
    let mods = req.larp_root.join("mods");
    let mut env: Vec<(String, String)> = vec![
        ("SENCHMP_SERVER".into(), format!("{host}:{port}")),
        ("SENCHMP_NAME".into(), req.name.trim().to_string()),
        ("SENCHMP_PASSWORD".into(), req.password.clone()),
        ("SENCHMP_ENABLED".into(), "1".into()),
        ("SENCHMP_PUPPETS".into(), "1".into()),
        ("SENCHMP_DEDICATED".into(), "1".into()),
        ("SENCHMP_OVERLAY".into(), "0".into()),
        ("SENCHMP_GAME_THREAD".into(), "0".into()),
        // World sync: always on for a player; it only does anything when the host's server has it on.
        ("SENCHMP_AMBIENT".into(), "1".into()),
        ("SENCHMP_AMBIENT_PEDS".into(), "1".into()),
        ("SENCHMP_LOG".into(), mods.join("senchmp-lan-client.log").to_string_lossy().into_owned()),
        ("SENCHMP_CLIENT_STATUS".into(), mods.join("senchmp-lan-status.json").to_string_lossy().into_owned()),
    ];
    if let Some(p) = req.presets.as_ref().filter(|p| p.is_file()) {
        env.push(("SENCHMP_PRESETS".into(), p.to_string_lossy().into_owned()));
    }
    for (k, v) in parse_extra(&req.extra)? {
        env.retain(|(e, _)| *e != k);
        env.push((k, v));
    }
    Ok(env)
}

/// A client DLL file name: `senchmp-<version>[-lan].dll` (not the probe).
pub fn is_client_dll(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    (n.starts_with("senchmp-") || n.starts_with("senchmp.")) && n.ends_with(".dll") && !n.starts_with("senchmp-probe-")
}

/// The version in a client DLL's name (`senchmp-0.0.65-lan.dll` -> [0, 0, 65]), for picking the newest.
pub fn dll_version(name: &str) -> Vec<u32> {
    name.trim_start_matches("senchmp-")
        .split(['-', '.'])
        .map_while(|p| p.parse::<u32>().ok())
        .collect()
}

/// The newest client DLL in a folder (a release's `mods\`).
pub fn find_dll(dir: &Path) -> Option<PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|e| e.path().is_file() && is_client_dll(&e.file_name().to_string_lossy()))
        .max_by_key(|e| dll_version(&e.file_name().to_string_lossy()))
        .map(|e| e.path())
}

/// Something that stops a launch, or is worth a look.
#[derive(Clone, Debug, PartialEq)]
pub struct Problem {
    pub text: String,
    /// False: a warning; LAUNCH still works.
    pub blocks: bool,
}

/// What LAUNCH will do, checked: one line per step, or the problems.
#[derive(Clone, Debug)]
pub struct Plan {
    pub host: String,
    pub port: u16,
    pub dll: PathBuf,
    pub save: Option<PathBuf>,
    pub env: Vec<(String, String)>,
    pub script: PathBuf,
    pub steps: Vec<String>,
}

/// Checks a request. Ok with the plan (and warnings), or Err with what to fix.
pub fn plan(req: &JoinRequest) -> Result<(Plan, Vec<Problem>), Vec<Problem>> {
    let mut problems = Vec::new();
    let mut block = |t: String| problems.push(Problem { text: t, blocks: true });
    match saves::profile(&req.larp_root) {
        Ok(saves::Profile::Interrupted) => block("Восстанови одиночные сохранения перед запуском.".into()),
        Ok(saves::Profile::Solo | saves::Profile::Coop) if req.save.is_some() =>
            block("Используй текущий слот или выбери другой в сохранениях.".into()),
        Err(e) => block(e.to_string()),
        _ => {}
    }
    let check = larp::check(&req.larp_root);
    if req.larp_root.as_os_str().is_empty() {
        block("Выбери папку Larp с series-s.cmd и bin\\larp.exe.".into());
    } else if !check.is_larp() {
        block(format!("В {} нужны bin\\larp.exe и series-s.cmd.", req.larp_root.display()));
    } else if !req.larp_root.join(req.console.script()).is_file() {
        block(format!("В папке Larp нет {}.", req.console.script()));
    } else if !check.game_ok {
        block("Укажи папку игры в настройках Larp.".into());
    }
    if let Err(e) = check_name(&req.name) {
        block(e);
    }
    let addr = parse_host(&req.host, if req.port == 0 { DEFAULT_PORT } else { req.port });
    if let Err(e) = &addr {
        block(e.clone());
    }
    let dll = match &req.dll {
        Some(d) if d.is_file() => Some(d.clone()),
        Some(d) => {
            block(format!("Нет файла клиента — {}", d.display()));
            None
        }
        None => {
            block("Распакуй архив целиком. Рядом с лаунчером нужна папка mods с DLL.".into());
            None
        }
    };
    let mut warnings = Vec::new();
    if let Some(s) = &req.save {
        if !s.exists() {
            block(format!("Не найдено сохранение — {}", s.display()));
        } else if !saves::is_zip_path(s) && saves::find_user(s).is_none() {
            block(format!("Нет папки {} в сохранении {}", saves::USER, s.display()));
        }
    }
    let env = match (&addr, environment(req, "", 0)) {
        (Ok((h, p)), Ok(_)) => environment(req, h, *p).ok(),
        (_, Err(e)) => {
            block(e);
            None
        }
        _ => None,
    };
    if req.console == Console::SeriesX {
        warnings.push(Problem { text: "Проверено на Series S. Series X требует больше ресурсов.".into(), blocks: false });
    }
    if problems.iter().any(|p| p.blocks) {
        return Err(problems);
    }
    let (host, port) = addr.unwrap();
    let dll = dll.unwrap();
    let dll_name = dll.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let mut steps = vec![format!("Установить {dll_name} в Larp\\mods, старые версии перенести в mods-off")];
    match &req.save {
        Some(s) => steps.push(format!(
            "Запустить сохранение «{}» после резервного копирования",
            s.file_name().unwrap_or_default().to_string_lossy()
        )),
        None => steps.push("Оставить текущее сохранение".into()),
    }
    steps.push(format!(
        "Запустить Larp ({}) под ником «{}» на {host}:{port}",
        req.console.label(),
        req.name.trim()
    ));
    Ok((
        Plan {
            host,
            port,
            dll,
            save: req.save.clone(),
            env: env.unwrap_or_default(),
            script: req.larp_root.join(req.console.script()),
            steps,
        },
        warnings,
    ))
}

/// Installs the DLL: copies it into `mods\` unless the same bytes are there, and moves every other Sench MP client
/// DLL (including VODKA's disabled copy of the requested DLL) to `mods-off`. Returns what was moved.
pub fn install_dll(larp_root: &Path, dll: &Path) -> io::Result<Vec<String>> {
    let mods = larp_root.join("mods");
    let off = larp_root.join("mods-off");
    std::fs::create_dir_all(&mods)?;
    let name = dll.file_name().ok_or_else(|| io::Error::other("no file name"))?;
    let dest = mods.join(name);
    let new = std::fs::read(dll)?;
    let mut moved = Vec::new();
    // Explicit multiplayer setup enables the mod. VODKA treats both names as a conflict.
    let disabled = format!("{}.disabled", name.to_string_lossy());
    for e in std::fs::read_dir(&mods)? {
        let e = e?;
        let n = e.file_name().to_string_lossy().into_owned();
        if (!is_client_dll(&n) && !n.eq_ignore_ascii_case(&disabled)) || !e.file_type()?.is_file() {
            continue;
        }
        if e.path() == dest && std::fs::read(&dest).is_ok_and(|b| b == new) {
            continue;
        }
        std::fs::create_dir_all(&off)?;
        let mut target = off.join(&n);
        if target.try_exists()? {
            let time = stamp();
            let mut index = 1u64;
            loop {
                target = off.join(format!("{time}-{index}-{n}"));
                if !target.try_exists()? {
                    break;
                }
                index += 1;
            }
        }
        std::fs::rename(e.path(), &target)?;
        moved.push(n);
    }
    if !dest.exists() {
        std::fs::write(&dest, &new)?;
    }
    Ok(moved)
}

/// Puts a save in place: the current `0009000000000001` moves to `save-backups\<time>\`, then the chosen one is
/// copied in. Returns the backup folder, when there was a save to back up.
pub fn use_save(larp_root: &Path, source: &Path, cache: &Path) -> io::Result<Option<PathBuf>> {
    let opened = saves::open(source, cache)?;
    let saves_dir = saves::larp_saves(larp_root);
    let current = saves_dir.join(saves::USER);
    let mut backup = None;
    if current.exists() {
        // Never an existing folder: two swaps in one second must not merge saves.
        let dir = saves::free_dir(&saves::backups_dir(larp_root), &stamp());
        std::fs::create_dir_all(&dir)?;
        let target = dir.join(saves::USER);
        if std::fs::rename(&current, &target).is_err() {
            saves::copy_dir(&current, &target)?;
            std::fs::remove_dir_all(&current)?;
        }
        backup = Some(dir);
    }
    std::fs::create_dir_all(&saves_dir)?;
    saves::copy_dir(&opened.user, &current)?;
    Ok(backup)
}

/// `yyyyMMdd-HHmmss`, local time (the backup folders' names, as `Join-Larp.ps1` makes them).
pub fn stamp() -> String {
    chrono::Local::now().format("%Y%m%d-%H%M%S").to_string()
}

/// Runs the plan: DLL, save, then larp in its own console window. Windows only.
pub fn launch(req: &JoinRequest, plan: &Plan, cache: &Path) -> io::Result<Vec<String>> {
    let mut notes = prepare(req, plan, cache)?;
    start(&req.larp_root, &plan.script, &plan.env)?;
    notes.push(format!("Запущен Larp под ником «{}» на {}:{}", req.name.trim(), plan.host, plan.port));
    Ok(notes)
}

/// Everything LAUNCH does before starting larp: the DLL into `mods\`, the chosen save into larp.
pub fn prepare(req: &JoinRequest, plan: &Plan, cache: &Path) -> io::Result<Vec<String>> {
    if larp::is_running() {
        return Err(io::Error::other("Сначала закрой игру."));
    }
    let mut notes = Vec::new();
    for n in install_dll(&req.larp_root, &plan.dll)? {
        notes.push(format!("Файл {n} перенесён в mods-off"));
    }
    if let Some(s) = &plan.save {
        if let Some(b) = use_save(&req.larp_root, s, cache)? {
            notes.push(format!("Предыдущее сохранение в {}", b.display()));
        }
    }
    Ok(notes)
}

#[cfg(windows)]
fn start(root: &Path, script: &Path, env: &[(String, String)]) -> io::Result<()> {
    use std::os::windows::process::CommandExt;
    const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;
    std::process::Command::new("cmd.exe")
        .arg("/c")
        .arg(script)
        .current_dir(root)
        .envs(env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
        .creation_flags(CREATE_NEW_CONSOLE)
        .spawn()
        .map(|_| ())
}

#[cfg(not(windows))]
fn start(_: &Path, _: &Path, _: &[(String, String)]) -> io::Result<()> {
    Err(io::Error::other("larp runs on Windows only"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setup_repairs_disabled_mod_and_existing_vodka_conflict() {
        for active in [false, true] {
            let t = tempfile::tempdir().unwrap();
            let root = t.path();
            let mods = root.join("mods");
            let dll = root.join("senchmp.dll");
            let disabled = "senchmp.dll.disabled";
            std::fs::create_dir(&mods).unwrap();
            std::fs::write(&dll, b"new").unwrap();
            if active {
                std::fs::write(mods.join("senchmp.dll"), b"new").unwrap();
            }
            std::fs::write(mods.join(disabled), b"old").unwrap();
            std::fs::write(mods.join("other.dll.disabled"), b"other").unwrap();
            assert_eq!(install_dll(root, &dll).unwrap(), vec![disabled.to_string()]);
            assert!(!mods.join(disabled).exists());
            assert_eq!(std::fs::read(mods.join("senchmp.dll")).unwrap(), b"new");
            assert_eq!(std::fs::read(mods.join("other.dll.disabled")).unwrap(), b"other");
            assert!(install_dll(root, &dll).unwrap().is_empty());
            std::fs::write(mods.join(disabled), b"second").unwrap();
            install_dll(root, &dll).unwrap();
            assert_eq!(std::fs::read(root.join("mods-off").join(disabled)).unwrap(), b"old");
            assert_eq!(std::fs::read_dir(root.join("mods-off")).unwrap().count(), 2);
        }
    }

    #[test]
    fn names() {
        assert!(check_name("Jason").is_ok());
        assert!(check_name("  ").is_err());
        assert!(check_name("abcdefghijklmnopqrstuvwxy").is_err()); // 25 bytes
        assert!(check_name("ÄÄÄÄÄÄÄÄÄÄÄÄ").is_ok()); // 24 bytes
        assert!(check_name("ÄÄÄÄÄÄÄÄÄÄÄÄÄ").is_err());
        assert!(check_name("a\tb").is_err());
    }

    #[test]
    fn hosts() {
        assert_eq!(parse_host("26.1.2.3", 7777), Ok(("26.1.2.3".into(), 7777)));
        assert_eq!(parse_host(" 26.1.2.3:7800 ", 7777), Ok(("26.1.2.3".into(), 7800)));
        assert_eq!(parse_host("friend.example", 9000), Ok(("friend.example".into(), 9000)));
        assert!(parse_host("26.1.2", 7777).is_err());
        assert!(parse_host("300.1.2.3", 7777).is_err());
        assert!(parse_host("26.1.2.3:x", 7777).is_err());
        assert!(parse_host("", 7777).is_err());
        assert!(parse_host("a b", 7777).is_err());
    }

    #[test]
    fn extra_settings() {
        assert_eq!(parse_extra("# c\n\nSENCHMP_OVERLAY=1\n").unwrap(), vec![("SENCHMP_OVERLAY".into(), "1".into())]);
        assert!(parse_extra("LARP_X=1").is_err());
        assert!(parse_extra("SENCHMP_=1").is_err());
        assert!(parse_extra("SENCHMP_X").is_err());
    }

    #[test]
    fn dlls() {
        assert!(is_client_dll("senchmp-0.0.65-lan.dll") && is_client_dll("senchmp.dll"));
        assert!(!is_client_dll("senchmp-probe-0.0.3.dll") && !is_client_dll("ViceHook.dll"));
        assert!(dll_version("senchmp-0.0.65-lan.dll") > dll_version("senchmp-0.0.9-lan.dll"));
        let t = tempfile::tempdir().unwrap();
        for n in ["senchmp-0.0.9-lan.dll", "senchmp-0.0.65-lan.dll", "senchmp-probe-0.0.3.dll"] {
            std::fs::write(t.path().join(n), n).unwrap();
        }
        assert_eq!(find_dll(t.path()).unwrap().file_name().unwrap(), "senchmp-0.0.65-lan.dll");
    }

    fn larp_folder(t: &Path) -> PathBuf {
        let root = t.join("Larp");
        std::fs::create_dir_all(root.join("bin")).unwrap();
        std::fs::write(root.join("bin/larp.exe"), b"MZ").unwrap();
        std::fs::write(root.join("series-s.cmd"), b"@echo off").unwrap();
        let game = t.join("game");
        std::fs::create_dir_all(&game).unwrap();
        std::fs::write(game.join(larp::GAME_EXE), b"MZ").unwrap();
        larp::write_game_dir(&root, &game).unwrap();
        root
    }

    #[test]
    fn plan_and_environment_match_join_larp() {
        let t = tempfile::tempdir().unwrap();
        let root = larp_folder(t.path());
        let dll = t.path().join("senchmp-0.0.65-lan.dll");
        std::fs::write(&dll, b"dll").unwrap();
        let mut req = JoinRequest {
            larp_root: root.clone(),
            name: "Lucia".into(),
            host: "26.0.0.7".into(),
            port: 7777,
            password: "pw".into(),
            dll: Some(dll),
            extra: "SENCHMP_OVERLAY=1".into(),
            ..Default::default()
        };
        let (p, warn) = plan(&req).unwrap();
        assert!(warn.is_empty());
        let get = |k: &str| p.env.iter().find(|(e, _)| e == k).map(|(_, v)| v.clone());
        assert_eq!(get("SENCHMP_SERVER").as_deref(), Some("26.0.0.7:7777"));
        assert_eq!(get("SENCHMP_NAME").as_deref(), Some("Lucia"));
        assert_eq!(get("SENCHMP_PASSWORD").as_deref(), Some("pw"));
        assert_eq!(get("SENCHMP_OVERLAY").as_deref(), Some("1")); // the extra line wins
        assert_eq!(p.env.iter().filter(|(k, _)| k == "SENCHMP_OVERLAY").count(), 1);
        for k in ["SENCHMP_ENABLED", "SENCHMP_PUPPETS", "SENCHMP_DEDICATED", "SENCHMP_AMBIENT", "SENCHMP_AMBIENT_PEDS"] {
            assert_eq!(get(k).as_deref(), Some("1"), "{k}");
        }
        assert_eq!(p.script, root.join("series-s.cmd"));
        assert_eq!(p.steps.len(), 3);
        req.name.clear();
        req.host = "1.2".into();
        let errs = plan(&req).unwrap_err();
        assert_eq!(errs.iter().filter(|p| p.blocks).count(), 2);
    }

    #[test]
    fn installs_the_dll_and_moves_old_ones() {
        let t = tempfile::tempdir().unwrap();
        let root = larp_folder(t.path());
        let mods = root.join("mods");
        std::fs::create_dir_all(&mods).unwrap();
        std::fs::write(mods.join("senchmp-0.0.37-lan.dll"), b"old").unwrap();
        std::fs::write(mods.join("senchmp-probe-0.0.3.dll"), b"probe").unwrap();
        std::fs::write(mods.join("other-mod.asi"), b"x").unwrap();
        let dll = t.path().join("senchmp-0.0.65-lan.dll");
        std::fs::write(&dll, b"new").unwrap();
        assert_eq!(install_dll(&root, &dll).unwrap(), vec!["senchmp-0.0.37-lan.dll".to_string()]);
        assert_eq!(std::fs::read(mods.join("senchmp-0.0.65-lan.dll")).unwrap(), b"new");
        assert!(root.join("mods-off/senchmp-0.0.37-lan.dll").is_file());
        assert!(mods.join("senchmp-probe-0.0.3.dll").is_file() && mods.join("other-mod.asi").is_file());
        // Again: nothing to do. A different file under the same name: moved aside, then replaced.
        assert!(install_dll(&root, &dll).unwrap().is_empty());
        std::fs::write(mods.join("senchmp-0.0.65-lan.dll"), b"tampered").unwrap();
        assert_eq!(install_dll(&root, &dll).unwrap().len(), 1);
        assert_eq!(std::fs::read(mods.join("senchmp-0.0.65-lan.dll")).unwrap(), b"new");
    }

    #[test]
    fn swaps_the_save_and_keeps_a_backup() {
        let t = tempfile::tempdir().unwrap();
        let root = larp_folder(t.path());
        let cur = saves::tests::make_save(&saves::larp_saves(&root), "Old");
        assert!(cur.is_dir());
        let src = t.path().join("boat");
        saves::tests::make_save(&src, "Boat");
        let backup = use_save(&root, &src, &t.path().join("cache")).unwrap().unwrap();
        assert_eq!(saves::slots(&backup.join(saves::USER))[0].title.as_deref(), Some("Old"));
        assert_eq!(saves::slots(&saves::larp_saves(&root).join(saves::USER))[0].title.as_deref(), Some("Boat"));
    }

    #[test]
    fn two_swaps_in_one_second_keep_both_saves() {
        let t = tempfile::tempdir().unwrap();
        let root = larp_folder(t.path());
        saves::tests::make_save(&saves::larp_saves(&root), "First");
        let a = t.path().join("a");
        saves::tests::make_save(&a, "Second");
        let b = t.path().join("b");
        saves::tests::make_save(&b, "Third");
        let cache = t.path().join("cache");
        let b1 = use_save(&root, &a, &cache).unwrap().unwrap();
        let b2 = use_save(&root, &b, &cache).unwrap().unwrap();
        assert_ne!(b1, b2);
        let titles: Vec<_> = saves::backups(&root).iter().map(|x| x.title()).collect();
        assert!(titles.contains(&"First".to_string()) && titles.contains(&"Second".to_string()), "{titles:?}");
    }

    #[test]
    fn stamps() {
        assert_eq!(stamp().len(), 15);
    }
}
