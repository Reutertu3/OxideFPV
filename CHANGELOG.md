# Changelog

The release workflow puts the section of a version into its GitHub release. Write a new section before you tag a
release. The text follows ASD-STE100 (Simplified Technical English).

## [0.1.1] - 2026-12-10

### Interface

- Settings in tabs: Link, Video, Display, Alarms, Uplink, About. Only the content of a tab scrolls.
- The bar can be at the top, at the left, at the right, or on both sides (link values left, video values and
  buttons right).
- Three bar modes: Auto-hide (as before), Always over the video, or Beside the video. Beside gives the bar its own
  space and the video fits into the rest of the screen; side bars use the black areas beside a 16:9 picture on a
  wide phone.
- The mini values (signal, loss, rate, latency while the bar is hidden) go to a corner of your choice, or off.
  In a bottom corner, the OSD block of that corner goes up above them.
- The OSD stays out of the bars, and on the picture when the bars are beside it.
- After Back closes the settings, an auto-hide bar stays for 5 s.

### Compatibility

- Settings of 0.1.0 are kept. A bar that did not hide in 0.1.0 is now "Always".

## [0.1.0] - 2026-12-10

First prototype. The link with a real adapter and camera is not tested yet; refer to "Tests" below.

### Link

- Built-in driver for RTL8812AU adapters on USB OTG (port of rtw88, from OxideGroundControl). No root, no kernel
  driver.
- WFB-ng receive: session key (`gs.key`, OpenIPC default or your own), decryption, forward error correction.
- Channels 1 to 13 and 36 to 177, 20 MHz or 40 MHz.
- RTP video on UDP port 5600 and MAVLink on UDP port 14550, for a camera on the Wi-Fi network of the phone.
- Signal and SNR of the two antennas. The weaker antenna is shown in amber when it is more than 10 dB below.
- Channel survey: noise and traffic of each channel, and the channel of the camera.
- Adaptive link (off by default): each 100 ms the link score goes to `alink_drone` on the camera through the
  WFB-ng tunnel. The camera then selects its MCS, bitrate and FEC.
- Key frame requests to the camera through the adaptive link, after lost packets and when the decoder waits for a
  key frame.

### Video

- Hardware decode of H.264 and H.265 with MediaCodec, directly to the screen. Low-latency settings of Android and
  of Qualcomm and Samsung decoders.
- Snapdragon: the Qualcomm hardware decoder is selected by name, the low-latency variant first. The bar shows HW or
  SW.
- After lost packets: show the damaged pictures, or freeze on the last good picture until the next key frame.
- Recording of the received stream to MP4 in Movies/OxideFPV, without a new encode.

### Interface

- The design of OxideGroundControl (B612 font; dark, bright and glass themes), sized for touch.
- OSD from MAVLink (ArduPilot and PX4): horizon, flight mode, arm state, battery, altitude, speed, home distance,
  GPS, throttle, messages.
- Alarms for low signal, high loss and video lost: a warning on the video, a sound and a vibration.
- The bar hides during video; a tap shows it.

### Android

- Android 8.0 (API 26) and later, arm64-v8a and armeabi-v7a, 16 KiB page alignment.
- Foreground service and wake lock while the adapter is open: the link and a recording continue with the screen
  off.
- Sustained performance mode, low-latency Wi-Fi lock, and a warning when the phone is hot.

### Tests

- On the computer: WFB-ng (with frames of a reference transmitter), FEC, RTP, MAVLink (with frames of the
  `mavlink` crate), the driver parsers, the adaptive-link messages, the alarms and the channel ranking.
- In the Android emulator: UDP video (H.264, H.265), the OSD, recording, alarms, the loss modes and the
  interface.
- Not tested: reception and transmission with a real RTL8812AU adapter and an OpenIPC camera.
