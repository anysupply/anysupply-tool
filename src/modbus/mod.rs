// Modbus Poll - a Modbus master / test tool (RTU, TCP/IP, RTU over TCP/IP).

pub mod proto;
pub mod transport;
pub mod worker;
#[cfg(test)]
mod tests;

use crate::i18n::{tr, trm};
use crate::ui_util::{self, field, fields, number, switch};
use eframe::egui::{self, Color32, RichText, Sense};
use proto::{Request, Response};
use std::collections::VecDeque;
use std::sync::mpsc::{Receiver, Sender};
use worker::{Cmd, ConnCfg, Evt, Mode, ParityCfg, PollDef};

const RED: Color32 = crate::ui_util::ERR;
const GREEN: Color32 = crate::ui_util::OK;
const TRAFFIC_MAX: usize = 3000;
const BAUDS: [u32; 10] = [1200, 2400, 4800, 9600, 14400, 19200, 38400, 57600, 115200, 230400];
const FUNCTIONS: [(u8, &str); 4] = [
    (1, "01 Coils (0x) — on/off, read and write"),
    (2, "02 Discrete Inputs (1x) — on/off, read only"),
    (3, "03 Holding Registers (4x) — numbers, read and write"),
    (4, "04 Input Registers (3x) — numbers, read only"),
];

// ---------------------------------------------------------------- display formats

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Format {
    Signed,
    Unsigned,
    Hex,
    Binary,
    LongAbcd,
    LongCdab,
    FloatAbcd,
    FloatCdab,
}

impl Format {
    pub const ALL: [Format; 8] = [
        Format::Signed,
        Format::Unsigned,
        Format::Hex,
        Format::Binary,
        Format::LongAbcd,
        Format::LongCdab,
        Format::FloatAbcd,
        Format::FloatCdab,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Format::Signed => "Signed (-32768 to 32767)",
            Format::Unsigned => "Unsigned (0 to 65535)",
            Format::Hex => "Hex",
            Format::Binary => "Binary",
            Format::LongAbcd => "Long AB CD (32 bit)",
            Format::LongCdab => "Long CD AB (32 bit)",
            Format::FloatAbcd => "Float AB CD (decimals)",
            Format::FloatCdab => "Float CD AB (decimals)",
        }
    }

    pub fn is32(self) -> bool {
        matches!(self, Format::LongAbcd | Format::LongCdab | Format::FloatAbcd | Format::FloatCdab)
    }

    fn word_swapped(self) -> bool {
        matches!(self, Format::LongCdab | Format::FloatCdab)
    }
}

fn format_float(f: f32) -> String {
    let a = f.abs();
    if f.is_finite() && a != 0.0 && !(1e-4..1e7).contains(&a) {
        format!("{f:e}")
    } else {
        format!("{f}")
    }
}

/// One string per register. For 32-bit formats the value is shown on the first
/// register of each pair and the second one is left empty.
pub fn format_registers(regs: &[u16], fmt: Format) -> Vec<String> {
    regs.iter()
        .enumerate()
        .map(|(i, &r)| match fmt {
            Format::Signed => (r as i16).to_string(),
            Format::Unsigned => r.to_string(),
            Format::Hex => format!("0x{r:04X}"),
            Format::Binary => format!("{r:016b}"),
            _ if i % 2 == 1 => String::new(),
            _ => match regs.get(i + 1) {
                None => "-".into(),
                Some(&n) => {
                    let u = if fmt.word_swapped() {
                        ((n as u32) << 16) | r as u32
                    } else {
                        ((r as u32) << 16) | n as u32
                    };
                    match fmt {
                        Format::LongAbcd | Format::LongCdab => (u as i32).to_string(),
                        _ => format_float(f32::from_bits(u)),
                    }
                }
            },
        })
        .collect()
}

fn parse_int(tok: &str) -> Result<i64, String> {
    let (neg, body) = match tok.strip_prefix('-') {
        Some(b) => (true, b),
        None => (false, tok),
    };
    let v = if let Some(h) = body.strip_prefix("0x").or_else(|| body.strip_prefix("0X")) {
        i64::from_str_radix(h, 16)
    } else if let Some(b) = body.strip_prefix("0b").or_else(|| body.strip_prefix("0B")) {
        i64::from_str_radix(b, 2)
    } else {
        body.parse::<i64>()
    };
    let v = v.map_err(|_| format!("\"{tok}\" is not a number"))?;
    Ok(if neg { -v } else { v })
}

