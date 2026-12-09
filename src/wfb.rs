//! The receive side of WFB-ng (`wfb_rx`): session packets, decryption and FEC of one channel.
//!
//! Each 802.11 frame has the channel ID in its MAC addresses and one WFB-ng packet:
//! - session packet: FEC settings and the session key, sealed with `crypto_box` (camera key to ground key);
//! - data packet: one fragment of a Reed-Solomon block, ChaCha20-Poly1305 with an 8-byte nonce.
//!
//! From OxideGroundControl (`src/wfb.rs`), without the Linux kernel-driver helper.

use std::collections::VecDeque;

use chacha20::ChaCha20Legacy;
use chacha20::cipher::{KeyIvInit, StreamCipher, StreamCipherSeek};
use crypto_box::aead::Aead;
use crypto_box::aead::generic_array::GenericArray;
use crypto_box::{PublicKey, SalsaBox, SecretKey};
use poly1305::Poly1305;
use poly1305::universal_hash::KeyInit;
use subtle::ConstantTimeEq;

/// Link ID of the wfb-ng link domain "default", which OpenIPC uses. The video is radio port 0.
pub const OPENIPC_CHANNEL: u32 = 7669206 << 8;
/// The MAVLink telemetry from the camera: radio port 0x10 of wfb-ng.
pub const OPENIPC_TELEMETRY: u32 = OPENIPC_CHANNEL | 0x10;
/// The `gs.key` that pairs with the `drone.key` of the OpenIPC firmware.
pub const OPENIPC_KEY: &[u8; 64] = include_bytes!("../assets/openipc_gs.key");

const IEEE80211_HEADER: usize = 24;
/// Blocks that wait for fragments, as `RX_RING_SIZE` of wfb-ng.
const RING: usize = 40;
const MAX_BLOCK: u64 = (1 << 55) - 1;
const PACKET_DATA: u8 = 1;
const PACKET_SESSION: u8 = 2;
const FEC_VDM_RS: u8 = 1;
/// The FEC fragment only closes a block.
const FEC_ONLY: u8 = 1;

/// The antenna signal (dBm) of a radiotap header: the fields before it are TSFT (8 bytes, aligned to 8), flags,
/// rate, channel (4 bytes, aligned to 2) and FHSS (2 bytes).
pub fn radiotap_signal(capture: &[u8]) -> Option<i8> {
    let word = |at: usize| Some(u32::from_le_bytes(capture.get(at..at + 4)?.try_into().ok()?));
    let present = word(4)?;
    if present & (1 << 5) == 0 {
        return None;
    }
    let mut at = 8;
    while word(at - 4)? & 1 << 31 != 0 {
        at += 4;
    }
    for (bit, size, align) in [(0, 8, 8), (1, 1, 1), (2, 1, 1), (3, 4, 2), (4, 2, 1)] {
        if present & (1 << bit) != 0 {
            at = at.next_multiple_of(align) + size;
        }
    }
    capture.get(at).map(|&s| s as i8)
}

/// The 802.11 frame in a monitor-mode capture, without the radiotap header and the FCS.
pub fn wifi_frame(capture: &[u8]) -> Option<&[u8]> {
    let len = u16::from_le_bytes([*capture.get(2)?, *capture.get(3)?]) as usize;
    let word = |at: usize| Some(u32::from_le_bytes(capture.get(at..at + 4)?.try_into().ok()?));
    let present = word(4)?;
    let mut fields = 8;
    while word(fields - 4)? & 1 << 31 != 0 {
        fields += 4;
    }
    let mut flags = 0;
    if present & 2 != 0 {
        // The TSFT field (8 bytes, aligned to 8) comes before the flags.
        let at = if present & 1 != 0 {
            fields.next_multiple_of(8) + 8
        } else {
            fields
        };
        flags = *capture.get(at)?;
    }
    if flags & 0x40 != 0 {
        return None; // bad FCS
    }
    let end = if flags & 0x10 != 0 {
        capture.len().checked_sub(4)?
    } else {
        capture.len()
    };
    capture.get(len..end)
}

