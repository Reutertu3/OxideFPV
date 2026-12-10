<h1 align="center">OxideFPV</h1>

<p align="center">
  A native Android ground station for OpenIPC FPV cameras, written in Rust. A sister app of
  <a href="https://github.com/Reutertu3/oxidegroundcontrol">OxideGroundControl</a>.
</p>

> [!NOTE]
> OxideFPV is a first prototype (0.1.0). The link code and the parsers are tested on the computer; the app is
> tested in the Android emulator with UDP video. Reception with a real adapter and camera is not tested yet.

## What it does

OxideFPV does the work of `wfb_rx` of WFB-ng and of a low-latency video player on the phone. It does not need a
rooted phone, a kernel driver or wfb-ng.

1. An RTL8812AU Wi-Fi adapter on USB-OTG receives the WFB-ng frames of the camera in monitor mode. The USB driver
   is a Rust port of rtw88, from OxideGroundControl.
2. OxideFPV opens the session key of the camera (`gs.key`), decrypts the packets and puts lost packets back with
   forward error correction (FEC).
3. The RTP video (H.264 or H.265) goes to the hardware decoder (MediaCodec). The decoder renders into its own
   surface: the picture goes to the display without a copy.
4. The MAVLink telemetry of the camera (radio port 16) goes to the OSD: horizon, flight mode, battery, altitude,
   speed, home distance, satellites and the messages of the flight controller.

Without an adapter, OxideFPV receives RTP video on UDP port 5600 and MAVLink on UDP port 14550: for a camera on the
Wi-Fi network of the phone, or a ground station that forwards to it.

```mermaid
flowchart LR
    cam["OpenIPC camera<br/>majestic + wfb_tx"] -- "Wi-Fi, monitor mode" --> ad["RTL8812AU<br/>USB-OTG"]
    ad -- "usbfs fd from UsbManager" --> drv["rtl8812au<br/>Rust driver"]
    drv --> wfb["wfb<br/>session, decrypt, FEC"]
    wfb -- "port 0: RTP" --> rtp["rtp<br/>depacketizer"]
    wfb -- "port 16: MAVLink" --> osd["mavlink<br/>OSD values"]
    udp["UDP 5600 / 14550"] --> rtp
    udp --> osd
    rtp -- "access units" --> mc["MediaCodec<br/>to SurfaceView"]
    osd --> ui["egui overlay<br/>EGL surface"]
```

## Features

| | |
| --- | --- |
| **Link** | RTL8812AU (34 USB IDs of rtw88), channels 1–13 and 36–177, 20 or 40 MHz, live channel change. Default OpenIPC key or your `gs.key`. Signal, loss, FEC recovery and rate each second. |
| **Video** | Picture Fit, Fill or Stretch. H.264 and H.265, hardware decode (or the software decoder, for a phone with a faulty hardware decoder) with the low-latency settings of Android 11 and the vendor keys of Qualcomm and Samsung. On Snapdragon, the Qualcomm decoder is selected by name (the `low_latency` variant first, pictures out in decode order). The bar shows HW or SW. Decode latency is shown. A dropped picture makes the decoder wait for the next key frame, so there are no smeared pictures. |
| **Channel survey** | Settings, Link: the adapter listens on each channel for 250 ms and ranks them by noise (false alarms) and the traffic of other networks. It also finds the channel on which the camera sends. One push on "Use" selects a channel. The video stops for about 10 s. |
| **Adaptive link** | Settings, Adaptive link: each 100 ms the link score (signal and SNR of the stronger antenna, 1000 to 2000), the FEC recoveries and the losses go to `alink_drone` on the camera (OpenIPC adaptive-link, UDP 9999 through the WFB-ng tunnel, radio port 0xa0). The camera then selects its MCS, bitrate and FEC. The adapter transmits at MCS 0 with three copies of each message; the power is one index for all rates. Key frames: when the video starts, after lost packets and when the decoder waits for a key frame, the camera is asked for one at once (a new request code in the next 20 messages, at most each 500 ms), so a broken picture does not wait for the next scheduled key frame. |
| **Antennas and alarms** | Signal and SNR of both antennas of the adapter; the weaker one in amber when it is more than 10 dB below. Alarms for low signal, high loss and video lost: sound (alarm volume), vibration and an annunciator on the video. Limits in Settings, Alarms. |
| **Lost packets** | Settings, Display: show the damaged pictures until the next key frame (motion with smears), or freeze on the last good picture (FROZEN on the video). The RTP sequence tells which pictures are damaged. |
| **Robustness** | A foreground service with a wake lock while the adapter is open (link, alarms and recording continue with the screen off). Sustained performance mode (constant clocks over a long flight). A low-latency Wi-Fi lock for UDP video. PHONE HOT / PHONE OVERHEATING from the thermal status of Android. 16 USB transfers of 32 KiB in flight. |
| **OSD** | MAVLink 1 and 2 from ArduPilot and PX4: horizon, mode, armed state, battery, altitude, speed, home distance, GPS, throttle, messages. |
| **Recording** | The received stream to MP4, without a new encode, in Movies/OxideFPV or a folder of your choice. By hand, or automatically while the flight controller is armed. |
| **Interface** | The design of OxideGroundControl (B612 font, dark, bright and glass themes), sized for touch. The bar can be at the top, at the left, at the right or on both sides, over the video (hidden during video, or always) or beside it (the video fits into the rest of the screen, which uses the black areas beside a 16:9 picture). Settings in tabs. |

