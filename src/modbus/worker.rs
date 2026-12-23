// Background thread that owns the connection, polls, and performs writes.

use super::proto::{MbError, Request, Response};
use super::transport::{open_serial, tcp_connect, Link, RtuTransport, TcpTransport, Transport};
use eframe::egui;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Rtu,
    Tcp,
    RtuOverTcp,
}

impl Mode {
    pub const ALL: [Mode; 3] = [Mode::Rtu, Mode::Tcp, Mode::RtuOverTcp];
    pub fn label(self) -> &'static str {
        match self {
            Mode::Rtu => "Serial Port (RTU)",
            Mode::Tcp => "Modbus TCP/IP",
            Mode::RtuOverTcp => "RTU over TCP/IP",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ParityCfg {
    None,
    Even,
    Odd,
}

impl ParityCfg {
    pub const ALL: [ParityCfg; 3] = [ParityCfg::None, ParityCfg::Even, ParityCfg::Odd];
    pub fn label(self) -> &'static str {
        match self {
            ParityCfg::None => "None",
            ParityCfg::Even => "Even",
            ParityCfg::Odd => "Odd",
        }
    }
    fn letter(self) -> char {
        self.label().chars().next().unwrap_or('N')
    }
    fn to_serial(self) -> serialport::Parity {
        match self {
            ParityCfg::None => serialport::Parity::None,
            ParityCfg::Even => serialport::Parity::Even,
            ParityCfg::Odd => serialport::Parity::Odd,
        }
    }
}

#[derive(Clone, Debug)]
pub struct ConnCfg {
    pub mode: Mode,
    pub host: String,
    pub port: u16,
    pub serial_port: String,
    pub baud: u32,
    pub data_bits: u8,
    pub parity: ParityCfg,
    pub stop_bits: u8,
    pub timeout_ms: u64,
    pub delay_ms: u64,
}

impl Default for ConnCfg {
    fn default() -> Self {
        ConnCfg {
            mode: Mode::Tcp,
            host: "127.0.0.1".into(),
            port: 502,
            serial_port: if cfg!(windows) { "COM1".into() } else { String::new() },
            baud: 9600,
            data_bits: 8,
            parity: ParityCfg::None,
            stop_bits: 1,
            timeout_ms: 1000,
            delay_ms: 20,
        }
    }
}

impl ConnCfg {
    pub fn describe(&self) -> String {
        match self.mode {
            Mode::Tcp => format!("TCP {}:{}", self.host, self.port),
            Mode::RtuOverTcp => format!("RTU over TCP {}:{}", self.host, self.port),
            Mode::Rtu => format!(
                "{} {}-{}{}{} RTU",
                self.serial_port,
                self.baud,
                self.data_bits,
                self.parity.letter(),
                self.stop_bits
            ),
        }
    }

    fn open(&self) -> Result<Box<dyn Transport>, String> {
        let to = Duration::from_millis(self.timeout_ms.max(50));
        Ok(match self.mode {
            Mode::Tcp => Box::new(TcpTransport::new(tcp_connect(&self.host, self.port, to)?)),
            Mode::RtuOverTcp => Box::new(RtuTransport::new(
                Link::Tcp(tcp_connect(&self.host, self.port, to)?),
                Duration::from_millis(2),
            )),
            Mode::Rtu => Box::new(RtuTransport::new(
                Link::Serial(open_serial(
                    &self.serial_port,
                    self.baud,
                    self.data_bits,
                    self.parity.to_serial(),
                    self.stop_bits,
                    to,
                )?),
                RtuTransport::gap_for_baud(self.baud),
            )),
        })
    }
}

/// What to poll ("Read/Write Definition" in Modbus Poll).
#[derive(Clone, Debug, PartialEq)]
pub struct PollDef {
    pub unit: u8,
    pub fc: u8,
    pub addr: u16,
    pub qty: u16,
    pub scan_ms: u64,
}

impl Default for PollDef {
    fn default() -> Self {
        PollDef { unit: 1, fc: 3, addr: 0, qty: 10, scan_ms: 1000 }
    }
}

pub enum Cmd {
    Connect(ConnCfg),
    Disconnect,
    SetPoll(PollDef),
    Write { unit: u8, req: Request },
}

pub enum Evt {
    Connected(String),
    /// Connection closed or failed; `Some(reason)` when it was not requested.
    Disconnected(Option<String>),
    PollOk { data: Response, ms: u128 },
    PollErr(String),
    WriteDone(Result<String, String>),
    Traffic { tx: bool, bytes: Vec<u8> },
}

pub fn spawn(ctx: egui::Context) -> (Sender<Cmd>, Receiver<Evt>) {
    let (cmd_tx, cmd_rx) = channel();
    let (evt_tx, evt_rx) = channel();
    let now = Instant::now();
    let worker = Worker {
        cmds: cmd_rx,
        evts: evt_tx,
        ctx,
        cfg: None,
        link: None,
        poll: None,
        next_poll: now,
        next_reconnect: now,
    };
    std::thread::Builder::new()
        .name("modbus-worker".into())
        .spawn(move || worker.run())
        .expect("cannot start modbus thread");
    (cmd_tx, evt_rx)
}

struct Worker {
    cmds: Receiver<Cmd>,
    evts: Sender<Evt>,
    ctx: egui::Context,
    cfg: Option<ConnCfg>,
    link: Option<Box<dyn Transport>>,
    poll: Option<PollDef>,
    next_poll: Instant,
    next_reconnect: Instant,
}

impl Worker {
    fn send(&self, e: Evt) {
        let _ = self.evts.send(e);
        self.ctx.request_repaint();
    }

