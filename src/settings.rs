//! The persistent settings: `settings.json` in the files directory of the app.

use std::path::Path;

use serde::{Deserialize, Serialize};

/// The 20 MHz channels that an RTL8812AU can receive.
pub const CHANNELS: &[u8] = &[
    1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 36, 40, 44, 48, 52, 56, 60, 64, 100, 104, 108, 112, 116, 120, 124, 128,
    132, 136, 140, 144, 149, 153, 157, 161, 165, 169, 173, 177,
];

/// The look of the interface, as in OxideGroundControl.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Look {
    #[default]
    Dark,
    Bright,
    Glass,
}

/// Where the bar with the link and video values goes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum BarPosition {
    #[default]
    Top,
    Left,
    Right,
    /// Link values on the left, video values and the buttons on the right.
    Both,
}

/// How the bar shares the screen with the video.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum BarMode {
    /// Over the video; hidden some seconds after the last touch while video plays.
    #[default]
    AutoHide,
    /// Over the video, always shown.
    Always,
    /// In its own space: the video fits into the rest of the screen.
    Beside,
}

/// How the picture fills its area.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Scale {
    /// The whole picture, black bars where the aspect ratios differ.
    #[default]
    Fit,
    /// The whole area, the picture cut at two edges.
    Fill,
    /// The whole area and the whole picture, out of proportion.
    Stretch,
}

/// Which video decoder to use.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum DecoderChoice {
    /// The hardware decoder (Qualcomm by name on Snapdragon), else the one that Android selects.
    #[default]
    Automatic,
    /// The software decoder of Android: slower and more power, for a hardware decoder that fails on a stream.
    Software,
}

/// Where the mini values (signal, loss, rate, latency) go while the bar is hidden.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Corner {
    Off,
    #[default]
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// The primary 20 MHz channel of the camera.
    pub channel: u8,
    /// 40 MHz with the second channel above (HT40+).
    pub wide: bool,
    /// Use `gs.key` in the files directory in place of the OpenIPC default key.
    pub custom_key: bool,
    pub look: Look,
    /// The link and video values at the top.
    pub show_stats: bool,
    /// The flight values from the MAVLink telemetry.
    pub show_osd: bool,
    /// Receive RTP on this UDP port too (a camera on the Wi-Fi network of the phone).
    pub udp_port: u16,
    pub scale: Scale,
    pub decoder: DecoderChoice,
    /// Start a recording when the flight controller arms, stop it when it disarms.
    pub record_when_armed: bool,
    /// The folder for recordings (a document tree URI of Android); empty: Movies/OxideFPV.
    pub record_folder: String,
    /// The name of that folder for the interface.
    pub record_folder_name: String,
    pub bar_position: BarPosition,
    pub mini_corner: Corner,
    pub bar_mode: BarMode,
    /// Settings of 0.1.0: false selected a bar that stays. Read once into `bar_mode`, not written.
    #[serde(skip_serializing)]
    pub auto_hide: bool,
    /// Size of the interface relative to the system density.
    pub ui_scale: f32,
    /// After lost packets, keep the last good picture until the next key frame, in place of showing damaged ones.
    pub freeze_on_loss: bool,
    /// Send the link quality to the camera (OpenIPC adaptive link). The adapter transmits.
    pub uplink: bool,
    /// The transmit power index of the uplink (0.5 dB steps).
    pub uplink_power: u8,
    pub alarm_sound: bool,
    pub alarm_vibrate: bool,
    /// Low signal alarm below this mean signal of the stronger antenna.
    pub alarm_signal_dbm: i8,
    /// High loss alarm from this loss; 0: off.
    pub alarm_loss_percent: u8,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            channel: 161,
            wide: false,
            custom_key: false,
            look: Look::Glass,
            show_stats: true,
            show_osd: true,
            udp_port: 5600,
            scale: Scale::Fit,
            decoder: DecoderChoice::Automatic,
            record_when_armed: false,
            record_folder: String::new(),
            record_folder_name: String::new(),
            bar_position: BarPosition::Top,
            mini_corner: Corner::TopLeft,
            bar_mode: BarMode::AutoHide,
            auto_hide: true,
            ui_scale: 1.0,
            freeze_on_loss: false,
            uplink: false,
            uplink_power: 30,
            alarm_sound: true,
            alarm_vibrate: true,
            alarm_signal_dbm: -85,
            alarm_loss_percent: 10,
        }
    }
}

impl Settings {
    pub fn load(dir: &Path) -> Self {
        std::fs::read(dir.join("settings.json"))
            .ok()
            .and_then(|b| serde_json::from_slice::<Self>(&b).ok())
            .map(Self::sanitized)
            .unwrap_or_default()
    }

    pub fn save(&self, dir: &Path) {
        let path = dir.join("settings.json");
        let tmp = dir.join("settings.json.tmp");
        let result = serde_json::to_vec_pretty(self)
            .map_err(std::io::Error::other)
            .and_then(|json| std::fs::write(&tmp, json))
            .and_then(|()| std::fs::rename(&tmp, &path));
        if let Err(e) = result {
            log::warn!("settings not saved: {e}");
        }
    }

    fn sanitized(mut self) -> Self {
        if !CHANNELS.contains(&self.channel) {
            self.channel = Self::default().channel;
        }
        self.ui_scale = self.ui_scale.clamp(0.75, 1.5);
        if !self.auto_hide {
            self.bar_mode = BarMode::Always;
            self.auto_hide = true;
        }
        self.alarm_signal_dbm = self.alarm_signal_dbm.clamp(-100, -60);
        self.alarm_loss_percent = self.alarm_loss_percent.min(50);
        self.uplink_power = self.uplink_power.clamp(10, 63);
        self
    }

    /// The radio tuning as one value, so the link thread can see a change with one atomic load.
    pub fn tuning(&self) -> u16 {
        u16::from(self.channel) | (u16::from(self.wide) << 8)
    }
}

pub fn untune(v: u16) -> (u8, bool) {
    (v as u8, v & 0x100 != 0)
}

pub fn frequency_mhz(channel: u8) -> u32 {
    match channel {
        14 => 2484,
        1..=13 => 2407 + 5 * u32::from(channel),
        _ => 5000 + 5 * u32::from(channel),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_fields_and_bad_values_fall_back() {
        let s: Settings = serde_json::from_str(r#"{"channel": 99, "wide": true, "future": 1}"#).unwrap();
        let s = s.sanitized();
        assert_eq!((s.channel, s.wide), (161, true));
    }

    #[test]
    fn a_bar_that_stays_in_0_1_0_settings_stays() {
        let s: Settings = serde_json::from_str(r#"{"auto_hide": false}"#).unwrap();
        let s = s.sanitized();
        assert_eq!(s.bar_mode, BarMode::Always);
        assert!(!serde_json::to_string(&s).unwrap().contains("auto_hide"));
    }

    #[test]
    fn tuning_round_trip() {
        let s = Settings {
            channel: 149,
            wide: true,
            ..Default::default()
        };
        assert_eq!(untune(s.tuning()), (149, true));
        assert_eq!(frequency_mhz(161), 5805);
        assert_eq!(frequency_mhz(6), 2437);
    }
}
