//! The receive threads: the USB adapter (WFB-ng) and the UDP ports (a camera on the Wi-Fi network of the phone).
//!
//! Each thread owns its RTP depacketizer and gives the access units to the [`VideoSink`]. The telemetry goes to the
//! MAVLink parser of the OSD.

use std::net::UdpSocket;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::app::{Adapter, Shared, VideoSink};
use crate::mavlink;
use crate::rtl8812au::{RATE_MCS0, Receiver, Rx};
use crate::rtp::Depacketizer;
use crate::settings::{CHANNELS, untune};
use crate::survey::{ChannelResult, DWELL_MS, Survey};
use crate::uplink::{
    ALINK_PORT, CAMERA_IP, GROUND_IP, INTERVAL_MS, KeyframeRequest, Quality, alink_message, score, tunnel_udp,
};
use crate::wfb::{Aggregator, OPENIPC_CHANNEL, OPENIPC_TELEMETRY, OPENIPC_TUNNEL_UP, Stats, Transmitter};

const POLL: Duration = Duration::from_millis(100);

/// A running receive thread. Drop stops it and waits for it.
pub struct Worker {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Worker {
    fn spawn(name: &str, f: impl FnOnce(&AtomicBool) + Send + 'static) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let thread = std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                raise_priority();
                f(&flag);
            })
            .map_err(|e| log::error!("thread {e}"))
            .ok();
        Self { stop, thread }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// The receive threads run above the normal priority: a late packet is a late picture.
fn raise_priority() {
    #[cfg(any(target_os = "android", target_os = "linux"))]
    // SAFETY: setpriority on the calling thread (who 0) has no memory effects.
    unsafe {
        // -10 is THREAD_PRIORITY_URGENT_DISPLAY of Android, which apps may use.
        libc::setpriority(libc::PRIO_PROCESS, 0, -10);
    }
}

/// Starts the receiver on an adapter. `device` comes from the file descriptor that Android gives.
pub fn start_adapter(shared: Arc<Shared>, device: nusb::Device, name: String, sink: Arc<dyn VideoSink>) -> Worker {
    Worker::spawn("wfb-rx", move |stop| {
        while !stop.load(Ordering::Relaxed) {
            shared.update(|s| s.adapter = Adapter::Starting(name.clone()));
            let result = run_adapter(&shared, &device, &name, sink.as_ref(), stop);
            if stop.load(Ordering::Relaxed) {
                break;
            }
            if let Err(e) = result {
                log::error!("adapter: {e}");
                shared.update(|s| {
                    s.adapter = Adapter::Failed(e);
                    s.link_message = None;
                });
            }
            // A short USB problem: open again. A disconnect stops this worker from Java.
            for _ in 0..20 {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    })
}

fn run_adapter(
    shared: &Shared,
    device: &nusb::Device,
    name: &str,
    sink: &dyn VideoSink,
    stop: &AtomicBool,
) -> Result<(), String> {
    let mut tuning = shared.tuning.load(Ordering::Relaxed);
    let (channel, wide) = untune(tuning);
    let mut adapter = Receiver::open(device, channel, wide)?;
    shared.update(|s| {
        s.adapter = Adapter::Running(name.into());
        s.wfb = Stats::default();
    });

    let mut key_generation = u64::MAX;
    let mut video = None;
    let mut telemetry = None;
    let mut depacketizer = Depacketizer::default();
    let mut mavlink = mavlink::Parser::default();
    let mut telemetry_other = false;

    let mut window = Window::default();
    let mut uplink = Uplink::default();
    let mut last_stats = Stats::default();
    let mut report = Instant::now();
    let mut told_session = false;

    while !stop.load(Ordering::Relaxed) {
        let generation = shared.key_generation.load(Ordering::Relaxed);
        if generation != key_generation {
            key_generation = generation;
            let key = shared.key();
            video = Aggregator::new(&key, OPENIPC_CHANNEL);
            telemetry = Aggregator::new(&key, OPENIPC_TELEMETRY);
            last_stats = Stats::default();
        }
        let (Some(video), Some(telemetry)) = (video.as_mut(), telemetry.as_mut()) else {
            return Err("The key is not a gs.key of wfb-ng.".into());
        };
        if shared.survey_request.swap(false, Ordering::Relaxed) {
            survey(shared, &mut adapter, stop)?;
            // Tune back below, also when the tuning did not change.
            tuning = u16::MAX;
        }
        let now_tuning = shared.tuning.load(Ordering::Relaxed);
        if now_tuning != tuning {
            tuning = now_tuning;
            let (channel, wide) = untune(tuning);
            adapter.set_channel(channel, wide)?;
            log::info!("tuned to channel {channel}{}", if wide { " HT40+" } else { "" });
        }

        adapter.poll(POLL, &mut |frame, signal| {
            let channel_id = frame.get(12..16);
            if let Some(rx) = signal
                && frame.get(12..15) == Some(&OPENIPC_CHANNEL.to_be_bytes()[..3])
            {
                window.add(&rx);
                uplink.window.add(&rx);
            }
            if channel_id == Some(&OPENIPC_TELEMETRY.to_be_bytes()) {
                telemetry.push(frame, &mut |packet| {
                    if matches!(packet.first(), Some(0xfd | 0xfe)) {
                        shared_telemetry(shared, &mut mavlink, packet);
                    } else {
                        telemetry_other = true;
                    }
                });
            } else {
                video.push(frame, &mut |rtp| {
                    window.packets += 1;
                    window.bytes += rtp.len() as u64;
                    if let Some((codec, unit)) = depacketizer.push(rtp) {
                        sink.push(codec, unit, Instant::now(), depacketizer.damaged());
                    }
                });
            }
        })?;

        if uplink.last_tick.elapsed() >= Duration::from_millis(INTERVAL_MS) {
            uplink.tick(shared, &mut adapter, video);
        }

        if report.elapsed() >= Duration::from_secs(1) {
            let elapsed = report.elapsed().as_secs_f32();
            report = Instant::now();
            let mut stats = video.stats;
            let antennas = window.mean();
            stats.signal = antennas.map(|a| a.best_dbm());
            stats.telemetry_frames = telemetry.stats.frames;
            let lost = stats.lost - last_stats.lost;
            let recovered = stats.recovered - last_stats.recovered;
            let message = if video.has_session() {
                None
            } else if stats.bad_sessions > 0 {
                Some("The key does not open the session of the camera. Load the gs.key that pairs with the drone.key of the camera.".to_owned())
            } else if stats.frames > 0 {
                Some("OpenIPC frames received. Waiting for the session key.".to_owned())
            } else {
                let (channel, wide) = untune(tuning);
                Some(format!(
                    "No OpenIPC frames on channel {channel}{}. Is the camera on and on this channel?",
                    if wide { " (40 MHz)" } else { "" }
                ))
            };
            if video.has_session() != told_session {
                told_session = video.has_session();
                log::info!("session {}", if told_session { "open" } else { "closed" });
            }
            shared.update(|s| {
                s.wfb = stats;
                s.antennas = antennas;
                s.link_message = message;
                s.mbps = window.bytes as f32 * 8.0 / 1e6 / elapsed;
                s.recovered = recovered;
                s.loss = if lost + window.packets > 0 {
                    lost as f32 / (lost + window.packets) as f32
                } else {
                    0.0
                };
                s.telemetry_not_mavlink = telemetry_other && s.telemetry.packets == 0;
            });
            last_stats = stats;
            window = Window::default();
        }
    }
    Ok(())
}

/// The values of one second.
/// The adaptive-link uplink of the adapter thread (`crate::uplink`).
struct Uplink {
    tx: Option<(u64, Transmitter)>,
    last_tick: Instant,
    last_session: Option<Instant>,
    window: Window,
    last_stats: Stats,
    ip_id: u16,
    sent: u64,
    told_error: bool,
    keyframe: KeyframeRequest,
    last_keyframe: Option<Instant>,
    keyframes: u64,
    had_session: bool,
}

impl Default for Uplink {
    fn default() -> Self {
        Self {
            tx: None,
            last_tick: Instant::now(),
            last_session: None,
            window: Window::default(),
            last_stats: Stats::default(),
            ip_id: 0,
            sent: 0,
            told_error: false,
            keyframe: KeyframeRequest::default(),
            last_keyframe: None,
            keyframes: 0,
            had_session: false,
        }
    }
}

/// Copies of each uplink message (FEC k = 1, n = 3): two of three may get lost.
/// A new key frame request at most this often: each key frame is several times the size of another picture.
const KEYFRAME_INTERVAL: Duration = Duration::from_millis(500);
const UPLINK_COPIES: usize = 3;

impl Uplink {
    /// Each [`INTERVAL_MS`]: one message to the camera, when the uplink is on and the link receives the camera.
    fn tick(&mut self, shared: &Shared, adapter: &mut Receiver, video: &Aggregator) {
        self.last_tick = Instant::now();
        let window = std::mem::take(&mut self.window);
        let stats = video.stats;
        let (recovered, lost) = (
            stats.recovered - self.last_stats.recovered.min(stats.recovered),
            stats.lost - self.last_stats.lost.min(stats.lost),
        );
        self.last_stats = stats;
        let settings = shared.settings();
        if !settings.uplink {
            self.tx = None;
            return;
        }
        let (Some(rx), true) = (window.mean(), video.has_session()) else {
            return;
        };

        let generation = shared.key_generation.load(Ordering::Relaxed);
        if self.tx.as_ref().is_none_or(|(g, _)| *g != generation) {
            self.tx = Transmitter::new(&shared.key(), OPENIPC_TUNNEL_UP, UPLINK_COPIES).map(|t| (generation, t));
            self.last_session = None;
        }
        let Some((_, tx)) = &mut self.tx else { return };

        // A key frame when the video starts, when the decoder waits for one, and after lost packets.
        let start = !self.had_session;
        self.had_session = true;
        let wanted = shared.keyframe_request.swap(false, Ordering::Relaxed) || lost > 0 || start;
        if wanted && self.last_keyframe.is_none_or(|t| t.elapsed() >= KEYFRAME_INTERVAL) {
            self.keyframe.request();
            self.last_keyframe = Some(Instant::now());
            self.keyframes += 1;
        }

        let q = Quality {
            rssi: f32::from(rx.best_dbm()),
            snr: f32::from(rx.snr[0].max(rx.snr[1])),
            recovered,
            lost,
            antennas: 2,
        };
        let time = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let code = self.keyframe.take_code();
        let message = alink_message(time, &q, code.as_deref());
        self.ip_id = self.ip_id.wrapping_add(1);
        let packet = tunnel_udp(GROUND_IP, CAMERA_IP, ALINK_PORT, ALINK_PORT, self.ip_id, &message);

        let mut frames = Vec::new();
        if self.last_session.is_none_or(|t| t.elapsed() >= Duration::from_secs(1)) {
            frames.extend(tx.session_frame());
            self.last_session = Some(Instant::now());
        }
        frames.extend(tx.data_frames(&packet));
        let result = adapter
            .set_tx_power(settings.uplink_power)
            .and_then(|()| frames.iter().try_for_each(|f| adapter.send(f, RATE_MCS0)));
        match result {
            Ok(()) => {
                self.sent += 1;
                self.told_error = false;
                let (sent, link_score, keyframes) = (self.sent, score(q.rssi, q.snr), self.keyframes);
                shared.update(|s| {
                    s.uplink_sent = sent;
                    s.keyframe_requests = keyframes;
                    s.uplink_score = Some(link_score);
                    s.uplink_error = None;
                });
            }
            Err(e) => {
                if !self.told_error {
                    log::warn!("uplink: {e}");
                    self.told_error = true;
                }
                shared.update(|s| s.uplink_error = Some(e));
            }
        }
    }
}

/// Measures each channel (see `crate::survey`). The video stops for the time of the survey.
fn survey(shared: &Shared, adapter: &mut Receiver, stop: &AtomicBool) -> Result<(), String> {
    log::info!("channel survey");
    let dwell = Duration::from_millis(DWELL_MS);
    let mut results = Vec::new();
    shared.update(|s| s.survey = Some(Survey::default()));
    for (i, &channel) in CHANNELS.iter().enumerate() {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        shared.update(|s| {
            if let Some(survey) = &mut s.survey {
                survey.progress = Some((channel, i));
            }
        });
        let (mut frames, mut strongest, mut camera) = (0u32, None::<i8>, false);
        let false_alarms = adapter.survey(channel, dwell, &mut |frame, rx| {
            if frame.get(10..15) == Some(&[0x57, 0x42, 0x75, 0x05, 0xd6][..]) {
                camera = true;
            } else {
                frames += 1;
                if let Some(rx) = rx {
                    strongest = Some(strongest.map_or(rx.best_dbm(), |s| s.max(rx.best_dbm())));
                }
            }
        })?;
        let secs = dwell.as_secs_f32();
        results.push(ChannelResult {
            channel,
            false_alarms_per_s: false_alarms as f32 / secs,
            frames_per_s: frames as f32 / secs,
            strongest_dbm: strongest,
            camera,
        });
    }
    log::info!("channel survey done: {} channels", results.len());
    shared.update(|s| {
        s.survey = Some(Survey {
            progress: None,
            results,
        })
    });
    Ok(())
}

#[derive(Default)]
struct Window {
    packets: u64,
    bytes: u64,
    /// dBm of path A and B, SNR of path A and B.
    sums: [i64; 4],
    count: i64,
}

impl Window {
    fn add(&mut self, rx: &Rx) {
        for (sum, v) in self.sums.iter_mut().zip([rx.dbm[0], rx.dbm[1], rx.snr[0], rx.snr[1]]) {
            *sum += i64::from(v);
        }
        self.count += 1;
    }

    fn mean(&self) -> Option<Rx> {
        let m = |i: usize| (self.sums[i] / self.count) as i8;
        (self.count > 0).then(|| Rx {
            dbm: [m(0), m(1)],
            snr: [m(2), m(3)],
        })
    }
}

fn shared_telemetry(shared: &Shared, parser: &mut mavlink::Parser, data: &[u8]) {
    let mut changed = false;
    let mut status = shared.status();
    parser.push(data, &mut |frame| {
        status.telemetry.apply(frame);
        changed = true;
    });
    drop(status);
    if changed {
        shared.wake();
    }
}

/// Receives RTP on a UDP port: a camera that sends to the phone on a Wi-Fi network, or a wfb-ng ground station
/// that forwards to it.
pub fn start_udp_video(shared: Arc<Shared>, port: u16, sink: Arc<dyn VideoSink>) -> Worker {
    Worker::spawn("udp-video", move |stop| {
        let Some(socket) = bind(port) else { return };
        let mut buf = vec![0; 65536];
        let mut depacketizer = Depacketizer::default();
        let (mut bytes, mut report) = (0u64, Instant::now());
        let mut from = None;
        let mut last_packet = Instant::now();
        while !stop.load(Ordering::Relaxed) {
            match socket.recv_from(&mut buf) {
                Ok((n, addr)) => {
                    // One sender at a time: the RTP of two senders together is no picture. Another sender takes
                    // over when the current one is silent for a second.
                    if from.is_some_and(|f| f != addr) && last_packet.elapsed() < Duration::from_secs(1) {
                        continue;
                    }
                    last_packet = Instant::now();
                    bytes += n as u64;
                    if from != Some(addr) {
                        from = Some(addr);
                        depacketizer = Depacketizer::default();
                        log::info!("UDP video from {addr}");
                    }
                    if let Some((codec, unit)) = depacketizer.push(&buf[..n]) {
                        sink.push(codec, unit, Instant::now(), depacketizer.damaged());
                    }
                }
                Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
                Err(e) => {
                    log::warn!("UDP {port}: {e}");
                    std::thread::sleep(POLL);
                }
            }
            // After a sender was heard, report each second, also 0 Mbit/s when it stops.
            if from.is_some() && report.elapsed() >= Duration::from_secs(1) {
                let mbps = bytes as f32 * 8.0 / 1e6 / report.elapsed().as_secs_f32();
                report = Instant::now();
                bytes = 0;
                let heard = mbps > 0.0;
                shared.update(|s| {
                    s.udp_from = from.map(|a| a.to_string());
                    if heard {
                        s.udp_last = Some(Instant::now());
                    }
                    // The adapter has its own rate; without it the UDP rate is the one shown.
                    if !matches!(s.adapter, Adapter::Running(_)) {
                        s.mbps = mbps;
                    }
                });
            }
        }
    })
}

/// MAVLink on UDP 14550, for the UDP video case.
pub fn start_udp_telemetry(shared: Arc<Shared>, port: u16) -> Worker {
    Worker::spawn("udp-mavlink", move |stop| {
        let Some(socket) = bind(port) else { return };
        let mut buf = vec![0; 4096];
        let mut parser = mavlink::Parser::default();
        while !stop.load(Ordering::Relaxed) {
            if let Ok(n) = socket.recv(&mut buf) {
                shared_telemetry(&shared, &mut parser, &buf[..n]);
            }
        }
    })
}

fn bind(port: u16) -> Option<UdpSocket> {
    let socket = UdpSocket::bind(("0.0.0.0", port))
        .map_err(|e| log::warn!("UDP port {port}: {e}"))
        .ok()?;
    socket.set_read_timeout(Some(POLL)).ok()?;
    Some(socket)
}

/// The IPv4 addresses of the phone (without loopback), for the UDP hint.
pub fn local_addresses() -> Vec<String> {
    let mut out = Vec::new();
    #[cfg(any(target_os = "android", target_os = "linux"))]
    // SAFETY: getifaddrs gives a list that stays valid until freeifaddrs; each address is read according to its
    // family.
    unsafe {
        let mut list: *mut libc::ifaddrs = std::ptr::null_mut();
        if libc::getifaddrs(&mut list) != 0 {
            return out;
        }
        let mut at = list;
        while !at.is_null() {
            let a = (*at).ifa_addr;
            if !a.is_null() && i32::from((*a).sa_family) == libc::AF_INET {
                let sin = &*(a as *const libc::sockaddr_in);
                let ip = std::net::Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr));
                if !ip.is_loopback() {
                    out.push(ip.to_string());
                }
            }
            at = (*at).ifa_next;
        }
        libc::freeifaddrs(list);
    }
    out
}
