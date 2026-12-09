//! Recording of the received stream to MP4 with AMediaMuxer, without a new encode.
//!
//! The recording starts at the next key frame (with its parameter sets as the codec configuration of the track)
//! and when the picture size is known. The file goes to the app's Movies directory; Java then copies it to
//! the shared Movies/OxideFPV collection.

use std::ffi::CString;
use std::fs::File;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::time::Instant;

use super::ffi::*;
use crate::h26x::{is_keyframe, parameter_sets};
use crate::rtp::Codec;

#[derive(Default)]
pub struct Recorder {
    pending: Option<PathBuf>,
    active: Option<Active>,
}

struct Active {
    muxer: *mut AMediaMuxer,
    track: usize,
    codec: Codec,
    start: Instant,
    path: PathBuf,
    _file: File,
}

impl Recorder {
    pub fn request(&mut self, dir: &Path) {
        if self.active.is_none() {
            let _ = std::fs::create_dir_all(dir);
            self.pending = Some(dir.join(format!("OxideFPV_{}.mp4", timestamp())));
        }
    }

    /// Stops the recording. Returns the path of the finished file.
    pub fn stop(&mut self) -> Option<String> {
        self.pending = None;
        let a = self.active.take()?;
        // SAFETY: the muxer was started in `begin` and is used by this thread only.
        unsafe {
            AMediaMuxer_stop(a.muxer);
            AMediaMuxer_delete(a.muxer);
        }
        log::info!("recording saved: {}", a.path.display());
        Some(a.path.to_string_lossy().into_owned())
    }

    pub fn push(
        &mut self,
        codec: Codec,
        unit: &[u8],
        received: Instant,
        width: u32,
        height: u32,
    ) -> Result<(), String> {
        if let Some(a) = &self.active
            && a.codec != codec
        {
            // A new codec needs a new track: end this file.
            self.stop();
        }
        if self.active.is_none() {
            let Some(path) = self.pending.clone() else {
                return Ok(());
            };
            if width == 0 || !is_keyframe(codec, unit) {
                return Ok(());
            }
            let Some(params) = parameter_sets(codec, unit) else {
                return Ok(());
            };
            self.active = Some(begin(&path, codec, &params, width, height, received)?);
            self.pending = None;
        }
        let Some(a) = &self.active else { return Ok(()) };
        let info = AMediaCodecBufferInfo {
            offset: 0,
            size: unit.len() as i32,
            presentation_time_us: received.saturating_duration_since(a.start).as_micros() as i64,
            flags: if is_keyframe(codec, unit) {
                BUFFER_FLAG_KEY_FRAME
            } else {
                0
            },
        };
        // SAFETY: the muxer is started; data and info are valid for the call.
        let status = unsafe { AMediaMuxer_writeSampleData(a.muxer, a.track, unit.as_ptr(), &info) };
        if status != 0 {
            return Err(format!("write {status}"));
        }
        Ok(())
    }
}

fn begin(
    path: &Path,
    codec: Codec,
    params: &crate::h26x::ParameterSets,
    width: u32,
    height: u32,
    start: Instant,
) -> Result<Active, String> {
    let file = File::create(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let c = |s: &str| CString::new(s).unwrap_or_default();
    // SAFETY: the format and the muxer are checked for null; the file stays open while the muxer lives.
    unsafe {
        let muxer = AMediaMuxer_new(file.as_raw_fd(), MUXER_OUTPUT_MPEG_4);
        if muxer.is_null() {
            return Err("no muxer".into());
        }
        let format = AMediaFormat_new();
        let mime = if codec == Codec::H264 {
            "video/avc"
        } else {
            "video/hevc"
        };
        AMediaFormat_setString(format, c("mime").as_ptr(), c(mime).as_ptr());
        AMediaFormat_setInt32(format, c("width").as_ptr(), width as i32);
        AMediaFormat_setInt32(format, c("height").as_ptr(), height as i32);
        AMediaFormat_setBuffer(
            format,
            c("csd-0").as_ptr(),
            params.csd0.as_ptr().cast(),
            params.csd0.len(),
        );
        if let Some(csd1) = &params.csd1 {
            AMediaFormat_setBuffer(format, c("csd-1").as_ptr(), csd1.as_ptr().cast(), csd1.len());
        }
        let track = AMediaMuxer_addTrack(muxer, format);
        AMediaFormat_delete(format);
        if track < 0 || AMediaMuxer_start(muxer) != 0 {
            AMediaMuxer_delete(muxer);
            return Err("the muxer does not take the stream".into());
        }
        log::info!("recording to {}", path.display());
        Ok(Active {
            muxer,
            track: track as usize,
            codec,
            start,
            path: path.to_owned(),
            _file: file,
        })
    }
}

/// Local time as `YYYYMMDD_HHMMSS`.
fn timestamp() -> String {
    // SAFETY: localtime_r writes into the given struct only.
    unsafe {
        let t = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        format!(
            "{:04}{:02}{:02}_{:02}{:02}{:02}",
            tm.tm_year + 1900,
            tm.tm_mon + 1,
            tm.tm_mday,
            tm.tm_hour,
            tm.tm_min,
            tm.tm_sec
        )
    }
}
