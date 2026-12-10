//! Hardware video decode with MediaCodec straight to the video surface.
//!
//! - The decoder renders into the `SurfaceView` below the interface: the picture goes to the display compositor
//!   without a copy and without a GL pass of the app.
//! - One thread feeds access units, another one takes the decoded pictures and releases each one at once
//!   (`render = true`), so a picture never waits for the next input.
//! - The decoder starts at a key frame, with its parameter sets as `csd-0`/`csd-1`. A change of the codec or of
//!   the parameter sets (resolution, profile) makes a new decoder.
//! - Each input has the receive time as its presentation time: the output thread measures the decode latency.

use std::ffi::CString;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::dvr::Recorder;
use super::ffi::*;
use crate::app::{Shared, VideoSink, lock};
use crate::h26x::{ParameterSets, is_keyframe, parameter_sets};
use crate::rtp::Codec;
use crate::settings::DecoderChoice;

/// Access units between the link and the decoder. More would only add latency.
const QUEUE: usize = 8;
/// A decoder that takes input but gives no picture for this time is made again.
const STALL: Duration = Duration::from_secs(3);

struct Unit {
    codec: Codec,
    data: Vec<u8>,
    received: Instant,
    damaged: bool,
}

/// The receive time base of the presentation times.
fn epoch() -> Instant {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    *EPOCH.get_or_init(Instant::now)
}

fn micros(t: Instant) -> u64 {
    t.saturating_duration_since(epoch()).as_micros() as u64
}

pub struct Decoder {
    tx: SyncSender<Unit>,
    window: Mutex<Option<Arc<Window>>>,
    /// Goes up at each surface change: the decoder thread makes a new codec.
    window_generation: AtomicU64,
    /// The generation that the decoder thread uses.
    window_seen: AtomicU64,
    /// A unit was dropped: the decoder waits for the next key frame.
    resync: AtomicBool,
    /// 1: start a recording, 2: stop it.
    record: AtomicU8,
    shared: Arc<Shared>,
}

impl Decoder {
    pub fn start(shared: Arc<Shared>, on_size: fn(u32, u32), on_saved: fn(String)) -> Arc<Self> {
        epoch();
        let (tx, rx) = sync_channel(QUEUE);
        let decoder = Arc::new(Self {
            tx,
            window: Mutex::new(None),
            window_generation: AtomicU64::new(0),
            window_seen: AtomicU64::new(0),
            resync: AtomicBool::new(false),
            record: AtomicU8::new(0),
            shared,
        });
        let d = decoder.clone();
        let _ = std::thread::Builder::new().name("video-decode".into()).spawn(move || {
            // SAFETY: setpriority on the calling thread has no memory effects.
            unsafe { libc::setpriority(libc::PRIO_PROCESS, 0, -10) };
            d.run(rx, on_size, on_saved);
        });
        decoder
    }

