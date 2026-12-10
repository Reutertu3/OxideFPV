//! The interface over the video: the top bar with the link values, the OSD, the settings and the state of the link
//! when there is no video. It draws on a transparent surface above the video surface.

pub mod layout;
pub mod theme;

use std::time::{Duration, Instant};

use egui::{
    Align, Align2, Color32, FontId, Id, LayerId, Layout, Order, Painter, Pos2, Rect, RichText, Stroke, pos2, vec2,
};

use crate::app::{Action, Adapter, Shared, Status};
use crate::mavlink::{Severity, Telemetry};
use crate::rtp::Codec;
use crate::settings::{BarMode, BarPosition, CHANNELS, Corner, DecoderChoice, Scale, Settings, frequency_mhz};
use layout::Edge;
use theme::{Icon, Look};

/// Without a touch, the bar goes away after this time while video plays.
const BAR_TIME: Duration = Duration::from_secs(5);
/// Video counts as playing while the last picture is this new.
const PLAYING: Duration = Duration::from_millis(1500);
const MESSAGE_TIME: Duration = Duration::from_secs(10);
/// The weaker antenna is shown in caution when it is this many dB below the stronger one.
const ANTENNA_IMBALANCE: i8 = 10;

pub struct Interface {
    alarms: crate::alarm::Monitor,
    /// The arm state of the last frame, and a recording that "when armed" started.
    was_armed: bool,
    auto_recording: bool,
    settings_open: bool,
    tab: Tab,
    bar_until: Option<Instant>,
    look: Option<Look>,
    /// The video area that Java has, in pixels.
    video_area: Option<([i32; 4], u8)>,
    addresses: (Instant, Vec<String>),
}

impl Default for Interface {
    fn default() -> Self {
        Self {
            alarms: crate::alarm::Monitor::default(),
            was_armed: false,
            auto_recording: false,
            settings_open: false,
            tab: Tab::default(),
            bar_until: Some(Instant::now() + BAR_TIME),
            look: None,
            video_area: None,
            addresses: (Instant::now() - Duration::from_secs(60), Vec::new()),
        }
    }
}

impl Interface {
    /// The back key closes the settings. Returns false when there was nothing to close.
    pub fn back(&mut self) -> bool {
        // The bar stays for its time after the settings close, as after a touch.
        self.bar_until = Some(Instant::now() + BAR_TIME);
        std::mem::take(&mut self.settings_open)
    }

    /// One frame of the interface.
    pub fn show(&mut self, ctx: &egui::Context, shared: &Shared) -> Vec<Action> {
        let mut actions = Vec::new();
        let mut settings = shared.settings();
        if self.look != Some(settings.look) {
            if self.look.is_none() {
                theme::install(ctx, settings.look);
            } else {
                theme::set_look(ctx, settings.look);
            }
            self.look = Some(settings.look);
        }
        // A copy: the link threads must not wait for the interface.
        let status = shared.status().clone();
        let now = Instant::now();
        let playing = status.video.last_frame.is_some_and(|t| now - t < PLAYING);
        // Recording when armed. A recording that the pilot stopped by hand stays stopped until the next arming.
        let armed = status.telemetry.armed == Some(true);
        if settings.record_when_armed && armed != self.was_armed {
            if armed && status.recording.is_none() {
                actions.push(Action::ToggleRecording);
                self.auto_recording = true;
            } else if !armed && self.auto_recording && status.recording.is_some() {
                actions.push(Action::ToggleRecording);
                self.auto_recording = false;
            }
        }
        if status.recording.is_none() && !armed {
            self.auto_recording = false;
        }
        self.was_armed = armed;

        let (full, safe) = (ctx.viewport_rect(), ctx.content_rect());
        let auto = settings.bar_mode == BarMode::AutoHide;
        let bar_visible = !auto || !playing || self.settings_open || self.bar_until.is_some_and(|t| now < t);
        let aspect = if status.video.width > 0 && status.video.height > 0 {
            status.video.width as f32 / status.video.height as f32
        } else {
            16.0 / 9.0
        };
        let scr = layout::layout(
            full,
            safe,
            settings.bar_position,
            settings.bar_mode,
            bar_visible,
            aspect,
            settings.scale,
        );

        // The video surface fits into its area (Java places it); in pixels.
        let ppp = ctx.pixels_per_point();
        let a = scr.video_area;
        let area = [a.left(), a.top(), a.right(), a.bottom()].map(|v| (v * ppp).round() as i32);
        let scale = settings.scale as u8;
        if self.video_area != Some((area, scale)) {
            self.video_area = Some((area, scale));
            actions.push(Action::VideoArea(area, scale));
        }

        // A tap on the video shows or hides a bar that hides itself, and closes the settings.
        let background = egui::Area::new(Id::unique("video_tap"))
            .order(Order::Background)
            .fixed_pos(full.min)
            .show(ctx, |ui| ui.allocate_response(full.size(), egui::Sense::click()))
            .inner;
        if background.clicked() {
            self.bar_until = if bar_visible && playing {
                None
            } else {
                Some(now + BAR_TIME)
            };
            if self.settings_open {
                self.settings_open = false;
                self.bar_until = Some(now + BAR_TIME);
            }
        }

        let both = settings.bar_position == BarPosition::Both;
        for &(edge, rect) in &scr.bars {
            match edge {
                Edge::Top => self.top_bar(ctx, rect, &status, &settings, &mut actions),
                Edge::Left => self.side_bar(
                    ctx,
                    rect,
                    if both { Part::Link } else { Part::All },
                    &status,
                    &settings,
                    &mut actions,
                ),
                Edge::Right => self.side_bar(
                    ctx,
                    rect,
                    if both { Part::Video } else { Part::All },
                    &status,
                    &settings,
                    &mut actions,
                ),
            }
        }
        let touched = ctx.input(|i| {
            i.pointer.any_down()
                && i.pointer
                    .interact_pos()
                    .is_some_and(|p| scr.bars.iter().any(|(_, r)| r.contains(p)))
        });
        if touched {
            self.bar_until = Some(now + BAR_TIME);
        }
        if let Some(t) = self.bar_until
            && t > now
            && playing
            && auto
        {
            ctx.request_repaint_after(t - now);
        }

        let painter = ctx.layer_painter(LayerId::new(Order::Background, Id::unique("osd")));
        // The mini values first: the OSD block in the same bottom corner goes up above them.
        let mini = if bar_visible || settings.mini_corner == Corner::Off {
            None
        } else {
            Some(mini_stats(&painter, scr.osd, settings.mini_corner, &status))
        };
        let lift = |corner: Corner| match mini {
            Some(r) if settings.mini_corner == corner => r.height() + theme::SPACE_2,
            _ => 0.0,
        };
        if settings.show_osd {
            let lifts = [lift(Corner::BottomLeft), lift(Corner::BottomRight)];
            osd(&painter, scr.osd, lifts, scr.picture.center(), &status.telemetry, now);
        }
        messages(&painter, scr.osd, &status.telemetry, now, ctx);

        let (active, sound) = self.alarms.check(&status, &settings, now);
        let mut y = scr.osd.top()
            + if status.telemetry.mode.is_some() && settings.show_osd {
                30.0
            } else {
                0.0
            };
        for alarm in active {
            let r = osd_text(
                &painter,
                pos2(scr.osd.center().x, y),
                Align2::CENTER_TOP,
                &format!("⚠ {}", alarm.word()),
                theme::bold(theme::OSD_BIG),
                theme::DARK.warning,
            );
            y = r.bottom() + 2.0;
        }
        if sound && (settings.alarm_sound || settings.alarm_vibrate) {
            actions.push(Action::Alarm {
                sound: settings.alarm_sound,
                vibrate: settings.alarm_vibrate,
            });
        }
        if let Some(d) = self.alarms.next_check(&status, now) {
            ctx.request_repaint_after(d);
        }

        if !playing && !self.settings_open {
            self.waiting(ctx, scr.video_area.center(), &status, &settings, &mut actions);
        }
        if self.settings_open && self.settings(ctx, shared, &status, &mut settings, &mut actions) {
            shared.set_settings(settings);
            actions.push(Action::SettingsChanged);
        }
        if status.recording.is_some() {
            ctx.request_repaint_after(Duration::from_millis(500));
        }
        actions
    }

