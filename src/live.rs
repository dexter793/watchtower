//! Live view: the grid, and one camera on its own.
use crate::app::{picture, Act, App, Cam};
use crate::onvif::Move;
use crate::stream::Status;
use crate::theme::*;
use egui::{pos2, vec2, Align2, Color32, Id, Rect, Sense, Stroke, StrokeKind, Ui};
use egui_phosphor::regular as ph;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;

const GAP: f32 = 8.0;

/// Columns that make the tiles as large as possible.
fn best_columns(n: usize, area: egui::Vec2) -> usize {
    (1..=n.max(1))
        .max_by(|a, b| {
            let w = |c: usize| tile_width(n, c, area);
            w(*a).total_cmp(&w(*b)).then(b.cmp(a))
        })
        .unwrap_or(1)
}

fn tile_width(n: usize, cols: usize, area: egui::Vec2) -> f32 {
    let rows = n.div_ceil(cols).max(1);
    let w = (area.x - GAP * (cols - 1) as f32) / cols as f32;
    let h = (area.y - GAP * (rows - 1) as f32) / rows as f32;
    w.min(h * 16.0 / 9.0)
}

impl App {
    pub fn live(&mut self, ui: &mut Ui, acts: &mut Vec<Act>) {
        if self.cams.is_empty() {
            return empty(ui, acts);
        }
        if let Some(i) = self.cams.iter().position(|c| Some(c.cfg.id) == self.open) {
            return self.single(ui, i, acts);
        }
        if !self.fullscreen {
            self.live_bar(ui, acts);
            ui.add_space(8.0);
        }
        let area = ui.available_rect_before_wrap();
        let n = self.cams.len();
        let cols = if self.cfg.columns == 0 { best_columns(n, area.size()) } else { self.cfg.columns.min(n) };
        let rows = n.div_ceil(cols);
        let w = tile_width(n, cols, area.size());
        let size = vec2(w, w * 9.0 / 16.0);
        let total = vec2(w * cols as f32 + GAP * (cols - 1) as f32, size.y * rows as f32 + GAP * (rows - 1) as f32);
        let origin = area.center() - total / 2.0;
        let rects: Vec<Rect> = (0..n).map(|i| Rect::from_min_size(origin + vec2((i % cols) as f32 * (w + GAP), (i / cols) as f32 * (size.y + GAP)), size)).collect();
        for (i, rect) in rects.iter().enumerate() {
            let r = self.tile(ui, i, *rect, acts);
            if r.dragged() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                if let Some(p) = ui.ctx().pointer_latest_pos()
                    && let Some(j) = rects.iter().position(|x| x.contains(p)).filter(|j| *j != i)
                {
                    ui.painter().rect_stroke(rects[j], 6.0, Stroke::new(2.0, ACCENT), StrokeKind::Inside);
                }
            }
            if r.drag_stopped()
                && let Some(p) = ui.ctx().pointer_latest_pos()
                && let Some(j) = rects.iter().position(|x| x.contains(p)).filter(|j| *j != i)
            {
                acts.push(Act::Swap(self.cams[i].cfg.id, self.cams[j].cfg.id));
            }
        }
    }

    fn live_bar(&mut self, ui: &mut Ui, acts: &mut Vec<Act>) {
        ui.horizontal(|ui| {
            ui.heading("Live");
            let (on, n) = (self.cams.iter().filter(|c| c.online()).count(), self.cams.len());
            let rec = self.cams.iter().filter(|c| c.recording()).count();
            ui.add_space(6.0);
            let (dot, text) = if on == n { (GREEN, format!("All {n} online")) } else { (RED, format!("{on} of {n} online")) };
            ui.colored_label(dot, "●");
            ui.label(dim(text));
            if rec > 0 {
                ui.colored_label(RED, "●");
                ui.label(dim(format!("{rec} recording")));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if icon(ui, ph::CORNERS_OUT, "Full screen (F11)", None).clicked() {
                    let ctx = ui.ctx().clone();
                    self.set_fullscreen(true, &ctx);
                }
                if icon(ui, ph::CAMERA, "Take a snapshot of every camera", None).clicked() {
                    acts.extend(self.cams.iter().filter(|c| c.online()).map(|c| Act::Snapshot(c.cfg.id)));
                }
                let any = self.cams.iter().any(|c| c.rec.0.manual.load(Relaxed));
                let tip = if any { "Stop recording every camera" } else { "Record every camera" };
                if icon(ui, if any { ph::STOP_CIRCLE } else { ph::RECORD }, tip, any.then_some(RED)).clicked() {
                    acts.extend(self.cams.iter().filter(|c| c.rec.0.manual.load(Relaxed) == any).map(|c| Act::ToggleRecord(c.cfg.id)));
                }
                ui.add_space(6.0);
                if segmented(ui, &mut self.cfg.columns, &[(0, "Auto"), (1, "1"), (2, "2"), (3, "3")]) {
                    acts.push(Act::Save);
                }
            });
        });
    }

    fn tile(&mut self, ui: &mut Ui, i: usize, rect: Rect, acts: &mut Vec<Act>) -> egui::Response {
        let fill = self.cfg.fill_tiles;
        let c = &self.cams[i];
        let id = c.cfg.id;
        let r = ui.interact(rect, Id::unique(("tile", id)), Sense::click_and_drag());
        r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("Open {}", c.cfg.name)));
        ui.painter().rect_filled(rect, 6.0, Color32::BLACK);
        let status = c.sub.status();
        if let Some(t) = &c.small.tex {
            picture(ui, rect, t, fill, (1.0, vec2(0.5, 0.5)), if status == Status::Live { Color32::WHITE } else { Color32::from_gray(70) });
        }
        if status != Status::Live {
            problem(ui, rect, c, &status, acts);
        }
        label(ui, rect, c, &status);
        if c.cfg.motion && status == Status::Live && c.sub.moving(Duration::from_secs(4)) {
            ui.painter().rect_stroke(rect, 6.0, Stroke::new(2.0, ACCENT), StrokeKind::Inside);
        }
        // Tools appear only under the pointer, to keep the picture clear.
        if ui.rect_contains_pointer(rect) && !r.dragged() && status == Status::Live {
            let manual = c.rec.0.manual.load(Relaxed);
            let spots = [
                (ph::CAMERA, "Snapshot", None),
                (if manual { ph::STOP_CIRCLE } else { ph::RECORD }, if manual { "Stop recording" } else { "Record" }, manual.then_some(RED)),
            ];
            for (k, (g, tip, on)) in spots.into_iter().enumerate() {
                let b = Rect::from_min_size(pos2(rect.right() - 42.0 - k as f32 * 38.0, rect.top() + 8.0), egui::Vec2::splat(34.0));
                if icon_at(ui, b, Id::unique(("tool", id, k)), g, tip, on).clicked() {
                    acts.push(if k == 0 { Act::Snapshot(id) } else { Act::ToggleRecord(id) });
                }
            }
        }
        if r.has_focus() {
            ui.painter().rect_stroke(rect, 6.0, Stroke::new(2.0, TEXT), StrokeKind::Inside);
        }
        if r.clicked() {
            acts.push(Act::Open(Some(id)));
        }
        r
    }

    fn single(&mut self, ui: &mut Ui, i: usize, acts: &mut Vec<Act>) {
        let id = self.cams[i].cfg.id;
        if !self.fullscreen {
            ui.horizontal(|ui| {
                if icon(ui, ph::ARROW_LEFT, "Back to all cameras (Esc)", None).clicked() {
                    acts.push(Act::Open(None));
                }
                ui.heading(&self.cams[i].cfg.name);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if icon(ui, ph::CORNERS_OUT, "Full screen (F11)", None).clicked() {
                        let ctx = ui.ctx().clone();
                        self.set_fullscreen(true, &ctx);
                    }
                    for c in self.cams.iter().rev() {
                        let on = c.cfg.id == id;
                        let (rect, r) = ui.allocate_exact_size(vec2(60.0, 34.0), Sense::click());
                        ui.painter().rect_filled(rect, 5.0, Color32::BLACK);
                        if let Some(t) = &c.small.tex {
                            picture(ui, rect, t, true, (1.0, vec2(0.5, 0.5)), if on || r.hovered() { Color32::WHITE } else { Color32::from_gray(130) });
                        }
                        if on {
                            ui.painter().rect_stroke(rect, 5.0, Stroke::new(2.0, ACCENT), StrokeKind::Outside);
                        }
                        r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &c.cfg.name));
                        if r.on_hover_text(&c.cfg.name).clicked() {
                            acts.push(Act::Open(Some(c.cfg.id)));
                        }
                    }
                });
            });
            ui.add_space(8.0);
        }
        let mut area = ui.available_rect_before_wrap();
        if !self.fullscreen {
            let side = Rect::from_min_max(pos2(area.right() - 236.0, area.top()), area.max);
            area.max.x -= 256.0;
            ui.scope_builder(egui::UiBuilder::new().max_rect(side), |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| self.side(ui, i, acts));
            });
        }
        self.big_picture(ui, i, area, acts);
    }

    fn big_picture(&mut self, ui: &mut Ui, i: usize, area: Rect, acts: &mut Vec<Act>) {
        let zoom = &mut self.zoom;
        let c = &self.cams[i];
        let r = ui.interact(area, Id::unique("big"), Sense::click_and_drag());
        ui.painter().rect_filled(area, 6.0, Color32::BLACK);
        let main = c.main.as_ref().map(|m| m.status());
        let status = match main {
            Some(Status::Live) => Status::Live,
            _ => c.sub.status(),
        };
        // The small stream fills in until full quality arrives.
        let tex = c.big.tex.as_ref().filter(|_| main == Some(Status::Live)).or(c.small.tex.as_ref());
        if let Some(t) = tex {
            let shown = picture(ui, area, t, false, *zoom, if status == Status::Live { Color32::WHITE } else { Color32::from_gray(70) });
            if r.hovered() {
                let wheel = ui.input(|i| i.smooth_scroll_delta().y);
                if wheel != 0.0 && let Some(p) = r.hover_pos() {
                    let old = zoom.0;
                    zoom.0 = (old * (wheel * 0.004).exp()).clamp(1.0, 8.0);
                    let rel = ((p - shown.center()) / shown.size()).clamp(egui::Vec2::splat(-0.5), egui::Vec2::splat(0.5));
                    zoom.1 += rel / old - rel / zoom.0; // keep the point under the cursor
                }
            }
            zoom.1 -= r.drag_delta() / shown.size() / zoom.0;
            let half = 0.5 / zoom.0;
            zoom.1 = zoom.1.clamp(egui::Vec2::splat(half), egui::Vec2::splat(1.0 - half));
            if zoom.0 > 1.0 && r.hovered() {
                ui.ctx().set_cursor_icon(if r.dragged() { egui::CursorIcon::Grabbing } else { egui::CursorIcon::Grab });
            }
        }
        if r.double_clicked() {
            *zoom = (1.0, vec2(0.5, 0.5));
        }
        if status != Status::Live {
            problem(ui, area, c, &status, acts);
        }
        if self.fullscreen {
            label(ui, area, c, &status);
        }
        let note = if zoom.0 > 1.01 {
            Some(format!("{:.1}×  double-click to reset", zoom.0))
        } else if status == Status::Live && main.is_some_and(|m| m != Status::Live) {
            Some("Loading full quality".into())
        } else {
            None
        };
        if let Some(n) = note {
            pill(ui, area.left_top() + vec2(12.0, 12.0), &n, TEXT);
        }
    }

    fn side(&mut self, ui: &mut Ui, i: usize, acts: &mut Vec<Act>) {
        ui.set_width(228.0);
        let c = &self.cams[i];
        let id = c.cfg.id;
        let live = c.online();
        let manual = c.rec.0.manual.load(Relaxed);
        ui.spacing_mut().item_spacing.y = 8.0;
        let (g, t, k) = if manual { (ph::STOP_CIRCLE, "Stop recording", Look::Danger) } else { (ph::RECORD, "Record", Look::Primary) };
        if button(ui, g, t, k).on_hover_text("R").clicked() {
            acts.push(Act::ToggleRecord(id));
        }
        ui.horizontal(|ui| {
            if ui.add_enabled_ui(live, |ui| button(ui, ph::CAMERA, "Snapshot", Look::Plain)).inner.on_hover_text("S").clicked() {
                acts.push(Act::Snapshot(id));
            }
            let on = self.listen.as_ref().is_some_and(|l| l.0 == id);
            if button(ui, if on { ph::SPEAKER_HIGH } else { ph::SPEAKER_SLASH }, if on { "Mute" } else { "Listen" }, Look::Plain).clicked() {
                acts.push(Act::Listen(id));
            }
        });
        if c.cfg.ptz {
            ui.add_space(8.0);
            ui.label(title("Move camera"));
            pad(ui, id, acts);
            if let Some((_, list)) = self.presets.as_ref().filter(|p| p.0 == id && !p.1.is_empty()) {
                ui.horizontal_wrapped(|ui| {
                    for (token, name) in list {
                        if ui.button(name).clicked() {
                            acts.push(Act::Ptz(id, Move::Preset(token.clone())));
                        }
                    }
                });
            }
        }
        ui.add_space(8.0);
        ui.label(title("Connection"));
        let row = |ui: &mut Ui, k: &str, v: String, warn: bool| {
            ui.horizontal(|ui| {
                ui.label(dim(k));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(egui::RichText::new(v).size(13.0).color(if warn { RED } else { TEXT }));
                });
            });
        };
        ui.scope(|ui| {
            ui.spacing_mut().interact_size.y = 20.0;
            ui.spacing_mut().item_spacing.y = 4.0;
            let since = c.sub.live_since.lock().unwrap().map(|t| t.elapsed().as_secs());
            row(ui, "Online for", since.map_or("Offline".into(), span), since.is_none());
            let m = c.main.as_ref().filter(|m| m.status() == Status::Live);
            let tex = m.and(c.big.tex.as_ref()).or(c.small.tex.as_ref());
            if let Some(t) = tex {
                row(ui, "Picture", format!("{} × {}", t.resolution()[0], t.resolution()[1]), false);
            }
            let fps = m.unwrap_or(&c.sub).fps.load(Relaxed);
            row(ui, "Frames per second", if fps == 0 { "–".into() } else { fps.to_string() }, false);
            let ms = c.net.0.ms.load(Relaxed);
            row(ui, "Network response", if ms == 0 { "–".into() } else { format!("{ms} ms") }, ms > 150);
            let (sent, lost) = (c.net.0.sent.load(Relaxed), c.net.0.lost.load(Relaxed));
            row(ui, "Checks missed", format!("{lost} of {sent}"), lost * 20 > sent);
            let d = c.sub.drops.load(Relaxed);
            row(ui, "Drops since start", d.to_string(), d > 0);
            row(ui, "Address", c.cfg.host.clone(), false);
        });
        if let Some(t) = verdict(c) {
            ui.add(egui::Label::new(dim(t)).wrap());
        }
        ui.add_space(4.0);
        if button(ui, ph::SLIDERS_HORIZONTAL, "Camera settings", Look::Plain).clicked() {
            acts.push(Act::Edit(id));
        }
    }
}

