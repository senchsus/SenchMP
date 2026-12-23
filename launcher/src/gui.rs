//! Sench MP 4 · VODKA
use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Layout, Margin, RichText, Sense, Stroke,
    StrokeKind, TextureHandle, Ui,
};
use senchmp_launcher::{config, host, update, servers, saves};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

// The palette: the chosen theme's colours (A139: Settings > Themes; `theme.rs`).
macro_rules! palette {
    ($($name:ident: $field:ident),* $(,)?) => {
        $(
            #[allow(non_snake_case)]
            #[inline]
            fn $name() -> Color32 {
                let [r, g, b] = senchmp_launcher::theme::current().$field;
                Color32::from_rgb(r, g, b)
            }
        )*
    };
}
palette!(
    PAGE: page, CARD: card, FIELD: field, MENU: menu, RAISED: raised, LINE: line, EDGE: edge, INK: ink, SILVER: silver,
    MUTED: muted, FAINT: faint, ACCENT: accent, ACCENT_TEXT: accent_text, FILL: fill, FILL_HOVER: fill_hover,
    SELECTION: selection, HOVER: hover, NEON: neon, WARN: warn, BAD: bad, GOOD: good,
);

const LOGO: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/sench.rgba"));
const CONTROL_W: f32 = 430.0;

fn semibold() -> FontFamily {
    FontFamily::Name("semibold".into())
}
fn bold() -> FontFamily {
    FontFamily::Name("bold".into())
}
fn icons() -> FontFamily {
    FontFamily::Name("icons".into())
}

