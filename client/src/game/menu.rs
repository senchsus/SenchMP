//! The F8 menu: players, trainer (A137), teleports, PvP and diagnostics. Local only: it moves and changes the
//! local player; what needs game commands it hands to the trainer as [`Action`]s (`dedicated::trainer`).
//!
//! A143 (0.0.91): the tester's redesign ("Sench MP in-game menu", docs/F8-MENU.md) replaces the old text menu:
//! a page tree drawn by `MenuPanel` in the name-tag movie (`root.menu2`). Keys: F8 open/close, arrows move,
//! Enter select, Backspace back, Left/Right change, F search, Shift+Enter favourite/save; the old F-keys still
//! work (F9/F10 move, F11 select, F7 back, F6 change). `SENCHMP_MENU=classic` brings back the old text menu
//! (F7 next page, F9/F10 up/down, F11 do it, F6 the page's second action).
use std::time::{Duration, Instant};
use std::{path::Path, sync::OnceLock};

use viper_rt::{engine, math::Vec3};
use windows_sys::Win32::{
    System::Threading::GetCurrentProcessId,
    UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId},
};

#[link(name = "user32")]
extern "system" {
    fn GetAsyncKeyState(key: i32) -> i16;
}

pub struct Preset {
    name: String,
    at: Vec3,
}
static PRESETS: OnceLock<Vec<Preset>> = OnceLock::new();

pub fn load_presets(path: &Path) -> Result<usize, String> {
    let data = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let mut rows = Vec::new();
    for row in data.lines().filter(|row| !row.trim().is_empty()) {
        let fields: Vec<_> = row.split('\t').collect();
        let [name, x, y, z] = fields.as_slice() else {
            continue;
        };
        let (Ok(x), Ok(y), Ok(z)) = (x.parse(), y.parse(), z.parse()) else {
            continue;
        };
        let at = Vec3::new(x, y, z);
        if !name.is_empty() && at.is_finite() {
            rows.push(Preset {
                name: name.chars().filter(|c| !c.is_control()).take(72).collect(),
                at,
            });
        }
    }
    rows.sort_by(|a, b| a.name.cmp(&b.name));
    let len = rows.len();
    PRESETS.set(rows).map_err(|_| "presets already loaded")?;
    Ok(len)
}

/// What the menu asks the trainer to do (it has the game commands; the menu only has positions).
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Into player `id`'s car (our copy of it), in a free seat.
    IntoCar(u8),
    God(bool),
    NeverWanted(bool),
    Heal,
    Repair,
    /// Spawn a vehicle of this model next to us and put us in it (replaces the last one spawned).
    Spawn(u64),
    /// Play as this ped model; `None`: back to our own character.
    Model(Option<u64>),
    /// A chat line or server command (`/passive on`).
    Chat(String),
    /// A143: fill body armor.
    Armor,
    /// A143: run speed multiplier (1.0 = the game's own).
    RunSpeed(f32),
    /// A143: stamina kept full.
    Stamina(bool),
    /// A143: a map waypoint at (x, y).
    WaypointAt(f32, f32),
}

/// What the trainer shows on the menu's pages.
#[derive(Default)]
pub struct View<'a> {
    pub god: bool,
    pub never_wanted: bool,
    /// Vehicle categories: (name, [(model hash, label)]).
    pub vehicles: &'a [(&'static str, Vec<(u64, String)>)],
    /// Ped models to play as: (None = our own character, label).
    pub models: &'a [(Option<u64>, String)],
    /// PvP: our state in words, and one line per other player.
    pub pvp_me: String,
    pub pvp_others: Vec<String>,
    /// Passive now (F11 on the PvP page turns it the other way).
    pub passive: bool,
    /// Teams server: F6 cycles our team.
    pub teams: bool,
    pub team: u8,
    /// The newest chat lines (server replies to /passive, /pvp).
    pub chat: Vec<String>,
    /// The trainer's answer to the last action.
    pub result: &'a str,
}

#[derive(Default)]
pub struct Menu {
    pressed: [bool; 6],
    tab: usize,
    /// Selected row per page.
    index: [usize; TABS.len()],
    /// Selected vehicle category.
    category: usize,
    peer_id: Option<u8>,
    pub open: bool,
    pub hide_tags: bool,
    saved: Option<Vec3>,
    /// A long teleport waiting for the destination's collision to load (A74): (where, since, height known).
    travel: Option<(Vec3, Instant, bool)>,
    message: String,
    pub text: String,
    pub log: Option<String>,
    /// Actions for the trainer, taken every tick.
    pub actions: Vec<Action>,
    /// A143: the new menu (see `poll_panel`).
    ui: Ui,
    /// What `root.menu2` shows: the head line and the rows ("" head: hidden).
    pub panel_head: String,
    pub panel_rows: String,
}

pub struct Player<'a> {
    pub id: u8,
    pub name: &'a str,
    pub at: Option<Vec3>,
    /// Our copy of their car exists (they drive or ride).
    pub in_car: bool,
    /// A143: the session's host (lowest id).
    pub host: bool,
}

/// How long a long teleport waits for collision before giving up (the player stays put).
const TRAVEL_TIMEOUT: Duration = Duration::from_secs(10);
const TABS: [&str; 7] = ["ИГРОКИ", "ПЕРСОНАЖ", "ТРАНСПОРТ", "МОДЕЛЬ", "ТЕЛЕПОРТ", "PVP", "ДИАГНОСТИКА"];
const SELF_ROWS: [&str; 5] = ["Бессмертие", "Без розыска", "Восстановить здоровье", "К метке на карте", "Починить машину"];
const PVP_ROWS: usize = 2;

impl Menu {
    /// Advances a pending long teleport: keeps asking for the destination's collision, and moves the player
    /// (or the car they sit in) only once `ground_z` finds ground near the destination height (no falling
    /// through an unloaded world). A waypoint has no height: any ground below 1500 m counts. Runs every tick,
    /// menu open or not (called by the trainer's tick).
    pub fn travel_step(&mut self, local: usize) {
        let Some((at, since, exact)) = self.travel else { return };
        if local == 0 {
            return;
        }
        engine::request_collision_at(at);
        let from = if exact { Vec3::new(at.x, at.y, at.z + 3.0) } else { Vec3::new(at.x, at.y, 1500.0) };
        let ground = engine::ground_z(from).filter(|z| !exact || (z - at.z).abs() <= 6.0);
        if let Some(z) = ground {
            let to = Vec3::new(at.x, at.y, z + 0.2);
            match unsafe { engine::ped_vehicle(local) } {
                Some(car) => unsafe {
                    engine::set_entity_position(car, Vec3::new(to.x, to.y, to.z + 1.0), true);
                },
                None => unsafe { engine::set_ped_position(local, to, true) },
            }
            self.travel = None;
            self.message = format!("Переход за {:.1} с", since.elapsed().as_secs_f32());
            self.log = Some(format!("long teleport landed at {:.1}, {:.1}, {:.1} after {:.1} s", at.x, at.y, z, since.elapsed().as_secs_f32()));
        } else if since.elapsed() >= TRAVEL_TIMEOUT {
            self.travel = None;
            self.message = "Место не загрузилось за 10 с. Переход отменён.".into();
            self.log = Some(format!("long teleport to {:.1}, {:.1}, {:.1} timed out", at.x, at.y, at.z));
        }
    }

    /// Teleports to `at` now if it is close and level, else after its collision loads.
    fn go(&mut self, local: usize, here: Vec3, at: Vec3) -> String {
        if !at.is_finite() {
            return "Неверная позиция".into();
        }
        if here.distance(at) <= 35.0 && (at.z - here.z).abs() <= 3.0 && unsafe { engine::ped_vehicle(local) }.is_none() {
            unsafe { engine::set_ped_position(local, at, true) };
            return "Готово".into();
        }
        self.travel = Some((at, Instant::now(), true));
        format!("Загрузка места ({:.0} м)…", here.distance(at))
    }

    /// To the map waypoint (A137): its height comes from the height map when it has one, else from the
    /// ground once loaded.
    pub fn waypoint(&mut self, local: usize) -> String {
        let Some((x, y)) = engine::waypoint() else {
            return "Сначала поставь метку на карте".into();
        };
        let here = unsafe { engine::position(local) };
        match engine::terrain_height(x, y) {
            Some(h) => self.travel = Some((Vec3::new(x, y, h), Instant::now(), true)),
            None => self.travel = Some((Vec3::new(x, y, 0.0), Instant::now(), false)),
        }
        self.log = Some(format!("waypoint teleport to {x:.1}, {y:.1}"));
        format!("К метке ({:.0} м)…", (here.x - x).hypot(here.y - y))
    }

    /// The menu's page and keys; `local` is 0 while the player can't use it (pauses, cutscenes). Long teleports
    /// are stepped by the caller ([`Menu::travel_step`]), so test commands can use them too.
    pub fn poll(&mut self, players: &[Player], local: usize, stats: &str, view: &View) {
        if classic_menu() {
            self.poll_classic(players, local, stats, view);
        } else {
            self.poll_panel(players, local, stats, view);
        }
    }

