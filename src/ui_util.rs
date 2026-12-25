// Shared look & feel: theme, animated loading widgets, toasts, tables and empty states.

use crate::i18n::{self, tr, trm};
use eframe::egui::{self, Color32, Id, Pos2, Rect, RichText, Rounding, Sense, Shape, Stroke, Vec2};

// ---------------------------------------------------------------- palette

pub const ACCENT: Color32 = Color32::from_rgb(59, 130, 246);
pub const ACCENT_HOVER: Color32 = Color32::from_rgb(96, 158, 255);
pub const OK: Color32 = Color32::from_rgb(34, 197, 94);
pub const WARN: Color32 = Color32::from_rgb(245, 158, 11);
pub const ERR: Color32 = Color32::from_rgb(239, 68, 68);

pub fn ease_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

pub fn now(ctx: &egui::Context) -> f64 {
    ctx.input(|i| i.time)
}

// ---------------------------------------------------------------- theme

/// Folder for settings: `%<win_var>%\ANYSUPPLY Tool` or `~/Library/Application Support/ANYSUPPLY Tool`.
pub fn data_dir(win_var: &str) -> Option<std::path::PathBuf> {
    let base = if cfg!(target_os = "macos") {
        std::path::PathBuf::from(std::env::var_os("HOME")?).join("Library/Application Support")
    } else {
        std::env::var_os(win_var)?.into()
    };
    Some(base.join("ANYSUPPLY Tool"))
}

/// Loads the system UI, Thai and monospace fonts when available, keeping egui's
/// fonts as fallback for symbols and emoji.
pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    // egui does no text shaping: the Thai font needs zero-width vowel / tone marks (Thonburi has none).
    let (dir, ui_font, thai_font, mono_font) = if cfg!(target_os = "macos") {
        ("/System/Library/Fonts/".to_string(), "SFNS.ttf", "Supplemental/Tahoma.ttf", "SFNSMono.ttf")
    } else {
        let win = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
        (format!("{win}\\Fonts\\"), "segoeui.ttf", "LeelawUI.ttf", "consola.ttf")
    };
    let load = |file: &str| std::fs::read(format!("{dir}{file}")).ok();
    let prop = egui::FontFamily::Proportional;
    if let Some(b) = load(ui_font) {
        fonts.font_data.insert("ui".into(), egui::FontData::from_owned(b));
        fonts.families.entry(prop.clone()).or_default().insert(0, "ui".into());
    }
    if let Some(b) = load(thai_font) {
        if let Some(marks) = raised_marks(&b) {
            let tweak = egui::FontTweak { y_offset_factor: -0.14, ..Default::default() };
            fonts.font_data.insert("thai-marks".into(), egui::FontData { tweak, ..egui::FontData::from_owned(marks) });
            fonts.families.entry(prop.clone()).or_default().push("thai-marks".into());
            i18n::raise_marks();
        }
        fonts.font_data.insert("thai".into(), egui::FontData::from_owned(b));
        fonts.families.entry(prop).or_default().push("thai".into());
    }
    if let Some(b) = load(mono_font) {
        fonts.font_data.insert("mono".into(), egui::FontData::from_owned(b));
        fonts.families.entry(egui::FontFamily::Monospace).or_default().insert(0, "mono".into());
    }
    ctx.set_fonts(fonts);
}

/// egui does not move a Thai tone mark up when it follows an upper vowel, so the two would cover
/// each other. This is a copy of the font that has only the five marks, at the code points that
/// `i18n::raise` uses for them; it is drawn a little higher than the font itself.
fn raised_marks(font: &[u8]) -> Option<Vec<u8>> {
    use ab_glyph::Font;
    let face = ab_glyph::FontRef::try_from_slice(font).ok()?;
    let mut groups = Vec::new();
    for (i, mark) in i18n::MARKS.enumerate() {
        let glyph = face.glyph_id(mark).0 as u32;
        let code = i18n::RAISED as u32 + i as u32;
        if glyph == 0 {
            return None;
        }
        groups.extend([code, code, glyph]);
    }
    // A cmap table with one subtable in format 12, put at the end of the file.
    let mut cmap: Vec<u8> = [0u16, 1, 3, 10, 0, 12, 12, 0].iter().flat_map(|v| v.to_be_bytes()).collect();
    let head = [16 + 4 * groups.len() as u32, 0, groups.len() as u32 / 3];
    cmap.extend(head.iter().chain(&groups).flat_map(|v| v.to_be_bytes()));
    let mut out = font.to_vec();
    out.resize(out.len().next_multiple_of(4), 0);
    let at = out.len() as u32;
    let tables = u16::from_be_bytes([out[4], out[5]]) as usize;
    let entry = (0..tables).map(|i| 12 + 16 * i).find(|&e| out.get(e..e + 4) == Some(b"cmap"))?;
    out[entry + 8..entry + 12].copy_from_slice(&at.to_be_bytes());
    out[entry + 12..entry + 16].copy_from_slice(&(cmap.len() as u32).to_be_bytes());
    out.extend(cmap);
    Some(out)
}