#[derive(Default, Clone, Copy, Debug)]
pub struct Stats {
    /// Frames of this channel.
    pub frames: u64,
    /// WFB-ng frames of other channels (other link IDs and radio ports).
    pub other: u64,
    /// Session packets that the key did not open.
    pub bad_sessions: u64,
    /// Data fragments that FEC put back.
    pub recovered: u64,
    /// Data fragments that FEC could not put back.
    pub lost: u64,
    /// MAVLink packets of the telemetry channel, sent to the telemetry port.
    pub telemetry: u64,
    /// Frames of the telemetry channel (radio port 0x10).
    pub telemetry_frames: u64,
    /// The mean signal of the frames of the last second, in dBm, when the adapter gives it.
    pub signal: Option<i8>,
    /// The channel ID (link ID and radio port) of the last frame of another channel.
    pub last_other: u32,
}

/// The radio port of the IP tunnel from the ground to the camera (wfb-ng `gs_tunnel`, stream_tx 0xa0).
pub const OPENIPC_TUNNEL_UP: u32 = OPENIPC_CHANNEL | 0xa0;

/// The transmit side of WFB-ng (`wfb_tx`) for one channel: a session with a new key, then each payload as one FEC
/// block of `k` = 1 and `n` fragments (the payload and `n - 1` copies made by the Reed-Solomon code).
pub struct Transmitter {
    session_box: SalsaBox,
    channel: u32,
    epoch: u64,
    session_key: [u8; 32],
    fec: Fec,
    block: u64,
}

impl Transmitter {
    /// `key` is the `gs.key`: the ground secret key and the camera public key, as for the receive side.
    pub fn new(key: &[u8], channel: u32, n: usize) -> Option<Self> {
        let secret: [u8; 32] = key.get(..32)?.try_into().ok()?;
        let public: [u8; 32] = key.get(32..64)?.try_into().ok()?;
        let mut session_key = [0; 32];
        getrandom::fill(&mut session_key).ok()?;
        // The receiver drops sessions of an older epoch: the time makes a new start of the app newer.
        let epoch = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        Some(Self {
            session_box: SalsaBox::new(&PublicKey::from(public), &SecretKey::from(secret)),
            channel,
            epoch,
            session_key,
            fec: Fec::new(1, n.clamp(1, 32)),
            block: 0,
        })
    }

    fn header(&self) -> Vec<u8> {
        let id = self.channel.to_be_bytes();
        let mut h = Vec::with_capacity(IEEE80211_HEADER + 1500);
        // Data frame to broadcast; the channel ID in the two MAC addresses after "WB", as wfb-ng.
        h.extend_from_slice(&[0x08, 0x01, 0, 0, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x57, 0x42]);
        h.extend_from_slice(&id);
        h.extend_from_slice(&[0x57, 0x42]);
        h.extend_from_slice(&id);
        h.extend_from_slice(&[0, 0]);
        h
    }

    /// The session packet as an 802.11 frame. Send it before the first data and then about each second.
    pub fn session_frame(&self) -> Option<Vec<u8>> {
        let mut plain = Vec::with_capacity(47);
        plain.extend_from_slice(&self.epoch.to_be_bytes());
        plain.extend_from_slice(&self.channel.to_be_bytes());
        plain.extend_from_slice(&[FEC_VDM_RS, self.fec.k as u8, self.fec.n as u8]);
        plain.extend_from_slice(&self.session_key);
        let mut nonce = [0u8; 24];
        getrandom::fill(&mut nonce).ok()?;
        let sealed = self
            .session_box
            .encrypt(GenericArray::from_slice(&nonce), plain.as_slice())
            .ok()?;
        let mut frame = self.header();
        frame.push(PACKET_SESSION);
        frame.extend_from_slice(&nonce);
        frame.extend_from_slice(&sealed);
        Some(frame)
    }

    /// The `n` frames of one payload (at most about 1400 bytes).
    pub fn data_frames(&mut self, payload: &[u8]) -> Vec<Vec<u8>> {
        let mut plain = Vec::with_capacity(3 + payload.len());
        plain.push(0);
        plain.extend_from_slice(&(payload.len() as u16).to_be_bytes());
        plain.extend_from_slice(payload);
        let fragments = self.fec.encode(&[plain]);
        let block = self.block;
        self.block = (self.block + 1) & MAX_BLOCK;
        fragments
            .iter()
            .enumerate()
            .map(|(i, f)| {
                let mut frame = self.header();
                let at = frame.len();
                frame.push(PACKET_DATA);
                frame.extend_from_slice(&((block << 8) | i as u64).to_be_bytes());
                let sealed = seal_data(&self.session_key, &frame[at..at + 9], f);
                frame.extend_from_slice(&sealed);
                frame
            })
            .collect()
    }
}