    /// Sets the video surface. With `None`, waits until the decoder no longer renders to the surface before: Java
    /// destroys it after this returns.
    pub fn set_window(&self, window: Option<Window>) {
        let gone = window.is_none();
        *lock(&self.window) = window.map(Arc::new);
        let g = self.window_generation.fetch_add(1, Ordering::AcqRel) + 1;
        if gone {
            let deadline = Instant::now() + Duration::from_millis(500);
            while self.window_seen.load(Ordering::Acquire) < g && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(2));
            }
        }
    }

    pub fn toggle_recording(&self) {
        let recording = self.shared.status().recording.is_some();
        self.record.store(if recording { 2 } else { 1 }, Ordering::Relaxed);
    }

    fn run(&self, rx: Receiver<Unit>, on_size: fn(u32, u32), on_saved: fn(String)) {
        let mut instance: Option<Instance> = None;
        let mut generation = u64::MAX;
        let mut recorder = Recorder::default();
        let mut waiting_logged = false;
        loop {
            let unit = match rx.recv_timeout(Duration::from_millis(20)) {
                Ok(u) => Some(u),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return,
            };
            match self.record.swap(0, Ordering::Relaxed) {
                1 => {
                    recorder.request(&self.shared.movies_dir);
                    self.shared.update(|s| s.recording = Some(Instant::now()));
                }
                2 => {
                    if let Some(path) = recorder.stop() {
                        on_saved(path.clone());
                        self.shared.update(|s| s.last_recording = Some(path));
                    }
                    self.shared.update(|s| s.recording = None);
                }
                _ => {}
            }
            let g = self.window_generation.load(Ordering::Acquire);
            if g != generation {
                generation = g;
                instance = None;
                self.window_seen.store(g, Ordering::Release);
            }
            if instance.as_ref().is_some_and(Instance::stalled) {
                log::warn!("decoder stalled, starting a new one");
                instance = None;
            }
            // A new decoder choice applies at the next key frame.
            if instance
                .as_ref()
                .is_some_and(|i| i.choice != self.shared.settings().decoder)
            {
                log::info!("decoder choice changed");
                instance = None;
                self.shared.request_keyframe();
            }
            let Some(unit) = unit else { continue };

            let (w, h) = {
                let s = self.shared.status();
                (s.video.width, s.video.height)
            };
            if let Err(e) = recorder.push(unit.codec, &unit.data, unit.received, w, h) {
                log::error!("recording: {e}");
                recorder.stop();
                self.shared.update(|s| s.recording = None);
            }

            let key = is_keyframe(unit.codec, &unit.data);
            if unit.damaged {
                self.shared.request_keyframe();
                let freeze = self.shared.settings().freeze_on_loss;
                self.shared.update(|s| {
                    s.video.damaged += 1;
                    s.video.frozen |= freeze;
                });
                if freeze {
                    // Also a damaged key frame: its first packets can be the lost ones.
                    self.resync.store(true, Ordering::Relaxed);
                    continue;
                }
            }
            if self.resync.load(Ordering::Relaxed) {
                if !key {
                    self.shared.request_keyframe();
                    continue;
                }
                self.resync.store(false, Ordering::Relaxed);
                self.shared.update(|s| s.video.frozen = false);
            }
            let params = if key {
                parameter_sets(unit.codec, &unit.data)
            } else {
                None
            };
            let fits = instance
                .as_ref()
                .is_some_and(|i| i.codec == unit.codec && params.as_ref().is_none_or(|p| *p == i.params));
            if !fits {
                instance = None;
                let Some(params) = params else {
                    if !waiting_logged {
                        log::info!("waiting for a key frame with parameter sets");
                        waiting_logged = true;
                    }
                    self.shared.request_keyframe();
                    continue;
                };
                let Some(window) = lock(&self.window).clone() else {
                    continue;
                };
                waiting_logged = false;
                let choice = self.shared.settings().decoder;
                match Instance::new(unit.codec, choice, params, window, self.shared.clone(), on_size) {
                    Ok(i) => instance = Some(i),
                    Err(e) => {
                        log::error!("decoder: {e}");
                        continue;
                    }
                }
            }
            if let Some(i) = &instance
                && !i.queue(&unit)
            {
                self.shared.update(|s| s.video.dropped += 1);
            }
        }
    }
}

impl VideoSink for Decoder {
    fn push(&self, codec: Codec, unit: Vec<u8>, received: Instant, damaged: bool) {
        match self.tx.try_send(Unit {
            codec,
            data: unit,
            received,
            damaged,
        }) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => {
                // The picture is lost: decoding again starts at the next key frame, without artefacts before it.
                self.resync.store(true, Ordering::Relaxed);
                self.shared.update(|s| s.video.dropped += 1);
            }
            Err(TrySendError::Disconnected(_)) => {}
        }
    }
}

struct Codec_(*mut AMediaCodec);
// SAFETY: AMediaCodec may be used from two threads: one for the input and one for the output buffers.
unsafe impl Send for Codec_ {}
unsafe impl Sync for Codec_ {}

/// One configured, started MediaCodec and its output thread. Drop stops both.
struct Instance {
    codec: Codec,
    choice: DecoderChoice,
    params: ParameterSets,
    handle: Arc<Codec_>,
    stop: Arc<AtomicBool>,
    output: Option<JoinHandle<()>>,
    last_output: Arc<AtomicU64>,
    first_input: Instant,
    last_input: std::cell::Cell<Instant>,
    _window: Arc<Window>,
}

