//! The window: which screen is open, the running cameras, and background work.
use crate::config::{Camera, Config, RecordMode};
use crate::dialog::CameraDialog;
use crate::events::{Kind, Log};
use crate::recordings::Recordings;
use crate::stream::{Spec, Status, Stream};
use crate::theme::{self, *};
use crate::{audio, net, onvif, proc, recorder, update};
use egui::{pos2, vec2, Align2, Color32, Rect, Sense, TextureHandle, Ui};
use egui_phosphor::regular as ph;
use std::path::PathBuf;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Page {
    Live,
    Recordings,
    Activity,
    Cameras,
    Settings,
}

/// Results coming back from background threads.
pub enum Msg {
    Say(String, bool),
    Found(Vec<onvif::Found>),
    /// Address asked, and what was found there.
    Tested(String, Result<Vec<onvif::Tried>, String>),
    Presets(u64, Vec<(String, String)>),
    Used(u64, usize),
    Folder(bool, PathBuf),
    Exported(Result<PathBuf, String>),
    Update(update::State),
}

/// Things a screen asks for, done after it has been drawn.
pub enum Act {
    Open(Option<u64>),
    Snapshot(u64),
    ToggleRecord(u64),
    Retry(u64),
    Swap(u64, u64),
    Edit(u64),
    Add,
    Remove(u64),
    Listen(u64),
    Ptz(u64, onvif::Move),
    Restart(u64),
    Save,
}

#[derive(Default)]
pub struct Screen {
    pub tex: Option<TextureHandle>,
    seq: u64,
}

impl Screen {
    pub fn refresh(&mut self, s: &Stream, ctx: &egui::Context, name: String) {
        let seq = s.seq.load(Relaxed);
        if seq == self.seq {
            return;
        }
        self.seq = seq;
        // Take the picture out: once it is on the graphics card, memory is freed.
        let Some(img) = s.frame.lock().unwrap().take() else { return };
        match &mut self.tex {
            Some(t) => t.set(img, egui::TextureOptions::LINEAR),
            None => self.tex = Some(ctx.load_texture(name, img, egui::TextureOptions::LINEAR)),
        }
    }
}

pub struct Cam {
    pub cfg: Camera,
    pub sub: Stream,
    pub main: Option<Stream>,
    pub rec: recorder::Recorder,
    pub net: net::Probe,
    pub small: Screen,
    pub big: Screen,
}

impl Cam {
    fn start(c: &Camera, cfg: &Config, log: &Arc<Log>, ctx: &egui::Context) -> Self {
        let sub = Stream::start(
            Spec {
                cam: c.id,
                name: c.name.clone(),
                url: c.grid_auth(),
                password: c.password.clone(),
                max_width: 960,
                hw: false,
                motion: (c.motion || c.record == RecordMode::Motion).then_some(c.sensitivity),
                log: Some(log.clone()),
            },
            ctx.clone(),
        );
        let rec = recorder::Recorder::start(c.clone(), cfg, sub.0.clone(), log.clone(), ctx.clone());
        Self { cfg: c.clone(), sub, main: None, rec, net: net::Probe::start(c), small: Screen::default(), big: Screen::default() }
    }
    pub fn recording(&self) -> bool {
        self.rec.0.active.load(Relaxed)
    }
    pub fn online(&self) -> bool {
        self.sub.status() == Status::Live
    }
}

pub struct App {
    pub cfg: Config,
    pub cams: Vec<Cam>,
    pub log: Arc<Log>,
    pub page: Page,
    pub open: Option<u64>,
    /// Digital zoom of the open camera: magnification and centre.
    pub zoom: (f32, egui::Vec2),
    pub listen: Option<(u64, audio::Listen)>,
    pub presets: Option<(u64, Vec<(String, String)>)>,
    pub dialog: Option<CameraDialog>,
    pub confirm: Option<u64>,
    pub recs: Recordings,
    pub filter: Option<u64>,
    pub tx: Sender<Msg>,
    rx: Receiver<Msg>,
    ptz: Sender<(Camera, onvif::Move)>,
    toasts: Vec<(Instant, String, bool)>,
    pub used: u64,
    limits: Arc<Mutex<(PathBuf, u32, u32)>>,
    pub fullscreen: bool,
    pub autostart: bool,
    pub update: update::State,
    awake: bool,
    shot: Option<(Instant, PathBuf)>,
}