    fn poll_classic(&mut self, players: &[Player], local: usize, stats: &str, view: &View) {
        const KEYS: [i32; 6] = [0x77, 0x76, 0x78, 0x79, 0x7a, 0x75]; // F8, F7, F9, F10, F11, F6
        let mut pid = 0;
        let foreground = unsafe { GetForegroundWindow() };
        if foreground.is_null() {
            return;
        }
        unsafe { GetWindowThreadProcessId(foreground, &mut pid) };
        if pid != unsafe { GetCurrentProcessId() } {
            return;
        }
        let down = KEYS.map(|key| unsafe { GetAsyncKeyState(key) } < 0);
        let [toggle, tab, prev, next, apply, alternate] = std::array::from_fn(|i| down[i] && !self.pressed[i]);
        self.pressed = down;
        let shift = unsafe { GetAsyncKeyState(0x10) } < 0;
        if toggle {
            self.open = !self.open;
        }
        if !self.open || local == 0 {
            self.text.clear();
            return;
        }
        let here = unsafe { engine::position(local) };
        if tab {
            self.tab = (self.tab + 1) % TABS.len();
            self.peer_id = None;
            self.message.clear();
        }
        let presets = PRESETS.get().map(Vec::as_slice).unwrap_or_default();
        if self.tab == 0 {
            if let Some(i) = self.peer_id.and_then(|id| players.iter().position(|p| p.id == id)) {
                self.index[0] = i;
            }
        }
        if self.tab == 2 && alternate && !view.vehicles.is_empty() {
            self.category = (self.category + 1) % view.vehicles.len();
            self.index[2] = 0;
        }
        let cars = view.vehicles.get(self.category);
        let len = match self.tab {
            0 => players.len(),
            1 => SELF_ROWS.len(),
            2 => cars.map_or(0, |c| c.1.len()),
            3 => view.models.len(),
            4 => presets.len() + 1,
            5 => PVP_ROWS,
            _ => 0,
        };
        let step = if shift { 10 } else { 1 };
        let i = &mut self.index[self.tab];
        if len > 0 {
            *i = (*i).min(len - 1);
            if prev {
                *i = (*i + len - step % len) % len;
            }
            if next {
                *i = (*i + step) % len;
            }
        }
        let i = *i;
        let mut msg = None;
        let page = match self.tab {
            0 => match players.get(i) {
                Some(p) => {
                    self.peer_id = Some(p.id);
                    if apply {
                        msg = Some(match p.at {
                            Some(at) => self.go(local, here, at),
                            None => "Персонаж ещё загружается".into(),
                        });
                    }
                    if alternate {
                        msg = Some(if p.in_car {
                            self.actions.push(Action::IntoCar(p.id));
                            format!("В машину игрока {}…", p.name)
                        } else {
                            "Игрок не в машине".into()
                        });
                    }
                    let distance = p.at.map(|at| format!("{:.0} м", here.distance(at))).unwrap_or_else(|| "загрузка".into());
                    let car = if p.in_car { "  [в машине]" } else { "" };
                    let list: String = players
                        .iter()
                        .enumerate()
                        .map(|(k, q)| format!("{} #{} {}\n", if k == i { ">" } else { " " }, q.id, q.name))
                        .collect();
                    format!("ИГРОКИ  {}/{len}   {distance}{car}\n{list}F11  К игроку   F6  В машину", i + 1)
                }
                None => "ИГРОКИ\nДругих игроков нет".into(),
            },
            1 => {
                if apply {
                    msg = Some(match i {
                        0 => {
                            self.actions.push(Action::God(!view.god));
                            format!("Бессмертие {}", if view.god { "выкл." } else { "вкл." })
                        }
                        1 => {
                            self.actions.push(Action::NeverWanted(!view.never_wanted));
                            format!("Без розыска {}", if view.never_wanted { "выкл." } else { "вкл." })
                        }
                        2 => {
                            self.actions.push(Action::Heal);
                            "Здоровье восстановлено".into()
                        }
                        3 => self.waypoint(local),
                        _ => {
                            self.actions.push(Action::Repair);
                            "Ремонт…".into()
                        }
                    });
                }
                let rows: String = SELF_ROWS
                    .iter()
                    .enumerate()
                    .map(|(k, name)| {
                        let state = match k {
                            0 => if view.god { "  ВКЛ." } else { "  выкл." },
                            1 => if view.never_wanted { "  ВКЛ." } else { "  выкл." },
                            _ => "",
                        };
                        format!("{} {name}{state}\n", if k == i { ">" } else { " " })
                    })
                    .collect();
                format!("ПЕРСОНАЖ\n{rows}F11  Выбрать")
            }
            2 => match cars {
                Some((cat, list)) if !list.is_empty() => {
                    let (hash, label) = &list[i];
                    if apply {
                        self.actions.push(Action::Spawn(*hash));
                        msg = Some(format!("Создание {label}…"));
                    }
                    let near: String = (i.saturating_sub(2)..(i + 3).min(list.len()))
                        .map(|k| format!("{} {}\n", if k == i { ">" } else { " " }, list[k].1))
                        .collect();
                    format!("ТРАНСПОРТ  {cat} ({}/{})  {}/{len}\n{near}F11  Создать и сесть   F6  Категория\nShift+F9/F10  По 10", self.category + 1, view.vehicles.len(), i + 1)
                }
                Some((cat, _)) => format!("ТРАНСПОРТ  {cat}\nПусто\nF6  Категория"),
                None => "ТРАНСПОРТ\nЗагрузка списка…".into(),
            },
            3 => match view.models.get(i) {
                Some((hash, label)) => {
                    if apply {
                        self.actions.push(Action::Model(*hash));
                        msg = Some(format!("Смена на {label}…"));
                    }
                    let near: String = (i.saturating_sub(2)..(i + 3).min(view.models.len()))
                        .map(|k| format!("{} {}\n", if k == i { ">" } else { " " }, view.models[k].1))
                        .collect();
                    format!("МОДЕЛЬ  {}/{len}\n{near}F11  Выбрать пешком\nShift+F9/F10  По 10", i + 1)
                }
                None => "МОДЕЛЬ\nЗагрузка…".into(),
            },
            4 => {
                if i == 0 {
                    if apply {
                        msg = Some(self.waypoint(local));
                    }
                    format!("ТЕЛЕПОРТ  1/{len}\n> Метка на карте\nF11  Перейти вместе с машиной")
                } else {
                    let p = &presets[i - 1];
                    if apply {
                        msg = Some(self.go(local, here, p.at));
                    }
                    format!("ТЕЛЕПОРТ  {}/{len}\n> {}  ({:.0} м)\nF11  Перейти   Shift+F9/F10  По 10", i + 1, p.name, here.distance(p.at))
                }
            }
            5 => {
                if apply {
                    let line = match i {
                        0 if view.passive => "/passive off",
                        0 => "/passive on",
                        _ => "/pvp status",
                    };
                    self.actions.push(Action::Chat(line.into()));
                    msg = Some(format!("Отправлено {line}"));
                }
                if alternate && view.teams {
                    let team = (view.team + 1) % 5;
                    self.actions.push(Action::Chat(format!("/team {team}")));
                    msg = Some(format!("Отправлено /team {team}"));
                }
                let rows = [if view.passive { "Включить PvP" } else { "Пассивный режим" }, "Запросить статус"];
                let rows: String = rows.iter().enumerate().map(|(k, r)| format!("{} {r}\n", if k == i { ">" } else { " " })).collect();
                let others: String = view.pvp_others.iter().map(|l| format!("  {l}\n")).collect();
                let chat: String = view.chat.iter().rev().take(3).rev().map(|l| format!("  {l}\n")).collect();
                let team = if view.teams { "   F6  Следующая команда" } else { "" };
                format!("PVP   {}\n{rows}{others}{chat}F11  Выбрать{team}", view.pvp_me)
            }
            _ => {
                if alternate {
                    self.saved = Some(here);
                    msg = Some("Позиция сохранена".into());
                }
                if next {
                    self.hide_tags = !self.hide_tags;
                }
                if prev {
                    self.log = Some(format!("{stats} | local {:.2}, {:.2}, {:.2}", here.x, here.y, here.z));
                    msg = Some("Записано в senchmp.log".into());
                }
                if apply {
                    msg = Some(match self.saved {
                        Some(at) => self.go(local, here, at),
                        None => "Нет позиции. Сохрани её по F6.".into(),
                    });
                }
                format!(
                    "ДИАГНОСТИКА\n{stats}\nПозиция {:.2}, {:.2}, {:.2}\nF9  Журнал   F10  Ники — {}\nF6  Сохранить   F11  Вернуться",
                    here.x,
                    here.y,
                    here.z,
                    if self.hide_tags { "выкл." } else { "вкл." }
                )
            }
        };
        if let Some(m) = msg {
            self.message = m;
        } else if !view.result.is_empty() && self.message.ends_with("...") {
            // The trainer's answer replaces "Spawning ...", "Changing to ...".
            self.message = view.result.to_string();
        }
        self.text = format!(
            "Sench MP   F8 Закрыть   F7 Страница {}/{} — {}   F9/F10 Листать\n\n{page}\n{}",
            self.tab + 1,
            TABS.len(),
            TABS[self.tab],
            self.message
        );
    }
}

// ---------------------------------------------------------------------------------------------------------------
// A143: the new menu.

/// `SENCHMP_MENU=classic`: the old text menu.
fn classic_menu() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("SENCHMP_MENU").is_ok_and(|v| v.eq_ignore_ascii_case("classic")))
}

