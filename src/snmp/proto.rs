// SNMP v1 / v2c message encoding (BER) and a small blocking UDP client.

use crate::write_box::{invalid, parse};
use std::fmt;
use std::net::{ToSocketAddrs, UdpSocket};
use std::time::Duration;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Version {
    V1,
    V2c,
}

impl Version {
    fn wire(self) -> i64 {
        match self {
            Version::V1 => 0,
            Version::V2c => 1,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PduType {
    Get = 0xA0,
    GetNext = 0xA1,
    Response = 0xA2,
    Set = 0xA3,
    GetBulk = 0xA5,
}

#[derive(Clone, PartialEq, Debug)]
pub enum Value {
    Integer(i64),
    OctetString(Vec<u8>),
    Null,
    Oid(Vec<u32>),
    IpAddress([u8; 4]),
    Counter32(u32),
    Gauge32(u32),
    TimeTicks(u32),
    Opaque(Vec<u8>),
    Counter64(u64),
    NoSuchObject,
    NoSuchInstance,
    EndOfMibView,
    Other(u8, Vec<u8>),
}

impl Value {
    pub fn type_name(&self) -> String {
        match self {
            Value::Integer(_) => "INTEGER".into(),
            Value::OctetString(_) => "OCTET STRING".into(),
            Value::Null => "NULL".into(),
            Value::Oid(_) => "OID".into(),
            Value::IpAddress(_) => "IpAddress".into(),
            Value::Counter32(_) => "Counter32".into(),
            Value::Gauge32(_) => "Gauge32".into(),
            Value::TimeTicks(_) => "TimeTicks".into(),
            Value::Opaque(_) => "Opaque".into(),
            Value::Counter64(_) => "Counter64".into(),
            Value::NoSuchObject => "noSuchObject".into(),
            Value::NoSuchInstance => "noSuchInstance".into(),
            Value::EndOfMibView => "endOfMibView".into(),
            Value::Other(t, _) => format!("tag 0x{t:02X}"),
        }
    }

    pub fn is_exception(&self) -> bool {
        matches!(self, Value::NoSuchObject | Value::NoSuchInstance | Value::EndOfMibView)
    }
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Value::Integer(v) => write!(f, "{v}"),
            Value::OctetString(b) => f.write_str(&octets_to_text(b)),
            Value::Null => f.write_str(""),
            Value::Oid(o) => f.write_str(&oid_to_string(o)),
            Value::IpAddress(a) => write!(f, "{}.{}.{}.{}", a[0], a[1], a[2], a[3]),
            Value::Counter32(v) | Value::Gauge32(v) => write!(f, "{v}"),
            Value::TimeTicks(t) => {
                let cs = *t as u64;
                let (d, h, m, s) = (cs / 8_640_000, cs / 360_000 % 24, cs / 6000 % 60, cs / 100 % 60);
                write!(f, "{t} ({d}d {h:02}:{m:02}:{s:02}.{:02})", cs % 100)
            }
            Value::Counter64(v) => write!(f, "{v}"),
            Value::Opaque(b) | Value::Other(_, b) => f.write_str(&hex(b)),
            Value::NoSuchObject => f.write_str("No Such Object"),
            Value::NoSuchInstance => f.write_str("No Such Instance"),
            Value::EndOfMibView => f.write_str("End of MIB View"),
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct VarBind {
    pub oid: Vec<u32>,
    pub value: Value,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Pdu {
    pub kind: u8,
    pub request_id: i32,
    /// error-status, or non-repeaters for GetBulk.
    pub error_status: i64,
    /// error-index, or max-repetitions for GetBulk.
    pub error_index: i64,
    pub varbinds: Vec<VarBind>,
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02X}")).collect::<Vec<_>>().join(" ")
}

/// Printable text is shown as text, anything else as hex.
pub fn octets_to_text(b: &[u8]) -> String {
    let trimmed = b.strip_suffix(&[0]).unwrap_or(b);
    match std::str::from_utf8(trimmed) {
        Ok(s) if s.chars().all(|c| !c.is_control() || c == '\r' || c == '\n' || c == '\t') => s.to_string(),
        _ if b.len() == 6 => b.iter().map(|x| format!("{x:02X}")).collect::<Vec<_>>().join(":"),
        _ => hex(b),
    }
}

pub fn oid_to_string(o: &[u32]) -> String {
    o.iter().map(|x| x.to_string()).collect::<Vec<_>>().join(".")
}

pub fn parse_oid(s: &str) -> Result<Vec<u32>, String> {
    let s = s.trim().trim_start_matches('.');
    if s.is_empty() {
        return Err("OID is empty".into());
    }
    let o = s
        .split('.')
        .map(|p| p.trim().parse::<u32>().map_err(|_| format!("Invalid OID part: '{p}'")))
        .collect::<Result<Vec<_>, _>>()?;
    if o.len() < 2 || o[0] > 2 || (o[0] < 2 && o[1] >= 40) {
        return Err("OID must start with 0.x, 1.x or 2.x".into());
    }
    Ok(o)
}

// ---------- BER encoding ----------

fn push_len(out: &mut Vec<u8>, len: usize) {
    if len < 0x80 {
        out.push(len as u8);
    } else {
        let bytes = (len as u32).to_be_bytes();
        let skip = bytes.iter().take_while(|b| **b == 0).count();
        out.push(0x80 | (4 - skip) as u8);
        out.extend_from_slice(&bytes[skip..]);
    }
}

fn tlv(tag: u8, content: &[u8]) -> Vec<u8> {
    let mut out = vec![tag];
    push_len(&mut out, content.len());
    out.extend_from_slice(content);
    out
}

fn enc_int(v: i64) -> Vec<u8> {
    let b = v.to_be_bytes();
    let mut i = 0;
    while i < 7 && ((b[i] == 0 && b[i + 1] & 0x80 == 0) || (b[i] == 0xFF && b[i + 1] & 0x80 != 0)) {
        i += 1;
    }
    tlv(0x02, &b[i..])
}

fn enc_oid(o: &[u32]) -> Vec<u8> {
    let mut c = Vec::new();
    let mut arcs = vec![o[0] * 40 + o.get(1).copied().unwrap_or(0)];
    arcs.extend_from_slice(o.get(2..).unwrap_or(&[]));
    for a in arcs {
        let mut tmp = vec![(a & 0x7F) as u8];
        let mut v = a >> 7;
        while v > 0 {
            tmp.push((v & 0x7F) as u8 | 0x80);
            v >>= 7;
        }
        tmp.reverse();
        c.extend(tmp);
    }
    tlv(0x06, &c)
}

fn enc_unsigned(tag: u8, v: u32) -> Vec<u8> {
    let mut b = enc_int(v as i64);
    b[0] = tag;
    b
}

/// Values that cannot be set are sent as NULL, like the values of a Get request.
fn enc_value(v: &Value) -> Vec<u8> {
    match v {
        Value::Integer(v) => enc_int(*v),
        Value::OctetString(b) => tlv(0x04, b),
        Value::Oid(o) => enc_oid(o),
        Value::IpAddress(a) => tlv(0x40, a),
        Value::Gauge32(v) => enc_unsigned(0x42, *v),
        Value::TimeTicks(v) => enc_unsigned(0x43, *v),
        _ => tlv(0x05, &[]),
    }
}

/// Types that can be set.
pub const SET_TYPES: [&str; 7] = ["INTEGER", "OCTET STRING", "OCTET STRING (hex)", "OID", "IpAddress", "Gauge32", "TimeTicks"];

/// Type (one of `SET_TYPES`) and text to start editing `v` with.
pub fn edit_text(v: &Value) -> (&'static str, String) {
    match v {
        Value::OctetString(b) => match std::str::from_utf8(b) {
            Ok(s) if !s.chars().any(char::is_control) => ("OCTET STRING", s.into()),
            _ => ("OCTET STRING (hex)", hex(b)),
        },
        Value::TimeTicks(t) => ("TimeTicks", t.to_string()),
        Value::Oid(_) => ("OID", v.to_string()),
        Value::IpAddress(_) => ("IpAddress", v.to_string()),
        Value::Gauge32(_) => ("Gauge32", v.to_string()),
        Value::Integer(_) => ("INTEGER", v.to_string()),
        _ => ("INTEGER", String::new()),
    }
}

pub fn value_from_text(kind: &str, text: &str) -> Result<Value, String> {
    Ok(match kind {
        "INTEGER" => Value::Integer(parse::<i32>(text, kind)? as i64),
        "OCTET STRING" => Value::OctetString(text.as_bytes().to_vec()),
        "OCTET STRING (hex)" => {
            let digits: String = text.chars().filter(|c| !c.is_whitespace() && *c != ':').collect();
            if digits.len() % 2 != 0 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(invalid(text, "hex"));
            }
            Value::OctetString((0..digits.len()).step_by(2).map(|i| u8::from_str_radix(&digits[i..i + 2], 16).unwrap()).collect())
        }
        "OID" => Value::Oid(parse_oid(text)?),
        "IpAddress" => Value::IpAddress(parse::<std::net::Ipv4Addr>(text, kind)?.octets()),
        "Gauge32" => Value::Gauge32(parse(text, kind)?),
        "TimeTicks" => Value::TimeTicks(parse(text, kind)?),
        _ => return Err(invalid(text, kind)),
    })
}

pub fn encode_request(version: Version, community: &str, pdu: &Pdu) -> Vec<u8> {
    let mut vbs = Vec::new();
    for vb in &pdu.varbinds {
        let mut inner = enc_oid(&vb.oid);
        inner.extend(enc_value(&vb.value));
        vbs.extend(tlv(0x30, &inner));
    }
    let mut body = enc_int(pdu.request_id as i64);
    body.extend(enc_int(pdu.error_status));
    body.extend(enc_int(pdu.error_index));
    body.extend(tlv(0x30, &vbs));
    let mut msg = enc_int(version.wire());
    msg.extend(tlv(0x04, community.as_bytes()));
    msg.extend(tlv(pdu.kind, &body));
    tlv(0x30, &msg)
}

// ---------- BER decoding ----------

struct Reader<'a> {
    b: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(b: &'a [u8]) -> Self {
        Reader { b, pos: 0 }
    }
    fn done(&self) -> bool {
        self.pos >= self.b.len()
    }
    fn byte(&mut self) -> Result<u8, String> {
        let v = *self.b.get(self.pos).ok_or("Truncated packet")?;
        self.pos += 1;
        Ok(v)
    }
    fn tlv(&mut self) -> Result<(u8, &'a [u8]), String> {
        let tag = self.byte()?;
        let first = self.byte()?;
        let len = if first & 0x80 == 0 {
            first as usize
        } else {
            let n = (first & 0x7F) as usize;
            if n == 0 || n > 4 {
                return Err("Unsupported BER length".into());
            }
            let mut l = 0usize;
            for _ in 0..n {
                l = (l << 8) | self.byte()? as usize;
            }
            l
        };
        let end = self.pos.checked_add(len).filter(|e| *e <= self.b.len()).ok_or("Truncated packet")?;
        let c = &self.b[self.pos..end];
        self.pos = end;
        Ok((tag, c))
    }
    fn expect(&mut self, tag: u8) -> Result<&'a [u8], String> {
        let (t, c) = self.tlv()?;
        if t != tag {
            return Err(format!("Expected tag 0x{tag:02X}, got 0x{t:02X}"));
        }
        Ok(c)
    }
}

fn dec_int(c: &[u8]) -> i64 {
    if c.is_empty() {
        return 0;
    }
    let mut v: i64 = if c[0] & 0x80 != 0 { -1 } else { 0 };
    for b in c {
        v = (v << 8) | *b as i64;
    }
    v
}

fn dec_uint(c: &[u8]) -> u64 {
    c.iter().fold(0u64, |v, b| (v << 8) | *b as u64)
}

fn dec_oid(c: &[u8]) -> Result<Vec<u32>, String> {
    let mut arcs = Vec::new();
    let mut v: u32 = 0;
    for b in c {
        v = v.checked_mul(128).ok_or("OID arc too large")? | (*b & 0x7F) as u32;
        if b & 0x80 == 0 {
            arcs.push(v);
            v = 0;
        }
    }
    let Some(first) = arcs.first().copied() else { return Ok(vec![]) };
    let (a, b) = if first < 80 { (first / 40, first % 40) } else { (2, first - 80) };
    let mut o = vec![a, b];
    o.extend_from_slice(&arcs[1..]);
    Ok(o)
}

fn dec_value(tag: u8, c: &[u8]) -> Result<Value, String> {
    Ok(match tag {
        0x02 => Value::Integer(dec_int(c)),
        0x04 => Value::OctetString(c.to_vec()),
        0x05 => Value::Null,
        0x06 => Value::Oid(dec_oid(c)?),
        0x40 if c.len() == 4 => Value::IpAddress([c[0], c[1], c[2], c[3]]),
        0x41 => Value::Counter32(dec_uint(c) as u32),
        0x42 => Value::Gauge32(dec_uint(c) as u32),
        0x43 => Value::TimeTicks(dec_uint(c) as u32),
        0x44 => Value::Opaque(c.to_vec()),
        0x46 => Value::Counter64(dec_uint(c)),
        0x80 => Value::NoSuchObject,
        0x81 => Value::NoSuchInstance,
        0x82 => Value::EndOfMibView,
        t => Value::Other(t, c.to_vec()),
    })
}

/// Returns (version, community, pdu).
pub fn decode_message(b: &[u8]) -> Result<(i64, Vec<u8>, Pdu), String> {
    let mut top = Reader::new(b);
    let mut msg = Reader::new(top.expect(0x30)?);
    let version = dec_int(msg.expect(0x02)?);
    let community = msg.expect(0x04)?.to_vec();
    let (kind, body) = msg.tlv()?;
    let mut p = Reader::new(body);
    let request_id = dec_int(p.expect(0x02)?) as i32;
    let error_status = dec_int(p.expect(0x02)?);
    let error_index = dec_int(p.expect(0x02)?);
    let mut list = Reader::new(p.expect(0x30)?);
    let mut varbinds = Vec::new();
    while !list.done() {
        let mut vb = Reader::new(list.expect(0x30)?);
        let oid = dec_oid(vb.expect(0x06)?)?;
        let (t, c) = vb.tlv()?;
        varbinds.push(VarBind { oid, value: dec_value(t, c)? });
    }
    Ok((version, community, Pdu { kind, request_id, error_status, error_index, varbinds }))
}

pub fn error_status_name(e: i64) -> &'static str {
    match e {
        0 => "noError",
        1 => "tooBig",
        2 => "noSuchName",
        3 => "badValue",
        4 => "readOnly",
        5 => "genErr",
        6 => "noAccess",
        7 => "wrongType",
        8 => "wrongLength",
        9 => "wrongEncoding",
        10 => "wrongValue",
        11 => "noCreation",
        12 => "inconsistentValue",
        13 => "resourceUnavailable",
        14 => "commitFailed",
        15 => "undoFailed",
        16 => "authorizationError",
        17 => "notWritable",
        18 => "inconsistentName",
        _ => "unknown error",
    }
}

