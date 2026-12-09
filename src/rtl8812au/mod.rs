//! A receive-only userspace driver for the RTL8812AU on USB: monitor mode on one channel, no kernel driver.
//!
//! A port of the rtw88 driver of Linux (`rtw88xxa.c`, `rtw8812a.c`, `usb.c`, `mac.c`, `phy.c`, `efuse.c`), used
//! under the BSD-3-Clause license: see `LICENSE-BSD`. The firmware is `rtw88/rtw8812a_fw.bin` of linux-firmware,
//! see `assets/LICENCE.rtlwifi_firmware.txt`. The transmit path, power save, IQ calibration and the dynamic gain
//! of rtw88 are not ported. Transmit: broadcast frames at a fixed rate and one power index for all rates (the
//! efuse power tables of rtw88 are not ported), for the uplink of the adaptive link.
//!
//! From OxideGroundControl (`src/rtl8812au`). On Android the app gets the device from `UsbManager` as a file
//! descriptor ([`Receiver::open`] takes the `nusb::Device` made from it), so there is no enumeration here.

use std::thread::sleep;
use std::time::{Duration, Instant};

use nusb::MaybeFuture;
use nusb::descriptors::TransferType;
use nusb::transfer::{Buffer, Bulk, ControlIn, ControlOut, ControlType, Direction, In, Out, Recipient};

#[rustfmt::skip]
mod tables;

const FIRMWARE: &[u8] = include_bytes!("../../assets/rtw8812a_fw.bin");

/// The USB IDs of rtw88 for the RTL8812AU.
pub const IDS: &[(u16, u16)] = &[
    (0x0bda, 0x8812),
    (0x0bda, 0x881a),
    (0x0bda, 0x881b),
    (0x0bda, 0x881c),
    (0x0409, 0x0408),
    (0x0411, 0x025d),
    (0x04bb, 0x0952),
    (0x050d, 0x1106),
    (0x050d, 0x1109),
    (0x0586, 0x3426),
    (0x0789, 0x016e),
    (0x07b8, 0x8812),
    (0x0846, 0x9051),
    (0x0b05, 0x17d2),
    (0x0df6, 0x0074),
    (0x0e66, 0x0022),
    (0x1058, 0x0632),
    (0x13b1, 0x003f),
    (0x148f, 0x9097),
    (0x1740, 0x0100),
    (0x2001, 0x330e),
    (0x2001, 0x3313),
    (0x2001, 0x3315),
    (0x2001, 0x3316),
    (0x2019, 0xab30),
    (0x20f4, 0x805b),
    (0x2357, 0x0101),
    (0x2357, 0x0103),
    (0x2357, 0x010d),
    (0x2357, 0x010e),
    (0x2357, 0x010f),
    (0x2357, 0x0122),
    (0x2604, 0x0012),
    (0x7392, 0xa822),
];

const TIMEOUT: Duration = Duration::from_millis(500);
const RX_BUFFER: usize = 32768;
/// Bulk in transfers in flight: 512 KiB hold about 0.2 s of a 20 Mbit/s link while the phone is busy (rtw88: 8).
const RX_TRANSFERS: usize = 16;
const RX_DESC: usize = 24;
const CUT_C: u32 = 2;

// Registers (reg.h of rtw88).
const SYS_FUNC_EN: u16 = 0x0002;
const APS_FSMCO: u16 = 0x0004;
const SYS_CLKR: u16 = 0x0008;
const RSV_CTRL: u16 = 0x001c;
const RF_CTRL: u16 = 0x001f;
const AFE_CTRL3: u16 = 0x002c;
const EFUSE_CTRL: u16 = 0x0030;
const LDO_EFUSE_CTRL: u16 = 0x0034;
const GPIO_MUXCFG: u16 = 0x0040;
const RF_B_CTRL: u16 = 0x0076;
const MCUFW_CTRL: u16 = 0x0080;
const SYS_CFG1: u16 = 0x00f0;
const EFUSE_ACCESS: u16 = 0x00cf;
const HIMR0: u16 = 0x00b0;
const HIMR1: u16 = 0x00b8;
const CR: u16 = 0x0100;
const PBP: u16 = 0x0104;
const TXDMA_PQ_MAP: u16 = 0x010c;
const TRXFF_BNDY: u16 = 0x0114;
const HMETFR: u16 = 0x01cc;
const LLT_INIT: u16 = 0x01e0;
const RQPN: u16 = 0x0200;
const DWBCN0_CTRL: u16 = 0x0208;
const TXDMA_OFFSET_CHK: u16 = 0x020c;
const RQPN_NPQ: u16 = 0x0214;
const RXDMA_AGG_PG_TH: u16 = 0x0280;
const RXDMA_STATUS: u16 = 0x0288;
const RXDMA_MODE: u16 = 0x0290;
const TXPKT_EMPTY: u16 = 0x041a;
const BCNQ_BDNY: u16 = 0x0424;
const MGQ_BDNY: u16 = 0x0425;
const RRSR: u16 = 0x0440;
const CCK_CHECK: u16 = 0x0454;
const WMAC_LBK_BF_HD: u16 = 0x045d;
const DATA_SC: u16 = 0x0483;
const HIQ_NO_LMT_EN: u16 = 0x05a7;
const RCR: u16 = 0x0608;
const RX_PKT_LIMIT: u16 = 0x060c;
const RX_DRVINFO_SZ: u16 = 0x060f;
const MAR: u16 = 0x0620;
const WMAC_TRXPTCL_CTL: u16 = 0x0668;
const RXFLTMAP0: u16 = 0x06a0;
const RXFLTMAP1: u16 = 0x06a2;
const RXFLTMAP2: u16 = 0x06a4;
const RXPSEL: u16 = 0x0808;
const FAS: u16 = 0x09a4;
const FA_CCK: u16 = 0x0a5c;
const CCK0_FAREPORT: u16 = 0x0a2c;
const CNTRST: u16 = 0x0b58;
const RXIGI_A: u16 = 0x0c50;
const RXIGI_B: u16 = 0x0e50;
const FA_OFDM: u16 = 0x0f48;
const TXPSEL: u16 = 0x080c;
const CCASEL: u16 = 0x082c;
const PDMFTH: u16 = 0x0830;
const BWINDICATION: u16 = 0x0834;
const CCA2ND: u16 = 0x0838;
const L1PKTH: u16 = 0x0848;
const CLKTRK: u16 = 0x0860;
const ADCCLK: u16 = 0x08ac;
const HSSI_READ: u16 = 0x08b0;
const FPGA0_XCD_RF_PARA: u16 = 0x08b4;
const ADC160: u16 = 0x08c4;
const ANTSEL_SW: u16 = 0x0900;
const RXSB: u16 = 0x0a00;
const CCK_RX: u16 = 0x0a04;
const TXSCALE: [u16; 2] = [0x0c1c, 0x0e1c];
const LSSI_WRITE: [u16; 2] = [0x0c90, 0x0e90];
const THREE_WIRE: [u16; 2] = [0x0c00, 0x0e00];
const SI_READ: [u16; 2] = [0x0d08, 0x0d48];
const PI_READ: [u16; 2] = [0x0d04, 0x0d44];
const RFE_PINMUX: [u16; 2] = [0x0cb0, 0x0eb0];
const RFE_INV: [u16; 2] = [0x0cb4, 0x0eb4];
const USB_MOD: u16 = 0xf008;
const USB3_RXITV: u16 = 0xf050;