/// Plain-language diagnosis, only when there is something to say.
fn verdict(c: &Cam) -> Option<&'static str> {
    let (sent, lost, ms) = (c.net.0.sent.load(Relaxed), c.net.0.lost.load(Relaxed), c.net.0.ms.load(Relaxed));
    let drops = c.sub.drops.load(Relaxed);
    if sent >= 6 && (lost * 20 > sent || ms > 150) {
        Some("The network to this camera is weak. Move it closer to the Wi-Fi, or use a cable.")
    } else if drops >= 3 && lost == 0 {
        Some("The network is fine but the video keeps stopping. Restart the camera, or close other apps that use it.")
    } else {
        None
    }
}

fn pad(ui: &mut Ui, id: u64, acts: &mut Vec<Act>) {
    let (area, _) = ui.allocate_exact_size(vec2(228.0, 118.0), Sense::hover());
    let c = area.left_center() + vec2(59.0, 0.0);
    let s = 0.5;
    let z = area.left_center() + vec2(164.0, 0.0);
    for (k, (at, g, tip, x, y, zoom)) in [
        (c + vec2(0.0, -40.0), ph::CARET_UP, "Up", 0.0, s, 0.0),
        (c + vec2(0.0, 40.0), ph::CARET_DOWN, "Down", 0.0, -s, 0.0),
        (c + vec2(-40.0, 0.0), ph::CARET_LEFT, "Left", -s, 0.0, 0.0),
        (c + vec2(40.0, 0.0), ph::CARET_RIGHT, "Right", s, 0.0, 0.0),
        (z + vec2(0.0, -21.0), ph::MAGNIFYING_GLASS_PLUS, "Zoom in", 0.0, 0.0, s),
        (z + vec2(0.0, 21.0), ph::MAGNIFYING_GLASS_MINUS, "Zoom out", 0.0, 0.0, -s),
    ]
    .into_iter()
    .enumerate()
    {
        let rect = Rect::from_center_size(at, egui::Vec2::splat(38.0));
        let wid = Id::unique(("ptz", id, k));
        let r = ui.interact(rect, wid, Sense::click_and_drag());
        r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tip));
        // Moves while held, stops on release.
        let down = r.is_pointer_button_down_on();
        let was = ui.data(|d| d.get_temp::<bool>(wid).unwrap_or(false));
        if down != was {
            ui.data_mut(|d| d.insert_temp(wid, down));
            acts.push(Act::Ptz(id, if down { Move::Go { x, y, zoom } } else { Move::Stop }));
        }
        ui.painter().rect_filled(rect, 8.0, if down { ACCENT } else if r.hovered() { HOVER } else { RAISED });
        ui.painter().text(rect.center(), Align2::CENTER_CENTER, g, font(17.0), if down { ON_ACCENT } else { TEXT });
        r.on_hover_text(tip);
    }
}

