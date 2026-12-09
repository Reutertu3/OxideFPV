//! A small MAVLink 1 and 2 parser for the OSD: only the messages that the OSD shows.
//!
//! The full `mavlink` crate generates code for some hundred messages. The OSD needs ten, so they are decoded by
//! hand here. MAVLink 2 removes trailing zero bytes from a payload: [`Frame::payload`] puts them back.

use std::collections::VecDeque;
use std::time::Instant;

/// `(message id, CRC extra, payload length)` of the messages that the OSD reads.
const MESSAGES: &[(u32, u8, usize)] = &[
    (HEARTBEAT, 50, 9),
    (SYS_STATUS, 124, 31),
    (GPS_RAW_INT, 24, 30),
    (ATTITUDE, 39, 28),
    (GLOBAL_POSITION_INT, 104, 28),
    (RC_CHANNELS, 118, 42),
    (VFR_HUD, 20, 20),
    (RADIO_STATUS, 185, 9),
    (BATTERY_STATUS, 154, 36),
    (STATUSTEXT, 83, 51),
];

const HEARTBEAT: u32 = 0;
const SYS_STATUS: u32 = 1;
const GPS_RAW_INT: u32 = 24;
const ATTITUDE: u32 = 30;
const GLOBAL_POSITION_INT: u32 = 33;
const RC_CHANNELS: u32 = 65;
const VFR_HUD: u32 = 74;
const RADIO_STATUS: u32 = 109;
const BATTERY_STATUS: u32 = 147;
const STATUSTEXT: u32 = 253;

/// One checked message.
pub struct Frame {
    pub system: u8,
    pub component: u8,
    pub id: u32,
    payload: [u8; 255],
}

impl Frame {
    fn payload(&self) -> &[u8] {
        &self.payload
    }
}

/// `crc_accumulate` of MAVLink (CRC-16/MCRF4XX).
fn crc(data: &[u8], mut acc: u16) -> u16 {
    for &b in data {
        let mut tmp = b ^ (acc as u8);
        tmp ^= tmp << 4;
        acc = (acc >> 8) ^ (u16::from(tmp) << 8) ^ (u16::from(tmp) << 3) ^ (u16::from(tmp) >> 4);
    }
    acc
}

/// Finds the frames in a byte stream. Bytes that are not a known, checked frame are skipped.
#[derive(Default)]
pub struct Parser {
    buf: Vec<u8>,
}

impl Parser {
    pub fn push(&mut self, data: &[u8], out: &mut dyn FnMut(&Frame)) {
        self.buf.extend_from_slice(data);
        let mut at = 0;
        while at < self.buf.len() {
            match parse_one(&self.buf[at..]) {
                Step::Frame(frame, used) => {
                    if let Some(frame) = frame {
                        out(&frame);
                    }
                    at += used;
                }
                Step::NeedMore => break,
                Step::Skip => at += 1,
            }
        }
        self.buf.drain(..at);
        // A stream of garbage without a start byte must not grow the buffer.
        if self.buf.len() > 4096 {
            self.buf.clear();
        }
    }
}

// The frame stays on the stack: no allocation per message.
#[allow(clippy::large_enum_variant)]
enum Step {
    /// A complete frame of the given size; `None` when it is not one the OSD reads.
    Frame(Option<Frame>, usize),
    NeedMore,
    Skip,
}

fn parse_one(b: &[u8]) -> Step {
    let (header, v2) = match b.first() {
        Some(0xfe) => (6, false),
        Some(0xfd) => (10, true),
        Some(_) => return Step::Skip,
        None => return Step::NeedMore,
    };
    if b.len() < header {
        return Step::NeedMore;
    }
    let len = b[1] as usize;
    let signed = v2 && b[2] & 1 != 0;
    let total = header + len + 2 + if signed { 13 } else { 0 };
    if b.len() < total {
        return Step::NeedMore;
    }
    let (system, component, id) = if v2 {
        (b[5], b[6], u32::from_le_bytes([b[7], b[8], b[9], 0]))
    } else {
        (b[3], b[4], u32::from(b[5]))
    };
    let Some(&(_, extra, _)) = MESSAGES.iter().find(|m| m.0 == id) else {
        // Unknown messages cannot be checked: their CRC extra is not known. Skip the frame only when the next
        // start byte follows it, else resynchronise byte by byte.
        return match b.get(total) {
            Some(0xfe | 0xfd) | None => Step::Frame(None, total),
            _ => Step::Skip,
        };
    };
    let body = &b[1..header + len];
    let want = u16::from_le_bytes([b[header + len], b[header + len + 1]]);
    if crc(&[extra], crc(body, 0xffff)) != want {
        return Step::Skip;
    }
    let mut payload = [0; 255];
    payload[..len].copy_from_slice(&b[header..header + len]);
    Step::Frame(
        Some(Frame {
            system,
            component,
            id,
            payload,
        }),
        total,
    )
}