const RF_CFGCH: u32 = 0x18;
const RFREG_MASK: u32 = 0xfffff;
const RFE_INV_MASK: u32 = 0x3ff00000;

/// The efuse values that change the setup.
#[derive(Default, Debug)]
struct Efuse {
    crystal_cap: u8,
    rfe_option: u8,
    btcoex: bool,
    ext_lna_2g: bool,
    ext_pa_2g: bool,
    ext_lna_5g: bool,
    ext_pa_5g: bool,
    /// glna, gpa, alna, apa: the types for the conditions of the phy tables.
    types: [u8; 4],
    swing_2g: u8,
    swing_5g: u8,
}

impl Efuse {
    /// `rtw88xxa_read_efuse` with `rtw8812a_read_amplifier_type` and `rtw8812a_read_rfe_type`.
    fn parse(map: &[u8; 512]) -> Self {
        // rtw88 finds the RFE option with the values before 0xff becomes 0, and the amplifiers after.
        let e = Self::amplifiers(map[0xbc], map[0xbd], map[0xbf]);
        let option = map[0xca];
        let rfe_option = if option == 0xff {
            0
        } else if option & 0x80 != 0 {
            match (e.ext_lna_5g, e.ext_pa_5g) {
                (true, true) if e.ext_lna_2g && e.ext_pa_2g => 3,
                (true, true) => 0,
                (true, false) => 2,
                _ => 4,
            }
        } else {
            let o = option & 0x3f;
            if o == 4 && (e.ext_pa_5g || e.ext_pa_2g || e.ext_lna_5g || e.ext_lna_2g) {
                0
            } else {
                o
            }
        };
        let clamp = |b| if b == 0xff { 0 } else { b };
        Self {
            rfe_option,
            btcoex: map[0xc1] & 0xe0 == 0x20,
            crystal_cap: if map[0xb9] == 0xff { 0x20 } else { map[0xb9] },
            swing_2g: map[0xc6],
            swing_5g: map[0xc7],
            ..Self::amplifiers(clamp(map[0xbc]), clamp(map[0xbd]), clamp(map[0xbf]))
        }
    }

    fn amplifiers(pa: u8, lna_2g: u8, lna_5g: u8) -> Self {
        let bits = |v: u8, mask: u8| (v & mask) >> mask.trailing_zeros();
        let mut e = Self {
            ext_pa_2g: pa & 0x30 == 0x30,
            ext_lna_2g: lna_2g & 0x88 == 0x88,
            ext_pa_5g: pa & 0x03 == 0x03,
            ext_lna_5g: lna_5g & 0x88 == 0x88,
            ..Self::default()
        };
        if e.ext_lna_2g {
            e.types[0] = (bits(lna_2g, 0x30) << 2) | bits(lna_2g, 0x03);
        }
        if e.ext_pa_2g {
            e.types[1] = (bits(lna_2g, 0x40) << 2) | bits(lna_2g, 0x04);
        }
        if e.ext_lna_5g {
            e.types[2] = (bits(lna_5g, 0x30) << 2) | bits(lna_5g, 0x03);
        }
        if e.ext_pa_5g {
            e.types[3] = (bits(lna_5g, 0x40) << 2) | bits(lna_5g, 0x04);
        }
        e
    }

    /// The RFE bits of the phy table conditions (`rtw_phy_setup_phy_cond`).
    fn phy_rfe(&self) -> u32 {
        self.ext_lna_2g as u32
            | (self.ext_pa_2g as u32) << 1
            | (self.ext_lna_5g as u32) << 2
            | (self.ext_pa_5g as u32) << 3
            | (self.btcoex as u32) << 4
    }
}

/// The logical efuse map from the physical one (`rtw_dump_logical_efuse_map`).
fn logical_efuse(phy: &[u8]) -> [u8; 512] {
    let mut map = [0xff; 512];
    let mut i = 0;
    while i + 1 < phy.len() {
        let (h1, h2) = (phy[i], phy[i + 1]);
        if h1 == 0xff || (h1 & 0x1f == 0xf && h2 == 0xff) {
            break;
        }
        let (block, words) = if h1 & 0x1f == 0xf {
            i += 2;
            ((((h2 & 0xf0) >> 1) | ((h1 >> 5) & 7)) as usize, h2 & 0xf)
        } else {
            i += 1;
            (((h1 & 0xf0) >> 4) as usize, h1 & 0xf)
        };
        for w in 0..4 {
            if words & (1 << w) != 0 {
                continue;
            }
            let at = (block << 3) + (w << 1);
            if i + 1 >= phy.len() || at + 1 >= map.len() {
                return map;
            }
            map[at] = phy[i];
            map[at + 1] = phy[i + 1];
            i += 2;
        }
    }
    map
}

/// An open adapter in monitor mode.
pub struct Receiver {
    endpoint: nusb::Endpoint<Bulk, In>,
    chip: Chip,
    /// The last gain step and the initial gain index (IGI) it set.
    dig: (Instant, u8),
    tx: Option<nusb::Endpoint<Bulk, Out>>,
    tx_power: Option<u8>,
}

impl Receiver {
    /// Sets up the adapter to receive on `channel`, 20 MHz or 40 MHz above.
    pub fn open(device: &nusb::Device, channel: u8, wide: bool) -> Result<Self, String> {
        // After a restart, the receiver before can hold the interface until it sees the stop.
        let mut tries = 0;
        let interface = loop {
            let claim = if cfg!(target_os = "android") {
                device.claim_interface(0).wait()
            } else {
                device.detach_and_claim_interface(0).wait()
            };
            match claim {
                Err(e) if e.kind() == nusb::ErrorKind::Busy && tries < 50 => {
                    tries += 1;
                    sleep(Duration::from_millis(100));
                }
                result => break result.map_err(|e| format!("The adapter cannot be claimed: {e}"))?,
            }
        };
        let mut bulk_in = None;
        let mut outs = Vec::new();
        for alt in interface.descriptors().take(1) {
            for ep in alt.endpoints().filter(|e| e.transfer_type() == TransferType::Bulk) {
                match ep.direction() {
                    Direction::In => bulk_in = bulk_in.or(Some(ep.address())),
                    Direction::Out => outs.push(ep.address()),
                }
            }
        }
        let bulk_out = outs.len();
        let bulk_in = bulk_in.ok_or("The adapter has no bulk in endpoint.")?;
        let speed = device.speed();
        let mut chip = Chip {
            interface,
            cut: 0,
            efuse: Efuse::default(),
        };
        chip.power_on(bulk_out, speed)?;
        let center = if wide { channel + 2 } else { channel };
        chip.set_channel(center, wide)?;
        let endpoint = chip
            .interface
            .endpoint::<Bulk, In>(bulk_in)
            .map_err(|e| e.to_string())?;
        chip.write_igi(DIG_MIN)?;
        chip.false_alarms()?;
        log::info!(
            "RTL8812AU ready: cut {}, RFE {}, channel {channel}{}",
            chip.cut,
            chip.efuse.rfe_option,
            if wide { " HT40+" } else { "" }
        );
        // The management queue goes to the endpoint of its DMA mapping (TXDMA_PQ_MAP in `power_on`, `qsel_to_ep`
        // of rtw88): high (endpoint 0) with 2 or 3 endpoints, extra (endpoint 3) with 4.
        let tx_address = outs.get(if bulk_out == 4 { 3 } else { 0 }).copied();
        let tx = tx_address.and_then(|a| chip.interface.endpoint::<Bulk, Out>(a).ok());
        let mut receiver = Self {
            endpoint,
            chip,
            dig: (Instant::now(), DIG_MIN),
            tx,
            tx_power: None,
        };
        while receiver.endpoint.pending() < RX_TRANSFERS {
            let buffer = receiver.endpoint.allocate(RX_BUFFER);
            receiver.endpoint.submit(buffer);
        }
        Ok(receiver)
    }