    /// The bar across the top edge. `rect` goes to the screen edges; the content keeps out of the cutout.
    fn top_bar(&mut self, ctx: &egui::Context, rect: Rect, s: &Status, settings: &Settings, actions: &mut Vec<Action>) {
        let safe = ctx.content_rect();
        bar_area(ctx, "top_bar", rect, |ui| {
            ui.painter().rect_filled(rect, 0.0, theme::surface());
            ui.painter()
                .hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1.0, theme::hairline()));
            let inner = Rect::from_min_max(
                pos2(safe.left() + theme::SPACE_4, safe.top()),
                pos2(safe.right() - theme::SPACE_4, rect.bottom()),
            );
            ui.scope_builder(
                egui::UiBuilder::new()
                    .max_rect(inner)
                    .layout(Layout::left_to_right(Align::Center)),
                |ui| {
                    ui.spacing_mut().item_spacing.x = theme::SPACE_4;
                    for (word, color) in chips(s, Part::All) {
                        theme::chip(ui, &word, color);
                    }
                    // Right side first, so the readouts take what is left.
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = theme::SPACE_1;
                        self.buttons(ui, s, actions);
                        ui.add_space(theme::SPACE_3);
                        if settings.show_stats {
                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                ui.spacing_mut().item_spacing.x = theme::SPACE_4;
                                readouts_across(ui, &items(s, settings, false));
                            });
                        }
                    });
                },
            );
        });
    }

    /// A bar along the left or the right edge: the chips at the top, the readouts below them, the buttons at the
    /// bottom. With bars on both sides, `part` selects the half of the content.
    fn side_bar(
        &mut self,
        ctx: &egui::Context,
        rect: Rect,
        part: Part,
        s: &Status,
        settings: &Settings,
        actions: &mut Vec<Action>,
    ) {
        let safe = ctx.content_rect();
        let id = if rect.left() <= safe.left() {
            "left_bar"
        } else {
            "right_bar"
        };
        bar_area(ctx, id, rect, |ui| {
            ui.painter().rect_filled(rect, 0.0, theme::surface());
            let x = if id == "left_bar" {
                rect.right() - 0.5
            } else {
                rect.left() + 0.5
            };
            ui.painter()
                .vline(x, rect.y_range(), Stroke::new(1.0, theme::hairline()));
            let inner = Rect::from_min_max(
                pos2(rect.left().max(safe.left()), safe.top()),
                pos2(rect.right().min(safe.right()), safe.bottom()),
            )
            .shrink2(vec2(theme::SPACE_2, theme::SPACE_3));
            ui.scope_builder(
                egui::UiBuilder::new()
                    .max_rect(inner)
                    .layout(Layout::top_down(Align::Min)),
                |ui| {
                    ui.spacing_mut().item_spacing.y = theme::SPACE_2;
                    for (word, color) in chips(s, part) {
                        theme::chip_fitted(ui, &word, color, inner.width());
                    }
                    let buttons = part != Part::Link;
                    let reserve = if buttons {
                        theme::ICON_BUTTON + theme::SPACE_2
                    } else {
                        0.0
                    };
                    if settings.show_stats {
                        let list: Vec<Item> = items(s, settings, true)
                            .into_iter()
                            .filter(|i| part == Part::All || (i.group == Group::Link) == (part == Part::Link))
                            .collect();
                        readouts_down(ui, &list, ui.available_height() - reserve);
                    }
                    if buttons {
                        ui.with_layout(Layout::bottom_up(Align::Center), |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = theme::SPACE_1;
                                self.buttons(ui, s, actions);
                            });
                        });
                    }
                },
            );
        });
    }

    /// Settings and Record (in a right-to-left row: Settings first).
    fn buttons(&mut self, ui: &mut egui::Ui, s: &Status, actions: &mut Vec<Action>) {
        let menu = |ui: &mut egui::Ui, this: &mut Self| {
            if theme::icon_button(ui, Icon::Menu, "Settings", None).clicked() {
                this.settings_open = !this.settings_open;
            }
        };
        let record = |ui: &mut egui::Ui, actions: &mut Vec<Action>| {
            let (icon, name) = if s.recording.is_some() {
                (Icon::Stop, "Stop recording")
            } else {
                (Icon::Record, "Record")
            };
            let playing = s.video.last_frame.is_some_and(|t| t.elapsed() < PLAYING);
            if ui
                .add_enabled_ui(playing || s.recording.is_some(), |ui| {
                    theme::icon_button(ui, icon, name, Some(theme::warning()))
                })
                .inner
                .clicked()
            {
                actions.push(Action::ToggleRecording);
            }
        };
        if ui.layout().main_dir() == egui::Direction::RightToLeft {
            menu(ui, self);
            record(ui, actions);
        } else {
            record(ui, actions);
            menu(ui, self);
        }
    }

    fn waiting(
        &mut self,
        ctx: &egui::Context,
        center: Pos2,
        s: &Status,
        settings: &Settings,
        actions: &mut Vec<Action>,
    ) {
        let (title, body): (&str, String) = match &s.adapter {
            Adapter::None => (
                "Connect the Wi-Fi adapter",
                "Connect an RTL8812AU adapter with a USB OTG cable, then permit OxideFPV to use it.".into(),
            ),
            Adapter::Permission => (
                "Permit USB access",
                "Android asks if OxideFPV may use the adapter. Push OK in that dialog.".into(),
            ),
            Adapter::Unsupported(name) => (
                "Adapter not supported",
                format!("{name}: the driver of OxideFPV operates RTL8812AU adapters only."),
            ),
            Adapter::Starting(name) => ("Starting the adapter", format!("{name}: firmware and radio setup.")),
            Adapter::Running(_) => (
                "Waiting for video",
                s.link_message.clone().unwrap_or_else(|| {
                    if s.wfb.frames > 0 {
                        "The link is open. Waiting for a key frame of the camera.".into()
                    } else {
                        "Waiting for the camera.".into()
                    }
                }),
            ),
            Adapter::Failed(e) => (
                "The adapter stopped",
                format!(
                    "{e} Disconnect the adapter and connect it again. If it stops again, use a powered USB hub: the \
                     adapter can take more current than the phone gives."
                ),
            ),
        };
        if now_minus(self.addresses.0) > Duration::from_secs(5) {
            self.addresses = (Instant::now(), crate::link::local_addresses());
        }
        ctx.request_repaint_after(Duration::from_secs(5));
        egui::Area::new(Id::unique("waiting"))
            .order(Order::Middle)
            .pivot(Align2::CENTER_CENTER)
            .fixed_pos(center)
            .show(ctx, |ui| {
                theme::panel().show(ui, |ui| {
                    ui.set_max_width(440.0);
                    theme::title(ui, title);
                    ui.add_space(theme::SPACE_1);
                    ui.label(&body);
                    if matches!(s.adapter, Adapter::Permission | Adapter::None)
                        && ui.button("Ask for USB access").clicked()
                    {
                        actions.push(Action::RequestUsb);
                    }
                    if let Some(e) = &s.key_error {
                        ui.label(RichText::new(format!("⚠ {e}")).color(theme::warning()));
                    }
                    if s.telemetry_not_mavlink {
                        ui.label(theme::caption(
                            "The telemetry of the camera is not MAVLink (msposd): no OSD values.",
                        ));
                    }
                    ui.add_space(theme::SPACE_3);
                    let hint = if self.addresses.1.is_empty() {
                        format!(
                            "Or send RTP video (H.264, H.265) to UDP port {} of this phone.",
                            settings.udp_port
                        )
                    } else {
                        let urls: Vec<String> = self
                            .addresses
                            .1
                            .iter()
                            .map(|a| format!("udp://{a}:{}", settings.udp_port))
                            .collect();
                        format!("Or send RTP video (H.264, H.265) to {}.", urls.join(", "))
                    };
                    ui.label(theme::caption(hint));
                    ui.label(theme::caption(format!(
                        "Channel {} ({} MHz), {} MHz wide, {}.",
                        settings.channel,
                        frequency_mhz(settings.channel),
                        if settings.wide { 40 } else { 20 },
                        if settings.custom_key {
                            "your gs.key"
                        } else {
                            "OpenIPC default key"
                        }
                    )));
                    if ui.button("Settings").clicked() {
                        self.settings_open = true;
                    }
                });
            });
    }

    /// The settings panel. Returns true when a setting changed.
    ///
    /// Landscape phones have little height: the panel takes the full height, and the close button and the tabs are
    /// a rail on the left, so the content of a tab has the full height of the panel to scroll.
    fn settings(
        &mut self,
        ctx: &egui::Context,
        shared: &Shared,
        s: &Status,
        settings: &mut Settings,
        actions: &mut Vec<Action>,
    ) -> bool {
        let safe = ctx.content_rect();
        let mut changed = false;
        let width = theme::SETTINGS_WIDTH.min(safe.width() - 2.0 * theme::EDGE);
        let height = safe.height() - 2.0 * theme::EDGE;
        let margin = theme::SPACE_3;
        egui::Area::new(Id::unique("settings"))
            .order(Order::Foreground)
            .fixed_pos(pos2(safe.center().x - width / 2.0, safe.top() + theme::EDGE))
            .show(ctx, |ui| {
                theme::panel()
                    .inner_margin(egui::Margin::same(margin as i8))
                    .show(ui, |ui| {
                        let inner = vec2(width - 2.0 * margin, height - 2.0 * margin);
                        ui.set_min_size(inner);
                        ui.set_max_size(inner);
                        ui.horizontal_top(|ui| {
                            ui.vertical(|ui| {
                                ui.set_width(theme::RAIL_WIDTH);
                                ui.spacing_mut().item_spacing.y = theme::SPACE_1;
                                if theme::icon_button(ui, Icon::Close, "Close", None).clicked() {
                                    self.settings_open = false;
                                }
                                ui.add_space(theme::SPACE_2);
                                for (tab, label) in TABS {
                                    if theme::nav_button(ui, self.tab == tab, label, theme::RAIL_WIDTH).clicked() {
                                        self.tab = tab;
                                    }
                                }
                            });
                            let x = ui.cursor().left() + theme::SPACE_1;
                            let top = ui.min_rect().top();
                            ui.painter()
                                .vline(x, top..=top + inner.y, Stroke::new(1.0, theme::hairline()));
                            ui.add_space(theme::SPACE_4);
                            let content_w = ui.available_width();
                            egui::ScrollArea::vertical()
                                .id_salt(("tab", self.tab as u8))
                                .max_height(inner.y)
                                .show(ui, |ui| {
                                    ui.vertical(|ui| {
                                        ui.set_width(content_w - theme::SPACE_2);
                                        changed |= settings_content(ui, self.tab, shared, s, settings, actions);
                                    });
                                });
                        });
                    });
            });
        changed
    }
}

