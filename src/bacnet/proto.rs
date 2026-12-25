// BACnet/IP (Annex J) client: BVLC + NPDU + APDU encoding, Who-Is / I-Am,
// ReadProperty, ReadPropertyMultiple and WriteProperty.

use crate::write_box::{parse, parse_bool, parse_float};
use std::fmt;
use std::net::{SocketAddr, SocketAddrV4, ToSocketAddrs, UdpSocket};
use std::time::{Duration, Instant};

pub const DEFAULT_PORT: u16 = 47808;
pub const WILDCARD_INSTANCE: u32 = 4_194_303;

// Property identifiers used by the tool.
pub const PROP_OBJECT_IDENTIFIER: u32 = 75;
pub const PROP_OBJECT_LIST: u32 = 76;
pub const PROP_OBJECT_NAME: u32 = 77;
pub const PROP_OBJECT_TYPE: u32 = 79;
pub const PROP_PRESENT_VALUE: u32 = 85;
pub const PROP_PRIORITY_ARRAY: u32 = 87;
pub const PROP_STATUS_FLAGS: u32 = 111;
pub const PROP_UNITS: u32 = 117;

pub const OBJ_DEVICE: u16 = 8;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub struct ObjectId {
    pub kind: u16,
    pub instance: u32,
}

impl ObjectId {
    pub fn new(kind: u16, instance: u32) -> Self {
        ObjectId { kind, instance }
    }
    pub fn raw(self) -> u32 {
        ((self.kind as u32 & 0x3FF) << 22) | (self.instance & 0x3F_FFFF)
    }
    pub fn from_raw(v: u32) -> Self {
        ObjectId { kind: (v >> 22) as u16, instance: v & 0x3F_FFFF }
    }
}

impl fmt::Display for ObjectId {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{} {}", object_type_name(self.kind), self.instance)
    }
}

#[derive(Clone, PartialEq, Debug)]
pub enum Value {
    Null,
    Bool(bool),
    Unsigned(u64),
    Signed(i64),
    Real(f32),
    Double(f64),
    Octets(Vec<u8>),
    Text(String),
    Bits(Vec<bool>),
    Enum(u32),
    Date([u8; 4]),
    Time([u8; 4]),
    Object(ObjectId),
    /// Context-tagged primitive inside a constructed value.
    Ctx(u8, Vec<u8>),
    Open(u8),
    Close(u8),
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Value::Null => f.write_str("NULL"),
            Value::Bool(b) => write!(f, "{b}"),
            Value::Unsigned(v) => write!(f, "{v}"),
            Value::Signed(v) => write!(f, "{v}"),
            Value::Real(v) => write!(f, "{v}"),
            Value::Double(v) => write!(f, "{v}"),
            Value::Octets(b) => f.write_str(&b.iter().map(|x| format!("{x:02X}")).collect::<Vec<_>>().join(" ")),
            Value::Text(s) => f.write_str(s),
            Value::Bits(b) => f.write_str(&b.iter().map(|x| if *x { '1' } else { '0' }).collect::<String>()),
            Value::Enum(v) => write!(f, "{v}"),
            Value::Date(d) => {
                let part = |v: u8, w: usize| if v == 255 { "*".repeat(w) } else { format!("{v:0w$}") };
                let year = if d[0] == 255 { "****".to_string() } else { (1900 + d[0] as u32).to_string() };
                write!(f, "{year}-{}-{}", part(d[1], 2), part(d[2], 2))
            }
            Value::Time(t) => {
                let part = |v: u8| if v == 255 { "**".to_string() } else { format!("{v:02}") };
                write!(f, "{}:{}:{}.{}", part(t[0]), part(t[1]), part(t[2]), part(t[3]))
            }
            Value::Object(o) => write!(f, "{o}"),
            Value::Ctx(n, b) => write!(f, "[{n}]{}", Value::Octets(b.clone())),
            Value::Open(_) => f.write_str("{"),
            Value::Close(_) => f.write_str("}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum BacError {
    Timeout,
    Io(String),
    Invalid(String),
    Error { class: u32, code: u32 },
    Reject(u8),
    Abort(u8),
}

impl fmt::Display for BacError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            BacError::Timeout => f.write_str("Timeout — no response"),
            BacError::Io(e) => write!(f, "I/O error: {e}"),
            BacError::Invalid(e) => write!(f, "Invalid response: {e}"),
            BacError::Error { class, code } => write!(f, "Error: {} / {}", error_class_name(*class), error_code_name(*code)),
            BacError::Reject(r) => write!(f, "Reject: {}", reject_reason_name(*r)),
            BacError::Abort(r) => write!(f, "Abort: {}", abort_reason_name(*r)),
        }
    }
}

/// A device that answered Who-Is (or was added by IP).
#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    pub instance: u32,
    pub addr: SocketAddr,
    /// Remote network / MAC when the device sits behind a BACnet router (e.g. MS/TP).
    pub net: Option<(u16, Vec<u8>)>,
    pub max_apdu: u32,
    pub segmentation: u32,
    pub vendor_id: u32,
}