/// Parse register values written in `fmt` (separated by spaces or commas).
/// 32-bit formats produce two registers per value.
pub fn parse_reg_values(text: &str, fmt: Format) -> Result<Vec<u16>, String> {
    let mut out = Vec::new();
    let mut push32 = |u: u32| {
        let (hi, lo) = ((u >> 16) as u16, u as u16);
        if fmt.word_swapped() {
            out.extend([lo, hi]);
        } else {
            out.extend([hi, lo]);
        }
    };
    let mut out16 = Vec::new();
    for tok in text.split(|c: char| c == ',' || c == ';' || c.is_whitespace()).filter(|t| !t.is_empty()) {
        match fmt {
            Format::Signed | Format::Unsigned => {
                let v = parse_int(tok)?;
                if !(-32768..=65535).contains(&v) {
                    return Err(format!("{tok} is out of 16-bit range"));
                }
                out16.push(v as u16);
            }
            Format::Hex => {
                let h = tok.trim_start_matches("0x").trim_start_matches("0X");
                out16.push(u16::from_str_radix(h, 16).map_err(|_| format!("\"{tok}\" is not a 16-bit hex value"))?);
            }
            Format::Binary => {
                let b = tok.trim_start_matches("0b").trim_start_matches("0B");
                out16.push(u16::from_str_radix(b, 2).map_err(|_| format!("\"{tok}\" is not a 16-bit binary value"))?);
            }
            Format::LongAbcd | Format::LongCdab => {
                let v = parse_int(tok)?;
                if !(i32::MIN as i64..=u32::MAX as i64).contains(&v) {
                    return Err(format!("{tok} is out of 32-bit range"));
                }
                push32(v as u32);
            }
            Format::FloatAbcd | Format::FloatCdab => {
                let f: f32 = tok.parse().map_err(|_| format!("\"{tok}\" is not a float"))?;
                push32(f.to_bits());
            }
        }
    }
    if fmt.is32() { Ok(out) } else { Ok(out16) }
}

fn parse_bits(text: &str) -> Result<Vec<bool>, String> {
    text.split(|c: char| c == ',' || c == ';' || c.is_whitespace())
        .filter(|t| !t.is_empty())
        .map(|t| match t.to_ascii_lowercase().as_str() {
            "1" | "on" | "true" => Ok(true),
            "0" | "off" | "false" => Ok(false),
            _ => Err(format!("\"{t}\" is not 0/1")),
        })
        .collect()
}

fn hex_bytes(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02X}")).collect::<Vec<_>>().join(" ")
}

// ---------------------------------------------------------------- addresses

/// The address as other tools (Niagara, PLC manuals) write it: 00001 coil, 10001 discrete
/// input, 30001 input register, 40001 holding register; six digits above 9999.
/// Without `plc` it is the number that is sent, counted from 0.
fn address_label(plc: bool, fc: u8, addr: u16) -> String {
    if !plc {
        return format!("{addr:05}");
    }
    let table = match fc {
        1 => 0,
        2 => 1,
        4 => 3,
        _ => 4,
    };
    let n = addr as u32 + 1;
    if n <= 9999 {
        format!("{table}{n:04}")
    } else {
        format!("{table}{n:05}")
    }
}

/// The number to type once the function is chosen: 2 for coil 00002 or register 40002.
fn short_address(plc: bool, fc: u8, addr: u16) -> String {
    match addr {
        _ if !plc => addr.to_string(),
        0..=9998 => (addr + 1).to_string(),
        // From here on a bare number would be read as 1xxxx, 3xxxx or 4xxxx.
        _ => address_label(plc, fc, addr),
    }
}

/// Returns (function, address to send). A short number such as 2 belongs to the selected
/// function `fc`, except in Niagara's form "modbus:2", which is a coil.
fn parse_address(plc: bool, fc: u8, text: &str) -> Result<(u8, u16), String> {
    let text = text.trim();
    if !plc {
        let n = parse_int(text)?;
        return u16::try_from(n).map(|a| (fc, a)).map_err(|_| "Enter an address from 0 to 65535".into());
    }
    let (digits, short_fc) = match text.get(..7) {
        Some(p) if p.eq_ignore_ascii_case("modbus:") => (text[7..].trim(), 1),
        _ => (text, fc),
    };
    let bad = || format!("\"{text}\" is not a Modbus address such as 40001");
    if digits.is_empty() || digits.len() > 6 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err(bad());
    }
    let (fc, n) = if digits.len() < 5 {
        (short_fc, digits)
    } else {
        let fc = match digits.as_bytes()[0] {
            b'0' => 1,
            b'1' => 2,
            b'3' => 4,
            b'4' => 3,
            _ => return Err(bad()),
        };
        (fc, &digits[1..])
    };
    let n: u32 = n.parse().map_err(|_| bad())?;
    match n {
        1..=65536 => Ok((fc, (n - 1) as u16)),
        _ => Err(bad()),
    }
}

/// `qty` without running past the last address. (65536 values from address 0 do not fit a u16.)
fn quantity_from(addr: u16, qty: u16) -> u16 {
    (qty as u32).min(65536 - addr as u32) as u16
}

