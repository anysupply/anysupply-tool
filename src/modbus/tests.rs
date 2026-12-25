use super::proto::*;
use super::transport::*;
use super::worker::*;
use super::{address_label, quantity_from, short_address, format_registers, parse_address, parse_reg_values, Format, ModbusPoll, WriteDlg, WriteKind};
use eframe::egui;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::time::{Duration, Instant};

/// Minimal Modbus TCP slave: 100 holding registers (reg[i] = i*10), FC03 + FC06.
fn spawn_slave() -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let mut regs: Vec<u16> = (0..100).map(|i| i * 10).collect();
        for s in l.incoming() {
            let Ok(mut s) = s else { continue };
            loop {
                let mut h = [0u8; 7];
                if s.read_exact(&mut h).is_err() {
                    break;
                }
                let len = u16::from_be_bytes([h[4], h[5]]) as usize;
                let mut pdu = vec![0u8; len - 1];
                s.read_exact(&mut pdu).unwrap();
                let a = u16::from_be_bytes([pdu[1], pdu[2]]) as usize;
                let q = u16::from_be_bytes([pdu[3], pdu[4]]) as usize;
                let resp = match pdu[0] {
                    3 if a + q <= regs.len() => {
                        let mut r = vec![3, (q * 2) as u8];
                        for v in &regs[a..a + q] {
                            r.extend_from_slice(&v.to_be_bytes());
                        }
                        r
                    }
                    6 if a < regs.len() => {
                        regs[a] = q as u16;
                        pdu.clone()
                    }
                    3 | 6 => vec![pdu[0] | 0x80, 2],
                    f => vec![f | 0x80, 1],
                };
                let mut out = h[..4].to_vec();
                out.extend_from_slice(&((resp.len() + 1) as u16).to_be_bytes());
                out.push(h[6]);
                out.extend_from_slice(&resp);
                s.write_all(&out).unwrap();
            }
        }
    });
    port
}

#[test]
fn crc_matches_reference_frame() {
    // 01 03 00 00 00 0A C5 CD
    assert_eq!(crc16(&[1, 3, 0, 0, 0, 0x0A]).to_le_bytes(), [0xC5, 0xCD]);
}

#[test]
fn encode_requests() {
    assert_eq!(Request::read(3, 0x6B, 3).encode(), vec![3, 0, 0x6B, 0, 3]);
    assert_eq!(Request::WriteSingleCoil { addr: 0xAC, value: true }.encode(), vec![5, 0, 0xAC, 0xFF, 0]);
    let bits = vec![true, false, true, true, false, false, true, true, true, false];
    assert_eq!(
        Request::WriteMultipleCoils { addr: 19, values: bits }.encode(),
        vec![0x0F, 0, 19, 0, 10, 2, 0xCD, 0x01]
    );
    assert_eq!(
        Request::WriteMultipleRegisters { addr: 1, values: vec![0x000A, 0x0102] }.encode(),
        vec![0x10, 0, 1, 0, 2, 4, 0, 0x0A, 1, 2]
    );
}

#[test]
fn decode_responses() {
    let r = Request::ReadCoils { addr: 0, qty: 10 };
    assert_eq!(
        r.decode(&[1, 2, 0xCD, 0x01]).unwrap(),
        Response::Bits(vec![true, false, true, true, false, false, true, true, true, false])
    );
    let r = Request::read(3, 0, 2);
    assert_eq!(r.decode(&[3, 4, 0x12, 0x34, 0xFF, 0xFF]).unwrap(), Response::Registers(vec![0x1234, 0xFFFF]));
    assert!(matches!(r.decode(&[0x83, 2]), Err(MbError::Exception(2))));
    assert!(r.decode(&[3, 2, 0, 1]).is_err());
}