impl Device {
    pub fn address_text(&self) -> String {
        match &self.net {
            Some((n, mac)) => {
                let m = mac.iter().map(|b| b.to_string()).collect::<Vec<_>>().join(".");
                format!("{} → net {n} mac {m}", self.addr)
            }
            None => self.addr.to_string(),
        }
    }
}

// ---------- tag encoding ----------

pub fn enc_tag(out: &mut Vec<u8>, num: u8, ctx: bool, len: usize) {
    let mut first = if ctx { 0x08 } else { 0 };
    first |= if num >= 15 { 0xF0 } else { num << 4 };
    first |= if len <= 4 { len as u8 } else { 5 };
    out.push(first);
    if num >= 15 {
        out.push(num);
    }
    if len > 4 {
        if len <= 253 {
            out.push(len as u8);
        } else if len <= 0xFFFF {
            out.push(254);
            out.extend_from_slice(&(len as u16).to_be_bytes());
        } else {
            out.push(255);
            out.extend_from_slice(&(len as u32).to_be_bytes());
        }
    }
}

pub fn uint_bytes(v: u32) -> Vec<u8> {
    let b = v.to_be_bytes();
    let skip = b.iter().take_while(|x| **x == 0).count().min(3);
    b[skip..].to_vec()
}

pub fn enc_uint(out: &mut Vec<u8>, num: u8, ctx: bool, v: u32) {
    let b = uint_bytes(v);
    enc_tag(out, num, ctx, b.len());
    out.extend(b);
}

#[allow(dead_code)] // used by tests
pub fn enc_enum(out: &mut Vec<u8>, v: u32) {
    enc_uint(out, 9, false, v);
}

pub fn enc_object(out: &mut Vec<u8>, num: u8, ctx: bool, o: ObjectId) {
    enc_tag(out, num, ctx, 4);
    out.extend_from_slice(&o.raw().to_be_bytes());
}

pub fn enc_open(out: &mut Vec<u8>, num: u8) {
    out.push(if num >= 15 { 0xFE } else { (num << 4) | 0x0E });
    if num >= 15 {
        out.push(num);
    }
}

pub fn enc_close(out: &mut Vec<u8>, num: u8) {
    out.push(if num >= 15 { 0xFF } else { (num << 4) | 0x0F });
    if num >= 15 {
        out.push(num);
    }
}

/// Encodes a primitive value with its application tag.
pub fn enc_value(v: &Value) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut put = |num: u8, data: &[u8]| {
        enc_tag(&mut out, num, false, data.len());
        out.extend_from_slice(data);
    };
    match v {
        Value::Null => put(0, &[]),
        Value::Bool(b) => out.push(0x10 | *b as u8),
        Value::Unsigned(n) => {
            let b = n.to_be_bytes();
            put(2, &b[b.iter().take_while(|x| **x == 0).count().min(7)..]);
        }
        Value::Signed(n) => {
            let b = n.to_be_bytes();
            // Leading bytes that only repeat the sign are left out.
            let skip = (0..7).take_while(|i| b[*i] == if *n < 0 { 0xFF } else { 0 } && (b[i + 1] ^ b[*i]) & 0x80 == 0).count();
            put(3, &b[skip..]);
        }
        Value::Real(n) => put(4, &n.to_be_bytes()),
        Value::Double(n) => put(5, &n.to_be_bytes()),
        Value::Text(s) => put(7, &[&[0], s.as_bytes()].concat()),
        Value::Enum(n) => put(9, &uint_bytes(*n)),
        _ => return Err(NOT_WRITABLE.into()),
    }
    Ok(out)
}

pub const NOT_WRITABLE: &str = "Values of this type cannot be written with this tool";

/// The value to write for what the user typed. It gets the type of the present value `current`,
/// or the usual one of the object type when that is not known.
pub fn value_from_text(obj_type: u16, current: &[Value], text: &str) -> Result<Value, String> {
    let usual = match obj_type {
        0..=2 | 12 => Value::Real(0.0),
        3..=5 => Value::Enum(0),
        13 | 14 | 19 | 23 | 48 => Value::Unsigned(0),
        40 => Value::Text(String::new()),
        45 => Value::Signed(0),
        46 => Value::Double(0.0),
        _ => Value::Null,
    };
    let like = match current {
        [] | [Value::Null] => &usual,
        [one] => one,
        _ => return Err(NOT_WRITABLE.into()),
    };
    Ok(match like {
        Value::Bool(_) => Value::Bool(parse_bool(text, "BOOLEAN")?),
        Value::Unsigned(_) => Value::Unsigned(parse(text, "Unsigned")?),
        Value::Signed(_) => Value::Signed(parse(text, "INTEGER")?),
        Value::Real(_) => Value::Real(parse_float(text, "REAL")?),
        Value::Double(_) => Value::Double(parse_float(text, "Double")?),
        Value::Text(_) => Value::Text(text.into()),
        Value::Enum(_) if (3..=5).contains(&obj_type) => Value::Enum(parse_bool(text, "binary")? as u32),
        Value::Enum(_) => Value::Enum(parse(text, "ENUMERATED")?),
        _ => return Err(NOT_WRITABLE.into()),
    })
}

