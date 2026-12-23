// SNMP Browser: Get / GetNext / Walk with optional auto refresh.

pub mod proto;
#[cfg(test)]
mod tests;

use crate::ui_util;
use eframe::egui;
use proto::{oid_name, oid_to_string, parse_oid, Client, Target, VarBind, Version};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

const PRESETS: &[(&str, &str)] = &[
    ("1.3.6.1.2.1.1", "system (walk)"),
    ("1.3.6.1.2.1.1.1.0", "sysDescr.0"),
    ("1.3.6.1.2.1.1.3.0", "sysUpTime.0"),
    ("1.3.6.1.2.1.1.5.0", "sysName.0"),
    ("1.3.6.1.2.1.1.6.0", "sysLocation.0"),
    ("1.3.6.1.2.1.2.2", "ifTable (walk)"),
    ("1.3.6.1.2.1.31.1.1", "ifXTable (walk)"),
    ("1.3.6.1.2.1.25", "host resources (walk)"),
    ("1.3.6.1.2.1.33", "UPS-MIB (walk)"),
    ("1.3.6.1.4.1", "enterprises (walk)"),
];

#[derive(Clone, Copy, PartialEq)]
enum Op {
    Get,
    GetNext,
    Walk,
    Refresh,
}

enum Evt {
    /// Values, number of OIDs skipped because the agent rejected them, elapsed ms.
    Rows(Op, Result<(Vec<VarBind>, usize), String>, u128),
    Progress(usize),
}

pub struct SnmpTool {
    host: String,
    port: u16,
    community: String,
    version: Version,
    timeout_ms: u64,
    retries: u32,
    oid: String,
    walk_max: usize,
    rows: Vec<VarBind>,
    selected: Option<usize>,
    auto: bool,
    auto_ms: u64,
    next_auto: Instant,
    busy: bool,
    status: String,
    is_err: bool,
    tx: Sender<Evt>,
    rx: Receiver<Evt>,
    ctx: egui::Context,
}

impl SnmpTool {
    pub fn new(ctx: egui::Context) -> Self {
        let (tx, rx) = channel();
        SnmpTool {
            host: "192.168.1.1".into(),
            port: 161,
            community: "public".into(),
            version: Version::V2c,
            timeout_ms: 2000,
            retries: 1,
            oid: "1.3.6.1.2.1.1".into(),
            walk_max: 2000,
            rows: Vec::new(),
            selected: None,
            auto: false,
            auto_ms: 5000,
            next_auto: Instant::now(),
            busy: false,
            status: "Enter the agent IP and an OID, then press Get / Get Next / Walk".into(),
            is_err: false,
            tx,
            rx,
            ctx,
        }
    }

    fn target(&self) -> Target {
        Target {
            host: self.host.clone(),
            port: self.port,
            community: self.community.clone(),
            version: self.version,
            timeout: Duration::from_millis(self.timeout_ms),
            retries: self.retries,
        }
    }

    fn start(&mut self, op: Op) {
        if self.busy {
            return;
        }
        let oids: Vec<Vec<u32>> = if op == Op::Refresh {
            self.rows.iter().map(|r| r.oid.clone()).collect()
        } else {
            match parse_oid(&self.oid) {
                Ok(o) => vec![o],
                Err(e) => {
                    self.set_status(e, true);
                    return;
                }
            }
        };
        if oids.is_empty() {
            return;
        }
        self.busy = true;
        self.set_status(
            match op {
                Op::Walk => format!("Walking {} ...", oid_to_string(&oids[0])),
                Op::Refresh => format!("Refreshing {} OIDs ...", oids.len()),
                _ => "Sending request ...".into(),
            },
            false,
        );
        let (t, tx, ctx, max) = (self.target(), self.tx.clone(), self.ctx.clone(), self.walk_max);
        std::thread::spawn(move || {
            let t0 = Instant::now();
            let r = Client::new(t).and_then(|mut c| match op {
                Op::Get => c.get(&oids).map(|v| (v, 0)),
                Op::GetNext => c.get_next(&oids).map(|v| (v, 0)),
                Op::Walk => {
                    let (tx2, ctx2) = (tx.clone(), ctx.clone());
                    c.walk(&oids[0], max, move |n| {
                        let _ = tx2.send(Evt::Progress(n));
                        ctx2.request_repaint();
                    })
                    .map(|v| (v, 0))
                }
                Op::Refresh => c.get_many(&oids).map(|(v, failed)| (v, failed.len())),
            });
            let _ = tx.send(Evt::Rows(op, r, t0.elapsed().as_millis()));
            ctx.request_repaint();
        });
    }