const THEME_KEYS: [&str; 5] = ["original", "slate", "daylight", "leonida-dusk", "warming"];
const THEME_NAMES: [&str; 5] = ["Основная", "Графит", "Дневная", "Сумерки", "Тёплая"];
const SIZES: [u32; 3] = [90, 100, 115];
const SPEEDS: [f32; 6] = [1.0, 1.2, 1.4, 1.6, 1.8, 2.0];
/// Rows shown at once; the rest scroll.
const MAX_ROWS: usize = 12;
/// What a hotkey can do (Settings › Controls and hotkeys).
const BINDABLE: [&str; 6] = ["Бессмертие", "Без розыска", "Восстановить здоровье", "К метке на карте", "Починить машину", "Первая машина из избранного"];
/// Keys a hotkey can use: F1–F5, F12 and the numpad digits (F6–F11 and the arrows belong to the menu).
const BIND_KEYS: [(i32, &str); 16] = [
    (0x70, "F1"),
    (0x71, "F2"),
    (0x72, "F3"),
    (0x73, "F4"),
    (0x74, "F5"),
    (0x7B, "F12"),
    (0x60, "Num 0"),
    (0x61, "Num 1"),
    (0x62, "Num 2"),
    (0x63, "Num 3"),
    (0x64, "Num 4"),
    (0x65, "Num 5"),
    (0x66, "Num 6"),
    (0x67, "Num 7"),
    (0x68, "Num 8"),
    (0x69, "Num 9"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
enum Page {
    #[default]
    Main,
    Players,
    Player(u8),
    Me,
    Appearance,
    Models,
    Vehicles,
    Weapons,
    Teleport,
    Places,
    Spots,
    World,
    Pvp,
    Hud,
    Settings,
    Keys,
    Diag,
}

impl Page {
    fn searchable(self) -> bool {
        matches!(self, Page::Models | Page::Vehicles | Page::Places)
    }
}

/// What a row does.
#[derive(Clone, Debug, PartialEq)]
enum Op {
    None,
    Go(Page),
    God,
    Never,
    Heal,
    Armor,
    RunSpeed,
    Stamina,
    Model(Option<u64>),
    VehCat,
    Spawn(u64),
    Repair,
    Waypoint,
    ToPlayer(u8),
    IntoCar(u8),
    WaypointTo(u8),
    Objective(f32,f32),
    Rest(bool,u64),
    Driver(u8,u64),
    Crew(&'static str,u64),
    StoryLog,
    StoryConfirm(u32,Option<u64>),
    StoryCancel,
    Place(usize),
    Spot(usize),
    SaveSpot,
    Back,
    Coords,
    Passive,
    Team,
    PvpStatus,
    Tags,
    Theme,
    Classic,
    Side,
    Size,
    Layout,
    Bind(usize),
    Log,
    SavePos,
    ReturnPos,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Sub,
    Toggle(bool),
    List,
    Slider(f32),
    Act,
    Locked,
    Info,
}

struct Row {
    label: String,
    kind: Kind,
    /// Right-hand text: a list's value, a slider's number, a lock's reason, a count.
    value: String,
    desc: String,
    new: bool,
    star: bool,
    op: Op,
}

fn row(label: impl Into<String>, kind: Kind, value: impl Into<String>, desc: impl Into<String>, op: Op) -> Row {
    Row { label: label.into(), kind, value: value.into(), desc: desc.into(), new: false, star: false, op }
}

fn locked(label: &str, why: &str, desc: &str) -> Row {
    row(label, Kind::Locked, why, desc, Op::None)
}

/// What the menu keeps between sessions: `%APPDATA%\Sench MP\menu.txt`, `key=value` lines. Local only.
#[derive(Clone, Debug, PartialEq)]
struct Prefs {
    theme: usize,
    classic_row: bool,
    right: bool,
    size: usize,
    classic_keys: bool,
    run_speed: usize,
    stamina: bool,
    favs: Vec<u64>,
    spots: Vec<(String, Vec3)>,
    binds: [Option<i32>; BINDABLE.len()],
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs { theme: launcher_theme(), classic_row: false, right: false, size: 1, classic_keys: false, run_speed: 0, stamina: false, favs: Vec::new(), spots: Vec::new(), binds: [None; BINDABLE.len()] }
    }
}

fn prefs_dir() -> Option<std::path::PathBuf> {
    std::env::var_os("APPDATA").map(|a| Path::new(&a).join("Sench MP"))
}

/// The launcher's theme (Settings › Themes), the menu's default.
fn launcher_theme() -> usize {
    let Some(text) = prefs_dir().and_then(|d| std::fs::read_to_string(d.join("launcher.toml")).ok()) else { return 0 };
    text.lines()
        .filter_map(|l| l.trim().strip_prefix("theme"))
        .filter_map(|r| r.trim_start().strip_prefix('='))
        .filter_map(|v| THEME_KEYS.iter().position(|k| *k == v.trim().trim_matches('"')))
        .next()
        .unwrap_or(0)
}

impl Prefs {
    fn load() -> Prefs {
        let mut p = Prefs::default();
        let Some(text) = prefs_dir().and_then(|d| std::fs::read_to_string(d.join("menu.txt")).ok()) else { return p };
        for line in text.lines() {
            let Some((k, v)) = line.split_once('=') else { continue };
            let n = v.trim().parse::<usize>().ok();
            match k.trim() {
                "theme" => p.theme = THEME_KEYS.iter().position(|t| *t == v.trim()).unwrap_or(p.theme),
                "classic_row" => p.classic_row = v.trim() == "1",
                "right" => p.right = v.trim() == "1",
                "size" => p.size = n.unwrap_or(1).min(SIZES.len() - 1),
                "classic_keys" => p.classic_keys = v.trim() == "1",
                "run_speed" => p.run_speed = n.unwrap_or(0).min(SPEEDS.len() - 1),
                "stamina" => p.stamina = v.trim() == "1",
                "fav" => {
                    if let Ok(h) = u64::from_str_radix(v.trim(), 16) {
                        if p.favs.len() < 64 && !p.favs.contains(&h) {
                            p.favs.push(h);
                        }
                    }
                }
                "spot" => {
                    let f: Vec<&str> = v.split('\t').collect();
                    if let [name, x, y, z] = f.as_slice() {
                        if let (Ok(x), Ok(y), Ok(z)) = (x.parse(), y.parse(), z.parse()) {
                            let at = Vec3::new(x, y, z);
                            if at.is_finite() && p.spots.len() < 64 {
                                p.spots.push((name.chars().filter(|c| !c.is_control()).take(40).collect(), at));
                            }
                        }
                    }
                }
                k if k.starts_with("bind") => {
                    if let (Ok(i), Ok(key)) = (k[4..].parse::<usize>(), v.trim().parse::<i32>()) {
                        if i < BINDABLE.len() && BIND_KEYS.iter().any(|(c, _)| *c == key) {
                            p.binds[i] = Some(key);
                        }
                    }
                }
                _ => {}
            }
        }
        p
    }

    fn save(&self) {
        let Some(dir) = prefs_dir() else { return };
        let mut out = format!(
            "theme={}\nclassic_row={}\nright={}\nsize={}\nclassic_keys={}\nrun_speed={}\nstamina={}\n",
            THEME_KEYS[self.theme], self.classic_row as u8, self.right as u8, self.size, self.classic_keys as u8, self.run_speed, self.stamina as u8
        );
        for h in &self.favs {
            out += &format!("fav={h:x}\n");
        }
        for (name, at) in &self.spots {
            out += &format!("spot={name}\t{}\t{}\t{}\n", at.x, at.y, at.z);
        }
        for (i, b) in self.binds.iter().enumerate() {
            if let Some(k) = b {
                out += &format!("bind{i}={k}\n");
            }
        }
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(dir.join("menu.txt"), out);
    }
}

/// Typing into the menu: a search, or coordinates.
#[derive(Clone, Debug, PartialEq)]
enum Typing {
    Search,
    Coords,
}

#[derive(Default)]
struct Ui {
    prefs: Option<Prefs>,
    page: Page,
    sel: usize,
    /// Pages to go back to, with their selected row.
    stack: Vec<(Page, usize)>,
    /// Key states last tick: [up, down, left, right, enter, back, f, esc, f7, f9, f10, f11, f6].
    held: [bool; 13],
    /// The key held for repeat and when it repeats next.
    repeat: Option<(usize, Instant)>,
    typing: Option<Typing>,
    typed: String,
    /// The search kept on a searchable page.
    query: String,
    letters: Vec<bool>,
    toast: Option<(String, Instant)>,
    /// Where the last teleport started (Teleport › Back to the last spot).
    last_spot: Option<Vec3>,
    /// Settings › Controls: the hotkey being set.
    binding: Option<usize>,
    bind_held: [bool; BIND_KEYS.len()],
    /// Run speed and stamina told to the trainer once at start.
    applied: bool,
}

/// Letters, digits and punctuation the search box takes: (virtual key, character).
fn letter_keys() -> [(i32, char); 52] {
    let mut out = [(0, ' '); 52];
    for i in 0..26 {
        out[i] = (0x41 + i as i32, (b'a' + i as u8) as char);
    }
    for i in 0..10 {
        out[26 + i] = (0x30 + i as i32, (b'0' + i as u8) as char);
    }
    for i in 0..10 {
        out[36 + i] = (0x60 + i as i32, (b'0' + i as u8) as char);
    }
    out[46] = (0x20, ' ');
    out[47] = (0xBC, ',');
    out[48] = (0xBD, '-');
    out[49] = (0xBE, '.');
    out[50] = (0x6D, '-');
    out[51] = (0x6E, '.');
    out
}

static FG: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// A key held now, while the game is in front.
pub(super) fn join_chord() -> Option<bool> {
    let mut pid = 0;
    let window = unsafe { GetForegroundWindow() };
    if window.is_null() { return None; }
    unsafe { GetWindowThreadProcessId(window, &mut pid) };
    if pid != unsafe { GetCurrentProcessId() } { return None; }
    Some(unsafe { GetAsyncKeyState(0x11) < 0 && GetAsyncKeyState(0x74) < 0 })
}

fn key(vk: i32) -> bool {
    FG.load(std::sync::atomic::Ordering::Relaxed) && unsafe { GetAsyncKeyState(vk) < 0 }
}

/// Runner jobs (`menu key K`, `menu type TEXT`): presses taken on the next tick.
static INJECTED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

pub fn inject(k: &str) -> bool {
    let ok = matches!(k, "up" | "down" | "left" | "right" | "enter" | "back" | "shiftenter" | "search");
    if ok {
        if let Ok(mut q) = INJECTED.lock() {
            q.push(k.to_string());
        }
    }
    ok
}

pub fn inject_text(t: &str) {
    if let Ok(mut q) = INJECTED.lock() {
        q.push(format!("text:{t}"));
    }
}

impl Menu {
    fn prefs(&mut self) -> &mut Prefs {
        self.ui.prefs.get_or_insert_with(Prefs::load)
    }

    fn say(&mut self, msg: impl Into<String>) {
        self.ui.toast = Some((msg.into(), Instant::now()));
    }

    /// Teleport with "back" remembered.
    fn go_from(&mut self, local: usize, here: Vec3, at: Vec3) -> String {
        self.ui.last_spot = Some(here);
        self.go(local, here, at)
    }

    fn poll_panel(&mut self, players: &[Player], local: usize, stats: &str, view: &View) {
        if !self.ui.applied {
            self.ui.applied = true;
            let p = self.prefs().clone();
            if p.run_speed != 0 {
                self.actions.push(Action::RunSpeed(SPEEDS[p.run_speed]));
            }
            if p.stamina {
                self.actions.push(Action::Stamina(true));
            }
        }
        // Keys count only while the game is in front (runner jobs inject theirs either way).
        let mut pid = 0;
        let foreground = unsafe { GetForegroundWindow() };
        if !foreground.is_null() {
            unsafe { GetWindowThreadProcessId(foreground, &mut pid) };
        }
        let fg = !foreground.is_null() && pid == unsafe { GetCurrentProcessId() };
        FG.store(fg, std::sync::atomic::Ordering::Relaxed);
        let f8 = key(0x77);
        let toggle = f8 && !self.pressed[0];
        self.pressed[0] = f8;
        if toggle {
            self.open = !self.open;
            self.ui.typing = None;
        }
        // Hotkeys work with the menu closed too (not while typing or setting one).
        if local != 0 && self.ui.typing.is_none() {
            self.hotkeys(local, view);
        }
        if !self.open || local == 0 {
            self.text.clear();
            self.panel_head.clear();
            self.panel_rows.clear();
            return;
        }
        let here = unsafe { engine::position(local) };
        // Keys: edges, with repeat for up/down/left/right after 0.4 s (every 0.08 s).
        const VKS: [i32; 13] = [0x26, 0x28, 0x25, 0x27, 0x0D, 0x08, 0x46, 0x1B, 0x76, 0x78, 0x79, 0x7A, 0x75];
        let down = VKS.map(key);
        let mut hit = [false; 13];
        for i in 0..13 {
            hit[i] = down[i] && !self.ui.held[i];
        }
        let now = Instant::now();
        for i in [0, 1, 2, 3, 9, 10] {
            if hit[i] {
                self.ui.repeat = Some((i, now + Duration::from_millis(400)));
            }
        }
        if let Some((i, at)) = self.ui.repeat {
            if !down[i] {
                self.ui.repeat = None;
            } else if now >= at {
                hit[i] = true;
                self.ui.repeat = Some((i, now + Duration::from_millis(80)));
            }
        }
        self.ui.held = down;
        let mut shift = key(0x10);
        // Runner jobs: one injected press per tick.
        let injected = INJECTED.lock().ok().and_then(|mut q| if q.is_empty() { None } else { Some(q.remove(0)) });
        match injected.as_deref() {
            Some("up") => hit[0] = true,
            Some("down") => hit[1] = true,
            Some("left") => hit[2] = true,
            Some("right") => hit[3] = true,
            Some("enter") => hit[4] = true,
            Some("back") => hit[5] = true,
            Some("search") => hit[6] = true,
            Some("shiftenter") => {
                hit[4] = true;
                shift = true;
            }
            Some(t) if t.starts_with("text:") && self.ui.typing.is_some() => {
                self.ui.typed = t[5..].to_string();
                if self.ui.typing == Some(Typing::Search) {
                    self.ui.query = self.ui.typed.clone();
                }
            }
            _ => {}
        }
        // Setting a hotkey: the next bindable key, Backspace clears, Esc cancels.
        if let Some(b) = self.ui.binding {
            let keys = BIND_KEYS.map(|(vk, _)| key(vk));
            let pressed = keys.iter().zip(self.ui.bind_held.iter()).position(|(d, h)| *d && !*h);
            self.ui.bind_held = keys;
            if let Some(i) = pressed {
                self.prefs().binds[b] = Some(BIND_KEYS[i].0);
                self.prefs().save();
                self.ui.binding = None;
                self.say(format!("{} на {}", BINDABLE[b], BIND_KEYS[i].1));
            } else if hit[5] {
                self.prefs().binds[b] = None;
                self.prefs().save();
                self.ui.binding = None;
                self.say(format!("{} без клавиши", BINDABLE[b]));
            } else if hit[7] {
                self.ui.binding = None;
            }
            hit = [false; 13];
        }
        // Typing: letters, digits, space and comma; Backspace deletes; Enter keeps; Esc clears.
        if let Some(t) = self.ui.typing.clone() {
            let keys = letter_keys();
            for (j, (vk, c)) in keys.iter().enumerate() {
                let d = key(*vk);
                if d && !self.ui.letters.get(j).copied().unwrap_or(true) && self.ui.typed.len() < 40 {
                    self.ui.typed.push(*c);
                }
                if let Some(l) = self.ui.letters.get_mut(j) {
                    *l = d;
                }
            }
            if hit[5] {
                if self.ui.typed.pop().is_none() {
                    self.ui.typing = None;
                }
            } else if hit[7] {
                self.ui.typed.clear();
                self.ui.typing = None;
                if t == Typing::Search {
                    self.ui.query.clear();
                }
            } else if hit[4] {
                self.ui.typing = None;
                if t == Typing::Coords {
                    let msg = match parse_coords(&self.ui.typed) {
                        Some((at, true)) => self.go_from(local, here, at),
                        Some((at, false)) => {
                            // No height given: land on the ground there, as a waypoint does.
                            self.ui.last_spot = Some(here);
                            self.travel = Some((at, Instant::now(), false));
                            format!("Загрузка места ({:.0} м)…", (here.x - at.x).hypot(here.y - at.y))
                        }
                        None => "Введи X, Y, Z (Z необязательна)".into(),
                    };
                    self.say(msg);
                    self.ui.typed.clear();
                }
            }
            if t == Typing::Search {
                self.ui.query = self.ui.typed.clone();
            }
            hit = [false; 13];
        } else {
            self.ui.letters = letter_keys().map(|(vk, _)| key(vk)).to_vec();
        }
        let (title, rows) = self.page_rows(self.ui.page, players, here, stats, view);
        let len = rows.len();
        // Move.
        if len > 0 {
            let step = if shift { 10 } else { 1 };
            if hit[0] || hit[9] {
                self.ui.sel = (self.ui.sel + len - step % len) % len;
            }
            if hit[1] || hit[10] {
                self.ui.sel = (self.ui.sel + step) % len;
            }
            self.ui.sel = self.ui.sel.min(len - 1);
        } else {
            self.ui.sel = 0;
        }
        if hit[6] && self.ui.page.searchable() {
            self.ui.typing = Some(Typing::Search);
            self.ui.typed = self.ui.query.clone();
            self.ui.letters = letter_keys().map(|(vk, _)| key(vk)).to_vec();
        }
        if hit[5] || hit[8] {
            if !self.ui.query.is_empty() && self.ui.page.searchable() {
                self.ui.query.clear();
            } else if let Some((page, sel)) = self.ui.stack.pop() {
                self.ui.page = page;
                self.ui.sel = sel;
            } else {
                self.open = false;
            }
        }
        if let Some(r) = rows.get(self.ui.sel) {
            let dir = if hit[2] {
                -1
            } else if hit[3] || hit[12] {
                1
            } else {
                0
            };
            let enter = hit[4] || hit[11];
            if enter || dir != 0 {
                let op = r.op.clone();
                let kind = r.kind;
                if kind == Kind::Locked {
                    if enter {
                        self.say(format!("Недоступно — {}", r.value));
                    }
                } else if enter && shift {
                    self.shift_enter(&op, here);
                } else if dir == 0 || matches!(kind, Kind::List | Kind::Slider(_) | Kind::Toggle(_)) {
                    self.activate(&op, dir, local, here, players, view);
                }
            }
        }
        // The page again: what was just done may have changed it (a toggle, another page).
        drop(rows);
        let _ = title;
        let (title, rows) = self.page_rows(self.ui.page, players, here, stats, view);
        self.draw(&title, &rows, view);
        self.text.clear();
    }

    /// Shift+Enter: a vehicle becomes a favourite (or stops being one), a saved spot is removed; anywhere else
    /// this spot is saved.
    fn shift_enter(&mut self, op: &Op, here: Vec3) {
        match op {
            Op::Spawn(h) => {
                let h = *h;
                let p = self.prefs();
                let msg = if let Some(i) = p.favs.iter().position(|f| *f == h) {
                    p.favs.remove(i);
                    "Убрано из избранного"
                } else {
                    p.favs.insert(0, h);
                    p.favs.truncate(64);
                    "Добавлено в избранное"
                };
                p.save();
                self.say(msg);
            }
            Op::Spot(i) => {
                let i = *i;
                let p = self.prefs();
                if i < p.spots.len() {
                    let (name, _) = p.spots.remove(i);
                    p.save();
                    self.say(format!("Удалено — {name}"));
                }
            }
            _ => self.save_spot(here),
        }
    }

    fn save_spot(&mut self, here: Vec3) {
        let p = self.prefs();
        if p.spots.len() >= 64 {
            self.say("Достигнут лимит в 64 места");
            return;
        }
        let name = format!("Место {}", p.spots.len() + 1);
        p.spots.push((name.clone(), here));
        p.save();
        self.say(format!("Сохранено — {name}"));
    }

    fn hotkeys(&mut self, local: usize, view: &View) {
        let binds = self.prefs().binds;
        let mut fire = None;
        for (i, b) in binds.iter().enumerate() {
            let Some(vk) = *b else { continue };
            let j = BIND_KEYS.iter().position(|(k, _)| *k == vk).unwrap_or(0);
            let d = key(vk);
            if d && !self.ui.bind_held[j] && self.ui.binding.is_none() {
                fire = Some(i);
            }
        }
        if self.ui.binding.is_none() {
            self.ui.bind_held = BIND_KEYS.map(|(vk, _)| key(vk));
        }
        let Some(i) = fire else { return };
        let msg = match i {
            0 => {
                self.actions.push(Action::God(!view.god));
                format!("Бессмертие {}", if view.god { "выкл." } else { "вкл." })
            }
            1 => {
                self.actions.push(Action::NeverWanted(!view.never_wanted));
                format!("Без розыска {}", if view.never_wanted { "выкл." } else { "вкл." })
            }
            2 => {
                self.actions.push(Action::Heal);
                "Здоровье восстановлено".into()
            }
            3 => {
                self.ui.last_spot = Some(unsafe { engine::position(local) });
                self.waypoint(local)
            }
            4 => {
                self.actions.push(Action::Repair);
                "Ремонт…".into()
            }
            _ => match self.prefs().favs.first().copied() {
                Some(h) => {
                    self.actions.push(Action::Spawn(h));
                    "Загрузка избранного…".into()
                }
                None => "Добавь машину через Shift+Enter".into(),
            },
        };
        self.say(msg);
    }

    fn activate(&mut self, op: &Op, dir: i32, local: usize, here: Vec3, players: &[Player], view: &View) {
        let step = |v: usize, n: usize| if dir < 0 { (v + n - 1) % n } else { (v + 1) % n };
        let msg: Option<String> = match op {
            Op::None => None,
            Op::Go(page) => {
                self.ui.stack.push((self.ui.page, self.ui.sel));
                self.ui.page = *page;
                self.ui.sel = 0;
                self.ui.query.clear();
                None
            }
            Op::God => {
                self.actions.push(Action::God(!view.god));
                Some(format!("Бессмертие {}", if view.god { "выкл." } else { "вкл." }))
            }
            Op::Never => {
                self.actions.push(Action::NeverWanted(!view.never_wanted));
                Some(format!("Без розыска {}", if view.never_wanted { "выкл." } else { "вкл." }))
            }
            Op::Heal => {
                self.actions.push(Action::Heal);
                Some("Здоровье восстановлено".into())
            }
            Op::Armor => {
                self.actions.push(Action::Armor);
                Some("Броня…".into())
            }
            Op::RunSpeed => {
                let p = self.prefs();
                p.run_speed = if dir < 0 { p.run_speed.saturating_sub(1) } else { (p.run_speed + 1).min(SPEEDS.len() - 1) };
                if dir == 0 && p.run_speed == SPEEDS.len() - 1 {
                    p.run_speed = 0;
                }
                let v = SPEEDS[p.run_speed];
                p.save();
                self.actions.push(Action::RunSpeed(v));
                Some(format!("Скорость бега {v:.1}×"))
            }
            Op::Stamina => {
                let p = self.prefs();
                p.stamina = !p.stamina;
                let on = p.stamina;
                p.save();
                self.actions.push(Action::Stamina(on));
                Some(format!("Выносливость без ограничений {}", if on { "вкл." } else { "выкл." }))
            }
            Op::Model(h) => {
                self.actions.push(Action::Model(*h));
                Some(if h.is_some() { "Смена модели…".into() } else { "Возврат персонажа…".into() })
            }
            Op::VehCat => {
                let n = view.vehicles.len() + usize::from(!self.prefs().favs.is_empty());
                if n > 0 {
                    self.category = step(self.category, n);
                }
                None
            }
            Op::Spawn(h) => {
                self.actions.push(Action::Spawn(*h));
                Some("Создание…".into())
            }
            Op::Repair => {
                self.actions.push(Action::Repair);
                Some("Ремонт…".into())
            }
            Op::Waypoint => {
                self.ui.last_spot = Some(here);
                Some(self.waypoint(local))
            }
            Op::ToPlayer(id) => match players.iter().find(|p| p.id == *id) {
                Some(Player { at: Some(at), .. }) => Some(self.go_from(local, here, *at)),
                Some(_) => Some("Персонаж ещё загружается".into()),
                None => Some("Игрок вышел".into()),
            },
            Op::IntoCar(id) => {
                self.actions.push(Action::IntoCar(*id));
                Some("Посадка в машину…".into())
            }
            Op::Objective(x,y) => {
                self.actions.push(Action::WaypointAt(*x,*y));
                Some("Маршрут к цели построен".into())
            }
            Op::WaypointTo(id) => match players.iter().find(|p| p.id == *id).and_then(|p| p.at) {
                Some(at) => {
                    self.actions.push(Action::WaypointAt(at.x, at.y));
                    Some("Метка установлена".into())
                }
                None => Some("Персонаж ещё загружается".into()),
            },
            Op::Place(i) => match PRESETS.get().and_then(|p| p.get(*i)) {
                Some(p) => Some(self.go_from(local, here, p.at)),
                None => None,
            },
            Op::Spot(i) => match self.prefs().spots.get(*i).cloned() {
                Some((_, at)) => Some(self.go_from(local, here, at)),
                None => None,
            },
            Op::SaveSpot => {
                self.save_spot(here);
                None
            }
            Op::Back => match self.ui.last_spot {
                Some(at) => {
                    let m = self.go(local, here, at);
                    self.ui.last_spot = Some(here);
                    Some(m)
                }
                None => Some("Ещё не было переходов".into()),
            },
            Op::Coords => {
                self.ui.typing = Some(Typing::Coords);
                self.ui.typed.clear();
                self.ui.letters = letter_keys().map(|(vk, _)| key(vk)).to_vec();
                Some("Введи X, Y, Z и нажми Enter".into())
            }
            Op::Rest(yes,epoch) => {
                let cmd=if *yes {"/sleep"} else {"/awake"};
                self.actions.push(Action::Chat(format!("{cmd} {epoch}")));
                Some("Запрос отправлен".into())
            }
            Op::Driver(id,epoch)=>{
                self.actions.push(Action::Chat(format!("/story drive {id} {epoch}")));
                Some("Голос отправлен".into())
            }
            Op::Crew(action,epoch) => {
                self.actions.push(Action::Chat(format!("/story {action} {epoch}")));
                Some("Запрос отправлен".into())
            }
            Op::StoryLog | Op::StoryCancel | Op::StoryConfirm(..) => {
                let cmd=match op {
                    Op::StoryConfirm(n,Some(epoch))=>format!("/story confirm {n} {epoch}"),
                    Op::StoryConfirm(n,None)=>format!("/story confirm {n}"),
                    Op::StoryCancel=>"/story cancel".to_owned(),
                    _=>"/story".to_owned(),
                };
                self.actions.push(Action::Chat(cmd));
                Some("Запрос отправлен".into())
            }
            Op::Passive => {
                let line = if view.passive { "/passive off" } else { "/passive on" };
                self.actions.push(Action::Chat(line.into()));
                Some(format!("Отправлено {line}"))
            }
            Op::Team => {
                let team = if dir < 0 { (view.team + 4) % 5 } else { (view.team + 1) % 5 };
                self.actions.push(Action::Chat(format!("/team {team}")));
                Some(format!("Отправлено /team {team}"))
            }
            Op::PvpStatus => {
                self.actions.push(Action::Chat("/pvp status".into()));
                Some("Запрос отправлен".into())
            }
            Op::Tags => {
                self.hide_tags = !self.hide_tags;
                Some(format!("Ники {}", if self.hide_tags { "выкл." } else { "вкл." }))
            }
            Op::Theme => {
                let p = self.prefs();
                p.theme = step(p.theme, THEME_KEYS.len());
                p.save();
                None
            }
            Op::Classic => {
                let p = self.prefs();
                p.classic_row = !p.classic_row;
                p.save();
                None
            }
            Op::Side => {
                let p = self.prefs();
                p.right = !p.right;
                p.save();
                None
            }
            Op::Size => {
                let p = self.prefs();
                p.size = step(p.size, SIZES.len());
                p.save();
                None
            }
            Op::Layout => {
                let p = self.prefs();
                p.classic_keys = !p.classic_keys;
                p.save();
                Some("Обе раскладки активны. Меняются только подсказки.".into())
            }
            Op::Bind(i) => {
                if dir == 0 {
                    self.ui.binding = Some(*i);
                    self.ui.bind_held = BIND_KEYS.map(|(vk, _)| key(vk));
                    Some("Нажми F1–F5, F12 или цифру справа. Backspace — убрать, Esc — отмена.".into())
                } else {
                    None
                }
            }
            Op::Log => {
                self.log = Some(format!("menu snapshot | local {:.2}, {:.2}, {:.2}", here.x, here.y, here.z));
                Some("Записано в senchmp.log".into())
            }
            Op::SavePos => {
                self.saved = Some(here);
                Some("Позиция сохранена".into())
            }
            Op::ReturnPos => match self.saved {
                Some(at) => Some(self.go_from(local, here, at)),
                None => Some("Нет сохранённой позиции".into()),
            },
        };
        if let Some(m) = msg {
            self.say(m);
        }
    }

    /// The rows of `page`, built fresh every tick from the game's state.
    fn page_rows(&mut self, page: Page, players: &[Player], here: Vec3, stats: &str, view: &View) -> (String, Vec<Row>) {
        let q = self.ui.query.to_lowercase();
        let matches = |s: &str| q.is_empty() || s.to_lowercase().contains(&q);
        let presets = PRESETS.get().map(Vec::as_slice).unwrap_or_default();
        let prefs = self.prefs().clone();
        let dist = |at: Vec3| {
            let d = here.distance(at);
            if d >= 1000.0 {
                format!("{:.1} км", d / 1000.0)
            } else {
                format!("{d:.0} м")
            }
        };
        let (title, rows): (&str, Vec<Row>) = match page {
            Page::Main => (
                "ГЛАВНОЕ МЕНЮ",
                vec![
                    row("Игроки", Kind::Sub, format!("В сети — {}", players.len() + 1), "Перейти к игроку, сесть в машину или поставить метку.", Op::Go(Page::Players)),
                    row("Персонаж", Kind::Sub, "", "Здоровье, броня, розыск и движение.", Op::Go(Page::Me)),
                    row("Внешность", Kind::Sub, "", "Выбрать модель или вернуть своего персонажа.", Op::Go(Page::Appearance)),
                    row("Транспорт", Kind::Sub, "", "Поиск, избранное и ремонт.", Op::Go(Page::Vehicles)),
                    Row { new: true, ..row("Оружие", Kind::Sub, "", "В разработке.", Op::Go(Page::Weapons)) },
                    row("Телепорт", Kind::Sub, "", "Метки, игроки, места и координаты.", Op::Go(Page::Teleport)),
                    if crate::game::trio() {
                        row("Задания группы",Kind::Sub,"","Цели, расстояние и участники.",Op::Go(Page::World))
                    } else {row("Мир", Kind::Sub, "", "Время, погода и трафик.", Op::Go(Page::World))},
                    row("PvP", Kind::Sub, "", "Пассивный режим, команды и правила сервера.", Op::Go(Page::Pvp)),
                    Row { new: true, ..row("Интерфейс и камера", Kind::Sub, "", "Отображение ников и настройки камеры.", Op::Go(Page::Hud)) },
                    row("Настройки", Kind::Sub, "", "Тема, клавиши и положение меню.", Op::Go(Page::Settings)),
                    row("Диагностика", Kind::Sub, "", "Статистика и координаты для отчёта об ошибке.", Op::Go(Page::Diag)),
                ],
            ),
            Page::Players => (
                "ИГРОКИ",
                if players.is_empty() {
                    vec![row("Других игроков нет", Kind::Info, "", "Здесь появятся подключившиеся игроки.", Op::None)]
                } else {
                    players
                        .iter()
                        .map(|p| {
                            let far = p.at.map(dist);
                            let desc = format!(
                                "{}{} · {}",
                                if p.host { "Ведущий · " } else { "" },
                                if p.in_car { "в машине" } else { "пешком" },
                                far.as_deref().map_or("загрузка".to_string(), |d| format!("Расстояние {d}"))
                            );
                            row(p.name, Kind::Sub, if p.host { "ведущий".to_string() } else { far.unwrap_or_default() }, desc, Op::Go(Page::Player(p.id)))
                        })
                        .collect()
                },
            ),
            Page::Player(id) => {
                let p = players.iter().find(|p| p.id == id);
                if crate::game::trio() && crate::game::mission::views().iter().any(|(i,v)|*i==id && v.scene) {
                    return ("ИГРОК".into(),vec![row("Смотрит ролик",Kind::Info,"","Дождись конца ролика.",Op::None)]);
                }
                let in_car = p.is_some_and(|p| p.in_car);
                return (
                    p.map_or("ИГРОК".to_string(), |p| p.name.to_uppercase()),
                    vec![
                        if let Some((hash,_))=p.and_then(|peer|{
                            let prefix=format!("Персонаж игрока {} (",peer.name);
                            view.models.iter().find(|(hash,label)| hash.is_some() && label.starts_with(&prefix))
                        }) {
                            row("Взять модель игрока",Kind::Act,"","Только пешком. Твой сюжет и сохранение не изменятся.",Op::Model(*hash))
                        } else {
                            locked("Взять модель игрока","Недоступно","Модель совпадает или загружается. Проверь «Внешность».")
                        },
                        row("Вернуть персонажа",Kind::Act,"","Вернуться к персонажу из своего сохранения.",Op::Model(None)),
                        row("К игроку", Kind::Act, p.and_then(|p| p.at).map(dist).unwrap_or_default(), "При переходе на большое расстояние дождись загрузки местности.", Op::ToPlayer(id)),
                        if in_car {
                            row("Сесть в машину", Kind::Act, "", "Занять свободное место в машине игрока.", Op::IntoCar(id))
                        } else {
                            locked("Сесть в машину", "Игрок пешком", "Занять свободное место в машине игрока.")
                        },
                        row("Отметить на карте", Kind::Act, "", "Поставить метку в текущей позиции игрока.", Op::WaypointTo(id)),
                        locked("Наблюдать", "Только администраторы", "Камера игрока пока недоступна."),
                    ],
                );
            }
            Page::Me => (
                "ПЕРСОНАЖ",
                vec![
                    row("Бессмертие", Kind::Toggle(view.god), "", "Защита от урона.", Op::God),
                    row("Без розыска", Kind::Toggle(view.never_wanted), "", "Сбросить розыск.", Op::Never),
                    locked("Уровень розыска", "В разработке", "Настройка уровня розыска."),
                    row("Восстановить здоровье", Kind::Act, "", "Восстановить здоровье.", Op::Heal),
                    row("Броня", Kind::Act, "", "Восстановить броню.", Op::Armor),
                    locked("Свободный полёт", "Скоро", "Передвижение сквозь стены."),
                    locked("Суперпрыжок", "В разработке", "Прыжок втрое выше."),
                    row("Скорость бега", Kind::Slider(prefs.run_speed as f32 / (SPEEDS.len() - 1) as f32), format!("{:.1}×", SPEEDS[prefs.run_speed]), "Стрелками выбери скорость до двойной.", Op::RunSpeed),
                    row("Бесконечная выносливость", Kind::Toggle(prefs.stamina), "", "Бег и плавание без усталости.", Op::Stamina),
                    row("Внешность", Kind::Sub, "", "Модели персонажей. Одежда появится позже.", Op::Go(Page::Appearance)),
                ],
            ),
            Page::Appearance => (
                "ПЕРСОНАЖ",
                vec![
                    row("Модель", Kind::Sub, format!("{}", view.models.len()), "Выбранную модель видят все игроки.", Op::Go(Page::Models)),
                    Row { new: true, ..locked("Редактор одежды", "В разработке", "Настройка отдельных предметов одежды.") },
                    locked("Наряды", "В разработке", "Наряды вместе с моделью."),
                    row("Вернуть свою модель", Kind::Act, "", "Персонаж из твоего сохранения.", Op::Model(None)),
                ],
            ),
            Page::Models => {
                let rows: Vec<Row> = view
                    .models
                    .iter()
                    .filter(|(_, label)| matches(label))
                    .map(|(h, label)| row(label.clone(), Kind::Act, "", "Сменить модель пешком. Изменение увидят все.", Op::Model(*h)))
                    .collect();
                ("ВЫБОР МОДЕЛИ", if rows.is_empty() { vec![row(if view.models.is_empty() { "Загрузка моделей…" } else { "Ничего не найдено" }, Kind::Info, "", "", Op::None)] } else { rows })
            }
            Page::Vehicles => {
                let favs = !prefs.favs.is_empty();
                let n = view.vehicles.len() + usize::from(favs);
                let cat = if n == 0 { 0 } else { self.category % n };
                let all: Vec<&(u64, String)> = view.vehicles.iter().flat_map(|(_, l)| l.iter()).collect();
                let label_of = |h: u64| all.iter().find(|(k, _)| *k == h).map_or_else(|| format!("{:08x}", h as u32), |(_, l)| l.clone());
                let (cat_name, list): (String, Vec<(u64, String)>) = if !q.is_empty() {
                    ("Поиск".into(), all.iter().filter(|(_, l)| matches(l)).map(|e| (*e).clone()).collect())
                } else if favs && cat == 0 {
                    ("Избранное".into(), prefs.favs.iter().map(|h| (*h, label_of(*h))).collect())
                } else if let Some((name, l)) = view.vehicles.get(cat - usize::from(favs)) {
                    ((*name).into(), l.clone())
                } else {
                    ("Загрузка транспорта…".into(), Vec::new())
                };
                let mut rows = vec![row("Категория", Kind::List, cat_name, "Весь транспорт игры. F — поиск.", Op::VehCat)];
                if list.is_empty() && !q.is_empty() {
                    rows.push(row("Ничего не найдено", Kind::Info, "", "Backspace очищает поиск.", Op::None));
                }
                for (h, label) in list {
                    let star = prefs.favs.contains(&h);
                    rows.push(Row { star, ..row(label, Kind::Act, "", "Заменить прошлую машину и сесть в новую. Shift+Enter — в избранное.", Op::Spawn(h)) });
                }
                rows.push(row("Починить машину", Kind::Act, "", "Ремонт кузова, шин и стёкол.", Op::Repair));
                rows.push(locked("Цвета и детали", "В разработке", "Покраска, колёса, детали и номер."));
                self.category = cat;
                return ("ТРАНСПОРТ".into(), rows);
            }
            Page::Weapons => (
                "СНАРЯЖЕНИЕ",
                ["Слот 1", "Слот 2", "Слот 3", "Слот 4", "Метательное", "Ближний бой", "Парашют", "Броня", "Оформление", "Выбрать набор", "Сохранить набор", "Мои наборы"]
                    .iter()
                    .map(|l| locked(l, "В разработке", "Настройка снаряжения пока недоступна."))
                    .collect(),
            ),
            Page::Teleport => (
                "ТЕЛЕПОРТ",
                vec![
                    row("Метка на карте", Kind::Act, engine::waypoint().map(|(x, y)| dist(Vec3::new(x, y, here.z))).unwrap_or_else(|| "нет метки".into()), "Переход вместе с машиной.", Op::Waypoint),
                    row("К игроку", Kind::Sub, "", "Выбери участника сеанса.", Op::Go(Page::Players)),
                    row("Места", Kind::Sub, format!("{}", presets.len()), "Поиск по названию через F.", Op::Go(Page::Places)),
                    Row { new: true, ..row("Мои места", Kind::Sub, format!("{}", prefs.spots.len()), "Сохраняй места через Shift+Enter.", Op::Go(Page::Spots)) },
                    if self.ui.last_spot.is_some() { row("Вернуться назад", Kind::Act, "", "Отменить последний переход.", Op::Back) } else { locked("Вернуться назад", "Переходов не было", "Отменить последний переход.") },
                    row("Координаты", Kind::Act, "", "Введи X, Y, Z и нажми Enter.", Op::Coords),
                ],
            ),
            Page::Places => {
                let rows: Vec<Row> = presets
                    .iter()
                    .enumerate()
                    .filter(|(_, p)| matches(&p.name))
                    .map(|(i, p)| row(p.name.clone(), Kind::Act, dist(p.at), "При переходе на большое расстояние дождись загрузки местности.", Op::Place(i)))
                    .collect();
                ("МЕСТА", if rows.is_empty() { vec![row(if presets.is_empty() { "Список мест не загружен" } else { "Ничего не найдено" }, Kind::Info, "", "", Op::None)] } else { rows })
            }
            Page::Spots => {
                let mut rows = vec![row("Сохранить место", Kind::Act, "", "Сохранить текущую позицию. В меню работает Shift+Enter.", Op::SaveSpot)];
                for (i, (name, at)) in prefs.spots.iter().enumerate() {
                    rows.push(row(name.clone(), Kind::Act, dist(*at), "Enter — перейти. Shift+Enter — удалить.", Op::Spot(i)));
                }
                ("МОИ МЕСТА", rows)
            }
            Page::World if crate::game::trio() => {
                use crate::game::mission;
                let mut rows=Vec::new();
                let size=mission::crew_size();
                if let Some([balance,epoch,votes,total])=mission::bank() {
                    rows.push(row("Мой баланс SenchMP",Kind::Info,balance.to_string(),"Отдельно от сюжетных денег. За новый этап или задание +100.",Op::None));
                    rows.push(row(if votes==0 {"Предложить сон"} else {"Согласиться на сон"},Kind::Act,format!("{votes}/{total}"),
                        "Перевести часы на 8 часов. У всех 30 секунд на ответ.",Op::Rest(true,epoch)));
                    if votes>0 {rows.push(row("Отменить сон",Kind::Act,"","Время не изменится.",Op::Rest(false,epoch)));}
                }
                let views=mission::views();
                let watching=views.iter().filter(|(_,v)|v.scene).count();
                if watching>0 {
                    rows.push(row("Кат-сцена",Kind::Info,format!("{watching}/{size}"),
                        "Задание на паузе. Дождись возвращения игроков.",Op::None));
                }
                rows.push(row("Журнал сюжета",Kind::Act,"Обновить","Этапы группы. Файлы игры у каждого свои.",Op::StoryLog));
                if let Some([personal,next,votes])=mission::story(){
                    rows.push(row("Личный рекорд",Kind::Info,personal.to_string(),
                        "Сохрани ник для продолжения на этом сервере.",Op::None));
                    let mut blocked=false;
                    if let Some([epoch,phase,ready,scene,skip])=mission::coordination() {
                        if next>0 {
                            blocked=phase==2 || ready>0;
                            if scene==1 {
                                if skip==size as u64 {
                                    rows.push(row("Все согласны",Kind::Info,"Пропускаем","Пропусти ролик в игре.",Op::None));
                                } else {
                                    rows.push(row("За пропуск ролика",Kind::Act,format!("{skip}/{size}"),
                                        "После согласия всех пропустите ролик вручную.",Op::Crew("skip",epoch)));
                                }
                            } else if watching==0 && phase==1 {
                                let driver=mission::elected();
                                if driver!=0 {
                                    let label=players.iter().find(|p|p.id==driver).map_or("Ты",|p|p.name);
                                    rows.push(row("Водитель",Kind::Info,label,"Остальные следуют за выбранным водителем.",Op::None));
                                }
                                rows.push(row(format!("Этап {next} · все готовы"),Kind::Info,"Старт","Запустите задание в игре.",Op::None));
                                rows.push(row("Сообщить о провале",Kind::Act,"Повтор","Сбросит подтверждения всей группы.",Op::Crew("fail",epoch)));
                            } else if watching==0 {
                                let votes=mission::ballot().filter(|v|v[0]==epoch).unwrap_or_default();
                                let title=if votes[5]==1 {"Ничья · переголосуйте"} else if phase==2 {"Повтор · кто ведёт?"} else {"Кто ведёт?"};
                                rows.push(row(title,Kind::Info,format!("{ready}/{size}"),"Выбор водителя подтверждает готовность.",Op::None));
                                let me=crate::game::LOCAL_ID.load(std::sync::atomic::Ordering::Relaxed);
                                for id in 1..=3u8 {
                                    let label=if id==me {"Я"} else if let Some(p)=players.iter().find(|p|p.id==id){p.name}else{continue};
                                    rows.push(row(format!("№{id}  {label}"),Kind::Act,format!("{} / {size}",votes[id as usize+1]),
                                        "Enter — голосовать. При ничьей голосуем повторно.",Op::Driver(id,epoch)));
                                }
                                if ready>0 {
                                    rows.push(row("Снять готовность",Kind::Act,"","Отменить свой голос.",Op::Crew("withdraw",epoch)));
                                }
                            }
                        }
                    }
                    if watching>0 {
                        rows.push(row("Журнал на паузе",Kind::Info,"","Подтверди этап после окончания ролика.",Op::None));
                    } else if blocked {
                        rows.push(row("Ожидание старта",Kind::Info,"","Нужна готовность всех участников.",Op::None));
                    } else if next>0 {
                        rows.push(row(format!("Подтвердить этап {next}"),Kind::Act,format!("{votes}/{size}"),
                            "Только после совместного прохождения. Этап запишется после всех голосов.",Op::StoryConfirm(next,mission::coordination().map(|s|s[0]))));
                        if votes>0 {
                            rows.push(row("Отменить голосование",Kind::Act,"","Сбросить голоса после провала или перезапуска.",Op::StoryCancel));
                        }
                    } else {
                        rows.push(row("Ожидание группы",Kind::Info,"","Обнови после подключения всех игроков.",Op::None));
                    }
                }
                if let Some(job)=mission::job(){
                    rows.push(row("Общее задание",Kind::Info,"",job,Op::None));
                }
                if let Some([x,y,z])=mission::rally(){
                    rows.push(row("Последнее место сбора",Kind::Act,dist(Vec3::new(x,y,z)),
                        "Маршрут к последней общей цели. Сохранения раздельные.",Op::Objective(x,y)));
                }
                for (id,v) in views{
                    if !v.active && !v.scene {continue;}
                    let label=players.iter().find(|p|p.id==id).map_or("Ты",|p|p.name);
                    rows.push(row(label,Kind::Info,if v.scene {"Кат-сцена"} else {"Сюжет"},
                        "Активность на этом ПК. Сохранения у каждого свои.",Op::None));
                    for (n,pt) in v.points.into_iter().enumerate() {
                        let close=|p:Vec3|mission::near_objective([p.x,p.y,p.z],pt);
                        let count=usize::from(close(here))+players.iter().filter(|p|p.at.is_some_and(close)).count();
                        let [x,y,z]=pt;
                        rows.push(row(format!("Цель {}   рядом {}/{size}",n+1,count.min(size)),Kind::Act,
                            dist(Vec3::new(x,y,z)),"Выбери для построения маршрута. Метки обновляются на карте.",Op::Objective(x,y)));
                    }
                }
                if rows.is_empty(){rows.push(row("Свободная игра",Kind::Info,"","Активных целей нет.",Op::None));}
                ("ЗАДАНИЯ ГРУППЫ",rows)
            }
            Page::World => (
                "МИР",
                ["Время суток", "Погода", "Остановить время", "Трафик", "Прохожие"]
                    .iter()
                    .map(|l| locked(l, "Только ведущий", "Для всех игроков. Требуются роли сервера."))
                    .collect(),
            ),
            Page::Pvp => {
                let mut rows = vec![
                    row("Пассивный режим", Kind::Toggle(view.passive), "", "Игроки не наносят друг другу урон.", Op::Passive),
                    if view.teams { row("Команда", Kind::List, format!("{}", view.team), "Только на командных серверах.", Op::Team) } else { locked("Команда", "Команд нет", "Только на командных серверах.") },
                    row("Мой статус PvP", Kind::Info, view.pvp_me.clone(), "Статус на сервере.", Op::None),
                    row("Запросить статус", Kind::Act, "", "Обновить статус PvP.", Op::PvpStatus),
                ];
                for l in &view.pvp_others {
                    rows.push(row(l.clone(), Kind::Info, "", "", Op::None));
                }
                for l in view.chat.iter().rev().take(3).rev() {
                    rows.push(row(l.clone(), Kind::Info, "", "Последние ответы сервера.", Op::None));
                }
                ("PVP", rows)
            }
            Page::Hud => (
                "ИНТЕРФЕЙС И КАМЕРА",
                vec![
                    locked("Интерфейс", "В разработке", "Скрыть интерфейс для снимков."),
                    row("Ники игроков", Kind::Toggle(!self.hide_tags), "", "Имена и расстояние над игроками.", Op::Tags),
                    locked("Спидометр", "Скоро", "Скорость машины внизу справа."),
                    locked("Фоторежим", "В разработке", "Свободная камера без паузы для остальных."),
                ],
            ),
            Page::Settings => (
                "НАСТРОЙКИ",
                vec![
                    row("Тема", Kind::List, THEME_NAMES[prefs.theme], "По умолчанию как в лаунчере.", Op::Theme),
                    row("Выделение", Kind::List, if prefs.classic_row { "Классика" } else { "Sench MP" }, "Белая полоса с тёмным текстом.", Op::Classic),
                    row("Сторона меню", Kind::List, if prefs.right { "Справа" } else { "Слева" }, "Положение меню на экране.", Op::Side),
                    row("Размер меню", Kind::List, format!("{}%", SIZES[prefs.size]), "Подбери масштаб под экран.", Op::Size),
                    locked("Звуки", "В разработке", "Звуки при выборе и переходах."),
                    row("Управление и клавиши", Kind::Sub, "", "Подсказки и быстрые действия.", Op::Go(Page::Keys)),
                ],
            ),
            Page::Keys => {
                let mut rows = vec![
                    row("Подсказки", Kind::List, if prefs.classic_keys { "Клавиши F" } else { "Стрелки и Enter" }, "Обе раскладки активны. F9/F10, F11, F7, F6 или стрелки, Enter и Backspace.", Op::Layout),
                    locked("Геймпад", "В разработке", "Открывать меню с геймпада."),
                ];
                for (i, name) in BINDABLE.iter().enumerate() {
                    let v = if self.ui.binding == Some(i) {
                        "Нажми клавишу…".to_string()
                    } else {
                        prefs.binds[i].and_then(|k| BIND_KEYS.iter().find(|(c, _)| *c == k)).map_or("Не задано".to_string(), |(_, n)| (*n).to_string())
                    };
                    rows.push(row(format!("Клавиша — {name}"), Kind::Act, v, "Enter, затем F1–F5, F12 или цифра справа. Действует вне меню.", Op::Bind(i)));
                }
                ("УПРАВЛЕНИЕ", rows)
            }
            Page::Diag => (
                "ДИАГНОСТИКА",
                vec![
                    row("Сеанс", Kind::Info, format!("Игроков — {}", players.len() + 1), stats.to_string(), Op::None),
                    row("Координаты", Kind::Info, format!("{:.1}, {:.1}, {:.1}", here.x, here.y, here.z), "Твоя позиция в мире.", Op::None),
                    row("Записать в журнал", Kind::Act, "", "Для диагностики.", Op::Log),
                    row("Сохранить позицию", Kind::Act, "", "До закрытия игры.", Op::SavePos),
                    row("Вернуться к позиции", Kind::Act, "", "Переход к сохранённой точке.", Op::ReturnPos),
                ],
            ),
        };
        (title.to_string(), rows)
    }

    fn draw(&mut self, title: &str, rows: &[Row], view: &View) {
        let prefs = self.prefs().clone();
        if self.ui.toast.as_ref().is_some_and(|(_, t)| t.elapsed() >= Duration::from_secs(5)) {
            self.ui.toast = None;
        }
        // The trainer's answer replaces "Создание…", "Смена модели…".
        if !view.result.is_empty() && self.ui.toast.as_ref().is_some_and(|(m, _)| m.ends_with("...")) {
            self.ui.toast = Some((capitalise(view.result), Instant::now()));
        }
        if !self.message.is_empty() {
            let m = std::mem::take(&mut self.message);
            self.ui.toast = Some((m, Instant::now()));
        }
        let len = rows.len();
        let sel = self.ui.sel.min(len.saturating_sub(1));
        let start = sel.saturating_sub(5).min(len.saturating_sub(MAX_ROWS));
        let clean = |s: &str| s.replace(['\t', '\n'], " ");
        let mut out = String::new();
        for (i, r) in rows.iter().enumerate().skip(start).take(MAX_ROWS) {
            let (k, pct) = match r.kind {
                Kind::Sub => ('S', 0.0),
                Kind::Toggle(_) => ('T', 0.0),
                Kind::List => ('L', 0.0),
                Kind::Slider(f) => ('R', f * 100.0),
                Kind::Act => ('A', 0.0),
                Kind::Locked => ('X', 0.0),
                Kind::Info => ('I', 0.0),
            };
            let mut flags = String::new();
            if i == sel {
                flags.push('s');
            }
            if r.new {
                flags.push('n');
            }
            if r.star {
                flags.push('*');
            }
            if r.kind == Kind::Toggle(true) {
                flags.push('1');
            }
            out += &format!("{k}\t{}\t{}\t{flags}\t{pct:.0}\n", clean(&r.label), clean(&r.value));
        }
        let desc = rows.get(sel).map(|r| clean(&r.desc)).unwrap_or_default();
        let toast = self.ui.toast.as_ref().map(|(m, _)| clean(m)).unwrap_or_default();
        let footer = if self.ui.typing.is_some() {
            "Enter Готово   Backspace Удалить   Esc Очистить"
        } else if prefs.classic_keys {
            "F11 Выбор   F7 Назад   F9/F10 Вверх/вниз   F6 Изменить   F8 Закрыть"
        } else if self.ui.page.searchable() {
            "Enter Выбор   Backspace Назад   ← → Изменить   F Поиск   F8 Закрыть"
        } else {
            "Enter Выбор   Backspace Назад   ← → Изменить   F8 Закрыть"
        };
        let search = match &self.ui.typing {
            Some(Typing::Coords) => format!("?{}", if self.ui.typed.is_empty() { "X, Y, Z".into() } else { self.ui.typed.clone() }),
            Some(Typing::Search) => format!("?{}", self.ui.typed),
            None if self.ui.page.searchable() && !self.ui.query.is_empty() => format!("?{}", self.ui.query),
            None => String::new(),
        };
        self.panel_head = format!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
            prefs.theme,
            prefs.classic_row as u8,
            prefs.right as u8,
            SIZES[prefs.size],
            clean(title),
            if len == 0 { String::new() } else { format!("{} / {len}", sel + 1) },
            desc,
            toast,
            footer,
            clean(&search)
        );
        self.panel_rows = out;
    }
}

fn capitalise(s: &str) -> String {
    let mut c = s.chars();
    c.next().map_or(String::new(), |f| f.to_uppercase().collect::<String>() + c.as_str())
}

/// "X, Y, Z" or "X Y Z"; the bool says whether a height was given (without one the ground is found).
fn parse_coords(s: &str) -> Option<(Vec3, bool)> {
    let n: Vec<f32> = s.split(|c: char| c == ',' || c.is_whitespace()).filter(|t| !t.is_empty()).filter_map(|t| t.parse().ok()).collect();
    let (at, exact) = match n.as_slice() {
        [x, y] => (Vec3::new(*x, *y, 0.0), false),
        [x, y, z] => (Vec3::new(*x, *y, *z), true),
        _ => return None,
    };
    at.is_finite().then_some((at, exact))
}

#[cfg(test)]
mod panel_tests {
    use super::*;

    #[test]
    fn coords_parse() {
        assert_eq!(parse_coords("-920.2, -1044.5, 7.6").map(|(v, e)| (v.x, v.y, v.z, e)), Some((-920.2, -1044.5, 7.6, true)));
        assert_eq!(parse_coords("10 20").map(|(v, e)| (v.x, v.y, e)), Some((10.0, 20.0, false)));
        assert!(parse_coords("abc").is_none());
        assert!(parse_coords("1").is_none());
    }
}