    /// Listens on `channel` (20 MHz) for `dwell` at the lowest gain index and gives the false alarms of that time:
    /// a measure of the noise and the non-Wi-Fi energy on the channel. The frames still go to `frame`. The dynamic
    /// gain does not run, so each channel is measured at the same sensitivity. [`Self::set_channel`] ends the survey.
    pub fn survey(
        &mut self,
        channel: u8,
        dwell: Duration,
        frame: &mut dyn FnMut(&[u8], Option<Rx>),
    ) -> Result<u32, String> {
        self.chip.set_channel(channel, false)?;
        self.chip.write_igi(DIG_MIN)?;
        self.dig = (Instant::now(), DIG_MIN);
        self.chip.false_alarms()?;
        let start = Instant::now();
        while let Some(left) = dwell.checked_sub(start.elapsed()) {
            if let Some(done) = self.endpoint.wait_next_complete(left) {
                done.status.map_err(|e| format!("The adapter stopped: {e}"))?;
                frames(&done.buffer, frame);
                self.endpoint.submit(done.buffer);
            }
        }
        let count = self.chip.false_alarms()?;
        // The dynamic gain starts again from its lowest value after the survey.
        self.dig = (Instant::now(), DIG_MIN);
        Ok(count)
    }

    /// Sets the transmit power index of all OFDM, HT and VHT rates of both paths (0 to 63, 0.5 dB steps). The
    /// value is the same for each rate: the per-rate tables of the efuse are not ported.
    pub fn set_tx_power(&mut self, index: u8) -> Result<(), String> {
        let index = index.min(MAX_POWER_INDEX);
        if self.tx_power == Some(index) {
            return Ok(());
        }
        let word = u32::from_le_bytes([index; 4]);
        for base in [0x0c20u16, 0x0e20] {
            // 0x24..0x4c: OFDM 6..54, MCS 0..15, VHT 1SS and 2SS MCS 0..9. CCK (0x20) is not used on 5 GHz.
            for reg in (base + 4..=base + 0x2c).step_by(4) {
                self.chip.w32(reg, word)?;
            }
        }
        // `rtw88xxa_tx_power_training`: three steps below the MCS 7 power, at least 2.
        let mut training = 0;
        let mut level = i16::from(index);
        for (i, step) in [10, 8, 6].into_iter().enumerate() {
            level -= step;
            training |= (level.max(2) as u32) << (8 * i);
        }
        for reg in [0x0c54, 0x0e54] {
            self.chip.w32m(reg, 0xffffff, training)?;
        }
        self.tx_power = Some(index);
        Ok(())
    }

    /// Transmits one 802.11 frame (without FCS) as a broadcast at `rate` (a `DESC_RATE` code of rtw88, for example
    /// [`RATE_MCS0`]), 20 MHz, without retries. Waits at most a moment for a free transfer; the frame is dropped
    /// when the adapter does not take it.
    pub fn send(&mut self, frame: &[u8], rate: u8) -> Result<(), String> {
        let Some(tx) = &mut self.tx else {
            return Err("The adapter has no bulk out endpoint.".into());
        };
        while tx.pending() > 0
            && let Some(done) = tx.wait_next_complete(Duration::ZERO)
        {
            done.status.map_err(|e| format!("The adapter does not transmit: {e}"))?;
        }
        if tx.pending() >= 4 {
            if let Some(done) = tx.wait_next_complete(Duration::from_millis(20)) {
                done.status.map_err(|e| format!("The adapter does not transmit: {e}"))?;
            } else {
                return Ok(());
            }
        }
        let mut data = Vec::with_capacity(TX_DESC + frame.len());
        data.extend_from_slice(&tx_descriptor(frame.len(), rate));
        data.extend_from_slice(frame);
        // A transfer of a multiple of the packet size would need a zero-length packet; uplink frames are short.
        if data.len() % 512 == 0 {
            return Ok(());
        }
        tx.submit(Buffer::from(data));
        Ok(())
    }

    /// Tunes to another channel without a new setup.
    pub fn set_channel(&mut self, channel: u8, wide: bool) -> Result<(), String> {
        let center = if wide { channel + 2 } else { channel };
        self.chip.set_channel(center, wide)
    }

    /// Waits up to `timeout` for received data and gives each good 802.11 frame, without FCS, and its signal in
    /// dBm to `frame`.
    pub fn poll(&mut self, timeout: Duration, frame: &mut dyn FnMut(&[u8], Option<Rx>)) -> Result<(), String> {
        let Some(done) = self.endpoint.wait_next_complete(timeout) else {
            return Ok(());
        };
        done.status.map_err(|e| format!("The adapter stopped: {e}"))?;
        frames(&done.buffer, frame);
        self.endpoint.submit(done.buffer);
        if self.dig.0.elapsed() >= DIG_PERIOD {
            let igi = dig(self.dig.1, self.chip.false_alarms()?);
            if igi != self.dig.1 {
                self.chip.write_igi(igi)?;
            }
            self.dig = (Instant::now(), igi);
        }
        Ok(())
    }
}

const TX_DESC: usize = 40;
const QSEL_MGMT: u32 = 0x12;
/// `DESC_RATEMCS0` of rtw88: HT MCS 0, BPSK 1/2, the most robust OFDM rate.
pub const RATE_MCS0: u8 = 0x0c;
const MAX_POWER_INDEX: u8 = 0x3f;

/// The TX descriptor of rtw88 (`rtw_tx_fill_tx_desc`, 40 bytes for the 8812A) for a broadcast frame on the management
/// queue at a fixed rate, with the checksum of `fill_txdesc_checksum_common` (XOR of the first 16 half-words).
fn tx_descriptor(len: usize, rate: u8) -> [u8; TX_DESC] {
    let mut w = [0u32; 10];
    // TXPKTSIZE, OFFSET (descriptor size), BMC, LS.
    w[0] = (len as u32 & 0xffff) | ((TX_DESC as u32) << 16) | (1 << 24) | (1 << 26);
    w[1] = QSEL_MGMT << 8;
    // USE_RATE, DISDATAFB: this rate only.
    w[3] = (1 << 8) | (1 << 10);
    // DATARATE; the 8812A has `old_datarate_fb_limit`.
    w[4] = u32::from(rate & 0x7f) | (0x1f << 8);
    let mut d = [0u8; TX_DESC];
    for (i, word) in w.iter().enumerate() {
        d[4 * i..4 * i + 4].copy_from_slice(&word.to_le_bytes());
    }
    let sum = d[..32]
        .chunks(2)
        .fold(0u16, |acc, h| acc ^ u16::from_le_bytes([h[0], h[1]]));
    d[28..30].copy_from_slice(&sum.to_le_bytes());
    d
}