#[test]
fn display_and_parse_formats() {
    assert_eq!(format_registers(&[0xFFFF], Format::Signed), vec!["-1"]);
    assert_eq!(format_registers(&[0xFFFF], Format::Hex), vec!["0xFFFF"]);
    let f = parse_reg_values("1.5", Format::FloatAbcd).unwrap();
    assert_eq!(f, vec![0x3FC0, 0x0000]);
    assert_eq!(format_registers(&f, Format::FloatAbcd), vec!["1.5", ""]);
    assert_eq!(parse_reg_values("1.5", Format::FloatCdab).unwrap(), vec![0x0000, 0x3FC0]);
    assert_eq!(parse_reg_values("0x10 -1, 65535", Format::Signed).unwrap(), vec![16, 65535, 65535]);
    assert_eq!(parse_reg_values("1 2", Format::LongCdab).unwrap(), vec![1, 0, 2, 0]);
    assert_eq!(format_registers(&[0xFFFF, 0xFFFE], Format::LongAbcd)[0], "-2");
    assert_eq!(parse_reg_values("0000000000000101", Format::Binary).unwrap(), vec![5]);
    assert!(parse_reg_values("70000", Format::Unsigned).is_err());
}

#[test]
fn tcp_read_write_and_exception() {
    let port = spawn_slave();
    let s = tcp_connect("127.0.0.1", port, Duration::from_secs(1)).unwrap();
    let mut t = TcpTransport::new(s);
    let mut frames = 0;
    let mut log = |_: bool, _: &[u8]| frames += 1;

    let read = Request::read(3, 2, 3);
    let pdu = t.transact(1, &read.encode(), &mut log).unwrap();
    assert_eq!(read.decode(&pdu).unwrap(), Response::Registers(vec![20, 30, 40]));

    let w = Request::WriteSingleRegister { addr: 2, value: 1234 };
    let pdu = t.transact(1, &w.encode(), &mut log).unwrap();
    assert_eq!(w.decode(&pdu).unwrap(), Response::Written);

    let pdu = t.transact(1, &read.encode(), &mut log).unwrap();
    assert_eq!(read.decode(&pdu).unwrap(), Response::Registers(vec![1234, 30, 40]));

    let bad = Request::read(3, 99, 5);
    let pdu = t.transact(1, &bad.encode(), &mut log).unwrap();
    assert!(matches!(bad.decode(&pdu), Err(MbError::Exception(2))));
    assert_eq!(frames, 8);
}

#[test]
fn worker_connects_and_polls() {
    let port = spawn_slave();
    let (cmd, evt) = spawn(egui::Context::default());
    cmd.send(Cmd::SetPoll(PollDef { unit: 1, fc: 3, addr: 0, qty: 5, scan_ms: 50 })).unwrap();
    cmd.send(Cmd::Connect(ConnCfg { mode: Mode::Tcp, host: "127.0.0.1".into(), port, ..Default::default() }))
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut connected = false;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match evt.recv_timeout(left).expect("no poll result in time") {
            Evt::Connected(_) => connected = true,
            Evt::PollOk { data, .. } => {
                assert!(connected);
                assert_eq!(data, Response::Registers(vec![0, 10, 20, 30, 40]));
                break;
            }
            Evt::PollErr(e) => panic!("poll error: {e}"),
            Evt::Disconnected(Some(e)) => panic!("connect failed: {e}"),
            _ => {}
        }
    }
}

#[test]
fn rtu_gap_is_reasonable() {
    assert_eq!(RtuTransport::gap_for_baud(9600), Duration::from_micros(4010));
    assert_eq!(RtuTransport::gap_for_baud(115200), Duration::from_millis(2));
}

