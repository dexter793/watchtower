//! Look and small controls shared by every screen.
use egui::{
    pos2, vec2, Align2, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Rect, Response, Sense, Stroke, StrokeKind, Ui, Vec2,
};
use std::sync::Arc;

pub const BG: Color32 = Color32::from_rgb(13, 14, 16);
pub const PANEL: Color32 = Color32::from_rgb(20, 22, 25);
pub const RAISED: Color32 = Color32::from_rgb(30, 33, 37);
pub const HOVER: Color32 = Color32::from_rgb(41, 45, 50);
pub const LINE: Color32 = Color32::from_rgb(38, 41, 46);
pub const TEXT: Color32 = Color32::from_rgb(236, 237, 238);
pub const DIM: Color32 = Color32::from_rgb(152, 159, 167);
pub const ACCENT: Color32 = Color32::from_rgb(242, 176, 76);
pub const ON_ACCENT: Color32 = Color32::from_rgb(28, 20, 6);
pub const RED: Color32 = Color32::from_rgb(235, 87, 87);
pub const GREEN: Color32 = Color32::from_rgb(88, 190, 118);

pub fn font(size: f32) -> FontId {
    FontId::proportional(size)
}
pub fn strong(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("strong".into()))
}

pub fn install(ctx: &egui::Context) {
    let mut f = FontDefinitions::default();
    let win = std::env::var("WINDIR").unwrap_or("C:\\Windows".into()) + "\\Fonts\\";
    let pick = |paths: &[String]| paths.iter().find_map(|p| std::fs::read(p).ok());
    let regular = pick(&[format!("{win}segoeui.ttf"), "/System/Library/Fonts/SFNS.ttf".into()]);
    let semibold = pick(&[format!("{win}seguisb.ttf"), "/System/Library/Fonts/SFNS.ttf".into()]);
    egui_phosphor::add_to_fonts(&mut f, egui_phosphor::Variant::Regular);
    let base = f.families[&FontFamily::Proportional].clone();
    for (key, data, family) in [("ui", regular, FontFamily::Proportional), ("ui-strong", semibold, FontFamily::Name("strong".into()))] {
        let mut list = base.clone();
        if let Some(d) = data {
            f.font_data.insert(key.into(), Arc::new(FontData::from_owned(d)));
            list.insert(0, key.into());
        }
        f.families.insert(family, list);
    }
    ctx.set_fonts(f);
    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(|s| {
        use egui::TextStyle::*;
        s.text_styles = [(Small, font(12.0)), (Body, font(14.0)), (Button, font(14.0)), (Heading, strong(20.0)), (Monospace, FontId::monospace(13.0))].into();
        s.spacing.item_spacing = vec2(8.0, 8.0);
        s.spacing.button_padding = vec2(12.0, 7.0);
        s.spacing.interact_size.y = 32.0;
        s.spacing.slider_width = 180.0;
        s.interaction.selectable_labels = false;
        let v = &mut s.visuals;
        v.panel_fill = BG;
        v.window_fill = PANEL;
        v.window_stroke = Stroke::new(1.0, LINE);
        v.window_corner_radius = CornerRadius::same(12);
        v.menu_corner_radius = CornerRadius::same(8);
        v.extreme_bg_color = Color32::from_rgb(11, 12, 13);
        v.override_text_color = Some(TEXT);
        v.selection.bg_fill = ACCENT.gamma_multiply(0.35);
        v.selection.stroke = Stroke::new(1.0, ACCENT);
        v.slider_trailing_fill = true;
        for (w, fill, line) in [
            (&mut v.widgets.noninteractive, PANEL, LINE),
            (&mut v.widgets.inactive, RAISED, LINE),
            (&mut v.widgets.hovered, HOVER, Color32::from_rgb(62, 67, 74)),
            (&mut v.widgets.active, HOVER, ACCENT),
            (&mut v.widgets.open, HOVER, LINE),
        ] {
            w.bg_fill = fill;
            w.weak_bg_fill = fill;
            w.bg_stroke = Stroke::new(1.0, line);
            w.corner_radius = CornerRadius::same(7);
            w.expansion = 0.0;
        }
    });
}

#[derive(Clone, Copy, PartialEq)]
pub enum Look {
    Primary,
    Plain,
    Danger,
}

pub fn button(ui: &mut Ui, icon: &str, text: &str, look: Look) -> Response {
    let label = if icon.is_empty() { text.to_string() } else { format!("{icon}  {text}") };
    let on = ui.is_enabled();
    let (fill, ink) = match look {
        Look::Primary => (ACCENT, ON_ACCENT),
        Look::Plain => (RAISED, TEXT),
        Look::Danger => (RED.gamma_multiply(0.18), RED),
    };
    let g = ui.painter().layout_no_wrap(label, strong(13.5), ink);
    let (rect, r) = ui.allocate_exact_size(vec2(g.size().x + 26.0, 34.0), Sense::click());
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, on, text));
    let fill = if r.hovered() && on { if look == Look::Plain { HOVER } else { fill.gamma_multiply(0.88) } } else { fill };
    let fill = if on { fill } else { fill.gamma_multiply(0.45) };
    ui.painter().rect_filled(rect, 7.0, fill);
    if r.has_focus() {
        ui.painter().rect_stroke(rect, 7.0, Stroke::new(1.5, TEXT), StrokeKind::Outside);
    }
    ui.painter().galley(rect.center() - g.size() / 2.0, g, ink);
    r
}