// ---------- tag decoding ----------

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TagKind {
    App(u8),
    Ctx(u8),
    Open(u8),
    Close(u8),
}

pub struct Tag<'a> {
    pub kind: TagKind,
    pub data: &'a [u8],
    /// Raw length/value/type field (holds the value of an application BOOLEAN).
    pub lvt: u32,
}

pub fn read_tag<'a>(b: &'a [u8], pos: &mut usize) -> Result<Tag<'a>, BacError> {
    let mut byte = || -> Result<u8, BacError> {
        let v = *b.get(*pos).ok_or_else(|| BacError::Invalid("truncated tag".into()))?;
        *pos += 1;
        Ok(v)
    };
    let first = byte()?;
    let mut num = first >> 4;
    if num == 15 {
        num = byte()?;
    }
    let ctx = first & 0x08 != 0;
    let lvt = (first & 7) as u32;
    if ctx && lvt == 6 {
        return Ok(Tag { kind: TagKind::Open(num), data: &[], lvt });
    }
    if ctx && lvt == 7 {
        return Ok(Tag { kind: TagKind::Close(num), data: &[], lvt });
    }
    if !ctx && num == 1 {
        return Ok(Tag { kind: TagKind::App(1), data: &[], lvt });
    }
    let len = if lvt == 5 {
        match byte()? {
            254 => u16::from_be_bytes([byte()?, byte()?]) as usize,
            255 => u32::from_be_bytes([byte()?, byte()?, byte()?, byte()?]) as usize,
            l => l as usize,
        }
    } else {
        lvt as usize
    };
    let end = pos.checked_add(len).filter(|e| *e <= b.len()).ok_or_else(|| BacError::Invalid("truncated value".into()))?;
    let data = &b[*pos..end];
    *pos = end;
    Ok(Tag { kind: if ctx { TagKind::Ctx(num) } else { TagKind::App(num) }, data, lvt })
}

pub fn dec_uint(d: &[u8]) -> u64 {
    d.iter().fold(0u64, |v, b| (v << 8) | *b as u64)
}

fn dec_signed(d: &[u8]) -> i64 {
    if d.is_empty() {
        return 0;
    }
    let init: i64 = if d[0] & 0x80 != 0 { -1 } else { 0 };
    d.iter().fold(init, |v, b| (v << 8) | *b as i64)
}

fn dec_text(d: &[u8]) -> String {
    let Some((&charset, s)) = d.split_first() else { return String::new() };
    match charset {
        4 => {
            let u: Vec<u16> = s.chunks(2).map(|c| u16::from_be_bytes([c[0], *c.get(1).unwrap_or(&0)])).collect();
            String::from_utf16_lossy(&u)
        }
        5 => s.iter().map(|b| *b as char).collect(),
        _ => String::from_utf8_lossy(s).into_owned(),
    }
}

pub fn dec_app(tag: &Tag) -> Result<Value, BacError> {
    let d = tag.data;
    let TagKind::App(n) = tag.kind else {
        return Ok(match tag.kind {
            TagKind::Ctx(n) => Value::Ctx(n, d.to_vec()),
            TagKind::Open(n) => Value::Open(n),
            TagKind::Close(n) => Value::Close(n),
            TagKind::App(_) => unreachable!(),
        });
    };
    let fixed = |want: usize| -> Result<[u8; 8], BacError> {
        if d.len() != want {
            return Err(BacError::Invalid(format!("bad length {} for tag {n}", d.len())));
        }
        let mut a = [0u8; 8];
        a[..want].copy_from_slice(d);
        Ok(a)
    };
    Ok(match n {
        0 => Value::Null,
        1 => Value::Bool(tag.lvt != 0),
        2 => Value::Unsigned(dec_uint(d)),
        3 => Value::Signed(dec_signed(d)),
        4 => {
            let a = fixed(4)?;
            Value::Real(f32::from_be_bytes([a[0], a[1], a[2], a[3]]))
        }
        5 => Value::Double(f64::from_be_bytes(fixed(8)?)),
        6 => Value::Octets(d.to_vec()),
        7 => Value::Text(dec_text(d)),
        8 => {
            let (unused, bytes) = d.split_first().map(|(u, r)| (*u as usize, r)).unwrap_or((0, &[]));
            let total = (bytes.len() * 8).saturating_sub(unused);
            Value::Bits((0..total).map(|i| bytes[i / 8] & (0x80 >> (i % 8)) != 0).collect())
        }
        9 => Value::Enum(dec_uint(d) as u32),
        10 => {
            let a = fixed(4)?;
            Value::Date([a[0], a[1], a[2], a[3]])
        }
        11 => {
            let a = fixed(4)?;
            Value::Time([a[0], a[1], a[2], a[3]])
        }
        12 => {
            let a = fixed(4)?;
            Value::Object(ObjectId::from_raw(u32::from_be_bytes([a[0], a[1], a[2], a[3]])))
        }
        _ => Value::Octets(d.to_vec()),
    })
}