/// Registers the dark and light styles; `ctx.set_theme` then picks one (or follows Windows).
pub fn install_themes(ctx: &egui::Context) {
    ctx.set_style_of(egui::Theme::Dark, make_style(ctx, true));
    ctx.set_style_of(egui::Theme::Light, make_style(ctx, false));
}

fn make_style(ctx: &egui::Context, dark: bool) -> egui::Style {
    use egui::{FontFamily::*, FontId, TextStyle};
    let mut style = (*ctx.style()).clone();
    style.text_styles = [
        (TextStyle::Heading, FontId::new(21.0, Proportional)),
        (TextStyle::Body, FontId::new(15.0, Proportional)),
        (TextStyle::Button, FontId::new(15.0, Proportional)),
        (TextStyle::Small, FontId::new(12.5, Proportional)),
        (TextStyle::Monospace, FontId::new(13.5, Monospace)),
    ]
    .into();
    let s = &mut style.spacing;
    s.item_spacing = Vec2::new(8.0, 7.0);
    s.button_padding = Vec2::new(11.0, 5.0);
    s.interact_size.y = 28.0;
    s.window_margin = egui::Margin::same(12.0);
    s.menu_margin = egui::Margin::same(8.0);
    s.combo_width = 120.0;
    style.animation_time = 0.18;

    let mut v = if dark { egui::Visuals::dark() } else { egui::Visuals::light() };
    let (panel, window, extreme, faint, inactive, hovered, stroke, text) = if dark {
        (
            Color32::from_rgb(24, 27, 34),
            Color32::from_rgb(32, 36, 45),
            Color32::from_rgb(17, 19, 24),
            Color32::from_rgb(30, 34, 42),
            Color32::from_rgb(40, 45, 56),
            Color32::from_rgb(52, 59, 73),
            Color32::from_rgb(55, 62, 76),
            Color32::from_rgb(226, 230, 238),
        )
    } else {
        (
            Color32::from_rgb(244, 246, 250),
            Color32::from_rgb(255, 255, 255),
            Color32::from_rgb(255, 255, 255),
            Color32::from_rgb(236, 240, 246),
            Color32::from_rgb(228, 233, 241),
            Color32::from_rgb(214, 222, 234),
            Color32::from_rgb(208, 215, 226),
            Color32::from_rgb(30, 36, 48),
        )
    };
    v.panel_fill = panel;
    v.window_fill = window;
    v.extreme_bg_color = extreme;
    v.faint_bg_color = faint;
    v.code_bg_color = faint;
    v.window_rounding = Rounding::same(12.0);
    v.menu_rounding = Rounding::same(10.0);
    v.window_stroke = Stroke::new(1.0f32, stroke);
    v.window_shadow = egui::epaint::Shadow {
        offset: Vec2::new(0.0, 8.0),
        blur: 24.0,
        spread: 0.0,
        color: Color32::from_black_alpha(if dark { 110 } else { 40 }),
    };
    v.popup_shadow = v.window_shadow;
    v.selection.bg_fill = ACCENT.gamma_multiply(if dark { 0.45 } else { 0.3 });
    v.selection.stroke = Stroke::new(1.0f32, ACCENT);
    v.hyperlink_color = ACCENT_HOVER;
    v.override_text_color = Some(text);
    let r = Rounding::same(7.0);
    let w = &mut v.widgets;
    w.noninteractive.bg_fill = window;
    w.noninteractive.weak_bg_fill = window;
    w.noninteractive.bg_stroke = Stroke::new(1.0f32, stroke);
    w.noninteractive.rounding = r;
    for (wv, fill) in [(&mut w.inactive, inactive), (&mut w.hovered, hovered), (&mut w.open, hovered)] {
        wv.bg_fill = fill;
        wv.weak_bg_fill = fill;
        wv.rounding = r;
        wv.bg_stroke = Stroke::NONE;
    }
    // Visible outline for text fields, checkboxes and radio buttons.
    w.inactive.bg_stroke = Stroke::new(1.0f32, stroke);
    w.hovered.bg_stroke = Stroke::new(1.0f32, ACCENT.gamma_multiply(0.6));
    w.hovered.expansion = 1.0;
    w.active.bg_fill = ACCENT;
    w.active.weak_bg_fill = ACCENT;
    w.active.rounding = r;
    // Also used as strong_text_color() (headings), so it must contrast with the panel.
    w.active.fg_stroke = Stroke::new(1.5f32, if dark { Color32::WHITE } else { Color32::from_rgb(15, 23, 42) });
    style.visuals = v;
    style
}