pub fn run() {
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Лаунчер Sench MP")
        .with_inner_size([1140.0, std::env::var("SENCHMP_LAUNCHER_HEIGHT").ok().and_then(|h| h.parse().ok()).unwrap_or(780.0)])
        .with_min_inner_size([940.0, 640.0]);
    if let Some(icon) = icon() {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions { viewport, ..Default::default() };
    let _ = eframe::run_native(
        "Лаунчер Sench MP",
        options,
        Box::new(|cc| {
            let has_icons = setup(&cc.egui_ctx);
            Ok(Box::new(App::new(&cc.egui_ctx, has_icons)))
        }),
    );
}

fn icon() -> Option<egui::IconData> {
    Some(egui::IconData { width:128, height:128, rgba:LOGO.to_vec() })
}

/// Windows' own fonts when present (Segoe UI, its semibold and bold, Cascadia Mono or Consolas, Segoe Fluent
/// Icons or MDL2), egui's built-in ones otherwise. Returns whether an icon font loaded.
fn setup(ctx: &egui::Context) -> bool {
    let mut fonts = FontDefinitions::default();
    let dir = std::env::var_os("WINDIR").map(|w| PathBuf::from(w).join("Fonts")).unwrap_or_default();
    let mut load = |key: &str, files: &[&str]| -> bool {
        for f in files {
            if let Ok(bytes) = std::fs::read(dir.join(f)) {
                fonts.font_data.insert(key.into(), Arc::new(FontData::from_owned(bytes)));
                return true;
            }
        }
        false
    };
    let ui_font = load("ui", &["segoeui.ttf"]);
    let semi = load("ui-semibold", &["seguisb.ttf", "segoeuib.ttf"]);
    let heavy = load("ui-bold", &["segoeuib.ttf", "seguisb.ttf"]);
    let mono = load("mono", &["CascadiaMono.ttf", "consola.ttf"]);
    let glyphs = load("glyphs", &["SegoeIcons.ttf", "segmdl2.ttf"]);
    // Symbols (✓ ✕ ▶ …): Segoe UI Symbol on Windows; DejaVu Sans on Linux preview builds.
    let mut symbols = load("symbols", &["seguisym.ttf"]);
    if !symbols {
        for f in ["/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf", "/usr/share/fonts/dejavu/DejaVuSans.ttf"] {
            if let Ok(bytes) = std::fs::read(f) {
                fonts.font_data.insert("symbols".into(), Arc::new(FontData::from_owned(bytes)));
                symbols = true;
                break;
            }
        }
    }
    let defaults_p = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let defaults_m = fonts.families.get(&FontFamily::Monospace).cloned().unwrap_or_default();
    let with = |first: Option<&str>, rest: &[String]| -> Vec<String> {
        let mut v: Vec<String> = first.map(String::from).into_iter().chain(rest.iter().cloned()).collect();
        if symbols && !v.iter().any(|f| f == "symbols") {
            v.push("symbols".into());
        }
        v
    };
    fonts.families.insert(FontFamily::Proportional, with(ui_font.then_some("ui"), &defaults_p));
    fonts.families.insert(FontFamily::Monospace, with(mono.then_some("mono"), &defaults_m));
    let semi_list = with(semi.then_some("ui-semibold"), &fonts.families[&FontFamily::Proportional].clone());
    fonts.families.insert(semibold(), semi_list);
    let bold_list = with(heavy.then_some("ui-bold"), &fonts.families[&FontFamily::Proportional].clone());
    fonts.families.insert(bold(), bold_list);
    let icon_list = with(glyphs.then_some("glyphs"), &fonts.families[&FontFamily::Proportional].clone());
    fonts.families.insert(icons(), icon_list);
    ctx.set_fonts(fonts);

    apply_style(ctx);
    glyphs
}

/// The widget colours of the chosen theme (again after every theme change).
fn apply_style(ctx: &egui::Context) {
    let light = senchmp_launcher::theme::current().light;
    ctx.set_theme(if light { egui::Theme::Light } else { egui::Theme::Dark });
    ctx.all_styles_mut(|s| {
        use egui::TextStyle::*;
        s.text_styles.insert(Heading, FontId::new(30.0, semibold()));
        s.text_styles.insert(Body, FontId::new(15.0, FontFamily::Proportional));
        s.text_styles.insert(Button, FontId::new(15.0, FontFamily::Proportional));
        s.text_styles.insert(Small, FontId::new(12.5, FontFamily::Proportional));
        s.text_styles.insert(Monospace, FontId::new(13.5, FontFamily::Monospace));
        s.spacing.item_spacing = egui::vec2(8.0, 8.0);
        s.spacing.button_padding = egui::vec2(14.0, 7.0);
        s.spacing.interact_size.y = 34.0;
        s.spacing.combo_height = 320.0;
        let v = &mut s.visuals;
        v.dark_mode = !light;
        v.panel_fill = PAGE();
        v.window_fill = MENU();
        v.window_stroke = Stroke::new(1.0, EDGE());
        v.extreme_bg_color = FIELD();
        v.text_edit_bg_color = Some(FIELD());
        v.faint_bg_color = CARD();
        v.hyperlink_color = ACCENT_TEXT();
        v.warn_fg_color = WARN();
        v.error_fg_color = BAD();
        v.selection.bg_fill = ACCENT();
        v.selection.stroke = Stroke::new(1.0, INK());
        v.window_corner_radius = CornerRadius::same(6);
        v.menu_corner_radius = CornerRadius::same(4);
        v.slider_trailing_fill = true;
        let w = &mut v.widgets;
        w.noninteractive.bg_fill = CARD();
        w.noninteractive.weak_bg_fill = CARD();
        w.noninteractive.bg_stroke = Stroke::new(1.0, LINE());
        w.noninteractive.fg_stroke = Stroke::new(1.0, SILVER());
        for (st, bg, stroke) in [
            (&mut w.inactive, RAISED(), EDGE()),
            (&mut w.hovered, HOVER(), ACCENT()),
            (&mut w.active, SELECTION(), NEON()),
            (&mut w.open, SELECTION(), ACCENT()),
        ] {
            st.weak_bg_fill = bg;
            // Checkbox boxes and slider rails: a step above the card so they show.
            st.bg_fill = LINE();
            st.bg_stroke = Stroke::new(1.0, stroke);
            st.fg_stroke = Stroke::new(1.5, INK());
            st.corner_radius = CornerRadius::same(4);
            st.expansion = 0.0;
        }
    });
}


#[derive(Clone,PartialEq,serde::Serialize,serde::Deserialize)]
struct Profile {name:String, tag_rgb:[u8;3],trio:bool}
impl Profile {
 fn load()->Self {
    let path=config::dir().join("profile.toml");
    if let Some(p)=std::fs::read_to_string(path).ok().and_then(|v|toml::from_str::<Self>(&v).ok()){return p}
    let old=config::Settings::load();
    Self{name:old.name,tag_rgb:old.tag_rgb,trio:false}
 }
 fn save(&self)->std::io::Result<()>{
    std::fs::create_dir_all(config::dir())?;
    std::fs::write(config::dir().join("profile.toml"),toml::to_string(self).map_err(std::io::Error::other)?)
 }
}
fn valid_root(p:&Path)->bool {["vodka.exe","vodka-launcher.exe"].iter().all(|f|p.join(f).is_file())}
fn preferred(addrs:&[(std::net::Ipv4Addr,String,Option<&'static str>)])->String{
 addrs.iter().find(|(ip,_,_)|ip.octets()[0]==26).or_else(||addrs.iter().find(|(ip,_,_)|ip.is_private()||ip.octets()[0]==25))
 .map(|(ip,_,_)|format!("{ip}:7777")).unwrap_or_default()
}

#[derive(Default)]
struct Duo {
    hosting:bool,
    address:String,
    password:String,
    folder:Option<PathBuf>,
    notice:Option<(Color32,String)>,
    ping:Option<std::thread::JoinHandle<String>>,
    result:String,
}

const LOCAL_TEST: &str = "127.0.0.1:17777";

struct TestPeer(std::process::Child);
impl Drop for TestPeer {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
impl TestPeer {
    fn start(exe:&Path, password:&str, log:&Path) -> std::io::Result<Self> {
        use std::{io::Write,process::{Command,Stdio}};
        let out=std::fs::File::create(log)?;
        let mut cmd=Command::new(exe);
        cmd.arg("--local-peer").stdin(Stdio::piped()).stderr(out.try_clone()?).stdout(out);
        #[cfg(windows)] {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
        let mut peer=Self(cmd.spawn()?);
        let mut input=peer.0.stdin.take().ok_or_else(||std::io::Error::other("stdin"))?;
        writeln!(input,"{password}")?;
        Ok(peer)
    }
}

fn event_log(raw:&str)->String {
    let mut events=Vec::new();
    for line in raw.lines().rev() {
        if line.contains(" loaded from ") {break;}
        let Some((stamp,msg))=line.split_once("] ") else {continue};
        let Some(t)=stamp.strip_prefix('[').and_then(|s|s.trim().parse::<f64>().ok()) else {continue};
        if !(0.0..1e9).contains(&t){continue}
        let labels=[
            ("SenchMP: solo,","mod disabled"),("SenchMP: configure server","invalid co-op config"),
            ("off: cannot resolve","address resolution failed"),("off: supported title","game module missing"),
            ("dedicated disabled:","game callback failed"),("dedicated: validated","game callback ready"),
            ("game-thread hook: not installed","game thread hook failed"),("SenchMP: solo until","waiting for free roam"),
            ("net: connecting to ","connect"),("net: timeout, reconnecting","timeout / retry"),
            ("net: send failed","UDP send failed"),("net: recv error","UDP receive error"),
            ("net: can't open a UDP socket","UDP bind failed"),("net: left","client shutdown"),
            ("joined as #","joined"),("refused by the server:","join refused"),
            ("server closed the session","server closed or silent"),("anchor ready","peer moving"),
            ("join  #","player joined"),("leave #","player left"),("refused ","refused"),
            ("refused:","refused"),("ambient: host is #","ambient host changed"),
            ("can't listen on udp","server bind failed"),("Cannot read ","world read failed")];
        let label=labels.iter().find(|(prefix,_)|msg.starts_with(*prefix)).map(|(_,label)|*label);
        if let Some(label)=label {
            events.push(format!("{t:.2}s {label}"));
        } else if msg.starts_with("status: ") {
            let count=|marker:&str|msg.split_once(marker)?.0.split_whitespace().last()?.parse::<u64>().ok();
            if let (Some(bad),Some(lost))=(count(" bad datagrams"),count(" unrelayed events")){
                if bad>0 || lost>0 {events.push(format!("{t:.2}s bad={bad} unrelayed={lost}"));}
            }
        }
        if events.len()>=12 {break;}
    }
    events.reverse();
    events.join("\n")
}

#[test]
fn events_redact_and_stop_at_session_boundary(){
    let raw="[0] net: send failed: x\n[0] loaded from Secret\n[1] net: connecting to 10.1.1.1 as Bob\n[2] net: timeout, reconnecting 1/3\n[3] refused by the server: secret\n[4] chat  #2: password";
    assert_eq!(event_log(raw),"1.00s connect\n2.00s timeout / retry\n3.00s join refused");
}

struct App {
    local_test:bool,
    peer:Option<TestPeer>,
    peer_log:Option<PathBuf>,
    last_server_log:Option<PathBuf>,
    guest_source:Option<PathBuf>,
    source_addr:String,
    guest_seen:bool,
    absent:u8,
    pending_restore:bool,
    prepared: Option<bool>,
    data_root:Option<PathBuf>,
    lan: servers::ServerList,
    check: Option<std::thread::JoinHandle<Result<Option<update::Setup>,String>>>,
    download: Option<std::thread::JoinHandle<Result<PathBuf,String>>>,
    offer: Option<update::Setup>,
    report: Option<String>,
    trace: String,
    attach_trace: bool,
    discord_trace: bool,
    report_note: String,
    report_nick: String,
    upload: Option<std::sync::mpsc::Receiver<Result<String,String>>>,
    prompt: bool,
    status: String,
    duo: Duo,
    s: Profile,
    saved: Profile,
    trio: bool,
    tab: usize,
    logo: TextureHandle,
    release: PathBuf,
    dll: Option<PathBuf>,
    server_exe: Option<PathBuf>,
    server: Option<host::Server>,
    guest:String,
    server_bind: String,
    addresses: Vec<(std::net::Ipv4Addr,String,Option<&'static str>)>,
    last: Instant,
}
fn guest_path(addr:&str)->Option<PathBuf>{
    let ep=host::duo_endpoint(addr).ok()?;
    Some(config::dir().join(format!("guest-{}-{}.txt",ep.ip(),ep.port())))
}
fn folder_file()->PathBuf { config::path().with_file_name("vodka-folder.txt") }
fn locate(release:&Path, previous:Option<&Path>)->Option<PathBuf>{
    let saved=std::fs::read_to_string(folder_file()).ok().map(|s|PathBuf::from(s.trim()));
    [saved,previous.map(Path::to_owned),release.parent().map(|p|p.join("VODKA")),Some(release.to_owned())]
        .into_iter().flatten().find(|p|valid_root(p))
}
impl App {
    fn new(ctx:&egui::Context,_icons:bool)->Self{
        let s=Profile::load();
        senchmp_launcher::theme::set("original");
        apply_style(ctx);
        let release=senchmp_launcher::exe_dir();
        let folder=locate(&release,None);
        let logo=ctx.load_texture("sench",egui::ColorImage::from_rgba_unmultiplied([128,128],LOGO),egui::TextureOptions::LINEAR);
        let mut duo=Duo{folder,..Default::default()};
        if let Some(dir)=&duo.folder {
            if let Ok(raw)=std::fs::read_to_string(dir.join("mods/sench-trio.toml")) {
                if let Ok(v)=toml::from_str::<toml::Value>(&raw){
                    duo.address=v.get("server").and_then(|v|v.as_str()).unwrap_or_default().to_owned();
                }
            }
        }
        let data_root=duo.folder.as_ref().and_then(|root|std::fs::read_to_string(root.join("SenchMP-save-root.txt")).ok()).map(PathBuf::from);
        Self{source_addr:String::new(),guest_source:None,guest_seen:false,absent:0,pending_restore:true,prepared:None,data_root,lan:Default::default(),check:Some(std::thread::spawn(update::check_setup)),
            download:None,offer:None,report:None,trace:String::new(),attach_trace:true,discord_trace:false,upload:None,report_note:String::new(),report_nick:String::new(),prompt:false,status:"Проверяем GitHub…".into(),duo,saved:s.clone(),trio:s.trio,s,logo,tab:0,
            dll:Some(release.join("mods/senchmp.dll")).filter(|p|p.is_file()),
            server_exe:Some(release.join("server/senchmp-server.exe")).filter(|p|p.is_file()),
            local_test:false,peer:None,peer_log:None,last_server_log:None,server:None,server_bind:String::new(),guest:String::new(),
            addresses:host::addresses(),release,last:Instant::now()}
    }
    fn lan_servers(&mut self, ui: &mut Ui) {
        let lan = &mut self.lan;
        lan.poll();
        if lan.updated.is_none_or(|t| t.elapsed() >= Duration::from_secs(10)) {
            lan.refresh(vec![], Some(7777));
        }
        ui.ctx().request_repaint_after(Duration::from_millis(if lan.busy() { 150 } else { 1000 }));
        card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(strong("Серверы в локальной сети", 18., INK()));
                if lan.busy() { ui.spinner(); }
                else if button(ui,"Обновить список").clicked() { lan.refresh(vec![],Some(7777)); }
            });
            let mut found = false;
            egui::ScrollArea::vertical().id_salt("lan").max_height(172.).show(ui, |ui| {
                for entry in &lan.entries {
                    let Some(info) = &entry.info else {continue};
                    let addr = entry.addr.to_string();
                    if host::duo_endpoint(&addr).is_err() {continue}
                    found = true;
                    let full = info.players >= info.max_players;
                    ui.separator();
                    ui.push_id(entry.addr, |ui| ui.horizontal_wrapped(|ui| {
                        ui.label(strong(info.name.chars().take(26).collect::<String>(),15.,INK()));
                        ui.label(text(format!("{}  ·  {}/{}  ·  {} мс{}",addr,info.players,info.max_players,
                            entry.ping_ms.unwrap_or_default(),if info.password {"  ·  Пароль"} else {""}),14.,SILVER()));
                        if full { ui.label(text("Мест нет",14.,WARN())); }
                        else if self.duo.address == addr { ui.label(text("Выбран",14.,GOOD())); }
                        else if button(ui,"Выбрать").clicked() {
                            self.duo.address = addr;
                            self.duo.password.clear();
                            self.duo.ping = None;
                            self.duo.result.clear();
                            self.duo.notice = None;
                        }
                    }));
                }
            });
            if !found {
                ui.label(text(if lan.busy() {"Ищем серверы…"} else {"Нет ответов на порту 7777. Можно ввести адрес вручную."},14.,SILVER()));
            }
        });
    }

    fn poll_updates(&mut self, ui:&mut Ui) {
        if self.check.is_some() || self.download.is_some() {
            ui.ctx().request_repaint_after(Duration::from_millis(200));
        }
        if self.check.as_ref().is_some_and(|job| job.is_finished()) {
            match self.check.take().unwrap().join() {
                Ok(Ok(new)) => {
                    self.offer = new;
                    self.prompt = self.offer.is_some();
                    self.status = if self.prompt {"Есть обновление"} else {"Установлена последняя версия"}.into();
                }
                Ok(Err(e)) => self.status=e,
                Err(_) => self.status="Ошибка проверки GitHub".into(),
            }
        }
        if self.download.as_ref().is_some_and(|job| job.is_finished()) {
            let result = self.download.take().unwrap().join().unwrap_or_else(|_| Err("Ошибка загрузки".into()))
                .and_then(|path| {
                    if self.server.is_some() || senchmp_launcher::game_running() {
                        return Err("Закрой игру и останови сервер перед обновлением.".into());
                    }
                    let mut cmd = std::process::Command::new(path);
                    if let Some(dir) = &self.duo.folder { cmd.arg(format!("/GAME={}",dir.display())); }
                    cmd.spawn().map_err(|e| format!("Не удалось открыть установщик. {e}"))
                });
            match result {
                Ok(_) => ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close),
                Err(e) => { self.status=e; self.prompt=true; }
            }
        }
    }

    fn updates(&mut self, ui:&mut Ui) {
        card(ui,|ui| {
            if let Some(setup) = self.offer.clone() {
                ui.label(strong(format!("Доступна версия {}",setup.version),18.,ACCENT_TEXT()));
                ui.label(text(&self.status,14.,SILVER()));
                if self.download.is_none() {
                    ui.horizontal_wrapped(|ui| {
                        if button(ui,"Обновиться").clicked() {
                            if self.server.is_some() || senchmp_launcher::game_running() {
                                self.status="Закрой игру и останови сервер перед обновлением.".into();
                            } else {
                                self.status="Загрузка и проверка установщика…".into();
                                self.download=Some(std::thread::spawn(move || setup.fetch()));
                            }
                        }
                        if self.prompt && button(ui,"Позже").clicked() { self.prompt=false; }
                    });
                } else { ui.spinner(); }
            } else {
                ui.label(text(&self.status,15.,SILVER()));
            }
            if self.tab==6 && self.check.is_none() && self.download.is_none() && button(ui,"Проверить обновления").clicked() {
                self.offer=None;
                self.prompt=false;
                self.status="Проверяем GitHub…".into();
                self.check=Some(std::thread::spawn(update::check_setup));
            }
        });
    }
    fn pick_vodka(&mut self){
        if self.prepared.is_some(){self.duo.notice=Some((WARN(),"Сначала заверши сеанс.".into()));return;}
        if let Some(dir)=pick_folder("Папка с vodka.exe"){
            if !valid_root(&dir){
                self.duo.notice=Some((BAD(),"Нужны vodka.exe и vodka-launcher.exe. Выбери папку VODKA.".into()));return;
            }
            self.prepared=None;
            self.data_root=std::fs::read_to_string(dir.join("SenchMP-save-root.txt")).ok().map(PathBuf::from);
            self.duo.folder=Some(dir.clone());self.duo.password.clear();self.duo.result.clear();self.duo.ping=None;
            let file=folder_file();
            if let Some(parent)=file.parent(){let _=std::fs::create_dir_all(parent);}
            self.duo.notice=std::fs::write(file,dir.to_string_lossy().as_bytes()).err().map(|e|(WARN(),format!("Не удалось запомнить путь. {e}")));
        }
    }
    fn save_panel(&mut self,ui:&mut Ui) {
        let Some(root)=self.duo.folder.clone() else {return;};
        let data=self.data_root.clone().unwrap_or_else(||root.clone());
        section(ui,"Сохранения","Ведущий играет в личном профиле. У гостя отдельная копия. Переключай только при закрытой игре.");
        ui.label(text(data.display().to_string(),14.,SILVER()));
        let mode=saves::profile(&data).ok();
        let guest=matches!(mode,Some(saves::Profile::Coop | saves::Profile::Interrupted));
        if guest {
            ui.label(strong("Личный сейв отложен. Перед соло верни его.",16.,WARN()));
        }
        if self.server.is_some(){return;}
        if !guest && button(ui,"Выбрать папку с data").clicked() {
            if let Some(dir)=pick_folder("Папка с data/7952987A/saves") {
                let result=saves::checked_profile(&dir).and_then(|_|std::fs::write(root.join("SenchMP-save-root.txt"),dir.to_string_lossy().as_bytes()));
                match result {
                    Ok(())=>{self.data_root=Some(dir);self.prepared=None;self.duo.notice=None;}
                    Err(e)=>self.duo.notice=Some((BAD(),e.to_string())),
                }
            }
        }
        if guest && button(ui,"Вернуть личный сейв").clicked() {
            self.prepared=None;
            let result=saves::restore_personal(&root,&data);
            self.duo.notice=Some(match result {Ok(())=>(GOOD(),"Личный сейв возвращён. Для соло отключи моды.".into()),Err(e)=>(BAD(),e.to_string())});
            return;
        }
        if mode==Some(saves::Profile::Coop) {
            ui.label(text("Импорт заменит гостевую копию. Предыдущая останется в резервной папке.",14.,SILVER()));
            if button(ui,"Импортировать сейв ведущего").clicked() {
                if let Some(dir)=pick_folder("Копия папки 0009000000000001 ведущего") {
                    let result=if senchmp_launcher::game_running(){Err(std::io::Error::other("Закрой игру."))}
                        else {saves::import_guest(&data,&dir)};
                    self.duo.notice=Some(match result {Ok(())=>(GOOD(),"Сейв импортирован в гостевой профиль.".into()),Err(e)=>(BAD(),e.to_string())});
                }
            }
        }
    }

    fn launch(&mut self){
        let result=(||->Result<(),String>{
            let root=self.duo.folder.as_ref().ok_or("Сначала выбери папку VODKA.")?;
            for file in ["vodka.exe","vodka-launcher.exe","mods/senchmp.dll","mods/sench-trio.toml"]{
                if file.ends_with(".toml") && !root.join(file).is_file() {
                    return Err("Сначала запусти свой сервер или выбери «Подключиться» → «Настроить клиент».".into());
                }
                if !root.join(file).is_file(){return Err(format!("Нет {file}. Проверь раздел VODKA."));}
            }
            if senchmp_launcher::game_running(){return Err("Игра уже запущена.".into());}
            let hosting=self.prepared.ok_or("Сначала запусти сервер или настрой клиент в этом сеансе.")?;
            let data=self.data_root.as_deref().unwrap_or(root);
            let mode=saves::checked_profile(data).map_err(|e|e.to_string())?;
            if hosting!=self.server.is_some() || mode==saves::Profile::Interrupted || (mode==saves::Profile::Coop)==hosting {
                return Err("Профиль изменился. Настрой подключение заново.".into());
            }
            std::process::Command::new(root.join("vodka-launcher.exe")).current_dir(root).spawn().map_err(|e|e.to_string())?;
            Ok(())
        })();
        self.duo.notice=Some(match result{Ok(())=>(GOOD(),"В VODKA проверь нативные моды и нажми «Играть».".into()),Err(e)=>(BAD(),e)});
    }

 fn navigate(&mut self,tab:usize){
    if self.tab==tab{return}
    self.duo.notice=None;
    if matches!(tab,1|2) && self.duo.hosting!=(tab==1) {
        if self.server.is_some(){return}
        self.local_test=false; self.duo.hosting=tab==1;
        self.duo.password.clear();
        self.duo.result.clear();
        self.duo.ping=None;
        if tab==1{
            self.guest=self.duo.address.clone();
            self.addresses=host::addresses();
            self.duo.address=preferred(&self.addresses);
        }else{self.duo.address=self.guest.clone();}
    }
    if tab==2 {self.lan.updated=None;}
    self.tab=tab;
 }
 fn home(&mut self,ui:&mut Ui){
    ui.label(strong("SENCH   /   КООПЕРАТИВ",13.,ACCENT_TEXT()));
    title(ui,"Своя компания");
    let running=self.server.is_some();
    let [r,g,b]=self.s.tag_rgb;
    let neon=Color32::from_rgb(r,g,b);
    let (rect,_)=ui.allocate_exact_size(egui::vec2(ui.available_width(),158.),Sense::hover());
    let pen=ui.painter_at(rect);
    pen.rect_filled(rect,CornerRadius::same(18),Color32::from_rgb(28,17,55));
    for n in 0..18 {
        let c=rect.right_center()+egui::vec2(-128.,44.);
        pen.circle_stroke(c,30.+n as f32*11.,Stroke::new(1.6,neon.gamma_multiply(0.65-n as f32*0.03)));
    }
    pen.text(rect.min+egui::vec2(26.,22.),Align2::LEFT_TOP,"ПРОФИЛЬ ИГРОКА",FontId::proportional(13.),SILVER());
    pen.text(rect.min+egui::vec2(24.,46.),Align2::LEFT_TOP,if self.s.name.is_empty(){"Выбери ник"}else{self.s.name.as_str()},FontId::new(32.,bold()),neon);
    pen.text(rect.min+egui::vec2(26.,112.),Align2::LEFT_TOP,if running{"Сервер запущен  ·  оставь лаунчер открытым"}else{"Дуо и трио   /   Локальная сеть или VPN"},FontId::proportional(15.),INK());
    ui.add_space(18.);
    ui.columns(2,|cols|{
        for (i,(label,hint)) in [("Создать сервер","Выбери режим и пригласи друзей."),("Подключиться","Выбери сервер или введи адрес.")].iter().enumerate(){
            card(&mut cols[i],|ui|{
                ui.label(text(*hint,14.,SILVER()));ui.add_space(12.);
                let label=if running && i==0{"Мой сервер"}else{*label};
                if sized_button_h(ui,label,ui.available_width(),50.,!running||i==0,i==0).clicked(){self.navigate(i+1);}
            });
        }
    });
    section(ui,"Установка","Проверка файлов на этом ПК");
    self.files(ui);
 }
 fn files(&mut self,ui:&mut Ui){
    card(ui,|ui|{
        if let Some(dir)=&self.duo.folder{
            ui.label(text(dir.display().to_string(),15.,INK()));
            for (file,label) in [("vodka.exe","Игра"),("vodka-launcher.exe","Лаунчер VODKA"),("mods/senchmp.dll","Мод Sench MP"),("mods/sench-trio.toml","Настройки сети")]{
                let ok=dir.join(file).is_file();
                status_line(ui,if ok{GOOD()}else{WARN()},&format!("{label}   ·   {file}   ·   {}",if ok{"найден"}else{"нет файла"}));
            }
        }else{ui.label(text("Укажи папку с vodka.exe и vodka-launcher.exe",15.,WARN()));}
        ui.add_space(8.);
        ui.horizontal_wrapped(|ui|{
            if self.server.is_none() && button(ui,"Выбрать папку").clicked(){self.pick_vodka();}
            if button(ui,"Открыть VODKA").clicked(){self.launch();}
        });
    });
 }
 fn profile(&mut self,ui:&mut Ui){
    title(ui,"Профиль");
    section(ui,"Внешний вид ника","После изменений заново настрой клиент на странице подключения или создания сервера.");
    card(ui,|ui|{
                row(ui,"Твой ник","У каждого свой. Используй постоянный ник для журнала.",|ui|{
                    field(ui,&mut self.s.name,ui.available_width(),"Player",false);
                });
                row(ui,"Цвет ника","Выбери оттенок или нажми на квадрат для своего цвета.",|ui|{
                    ui.horizontal_wrapped(|ui|{
                        ui.color_edit_button_srgb(&mut self.s.tag_rgb);
                        for rgb in [[42,244,255],[255,76,185],[172,115,255],[123,255,90],[255,188,57],[255,85,77]] {
                            let [r,g,b]=rgb;
                            if ui.add(egui::Button::new("   ").fill(Color32::from_rgb(r,g,b)).corner_radius(8.)).clicked(){
                                self.s.tag_rgb=rgb;
                            }
                        }
                    });
                });
                let [r,g,b]=self.s.tag_rgb;
                let neon=Color32::from_rgb(r,g,b);
                ui.horizontal(|ui|{
                    ui.label(text("В игре",14.,SILVER()));
                    egui::Frame::NONE.fill(Color32::from_rgb(10,12,25)).stroke(Stroke::new(1.5,neon))
                        .corner_radius(11.).inner_margin(Margin::symmetric(14,5)).show(ui,|ui|{
                            ui.label(strong(if self.s.name.trim().is_empty() {"Sench"} else {self.s.name.trim()},18.,neon));
                        });
                });
    });
 }

 fn network(&mut self,ui:&mut Ui){
    let running=self.server.is_some();
    let hosting=self.duo.hosting;
    title(ui,if hosting{"Мой сервер"}else{"Подключение"});
    ui.label(text("Войдите в общую сеть LAN или Radmin VPN. Используйте разные ники.",15.,SILVER()));
    if !hosting {self.lan_servers(ui);}
    if !hosting && !running {
        card(ui,|ui|{
            ui.label(strong("Гостевая игра",16.,INK()));
            let saved=guest_path(&self.duo.address);
            if self.source_addr!=self.duo.address {
                self.source_addr=self.duo.address.clone();
                self.guest_source=saved.as_ref().and_then(|p|std::fs::read_to_string(p).ok()).map(PathBuf::from);
            }
            if button(ui,"Выбрать локальную копию ведущего").clicked() {
                if let Some(path)=pick_folder("Копия папки 0009000000000001 на этом ПК") {
                    if let Some(file)=&saved {
                        if let Err(e)=std::fs::create_dir_all(config::dir()).and_then(|_|std::fs::write(file,path.to_string_lossy().as_bytes())){
                            self.duo.notice=Some((WARN(),e.to_string()));
                        }
                        self.guest_source=Some(path);
                    } else {self.duo.notice=Some((WARN(),"Сначала введи адрес ведущего.".into()));}
                }
            }
            if let Some(path)=&self.guest_source {
                ui.label(text(path.display().to_string(),14.,SILVER()));
                if button(ui,"Использовать прежний гостевой профиль").clicked(){self.guest_source=None;if let Some(file)=saved{let _=std::fs::remove_file(file);}}
            }
            ui.label(text("Копия загружается при настройке клиента. Для возврата личного сейва оставь SenchMP открытым до закрытия игры.",14.,SILVER()));
        });
    }
    section(ui,"Участник","Ник и цвет можно изменить в профиле.");
    card(ui,|ui|{
        ui.add_enabled_ui(!running,|ui|{
            row(ui,"Ник","До 24 байт",|ui|{field(ui,&mut self.s.name,ui.available_width(),"Введи ник",false);});
            if hosting{ui.horizontal_wrapped(|ui|{
                if segment(ui,!self.trio && !self.local_test,"Дуо · 2 места").clicked(){self.trio=false;self.local_test=false;}
                if segment(ui,self.trio,"Трио · 3 места").clicked(){self.trio=true;self.local_test=false;}
                if segment(ui,self.local_test,"Тест на одном ПК").clicked(){self.trio=false;self.local_test=true;self.duo.result.clear();}
            });}
        });
    });
    section(ui,"Сеть",if self.local_test{"Локальный Duo · 127.0.0.1:17777. Отдельный мир сервера, личный сейв ведущего. Введи пароль и запусти сервер. После загрузки мира встань на открытом месте и включи бота."}else if hosting{"Выбери свой адрес в общей сети."}else{"Укажи адрес друга, который запустил сервер."});
    card(ui,|ui|{
        ui.add_enabled_ui(!running,|ui|{
                if !self.local_test {
                if self.duo.hosting {
                    ui.horizontal_wrapped(|ui|{
                        if button(ui,"Обновить адреса").clicked(){self.addresses=host::addresses();}
                        for (ip,_,vpn) in &self.addresses {
                            if button(ui,&format!("{} · {ip}",vpn.unwrap_or("LAN"))).clicked(){
                                self.duo.address=format!("{ip}:7777");
                                self.duo.result.clear();self.duo.ping=None;
                            }
                        }
                    });
                }
                row(ui,"Адрес ведущего","IPv4 из Radmin VPN. По умолчанию порт 7777.",|ui|{
                    if field(ui,&mut self.duo.address,ui.available_width(),"26.1.2.3:7777",false).changed(){self.duo.result.clear();self.duo.ping=None;}
                });
                }
                row(ui,"Пароль сервера","Придумайте отдельный пароль для игры. Он останется в файлах настройки.",|ui|{
                    field(ui,&mut self.duo.password,ui.available_width(),"Общий пароль",true);
                });

        });
        if running{
            ui.label(strong(format!("Сервер запущен  ·  {}",if self.local_test {LOCAL_TEST}else{self.duo.address.as_str()}),17.,GOOD()));
            if self.local_test {
                if self.peer.is_none() {
                    if button(ui,"Подключить второго игрока · бот").clicked(){
                        let log=self.release.join("server/test-peer.log");
                        match TestPeer::start(&self.release.join("server/senchmp-server.exe"),&self.duo.password,&log) {
                            Ok(peer)=>{self.peer=Some(peer);self.peer_log=Some(log);self.duo.result.clear();}
                            Err(e)=>self.duo.result=format!("Не удалось запустить бота: {e}"),
                        }
                    }
                } else {
                    if let Some(log)=&self.peer_log {
                        let tail=diagnostic_tail(log);
                        ui.label(if tail.contains("anchor ready") {"Бот движется по кругу возле точки появления · до 60 мин"} else if tail.contains("joined as #") {"Бот в сессии, ждёт координаты игрока"}else{"Бот подключается…"});
                    }
                    if button(ui,"Отключить бота").clicked(){self.peer=None;}
                }
            } else if button(ui,"Скопировать адрес").clicked(){ui.ctx().copy_text(self.duo.address.clone());}
        }
        ui.horizontal_wrapped(|ui|{
            if running{
                if button(ui,"Остановить сервер").clicked(){
                    self.peer=None; self.duo.password.clear(); if let Some(mut s)=self.server.take(){s.stop();}
                    self.prepared=None;
                    self.duo.result.clear();self.duo.notice=Some((SILVER(),"Сервер остановлен.".into()));
                }
            }else if sized_button_h(ui,if hosting{"Запустить сервер"}else{"Настроить клиент"},225.,50.,true,true).clicked(){
                self.duo.notice=Some(match self.duo_install(){Ok(n)=>(GOOD(),n),Err(e)=>(BAD(),e)});
            }
                if self.duo.ping.is_none() && button(ui,"Проверить связь").clicked() {
                    match self.endpoint() {
                        Err(e)=>self.duo.result=e,
                        Ok(addr)=>{
                            self.duo.result="Проверяю UDP…".into();
                            self.duo.ping=Some(std::thread::spawn(move||{
                                use senchmp_launcher::servers::{query_round,Source};
                                let target=[(addr.ip().to_string(),addr.port(),Source::Recent)];
                                for _ in 0..2 {
                                    for r in query_round(&target,None,Duration::from_millis(650)) {
                                        if let Some(i)=r.info {
                                            return format!("{addr} отвечает · {} мс · игроков {}/{}. Пароль проверяется в игре.",r.ping_ms.unwrap_or_default(),i.players,i.max_players);
                                        }
                                    }
                                }
                                format!("{addr} не ответил. Проверьте сеть Radmin, адрес и запущен ли сервер.")
                            }));
                        }
                    }
                }
            });
            if self.duo.ping.as_ref().is_some_and(|h|h.is_finished()){
                self.duo.result=self.duo.ping.take().unwrap().join().unwrap_or_else(|_|"Ошибка проверки".into());
            }
            if self.duo.ping.is_some(){ui.ctx().request_repaint_after(Duration::from_millis(100));}

        ui.label(text(&self.duo.result,14.,SILVER()));
    });
    ui.label(text(if hosting {"Сервер использует твой личный сейв. Сначала создаётся резервная копия."} else {"Настройка переключает игру на гостевую копию. Импорт и возврат личного сейва в разделе VODKA."},14.,WARN()));
    section(ui,"Запуск игры","После настройки открой VODKA и включи нативные моды. В свободном мире подключение автоматическое. Ведущий оставляет Sench MP открытым.");
    if button(ui,"Открыть VODKA").clicked(){self.launch();}
 }
    fn endpoint(&self)->Result<std::net::SocketAddrV4,String>{
        if self.local_test && self.duo.hosting {return Ok(std::net::SocketAddrV4::new(std::net::Ipv4Addr::LOCALHOST,17777));}
        host::duo_endpoint(&self.duo.address)
    }
    fn duo_install(&mut self)->Result<String,String>{
        let addr=self.endpoint()?;
        let mut config=host::duo_client(addr,&self.s.name,&self.duo.password)?;
        let [r,g,b]=self.s.tag_rgb;
        config.push_str(&format!("tag_color = \"{r:02X}{g:02X}{b:02X}\"\n"));
        let root=self.duo.folder.as_deref().ok_or("Сначала выбери папку VODKA.")?;
        if !valid_root(root){return Err("Проверь папку VODKA.".into());}
        let dll=self.dll.as_deref().ok_or("Нет senchmp.dll. Распакуй весь архив.")?;
        if self.duo.hosting {
            if self.server_exe.is_none(){return Err("Нет server/senchmp-server.exe.".into());}
            if !self.local_test && !host::addresses().iter().any(|(ip,_,_)|ip==addr.ip()){
                return Err("Выбери свой адрес Radmin из списка.".into());
            }
        }
        self.prepared=None;
        if senchmp_launcher::game_running(){return Err("Закрой игру перед настройкой.".into());}
        let data=self.data_root.as_deref().unwrap_or(root);
        if !self.duo.hosting && self.source_addr!=self.duo.address {return Err("Проверь выбранный адрес и копию сейва.".into());}
        let incoming=if !self.duo.hosting { self.guest_source.as_deref() } else {None};
        std::fs::create_dir_all(config::dir()).and_then(|_|std::fs::write(folder_file(),root.to_string_lossy().as_bytes())).map_err(|e|e.to_string())?;
        saves::prepare_session(data,self.duo.hosting).map_err(|e|format!("Сохранения: {e} Открой раздел VODKA."))?;
        let install=incoming.map_or(Ok(()),|p|saves::import_guest(data,p))
            .and_then(|_|host::install_duo(root,dll,&config));
        if let Err(e)=install {
            if !self.duo.hosting {saves::restore_personal(root,data).map_err(|err|format!("{e}. Возврат: {err}"))?;}
            return Err(e.to_string());
        }
        self.guest_seen=false;
        self.absent=0;
        if !self.duo.hosting {self.prepared=Some(false);return Ok("Гостевой профиль активен. Не закрывай SenchMP до возврата личного сейва.".into());}
        let hs=host::HostSettings{bind:addr.ip().to_string(),port:addr.port(),password:self.duo.password.clone(),
            trio:true,duo:!self.trio,max_players:if self.trio {3}else{2},pvp:"off".into(),..Default::default()};
        let server=host::Server::start(self.server_exe.as_ref().unwrap(),&hs).map_err(|e|e.to_string())?;
        self.server_bind=hs.bind.clone();
        self.last_server_log=Some(server.log.clone());
        self.peer_log=None;
        if !self.local_test {self.duo.password.clear();}
        self.prepared=Some(true);
        self.server=Some(server);
        
        
        
        if self.local_test {return Ok("Запусти VODKA, затем подключи бота в разделе «Мой сервер».".into());}
        Ok("Клиент настроен. Передай другу адрес и пароль. Проверь связь.".into())
    }
}
impl eframe::App for App {
    fn ui(&mut self,ui:&mut Ui,_frame:&mut eframe::Frame){
        if self.pending_restore {
            self.pending_restore=false;
            if let Some(root)=&self.duo.folder {
                let data=self.data_root.as_deref().unwrap_or(root);
                if matches!(saves::profile(data),Ok(saves::Profile::Coop|saves::Profile::Interrupted)) {
                    self.prepared=Some(false);
                    self.guest_seen=true;
                    self.duo.notice=Some((WARN(),"Найден гостевой профиль. Возврат после закрытия игры.".into()));
                }
            }
        }
        self.poll_updates(ui);
        if let Some(code)=self.peer.as_mut().and_then(|p|p.0.try_wait().ok().flatten()) {
            self.peer=None;
            self.duo.result=match code.code(){
                Some(3)=>"Сервер отклонил бота. Проверь пароль и свободное место.".into(),
                Some(4)=>"Бот потерял связь с сервером.".into(),
                _=>format!("Бот завершил работу: {code}. См. server/test-peer.log"),
            };
        }
        if self.last.elapsed()>=Duration::from_secs(1){
            self.last=Instant::now();
            if self.prepared==Some(false) {
                if senchmp_launcher::game_running(){self.guest_seen=true;self.absent=0;}
                else if self.guest_seen {
                    self.absent+=1;
                    if self.absent>=5 {
                        self.prepared=None;
                        if let Some(root)=&self.duo.folder {
                            let data=self.data_root.as_deref().unwrap_or(root);
                            self.duo.notice=Some(match saves::restore_personal(root,data) {
                                Ok(())=>(GOOD(),"Личный сейв возвращён. Для соло отключи моды.".into()),
                                Err(e)=>(BAD(),format!("Не удалось вернуть личный сейв. Открой VODKA. {e}")),
                            });
                        }
                    }
                }
            }
            if let Some(code)=self.server.as_mut().and_then(|s|s.exited()){
                self.peer=None;self.duo.password.clear();self.server=None;self.prepared=None;
                self.duo.notice=Some((BAD(),format!("Сервер остановлен, код {code}. Проверь журнал.")));
                self.duo.result.clear();
            }
        }
        if self.server.is_some() || self.prepared==Some(false){ui.ctx().request_repaint_after(Duration::from_secs(1));}

        egui::Panel::left("rail").resizable(false).frame(egui::Frame::NONE.fill(CARD()).inner_margin(Margin::same(16))).show(ui,|ui|{
            ui.set_width(178.);
            ui.add_space(12.);
            ui.horizontal(|ui|{
                ui.add(egui::Image::new((self.logo.id(),egui::vec2(38.,38.))));
                ui.label(strong("Sench MP",22.,INK()));
            });
            ui.add_space(28.);
            for (i,label) in ["Главная","Создать сервер","Подключиться","Профиль","VODKA","Журнал","Настройки"].iter().enumerate(){
                if i==3{ui.add_space(16.);ui.separator();ui.add_space(16.);}
                let enabled=self.server.is_none()||i!=2;
                let label=if i==1 && self.server.is_some(){"Мой сервер"}else{*label};
                if sized_button_h(ui,label,ui.available_width(),42.,enabled,self.tab==i).clicked(){self.navigate(i);}
            }
            ui.add_space(28.);
            ui.label(text(if self.server.is_some(){"●  Сервер запущен"}else{"○  Сервер выключен"},14.,if self.server.is_some(){GOOD()}else{MUTED()}));
            ui.label(text(format!("Sench MP  /  {}",senchmp_launcher::VERSION),13.,MUTED()));
        });
        egui::CentralPanel::default().frame(egui::Frame::NONE.fill(PAGE())).show(ui,|ui|{
            self.page_frame(ui,|a,ui|{
                if let Some((c,n))=&a.duo.notice{status_line(ui,*c,n);}
                if a.tab!=6 && (a.prompt || a.download.is_some()) {a.updates(ui);}
                match a.tab {
                    6=>{title(ui,"Настройки");a.diagnostics(ui);section(ui,"Обновления","Проверяем GitHub при запуске. Установка только с твоего согласия.");a.updates(ui);}
                    1|2=>a.network(ui),
                    3=>a.profile(ui),
                    4=>{title(ui,"VODKA");a.files(ui);a.save_panel(ui);section(ui,"Папки","Для обновления закрой игру. Не передавай файлы настроек с паролем.");
                        if let Some(dir)=&a.duo.folder{if button(ui,"Папка игры").clicked(){open_folder(dir);}}
                        if button(ui,"Папка Sench MP").clicked(){open_folder(&a.release);}
                    }
                    5=>{title(ui,"Журнал");section(ui,"Сервер","Последние события текущего сеанса");
                        if button(ui,"Папка сервера").clicked(){open_folder(&a.release.join("server"));}
                        if let Some(s)=&a.server{for line in host::tail(&s.log,12){ui.monospace(line);}}
                        section(ui,"Клиент","Файл senchmp.log находится в папке mods.");
                        if let Some(dir)=&a.duo.folder{if button(ui,"Открыть mods").clicked(){open_folder(&dir.join("mods"));}}
                    }
                    _=>a.home(ui)
                }
            });
        });
        self.s.trio=self.trio;
        if self.s!=self.saved{
            match self.s.save(){Ok(())=>self.saved=self.s.clone(),Err(e)=>self.duo.notice=Some((BAD(),format!("Ошибка сохранения профиля. {e}")))}
        }
    }
}
fn text(s: impl Into<String>, size: f32, color: Color32) -> RichText {
    RichText::new(s).size(size).color(color)
}
fn strong(s: impl Into<String>, size: f32, color: Color32) -> RichText {
    RichText::new(s).size(size).color(color).family(semibold())
}