/// Reads values up to (and consuming) the closing tag `close`.
pub fn read_values(b: &[u8], pos: &mut usize, close: u8) -> Result<Vec<Value>, BacError> {
    let mut out = Vec::new();
    let mut depth = 0;
    loop {
        let t = read_tag(b, pos)?;
        match t.kind {
            TagKind::Close(n) if depth == 0 => {
                if n != close {
                    return Err(BacError::Invalid(format!("unexpected closing tag {n}")));
                }
                return Ok(out);
            }
            TagKind::Open(_) => depth += 1,
            TagKind::Close(_) => depth -= 1,
            _ => {}
        }
        out.push(dec_app(&t)?);
    }
}

// ---------- BVLC / NPDU ----------

pub fn encode_frame(broadcast: bool, dest: Option<&(u16, Vec<u8>)>, expect_reply: bool, apdu: &[u8]) -> Vec<u8> {
    let mut npdu = vec![0x01, if expect_reply { 0x04 } else { 0x00 }];
    if let Some((net, mac)) = dest {
        npdu[1] |= 0x20;
        npdu.extend_from_slice(&net.to_be_bytes());
        npdu.push(mac.len() as u8);
        npdu.extend_from_slice(mac);
        npdu.push(0xFF); // hop count
    }
    npdu.extend_from_slice(apdu);
    let len = (npdu.len() + 4) as u16;
    let mut out = vec![0x81, if broadcast { 0x0B } else { 0x0A }];
    out.extend_from_slice(&len.to_be_bytes());
    out.extend(npdu);
    out
}

/// A received application frame.
pub struct Frame<'a> {
    /// IP address the frame came from (original source for Forwarded-NPDU).
    pub from: SocketAddr,
    /// Source network / MAC when the frame came through a router.
    pub snet: Option<(u16, Vec<u8>)>,
    pub apdu: &'a [u8],
}

pub fn decode_frame(b: &[u8], from: SocketAddr) -> Option<Frame<'_>> {
    if b.len() < 6 || b[0] != 0x81 {
        return None;
    }
    let (mut from, mut pos) = (from, 4);
    match b[1] {
        0x0A | 0x0B => {}
        0x04 if b.len() >= 12 => {
            from = SocketAddr::V4(SocketAddrV4::new(
                [b[4], b[5], b[6], b[7]].into(),
                u16::from_be_bytes([b[8], b[9]]),
            ));
            pos = 10;
        }
        _ => return None,
    }
    let len = (u16::from_be_bytes([b[2], b[3]]) as usize).min(b.len());
    let b = &b[..len];
    if *b.get(pos)? != 0x01 {
        return None;
    }
    let control = *b.get(pos + 1)?;
    pos += 2;
    if control & 0x20 != 0 {
        let dlen = *b.get(pos + 2)? as usize;
        pos += 3 + dlen;
    }
    let mut snet = None;
    if control & 0x08 != 0 {
        let net = u16::from_be_bytes([*b.get(pos)?, *b.get(pos + 1)?]);
        let slen = *b.get(pos + 2)? as usize;
        let mac = b.get(pos + 3..pos + 3 + slen)?.to_vec();
        snet = Some((net, mac));
        pos += 3 + slen;
    }
    if control & 0x20 != 0 {
        pos += 1; // hop count
    }
    if control & 0x80 != 0 {
        return None; // network layer message
    }
    Some(Frame { from, snet, apdu: b.get(pos..)? })
}

pub fn encode_who_is(range: Option<(u32, u32)>) -> Vec<u8> {
    let mut apdu = vec![0x10, 0x08];
    if let Some((lo, hi)) = range {
        enc_uint(&mut apdu, 0, true, lo);
        enc_uint(&mut apdu, 1, true, hi);
    }
    apdu
}

/// Parses an I-Am APDU: (instance, max_apdu, segmentation, vendor).
pub fn decode_i_am(apdu: &[u8]) -> Option<(u32, u32, u32, u32)> {
    if apdu.len() < 2 || apdu[0] != 0x10 || apdu[1] != 0x00 {
        return None;
    }
    let mut pos = 2;
    let mut vals = Vec::new();
    for _ in 0..4 {
        let t = read_tag(apdu, &mut pos).ok()?;
        vals.push(dec_app(&t).ok()?);
    }
    match (&vals[0], &vals[1], &vals[2], &vals[3]) {
        (Value::Object(o), Value::Unsigned(m), Value::Enum(s), Value::Unsigned(v)) if o.kind == OBJ_DEVICE => {
            Some((o.instance, *m as u32, *s, *v as u32))
        }
        _ => None,
    }
}

pub fn encode_read_property(invoke: u8, obj: ObjectId, prop: u32, index: Option<u32>) -> Vec<u8> {
    let mut apdu = vec![0x00, 0x05, invoke, 0x0C];
    enc_object(&mut apdu, 0, true, obj);
    enc_uint(&mut apdu, 1, true, prop);
    if let Some(i) = index {
        enc_uint(&mut apdu, 2, true, i);
    }
    apdu
}

