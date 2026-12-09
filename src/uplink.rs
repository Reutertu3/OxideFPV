//! The uplink to the camera: adaptive-link messages in an IP packet in the WFB-ng tunnel.
//!
//! - The camera runs `alink_drone` (OpenIPC adaptive-link) on UDP port 9999 of its tunnel address 10.5.0.10. It
//!   selects a transmit profile (MCS, bitrate, FEC, power) from the link score of the ground.
//! - The message is text: `time:score:score:recovered:lost:rssi:snr:antennas:penalty:fec_change[:idr_code]`, after
//!   its length as a 32-bit big-endian number. The scores go from 1000 (weak) to 2000 (strong). A new `idr_code`
//!   makes the camera send a key frame.
//! - The tunnel (`wfb_tun`) carries IP packets, each after its length as a 16-bit big-endian number, on radio port
//!   0xa0 from the ground.

/// The tunnel addresses of OpenIPC: ground and camera.
pub const GROUND_IP: [u8; 4] = [10, 5, 0, 1];
pub const CAMERA_IP: [u8; 4] = [10, 5, 0, 10];
pub const ALINK_PORT: u16 = 9999;
/// A message each 100 ms, as `alink_gs`.
pub const INTERVAL_MS: u64 = 100;
/// The link quality ranges of the default `alink_gs.conf`: they map to the scores 1000 and 2000.
pub const RSSI_RANGE: (f32, f32) = (-80.0, -30.0);
pub const SNR_RANGE: (f32, f32) = (12.0, 38.0);
/// A key frame request goes out in this many messages, so that one lost message does not lose it.
pub const IDR_MESSAGES: u8 = 20;

/// The link score from 1000 to 2000: the mean of the normalised signal and SNR of the stronger antenna.
pub fn score(rssi: f32, snr: f32) -> i32 {
    let norm = |v: f32, (lo, hi): (f32, f32)| ((v - lo) / (hi - lo)).clamp(0.0, 1.0);
    (1000.0 + 1000.0 * (0.5 * norm(rssi, RSSI_RANGE) + 0.5 * norm(snr, SNR_RANGE))) as i32
}

/// The link values of one message interval.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Quality {
    pub rssi: f32,
    pub snr: f32,
    pub recovered: u64,
    pub lost: u64,
    pub antennas: u8,
}

/// One adaptive-link message, with its length before it.
pub fn alink_message(unix_time: u64, q: &Quality, idr_code: Option<&str>) -> Vec<u8> {
    let s = score(q.rssi, q.snr);
    let mut text = format!(
        "{unix_time}:{s}:{s}:{}:{}:{}:{}:{}:0:0",
        q.recovered,
        q.lost,
        q.rssi.round() as i32,
        q.snr.round() as i32,
        q.antennas
    );
    if let Some(code) = idr_code {
        text.push(':');
        text.push_str(code);
    }
    let mut out = (text.len() as u32).to_be_bytes().to_vec();
    out.extend_from_slice(text.as_bytes());
    out
}

/// An IPv4 UDP packet in the framing of `wfb_tun`.
pub fn tunnel_udp(src: [u8; 4], dst: [u8; 4], src_port: u16, dst_port: u16, id: u16, payload: &[u8]) -> Vec<u8> {
    let udp_len = 8 + payload.len();
    let total = 20 + udp_len;
    let mut ip = Vec::with_capacity(2 + total);
    ip.extend_from_slice(&(total as u16).to_be_bytes());
    let start = ip.len();
    ip.extend_from_slice(&[0x45, 0]);
    ip.extend_from_slice(&(total as u16).to_be_bytes());
    ip.extend_from_slice(&id.to_be_bytes());
    // Do not fragment, TTL 64, UDP.
    ip.extend_from_slice(&[0x40, 0, 64, 17, 0, 0]);
    ip.extend_from_slice(&src);
    ip.extend_from_slice(&dst);
    let sum = checksum(&ip[start..start + 20], 0);
    ip[start + 10..start + 12].copy_from_slice(&sum.to_be_bytes());

    let udp = ip.len();
    ip.extend_from_slice(&src_port.to_be_bytes());
    ip.extend_from_slice(&dst_port.to_be_bytes());
    ip.extend_from_slice(&(udp_len as u16).to_be_bytes());
    ip.extend_from_slice(&[0, 0]);
    ip.extend_from_slice(payload);
    // The pseudo header: addresses, protocol, UDP length.
    let mut pseudo = Vec::with_capacity(12);
    pseudo.extend_from_slice(&src);
    pseudo.extend_from_slice(&dst);
    pseudo.extend_from_slice(&[0, 17]);
    pseudo.extend_from_slice(&(udp_len as u16).to_be_bytes());
    let mut sum = checksum(&ip[udp..], sum_words(&pseudo, 0));
    if sum == 0 {
        sum = 0xffff;
    }
    ip[udp + 6..udp + 8].copy_from_slice(&sum.to_be_bytes());
    ip
}

