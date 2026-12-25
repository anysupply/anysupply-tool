use super::proto::*;
use super::read_row;
use std::net::{SocketAddr, UdpSocket};
use std::time::Duration;

const DEV: u32 = 1234;

fn objects() -> Vec<(ObjectId, &'static str)> {
    vec![
        (ObjectId::new(OBJ_DEVICE, DEV), "Test Device"),
        (ObjectId::new(0, 1), "Room Temp"),
        (ObjectId::new(5, 3), "Fan"),
        (ObjectId::new(19, 2), "Mode"),
    ]
}

fn enc_text(out: &mut Vec<u8>, s: &str) {
    enc_tag(out, 7, false, s.len() + 1);
    out.push(0);
    out.extend_from_slice(s.as_bytes());
}

fn enc_uint(out: &mut Vec<u8>, num: u8, ctx: bool, v: u32) {
    let b = uint_bytes(v);
    enc_tag(out, num, ctx, b.len());
    out.extend(b);
}

fn enc_enum(out: &mut Vec<u8>, v: u32) {
    enc_uint(out, 9, false, v);
}

fn enc_object(out: &mut Vec<u8>, num: u8, ctx: bool, o: ObjectId) {
    enc_tag(out, num, ctx, 4);
    out.extend_from_slice(&((o.kind as u32) << 22 | o.instance).to_be_bytes());
}

fn enc_open(out: &mut Vec<u8>, num: u8) {
    out.push((num << 4) | 0x0E);
}

fn enc_close(out: &mut Vec<u8>, num: u8) {
    out.push((num << 4) | 0x0F);
}

const UNKNOWN_PROPERTY: u32 = 32;
const WRITE_ACCESS_DENIED: u32 = 40;
const SEGMENTATION_NOT_SUPPORTED: u8 = 4;
const UNRECOGNIZED_SERVICE: u8 = 9;

/// Simulated device. `rpm`: support ReadPropertyMultiple; the whole object-list is always
/// answered with Abort(segmentation-not-supported) so the indexed fallback gets exercised.
///
/// The Fan (binary-value 3) can be commanded: priority 5 is in use from the start.
struct Mock {
    rpm: bool,
    fan: Vec<Vec<u8>>,
}

impl Mock {
    fn new(rpm: bool) -> Mock {
        let mut fan = vec![vec![0]; 16];
        fan[4] = vec![0x91, 1];
        Mock { rpm, fan }
    }

    /// Encodes a property value; None = unknown-property.
    fn value(&self, mut obj: ObjectId, prop: u32, index: Option<u32>) -> Option<Vec<u8>> {
        if obj == ObjectId::new(OBJ_DEVICE, WILDCARD_INSTANCE) {
            obj.instance = DEV;
        }
        let mut v = Vec::new();
        let list = objects();
        let name = list.iter().find(|o| o.0 == obj)?.1;
        match (obj.kind, prop) {
            (_, PROP_OBJECT_NAME) => enc_text(&mut v, name),
            (_, PROP_OBJECT_IDENTIFIER) => enc_object(&mut v, 12, false, obj),
            (OBJ_DEVICE, PROP_OBJECT_LIST) => match index {
                Some(0) => enc_uint(&mut v, 2, false, list.len() as u32),
                Some(i) => enc_object(&mut v, 12, false, list.get(i as usize - 1)?.0),
                None => list.iter().for_each(|o| enc_object(&mut v, 12, false, o.0)),
            },
            (0, PROP_PRESENT_VALUE) => {
                enc_tag(&mut v, 4, false, 4);
                v.extend_from_slice(&21.5f32.to_be_bytes());
            }
            (0, PROP_UNITS) => enc_uint(&mut v, 9, false, 62),
            (5, PROP_PRESENT_VALUE) => v = self.fan.iter().find(|v| **v != [0]).cloned().unwrap_or(vec![0x91, 0]),
            (5, PROP_PRIORITY_ARRAY) => v = self.fan.concat(),
            (19, PROP_PRESENT_VALUE) => enc_uint(&mut v, 2, false, 3),
            (k, PROP_STATUS_FLAGS) if k != OBJ_DEVICE => {
                enc_tag(&mut v, 8, false, 2);
                v.extend([4, if k == 5 { 0x20 } else { 0 }]); // Fan: overridden
            }
            _ => return None,
        }
        Some(v)
    }