impl App {
    pub fn new(ctx: egui::Context) -> Self {
        theme::install(&ctx);
        let cfg = Config::load();
        let log = Arc::new(Log::open());
        let (tx, rx) = channel();
        let limits = Arc::new(Mutex::new((cfg.storage.clone(), cfg.max_gb, cfg.max_days)));
        {
            let (tx, limits, ctx) = (tx.clone(), limits.clone(), ctx.clone());
            std::thread::spawn(move || {
                loop {
                    let (root, gb, days) = limits.lock().unwrap().clone();
                    let (used, removed) = recorder::tidy(&root, gb, days);
                    if tx.send(Msg::Used(used, removed)).is_err() {
                        return;
                    }
                    ctx.request_repaint();
                    std::thread::sleep(Duration::from_secs(60));
                }
            });
        }
        // Camera movements go through one thread, so "stop" always arrives after "go".
        let (ptz, moves) = channel::<(Camera, onvif::Move)>();
        {
            let (tx, ctx) = (tx.clone(), ctx.clone());
            std::thread::spawn(move || {
                for (c, m) in moves {
                    if onvif::control(&c, &m).is_err() {
                        let _ = tx.send(Msg::Say(format!("{} did not accept the movement", c.name), false));
                        ctx.request_repaint();
                    }
                }
            });
        }
        let cams = cfg.cameras.iter().map(|c| Cam::start(c, &cfg, &log, &ctx)).collect();
        let mut app = Self {
            cams,
            log,
            page: Page::Live,
            open: None,
            zoom: (1.0, vec2(0.5, 0.5)),
            listen: None,
            presets: None,
            dialog: None,
            confirm: None,
            recs: Recordings::default(),
            filter: None,
            tx,
            rx,
            ptz,
            toasts: vec![],
            used: 0,
            limits,
            fullscreen: false,
            autostart: proc::autostart_enabled(),
            update: Default::default(),
            awake: false,
            shot: None,
            cfg,
        };
        app.automation(&ctx);
        app
    }

    /// Automated screenshots: WATCHTOWER_SHOT="file.png,screen,seconds".
    fn automation(&mut self, ctx: &egui::Context) {
        let Ok(v) = std::env::var("WATCHTOWER_SHOT") else { return };
        let p: Vec<&str> = v.rsplitn(3, ',').collect();
        let [secs, screen, file] = p[..] else { return };
        match screen {
            "camera" => self.act(Act::Open(self.cfg.cameras.first().map(|c| c.id)), ctx),
            "recordings" => self.page = Page::Recordings,
            "activity" => self.page = Page::Activity,
            "cameras" => self.page = Page::Cameras,
            "settings" => self.page = Page::Settings,
            // Once only: the updated WatchTower starts with the same instructions.
            "update" if std::fs::remove_file(crate::config::data_dir().join("update-once")).is_ok() => {
                if let Ok(Some(r)) = update::check() {
                    self.update_now(r, ctx);
                }
            }
            "add" => {
                self.page = Page::Cameras;
                self.act(Act::Add, ctx);
            }
            _ => {}
        }
        self.shot = Some((Instant::now() + Duration::from_secs(secs.parse().unwrap_or(5)), file.into()));
    }