fn now_minus(t: Instant) -> Duration {
    Instant::now().saturating_duration_since(t)
}

fn row(ui: &mut egui::Ui, label: &str, add: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(
            vec2(theme::LABEL_COLUMN, theme::CONTROL_HEIGHT),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.set_min_width(theme::LABEL_COLUMN);
                ui.label(label);
            },
        );
        add(ui);
    });
}

/// The tabs of the settings panel.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Tab {
    #[default]
    Link,
    Video,
    Display,
    Alarms,
    Uplink,
    About,
}

const TABS: [(Tab, &str); 6] = [
    (Tab::Link, "Link"),
    (Tab::Video, "Video"),
    (Tab::Display, "Display"),
    (Tab::Alarms, "Alarms"),
    (Tab::Uplink, "Uplink"),
    (Tab::About, "About"),
];

fn settings_content(
    ui: &mut egui::Ui,
    tab: Tab,
    shared: &Shared,
    s: &Status,
    settings: &mut Settings,
    actions: &mut Vec<Action>,
) -> bool {
    let before = settings.clone();
    match tab {
        Tab::Link => tab_link(ui, shared, s, settings, actions),
        Tab::Video => tab_video(ui, s, settings, actions),
        Tab::Display => tab_display(ui, settings),
        Tab::Alarms => tab_alarms(ui, settings),
        Tab::Uplink => tab_uplink(ui, s, settings),
        Tab::About => tab_about(ui, s),
    }
    *settings != before
}