// ---------------------------------------------------------------- loading widgets

/// Rotating arc whose length "breathes" — used everywhere something is loading.
pub fn paint_spinner(p: &egui::Painter, c: Pos2, r: f32, color: Color32, t: f64, width: f32) {
    p.circle_stroke(c, r, Stroke::new(width, color.gamma_multiply(0.18)));
    let t = t as f32;
    let start = t * 5.0;
    let sweep = 0.9 + 3.6 * (0.5 + 0.5 * (t * 2.2).sin());
    let n = 40;
    let pts: Vec<Pos2> = (0..=n)
        .map(|i| {
            let a = start + sweep * i as f32 / n as f32;
            c + r * Vec2::angled(a)
        })
        .collect();
    p.add(Shape::line(pts, Stroke::new(width, color)));
}

pub fn spinner(ui: &mut egui::Ui, size: f32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    if ui.is_rect_visible(rect) {
        let t = now(ui.ctx());
        paint_spinner(ui.painter(), rect.center(), size * 0.4, ACCENT, t, (size / 9.0).max(2.0));
        ui.ctx().request_repaint();
    }
    resp
}

/// Thin progress bar: indeterminate (sliding) when `progress` is None.
pub fn paint_progress(p: &egui::Painter, rect: Rect, progress: Option<f32>, t: f64) {
    let rr = Rounding::same(rect.height() / 2.0);
    p.rect_filled(rect, rr, ACCENT.gamma_multiply(0.15));
    match progress {
        Some(f) => {
            let mut r = rect;
            r.set_width(rect.width() * f.clamp(0.0, 1.0));
            p.rect_filled(r, rr, ACCENT);
        }
        None => {
            let w = rect.width();
            let phase = (t as f32 * 0.8).fract();
            let x0 = rect.left() + (phase * 1.5 - 0.4) * w;
            let seg = Rect::from_min_max(
                Pos2::new(x0.max(rect.left()), rect.top()),
                Pos2::new((x0 + w * 0.35).min(rect.right()), rect.bottom()),
            );
            if seg.width() > 0.0 {
                p.rect_filled(seg, rr, ACCENT);
            }
        }
    }
}

pub fn progress_bar(ui: &mut egui::Ui, width: f32, progress: Option<f32>) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 5.0), Sense::hover());
    paint_progress(ui.painter(), rect, progress, now(ui.ctx()));
    ui.ctx().request_repaint();
}

/// Centered loading state with a large spinner, message with animated dots and optional progress.
pub fn loading_state(ui: &mut egui::Ui, text: &str, progress: Option<f32>) {
    let dots = ".".repeat(((now(ui.ctx()) * 2.5) as usize % 3) + 1);
    ui.vertical_centered(|ui| {
        ui.add_space((ui.available_height() * 0.28).max(20.0));
        spinner(ui, 46.0);
        ui.add_space(12.0);
        ui.label(RichText::new(format!("{}{dots}", trm(text).trim_end_matches('.'))).size(16.0));
        if let Some(f) = progress {
            ui.add_space(6.0);
            progress_bar(ui, 260.0, Some(f));
            ui.label(RichText::new(format!("{:.0}%", f * 100.0)).small().weak());
        }
    });
}

/// Friendly placeholder shown when a list is empty; fades in.
pub fn empty_state(ui: &mut egui::Ui, icon: &str, title: &str, hint: &str) {
    let a = ui.ctx().animate_bool_with_time(ui.id().with(("empty", title)), true, 0.4);
    ui.vertical_centered(|ui| {
        ui.multiply_opacity(a);
        ui.add_space((ui.available_height() * 0.25).max(16.0) + (1.0 - a) * 12.0);
        ui.label(RichText::new(icon).size(42.0));
        ui.add_space(6.0);
        ui.label(RichText::new(tr(title)).size(17.0).strong());
        ui.label(RichText::new(tr(hint)).weak());
    });
}

/// Small dot that pulses while `active`.
pub fn pulse_dot(ui: &mut egui::Ui, color: Color32, active: bool) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
    let c = rect.center();
    if active {
        let t = (now(ui.ctx()) as f32 * 0.9).fract();
        ui.painter().circle_filled(c, 3.5 + 4.0 * t, color.gamma_multiply(0.45 * (1.0 - t)));
        ui.ctx().request_repaint();
    }
    ui.painter().circle_filled(c, 4.0, color);
}

