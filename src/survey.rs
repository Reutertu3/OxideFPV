//! Channel survey: which channel is the quietest for the link, and where an OpenIPC camera sends.
//!
//! The adapter listens on each channel for a short time at a fixed gain. Two values make the noise score:
//! - false alarms per second: energy that the receiver took for a frame start, but that was none (noise, radar,
//!   video senders, microwave ovens);
//! - frames per second of other networks: Wi-Fi traffic that shares the air with the camera.

use crate::settings::CHANNELS;

/// The listen time on each channel.
pub const DWELL_MS: u64 = 250;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ChannelResult {
    pub channel: u8,
    pub false_alarms_per_s: f32,
    /// Frames of other networks per second.
    pub frames_per_s: f32,
    /// The strongest frame of another network, dBm.
    pub strongest_dbm: Option<i8>,
    /// Frames of the OpenIPC link (link ID 7669206) were received here.
    pub camera: bool,
}

impl ChannelResult {
    /// Lower is better. A frame of another network counts as 20 false alarms: it holds the channel for a full
    /// frame time, a false alarm only for a moment. A strong network counts more.
    pub fn score(&self) -> f32 {
        let strength = self.strongest_dbm.map_or(1.0, |d| if d > -60 { 2.0 } else { 1.0 });
        self.false_alarms_per_s + 20.0 * self.frames_per_s * strength
    }
}

#[derive(Clone, Debug, Default)]
pub struct Survey {
    /// The channel being measured and its number in the list, while the survey runs.
    pub progress: Option<(u8, usize)>,
    pub results: Vec<ChannelResult>,
}

impl Survey {
    pub fn total() -> usize {
        CHANNELS.len()
    }

    /// The results from the best channel to the worst. Channels with the camera come first: that is where it
    /// sends now.
    pub fn ranked(&self) -> Vec<ChannelResult> {
        let mut r = self.results.clone();
        r.sort_by(|a, b| b.camera.cmp(&a.camera).then(a.score().total_cmp(&b.score())));
        r
    }

    pub fn camera_channel(&self) -> Option<u8> {
        self.results.iter().find(|r| r.camera).map(|r| r.channel)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(channel: u8, fa: f32, frames: f32, dbm: Option<i8>, camera: bool) -> ChannelResult {
        ChannelResult {
            channel,
            false_alarms_per_s: fa,
            frames_per_s: frames,
            strongest_dbm: dbm,
            camera,
        }
    }

    #[test]
    fn ranking_puts_the_camera_first_then_the_quietest() {
        let s = Survey {
            progress: None,
            results: vec![
                r(36, 100.0, 10.0, Some(-50), false),
                r(149, 50.0, 0.0, None, false),
                r(161, 400.0, 0.0, None, true),
                r(165, 20.0, 1.0, Some(-80), false),
            ],
        };
        let order: Vec<u8> = s.ranked().iter().map(|c| c.channel).collect();
        assert_eq!(order, [161, 165, 149, 36]);
        assert_eq!(s.camera_channel(), Some(161));
    }

    #[test]
    fn a_strong_network_counts_double() {
        assert_eq!(r(1, 0.0, 1.0, Some(-50), false).score(), 40.0);
        assert_eq!(r(1, 0.0, 1.0, Some(-70), false).score(), 20.0);
    }
}