fn tab_link(ui: &mut egui::Ui, shared: &Shared, s: &Status, settings: &mut Settings, actions: &mut Vec<Action>) {
    row(ui, "Channel", |ui| {
        egui::ComboBox::from_id_salt("channel")
            .width(200.0)
            .selected_text(format!(
                "{} · {} MHz",
                settings.channel,
                frequency_mhz(settings.channel)
            ))
            .show_ui(ui, |ui| {
                for &c in CHANNELS {
                    ui.selectable_value(&mut settings.channel, c, format!("{c} · {} MHz", frequency_mhz(c)));
                }
            });
    });
    survey_ui(ui, shared, s, settings);
    row(ui, "Width", |ui| {
        theme::segmented(ui, &mut settings.wide, &[(false, "20 MHz"), (true, "40 MHz")]);
    });
    row(ui, "Key", |ui| {
        ui.label(if settings.custom_key {
            "Your gs.key"
        } else {
            "OpenIPC default"
        });
    });
    ui.horizontal(|ui| {
        ui.add_space(theme::LABEL_COLUMN + theme::SPACE_2);
        if ui.button("Load gs.key…").clicked() {
            actions.push(Action::PickKey);
        }
        if settings.custom_key && ui.button("Use default").clicked() {
            actions.push(Action::UseDefaultKey);
        }
    });
    if let Some(e) = &s.key_error {
        ui.label(RichText::new(format!("⚠ {e}")).color(theme::warning()));
    }
    row(ui, "Adapter", |ui| {
        let text = match &s.adapter {
            Adapter::None => "Not connected".to_owned(),
            Adapter::Permission => "Waiting for USB permission".to_owned(),
            Adapter::Unsupported(n) => format!("{n} (not supported)"),
            Adapter::Starting(n) => format!("{n}, starting"),
            Adapter::Running(n) => n.clone(),
            Adapter::Failed(e) => format!("Stopped: {e}"),
        };
        ui.add(egui::Label::new(text).wrap());
    });
    if matches!(s.adapter, Adapter::None | Adapter::Permission | Adapter::Failed(_)) {
        ui.horizontal(|ui| {
            ui.add_space(theme::LABEL_COLUMN + theme::SPACE_2);
            if ui.button("Ask for USB access").clicked() {
                actions.push(Action::RequestUsb);
            }
        });
    }
}

fn tab_video(ui: &mut egui::Ui, s: &Status, settings: &mut Settings, actions: &mut Vec<Action>) {
    row(ui, "Picture", |ui| {
        theme::segmented(
            ui,
            &mut settings.scale,
            &[(Scale::Fit, "Fit"), (Scale::Fill, "Fill"), (Scale::Stretch, "Stretch")],
        );
    });
    ui.label(theme::caption(
        "Fit: the whole picture, with black bars beside it. Fill: no black bars, the picture is cut at two edges. \
         Stretch: no black bars and the whole picture, out of proportion.",
    ));
    row(ui, "Lost packets", |ui| {
        theme::segmented(
            ui,
            &mut settings.freeze_on_loss,
            &[(false, "Show picture"), (true, "Freeze")],
        );
    });
    ui.label(theme::caption(
        "Show picture: the damaged pictures until the next key frame (smears, but motion). Freeze: the last good \
         picture until the next key frame. A short key frame interval on the camera shortens both.",
    ));

    theme::section(ui, "Recording");
    row(ui, "Start", |ui| {
        theme::segmented(
            ui,
            &mut settings.record_when_armed,
            &[(false, "Manual"), (true, "When armed")],
        );
    });
    ui.label(theme::caption(
        "When armed: the recording starts when the flight controller arms and stops when it disarms (MAVLink \
         telemetry). The record button works in both modes.",
    ));
    row(ui, "Folder", |ui| {
        let name = if settings.record_folder.is_empty() {
            "Movies/OxideFPV"
        } else {
            settings.record_folder_name.as_str()
        };
        ui.add(egui::Label::new(name).wrap());
    });
    ui.horizontal(|ui| {
        ui.add_space(theme::LABEL_COLUMN + theme::SPACE_2);
        if ui.button("Select folder…").clicked() {
            actions.push(Action::PickRecordFolder);
        }
        if !settings.record_folder.is_empty() && ui.button("Movies/OxideFPV").clicked() {
            settings.record_folder.clear();
            settings.record_folder_name.clear();
        }
    });
    ui.label(theme::caption(
        "An MP4 file of the received stream, without a new encode, for each recording.",
    ));
    if let Some(last) = &s.last_recording {
        ui.label(theme::caption(format!("Last: {last}")));
    }

    theme::section(ui, "Decoding");
    row(ui, "Decoder", |ui| {
        theme::segmented(
            ui,
            &mut settings.decoder,
            &[
                (DecoderChoice::Automatic, "Automatic"),
                (DecoderChoice::Software, "Software"),
            ],
        );
    });
    ui.label(theme::caption(
        "Automatic: the hardware decoder (on Snapdragon the low-latency decoder of Qualcomm). Software: the decoder \
         of Android, slower and with more power; for a phone whose hardware decoder fails on the stream.",
    ));
    if let Some(name) = &s.video.decoder {
        ui.label(theme::caption(format!(
            "Decoder {name} ({})",
            if s.video.hardware { "hardware" } else { "software" }
        )));
    }
}