/// Colored pill with a (pulsing) dot, e.g. "● Connected".
pub fn status_pill(ui: &mut egui::Ui, color: Color32, text: &str, pulse: bool) {
    egui::Frame::none()
        .fill(color.gamma_multiply(0.14))
        .rounding(Rounding::same(20.0))
        .inner_margin(egui::Margin::symmetric(8.0, 2.0))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                pulse_dot(ui, color, pulse);
                ui.label(RichText::new(tr(text)).color(color).strong());
            });
        });
}

/// Accent colored button for the main action of a screen. egui itself fades it when it is disabled.
pub fn primary_button(ui: &mut egui::Ui, text: &str) -> egui::Response {
    let btn = egui::Button::new(RichText::new(trm(text)).color(Color32::WHITE).strong())
        .fill(ACCENT)
        .min_size(Vec2::new(0.0, 28.0));
    ui.add(btn)
}

/// Rounded card used to group controls.
pub fn card<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::none()
        .fill(ui.visuals().window_fill)
        .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
        .rounding(Rounding::same(10.0))
        .inner_margin(egui::Margin::same(12.0))
        .show(ui, add)
        .inner
}

/// Title row at the top of each tool, with a button that opens its guide.
pub fn page_header(ui: &mut egui::Ui, icon: &str, title: &str, subtitle: &str, help: &'static str) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(icon).size(24.0));
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.label(RichText::new(tr(title)).heading().strong());
            ui.label(RichText::new(tr(subtitle)).small().weak());
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button(tr("❓ How to use")).clicked() {
                ui.data_mut(|d| d.insert_temp(Id::new("open_help"), help));
            }
        });
    });
}

/// The guide that was asked for with the button in the header.
pub fn take_help(ctx: &egui::Context) -> Option<&'static str> {
    ctx.data_mut(|d| d.remove_temp(Id::new("open_help")))
}

/// Card for one step of a task: a number, what to do, and the controls for it.
/// `more` is the switch for settings that are rarely needed.
pub fn step<R>(ui: &mut egui::Ui, n: u8, title: &str, more: Option<&mut bool>, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    card(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::hover());
            ui.painter().circle_filled(rect.center(), 11.0, ACCENT);
            ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, n, egui::FontId::proportional(13.5), Color32::WHITE);
            ui.label(RichText::new(title).strong().size(16.0));
            if let Some(open) = more {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| ui.toggle_value(open, tr("⚙ More settings")));
            }
        });
        add(ui)
    })
}

/// A row of `field`s that continues on the next line when the window is narrow.
pub fn fields<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let size = Vec2::new(ui.available_width(), ui.spacing().interact_size.y);
    ui.allocate_ui_with_layout(size, egui::Layout::left_to_right(egui::Align::TOP).with_main_wrap(true), |ui| {
        ui.spacing_mut().item_spacing.x = 12.0;
        add(ui)
    })
    .inner
}

/// Input with its name above it. Buttons in the same row use an empty name to line up.
pub fn field<R>(ui: &mut egui::Ui, enabled: bool, name: &str, width: f32, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let font = egui::TextStyle::Small.resolve(ui.style());
    let name = ui.painter().layout_no_wrap(name.to_string(), font, ui.visuals().weak_text_color());
    let size = Vec2::new(width.max(name.size().x), 50.0);
    ui.allocate_ui_with_layout(size, egui::Layout::top_down(egui::Align::Min), |ui| {
        if !enabled {
            ui.disable();
        }
        ui.spacing_mut().item_spacing.y = 3.0;
        let (rect, _) = ui.allocate_exact_size(Vec2::new(name.size().x, 17.0), Sense::hover());
        let color = ui.visuals().text_color().gamma_multiply(0.75);
        ui.painter().galley_with_override_text_color(rect.min, name, color);
        ui.horizontal(add).inner
    })
    .inner
}

/// Number that can be typed or dragged. Looks like the text fields, so that it is clear it can be changed.
pub fn number(ui: &mut egui::Ui, value: egui::DragValue) -> egui::Response {
    let old = ui.visuals().widgets.clone();
    let fill = ui.visuals().extreme_bg_color;
    let w = &mut ui.visuals_mut().widgets;
    w.inactive.weak_bg_fill = fill;
    w.hovered.weak_bg_fill = fill;
    let r = ui.add(value);
    ui.visuals_mut().widgets = old;
    r
}