    pub fn check_for_updates(&mut self, ctx: &egui::Context) {
        self.update = update::State::Checking;
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Update(match update::check() {
                Ok(Some(r)) => update::State::Available(r),
                Ok(None) => update::State::Current,
                Err(e) => update::State::Failed(e),
            }));
            ctx.request_repaint();
        });
    }

    /// Downloads and installs. WatchTower closes and comes back by itself.
    pub fn update_now(&mut self, r: update::Release, ctx: &egui::Context) {
        self.update = update::State::Downloading(0);
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let send = |s| {
                let _ = tx.send(Msg::Update(s));
                ctx.request_repaint();
            };
            match update::download(&r, |p| send(update::State::Downloading(p))).and_then(|p| update::install(&p)) {
                Ok(()) => send(update::State::Installing),
                Err(e) => send(update::State::Failed(e)),
            }
        });
    }

    pub fn say(&mut self, text: impl Into<String>, good: bool) {
        self.toasts.push((Instant::now(), text.into(), good));
        if self.toasts.len() > 4 {
            self.toasts.remove(0);
        }
    }

    pub fn save(&mut self) {
        *self.limits.lock().unwrap() = (self.cfg.storage.clone(), self.cfg.max_gb, self.cfg.max_days);
        if let Err(e) = self.cfg.save() {
            self.say(format!("Settings could not be saved: {e}"), false);
        }
    }

    pub fn restart_all(&mut self, ctx: &egui::Context) {
        self.cams.clear();
        self.open = None;
        self.listen = None;
        self.cams = self.cfg.cameras.iter().map(|c| Cam::start(c, &self.cfg, &self.log, ctx)).collect();
    }

    pub fn act(&mut self, a: Act, ctx: &egui::Context) {
        match a {
            Act::Open(id) => {
                for c in &mut self.cams {
                    c.main = None;
                    c.big = Screen::default();
                }
                self.listen = None;
                self.presets = None;
                self.zoom = (1.0, vec2(0.5, 0.5));
                self.open = id;
                let hw = self.cfg.hw_decode;
                if let Some(c) = self.cams.iter_mut().find(|c| Some(c.cfg.id) == id) {
                    let k = &c.cfg;
                    if !k.sub_url.is_empty() && c.sub.status() != Status::Denied {
                        c.main = Some(Stream::start(
                            Spec { cam: k.id, name: k.name.clone(), url: k.main_auth(), password: k.password.clone(), max_width: 1920, hw, motion: None, log: None },
                            ctx.clone(),
                        ));
                    }
                    if k.ptz {
                        let (k, tx, ctx) = (k.clone(), self.tx.clone(), ctx.clone());
                        std::thread::spawn(move || {
                            let _ = tx.send(Msg::Presets(k.id, onvif::presets(&k)));
                            ctx.request_repaint();
                        });
                    }
                }
            }
            Act::Snapshot(id) => {
                let Some(c) = self.cfg.cameras.iter().find(|c| c.id == id).cloned() else { return };
                let (dir, tx, log, ctx) = (self.cfg.snapshots.clone(), self.tx.clone(), self.log.clone(), ctx.clone());
                std::thread::spawn(move || {
                    let m = match recorder::snapshot(&c, &dir) {
                        Ok(p) => {
                            log.add(c.id, &c.name, Kind::Saved, format!("Snapshot saved: {}", p.file_name().unwrap_or_default().to_string_lossy()));
                            Msg::Say(format!("Snapshot of {} saved", c.name), true)
                        }
                        Err(e) => Msg::Say(format!("No snapshot of {}: {e}", c.name), false),
                    };
                    let _ = tx.send(m);
                    ctx.request_repaint();
                });
            }
            Act::ToggleRecord(id) => {
                let mut note = None;
                if let Some(c) = self.cams.iter().find(|c| c.cfg.id == id) {
                    let on = !c.rec.0.manual.load(Relaxed);
                    c.rec.0.manual.store(on, Relaxed);
                    if !on && c.cfg.record == RecordMode::Always {
                        note = Some(format!("{} is set to record all the time, so it keeps recording", c.cfg.name));
                    }
                }
                if let Some(n) = note {
                    self.say(n, true);
                }
            }
            Act::Retry(id) => {
                if let Some(c) = self.cams.iter().find(|c| c.cfg.id == id) {
                    c.sub.retry_now();
                }
            }
            Act::Swap(a, b) => {
                let at = |v: &Vec<Camera>, id| v.iter().position(|c| c.id == id);
                if let (Some(i), Some(j)) = (at(&self.cfg.cameras, a), at(&self.cfg.cameras, b)) {
                    self.cfg.cameras.swap(i, j);
                    self.cams.swap(i, j);
                    self.save();
                }
            }
            Act::Edit(id) => self.dialog = self.cfg.cameras.iter().find(|c| c.id == id).map(CameraDialog::edit),
            Act::Add => {
                self.dialog = Some(CameraDialog::add());
                self.search(ctx);
            }
            Act::Remove(id) => {
                if self.open == Some(id) {
                    self.act(Act::Open(None), ctx);
                }
                self.cfg.cameras.retain(|c| c.id != id);
                self.cams.retain(|c| c.cfg.id != id);
                self.save();
            }
            Act::Listen(id) => {
                self.listen = match self.listen.take() {
                    Some((old, _)) if old == id => None,
                    _ => self.cfg.cameras.iter().find(|c| c.id == id).map(|c| (id, audio::Listen::start(c.main_auth(), c.password.clone(), ctx.clone()))),
                }
            }
            Act::Ptz(id, m) => {
                if let Some(c) = self.cfg.cameras.iter().find(|c| c.id == id) {
                    let _ = self.ptz.send((c.clone(), m));
                }
            }
            Act::Restart(id) => {
                if let (Some(k), Some(c)) = (self.cfg.cameras.iter().find(|c| c.id == id), self.cams.iter_mut().find(|c| c.cfg.id == id)) {
                    let manual = c.rec.0.manual.load(Relaxed);
                    *c = Cam::start(k, &self.cfg, &self.log, ctx);
                    c.rec.0.manual.store(manual, Relaxed);
                }
            }
            Act::Save => self.save(),
        }
    }

    pub fn search(&mut self, ctx: &egui::Context) {
        if let Some(d) = &mut self.dialog {
            d.searching = true;
        }
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Found(onvif::discover()));
            ctx.request_repaint();
        });
    }

    /// Adds or replaces a camera after the dialog.
    pub fn store(&mut self, mut c: Camera, ctx: &egui::Context) {
        if c.id == 0 {
            c.id = self.cfg.new_id();
            self.cams.push(Cam::start(&c, &self.cfg, &self.log, ctx));
            self.cfg.cameras.push(c);
        } else if let Some(old) = self.cfg.cameras.iter_mut().find(|o| o.id == c.id) {
            let id = c.id;
            *old = c;
            self.act(Act::Restart(id), ctx);
        }
        self.save();
    }

    fn messages(&mut self, ctx: &egui::Context) {
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Say(t, ok) => self.say(t, ok),
                Msg::Found(f) => {
                    if let Some(d) = &mut self.dialog {
                        d.searching = false;
                        d.found = f;
                    }
                }
                Msg::Tested(host, r) => {
                    let have: Vec<String> = self.cfg.cameras.iter().map(|c| c.main_url.clone()).collect();
                    if let Some(d) = &mut self.dialog {
                        d.tested(host, r, &have, ctx);
                    }
                }
                Msg::Presets(id, p) => self.presets = Some((id, p)),
                Msg::Used(u, removed) => {
                    self.used = u;
                    if removed > 0 {
                        self.log.add(0, "Storage", Kind::Saved, format!("Removed {removed} old recordings to stay within your limits"));
                    }
                }
                Msg::Update(s) => {
                    if s == update::State::Installing {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                    self.update = s;
                }
                Msg::Folder(rec, p) => {
                    if rec {
                        self.cfg.storage = p;
                        self.restart_all(ctx);
                    } else {
                        self.cfg.snapshots = p;
                    }
                    self.save();
                }
                Msg::Exported(r) => {
                    self.recs.exporting = false;
                    match r {
                        Ok(p) => {
                            self.say(format!("Clip saved: {}", p.file_name().unwrap_or_default().to_string_lossy()), true);
                            if let Some(d) = p.parent() {
                                proc::open_folder(d);
                            }
                        }
                        Err(e) => self.say(format!("The clip was not saved: {e}"), false),
                    }
                }
            }
        }
    }

    fn keys(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.key_pressed(egui::Key::F11)) {
            self.set_fullscreen(!self.fullscreen, ctx);
        }
        if self.dialog.is_some() || self.confirm.is_some() || ctx.memory(|m| m.focused().is_some()) || self.page != Page::Live {
            return;
        }
        use egui::Key::*;
        let hit = |k| ctx.input(|i| i.key_pressed(k) && i.modifiers.is_none());
        for (i, k) in [Num1, Num2, Num3, Num4, Num5, Num6, Num7, Num8, Num9].into_iter().enumerate() {
            if hit(k)
                && let Some(c) = self.cfg.cameras.get(i)
            {
                self.act(Act::Open(Some(c.id)), ctx);
            }
        }
        if hit(Escape) {
            if self.open.is_some() {
                self.act(Act::Open(None), ctx);
            } else if self.fullscreen {
                self.set_fullscreen(false, ctx);
            }
        }
        if let Some(id) = self.open {
            let n = self.cfg.cameras.len();
            let at = self.cfg.cameras.iter().position(|c| c.id == id).unwrap_or(0);
            if hit(ArrowRight) && n > 1 {
                self.act(Act::Open(Some(self.cfg.cameras[(at + 1) % n].id)), ctx);
            } else if hit(ArrowLeft) && n > 1 {
                self.act(Act::Open(Some(self.cfg.cameras[(at + n - 1) % n].id)), ctx);
            } else if hit(S) {
                self.act(Act::Snapshot(id), ctx);
            } else if hit(R) {
                self.act(Act::ToggleRecord(id), ctx);
            }
        }
    }

    pub fn set_fullscreen(&mut self, on: bool, ctx: &egui::Context) {
        self.fullscreen = on;
        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(on));
    }

    fn rail(&mut self, ui: &mut Ui, acts: &mut Vec<Act>) {
        ui.add_space(12.0);
        ui.vertical_centered(|ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            for (p, glyph, name) in [
                (Page::Live, ph::SQUARES_FOUR, "Live"),
                (Page::Recordings, ph::CLOCK_COUNTER_CLOCKWISE, "Recordings"),
                (Page::Activity, ph::PULSE, "Activity"),
                (Page::Cameras, ph::SECURITY_CAMERA, "Cameras"),
                (Page::Settings, ph::GEAR_SIX, "Settings"),
            ] {
                let on = self.page == p;
                let (rect, r) = ui.allocate_exact_size(vec2(76.0, 58.0), Sense::click());
                r.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, name));
                if on || r.hovered() || r.has_focus() {
                    ui.painter().rect_filled(rect, 9.0, if on { HOVER } else { RAISED });
                }
                let c = if on { TEXT } else { DIM };
                ui.painter().text(rect.center() - vec2(0.0, 9.0), Align2::CENTER_CENTER, glyph, font(21.0), if on { ACCENT } else { c });
                ui.painter().text(rect.center() + vec2(0.0, 15.0), Align2::CENTER_CENTER, name, font(12.0), c);
                if r.clicked() {
                    if self.open.is_some() {
                        acts.push(Act::Open(None));
                    }
                    self.recs.leave();
                    self.page = p;
                }
            }
        });
    }

    fn show_toasts(&mut self, ctx: &egui::Context) {
        self.toasts.retain(|t| t.0.elapsed() < Duration::from_secs(if t.2 { 4 } else { 8 }));
        if self.toasts.is_empty() {
            return;
        }
        egui::Area::new(egui::Id::unique("toasts")).order(egui::Order::Foreground).anchor(Align2::RIGHT_BOTTOM, vec2(-20.0, -20.0)).interactable(false).show(ctx, |ui| {
            for (_, t, ok) in &self.toasts {
                egui::Frame::new().fill(RAISED).stroke((1.0, LINE)).corner_radius(9).inner_margin(egui::Margin::symmetric(14, 11)).show(ui, |ui| {
                    ui.set_max_width(380.0);
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new(if *ok { ph::CHECK_CIRCLE } else { ph::WARNING_CIRCLE }).size(18.0).color(if *ok { GREEN } else { RED }));
                        ui.add(egui::Label::new(t).wrap());
                    });
                });
            }
        });
        ctx.request_repaint_after(Duration::from_millis(500));
    }

    fn confirm_remove(&mut self, ctx: &egui::Context, acts: &mut Vec<Act>) {
        let Some(id) = self.confirm else { return };
        let name = self.cfg.cameras.iter().find(|c| c.id == id).map(|c| c.name.clone()).unwrap_or_default();
        let m = egui::Modal::new(egui::Id::unique("remove")).show(ctx, |ui| {
            ui.set_width(380.0);
            ui.label(title(format!("Remove {name}?")));
            ui.label(dim("WatchTower stops showing and recording this camera. Recordings already on the disk stay there."));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if button(ui, "", "Remove camera", Look::Danger).clicked() {
                    acts.push(Act::Remove(id));
                    self.confirm = None;
                }
                if button(ui, "", "Keep it", Look::Plain).clicked() {
                    self.confirm = None;
                }
            });
        });
        if m.should_close() {
            self.confirm = None;
        }
    }
}

