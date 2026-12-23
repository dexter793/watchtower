//! Watching what was recorded: a day on a timeline, a player, and saving clips.
use crate::app::{picture, App, Msg};
use crate::events::Kind;
use crate::player::Player;
use crate::recorder::{self, Segment};
use crate::theme::*;
use chrono::{Local, NaiveDate, Timelike};
use egui::{pos2, vec2, Align2, Color32, Id, Rect, Sense, TextureHandle, Ui};
use egui_phosphor::regular as ph;
use std::collections::BTreeSet;
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};

pub struct Recordings {
    cam: u64,
    day: NaiveDate,
    segs: Vec<Segment>,
    days: BTreeSet<NaiveDate>,
    motion: Vec<f64>,
    loaded: Option<Instant>,
    /// Seconds after midnight.
    pos: f64,
    playing: bool,
    speed: f64,
    player: Option<(Player, f64)>,
    seen: u64,
    tex: Option<TextureHandle>,
    view: (f64, f64),
    clip: (Option<f64>, Option<f64>),
    pub exporting: bool,
}

impl Default for Recordings {
    fn default() -> Self {
        Self {
            cam: 0,
            day: Local::now().date_naive(),
            segs: vec![],
            days: BTreeSet::new(),
            motion: vec![],
            loaded: None,
            pos: 0.0,
            playing: false,
            speed: 1.0,
            player: None,
            seen: 0,
            tex: None,
            view: (0.0, 86400.0),
            clip: (None, None),
            exporting: false,
        }
    }
}