    /// False: write-access-denied.
    fn write(&mut self, obj: ObjectId, value: &[u8], priority: u8) -> bool {
        if obj.kind == 5 {
            self.fan[priority as usize - 1] = value.to_vec();
        }
        obj.kind == 5
    }

    /// The answer to a BACnet request, or None when there is none.
    fn answer(&mut self, a: &[u8]) -> Option<Vec<u8>> {
        if a[..2] == [0x10, 0x08] {
            let mut r = vec![0x10, 0x00];
            enc_object(&mut r, 12, false, ObjectId::new(OBJ_DEVICE, DEV));
            enc_uint(&mut r, 2, false, 1476);
            enc_enum(&mut r, 3);
            enc_uint(&mut r, 2, false, 999);
            return Some(r);
        }
        if a[0] & 0xF8 != 0 {
            return None;
        }
        let (invoke, service, mut pos) = (a[2], a[3], 4);
        let error = |code: u32| {
            let mut r = vec![0x50, invoke, service];
            enc_enum(&mut r, 2);
            enc_enum(&mut r, code);
            r
        };
        let uint = |pos: &mut usize| dec_uint(read_tag(a, pos).unwrap().data) as u32;
        let obj = ObjectId::from_raw(uint(&mut pos));
        Some(match service {
            0x0C => {
                let prop = uint(&mut pos);
                let index = (pos < a.len()).then(|| uint(&mut pos));
                if prop == PROP_OBJECT_LIST && index.is_none() {
                    return Some(vec![0x71, invoke, SEGMENTATION_NOT_SUPPORTED]);
                }
                let Some(v) = self.value(obj, prop, index) else { return Some(error(UNKNOWN_PROPERTY)) };
                let mut r = vec![0x30, invoke, service];
                enc_object(&mut r, 0, true, obj);
                enc_uint(&mut r, 1, true, prop);
                if let Some(i) = index {
                    enc_uint(&mut r, 2, true, i);
                }
                enc_open(&mut r, 3);
                r.extend(v);
                enc_close(&mut r, 3);
                r
            }
            0x0E if !self.rpm => vec![0x60, invoke, UNRECOGNIZED_SERVICE],
            0x0E => {
                assert_eq!(read_tag(a, &mut pos).unwrap().kind, TagKind::Open(1));
                let mut r = vec![0x30, invoke, service];
                enc_object(&mut r, 0, true, obj);
                enc_open(&mut r, 1);
                loop {
                    let t = read_tag(a, &mut pos).unwrap();
                    if t.kind == TagKind::Close(1) {
                        break;
                    }
                    let prop = dec_uint(t.data) as u32;
                    enc_uint(&mut r, 2, true, prop);
                    if let Some(v) = self.value(obj, prop, None) {
                        enc_open(&mut r, 4);
                        r.extend(v);
                        enc_close(&mut r, 4);
                    } else {
                        enc_open(&mut r, 5);
                        enc_enum(&mut r, 2);
                        enc_enum(&mut r, UNKNOWN_PROPERTY);
                        enc_close(&mut r, 5);
                    }
                }
                enc_close(&mut r, 1);
                r
            }
            0x0F => {
                assert_eq!(uint(&mut pos), PROP_PRESENT_VALUE);
                assert_eq!(read_tag(a, &mut pos).unwrap().kind, TagKind::Open(3));
                let start = pos;
                read_values(a, &mut pos, 3).unwrap();
                let v = &a[start..pos - 1];
                let priority = read_tag(a, &mut pos).unwrap();
                assert_eq!((priority.kind, pos), (TagKind::Ctx(4), a.len()));
                if self.write(obj, v, dec_uint(priority.data) as u8) { vec![0x20, invoke, service] } else { error(WRITE_ACCESS_DENIED) }
            }
            _ => return None,
        })
    }
}