/// What is read, while it is edited.
struct DefDlg {
    def: PollDef,
    plc: bool,
    addr_text: String,
}

impl DefDlg {
    fn new(def: PollDef, plc: bool) -> Self {
        let addr_text = short_address(plc, def.fc, def.addr);
        DefDlg { def, plc, addr_text }
    }
}

// ---------------------------------------------------------------- write dialog

#[derive(Clone, Copy, PartialEq, Eq)]
enum WriteKind {
    SingleCoil,
    SingleRegister,
    MultipleCoils,
    MultipleRegisters,
}

impl WriteKind {
    /// The read function of the table that is written: coils or holding registers.
    fn table(self) -> u8 {
        match self {
            WriteKind::SingleCoil | WriteKind::MultipleCoils => 1,
            _ => 3,
        }
    }

    fn title(self) -> &'static str {
        match self {
            WriteKind::SingleCoil => "Write Single Coil (05)",
            WriteKind::SingleRegister => "Write Single Register (06)",
            WriteKind::MultipleCoils => "Write Multiple Coils (15)",
            WriteKind::MultipleRegisters => "Write Multiple Registers (16)",
        }
    }
}

struct WriteDlg {
    kind: WriteKind,
    unit: u8,
    plc: bool,
    addr_text: String,
    coil_on: bool,
    text: String,
    format: Format,
    status: Option<Result<String, String>>,
}

impl WriteDlg {
    fn new(kind: WriteKind, unit: u8, addr: u16, format: Format, plc: bool) -> Self {
        let format = if kind == WriteKind::SingleRegister && format.is32() { Format::Signed } else { format };
        let addr_text = address_label(plc, kind.table(), addr);
        WriteDlg { kind, unit, plc, addr_text, coil_on: true, text: String::new(), format, status: None }
    }

    fn build(&self) -> Result<Request, String> {
        let (table, addr) = parse_address(self.plc, self.kind.table(), &self.addr_text)?;
        if table != self.kind.table() {
            let what = if self.kind.table() == 1 { "a coil" } else { "a holding register" };
            return Err(format!("{} is not {what}", self.addr_text.trim()));
        }
        match self.kind {
            WriteKind::SingleCoil => Ok(Request::WriteSingleCoil { addr, value: self.coil_on }),
            WriteKind::SingleRegister => {
                let v = parse_reg_values(&self.text, self.format)?;
                if v.len() != 1 {
                    return Err("Enter exactly one 16-bit value".into());
                }
                Ok(Request::WriteSingleRegister { addr, value: v[0] })
            }
            WriteKind::MultipleCoils => {
                let values = parse_bits(&self.text)?;
                if values.is_empty() || values.len() > 1968 {
                    return Err("Enter 1 to 1968 coil values (0/1)".into());
                }
                Ok(Request::WriteMultipleCoils { addr, values })
            }
            WriteKind::MultipleRegisters => {
                let values = parse_reg_values(&self.text, self.format)?;
                if values.is_empty() || values.len() > 123 {
                    return Err("Enter 1 to 123 registers".into());
                }
                Ok(Request::WriteMultipleRegisters { addr, values })
            }
        }
    }
}

// ---------------------------------------------------------------- tool

pub struct ModbusPoll {
    cmd: Sender<Cmd>,
    evt: Receiver<Evt>,
    conn: ConnCfg,
    def: PollDef,
    /// The form for `def`; used as soon as a field is left.
    def_edit: DefDlg,
    advanced: bool,
    want_connected: bool,
    /// Set by connect() until the new connection is open: results that are still
    /// queued belong to the previous one.
    awaiting_new: bool,
    connected: bool,
    conn_desc: String,
    conn_err: Option<String>,
    data: Option<Response>,
    tx_count: u64,
    err_count: u64,
    poll_err: Option<String>,
    last_ms: u128,
    format: Format,
    /// Show and enter addresses as 40001 instead of 0.
    plc: bool,
    traffic: VecDeque<(bool, String)>,
    traffic_seq: u64,
    traffic_paused: bool,
    show_traffic: bool,
    write: Option<WriteDlg>,
    ports: Vec<String>,
    ctx: egui::Context,
    changed_at: Vec<f64>,
}

pub fn list_ports() -> Vec<String> {
    serialport::available_ports()
        .map(|v| {
            // macOS lists every port twice; opening the tty.* one waits for carrier detect.
            v.into_iter().map(|p| p.port_name).filter(|n| !n.starts_with("/dev/tty.")).collect()
        })
        .unwrap_or_default()
}