/// `crypto_aead_chacha20poly1305_encrypt` of libsodium, the counterpart of [`open_data`].
fn seal_data(key: &[u8; 32], header: &[u8], plain: &[u8]) -> Vec<u8> {
    let mut chacha = ChaCha20Legacy::new(key.into(), header[1..9].into());
    let mut mac_key = [0; 32];
    chacha.apply_keystream(&mut mac_key);
    chacha.seek(64);
    let mut cipher = plain.to_vec();
    chacha.apply_keystream(&mut cipher);
    let mut mac = Vec::with_capacity(header.len() + cipher.len() + 16);
    mac.extend_from_slice(header);
    mac.extend_from_slice(&(header.len() as u64).to_le_bytes());
    mac.extend_from_slice(&cipher);
    mac.extend_from_slice(&(cipher.len() as u64).to_le_bytes());
    let tag = Poly1305::new(&mac_key.into()).compute_unpadded(&mac);
    cipher.extend_from_slice(&tag);
    cipher
}

/// Session packets, decryption and FEC of one channel (`Aggregator` of wfb-ng).
pub struct Aggregator {
    session_box: SalsaBox,
    channel: u32,
    epoch: u64,
    session: Option<Session>,
    pub stats: Stats,
}

struct Session {
    key: [u8; 32],
    fec: Fec,
    ring: VecDeque<Block>,
    last_block: Option<u64>,
}

struct Block {
    idx: u64,
    fragments: Vec<Option<Vec<u8>>>,
    /// The fragments before this one went out.
    sent: usize,
    count: usize,
}

impl Aggregator {
    /// `key` is a wfb-ng `gs.key`: the ground secret key, then the camera public key.
    pub fn new(key: &[u8], channel: u32) -> Option<Self> {
        let secret: [u8; 32] = key.get(..32)?.try_into().ok()?;
        let public: [u8; 32] = key.get(32..)?.try_into().ok()?;
        Some(Self {
            session_box: SalsaBox::new(&PublicKey::from(public), &SecretKey::from(secret)),
            channel,
            epoch: 0,
            session: None,
            stats: Stats::default(),
        })
    }

    pub fn has_session(&self) -> bool {
        self.session.is_some()
    }

    /// Takes an 802.11 frame and gives the UDP packets (RTP for the video) that it completes.
    pub fn push(&mut self, frame: &[u8], out: &mut dyn FnMut(&[u8])) {
        if frame.len() <= IEEE80211_HEADER || frame[10..12] != [0x57, 0x42] {
            return;
        }
        if frame[12..16] != self.channel.to_be_bytes() {
            self.stats.other += 1;
            self.stats.last_other = u32::from_be_bytes([frame[12], frame[13], frame[14], frame[15]]);
            return;
        }
        self.stats.frames += 1;
        let packet = &frame[IEEE80211_HEADER..];
        match packet[0] {
            PACKET_SESSION => self.session_packet(packet),
            PACKET_DATA => {
                if let Some(session) = &mut self.session {
                    session.data_packet(packet, &mut self.stats, out);
                }
            }
            _ => {}
        }
    }

    fn session_packet(&mut self, packet: &[u8]) {
        let Some(nonce) = packet.get(1..25) else { return };
        let Ok(data) = self.session_box.decrypt(GenericArray::from_slice(nonce), &packet[25..]) else {
            self.stats.bad_sessions += 1;
            return;
        };
        if data.len() < 47 {
            return;
        }
        let epoch = u64::from_be_bytes(data[0..8].try_into().unwrap_or_default());
        let channel = u32::from_be_bytes(data[8..12].try_into().unwrap_or_default());
        let (fec_type, k, n) = (data[12], data[13] as usize, data[14] as usize);
        if epoch < self.epoch || channel != self.channel || fec_type != FEC_VDM_RS || k < 1 || k > n {
            return;
        }
        let key: [u8; 32] = data[15..47].try_into().unwrap_or_default();
        if self.session.as_ref().is_none_or(|s| s.key != key) {
            self.epoch = epoch;
            self.session = Some(Session {
                key,
                fec: Fec::new(k, n),
                ring: VecDeque::with_capacity(RING),
                last_block: None,
            });
        }
    }
}