// ---------- client ----------

#[derive(Clone, Debug)]
pub struct Target {
    pub host: String,
    pub port: u16,
    pub community: String,
    pub version: Version,
    pub timeout: Duration,
    pub retries: u32,
}

pub struct Client {
    sock: UdpSocket,
    t: Target,
    next_id: i32,
}

impl Client {
    pub fn new(t: Target) -> Result<Client, String> {
        let addr = (t.host.trim(), t.port)
            .to_socket_addrs()
            .map_err(|e| format!("Cannot resolve '{}': {e}", t.host))?
            .find(|a| a.is_ipv4())
            .ok_or_else(|| format!("No IPv4 address for '{}'", t.host))?;
        let sock = UdpSocket::bind("0.0.0.0:0").map_err(|e| e.to_string())?;
        sock.connect(addr).map_err(|e| e.to_string())?;
        sock.set_read_timeout(Some(t.timeout.max(Duration::from_millis(50)))).map_err(|e| e.to_string())?;
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(1);
        Ok(Client { sock, t, next_id: (seed & 0x3FFF_FFFF) as i32 })
    }

    fn request(&mut self, kind: PduType, oids: &[Vec<u32>], a: i64, b: i64) -> Result<Vec<VarBind>, String> {
        self.exchange(kind, oids.iter().map(|o| VarBind { oid: o.clone(), value: Value::Null }).collect(), a, b)
    }