/// On / off switch with a text.
pub fn switch(ui: &mut egui::Ui, on: &mut bool, text: &str) -> egui::Response {
    let font = egui::TextStyle::Body.resolve(ui.style());
    let label = ui.painter().layout_no_wrap(text.to_string(), font, ui.visuals().text_color());
    let size = Vec2::new(40.0 + label.size().x, ui.spacing().interact_size.y);
    let (rect, mut resp) = ui.allocate_exact_size(size, Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, ui.is_enabled(), *on, text));
    let t = ui.ctx().animate_bool_with_time(resp.id, *on, 0.15);
    let track = Rect::from_center_size(Pos2::new(rect.left() + 17.0, rect.center().y), Vec2::new(34.0, 18.0));
    let off = ui.visuals().text_color().gamma_multiply(0.35);
    ui.painter().rect_filled(track, Rounding::same(9.0), if *on { ACCENT } else { off });
    ui.painter().circle_filled(Pos2::new(track.left() + 9.0 + 16.0 * t, track.center().y), 6.5, Color32::WHITE);
    if resp.has_focus() {
        ui.painter().rect_stroke(track.expand(2.0), Rounding::same(11.0), Stroke::new(1.5f32, ACCENT));
    }
    ui.painter().galley(Pos2::new(rect.left() + 40.0, rect.center().y - label.size().y / 2.0), label, ui.visuals().text_color());
    resp
}

/// One choice out of a few, all visible. Returns true when the choice was changed.
pub fn segmented<T: PartialEq + Copy>(ui: &mut egui::Ui, value: &mut T, options: &[(T, &str)]) -> bool {
    let font = egui::TextStyle::Button.resolve(ui.style());
    let names: Vec<_> =
        options.iter().map(|o| ui.painter().layout_no_wrap(o.1.to_string(), font.clone(), ui.visuals().text_color())).collect();
    let pad = 14.0;
    let width: f32 = names.iter().map(|n| n.size().x + 2.0 * pad).sum();
    let (rect, group) = ui.allocate_exact_size(Vec2::new(width, 30.0), Sense::hover());
    ui.painter().rect(rect, Rounding::same(8.0), ui.visuals().extreme_bg_color, ui.visuals().widgets.noninteractive.bg_stroke);
    let mut changed = false;
    let mut x = rect.left();
    for (i, (name, (option, text))) in names.into_iter().zip(options).enumerate() {
        let cell = Rect::from_min_size(Pos2::new(x, rect.top()), Vec2::new(name.size().x + 2.0 * pad, rect.height()));
        x = cell.right();
        let resp = ui.interact(cell, group.id.with(i), Sense::click());
        let selected = *value == *option;
        resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::RadioButton, ui.is_enabled(), selected, *text));
        let color = if selected {
            ui.painter().rect_filled(cell.shrink(2.5), Rounding::same(6.0), ACCENT);
            Color32::WHITE
        } else {
            if resp.hovered() || resp.has_focus() {
                ui.painter().rect_filled(cell.shrink(2.5), Rounding::same(6.0), ACCENT.gamma_multiply(0.14));
            }
            ui.visuals().text_color()
        };
        ui.painter().galley_with_override_text_color(cell.center() - name.size() / 2.0, name, color);
        if resp.clicked() && !selected {
            *value = *option;
            changed = true;
        }
    }
    changed
}

/// Example text for an empty field. (The theme's text colour would make it look like a value.)
pub fn hint(text: &str) -> RichText {
    RichText::new(text).weak()
}

/// Room that is always kept for the values below the top part of a tool.
const VALUES_HEIGHT: f32 = 140.0;

/// Top part of a tool, above its values. Scrolls when the window is too small for all of it.
pub fn top_panel(ctx: &egui::Context, id: &'static str, add: impl FnOnce(&mut egui::Ui)) {
    egui::TopBottomPanel::top(id)
        .show_separator_line(false)
        .frame(egui::Frame::side_top_panel(&ctx.style()).inner_margin(egui::Margin { left: 12.0, right: 12.0, top: 8.0, bottom: 6.0 }))
        .show(ctx, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            let height = (ctx.available_rect().height() - 14.0 - VALUES_HEIGHT).max(120.0);
            // Without this the panel could not get higher than it was in the last frame.
            ui.set_max_height(height);
            egui::ScrollArea::vertical().id_salt(id).max_height(height).auto_shrink([false, true]).show(ui, add);
        });
}

// ---------------------------------------------------------------- toasts

#[derive(Clone, Copy, PartialEq)]
pub enum ToastKind {
    Info,
    Success,
    Error,
}

#[derive(Clone)]
struct Toast {
    kind: ToastKind,
    text: String,
    born: f64,
}

const TOAST_LIFE: f64 = 4.0;

