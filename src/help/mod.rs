// "How to use" window. The guides are in en.txt and th.txt: "# topic", "## heading",
// "1. step", "- point", **bold**, and [[text]] for the name of a button or field, which is
// shown the way it appears on the screen.

use crate::i18n::{current, raise, tr, Lang};
use crate::ui_util::ACCENT;
use eframe::egui::{self, text::LayoutJob, RichText, TextFormat, TextStyle};

fn guide(l: Lang) -> &'static str {
    match l {
        Lang::English => include_str!("en.txt"),
        Lang::Thai => {
            static TEXT: std::sync::OnceLock<String> = std::sync::OnceLock::new();
            TEXT.get_or_init(|| raise(include_str!("th.txt")))
        }
    }
}

fn topic<'a>(text: &'a str, id: &str) -> &'a str {
    let part = text.split("\n# ").find_map(|p| p.trim_start_matches("# ").strip_prefix(id));
    part.unwrap_or_default().trim()
}

/// Splits a line into (text, kind): 0 plain, 1 bold, 2 name on the screen.
fn spans(line: &str) -> Vec<(&str, u8)> {
    let mut out = Vec::new();
    let mut rest = line;
    loop {
        let next = [("**", "**", 1), ("[[", "]]", 2)]
            .into_iter()
            .filter_map(|(open, close, kind)| {
                let a = rest.find(open)?;
                let mut len = rest[a + 2..].find(close)?;
                // "[[Scan rate [ms]]]" ends at the last bracket.
                while kind == 2 && rest[a + 2 + len + 2..].starts_with(']') {
                    len += 1;
                }
                Some((a, len, kind))
            })
            .min();
        let Some((a, len, kind)) = next else { break };
        out.push((&rest[..a], 0));
        out.push((&rest[a + 2..a + 2 + len], kind));
        rest = &rest[a + 2 + len + 2..];
    }
    out.push((rest, 0));
    out.retain(|s| !s.0.is_empty());
    out
}

fn line(ui: &mut egui::Ui, text: &str) {
    let mut job = LayoutJob::default();
    let font = TextStyle::Body.resolve(ui.style());
    for (s, kind) in spans(text) {
        let color = match kind {
            0 => ui.visuals().text_color(),
            1 => ui.visuals().strong_text_color(),
            _ => ACCENT,
        };
        let background = if kind == 1 { ui.visuals().code_bg_color } else { egui::Color32::TRANSPARENT };
        let s = if kind == 2 { tr(s).trim().trim_end_matches(':') } else { s };
        job.append(s, 0.0, TextFormat { font_id: font.clone(), color, background, ..Default::default() });
    }
    ui.add(egui::Label::new(job).wrap());
}

/// "1." or "•" and the rest of the line, for a step or a point.
fn item(l: &str) -> Option<(&str, &str)> {
    if let Some(t) = l.strip_prefix("- ") {
        return Some(("•", t));
    }
    let (n, t) = l.split_once(". ")?;
    n.parse::<u8>().ok()?;
    Some((&l[..n.len() + 1], t))
}

fn show_topic(ui: &mut egui::Ui, id: &str) {
    for l in topic(guide(current()), id).lines() {
        if let Some(h) = l.strip_prefix("## ") {
            ui.add_space(10.0);
            ui.label(RichText::new(h).strong().size(15.5));
        } else if let Some((mark, t)) = item(l) {
            ui.horizontal_top(|ui| {
                ui.add_sized([18.0, 18.0], egui::Label::new(RichText::new(mark).weak()));
                ui.vertical(|ui| line(ui, t));
            });
        } else {
            line(ui, l);
        }
        ui.add_space(2.0);
    }
}

/// `topics`: (id in the guide, name). `open` is the id of the shown topic.
pub fn window(ctx: &egui::Context, open: &mut Option<&'static str>, topics: &[(&'static str, String)]) {
    let Some(mut cur) = *open else { return };
    let mut keep = true;
    let screen = ctx.screen_rect().size();
    let (width, height) = ((screen.x - 250.0).clamp(300.0, 580.0), (screen.y - 160.0).clamp(200.0, 480.0));
    egui::Window::new(tr("How to use"))
        .id(egui::Id::new("help"))
        .open(&mut keep)
        .collapsible(false)
        .resizable(false)
        .pivot(egui::Align2::CENTER_CENTER)
        .default_pos(ctx.screen_rect().center())
        .show(ctx, |ui| {
            ui.horizontal_top(|ui| {
                ui.set_height(height);
                ui.vertical(|ui| {
                    ui.set_width(140.0);
                    for (id, name) in topics {
                        ui.add_space(3.0);
                        ui.selectable_value(&mut cur, id, name);
                    }
                });
                ui.separator();
                ui.vertical(|ui| {
                    ui.set_width(width);
                    if let Some((_, name)) = topics.iter().find(|t| t.0 == cur) {
                        ui.heading(name);
                        ui.add_space(4.0);
                    }
                    egui::ScrollArea::vertical().id_salt(cur).auto_shrink([false, false]).show(ui, |ui| show_topic(ui, cur));
                });
            });
        });
    *open = keep.then_some(cur);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_guides_cover_the_same_things() {
        for id in ["ip", "modbus", "bacnet", "opcua", "snmp", "general"] {
            let (en, th) = (topic(guide(Lang::English), id), topic(guide(Lang::Thai), id));
            assert!(en.len() > 300, "{id}");
            assert_eq!(en.lines().count(), th.lines().count(), "{id}");
            for (e, t) in en.lines().zip(th.lines()) {
                let names = |l| spans(l).into_iter().filter(|s| s.1 == 2).map(|s| s.0.to_string()).collect::<Vec<_>>();
                assert_eq!(names(e), names(t));
                assert_eq!(item(e).map(|i| i.0), item(t).map(|i| i.0), "{e}");
                for n in names(e) {
                    assert!(crate::i18n::tests::known(&n), "no such text on the screen: {n}");
                }
            }
        }
    }

    #[test]
    fn marks() {
        assert_eq!(spans("a **b** [[Scan rate [ms]:]] c"), [("a ", 0), ("b", 1), (" ", 0), ("Scan rate [ms]:", 2), (" c", 0)]);
        assert_eq!(item("12. x"), Some(("12.", "x")));
        assert_eq!(item("Modbus. x"), None);
    }
}