fn hms(s: f64) -> String {
    let s = s.clamp(0.0, 86399.0) as u32;
    format!("{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}

impl Recordings {
    /// Number of recordings on the timeline, and the moment shown.
    #[cfg(test)]
    pub fn showing(&self) -> (usize, f64) {
        (self.segs.len(), self.pos)
    }

    pub fn leave(&mut self) {
        self.player = None;
        self.playing = false;
        self.loaded = None;
    }

    fn choose(&mut self, cam: u64, day: NaiveDate) {
        (self.cam, self.day) = (cam, day);
        (self.player, self.tex, self.loaded, self.playing) = (None, None, None, false);
        (self.view, self.clip) = ((0.0, 86400.0), (None, None));
        self.segs.clear();
    }

    /// Goes to a moment, or to the next recording after it.
    fn seek(&mut self, t: f64, ctx: &egui::Context) {
        let t = t.clamp(0.0, 86399.0);
        let hit = self.segs.iter().find(|s| t < s.end - 0.3).cloned();
        self.seen = 0;
        match hit {
            Some(s) => {
                let at = (t - s.start).max(0.0);
                self.pos = s.start + at;
                self.player = Some((Player::open(&s.path, at, self.speed, !self.playing, ctx.clone()), s.start));
            }
            None => {
                self.playing = false;
                self.player = None;
                self.pos = t;
            }
        }
    }
}

impl App {
    pub fn recordings(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let Some(first) = self.cfg.cameras.first().map(|c| c.id) else {
            ui.heading("Recordings");
            ui.label(dim("Add a camera first. Its recordings will show up here."));
            return;
        };
        let cams = self.cfg.cameras.clone();
        let r = &mut self.recs;
        if !cams.iter().any(|c| c.id == r.cam) {
            r.choose(first, Local::now().date_naive());
        }
        let cam = cams.iter().find(|c| c.id == r.cam).unwrap();
        if r.loaded.is_none_or(|t| t.elapsed() > Duration::from_secs(4)) {
            let fresh = r.loaded.is_none();
            r.loaded = Some(Instant::now());
            let dir = recorder::camera_dir(&self.cfg.storage, cam);
            r.segs = recorder::segments(&dir, r.day);
            r.days = recorder::days(&dir);
            let (day, id) = (r.day, r.cam);
            r.motion = self
                .log
                .recent(2000, |e| e.kind == Kind::Motion && e.cam == id && e.at.date_naive() == day)
                .iter()
                .map(|e| e.at.num_seconds_from_midnight() as f64)
                .collect();
            if fresh && let (Some(a), Some(b)) = (r.segs.first(), r.segs.last()) {
                // Start with the recorded part of the day filling the timeline.
                let pad = ((b.end - a.start) * 0.05).max(120.0);
                r.view = ((a.start - pad).max(0.0), (b.end + pad).min(86400.0));
                let t = b.start;
                r.seek(t, &ctx);
            }
        }

        // Follow the player.
        let mut next = None;
        if let Some((p, base)) = &r.player {
            let n = p.shown.load(Relaxed);
            if n != r.seen {
                r.seen = n;
                if let Some(img) = p.frame.lock().unwrap().take() {
                    match &mut r.tex {
                        Some(t) => t.set(img, Default::default()),
                        None => r.tex = Some(ctx.load_texture("playback", img, Default::default())),
                    }
                }
                if r.playing {
                    r.pos = base + p.position();
                }
            }
            if r.playing && p.ended.load(Relaxed) {
                next = r.segs.iter().find(|s| s.start > *base + 0.5).map(|s| s.start);
                if next.is_none() {
                    r.playing = false;
                }
            }
        }
        if let Some(t) = next {
            r.seek(t, &ctx);
        }

        ui.horizontal(|ui| {
            ui.heading("Recordings");
            ui.add_space(8.0);
            let mut pick = r.cam;
            egui::ComboBox::from_id_salt("rec-cam").width(170.0).selected_text(&cam.name).show_ui(ui, |ui| {
                for c in &cams {
                    ui.selectable_value(&mut pick, c.id, &c.name);
                }
            });
            if pick != r.cam {
                r.choose(pick, r.day);
            }
            ui.add_space(8.0);
            let mut day = r.day;
            if icon(ui, ph::CARET_LEFT, "Previous day", None).clicked() {
                day = day.pred_opt().unwrap_or(day);
            }
            let today = Local::now().date_naive();
            let name = |d: NaiveDate| if d == today { "Today".into() } else { d.format("%a %-d %b %Y").to_string() };
            egui::ComboBox::from_id_salt("rec-day").width(150.0).selected_text(name(day)).show_ui(ui, |ui| {
                if r.days.is_empty() {
                    ui.label(dim("No days recorded yet"));
                }
                for d in r.days.iter().rev() {
                    ui.selectable_value(&mut day, *d, name(*d));
                }
            });
            ui.add_enabled_ui(day < today, |ui| {
                if icon(ui, ph::CARET_RIGHT, "Next day", None).clicked() {
                    day = day.succ_opt().unwrap_or(day);
                }
            });
            if day != r.day {
                r.choose(r.cam, day);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if button(ui, ph::FOLDER_OPEN, "Open folder", Look::Plain).clicked() {
                    crate::proc::open_folder(&recorder::camera_dir(&self.cfg.storage, cam));
                }
            });
        });
        ui.add_space(8.0);

        let area = ui.available_rect_before_wrap();
        let screen = Rect::from_min_max(area.min, pos2(area.right(), area.bottom() - 138.0));
        let sr = ui.interact(screen, Id::unique("playback"), Sense::click());
        ui.painter().rect_filled(screen, 6.0, Color32::BLACK);
        if let Some(t) = r.tex.as_ref().filter(|_| !r.segs.is_empty()) {
            picture(ui, screen, t, false, (1.0, vec2(0.5, 0.5)), Color32::WHITE);
        }
        if r.segs.is_empty() {
            let c = screen.center();
            ui.painter().text(c - vec2(0.0, 12.0), Align2::CENTER_CENTER, "Nothing recorded on this day", strong(15.0), TEXT);
            ui.painter().text(c + vec2(0.0, 12.0), Align2::CENTER_CENTER, "Turn on recording in the camera's settings, or press Record in the live view.", font(13.0), DIM);
        }
        let space = ctx.memory(|m| m.focused().is_none()) && ui.input(|i| i.key_pressed(egui::Key::Space));
        let mut toggle_play = (sr.clicked() || space) && !r.segs.is_empty();

        ui.scope_builder(egui::UiBuilder::new().max_rect(Rect::from_min_max(pos2(area.left(), screen.bottom() + 10.0), area.max)), |ui| {
            ui.horizontal(|ui| {
                ui.add_enabled_ui(!r.segs.is_empty(), |ui| {
                    if icon(ui, ph::REWIND, "Back 10 seconds", None).clicked() {
                        r.seek(r.pos - 10.0, &ctx);
                    }
                    if icon(ui, if r.playing { ph::PAUSE } else { ph::PLAY }, "Play or pause (Space)", Some(TEXT)).clicked() {
                        toggle_play = true;
                    }
                    if icon(ui, ph::FAST_FORWARD, "Forward 10 seconds", None).clicked() {
                        r.seek(r.pos + 10.0, &ctx);
                    }
                    ui.label(egui::RichText::new(hms(r.pos)).font(strong(15.0)));
                    ui.add_space(6.0);
                    if segmented(ui, &mut r.speed, &[(0.5, "½×"), (1.0, "1×"), (2.0, "2×"), (4.0, "4×"), (8.0, "8×")]) {
                        r.seek(r.pos, &ctx);
                    }
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if r.exporting {
                        ui.label(dim("Saving the clip"));
                        ui.spinner();
                    } else if let (Some(a), Some(b)) = r.clip
                        && b > a + 0.5
                    {
                        if button(ui, ph::DOWNLOAD_SIMPLE, &format!("Save {} clip", span((b - a) as u64)), Look::Primary).clicked() {
                            let name = format!("{} {} {}.mp4", recorder::safe_name(&cam.name), r.day, hms(a).replace(':', "-"));
                            let (segs, tx, ctx) = (r.segs.clone(), self.tx.clone(), ctx.clone());
                            r.exporting = true;
                            // The file window must not block the live cameras.
                            std::thread::spawn(move || {
                                let m = match rfd::FileDialog::new().set_file_name(name).add_filter("Video", &["mp4"]).save_file() {
                                    Some(p) => Msg::Exported(recorder::export(&segs, a, b, &p).map(|_| p)),
                                    None => Msg::Exported(Err("cancelled".into())),
                                };
                                let _ = tx.send(m);
                                ctx.request_repaint();
                            });
                        }
                        if button(ui, "", "Clear", Look::Plain).clicked() {
                            r.clip = (None, None);
                        }
                    }
                    ui.add_enabled_ui(!r.segs.is_empty(), |ui| {
                        if button(ui, "", "Clip end", Look::Plain).on_hover_text("End the clip at this moment").clicked() {
                            r.clip.1 = Some(r.pos);
                        }
                        if button(ui, ph::SCISSORS, "Clip start", Look::Plain).on_hover_text("Start a clip at this moment").clicked() {
                            r.clip = (Some(r.pos), r.clip.1.filter(|e| *e > r.pos));
                        }
                    });
                });
            });
            timeline(ui, r, &ctx);
        });
        if toggle_play {
            r.playing = !r.playing;
            r.seek(r.pos, &ctx);
        }
    }
}

fn timeline(ui: &mut Ui, r: &mut Recordings, ctx: &egui::Context) {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 74.0), Sense::click_and_drag());
    let p = ui.painter().with_clip_rect(rect);
    p.rect_filled(rect, 7.0, PANEL);
    let (a, b) = r.view;
    let x = |t: f64| rect.left() + ((t - a) / (b - a)) as f32 * rect.width();
    let time = |x: f32| a + ((x - rect.left()) / rect.width()) as f64 * (b - a);
    let step = [60.0, 300.0, 600.0, 1800.0, 3600.0, 7200.0, 10800.0].into_iter().find(|s| (b - a) / s <= rect.width() as f64 / 70.0).unwrap_or(10800.0);
    let mut t = (a / step).ceil() * step;
    while t <= b {
        p.line_segment([pos2(x(t), rect.top() + 22.0), pos2(x(t), rect.bottom())], (1.0, LINE));
        if x(t) > rect.left() + 20.0 && x(t) < rect.right() - 20.0 {
            p.text(pos2(x(t), rect.top() + 12.0), Align2::CENTER_CENTER, &hms(t)[..5], font(12.0), DIM);
        }
        t += step;
    }
    let band = |from: f64, to: f64, top: f32, bottom: f32| Rect::from_min_max(pos2(x(from), rect.top() + top), pos2(x(to).max(x(from) + 1.5), rect.top() + bottom));
    for s in &r.segs {
        p.rect_filled(band(s.start, s.end, 30.0, 54.0), 2.0, Color32::from_rgb(92, 99, 108));
    }
    for m in &r.motion {
        p.rect_filled(band(*m, m + 8.0, 58.0, 65.0), 1.0, ACCENT);
    }
    if let Some(s) = r.clip.0 {
        let e = r.clip.1.unwrap_or(r.pos).max(s);
        p.rect_filled(band(s, e, 26.0, 58.0), 2.0, ACCENT.gamma_multiply(0.35));
    }
    if !r.segs.is_empty() {
        p.line_segment([pos2(x(r.pos), rect.top() + 22.0), pos2(x(r.pos), rect.bottom())], (2.0, TEXT));
    }
    if let Some(h) = resp.hover_pos() {
        p.line_segment([pos2(h.x, rect.top() + 22.0), pos2(h.x, rect.bottom())], (1.0, DIM));
        let g = p.layout_no_wrap(hms(time(h.x)), strong(12.0), TEXT);
        let cx = h.x.clamp(rect.left() + 32.0, rect.right() - 32.0);
        let tag = Rect::from_center_size(pos2(cx, rect.top() + 12.0), g.size() + vec2(12.0, 4.0));
        p.rect_filled(tag, 4.0, HOVER);
        p.galley(tag.center() - g.size() / 2.0, g, TEXT);
        // Wheel zooms around the pointer, dragging slides the day.
        let wheel = ui.input(|i| i.smooth_scroll_delta().y) as f64;
        if wheel != 0.0 {
            let c = time(h.x);
            let len = ((b - a) * (-wheel * 0.004).exp()).clamp(120.0, 86400.0);
            let from = (c - (c - a) / (b - a) * len).clamp(0.0, 86400.0 - len);
            r.view = (from, from + len);
        }
    }
    if resp.dragged() {
        let len = b - a;
        let from = (a - resp.drag_delta().x as f64 / rect.width() as f64 * len).clamp(0.0, 86400.0 - len);
        r.view = (from, from + len);
    }
    if resp.clicked() && !r.segs.is_empty()
        && let Some(h) = resp.interact_pointer_pos()
    {
        r.seek(time(h.x), ctx);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand);
}
