# DESIGN.md — OxideFPV

OxideFPV uses the design of OxideGroundControl (OGC). Its `DESIGN.md` is the source of the palette, the type scale,
the radii and the rules. This file gives only the changes for a phone in landscape and for an interface over
video. The tokens are in `src/ui/theme.rs`.

The text follows ASD-STE100 (Simplified Technical English).

## Direction

- The video fills the screen. The interface floats above it on a transparent surface.
- Concept, palette, fonts (B612), radii and the three themes (dark, bright, glass) are the same as in OGC.
- The default theme is glass: it lets the video show through the bar.
- No idle movement. The only continuous movement is real data (horizon, values).

## Changes for touch

| Token | OGC | OxideFPV | Reason |
| --- | --- | --- | --- |
| `CONTROL_HEIGHT` | 28 | 40 | A finger needs 40 to 48 points. With the item spacing, a control has 44. |
| `ICON_BUTTON` | 24 | 40 | Same. The symbol is 16 × 16 in 2 pt lines. |
| `button_padding` | 12 × 4 | 16 × 8 | |
| `icon_width` (check box) | egui default | 22 | |
| Text selection | on | off | A long press must not select a label. |

New tokens:

| Token | Value | Usage |
| --- | --- | --- |
| `SETTINGS_WIDTH` | 560 | The settings panel, centred below the bar. Its content scrolls. |
| `LABEL_COLUMN` | 140 | The label keyline of the settings rows. |
| `OSD_TEXT` | 16 | OSD values. |
| `OSD_BIG` | 20, bold | Flight mode and arm state. |

## Layout

- **Top bar**, `BAR_HEIGHT` 48, across the full width (also below a display cutout). The content keeps out of the
  cutout. Left: state annunciator (VIDEO, LINK, NO SIGNAL, NO ADAPTER, …) and REC with the time. Right: Settings
  (menu symbol) and Record. Between them: the link and video readouts (caption above value), as many as the
  width takes, in this order: Signal, Loss, Rate, Video, Decode, FEC, Channel.
- **Bar position** (Settings, Display): Top, Left, Right or Both. **Bar** (behaviour): Auto-hide (the default) hides
  the bar 5 s after the last touch while video plays; a tap on the video shows or hides it; it stays while there is
  no video or the settings are open. Always keeps it over the video. Beside gives the bar its own space: the video
  surface fits into the rest of the screen, and nothing covers the picture.
- **Side bars** (`SIDE_BAR_MIN` 104 wide, in `src/ui/layout.rs`): they fill the black area beside the picture when
  it is wider (a 16:9 picture on a wider phone). Content from the top: the state annunciators (a word that is too
  wide goes on more lines), the readouts in a column (values on more lines: `A −62` / `B −65 dBm`), and Record and
  Settings at the bottom. With bars on both sides: link values on the left, video values, REC and the buttons on
  the right. 1 pt hairline on the edge to the video.
- **OSD area**: inside the safe area and not below a bar; with Beside also inside the picture. The horizon is at the
  centre of the picture.
- **Alarms**: ⚠ and the alarm word (LOW SIGNAL, HIGH LOSS, VIDEO LOST) in bold OSD text and the warning colour,
  centred below the flight mode. They show also when the bar is hidden.
- **Signal readout**: `A −62  B −65 dBm`. The stronger antenna has the colour of its signal band; the weaker one is
  `caution` when it is more than 10 dB below the stronger one.
- **Mini values**: when the bar is hidden, signal, loss, rate, latency, REC, FROZEN and the phone heat show as one
  line of OSD text in a corner (Settings, Display: Off, top left by default, top right, bottom left, bottom
  right), at the margin of the OSD blocks. In a bottom corner the OSD block of that corner goes up above them.
- **Waiting card**: centred, maximum 440 wide, when there is no video. Title, cause, the action (USB access), the
  UDP addresses of the phone, the channel and the key.
- **Settings panel**: `SETTINGS_WIDTH` 680 (less on a narrow screen), the full height of the safe area less `EDGE`,
  over the bar. Landscape phones have little height, so there is no title row: a rail on the left (`RAIL_WIDTH`
  112) holds Close at the top (the place of the Android back arrow) and the tabs below it: Link, Video, Display,
  Alarms, Uplink, About (`theme::nav_button`: no frame, `command_fill` when selected). A hairline separates the
  rail from the content, which scrolls with the full height of the panel. The panel keeps the last tab while the
  app runs. A tap outside the panel and Back close it.
- **OSD**: centre mark and horizon (4 points per degree of pitch, ±30°), mode and arm state centred below the bar,
  battery at the bottom left, position values at the bottom right, messages at the bottom centre for 10 s.

## Colour on the video

The OSD and the mini values are drawn directly on the video. They use white with a black edge (8 offsets of
1 point, black at 86 %), as the OSD of the camera does, and the dark-theme values of caution (#F0B24A) and warning
(#FF7370) in all themes: the background is video, not a theme surface.

Bands, as in OGC: signal good −77 dBm or more, weak to −87 dBm, bad below. Loss good 2 % or less, weak to 10 %,
bad above. A state never uses colour alone: annunciators have words, messages have ⚠ and a level word.