pub fn toast(ctx: &egui::Context, kind: ToastKind, text: impl Into<String>) {
    let born = now(ctx);
    let text = text.into();
    ctx.data_mut(|d| {
        let list = d.get_temp_mut_or_default::<Vec<Toast>>(Id::new("toasts"));
        list.retain(|t| t.text != text);
        list.push(Toast { kind, text, born });
        if list.len() > 4 {
            list.remove(0);
        }
    });
}

/// Draws toasts in the bottom-right corner: slide in, fade out, click to dismiss.
pub fn show_toasts(ctx: &egui::Context) {
    let t = now(ctx);
    let mut list: Vec<Toast> = ctx.data(|d| d.get_temp(Id::new("toasts")).unwrap_or_default());
    list.retain(|x| t - x.born < TOAST_LIFE);
    let screen = ctx.screen_rect();
    let mut y = screen.bottom() - 44.0;
    let mut dismissed = None;
    for (i, x) in list.iter().enumerate().rev() {
        let age = (t - x.born) as f32;
        let appear = ease_out(age / 0.3);
        let fade = ((TOAST_LIFE as f32 - age) / 0.4).clamp(0.0, 1.0);
        let (icon, color) = match x.kind {
            ToastKind::Info => ("ℹ", ACCENT),
            ToastKind::Success => ("✔", OK),
            ToastKind::Error => ("⚠", ERR),
        };
        let resp = egui::Area::new(Id::new(("toast", x.born.to_bits())))
            .order(egui::Order::Tooltip)
            .fixed_pos(Pos2::new(screen.right() - 360.0 + (1.0 - appear) * 60.0, y - 52.0))
            .interactable(true)
            .show(ctx, |ui| {
                ui.multiply_opacity(appear.min(fade));
                egui::Frame::popup(ui.style())
                    .rounding(Rounding::same(10.0))
                    .inner_margin(egui::Margin::symmetric(12.0, 9.0))
                    .show(ui, |ui| {
                        ui.set_width(320.0);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(icon).color(color).size(18.0));
                            ui.add(egui::Label::new(trm(&x.text)).wrap());
                        });
                        // Remaining-life bar.
                        let r = ui.max_rect();
                        let bar = Rect::from_min_size(
                            Pos2::new(r.left(), r.bottom() + 5.0),
                            Vec2::new(r.width() * (1.0 - age / TOAST_LIFE as f32).max(0.0), 2.0),
                        );
                        ui.painter().rect_filled(bar, 1.0, color.gamma_multiply(0.7));
                    });
            })
            .response;
        if resp.interact(Sense::click()).clicked() {
            dismissed = Some(i);
        }
        y -= resp.rect.height() + 8.0;
    }
    if let Some(i) = dismissed {
        list.remove(i);
    }
    if !list.is_empty() {
        ctx.request_repaint();
    }
    ctx.data_mut(|d| d.insert_temp(Id::new("toasts"), list));
}

// ---------------------------------------------------------------- status bar

/// Status line at the bottom of a tool: icon / spinner, message, sliding bar while busy.
/// New error messages also pop up as a toast.
pub fn status_bar(ctx: &egui::Context, id: &str, msg: &str, is_err: bool, busy: bool) {
    let key = Id::new(("status_last", id));
    // (last message, frame it was drawn). Toast only for errors that appear while this page
    // stays on screen; errors that happened while it was hidden are only shown in the bar.
    let frame = ctx.cumulative_pass_nr();
    let last: Option<(String, u64)> = ctx.data(|d| d.get_temp(key));
    let visible_before = last.as_ref().is_some_and(|(_, f)| *f + 1 >= frame);
    if is_err && visible_before && last.as_ref().is_some_and(|(m, _)| m != msg) && !msg.is_empty() {
        toast(ctx, ToastKind::Error, msg);
    }
    ctx.data_mut(|d| d.insert_temp(key, (msg.to_string(), frame)));
    status_line(ctx, id, msg, is_err, busy);
}

/// The status bar without toasts, for messages that come and go all the time.
pub fn status_line(ctx: &egui::Context, id: &str, msg: &str, is_err: bool, busy: bool) {
    egui::TopBottomPanel::bottom(id.to_string())
        .frame(egui::Frame::side_top_panel(&ctx.style()).inner_margin(egui::Margin::symmetric(10.0, 5.0)))
        .show(ctx, |ui| {
            let top = ui.max_rect().top() - 5.0;
            ui.horizontal(|ui| {
                if busy {
                    spinner(ui, 16.0);
                } else if is_err {
                    ui.label(RichText::new("⚠").color(ERR));
                } else {
                    ui.label(RichText::new("ℹ").color(ACCENT));
                }
                let color = if is_err { ERR } else { ui.visuals().text_color() };
                ui.add(egui::Label::new(RichText::new(trm(msg)).color(color)).truncate());
            });
            if busy {
                let r = ui.max_rect();
                let bar = Rect::from_min_max(Pos2::new(r.left() - 10.0, top), Pos2::new(r.right() + 10.0, top + 2.5));
                paint_progress(ui.painter(), bar, None, now(ctx));
                ctx.request_repaint();
            }
        });
}