fn c(s: &str) -> CString {
    CString::new(s).unwrap_or_default()
}

/// Makes, configures and starts a decoder: the one with `name`, or the one that Android selects for the type.
///
/// # Safety
/// `window` must be a valid native window.
unsafe fn open(name: Option<&str>, mime: &str, params: &ParameterSets, window: &Window) -> Option<*mut AMediaCodec> {
    // SAFETY: NDK calls with checked pointers; the codec is deleted on each error path.
    unsafe {
        let raw = match name {
            Some(n) => AMediaCodec_createCodecByName(c(n).as_ptr()),
            None => AMediaCodec_createDecoderByType(c(mime).as_ptr()),
        };
        if raw.is_null() {
            return None;
        }
        let qualcomm = name.is_some_and(|n| n.contains(".qti.") || n.contains(".qcom."));
        // The low-latency keys first; without them when the decoder does not accept them.
        for low_latency in [true, false] {
            let format = AMediaFormat_new();
            AMediaFormat_setString(format, c("mime").as_ptr(), c(mime).as_ptr());
            AMediaFormat_setInt32(format, c("width").as_ptr(), 1920);
            AMediaFormat_setInt32(format, c("height").as_ptr(), 1080);
            AMediaFormat_setInt32(format, c("max-input-size").as_ptr(), 2 << 20);
            AMediaFormat_setBuffer(
                format,
                c("csd-0").as_ptr(),
                params.csd0.as_ptr().cast(),
                params.csd0.len(),
            );
            if let Some(csd1) = &params.csd1 {
                AMediaFormat_setBuffer(format, c("csd-1").as_ptr(), csd1.as_ptr().cast(), csd1.len());
            }
            if low_latency {
                AMediaFormat_setInt32(format, c("low-latency").as_ptr(), 1);
                AMediaFormat_setInt32(format, c("priority").as_ptr(), 0);
                // Vendor keys of Qualcomm and Samsung decoders, also before Android 11.
                AMediaFormat_setInt32(format, c("vendor.qti-ext-dec-low-latency.enable").as_ptr(), 1);
                AMediaFormat_setInt32(format, c("vendor.rtc-ext-dec-low-latency.enable").as_ptr(), 1);
                if qualcomm {
                    // Pictures out in decode order: OpenIPC streams have no B-frames, so the decoder need not
                    // hold pictures back to reorder them.
                    AMediaFormat_setInt32(format, c("vendor.qti-ext-dec-picture-order.enable").as_ptr(), 1);
                }
            }
            let status = AMediaCodec_configure(raw, format, window.0, std::ptr::null_mut(), 0);
            AMediaFormat_delete(format);
            if status == 0 {
                if AMediaCodec_start(raw) == 0 {
                    return Some(raw);
                }
                break;
            }
            log::warn!(
                "configure {} (low latency {low_latency}): {status}",
                name.unwrap_or(mime)
            );
        }
        AMediaCodec_delete(raw);
        None
    }
}

/// The component name (`AMediaCodec_getName`, API 28): looked up at run time, so the app still loads on API 26.
fn codec_name(raw: *mut AMediaCodec) -> Option<String> {
    type GetName = unsafe extern "C" fn(*mut AMediaCodec, *mut *mut std::ffi::c_char) -> media_status_t;
    type ReleaseName = unsafe extern "C" fn(*mut AMediaCodec, *mut std::ffi::c_char);
    // SAFETY: dlsym of libmediandk functions with their NDK signatures; the name is released after the copy.
    unsafe {
        let lib = libc::dlopen(c"libmediandk.so".as_ptr(), libc::RTLD_NOW | libc::RTLD_NOLOAD);
        if lib.is_null() {
            return None;
        }
        let get = libc::dlsym(lib, c"AMediaCodec_getName".as_ptr());
        let release = libc::dlsym(lib, c"AMediaCodec_releaseName".as_ptr());
        if get.is_null() || release.is_null() {
            return None;
        }
        let get = std::mem::transmute::<*mut std::ffi::c_void, GetName>(get);
        let release = std::mem::transmute::<*mut std::ffi::c_void, ReleaseName>(release);
        let mut out = std::ptr::null_mut();
        if get(raw, &mut out) != 0 || out.is_null() {
            return None;
        }
        let name = std::ffi::CStr::from_ptr(out).to_string_lossy().into_owned();
        release(raw, out);
        Some(name)
    }
}

