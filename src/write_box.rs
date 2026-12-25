// The part that all "write a value" dialogs share: the new value and the result of writing it.

use crate::i18n::{tr, trm};
use crate::ui_util;
use eframe::egui;

#[derive(Default)]
pub struct WriteBox {
    pub text: String,
    /// On / Off is offered instead of a text field.
    pub on: Option<bool>,
    pub busy: bool,
    pub status: Option<Result<String, String>>,
}

impl WriteBox {
    pub fn value(&self) -> String {
        self.on.map_or_else(|| self.text.clone(), |b| b.to_string())
    }

    pub fn start(&mut self) {
        self.busy = true;
        self.status = Some(Ok("Sending...".into()));
    }

    pub fn finish(&mut self, r: Result<(), String>) {
        self.busy = false;
        self.status = Some(r.map(|()| "Written".into()));
    }

    pub fn value_ui(&mut self, ui: &mut egui::Ui) {
        match self.on.as_mut() {
            Some(on) => {
                ui.horizontal(|ui| {
                    ui.radio_value(on, true, tr("On"));
                    ui.radio_value(on, false, tr("Off"));
                });
            }
            None => {
                ui_util::text(ui, &mut self.text, 220.0);
            }
        }
    }

    pub fn status_ui(&self, ui: &mut egui::Ui) {
        match &self.status {
            Some(Ok(s)) => ui.colored_label(ui_util::OK, trm(s)),
            Some(Err(e)) => ui.add(egui::Label::new(egui::RichText::new(trm(e)).color(ui_util::ERR)).wrap()),
            None => ui.weak(tr("Writing changes the real device")),
        };
    }
}

pub fn invalid(text: &str, kind: &str) -> String {
    format!("'{text}' is not a valid {kind} value")
}

pub fn parse<T: std::str::FromStr>(text: &str, kind: &str) -> Result<T, String> {
    text.trim().parse().map_err(|_| invalid(text, kind))
}

pub fn parse_float<T: std::str::FromStr + Into<f64> + Copy>(text: &str, kind: &str) -> Result<T, String> {
    parse::<T>(text, kind).and_then(|v| if v.into().is_finite() { Ok(v) } else { Err(invalid(text, kind)) })
}

pub fn parse_bool(text: &str, kind: &str) -> Result<bool, String> {
    match text.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "on" | "active" => Ok(true),
        "0" | "false" | "off" | "inactive" => Ok(false),
        _ => Err(invalid(text, kind)),
    }
}