    fn exchange(&mut self, kind: PduType, varbinds: Vec<VarBind>, a: i64, b: i64) -> Result<Vec<VarBind>, String> {
        self.next_id = self.next_id.wrapping_add(1) & 0x7FFF_FFFF;
        let pdu = Pdu {
            kind: kind as u8,
            request_id: self.next_id,
            error_status: a,
            error_index: b,
            varbinds,
        };
        let packet = encode_request(self.t.version, &self.t.community, &pdu);
        let mut buf = vec![0u8; 65535];
        for _ in 0..=self.t.retries {
            self.sock.send(&packet).map_err(|e| e.to_string())?;
            loop {
                let n = match self.sock.recv(&mut buf) {
                    Ok(n) => n,
                    Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => break,
                    Err(e) => return Err(format!("Receive failed: {e}")),
                };
                let Ok((_, _, r)) = decode_message(&buf[..n]) else { continue };
                if r.request_id != pdu.request_id || r.kind != PduType::Response as u8 {
                    continue; // stale reply to an earlier retry
                }
                if r.error_status != 0 {
                    let which = r
                        .varbinds
                        .get((r.error_index - 1).max(0) as usize)
                        .map(|v| format!(" ({})", oid_to_string(&v.oid)))
                        .unwrap_or_default();
                    return Err(format!(
                        "Agent error: {} ({}){which}",
                        error_status_name(r.error_status),
                        r.error_status
                    ));
                }
                return Ok(r.varbinds);
            }
        }
        Err("Timeout — no response (check IP, community string and version)".into())
    }

