// BACnet/IP Explorer: discover devices, list objects, read any property, write present values.

mod bac0;
pub mod proto;
#[cfg(test)]
mod tests;

use crate::i18n::{raise, tr, trm};
use crate::ui_util::{self, field, fields, number, switch};
use crate::write_box::WriteBox;
use eframe::egui;
use proto::*;
use std::net::Ipv4Addr;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq)]
pub struct ObjRow {
    pub id: ObjectId,
    pub name: String,
    pub value: String,
    pub units: String,
    pub status: String,
}

#[derive(Clone, Copy, PartialEq)]
enum Engine {
    Native,
    Bac0,
}

impl Engine {
    fn name(self) -> &'static str {
        match self {
            Engine::Native => "Built-in",
            Engine::Bac0 => "BAC0 (Python)",
        }
    }

    fn file() -> Option<std::path::PathBuf> {
        ui_util::data_dir("APPDATA").map(|d| d.join("bacnet_engine.txt"))
    }

    fn load() -> Engine {
        let s = Engine::file().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
        if s.trim() == "bac0" { Engine::Bac0 } else { Engine::Native }
    }

    fn save(self) {
        if let Some(p) = Engine::file() {
            let _ = std::fs::create_dir_all(p.parent().unwrap());
            let _ = std::fs::write(p, if self == Engine::Bac0 { "bac0" } else { "native" });
        }
    }
}

enum Cmd {
    Engine(Engine),
    Timing(Duration, u32),
    Discover { dest: String, range: Option<(u32, u32)>, wait: Duration, local_bcasts: Vec<Ipv4Addr> },
    AddByIp(String),
    ReadObjects(Device),
    Refresh(Device, Vec<ObjectId>),
    ReadProp { dev: Device, obj: ObjectId, prop: u32, index: Option<u32> },
    /// Reads what the write dialog shows about an object.
    Point(Device, ObjectId),
    /// Writes the present value; None releases the priority.
    Write { dev: Device, obj: ObjectId, value: Option<String>, priority: u8 },
}

enum Evt {
    Ready(Result<u16, String>),
    /// Result of installing BAC0.
    Installed(Result<(), String>),
    Devices(Result<Vec<(Device, String)>, String>),
    Progress(String, Option<f32>),
    Objects(u32, Result<Vec<ObjRow>, String>),
    /// Refreshed rows, plus the error that stopped the refresh early (if any).
    Values(u32, Vec<ObjRow>, Option<String>),
    /// Broadcast address and label of each local IPv4 subnet.
    Subnets(Vec<(Ipv4Addr, String)>),
    Prop(Result<String, String>),
    /// The object as it is now, and the priorities in use.
    Point(u32, Result<ObjRow, String>, String),
    Written(u32, ObjectId, Result<(), String>),
}

/// Open "write a value" dialog.
struct PointDlg {
    dev: Device,
    row: ObjRow,
    priorities: String,
    priority: u8,
    input: WriteBox,
}

/// Names of the priorities that the BACnet standard assigns.
const PRIORITIES: [&str; 16] = [
    "Manual life safety", "Automatic life safety", "", "", "Critical equipment", "Minimum on/off", "", "Manual operator", "", "", "",
    "", "", "", "", "Lowest",
];

fn priority_label(p: u8) -> String {
    match PRIORITIES[p as usize - 1] {
        "" => p.to_string(),
        n => format!("{p} — {}", tr(n)),
    }
}

/// The priorities in use, e.g. "8 = active, 16 = inactive".
fn priorities_text(kind: u16, r: Result<Vec<Value>, BacError>) -> String {
    match r {
        Ok(v) if v.len() == 16 => {
            let used: Vec<String> = (1..)
                .zip(&v)
                .filter(|(_, x)| **x != Value::Null)
                .map(|(p, x)| format!("{p} = {}", format_value(kind, PROP_PRESENT_VALUE, std::slice::from_ref(x))))
                .collect();
            if used.is_empty() { "none".into() } else { used.join(", ") }
        }
        Ok(v) => format_value(kind, PROP_PRIORITY_ARRAY, &v),
        Err(BacError::Error { class: 2, .. }) => "This object has no priorities".into(),
        Err(e) => e.to_string(),
    }
}

pub fn write_value(c: &mut dyn Bus, dev: &Device, obj: ObjectId, value: Option<&str>, priority: u8) -> Result<(), String> {
    let v = match value {
        None => Value::Null,
        Some(text) => {
            let current = match c.read_property(dev, obj, PROP_PRESENT_VALUE, None) {
                Ok(v) => v,
                Err(BacError::Error { .. }) => Vec::new(),
                Err(e) => return Err(e.to_string()),
            };
            value_from_text(obj.kind, &current, text)?
        }
    };
    c.write_property(dev, obj, PROP_PRESENT_VALUE, &enc_value(&v)?, priority).map_err(|e| e.to_string())
}