/// `value` is the encoded value; a priority only matters to commandable objects.
pub fn encode_write_property(invoke: u8, obj: ObjectId, prop: u32, value: &[u8], priority: u8) -> Vec<u8> {
    let mut apdu = vec![0x00, 0x05, invoke, 0x0F];
    enc_object(&mut apdu, 0, true, obj);
    enc_uint(&mut apdu, 1, true, prop);
    enc_open(&mut apdu, 3);
    apdu.extend_from_slice(value);
    enc_close(&mut apdu, 3);
    enc_uint(&mut apdu, 4, true, priority as u32);
    apdu
}

pub fn encode_read_property_multiple(invoke: u8, obj: ObjectId, props: &[u32]) -> Vec<u8> {
    let mut apdu = vec![0x00, 0x05, invoke, 0x0E];
    enc_object(&mut apdu, 0, true, obj);
    enc_open(&mut apdu, 1);
    for p in props {
        enc_uint(&mut apdu, 0, true, *p);
    }
    enc_close(&mut apdu, 1);
    apdu
}

/// Checks the reply header; returns the service-specific bytes of a ComplexACK.
pub fn check_reply(apdu: &[u8], invoke: u8) -> Option<Result<&[u8], BacError>> {
    let kind = apdu.first()? >> 4;
    if apdu.get(1) != Some(&invoke) || !(2..=7).contains(&kind) || kind == 4 {
        return None;
    }
    Some(match kind {
        2 => Ok(&[]),
        3 => {
            if apdu[0] & 0x08 != 0 {
                Err(BacError::Invalid("segmented response is not supported".into()))
            } else {
                apdu.get(3..).ok_or_else(|| BacError::Invalid("short ComplexACK".into()))
            }
        }
        5 => {
            let mut pos = 3;
            let mut next = || read_tag(apdu, &mut pos).ok().map(|t| dec_uint(t.data) as u32);
            match (next(), next()) {
                (Some(class), Some(code)) => Err(BacError::Error { class, code }),
                _ => Err(BacError::Invalid("bad Error PDU".into())),
            }
        }
        6 => Err(BacError::Reject(*apdu.get(2).unwrap_or(&0))),
        _ => Err(BacError::Abort(*apdu.get(2).unwrap_or(&0))),
    })
}

pub fn decode_read_property_ack(b: &[u8]) -> Result<Vec<Value>, BacError> {
    let mut pos = 0;
    loop {
        let t = read_tag(b, &mut pos)?;
        if t.kind == TagKind::Open(3) {
            return read_values(b, &mut pos, 3);
        }
    }
}

/// Per-property results of a ReadPropertyMultiple-ACK for one object.
pub fn decode_rpm_ack(b: &[u8]) -> Result<Vec<(u32, Result<Vec<Value>, BacError>)>, BacError> {
    let mut pos = 0;
    let mut out = Vec::new();
    let t = read_tag(b, &mut pos)?;
    if t.kind != TagKind::Ctx(0) {
        return Err(BacError::Invalid("RPM-ACK: missing object id".into()));
    }
    if read_tag(b, &mut pos)?.kind != TagKind::Open(1) {
        return Err(BacError::Invalid("RPM-ACK: missing result list".into()));
    }
    let mut prop = 0;
    loop {
        let t = read_tag(b, &mut pos)?;
        match t.kind {
            TagKind::Close(1) => return Ok(out),
            TagKind::Ctx(2) => prop = dec_uint(t.data) as u32,
            TagKind::Ctx(3) => {}
            TagKind::Open(4) => out.push((prop, Ok(read_values(b, &mut pos, 4)?))),
            TagKind::Open(5) => {
                let v = read_values(b, &mut pos, 5)?;
                let err = match (v.first(), v.get(1)) {
                    (Some(Value::Enum(class)), Some(Value::Enum(code))) => BacError::Error { class: *class, code: *code },
                    _ => BacError::Invalid("bad property error".into()),
                };
                out.push((prop, Err(err)));
            }
            k => return Err(BacError::Invalid(format!("RPM-ACK: unexpected tag {k:?}"))),
        }
    }
}

// ---------- client ----------

pub struct Client {
    sock: UdpSocket,
    invoke: u8,
    pub timeout: Duration,
    pub retries: u32,
    pub local_port: u16,
}

pub fn parse_addr(s: &str) -> Result<SocketAddr, String> {
    let s = s.trim();
    let with_port = if s.contains(':') { s.to_string() } else { format!("{s}:{DEFAULT_PORT}") };
    with_port
        .to_socket_addrs()
        .map_err(|e| format!("Invalid address '{s}': {e}"))?
        .find(|a| a.is_ipv4())
        .ok_or_else(|| format!("No IPv4 address for '{s}'"))
}

/// Validates a Who-Is destination: rejects subnet masks and other addresses that cannot be sent to.
pub fn parse_broadcast(s: &str) -> Result<SocketAddr, String> {
    let a = parse_addr(s)?;
    if let SocketAddr::V4(v4) = a {
        let o = v4.ip().octets();
        if o[0] == 255 && !v4.ip().is_broadcast() {
            return Err(format!(
                "{} looks like a subnet mask — use 255.255.255.255 or your subnet's broadcast address (e.g. 192.168.1.255)",
                v4.ip()
            ));
        }
        if v4.ip().is_unspecified() || o[0] == 0 || v4.ip().is_multicast() {
            return Err(format!("{} is not a valid broadcast or device address", v4.ip()));
        }
    }
    Ok(a)
}