fn pill(ui: &Ui, at: egui::Pos2, text: &str, ink: Color32) -> Rect {
    let g = ui.painter().layout_no_wrap(text.into(), strong(12.5), ink);
    let rect = Rect::from_min_size(at, g.size() + vec2(18.0, 10.0));
    ui.painter().rect_filled(rect, rect.height() / 2.0, Color32::from_black_alpha(165));
    ui.painter().galley(rect.center() - g.size() / 2.0, g, ink);
    rect
}

fn label(ui: &Ui, rect: Rect, c: &Cam, status: &Status) {
    let live = *status == Status::Live;
    let p = pill(ui, pos2(rect.left() + 10.0, rect.bottom() - 37.0), &format!("     {}", c.cfg.name), TEXT);
    ui.painter().circle_filled(pos2(p.left() + 14.0, p.center().y), 4.0, if live { GREEN } else { RED });
    if c.recording() {
        let since = c.rec.0.since.lock().unwrap().map_or(0, |t| t.elapsed().as_secs());
        let q = pill(ui, pos2(rect.left() + 10.0, rect.top() + 10.0), &format!("     REC  {:02}:{:02}", since / 60, since % 60), TEXT);
        ui.painter().circle_filled(pos2(q.left() + 14.0, q.center().y), 4.0, RED);
    }
}