fn title(ui: &mut Ui, s: &str) {
    ui.add_space(4.0);
    ui.label(strong(s, 32.0, INK()));
    ui.add_space(6.0);
}

fn section(ui: &mut Ui, head: &str, desc: &str) {
    ui.add_space(16.0);
    ui.label(strong(head, 19.0, INK()));
    if !desc.is_empty() {
        ui.label(text(desc, 14.0, MUTED()));
    }
    ui.add_space(6.0);
}

fn card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::NONE
        .fill(CARD())
        .stroke(Stroke::new(1.0, LINE()))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(24, 18))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

/// A row: label and hint on the left, the control in a fixed column on the right (the launcher's rows).
fn row(ui: &mut Ui, label: &str, hint: &str, control: impl FnOnce(&mut Ui)) {
    let w = ui.available_width();
    let cw = CONTROL_W.min(w * 0.5);
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(egui::vec2(w - cw - 16.0, 0.0), Layout::top_down(Align::Min), |ui| {
            ui.set_width(w - cw - 16.0);
            ui.label(strong(label, 15.5, INK()));
            if !hint.is_empty() {
                ui.label(text(hint, 13.5, MUTED()));
            }
        });
        ui.allocate_ui_with_layout(egui::vec2(cw, 36.0), Layout::left_to_right(Align::Center), |ui| {
            ui.set_width(cw);
            control(ui);
        });
    });
    ui.add_space(10.0);
}