/// Directed broadcast address of `ip/prefix` (None for /31 and /32).
pub fn subnet_broadcast(ip: std::net::Ipv4Addr, prefix: u32) -> Option<std::net::Ipv4Addr> {
    if prefix == 0 || prefix > 30 {
        return None;
    }
    let mask = u32::MAX << (32 - prefix);
    Some((u32::from(ip) | !mask).into())
}

impl Client {
    /// Binds the BACnet port (so broadcast I-Am replies are received); falls back to any port.
    pub fn new(port: u16) -> Result<Client, String> {
        let sock = UdpSocket::bind(("0.0.0.0", port))
            .or_else(|_| UdpSocket::bind("0.0.0.0:0"))
            .map_err(|e| format!("Cannot open UDP socket: {e}"))?;
        sock.set_broadcast(true).map_err(|e| e.to_string())?;
        let local_port = sock.local_addr().map(|a| a.port()).unwrap_or(0);
        Ok(Client { sock, invoke: 0, timeout: Duration::from_secs(2), retries: 1, local_port })
    }

    fn recv(&self, buf: &mut [u8], until: Instant) -> Result<Option<(usize, SocketAddr)>, BacError> {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(None);
        }
        self.sock.set_read_timeout(Some(left.max(Duration::from_millis(1)))).map_err(|e| BacError::Io(e.to_string()))?;
        match self.sock.recv_from(buf) {
            Ok(r) => Ok(Some(r)),
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => Ok(None),
            // Windows reports ICMP port-unreachable as ConnectionReset on UDP; ignore it.
            Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => Ok(Some((0, ([0, 0, 0, 0], 0).into()))),
            Err(e) => Err(BacError::Io(e.to_string())),
        }
    }

    /// Sends Who-Is and collects I-Am replies for `wait`.
    /// `broadcast` selects BVLC Original-Broadcast-NPDU (true) or Original-Unicast-NPDU.
    pub fn who_is(
        &mut self,
        dest: SocketAddr,
        broadcast: bool,
        range: Option<(u32, u32)>,
        wait: Duration,
    ) -> Result<Vec<Device>, BacError> {
        let is_bcast = broadcast;
        let frame = encode_frame(is_bcast, None, false, &encode_who_is(range));
        self.sock.send_to(&frame, dest).map_err(|e| BacError::Io(format!("send to {dest}: {e}")))?;
        let until = Instant::now() + wait;
        let mut devices: Vec<Device> = Vec::new();
        let mut buf = [0u8; 1600];
        while let Some((n, from)) = self.recv(&mut buf, until)? {
            let Some(f) = decode_frame(&buf[..n], from) else { continue };
            let Some((instance, max_apdu, segmentation, vendor_id)) = decode_i_am(f.apdu) else { continue };
            if let Some((lo, hi)) = range {
                if instance < lo || instance > hi {
                    continue;
                }
            }
            if !devices.iter().any(|d| d.instance == instance) {
                devices.push(Device { instance, addr: f.from, net: f.snet, max_apdu, segmentation, vendor_id });
            }
        }
        devices.sort_by_key(|d| d.instance);
        Ok(devices)
    }

    /// Sends a confirmed request and returns the service data of the matching ACK.
    fn transact(&mut self, dev: &Device, make: impl Fn(u8) -> Vec<u8>) -> Result<Vec<u8>, BacError> {
        self.invoke = self.invoke.wrapping_add(1);
        let invoke = self.invoke;
        let frame = encode_frame(false, dev.net.as_ref(), true, &make(invoke));
        let mut buf = vec![0u8; 1600];
        for _ in 0..=self.retries {
            self.sock.send_to(&frame, dev.addr).map_err(|e| BacError::Io(format!("send to {}: {e}", dev.addr)))?;
            let until = Instant::now() + self.timeout;
            while let Some((n, from)) = self.recv(&mut buf, until)? {
                let Some(f) = decode_frame(&buf[..n], from) else { continue };
                // A BBMD relays replies as Forwarded-NPDU: then `f.from` is the real originator.
                if from.ip() != dev.addr.ip() && f.from.ip() != dev.addr.ip() {
                    continue;
                }
                if dev.net.is_some() && f.snet != dev.net {
                    continue;
                }
                match check_reply(f.apdu, invoke) {
                    None => continue,
                    Some(r) => return r.map(|body| body.to_vec()),
                }
            }
        }
        Err(BacError::Timeout)
    }

    pub fn read_property(&mut self, dev: &Device, obj: ObjectId, prop: u32, index: Option<u32>) -> Result<Vec<Value>, BacError> {
        let body = self.transact(dev, |i| encode_read_property(i, obj, prop, index))?;
        decode_read_property_ack(&body)
    }

    pub fn read_multiple(
        &mut self,
        dev: &Device,
        obj: ObjectId,
        props: &[u32],
    ) -> Result<Vec<(u32, Result<Vec<Value>, BacError>)>, BacError> {
        let body = self.transact(dev, |i| encode_read_property_multiple(i, obj, props))?;
        decode_rpm_ack(&body)
    }
}