impl ModbusPoll {
    pub fn new(ctx: egui::Context) -> Self {
        let (cmd, evt) = worker::spawn(ctx.clone());
        let def = PollDef::default();
        let _ = cmd.send(Cmd::SetPoll(def.clone()));
        let ports = list_ports();
        let mut conn = ConnCfg::default();
        if let Some(p) = ports.first() {
            conn.serial_port = p.clone();
        }
        ModbusPoll {
            cmd,
            evt,
            conn,
            def_edit: DefDlg::new(def.clone(), true),
            def,
            advanced: false,
            want_connected: false,
            awaiting_new: false,
            connected: false,
            conn_desc: String::new(),
            conn_err: None,
            data: None,
            tx_count: 0,
            err_count: 0,
            poll_err: None,
            last_ms: 0,
            format: Format::Signed,
            plc: true,
            traffic: VecDeque::new(),
            traffic_seq: 0,
            traffic_paused: false,
            show_traffic: false,
            write: None,
            ports,
            ctx,
            changed_at: Vec::new(),
        }
    }

    pub fn is_connected(&self) -> bool {
        self.connected
    }

    pub fn title(&self) -> String {
        format!(
            "Modbus Poll — ID = {}: F = {:02}: SR = {}ms",
            self.def.unit, self.def.fc, self.def.scan_ms
        )
    }

    fn connect(&mut self) {
        self.want_connected = true;
        self.connected = false;
        self.conn_err = Some("connecting...".into());
        // Nothing of the previous connection may look like it came from the new one.
        self.awaiting_new = true;
        self.data = None;
        self.poll_err = None;
        self.last_ms = 0;
        self.tx_count = 0;
        self.err_count = 0;
        self.changed_at.clear();
        self.traffic.clear();
        self.traffic_seq = 0;
        let _ = self.cmd.send(Cmd::Connect(self.conn.clone()));
    }

    fn disconnect(&mut self) {
        self.want_connected = false;
        self.connected = false;
        let _ = self.cmd.send(Cmd::Disconnect);
    }

    fn set_poll(&mut self, def: PollDef) {
        self.def = def;
        self.data = None;
        self.poll_err = None;
        let _ = self.cmd.send(Cmd::SetPoll(self.def.clone()));
    }

    fn open_write(&mut self, kind: WriteKind) {
        self.write = Some(WriteDlg::new(kind, self.def.unit, self.def.addr, self.format, self.plc));
    }

    /// Remembers when each value changed, for the highlight animation.
    fn mark_changes(&mut self, new: &Response) {
        let t = self.ctx.input(|i| i.time);
        let n = new.len();
        if self.changed_at.len() != n {
            self.changed_at = vec![f64::MIN; n];
        }
        for i in 0..n {
            let differs = match (&self.data, new) {
                (Some(Response::Bits(a)), Response::Bits(b)) => a.get(i) != b.get(i),
                (Some(Response::Registers(a)), Response::Registers(b)) => a.get(i) != b.get(i),
                _ => false,
            };
            if differs {
                self.changed_at[i] = t;
            }
        }
    }

    /// Drain events from the worker thread. Called every frame.
    pub fn process_events(&mut self) {
        while let Ok(e) = self.evt.try_recv() {
            match e {
                Evt::PollOk { .. } | Evt::PollErr(_) | Evt::Traffic { .. } if self.awaiting_new => {}
                Evt::Connected(d) => {
                    self.awaiting_new = false;
                    self.connected = true;
                    self.conn_desc = d;
                    self.conn_err = None;
                }
                Evt::Disconnected(err) => {
                    self.connected = false;
                    self.conn_err = err;
                }
                Evt::PollOk { data, ms } => {
                    self.tx_count += 1;
                    // Ignore an in-flight answer for an older definition.
                    if data.len() == self.def.qty as usize {
                        self.mark_changes(&data);
                        self.last_ms = ms;
                        self.poll_err = None;
                        self.data = Some(data);
                    }
                }
                Evt::PollErr(e) => {
                    self.tx_count += 1;
                    self.err_count += 1;
                    self.poll_err = Some(e);
                }
                Evt::WriteDone(r) => match self.write.as_mut() {
                    Some(w) => w.status = Some(r),
                    None => {
                        if let Err(e) = r {
                            self.poll_err = Some(e);
                        }
                    }
                },
                Evt::Traffic { tx, bytes } => {
                    if !self.traffic_paused {
                        self.traffic_seq += 1;
                        let line = format!(
                            "{:06}-{}:{}",
                            self.traffic_seq,
                            if tx { "Tx" } else { "Rx" },
                            hex_bytes(&bytes)
                        );
                        self.traffic.push_back((tx, line));
                        while self.traffic.len() > TRAFFIC_MAX {
                            self.traffic.pop_front();
                        }
                    }
                }
            }
        }
    }

    // ------------------------------------------------------------ main view