impl Session {
    fn data_packet(&mut self, packet: &[u8], stats: &mut Stats, out: &mut dyn FnMut(&[u8])) {
        let Some(plain) = open_data(&self.key, packet).filter(|p| p.len() >= 3) else {
            return;
        };
        let nonce = u64::from_be_bytes(packet[1..9].try_into().unwrap_or_default());
        let (idx, fragment) = (nonce >> 8, (nonce & 0xff) as usize);
        let (k, n) = (self.fec.k, self.fec.n);
        if idx > MAX_BLOCK || fragment >= n {
            return;
        }
        let Some(pos) = self.slot(idx, stats, out) else { return };
        let block = &mut self.ring[pos];
        if block.fragments[fragment].is_some() {
            return;
        }
        block.fragments[fragment] = Some(plain);
        block.count += 1;

        // The oldest block sends its fragments as soon as there is no gap before them.
        if pos == 0 {
            while block.sent < k
                && let Some(data) = &block.fragments[block.sent]
            {
                emit(data, out);
                block.sent += 1;
            }
            if block.sent == k {
                self.ring.pop_front();
                return;
            }
        }

        if block.sent < k && block.count == k {
            for _ in 0..pos {
                self.flush_front(stats, out);
            }
            let block = &mut self.ring[0];
            let missing = (block.sent..k).filter(|&f| block.fragments[f].is_none()).count();
            if missing > 0 {
                self.fec.recover(&mut block.fragments);
                stats.recovered += missing as u64;
            }
            for data in block.fragments[block.sent..k].iter().flatten() {
                emit(data, out);
            }
            self.ring.pop_front();
        }
    }

    /// The ring position of the block, with empty blocks for the ones skipped. `None`: the block went out.
    fn slot(&mut self, idx: u64, stats: &mut Stats, out: &mut dyn FnMut(&[u8])) -> Option<usize> {
        if let Some(pos) = self.ring.iter().position(|b| b.idx == idx) {
            return Some(pos);
        }
        if self.last_block.is_some_and(|last| idx <= last) {
            return None;
        }
        let new = self.last_block.map_or(1, |last| (idx - last).min(RING as u64)) as usize;
        self.last_block = Some(idx);
        for i in 0..new {
            if self.ring.len() == RING {
                self.flush_front(stats, out);
            }
            self.ring.push_back(Block {
                idx: idx - (new - 1 - i) as u64,
                fragments: vec![None; self.fec.n],
                sent: 0,
                count: 0,
            });
        }
        Some(self.ring.len() - 1)
    }

    /// Sends what the oldest block has and drops it.
    fn flush_front(&mut self, stats: &mut Stats, out: &mut dyn FnMut(&[u8])) {
        if let Some(block) = self.ring.pop_front() {
            for data in &block.fragments[block.sent..self.fec.k] {
                match data {
                    Some(data) => emit(data, out),
                    None => stats.lost += 1,
                }
            }
        }
    }
}

fn emit(data: &[u8], out: &mut dyn FnMut(&[u8])) {
    let size = u16::from_be_bytes([data[1], data[2]]) as usize;
    if data[0] & FEC_ONLY == 0
        && let Some(payload) = data.get(3..3 + size)
    {
        out(payload);
    }
}

/// `crypto_aead_chacha20poly1305_decrypt` of libsodium (the original construction, 8-byte nonce). The packet
/// header (type and nonce, 9 bytes) is the additional data.
fn open_data(key: &[u8; 32], packet: &[u8]) -> Option<Vec<u8>> {
    let (header, rest) = packet.split_at_checked(9)?;
    let (cipher, tag) = rest.split_at_checked(rest.len().checked_sub(16)?)?;
    let mut chacha = ChaCha20Legacy::new(key.into(), header[1..9].into());
    let mut mac_key = [0; 32];
    chacha.apply_keystream(&mut mac_key);
    let mut mac = Vec::with_capacity(header.len() + cipher.len() + 16);
    mac.extend_from_slice(header);
    mac.extend_from_slice(&(header.len() as u64).to_le_bytes());
    mac.extend_from_slice(cipher);
    mac.extend_from_slice(&(cipher.len() as u64).to_le_bytes());
    let expected = Poly1305::new(&mac_key.into()).compute_unpadded(&mac);
    if !bool::from(expected.as_slice().ct_eq(tag)) {
        return None;
    }
    chacha.seek(64);
    let mut plain = cipher.to_vec();
    chacha.apply_keystream(&mut plain);
    Some(plain)
}

