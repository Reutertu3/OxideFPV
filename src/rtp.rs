//! RTP payload formats for H.264 (RFC 6184) and H.265 (RFC 7798): single NAL unit, aggregation and fragmentation
//! packets.

const START_CODE: [u8; 4] = [0, 0, 0, 1];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Codec {
    H264,
    H265,
}

impl Codec {
    /// Only aggregation and fragmentation packets (and the H.265 VPS) tell the codec without doubt. Each stream
    /// has them: large pictures go in fragments.
    fn of(payload: &[u8]) -> Option<Self> {
        let first = *payload.first()?;
        if matches!(first & 0x1f, 24 | 28) {
            Some(Self::H264)
        } else if matches!(first, 0x40 | 0x60 | 0x62) {
            Some(Self::H265)
        } else {
            None
        }
    }
}

/// Collects RTP packets into Annex B access units for the decoder.
#[derive(Default)]
pub struct Depacketizer {
    codec: Option<Codec>,
    frame: Vec<u8>,
    fragment: Option<Vec<u8>>,
    next_seq: Option<u16>,
    /// A sequence gap since the last access unit.
    gap: bool,
    damaged: bool,
}

impl Depacketizer {
    /// Returns an access unit when a packet with the marker bit completes it.
    pub fn push(&mut self, packet: &[u8]) -> Option<(Codec, Vec<u8>)> {
        let payload = payload(packet)?;
        let seq = u16::from_be_bytes([packet[2], packet[3]]);
        if self.next_seq.is_some_and(|next| next != seq) {
            self.fragment = None;
            self.gap = true;
        }
        self.next_seq = Some(seq.wrapping_add(1));

        if let Some(codec) = Codec::of(payload)
            && self.codec != Some(codec)
        {
            self.codec = Some(codec);
            self.frame.clear();
            self.fragment = None;
        }
        let codec = self.codec?;
        match codec {
            Codec::H264 => self.h264(payload),
            Codec::H265 => self.h265(payload),
        }
        let marker = packet[1] & 0x80 != 0;
        if !marker || self.frame.is_empty() {
            return None;
        }
        self.damaged = std::mem::take(&mut self.gap);
        Some((codec, std::mem::take(&mut self.frame)))
    }

    /// True when packets were lost since the access unit before the last one: the last one lacks data, or refers
    /// to a picture that the decoder did not get.
    pub fn damaged(&self) -> bool {
        self.damaged
    }

    fn h264(&mut self, payload: &[u8]) {
        let Some((&head, rest)) = payload.split_first() else {
            return;
        };
        match head & 0x1f {
            1..=23 => self.nal(payload),
            24 => self.aggregate(rest),
            28 => {
                if let Some((&fu, data)) = rest.split_first() {
                    self.fragment(fu & 0x80 != 0, fu & 0x40 != 0, &[(head & 0xe0) | (fu & 0x1f)], data);
                }
            }
            _ => {}
        }
    }

    fn h265(&mut self, payload: &[u8]) {
        let [b0, b1, rest @ ..] = payload else { return };
        match (b0 >> 1) & 0x3f {
            48 => self.aggregate(rest),
            49 => {
                if let Some((&fu, data)) = rest.split_first() {
                    self.fragment(
                        fu & 0x80 != 0,
                        fu & 0x40 != 0,
                        &[(b0 & 0x81) | ((fu & 0x3f) << 1), *b1],
                        data,
                    );
                }
            }
            50 => {} // PACI
            _ => self.nal(payload),
        }
    }

    /// NAL units, each after its 16-bit size.
    fn aggregate(&mut self, mut rest: &[u8]) {
        while let [a, b, tail @ ..] = rest {
            let size = u16::from_be_bytes([*a, *b]) as usize;
            let Some(nal) = tail.get(..size) else { break };
            self.nal(nal);
            rest = &tail[size..];
        }
    }

    fn fragment(&mut self, start: bool, end: bool, header: &[u8], data: &[u8]) {
        if start {
            self.fragment = Some(header.to_vec());
        }
        if let Some(fragment) = &mut self.fragment {
            fragment.extend_from_slice(data);
        }
        if end && let Some(nal) = self.fragment.take() {
            self.nal(&nal);
        }
    }