// ---------------------------------------------------------------- table & inputs

/// Scrollable table. The last column takes the rest; the others get narrower when there is no room.
/// `cell(row, col)` returns the text for each cell; `selected` highlights a row
/// and is updated on click. Returns the row that was double-clicked, if any.
pub fn table(
    ui: &mut egui::Ui,
    id: &str,
    cols: &[(&str, f32)],
    rows: usize,
    selected: &mut Option<usize>,
    mut cell: impl FnMut(usize, usize) -> String,
) -> Option<usize> {
    let row_h = ui.text_style_height(&egui::TextStyle::Body) + 8.0;
    let mut double = None;
    ui.push_id(id, |ui| {
        let total = ui.available_width();
        let fixed: f32 = cols[..cols.len() - 1].iter().map(|c| c.1).sum();
        let room = total - 8.0 * cols.len() as f32;
        let last = cols.last().map_or(0.0, |c| c.1.min(100.0));
        let scale = ((room - last) / fixed).clamp(0.45, 1.0);
        let mut w: Vec<f32> = cols.iter().map(|c| c.1 * scale).collect();
        if let Some(l) = w.last_mut() {
            *l = (room - fixed * scale).max(60.0);
        }
        let text_cell = |ui: &mut egui::Ui, width: f32, label: egui::Label| {
            ui.allocate_ui_with_layout(Vec2::new(width, row_h), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.set_min_size(Vec2::new(width, row_h));
                ui.add_space(6.0);
                ui.add(label.truncate());
            });
        };
        // Header with a subtle background (painted behind the labels).
        let hdr_bg = ui.painter().add(Shape::Noop);
        let hdr = ui.horizontal(|ui| {
            for (i, (name, _)) in cols.iter().enumerate() {
                text_cell(ui, w[i], egui::Label::new(RichText::new(tr(name)).strong().small()));
            }
        });
        let hr = Rect::from_min_size(hdr.response.rect.min, Vec2::new(ui.max_rect().width(), row_h));
        ui.painter().set(hdr_bg, Shape::rect_filled(hr, Rounding::same(6.0), ui.visuals().faint_bg_color));
        egui::ScrollArea::both().auto_shrink([false, false]).show_rows(ui, row_h, rows, |ui, range| {
            for r in range {
                let is_sel = *selected == Some(r);
                let bg = ui.painter().add(Shape::Noop);
                let resp = ui
                    .horizontal(|ui| {
                        for (c, width) in w.iter().enumerate() {
                            text_cell(ui, *width, egui::Label::new(i18n::raise(&cell(r, c))).selectable(false));
                        }
                    })
                    .response;
                let rect = Rect::from_min_size(resp.rect.min, Vec2::new(ui.max_rect().width(), row_h));
                let resp = ui.interact(rect, ui.id().with(("row", r)), Sense::click());
                let hover = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), 0.12);
                let fill = if is_sel {
                    ui.visuals().selection.bg_fill
                } else if hover > 0.0 {
                    ACCENT.gamma_multiply(0.12 * hover)
                } else if r % 2 == 1 {
                    ui.visuals().faint_bg_color
                } else {
                    Color32::TRANSPARENT
                };
                ui.painter().set(bg, Shape::rect_filled(rect, Rounding::same(5.0), fill));
                if resp.clicked() {
                    *selected = Some(r);
                }
                if resp.double_clicked() {
                    double = Some(r);
                }
            }
        });
    });
    double
}

/// Text input with a fixed width.
pub fn text(ui: &mut egui::Ui, s: &mut String, width: f32) -> egui::Response {
    ui.add(egui::TextEdit::singleline(s).desired_width(width).margin(Vec2::new(6.0, 4.0)))
}

/// Full-window fade used for page transitions: 1 → 0 over `dur` seconds since `since`.
pub fn fade_overlay(ctx: &egui::Context, rect: Rect, since: f64, dur: f32) {
    let age = (now(ctx) - since) as f32;
    if age >= dur {
        return;
    }
    let a = 1.0 - ease_out(age / dur);
    let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, Id::new("page_fade")));
    p.rect_filled(rect, 0.0, ctx.style().visuals.panel_fill.gamma_multiply(a));
    ctx.request_repaint();
}