fn field(ui: &mut Ui, value: &mut String, width: f32, hint: &str, password: bool) -> egui::Response {
    ui.add(egui::TextEdit::singleline(value).desired_width(width).margin(Margin::symmetric(10, 8)).hint_text(text(hint, 14.5, FAINT())).password(password))
}

fn button(ui: &mut Ui, label: &str) -> egui::Response {
    ui.add(egui::Button::new(text(label, 14.5, INK())).min_size(egui::vec2(0.0, 34.0)))
}

/// The selected/unselected pill pair (segmented choice).
fn segment(ui: &mut Ui, on: bool, label: &str) -> egui::Response {
    let galley_w = label.chars().count() as f32 * 8.4 + 40.0;
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(galley_w.max(150.0), 40.0), Sense::click());
    let p = ui.painter();
    let (fill, stroke, color) = if on {
        (SELECTION(), ACCENT_TEXT(), INK())
    } else if resp.hovered() {
        (HOVER(), ACCENT(), SILVER())
    } else {
        (RAISED(), EDGE(), SILVER())
    };
    p.rect_filled(rect, CornerRadius::same(4), fill);
    p.rect_stroke(rect, CornerRadius::same(4), Stroke::new(1.0, stroke), StrokeKind::Inside);
    p.text(rect.center(), Align2::CENTER_CENTER, label, FontId::proportional(15.5), color);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn status_line(ui: &mut Ui, color: Color32, s: &str) {
    ui.horizontal_wrapped(|ui| {
        let mark = if color == GOOD() {
            "✓"
        } else if color == BAD() {
            "✕"
        } else {
            "!"
        };
        ui.label(text(mark, 15.0, color));
        ui.label(text(s, 14.5, color));
    });
}