/// Reads name / present value / units / status of one object, preferring ReadPropertyMultiple.
pub fn read_row(c: &mut dyn Bus, dev: &Device, id: ObjectId, use_rpm: &mut bool) -> Result<ObjRow, BacError> {
    let mut row = ObjRow { id, name: String::new(), value: String::new(), units: String::new(), status: String::new() };
    let mut props = vec![PROP_OBJECT_NAME];
    if has_present_value(id.kind) {
        props.extend([PROP_PRESENT_VALUE, PROP_STATUS_FLAGS]);
    }
    if matches!(id.kind, 0 | 1 | 2 | 12 | 23 | 24 | 45 | 46 | 48) {
        props.push(PROP_UNITS);
    }
    let set = |row: &mut ObjRow, p: u32, v: Result<Vec<Value>, BacError>| {
        let text = match v {
            Ok(v) => format_value(id.kind, p, &v),
            Err(BacError::Error { .. }) => String::new(),
            Err(e) => format!("<{e}>"),
        };
        match p {
            PROP_OBJECT_NAME => row.name = text,
            PROP_PRESENT_VALUE => row.value = text,
            PROP_UNITS => row.units = text,
            _ => row.status = text,
        }
    };
    if *use_rpm {
        match c.read_multiple(dev, id, &props) {
            Ok(results) => {
                for (p, v) in results {
                    set(&mut row, p, v);
                }
                return Ok(row);
            }
            // Device without ReadPropertyMultiple: fall back to ReadProperty.
            Err(BacError::Reject(_)) | Err(BacError::Abort(_)) | Err(BacError::Error { class: 5, .. }) => *use_rpm = false,
            Err(e) => return Err(e),
        }
    }
    for p in props {
        let v = c.read_property(dev, id, p, None);
        if matches!(v, Err(BacError::Timeout) | Err(BacError::Io(_))) {
            return Err(v.unwrap_err());
        }
        set(&mut row, p, v);
    }
    Ok(row)
}

/// Broadcast address of every local IPv4 subnet, e.g. (192.168.1.255, "Ethernet 192.168.1.20/24").
fn local_subnets() -> Vec<(Ipv4Addr, String)> {
    let mut list = Vec::new();
    for (ip, prefix, name) in crate::ip_changer::local_ipv4() {
        let (Ok(ip), Ok(prefix)) = (ip.parse::<Ipv4Addr>(), prefix.parse::<u32>()) else { continue };
        if let Some(b) = subnet_broadcast(ip, prefix) {
            if !list.iter().any(|(x, _)| *x == b) {
                list.push((b, format!("{name} {ip}/{prefix}")));
            }
        }
    }
    list
}

/// The device at `addr`, found with a unicast Who-Is.
fn who_is_at(c: &mut dyn Bus, addr: std::net::SocketAddr) -> Vec<Device> {
    let mut found = c.who_is(addr, false, None, Duration::from_secs(1)).unwrap_or_default();
    // Other devices may announce themselves at the same time.
    found.retain(|d| d.addr == addr);
    found
}