    pub fn show(&mut self, ctx: &egui::Context) {
        self.process_events();

        let (text, is_err) = if !self.want_connected {
            ("Enter the address of the device and press Connect".to_string(), false)
        } else if !self.connected {
            match self.conn_err.as_deref() {
                None | Some("connecting...") => ("connecting...".to_string(), false),
                Some(e) => (format!("No connection: {e}"), true),
            }
        } else if let Some(e) = &self.poll_err {
            (format!("{e} — {} of {} readings failed", self.err_count, self.tx_count), true)
        } else {
            (format!("Connected: {} — response {} ms, {} readings, {} failed", self.conn_desc, self.last_ms, self.tx_count, self.err_count), false)
        };
        ui_util::status_line(ctx, "mb_status", &text, is_err, self.want_connected && !self.connected);

        ui_util::top_panel(ctx, "mb_toolbar", |ui| {
            ui_util::page_header(ui, "🔌", "Modbus Poll", "Read and write values of Modbus devices", "modbus");
            let mut more = self.advanced;
            ui_util::step(ui, 1, tr("Connect to the device"), Some(&mut more), |ui| self.connection_ui(ui));
            self.advanced = more;
            ui_util::step(ui, 2, tr("Choose what to read"), None, |ui| self.definition_ui(ui));
        });

        let frame = egui::Frame::central_panel(&ctx.style()).inner_margin(egui::Margin::symmetric(12.0, 4.0));
        egui::CentralPanel::default().frame(frame).show(ctx, |ui| {
            if self.connected || self.data.is_some() {
                self.values_toolbar(ui);
                ui.add_space(4.0);
            }
            if self.data.is_some() {
                if !self.connected {
                    // The last values of a connection that is gone.
                    ui.multiply_opacity(0.5);
                }
                if let Some(i) = self.values_grid(ui) {
                    self.write_from_cell(i);
                }
            } else if !self.want_connected {
                ui_util::empty_state(ui, "🔌", "Not connected yet", "Fill in steps 1 and 2, then press Connect. The values appear here.");
            } else if is_err && self.connected {
                ui_util::empty_state(ui, "⚠", "The device does not give these values", "Check the Slave ID, the type of data and the first address");
            } else if is_err {
                ui_util::empty_state(ui, "⚠", "Cannot reach the device", "Check the IP address or serial port, the cable and the power. The program keeps trying.");
            } else {
                ui_util::loading_state(ui, if self.connected { "Reading values" } else { "Connecting" }, None);
            }
        });

        self.write_window(ctx);
        self.traffic_window(ctx);
    }

    fn connection_ui(&mut self, ui: &mut egui::Ui) {
        let free = !self.want_connected;
        let mut connect = false;
        fields(ui, |ui| {
            let c = &mut self.conn;
            field(ui, free, tr("Type of connection"), 300.0, |ui| {
                let modes = Mode::ALL.map(|m| (m, tr(m.label())));
                if ui_util::segmented(ui, &mut c.mode, &modes) && c.mode == Mode::Rtu {
                    self.ports = list_ports();
                }
            });
            if c.mode == Mode::Rtu {
                field(ui, free, tr("Serial port"), 150.0, |ui| {
                    let name = if c.serial_port.is_empty() { tr("(none)") } else { &c.serial_port };
                    egui::ComboBox::from_id_salt("conn_ports").width(90.0).selected_text(name.to_string()).show_ui(ui, |ui| {
                        for p in &self.ports {
                            ui.selectable_value(&mut c.serial_port, p.clone(), p);
                        }
                        if self.ports.is_empty() {
                            ui.weak(tr("No serial port found"));
                        }
                    });
                    if ui.button("⟳").on_hover_text(tr("Refresh port list")).clicked() {
                        self.ports = list_ports();
                    }
                });
                field(ui, free, tr("Baud rate"), 95.0, |ui| {
                    egui::ComboBox::from_id_salt("conn_baud").width(85.0).selected_text(c.baud.to_string()).show_ui(ui, |ui| {
                        for b in BAUDS {
                            ui.selectable_value(&mut c.baud, b, b.to_string());
                        }
                    });
                });
                field(ui, free, tr("Parity"), 80.0, |ui| {
                    egui::ComboBox::from_id_salt("conn_parity").width(70.0).selected_text(c.parity.label()).show_ui(ui, |ui| {
                        for p in ParityCfg::ALL {
                            ui.selectable_value(&mut c.parity, p, p.label());
                        }
                    });
                });
            } else {
                field(ui, free, tr("IP address of the device"), 150.0, |ui| {
                    let r = ui_util::text(ui, &mut c.host, 140.0);
                    connect = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                });
                field(ui, free, tr("Port"), 60.0, |ui| number(ui, egui::DragValue::new(&mut c.port).range(1..=65535)));
            }
            field(ui, true, "", 240.0, |ui| {
                if free {
                    connect |= ui_util::primary_button(ui, "▶ Connect").clicked();
                } else if ui.button(tr("⏹ Disconnect")).clicked() {
                    self.disconnect();
                }
                if !self.want_connected {
                    ui_util::status_pill(ui, Color32::GRAY, "Offline", false);
                } else if !self.connected {
                    ui_util::status_pill(ui, ui_util::WARN, "Connecting", true);
                } else if self.poll_err.is_some() {
                    ui_util::status_pill(ui, RED, "Error", true);
                } else {
                    ui_util::status_pill(ui, GREEN, "Polling", true);
                }
            });
        });
        if self.advanced {
            fields(ui, |ui| {
                let c = &mut self.conn;
                if c.mode == Mode::Rtu {
                    field(ui, free, tr("Port name"), 150.0, |ui| ui_util::text(ui, &mut c.serial_port, 140.0));
                    field(ui, free, tr("Data bits"), 80.0, |ui| ui_util::segmented(ui, &mut c.data_bits, &[(7, "7"), (8, "8")]));
                    field(ui, free, tr("Stop bits"), 80.0, |ui| ui_util::segmented(ui, &mut c.stop_bits, &[(1, "1"), (2, "2")]));
                }
                field(ui, free, tr("Wait for an answer"), 120.0, |ui| {
                    number(ui, egui::DragValue::new(&mut c.timeout_ms).range(50..=60_000).speed(10).suffix(" ms"))
                });
                field(ui, free, tr("Pause between readings"), 120.0, |ui| number(ui, egui::DragValue::new(&mut c.delay_ms).range(0..=10_000).suffix(" ms")));
            });
        }
        if connect && free {
            self.connect();
        }
    }