/// The watchdog period of rtw88.
const DIG_PERIOD: Duration = Duration::from_secs(2);
/// The IGI limits of rtw88 without a station (`DIG_CVRG_MIN`, `DIG_CVRG_MAX`): monitor mode is never linked.
const DIG_MIN: u8 = 0x1c;
const DIG_MAX: u8 = 0x2a;

/// The dynamic initial gain (`rtw_phy_dig`, coverage limits): many false alarms in a period make the receiver less
/// sensitive, few make it more sensitive. The damping of rtw88 is only for a linked station.
fn dig(igi: u8, false_alarms: u32) -> u8 {
    let step: i16 = match false_alarms {
        f if f > 5000 => 4,
        f if f > 4000 => 3,
        f if f > 2000 => 2,
        _ => 0,
    };
    (i16::from(igi) + step - 2).clamp(i16::from(DIG_MIN), i16::from(DIG_MAX)) as u8
}

/// The reception values of a frame, per antenna path (A, B).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rx {
    /// Signal in dBm.
    pub dbm: [i8; 2],
    /// Signal-to-noise ratio in dB.
    pub snr: [i8; 2],
}

impl Rx {
    /// The stronger path, which the receiver mostly decodes.
    pub fn best_dbm(&self) -> i8 {
        self.dbm[0].max(self.dbm[1])
    }
}

/// Splits a bulk in transfer into frames (`rtw_usb_rx_handler`, `rtw_rx_query_rx_desc`), each with its signal.
fn frames(buf: &[u8], frame: &mut dyn FnMut(&[u8], Option<Rx>)) {
    let word = |at: usize| u32::from_le_bytes([buf[at], buf[at + 1], buf[at + 2], buf[at + 3]]);
    let mut at = 0;
    while at + RX_DESC <= buf.len() {
        let w0 = word(at);
        let len = (w0 & 0x3fff) as usize;
        let crc_error = w0 & (1 << 14) != 0;
        let info = ((w0 >> 16) & 0xf) as usize;
        let shift = ((w0 >> 24) & 3) as usize;
        let c2h = word(at + 8) & (1 << 28) != 0;
        let rate = word(at + 12) & 0x7f;
        if rate >= 0x54 || (info != 0 && info != 4) || len > 11454 || (!c2h && len <= 4) {
            return;
        }
        let start = at + RX_DESC + info * 8 + shift;
        let end = start + len;
        if end > buf.len() {
            return;
        }
        if !c2h && !crc_error {
            frame(&buf[start..end - 4], signal(&buf[at..], w0, rate));
        }
        at += (end - at).next_multiple_of(8);
    }
}

/// The signal of each path in dBm and its SNR, from the phy status after the descriptor
/// (`rtw88xxa_query_phy_status`, `struct rtw_jaguar_phy_status_rpt`). Only for OFDM rates: the CCK report has another
/// format.
fn signal(desc: &[u8], w0: u32, rate: u32) -> Option<Rx> {
    let physt = w0 & (1 << 26) != 0 && (w0 >> 16) & 0xf != 0;
    if !physt || rate <= 3 {
        return None;
    }
    let byte = |at: usize| desc.get(RX_DESC + at).copied();
    let dbm = |at: usize| byte(at).map(|g| ((g & 0x7f) as i16 - 110) as i8);
    // RXSNR_A (w3 bits 24-31) and RXSNR_B (w4 bits 0-7): signed, in 0.5 dB.
    let snr = |at: usize| byte(at).map(|v| (v as i8) / 2);
    Some(Rx {
        dbm: [dbm(0)?, dbm(1)?],
        snr: [snr(15)?, snr(16)?],
    })
}

struct Chip {
    interface: nusb::Interface,
    cut: u32,
    efuse: Efuse,
}

type R<T = ()> = Result<T, String>;

impl Chip {
    fn read(&self, addr: u16, len: u16) -> R<u32> {
        let data = self
            .interface
            .control_in(
                ControlIn {
                    control_type: ControlType::Vendor,
                    recipient: Recipient::Device,
                    request: 0x05,
                    value: addr,
                    index: 0,
                    length: len,
                },
                TIMEOUT,
            )
            .wait()
            .map_err(|e| format!("The adapter does not answer (read 0x{addr:04x}: {e})."))?;
        let mut bytes = [0; 4];
        let n = data.len().min(4);
        bytes[..n].copy_from_slice(&data[..n]);
        Ok(u32::from_le_bytes(bytes))
    }

    fn write(&self, addr: u16, data: &[u8]) -> R {
        self.interface
            .control_out(
                ControlOut {
                    control_type: ControlType::Vendor,
                    recipient: Recipient::Device,
                    request: 0x05,
                    value: addr,
                    index: 0,
                    data,
                },
                TIMEOUT,
            )
            .wait()
            .map_err(|e| format!("The adapter does not answer (write 0x{addr:04x}: {e})."))
    }

    fn r8(&self, addr: u16) -> R<u8> {
        Ok(self.read(addr, 1)? as u8)
    }
    fn r16(&self, addr: u16) -> R<u16> {
        Ok(self.read(addr, 2)? as u16)
    }
    fn r32(&self, addr: u16) -> R<u32> {
        self.read(addr, 4)
    }
    fn w8(&self, addr: u16, v: u8) -> R {
        self.write(addr, &[v])
    }
    fn w16(&self, addr: u16, v: u16) -> R {
        self.write(addr, &v.to_le_bytes())
    }
    fn w32(&self, addr: u16, v: u32) -> R {
        self.write(addr, &v.to_le_bytes())
    }
    fn set8(&self, addr: u16, bits: u8) -> R {
        self.w8(addr, self.r8(addr)? | bits)
    }
    fn clr8(&self, addr: u16, bits: u8) -> R {
        self.w8(addr, self.r8(addr)? & !bits)
    }
    fn set16(&self, addr: u16, bits: u16) -> R {
        self.w16(addr, self.r16(addr)? | bits)
    }
    fn set32(&self, addr: u16, bits: u32) -> R {
        self.w32(addr, self.r32(addr)? | bits)
    }
    fn clr32(&self, addr: u16, bits: u32) -> R {
        self.w32(addr, self.r32(addr)? & !bits)
    }
    /// `rtw_write32_mask`: `v` goes into the bits of `mask`.
    fn w32m(&self, addr: u16, mask: u32, v: u32) -> R {
        if mask == u32::MAX {
            return self.w32(addr, v);
        }
        let old = self.r32(addr)?;
        self.w32(addr, (old & !mask) | ((v << mask.trailing_zeros()) & mask))
    }
    fn r32m(&self, addr: u16, mask: u32) -> R<u32> {
        Ok((self.r32(addr)? & mask) >> mask.trailing_zeros())
    }