fn tab_display(ui: &mut egui::Ui, settings: &mut Settings) {
    row(ui, "Theme", |ui| {
        theme::segmented(
            ui,
            &mut settings.look,
            &[(Look::Dark, "Dark"), (Look::Bright, "Bright"), (Look::Glass, "Glass")],
        );
    });
    row(ui, "Size", |ui| {
        // The new size applies when the finger lifts: a size change under the finger would move the slider. The
        // value during the drag is kept in the egui memory.
        let id = ui.scope_id().with("ui_scale");
        let mut percent = ui
            .data(|d| d.get_temp::<f32>(id))
            .unwrap_or((settings.ui_scale * 100.0).round());
        let r = ui.add(egui::Slider::new(&mut percent, 75.0..=150.0).step_by(5.0).suffix(" %"));
        if r.dragged() {
            ui.data_mut(|d| d.insert_temp(id, percent));
        } else {
            ui.data_mut(|d| d.remove::<f32>(id));
            if r.drag_stopped() || r.changed() {
                settings.ui_scale = percent / 100.0;
            }
        }
    });
    ui.checkbox(&mut settings.show_stats, "Link and video values in the bar");
    row(ui, "Mini values", |ui| {
        egui::ComboBox::from_id_salt("mini_corner")
            .width(200.0)
            .selected_text(corner_name(settings.mini_corner))
            .show_ui(ui, |ui| {
                for c in [
                    Corner::Off,
                    Corner::TopLeft,
                    Corner::TopRight,
                    Corner::BottomLeft,
                    Corner::BottomRight,
                ] {
                    ui.selectable_value(&mut settings.mini_corner, c, corner_name(c));
                }
            });
    });
    ui.label(theme::caption(
        "Signal, loss, rate and latency in one line while the bar is hidden. Select the corner that the OSD of the \
         camera leaves free.",
    ));
    ui.checkbox(&mut settings.show_osd, "Flight values (MAVLink OSD)");
    theme::section(ui, "Bar");
    row(ui, "Position", |ui| {
        theme::segmented(
            ui,
            &mut settings.bar_position,
            &[
                (BarPosition::Top, "Top"),
                (BarPosition::Left, "Left"),
                (BarPosition::Right, "Right"),
                (BarPosition::Both, "Both"),
            ],
        );
    });
    row(ui, "Bar", |ui| {
        theme::segmented(
            ui,
            &mut settings.bar_mode,
            &[
                (BarMode::AutoHide, "Auto-hide"),
                (BarMode::Always, "Always"),
                (BarMode::Beside, "Beside"),
            ],
        );
    });
    ui.label(theme::caption(
        "Auto-hide: over the video, hidden 5 s after the last touch while video plays; a tap shows it. Always: \
         over the video. Beside: the bar has its own space and the video fits into the rest. Bars on both sides: \
         link values on the left, video values and the buttons on the right.",
    ));
}

fn tab_alarms(ui: &mut egui::Ui, settings: &mut Settings) {
    ui.horizontal(|ui| {
        ui.checkbox(&mut settings.alarm_sound, "Sound");
        ui.add_space(theme::SPACE_4);
        ui.checkbox(&mut settings.alarm_vibrate, "Vibration");
    });
    row(ui, "Low signal", |ui| {
        ui.add(egui::Slider::new(&mut settings.alarm_signal_dbm, -100..=-60).suffix(" dBm"));
    });
    row(ui, "High loss", |ui| {
        ui.add(egui::Slider::new(&mut settings.alarm_loss_percent, 0..=50).suffix(" %"));
    });
    ui.label(theme::caption(
        "Video lost sounds too. High loss 0 % turns that alarm off.",
    ));
}

fn tab_uplink(ui: &mut egui::Ui, s: &Status, settings: &mut Settings) {
    theme::section(ui, "Adaptive link");
    ui.checkbox(&mut settings.uplink, "Send the link quality to the camera");
    ui.label(theme::caption(
        "The camera then selects its MCS, bitrate and FEC from the link score (OpenIPC adaptive-link: alink_drone \
         and the WFB-ng tunnel on the camera). After lost packets and when the decoder waits for a key frame, the \
         camera is asked for one at once. The adapter transmits on the channel of the camera.",
    ));
    if settings.uplink {
        row(ui, "Uplink power", |ui| {
            ui.add(egui::Slider::new(&mut settings.uplink_power, 10..=63));
        });
        ui.label(theme::caption(
            "Power index in steps of about 0.5 dB, the same for all rates. Higher reaches farther and takes more \
             current from the phone.",
        ));
        let text = match (&s.uplink_error, s.uplink_score) {
            (Some(e), _) => RichText::new(format!("⚠ {e}")).color(theme::warning()),
            (None, Some(score)) => theme::caption(format!(
                "Score {score} · {} messages sent · {} key frame requests",
                s.uplink_sent, s.keyframe_requests
            )),
            (None, None) => theme::caption("Waits for the session of the camera."),
        };
        ui.label(text);
    }
}

fn tab_about(ui: &mut egui::Ui, s: &Status) {
    theme::section(ui, "Link values");
    let w = &s.wfb;
    ui.label(theme::caption(format!(
        "Frames {} · other {} · FEC recovered {} · lost {} · bad sessions {} · telemetry frames {} · MAVLink packets {} · decoder drops {} · damaged pictures {}",
        w.frames,
        w.other,
        w.recovered,
        w.lost,
        w.bad_sessions,
        w.telemetry_frames,
        s.telemetry.packets,
        s.video.dropped,
        s.video.damaged
    )));
    if let Some(a) = s.antennas {
        ui.label(theme::caption(format!(
            "Antenna A {} dBm, SNR {} dB · antenna B {} dBm, SNR {} dB",
            a.dbm[0], a.snr[0], a.dbm[1], a.snr[1]
        )));
    }
    if let Some(from) = &s.udp_from {
        ui.label(theme::caption(format!("UDP video from {from}")));
    }
    theme::section(ui, "About");
    ui.label(theme::caption(format!(
        "OxideFPV {} · Apache-2.0 or GPL-3.0 · RTL8812AU driver: port of rtw88 (BSD-3-Clause) · firmware: linux-firmware · B612 font (OFL)",
        env!("CARGO_PKG_VERSION")
    )));
}

