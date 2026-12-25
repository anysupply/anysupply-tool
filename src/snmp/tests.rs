use super::proto::*;
use std::collections::BTreeMap;
use std::net::UdpSocket;
use std::time::Duration;

fn mib() -> BTreeMap<Vec<u32>, Value> {
    let mut m = BTreeMap::new();
    m.insert(parse_oid("1.3.6.1.2.1.1.1.0").unwrap(), Value::OctetString(b"Test agent".to_vec()));
    m.insert(parse_oid("1.3.6.1.2.1.1.3.0").unwrap(), Value::TimeTicks(123456));
    m.insert(parse_oid("1.3.6.1.2.1.1.5.0").unwrap(), Value::OctetString(b"switch-01".to_vec()));
    for i in 1..=40u32 {
        m.insert(vec![1, 3, 6, 1, 2, 1, 2, 2, 1, 10, i], Value::Counter32(i * 1000));
    }
    m.insert(parse_oid("1.3.6.1.4.1.9.1").unwrap(), Value::Integer(-5));
    m
}

/// Encodes a response with real values (the client only ever encodes NULLs).
fn encode_response(version: i64, community: &[u8], id: i32, vbs: &[VarBind]) -> Vec<u8> {
    fn tlv(tag: u8, c: &[u8]) -> Vec<u8> {
        let mut o = vec![tag];
        if c.len() < 128 {
            o.push(c.len() as u8);
        } else {
            o.extend([0x82, (c.len() >> 8) as u8, c.len() as u8]);
        }
        o.extend_from_slice(c);
        o
    }
    fn int(v: i64) -> Vec<u8> {
        let b = v.to_be_bytes();
        let mut i = 0;
        while i < 7 && ((b[i] == 0 && b[i + 1] & 0x80 == 0) || (b[i] == 0xFF && b[i + 1] & 0x80 != 0)) {
            i += 1;
        }
        b[i..].to_vec()
    }
    fn uint(v: u64) -> Vec<u8> {
        let mut b = v.to_be_bytes().to_vec();
        while b.len() > 1 && b[0] == 0 {
            b.remove(0);
        }
        if b[0] & 0x80 != 0 {
            b.insert(0, 0);
        }
        b
    }
    let mut list = Vec::new();
    for vb in vbs {
        // Reuse the client's OID encoder through a request packet.
        let req = encode_request(
            Version::V1,
            "",
            &Pdu { kind: 0xA0, request_id: 0, error_status: 0, error_index: 0, varbinds: vec![vb.clone()] },
        );
        let oid_start = req.windows(1).position(|w| w[0] == 0x06).unwrap();
        let oid_len = req[oid_start + 1] as usize;
        let mut inner = req[oid_start..oid_start + 2 + oid_len].to_vec();
        inner.extend(match &vb.value {
            Value::Integer(v) => tlv(0x02, &int(*v)),
            Value::OctetString(s) => tlv(0x04, s),
            Value::Counter32(v) => tlv(0x41, &uint(*v as u64)),
            Value::TimeTicks(v) => tlv(0x43, &uint(*v as u64)),
            Value::EndOfMibView => tlv(0x82, &[]),
            Value::NoSuchObject => tlv(0x80, &[]),
            _ => tlv(0x05, &[]),
        });
        list.extend(tlv(0x30, &inner));
    }
    let mut body = tlv(0x02, &int(id as i64));
    body.extend(tlv(0x02, &[0]));
    body.extend(tlv(0x02, &[0]));
    body.extend(tlv(0x30, &list));
    let mut msg = tlv(0x02, &int(version));
    msg.extend(tlv(0x04, community));
    msg.extend(tlv(0xA2, &body));
    tlv(0x30, &msg)
}