    /// Polls until `read() & mask == want`, `tries` times with `pause` between.
    /// The false alarms since the last call (`rtw88xxa_false_alarm_statistics`), then the counters start again.
    fn false_alarms(&self) -> R<u32> {
        let cck = self.r32(RXPSEL)? & (1 << 28) != 0;
        let mut count = u32::from(self.r16(FA_OFDM)?);
        if cck {
            count += u32::from(self.r16(FA_CCK)?);
        }
        self.set32(FAS, 1 << 17)?;
        self.clr32(FAS, 1 << 17)?;
        self.clr32(CCK0_FAREPORT, 1 << 15)?;
        self.set32(CCK0_FAREPORT, 1 << 15)?;
        self.set32(CNTRST, 1)?;
        self.clr32(CNTRST, 1)?;
        Ok(count)
    }

    /// `rtw_phy_dig_write` for the two paths of the RTL8812A.
    fn write_igi(&self, igi: u8) -> R {
        self.w32m(RXIGI_A, 0x7f, u32::from(igi))?;
        self.w32m(RXIGI_B, 0x7f, u32::from(igi))
    }

    fn poll8(&self, addr: u16, mask: u8, want: u8, tries: u32, pause: Duration) -> R {
        for _ in 0..tries {
            if self.r8(addr)? & mask == want {
                return Ok(());
            }
            sleep(pause);
        }
        Err(format!("The adapter did not get ready (0x{addr:04x})."))
    }

    /// `rtw88xxa_phy_read_rf`.
    fn read_rf(&self, path: usize, addr: u32, mask: u32) -> R<u32> {
        let cca = addr != 0 && self.cut != CUT_C;
        if cca {
            self.set32(CCA2ND, 1 << 3)?;
        }
        let pi = self.r32m(THREE_WIRE[path], 0x4)? != 0;
        self.w32m(HSSI_READ, 0xff, addr & 0xff)?;
        if self.cut == CUT_C {
            sleep(Duration::from_micros(20));
        }
        let v = self.r32m(if pi { PI_READ[path] } else { SI_READ[path] }, mask)?;
        if cca {
            self.clr32(CCA2ND, 1 << 3)?;
        }
        Ok(v)
    }

    /// `rtw_phy_write_rf_reg_sipi`.
    fn write_rf(&self, path: usize, addr: u32, mask: u32, data: u32) -> R {
        let mask = mask & RFREG_MASK;
        let data = if mask == RFREG_MASK {
            data
        } else {
            let old = self.read_rf(path, addr, RFREG_MASK)?;
            (old & !mask) | (data << mask.trailing_zeros())
        };
        self.w32(
            LSSI_WRITE[path],
            (((addr & 0xff) << 20) | (data & RFREG_MASK)) & 0x0fffffff,
        )
    }

    /// `rtw_parse_tbl_phy_cond` with `check_positive` for the 8812A.
    fn load(&self, table: &[(u32, u32)], mut apply: impl FnMut(u32, u32) -> R) -> R {
        let cut = if self.cut == 0 { 15 } else { self.cut };
        let rfe = self.efuse.phy_rfe();
        let types = self.efuse.types;
        let positive = |cond: u32, cond2: u32| {
            let field = |shift: u32| (cond >> shift) & 0xf;
            if (field(24) != 0 && field(24) != cut) || (field(12) != 0 && field(12) != 15) {
                return false;
            }
            if field(8) != 0 && field(8) != 2 {
                return false;
            }
            let want = cond & 0xff;
            if want & 0x0f == 0 {
                return true;
            }
            if want & rfe != want {
                return false;
            }
            (0..4).all(|i| want & (1 << i) == 0 || (cond2 >> (8 * i)) as u8 == types[i])
        };
        let (mut matched, mut skipped) = (true, false);
        let mut pos = (0, 0);
        for &(a, b) in table {
            if a & (1 << 31) != 0 {
                match (a >> 28) & 3 {
                    3 => (matched, skipped) = (true, false),
                    2 => matched = !skipped,
                    _ => pos = (a, b),
                }
            } else if a & (1 << 30) != 0 {
                if skipped {
                    matched = false;
                } else if positive(pos.0, pos.1) {
                    (matched, skipped) = (true, true);
                } else {
                    (matched, skipped) = (false, false);
                }
            } else if matched {
                apply(a, b)?;
            }
        }
        Ok(())
    }

    fn load_bb(&self, table: &[(u32, u32)]) -> R {
        self.load(table, |addr, data| {
            let pause = match addr {
                0xfe => Duration::from_millis(50),
                0xfd => Duration::from_millis(5),
                0xfc => Duration::from_millis(1),
                0xfb => Duration::from_micros(50),
                0xfa => Duration::from_micros(5),
                0xf9 => Duration::from_micros(1),
                _ => return self.w32(addr as u16, data),
            };
            sleep(pause);
            Ok(())
        })
    }

    fn load_rf(&self, path: usize, table: &[(u32, u32)]) -> R {
        self.load(table, |addr, data| match addr {
            0xffe | 0xfe => {
                sleep(if addr == 0xfe {
                    Duration::from_micros(100)
                } else {
                    Duration::from_millis(50)
                });
                Ok(())
            }
            _ => self.write_rf(path, addr, RFREG_MASK, data),
        })
    }