fn sum_words(data: &[u8], mut acc: u32) -> u32 {
    for pair in data.chunks(2) {
        acc += u32::from(u16::from_be_bytes([pair[0], *pair.get(1).unwrap_or(&0)]));
    }
    acc
}

/// The internet checksum (RFC 1071) of `data`, with `acc` as the sum of the words before it.
fn checksum(data: &[u8], acc: u32) -> u16 {
    let mut sum = sum_words(data, acc);
    while sum > 0xffff {
        sum = (sum & 0xffff) + (sum >> 16);
    }
    !(sum as u16)
}

/// A key frame request: a new random code in the next [`IDR_MESSAGES`] messages.
#[derive(Default)]
pub struct KeyframeRequest {
    code: Option<String>,
    left: u8,
}

impl KeyframeRequest {
    pub fn request(&mut self) {
        let mut bytes = [0u8; 4];
        if getrandom::fill(&mut bytes).is_err() {
            return;
        }
        self.code = Some(bytes.iter().map(|b| char::from(b'a' + b % 26)).collect());
        self.left = IDR_MESSAGES;
    }

    /// The code for the next message, if a request is active.
    pub fn take_code(&mut self) -> Option<String> {
        if self.left == 0 {
            return None;
        }
        self.left -= 1;
        self.code.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn score_range() {
        assert_eq!(score(-80.0, 12.0), 1000);
        assert_eq!(score(-30.0, 38.0), 2000);
        assert_eq!(score(-55.0, 25.0), 1500);
        assert_eq!(score(-100.0, 50.0), 1500);
    }

    #[test]
    fn message_text_and_length() {
        let q = Quality {
            rssi: -60.4,
            snr: 20.0,
            recovered: 3,
            lost: 1,
            antennas: 2,
        };
        let m = alink_message(1_700_000_000, &q, Some("abcd"));
        let text = "1700000000:1349:1349:3:1:-60:20:2:0:0:abcd";
        assert_eq!(&m[..4], &(text.len() as u32).to_be_bytes());
        assert_eq!(&m[4..], text.as_bytes());
    }

    #[test]
    fn ipv4_header_checksum_verifies() {
        let p = tunnel_udp(GROUND_IP, CAMERA_IP, 40000, ALINK_PORT, 7, b"hello");
        assert_eq!(u16::from_be_bytes([p[0], p[1]]) as usize, p.len() - 2);
        let ip = &p[2..];
        // The sum over a header with its checksum is 0xffff, so the complement is 0.
        assert_eq!(checksum(&ip[..20], 0), 0);
        assert_eq!(&ip[16..20], &CAMERA_IP);
        assert_eq!(u16::from_be_bytes([ip[22], ip[23]]), ALINK_PORT);
        let mut pseudo = Vec::new();
        pseudo.extend_from_slice(&GROUND_IP);
        pseudo.extend_from_slice(&CAMERA_IP);
        pseudo.extend_from_slice(&[0, 17, 0, 13]);
        assert_eq!(checksum(&ip[20..], sum_words(&pseudo, 0)), 0);
    }

    #[test]
    fn keyframe_request_lasts_a_number_of_messages() {
        let mut k = KeyframeRequest::default();
        assert_eq!(k.take_code(), None);
        k.request();
        let codes: Vec<String> = std::iter::from_fn(|| k.take_code()).collect();
        assert_eq!(codes.len(), IDR_MESSAGES as usize);
        assert!(codes.iter().all(|c| c == &codes[0] && c.len() == 4));
    }
}