fn spawn_agent() -> u16 {
    let s = UdpSocket::bind("127.0.0.1:0").unwrap();
    let port = s.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let mut m = mib();
        let mut buf = [0u8; 4096];
        loop {
            let Ok((n, from)) = s.recv_from(&mut buf) else { return };
            let (ver, comm, pdu) = decode_message(&buf[..n]).unwrap();
            if pdu.kind == 0xA3 && comm == b"private" {
                let vb = &pdu.varbinds[0];
                // Only sysName and the enterprise value can be changed.
                let ok = m.get(&vb.oid).is_some_and(|v| v.type_name() == vb.value.type_name()) && vb.value.type_name() != "TimeTicks";
                if ok {
                    m.insert(vb.oid.clone(), vb.value.clone());
                }
                let r = Pdu { kind: 0xA2, error_status: if ok { 0 } else { 17 }, error_index: !ok as i64, ..pdu };
                s.send_to(&encode_request(Version::V2c, "private", &r), from).unwrap();
                continue;
            }
            if comm != b"public" || pdu.kind == 0xA3 {
                continue; // wrong community: agents stay silent
            }
            let next = |o: &Vec<u32>| {
                m.range::<Vec<u32>, _>((std::ops::Bound::Excluded(o), std::ops::Bound::Unbounded))
                    .next()
                    .map(|(k, v)| VarBind { oid: k.clone(), value: v.clone() })
                    .unwrap_or(VarBind { oid: o.clone(), value: Value::EndOfMibView })
            };
            let mut out = Vec::new();
            for vb in &pdu.varbinds {
                match pdu.kind {
                    0xA0 => out.push(VarBind {
                        oid: vb.oid.clone(),
                        value: m.get(&vb.oid).cloned().unwrap_or(Value::NoSuchObject),
                    }),
                    0xA1 => out.push(next(&vb.oid)),
                    0xA5 => {
                        let mut cur = vb.oid.clone();
                        for _ in 0..pdu.error_index {
                            let r = next(&cur);
                            cur = r.oid.clone();
                            let end = r.value == Value::EndOfMibView;
                            out.push(r);
                            if end {
                                break;
                            }
                        }
                    }
                    _ => {}
                }
            }
            s.send_to(&encode_response(ver, &comm, pdu.request_id, &out), from).unwrap();
        }
    });
    port
}

fn target(port: u16, version: Version, community: &str) -> Target {
    Target {
        host: "127.0.0.1".into(),
        port,
        community: community.into(),
        version,
        timeout: Duration::from_millis(300),
        retries: 0,
    }
}

#[test]
fn ber_roundtrip_and_oid_parsing() {
    assert!(parse_oid("1.3.6").is_ok());
    assert!(parse_oid(".1.3.6.1.2.1.1.1.0").is_ok());
    assert!(parse_oid("1.x").is_err());
    assert!(parse_oid("3.1").is_err());
    let oid = vec![1, 3, 6, 1, 4, 1, 311, 200000, 1];
    let pdu = Pdu { kind: 0xA1, request_id: 77, error_status: 0, error_index: 0, varbinds: vec![VarBind { oid: oid.clone(), value: Value::Null }] };
    let b = encode_request(Version::V2c, "public", &pdu);
    // Known prefix: SEQUENCE, INTEGER 1, OCTET STRING "public"
    assert_eq!(&b[2..13], &[2, 1, 1, 4, 6, b'p', b'u', b'b', b'l', b'i', b'c']);
    let (ver, comm, back) = decode_message(&b).unwrap();
    assert_eq!((ver, comm.as_slice()), (1, &b"public"[..]));
    assert_eq!(back, pdu);
}

#[test]
fn display_values() {
    assert_eq!(Value::TimeTicks(8_640_000 + 360_000 + 6000 + 123).to_string(), "9006123 (1d 01:01:01.23)");
    assert_eq!(Value::OctetString(vec![0, 0x1A, 0x2B, 0x3C, 0x4D, 0x5E]).to_string(), "00:1A:2B:3C:4D:5E");
    assert_eq!(Value::OctetString(b"hello".to_vec()).to_string(), "hello");
    assert_eq!(oid_name(&parse_oid("1.3.6.1.2.1.2.2.1.2.3").unwrap()).unwrap(), "ifDescr.3");
}