/// The channel survey: start, progress and the ranked channels, each with a button to use it.
fn survey_ui(ui: &mut egui::Ui, shared: &Shared, s: &Status, settings: &mut Settings) {
    let running = s.survey.as_ref().is_some_and(|v| v.progress.is_some());
    if let Some((channel, i)) = s.survey.as_ref().and_then(|v| v.progress) {
        let total = crate::survey::Survey::total();
        ui.horizontal(|ui| {
            ui.add_space(theme::LABEL_COLUMN + theme::SPACE_2);
            ui.vertical(|ui| {
                ui.label(theme::caption(format!(
                    "Survey: channel {channel} ({} of {total})",
                    i + 1
                )));
                ui.add(
                    egui::ProgressBar::new(i as f32 / total as f32)
                        .desired_width(240.0)
                        .corner_radius(theme::RADIUS_CONTROL)
                        .fill(theme::command_fill()),
                );
            });
        });
        ui.ctx().request_repaint_after(Duration::from_millis(250));
        return;
    }
    if matches!(s.adapter, Adapter::Running(_)) && !running {
        ui.horizontal(|ui| {
            ui.add_space(theme::LABEL_COLUMN + theme::SPACE_2);
            if ui
                .button("Channel survey")
                .on_hover_text("Listens on each channel for a quarter second. The video stops for about 10 s.")
                .clicked()
            {
                shared.survey_request.store(true, std::sync::atomic::Ordering::Relaxed);
            }
            ui.label(theme::caption("Video stops ~10 s"));
        });
    }
    let Some(survey) = &s.survey else { return };
    if survey.results.is_empty() {
        return;
    }
    if let Some(c) = survey.camera_channel() {
        ui.label(RichText::new(format!("Camera found on channel {c}.")).color(theme::engaged()));
    }
    ui.label(theme::caption(
        "Quietest first. Noise: false alarms/s. Traffic: frames/s of other networks. Set the camera to the same channel.",
    ));
    egui::Grid::new("survey")
        .num_columns(5)
        .spacing([theme::SPACE_4, theme::SPACE_1])
        .show(ui, |ui| {
            for h in ["Channel", "Noise", "Traffic", "Strongest", ""] {
                ui.label(theme::caption(h));
            }
            ui.end_row();
            for r in survey.ranked().iter().take(8) {
                let mut name = format!("{} · {} MHz", r.channel, frequency_mhz(r.channel));
                if r.camera {
                    name += " · camera";
                }
                let color = if r.camera { theme::engaged() } else { theme::text() };
                ui.label(theme::data(name).color(color));
                ui.label(theme::data(format!("{:.0}", r.false_alarms_per_s)));
                ui.label(theme::data(format!("{:.0}", r.frames_per_s)));
                ui.label(theme::data(r.strongest_dbm.map_or("–".into(), |d| format!("{d} dBm"))));
                if settings.channel == r.channel {
                    ui.label(theme::caption("in use"));
                } else if ui.button("Use").clicked() {
                    settings.channel = r.channel;
                }
                ui.end_row();
            }
        });
}

fn corner_name(c: Corner) -> &'static str {
    match c {
        Corner::Off => "Off",
        Corner::TopLeft => "Top left",
        Corner::TopRight => "Top right",
        Corner::BottomLeft => "Bottom left",
        Corner::BottomRight => "Bottom right",
    }
}

fn state_chip(s: &Status) -> (&'static str, Color32) {
    let playing = s.video.last_frame.is_some_and(|t| t.elapsed() < PLAYING);
    match &s.adapter {
        _ if playing => ("VIDEO", theme::engaged()),
        Adapter::Running(_) if s.wfb.frames > 0 => ("LINK", theme::caution()),
        Adapter::Running(_) => ("NO SIGNAL", theme::caution()),
        Adapter::Starting(_) => ("STARTING", theme::muted()),
        Adapter::Failed(_) => ("ADAPTER FAILED", theme::warning()),
        Adapter::Unsupported(_) => ("UNSUPPORTED", theme::warning()),
        Adapter::Permission => ("USB PERMISSION", theme::caution()),
        Adapter::None => ("NO ADAPTER", theme::muted()),
    }
}

/// Signal band as in OxideGroundControl: good −77 dBm or more, weak to −87, bad below.
fn signal_color(dbm: i8) -> Color32 {
    match dbm {
        -77.. => theme::engaged(),
        -87..=-78 => theme::caution(),
        _ => theme::warning(),
    }
}

fn loss_color(loss: f32) -> Color32 {
    if loss <= 0.02 {
        theme::engaged()
    } else if loss <= 0.10 {
        theme::caution()
    } else {
        theme::warning()
    }
}

fn codec_name(c: Option<Codec>) -> &'static str {
    match c {
        Some(Codec::H264) => "H.264",
        Some(Codec::H265) => "H.265",
        None => "–",
    }
}

/// The parts of the content of the bars, for bars on both sides.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Part {
    All,
    Link,
    Video,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Group {
    Link,
    Video,
}

/// One readout: a caption above a value of one or more coloured parts.
struct Item {
    group: Group,
    caption: &'static str,
    parts: Vec<(String, Color32)>,
    /// The width that it takes in the top bar.
    width: f32,
}

impl Item {
    fn new(group: Group, caption: &'static str, width: f32, parts: Vec<(String, Color32)>) -> Self {
        Self {
            group,
            caption,
            parts,
            width,
        }
    }

    /// The height in a side bar: the caption and each line of the value.
    fn height(&self) -> f32 {
        let lines = 1 + self.parts.iter().map(|(t, _)| t.matches('\n').count()).sum::<usize>();
        theme::TYPE_CAPTION + 4.0 + lines as f32 * (theme::TYPE_DATA + 4.0) + theme::SPACE_2
    }
}

/// The state annunciators of a part: the link state on the left, the recording and the phone state on the right.
fn chips(s: &Status, part: Part) -> Vec<(String, Color32)> {
    let mut out = Vec::new();
    if part != Part::Video {
        let (word, color) = state_chip(s);
        out.push((word.to_owned(), color));
    }
    if part != Part::Link {
        if let Some(started) = s.recording {
            let t = started.elapsed().as_secs();
            out.push((format!("REC {:02}:{:02}", t / 60, t % 60), theme::warning()));
        }
        if let Some((word, critical)) = thermal(s) {
            out.push((
                word.to_owned(),
                if critical { theme::warning() } else { theme::caution() },
            ));
        }
    }
    out
}