    /// `rtw88xxa_power_on` without the transmit and power save setup.
    fn power_on(&mut self, bulk_out: usize, speed: Option<nusb::Speed>) -> R {
        // The efuse read of rtw88 adds one to the cut of the 8812A.
        self.cut = ((self.r32(SYS_CFG1)? >> 12) & 0xf) + 1;

        for reg in [RF_CTRL, RF_B_CTRL] {
            self.w8(reg, 5)?;
            self.w8(reg, 7)?;
        }
        if self.r8(MCUFW_CTRL)? & 0x80 != 0 {
            self.hw_reset()?;
        }
        for &(offset, poll, mask, value) in tables::POWER_ON {
            if poll {
                self.poll8(offset, mask, value & mask, 1000, Duration::from_millis(1))?;
            } else {
                let old = self.r8(offset)?;
                self.w8(offset, (old & !mask) | (value & mask))?;
            }
        }
        self.w16(CR, 0)?;
        self.set16(CR, 0x1 | 0x2 | 0x4 | 0x8 | 0x10 | 0x20 | 0x200 | 0x400)?;

        self.efuse = Efuse::parse(&logical_efuse(&self.read_efuse()?));

        // TX FIFO: 256 pages of 512 bytes, 9 reserved for the driver.
        let boundary: u32 = 256 - 9;
        for i in 0..255 {
            self.llt(i, if i == boundary - 1 { 0xff } else { i + 1 })?;
        }
        self.llt(255, boundary)?;
        self.set32(TXDMA_OFFSET_CHK, 1 << 9)?;

        self.download_firmware()?;

        self.w8(HMETFR, 0xf)?;
        self.load(tables::MAC, |addr, data| self.w8(addr as u16, data as u8))?;

        let (hq, lq, nq, exq, gapq) = if bulk_out == 2 {
            (16, 0, 0, 0, 1)
        } else {
            (16, 16, 0, 0, 1)
        };
        let public = boundary - hq - lq - nq - exq - gapq;
        self.w32(RQPN_NPQ, nq | (exq << 16))?;
        self.w32(RQPN, (1 << 31) | hq | (lq << 8) | (public << 16))?;
        for reg in [BCNQ_BDNY, MGQ_BDNY, WMAC_LBK_BF_HD, TRXFF_BNDY, DWBCN0_CTRL + 1] {
            self.w8(reg, boundary as u8)?;
        }
        // vo, vi, be, bk, mg, hi: 0 extra, 1 low, 2 normal, 3 high.
        let map: [u16; 6] = match bulk_out {
            2 => [3, 3, 2, 2, 3, 3],
            3 => [3, 2, 1, 1, 3, 3],
            _ => [2, 2, 1, 1, 0, 3],
        };
        let mut pq = self.r16(TXDMA_PQ_MAP)? & 0x7;
        for (i, m) in map.iter().enumerate() {
            pq |= m << (4 + 2 * i);
        }
        self.w16(TXDMA_PQ_MAP, pq)?;
        if bulk_out == 4 {
            self.w8(HIQ_NO_LMT_EN, 0xff)?;
        }

        self.w16(TRXFF_BNDY + 2, 16128 - 128 - 1)?;
        self.w8(PBP, 0x3 << 4)?;
        self.w8(RX_DRVINFO_SZ, 4)?;
        self.w32(HIMR0, 0)?;
        self.w32(HIMR1, 0)?;
        self.w32m(CR, 0x30000, 2)?;

        self.w16(RXFLTMAP0, 0xffff)?;
        self.w16(RXFLTMAP1, 0x0400)?;
        self.w16(RXFLTMAP2, 0xffff)?;
        self.w32(MAR, u32::MAX)?;
        self.w32(MAR + 4, u32::MAX)?;

        let burst = match speed {
            Some(nusb::Speed::Super | nusb::Speed::SuperPlus) => 0,
            Some(nusb::Speed::High) => 1,
            _ => 2,
        };
        self.w8(RXDMA_MODE, 0xc | 0x2 | (burst << 4))?;
        self.w8(USB3_RXITV, 0x01)?;
        self.w16(RXDMA_STATUS, 0x7400)?;
        self.w8(RXDMA_STATUS + 1, 0xf5)?;
        if burst == 0 {
            // Without U1/U2 mode, USB 3 has no 2.5 GHz spur.
            self.clr8(USB_MOD, 0x18)?;
        }
        self.w8(RX_PKT_LIMIT, 0x18)?;
        self.set8(RSV_CTRL, (1 << 5) | (1 << 6))?;
        self.set8(CR, 0x40 | 0x80)?;

        // Baseband and RF (rtw88xxa_phy_bb_config, rtw88xxa_phy_rf_config).
        let v = self.r8(SYS_FUNC_EN)? | 0x4;
        self.w8(SYS_FUNC_EN, v)?;
        self.w8(SYS_FUNC_EN, v | 0x1 | 0x2)?;
        self.w8(RF_CTRL, 0x7)?;
        self.w8(RF_B_CTRL, 0x7)?;
        self.load_bb(tables::BB)?;
        self.load(tables::AGC, |addr, data| self.w32(addr as u16, data))?;
        let cap = (self.efuse.crystal_cap & 0x3f) as u32;
        self.w32m(AFE_CTRL3, 0x7ff80000, cap | (cap << 6))?;
        self.load_rf(0, tables::RF_A)?;
        self.load_rf(1, tables::RF_B)?;
        self.switch_band(false)?;
        self.clr8(GPIO_MUXCFG, 1 << 5)?;

        // Receive aggregation (rtw_usb_dynamic_rx_agg_v2).
        let (size, timeout) = if burst == 0 { (0x6, 0x1a) } else { (0x5, 0x20) };
        self.w16(RXDMA_AGG_PG_TH, size | (timeout << 8))?;
        self.set8(TXDMA_PQ_MAP, 1 << 2)?;

        // Monitor mode: all frames of all networks, with FCS and phy status.
        let rcr = (1 << 31) | (1 << 30) | (1 << 29) | (1 << 28) | (1 << 26) | (1 << 20) | (1 << 14);
        self.w32(RCR, rcr | 0x8 | 0x4 | 0x2 | 0x1)
    }

    /// `rtw88xau_hw_reset`: the chip did not get a complete shutdown.
    fn hw_reset(&self) -> R {
        self.clr8(RSV_CTRL, 1 << 1)?;
        self.clr8(RSV_CTRL + 1, 1 << 3)?;
        let v = self.r8(SYS_FUNC_EN + 1)?;
        self.w8(SYS_FUNC_EN + 1, v & !(1 << 2))?;
        self.clr8(RSV_CTRL, 1 << 1)?;
        self.set8(RSV_CTRL + 1, 1 << 3)?;
        self.w8(SYS_FUNC_EN + 1, v | (1 << 2))?;

        self.w8(MCUFW_CTRL, 0)?;
        self.set32(FPGA0_XCD_RF_PARA, 1 << 6)?;
        self.clr8(SYS_FUNC_EN, 0x3)?;
        self.w8(RF_CTRL, 0)?;
        self.w16(CR, 0)?;
        self.set8(APS_FSMCO + 1, 0x2)?;
        self.poll8(APS_FSMCO + 1, 0x2, 0, 5000, Duration::from_micros(1))?;
        self.set8(APS_FSMCO + 1, 0x1)?;
        self.clr8(SYS_FUNC_EN + 1, (1 << 4) | (1 << 7))?;
        self.set8(SYS_FUNC_EN + 1, (1 << 4) | (1 << 7))
    }

    fn llt(&self, address: u32, data: u32) -> R {
        self.w32(LLT_INIT, (1 << 30) | (address << 8) | data)?;
        for _ in 0..20 {
            if self.r32m(LLT_INIT, 0xc0000000)? == 0 {
                return Ok(());
            }
        }
        Err("The adapter did not take the TX buffer setup.".into())
    }

    /// `rtw_dump_physical_efuse_map` with the efuse grant of the 8812A.
    fn read_efuse(&self) -> R<Vec<u8>> {
        self.w8(EFUSE_ACCESS, 0x69)?;
        self.set16(SYS_FUNC_EN, 1 << 12)?;
        self.set16(SYS_CLKR, 0x20 | 0x2)?;
        self.w32m(LDO_EFUSE_CTRL, 0x300, 0)?;
        let mut ctl = self.r32(EFUSE_CTRL)?;
        let mut map = vec![0; 512];
        for (addr, byte) in map.iter_mut().enumerate() {
            ctl = (ctl & !(0xff | 0x3ff00)) | ((addr as u32 & 0x3ff) << 8);
            self.w32(EFUSE_CTRL, ctl & !(1 << 31))?;
            let mut tries = 0;
            loop {
                ctl = self.r32(EFUSE_CTRL)?;
                if ctl & (1 << 31) != 0 {
                    break;
                }
                tries += 1;
                if tries > 1000 {
                    return Err("The adapter did not give its efuse.".into());
                }
            }
            *byte = ctl as u8;
        }
        self.w8(EFUSE_ACCESS, 0)?;
        Ok(map)
    }

    fn cpu(&self, on: bool) -> R {
        if on {
            self.set8(RSV_CTRL + 1, 1)?;
            self.set8(SYS_FUNC_EN + 1, 1 << 2)
        } else {
            self.clr8(SYS_FUNC_EN + 1, 1 << 2)?;
            self.clr8(RSV_CTRL + 1, 1)
        }
    }

