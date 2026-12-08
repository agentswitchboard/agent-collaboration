//! Shared definitions for the carrier comparison: arms, envelope encoding, content oracle, wire tags.
//!
//! Machine -> gateway uni streams start with one tag byte:
//!   'W' [s u8]                 watch for session s: records 'c' commit | 't' text
//!   'V'                        one preview envelope, then FIN (arm R, R-NEW, R-EXPIRE)
//!   'O'                        ordered preview stream: [u32 len][envelope]... (arm R-ORDERED)
//!   'X'                        one repair envelope (full snapshot of the open part), then FIN
//!   'Q' [u32 id][u32 n]        requested page of session 0 history, then FIN
//!   'S' [u8 s][u32 id][u32 n]  background page (catch-up / history), then FIN
//! Datagrams machine -> gateway: 'V' envelope (arm D, D-NEW) | 'H' [u32 part][u32 start][bytes] (arm D-HIST)
//! Bi stream CMD (opened first by the gateway): 'C' [u32 id][u64 t] | 'E'   <->   'K' [u32 id][u64 t_c][u64 t_rx] | 'Z' totals
//! Bi stream INT (opened second): 'I' [u8 s][u32 gen][u64 t] | 'A' [u8 n][n x (u32 part, u32 ver)][u64 t] | 'P' [u32 id][u32 bytes][u64 t]
pub use crate::carrier_recv::recv;
pub use crate::carrier_send::send;

use crate::prio::{bulk_byte, text_byte};

pub const NS: usize = 6;
pub const TICK_US: u64 = 20_000;
/// Encoded envelope budget including every application field.
pub const ENV_BUDGET: usize = 960;
/// tag + s + turn + part + vgen + hgen + base + result + flags + t_hand + seq + n
pub const ENV_HDR: usize = 1 + 1 + 4 * 6 + 1 + 8 + 4 + 2;
pub const ENV_PAYLOAD_MAX: usize = ENV_BUDGET - ENV_HDR;
pub const RING_VERSIONS: usize = 64;
pub const RING_BYTES: u32 = 64 * 1024;
pub const PAGE_BYTES: usize = 16_384;
pub const PAGE_WRITE: usize = 1200;
pub const CEIL_BG: u64 = 64 * 1024;
pub const CEIL_PAGE: u64 = 72 * 1024;
pub const CEIL_PREVIEW: u64 = 88 * 1024;
pub const CEIL_CTL: u64 = 96 * 1024;
pub const MAX_PREVIEW_STREAMS: usize = 32;
pub const HIST_GEN: u32 = 1;

pub const F_DELTA: u8 = 0;
pub const F_FULL: u8 = 1;
pub const F_FRAG: u8 = 2;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Arm {
    R,
    RNew,
    RExpire,
    D,
    DNew,
    ROrdered,
    DHist,
}

impl Arm {
    pub fn parse(s: &str) -> anyhow::Result<Arm> {
        Ok(match s {
            "r" => Arm::R,
            "r-new" => Arm::RNew,
            "r-expire" => Arm::RExpire,
            "d" => Arm::D,
            "d-new" => Arm::DNew,
            "r-ordered" => Arm::ROrdered,
            "d-hist" => Arm::DHist,
            o => anyhow::bail!("unknown --arm {o}"),
        })
    }
    pub fn streams(self) -> bool {
        matches!(self, Arm::R | Arm::RNew | Arm::RExpire)
    }
    pub fn datagram(self) -> bool {
        matches!(self, Arm::D | Arm::DNew)
    }
    /// NEW form (Lead's amendment 1): oversize difference alternates oldest-that-fits and newest-that-fits.
    pub fn new_form(self) -> bool {
        matches!(self, Arm::RNew | Arm::DNew)
    }
    pub fn envelopes(self) -> bool {
        self != Arm::DHist
    }
}

/// Session 0 live text: byte `off` of part `part`.
pub fn live_byte(part: u32, off: u32) -> u8 {
    text_byte(0, ((part as u64) << 32) | off as u64)
}

pub fn page_byte(s: usize, tag: u8, id: u32, o: u64) -> u8 {
    bulk_byte(s, tag, ((id as u64) << 24) + o)
}

pub struct Env<'a> {
    pub s: u8,
    pub turn: u32,
    pub part: u32,
    pub vgen: u32,
    pub hgen: u32,
    pub base: u32,
    pub result: u32,
    pub flags: u8,
    pub t_hand: u64,
    pub seq: u32,
    pub payload: &'a [u8],
}

#[allow(clippy::too_many_arguments)]
pub fn encode_env(tag: u8, part: u32, vgen: u32, base: u32, result: u32, flags: u8, seq: u32, payload: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(ENV_HDR + payload.len());
    v.push(tag);
    v.push(0u8);
    v.extend_from_slice(&part.to_le_bytes()); // turn == part in this fixture
    v.extend_from_slice(&part.to_le_bytes());
    v.extend_from_slice(&vgen.to_le_bytes());
    v.extend_from_slice(&HIST_GEN.to_le_bytes());
    v.extend_from_slice(&base.to_le_bytes());
    v.extend_from_slice(&result.to_le_bytes());
    v.push(flags);
    v.extend_from_slice(&0u64.to_le_bytes()); // t_hand, stamped at handoff
    v.extend_from_slice(&seq.to_le_bytes());
    v.extend_from_slice(&(payload.len() as u16).to_le_bytes());
    v.extend_from_slice(payload);
    v
}

/// Stamp the handoff time into an encoded envelope (offset of t_hand).
pub fn stamp(env: &mut [u8], t: u64) {
    let o = 1 + 1 + 4 * 6 + 1;
    env[o..o + 8].copy_from_slice(&t.to_le_bytes());
}

/// Parse an envelope whose tag byte has already been consumed.
pub fn parse_env(b: &[u8]) -> Option<Env<'_>> {
    if b.len() < ENV_HDR - 1 {
        return None;
    }
    let u = |i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap());
    let n = u16::from_le_bytes(b[ENV_HDR - 3..ENV_HDR - 1].try_into().unwrap()) as usize;
    if b.len() < ENV_HDR - 1 + n {
        return None;
    }
    Some(Env {
        s: b[0],
        turn: u(1),
        part: u(5),
        vgen: u(9),
        hgen: u(13),
        base: u(17),
        result: u(21),
        flags: b[25],
        t_hand: u64::from_le_bytes(b[26..34].try_into().unwrap()),
        seq: u(34),
        payload: &b[ENV_HDR - 1..ENV_HDR - 1 + n],
    })
}

/// Repair envelopes carry a whole part, so their payload length is u32 (only the preview carriers have the 960 B budget).
pub fn encode_repair(part: u32, vgen: u32, seq: u32, text: &[u8]) -> Vec<u8> {
    let mut v = encode_env(b'X', part, vgen, 0, text.len() as u32, F_FULL, seq, &[]);
    let l = v.len();
    v.truncate(l - 2);
    v.extend_from_slice(&(text.len() as u32).to_le_bytes());
    v.extend_from_slice(text);
    v
}