fn path_text(p: &Path) -> String {
    p.display().to_string()
}

#[cfg(windows)]
fn pick_folder(title: &str) -> Option<PathBuf> {
    rfd::FileDialog::new().set_title(title).pick_folder()
}
#[cfg(not(windows))]
fn pick_folder(_: &str) -> Option<PathBuf> {
    None
}
fn open_folder(p: &Path) {
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("explorer.exe").arg(p).spawn();
    }
    #[cfg(not(windows))]
    let _ = p;
}

impl App {
    fn page_frame(&mut self, ui: &mut Ui, add: impl FnOnce(&mut Self, &mut Ui)) {
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            egui::Frame::NONE.inner_margin(Margin { left: 44, right: 40, top: 30, bottom: 24 }).show(ui, |ui| {
                ui.set_max_width(ui.available_width().min(1160.0));
                add(self, ui);
            });
        });
    }

}
fn sized_button_h(ui: &mut Ui, label: &str, width: f32, height: f32, enabled: bool, primary: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, height), if enabled { Sense::click() } else { Sense::hover() });
    let p = ui.painter();
    let hovered = enabled && resp.hovered();
    if primary && enabled && height >= 50.0 {
        for (grow, alpha) in [(10.0, 0.05), (6.0, 0.09), (3.0, 0.16)] {
            p.rect_filled(rect.expand(grow), CornerRadius::same(10), NEON().gamma_multiply(if hovered { alpha * 1.6 } else { alpha }));
        }
    }
    let fill = match (primary, enabled, hovered) {
        (true, true, true) => FILL_HOVER(),
        (true, true, false) => FILL(),
        (true, false, _) => FILL().gamma_multiply(0.45),
        (false, _, true) => HOVER(),
        (false, _, false) => RAISED(),
    };
    p.rect_filled(rect, CornerRadius::same(6), fill);
    p.rect_stroke(rect, CornerRadius::same(6), Stroke::new(1.0, if primary { ACCENT() } else { EDGE() }), StrokeKind::Inside);
    let color = if enabled { Color32::WHITE } else { FAINT() };
    let size = if height < 50.0 { 15.0 } else if width < 180.0 { 16.0 } else { 19.0 };
    p.text(rect.center(), Align2::CENTER_CENTER, label, FontId::new(size, bold()), color);
    if enabled {
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        resp
    }
}



