// SNMP Browser: Get / GetNext / Walk / Set with optional auto refresh.

pub mod proto;
#[cfg(test)]
mod tests;

use crate::i18n::{tr, trm};
use crate::ui_util::{self, field, fields, number, switch};
use crate::write_box::WriteBox;
use eframe::egui;
use proto::{edit_text, oid_name, oid_to_string, parse_oid, value_from_text, Client, Target, VarBind, Version, SET_TYPES};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

const PRESETS: &[(&str, &str)] = &[
    ("1.3.6.1.2.1.1", "About the device"),
    ("1.3.6.1.2.1.1.1.0", "Description"),
    ("1.3.6.1.2.1.1.3.0", "Time since start"),
    ("1.3.6.1.2.1.1.5.0", "Name"),
    ("1.3.6.1.2.1.1.6.0", "Location"),
    ("1.3.6.1.2.1.2.2", "Network ports"),
    ("1.3.6.1.2.1.31.1.1", "Network ports (64-bit counters)"),
    ("1.3.6.1.2.1.25", "Computer: CPU, memory, disks"),
    ("1.3.6.1.2.1.33", "UPS: battery, power"),
    ("1.3.6.1.4.1", "Values of the manufacturer"),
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
    /// OID, result of Set, and the value read back after it.
    Set(Vec<u32>, Result<(), String>, Option<VarBind>),
}