fn worker(engine: Engine, cmds: Receiver<Cmd>, evts: Sender<Evt>, ctx: egui::Context) {
    let send = |e: Evt| {
        let _ = evts.send(e);
        ctx.request_repaint();
    };
    let open = |engine: Engine| -> Option<Box<dyn Bus>> {
        if engine == Engine::Bac0 {
            send(Evt::Ready(Ok(DEFAULT_PORT)));
            return Some(Box::new(bac0::Bac0::new(DEFAULT_PORT)));
        }
        match Client::new(DEFAULT_PORT) {
            Ok(c) => {
                send(Evt::Ready(Ok(c.local_port)));
                Some(Box::new(c))
            }
            Err(e) => {
                send(Evt::Ready(Err(e)));
                None
            }
        }
    };
    let mut bus = open(engine);
    let mut use_rpm = true;
    let send_point = |c: &mut dyn Bus, dev: &Device, obj: ObjectId, use_rpm: &mut bool| {
        let row = read_row(c, dev, obj, use_rpm).map_err(|e| e.to_string());
        let priorities = match &row {
            Ok(_) => priorities_text(obj.kind, c.read_property(dev, obj, PROP_PRIORITY_ARRAY, None)),
            Err(_) => String::new(),
        };
        send(Evt::Point(dev.instance, row, priorities));
    };
    let device_name = |c: &mut dyn Bus, d: &Device| {
        c.read_property(d, ObjectId::new(OBJ_DEVICE, d.instance), PROP_OBJECT_NAME, None)
            .map(|v| format_value(OBJ_DEVICE, PROP_OBJECT_NAME, &v))
            .unwrap_or_default()
    };
    while let Ok(cmd) = cmds.recv() {
        if let Cmd::Engine(e) = cmd {
            drop(bus.take()); // both engines need UDP 47808
            bus = open(e);
            continue;
        }
        let Some(c) = bus.as_deref_mut() else {
            let e = || "BACnet engine is not running".to_string();
            match cmd {
                Cmd::Discover { .. } | Cmd::AddByIp(_) => send(Evt::Devices(Err(e()))),
                Cmd::ReadObjects(d) => send(Evt::Objects(d.instance, Err(e()))),
                Cmd::Refresh(d, _) => send(Evt::Values(d.instance, Vec::new(), Some(e()))),
                Cmd::ReadProp { .. } => send(Evt::Prop(Err(e()))),
                Cmd::Point(d, _) => send(Evt::Point(d.instance, Err(e()), String::new())),
                Cmd::Write { dev, obj, .. } => send(Evt::Written(dev.instance, obj, Err(e()))),
                Cmd::Timing(..) | Cmd::Engine(_) => {}
            }
            continue;
        };
        match cmd {
            Cmd::Engine(_) => {}
            Cmd::Timing(t, r) => c.set_timing(t, r),
            Cmd::Discover { dest, range, wait, local_bcasts } => {
                let r = parse_broadcast(&dest).and_then(|a| {
                    let bcast = match a {
                        std::net::SocketAddr::V4(v4) => v4.ip().is_broadcast() || local_bcasts.contains(v4.ip()),
                        _ => false,
                    };
                    c.who_is(a, bcast, range, wait).map_err(|e| e.to_string())
                });
                let r = r.map(|devs| {
                    devs.into_iter()
                        .map(|d| {
                            let n = device_name(c, &d);
                            (d, n)
                        })
                        .collect()
                });
                send(Evt::Devices(r));
            }
            Cmd::AddByIp(ip) => {
                let r = parse_addr(&ip).and_then(|addr| {
                    let probe = Device { instance: WILDCARD_INSTANCE, addr, net: None, max_apdu: 480, segmentation: 3, vendor_id: 0 };
                    let v = match c.read_property(&probe, ObjectId::new(OBJ_DEVICE, WILDCARD_INSTANCE), PROP_OBJECT_IDENTIFIER, None) {
                        Ok(v) => v,
                        Err(BacError::Timeout) => return Err(format!("{addr}: {}", BacError::Timeout)),
                        // Some devices do not know the wildcard instance: ask them with a unicast Who-Is.
                        Err(e) => {
                            let found = who_is_at(c, addr);
                            if found.is_empty() {
                                return Err(format!("{addr}: {e}"));
                            }
                            return Ok(found.into_iter().map(|d| {
                                let n = device_name(c, &d);
                                (d, n)
                            }).collect());
                        }
                    };
                    match v.first() {
                        Some(Value::Object(o)) if o.kind == OBJ_DEVICE => {
                            let d = Device { instance: o.instance, ..probe };
                            let n = device_name(c, &d);
                            Ok(vec![(d, n)])
                        }
                        _ => Err(format!("{addr}: unexpected reply")),
                    }
                });
                send(Evt::Devices(r));
            }
            Cmd::ReadObjects(dev) => {
                use_rpm = true;
                let r = (|| {
                    let list = c.read_object_list(&dev, &mut |i, n| send(Evt::Progress(format!("Reading object list {i}/{n}"), Some(i as f32 / n.max(1) as f32))))?;
                    let mut rows = Vec::with_capacity(list.len());
                    for (i, id) in list.iter().enumerate() {
                        rows.push(read_row(c, &dev, *id, &mut use_rpm)?);
                        if i % 5 == 0 {
                            send(Evt::Progress(format!("Reading objects {}/{}", i + 1, list.len()), Some((i + 1) as f32 / list.len().max(1) as f32)));
                        }
                    }
                    Ok::<_, BacError>(rows)
                })();
                send(Evt::Objects(dev.instance, r.map_err(|e| e.to_string())));
            }
            Cmd::Refresh(dev, ids) => {
                let mut rows = Vec::new();
                let mut err = None;
                for id in ids {
                    match read_row(c, &dev, id, &mut use_rpm) {
                        Ok(r) => rows.push(r),
                        Err(e) => {
                            err = Some(format!("Refresh failed at {id}: {e}"));
                            break;
                        }
                    }
                }
                send(Evt::Values(dev.instance, rows, err));
            }
            Cmd::ReadProp { dev, obj, prop, index } => {
                let r = c.read_property(&dev, obj, prop, index).map(|v| format_value(obj.kind, prop, &v)).map_err(|e| e.to_string());
                send(Evt::Prop(r));
            }
            Cmd::Point(dev, obj) => send_point(c, &dev, obj, &mut use_rpm),
            Cmd::Write { dev, obj, value, priority } => {
                let r = write_value(c, &dev, obj, value.as_deref(), priority);
                let ok = r.is_ok();
                send(Evt::Written(dev.instance, obj, r));
                if ok {
                    send_point(c, &dev, obj, &mut use_rpm);
                }
            }
        }
    }
}

