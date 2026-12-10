//! The state that the link, video and interface threads share.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::Instant;

use crate::mavlink::Telemetry;
use crate::rtp::Codec;
use crate::settings::Settings;
use crate::wfb;

/// Takes the access units of the video. The Android build gives them to MediaCodec.
pub trait VideoSink: Send + Sync {
    /// `damaged`: packets were lost before or in this unit (`Depacketizer::damaged`).
    fn push(&self, codec: Codec, unit: Vec<u8>, received: Instant, damaged: bool);
}

/// The state of the USB adapter.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Adapter {
    #[default]
    None,
    /// An adapter is connected that this driver does not operate.
    Unsupported(String),
    /// Waiting for the user to permit access to the adapter.
    Permission,
    Starting(String),
    Running(String),
    Failed(String),
}

#[derive(Clone, Debug, Default)]
pub struct VideoStats {
    pub codec: Option<Codec>,
    /// The component name of the decoder, for example `c2.qti.hevc.decoder.low_latency`.
    pub decoder: Option<String>,
    pub hardware: bool,
    pub width: u32,
    pub height: u32,
    pub fps: f32,
    /// From the last RTP packet of a picture to the picture out of the decoder, mean of the last second.
    pub latency_ms: f32,
    pub last_frame: Option<Instant>,
    /// Access units dropped before the decoder (the decoder was slower than the stream).
    pub dropped: u64,
    /// Access units with lost packets before or in them.
    pub damaged: u64,
    /// Freeze mode: the picture stays until the next key frame.
    pub frozen: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Status {
    pub adapter: Adapter,
    /// What the link waits for, when it does not receive video.
    pub link_message: Option<String>,
    pub wfb: wfb::Stats,
    /// Mean signal and SNR of each antenna path in the last second.
    pub antennas: Option<crate::rtl8812au::Rx>,
    /// The RTP payload rate of the last second, Mbit/s.
    pub mbps: f32,
    /// Loss of the last second: lost fragments ÷ (lost + received packets).
    pub loss: f32,
    /// FEC recovered fragments in the last second.
    pub recovered: u64,
    pub udp_from: Option<String>,
    pub udp_last: Option<Instant>,
    pub video: VideoStats,
    pub telemetry: Telemetry,
    /// Telemetry that is not MAVLink (msposd sends MSP).
    pub telemetry_not_mavlink: bool,
    pub recording: Option<Instant>,
    pub last_recording: Option<String>,
    pub key_error: Option<String>,
    /// The thermal status of the phone (`PowerManager.THERMAL_STATUS_*`): 3 severe, 4 critical and above.
    pub thermal: i32,
    /// Adaptive-link messages sent to the camera, the last link score, and the last transmit error.
    pub uplink_sent: u64,
    pub uplink_score: Option<i32>,
    pub uplink_error: Option<String>,
    /// Key frame requests sent to the camera.
    pub keyframe_requests: u64,
    /// The last channel survey, or the one that runs.
    pub survey: Option<crate::survey::Survey>,
}

/// What the interface asks the platform to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    PickKey,
    /// Ask the user for a folder for the recordings.
    PickRecordFolder,
    UseDefaultKey,
    ToggleRecording,
    /// Ask again for the USB permission of a connected adapter.
    RequestUsb,
    SettingsChanged,
    /// The area for the video surface, in pixels (left, top, right, bottom), and the `Scale` as a number.
    VideoArea([i32; 4], u8),
    /// Sound and/or vibrate for a link alarm.
    Alarm {
        sound: bool,
        vibrate: bool,
    },
}

/// Wakes the interface thread to draw the new state.
pub type Wake = Box<dyn Fn() + Send + Sync>;

pub struct Shared {
    pub files_dir: PathBuf,
    pub movies_dir: PathBuf,
    settings: Mutex<Settings>,
    status: Mutex<Status>,
    /// The channel and the width that the link thread must use (`Settings::tuning`).
    pub tuning: AtomicU16,
    /// Goes up when the key changes: the link makes new aggregators.
    pub key_generation: AtomicU64,
    /// The decoder or the link needs a key frame: the uplink asks the camera for one.
    pub keyframe_request: AtomicBool,
    /// The interface asks the link thread for a channel survey.
    pub survey_request: AtomicBool,
    wake: Mutex<Option<Wake>>,
}

impl Shared {
    pub fn new(files_dir: PathBuf, movies_dir: PathBuf) -> Self {
        let settings = Settings::load(&files_dir);
        Self {
            tuning: AtomicU16::new(settings.tuning()),
            files_dir,
            movies_dir,
            settings: Mutex::new(settings),
            status: Mutex::new(Status::default()),
            key_generation: AtomicU64::new(0),
            survey_request: AtomicBool::new(false),
            keyframe_request: AtomicBool::new(false),
            wake: Mutex::new(None),
        }
    }

    pub fn settings(&self) -> Settings {
        lock(&self.settings).clone()
    }

    pub fn set_settings(&self, s: Settings) {
        self.tuning.store(s.tuning(), Ordering::Relaxed);
        s.save(&self.files_dir);
        *lock(&self.settings) = s;
    }

    pub fn status(&self) -> MutexGuard<'_, Status> {
        lock(&self.status)
    }

    /// Changes the status and repaints the interface.
    pub fn update(&self, f: impl FnOnce(&mut Status)) {
        f(&mut lock(&self.status));
        self.wake();
    }

    pub fn set_wake(&self, wake: Option<Wake>) {
        *lock(&self.wake) = wake;
    }

    pub fn wake(&self) {
        if let Some(wake) = lock(&self.wake).as_ref() {
            wake();
        }
    }

    /// Asks the camera for a key frame through the uplink (when it is on).
    pub fn request_keyframe(&self) {
        self.keyframe_request.store(true, Ordering::Relaxed);
    }

    pub fn key_path(&self) -> PathBuf {
        self.files_dir.join("gs.key")
    }

    /// The `gs.key` to use: the one of the user, or the OpenIPC default key.
    pub fn key(&self) -> Vec<u8> {
        if self.settings().custom_key
            && let Ok(key) = std::fs::read(self.key_path())
            && key.len() == 64
        {
            return key;
        }
        wfb::OPENIPC_KEY.to_vec()
    }

    /// Stores a key that the user selected. Returns an error text for a file that is not a `gs.key`.
    pub fn store_key(&self, key: &[u8]) -> Result<(), String> {
        if key.len() != 64 {
            return Err(format!(
                "The file has {} bytes. A gs.key of wfb-ng has 64 bytes.",
                key.len()
            ));
        }
        std::fs::write(self.key_path(), key).map_err(|e| e.to_string())?;
        let mut s = self.settings();
        s.custom_key = true;
        self.set_settings(s);
        self.key_generation.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    pub fn use_default_key(&self) {
        let mut s = self.settings();
        s.custom_key = false;
        self.set_settings(s);
        self.key_generation.fetch_add(1, Ordering::Relaxed);
    }
}

/// A poisoned lock only means that another thread panicked; the data is plain values.
pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}