fn u16_at(p: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([p[at], p[at + 1]])
}
fn i16_at(p: &[u8], at: usize) -> i16 {
    i16::from_le_bytes([p[at], p[at + 1]])
}
fn u32_at(p: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([p[at], p[at + 1], p[at + 2], p[at + 3]])
}
fn i32_at(p: &[u8], at: usize) -> i32 {
    u32_at(p, at) as i32
}
fn f32_at(p: &[u8], at: usize) -> f32 {
    f32::from_bits(u32_at(p, at))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
    Info,
}

#[derive(Clone, Debug)]
pub struct StatusText {
    pub severity: Severity,
    pub text: String,
    pub at: Instant,
}

/// What the OSD shows. Each value is `None` until a message gives it.
#[derive(Clone, Debug, Default)]
pub struct Telemetry {
    pub last: Option<Instant>,
    pub packets: u64,
    pub armed: Option<bool>,
    pub mode: Option<String>,
    pub roll: f32,
    pub pitch: f32,
    pub heading: Option<f32>,
    pub attitude: bool,
    pub voltage: Option<f32>,
    pub current: Option<f32>,
    pub consumed_mah: Option<i32>,
    pub remaining: Option<i8>,
    pub fix: Option<u8>,
    pub satellites: Option<u8>,
    pub position: Option<(f64, f64)>,
    pub home: Option<(f64, f64)>,
    pub relative_alt: Option<f32>,
    pub ground_speed: Option<f32>,
    pub climb: Option<f32>,
    pub throttle: Option<u16>,
    pub rc_rssi: Option<u8>,
    pub messages: VecDeque<StatusText>,
    /// System ID of the vehicle: the first autopilot heartbeat sets it.
    vehicle: Option<u8>,
    vehicle_type: u8,
    autopilot: u8,
}

const MAV_AUTOPILOT_PX4: u8 = 12;
const MAV_AUTOPILOT_INVALID: u8 = 8;
const MAV_MODE_FLAG_SAFETY_ARMED: u8 = 0x80;