/// GF(2^8) with the polynomial 0x11d, as zfex (Rizzo FEC).
const GF: ([u8; 510], [u8; 256]) = {
    let (mut exp, mut log) = ([0; 510], [0; 256]);
    let mut x: u16 = 1;
    let mut i = 0;
    while i < 255 {
        exp[i] = x as u8;
        exp[i + 255] = x as u8;
        log[x as usize] = i as u8;
        x <<= 1;
        if x & 0x100 != 0 {
            x ^= 0x11d;
        }
        i += 1;
    }
    (exp, log)
};

const fn gf_mul(a: u8, b: u8) -> u8 {
    if a == 0 || b == 0 {
        0
    } else {
        GF.0[GF.1[a as usize] as usize + GF.1[b as usize] as usize]
    }
}

/// The full product table (64 KiB): the FEC inner loop is one lookup per byte.
static MUL: [[u8; 256]; 256] = {
    let mut t = [[0; 256]; 256];
    let mut a = 0;
    while a < 256 {
        let mut b = 0;
        while b < 256 {
            t[a][b] = gf_mul(a as u8, b as u8);
            b += 1;
        }
        a += 1;
    }
    t
};

fn mul(a: u8, b: u8) -> u8 {
    MUL[a as usize][b as usize]
}

fn inverse(a: u8) -> u8 {
    GF.0[255 - GF.1[a as usize] as usize]
}

/// Inverse of a k × k matrix (Gauss-Jordan). `None` if it is singular.
fn invert(matrix: &[u8], k: usize) -> Option<Vec<u8>> {
    let mut a = matrix.to_vec();
    let mut inv: Vec<u8> = (0..k * k).map(|i| u8::from(i / k == i % k)).collect();
    for col in 0..k {
        let pivot = (col..k).find(|&r| a[r * k + col] != 0)?;
        for c in 0..k {
            a.swap(pivot * k + c, col * k + c);
            inv.swap(pivot * k + c, col * k + c);
        }
        let scale = inverse(a[col * k + col]);
        for c in 0..k {
            a[col * k + c] = mul(a[col * k + c], scale);
            inv[col * k + c] = mul(inv[col * k + c], scale);
        }
        for r in (0..k).filter(|&r| r != col) {
            let f = a[r * k + col];
            for c in 0..k {
                a[r * k + c] ^= mul(f, a[col * k + c]);
                inv[r * k + c] ^= mul(f, inv[col * k + c]);
            }
        }
    }
    Some(inv)
}

/// Systematic Reed-Solomon code on a Vandermonde matrix, as `fec_new` of zfex: k data and n - k FEC fragments.
struct Fec {
    k: usize,
    n: usize,
    /// n × k: the identity, then the rows of the FEC fragments.
    matrix: Vec<u8>,
}

impl Fec {
    fn new(k: usize, n: usize) -> Self {
        // Row 0 is the point 0, row r the point alpha^(r - 1).
        let vandermonde = |r: usize, c: usize| {
            if r == 0 {
                u8::from(c == 0)
            } else {
                GF.0[((r - 1) * c) % 255]
            }
        };
        let top: Vec<u8> = (0..k * k).map(|i| vandermonde(i / k, i % k)).collect();
        let top_inv = invert(&top, k).unwrap_or_default();
        let mut matrix: Vec<u8> = (0..k * k).map(|i| u8::from(i / k == i % k)).collect();
        for r in k..n {
            for c in 0..k {
                matrix.push((0..k).fold(0, |acc, i| acc ^ mul(vandermonde(r, i), top_inv[i * k + c])));
            }
        }
        Self { k, n, matrix }
    }

