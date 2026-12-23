// Modbus transports: TCP/IP (MBAP), RTU over serial, RTU over TCP.

use super::proto::{crc16, MbError};
use std::io::{self, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

/// Called with (is_tx, raw frame bytes) for the traffic monitor.
pub type Logger<'a> = &'a mut dyn FnMut(bool, &[u8]);

pub trait Transport: Send {
    /// Send a request PDU to `unit` and return the response PDU.
    fn transact(&mut self, unit: u8, pdu: &[u8], log: Logger) -> Result<Vec<u8>, MbError>;
}

fn io_err(e: io::Error) -> MbError {
    match e.kind() {
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => MbError::Timeout,
        io::ErrorKind::UnexpectedEof => MbError::Io("connection closed by remote device".into()),
        _ => MbError::Io(e.to_string()),
    }
}

pub fn tcp_connect(host: &str, port: u16, timeout: Duration) -> Result<TcpStream, String> {
    let addrs = (host.trim(), port)
        .to_socket_addrs()
        .map_err(|e| format!("Cannot resolve \"{host}\": {e}"))?;
    let mut last = format!("Cannot resolve \"{host}\"");
    for a in addrs {
        match TcpStream::connect_timeout(&a, timeout) {
            Ok(s) => {
                s.set_read_timeout(Some(timeout)).ok();
                s.set_write_timeout(Some(timeout)).ok();
                s.set_nodelay(true).ok();
                return Ok(s);
            }
            Err(e) => last = format!("Cannot connect to {a}: {e}"),
        }
    }
    Err(last)
}

pub fn open_serial(
    port: &str,
    baud: u32,
    data_bits: u8,
    parity: serialport::Parity,
    stop_bits: u8,
    timeout: Duration,
) -> Result<Box<dyn serialport::SerialPort>, String> {
    serialport::new(port.trim(), baud)
        .data_bits(if data_bits == 7 { serialport::DataBits::Seven } else { serialport::DataBits::Eight })
        .parity(parity)
        .stop_bits(if stop_bits == 2 { serialport::StopBits::Two } else { serialport::StopBits::One })
        .flow_control(serialport::FlowControl::None)
        .timeout(timeout)
        .open()
        .map_err(|e| format!("Cannot open {}: {e}", port.trim()))
}

// ---------------------------------------------------------------- Modbus TCP

pub struct TcpTransport {
    stream: TcpStream,
    tid: u16,
}

impl TcpTransport {
    pub fn new(stream: TcpStream) -> Self {
        TcpTransport { stream, tid: 0 }
    }
}

impl Transport for TcpTransport {
    fn transact(&mut self, unit: u8, pdu: &[u8], log: Logger) -> Result<Vec<u8>, MbError> {
        self.tid = self.tid.wrapping_add(1);
        let mut frame = Vec::with_capacity(7 + pdu.len());
        frame.extend_from_slice(&self.tid.to_be_bytes());
        frame.extend_from_slice(&[0, 0]);
        frame.extend_from_slice(&((pdu.len() + 1) as u16).to_be_bytes());
        frame.push(unit);
        frame.extend_from_slice(pdu);
        log(true, &frame);
        self.stream.write_all(&frame).map_err(io_err)?;

        loop {
            let mut hdr = [0u8; 7];
            self.stream.read_exact(&mut hdr).map_err(io_err)?;
            let len = u16::from_be_bytes([hdr[4], hdr[5]]) as usize;
            if !(2..=254).contains(&len) {
                log(false, &hdr);
                return Err(MbError::Invalid(format!("bad MBAP length {len}")));
            }
            let mut body = vec![0u8; len - 1];
            self.stream.read_exact(&mut body).map_err(io_err)?;
            let mut all = hdr.to_vec();
            all.extend_from_slice(&body);
            log(false, &all);
            // Skip late answers to an earlier (timed out) request.
            if u16::from_be_bytes([hdr[0], hdr[1]]) != self.tid {
                continue;
            }
            return Ok(body);
        }
    }
}

// ---------------------------------------------------------------- Modbus RTU

pub enum Link {
    Serial(Box<dyn serialport::SerialPort>),
    Tcp(TcpStream),
}

impl Read for Link {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Link::Serial(p) => p.read(buf),
            Link::Tcp(s) => s.read(buf),
        }
    }
}

impl Write for Link {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Link::Serial(p) => p.write(buf),
            Link::Tcp(s) => s.write(buf),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        match self {
            Link::Serial(p) => p.flush(),
            Link::Tcp(s) => s.flush(),
        }
    }
}

pub struct RtuTransport {
    link: Link,
    /// Silent interval before each frame (3.5 character times).
    gap: Duration,
}

impl RtuTransport {
    pub fn new(link: Link, gap: Duration) -> Self {
        RtuTransport { link, gap }
    }

    /// 3.5 characters of 11 bits, at least 2 ms.
    pub fn gap_for_baud(baud: u32) -> Duration {
        Duration::from_micros((38_500_000 / baud.max(1) as u64).max(2_000))
    }

    fn read_n(&mut self, buf: &mut Vec<u8>, n: usize) -> Result<(), MbError> {
        let start = buf.len();
        buf.resize(start + n, 0);
        self.link.read_exact(&mut buf[start..]).map_err(|e| {
            buf.truncate(start);
            io_err(e)
        })
    }

    fn read_frame(&mut self, buf: &mut Vec<u8>) -> Result<(), MbError> {
        self.read_n(buf, 2)?;
        let fc = buf[1];
        let rest = if fc & 0x80 != 0 {
            1
        } else {
            match fc {
                1..=4 => {
                    self.read_n(buf, 1)?;
                    buf[2] as usize
                }
                5 | 6 | 15 | 16 => 4,
                _ => return Err(MbError::Invalid(format!("unknown function code {fc:02X}h"))),
            }
        };
        self.read_n(buf, rest + 2)
    }
}

impl Transport for RtuTransport {
    fn transact(&mut self, unit: u8, pdu: &[u8], log: Logger) -> Result<Vec<u8>, MbError> {
        if let Link::Serial(p) = &mut self.link {
            let _ = p.clear(serialport::ClearBuffer::Input);
        }
        let mut frame = Vec::with_capacity(pdu.len() + 3);
        frame.push(unit);
        frame.extend_from_slice(pdu);
        let crc = crc16(&frame);
        frame.extend_from_slice(&crc.to_le_bytes());

        std::thread::sleep(self.gap);
        log(true, &frame);
        self.link.write_all(&frame).map_err(io_err)?;
        self.link.flush().ok();

        let mut buf = Vec::with_capacity(256);
        let res = self.read_frame(&mut buf);
        if !buf.is_empty() {
            log(false, &buf);
        }
        res?;

        let n = buf.len();
        if crc16(&buf[..n - 2]).to_le_bytes() != [buf[n - 2], buf[n - 1]] {
            return Err(MbError::Invalid("CRC error".into()));
        }
        if buf[0] != unit {
            return Err(MbError::Invalid(format!("answer from slave ID {} (expected {unit})", buf[0])));
        }
        Ok(buf[1..n - 2].to_vec())
    }
}
