//! Activity, Cameras and Settings.
use crate::app::{Act, App, Msg};
use crate::events::Kind;
use crate::stream::Status;
use crate::theme::*;
use crate::proc;
use egui::{vec2, Align, Layout, Sense, Ui};
use egui_phosphor::regular as ph;
use std::sync::atomic::Ordering::Relaxed;

fn card<R>(ui: &mut Ui, f: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::new().fill(PANEL).corner_radius(10).inner_margin(egui::Margin::symmetric(18, 14)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        f(ui)
    }).inner
}

fn row(ui: &mut Ui, name: &str, help: &str, f: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.set_width((ui.available_width() - 300.0).max(200.0));
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.label(name);
            if !help.is_empty() {
                ui.add(egui::Label::new(dim(help)).wrap());
            }
        });
        ui.with_layout(Layout::right_to_left(Align::Center), f);
    });
}

impl App {
    pub fn activity(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.heading("Activity");
            ui.add_space(8.0);
            let name = |id: Option<u64>| id.and_then(|i| self.cfg.cameras.iter().find(|c| c.id == i)).map_or("All cameras".to_string(), |c| c.name.clone());
            egui::ComboBox::from_id_salt("act-cam").width(170.0).selected_text(name(self.filter)).show_ui(ui, |ui| {
                ui.selectable_value(&mut self.filter, None, "All cameras");
                for c in &self.cfg.cameras {
                    ui.selectable_value(&mut self.filter, Some(c.id), &c.name);
                }
            });
        });
        ui.add_space(8.0);
        let only = self.filter;
        let list = self.log.recent(self.log.len(), |e| only.is_none_or(|i| e.cam == i));
        if list.is_empty() {
            ui.label(dim("Drops, movement and recordings are listed here as they happen."));
            return;
        }
        egui::ScrollArea::vertical().auto_shrink(false).show_rows(ui, 34.0, list.len(), |ui, range| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for e in &list[range] {
                let (glyph, c) = match e.kind {
                    Kind::Online => (ph::WIFI_HIGH, GREEN),
                    Kind::Offline => (ph::WIFI_SLASH, RED),
                    Kind::Motion => (ph::PERSON_SIMPLE_WALK, ACCENT),
                    Kind::Recording => (ph::RECORD, DIM),
                    Kind::Saved => (ph::CHECK, DIM),
                    Kind::Problem => (ph::WARNING, RED),
                };
                let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 42.0), Sense::hover());
                let y = rect.center().y;
                let p = ui.painter().with_clip_rect(rect);
                p.line_segment([rect.left_bottom(), rect.right_bottom()], (1.0, LINE));
                p.text(egui::pos2(rect.left() + 14.0, y), egui::Align2::CENTER_CENTER, glyph, font(17.0), c);
                p.text(egui::pos2(rect.left() + 38.0, y), egui::Align2::LEFT_CENTER, &e.camera, strong(13.5), TEXT);
                p.text(egui::pos2(rect.left() + 210.0, y), egui::Align2::LEFT_CENTER, &e.text, font(13.5), TEXT);
                let today = e.at.date_naive() == chrono::Local::now().date_naive();
                p.text(egui::pos2(rect.right() - 8.0, y), egui::Align2::RIGHT_CENTER, e.at.format(if today { "%H:%M:%S" } else { "%-d %b  %H:%M:%S" }), font(13.0), DIM);
            }
        });
    }

    pub fn cameras(&mut self, ui: &mut Ui, acts: &mut Vec<Act>) {
        ui.horizontal(|ui| {
            ui.heading("Cameras");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if button(ui, ph::PLUS, "Add camera", Look::Primary).clicked() {
                    acts.push(Act::Add);
                }
            });
        });
        ui.add_space(8.0);
        if self.cams.is_empty() {
            ui.label(dim("No cameras yet."));
        }
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            for c in &self.cams {
                card(ui, |ui| {
                    ui.horizontal(|ui| {
                        let (rect, _) = ui.allocate_exact_size(vec2(112.0, 63.0), Sense::hover());
                        ui.painter().rect_filled(rect, 6.0, egui::Color32::BLACK);
                        if let Some(t) = &c.small.tex {
                            crate::app::picture(ui, rect, t, true, (1.0, vec2(0.5, 0.5)), egui::Color32::WHITE);
                        }
                        ui.add_space(6.0);
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 3.0;
                            ui.add_space(3.0);
                            ui.label(title(&c.cfg.name));
                            let model = if c.cfg.model.is_empty() { String::new() } else { format!("  ·  {}", c.cfg.model) };
                            ui.label(dim(format!("{}{model}", c.cfg.host)));
                            let (col, t) = match c.sub.status() {
                                Status::Live => (GREEN, format!("Online  ·  {} ms", c.net.0.ms.load(Relaxed))),
                                Status::Connecting => (DIM, "Connecting".into()),
                                Status::Denied => (RED, crate::stream::DENIED.into()),
                                Status::Lost(w) => (RED, w),
                            };
                            ui.label(egui::RichText::new(t).size(13.0).color(col));
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if icon(ui, ph::TRASH, "Remove camera", None).clicked() {
                                self.confirm = Some(c.cfg.id);
                            }
                            if icon(ui, ph::PENCIL_SIMPLE, "Change settings", None).clicked() {
                                acts.push(Act::Edit(c.cfg.id));
                            }
                            if icon(ui, ph::ARROWS_CLOCKWISE, "Reconnect", None).clicked() {
                                acts.push(if c.sub.status() == Status::Live { Act::Restart(c.cfg.id) } else { Act::Retry(c.cfg.id) });
                            }
                            ui.add_space(8.0);
                            ui.label(dim(c.cfg.record.summary()));
                        });
                    });
                });
            }
        });
    }

    pub fn settings(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        ui.heading("Settings");
        ui.add_space(8.0);
        let before = self.cfg.clone();
        let mut restart = false;
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.set_max_width(820.0);
            ui.spacing_mut().item_spacing.y = 14.0;
            let choose = |rec: bool, from: std::path::PathBuf| {
                let (tx, ctx) = (self.tx.clone(), ctx.clone());
                std::thread::spawn(move || {
                    if let Some(p) = rfd::FileDialog::new().set_directory(from).pick_folder() {
                        let _ = tx.send(Msg::Folder(rec, p));
                        ctx.request_repaint();
                    }
                });
            };
            card(ui, |ui| {
                ui.label(title("Storage"));
                row(ui, "Recordings folder", &self.cfg.storage.display().to_string(), |ui| {
                    if button(ui, "", "Change", Look::Plain).clicked() {
                        choose(true, self.cfg.storage.clone());
                    }
                    if button(ui, "", "Open", Look::Plain).clicked() {
                        proc::open_folder(&self.cfg.storage);
                    }
                });
                row(ui, "Snapshots folder", &self.cfg.snapshots.display().to_string(), |ui| {
                    if button(ui, "", "Change", Look::Plain).clicked() {
                        choose(false, self.cfg.snapshots.clone());
                    }
                    if button(ui, "", "Open", Look::Plain).clicked() {
                        proc::open_folder(&self.cfg.snapshots);
                    }
                });
                let free = proc::free_bytes(&self.cfg.storage).map(|f| format!(", {} free on the disk", bytes(f))).unwrap_or_default();
                row(ui, "Use at most", &format!("{} used now{free}. The oldest recordings are removed first.", bytes(self.used)), |ui| {
                    ui.add(egui::DragValue::new(&mut self.cfg.max_gb).range(5..=20000).speed(2).suffix(" GB"));
                });
                row(ui, "Keep for", "Older recordings are removed.", |ui| {
                    ui.add(egui::DragValue::new(&mut self.cfg.max_days).range(1..=365).speed(0.2).suffix(" days"));
                });
                row(ui, "Length of each file", "", |ui| {
                    if segmented(ui, &mut self.cfg.segment_minutes, &[(5, "5 min"), (10, "10 min"), (30, "30 min"), (60, "1 hour")]) {
                        restart = true;
                    }
                });
            });
            card(ui, |ui| {
                ui.label(title("Picture"));
                row(ui, "Use the graphics card", "Makes full quality lighter on the processor. Turn off if the picture looks wrong.", |ui| {
                    toggle(ui, &mut self.cfg.hw_decode, "Use the graphics card");
                });
                row(ui, "Fill the tiles", "Crops the edges of cameras that are not widescreen.", |ui| {
                    toggle(ui, &mut self.cfg.fill_tiles, "Fill the tiles");
                });
            });
            card(ui, |ui| {
                ui.label(title("Computer"));
                use crate::update::State;
                let mine = concat!("WatchTower ", env!("CARGO_PKG_VERSION"));
                let (name, help) = match &self.update {
                    State::Idle => (mine.to_string(), "Look for a newer version.".to_string()),
                    State::Checking => (mine.into(), "Looking for a newer version.".into()),
                    State::Current => (mine.into(), "You have the newest version.".into()),
                    State::Available(r) => (format!("WatchTower {} is available", r.version), "WatchTower closes, updates and opens again. Recording pauses for about a minute.".into()),
                    State::Downloading(p) => ("Downloading the update".into(), format!("{p}% done")),
                    State::Installing => ("Installing the update".into(), "WatchTower opens again by itself.".into()),
                    State::Failed(e) => (mine.into(), format!("{e}.")),
                };
                row(ui, &name, &help, |ui| match self.update.clone() {
                    State::Checking | State::Downloading(_) | State::Installing => {
                        ui.spinner();
                    }
                    State::Available(r) => {
                        if button(ui, "", "Update now", Look::Primary).clicked() {
                            self.update_now(r, &ctx);
                        }
                    }
                    _ => {
                        if button(ui, "", "Check for updates", Look::Plain).clicked() {
                            self.check_for_updates(&ctx);
                        }
                    }
                });
                row(ui, "Start with Windows", "Opens WatchTower when you sign in.", |ui| {
                    if toggle(ui, &mut self.autostart, "Start with Windows").changed() {
                        proc::set_autostart(self.autostart);
                        self.autostart = proc::autostart_enabled();
                    }
                });
            });
            card(ui, |ui| {
                ui.label(title("Keyboard"));
                for (k, t) in [("1 to 9", "Open a camera"), ("← →", "Previous or next camera"), ("Esc", "Back to all cameras"), ("S", "Snapshot of the open camera"), ("R", "Record the open camera"), ("F11", "Full screen"), ("Space", "Play or pause a recording")] {
                    let (rect, _) = ui.allocate_exact_size(vec2(400.0, 18.0), Sense::hover());
                    ui.painter().text(rect.left_center(), egui::Align2::LEFT_CENTER, k, strong(13.0), TEXT);
                    ui.painter().text(rect.left_center() + vec2(90.0, 0.0), egui::Align2::LEFT_CENTER, t, font(13.0), DIM);
                }
            });
        });
        if self.cfg != before {
            self.save();
        }
        if restart {
            self.restart_all(&ctx);
        }
    }
}
