// IP Changer - change IPv4 address / subnet mask / gateway / DNS on Windows and macOS
// (same options as "Internet Protocol Version 4 (TCP/IPv4) Properties").

use crate::i18n::{tr, trm};
use crate::ui_util::{self, ToastKind};
use eframe::egui::{self, RichText, TextEdit};
use std::sync::mpsc::{channel, Receiver};
use serde::Deserialize;
use std::net::{IpAddr, Ipv4Addr};

// ---------------------------------------------------------------- data

#[derive(Deserialize, Clone, Debug)]
struct Adapter {
    #[serde(rename = "Name")]
    name: String,
    #[serde(rename = "Desc", default)]
    desc: String,
    #[serde(rename = "Status", default)]
    status: String,
    /// Windows interface index (macOS uses the service name instead).
    #[cfg_attr(not(windows), allow(dead_code))]
    #[serde(rename = "Index")]
    index: u32,
}

impl Adapter {
    fn label(&self) -> String {
        format!("{}  —  {}  ({})", self.name, self.desc, tr(&self.status))
    }
}

#[derive(Deserialize, Default, Debug)]
struct IpConfig {
    #[serde(rename = "Dhcp", default)]
    dhcp: String,
    #[serde(rename = "IP", default)]
    ip: String,
    #[serde(rename = "Prefix", default)]
    prefix: u8,
    #[serde(rename = "Gateway", default)]
    gateway: String,
    #[serde(rename = "Dns", default)]
    dns: Vec<String>,
    #[serde(rename = "DnsStatic", default)]
    dns_static: bool,
    /// Static DNS servers that do not fit in the two IPv4 fields of the form (macOS only).
    #[serde(skip)]
    dns_other: Vec<IpAddr>,
}

// ---------------------------------------------------------------- system helpers

/// What the user asked for, already validated. `None` means "automatic (DHCP)".
struct Plan {
    /// (address, mask, gateway)
    ip: Option<(Ipv4Addr, Ipv4Addr, Option<Ipv4Addr>)>,
    dns: Option<Vec<Ipv4Addr>>,
    /// The DNS part of the form was not edited (macOS leaves the DNS settings alone then).
    #[cfg_attr(windows, allow(dead_code))]
    dns_unchanged: bool,
    /// See `IpConfig::dns_other`.
    #[cfg_attr(windows, allow(dead_code))]
    dns_other: Vec<IpAddr>,
}

#[cfg(windows)]
#[path = "ip_windows.rs"]
mod sys;
#[cfg(target_os = "macos")]
#[path = "ip_macos.rs"]
mod sys;

pub(crate) use sys::local_ipv4;
use sys::{apply_plan, is_admin, list_adapters, read_config, relaunch_as_admin};

// ---------------------------------------------------------------- IP helpers

fn prefix_to_mask(p: u8) -> String {
    if p == 0 || p > 32 {
        String::new()
    } else {
        Ipv4Addr::from(u32::MAX << (32 - p as u32)).to_string()
    }
}

fn valid_mask(m: Ipv4Addr) -> bool {
    let v = u32::from(m);
    v != 0 && v.leading_ones() + v.trailing_zeros() == 32
}

/// Same behaviour as Windows: suggest a classful mask when the field is empty.
fn default_mask(ip: Ipv4Addr) -> String {
    match ip.octets()[0] {
        0..=127 => "255.0.0.0",
        128..=191 => "255.255.0.0",
        _ => "255.255.255.0",
    }
    .to_string()
}

fn parse_ip(label: &str, s: &str) -> Result<Ipv4Addr, String> {
    s.trim().parse::<Ipv4Addr>().map_err(|_| format!("{label} \"{}\" is not a valid IPv4 address", s.trim()))
}

fn parse_opt_ip(label: &str, s: &str) -> Result<Option<Ipv4Addr>, String> {
    if s.trim().is_empty() { Ok(None) } else { parse_ip(label, s).map(Some) }
}

// ---------------------------------------------------------------- tool

/// Result of a background job (the system tools can take a few seconds).
enum Job {
    Loaded { adapters: Option<Vec<Adapter>>, selected: usize, name: String, cfg: Result<IpConfig, String>, applied: bool },
    Failed(String),
}

pub struct IpChanger {
    ctx: egui::Context,
    adapters: Vec<Adapter>,
    selected: usize,
    ip_auto: bool,
    ip: String,
    mask: String,
    gateway: String,
    dns_auto: bool,
    dns1: String,
    dns2: String,
    /// DNS part of the form as it was loaded.
    dns_loaded: Option<(bool, String, String)>,
    dns_other: Vec<IpAddr>,
    status: String,
    status_ok: bool,
    admin: bool,
    job: Option<(Receiver<Job>, String)>,
}