#[test]
fn vodka_needs_both_programs(){
 let t=tempfile::tempdir().unwrap();
 std::fs::write(t.path().join("vodka.exe"),b"fixture").unwrap();
 assert!(!valid_root(t.path()));
 std::fs::write(t.path().join("vodka-launcher.exe"),b"fixture").unwrap();
 assert!(valid_root(t.path()));
}
#[test]
fn prefer_vpn_to_lan(){
 let list=[("192.168.0.5".parse().unwrap(),String::new(),None),("26.2.3.4".parse().unwrap(),String::new(),None)];
 assert_eq!(preferred(&list),"26.2.3.4:7777");
 assert_eq!(preferred(&list[..1]),"192.168.0.5:7777");
 assert_eq!(preferred(&[]),"");
}

fn diagnostic_tail(path: &Path) -> String {
    use std::io::{Read, Seek, SeekFrom};
    let read = || -> std::io::Result<Vec<u8>> {
        let mut file = std::fs::File::open(path)?;
        let size = file.metadata()?.len();
        file.seek(SeekFrom::Start(size.saturating_sub(512 * 1024)))?;
        let mut bytes = Vec::new();
        file.take(512 * 1024).read_to_end(&mut bytes)?;
        Ok(bytes)
    };
    String::from_utf8_lossy(&read().unwrap_or_default()).into_owned()
}

