//! Adding a camera or changing one.
use crate::app::{App, Msg};
use crate::config::{strip_login, Camera, RecordMode};
use crate::theme::*;
use crate::{onvif, stream};
use egui::{vec2, Sense, TextureHandle};
use egui_phosphor::regular as ph;

/// One camera of a recorder.
pub struct Source {
    pub cam: Camera,
    pub on: bool,
    problem: Option<String>,
    tex: Option<TextureHandle>,
}

fn texture(ctx: &egui::Context, name: String, png: &[u8]) -> Option<TextureHandle> {
    let i = image::load_from_memory(png).ok()?.to_rgb8();
    let size = [i.width() as usize, i.height() as usize];
    Some(ctx.load_texture(name, egui::ColorImage::from_rgb(size, &i), Default::default()))
}

pub struct CameraDialog {
    /// Filled when the address turned out to be a recorder.
    pub sources: Vec<Source>,
    pub cam: Camera,
    pub found: Vec<onvif::Found>,
    pub searching: bool,
    pub testing: bool,
    pub error: Option<String>,
    preview: Option<TextureHandle>,
    focus_name: bool,
    /// Connection details as last proven to work.
    pub proven: Option<(String, String, String, String, String)>,
}

fn key(c: &Camera) -> (String, String, String, String, String) {
    (c.host.clone(), c.user.clone(), c.password.clone(), c.main_url.clone(), c.sub_url.clone())
}

impl CameraDialog {
    pub fn add() -> Self {
        Self { sources: vec![], cam: Camera::default(), found: vec![], searching: false, testing: false, error: None, preview: None, focus_name: false, proven: None }
    }
    pub fn edit(c: &Camera) -> Self {
        Self { cam: c.clone(), proven: Some(key(c)), ..Self::add() }
    }
    pub fn tested(&mut self, host: String, r: Result<Vec<onvif::Tried>, String>, have: &[String], ctx: &egui::Context) {
        self.testing = false;
        if host != self.cam.host {
            return; // the person moved on to another camera
        }
        match r {
            Ok(list) if list.len() > 1 && self.cam.id == 0 => {
                self.error = None;
                self.sources = list
                    .into_iter()
                    .enumerate()
                    .map(|(i, (mut cam, r))| {
                        cam.name = format!("Camera {}", i + 1);
                        let tex = r.as_ref().ok().and_then(|png| texture(ctx, format!("source-{i}"), png));
                        let problem = if have.contains(&cam.main_url) { Some("Already added".into()) } else { r.err().map(|e| format!("No picture. {e}")) };
                        Source { cam, on: problem.is_none(), problem, tex }
                    })
                    .collect();
            }
            // Changing one camera of a recorder keeps its own addresses.
            Ok(list) => {
                let Some((c, r)) = list.into_iter().find(|t| t.1.is_ok()) else { return };
                let name = std::mem::take(&mut self.cam.name);
                self.cam = c;
                self.cam.name = name;
                self.proven = Some(key(&self.cam));
                self.error = None;
                self.focus_name = true;
                self.preview = r.ok().and_then(|png| texture(ctx, "preview".into(), &png));
            }
            Err(e) => {
                self.proven = None;
                self.error = Some(e);
            }
        }
    }

    fn list_sources(&mut self, ui: &mut egui::Ui) {
        ui.label(dim(format!("{} cameras share this address. Choose the ones to add and name them.", self.sources.len())));
        for s in &mut self.sources {
            egui::Frame::new().fill(RAISED).corner_radius(8).inner_margin(10).show(ui, |ui| {
                ui.allocate_ui_with_layout(vec2(ui.available_width(), 63.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.set_min_size(vec2(ui.available_width(), 63.0));
                    if s.problem.is_none() {
                        toggle(ui, &mut s.on, &format!("Add {}", s.cam.name));
                    }
                    let (rect, _) = ui.allocate_exact_size(vec2(112.0, 63.0), Sense::hover());
                    ui.painter().rect_filled(rect, 6.0, egui::Color32::BLACK);
                    if let Some(t) = &s.tex {
                        crate::app::picture(ui, rect, t, true, (1.0, vec2(0.5, 0.5)), egui::Color32::WHITE);
                    }
                    match &s.problem {
                        Some(p) => ui.add(egui::Label::new(dim(format!("{}: {p}", s.cam.name))).wrap()),
                        None => ui.add(egui::TextEdit::singleline(&mut s.cam.name).margin(vec2(10.0, 8.0)).desired_width(f32::INFINITY)),
                    };
                });
            });
        }
        if self.sources.iter().any(|s| s.tex.is_none()) {
            copy_details(ui);
        }
    }
}