/// The software decoders of Android (Codec2 and OMX); all others are hardware decoders.
fn is_hardware(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    !(n.starts_with("c2.android.") || n.starts_with("omx.google.") || n.contains(".sw.") || n.starts_with("video/"))
}

impl Instance {
    fn new(
        codec: Codec,
        choice: DecoderChoice,
        params: ParameterSets,
        window: Arc<Window>,
        shared: Arc<Shared>,
        on_size: fn(u32, u32),
    ) -> Result<Self, String> {
        let mime = match codec {
            Codec::H264 => "video/avc",
            Codec::H265 => "video/hevc",
        };
        // Snapdragon: the hardware decoders of Qualcomm by name, the low-latency variant first (newer SoCs have
        // it), then Codec2 and OMX. Other systems and a failed configure fall back to the decoder that Android
        // selects for the type, which is the hardware decoder when the device has one.
        let names: &[&str] = match (choice, codec) {
            // The software decoders of Android, Codec2 and OMX.
            (DecoderChoice::Software, Codec::H264) => &["c2.android.avc.decoder", "OMX.google.h264.decoder"],
            (DecoderChoice::Software, Codec::H265) => &["c2.android.hevc.decoder", "OMX.google.hevc.decoder"],
            (DecoderChoice::Automatic, Codec::H264) => &[
                "c2.qti.avc.decoder.low_latency",
                "c2.qti.avc.decoder",
                "OMX.qcom.video.decoder.avc",
            ],
            (DecoderChoice::Automatic, Codec::H265) => &[
                "c2.qti.hevc.decoder.low_latency",
                "c2.qti.hevc.decoder",
                "OMX.qcom.video.decoder.hevc",
            ],
        };
        let (raw, name) = names
            .iter()
            .map(|&n| Some(n))
            .chain([None])
            .find_map(|name| {
                // SAFETY: each pointer is checked; a codec that is not started is deleted in `open`.
                let raw = unsafe { open(name, mime, &params, &window) }?;
                Some((
                    raw,
                    codec_name(raw)
                        .or(name.map(str::to_owned))
                        .unwrap_or_else(|| mime.into()),
                ))
            })
            .ok_or_else(|| format!("{mime}: no decoder takes the stream"))?;
        let handle = Arc::new(Codec_(raw));
        let hardware = is_hardware(&name);
        log::info!(
            "decoder {name} started ({})",
            if hardware { "hardware" } else { "software" }
        );
        shared.update(|s| {
            s.video.decoder = Some(name.clone());
            s.video.hardware = hardware;
        });
        shared.update(|s| s.video.codec = Some(codec));

        let stop = Arc::new(AtomicBool::new(false));
        let last_output = Arc::new(AtomicU64::new(micros(Instant::now())));
        let output = {
            let (handle, stop, last_output) = (handle.clone(), stop.clone(), last_output.clone());
            std::thread::Builder::new()
                .name("video-output".into())
                .spawn(move || output_loop(&handle, &stop, &last_output, &shared, on_size))
                .ok()
        };
        Ok(Self {
            codec,
            choice,
            params,
            handle,
            stop,
            output,
            last_output,
            first_input: Instant::now(),
            last_input: std::cell::Cell::new(Instant::now()),
            _window: window,
        })
    }

    /// Gives one access unit to the decoder. False when it had no free input buffer in time.
    fn queue(&self, unit: &Unit) -> bool {
        self.last_input.set(Instant::now());
        let raw = self.handle.0;
        // SAFETY: the codec is started; the buffer index comes from dequeueInputBuffer and the copy stays inside the
        // size that getInputBuffer gives.
        unsafe {
            let idx = AMediaCodec_dequeueInputBuffer(raw, 30_000);
            if idx < 0 {
                return false;
            }
            let mut size = 0usize;
            let buf = AMediaCodec_getInputBuffer(raw, idx as usize, &mut size);
            let n = unit.data.len().min(size);
            if buf.is_null() || n < unit.data.len() {
                AMediaCodec_queueInputBuffer(raw, idx as usize, 0, 0, micros(unit.received), 0);
                return false;
            }
            std::ptr::copy_nonoverlapping(unit.data.as_ptr(), buf, n);
            AMediaCodec_queueInputBuffer(raw, idx as usize, 0, n, micros(unit.received), 0) == 0
        }
    }

