# AGENTS.md

Instructions for AI coding agents that work on OxideFPV. The text follows ASD-STE100 (Simplified Technical English).

## Before you change the code

1. Read [README.md](README.md).
2. Before UI work, read [DESIGN.md](DESIGN.md) and the `DESIGN.md` of OxideGroundControl. Use the tokens of
   `src/ui/theme.rs`. Add a missing value to DESIGN.md and to `theme.rs` in the same change.

## Rules

- Write all documentation in ASD-STE100 style.
- Format with `cargo fmt` (120 columns). Keep `cargo clippy --all-targets` and
  `cargo clippy --target aarch64-linux-android` free of warnings.
- Add a test for each protocol or parser change. Platform-neutral code (`src/` without `src/android/`) must build
  and test on the computer.
- Write comments only for intent that the code cannot show.
- Do not use `unwrap` on data from the radio, the network or a file.
- Clean room: do not copy code from PixelPilot, devourer, wfb-ng or LiveVideo10ms. Code from OxideGroundControl is
  allowed (same licences). rtw88 code is BSD-3-Clause.
- Each JNI function in `src/android/mod.rs` has a `native` declaration in `Native.java`, and each static method of
  `Native.java` that Rust calls keeps its name and signature.
- The video surface belongs to MediaCodec only. The interface draws on the overlay surface only.

## Build and test

```sh
cargo test && cargo clippy --all-targets
./build.sh --debug --install     # arm64 debug APK to a connected phone
./build.sh --emulator --install  # x86_64 APK to the emulator
adb logcat -s oxidefpv           # the log of the Rust code
```

UDP test stream into the emulator: `adb emu redir add udp:5600:5600`, then on the computer
`testing/stream.sh` (H.264) or `testing/stream.sh h265`.
