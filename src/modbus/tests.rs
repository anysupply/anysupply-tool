use super::proto::*;
use super::transport::*;
use super::worker::*;
use super::{format_registers, parse_reg_values, Format};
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