pub type PropResults = Vec<(u32, Result<Vec<Value>, BacError>)>;

/// A BACnet engine: the built-in `Client` or the Python library BAC0.
pub trait Bus {
    fn set_timing(&mut self, timeout: Duration, retries: u32);
    fn who_is(&mut self, dest: SocketAddr, broadcast: bool, range: Option<(u32, u32)>, wait: Duration) -> Result<Vec<Device>, BacError>;
    fn read_property(&mut self, dev: &Device, obj: ObjectId, prop: u32, index: Option<u32>) -> Result<Vec<Value>, BacError>;
    fn read_multiple(&mut self, dev: &Device, obj: ObjectId, props: &[u32]) -> Result<PropResults, BacError>;
    /// Writes one encoded value (see `enc_value`).
    fn write_property(&mut self, dev: &Device, obj: ObjectId, prop: u32, value: &[u8], priority: u8) -> Result<(), BacError>;

    /// Reads the device's object list, element by element when the whole list does not fit in one APDU.
    fn read_object_list(&mut self, dev: &Device, progress: &mut dyn FnMut(usize, usize)) -> Result<Vec<ObjectId>, BacError> {
        let devobj = ObjectId::new(OBJ_DEVICE, dev.instance);
        let objects = |v: Vec<Value>| v.into_iter().filter_map(|x| if let Value::Object(o) = x { Some(o) } else { None }).collect();
        match self.read_property(dev, devobj, PROP_OBJECT_LIST, None) {
            Ok(v) => return Ok(objects(v)),
            Err(BacError::Abort(_)) | Err(BacError::Invalid(_)) | Err(BacError::Reject(_)) | Err(BacError::Timeout) => {}
            Err(e) => return Err(e),
        }
        let count = match self.read_property(dev, devobj, PROP_OBJECT_LIST, Some(0))?.first() {
            Some(Value::Unsigned(n)) => *n as usize,
            _ => return Err(BacError::Invalid("object-list[0] is not a count".into())),
        };
        let mut out = Vec::with_capacity(count);
        for i in 1..=count {
            out.extend::<Vec<ObjectId>>(objects(self.read_property(dev, devobj, PROP_OBJECT_LIST, Some(i as u32))?));
            progress(i, count);
        }
        Ok(out)
    }
}

impl Bus for Client {
    fn set_timing(&mut self, timeout: Duration, retries: u32) {
        self.timeout = timeout;
        self.retries = retries;
    }
    fn who_is(&mut self, dest: SocketAddr, broadcast: bool, range: Option<(u32, u32)>, wait: Duration) -> Result<Vec<Device>, BacError> {
        Client::who_is(self, dest, broadcast, range, wait)
    }
    fn read_property(&mut self, dev: &Device, obj: ObjectId, prop: u32, index: Option<u32>) -> Result<Vec<Value>, BacError> {
        Client::read_property(self, dev, obj, prop, index)
    }
    fn read_multiple(&mut self, dev: &Device, obj: ObjectId, props: &[u32]) -> Result<PropResults, BacError> {
        Client::read_multiple(self, dev, obj, props)
    }
    fn write_property(&mut self, dev: &Device, obj: ObjectId, prop: u32, value: &[u8], priority: u8) -> Result<(), BacError> {
        self.transact(dev, |i| encode_write_property(i, obj, prop, value, priority)).map(|_| ())
    }
}

// ---------- names ----------

pub const OBJECT_TYPES: &[(u16, &str)] = &[
    (0, "analog-input"),
    (1, "analog-output"),
    (2, "analog-value"),
    (3, "binary-input"),
    (4, "binary-output"),
    (5, "binary-value"),
    (6, "calendar"),
    (7, "command"),
    (8, "device"),
    (9, "event-enrollment"),
    (10, "file"),
    (11, "group"),
    (12, "loop"),
    (13, "multi-state-input"),
    (14, "multi-state-output"),
    (15, "notification-class"),
    (16, "program"),
    (17, "schedule"),
    (18, "averaging"),
    (19, "multi-state-value"),
    (20, "trend-log"),
    (21, "life-safety-point"),
    (22, "life-safety-zone"),
    (23, "accumulator"),
    (24, "pulse-converter"),
    (25, "event-log"),
    (26, "global-group"),
    (27, "trend-log-multiple"),
    (28, "load-control"),
    (29, "structured-view"),
    (30, "access-door"),
    (39, "bitstring-value"),
    (40, "characterstring-value"),
    (41, "date-pattern-value"),
    (42, "date-value"),
    (43, "datetime-pattern-value"),
    (44, "datetime-value"),
    (45, "integer-value"),
    (46, "large-analog-value"),
    (47, "octetstring-value"),
    (48, "positive-integer-value"),
    (49, "time-pattern-value"),
    (50, "time-value"),
    (56, "network-port"),
];

pub fn object_type_name(t: u16) -> String {
    OBJECT_TYPES.iter().find(|(n, _)| *n == t).map(|(_, s)| s.to_string()).unwrap_or_else(|| format!("type-{t}"))
}