    fn set_status(&mut self, s: impl Into<String>, err: bool) {
        self.status = s.into();
        self.is_err = err;
    }

    fn process_events(&mut self) {
        while let Ok(e) = self.rx.try_recv() {
            match e {
                Evt::Progress(n) => self.set_status(format!("Walking ... {n} values"), false),
                Evt::Rows(op, r, ms) => {
                    self.busy = false;
                    match r {
                        Ok((v, skipped)) => {
                            let n = v.len();
                            match op {
                                Op::Walk => self.rows = v,
                                Op::Refresh => {
                                    for vb in v {
                                        if let Some(row) = self.rows.iter_mut().find(|r| r.oid == vb.oid) {
                                            row.value = vb.value;
                                        }
                                    }
                                }
                                Op::Get | Op::GetNext => {
                                    for vb in v {
                                        if op == Op::GetNext && !vb.value.is_exception() {
                                            self.oid = oid_to_string(&vb.oid);
                                        }
                                        match self.rows.iter_mut().find(|r| r.oid == vb.oid) {
                                            Some(row) => row.value = vb.value,
                                            None => self.rows.push(vb),
                                        }
                                    }
                                }
                            }
                            let what = match op {
                                Op::Walk => "Walk",
                                Op::Refresh => "Refresh",
                                Op::Get => "Get",
                                Op::GetNext => "GetNext",
                            };
                            if op == Op::Walk {
                                ui_util::toast(&self.ctx, ui_util::ToastKind::Success, format!("Walk finished — {n} values"));
                            }
                            if skipped > 0 {
                                self.set_status(format!("{what}: {n} value(s) in {ms} ms, {skipped} OID(s) rejected by the agent"), true);
                            } else {
                                self.set_status(format!("{what} OK — {n} value(s) in {ms} ms"), false);
                            }
                        }
                        Err(e) => self.set_status(e, true),
                    }
                }
            }
        }
    }

    fn copy_csv(&self, ui: &egui::Ui) {
        let mut s = ui_util::csv_row(&["OID", "Name", "Type", "Value"]);
        for r in &self.rows {
            s += &ui_util::csv_row(&[
                oid_to_string(&r.oid),
                oid_name(&r.oid).unwrap_or_default().to_string(),
                r.value.type_name().to_string(),
                r.value.to_string(),
            ]);
        }
        ui.ctx().copy_text(s);
    }

