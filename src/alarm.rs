//! Link alarms: low signal, high loss and video lost. The pilot hears and feels them, so the aircraft can turn
//! back before the picture fails.
//!
//! - Each alarm has a hysteresis, so a value at the limit does not switch it on and off each second.
//! - A new alarm sounds at once. While alarms stay on, the sound repeats every [`REPEAT`], at most [`REPEATS`]
//!   times; then only the annunciator stays.

use std::time::{Duration, Instant};

use crate::app::{Adapter, Status};
use crate::settings::Settings;

pub const REPEAT: Duration = Duration::from_secs(5);
pub const REPEATS: u32 = 6;
/// The signal alarm goes off when the signal is this much above the limit.
const SIGNAL_HYSTERESIS: i8 = 3;
/// No picture for this time after video played: video lost.
const VIDEO_GAP: Duration = Duration::from_millis(1000);
/// After this time without video the alarm stops: the flight has ended or the camera is off.
const VIDEO_GIVE_UP: Duration = Duration::from_secs(120);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Alarm {
    LowSignal,
    HighLoss,
    VideoLost,
}

impl Alarm {
    pub fn word(self) -> &'static str {
        match self {
            Self::LowSignal => "LOW SIGNAL",
            Self::HighLoss => "HIGH LOSS",
            Self::VideoLost => "VIDEO LOST",
        }
    }
}

#[derive(Default)]
pub struct Monitor {
    active: Vec<Alarm>,
    last_sound: Option<Instant>,
    repeats: u32,
}

impl Monitor {
    /// The alarms that are on now, and true when the pilot must hear them now.
    pub fn check(&mut self, s: &Status, settings: &Settings, now: Instant) -> (&[Alarm], bool) {
        let was = std::mem::take(&mut self.active);
        let adapter = matches!(s.adapter, Adapter::Running(_));
        let playing_recently = s.video.last_frame.map(|t| now.saturating_duration_since(t));

        if adapter && let Some(dbm) = s.wfb.signal {
            let limit = settings.alarm_signal_dbm;
            let on = if was.contains(&Alarm::LowSignal) {
                dbm < limit.saturating_add(SIGNAL_HYSTERESIS)
            } else {
                dbm < limit
            };
            if on {
                self.active.push(Alarm::LowSignal);
            }
        }
        if adapter && settings.alarm_loss_percent > 0 {
            let loss = s.loss * 100.0;
            let limit = f32::from(settings.alarm_loss_percent);
            let on = if was.contains(&Alarm::HighLoss) {
                loss >= limit / 2.0
            } else {
                loss >= limit
            };
            if on {
                self.active.push(Alarm::HighLoss);
            }
        }
        if let Some(age) = playing_recently
            && age > VIDEO_GAP
            && age < VIDEO_GIVE_UP
        {
            self.active.push(Alarm::VideoLost);
        }

        let new = self.active.iter().any(|a| !was.contains(a));
        let sound = if self.active.is_empty() {
            self.repeats = 0;
            self.last_sound = None;
            false
        } else if new {
            self.repeats = 0;
            true
        } else {
            self.repeats < REPEATS
                && self
                    .last_sound
                    .is_some_and(|t| now.saturating_duration_since(t) >= REPEAT)
        };
        if sound {
            self.last_sound = Some(now);
            if !new {
                self.repeats += 1;
            }
        }
        (&self.active, sound)
    }

    /// When the interface must check again without a new status (repeat sound, video gap).
    pub fn next_check(&self, s: &Status, now: Instant) -> Option<Duration> {
        let video = s
            .video
            .last_frame
            .is_some_and(|t| now.saturating_duration_since(t) < VIDEO_GIVE_UP);
        (video || !self.active.is_empty()).then_some(Duration::from_millis(500))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(signal: i8, loss: f32) -> Status {
        let mut s = Status {
            adapter: Adapter::Running("test".into()),
            loss,
            ..Default::default()
        };
        s.wfb.signal = Some(signal);
        s
    }

    #[test]
    fn low_signal_with_hysteresis() {
        let settings = Settings::default();
        let mut m = Monitor::default();
        let t = Instant::now();
        assert_eq!(m.check(&status(-80, 0.0), &settings, t), (&[][..], false));
        assert_eq!(
            m.check(&status(-86, 0.0), &settings, t),
            (&[Alarm::LowSignal][..], true)
        );
        // −84 is above −85 but inside the hysteresis: still on, and no new sound.
        assert_eq!(
            m.check(&status(-84, 0.0), &settings, t),
            (&[Alarm::LowSignal][..], false)
        );
        assert_eq!(m.check(&status(-81, 0.0), &settings, t).0, &[][..]);
    }

    #[test]
    fn sound_repeats_a_limited_number_of_times() {
        let settings = Settings::default();
        let mut m = Monitor::default();
        let t0 = Instant::now();
        let s = status(-90, 0.0);
        assert!(m.check(&s, &settings, t0).1);
        let mut sounds = 0;
        for i in 1..=100 {
            if m.check(&s, &settings, t0 + Duration::from_secs(i)).1 {
                sounds += 1;
            }
        }
        assert_eq!(sounds, REPEATS);
    }

    #[test]
    fn a_second_alarm_sounds_at_once() {
        let settings = Settings::default();
        let mut m = Monitor::default();
        let t = Instant::now();
        m.check(&status(-90, 0.0), &settings, t);
        let (active, sound) = m.check(&status(-90, 0.2), &settings, t + Duration::from_millis(100));
        assert_eq!(active, &[Alarm::LowSignal, Alarm::HighLoss]);
        assert!(sound);
    }

    #[test]
    fn video_lost_after_a_gap_and_not_forever() {
        let settings = Settings::default();
        let mut m = Monitor::default();
        let t = Instant::now();
        let mut s = Status::default();
        s.video.last_frame = Some(t);
        assert!(m.check(&s, &settings, t + Duration::from_millis(500)).0.is_empty());
        assert_eq!(
            m.check(&s, &settings, t + Duration::from_secs(2)).0,
            &[Alarm::VideoLost]
        );
        assert!(m.check(&s, &settings, t + Duration::from_secs(200)).0.is_empty());
    }

    #[test]
    fn no_alarm_without_an_adapter_or_with_loss_off() {
        let settings = Settings {
            alarm_loss_percent: 0,
            ..Default::default()
        };
        let mut m = Monitor::default();
        let mut s = status(-95, 0.5);
        s.adapter = Adapter::None;
        assert!(m.check(&s, &settings, Instant::now()).0.is_empty());
        s.adapter = Adapter::Running("x".into());
        assert_eq!(m.check(&s, &settings, Instant::now()).0, &[Alarm::LowSignal]);
    }
}