## Performance

- The video goes from MediaCodec straight to a `SurfaceView`. The app does not draw the video with the GPU, and
  the display compositor can show it as an overlay plane.
- The interface is on a separate transparent surface. It draws only when something changes, at 30 Hz at most for
  telemetry. With the bar hidden and no telemetry, it draws nothing.
- The receive thread, the decode input and the decode output run at an urgent-display priority. The decoder
  output thread releases each picture as soon as it is decoded.
- FEC uses a 64 KiB GF(2⁸) product table: one table lookup per byte.
- The library is pure Rust: no C++ runtime, no FFmpeg. The release APK is about 8.6 MB for arm64-v8a and
  armeabi-v7a.

## Not done yet

| Item | Note |
| --- | --- |
| RTL8812EU, RTL8731BU | The driver operates only the RTL8812AU. OxideFPV tells when another Realtek adapter is connected. |
| IP tunnel | Only the adaptive-link messages go up. There is no general IP tunnel to the camera (web interface, SSH). |
| APFPV mode | The driver can transmit now, but the 802.11 station of APFPV (association, ARP) is not done. |
| Transmit power tables | The uplink uses one power index for all rates; the per-channel efuse tables of rtw88 are not ported. |
| Audio | The Opus stream of majestic is not played. |
| MSP OSD | The telemetry of msposd (MSP) is detected but not shown. |
| Hardware test | Real adapter and camera. |

## Build

Requirements: Rust (rustup), the Android SDK with build-tools and a platform, the NDK and a JDK 17. Gradle is not
used.

```sh
rustup target add aarch64-linux-android armv7-linux-androideabi
./build.sh                  # release APK: target/apk/OxideFPV.apk
./build.sh --install        # and install it with adb
./build.sh --emulator       # x86_64 APK for the Android emulator
cargo test                  # the link, the parsers and the settings, on the computer
```

Releases: write the section of the version in `CHANGELOG.md` and set the version in `Cargo.toml`, then push a tag
`v` + version (for example `git tag v0.1.0 && git push origin v0.1.0`), or make a new release with that tag on
GitHub. GitHub Actions (`.github/workflows/build.yml`) then checks the code, builds the APK and attaches it to the
release. The workflow runs only for release tags. To sign all releases with the same key, so that each one installs
as an update, set the repository secrets `KEYSTORE_BASE64` (`base64 -w0 release.keystore`), `KEYSTORE_PASSWORD`,
`KEY_ALIAS` and optionally `KEY_PASSWORD`.

`build.sh` finds the SDK in `~/Android/Sdk` and the JDK in `~/.local/opt/jdk-17*`. `ANDROID_HOME`,
`ANDROID_NDK_HOME` and `JAVA_HOME` select others. It signs with `~/.android/debug.keystore`;
`OXIDEFPV_KEYSTORE` and `OXIDEFPV_KEYSTORE_PASS` select a release key.

## Use

A Wi-Fi adapter takes much current, mostly when it transmits. If the adapter stops or the phone disconnects it,
connect it through a powered USB OTG hub.

1. Install the APK. Connect the adapter with a USB-OTG cable. Android asks to open OxideFPV: push OK.
2. Push the menu button (top right). Set the channel and the width of the camera (OpenIPC default: 161, 20 MHz).
3. If the camera does not use the default key, push "Load gs.key…" and select the `gs.key` that pairs with the
   `drone.key` of the camera.
4. To use telemetry for the OSD, set `router: mavfwd` in `/etc/wfb.yaml` of the camera. msposd (the default)
   sends MSP.

## Source

| Path | Content |
| --- | --- |
| `src/wfb.rs` | WFB-ng receive: session, ChaCha20-Poly1305, Reed-Solomon FEC (from OxideGroundControl) |
| `src/rtl8812au/` | RTL8812AU driver, port of rtw88 (BSD-3-Clause, from OxideGroundControl) |
| `src/rtp.rs` | RTP depacketizer for H.264 and H.265 (from OxideGroundControl) |
| `src/h26x.rs` | NAL units, key frames, parameter sets for MediaCodec |
| `src/mavlink.rs` | MAVLink parser and the OSD values |
| `src/link.rs` | Receive threads: adapter and UDP |
| `src/app.rs`, `src/settings.rs` | Shared state and settings |
| `src/ui/` | The interface (egui) and the design tokens |
| `src/android/` | JNI, MediaCodec decoder, MP4 recorder, EGL and egui renderer |
| `android/` | Java activity, manifest and resources |

## Licence

Apache 2.0 or GPL v3, as OxideGroundControl. The RTL8812AU driver is a port of rtw88 (BSD-3-Clause,
`src/rtl8812au/LICENSE-BSD`). The firmware is from linux-firmware (`assets/LICENCE.rtlwifi_firmware.txt`). The
B612 fonts have the SIL Open Font License.

OxideFPV is a clean-room implementation: it has the features of [PixelPilot](https://github.com/OpenIPC/PixelPilot)
as its model, but no code of PixelPilot.