pub struct BacnetTool {
    cmd: Sender<Cmd>,
    evt: Receiver<Evt>,
    evt_tx: Sender<Evt>,
    engine: Engine,
    bac0_installed: bool,
    local_port: Option<u16>,
    advanced: bool,
    /// Shows the row that reads any property.
    show_read: bool,
    bcast: String,
    wait_ms: u64,
    use_range: bool,
    range: (u32, u32),
    add_ip: String,
    timeout_ms: u64,
    retries: u32,
    devices: Vec<(Device, String)>,
    selected_dev: Option<usize>,
    objects: Vec<ObjRow>,
    objects_of: Option<u32>,
    selected_obj: Option<usize>,
    filter: String,
    auto: bool,
    auto_ms: u64,
    next_auto: Instant,
    busy: bool,
    refreshing: bool,
    subnets: Vec<(Ipv4Addr, String)>,
    progress: Option<f32>,
    ctx: egui::Context,
    refresh_count: u64,
    // manual read
    m_type: u16,
    m_inst: u32,
    m_prop: u32,
    m_use_index: bool,
    m_index: u32,
    m_result: String,
    write: Option<PointDlg>,
    /// Kept for the next object.
    write_priority: u8,
    status: String,
    is_err: bool,
}

impl BacnetTool {
    pub fn new(ctx: egui::Context) -> Self {
        let (cmd, cmd_rx) = channel();
        let (evt_tx, evt) = channel();
        let engine = Engine::load();
        {
            // Look up local subnets in the background for the broadcast drop-down.
            let (tx, ctx) = (evt_tx.clone(), ctx.clone());
            std::thread::spawn(move || {
                let _ = tx.send(Evt::Subnets(local_subnets()));
                ctx.request_repaint();
            });
        }
        std::thread::Builder::new()
            .name("bacnet-worker".into())
            .spawn({
                let (ctx, tx) = (ctx.clone(), evt_tx.clone());
                move || worker(engine, cmd_rx, tx, ctx)
            })
            .expect("cannot start BACnet thread");
        BacnetTool {
            cmd,
            evt,
            evt_tx,
            engine,
            bac0_installed: bac0::is_installed(),
            local_port: None,
            advanced: false,
            show_read: false,
            bcast: "255.255.255.255".into(),
            wait_ms: 3000,
            use_range: false,
            range: (0, WILDCARD_INSTANCE),
            add_ip: String::new(),
            timeout_ms: 2000,
            retries: 1,
            devices: Vec::new(),
            selected_dev: None,
            objects: Vec::new(),
            objects_of: None,
            selected_obj: None,
            filter: String::new(),
            auto: false,
            auto_ms: 5000,
            next_auto: Instant::now(),
            busy: false,
            refreshing: false,
            subnets: Vec::new(),
            progress: None,
            ctx: ctx.clone(),
            refresh_count: 0,
            m_type: 0,
            m_inst: 0,
            m_prop: PROP_PRESENT_VALUE,
            m_use_index: false,
            m_index: 0,
            m_result: String::new(),
            write: None,
            write_priority: 8,
            status: "Press Find devices".into(),
            is_err: false,
        }
    }

    fn send(&mut self, c: Cmd, busy_msg: &str) {
        let _ = self.cmd.send(Cmd::Timing(Duration::from_millis(self.timeout_ms), self.retries));
        let _ = self.cmd.send(c);
        self.progress = None;
        self.busy = true;
        self.set_status(busy_msg, false);
    }

    fn set_status(&mut self, s: impl Into<String>, err: bool) {
        self.status = s.into();
        self.is_err = err;
    }

    fn device(&self) -> Option<Device> {
        self.selected_dev.and_then(|i| self.devices.get(i)).map(|d| d.0.clone())
    }

