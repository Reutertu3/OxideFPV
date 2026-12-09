//! Annex B access units of H.264 and H.265: NAL units, key frames and parameter sets.

use crate::rtp::Codec;

/// The NAL units of an Annex B stream, without their start codes.
pub fn nals(annex_b: &[u8]) -> impl Iterator<Item = &[u8]> {
    let mut rest = annex_b;
    std::iter::from_fn(move || {
        let start = find_start(rest)?;
        let body = &rest[start..];
        let end = find_start_code_at(body).unwrap_or(body.len());
        // A 4-byte start code leaves a zero at the end of the NAL before it.
        let nal = trim_trailing_zeros(&body[..end]);
        rest = &body[end..];
        Some(nal)
    })
    .filter(|n| !n.is_empty())
}

/// Index after the first start code (`00 00 01` or `00 00 00 01`).
fn find_start(data: &[u8]) -> Option<usize> {
    find_start_code_at(data).map(|i| i + 3)
}

/// Index of the first `00 00 01`.
fn find_start_code_at(data: &[u8]) -> Option<usize> {
    let mut i = 0;
    while i + 2 < data.len() {
        // A start code has a zero at i + 1; skip faster when it cannot.
        if data[i + 2] > 1 {
            i += 3;
        } else if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 {
            return Some(i);
        } else {
            i += 1;
        }
    }
    None
}

fn trim_trailing_zeros(nal: &[u8]) -> &[u8] {
    let mut end = nal.len();
    while end > 0 && nal[end - 1] == 0 {
        end -= 1;
    }
    &nal[..end]
}

pub fn nal_type(codec: Codec, nal: &[u8]) -> u8 {
    match (codec, nal.first()) {
        (Codec::H264, Some(b)) => b & 0x1f,
        (Codec::H265, Some(b)) => (b >> 1) & 0x3f,
        _ => 0,
    }
}

/// An IDR picture (H.264) or an IRAP picture (H.265): decoding can start here.
pub fn is_keyframe(codec: Codec, au: &[u8]) -> bool {
    nals(au).any(|n| {
        let t = nal_type(codec, n);
        match codec {
            Codec::H264 => t == 5,
            Codec::H265 => (16..=21).contains(&t),
        }
    })
}

/// The codec configuration of the access unit: for H.264 the SPS and the PPS (`csd-0`, `csd-1`), for H.265 the
/// VPS, SPS and PPS together in `csd-0`. Each NAL unit has a 4-byte start code, as MediaCodec wants them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParameterSets {
    pub csd0: Vec<u8>,
    pub csd1: Option<Vec<u8>>,
}

pub fn parameter_sets(codec: Codec, au: &[u8]) -> Option<ParameterSets> {
    let find = |want: u8| nals(au).find(|n| nal_type(codec, n) == want);
    let with_start = |parts: &[&[u8]]| {
        let mut out = Vec::new();
        for p in parts {
            out.extend_from_slice(&[0, 0, 0, 1]);
            out.extend_from_slice(p);
        }
        out
    };
    match codec {
        Codec::H264 => {
            let (sps, pps) = (find(7)?, find(8)?);
            Some(ParameterSets {
                csd0: with_start(&[sps]),
                csd1: Some(with_start(&[pps])),
            })
        }
        Codec::H265 => {
            let (vps, sps, pps) = (find(32)?, find(33)?, find(34)?);
            Some(ParameterSets {
                csd0: with_start(&[vps, sps, pps]),
                csd1: None,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nals_with_three_and_four_byte_start_codes() {
        let au = [0, 0, 0, 1, 0x67, 1, 2, 0, 0, 1, 0x68, 3, 0, 0, 0, 1, 0x65, 4, 5];
        let got: Vec<&[u8]> = nals(&au).collect();
        assert_eq!(got, vec![&[0x67, 1, 2][..], &[0x68, 3], &[0x65, 4, 5]]);
    }

    #[test]
    fn h264_keyframe_and_parameter_sets() {
        let au = [0, 0, 0, 1, 0x67, 1, 0, 0, 0, 1, 0x68, 2, 0, 0, 0, 1, 0x65, 3];
        assert!(is_keyframe(Codec::H264, &au));
        assert!(!is_keyframe(Codec::H264, &[0, 0, 0, 1, 0x41, 9]));
        let p = parameter_sets(Codec::H264, &au).unwrap();
        assert_eq!(p.csd0, [0, 0, 0, 1, 0x67, 1]);
        assert_eq!(p.csd1, Some(vec![0, 0, 0, 1, 0x68, 2]));
    }

    #[test]
    fn h265_parameter_sets_go_in_one_buffer() {
        let au = [
            0, 0, 0, 1, 0x40, 1, 0xa, 0, 0, 0, 1, 0x42, 1, 0xb, 0, 0, 0, 1, 0x44, 1, 0xc, 0, 0, 0, 1, 0x26, 1, 0xd,
        ];
        assert!(is_keyframe(Codec::H265, &au));
        let p = parameter_sets(Codec::H265, &au).unwrap();
        assert_eq!(
            p.csd0,
            [
                0, 0, 0, 1, 0x40, 1, 0xa, 0, 0, 0, 1, 0x42, 1, 0xb, 0, 0, 0, 1, 0x44, 1, 0xc
            ]
        );
        assert_eq!(p.csd1, None);
        // Without the PPS there is no configuration.
        assert_eq!(parameter_sets(Codec::H265, &au[..14]), None);
    }
}