/// The link and video values in order of importance. `narrow`: values on more lines, for a side bar.
fn items(s: &Status, settings: &Settings, narrow: bool) -> Vec<Item> {
    let adapter = matches!(s.adapter, Adapter::Running(_));
    let nl = if narrow { "\n" } else { " " };
    let mut list = Vec::new();
    if adapter {
        let parts = match (s.antennas, s.wfb.signal) {
            (Some(a), _) => {
                // Both antennas; the weaker one in caution when it is far below: a broken or badly placed antenna.
                let best = if a.dbm[0] >= a.dbm[1] { 0 } else { 1 };
                let color = |i: usize| {
                    if i == best {
                        signal_color(a.best_dbm())
                    } else if a.dbm[best] - a.dbm[i] > ANTENNA_IMBALANCE {
                        theme::caution()
                    } else {
                        theme::text()
                    }
                };
                let sep = if narrow { "\n" } else { "  " };
                vec![
                    (format!("A {}", a.dbm[0]), color(0)),
                    (format!("{sep}B {} dBm", a.dbm[1]), color(1)),
                ]
            }
            (None, Some(dbm)) => vec![(format!("{dbm} dBm"), signal_color(dbm))],
            (None, None) => vec![("–".to_owned(), theme::muted())],
        };
        list.push(Item::new(Group::Link, "Signal", 130.0, parts));
        if let Some(a) = s.antennas {
            let snr = format!("{} dB", a.snr[0].max(a.snr[1]));
            list.push(Item::new(Group::Link, "SNR", 70.0, vec![(snr, theme::text())]));
        }
        let loss = format!("{:.1} %", s.loss * 100.0);
        list.push(Item::new(Group::Link, "Loss", 64.0, vec![(loss, loss_color(s.loss))]));
    }
    let rate = format!("{:.1} Mbit/s", s.mbps);
    list.push(Item::new(Group::Link, "Rate", 86.0, vec![(rate, theme::text())]));
    let v = &s.video;
    let video = if v.width > 0 {
        format!(
            "{}{nl}{}×{}{nl}{:.0} fps",
            codec_name(v.codec),
            v.width,
            v.height,
            v.fps
        )
    } else {
        codec_name(v.codec).into()
    };
    list.push(Item::new(Group::Video, "Video", 150.0, vec![(video, theme::text())]));
    let kind = match &v.decoder {
        Some(_) if v.hardware => " · HW",
        Some(_) => " · SW",
        None => "",
    };
    // A software decoder is a caution: it is slower and uses more power.
    let color = if v.decoder.is_some() && !v.hardware {
        theme::caution()
    } else {
        theme::text()
    };
    list.push(Item::new(
        Group::Video,
        "Decode",
        96.0,
        vec![(format!("{:.0} ms{kind}", v.latency_ms), color)],
    ));
    if adapter
        && settings.uplink
        && let Some(score) = s.uplink_score
    {
        let color = if s.uplink_error.is_some() {
            theme::warning()
        } else {
            theme::text()
        };
        list.push(Item::new(Group::Link, "Score", 64.0, vec![(score.to_string(), color)]));
    }
    if adapter {
        list.push(Item::new(
            Group::Link,
            "FEC",
            48.0,
            vec![(s.recovered.to_string(), theme::text())],
        ));
        let channel = format!(
            "{}{} · {} MHz",
            settings.channel,
            if narrow { "\n" } else { "" },
            if settings.wide { 40 } else { 20 }
        );
        let channel = if narrow {
            channel.replace("\n · ", "\n")
        } else {
            channel
        };
        list.push(Item::new(Group::Link, "Channel", 90.0, vec![(channel, theme::text())]));
    }
    list
}

/// The readouts in a row, as many as the width takes, in order of importance.
fn readouts_across(ui: &mut egui::Ui, list: &[Item]) {
    let available = ui.available_width();
    let mut used = 0.0;
    for item in list {
        used += item.width;
        if used > available {
            break;
        }
        let parts: Vec<(&str, Color32)> = item.parts.iter().map(|(t, c)| (t.as_str(), *c)).collect();
        theme::readout_parts(ui, item.caption, &parts);
    }
}

/// The readouts in a column, as many as `height` takes, in order of importance.
fn readouts_down(ui: &mut egui::Ui, list: &[Item], height: f32) {
    let mut used = 0.0;
    for item in list {
        used += item.height();
        if used > height {
            break;
        }
        let parts: Vec<(&str, Color32)> = item.parts.iter().map(|(t, c)| (t.as_str(), *c)).collect();
        theme::readout_parts(ui, item.caption, &parts);
    }
}

/// An area for a bar: the fill goes to the screen edges, also below a cutout.
fn bar_area(ctx: &egui::Context, id: &str, rect: Rect, add: impl FnOnce(&mut egui::Ui)) {
    egui::Area::new(Id::unique(id))
        .order(Order::Middle)
        .constrain_to(ctx.viewport_rect())
        .fixed_pos(rect.min)
        .show(ctx, |ui| {
            ui.set_clip_rect(rect);
            add(ui);
        });
}

const OSD_WHITE: Color32 = Color32::WHITE;

/// Text with a black edge, legible on any video.
fn osd_text(p: &Painter, pos: Pos2, anchor: Align2, text: &str, font: FontId, color: Color32) -> egui::Rect {
    for (dx, dy) in [
        (-1.0, 0.0),
        (1.0, 0.0),
        (0.0, -1.0),
        (0.0, 1.0),
        (-1.0, -1.0),
        (1.0, 1.0),
        (-1.0, 1.0),
        (1.0, -1.0),
    ] {
        p.text(
            pos + vec2(dx, dy),
            anchor,
            text,
            font.clone(),
            Color32::from_black_alpha(220),
        );
    }
    p.text(pos, anchor, text, font, color)
}

fn osd_line(p: &Painter, a: Pos2, b: Pos2, color: Color32) {
    p.line_segment([a, b], Stroke::new(4.0, Color32::from_black_alpha(200)));
    p.line_segment([a, b], Stroke::new(2.0, color));
}

