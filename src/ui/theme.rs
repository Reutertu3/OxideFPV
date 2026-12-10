//! Design tokens and shared widgets, from OxideGroundControl (`src/ui/theme.rs`). DESIGN.md gives the values and
//! the changes for touch.

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Frame, Margin, RichText, Shadow,
    Stroke, TextStyle, Vec2,
};

pub use crate::settings::Look;

const fn hex(rgb: u32) -> Color32 {
    Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

/// The colour roles of one theme.
pub struct Palette {
    pub surface: Color32,
    pub raised: Color32,
    pub hover: Color32,
    pub pressed: Color32,
    pub hairline: Color32,
    pub control_stroke: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub command: Color32,
    pub command_fill: Color32,
    pub on_command: Color32,
    pub engaged: Color32,
    pub caution: Color32,
    pub warning: Color32,
    pub field: Color32,
}

pub const DARK: Palette = Palette {
    surface: Color32::from_rgba_premultiplied(39, 39, 32, 235),
    raised: hex(0x36352D),
    hover: hex(0x424137),
    pressed: hex(0x4E4C41),
    hairline: hex(0x3D3C33),
    control_stroke: hex(0x8C8778),
    text: hex(0xF7EDDC),
    muted: hex(0xB8AE9C),
    command: hex(0xF29C72),
    command_fill: hex(0xB34C2A),
    on_command: hex(0xF7EDDC),
    engaged: hex(0xABBD86),
    caution: hex(0xF0B24A),
    warning: hex(0xFF7370),
    field: hex(0x0B0F13),
};

pub const LIGHT: Palette = Palette {
    surface: Color32::from_rgba_premultiplied(227, 218, 203, 235),
    raised: hex(0xEDE1CA),
    hover: hex(0xE4D6BC),
    pressed: hex(0xD9C9AC),
    hairline: hex(0xDCCFB7),
    control_stroke: hex(0x7A7465),
    text: hex(0x2A2A23),
    muted: hex(0x5C574B),
    command: hex(0x9A3B1C),
    command_fill: hex(0xB34C2A),
    on_command: hex(0xF7EDDC),
    engaged: hex(0x4E5B33),
    caution: hex(0x8A5700),
    warning: hex(0xB0241D),
    field: hex(0xFFFAF1),
};

/// Glass: a cool tint at 84 % over the video, light edges, white overlays for controls.
pub const GLASS: Palette = Palette {
    surface: Color32::from_rgba_premultiplied(15, 21, 29, 214),
    raised: Color32::from_rgba_premultiplied(20, 20, 20, 20),
    hover: Color32::from_rgba_premultiplied(36, 36, 36, 36),
    pressed: Color32::from_rgba_premultiplied(56, 56, 56, 56),
    hairline: Color32::from_rgba_premultiplied(51, 51, 51, 51),
    control_stroke: Color32::from_rgba_premultiplied(140, 140, 140, 140),
    text: hex(0xF2F6FA),
    muted: hex(0xC9D3DE),
    command: hex(0xA8D1FF),
    command_fill: hex(0x2F6FD6),
    on_command: hex(0xFFFFFF),
    engaged: hex(0xA8E09A),
    caution: hex(0xF7CD66),
    warning: hex(0xFF9A9A),
    field: Color32::from_rgba_premultiplied(0, 0, 0, 77),
};

static LOOK: AtomicU8 = AtomicU8::new(2);

pub fn look() -> Look {
    match LOOK.load(Ordering::Relaxed) {
        0 => Look::Dark,
        1 => Look::Bright,
        _ => Look::Glass,
    }
}

pub fn palette() -> &'static Palette {
    match look() {
        Look::Dark => &DARK,
        Look::Bright => &LIGHT,
        Look::Glass => &GLASS,
    }
}

pub fn radius_panel() -> u8 {
    if look() == Look::Glass {
        GLASS_RADIUS_PANEL
    } else {
        RADIUS_PANEL
    }
}

pub fn radius_control() -> u8 {
    if look() == Look::Glass {
        GLASS_RADIUS_CONTROL
    } else {
        RADIUS_CONTROL
    }
}

macro_rules! roles {
    ($($role:ident),*) => {
        $(pub fn $role() -> Color32 {
            palette().$role
        })*
    };
}
roles!(
    surface,
    hairline,
    text,
    muted,
    command,
    command_fill,
    on_command,
    engaged,
    caution,
    warning
);