/// Open "write a value" dialog.
struct SetDlg {
    oid: String,
    kind: &'static str,
    input: WriteBox,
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
    write: Option<SetDlg>,
    write_community: String,
    rows: Vec<VarBind>,
    selected: Option<usize>,
    advanced: bool,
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
            write: None,
            write_community: "private".into(),
            rows: Vec::new(),
            selected: None,
            advanced: false,
            auto: false,
            auto_ms: 5000,
            next_auto: Instant::now(),
            busy: false,
            status: "Enter the IP address of the device, choose what to read and press Read".into(),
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
                    let mut v = c.walk(&oids[0], max, move |n| {
                        let _ = tx2.send(Evt::Progress(n));
                        ctx2.request_repaint();
                    })?;
                    if v.is_empty() {
                        // There is nothing below a single value: read the value itself.
                        v = c.get(&oids).unwrap_or_default();
                        v.retain(|vb| !vb.value.is_exception());
                    }
                    Ok((v, 0))
                }
                Op::Refresh => c.get_many(&oids).map(|(v, failed)| (v, failed.len())),
            });
            let _ = tx.send(Evt::Rows(op, r, t0.elapsed().as_millis()));
            ctx.request_repaint();
        });
    }

    fn open_write(&mut self) {
        let row = self.selected.and_then(|i| self.rows.get(i)).cloned();
        let row = row.or_else(|| self.rows.iter().find(|r| parse_oid(&self.oid).is_ok_and(|o| o == r.oid)).cloned());
        let (kind, text) = row.as_ref().map_or(("INTEGER", String::new()), |r| edit_text(&r.value));
        let oid = row.map_or_else(|| self.oid.clone(), |r| oid_to_string(&r.oid));
        self.write = Some(SetDlg { oid, kind, input: WriteBox { text, ..Default::default() } });
    }

    fn write_window(&mut self, ctx: &egui::Context) {
        let ready = !self.busy;
        let Some(w) = self.write.as_mut() else { return };
        let (mut open, mut send) = (true, false);
        egui::Window::new(tr("Write a value"))
            .id(egui::Id::new("snmp_write"))
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(ctx.screen_rect().center())
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .show(ctx, |ui| {
                ui.set_width(430.0);
                egui::Grid::new("snmp_write_grid").num_columns(2).spacing([16.0, 6.0]).show(ui, |ui| {
                    ui.label(tr("OID:"));
                    ui_util::text(ui, &mut w.oid, 260.0);
                    ui.end_row();
                    ui.label(tr("Name:"));
                    ui.label(parse_oid(&w.oid).ok().and_then(|o| oid_name(&o)).unwrap_or_default());
                    ui.end_row();
                    ui.label(tr("Type:"));
                    egui::ComboBox::from_id_salt("snmp_set_type").selected_text(w.kind).width(180.0).show_ui(ui, |ui| {
                        for t in SET_TYPES {
                            ui.selectable_value(&mut w.kind, t, t);
                        }
                    });
                    ui.end_row();
                    ui.label(tr("New value:"));
                    w.input.value_ui(ui);
                    ui.end_row();
                    ui.label(tr("Write community:"));
                    ui_util::text(ui, &mut self.write_community, 120.0);
                    ui.end_row();
                });
                ui.add_space(8.0);
                ui.add_enabled_ui(ready && !w.input.busy, |ui| send = ui_util::primary_button(ui, "Write").clicked());
                w.input.status_ui(ui);
            });
        if send {
            // The text is sent as typed: spaces count in an OCTET STRING.
            match parse_oid(&w.oid).and_then(|oid| Ok(VarBind { oid, value: value_from_text(w.kind, &w.input.value())? })) {
                Ok(vb) => {
                    w.input.start();
                    self.send_set(vb);
                }
                Err(e) => w.input.status = Some(Err(e)),
            }
        }
        if !open {
            self.write = None;
        }
    }

    fn send_set(&mut self, vb: VarBind) {
        self.busy = true;
        self.set_status("Sending request ...", false);
        let read = self.target();
        let write = Target { community: self.write_community.clone(), ..read.clone() };
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let oid = vb.oid.clone();
            let r = Client::new(write).and_then(|mut c| c.set(vb));
            // Shows what the device really has now.
            let now = if r.is_ok() { Client::new(read).and_then(|mut c| c.get(&[oid.clone()])).ok().and_then(|mut v| v.pop()) } else { None };
            let _ = tx.send(Evt::Set(oid, r, now));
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
                Evt::Set(oid, r, now) => {
                    self.busy = false;
                    let name = oid_to_string(&oid);
                    match &r {
                        Ok(()) => self.set_status(format!("Written: {name}"), false),
                        Err(e) => self.set_status(format!("Cannot write {name}: {e}"), true),
                    }
                    if let Some(w) = &mut self.write {
                        w.input.finish(r);
                    }
                    if let Some(vb) = now {
                        match self.rows.iter_mut().find(|r| r.oid == vb.oid) {
                            Some(row) => row.value = vb.value,
                            None => self.rows.push(vb),
                        }
                    }
                }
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
                            if op == Op::Walk && n > 0 {
                                ui_util::toast(&self.ctx, ui_util::ToastKind::Success, format!("Walk finished — {n} values"));
                            }
                            if n == 0 {
                                self.set_status("The device has no values at this OID", true);
                            } else if skipped > 0 {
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

    fn device_ui(&mut self, ui: &mut egui::Ui) {
        let mut read = false;
        fields(ui, |ui| {
            field(ui, true, tr("IP address of the device"), 150.0, |ui| {
                let r = ui_util::text(ui, &mut self.host, 140.0);
                read = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            });
            field(ui, true, "Community", 110.0, |ui| ui_util::text(ui, &mut self.community, 100.0).on_hover_text(tr("Like a password for reading. Often public.")));
            if self.advanced {
                field(ui, true, tr("Version"), 110.0, |ui| ui_util::segmented(ui, &mut self.version, &[(Version::V1, "v1"), (Version::V2c, "v2c")]));
                field(ui, true, tr("Port"), 60.0, |ui| number(ui, egui::DragValue::new(&mut self.port).range(1..=65535)));
                field(ui, true, tr("Wait for an answer"), 100.0, |ui| number(ui, egui::DragValue::new(&mut self.timeout_ms).range(100..=30000).suffix(" ms")));
                field(ui, true, tr("Retries"), 60.0, |ui| number(ui, egui::DragValue::new(&mut self.retries).range(0..=5)));
                field(ui, true, tr("Most values to read"), 90.0, |ui| number(ui, egui::DragValue::new(&mut self.walk_max).range(10..=100000)));
            }
        });
        if read {
            self.read();
        }
    }

    /// One value ends in .0; anything else is a group that has to be walked.
    fn is_single(&self) -> bool {
        self.oid.trim().ends_with(".0")
    }

    fn read(&mut self) {
        self.start(if self.is_single() { Op::Get } else { Op::Walk });
    }

    fn oid_ui(&mut self, ui: &mut egui::Ui) {
        fields(ui, |ui| {
            field(ui, true, tr("Common values"), 260.0, |ui| {
                let now = PRESETS.iter().find(|p| p.0 == self.oid.trim()).map_or(tr("Other (enter the OID)"), |p| tr(p.1));
                egui::ComboBox::from_id_salt("snmp_presets").selected_text(now).width(250.0).show_ui(ui, |ui| {
                    for (oid, name) in PRESETS {
                        ui.selectable_value(&mut self.oid, oid.to_string(), tr(name)).on_hover_text(*oid);
                    }
                });
            });
            let mut read = false;
            field(ui, true, "OID", 230.0, |ui| {
                let r = ui_util::text(ui, &mut self.oid, 220.0);
                read = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            });
            field(ui, !self.busy, "", 260.0, |ui| {
                read |= ui_util::primary_button(ui, "▶ Read").clicked();
                if ui.button(tr("✏ Write...")).clicked() {
                    self.open_write();
                }
                ui.menu_button(tr("More ⏷"), |ui| {
                    for (op, name) in [(Op::Get, tr("Get: only this OID")), (Op::GetNext, tr("Get Next: the OID after this")), (Op::Walk, tr("Walk: everything below this OID"))] {
                        if ui.button(name).clicked() {
                            self.start(op);
                            ui.close_menu();
                        }
                    }
                });
            });
            if read {
                self.read();
            }
        });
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
        ui_util::top_panel(ctx, "snmp_top", |ui| {
            ui_util::page_header(ui, "📡", "SNMP Browser", "Read and write values of network devices, UPS and printers", "snmp");
            let mut more = self.advanced;
            ui_util::step(ui, 1, tr("Which device"), Some(&mut more), |ui| self.device_ui(ui));
            self.advanced = more;
            ui_util::step(ui, 2, tr("Choose what to read"), None, |ui| self.oid_ui(ui));
        });

        let frame = egui::Frame::central_panel(&ctx.style()).inner_margin(egui::Margin::symmetric(12.0, 4.0));
        egui::CentralPanel::default().frame(frame).show(ctx, |ui| {
            if self.rows.is_empty() {
                if self.busy {
                    ui_util::loading_state(ui, &self.status, None);
                } else {
                    ui_util::empty_state(ui, "📡", "No values yet", "Fill in steps 1 and 2, then press Read. The values appear here.");
                }
                return;
            }
            ui.horizontal_wrapped(|ui| {
                ui.strong(trm(&format!("{} rows", self.rows.len())));
                ui.add_enabled_ui(!self.busy, |ui| {
                    if ui.button(tr("⟳ Refresh")).clicked() {
                        self.start(Op::Refresh);
                    }
                });
                switch(ui, &mut self.auto, tr("Repeat every"));
                number(ui, egui::DragValue::new(&mut self.auto_ms).range(500..=3_600_000).suffix(" ms"));
                if ui.add_enabled(self.selected.is_some(), egui::Button::new(tr("Remove"))).clicked() {
                    if let Some(i) = self.selected.take() {
                        if i < self.rows.len() {
                            self.rows.remove(i);
                        }
                    }
                }
                if ui.button(tr("Clear")).clicked() {
                    self.rows.clear();
                    self.selected = None;
                }
                if ui.button(tr("Copy CSV")).clicked() {
                    self.copy_csv(ui);
                    self.set_status(format!("Copied {} rows to clipboard", self.rows.len()), false);
                }
            });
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
        self.write_window(ctx);
    }
}
