// Modbus PDU encoding / decoding (transport independent).

use std::fmt;

#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    ReadCoils { addr: u16, qty: u16 },
    ReadDiscreteInputs { addr: u16, qty: u16 },
    ReadHoldingRegisters { addr: u16, qty: u16 },
    ReadInputRegisters { addr: u16, qty: u16 },
    WriteSingleCoil { addr: u16, value: bool },
    WriteSingleRegister { addr: u16, value: u16 },
    WriteMultipleCoils { addr: u16, values: Vec<bool> },
    WriteMultipleRegisters { addr: u16, values: Vec<u16> },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Response {
    Bits(Vec<bool>),
    Registers(Vec<u16>),
    Written,
}

impl Response {
    pub fn len(&self) -> usize {
        match self {
            Response::Bits(b) => b.len(),
            Response::Registers(r) => r.len(),
            Response::Written => 0,
        }
    }
}

#[derive(Clone, Debug)]
pub enum MbError {
    Timeout,
    Io(String),
    Exception(u8),
    Invalid(String),
}

impl fmt::Display for MbError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MbError::Timeout => write!(f, "Timeout Error"),
            MbError::Io(e) => write!(f, "Communication error: {e}"),
            MbError::Exception(c) => write!(f, "Exception {c:02X}h: {}", exception_name(*c)),
            MbError::Invalid(e) => write!(f, "Invalid response: {e}"),
        }
    }
}

pub fn exception_name(code: u8) -> &'static str {
    match code {
        0x01 => "Illegal Function",
        0x02 => "Illegal Data Address",
        0x03 => "Illegal Data Value",
        0x04 => "Slave Device Failure",
        0x05 => "Acknowledge",
        0x06 => "Slave Device Busy",
        0x08 => "Memory Parity Error",
        0x0A => "Gateway Path Unavailable",
        0x0B => "Gateway Target Device Failed to Respond",
        _ => "Unknown Exception",
    }
}

fn pack_bits(bits: &[bool]) -> Vec<u8> {
    let mut out = vec![0u8; bits.len().div_ceil(8)];
    for (i, &b) in bits.iter().enumerate() {
        if b {
            out[i / 8] |= 1 << (i % 8);
        }
    }
    out
}

impl Request {
    /// Build a read request for function code 1, 2, 3 or 4.
    pub fn read(fc: u8, addr: u16, qty: u16) -> Request {
        match fc {
            1 => Request::ReadCoils { addr, qty },
            2 => Request::ReadDiscreteInputs { addr, qty },
            4 => Request::ReadInputRegisters { addr, qty },
            _ => Request::ReadHoldingRegisters { addr, qty },
        }
    }

    pub fn function_code(&self) -> u8 {
        match self {
            Request::ReadCoils { .. } => 0x01,
            Request::ReadDiscreteInputs { .. } => 0x02,
            Request::ReadHoldingRegisters { .. } => 0x03,
            Request::ReadInputRegisters { .. } => 0x04,
            Request::WriteSingleCoil { .. } => 0x05,
            Request::WriteSingleRegister { .. } => 0x06,
            Request::WriteMultipleCoils { .. } => 0x0F,
            Request::WriteMultipleRegisters { .. } => 0x10,
        }
    }

    pub fn name(&self) -> &'static str {
        match self {
            Request::ReadCoils { .. } => "Read Coils (01)",
            Request::ReadDiscreteInputs { .. } => "Read Discrete Inputs (02)",
            Request::ReadHoldingRegisters { .. } => "Read Holding Registers (03)",
            Request::ReadInputRegisters { .. } => "Read Input Registers (04)",
            Request::WriteSingleCoil { .. } => "Write Single Coil (05)",
            Request::WriteSingleRegister { .. } => "Write Single Register (06)",
            Request::WriteMultipleCoils { .. } => "Write Multiple Coils (15)",
            Request::WriteMultipleRegisters { .. } => "Write Multiple Registers (16)",
        }
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut p = vec![self.function_code()];
        match self {
            Request::ReadCoils { addr, qty }
            | Request::ReadDiscreteInputs { addr, qty }
            | Request::ReadHoldingRegisters { addr, qty }
            | Request::ReadInputRegisters { addr, qty } => {
                p.extend_from_slice(&addr.to_be_bytes());
                p.extend_from_slice(&qty.to_be_bytes());
            }
            Request::WriteSingleCoil { addr, value } => {
                p.extend_from_slice(&addr.to_be_bytes());
                p.extend_from_slice(if *value { &[0xFF, 0x00] } else { &[0x00, 0x00] });
            }
            Request::WriteSingleRegister { addr, value } => {
                p.extend_from_slice(&addr.to_be_bytes());
                p.extend_from_slice(&value.to_be_bytes());
            }
            Request::WriteMultipleCoils { addr, values } => {
                let bytes = pack_bits(values);
                p.extend_from_slice(&addr.to_be_bytes());
                p.extend_from_slice(&(values.len() as u16).to_be_bytes());
                p.push(bytes.len() as u8);
                p.extend_from_slice(&bytes);
            }
            Request::WriteMultipleRegisters { addr, values } => {
                p.extend_from_slice(&addr.to_be_bytes());
                p.extend_from_slice(&(values.len() as u16).to_be_bytes());
                p.push((values.len() * 2) as u8);
                for v in values {
                    p.extend_from_slice(&v.to_be_bytes());
                }
            }
        }
        p
    }

    /// Decode the response PDU (function code + data) for this request.
    pub fn decode(&self, pdu: &[u8]) -> Result<Response, MbError> {
        let fc = self.function_code();
        let short = || MbError::Invalid("response too short".into());
        let Some(&rfc) = pdu.first() else { return Err(short()) };
        if rfc == fc | 0x80 {
            return Err(MbError::Exception(pdu.get(1).copied().unwrap_or(0)));
        }
        if rfc != fc {
            return Err(MbError::Invalid(format!("unexpected function code {rfc:02X}h")));
        }
        match self {
            Request::ReadCoils { qty, .. } | Request::ReadDiscreteInputs { qty, .. } => {
                let n = *qty as usize;
                let need = n.div_ceil(8);
                let count = *pdu.get(1).ok_or_else(short)? as usize;
                if count < need || pdu.len() < 2 + need {
                    return Err(short());
                }
                Ok(Response::Bits((0..n).map(|i| (pdu[2 + i / 8] >> (i % 8)) & 1 == 1).collect()))
            }
            Request::ReadHoldingRegisters { qty, .. } | Request::ReadInputRegisters { qty, .. } => {
                let n = *qty as usize;
                let count = *pdu.get(1).ok_or_else(short)? as usize;
                if count != n * 2 || pdu.len() < 2 + n * 2 {
                    return Err(MbError::Invalid(format!("byte count {count}, expected {}", n * 2)));
                }
                Ok(Response::Registers(
                    pdu[2..2 + n * 2].chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect(),
                ))
            }
            _ => {
                if pdu.len() < 5 {
                    return Err(short());
                }
                Ok(Response::Written)
            }
        }
    }
}

/// Modbus RTU CRC-16 (poly 0xA001, init 0xFFFF). Append as little-endian.
pub fn crc16(data: &[u8]) -> u16 {
    let mut crc = 0xFFFFu16;
    for &b in data {
        crc ^= b as u16;
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xA001 } else { crc >> 1 };
        }
    }
    crc
}