    pub fn set(&mut self, vb: VarBind) -> Result<(), String> {
        self.exchange(PduType::Set, vec![vb], 0, 0).map(|_| ())
    }

    pub fn get(&mut self, oids: &[Vec<u32>]) -> Result<Vec<VarBind>, String> {
        self.request(PduType::Get, oids, 0, 0)
    }

    /// Gets many OIDs in chunks. An agent error for a chunk (noSuchName, tooBig, ...) is retried
    /// one OID at a time so one bad OID does not block the rest. Returns the values and the
    /// OIDs that failed. Timeouts still abort.
    pub fn get_many(&mut self, oids: &[Vec<u32>]) -> Result<(Vec<VarBind>, Vec<(Vec<u32>, String)>), String> {
        let mut ok = Vec::new();
        let mut failed = Vec::new();
        for chunk in oids.chunks(20) {
            match self.get(chunk) {
                Ok(v) => ok.extend(v),
                Err(e) if e.starts_with("Timeout") => return Err(e),
                Err(_) => {
                    for o in chunk {
                        match self.get(std::slice::from_ref(o)) {
                            Ok(v) => ok.extend(v),
                            Err(e) if e.starts_with("Timeout") => return Err(e),
                            Err(e) => failed.push((o.clone(), e)),
                        }
                    }
                }
            }
        }
        Ok((ok, failed))
    }