    /// `__rtw_download_firmware_legacy` with `rtw_usb_write_firmware_page`.
    fn download_firmware(&self) -> R {
        self.cpu(false)?;
        self.cpu(true)?;
        self.set8(MCUFW_CTRL, 0x1)?;
        for _ in 0..10 {
            if self.r8(MCUFW_CTRL)? & 0x1 != 0 {
                break;
            }
            self.set8(MCUFW_CTRL, 0x1)?;
            sleep(Duration::from_millis(20));
        }
        self.clr32(MCUFW_CTRL, 1 << 19)?;
        self.set8(MCUFW_CTRL, 0x4)?;
        for (page, data) in FIRMWARE[32..].chunks(4096).enumerate() {
            self.w32m(MCUFW_CTRL, 0x70000, page as u32)?;
            let mut addr = 0x1000u16;
            let mut rest = data;
            while !rest.is_empty() {
                let n = match rest.len() {
                    n if n >= 196 => 196,
                    n if n >= 8 => 8,
                    _ => 1,
                };
                self.write(addr, &rest[..n])?;
                addr += n as u16;
                rest = &rest[n..];
            }
        }
        let mut ready = false;
        for _ in 0..1000 {
            if self.r32(MCUFW_CTRL)? & 0x4 != 0 {
                ready = true;
                break;
            }
            sleep(Duration::from_micros(10));
        }
        self.clr8(MCUFW_CTRL, 0x1)?;
        if !ready {
            return Err("The adapter did not take the firmware.".into());
        }
        let v = self.r32(MCUFW_CTRL)?;
        self.w32(MCUFW_CTRL, (v | 0x2) & !0x40)?;
        self.cpu(false)?;
        self.cpu(true)?;
        for _ in 0..10 {
            if self.r32(MCUFW_CTRL)? & 0xc6 == 0xc6 {
                return Ok(());
            }
            sleep(Duration::from_millis(20));
        }
        Err("The firmware of the adapter did not start.".into())
    }

