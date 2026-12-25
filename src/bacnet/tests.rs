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

/// Encodes a property value; None = unknown-property.
fn value(obj: ObjectId, prop: u32, index: Option<u32>) -> Option<Vec<u8>> {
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
        (5, PROP_PRESENT_VALUE) => enc_enum(&mut v, 1),
        (19, PROP_PRESENT_VALUE) => enc_uint(&mut v, 2, false, 3),
        (k, PROP_STATUS_FLAGS) if k != OBJ_DEVICE => {
            enc_tag(&mut v, 8, false, 2);
            v.extend([4, if k == 5 { 0x20 } else { 0 }]); // Fan: overridden
        }
        _ => return None,
    }
    Some(v)
}

/// Mock BACnet/IP device. `rpm`: support ReadPropertyMultiple; the whole object-list is always
/// answered with Abort(segmentation-not-supported) so the indexed fallback gets exercised.
///
/// The Fan (binary-value 3) can be commanded: priority 5 is in use from the start.
fn spawn_device(rpm: bool) -> SocketAddr {
    let s = UdpSocket::bind("127.0.0.1:0").unwrap();
    let addr = s.local_addr().unwrap();
    std::thread::spawn(move || {
        let mut buf = [0u8; 1600];
        let mut fan: Vec<Vec<u8>> = vec![vec![0]; 16];
        fan[4] = vec![0x91, 1];
        loop {
            let value = |obj: ObjectId, prop: u32, index: Option<u32>| match (obj.kind, prop) {
                (5, PROP_PRESENT_VALUE) => Some(fan.iter().find(|v| **v != [0]).cloned().unwrap_or(vec![0x91, 0])),
                (5, PROP_PRIORITY_ARRAY) => Some(fan.concat()),
                _ => value(obj, prop, index),
            };
            let Ok((n, from)) = s.recv_from(&mut buf) else { return };
            let f = decode_frame(&buf[..n], from).unwrap();
            let a = f.apdu;
            let reply: Vec<u8> = if a[0] == 0x10 && a[1] == 0x08 {
                let mut r = vec![0x10, 0x00];
                enc_object(&mut r, 12, false, ObjectId::new(OBJ_DEVICE, DEV));
                enc_uint(&mut r, 2, false, 1476);
                enc_enum(&mut r, 3);
                enc_uint(&mut r, 2, false, 999);
                r
            } else if a[0] & 0xF8 == 0 && a[3] == 0x0C {
                let (invoke, mut pos) = (a[2], 4);
                let mut obj = ObjectId::from_raw(dec_uint(read_tag(a, &mut pos).unwrap().data) as u32);
                if obj.instance == WILDCARD_INSTANCE && obj.kind == OBJ_DEVICE {
                    obj.instance = DEV;
                }
                let prop = dec_uint(read_tag(a, &mut pos).unwrap().data) as u32;
                let index = (pos < a.len()).then(|| dec_uint(read_tag(a, &mut pos).unwrap().data) as u32);
                if prop == PROP_OBJECT_LIST && index.is_none() {
                    vec![0x71, invoke, 4]
                } else {
                    match value(obj, prop, index) {
                        Some(v) => {
                            let mut r = vec![0x30, invoke, 0x0C];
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
                        None => {
                            let mut r = vec![0x50, invoke, 0x0C];
                            enc_enum(&mut r, 2);
                            enc_enum(&mut r, 32);
                            r
                        }
                    }
                }
            } else if a[0] & 0xF8 == 0 && a[3] == 0x0E {
                let (invoke, mut pos) = (a[2], 4);
                if !rpm {
                    vec![0x60, invoke, 9]
                } else {
                    let obj = ObjectId::from_raw(dec_uint(read_tag(a, &mut pos).unwrap().data) as u32);
                    read_tag(a, &mut pos).unwrap(); // opening 1
                    let mut r = vec![0x30, invoke, 0x0E];
                    enc_object(&mut r, 0, true, obj);
                    enc_open(&mut r, 1);
                    loop {
                        let t = read_tag(a, &mut pos).unwrap();
                        if t.kind == TagKind::Close(1) {
                            break;
                        }
                        let prop = dec_uint(t.data) as u32;
                        enc_uint(&mut r, 2, true, prop);
                        match value(obj, prop, None) {
                            Some(v) => {
                                enc_open(&mut r, 4);
                                r.extend(v);
                                enc_close(&mut r, 4);
                            }
                            None => {
                                enc_open(&mut r, 5);
                                enc_enum(&mut r, 2);
                                enc_enum(&mut r, 32);
                                enc_close(&mut r, 5);
                            }
                        }
                    }
                    enc_close(&mut r, 1);
                    r
                }
            } else if a[0] & 0xF8 == 0 && a[3] == 0x0F {
                let (invoke, mut pos) = (a[2], 4);
                let obj = ObjectId::from_raw(dec_uint(read_tag(a, &mut pos).unwrap().data) as u32);
                assert_eq!(dec_uint(read_tag(a, &mut pos).unwrap().data) as u32, PROP_PRESENT_VALUE);
                assert_eq!(read_tag(a, &mut pos).unwrap().kind, TagKind::Open(3));
                let start = pos;
                read_values(a, &mut pos, 3).unwrap();
                let v = a[start..pos - 1].to_vec();
                let priority = read_tag(a, &mut pos).unwrap();
                assert_eq!((priority.kind, pos), (TagKind::Ctx(4), a.len()));
                if obj.kind == 5 {
                    fan[dec_uint(priority.data) as usize - 1] = v;
                    vec![0x20, invoke, 0x0F]
                } else {
                    let mut r = vec![0x50, invoke, 0x0F];
                    enc_enum(&mut r, 2);
                    enc_enum(&mut r, 40);
                    r
                }
            } else {
                continue;
            };
            s.send_to(&encode_frame(false, None, false, &reply), from).unwrap();
        }
    });
    addr
}

fn client() -> Client {
    let mut c = Client::new(0).unwrap();
    c.timeout = Duration::from_millis(500);
    c.retries = 0;
    c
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
    // Who-Is frame: BVLC broadcast, NPDU, unconfirmed Who-Is
    assert_eq!(encode_frame(true, None, false, &encode_who_is(None)), vec![0x81, 0x0B, 0, 8, 1, 0, 0x10, 0x08]);
    assert_eq!(format_value(0, PROP_UNITS, &[Value::Enum(62)]), "°C");
    assert_eq!(format_value(4, PROP_PRESENT_VALUE, &[Value::Enum(1)]), "active");
    assert_eq!(format_value(0, PROP_STATUS_FLAGS, &[Value::Bits(vec![false, true, false, false])]), "fault");
}

#[test]
fn routed_frame_is_decoded() {
    // Forwarded-NPDU from 10.0.0.5:47808 with SNET 5 / SADR 0x07 carrying I-Am.
    let mut apdu = vec![0x10, 0x00];
    enc_object(&mut apdu, 12, false, ObjectId::new(8, 77));
    enc_uint(&mut apdu, 2, false, 480);
    enc_enum(&mut apdu, 3);
    enc_uint(&mut apdu, 2, false, 8);
    let mut f = vec![0x81, 0x04, 0, 0, 10, 0, 0, 5, 0xBA, 0xC0, 0x01, 0x08, 0, 5, 1, 7];
    f.extend(&apdu);
    let len = f.len() as u16;
    f[2..4].copy_from_slice(&len.to_be_bytes());
    let fr = decode_frame(&f, "127.0.0.1:1".parse().unwrap()).unwrap();
    assert_eq!(fr.from, "10.0.0.5:47808".parse().unwrap());
    assert_eq!(fr.snet, Some((5, vec![7])));
    assert_eq!(decode_i_am(fr.apdu), Some((77, 480, 3, 8)));
}

#[test]
fn discover_and_read_objects() {
    for rpm in [true, false] {
        let addr = spawn_device(rpm);
        let mut c = client();
        let devs = c.who_is(addr, false, None, Duration::from_millis(400)).unwrap();
        assert_eq!(devs.len(), 1);
        let d = &devs[0];
        assert_eq!((d.instance, d.vendor_id, d.max_apdu, d.addr), (DEV, 999, 1476, addr));

        let mut steps = 0;
        let list = c.read_object_list(d, &mut |_, _| steps += 1).unwrap();
        assert_eq!(steps, 4, "indexed fallback should read 4 elements");
        assert_eq!(list.len(), 4);

        let mut use_rpm = true;
        let rows: Vec<_> = list.iter().map(|id| read_row(&mut c, d, *id, &mut use_rpm).unwrap()).collect();
        assert_eq!(use_rpm, rpm);
        assert_eq!((rows[1].name.as_str(), rows[1].value.as_str(), rows[1].units.as_str()), ("Room Temp", "21.5", "°C"));
        assert_eq!((rows[2].value.as_str(), rows[2].status.as_str()), ("active", "overridden"));
        assert_eq!(rows[3].value, "3");
        assert_eq!(rows[0].name, "Test Device");

        let e = c.read_property(d, ObjectId::new(0, 99), PROP_PRESENT_VALUE, None).unwrap_err();
        assert_eq!(e.to_string(), "Error: property / unknown-property");
    }
}

#[test]
fn wildcard_device_and_timeout() {
    let addr = spawn_device(true);
    let mut c = client();
    let probe = Device { instance: WILDCARD_INSTANCE, addr, net: None, max_apdu: 480, segmentation: 3, vendor_id: 0 };
    let v = c.read_property(&probe, ObjectId::new(OBJ_DEVICE, WILDCARD_INSTANCE), PROP_OBJECT_IDENTIFIER, None).unwrap();
    assert_eq!(v, vec![Value::Object(ObjectId::new(OBJ_DEVICE, DEV))]);

    // Nobody listens on this port.
    let dead = UdpSocket::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
    let probe = Device { addr: dead, ..probe };
    let e = c.read_property(&probe, ObjectId::new(OBJ_DEVICE, 1), PROP_OBJECT_NAME, None).unwrap_err();
    assert_eq!(e, BacError::Timeout);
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
        fn who_is(&mut self, _: SocketAddr, _: bool, _: Option<(u32, u32)>, _: Duration) -> Result<Vec<Device>, BacError> {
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
    let dev = |instance, addr: &str| Device { instance, addr: addr.parse().unwrap(), net: None, max_apdu: 480, segmentation: 3, vendor_id: 0 };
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
    // Known frame: present-value of analog-output 1 at priority 8.
    let apdu = encode_write_property(1, ObjectId::new(1, 1), PROP_PRESENT_VALUE, &enc(1, &[], "21").unwrap(), 8);
    assert_eq!(apdu, [0, 5, 1, 0x0F, 0x0C, 0, 0x40, 0, 1, 0x19, 0x55, 0x3E, 0x44, 0x41, 0xA8, 0, 0, 0x3F, 0x49, 8]);
}

/// Commands the Fan of the mock device and releases it again.
fn check_writing(c: &mut dyn Bus) {
    let d = Device { instance: DEV, addr: spawn_device(true), net: None, max_apdu: 480, segmentation: 3, vendor_id: 0 };
    let fan = ObjectId::new(5, 3);
    let now = |c: &mut dyn Bus| {
        let v = read_row(c, &d, fan, &mut true).unwrap().value;
        (v, super::priorities_text(5, c.read_property(&d, fan, PROP_PRIORITY_ARRAY, None)))
    };
    assert_eq!(now(c), ("active".into(), "5 = active".into()));
    // A lower number wins.
    super::write_value(c, &d, fan, Some("false"), 8).unwrap();
    assert_eq!(now(c), ("active".into(), "5 = active, 8 = inactive".into()));
    super::write_value(c, &d, fan, None, 5).unwrap();
    assert_eq!(now(c), ("inactive".into(), "8 = inactive".into()));
    super::write_value(c, &d, fan, None, 8).unwrap();
    assert_eq!(now(c), ("inactive".into(), "none".into()));

    let e = super::write_value(c, &d, ObjectId::new(0, 1), Some("20"), 8).unwrap_err();
    assert_eq!(e, "Error: property / write-access-denied");
    assert_eq!(super::write_value(c, &d, ObjectId::new(0, 1), Some("x"), 8).unwrap_err(), "'x' is not a valid REAL value");
}

#[test]
fn write_and_release() {
    check_writing(&mut client());
}

/// Same checks through Python; needs an installed BAC0 (or ANYSUPPLY_BAC0_PYTHON).
#[test]
fn bac0_engine_reads_like_the_native_one() {
    if !super::bac0::is_installed() {
        eprintln!("skipped: BAC0 is not installed");
        return;
    }
    let mut c = super::bac0::Bac0::new(47901);
    c.set_timing(Duration::from_millis(1000), 0);
    for rpm in [true, false] {
        let addr = spawn_device(rpm);
        let devs = c.who_is(addr, false, None, Duration::from_millis(400)).unwrap();
        assert_eq!(devs.len(), 1);
        let d = &devs[0];
        assert_eq!((d.instance, d.vendor_id, d.max_apdu, d.addr, &d.net), (DEV, 999, 1476, addr, &None));

        let list = c.read_object_list(d, &mut |_, _| ()).unwrap();
        let mut native = client();
        let (mut use_a, mut use_b) = (true, true);
        for id in &list {
            assert_eq!(read_row(&mut c, d, *id, &mut use_a).unwrap(), read_row(&mut native, d, *id, &mut use_b).unwrap());
        }
        assert_eq!((list.len(), use_a), (4, rpm));

        let e = c.read_property(d, ObjectId::new(0, 99), PROP_PRESENT_VALUE, None).unwrap_err();
        assert_eq!(e.to_string(), "Error: property / unknown-property");
    }
    check_writing(&mut c);
    let dead = UdpSocket::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
    let probe = Device { instance: 1, addr: dead, net: None, max_apdu: 480, segmentation: 3, vendor_id: 0 };
    let e = c.read_property(&probe, ObjectId::new(OBJ_DEVICE, 1), PROP_OBJECT_NAME, None).unwrap_err();
    assert_eq!(e, BacError::Timeout);

    // The port is taken by the engine above.
    let e = super::bac0::Bac0::new(47901).who_is(dead, false, None, Duration::from_millis(100)).unwrap_err();
    assert!(e.to_string().contains("47901 is in use"), "{e}");
}