#[test]
fn get_getnext_walk_against_mock_agent() {
    let port = spawn_agent();
    for version in [Version::V1, Version::V2c] {
        let mut c = Client::new(target(port, version, "public")).unwrap();
        let r = c.get(&[parse_oid("1.3.6.1.2.1.1.5.0").unwrap()]).unwrap();
        assert_eq!(r[0].value, Value::OctetString(b"switch-01".to_vec()));

        let r = c.get_next(&[parse_oid("1.3.6.1.2.1.1.1.0").unwrap()]).unwrap();
        assert_eq!(oid_to_string(&r[0].oid), "1.3.6.1.2.1.1.3.0");
        assert_eq!(r[0].value, Value::TimeTicks(123456));

        let all = c.walk(&parse_oid("1.3.6.1.2.1.2.2").unwrap(), 1000, |_| {}).unwrap();
        assert_eq!(all.len(), 40, "{version:?}");
        assert_eq!(all[39].value, Value::Counter32(40000));

        let sys = c.walk(&parse_oid("1.3.6.1.2.1.1").unwrap(), 1000, |_| {}).unwrap();
        assert_eq!(sys.len(), 3);
        let limited = c.walk(&parse_oid("1.3.6.1.2.1.2").unwrap(), 7, |_| {}).unwrap();
        assert_eq!(limited.len(), 7);
    }
    // Last entry in the MIB: the walk must stop cleanly.
    let mut c = Client::new(target(port, Version::V2c, "public")).unwrap();
    let ent = c.walk(&parse_oid("1.3.6.1.4.1").unwrap(), 1000, |_| {}).unwrap();
    assert_eq!(ent, vec![VarBind { oid: parse_oid("1.3.6.1.4.1.9.1").unwrap(), value: Value::Integer(-5) }]);
}

#[test]
fn set_a_value() {
    let port = spawn_agent();
    let mut w = Client::new(target(port, Version::V2c, "private")).unwrap();
    let mut r = Client::new(target(port, Version::V2c, "public")).unwrap();
    for (oid, kind, text) in [("1.3.6.1.2.1.1.5.0", "OCTET STRING", "ชั้น 2"), ("1.3.6.1.4.1.9.1", "INTEGER", "-300")] {
        let oid = parse_oid(oid).unwrap();
        w.set(VarBind { oid: oid.clone(), value: value_from_text(kind, text).unwrap() }).unwrap();
        assert_eq!(edit_text(&r.get(&[oid]).unwrap()[0].value), (kind, text.to_string()));
    }
    let e = w.set(VarBind { oid: parse_oid("1.3.6.1.2.1.1.3.0").unwrap(), value: Value::TimeTicks(1) }).unwrap_err();
    assert_eq!(e, "Agent error: notWritable (17) (1.3.6.1.2.1.1.3.0)");
    // Without the write community the agent stays silent.
    assert!(r.set(VarBind { oid: parse_oid("1.3.6.1.4.1.9.1").unwrap(), value: Value::Integer(1) }).is_err());
}

#[test]
fn values_to_set() {
    let texts = [("INTEGER", "-5"), ("OCTET STRING", " a b "), ("OCTET STRING (hex)", "00 1A FF"), ("OID", "1.3.6.1"),
        ("IpAddress", "10.0.0.1"), ("Gauge32", "4294967295"), ("TimeTicks", "128")];
    for (kind, text) in texts {
        let value = value_from_text(kind, text).unwrap();
        assert_eq!(edit_text(&value), (kind, text.to_string()));
        let pdu = Pdu { kind: 0xA3, request_id: 1, error_status: 0, error_index: 0, varbinds: vec![VarBind { oid: vec![1, 3, 6], value }] };
        assert_eq!(decode_message(&encode_request(Version::V1, "x", &pdu)).unwrap().2, pdu);
    }
    for (kind, text) in [("INTEGER", "1.5"), ("INTEGER", "3000000000"), ("OCTET STRING (hex)", "0"), ("OCTET STRING (hex)", "กก"), ("IpAddress", "1.2.3"), ("Gauge32", "-1")] {
        assert!(value_from_text(kind, text).is_err(), "{kind} {text}");
    }
}

#[test]
fn wrong_community_times_out() {
    let port = spawn_agent();
    let mut c = Client::new(target(port, Version::V2c, "private")).unwrap();
    let e = c.get(&[parse_oid("1.3.6.1.2.1.1.5.0").unwrap()]).unwrap_err();
    assert!(e.starts_with("Timeout"), "{e}");
}