impl Telemetry {
    pub fn apply(&mut self, f: &Frame) {
        let p = f.payload();
        if f.id == HEARTBEAT {
            let (autopilot, vehicle_type) = (p[5], p[4]);
            // Ground stations, gimbals and cameras also send heartbeats.
            if autopilot == MAV_AUTOPILOT_INVALID || self.vehicle.is_some_and(|v| v != f.system) {
                return;
            }
            self.vehicle = Some(f.system);
            self.autopilot = autopilot;
            self.vehicle_type = vehicle_type;
            let armed = p[6] & MAV_MODE_FLAG_SAFETY_ARMED != 0;
            if armed && self.armed != Some(true) {
                // Home is where the vehicle arms; it moves again at the next arm.
                self.home = self.position;
            }
            self.armed = Some(armed);
            self.mode = Some(mode_name(autopilot, vehicle_type, u32_at(p, 0)));
        } else if self.vehicle.is_some_and(|v| v != f.system) {
            return;
        }
        self.last = Some(Instant::now());
        self.packets += 1;
        match f.id {
            SYS_STATUS => {
                let mv = u16_at(p, 14);
                if mv != u16::MAX && mv != 0 {
                    self.voltage = Some(f32::from(mv) / 1000.0);
                }
                let ca = i16_at(p, 16);
                self.current = (ca >= 0).then(|| f32::from(ca) / 100.0);
                let rem = p[30] as i8;
                self.remaining = (rem >= 0).then_some(rem);
            }
            BATTERY_STATUS => {
                let mah = i32_at(p, 0);
                self.consumed_mah = (mah >= 0).then_some(mah);
            }
            GPS_RAW_INT => {
                self.fix = Some(p[28]);
                self.satellites = (p[29] != u8::MAX).then_some(p[29]);
            }
            ATTITUDE => {
                self.roll = f32_at(p, 4);
                self.pitch = f32_at(p, 8);
                self.attitude = true;
            }
            GLOBAL_POSITION_INT => {
                let (lat, lon) = (i32_at(p, 4), i32_at(p, 8));
                if lat != 0 || lon != 0 {
                    self.position = Some((f64::from(lat) * 1e-7, f64::from(lon) * 1e-7));
                    // Armed before the first position fix: home is the first position.
                    if self.armed == Some(true) && self.home.is_none() {
                        self.home = self.position;
                    }
                }
                self.relative_alt = Some(i32_at(p, 16) as f32 / 1000.0);
                let hdg = u16_at(p, 26);
                if hdg != u16::MAX {
                    self.heading = Some(f32::from(hdg) / 100.0);
                }
            }
            VFR_HUD => {
                self.ground_speed = Some(f32_at(p, 4));
                self.climb = Some(f32_at(p, 12));
                self.throttle = Some(u16_at(p, 18));
                if self.heading.is_none() {
                    self.heading = Some(f32::from(i16_at(p, 16)));
                }
            }
            RC_CHANNELS => {
                self.rc_rssi = (p[41] != u8::MAX).then_some(p[41]);
            }
            RADIO_STATUS => {}
            STATUSTEXT => {
                let raw = &p[1..51];
                let end = raw.iter().position(|&c| c == 0).unwrap_or(raw.len());
                let text = String::from_utf8_lossy(&raw[..end]).trim().to_owned();
                let severity = match p[0] {
                    0..=3 => Severity::Error,
                    4 => Severity::Warning,
                    _ => Severity::Info,
                };
                if severity == Severity::Info && p[0] == 7 {
                    return; // debug
                }
                self.messages.push_back(StatusText {
                    severity,
                    text,
                    at: Instant::now(),
                });
                if self.messages.len() > 5 {
                    self.messages.pop_front();
                }
            }
            _ => {}
        }
    }

    /// Distance to home in metres (equirectangular, good for the few kilometres of an FPV flight).
    pub fn home_distance(&self) -> Option<f32> {
        let ((lat, lon), (hlat, hlon)) = (self.position?, self.home?);
        let k = std::f64::consts::PI / 180.0;
        let x = (lon - hlon) * k * ((lat + hlat) * 0.5 * k).cos();
        let y = (lat - hlat) * k;
        Some(((x * x + y * y).sqrt() * 6_371_000.0) as f32)
    }
}

/// The flight mode name of ArduPilot (by vehicle type) or PX4.
fn mode_name(autopilot: u8, vehicle_type: u8, custom: u32) -> String {
    if autopilot == MAV_AUTOPILOT_PX4 {
        let main = (custom >> 16) & 0xff;
        let sub = (custom >> 24) & 0xff;
        let name = match (main, sub) {
            (1, _) => "MANUAL",
            (2, _) => "ALTCTL",
            (3, _) => "POSCTL",
            (4, 2) => "TAKEOFF",
            (4, 3) => "LOITER",
            (4, 4) => "MISSION",
            (4, 5) => "RTL",
            (4, 6) => "LAND",
            (4, _) => "AUTO",
            (5, _) => "ACRO",
            (6, _) => "OFFBOARD",
            (7, _) => "STAB",
            _ => "",
        };
        return if name.is_empty() {
            format!("MODE {main}.{sub}")
        } else {
            name.into()
        };
    }
    let table: &[&str] = match vehicle_type {
        // Fixed wing.
        1 => &[
            "MANUAL",
            "CIRCLE",
            "STAB",
            "TRAINING",
            "ACRO",
            "FBWA",
            "FBWB",
            "CRUISE",
            "AUTOTUNE",
            "",
            "AUTO",
            "RTL",
            "LOITER",
            "TAKEOFF",
            "AVOID",
            "GUIDED",
            "",
            "QSTAB",
            "QHOVER",
            "QLOITER",
            "QLAND",
            "QRTL",
            "QAUTOTUNE",
            "QACRO",
            "THERMAL",
            "LOITER2QLAND",
        ],
        // Ground rover and boat.
        10 | 11 => &[
            "MANUAL",
            "ACRO",
            "",
            "STEERING",
            "HOLD",
            "LOITER",
            "FOLLOW",
            "SIMPLE",
            "DOCK",
            "CIRCLE",
            "AUTO",
            "RTL",
            "SMART_RTL",
            "",
            "",
            "GUIDED",
        ],
        // Multirotors and helicopters.
        _ => &[
            "STAB",
            "ACRO",
            "ALTHOLD",
            "AUTO",
            "GUIDED",
            "LOITER",
            "RTL",
            "CIRCLE",
            "",
            "LAND",
            "",
            "DRIFT",
            "",
            "SPORT",
            "FLIP",
            "AUTOTUNE",
            "POSHOLD",
            "BRAKE",
            "THROW",
            "AVOID_ADSB",
            "GUIDED_NOGPS",
            "SMART_RTL",
            "FLOWHOLD",
            "FOLLOW",
            "ZIGZAG",
            "SYSTEMID",
            "AUTOROTATE",
            "AUTO_RTL",
            "TURTLE",
        ],
    };
    match table.get(custom as usize) {
        Some(name) if !name.is_empty() => (*name).into(),
        _ => format!("MODE {custom}"),
    }
}