    pub fn get_next(&mut self, oids: &[Vec<u32>]) -> Result<Vec<VarBind>, String> {
        self.request(PduType::GetNext, oids, 0, 0)
    }

    /// Walks the subtree under `root` (GetBulk for v2c, GetNext for v1).
    pub fn walk(&mut self, root: &[u32], max: usize, mut progress: impl FnMut(usize)) -> Result<Vec<VarBind>, String> {
        let mut out: Vec<VarBind> = Vec::new();
        let mut cur = root.to_vec();
        'outer: while out.len() < max {
            let batch = match self.t.version {
                Version::V2c => self.request(PduType::GetBulk, &[cur.clone()], 0, 25)?,
                Version::V1 => match self.get_next(&[cur.clone()]) {
                    Ok(v) => v,
                    Err(e) if e.contains("noSuchName") => break, // v1 end of MIB
                    Err(e) => return Err(e),
                },
            };
            if batch.is_empty() {
                break;
            }
            for vb in batch {
                if vb.value == Value::EndOfMibView || !vb.oid.starts_with(root) || vb.oid <= cur {
                    break 'outer;
                }
                cur = vb.oid.clone();
                out.push(vb);
                if out.len() >= max {
                    break 'outer;
                }
            }
            progress(out.len());
        }
        Ok(out)
    }
}