    pub fn show(&mut self, ctx: &egui::Context) {
        self.process_events();
        if self.auto && !self.busy && !self.rows.is_empty() && Instant::now() >= self.next_auto {
            self.next_auto = Instant::now() + Duration::from_millis(self.auto_ms.max(500));
            self.start(Op::Refresh);
        }
        if self.auto {
            ctx.request_repaint_after(Duration::from_millis(250));
        }

        ui_util::status_bar(ctx, "snmp_status", &self.status, self.is_err, self.busy);
        egui::TopBottomPanel::top("snmp_top").show(ctx, |ui| {
            ui.add_space(4.0);
            ui_util::page_header(ui, "📡", "SNMP Browser", "SNMP v1 / v2c — Get, Get Next, Walk");
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.label("Agent IP:");
                ui_util::text(ui, &mut self.host, 130.0);
                ui.label("Port:");
                ui.add(egui::DragValue::new(&mut self.port).range(1..=65535));
                ui.label("Version:");
                egui::ComboBox::from_id_salt("snmp_ver")
                    .selected_text(if self.version == Version::V1 { "v1" } else { "v2c" })
                    .width(60.0)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.version, Version::V1, "v1");
                        ui.selectable_value(&mut self.version, Version::V2c, "v2c");
                    });
                ui.label("Community:");
                ui_util::text(ui, &mut self.community, 90.0);
                ui.label("Timeout:");
                ui.add(egui::DragValue::new(&mut self.timeout_ms).range(100..=30000).suffix(" ms"));
                ui.label("Retries:");
                ui.add(egui::DragValue::new(&mut self.retries).range(0..=5));
            });
            ui.horizontal_wrapped(|ui| {
                ui.label("OID:");
                let r = ui_util::text(ui, &mut self.oid, 260.0);
                if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    self.start(Op::Get);
                }
                egui::ComboBox::from_id_salt("snmp_presets").selected_text("Presets").width(80.0).show_ui(ui, |ui| {
                    for (oid, name) in PRESETS {
                        if ui.selectable_label(false, format!("{name}  —  {oid}")).clicked() {
                            self.oid = oid.to_string();
                        }
                    }
                });
                ui.add_enabled_ui(!self.busy, |ui| {
                    if ui_util::primary_button(ui, "Get").clicked() {
                        self.start(Op::Get);
                    }
                    if ui.button("Get Next").clicked() {
                        self.start(Op::GetNext);
                    }
                    if ui_util::primary_button(ui, "🚶 Walk").clicked() {
                        self.start(Op::Walk);
                    }
                });
                ui.label("Max:");
                ui.add(egui::DragValue::new(&mut self.walk_max).range(10..=100000));
                if self.busy {
                    ui_util::spinner(ui, 20.0);
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.add_enabled_ui(!self.busy && !self.rows.is_empty(), |ui| {
                    if ui.button("⟳ Refresh values").clicked() {
                        self.start(Op::Refresh);
                    }
                });
                ui.checkbox(&mut self.auto, "Auto refresh every");
                ui.add(egui::DragValue::new(&mut self.auto_ms).range(500..=3_600_000).suffix(" ms"));
                ui.separator();
                if ui.button("Copy CSV").clicked() {
                    self.copy_csv(ui);
                    self.set_status(format!("Copied {} rows to clipboard", self.rows.len()), false);
                }
                if ui.button("Remove selected").clicked() {
                    if let Some(i) = self.selected.take() {
                        if i < self.rows.len() {
                            self.rows.remove(i);
                        }
                    }
                }
                if ui.button("Clear").clicked() {
                    self.rows.clear();
                    self.selected = None;
                }
                ui.label(format!("{} rows", self.rows.len()));
            });
            ui.add_space(2.0);
        });

        egui::CentralPanel::default().show(ctx, |ui| {
            if self.rows.is_empty() {
                if self.busy {
                    ui_util::loading_state(ui, &self.status, None);
                } else {
                    ui_util::empty_state(ui, "📡", "No values yet", "Enter the agent IP and an OID, then press Get or Walk");
                }
                return;
            }
            let rows = &self.rows;
            let dbl = ui_util::table(
                ui,
                "snmp_table",
                &[("OID", 230.0), ("Name", 170.0), ("Type", 100.0), ("Value", 200.0)],
                rows.len(),
                &mut self.selected,
                |r, c| {
                    let vb = &rows[r];
                    match c {
                        0 => oid_to_string(&vb.oid),
                        1 => oid_name(&vb.oid).unwrap_or_default(),
                        2 => vb.value.type_name(),
                        _ => vb.value.to_string(),
                    }
                },
            );
            if let Some(r) = dbl {
                self.oid = oid_to_string(&self.rows[r].oid);
            }
        });
    }
}