#[cfg(test)]
pub fn encode_v2(system: u8, id: u32, payload: &[u8]) -> Vec<u8> {
    let extra = MESSAGES.iter().find(|m| m.0 == id).map_or(0, |m| m.1);
    let mut len = payload.len();
    while len > 1 && payload[len - 1] == 0 {
        len -= 1;
    }
    let mut f = vec![0xfd, len as u8, 0, 0, 0, system, 1];
    f.extend_from_slice(&id.to_le_bytes()[..3]);
    f.extend_from_slice(&payload[..len]);
    let c = crc(&[extra], crc(&f[1..], 0xffff));
    f.extend_from_slice(&c.to_le_bytes());
    f
}

#[cfg(test)]
mod tests {
    use super::*;

    // Reference frames from the `mavlink` crate 0.21 (MAVLink 2, system 1, sequence 0).
    /// HEARTBEAT: quadrotor, ArduPilot, armed, custom mode 5 (LOITER).
    const HEARTBEAT_ARMED_LOITER: &str = "fd090000000101000000050000000203810403247a";
    /// VFR_HUD: ground speed 12.5, alt 3, heading 90, throttle 55. The last zero byte is cut off (length 19).
    const VFR_HUD_REF: &str = "fd1300000001014a0000000000000000484100004040000000005a0037c615";
    /// ATTITUDE: roll 0.25, pitch -0.1.
    const ATTITUDE_REF: &str = "fd0c00000001011e0000000000000000803ecdccccbdf64c";

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    fn feed(t: &mut Telemetry, bytes: &[u8]) -> usize {
        let mut n = 0;
        Parser::default().push(bytes, &mut |f| {
            n += 1;
            t.apply(f);
        });
        n
    }

    #[test]
    fn crc_of_the_reference_check_string() {
        // CRC-16/MCRF4XX of "123456789".
        assert_eq!(crc(b"123456789", 0xffff), 0x6f91);
    }

    #[test]
    fn reference_heartbeat_is_accepted() {
        let mut t = Telemetry::default();
        assert_eq!(feed(&mut t, &hex(HEARTBEAT_ARMED_LOITER)), 1);
        assert_eq!(t.armed, Some(true));
        assert_eq!(t.mode.as_deref(), Some("LOITER"));
    }

    #[test]
    fn reference_frames_with_truncated_payloads() {
        let mut t = Telemetry::default();
        let mut bytes = hex(VFR_HUD_REF);
        bytes.extend(hex(ATTITUDE_REF));
        assert_eq!(feed(&mut t, &bytes), 2);
        assert_eq!(
            (t.ground_speed, t.throttle, t.heading),
            (Some(12.5), Some(55), Some(90.0))
        );
        assert_eq!((t.roll, t.pitch), (0.25, -0.1));
    }

    #[test]
    fn corrupt_frame_is_skipped_and_the_next_one_found() {
        let mut bytes = hex(HEARTBEAT_ARMED_LOITER);
        bytes[12] ^= 0xff;
        bytes.extend(hex(HEARTBEAT_ARMED_LOITER));
        let mut t = Telemetry::default();
        assert_eq!(feed(&mut t, &bytes), 1);
    }