impl IpChanger {
    pub fn new(ctx: egui::Context) -> Self {
        let mut app = IpChanger {
            ctx,
            adapters: vec![],
            selected: 0,
            ip_auto: true,
            ip: String::new(),
            mask: String::new(),
            gateway: String::new(),
            dns_auto: true,
            dns1: String::new(),
            dns2: String::new(),
            dns_loaded: None,
            dns_other: vec![],
            status: String::new(),
            status_ok: true,
            admin: is_admin(),
            job: None,
        };
        app.refresh_adapters();
        app
    }

    fn set_status(&mut self, ok: bool, msg: impl Into<String>) {
        self.status_ok = ok;
        self.status = msg.into();
    }

    fn busy(&self) -> bool {
        self.job.is_some()
    }

    fn run(&mut self, msg: &str, f: impl FnOnce() -> Job + Send + 'static) {
        let (tx, rx) = channel();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(f());
            ctx.request_repaint();
        });
        self.job = Some((rx, msg.to_string()));
        self.set_status(true, msg);
    }

    fn refresh_adapters(&mut self) {
        let prev = self.adapters.get(self.selected).map(|a| a.name.clone());
        self.run("Loading network adapters", move || {
            let list = match list_adapters() {
                Ok(l) if l.is_empty() => return Job::Failed("No network adapter found".into()),
                Ok(l) => l,
                Err(e) => return Job::Failed(format!("Cannot list adapters: {e}")),
            };
            let selected = prev
                .and_then(|n| list.iter().position(|a| a.name == n))
                .or_else(|| list.iter().position(|a| a.status == "Up"))
                .unwrap_or(0);
            let a = list[selected].clone();
            Job::Loaded { cfg: read_config(&a), adapters: Some(list), selected, name: a.name, applied: false }
        });
    }

    fn load_config(&mut self) {
        let Some(a) = self.adapters.get(self.selected).cloned() else {
            return self.set_status(false, "No network adapter found");
        };
        let selected = self.selected;
        self.run(&format!("Reading settings of \"{}\"", a.name), move || Job::Loaded {
            cfg: read_config(&a),
            adapters: None,
            selected,
            name: a.name,
            applied: false,
        });
    }

    fn process_job(&mut self) {
        let Some((rx, _)) = &self.job else { return };
        let Ok(job) = rx.try_recv() else { return };
        self.job = None;
        match job {
            Job::Failed(e) => self.set_status(false, e),
            Job::Loaded { adapters, selected, name, cfg, applied } => {
                if let Some(a) = adapters {
                    self.adapters = a;
                }
                self.selected = selected;
                self.dns_loaded = None;
                self.dns_other.clear();
                match cfg {
                    Ok(c) => {
                        let keep = (self.ip.clone(), self.mask.clone(), self.gateway.clone());
                        self.ip_auto = c.dhcp.eq_ignore_ascii_case("Enabled");
                        self.ip = c.ip;
                        self.mask = prefix_to_mask(c.prefix);
                        self.gateway = c.gateway;
                        self.dns_auto = !c.dns_static && self.ip_auto;
                        self.dns1 = c.dns.first().cloned().unwrap_or_default();
                        self.dns2 = c.dns.get(1).cloned().unwrap_or_default();
                        self.dns_loaded = Some(self.dns_form());
                        self.dns_other = c.dns_other;
                        if applied {
                            // DHCP may not have handed out an address yet: keep showing the old one.
                            if self.ip_auto && self.ip.is_empty() {
                                (self.ip, self.mask, self.gateway) = keep;
                            }
                            let msg = format!("Settings applied to \"{name}\"");
                            ui_util::toast(&self.ctx, ToastKind::Success, msg.clone());
                            self.set_status(true, msg);
                        } else {
                            self.set_status(true, format!("Loaded settings of \"{name}\""));
                        }
                    }
                    Err(e) if applied => {
                        // The commands succeeded; only the re-read failed.
                        let msg = format!("Settings applied to \"{name}\" (could not reload them: {e})");
                        ui_util::toast(&self.ctx, ToastKind::Success, format!("Settings applied to \"{name}\""));
                        self.set_status(true, msg);
                    }
                    Err(e) => self.set_status(false, format!("Cannot read settings: {e}")),
                }
            }
        }
    }

    fn dns_form(&self) -> (bool, String, String) {
        (self.dns_auto, self.dns1.trim().to_string(), self.dns2.trim().to_string())
    }

    /// Validate the form.
    fn build_plan(&self) -> Result<Plan, String> {
        let ip = if self.ip_auto {
            None
        } else {
            let ip = parse_ip("IP address", &self.ip)?;
            let mask = parse_ip("Subnet mask", &self.mask)?;
            if !valid_mask(mask) {
                return Err(format!("Subnet mask {mask} is not valid"));
            }
            let gw = parse_opt_ip("Default gateway", &self.gateway)?;
            if let Some(g) = gw {
                let m = u32::from(mask);
                if u32::from(g) & m != u32::from(ip) & m {
                    return Err(format!("Default gateway {g} is not in the same subnet as {ip}/{mask}"));
                }
            }
            Some((ip, mask, gw))
        };
        let dns = if self.dns_auto {
            None
        } else {
            let d1 = parse_opt_ip("Preferred DNS server", &self.dns1)?;
            let d2 = parse_opt_ip("Alternate DNS server", &self.dns2)?;
            Some([d1, d2].into_iter().flatten().collect())
        };
        let dns_unchanged = self.dns_loaded.as_ref() == Some(&self.dns_form());
        Ok(Plan { ip, dns, dns_unchanged, dns_other: self.dns_other.clone() })
    }

    fn apply(&mut self) {
        let Some(a) = self.adapters.get(self.selected).cloned() else { return };
        let plan = match self.build_plan() {
            Ok(p) => p,
            Err(e) => return self.set_status(false, e),
        };
        let (admin, selected) = (self.admin, self.selected);
        self.run(&format!("Applying settings to \"{}\"", a.name), move || {
            if let Err(e) = apply_plan(&a.name, &plan) {
                let hint = if admin { "" } else { " (run as Administrator)" };
                return Job::Failed(format!("Failed{hint}: {e}"));
            }
            Job::Loaded { cfg: read_config(&a), adapters: None, selected, name: a.name, applied: true }
        });
    }

    fn ip_field(ui: &mut egui::Ui, value: &mut String) -> egui::Response {
        ui.add(TextEdit::singleline(value).desired_width(190.0).hint_text("0.0.0.0").margin(egui::vec2(6.0, 4.0)))
    }

    pub fn show(&mut self, ctx: &egui::Context) {
        self.process_job();
        let busy = self.busy();
        let busy_msg = self.job.as_ref().map(|j| j.1.clone()).unwrap_or_default();
        let msg = if busy { busy_msg.clone() } else { self.status.clone() };
        ui_util::status_bar(ctx, "ip_status", &msg, !self.status_ok && !busy, busy);

        egui::CentralPanel::default().show(ctx, |ui| {
            let area = ui.max_rect();
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                ui.set_max_width(600.0);
                ui_util::page_header(ui, "🌐", "IP Changer", "Internet Protocol Version 4 (TCP/IPv4) Properties");
                ui.add_space(8.0);

                if !self.admin {
                    egui::Frame::none()
                        .fill(ui_util::WARN.gamma_multiply(0.14))
                        .rounding(10.0)
                        .inner_margin(10.0)
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(tr("⚠ Not running as Administrator — changes will fail.")).color(ui_util::WARN));
                                if ui.button(tr("Restart as Admin")).clicked() && relaunch_as_admin() {
                                    std::process::exit(0);
                                }
                            });
                        });
                    ui.add_space(6.0);
                }

                ui.add_enabled_ui(!busy, |ui| {
                    ui_util::card(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(RichText::new(tr("Network adapter")).strong());
                        ui.horizontal(|ui| {
                            let mut sel = self.selected;
                            let current = self.adapters.get(sel).map(|a| a.label()).unwrap_or_else(|| "—".into());
                            egui::ComboBox::from_id_salt("adapter").width(470.0).selected_text(current).show_ui(ui, |ui| {
                                for (i, a) in self.adapters.iter().enumerate() {
                                    ui.selectable_value(&mut sel, i, a.label());
                                }
                            });
                            if ui.button("⟳").on_hover_text(tr("Refresh adapters")).clicked() {
                                self.refresh_adapters();
                            } else if sel != self.selected {
                                self.selected = sel;
                                self.load_config();
                            }
                        });
                        if let Some(a) = self.adapters.get(self.selected) {
                            let (color, up) = if a.status == "Up" { (ui_util::OK, true) } else { (ui_util::ERR, false) };
                            ui.horizontal(|ui| {
                                ui_util::status_pill(ui, color, &a.status, up);
                                ui.label(RichText::new(&a.desc).weak());
                            });
                        }
                    });
                    ui.add_space(8.0);

                    ui_util::card(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(RichText::new(tr("IP address")).strong());
                        ui.radio_value(&mut self.ip_auto, true, tr("Obtain an IP address automatically"));
                        ui.radio_value(&mut self.ip_auto, false, tr("Use the following IP address:"));
                        let open = ui.ctx().animate_bool_with_time(ui.id().with("ip_open"), !self.ip_auto, 0.2);
                        ui.add_enabled_ui(!self.ip_auto, |ui| {
                            ui.multiply_opacity(0.45 + 0.55 * open);
                            egui::Grid::new("ip_grid").num_columns(2).spacing([24.0, 8.0]).show(ui, |ui| {
                                ui.label(tr("IP address:"));
                                let r = Self::ip_field(ui, &mut self.ip);
                                if r.lost_focus() && self.mask.trim().is_empty() {
                                    if let Ok(ip) = self.ip.trim().parse::<Ipv4Addr>() {
                                        self.mask = default_mask(ip);
                                    }
                                }
                                ui.end_row();
                                ui.label(tr("Subnet mask:"));
                                Self::ip_field(ui, &mut self.mask);
                                ui.end_row();
                                ui.label(tr("Default gateway:"));
                                Self::ip_field(ui, &mut self.gateway);
                                ui.end_row();
                            });
                        });
                    });

                    // Like Windows: a static IP requires static DNS.
                    if !self.ip_auto {
                        self.dns_auto = false;
                    }
                    ui.add_space(8.0);

                    ui_util::card(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(RichText::new(tr("DNS servers")).strong());
                        ui.add_enabled_ui(self.ip_auto, |ui| {
                            ui.radio_value(&mut self.dns_auto, true, tr("Obtain DNS server address automatically"));
                        });
                        ui.radio_value(&mut self.dns_auto, false, tr("Use the following DNS server addresses:"));
                        let open = ui.ctx().animate_bool_with_time(ui.id().with("dns_open"), !self.dns_auto, 0.2);
                        ui.add_enabled_ui(!self.dns_auto, |ui| {
                            ui.multiply_opacity(0.45 + 0.55 * open);
                            egui::Grid::new("dns_grid").num_columns(2).spacing([24.0, 8.0]).show(ui, |ui| {
                                ui.label(tr("Preferred DNS server:"));
                                Self::ip_field(ui, &mut self.dns1);
                                ui.end_row();
                                ui.label(tr("Alternate DNS server:"));
                                Self::ip_field(ui, &mut self.dns2);
                                ui.end_row();
                            });
                            if !self.dns_other.is_empty() {
                                let list = self.dns_other.iter().map(|d| d.to_string()).collect::<Vec<_>>().join(", ");
                                ui.label(RichText::new(trm(&format!("Also set: {list} — kept, unless you clear both fields"))).small().weak());
                            }
                        });
                    });

                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        if ui_util::primary_button(ui, "  ✔  Apply  ").clicked() {
                            self.apply();
                        }
                        if ui.add(egui::Button::new(tr("⟳  Reload")).min_size(egui::vec2(0.0, 28.0))).clicked() {
                            self.load_config();
                        }
                    });
                });
            });

            // Loading overlay over the form.
            let a = ui.ctx().animate_bool_with_time(ui.id().with("ip_busy"), busy, 0.2);
            if a > 0.0 {
                let p = ui.painter();
                p.rect_filled(area, 0.0, ui.visuals().panel_fill.gamma_multiply(0.75 * a));
                let c = area.center();
                let card = egui::Rect::from_center_size(c, egui::vec2(300.0, 120.0));
                p.rect(card, 12.0, ui.visuals().window_fill.gamma_multiply(a), ui.visuals().window_stroke);
                ui_util::paint_spinner(p, c - egui::vec2(0.0, 18.0), 16.0, ui_util::ACCENT.gamma_multiply(a), ui_util::now(ctx), 3.5);
                let dots = ".".repeat((ui_util::now(ctx) * 2.5) as usize % 3 + 1);
                p.text(
                    c + egui::vec2(0.0, 26.0),
                    egui::Align2::CENTER_CENTER,
                    format!("{}{dots}", trm(&busy_msg)),
                    egui::FontId::proportional(14.0),
                    ui.visuals().text_color().gamma_multiply(a),
                );
                ctx.request_repaint();
            }
        });
    }
}