impl App {
    /// One pass of the whole window.
    pub fn draw(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        self.messages(&ctx);
        self.keys(&ctx);
        for c in &mut self.cams {
            c.small.refresh(&c.sub, &ctx, format!("small-{}", c.cfg.id));
            if let Some(m) = &c.main {
                c.big.refresh(m, &ctx, format!("big-{}", c.cfg.id));
            }
        }
        let busy = self.cams.iter().any(|c| c.recording());
        if busy != self.awake {
            self.awake = busy;
            proc::keep_awake(busy);
        }
        if let Some((id, l)) = &self.listen
            && let Some(p) = l.problem.lock().unwrap().take()
        {
            let name = self.cfg.cameras.iter().find(|c| c.id == *id).map(|c| c.name.clone()).unwrap_or_default();
            self.toasts.push((Instant::now(), format!("{name}: {p}"), false));
            ctx.request_repaint();
        }
        if self.toasts.last().is_some_and(|t| !t.2) && self.listen.as_ref().is_some_and(|(_, l)| l.ended()) {
            self.listen = None;
        }

        let mut acts = vec![];
        let immersive = self.fullscreen && self.page == Page::Live;
        if !immersive {
            egui::Panel::left("rail")
                .exact_size(92.0)
                .resizable(false)
                .show_separator_line(false)
                .frame(egui::Frame::new().fill(PANEL))
                .show(ui, |ui| self.rail(ui, &mut acts));
        }
        let margin = if immersive { 0 } else { 20 };
        egui::CentralPanel::default().frame(egui::Frame::new().fill(BG).inner_margin(margin)).show(ui, |ui| match self.page {
            Page::Live => self.live(ui, &mut acts),
            Page::Recordings => self.recordings(ui),
            Page::Activity => self.activity(ui),
            Page::Cameras => self.cameras(ui, &mut acts),
            Page::Settings => self.settings(ui),
        });
        self.camera_dialog(&ctx);
        self.confirm_remove(&ctx, &mut acts);
        self.show_toasts(&ctx);
        for a in acts {
            self.act(a, &ctx);
        }
        ctx.request_repaint_after(Duration::from_secs(1));
        if self.shot.as_ref().is_some_and(|s| Instant::now() > s.0) {
            let (_, file) = self.shot.take().unwrap();
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |img| {
                let raw: Vec<u8> = img.pixels().iter().flat_map(|p| p.to_array()).collect();
                let _ = image::save_buffer(&file, &raw, img.resolution()[0] as u32, img.resolution()[1] as u32, image::ColorType::Rgba8);
            })));
        }
    }
}