// Spacing.
pub const SPACE_1: f32 = 4.0;
pub const SPACE_2: f32 = 8.0;
pub const SPACE_3: f32 = 12.0;
pub const SPACE_4: f32 = 16.0;
pub const SPACE_6: f32 = 24.0;
pub const EDGE: f32 = SPACE_3;
pub const ANIMATION_TIME: f32 = 0.08;
pub const BAR_HEIGHT: f32 = 48.0;

// Radii.
pub const RADIUS_CONTROL: u8 = 2;
pub const RADIUS_PANEL: u8 = 4;
pub const GLASS_RADIUS_CONTROL: u8 = 8;
pub const GLASS_RADIUS_PANEL: u8 = 14;

// Type scale.
pub const TYPE_TITLE: f32 = 18.0;
pub const TYPE_READOUT: f32 = 22.0;
pub const TYPE_BODY: f32 = 14.0;
pub const TYPE_DATA: f32 = 14.0;
pub const TYPE_CAPTION: f32 = 12.0;

/// Touch: a control is 40 high (OGC: 28 for a mouse). With the 4 of spacing, a finger has 44 points.
pub const CONTROL_HEIGHT: f32 = 40.0;
pub const CHIP_HEIGHT: f32 = 22.0;
/// Touch: a square button with a drawn symbol, 40 × 40 (OGC: 24).
pub const ICON_BUTTON: f32 = 40.0;
/// The settings panel: the rail of tabs and the content beside it.
pub const SETTINGS_WIDTH: f32 = 680.0;
/// The rail of the settings panel: the close button and the tabs, one above the other.
pub const RAIL_WIDTH: f32 = 112.0;
/// The OSD text: white with a black edge on the video, in all themes.
pub const OSD_TEXT: f32 = 16.0;
pub const OSD_BIG: f32 = 20.0;
/// The tap area for a touch: the settings column of labels.
pub const LABEL_COLUMN: f32 = 128.0;

const BOLD: &str = "bold";

fn install_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let mut add = |name: &str, bytes: &'static [u8]| {
        fonts
            .font_data
            .insert(name.into(), Arc::new(FontData::from_static(bytes)));
    };
    add("b612", include_bytes!("../../assets/fonts/B612-Regular.ttf"));
    add("b612-bold", include_bytes!("../../assets/fonts/B612-Bold.ttf"));
    add("b612-mono", include_bytes!("../../assets/fonts/B612Mono-Regular.ttf"));
    let proportional = fonts.families.entry(FontFamily::Proportional).or_default();
    proportional.insert(0, "b612".into());
    let mut bold = proportional.clone();
    bold[0] = "b612-bold".into();
    fonts.families.insert(FontFamily::Name(BOLD.into()), bold);
    fonts
        .families
        .entry(FontFamily::Monospace)
        .or_default()
        .insert(0, "b612-mono".into());
    ctx.set_fonts(fonts);
}

pub fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(BOLD.into()))
}

pub fn install(ctx: &egui::Context, l: Look) {
    install_fonts(ctx);
    ctx.all_styles_mut(|style| {
        style.text_styles = [
            (TextStyle::Small, FontId::proportional(TYPE_CAPTION)),
            (TextStyle::Body, FontId::proportional(TYPE_BODY)),
            (TextStyle::Button, FontId::proportional(TYPE_BODY)),
            (TextStyle::Heading, bold(TYPE_TITLE)),
            (TextStyle::Monospace, FontId::monospace(TYPE_DATA)),
        ]
        .into();
        style.animation_time = ANIMATION_TIME;
        // No text selection: a long press on a label must not start one.
        style.interaction.selectable_labels = false;

        let s = &mut style.spacing;
        s.item_spacing = Vec2::splat(SPACE_2);
        s.button_padding = Vec2::new(SPACE_4, SPACE_2);
        s.interact_size = Vec2::new(CONTROL_HEIGHT, CONTROL_HEIGHT);
        s.icon_width = 22.0;
        s.icon_width_inner = 12.0;
        s.icon_spacing = SPACE_2;
        s.slider_width = 220.0;
        s.combo_height = 320.0;
        s.window_margin = Margin::same(SPACE_4 as i8);
        s.menu_margin = Margin::same(SPACE_2 as i8);
        s.indent = SPACE_4;
        s.scroll = egui::style::ScrollStyle::thin();
    });
    set_look(ctx, l);
}

