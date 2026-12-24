//! The write-ahead log. Each record is
//!
//! ```text
//! | length: u32 | crc32: u32 | sequence: u64 | command bytes |
//! ```
//!
//! with the CRC over length, sequence and command. Recovery reads records until one is short, damaged
//! or out of order, and drops everything from there: a torn write can only ever cost unsynced commands.

use crate::types::*;

const HEADER: usize = 16;

pub fn encode(cmd: &Command, out: &mut Vec<u8>) {
    match *cmd {
        Command::Deposit { acct, amount } => {
            out.push(1);
            out.extend(acct.to_le_bytes());
            out.extend(amount.to_le_bytes());
        }
        Command::Withdraw { acct, amount } => {
            out.push(2);
            out.extend(acct.to_le_bytes());
            out.extend(amount.to_le_bytes());
        }
        Command::Place { acct, side, price, qty, tif, reduce_only } => {
            out.push(3);
            out.extend(acct.to_le_bytes());
            let tif = match tif {
                Tif::Gtc => 0,
                Tif::Ioc => 1,
                Tif::PostOnly => 2,
            };
            out.push((side == Side::Ask) as u8 | tif << 1 | (reduce_only as u8) << 3);
            out.extend(price.to_le_bytes());
            out.extend(qty.to_le_bytes());
        }
        Command::Cancel { acct, id } => {
            out.push(4);
            out.extend(acct.to_le_bytes());
            out.extend(id.to_le_bytes());
        }
        Command::CancelAll { acct } => {
            out.push(5);
            out.extend(acct.to_le_bytes());
        }
        Command::Mark { index } => {
            out.push(6);
            out.extend(index.to_le_bytes());
        }
        Command::Funding { rate_ppm } => {
            out.push(7);
            out.extend(rate_ppm.to_le_bytes());
        }
    }
}

/// Decodes exactly one command. `None` if the bytes are short, long or nonsense.
pub fn decode(b: &[u8]) -> Option<Command> {
    let (tag, mut b) = b.split_first()?;
    macro_rules! read {
        ($t:ty) => {{
            let (x, rest) = b.split_first_chunk()?;
            b = rest;
            <$t>::from_le_bytes(*x)
        }};
    }
    let cmd = match tag {
        1 => Command::Deposit { acct: read!(u32), amount: read!(i64) },
        2 => Command::Withdraw { acct: read!(u32), amount: read!(i64) },
        3 => {
            let acct = read!(u32);
            let flags = read!(u8);
            Command::Place {
                acct,
                side: if flags & 1 == 1 { Side::Ask } else { Side::Bid },
                tif: match flags >> 1 & 3 {
                    0 => Tif::Gtc,
                    1 => Tif::Ioc,
                    2 => Tif::PostOnly,
                    _ => return None,
                },
                reduce_only: flags >> 3 & 1 == 1,
                price: read!(u32),
                qty: read!(i64),
            }
        }
        4 => Command::Cancel { acct: read!(u32), id: read!(u64) },
        5 => Command::CancelAll { acct: read!(u32) },
        6 => Command::Mark { index: read!(u32) },
        7 => Command::Funding { rate_ppm: read!(i32) },
        _ => return None,
    };
    b.is_empty().then_some(cmd)
}

/// Appends one framed record.
pub fn append(log: &mut Vec<u8>, seq: u64, cmd: &Command) {
    let at = log.len();
    log.extend([0; HEADER]);
    log[at + 8..at + 16].copy_from_slice(&seq.to_le_bytes());
    encode(cmd, log);
    let len = (log.len() - at - HEADER) as u32;
    log[at..at + 4].copy_from_slice(&len.to_le_bytes());
    let crc = crc32(&[&log[at..at + 4], &log[at + 8..]]);
    log[at + 4..at + 8].copy_from_slice(&crc.to_le_bytes());
}

/// Reads back every intact record. Returns the commands and how many bytes of the log are good.
pub fn recover(log: &[u8]) -> (Vec<Command>, usize) {
    let mut cmds = Vec::new();
    let mut at = 0;
    while let Some(head) = log.get(at..at + HEADER) {
        let len = u32::from_le_bytes(head[..4].try_into().unwrap()) as usize;
        let crc = u32::from_le_bytes(head[4..8].try_into().unwrap());
        let seq = u64::from_le_bytes(head[8..].try_into().unwrap());
        let Some(end) = (at + HEADER).checked_add(len) else { break };
        let Some(body) = log.get(at + HEADER..end) else { break };
        if crc32(&[&head[..4], &head[8..], body]) != crc || seq != cmds.len() as u64 {
            break;
        }
        let Some(cmd) = decode(body) else { break };
        cmds.push(cmd);
        at = end;
    }
    (cmds, at)
}

const CRC: [u32; 256] = {
    let mut t = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 == 1 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            k += 1;
        }
        t[i] = c;
        i += 1;
    }
    t
};

fn crc32(parts: &[&[u8]]) -> u32 {
    let mut c = !0u32;
    for b in parts.iter().flat_map(|p| p.iter()) {
        c = CRC[((c ^ *b as u32) & 0xFF) as usize] ^ (c >> 8);
    }
    !c
}