    fn stalled(&self) -> bool {
        let last = self.last_output.load(Ordering::Relaxed);
        let since_out = Duration::from_micros(micros(Instant::now()).saturating_sub(last));
        // Only while input arrives: at the end of a stream there is no output either.
        self.first_input.elapsed() > STALL
            && since_out > STALL
            && self.last_input.get().elapsed() < Duration::from_secs(1)
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.output.take() {
            let _ = t.join();
        }
        // SAFETY: the output thread has ended; this is the last user of the codec.
        unsafe {
            AMediaCodec_stop(self.handle.0);
            AMediaCodec_delete(self.handle.0);
        }
        log::info!("decoder stopped");
    }
}

fn output_loop(handle: &Codec_, stop: &AtomicBool, last_output: &AtomicU64, shared: &Shared, on_size: fn(u32, u32)) {
    // SAFETY: setpriority on the calling thread has no memory effects.
    unsafe { libc::setpriority(libc::PRIO_PROCESS, 0, -10) };
    let raw = handle.0;
    let (mut frames, mut latency_sum, mut report) = (0u32, 0u64, Instant::now());
    while !stop.load(Ordering::Relaxed) {
        let mut info = AMediaCodecBufferInfo::default();
        // SAFETY: the codec is started until `stop` is set and this thread is joined.
        let idx = unsafe { AMediaCodec_dequeueOutputBuffer(raw, &mut info, 20_000) };
        if idx >= 0 {
            // SAFETY: idx is an output buffer that this thread holds.
            unsafe { AMediaCodec_releaseOutputBuffer(raw, idx as usize, info.size > 0) };
            let now = micros(Instant::now());
            last_output.store(now, Ordering::Relaxed);
            frames += 1;
            latency_sum += now.saturating_sub(info.presentation_time_us as u64);
            if frames == 1 {
                // The first picture of a second shows the video as playing at once.
                shared.update(|s| s.video.last_frame = Some(Instant::now()));
            }
        } else if idx == INFO_OUTPUT_FORMAT_CHANGED {
            // SAFETY: the returned format belongs to the caller, which deletes it.
            let (w, h) = unsafe {
                let format = AMediaCodec_getOutputFormat(raw);
                let get = |key: &str| {
                    let mut v = 0;
                    AMediaFormat_getInt32(format, c(key).as_ptr(), &mut v).then_some(v)
                };
                let (mut w, mut h) = (get("width").unwrap_or(0), get("height").unwrap_or(0));
                // The decoded buffer can be larger than the picture (1088 for 1080 lines).
                if let (Some(l), Some(r), Some(t), Some(b)) =
                    (get("crop-left"), get("crop-right"), get("crop-top"), get("crop-bottom"))
                {
                    w = r - l + 1;
                    h = b - t + 1;
                }
                AMediaFormat_delete(format);
                (w.max(0) as u32, h.max(0) as u32)
            };
            log::info!("video {w}×{h}");
            shared.update(|s| {
                s.video.width = w;
                s.video.height = h;
            });
            on_size(w, h);
        }
        if report.elapsed() >= Duration::from_secs(1) {
            let elapsed = report.elapsed().as_secs_f32();
            report = Instant::now();
            let fps = frames as f32 / elapsed;
            let latency = if frames > 0 {
                latency_sum as f32 / frames as f32 / 1000.0
            } else {
                0.0
            };
            let last = (frames > 0).then(Instant::now);
            shared.update(|s| {
                s.video.fps = fps;
                s.video.latency_ms = latency;
                if last.is_some() {
                    s.video.last_frame = last;
                }
            });
            (frames, latency_sum) = (0, 0);
        }
    }
}