pub const PROPERTIES: &[(u32, &str)] = &[
    (85, "present-value"),
    (77, "object-name"),
    (28, "description"),
    (117, "units"),
    (111, "status-flags"),
    (36, "event-state"),
    (81, "out-of-service"),
    (87, "priority-array"),
    (104, "relinquish-default"),
    (65, "max-pres-value"),
    (69, "min-pres-value"),
    (74, "number-of-states"),
    (110, "state-text"),
    (4, "active-text"),
    (46, "inactive-text"),
    (75, "object-identifier"),
    (79, "object-type"),
    (76, "object-list"),
    (121, "vendor-name"),
    (120, "vendor-identifier"),
    (70, "model-name"),
    (44, "firmware-revision"),
    (12, "application-software-version"),
    (98, "protocol-version"),
    (139, "protocol-revision"),
    (62, "max-apdu-length-accepted"),
    (107, "segmentation-supported"),
    (112, "system-status"),
    (58, "location"),
    (56, "local-date"),
    (57, "local-time"),
];

pub fn property_name(p: u32) -> String {
    PROPERTIES.iter().find(|(n, _)| *n == p).map(|(_, s)| s.to_string()).unwrap_or_else(|| format!("property-{p}"))
}

pub fn units_name(u: u32) -> String {
    let s = match u {
        2 => "mA",
        3 => "A",
        5 => "V",
        18 => "Wh",
        19 => "kWh",
        27 => "Hz",
        29 => "%RH",
        47 => "W",
        48 => "kW",
        53 => "Pa",
        54 => "kPa",
        56 => "psi",
        62 => "°C",
        64 => "°F",
        71 => "h",
        72 => "min",
        73 => "s",
        84 => "cfm",
        95 => "",
        96 => "ppm",
        98 => "%",
        104 => "rpm",
        _ => return format!("units({u})"),
    };
    s.to_string()
}

fn error_class_name(c: u32) -> String {
    ["device", "object", "property", "resources", "security", "services", "vt", "communication"]
        .get(c as usize)
        .map(|s| s.to_string())
        .unwrap_or_else(|| format!("class {c}"))
}

fn error_code_name(c: u32) -> String {
    let s = match c {
        0 => "other",
        2 => "configuration-in-progress",
        3 => "device-busy",
        9 => "invalid-data-type",
        25 => "operational-problem",
        27 => "read-access-denied",
        31 => "unknown-object",
        32 => "unknown-property",
        37 => "value-out-of-range",
        40 => "write-access-denied",
        42 => "invalid-array-index",
        45 => "optional-functionality-not-supported",
        50 => "property-is-not-an-array",
        _ => return format!("code {c}"),
    };
    s.to_string()
}

fn reject_reason_name(r: u8) -> String {
    [
        "other",
        "buffer-overflow",
        "inconsistent-parameters",
        "invalid-parameter-data-type",
        "invalid-tag",
        "missing-required-parameter",
        "parameter-out-of-range",
        "too-many-arguments",
        "undefined-enumeration",
        "unrecognized-service",
    ]
    .get(r as usize)
    .map(|s| s.to_string())
    .unwrap_or_else(|| format!("reason {r}"))
}

fn abort_reason_name(r: u8) -> String {
    [
        "other",
        "buffer-overflow",
        "invalid-apdu-in-this-state",
        "preempted-by-higher-priority-task",
        "segmentation-not-supported",
        "security-error",
        "insufficient-security",
        "window-size-out-of-range",
        "application-exceeded-reply-time",
        "out-of-resources",
        "tsm-timeout",
        "apdu-too-long",
    ]
    .get(r as usize)
    .map(|s| s.to_string())
    .unwrap_or_else(|| format!("reason {r}"))
}

/// Formats a property value in a human friendly way.
pub fn format_value(obj_type: u16, prop: u32, v: &[Value]) -> String {
    let one = |x: &Value| -> String {
        match (prop, x) {
            (PROP_PRESENT_VALUE, Value::Enum(e)) if (3..=5).contains(&obj_type) => {
                if *e == 0 { "inactive".into() } else { "active".into() }
            }
            (PROP_UNITS, Value::Enum(u)) => units_name(*u),
            (PROP_OBJECT_TYPE, Value::Enum(t)) => object_type_name(*t as u16),
            (PROP_STATUS_FLAGS, Value::Bits(b)) => {
                let names = ["in-alarm", "fault", "overridden", "out-of-service"];
                let set: Vec<&str> = b.iter().zip(names).filter(|(on, _)| **on).map(|(_, n)| n).collect();
                if set.is_empty() { "normal".into() } else { set.join(", ") }
            }
            (_, Value::Real(f)) => format!("{f}"),
            _ => x.to_string(),
        }
    };
    match v {
        [] => String::new(),
        [x] => one(x),
        many => many.iter().map(one).collect::<Vec<_>>().join(", "),
    }
}

pub fn has_present_value(t: u16) -> bool {
    !matches!(t, 8 | 9 | 10 | 15 | 16 | 20 | 25 | 27 | 29 | 56)
}