/// Square icon button with a tooltip.
pub fn icon(ui: &mut Ui, glyph: &str, tip: &str, on: Option<Color32>) -> Response {
    let (rect, r) = ui.allocate_exact_size(Vec2::splat(34.0), Sense::click());
    draw_icon(ui, rect, &r, glyph, on);
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tip));
    r.on_hover_text(tip)
}

pub fn icon_at(ui: &mut Ui, rect: Rect, id: egui::Id, glyph: &str, tip: &str, on: Option<Color32>) -> Response {
    let r = ui.interact(rect, id, Sense::click());
    ui.painter().rect_filled(rect, 7.0, Color32::from_black_alpha(150));
    draw_icon(ui, rect, &r, glyph, on);
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tip));
    r.on_hover_text(tip)
}

fn draw_icon(ui: &Ui, rect: Rect, r: &Response, glyph: &str, on: Option<Color32>) {
    if r.hovered() || r.has_focus() {
        ui.painter().rect_filled(rect, 7.0, HOVER);
    }
    let c = on.unwrap_or(if r.hovered() { TEXT } else { DIM });
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, glyph, font(18.0), c);
}

pub fn toggle(ui: &mut Ui, on: &mut bool, name: &str) -> Response {
    let (rect, mut r) = ui.allocate_exact_size(vec2(38.0, 22.0), Sense::click());
    if r.clicked() {
        *on = !*on;
        r.mark_changed();
    }
    r.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, *on, name));
    let t = ui.ctx().animate_bool_responsive(r.id, *on);
    ui.painter().rect_filled(rect, 11.0, if *on { ACCENT } else { HOVER });
    if r.has_focus() {
        ui.painter().rect_stroke(rect, 11.0, Stroke::new(1.5, TEXT), StrokeKind::Outside);
    }
    let x = egui::lerp(rect.left() + 11.0..=rect.right() - 11.0, t);
    ui.painter().circle_filled(pos2(x, rect.center().y), 8.0, if *on { ON_ACCENT } else { TEXT });
    r
}

/// A row of choices where one is active.
pub fn segmented<T: PartialEq + Copy>(ui: &mut Ui, value: &mut T, options: &[(T, &str)]) -> bool {
    let labels: Vec<_> = options.iter().map(|(v, l)| ui.painter().layout_no_wrap(l.to_string(), font(13.0), if *v == *value { TEXT } else { DIM })).collect();
    let width: f32 = labels.iter().map(|g| g.size().x + 22.0).sum::<f32>() + 4.0;
    let (area, base) = ui.allocate_exact_size(vec2(width, 34.0), Sense::hover());
    ui.painter().rect_filled(area, 8.0, RAISED);
    let (mut x, mut changed) = (area.left() + 3.0, false);
    for (i, ((v, label), g)) in options.iter().zip(labels).enumerate() {
        let sel = *value == *v;
        let rect = Rect::from_min_size(pos2(x, area.top() + 3.0), vec2(g.size().x + 20.0, 28.0));
        x += rect.width() + 2.0;
        let r = ui.interact(rect, base.id.with(i), Sense::click());
        r.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, sel, *label));
        if sel || r.hovered() || r.has_focus() {
            ui.painter().rect_filled(rect, 6.0, if sel { Color32::from_rgb(56, 61, 68) } else { HOVER });
        }
        ui.painter().galley(rect.center() - g.size() / 2.0, g, TEXT);
        if r.clicked() && !sel {
            *value = *v;
            changed = true;
        }
    }
    changed
}

pub fn field(ui: &mut Ui, label: &str, value: &mut String, hint: &str, secret: bool) -> Response {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 5.0;
        let l = ui.label(dim(label));
        ui.add(egui::TextEdit::singleline(value).hint_text(hint.to_string()).password(secret).margin(vec2(10.0, 8.0)).desired_width(f32::INFINITY)).labelled_by(l.id)
    })
    .inner
}

pub fn dim(s: impl Into<String>) -> egui::RichText {
    egui::RichText::new(s).color(DIM).size(13.0)
}

pub fn title(s: impl Into<String>) -> egui::RichText {
    egui::RichText::new(s).font(strong(15.0))
}

pub fn bytes(b: u64) -> String {
    match b as f64 {
        x if x >= 1e12 => format!("{:.1} TB", x / 1e12),
        x if x >= 1e9 => format!("{:.1} GB", x / 1e9),
        x if x >= 1e6 => format!("{:.0} MB", x / 1e6),
        x => format!("{:.0} KB", x / 1e3),
    }
}

pub fn span(secs: u64) -> String {
    match secs {
        0..60 => format!("{secs} s"),
        60..3600 => format!("{} min", secs / 60),
        3600..86400 => format!("{} h {:02} min", secs / 3600, secs % 3600 / 60),
        _ => format!("{} d {} h", secs / 86400, secs % 86400 / 3600),
    }
}