fn multiplayer_trace(client: &str) -> String {
    let mut lines = Vec::new();
    let mut bytes=0;
    for line in client.lines().rev() {
        if line.contains(" loaded from ") { break; }
        let Some((stamp, event))=line.split_once("] ") else {continue};
        let Some(t)=stamp.strip_prefix('[').and_then(|v|v.trim().parse::<f64>().ok()) else {continue};
        if !(0.0..1e9).contains(&t) {continue;}
        let mut fields=Vec::new();
        let mut add=|key:&str,v:&str| {
            if let Ok(n)=v.trim_end_matches(']').trim_end_matches('m').parse::<f64>() {
                if (0.0..1e15).contains(&n) && n.to_string().len()<=18 {fields.push(format!("{key}={n}"));}
            }
        };
        if event.starts_with("joined as ") || event.starts_with("ambient: host is #") {
            for (marker,key) in [("joined as #","player"),("sent ","sent"),("snapshots ","snapshots"),("rtt ","rtt_ms"),("host #","host"),("host is #","host")] {
                if let Some((_,tail))=event.split_once(marker) {
                    if let Some(v)=tail.split_whitespace().next(){add(key,v.trim_end_matches(','));}
                }
            }
        } else if event.starts_with("dedicated: home=") {
            for token in event.split_whitespace() {
                if token=="blips:" {break;}
                if let Some((key,value))=token.split_once('='){
                    if matches!(key,"ticks"|"bodies"|"created"|"removed"|"cars"|"seated"|"seat_attempts"|"exits"|"car_warps"|"car_err_max"|"passenger_no_seat"|"amb_cars"|"amb_peds"|"amb_drivers"|"amb_warps"|"amb_err_max"|"replica_repairs"|"shots_sent"|"shots_played"|"hits_taken"|"hits_ignored"|"damage_taken"|"deaths"|"respawns"|"dropped"|"refused"){
                        add(key,value);
                    }
                }
            }
        }
        if fields.is_empty(){continue;}
        let entry=format!("t={t:.3} {}",fields.join(" "));
        if bytes+entry.len()+1>24000 || lines.len()>=160 {break;}
        bytes+=entry.len()+1;
        lines.push(entry);
    }
    lines.reverse();
    lines.join("\n")
}

// Only numeric counters and exception offsets may leave the log viewer.
fn diagnostic_report(client: &str, launcher: &str) -> Option<String> {
    let mut out = format!("Sench MP Launcher {}", senchmp_launcher::VERSION);
    let mut found = false;
    for line in client.lines().rev().filter(|l| l.contains("dedicated: home=")).take(8) {
        let mut sample = String::new();
        for key in ["ticks","amb_cars","amb_peds","amb_drivers","amb_warps","amb_err_max","hits_ignored","replica_repairs"] {
            if let Some(n)=line.split_whitespace().find_map(|s|s.strip_prefix(key)?.strip_prefix('=')?.trim_end_matches('m').parse::<f32>().ok()) {
                if n.is_finite() { sample.push_str(&format!(" {key}={n}")); }
            }
        }
        if !sample.is_empty(){out.push_str(&format!("\nSample{sample}"));}
    }
    for marker in ["joined as ", "dedicated: home=", "budget: "] {
        let Some(line) = client.lines().rev().find(|l| l.contains(marker)) else { continue };
        let mut fields = Vec::new();
        for key in ["ticks", "bodies", "amb_cars", "amb_peds", "amb_drivers",
                    "amb_warps", "replica_repairs", "hits_ignored", "dropped", "refused"] {
            if let Some(value) = line.split_whitespace().find_map(|word| word.strip_prefix(key)?.strip_prefix('=')) {
                if let Ok(n) = value.trim_end_matches(']').parse::<u64>() {
                    fields.push(format!("{key}={n}"));
                }
            }
        }
        for (prefix, unit) in [("rtt ", "ms"), ("avg ", "us"), ("max ", "us")] {
            if let Some((_, rest)) = line.split_once(prefix) {
                if let Some((v, _)) = rest.split_once(format!(" {unit}").as_str()) {
                    if let Ok(n) = v.parse::<f32>() {
                        if n.is_finite() { fields.push(format!("{prefix}{n:.1}{unit}")); }
                    }
                }
            }
        }
        if !fields.is_empty() {
            found = true;
            out.push_str(&format!("\n{}", fields.join(" ")));
        }
    }
    let mut errors = Vec::new();
    for line in launcher.lines().rev() {
        let Some((_, rest)) = line.split_once("larp: unhandled exception 0x") else {continue};
        let Some((code, location)) = rest.split_once(" at larp-image-") else {continue};
        let Some((_, offset)) = location.split_once(".dll+0x") else {continue};
        if let (Ok(c), Some(o)) = (u32::from_str_radix(code,16),
            offset.split_whitespace().next().and_then(|v| u64::from_str_radix(v,16).ok())) {
            errors.push(format!("0x{c:08x} larp+0x{o:x}"));
            if errors.len() == 3 {break;}
        }
    }
    if !errors.is_empty() {
        found = true;
        errors.reverse();
        out.push_str(&format!("\nVODKA (recent): {}", errors.join(", ")));
    }
    found.then_some(out)
}