/// For asking for help: what was tried and how the camera answered, without the login.
fn copy_details(ui: &mut egui::Ui) {
    let id = egui::Id::unique("details-copied");
    let copied = ui.data(|d| d.get_temp::<std::time::Instant>(id)).is_some_and(|t| t.elapsed().as_secs() < 3);
    ui.horizontal(|ui| {
        if button(ui, ph::COPY, if copied { "Copied" } else { "Copy details" }, Look::Plain).clicked() {
            ui.ctx().copy_text(onvif::details());
            ui.data_mut(|d| d.insert_temp(id, std::time::Instant::now()));
            ui.ctx().request_repaint_after(std::time::Duration::from_secs(3));
        }
        ui.label(dim("What the camera answered. Your password is not included."));
    });
}

impl App {
    pub fn camera_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.dialog.take() else { return };
        let new = d.cam.id == 0;
        let (mut close, mut save, mut search, mut test) = (false, false, false, false);
        let known: Vec<String> = self.cfg.cameras.iter().map(|c| c.host.clone()).collect();
        let m = egui::Modal::new(egui::Id::unique("camera")).frame(egui::Frame::new().fill(PANEL).stroke((1.0, LINE)).corner_radius(12).inner_margin(24)).show(ctx, |ui| {
            ui.set_width(520.0);
            ui.heading(if new { "Add a camera" } else { "Camera settings" });
            egui::ScrollArea::vertical().max_height(ctx.content_rect().height() - 230.0).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 12.0;
                if !d.sources.is_empty() {
                    return d.list_sources(ui);
                }
                // Once connected, the list makes room for the name and recording choices.
                if new && d.proven.is_none() {
                    ui.horizontal(|ui| {
                        if d.searching {
                            ui.spinner();
                            ui.label(dim("Looking for cameras on this network"));
                        } else {
                            let n = d.found.len();
                            ui.label(dim(match n {
                                0 => "No cameras found. Check that this computer uses the same network, or type the address below.".into(),
                                1 => "1 camera found".to_string(),
                                _ => format!("{n} cameras found. Choose one."),
                            }));
                            if icon(ui, ph::ARROWS_CLOCKWISE, "Search again", None).clicked() {
                                search = true;
                            }
                        }
                    });
                    ui.spacing_mut().item_spacing.y = 4.0;
                    for f in d.found.clone() {
                        let sel = d.cam.host == f.ip;
                        let added = known.contains(&f.ip);
                        let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width() - 6.0, 42.0), Sense::click());
                        r.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, sel, format!("{} {}", f.name, f.ip)));
                        ui.painter().rect_filled(rect, 7.0, if sel || r.hovered() { HOVER } else { RAISED });
                        if sel {
                            ui.painter().rect_stroke(rect, 7.0, (1.5, ACCENT), egui::StrokeKind::Inside);
                        }
                        let y = rect.center().y;
                        ui.painter().text(egui::pos2(rect.left() + 14.0, y), egui::Align2::LEFT_CENTER, &f.name, font(14.0), if added { DIM } else { TEXT });
                        let right = if added { format!("{}  already added", f.ip) } else { f.ip.clone() };
                        ui.painter().text(egui::pos2(rect.right() - 14.0, y), egui::Align2::RIGHT_CENTER, right, font(13.0), DIM);
                        if r.clicked() {
                            let (user, password) = (d.cam.user.clone(), d.cam.password.clone());
                            d.cam = Camera { host: f.ip.clone(), http_port: f.http_port, user, password, ..Camera::default() };
                            (d.preview, d.error, d.proven) = (None, None, None);
                        }
                    }
                    ui.spacing_mut().item_spacing.y = 12.0;
                    ui.add_space(2.0);
                    let chosen = d.found.iter().find(|f| f.ip == d.cam.host).map_or("", |f| &f.name);
                    if chosen.contains("DS-7") || chosen.contains("DS-8") || chosen.contains("DS-9") {
                        ui.add(egui::Label::new(dim("This is a Hikvision recorder with its own cameras. Use the recorder's user name and password.")).wrap());
                    }
                    if chosen.starts_with("CS-") {
                        ui.add(egui::Label::new(dim("This is an EZVIZ camera. The user name is admin, and the password is the verification code on its label. If it refuses, turn on RTSP for it in the EZVIZ app.")).wrap());
                    }
                }
                if field(ui, "Camera address", &mut d.cam.host, "192.168.1.20", false).changed() {
                    d.cam.main_url.clear();
                    d.cam.sub_url.clear();
                    d.preview = None;
                }
                ui.columns(2, |c| {
                    field(&mut c[0], "User name", &mut d.cam.user, "admin", false);
                    field(&mut c[1], "Password", &mut d.cam.password, "", true);
                });
                if let Some(e) = &d.error {
                    ui.horizontal_wrapped(|ui| {
                        ui.colored_label(RED, ph::WARNING_CIRCLE);
                        ui.colored_label(RED, e);
                    });
                }
                if d.error.is_some() {
                    copy_details(ui);
                }
                if let Some(t) = &d.preview {
                    ui.add(egui::Image::new(t).max_width(260.0).corner_radius(6.0));
                    if !d.cam.model.is_empty() {
                        ui.label(dim(&d.cam.model));
                    }
                }
                if d.proven.is_some() {
                    let name = field(ui, "Name", &mut d.cam.name, "Front door", false);
                    if std::mem::take(&mut d.focus_name) {
                        name.request_focus();
                        name.scroll_to_me(None);
                    }
                    ui.label(dim("Record on this computer"));
                    segmented(ui, &mut d.cam.record, &[RecordMode::Off, RecordMode::Motion, RecordMode::Always].map(|m| (m, m.label())));
                    ui.horizontal(|ui| {
                        toggle(ui, &mut d.cam.motion, "Watch for movement");
                        ui.label("Watch for movement");
                    });
                    if d.cam.motion || d.cam.record == RecordMode::Motion {
                        ui.horizontal(|ui| {
                            ui.label(dim("Less sensitive"));
                            ui.add(egui::Slider::new(&mut d.cam.sensitivity, 0.0..=1.0).show_value(false));
                            ui.label(dim("More sensitive"));
                        });
                    }
                }
                ui.collapsing("Video addresses", |ui| {
                    ui.label(dim("Filled in automatically. Change these only if the camera needs special addresses."));
                    field(ui, "Full quality", &mut d.cam.main_url, "rtsp://192.168.1.20:554/unicast/c1/s0/live", false);
                    field(ui, "Small, for the grid", &mut d.cam.sub_url, "rtsp://192.168.1.20:554/unicast/c1/s1/live", false);
                    let mut port = d.cam.http_port.to_string();
                    if field(ui, "Web port", &mut port, "80", false).changed() {
                        d.cam.http_port = port.parse().unwrap_or(80);
                    }
                });
            });
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                let ok = d.proven.as_ref() == Some(&key(&d.cam));
                let picked = d.sources.iter().filter(|s| s.on).count();
                if !d.sources.is_empty() {
                    let label = if picked == 1 { "Add 1 camera".into() } else { format!("Add {picked} cameras") };
                    save = ui.add_enabled_ui(picked > 0, |ui| button(ui, "", &label, Look::Primary)).inner.clicked();
                } else if d.testing {
                    ui.spinner();
                    ui.label(dim("Connecting. On slow Wi-Fi this can take a minute or two."));
                } else if ok {
                    save = button(ui, "", if new { "Add camera" } else { "Save" }, Look::Primary).clicked();
                } else {
                    let ready = !d.cam.host.trim().is_empty() || !d.cam.main_url.trim().is_empty();
                    test = ui.add_enabled_ui(ready, |ui| button(ui, "", "Connect", Look::Primary)).inner.clicked();
                }
                if button(ui, "", "Cancel", Look::Plain).clicked() {
                    close = true;
                }
            });
        });
        if m.should_close() && !d.testing {
            close = true;
        }
        if test {
            d.testing = true;
            d.error = None;
            d.cam.host = d.cam.host.trim().to_string();
            // A full rtsp:// address also works, with or without a login inside.
            if d.cam.host.contains("://") {
                d.cam.main_url = std::mem::take(&mut d.cam.host);
            }
            for u in [&mut d.cam.main_url, &mut d.cam.sub_url] {
                let (clean, login) = strip_login(u);
                *u = clean;
                if let Some((user, pass)) = login {
                    (d.cam.user, d.cam.password) = (user, pass);
                }
            }
            if d.cam.host.is_empty() {
                d.cam.host = d.cam.stream_addr().map(|a| a.0).unwrap_or_default();
            }
            let (c, tx, ctx) = (d.cam.clone(), self.tx.clone(), ctx.clone());
            std::thread::spawn(move || {
                let r = if c.main_url.is_empty() { onvif::setup(&c) } else { onvif::test_picture(&c).map(|p| vec![(c.clone(), Ok(p))]) };
                let r = r.map_err(|e| if e == stream::DENIED { format!("{e}. After several wrong tries the camera may lock itself for a while.") } else { e });
                let _ = tx.send(Msg::Tested(c.host, r));
                ctx.request_repaint();
            });
        }
        if save && !d.sources.is_empty() {
            for s in d.sources.into_iter().filter(|s| s.on) {
                self.store(s.cam, ctx);
            }
            return;
        }
        if save {
            if d.cam.name.trim().is_empty() {
                d.cam.name = format!("Camera {}", if new { self.cfg.cameras.len() as u64 + 1 } else { d.cam.id });
            }
            self.store(d.cam, ctx);
            return;
        }
        if !close {
            self.dialog = Some(d);
            if search {
                self.search(ctx);
            }
        }
    }
}