/// The flight values: horizon, mode, battery, position. Only the values that the telemetry gave.
/// `area`: where the texts go; `c`: the centre of the picture, for the horizon.
/// `lifts`: the space above the bottom of `area` that the mini values take, left and right.
fn osd(p: &Painter, area: Rect, lifts: [f32; 2], c: Pos2, t: &Telemetry, now: Instant) {
    let fresh = t.last.is_some_and(|l| now - l < Duration::from_secs(3));
    if t.last.is_none() {
        return;
    }
    let font = FontId::proportional(theme::OSD_TEXT);
    let big = theme::bold(theme::OSD_BIG);

    // Centre mark and horizon.
    osd_line(p, c - vec2(18.0, 0.0), c - vec2(6.0, 0.0), OSD_WHITE);
    osd_line(p, c + vec2(6.0, 0.0), c + vec2(18.0, 0.0), OSD_WHITE);
    if t.attitude && fresh {
        const PX_PER_DEG: f32 = 4.0;
        let pitch = t.pitch.to_degrees().clamp(-30.0, 30.0);
        let (sin, cos) = (-t.roll).sin_cos();
        let center = c + vec2(-sin, cos) * (pitch * PX_PER_DEG);
        let dir = vec2(cos, sin);
        for (from, to) in [(40.0, 130.0), (-130.0, -40.0)] {
            osd_line(p, center + dir * from, center + dir * to, OSD_WHITE);
        }
    }

    // Mode and arm state, centred at the top.
    let (cx, mut y) = (area.center().x, area.top());
    if let Some(mode) = &t.mode {
        let armed = match t.armed {
            Some(true) => "ARMED",
            Some(false) => "DISARMED",
            None => "",
        };
        let color = if t.armed == Some(true) {
            theme::DARK.caution
        } else {
            OSD_WHITE
        };
        osd_text(
            p,
            pos2(cx, y),
            Align2::CENTER_TOP,
            &format!("{mode}  {armed}"),
            big.clone(),
            color,
        );
        y += 26.0;
    }
    if !fresh {
        osd_text(
            p,
            pos2(cx, y),
            Align2::CENTER_TOP,
            "TELEMETRY LOST",
            big,
            theme::DARK.warning,
        );
    }

    // Battery, bottom left.
    let edge = theme::SPACE_2;
    let screen = area;
    let mut lines = Vec::new();
    if let Some(v) = t.voltage {
        let mut s = format!("{v:.1} V");
        if let Some(a) = t.current {
            s += &format!("  {a:.1} A");
        }
        lines.push(s);
    }
    if let Some(mah) = t.consumed_mah {
        lines.push(format!("{mah} mAh"));
    }
    if let Some(r) = t.remaining {
        lines.push(format!("{r} %"));
    }
    let mut yb = screen.bottom() - edge - lifts[0];
    for line in lines.iter().rev() {
        let r = osd_text(
            p,
            pos2(screen.left() + edge, yb),
            Align2::LEFT_BOTTOM,
            line,
            font.clone(),
            OSD_WHITE,
        );
        yb = r.top() - 2.0;
    }

    // Position values, bottom right.
    let mut right = Vec::new();
    if let Some(a) = t.relative_alt {
        right.push(format!("ALT {a:.0} m"));
    }
    if let Some(v) = t.ground_speed {
        right.push(format!("SPD {:.0} km/h", v * 3.6));
    }
    if let Some(d) = t.home_distance() {
        right.push(format!("HOME {d:.0} m"));
    }
    if let Some(n) = t.satellites {
        let fix = match t.fix {
            Some(0 | 1) | None => "no fix",
            Some(2) => "2D",
            Some(3) => "3D",
            Some(_) => "RTK",
        };
        right.push(format!("SAT {n} {fix}"));
    }
    if let Some(th) = t.throttle {
        right.push(format!("THR {th} %"));
    }
    let mut yr = screen.bottom() - edge - lifts[1];
    for line in right.iter().rev() {
        let r = osd_text(
            p,
            pos2(screen.right() - edge, yr),
            Align2::RIGHT_BOTTOM,
            line,
            font.clone(),
            OSD_WHITE,
        );
        yr = r.top() - 2.0;
    }
}

/// The link quality in one line in a corner, while the bar is hidden. Returns the rectangle that it takes.
fn mini_stats(p: &Painter, area: Rect, corner: Corner, s: &Status) -> Rect {
    // The same distance from the edges as the OSD blocks.
    let area = area.shrink(theme::SPACE_2);
    let font = FontId::proportional(theme::TYPE_CAPTION + 1.0);
    let mut items: Vec<(String, Color32)> = Vec::new();
    if let Some(dbm) = s.wfb.signal {
        items.push((format!("{dbm} dBm"), signal_color_osd(dbm)));
    }
    if matches!(s.adapter, Adapter::Running(_)) {
        let color = if s.loss > 0.10 { theme::DARK.warning } else { OSD_WHITE };
        items.push((format!("{:.1} %", s.loss * 100.0), color));
    }
    items.push((format!("{:.1} Mbit/s", s.mbps), OSD_WHITE));
    items.push((format!("{:.0} ms", s.video.latency_ms), OSD_WHITE));
    if let Some(started) = s.recording {
        let t = started.elapsed().as_secs();
        items.push((format!("REC {:02}:{:02}", t / 60, t % 60), theme::DARK.warning));
    }
    if s.video.frozen {
        items.push(("FROZEN".into(), theme::DARK.caution));
    }
    if let Some((word, critical)) = thermal(s) {
        let color = if critical {
            theme::DARK.warning
        } else {
            theme::DARK.caution
        };
        items.push((word.into(), color));
    }

    let right = matches!(corner, Corner::TopRight | Corner::BottomRight);
    let bottom = matches!(corner, Corner::BottomLeft | Corner::BottomRight);
    let (mut x, y) = (
        if right { area.right() } else { area.left() },
        if bottom { area.bottom() } else { area.top() },
    );
    let anchor = match (right, bottom) {
        (false, false) => Align2::LEFT_TOP,
        (true, false) => Align2::RIGHT_TOP,
        (false, true) => Align2::LEFT_BOTTOM,
        (true, true) => Align2::RIGHT_BOTTOM,
    };
    // From the corner inwards: on the right side the last value is the outer one, so the order reads the same.
    if right {
        items.reverse();
    }
    let mut used = Rect::NOTHING;
    for (text, color) in items {
        let r = osd_text(p, pos2(x, y), anchor, &text, font.clone(), color);
        used = used.union(r);
        x = if right {
            r.left() - theme::SPACE_3
        } else {
            r.right() + theme::SPACE_3
        };
    }
    used
}

/// The phone is hot: Android throttles the processor, and the decoder can fall behind.
fn thermal(s: &Status) -> Option<(&'static str, bool)> {
    match s.thermal {
        3 => Some(("PHONE HOT", false)),
        4.. => Some(("PHONE OVERHEATING", true)),
        _ => None,
    }
}

/// On the video the colours of the dark theme are used: they are made for a dark background.
fn signal_color_osd(dbm: i8) -> Color32 {
    match dbm {
        -77.. => OSD_WHITE,
        -87..=-78 => theme::DARK.caution,
        _ => theme::DARK.warning,
    }
}

/// The status texts of the flight controller, bottom centre, for some seconds.
fn messages(p: &Painter, area: Rect, t: &Telemetry, now: Instant, ctx: &egui::Context) {
    let font = FontId::proportional(theme::OSD_TEXT);
    let screen = area;
    let mut y = area.bottom() - theme::SPACE_2;
    let mut next = None::<Duration>;
    for m in t.messages.iter().rev() {
        let age = now - m.at;
        if age > MESSAGE_TIME {
            continue;
        }
        let left = MESSAGE_TIME - age;
        next = Some(next.map_or(left, |n| n.min(left)));
        let (prefix, color) = match m.severity {
            Severity::Error => ("⚠ ERROR ", theme::DARK.warning),
            Severity::Warning => ("⚠ WARNING ", theme::DARK.caution),
            Severity::Info => ("", OSD_WHITE),
        };
        let r = osd_text(
            p,
            pos2(screen.center().x, y),
            Align2::CENTER_BOTTOM,
            &format!("{prefix}{}", m.text),
            font.clone(),
            color,
        );
        y = r.top() - 2.0;
    }
    if let Some(n) = next {
        ctx.request_repaint_after(n);
    }
}