    fn process_events(&mut self) {
        while let Ok(e) = self.evt.try_recv() {
            match e {
                Evt::Ready(Ok(p)) => {
                    self.local_port = Some(p);
                    if p != DEFAULT_PORT {
                        self.set_status(
                            format!("UDP 47808 is in use by another program — using port {p}; broadcast I-Am replies may be missed"),
                            true,
                        );
                    }
                }
                Evt::Ready(Err(e)) => self.set_status(e, true),
                Evt::Installed(r) => {
                    self.busy = false;
                    self.bac0_installed = bac0::is_installed();
                    match r {
                        Ok(()) => {
                            ui_util::toast(&self.ctx, ui_util::ToastKind::Success, "BAC0 installed");
                            self.set_status("BAC0 installed — press Who-Is", false);
                        }
                        Err(e) => self.set_status(format!("Cannot install BAC0: {e}"), true),
                    }
                }
                Evt::Progress(s, p) => {
                    self.status = s;
                    self.progress = p;
                }
                Evt::Devices(r) => {
                    self.busy = false;
                    match r {
                        Ok(list) => {
                            let n = list.len();
                            for (d, name) in list {
                                match self.devices.iter_mut().find(|x| x.0.instance == d.instance) {
                                    Some(x) => *x = (d, name),
                                    None => self.devices.push((d, name)),
                                }
                            }
                            self.devices.sort_by_key(|d| d.0.instance);
                            self.set_status(format!("{n} device(s) answered — {} in list", self.devices.len()), n == 0);
                            if n > 0 {
                                ui_util::toast(&self.ctx, ui_util::ToastKind::Success, format!("Found {n} BACnet device(s)"));
                            }
                        }
                        Err(e) => self.set_status(e, true),
                    }
                }
                Evt::Objects(inst, r) => {
                    self.busy = false;
                    match r {
                        Ok(rows) => {
                            self.set_status(format!("Device {inst}: {} objects", rows.len()), false);
                            ui_util::toast(&self.ctx, ui_util::ToastKind::Success, format!("Device {inst}: {} objects loaded", rows.len()));
                            self.objects = rows;
                            self.objects_of = Some(inst);
                            self.selected_obj = None;
                        }
                        Err(e) => self.set_status(format!("Device {inst}: {e}"), true),
                    }
                }
                Evt::Values(inst, rows, err) => {
                    self.refreshing = false;
                    if self.objects_of == Some(inst) {
                        for r in rows {
                            if let Some(o) = self.objects.iter_mut().find(|o| o.id == r.id) {
                                *o = r;
                            }
                        }
                        match err {
                            Some(e) => self.set_status(e, true),
                            None => {
                                self.refresh_count += 1;
                                self.set_status(format!("Values refreshed (#{})", self.refresh_count), false);
                            }
                        }
                    }
                }
                Evt::Subnets(list) => self.subnets = list,
                Evt::Point(inst, r, priorities) => match r {
                    Ok(row) => {
                        if self.objects_of == Some(inst) {
                            if let Some(o) = self.objects.iter_mut().find(|o| o.id == row.id) {
                                *o = row.clone();
                            }
                        }
                        if let Some(w) = self.write.as_mut().filter(|w| w.dev.instance == inst && w.row.id == row.id) {
                            w.priorities = priorities;
                            w.row = row;
                        }
                    }
                    Err(e) => self.set_status(format!("Device {inst}: {e}"), true),
                },
                Evt::Written(inst, obj, r) => {
                    match &r {
                        Ok(()) => self.set_status(format!("Written: {obj}"), false),
                        Err(e) => self.set_status(format!("Cannot write {obj}: {e}"), true),
                    }
                    if let Some(w) = self.write.as_mut().filter(|w| w.dev.instance == inst && w.row.id == obj) {
                        w.input.finish(r);
                    }
                }
                Evt::Prop(r) => {
                    self.busy = false;
                    match r {
                        Ok(v) => {
                            self.m_result = v;
                            self.set_status("ReadProperty OK", false);
                        }
                        Err(e) => {
                            self.m_result.clear();
                            self.set_status(e, true);
                        }
                    }
                }
            }
        }
    }

    fn engine_ui(&mut self, ui: &mut egui::Ui) {
        ui.add_enabled_ui(!self.busy && !self.refreshing, |ui| {
            let before = self.engine;
            ui_util::segmented(ui, &mut self.engine, &[Engine::Native, Engine::Bac0].map(|e| (e, tr(e.name()))));
            if self.engine != before {
                self.engine.save();
                let _ = self.cmd.send(Cmd::Engine(self.engine));
                self.set_status(format!("BACnet engine: {}", self.engine.name()), false);
            }
            if self.engine == Engine::Bac0 && !self.bac0_installed {
                let b = ui.button(tr("⬇ Install BAC0")).on_hover_text(tr("Downloads BAC0 from PyPI into a private Python environment (needs Python 3.10+)"));
                if b.clicked() {
                    self.busy = true;
                    self.progress = None;
                    self.set_status("Installing BAC0 ...", false);
                    let (tx, ctx) = (self.evt_tx.clone(), self.ctx.clone());
                    std::thread::spawn(move || {
                        let _ = tx.send(Evt::Installed(bac0::install()));
                        ctx.request_repaint();
                    });
                }
            }
        });
    }

    fn visible_objects(&self) -> Vec<usize> {
        let f = self.filter.to_lowercase();
        (0..self.objects.len())
            .filter(|i| {
                let o = &self.objects[*i];
                f.is_empty() || o.name.to_lowercase().contains(&f) || o.id.to_string().contains(&f)
            })
            .collect()
    }