/// Asks the simulated device without a network, so that the tool is tested without Python too.
impl Bus for Mock {
    fn set_timing(&mut self, _: Duration, _: u32) {}
    fn who_is(&mut self, addr: SocketAddr, _: Option<(u32, u32)>, _: Duration) -> Result<Vec<Device>, BacError> {
        Ok(vec![device(DEV, addr)])
    }
    fn read_property(&mut self, _: &Device, obj: ObjectId, prop: u32, index: Option<u32>) -> Result<Vec<Value>, BacError> {
        if prop == PROP_OBJECT_LIST && index.is_none() {
            return Err(BacError::Abort(SEGMENTATION_NOT_SUPPORTED));
        }
        let mut v = self.value(obj, prop, index).ok_or(BacError::Error { class: 2, code: UNKNOWN_PROPERTY })?;
        enc_close(&mut v, 3);
        read_values(&v, &mut 0, 3)
    }
    fn read_multiple(&mut self, d: &Device, obj: ObjectId, props: &[u32]) -> Result<PropResults, BacError> {
        if !self.rpm {
            return Err(BacError::Reject(UNRECOGNIZED_SERVICE));
        }
        Ok(props.iter().map(|p| (*p, self.read_property(d, obj, *p, None))).collect())
    }
    fn write_property(&mut self, _: &Device, obj: ObjectId, _: u32, value: &[u8], priority: u8) -> Result<(), BacError> {
        if self.write(obj, value, priority) { Ok(()) } else { Err(BacError::Error { class: 2, code: WRITE_ACCESS_DENIED }) }
    }
}

fn device(instance: u32, addr: SocketAddr) -> Device {
    Device { instance, addr, net: None, max_apdu: 1476, segmentation: 3, vendor_id: 999 }
}

/// The simulated device as a BACnet/IP device on this computer.
fn spawn_device(rpm: bool) -> SocketAddr {
    let s = UdpSocket::bind("127.0.0.1:0").unwrap();
    let addr = s.local_addr().unwrap();
    std::thread::spawn(move || {
        let mut mock = Mock::new(rpm);
        let mut buf = [0u8; 1600];
        while let Ok((n, from)) = s.recv_from(&mut buf) {
            // BVLC and NPDU headers; skips network messages and frames with other networks.
            if n < 8 || buf[0] != 0x81 || buf[5] & 0xA8 != 0 {
                continue;
            }
            if let Some(r) = mock.answer(&buf[6..n]) {
                let mut f = vec![0x81, 0x0A, 0, r.len() as u8 + 6, 1, 0];
                f.extend(r);
                s.send_to(&f, from).unwrap();
            }
        }
    });
    addr
}

#[test]
fn tag_encoding_roundtrip() {
    let mut b = Vec::new();
    enc_uint(&mut b, 1, true, 85);
    assert_eq!(b, vec![0x19, 85]);
    b.clear();
    enc_object(&mut b, 0, true, ObjectId::new(8, 1234));
    assert_eq!(b, vec![0x0C, 0x02, 0x00, 0x04, 0xD2]);
    b.clear();
    enc_text(&mut b, "Hello World!"); // 13 bytes -> extended length
    assert_eq!(&b[..2], &[0x75, 13]);
    let mut pos = 0;
    let t = read_tag(&b, &mut pos).unwrap();
    assert_eq!(dec_app(&t).unwrap(), Value::Text("Hello World!".into()));
    assert_eq!(pos, b.len());
    assert_eq!(format_value(0, PROP_UNITS, &[Value::Enum(62)]), "°C");
    assert_eq!(format_value(4, PROP_PRESENT_VALUE, &[Value::Enum(1)]), "active");
    assert_eq!(format_value(0, PROP_STATUS_FLAGS, &[Value::Bits(vec![false, true, false, false])]), "fault");
}