    /// `rtw8812a_phy_set_rfe_reg_24g` and `_5g`.
    fn rfe(&self, five: bool) -> R {
        let both = |pinmux: u32, inv: u32| -> R {
            for p in 0..2 {
                self.w32(RFE_PINMUX[p], pinmux)?;
                self.w32m(RFE_INV[p], RFE_INV_MASK, inv)?;
            }
            Ok(())
        };
        match (self.efuse.rfe_option, five) {
            (1, _) if self.efuse.btcoex => {
                self.w32m(RFE_PINMUX[0], 0xffffff, if five { 0x337717 } else { 0x777777 })?;
                self.w32(RFE_PINMUX[1], if five { 0x77337717 } else { 0x77777777 })?;
                self.w32m(RFE_INV[0], 0x33f00000, 0)?;
                self.w32m(RFE_INV[1], RFE_INV_MASK, 0)
            }
            (0..=2, false) => both(0x77777777, 0),
            (0, true) => both(0x77337717, 0x010),
            (1, true) => both(0x77337717, 0),
            (2 | 4, true) => both(0x77337777, 0x010),
            (3, _) => {
                both(if five { 0x54337717 } else { 0x54337770 }, 0x010)?;
                self.w32m(ANTSEL_SW, 0x00000303, 0x1)
            }
            (4, false) => both(0x77777777, 0x001),
            (5, _) => {
                self.w8(RFE_PINMUX[0] + 2, if five { 0x33 } else { 0x77 })?;
                self.w32(RFE_PINMUX[1], if five { 0x77337777 } else { 0x77777777 })?;
                if five {
                    self.set8(RFE_INV[0] + 3, 1)?;
                } else {
                    self.clr8(RFE_INV[0] + 3, 1)?;
                }
                self.w32m(RFE_INV[1], RFE_INV_MASK, if five { 0x010 } else { 0 })
            }
            (6, _) => {
                let pinmux = if five { 0x07737717 } else { 0x07772770 };
                for p in 0..2 {
                    self.w32(RFE_PINMUX[p], pinmux)?;
                    self.w32(RFE_INV[p], 0x77)?;
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// `rtw88xxa_switch_band` for the 8812A, 2T2R.
    fn switch_band(&self, five: bool) -> R {
        if five {
            self.set8(CCK_CHECK, 0x80)?;
            for _ in 0..50 {
                if self.r16(TXPKT_EMPTY)? & 0x30 == 0x30 {
                    break;
                }
                sleep(Duration::from_micros(50));
            }
        }
        self.set32(RXPSEL, 0x30000000)?;
        self.w32m(BWINDICATION, 0x3, if five { 0x2 } else { 0x1 })?;
        self.w32m(PDMFTH, 0x3e000, if five { 0x15 } else { 0x17 })?;
        self.w32m(PDMFTH, 0xe, 0x04)?;
        self.w32m(CCASEL, 0x3, five as u32)?;
        self.rfe(five)?;
        self.w32m(TXPSEL, 0xf0, if five { 0 } else { 1 })?;
        self.w32m(CCK_RX, 0x0f000000, if five { 0xf } else { 0x1 })?;
        // Basic rates: 6, 12, 24 Mbit/s, and 1, 2, 5.5, 11 Mbit/s on 2.4 GHz.
        self.w32m(RRSR, 0xfffff, if five { 0x150 } else { 0x15f })?;
        if !five {
            self.clr8(CCK_CHECK, 0x80)?;
        }
        let swing = if five { self.efuse.swing_5g } else { self.efuse.swing_2g };
        for (p, reg) in TXSCALE.iter().enumerate() {
            let s = [0x200, 0x16a, 0x101, 0x0b6][((swing >> (2 * p)) & 3) as usize];
            self.w32m(*reg, 0xffe00000, s)?;
        }
        Ok(())
    }

    /// `rtw88xxa_set_channel` for the 8812A, 2T2R, 20 MHz or 40 MHz with the primary channel below `center`.
    fn set_channel(&self, center: u8, wide: bool) -> R {
        let five = center > 14;
        let was_five = self.r8(CCK_CHECK)? & 0x80 != 0;
        if five != was_five {
            self.switch_band(five)?;
        }

        // rtw88xxa_switch_channel
        let fc_area = match center {
            36..=48 => 0x494,
            50..=64 => 0x453,
            100..=116 => 0x452,
            118.. => 0x412,
            _ => 0x96a,
        };
        self.w32m(CLKTRK, 0x1ffe0000, fc_area)?;
        let rf_mod_ag = match center {
            36..=64 => 0x101,
            100..=140 => 0x301,
            141.. => 0x501,
            _ => 0,
        };
        for path in 0..2 {
            self.write_rf(path, RF_CFGCH, 0x60000 | 0x10300, rf_mod_ag)?;
            self.fix_spur(center, wide)?;
            self.write_rf(path, RF_CFGCH, 0xff, center as u32)?;
        }

        // rtw88xxa_post_set_bw_mode
        let v = self.r16(WMAC_TRXPTCL_CTL)? & !0x180;
        self.w16(WMAC_TRXPTCL_CTL, if wide { v | 0x80 } else { v })?;
        let txsc = if wide { 2 } else { 0 };
        self.w8(DATA_SC, txsc)?;
        let reg_837 = self.r8(BWINDICATION + 3)?;
        if wide {
            self.w32m(ADCCLK, 0x003003c3, 0x00300201)?;
            self.w32m(ADC160, 1 << 30, 0)?;
            self.w32m(ADCCLK, 0x3c, txsc as u32)?;
            self.w32m(CCA2ND, 0xf0000000, txsc as u32)?;
            self.w32m(L1PKTH, 0x03c00000, if reg_837 & 0x4 != 0 { 6 } else { 7 })?;
            self.clr32(RXSB, 1 << 4)?;
        } else {
            self.w32m(ADCCLK, 0x003003c3, 0x00300200)?;
            self.w32m(ADC160, 1 << 30, 0)?;
            self.w32m(L1PKTH, 0x03c00000, 7)?;
        }
        self.fix_spur(center, wide)?;
        for path in 0..2 {
            self.write_rf(path, RF_CFGCH, 0xc00, if wide { 1 } else { 3 })?;
        }

        // The gain tables of rtw8812a_phy_calibration; the IQ calibration is not ported.
        match center {
            36..=64 => self.load(tables::AGC_DIFF_LB, |addr, data| self.w32(addr as u16, data)),
            100.. => self.load(tables::AGC_DIFF_HB, |addr, data| self.w32(addr as u16, data)),
            _ => Ok(()),
        }
    }

    /// `rtw8812a_phy_fix_spur`.
    fn fix_spur(&self, channel: u8, wide: bool) -> R {
        if self.cut == CUT_C {
            self.w32m(ADCCLK, 0xc00, if wide && channel == 11 { 0x3 } else { 0x2 })?;
            if !wide && (channel == 13 || channel == 14) {
                self.w32m(ADCCLK, 0x300, 0x3)?;
                self.w32m(ADC160, 1 << 30, 1)
            } else if wide && channel == 11 {
                self.w32m(ADC160, 1 << 30, 1)
            } else {
                self.w32m(ADCCLK, 0x300, 0x2)?;
                self.w32m(ADC160, 1 << 30, 0)
            }
        } else if !wide && (channel == 13 || channel == 14) {
            self.w32m(ADCCLK, 0x300, 0x3)
        } else if channel <= 14 {
            self.w32m(ADCCLK, 0x300, 0x2)
        } else {
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn descriptor(len: usize, crc_error: bool, info: u32, shift: u32) -> Vec<u8> {
        let w0 = len as u32 | ((crc_error as u32) << 14) | info << 16 | shift << 24 | ((info != 0) as u32) << 26;
        let mut d = vec![0; RX_DESC];
        d[..4].copy_from_slice(&w0.to_le_bytes());
        d
    }

    #[test]
    fn frames_of_an_aggregated_transfer() {
        let mut buf = Vec::new();
        // Frame 1: phy status (32 bytes), 10 bytes and FCS.
        buf.extend(descriptor(14, false, 4, 0));
        buf.extend([0xaa; 32]);
        buf.extend((0..14).map(|i| i as u8));
        buf.resize(buf.len().next_multiple_of(8), 0);
        // Frame 2: FCS error.
        buf.extend(descriptor(8, true, 0, 0));
        buf.extend([0xbb; 8]);
        // Frame 3: shift of 2 bytes, 5 bytes and FCS.
        buf.extend(descriptor(9, false, 0, 2));
        buf.extend([0, 0]);
        buf.extend([7; 9]);
        buf.resize(buf.len().next_multiple_of(8), 0);
        let mut got = Vec::new();
        frames(&buf, &mut |f, _| got.push(f.to_vec()));
        assert_eq!(got, vec![(0..10).collect::<Vec<u8>>(), vec![7; 5]]);
    }

    #[test]
    fn dig_steps_and_limits() {
        assert_eq!(dig(0x20, 0), 0x1e);
        assert_eq!(dig(DIG_MIN, 100), DIG_MIN);
        assert_eq!(dig(0x20, 3000), 0x20);
        assert_eq!(dig(0x20, 4500), 0x21);
        assert_eq!(dig(0x20, 6000), 0x22);
        assert_eq!(dig(DIG_MAX, 9000), DIG_MAX);
    }

    #[test]
    fn signal_from_the_phy_status() {
        let mut buf = descriptor(14, false, 4, 0);
        buf[12] = 0x0c; // MCS 0
        buf.extend([40, 52]); // gain of path A and B
        buf.extend([0; 13]);
        buf.extend([48, (-6i8) as u8]); // SNR of path A and B, 0.5 dB
        buf.extend([0; 15]);
        buf.extend([0; 14]);
        let mut got = Vec::new();
        frames(&buf, &mut |_, s| got.push(s));
        let rx = Rx {
            dbm: [40 - 110, 52 - 110],
            snr: [24, -3],
        };
        assert_eq!(got, vec![Some(rx)]);
        assert_eq!(rx.best_dbm(), 52 - 110);
        // A CCK rate has no OFDM report.
        buf[12] = 0x01;
        frames(&buf, &mut |_, s| got.push(s));
        assert_eq!(got[1], None);
    }

    #[test]
    fn a_cut_frame_ends_the_transfer() {
        let mut buf = descriptor(100, false, 0, 0);
        buf.extend([1; 20]);
        let mut n = 0;
        frames(&buf, &mut |_, _| n += 1);
        assert_eq!(n, 0);
    }

    #[test]
    fn logical_efuse_from_one_and_two_byte_headers() {
        // Block 1, word 0 only (1-byte header 0x1e), then block 0x10 word 1 (2-byte header).
        let phy = [0x1e, 0x11, 0x22, 0x0f, 0x2d, 0x33, 0x44, 0xff, 0xff];
        let map = logical_efuse(&phy);
        assert_eq!(map[8..10], [0x11, 0x22]);
        assert_eq!(map[(0x10 << 3) + 2..(0x10 << 3) + 4], [0x33, 0x44]);
        assert_eq!(map[0], 0xff);
    }

    #[test]
    fn tx_descriptor_fields_and_checksum() {
        let d = tx_descriptor(100, RATE_MCS0);
        let w = |i: usize| u32::from_le_bytes([d[4 * i], d[4 * i + 1], d[4 * i + 2], d[4 * i + 3]]);
        assert_eq!(w(0) & 0xffff, 100);
        assert_eq!((w(0) >> 16) & 0xff, 40);
        assert_eq!(w(0) & (1 << 24 | 1 << 26), 1 << 24 | 1 << 26);
        assert_eq!((w(1) >> 8) & 0x1f, 0x12);
        assert_eq!(w(4) & 0x7f, 0x0c);
        // The XOR of all 16 half-words, checksum included, is 0.
        let all = d[..32]
            .chunks(2)
            .fold(0u16, |a, h| a ^ u16::from_le_bytes([h[0], h[1]]));
        assert_eq!(all, 0);
    }

    #[test]
    fn efuse_of_an_unprogrammed_chip() {
        let e = Efuse::parse(&[0xff; 512]);
        assert_eq!((e.rfe_option, e.crystal_cap, e.phy_rfe()), (0, 0x20, 0));
    }

    #[test]
    fn rfe_option_from_amplifiers() {
        let mut map = [0xff; 512];
        map[0xca] = 0x80;
        map[0xbc] = 0x33;
        map[0xbd] = 0x88;
        map[0xbf] = 0x88;
        let e = Efuse::parse(&map);
        assert_eq!(e.rfe_option, 3);
        assert_eq!(e.phy_rfe(), 0xf);
    }
}