    pub fn show(&mut self, ctx: &egui::Context) {
        self.process_events();
        if self.auto && !self.busy && !self.refreshing && !self.objects.is_empty() && Instant::now() >= self.next_auto {
            self.next_auto = Instant::now() + Duration::from_millis(self.auto_ms.max(1000));
            self.start_refresh();
        }
        if self.auto {
            ctx.request_repaint_after(Duration::from_millis(250));
        }

        ui_util::status_bar(ctx, "bacnet_status", &self.status, self.is_err, self.busy || self.refreshing);

        ui_util::top_panel(ctx, "bacnet_top", |ui| {
            ui_util::page_header(ui, "🏢", "BACnet/IP Explorer", "Find BACnet/IP devices, read their values and command points", "bacnet");
            let mut more = self.advanced;
            ui_util::step(ui, 1, tr("Find devices"), Some(&mut more), |ui| self.find_ui(ui));
            self.advanced = more;
        });

        let frame = egui::Frame::central_panel(&ctx.style()).inner_margin(egui::Margin::symmetric(12.0, 4.0));
        if self.devices.is_empty() {
            egui::CentralPanel::default().frame(frame).show(ctx, |ui| {
                if self.busy {
                    ui_util::loading_state(ui, &self.status, self.progress);
                } else {
                    ui_util::empty_state(ui, "🏢", "No devices yet", "Press Find devices. This computer must be in the same network as the devices.");
                }
            });
            return;
        }
        if self.selected_dev.is_none() {
            self.selected_dev = Some(0);
        }

        egui::SidePanel::left("bacnet_devices").resizable(true).default_width(270.0).show(ctx, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.strong(tr("Devices"));
                if ui.small_button(tr("Clear")).clicked() {
                    self.devices.clear();
                    self.selected_dev = None;
                }
            });
            let devs = &self.devices;
            let dbl = ui_util::table(
                ui,
                "bacnet_dev_table",
                &[("Instance", 70.0), ("Name / Address", 150.0)],
                devs.len(),
                &mut self.selected_dev,
                |r, c| match c {
                    0 => devs[r].0.instance.to_string(),
                    _ if devs[r].1.is_empty() => devs[r].0.address_text(),
                    _ => format!("{} ({})", devs[r].1, devs[r].0.address_text()),
                },
            );
            if let (Some(i), false) = (dbl, self.busy) {
                let d = self.devices[i].0.clone();
                self.send(Cmd::ReadObjects(d), "Reading object list ...");
            }
        });

        egui::TopBottomPanel::bottom("bacnet_manual").show_animated(ctx, self.show_read, |ui| {
            ui.add_space(4.0);
            let dev = self.device().filter(|_| !self.busy);
            fields(ui, |ui| {
                field(ui, true, "Object", 240.0, |ui| {
                    egui::ComboBox::from_id_salt("bac_m_type").selected_text(object_type_name(self.m_type)).width(150.0).show_ui(ui, |ui| {
                        for (t, n) in OBJECT_TYPES {
                            ui.selectable_value(&mut self.m_type, *t, *n);
                        }
                    });
                    number(ui, egui::DragValue::new(&mut self.m_inst).range(0..=WILDCARD_INSTANCE)).on_hover_text(tr("Instance"));
                });
                field(ui, true, "Property", 240.0, |ui| {
                    egui::ComboBox::from_id_salt("bac_m_prop").selected_text(property_name(self.m_prop)).width(170.0).show_ui(ui, |ui| {
                        for (p, n) in PROPERTIES {
                            ui.selectable_value(&mut self.m_prop, *p, format!("{n} ({p})"));
                        }
                    });
                    number(ui, egui::DragValue::new(&mut self.m_prop).range(0..=4_194_303)).on_hover_text(tr("Property ID"));
                });
                field(ui, true, "", 210.0, |ui| {
                    switch(ui, &mut self.m_use_index, tr("Index"));
                    if self.m_use_index {
                        number(ui, egui::DragValue::new(&mut self.m_index));
                    }
                    if ui.add_enabled(dev.is_some(), egui::Button::new(tr("Read"))).clicked() {
                        if let Some(dev) = dev {
                            let c = Cmd::ReadProp {
                                dev,
                                obj: ObjectId::new(self.m_type, self.m_inst),
                                prop: self.m_prop,
                                index: self.m_use_index.then_some(self.m_index),
                            };
                            self.send(c, "Reading property ...");
                        }
                    }
                });
            });
            ui.horizontal(|ui| {
                ui.label(tr("Result:"));
                ui.add(egui::TextEdit::multiline(&mut self.m_result).desired_rows(2).desired_width(f32::INFINITY));
            });
            ui.add_space(2.0);
        });

        egui::CentralPanel::default().frame(frame).show(ctx, |ui| {
            let dev = self.device();
            // The table can still show the device that was selected before.
            let other = dev.clone().filter(|d| Some(d.instance) != self.objects_of || self.objects.is_empty());
            if let (Some(d), false) = (other, self.busy) {
                let read = |ui: &mut egui::Ui| ui_util::primary_button(ui, &format!("📋 Read the objects of device {}", d.instance)).clicked();
                let clicked = if self.objects.is_empty() {
                    ui.vertical_centered(|ui| {
                        ui.add_space((ui.available_height() * 0.3).max(16.0));
                        ui.label(egui::RichText::new("📋").size(42.0));
                        ui.add_space(6.0);
                        read(ui)
                    })
                    .inner
                } else {
                    read(ui)
                };
                if clicked {
                    self.send(Cmd::ReadObjects(d), "Reading object list ...");
                }
            }
            if self.objects.is_empty() {
                if self.busy {
                    ui_util::loading_state(ui, &self.status, self.progress);
                }
                return;
            }
            ui.horizontal_wrapped(|ui| {
                if let Some(inst) = self.objects_of {
                    ui.strong(trm(&format!("Device {inst}")));
                }
                let point = self.selected_obj.and_then(|r| self.visible_objects().get(r).copied());
                ui.add_enabled_ui(!self.busy && point.is_some(), |ui| {
                    if ui.button(tr("✏ Write...")).on_hover_text(tr("Or double-click an object")).clicked() {
                        self.open_write(point.unwrap());
                    }
                });
                ui.add_enabled_ui(!self.busy && !self.refreshing, |ui| {
                    if ui.button(tr("⟳ Refresh")).clicked() {
                        self.start_refresh();
                    }
                });
                switch(ui, &mut self.auto, tr("Repeat every"));
                number(ui, egui::DragValue::new(&mut self.auto_ms).range(1000..=3_600_000).suffix(" ms"));
                ui.add(
                    egui::TextEdit::singleline(&mut self.filter).desired_width(170.0).margin(egui::vec2(6.0, 4.0)).hint_text(ui_util::hint(tr("🔍 Name or number"))),
                );
                ui.menu_button(tr("More ⏷"), |ui| {
                    if ui.button(tr("Copy CSV")).clicked() {
                        let mut s = ui_util::csv_row(&["Object", "Name", "Present Value", "Units", "Status"]);
                        for o in &self.objects {
                            s += &ui_util::csv_row(&[o.id.to_string(), o.name.clone(), o.value.clone(), o.units.clone(), o.status.clone()]);
                        }
                        ui.ctx().copy_text(s);
                        ui.close_menu();
                    }
                    if ui.button(tr("Read any property")).clicked() {
                        self.show_read = !self.show_read;
                        ui.close_menu();
                    }
                });
            });
            if self.busy {
                if let Some(p) = self.progress {
                    ui_util::progress_bar(ui, ui.available_width(), Some(p));
                }
            }
            let vis = self.visible_objects();
            let objs = &self.objects;
            let dbl = ui_util::table(
                ui,
                "bacnet_obj_table",
                &[("Object", 170.0), ("Name", 200.0), ("Present Value", 130.0), ("Units", 70.0), ("Status", 100.0)],
                vis.len(),
                &mut self.selected_obj,
                |r, c| {
                    let o = &objs[vis[r]];
                    match c {
                        0 => o.id.to_string(),
                        1 => o.name.clone(),
                        2 => o.value.clone(),
                        3 => o.units.clone(),
                        _ => o.status.clone(),
                    }
                },
            );
            if let Some(r) = dbl {
                let id = self.objects[vis[r]].id;
                self.m_type = id.kind;
                self.m_inst = id.instance;
                if !self.busy {
                    self.open_write(vis[r]);
                }
            }
        });
        self.write_window(ctx);
    }

    fn find_ui(&mut self, ui: &mut egui::Ui) {
        const ALL: &str = "255.255.255.255";
        let free = !self.busy;
        fields(ui, |ui| {
            field(ui, free, tr("Network"), 260.0, |ui| {
                let now = match self.subnets.iter().find(|s| s.0.to_string() == self.bcast) {
                    Some(s) => s.1.clone(),
                    None if self.bcast == ALL => tr("All networks").to_string(),
                    None => self.bcast.clone(),
                };
                egui::ComboBox::from_id_salt("bac_subnets").selected_text(raise(&now)).width(250.0).truncate().show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.bcast, ALL.to_string(), tr("All networks"));
                    for (b, label) in &self.subnets {
                        ui.selectable_value(&mut self.bcast, b.to_string(), raise(label));
                    }
                });
            });
            field(ui, free, "", 150.0, |ui| {
                if ui_util::primary_button(ui, "🔍 Find devices").clicked() {
                    let c = Cmd::Discover {
                        dest: self.bcast.clone(),
                        range: self.use_range.then_some(self.range),
                        wait: Duration::from_millis(self.wait_ms),
                        local_bcasts: self.subnets.iter().map(|s| s.0).collect(),
                    };
                    self.send(c, "Who-Is sent, waiting for I-Am ...");
                }
            });
            field(ui, free, tr("Or enter the IP of a device"), 210.0, |ui| {
                let r = ui.add(
                    egui::TextEdit::singleline(&mut self.add_ip).desired_width(130.0).margin(egui::vec2(6.0, 4.0)).hint_text(ui_util::hint("192.168.1.20")),
                );
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let some = !self.add_ip.trim().is_empty();
                if ui.add_enabled(some, egui::Button::new(tr("Add"))).clicked() || (enter && some) {
                    self.send(Cmd::AddByIp(self.add_ip.clone()), "Reading device object ...");
                }
            });
        });
        if !self.advanced {
            return;
        }
        fields(ui, |ui| {
            field(ui, true, tr("Engine"), 230.0, |ui| self.engine_ui(ui));
            field(ui, free, "Broadcast", 130.0, |ui| ui_util::text(ui, &mut self.bcast, 120.0));
            field(ui, free, tr("Wait for devices"), 90.0, |ui| number(ui, egui::DragValue::new(&mut self.wait_ms).range(500..=30000).suffix(" ms")));
            field(ui, free, tr("Wait for an answer"), 90.0, |ui| number(ui, egui::DragValue::new(&mut self.timeout_ms).range(200..=30000).suffix(" ms")));
            field(ui, free, tr("Retries"), 60.0, |ui| number(ui, egui::DragValue::new(&mut self.retries).range(0..=5)));
            field(ui, free, "", 330.0, |ui| {
                switch(ui, &mut self.use_range, tr("Only device numbers"));
                ui.add_enabled_ui(self.use_range, |ui| {
                    number(ui, egui::DragValue::new(&mut self.range.0).range(0..=WILDCARD_INSTANCE));
                    ui.label("–");
                    number(ui, egui::DragValue::new(&mut self.range.1).range(0..=WILDCARD_INSTANCE));
                });
            });
        });
        if let Some(p) = self.local_port {
            ui.label(egui::RichText::new(trm(&format!("Local UDP port: {p}"))).small().weak());
        }
    }

    /// The device whose objects are in the table.
    fn objects_device(&self) -> Option<Device> {
        self.devices.iter().find(|d| Some(d.0.instance) == self.objects_of).map(|d| d.0.clone())
    }

    fn open_write(&mut self, i: usize) {
        let row = self.objects[i].clone();
        let Some(dev) = self.objects_device().filter(|_| has_present_value(row.id.kind)) else { return };
        let _ = self.cmd.send(Cmd::Timing(Duration::from_millis(self.timeout_ms), self.retries));
        let _ = self.cmd.send(Cmd::Point(dev.clone(), row.id));
        let input = WriteBox {
            on: (3..=5).contains(&row.id.kind).then_some(row.value != "active"),
            text: row.value.clone(),
            ..Default::default()
        };
        self.write = Some(PointDlg { dev, row, priorities: "...".into(), priority: self.write_priority, input });
    }

    fn write_window(&mut self, ctx: &egui::Context) {
        let ready = !self.busy;
        let Some(w) = self.write.as_mut() else { return };
        let (mut open, mut send) = (true, None);
        egui::Window::new(tr("Write a value"))
            .id(egui::Id::new("bac_write"))
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(ctx.screen_rect().center())
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .show(ctx, |ui| {
                ui.set_width(430.0);
                egui::Grid::new("bac_write_grid").num_columns(2).spacing([16.0, 6.0]).show(ui, |ui| {
                    ui.label(tr("Object:"));
                    ui.strong(format!("{}  {}", w.row.id, w.row.name));
                    ui.end_row();
                    ui.label(tr("Value now:"));
                    ui.label(format!("{} {}", w.row.value, w.row.units));
                    ui.end_row();
                    ui.label(tr("Priorities in use:"));
                    ui.add(egui::Label::new(trm(&w.priorities)).wrap());
                    ui.end_row();
                    ui.label(tr("New value:"));
                    w.input.value_ui(ui);
                    ui.end_row();
                    ui.label(tr("Priority:"));
                    egui::ComboBox::from_id_salt("bac_priority").selected_text(priority_label(w.priority)).width(220.0).show_ui(ui, |ui| {
                        for p in 1..=16 {
                            ui.selectable_value(&mut w.priority, p, priority_label(p));
                        }
                    });
                    ui.end_row();
                });
                ui.add_space(8.0);
                ui.add_enabled_ui(ready && !w.input.busy, |ui| {
                    ui.horizontal(|ui| {
                        if ui_util::primary_button(ui, "Write").clicked() {
                            send = Some(Some(w.input.value()));
                        }
                        let b = ui.button(tr("Release")).on_hover_text(tr("Removes the value at this priority, so that the controller decides again"));
                        if b.clicked() {
                            send = Some(None);
                        }
                    });
                });
                w.input.status_ui(ui);
            });
        self.write_priority = w.priority;
        if let Some(value) = send {
            w.input.start();
            let c = Cmd::Write { dev: w.dev.clone(), obj: w.row.id, value, priority: w.priority };
            let _ = self.cmd.send(Cmd::Timing(Duration::from_millis(self.timeout_ms), self.retries));
            let _ = self.cmd.send(c);
        }
        if !open {
            self.write = None;
        }
    }

    /// Background value refresh: does not lock the other controls (unlike `send`).
    fn start_refresh(&mut self) {
        if let Some(dev) = self.objects_device() {
            let ids = self.visible_objects().into_iter().map(|i| self.objects[i].id).collect();
            let _ = self.cmd.send(Cmd::Timing(Duration::from_millis(self.timeout_ms), self.retries));
            let _ = self.cmd.send(Cmd::Refresh(dev, ids));
            self.refreshing = true;
        }
    }
}