/// Reads the simulated device the way the tool does.
fn check_reading(c: &mut dyn Bus, d: &Device, rpm: bool) {
    let mut steps = 0;
    let list = c.read_object_list(d, &mut |_, _| steps += 1).unwrap();
    assert_eq!(steps, 4, "indexed fallback should read 4 elements");
    assert_eq!(list, objects().iter().map(|o| o.0).collect::<Vec<_>>());

    let mut use_rpm = true;
    let rows: Vec<_> = list.iter().map(|id| read_row(c, d, *id, &mut use_rpm).unwrap()).collect();
    assert_eq!(use_rpm, rpm);
    let text: Vec<_> = rows.iter().map(|r| [&r.name, &r.value, &r.units, &r.status].map(|s| s.as_str())).collect();
    assert_eq!(text, [["Test Device", "", "", ""], ["Room Temp", "21.5", "°C", "normal"], ["Fan", "active", "", "overridden"], ["Mode", "3", "", "normal"]]);

    let e = c.read_property(d, ObjectId::new(0, 99), PROP_PRESENT_VALUE, None).unwrap_err();
    assert_eq!(e.to_string(), "Error: property / unknown-property");
    // Used to add a device by its IP address.
    let v = c.read_property(d, ObjectId::new(OBJ_DEVICE, WILDCARD_INSTANCE), PROP_OBJECT_IDENTIFIER, None).unwrap();
    assert_eq!(v, vec![Value::Object(ObjectId::new(OBJ_DEVICE, DEV))]);
}

#[test]
fn read_objects() {
    for rpm in [true, false] {
        check_reading(&mut Mock::new(rpm), &device(DEV, "127.0.0.1:47808".parse().unwrap()), rpm);
    }
}

#[test]
fn broadcast_address_validation() {
    let e = parse_broadcast("255.255.255.0").unwrap_err();
    assert!(e.contains("subnet mask"), "{e}");
    assert!(parse_broadcast("0.0.0.0").is_err());
    assert!(parse_broadcast("255.255.255.255").is_ok());
    assert!(parse_broadcast("192.168.1.255").is_ok());
    assert_eq!(parse_broadcast("10.0.0.7:47809").unwrap(), "10.0.0.7:47809".parse().unwrap());
    assert_eq!(subnet_broadcast("192.168.1.20".parse().unwrap(), 24), Some("192.168.1.255".parse().unwrap()));
    assert_eq!(subnet_broadcast("10.1.2.3".parse().unwrap(), 23), Some("10.1.3.255".parse().unwrap()));
    assert_eq!(subnet_broadcast("10.1.2.3".parse().unwrap(), 32), None);
}

#[test]
fn add_by_ip_ignores_other_devices() {
    struct Fake(Vec<Device>);
    impl Bus for Fake {
        fn set_timing(&mut self, _: Duration, _: u32) {}
        fn who_is(&mut self, _: SocketAddr, _: Option<(u32, u32)>, _: Duration) -> Result<Vec<Device>, BacError> {
            Ok(self.0.clone())
        }
        fn read_property(&mut self, _: &Device, _: ObjectId, _: u32, _: Option<u32>) -> Result<Vec<Value>, BacError> {
            Err(BacError::Timeout)
        }
        fn read_multiple(&mut self, _: &Device, _: ObjectId, _: &[u32]) -> Result<PropResults, BacError> {
            Err(BacError::Timeout)
        }
        fn write_property(&mut self, _: &Device, _: ObjectId, _: u32, _: &[u8], _: u8) -> Result<(), BacError> {
            Err(BacError::Timeout)
        }
    }
    let dev = |instance, addr: &str| device(instance, addr.parse().unwrap());
    let mut c = Fake(vec![dev(50, "192.168.1.50:47808"), dev(77, "192.168.1.77:47808")]);
    let found = super::who_is_at(&mut c, "192.168.1.50:47808".parse().unwrap());
    assert_eq!(found.iter().map(|d| d.instance).collect::<Vec<_>>(), [50]);
}