/// Selects the palette, radii and shadows for all panels and widgets.
pub fn set_look(ctx: &egui::Context, l: Look) {
    LOOK.store(
        match l {
            Look::Dark => 0,
            Look::Bright => 1,
            Look::Glass => 2,
        },
        Ordering::Relaxed,
    );
    let p = palette();
    let (panel_radius, control_radius) = (radius_panel(), radius_control());
    ctx.all_styles_mut(|style| {
        style.visuals.dark_mode = l != Look::Bright;
        let v = &mut style.visuals;
        v.panel_fill = p.surface;
        v.window_fill = p.surface;
        v.window_stroke = Stroke::new(1.0, p.hairline);
        v.window_corner_radius = CornerRadius::same(panel_radius);
        v.menu_corner_radius = CornerRadius::same(panel_radius);
        v.window_shadow = panel_shadow();
        v.popup_shadow = Shadow {
            offset: [0, 4],
            blur: 12,
            spread: 0,
            color: Color32::from_black_alpha(100),
        };
        v.extreme_bg_color = p.field;
        v.faint_bg_color = p.raised;
        v.selection.bg_fill = p.command_fill;
        v.selection.stroke = Stroke::new(1.0, p.on_command);
        v.hyperlink_color = p.command;

        let w = &mut v.widgets;
        w.noninteractive.bg_stroke = Stroke::new(1.0, p.hairline);
        w.noninteractive.fg_stroke = Stroke::new(1.0, p.text);
        w.noninteractive.corner_radius = CornerRadius::same(control_radius);
        for (state, fill, stroke) in [
            (&mut w.inactive, p.raised, p.control_stroke),
            (&mut w.hovered, p.hover, p.muted),
            (&mut w.active, p.pressed, p.text),
            (&mut w.open, p.hover, p.muted),
        ] {
            state.corner_radius = CornerRadius::same(control_radius);
            state.weak_bg_fill = fill;
            state.bg_fill = fill;
            state.bg_stroke = Stroke::new(1.0, stroke);
            state.fg_stroke = Stroke::new(1.0, p.text);
            state.expansion = 0.0;
        }
    });
}

fn panel_shadow() -> Shadow {
    if look() == Look::Glass {
        Shadow {
            offset: [0, 10],
            blur: 32,
            spread: 0,
            color: Color32::from_black_alpha(90),
        }
    } else {
        Shadow {
            offset: [0, 6],
            blur: 20,
            spread: 0,
            color: Color32::from_black_alpha(102),
        }
    }
}

pub fn panel() -> Frame {
    Frame::new()
        .fill(surface())
        .stroke(Stroke::new(1.0, hairline()))
        .corner_radius(radius_panel())
        .inner_margin(Margin::same(SPACE_4 as i8))
        .shadow(panel_shadow())
}

pub fn title(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).heading());
}

/// The heading of a section in a panel, 16 below the section above it.
pub fn section(ui: &mut egui::Ui, text: &str) {
    ui.add_space(SPACE_4);
    ui.label(RichText::new(text).strong());
    ui.add_space(SPACE_1);
}

pub fn caption(text: impl Into<String>) -> RichText {
    RichText::new(text).size(TYPE_CAPTION).color(muted())
}

pub fn data(text: impl Into<String>) -> RichText {
    RichText::new(text).size(TYPE_DATA)
}

pub fn primary(text: &str) -> egui::Button<'_> {
    egui::Button::new(RichText::new(text).color(on_command())).fill(command_fill())
}

/// The symbols of [`icon_button`], drawn as lines in a 16 × 16 area.
#[derive(Clone, Copy)]
pub enum Icon {
    /// A filled circle: start a recording.
    Record,
    /// A filled square: stop the recording.
    Stop,
    /// Three lines: the settings.
    Menu,
    /// An X: close.
    Close,
}

/// A square button with a symbol. `name` is the accessible name.
pub fn icon_button(ui: &mut egui::Ui, icon: Icon, name: &str, tint: Option<Color32>) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(ICON_BUTTON), egui::Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), name));
    let v = ui.style().interact(&response);
    let painter = ui.painter();
    painter.rect(
        rect,
        radius_control(),
        v.weak_bg_fill,
        v.bg_stroke,
        egui::StrokeKind::Inside,
    );
    let color = tint.unwrap_or(v.fg_stroke.color);
    let line = Stroke::new(2.0, color);
    let a = egui::Rect::from_center_size(rect.center(), Vec2::splat(16.0));
    let p = |x: f32, y: f32| a.min + Vec2::new(x, y);
    match icon {
        Icon::Record => {
            painter.circle_filled(a.center(), 7.0, color);
        }
        Icon::Stop => {
            painter.rect_filled(a.shrink(2.0), 1.0, color);
        }
        Icon::Menu => {
            for y in [3.0, 8.0, 13.0] {
                painter.line_segment([p(1.0, y), p(15.0, y)], line);
            }
        }
        Icon::Close => {
            painter.line_segment([p(2.0, 2.0), p(14.0, 14.0)], line);
            painter.line_segment([p(14.0, 2.0), p(2.0, 14.0)], line);
        }
    }
    response
}