    fn run(mut self) {
        loop {
            let now = Instant::now();
            let wake = match (&self.cfg, &self.poll, &self.link) {
                (Some(_), Some(_), Some(_)) => self.next_poll,
                (Some(_), Some(_), None) => self.next_reconnect,
                _ => now + Duration::from_secs(3600),
            };
            match self.cmds.recv_timeout(wake.saturating_duration_since(now)) {
                Ok(cmd) => self.handle(cmd),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            self.tick();
        }
    }

    fn handle(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::Connect(cfg) => {
                self.link = None;
                self.cfg = Some(cfg);
                self.try_connect();
            }
            Cmd::Disconnect => {
                self.link = None;
                self.cfg = None;
                self.send(Evt::Disconnected(None));
            }
            Cmd::SetPoll(p) => {
                self.poll = Some(p);
                self.next_poll = Instant::now();
            }
            Cmd::Write { unit, req } => {
                let r = if self.link.is_none() {
                    Err("No connection".to_string())
                } else {
                    self.transact(unit, &req).map(|_| format!("{} — OK", req.name())).map_err(|e| e.to_string())
                };
                self.send(Evt::WriteDone(r));
                self.next_poll = Instant::now();
            }
        }
    }

    fn try_connect(&mut self) {
        let Some(cfg) = self.cfg.clone() else { return };
        self.next_reconnect = Instant::now() + Duration::from_secs(2);
        match cfg.open() {
            Ok(t) => {
                self.link = Some(t);
                self.next_poll = Instant::now();
                self.send(Evt::Connected(cfg.describe()));
            }
            Err(e) => self.send(Evt::Disconnected(Some(e))),
        }
    }

    fn tick(&mut self) {
        let Some(p) = self.poll.clone() else { return };
        if self.cfg.is_none() {
            return;
        }
        if self.link.is_none() {
            if Instant::now() >= self.next_reconnect {
                self.try_connect();
            }
            if self.link.is_none() {
                return;
            }
        }
        if Instant::now() < self.next_poll {
            return;
        }
        let t0 = Instant::now();
        let req = Request::read(p.fc, p.addr, p.qty);
        let r = self.transact(p.unit, &req);
        self.next_poll = t0 + Duration::from_millis(p.scan_ms.max(10));
        match r {
            Ok(data) => self.send(Evt::PollOk { data, ms: t0.elapsed().as_millis() }),
            Err(e) => self.send(Evt::PollErr(e.to_string())),
        }
    }

    fn transact(&mut self, unit: u8, req: &Request) -> Result<Response, MbError> {
        let evts = self.evts.clone();
        let (delay, mode) = match &self.cfg {
            Some(c) => (c.delay_ms, c.mode),
            None => (0, Mode::Tcp),
        };
        let Some(link) = self.link.as_mut() else { return Err(MbError::Io("No connection".into())) };
        if delay > 0 {
            std::thread::sleep(Duration::from_millis(delay));
        }
        let mut log = |tx: bool, b: &[u8]| {
            let _ = evts.send(Evt::Traffic { tx, bytes: b.to_vec() });
        };
        let res = link.transact(unit, &req.encode(), &mut log).and_then(|pdu| req.decode(&pdu));

        // A broken link (or a desynchronised TCP stream) is reopened on the next poll.
        let broken = match &res {
            Err(MbError::Io(_)) => true,
            Err(MbError::Invalid(_)) => mode != Mode::Rtu,
            _ => false,
        };
        if broken {
            self.link = None;
            self.next_reconnect = Instant::now() + Duration::from_secs(2);
            if let Err(e) = &res {
                self.send(Evt::Disconnected(Some(format!("{e} — reconnecting"))));
            }
        }
        res
    }
}
