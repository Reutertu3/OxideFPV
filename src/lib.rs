//! OxideFPV: an Android ground station for OpenIPC cameras.
//!
//! The link (USB adapter driver, WFB-ng, RTP) and the interface (egui) are plain Rust and build on each system,
//! so the tests run on the development computer. `android` holds the platform part: JNI, MediaCodec, EGL.

pub mod alarm;
pub mod app;
pub mod h26x;
pub mod link;
pub mod mavlink;
pub mod rtl8812au;
pub mod rtp;
pub mod settings;
pub mod survey;
pub mod ui;
pub mod uplink;
pub mod wfb;

#[cfg(target_os = "android")]
mod android;
