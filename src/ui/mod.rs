//! The interface over the video: the top bar with the link values, the OSD, the settings and the state of the link
//! when there is no video. It draws on a transparent surface above the video surface.

pub mod theme;

use std::time::{Duration, Instant};

use egui::{Align, Align2, Color32, FontId, Id, LayerId, Layout, Order, Painter, Pos2, RichText, Stroke, pos2, vec2};

use crate::app::{Action, Adapter, Shared, Status};
use crate::mavlink::{Severity, Telemetry};
use crate::rtp::Codec;
use crate::settings::{CHANNELS, Settings, frequency_mhz};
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
    settings_open: bool,
    tab: Tab,
    bar_until: Option<Instant>,
    look: Option<Look>,
    addresses: (Instant, Vec<String>),
}

impl Default for Interface {
    fn default() -> Self {
        Self {
            alarms: crate::alarm::Monitor::default(),
            settings_open: false,
            tab: Tab::default(),
            bar_until: Some(Instant::now() + BAR_TIME),
            look: None,
            addresses: (Instant::now() - Duration::from_secs(60), Vec::new()),
        }
    }
}

impl Interface {
    /// The back key closes the settings. Returns false when there was nothing to close.
    pub fn back(&mut self) -> bool {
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
        let screen = ctx.content_rect();

        let bar_visible =
            !playing || !settings.auto_hide || self.settings_open || self.bar_until.is_some_and(|t| now < t);

        // A tap on the video shows or hides the bar.
        let background = egui::Area::new(Id::unique("video_tap"))
            .order(Order::Background)
            .fixed_pos(screen.min)
            .show(ctx, |ui| ui.allocate_response(screen.size(), egui::Sense::click()))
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

        let mut top = screen.top() + theme::EDGE;
        if bar_visible {
            let bar = self.bar(ctx, &status, &settings, &mut actions);
            top = bar.bottom() + theme::EDGE;
            if ctx.input(|i| i.pointer.any_down() && i.pointer.interact_pos().is_some_and(|p| bar.contains(p))) {
                self.bar_until = Some(now + BAR_TIME);
            }
        }
        if let Some(t) = self.bar_until
            && t > now
            && playing
        {
            ctx.request_repaint_after(t - now);
        }

        let painter = ctx.layer_painter(LayerId::new(Order::Background, Id::unique("osd")));
        if settings.show_osd {
            osd(&painter, screen, top, &status.telemetry, now);
        }
        if !bar_visible && settings.show_stats {
            mini_stats(&painter, screen, &status);
        }
        messages(&painter, screen, &status.telemetry, now, ctx);

        let (active, sound) = self.alarms.check(&status, &settings, now);
        let mut y = top
            + if status.telemetry.mode.is_some() && settings.show_osd {
                30.0
            } else {
                0.0
            };
        for alarm in active {
            let r = osd_text(
                &painter,
                pos2(screen.center().x, y),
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
            self.waiting(ctx, &status, &settings, &mut actions);
        }
        if self.settings_open && self.settings(ctx, shared, &status, &mut settings, top, &mut actions) {
            shared.set_settings(settings);
            actions.push(Action::SettingsChanged);
        }
        if status.recording.is_some() {
            ctx.request_repaint_after(Duration::from_millis(500));
        }
        actions
    }

    /// The bar across the top edge. Returns its rectangle.
    fn bar(&mut self, ctx: &egui::Context, s: &Status, settings: &Settings, actions: &mut Vec<Action>) -> egui::Rect {
        let screen = ctx.content_rect();
        let full = ctx.viewport_rect();
        egui::Area::new(Id::unique("top_bar"))
            .order(Order::Middle)
            .constrain_to(full)
            .fixed_pos(pos2(full.left(), full.top()))
            .show(ctx, |ui| {
                // The fill goes to the screen edges; the content stays inside the safe area.
                let height = screen.top() - full.top() + theme::BAR_HEIGHT;
                let rect = egui::Rect::from_min_size(full.min, vec2(full.width(), height));
                ui.painter().rect_filled(rect, 0.0, theme::surface());
                ui.painter()
                    .hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1.0, theme::hairline()));
                let inner = egui::Rect::from_min_max(
                    pos2(screen.left() + theme::SPACE_4, screen.top()),
                    pos2(screen.right() - theme::SPACE_4, rect.bottom()),
                );
                ui.scope_builder(
                    egui::UiBuilder::new()
                        .max_rect(inner)
                        .layout(Layout::left_to_right(Align::Center)),
                    |ui| {
                        ui.spacing_mut().item_spacing.x = theme::SPACE_4;
                        let (word, color) = state_chip(s);
                        theme::chip(ui, word, color);
                        if let Some(started) = s.recording {
                            let t = started.elapsed().as_secs();
                            theme::chip(ui, &format!("REC {:02}:{:02}", t / 60, t % 60), theme::warning());
                        }
                        if let Some((word, critical)) = thermal(s) {
                            theme::chip(ui, word, if critical { theme::warning() } else { theme::caution() });
                        }
                        // Right side first, so the readouts take what is left.
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = theme::SPACE_1;
                            if theme::icon_button(ui, Icon::Menu, "Settings", None).clicked() {
                                self.settings_open = !self.settings_open;
                            }
                            let (icon, name, tint) = if s.recording.is_some() {
                                (Icon::Stop, "Stop recording", Some(theme::warning()))
                            } else {
                                (Icon::Record, "Record", Some(theme::warning()))
                            };
                            let playing = s.video.last_frame.is_some_and(|t| t.elapsed() < PLAYING);
                            if ui
                                .add_enabled_ui(playing || s.recording.is_some(), |ui| {
                                    theme::icon_button(ui, icon, name, tint)
                                })
                                .inner
                                .clicked()
                            {
                                actions.push(Action::ToggleRecording);
                            }
                            ui.add_space(theme::SPACE_3);
                            if settings.show_stats {
                                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                    ui.spacing_mut().item_spacing.x = theme::SPACE_4;
                                    readouts(ui, s, settings);
                                });
                            }
                        });
                    },
                );
                rect
            })
            .inner
    }

    fn waiting(&mut self, ctx: &egui::Context, s: &Status, settings: &Settings, actions: &mut Vec<Action>) {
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
            .anchor(Align2::CENTER_CENTER, [0.0, theme::BAR_HEIGHT / 2.0])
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
    fn settings(
        &mut self,
        ctx: &egui::Context,
        shared: &Shared,
        s: &Status,
        settings: &mut Settings,
        top: f32,
        actions: &mut Vec<Action>,
    ) -> bool {
        let screen = ctx.content_rect();
        let mut changed = false;
        let width = theme::SETTINGS_WIDTH.min(screen.width() - 2.0 * theme::EDGE);
        let height = screen.bottom() - theme::EDGE - top;
        egui::Area::new(Id::unique("settings"))
            .order(Order::Foreground)
            .fixed_pos(pos2(screen.center().x - width / 2.0, top))
            .show(ctx, |ui| {
                theme::panel().show(ui, |ui| {
                    let inner_w = width - 2.0 * theme::SPACE_4;
                    ui.set_width(inner_w);
                    ui.horizontal(|ui| {
                        theme::title(ui, "Settings");
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if theme::icon_button(ui, Icon::Close, "Close", None).clicked() {
                                self.settings_open = false;
                            }
                        });
                    });
                    // The tabs stay at the top; only the content of a tab scrolls. On a narrow screen the row of
                    // tabs scrolls sideways.
                    egui::ScrollArea::horizontal().id_salt("tabs").show(ui, |ui| {
                        theme::segmented(ui, &mut self.tab, &TABS);
                    });
                    ui.add_space(theme::SPACE_1);
                    ui.separator();
                    egui::ScrollArea::vertical()
                        .id_salt(("tab", self.tab as u8))
                        .max_height(
                            height
                                - 2.0 * theme::SPACE_4
                                - theme::ICON_BUTTON
                                - theme::CONTROL_HEIGHT
                                - 4.0 * theme::SPACE_2,
                        )
                        .show(ui, |ui| {
                            ui.set_width(inner_w);
                            changed |= settings_content(ui, self.tab, shared, s, settings, actions);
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
        Tab::Video => tab_video(ui, s, settings),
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

fn tab_video(ui: &mut egui::Ui, s: &Status, settings: &mut Settings) {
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
    ui.label(theme::caption(
        "The record button saves the received video, without a new encode, to Movies/OxideFPV.",
    ));
    if let Some(last) = &s.last_recording {
        ui.label(theme::caption(format!("Last: {last}")));
    }
    theme::section(ui, "Decoder");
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
    ui.checkbox(&mut settings.show_stats, "Link and video values");
    ui.checkbox(&mut settings.show_osd, "Flight values (MAVLink OSD)");
    ui.checkbox(&mut settings.auto_hide, "Hide the bar during video");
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

/// The link and video values, as many as the width takes, in order of importance.
fn readouts(ui: &mut egui::Ui, s: &Status, settings: &Settings) {
    let available = ui.available_width();
    let adapter = matches!(s.adapter, Adapter::Running(_));
    let mut used = 0.0;
    let mut fits = |w: f32| {
        used += w;
        used <= available
    };
    if adapter && fits(130.0) {
        match (s.antennas, s.wfb.signal) {
            (Some(a), _) => {
                // Both antennas; the weaker one in caution when it is far below: a broken or badly placed antenna.
                let weak = |i: usize| {
                    if a.dbm[1 - i] - a.dbm[i] > ANTENNA_IMBALANCE {
                        theme::caution()
                    } else {
                        theme::text()
                    }
                };
                let (ta, tb) = (format!("A {}", a.dbm[0]), format!("  B {} dBm", a.dbm[1]));
                let best = if a.dbm[0] >= a.dbm[1] { 0 } else { 1 };
                let color = |i: usize| if i == best { signal_color(a.best_dbm()) } else { weak(i) };
                theme::readout_parts(ui, "Signal", &[(&ta, color(0)), (&tb, color(1))]);
            }
            (None, Some(dbm)) => theme::readout(ui, "Signal", &format!("{dbm} dBm"), signal_color(dbm)),
            (None, None) => theme::readout(ui, "Signal", "–", theme::muted()),
        }
    }
    if adapter
        && let Some(a) = s.antennas
        && fits(70.0)
    {
        theme::readout(ui, "SNR", &format!("{} dB", a.snr[0].max(a.snr[1])), theme::text());
    }
    if adapter && fits(64.0) {
        theme::readout(ui, "Loss", &format!("{:.1} %", s.loss * 100.0), loss_color(s.loss));
    }
    if fits(86.0) {
        theme::readout(ui, "Rate", &format!("{:.1} Mbit/s", s.mbps), theme::text());
    }
    let v = &s.video;
    if fits(150.0) {
        let text = if v.width > 0 {
            format!("{} {}×{} {:.0} fps", codec_name(v.codec), v.width, v.height, v.fps)
        } else {
            codec_name(v.codec).into()
        };
        theme::readout(ui, "Video", &text, theme::text());
    }
    if fits(96.0) {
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
        theme::readout(ui, "Decode", &format!("{:.0} ms{kind}", v.latency_ms), color);
    }
    if adapter
        && settings.uplink
        && let Some(score) = s.uplink_score
        && fits(64.0)
    {
        let color = if s.uplink_error.is_some() {
            theme::warning()
        } else {
            theme::text()
        };
        theme::readout(ui, "Score", &score.to_string(), color);
    }
    if adapter && fits(48.0) {
        theme::readout(ui, "FEC", &s.recovered.to_string(), theme::text());
    }
    if adapter && fits(90.0) {
        let channel = format!("{} · {} MHz", settings.channel, if settings.wide { 40 } else { 20 });
        theme::readout(ui, "Channel", &channel, theme::text());
    }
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
fn osd(p: &Painter, screen: egui::Rect, top: f32, t: &Telemetry, now: Instant) {
    let fresh = t.last.is_some_and(|l| now - l < Duration::from_secs(3));
    if t.last.is_none() {
        return;
    }
    let c = screen.center();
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

    // Mode and arm state, centred below the bar.
    let mut y = top;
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
            pos2(c.x, y),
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
            pos2(c.x, y),
            Align2::CENTER_TOP,
            "TELEMETRY LOST",
            big,
            theme::DARK.warning,
        );
    }

    // Battery, bottom left.
    let edge = theme::EDGE + theme::SPACE_2;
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
    let mut yb = screen.bottom() - edge;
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
    let mut yr = screen.bottom() - edge;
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

/// The link quality in one line, top left, when the bar is hidden.
fn mini_stats(p: &Painter, screen: egui::Rect, s: &Status) {
    let font = FontId::proportional(theme::TYPE_CAPTION + 1.0);
    let mut x = screen.left() + theme::EDGE;
    let y = screen.top() + theme::EDGE;
    let mut put = |text: String, color: Color32| {
        let r = osd_text(p, pos2(x, y), Align2::LEFT_TOP, &text, font.clone(), color);
        x = r.right() + theme::SPACE_3;
    };
    if let Some(dbm) = s.wfb.signal {
        put(format!("{dbm} dBm"), signal_color_osd(dbm));
    }
    if matches!(s.adapter, Adapter::Running(_)) {
        put(
            format!("{:.1} %", s.loss * 100.0),
            if s.loss > 0.10 { theme::DARK.warning } else { OSD_WHITE },
        );
    }
    put(format!("{:.1} Mbit/s", s.mbps), OSD_WHITE);
    put(format!("{:.0} ms", s.video.latency_ms), OSD_WHITE);
    if let Some(started) = s.recording {
        let t = started.elapsed().as_secs();
        put(format!("REC {:02}:{:02}", t / 60, t % 60), theme::DARK.warning);
    }
    if s.video.frozen {
        put("FROZEN".into(), theme::DARK.caution);
    }
    if let Some((word, critical)) = thermal(s) {
        put(
            word.into(),
            if critical {
                theme::DARK.warning
            } else {
                theme::DARK.caution
            },
        );
    }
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
fn messages(p: &Painter, screen: egui::Rect, t: &Telemetry, now: Instant, ctx: &egui::Context) {
    let font = FontId::proportional(theme::OSD_TEXT);
    let mut y = screen.bottom() - theme::EDGE - theme::SPACE_2;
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