    fn definition_ui(&mut self, ui: &mut egui::Ui) {
        let DefDlg { def: d, plc, addr_text } = &mut self.def_edit;
        // Nothing is read with a number that is only half typed.
        let mut editing = false;
        let mut watch = |r: egui::Response| editing |= r.has_focus() || r.dragged();
        fields(ui, |ui| {
            field(ui, true, "Slave ID", 60.0, |ui| watch(number(ui, egui::DragValue::new(&mut d.unit).range(1..=247))));
            field(ui, true, tr("Type of data"), 330.0, |ui| {
                let name = |fc: u8| FUNCTIONS.iter().find(|f| f.0 == fc).map_or("", |f| tr(f.1));
                let old = d.fc;
                egui::ComboBox::from_id_salt("def_fc").width(320.0).selected_text(name(d.fc)).show_ui(ui, |ui| {
                    for (fc, _) in FUNCTIONS {
                        ui.selectable_value(&mut d.fc, fc, name(fc));
                    }
                });
                if d.fc != old {
                    *addr_text = short_address(*plc, d.fc, d.addr);
                }
            });
            field(ui, true, tr("First address"), 100.0, |ui| {
                watch(ui_util::text(ui, addr_text, 90.0).on_hover_text(tr("A short number such as 1, or a full one such as 40001")));
            });
            let max_qty: u16 = if d.fc <= 2 { 2000 } else { 125 };
            d.qty = d.qty.clamp(1, max_qty);
            field(ui, true, tr("How many"), 70.0, |ui| watch(number(ui, egui::DragValue::new(&mut d.qty).range(1..=max_qty))));
            if self.advanced {
                field(ui, true, tr("Read every"), 90.0, |ui| {
                    watch(number(ui, egui::DragValue::new(&mut d.scan_ms).range(10..=3_600_000).speed(10).suffix(" ms")));
                });
                field(ui, true, "", 180.0, |ui| {
                    let tip = tr("On: 1 is the first address, as in Niagara (modbus:1, 40001).\nOff: 0 is the first address.");
                    if switch(ui, plc, tr("First address is 1")).on_hover_text(tip).changed() {
                        *addr_text = short_address(*plc, d.fc, d.addr);
                    }
                });
            }
        });
        // A number such as 40001 also selects the type of data.
        let parsed = parse_address(*plc, d.fc, addr_text);
        match &parsed {
            Ok((fc, addr)) => {
                (d.fc, d.addr) = (*fc, *addr);
                let last = addr.saturating_add(quantity_from(*addr, d.qty) - 1);
                let text = format!("Reads {} to {}", address_label(*plc, *fc, *addr), address_label(*plc, *fc, last));
                ui.label(RichText::new(trm(&text)).small().weak());
            }
            Err(e) => {
                ui.colored_label(RED, trm(e));
            }
        }
        if parsed.is_ok() && !editing {
            d.qty = quantity_from(d.addr, d.qty);
            self.plc = *plc;
            if *d != self.def {
                let def = d.clone();
                self.set_poll(def);
            }
        }
    }