    #[test]
    fn frames_split_over_pushes() {
        let bytes = encode_v2(1, VFR_HUD, &{
            let mut p = [0u8; 20];
            p[4..8].copy_from_slice(&12.5f32.to_le_bytes());
            p[18..20].copy_from_slice(&55u16.to_le_bytes());
            p
        });
        let mut parser = Parser::default();
        let mut t = Telemetry::default();
        let (a, b) = bytes.split_at(7);
        parser.push(a, &mut |f| t.apply(f));
        assert_eq!(t.ground_speed, None);
        parser.push(b, &mut |f| t.apply(f));
        assert_eq!((t.ground_speed, t.throttle), (Some(12.5), Some(55)));
    }

    #[test]
    fn truncated_payload_reads_as_zeros() {
        // SYS_STATUS with 11.1 V, 2.5 A and 80 %: the MAVLink 2 trailing-zero truncation does not apply because
        // battery_remaining is the last byte, but the reader must also take a short payload.
        let mut p = [0u8; 31];
        p[14..16].copy_from_slice(&11100u16.to_le_bytes());
        p[16..18].copy_from_slice(&250i16.to_le_bytes());
        p[30] = 80;
        let mut t = Telemetry::default();
        feed(&mut t, &encode_v2(1, SYS_STATUS, &p));
        assert_eq!((t.voltage, t.current, t.remaining), (Some(11.1), Some(2.5), Some(80)));

        let mut g = [0u8; 30];
        g[28] = 3;
        feed(&mut t, &encode_v2(1, GPS_RAW_INT, &g));
        assert_eq!((t.fix, t.satellites), (Some(3), Some(0)));
    }

    #[test]
    fn statustext_keeps_the_last_five() {
        let mut t = Telemetry::default();
        for i in 0..7 {
            let mut p = [0u8; 51];
            p[0] = 4;
            p[1..7].copy_from_slice(format!("msg {i:02}").as_bytes());
            feed(&mut t, &encode_v2(1, STATUSTEXT, &p));
        }
        assert_eq!(t.messages.len(), 5);
        assert_eq!(t.messages[4].text, "msg 06");
        assert_eq!(t.messages[4].severity, Severity::Warning);
    }

    #[test]
    fn heartbeats_of_other_systems_and_ground_stations_are_ignored() {
        let mut t = Telemetry::default();
        let mut gcs = [0u8; 9];
        gcs[4] = 6;
        gcs[5] = MAV_AUTOPILOT_INVALID;
        feed(&mut t, &encode_v2(255, HEARTBEAT, &gcs));
        assert_eq!(t.armed, None);
        feed(&mut t, &hex(HEARTBEAT_ARMED_LOITER));
        let mut plane = [0u8; 9];
        plane[4] = 1;
        plane[5] = 3;
        feed(&mut t, &encode_v2(7, HEARTBEAT, &plane));
        assert_eq!(t.mode.as_deref(), Some("LOITER"));
    }

    #[test]
    fn home_distance_is_set_at_arming() {
        let mut t = Telemetry {
            position: Some((48.0, 11.0)),
            ..Default::default()
        };
        feed(&mut t, &hex(HEARTBEAT_ARMED_LOITER));
        t.position = Some((48.001, 11.0));
        let d = t.home_distance().unwrap();
        assert!((d - 111.2).abs() < 0.5, "{d}");
    }

    #[test]
    fn home_is_the_first_position_when_armed_before_the_fix() {
        let mut t = Telemetry::default();
        feed(&mut t, &hex(HEARTBEAT_ARMED_LOITER));
        let mut p = [0u8; 28];
        p[4..8].copy_from_slice(&480_000_000i32.to_le_bytes());
        p[8..12].copy_from_slice(&110_000_000i32.to_le_bytes());
        feed(&mut t, &encode_v2(1, GLOBAL_POSITION_INT, &p));
        assert_eq!(t.home_distance(), Some(0.0));
    }

    #[test]
    fn px4_and_plane_mode_names() {
        assert_eq!(mode_name(MAV_AUTOPILOT_PX4, 2, (4 << 16) | (4 << 24)), "MISSION");
        assert_eq!(mode_name(3, 1, 5), "FBWA");
        assert_eq!(mode_name(3, 2, 99), "MODE 99");
    }
}