fn problem(ui: &mut Ui, rect: Rect, c: &Cam, s: &Status, acts: &mut Vec<Act>) {
    let (glyph, head, body) = match s {
        Status::Connecting => (ph::CIRCLE_NOTCH, "Connecting".to_string(), String::new()),
        Status::Denied => (ph::LOCK_KEY, "Wrong user name or password".into(), "Not retrying, so the camera does not lock you out".into()),
        Status::Lost(why) => (ph::WIFI_SLASH, "Reconnecting".into(), why.clone()),
        Status::Live => return,
    };
    let mid = rect.center() - vec2(0.0, 14.0);
    ui.painter().text(mid - vec2(0.0, 26.0), Align2::CENTER_CENTER, glyph, font(26.0), DIM);
    ui.painter().text(mid + vec2(0.0, 4.0), Align2::CENTER_CENTER, head, strong(15.0), TEXT);
    if !body.is_empty() {
        let g = ui.painter().layout(body, font(13.0), DIM, (rect.width() - 40.0).max(80.0));
        ui.painter().galley(pos2(rect.center().x - g.size().x / 2.0, mid.y + 17.0), g, DIM);
    }
    if *s == Status::Denied {
        let b = Rect::from_center_size(mid + vec2(0.0, 62.0), vec2(170.0, 34.0));
        ui.scope_builder(egui::UiBuilder::new().max_rect(b).layout(egui::Layout::top_down(egui::Align::Center)), |ui| {
            if button(ui, "", "Enter the password", Look::Primary).clicked() {
                acts.push(Act::Edit(c.cfg.id));
            }
        });
    }
}

fn empty(ui: &mut Ui, acts: &mut Vec<Act>) {
    ui.vertical_centered(|ui| {
        ui.add_space(ui.available_height() * 0.32);
        ui.label(egui::RichText::new(ph::SECURITY_CAMERA).size(46.0).color(ACCENT));
        ui.heading("No cameras yet");
        ui.label(dim("WatchTower looks for the cameras on this network. Have their password ready."));
        ui.add_space(8.0);
        if button(ui, ph::MAGNIFYING_GLASS, "Find my cameras", Look::Primary).clicked() {
            acts.push(Act::Add);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_picks_sensible_columns() {
        let wide = vec2(1600.0, 900.0);
        assert_eq!([1, 2, 4, 6, 9].map(|n| best_columns(n, wide)), [1, 2, 2, 3, 3]);
        assert_eq!(best_columns(4, vec2(500.0, 1500.0)), 1);
    }
}