    fn values_toolbar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            let registers = matches!(self.def.fc, 3 | 4);
            if matches!(self.def.fc, 1 | 3) && ui.button(tr("✏ Write...")).on_hover_text(tr("Or click a value")).clicked() {
                self.open_write(if registers { WriteKind::SingleRegister } else { WriteKind::SingleCoil });
            }
            if registers {
                ui.label(tr("Show as:"));
                egui::ComboBox::from_id_salt("mb_format").width(210.0).selected_text(tr(self.format.label())).show_ui(ui, |ui| {
                    for f in Format::ALL {
                        ui.selectable_value(&mut self.format, f, tr(f.label()));
                    }
                });
            }
            ui.menu_button(tr("More ⏷"), |ui| {
                for kind in [WriteKind::SingleCoil, WriteKind::SingleRegister, WriteKind::MultipleCoils, WriteKind::MultipleRegisters] {
                    if ui.button(tr(kind.title())).clicked() {
                        self.open_write(kind);
                        ui.close_menu();
                    }
                }
                ui.separator();
                if ui.button(tr("Communication Traffic")).clicked() {
                    self.show_traffic = true;
                    ui.close_menu();
                }
                if ui.button(tr("Reset Counters")).clicked() {
                    self.tx_count = 0;
                    self.err_count = 0;
                    ui.close_menu();
                }
            });
        });
    }

    fn cells(&self) -> Vec<String> {
        match &self.data {
            Some(Response::Bits(b)) => b.iter().map(|&v| if v { "1" } else { "0" }.to_string()).collect(),
            Some(Response::Registers(r)) => format_registers(r, self.format),
            _ => vec!["-".into(); self.def.qty as usize],
        }
    }

    /// Values in columns of 10 rows. Returns the index that was clicked.
    fn values_grid(&self, ui: &mut egui::Ui) -> Option<usize> {
        let now = ui.ctx().input(|i| i.time);
        let cells = self.cells();
        let qty = cells.len();
        let rows = qty.clamp(1, 10);
        let cols = qty.div_ceil(10).max(1);
        let writable = matches!(self.def.fc, 1 | 3);
        let mut clicked = None;

        egui::ScrollArea::both().auto_shrink([false; 2]).show(ui, |ui| {
            egui::Grid::new("mb_values").striped(true).spacing([18.0, 6.0]).show(ui, |ui| {
                for _ in 0..cols {
                    ui.label(RichText::new(tr("Address")).strong());
                    ui.label(RichText::new(tr("Value")).strong());
                }
                ui.end_row();
                for r in 0..rows {
                    for c in 0..cols {
                        let i = c * 10 + r;
                        if i < qty {
                            let addr = address_label(self.plc, self.def.fc, self.def.addr.saturating_add(i as u16));
                            ui.label(RichText::new(addr).monospace().weak());
                            let bg = ui.painter().add(egui::Shape::Noop);
                            let resp = ui.add(
                                egui::Label::new(RichText::new(format!("{:>12}", cells[i])).monospace().size(15.0))
                                    .sense(Sense::click()),
                            );
                            let age = (now - self.changed_at.get(i).copied().unwrap_or(f64::MIN)) as f32;
                            if age < 1.0 {
                                let k = 1.0 - crate::ui_util::ease_out(age);
                                let r = resp.rect.expand2(egui::vec2(4.0, 1.0));
                                ui.painter().set(bg, egui::Shape::rect_filled(r, 4.0, crate::ui_util::ACCENT.gamma_multiply(0.55 * k)));
                                ui.ctx().request_repaint();
                            }
                            if writable {
                                let resp = resp.on_hover_text(tr("Click to write")).on_hover_cursor(egui::CursorIcon::PointingHand);
                                if resp.clicked() {
                                    clicked = Some(i);
                                }
                            }
                        } else {
                            ui.label("");
                            ui.label("");
                        }
                    }
                    ui.end_row();
                }
            });
        });
        clicked
    }

    fn write_from_cell(&mut self, i: usize) {
        let cells = self.cells();
        let unit = self.def.unit;
        match (self.def.fc, &self.data) {
            (1, Some(Response::Bits(b))) => {
                let mut w = WriteDlg::new(WriteKind::SingleCoil, unit, self.def.addr + i as u16, self.format, self.plc);
                w.coil_on = !b.get(i).copied().unwrap_or(false);
                self.write = Some(w);
            }
            (3, _) if self.format.is32() => {
                let start = i - i % 2;
                let mut w =
                    WriteDlg::new(WriteKind::MultipleRegisters, unit, self.def.addr + start as u16, self.format, self.plc);
                w.text = cells.get(start).filter(|s| *s != "-").cloned().unwrap_or_default();
                self.write = Some(w);
            }
            (3, _) => {
                let mut w = WriteDlg::new(WriteKind::SingleRegister, unit, self.def.addr + i as u16, self.format, self.plc);
                w.text = cells.get(i).filter(|s| *s != "-").cloned().unwrap_or_default();
                self.write = Some(w);
            }
            _ => {}
        }
    }

    // ------------------------------------------------------------ dialogs

    fn write_window(&mut self, ctx: &egui::Context) {
        let Some(w) = self.write.as_mut() else { return };
        let (mut open, mut send) = (true, None);
        egui::Window::new(tr(w.kind.title()))
            .id(egui::Id::new("mb_write"))
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(ctx.screen_rect().center())
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .show(ctx, |ui| {
                egui::Grid::new("write_grid").num_columns(2).spacing([16.0, 6.0]).show(ui, |ui| {
                    ui.label(tr("Slave ID:"));
                    number(ui, egui::DragValue::new(&mut w.unit).range(0..=247));
                    ui.end_row();
                    ui.label(tr("Address:"));
                    ui.add(egui::TextEdit::singleline(&mut w.addr_text).desired_width(90.0));
                    ui.end_row();

                    if matches!(w.kind, WriteKind::SingleRegister | WriteKind::MultipleRegisters) {
                        ui.label(tr("Show as:"));
                        egui::ComboBox::from_id_salt("write_fmt").width(210.0).selected_text(tr(w.format.label())).show_ui(ui, |ui| {
                            for f in Format::ALL {
                                if w.kind == WriteKind::MultipleRegisters || !f.is32() {
                                    ui.selectable_value(&mut w.format, f, tr(f.label()));
                                }
                            }
                        });
                        ui.end_row();
                    }

                    match w.kind {
                        WriteKind::SingleCoil => {
                            ui.label(tr("Value:"));
                            ui.horizontal(|ui| {
                                ui.radio_value(&mut w.coil_on, true, tr("On"));
                                ui.radio_value(&mut w.coil_on, false, tr("Off"));
                            });
                        }
                        WriteKind::SingleRegister => {
                            ui.label(tr("Value:"));
                            ui.add(egui::TextEdit::singleline(&mut w.text).desired_width(200.0));
                        }
                        WriteKind::MultipleCoils => {
                            ui.label(tr("Values (0/1):"));
                            ui.add(
                                egui::TextEdit::multiline(&mut w.text)
                                    .desired_rows(4)
                                    .desired_width(260.0)
                                    .hint_text("1 0 1 1 0"),
                            );
                        }
                        WriteKind::MultipleRegisters => {
                            ui.label(tr("Values:"));
                            ui.add(
                                egui::TextEdit::multiline(&mut w.text)
                                    .desired_rows(4)
                                    .desired_width(260.0)
                                    .hint_text(tr("separated by space or comma")),
                            );
                        }
                    }
                    ui.end_row();
                });
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui_util::primary_button(ui, "Write").clicked() {
                        match w.build() {
                            Ok(req) => {
                                w.status = Some(Ok("Sending...".into()));
                                send = Some((w.unit, req));
                            }
                            Err(e) => w.status = Some(Err(e)),
                        }
                    }
                    match &w.status {
                        Some(Ok(s)) => {
                            ui.colored_label(GREEN, trm(s));
                        }
                        Some(Err(e)) => {
                            ui.colored_label(RED, trm(e));
                        }
                        None => {
                            ui.weak(tr("Writing changes the real device"));
                        }
                    }
                });
            });
        if let Some((unit, req)) = send {
            let _ = self.cmd.send(Cmd::Write { unit, req });
        }
        if !open {
            self.write = None;
        }
    }

    fn traffic_window(&mut self, ctx: &egui::Context) {
        if !self.show_traffic {
            return;
        }
        let mut open = true;
        egui::Window::new(tr("Communication Traffic"))
            .id(egui::Id::new("Communication Traffic"))
            .open(&mut open)
            .default_size([640.0, 320.0])
            .resizable(true)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let label = if self.traffic_paused { tr("Continue") } else { tr("Stop") };
                    if ui.button(label).clicked() {
                        self.traffic_paused = !self.traffic_paused;
                    }
                    if ui.button(tr("Clear")).clicked() {
                        self.traffic.clear();
                    }
                    if ui.button(tr("Copy")).clicked() {
                        let all: Vec<&str> = self.traffic.iter().map(|(_, l)| l.as_str()).collect();
                        ui.ctx().copy_text(all.join("\r\n"));
                    }
                    ui.label(RichText::new(trm(&format!("{} lines", self.traffic.len()))).weak());
                });
                ui.separator();
                let row_h = ui.text_style_height(&egui::TextStyle::Monospace);
                egui::ScrollArea::vertical()
                    .auto_shrink([false; 2])
                    .stick_to_bottom(true)
                    .show_rows(ui, row_h, self.traffic.len(), |ui, range| {
                        for (tx, line) in self.traffic.range(range) {
                            let color = if *tx {
                                Color32::from_rgb(70, 130, 220)
                            } else {
                                Color32::from_rgb(40, 160, 90)
                            };
                            ui.label(RichText::new(line).monospace().color(color));
                        }
                    });
            });
        self.show_traffic = open;
    }
}