    /// The `n` fragments of a block of `k` data fragments: the data, then the FEC fragments. All FEC fragments have
    /// the size of the largest data fragment; shorter data fragments count as zero-padded.
    fn encode(&self, data: &[Vec<u8>]) -> Vec<Vec<u8>> {
        let size = data.iter().map(Vec::len).max().unwrap_or(0);
        let mut out = data.to_vec();
        for r in self.k..self.n {
            let mut parity = vec![0u8; size];
            for (c, d) in data.iter().enumerate() {
                let row = &MUL[self.matrix[r * self.k + c] as usize];
                for (p, &b) in parity.iter_mut().zip(d) {
                    *p ^= row[b as usize];
                }
            }
            out.push(parity);
        }
        out
    }

    /// Fills the missing data fragments (0..k) from any k fragments. Short fragments count as zero-padded.
    fn recover(&self, fragments: &mut [Option<Vec<u8>>]) {
        let k = self.k;
        let size = fragments.iter().flatten().map(Vec::len).max().unwrap_or(0);
        let mut spare = (k..self.n).filter(|&j| fragments[j].is_some());
        let rows: Option<Vec<usize>> = (0..k)
            .map(|i| if fragments[i].is_some() { Some(i) } else { spare.next() })
            .collect();
        let Some(rows) = rows else { return };
        let m: Vec<u8> = rows
            .iter()
            .flat_map(|&r| self.matrix[r * k..(r + 1) * k].iter().copied())
            .collect();
        let Some(inv) = invert(&m, k) else { return };
        let recovered: Vec<(usize, Vec<u8>)> = (0..k)
            .filter(|&i| fragments[i].is_none())
            .map(|i| {
                let mut data = vec![0; size];
                for (col, &r) in rows.iter().enumerate() {
                    let row = &MUL[inv[i * k + col] as usize];
                    if let Some(src) = &fragments[r] {
                        for (d, &s) in data.iter_mut().zip(src) {
                            *d ^= row[s as usize];
                        }
                    }
                }
                (i, data)
            })
            .collect();
        for (i, data) in recovered {
            fragments[i] = Some(data);
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    /// Frames from a reference transmitter (libsodium and the zfex of wfb-ng, same layout as wfb-ng `tx`): one
    /// session packet (k = 4, n = 6), then two blocks of four data and two FEC fragments. Payload p has
    /// 5 + 3p bytes with the values p * 16 + i.
    fn frames() -> Vec<Vec<u8>> {
        include_str!("testdata/wfb_frames.hex")
            .lines()
            .map(|l| {
                (0..l.len())
                    .step_by(2)
                    .map(|i| u8::from_str_radix(&l[i..i + 2], 16).unwrap())
                    .collect()
            })
            .collect()
    }

    fn expected(p: usize) -> Vec<u8> {
        (0..5 + 3 * p).map(|i| (p * 16 + i) as u8).collect()
    }

    fn receive(frames: impl Iterator<Item = Vec<u8>>) -> (Vec<Vec<u8>>, Stats) {
        let key = include_bytes!("testdata/wfb_key.bin");
        let mut agg = Aggregator::new(key, OPENIPC_CHANNEL).unwrap();
        let mut out = Vec::new();
        for f in frames {
            agg.push(&f, &mut |p| out.push(p.to_vec()));
        }
        (out, agg.stats)
    }

    #[test]
    fn all_fragments() {
        let (out, stats) = receive(frames().into_iter());
        assert_eq!(out, (0..8).map(expected).collect::<Vec<_>>());
        assert_eq!(stats.recovered, 0);
    }

    #[test]
    fn fec_recovers_lost_fragments() {
        // Frame 0 is the session; block 0 is frames 1..=6, block 1 frames 7..=12.
        let lost = [2, 3, 7, 10];
        let (out, stats) = receive(
            frames()
                .into_iter()
                .enumerate()
                .filter(|(i, _)| !lost.contains(i))
                .map(|(_, f)| f),
        );
        assert_eq!(out, (0..8).map(expected).collect::<Vec<_>>());
        assert_eq!(stats.recovered, 4);
    }

    #[test]
    fn too_many_lost_fragments_skip_the_gap() {
        let lost = [1, 2, 3];
        let (out, _) = receive(
            frames()
                .into_iter()
                .enumerate()
                .filter(|(i, _)| !lost.contains(i))
                .map(|(_, f)| f),
        );
        // Block 0 keeps only payload 3 and goes out when block 1 is complete.
        assert_eq!(out, [3, 4, 5, 6, 7].map(expected));
    }

    #[test]
    fn wrong_key_opens_nothing() {
        let mut agg = Aggregator::new(OPENIPC_KEY, OPENIPC_CHANNEL).unwrap();
        let mut n = 0;
        for f in frames() {
            agg.push(&f, &mut |_| n += 1);
        }
        assert_eq!((n, agg.stats.bad_sessions, agg.has_session()), (0, 1, false));
    }

    #[test]
    fn other_channel_is_ignored() {
        let mut agg = Aggregator::new(include_bytes!("testdata/wfb_key.bin"), OPENIPC_CHANNEL + 16).unwrap();
        for f in frames() {
            agg.push(&f, &mut |_| panic!("no packet expected"));
        }
        assert_eq!(agg.stats.frames, 0);
    }

    #[test]
    fn transmitter_round_trip_with_lost_fragments() {
        let key = include_bytes!("testdata/wfb_key.bin");
        // The receive side opens what the ground sends with the same key pair (crypto_box is symmetric).
        let mut tx = Transmitter::new(key, OPENIPC_TUNNEL_UP, 3).unwrap();
        let mut rx = Aggregator::new(key, OPENIPC_TUNNEL_UP).unwrap();
        let mut got = Vec::new();
        rx.push(&tx.session_frame().unwrap(), &mut |p| got.push(p.to_vec()));
        assert!(rx.has_session());
        for (i, msg) in [&b"first"[..], b"second message", b"3"].iter().enumerate() {
            let frames = tx.data_frames(msg);
            assert_eq!(frames.len(), 3);
            // Each block loses another fragment; the copies put the payload back.
            for (j, f) in frames.iter().enumerate() {
                if j != i {
                    rx.push(f, &mut |p| got.push(p.to_vec()));
                }
            }
        }
        assert_eq!(got, vec![b"first".to_vec(), b"second message".to_vec(), b"3".to_vec()]);
        assert_eq!(rx.stats.recovered, 1);
    }

    #[test]
    fn fec_encode_matches_recover() {
        let fec = Fec::new(4, 6);
        let data: Vec<Vec<u8>> = (0..4u8).map(|i| (0..10 + i).map(|b| b * 7 + i).collect()).collect();
        let mut frags: Vec<Option<Vec<u8>>> = fec.encode(&data).into_iter().map(Some).collect();
        frags[1] = None;
        frags[2] = None;
        fec.recover(&mut frags);
        assert_eq!(frags[1].as_deref().map(|f| &f[..data[1].len()]), Some(&data[1][..]));
        assert_eq!(frags[2].as_deref().map(|f| &f[..data[2].len()]), Some(&data[2][..]));
    }

    #[test]
    fn radiotap_header_and_fcs_are_removed() {
        // Present: TSFT and flags; flags 0x10 (FCS at the end).
        let mut capture = vec![0, 0, 17, 0, 0x03, 0, 0, 0];
        capture.extend_from_slice(&[0; 8]); // TSFT
        capture.push(0x10);
        capture.extend_from_slice(&[0x08, 1, 2, 3]);
        capture.extend_from_slice(&[0xaa; 4]); // FCS
        assert_eq!(wifi_frame(&capture), Some(&[0x08, 1, 2, 3][..]));
        let bad_fcs = capture.len() - 9;
        capture[bad_fcs] = 0x50;
        assert_eq!(wifi_frame(&capture), None);
    }

    #[test]
    fn radiotap_signal_after_tsft_flags_rate_and_channel() {
        let mut capture = vec![0, 0, 26, 0, 0x2f, 0, 0, 0];
        capture.extend_from_slice(&[0; 8]); // TSFT
        capture.extend_from_slice(&[0x10, 0x0c]); // flags, rate
        capture.extend_from_slice(&[0x85, 0x16, 0x40, 0x01]); // channel
        capture.push(-58i8 as u8);
        assert_eq!(radiotap_signal(&capture), Some(-58));
        capture[4] = 0x0f;
        assert_eq!(radiotap_signal(&capture), None);
    }

    #[test]
    fn radiotap_with_extended_present_words() {
        // Two present words, flags without TSFT: the flags byte is right after the words.
        let mut capture = vec![0, 0, 13, 0, 0x02, 0, 0, 0x80, 0, 0, 0, 0, 0x00];
        capture.extend_from_slice(&[0x08, 9]);
        assert_eq!(wifi_frame(&capture), Some(&[0x08, 9][..]));
    }
}