#[test]
fn values_to_write() {
    let enc = |kind: u16, current: &[Value], text: &str| value_from_text(kind, current, text).and_then(|v| enc_value(&v));
    assert_eq!(enc(1, &[], "21.5").unwrap(), [0x44, 0x41, 0xAC, 0, 0]);
    assert_eq!(enc(4, &[Value::Null], "true").unwrap(), [0x91, 1]);
    assert_eq!(enc(19, &[], "300").unwrap(), [0x22, 1, 0x2C]);
    assert_eq!(enc(19, &[], "0").unwrap(), [0x21, 0]);
    // The type the device uses goes before the usual one.
    assert_eq!(enc(1, &[Value::Unsigned(1)], "7").unwrap(), [0x21, 7]);
    assert_eq!(enc(40, &[], "ab").unwrap(), [0x73, 0, b'a', b'b']);
    for (n, bytes) in [(-1i64, vec![0x31, 0xFF]), (127, vec![0x31, 0x7F]), (128, vec![0x32, 0, 0x80]), (-129, vec![0x32, 0xFF, 0x7F])] {
        assert_eq!(enc(45, &[], &n.to_string()).unwrap(), bytes);
        assert_eq!(dec_app(&read_tag(&bytes, &mut 0).unwrap()).unwrap(), Value::Signed(n));
    }
    assert_eq!(enc_value(&Value::Null).unwrap(), [0]);
    for (kind, text) in [(1, "abc"), (1, "NaN"), (4, "2"), (19, "-1"), (6, "1")] {
        assert!(enc(kind, &[], text).is_err(), "{kind} {text}");
    }
}

/// Commands the Fan of the simulated device and releases it again.
fn check_writing(c: &mut dyn Bus, d: &Device) {
    let fan = ObjectId::new(5, 3);
    let now = |c: &mut dyn Bus| {
        let v = read_row(c, d, fan, &mut true).unwrap().value;
        (v, super::priorities_text(5, c.read_property(d, fan, PROP_PRIORITY_ARRAY, None)))
    };
    assert_eq!(now(c), ("active".into(), "5 = active".into()));
    // A lower number wins.
    super::write_value(c, d, fan, Some("false"), 8).unwrap();
    assert_eq!(now(c), ("active".into(), "5 = active, 8 = inactive".into()));
    super::write_value(c, d, fan, None, 5).unwrap();
    assert_eq!(now(c), ("inactive".into(), "8 = inactive".into()));
    super::write_value(c, d, fan, None, 8).unwrap();
    assert_eq!(now(c), ("inactive".into(), "none".into()));

    let e = super::write_value(c, d, ObjectId::new(0, 1), Some("20"), 8).unwrap_err();
    assert_eq!(e, "Error: property / write-access-denied");
    assert_eq!(super::write_value(c, d, ObjectId::new(0, 1), Some("x"), 8).unwrap_err(), "'x' is not a valid REAL value");
}

#[test]
fn write_and_release() {
    check_writing(&mut Mock::new(true), &device(DEV, "127.0.0.1:47808".parse().unwrap()));
}

/// The same with the BAC0 that is part of the program, and over the network.
#[test]
fn bac0_reads_and_writes() {
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
            let _ = std::fs::remove_file(self.0.with_extension("lock"));
        }
    }
    let dir = super::setup::folder().unwrap();
    let _cleanup = Cleanup(dir.clone());
    // Left by a program that was closed too early.
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("half"), "").unwrap();
    // Two windows of the program that are opened at the same time.
    let other = std::thread::spawn(super::setup::prepare);
    assert_eq!((super::setup::prepare(), other.join().unwrap()), (Ok(()), Ok(())));
    assert!(!dir.join("half").exists() && super::setup::python().is_some());

    let mut c = super::bac0::Bac0::new(47901);
    c.set_timing(Duration::from_millis(1000), 0);
    for rpm in [true, false] {
        let addr = spawn_device(rpm);
        let devs = c.who_is(addr, None, Duration::from_millis(400)).unwrap();
        assert_eq!(devs, [device(DEV, addr)]);
        check_reading(&mut c, &devs[0], rpm);
    }
    check_writing(&mut c, &device(DEV, spawn_device(true)));

    // Nobody listens on this port.
    let dead = UdpSocket::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
    let e = c.read_property(&device(1, dead), ObjectId::new(OBJ_DEVICE, 1), PROP_OBJECT_NAME, None).unwrap_err();
    assert_eq!(e, BacError::Timeout);

    // The port is taken by the one above.
    let e = super::bac0::Bac0::new(47901).who_is(dead, None, Duration::from_millis(100)).unwrap_err();
    assert!(e.to_string().contains("47901 is in use"), "{e}");
}