fn upload_report(body: String) -> Result<String, String> {
    let first=post_report(&body);
    if !matches!(&first,Err(e) if e.starts_with("Сбой передачи")) {return first;}
    let mut short:serde_json::Value=serde_json::from_str(&body).map_err(|_|"Ошибка отчёта")?;
    if short["trace"].as_str().unwrap_or("").is_empty(){return first;}
    short["trace"]=serde_json::json!("");
    short["discordTrace"]=serde_json::json!(false);
    post_report(&short.to_string()).map(|msg|format!("{msg} · только сводка, журнал не передан"))
}

fn post_report(body: &str) -> Result<String, String> {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let mut cmd = Command::new(r"C:\Windows\System32\curl.exe");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let mut child = cmd.args(["-q","--silent","--http1.1","--connect-timeout","8","--max-time","35",
        "-H","Expect:","--write-out","\\n%{http_code}",
        "-H","Content-Type: application/json","--data-binary","@-",
        "https://senchmp-reports.netlify.app/reports"])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()
        .map_err(|_| "Не удалось запустить curl.exe".to_string())?;
    let written = child.stdin.take().unwrap().write_all(body.as_bytes());
    let result = child.wait_with_output().map_err(|_| "Нет ответа сервера")?;
    if written.is_err() || !result.status.success() {
        return Err(format!("Сбой передачи (curl {}). Проверь подключение.",result.status.code().unwrap_or(-1)));
    }
    let response=String::from_utf8_lossy(&result.stdout);
    let (json,status)=response.rsplit_once('\n').ok_or("Нет статуса HTTP")?;
    match status.trim(){
        "201"|"200"=>{},
        "413"|"499"=>return Err(format!("Сбой передачи HTTP {status}")),
        "429"=>return Err("Слишком много запросов. Повтори через минуту.".into()),
        _=>return Err(format!("Сервер отклонил отчёт (HTTP {status}).")),
    }
    let data: serde_json::Value = serde_json::from_str(json).map_err(|_| "Неверный ответ сервера")?;
    data["id"].as_str().map(|id| format!("Отчёт принят · {id}")).ok_or_else(||"Нет номера отчёта".into())
}

impl App {
    fn diagnostics(&mut self, ui: &mut Ui) {
        section(ui,"Диагностика","Показатели Sench MP и последние ошибки VODKA могут относиться к разным запускам. Проверь отчёт перед отправкой.");
        if button(ui,"Отправить логи создателю").clicked() {
            let client = self.duo.folder.as_ref().map(|dir| diagnostic_tail(&dir.join("mods/senchmp.log"))).unwrap_or_default();
            let launcher = std::env::var_os("APPDATA").map(|dir| diagnostic_tail(&PathBuf::from(dir).join("app.skuza.vodka/logs/launcher.log"))).unwrap_or_default();
            self.trace=multiplayer_trace(&client);
            self.discord_trace=false;
            self.attach_trace=true;
            self.report = Some(diagnostic_report(&client, &launcher).unwrap_or_else(||if self.trace.is_empty(){String::new()}else{format!("Sench MP Launcher {}\nMultiplayer",senchmp_launcher::VERSION)}));
            for (name,events) in [
                ("Client",event_log(&client)),
                ("Server",self.last_server_log.as_deref().map(|p|event_log(&diagnostic_tail(p))).unwrap_or_default()),
                ("Test peer",self.peer_log.as_deref().map(|p|event_log(&diagnostic_tail(p))).unwrap_or_default()),
            ] {
                if !events.is_empty(){
                    let r=self.report.get_or_insert_with(String::new);
                    if r.is_empty(){*r=format!("Sench MP Launcher {}",senchmp_launcher::VERSION);}
                    r.push_str(&format!("\n{name} (relative seconds):\n{events}"));
                }
            }
        }
        if let Some(rx)=&self.upload {
            match rx.try_recv() {
                Ok(Ok(msg))=>{ self.duo.notice=Some((GOOD(),msg)); self.report=None; self.report_note.clear(); self.upload=None; }
                Err(std::sync::mpsc::TryRecvError::Empty)=>{ ui.label("Отправка…"); ui.ctx().request_repaint_after(Duration::from_millis(150)); }
                other=>{ self.duo.notice=Some((BAD(),other.ok().and_then(Result::err).unwrap_or_else(||"Ошибка отправки".into()))); self.upload=None; }
            }
        }
        if let Some(report) = &self.report {
            if report.is_empty() {
                ui.label("Данные не найдены. Проверь папку VODKA и запусти игру с Sench MP.");
            } else {
                ui.monospace(report.as_str());
                ui.label("Ник (необязательно)");
                ui.add(egui::TextEdit::singleline(&mut self.report_nick).char_limit(24));
                ui.label("Что произошло? Не указывай пароли и контакты.");
                ui.add(egui::TextEdit::multiline(&mut self.report_note).char_limit(300).desired_rows(2));
                if !self.trace.is_empty(){
                    ui.checkbox(&mut self.attach_trace,"Приложить журнал мультиплеера для разработчика");
                    if self.attach_trace {
                        ui.label("До 160 записей, максимум 24 КБ. При обрыве повторим отправку без вложения.");
                        ui.collapsing("Просмотреть журнал",|ui|{
                            egui::ScrollArea::both().max_height(180.0).show(ui,|ui|{ui.monospace(&self.trace);});
                        });
                        ui.checkbox(&mut self.discord_trace,"Также приложить журнал в закрытый Discord разработчика");
                    }
                }
                ui.label("В Discord по умолчанию попадут только номер, версия и код ошибки.");
                if self.upload.is_none() && button(ui,"Подтвердить отправку").clicked() {
                    let body = serde_json::json!({"nick":self.report_nick,"note":self.report_note,"log":report,
                        "trace":if self.attach_trace {self.trace.as_str()}else{""},"discordTrace":self.attach_trace && self.discord_trace}).to_string();
                    let (tx,rx)=std::sync::mpsc::channel();
                    self.upload=Some(rx);
                    std::thread::spawn(move || { let _=tx.send(upload_report(body)); });
                }
                if button(ui,"Скопировать отчёт").clicked() {
                    ui.ctx().copy_text(if self.attach_trace {format!("{report}\n{}",self.trace)} else {report.clone()});
                }
            }
            if button(ui,"Закрыть").clicked() { self.report = None; }
        }
    }
}

#[test]
fn trace_keeps_network_events_without_names_or_addresses(){
    let s=multiplayer_trace("[ 1.500] joined as #1, sent 9, snapshots 8, rtt 2.5 ms, me at (12,34) Bob 10.1.1.1\n[ 2.000] ambient: host is #2\n[ 3.000] dedicated: home=42 seated=1 password=abc amb_err_max=4.5m");
    assert_eq!(s,"t=1.500 player=1 sent=9 snapshots=8 rtt_ms=2.5\nt=2.000 host=2\nt=3.000 seated=1 amb_err_max=4.5");
}
#[test]
fn report_filters_private_data() {
    assert!(diagnostic_report("", "").is_none());
    let report = diagnostic_report("dedicated: home=1 ticks=13 password=secret name=User 192.168.1.1",
        "larp: unhandled exception 0xc0000005 at larp-image-abc.dll+0x26850ad (read 0x0)").unwrap();
    assert!(report.ends_with("\nticks=13\nVODKA (recent): 0xc0000005 larp+0x26850ad"));
}