impl eframe::App for App {
    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        BG.to_normalized_gamma_f32()
    }

    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        self.draw(ui);
    }

    fn on_exit(&mut self) {
        // Let recordings close their files properly.
        let recs: Vec<_> = self.cams.iter().map(|c| c.rec.0.clone()).collect();
        self.cams.clear();
        self.recs.leave();
        self.listen = None;
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(4) && recs.iter().any(|r| !r.done.load(Relaxed)) {
            std::thread::sleep(Duration::from_millis(40));
        }
    }
}

/// Draws a picture inside `rect` without stretching. `fill` crops the edges instead of leaving bars.
pub fn picture(ui: &Ui, rect: Rect, tex: &TextureHandle, fill: bool, zoom: (f32, egui::Vec2), tint: Color32) -> Rect {
    let s = tex.resolution_vec2();
    let k = (rect.width() / s.x).min(rect.height() / s.y);
    let mut target = Rect::from_center_size(rect.center(), s * k);
    let mut uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    if fill {
        let part = vec2(rect.width() / s.x, rect.height() / s.y);
        uv = Rect::from_center_size(pos2(0.5, 0.5), part / part.x.max(part.y));
        target = rect;
    }
    if zoom.0 > 1.0 {
        uv = Rect::from_center_size(zoom.1.to_pos2(), uv.size() / zoom.0);
    }
    ui.painter().add(egui::epaint::RectShape::filled(target, 6.0, tint).with_texture(tex.id(), uv));
    target
}