/// Friendly names for some well-known OIDs.
pub fn oid_name(o: &[u32]) -> Option<String> {
    const NAMES: &[(&str, &str)] = &[
        ("1.3.6.1.2.1.1.1", "sysDescr"),
        ("1.3.6.1.2.1.1.2", "sysObjectID"),
        ("1.3.6.1.2.1.1.3", "sysUpTime"),
        ("1.3.6.1.2.1.1.4", "sysContact"),
        ("1.3.6.1.2.1.1.5", "sysName"),
        ("1.3.6.1.2.1.1.6", "sysLocation"),
        ("1.3.6.1.2.1.1.7", "sysServices"),
        ("1.3.6.1.2.1.2.1", "ifNumber"),
        ("1.3.6.1.2.1.2.2.1.1", "ifIndex"),
        ("1.3.6.1.2.1.2.2.1.2", "ifDescr"),
        ("1.3.6.1.2.1.2.2.1.3", "ifType"),
        ("1.3.6.1.2.1.2.2.1.4", "ifMtu"),
        ("1.3.6.1.2.1.2.2.1.5", "ifSpeed"),
        ("1.3.6.1.2.1.2.2.1.6", "ifPhysAddress"),
        ("1.3.6.1.2.1.2.2.1.7", "ifAdminStatus"),
        ("1.3.6.1.2.1.2.2.1.8", "ifOperStatus"),
        ("1.3.6.1.2.1.2.2.1.10", "ifInOctets"),
        ("1.3.6.1.2.1.2.2.1.14", "ifInErrors"),
        ("1.3.6.1.2.1.2.2.1.16", "ifOutOctets"),
        ("1.3.6.1.2.1.2.2.1.20", "ifOutErrors"),
        ("1.3.6.1.2.1.31.1.1.1.1", "ifName"),
        ("1.3.6.1.2.1.31.1.1.1.6", "ifHCInOctets"),
        ("1.3.6.1.2.1.31.1.1.1.10", "ifHCOutOctets"),
        ("1.3.6.1.2.1.31.1.1.1.18", "ifAlias"),
        ("1.3.6.1.2.1.25.1.1", "hrSystemUptime"),
        ("1.3.6.1.2.1.25.2.3.1.3", "hrStorageDescr"),
        ("1.3.6.1.2.1.25.2.3.1.5", "hrStorageSize"),
        ("1.3.6.1.2.1.25.2.3.1.6", "hrStorageUsed"),
        ("1.3.6.1.2.1.25.3.3.1.2", "hrProcessorLoad"),
        ("1.3.6.1.2.1.33.1.2.4", "upsEstimatedChargeRemaining"),
        ("1.3.6.1.2.1.33.1.4.4.1.2", "upsOutputVoltage"),
        ("1.3.6.1.2.1.33.1.4.4.1.5", "upsOutputPercentLoad"),
    ];
    let s = oid_to_string(o);
    NAMES.iter().filter(|(p, _)| s == *p || s.starts_with(&format!("{p}."))).max_by_key(|(p, _)| p.len()).map(
        |(p, n)| {
            let rest = &s[p.len()..];
            format!("{n}{rest}")
        },
    )
}