#[test]
fn modbus_addresses() {
    let p = |t: &str| parse_address(true, 3, t).ok();
    // As shown by Niagara: 40001 is holding register 0, modbus:2 is coil 1.
    assert_eq!(p("40001"), Some((3, 0)));
    assert_eq!(p("modbus:40001"), Some((3, 0)));
    assert_eq!(p("modbus:2"), Some((1, 1)));
    assert_eq!(parse_address(true, 1, "2"), Ok((1, 1)));
    assert_eq!(p("2"), Some((3, 1)));
    assert_eq!(p("10001"), Some((2, 0)));
    assert_eq!(p("30010"), Some((4, 9)));
    assert_eq!(p("00001"), Some((1, 0)));
    assert_eq!(p("465536"), Some((3, 65535)));
    for bad in ["", "0", "40000", "20001", "465537", "4000001", "-1", "abc", "ทดสอบ"] {
        assert_eq!(p(bad), None, "{bad}");
    }
    assert_eq!(parse_address(false, 3, "40001"), Ok((3, 40001)));
    assert!(parse_address(false, 3, "65536").is_err());
    // Every function takes a single digit.
    for fc in 1..=4 {
        assert_eq!(parse_address(true, fc, "2"), Ok((fc, 1)));
        assert_eq!(short_address(true, fc, 1), "2");
        assert_eq!(parse_address(false, fc, "2"), Ok((fc, 2)));
    }
    for plc in [true, false] {
        for fc in 1..=4 {
            for a in [0, 1, 9998, 9999, 65535] {
                assert_eq!(parse_address(plc, fc, &address_label(plc, fc, a)), Ok((fc, a)));
                assert_eq!(parse_address(plc, fc, &short_address(plc, fc, a)), Ok((fc, a)));
            }
        }
    }
}

#[test]
fn write_uses_the_modbus_address() {
    let mut w = WriteDlg::new(WriteKind::SingleRegister, 1, 4, Format::Signed, true);
    assert_eq!(w.addr_text, "40005");
    w.text = "7".into();
    w.addr_text = "40001".into();
    assert_eq!(w.build().unwrap().encode(), vec![6, 0, 0, 0, 7]);
    w.addr_text = "30001".into();
    assert!(w.build().is_err());
}

#[test]
fn new_connection_clears_old_data() {
    let wait = |m: &mut ModbusPoll, done: &dyn Fn(&ModbusPoll) -> bool| {
        let end = Instant::now() + Duration::from_secs(5);
        while !done(m) {
            assert!(Instant::now() < end, "timeout");
            std::thread::sleep(Duration::from_millis(5));
            m.process_events();
        }
    };
    let mut m = ModbusPoll::new(egui::Context::default());
    m.set_poll(PollDef { scan_ms: 10, ..Default::default() });
    m.conn = ConnCfg { host: "127.0.0.1".into(), port: spawn_slave(), delay_ms: 0, ..Default::default() };
    m.connect();
    wait(&mut m, &|m| m.data.is_some() && m.tx_count > 2);

    // Let results of the old connection queue up, then connect to a port where nothing listens.
    std::thread::sleep(Duration::from_millis(100));
    m.conn.port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    m.connect();
    assert!(m.data.is_none());
    wait(&mut m, &|m| m.conn_err.as_deref().is_some_and(|e| e.starts_with("Cannot connect")));
    assert!(m.data.is_none() && m.poll_err.is_none() && m.traffic.is_empty());
    assert_eq!((m.tx_count, m.err_count), (0, 0));

    // A working connection shows its own values again.
    m.conn.port = spawn_slave();
    m.connect();
    wait(&mut m, &|m| m.data.is_some());
}

#[test]
fn quantity_is_kept_from_address_0() {
    assert_eq!(quantity_from(0, 1), 1);
    assert_eq!(quantity_from(0, 2000), 2000);
    assert_eq!(quantity_from(65535, 10), 1);
    assert_eq!(quantity_from(65530, 10), 6);
}

#[test]
fn edited_definition_is_used_only_when_valid() {
    let ctx = egui::Context::default();
    let mut m = ModbusPoll::new(ctx.clone());
    let mut enter = |text: &str| {
        m.def_edit.addr_text = text.into();
        let _ = ctx.run(Default::default(), |ctx| m.show(ctx));
        (m.def.fc, m.def.addr)
    };
    assert_eq!(enter("40011"), (3, 10));
    assert_eq!(enter("nothing"), (3, 10));
    // A full number also selects the type of data.
    assert_eq!(enter("30001"), (4, 0));
    assert_eq!(enter("5"), (4, 4));
}