/// A state annunciator: coloured text in a frame of the same colour, sized to its text.
pub fn chip(ui: &mut egui::Ui, text: &str, color: Color32) {
    let galley = egui::WidgetText::from(RichText::new(text).color(color)).into_galley(
        ui,
        Some(egui::TextWrapMode::Extend),
        f32::INFINITY,
        TextStyle::Body,
    );
    let size = Vec2::new(galley.size().x + 2.0 * SPACE_2, CHIP_HEIGHT);
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let painter = ui.painter();
    painter.rect(
        rect,
        RADIUS_CONTROL,
        color.gamma_multiply(0.10),
        Stroke::new(1.0, color),
        egui::StrokeKind::Inside,
    );
    painter.galley(rect.center() - galley.size() / 2.0, galley, color);
}

/// A chip in a narrow column: a text that is too wide goes on more lines, at its spaces.
pub fn chip_fitted(ui: &mut egui::Ui, text: &str, color: Color32, width: f32) {
    let one_line = egui::WidgetText::from(RichText::new(text)).into_galley(
        ui,
        Some(egui::TextWrapMode::Extend),
        f32::INFINITY,
        TextStyle::Body,
    );
    if one_line.size().x + 2.0 * SPACE_2 <= width {
        chip(ui, text, color);
        return;
    }
    let galley = egui::WidgetText::from(RichText::new(text.replace(' ', "\n")).color(color)).into_galley(
        ui,
        Some(egui::TextWrapMode::Extend),
        f32::INFINITY,
        TextStyle::Body,
    );
    let size = Vec2::new(galley.size().x + 2.0 * SPACE_2, galley.size().y + 2.0 * SPACE_1);
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let painter = ui.painter();
    painter.rect(
        rect,
        RADIUS_CONTROL,
        color.gamma_multiply(0.10),
        Stroke::new(1.0, color),
        egui::StrokeKind::Inside,
    );
    painter.galley(rect.center() - galley.size() / 2.0, galley, color);
}

/// A caption above its value, as one label: it centres in a row like any other widget.
pub fn readout(ui: &mut egui::Ui, caption_text: &str, value: &str, color: Color32) {
    readout_parts(ui, caption_text, &[(value, color)]);
}

/// A readout whose value has parts in different colours.
pub fn readout_parts(ui: &mut egui::Ui, caption_text: &str, parts: &[(&str, Color32)]) {
    let mut job = egui::text::LayoutJob::default();
    job.append(
        &format!("{caption_text}\n"),
        0.0,
        egui::TextFormat::simple(FontId::proportional(TYPE_CAPTION), muted()),
    );
    for (text, color) in parts {
        job.append(
            text,
            0.0,
            egui::TextFormat::simple(FontId::proportional(TYPE_DATA), *color),
        );
    }
    ui.add(egui::Label::new(job).extend());
}

/// An entry of a navigation rail: full width, no frame, `command_fill` when selected.
pub fn nav_button(ui: &mut egui::Ui, selected: bool, label: &str, width: f32) -> egui::Response {
    let text = if selected {
        RichText::new(label).color(on_command())
    } else {
        RichText::new(label)
    };
    let mut button = egui::Button::new(text).min_size(Vec2::new(width, CONTROL_HEIGHT));
    // Without a fill and a frame, but with the padding of a button, so all labels align.
    button = if selected {
        button.fill(command_fill())
    } else {
        button.fill(Color32::TRANSPARENT).stroke(Stroke::NONE)
    };
    ui.add(button)
}

/// A row of options of which one is selected (theme, channel width).
pub fn segmented<T: PartialEq + Copy>(ui: &mut egui::Ui, value: &mut T, options: &[(T, &str)]) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = SPACE_1;
        for &(v, label) in options {
            let selected = *value == v;
            let text = if selected {
                RichText::new(label).color(on_command())
            } else {
                RichText::new(label)
            };
            let mut button = egui::Button::new(text).min_size(Vec2::new(72.0, CONTROL_HEIGHT));
            if selected {
                button = button.fill(command_fill());
            }
            if ui.add(button).clicked() && !selected {
                *value = v;
                changed = true;
            }
        }
    });
    changed
}