    fn nal(&mut self, nal: &[u8]) {
        self.frame.extend_from_slice(&START_CODE);
        self.frame.extend_from_slice(nal);
    }
}

fn payload(packet: &[u8]) -> Option<&[u8]> {
    let first = *packet.first()?;
    if packet.len() < 12 || first >> 6 != 2 {
        return None;
    }
    let mut start = 12 + 4 * (first & 0x0f) as usize;
    if first & 0x10 != 0 {
        let words = packet.get(start + 2..start + 4)?;
        start += 4 + 4 * u16::from_be_bytes([words[0], words[1]]) as usize;
    }
    let mut end = packet.len();
    if first & 0x20 != 0 {
        end = end.checked_sub(*packet.last()? as usize)?;
    }
    packet.get(start..end)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rtp(seq: u16, marker: bool, payload: &[u8]) -> Vec<u8> {
        let mut p = vec![0x80, if marker { 0xe0 } else { 0x60 }];
        p.extend_from_slice(&seq.to_be_bytes());
        p.extend_from_slice(&[0; 8]);
        p.extend_from_slice(payload);
        p
    }

    #[test]
    fn lost_fragment_drops_the_nal() {
        let mut d = Depacketizer::default();
        d.push(&rtp(1, false, &[0x7c, 0x85, 1, 2]));
        d.push(&rtp(3, true, &[0x7c, 0x45, 3, 4]));
        assert!(d.frame.is_empty());
    }

    #[test]
    fn a_gap_marks_the_next_unit_as_damaged() {
        let mut d = Depacketizer::default();
        d.push(&rtp(1, true, &[0x7c, 0xc5, 9]));
        assert!(!d.damaged());
        // Packet 2 is lost: unit 3 lacks nothing itself, but follows a lost one.
        assert!(d.push(&rtp(3, true, &[0x7c, 0xc5, 9])).is_some());
        assert!(d.damaged());
        d.push(&rtp(4, true, &[0x7c, 0xc5, 9]));
        assert!(!d.damaged());
    }

    #[test]
    fn h265_fragments_and_aggregation() {
        let mut d = Depacketizer::default();
        // AP with VPS (type 32) and SPS (type 33).
        let ap = [0x60, 0x01, 0, 3, 0x40, 0x01, 0xaa, 0, 3, 0x42, 0x01, 0xbb];
        assert_eq!(d.push(&rtp(1, false, &ap)), None);
        // FU of an IDR slice (type 19) in two parts.
        d.push(&rtp(2, false, &[0x62, 0x01, 0x80 | 19, 1, 2]));
        let unit = d.push(&rtp(3, true, &[0x62, 0x01, 0x40 | 19, 3]));
        let expected = [
            &[0, 0, 0, 1, 0x40, 0x01, 0xaa][..],
            &[0, 0, 0, 1, 0x42, 0x01, 0xbb],
            &[0, 0, 0, 1, 0x26, 0x01, 1, 2, 3],
        ];
        assert_eq!(unit, Some((Codec::H265, expected.concat())));
    }

    #[test]
    fn codec_comes_from_unambiguous_packets() {
        let mut d = Depacketizer::default();
        // An H.264 single NAL unit before the first fragment: not known yet, dropped.
        assert_eq!(d.push(&rtp(1, true, &[0x65, 1])), None);
        let unit = d.push(&rtp(2, true, &[0x7c, 0xc5, 9]));
        assert_eq!(unit, Some((Codec::H264, vec![0, 0, 0, 1, 0x65, 9])));
    }

    #[test]
    fn header_extension_and_padding_are_skipped() {
        let mut p = vec![0xb1, 0x80, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0];
        p.extend_from_slice(&[0, 0, 0, 0]); // one CSRC
        p.extend_from_slice(&[0xbe, 0xde, 0, 1, 9, 9, 9, 9]); // extension of one word
        p.extend_from_slice(&[0x65, 7]); // NAL
        p.extend_from_slice(&[0, 2]); // padding
        assert_eq!(payload(&p), Some(&[0x65, 7][..]));
    }
}