/// Loads a PNG that is part of the program.
pub fn load_png(ctx: &egui::Context, name: &str, png: &[u8]) -> egui::TextureHandle {
    let i = eframe::icon_data::from_png_bytes(png).expect("built-in PNG");
    let img = egui::ColorImage::from_rgba_unmultiplied([i.width as usize, i.height as usize], &i.rgba);
    // Shown smaller than it is, so blend between sizes.
    let options = egui::TextureOptions { mipmap_mode: Some(egui::TextureFilter::Linear), ..egui::TextureOptions::LINEAR };
    ctx.load_texture(name, img, options)
}

/// Startup splash: logo and progress bar, fades out after `dur` seconds.
pub fn splash(ctx: &egui::Context, logo: &egui::TextureHandle, age: f32, dur: f32) {
    if age >= dur {
        return;
    }
    let fade = ((dur - age) / 0.45).clamp(0.0, 1.0);
    let rect = ctx.screen_rect();
    let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, Id::new("splash")));
    let v = &ctx.style().visuals;
    p.rect_filled(rect, 0.0, v.panel_fill.gamma_multiply(fade));
    let c = rect.center() - Vec2::new(0.0, 60.0);
    let appear = ease_out(age / 0.6);
    let text_color = v.text_color().gamma_multiply(fade);
    let w = 260.0 * (0.85 + 0.15 * appear);
    let logo_rect = Rect::from_center_size(c, Vec2::new(w, w / logo.aspect_ratio()));
    let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
    p.image(logo.id(), logo_rect, uv, Color32::WHITE.gamma_multiply(fade * appear));
    let y = c.y + 112.0 + (1.0 - appear) * 16.0;
    p.text(
        Pos2::new(c.x, y),
        egui::Align2::CENTER_CENTER,
        "ANYSUPPLY Tool",
        egui::FontId::proportional(28.0),
        text_color.gamma_multiply(appear),
    );
    p.text(
        Pos2::new(c.x, y + 30.0),
        egui::Align2::CENTER_CENTER,
        "IP · Modbus · BACnet · OPC UA · SNMP",
        egui::FontId::proportional(14.0),
        v.weak_text_color().gamma_multiply(fade * appear),
    );
    let bar = Rect::from_center_size(Pos2::new(c.x, y + 62.0), Vec2::new(220.0, 4.0));
    let p2 = p.clone().with_clip_rect(rect);
    let mut p2 = p2;
    p2.set_opacity(fade);
    paint_progress(&p2, bar, Some((age / (dur - 0.45)).min(1.0)), age as f64);
    ctx.request_repaint();
}

/// One CSV line: every field quoted, embedded quotes doubled, CRLF-terminated (Excel friendly).
pub fn csv_row<S: AsRef<str>>(fields: &[S]) -> String {
    let mut s = fields
        .iter()
        .map(|f| format!("\"{}\"", f.as_ref().replace('"', "\"\"")))
        .collect::<Vec<_>>()
        .join(",");
    s.push_str("\r\n");
    s
}

#[cfg(test)]
mod tests {
    #[test]
    fn csv_row_quotes_everything() {
        assert_eq!(super::csv_row(&["a,b", "say \"hi\"", ""]), "\"a,b\",\"say \"\"hi\"\"\",\"\"\r\n");
    }

    #[test]
    fn top_panel_leaves_room_for_the_values() {
        use super::*;
        let ctx = egui::Context::default();
        let input = || egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(800.0, 500.0))), ..Default::default() };
        // Height left below the top part when its content is this high.
        let left = |content: f32| {
            let mut h = 0.0;
            for _ in 0..3 {
                let _ = ctx.run(input(), |ctx| {
                    top_panel(ctx, "test_top", |ui| {
                        ui.allocate_space(Vec2::new(100.0, content));
                    });
                    h = ctx.available_rect().height();
                });
            }
            h
        };
        assert!((left(100.0) - 386.0).abs() < 2.0);
        assert!((left(900.0) - VALUES_HEIGHT).abs() < 2.0);
        assert!((left(200.0) - 286.0).abs() < 2.0);
    }

    #[cfg(windows)]
    #[test]
    fn font_with_raised_thai_marks() {
        use ab_glyph::Font;
        let font = std::fs::read(r"C:\Windows\Fonts\tahoma.ttf").unwrap();
        let marks = super::raised_marks(&font).unwrap();
        let (font, marks) = (ab_glyph::FontRef::try_from_slice(&font).unwrap(), ab_glyph::FontRef::try_from_slice(&marks).unwrap());
        assert_eq!(marks.glyph_id('\u{F70B}'), font.glyph_id('\u{E49}'));
        assert_eq!(marks.glyph_id('ก').0, 0);
    }
}
