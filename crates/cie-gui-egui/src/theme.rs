//! The Designers Italia palette, laid over egui's own visuals.
//!
//! Most widgets get the look from `Visuals` alone; the helpers below are the
//! few kinds of button the design has and egui does not: the one filled
//! primary action, the outlined secondary, the link-like quiet one, and the
//! icon tool.

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, IntoAtoms, Margin,
    Response, RichText, Sense, Stroke, TextStyle, Ui, Visuals, style::Widgets, vec2,
};
use serde::{Deserialize, Serialize};

/// Which look the window wears. Same names and file format as cie-gui, so the
/// two read and write the same settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    System,
    Light,
    Dark,
}

impl Mode {
    /// A desktop that will not say is treated as light: the document in the
    /// middle of the window is white paper either way.
    pub fn dark(self) -> bool {
        match self {
            Mode::Light => false,
            Mode::Dark => true,
            Mode::System => matches!(dark_light::detect(), Ok(dark_light::Mode::Dark)),
        }
    }
}

pub struct Palette {
    pub desk: Color32,
    pub surface: Color32,
    pub border: Color32,
    pub text: Color32,
    /// Descriptions, sizes, captions: the text you read only if you need to.
    pub weak: Color32,
    pub primary: Color32,
    /// The primary under the pointer.
    pub strong: Color32,
    /// What a closed pick list is filled with.
    pub pick: Color32,
    pub success: Color32,
    pub danger: Color32,
}

pub const LIGHT: Palette = Palette {
    desk: Color32::from_rgb(0xF2, 0xF7, 0xFC),
    surface: Color32::WHITE,
    border: Color32::from_rgb(0xC5, 0xD2, 0xDE),
    text: Color32::from_rgb(0x17, 0x32, 0x4D),
    weak: Color32::from_rgb(0x7E, 0x96, 0xAE),
    primary: Color32::from_rgb(0x00, 0x66, 0xCC),
    strong: Color32::from_rgb(0x00, 0x52, 0xA3),
    pick: Color32::from_rgb(0xC7, 0xD8, 0xE8),
    success: Color32::from_rgb(0x00, 0x87, 0x58),
    danger: Color32::from_rgb(0xD9, 0x36, 0x4F),
};

pub const DARK: Palette = Palette {
    desk: Color32::from_rgb(0x16, 0x22, 0x2E),
    surface: Color32::from_rgb(0x22, 0x38, 0x4E),
    border: Color32::from_rgb(0x35, 0x50, 0x6B),
    text: Color32::from_rgb(0xE8, 0xEE, 0xF4),
    weak: Color32::from_rgb(0x78, 0x88, 0x9E),
    primary: Color32::from_rgb(0x4F, 0xA3, 0xFF),
    strong: Color32::from_rgb(0x7A, 0xBA, 0xFF),
    pick: Color32::from_rgb(0x16, 0x22, 0x2E),
    success: Color32::from_rgb(0x00, 0xCC, 0x85),
    danger: Color32::from_rgb(0xFF, 0x5E, 0x73),
};

/// Bootstrap Italia is square: 4 px, not the 8-12 px of a rounded design.
pub const RADIUS: u8 = 4;

const SEMIBOLD: &str = "Titillium Web SemiBold";
const LUCIDE: &str = "lucide";

/// Lucide code points, as `scripts/lucide.py` cut the font in cie-gui.
pub mod icon {
    pub const ALIGN_LEFT: char = '\u{e185}';
    pub const ALIGN_CENTRE: char = '\u{e182}';
    pub const ALIGN_RIGHT: char = '\u{e183}';
    pub const ALIGN_TOP: char = '\u{e270}';
    pub const ALIGN_MIDDLE: char = '\u{e26c}';
    pub const ALIGN_BOTTOM: char = '\u{e26e}';
    pub const BOLD: char = '\u{e05d}';
    pub const SIZE: char = '\u{e198}';
    pub const ADD: char = '\u{e13d}';
    pub const DUPLICATE: char = '\u{e09e}';
    pub const REMOVE: char = '\u{e18e}';
    pub const SNAP: char = '\u{e2b5}';
    pub const CARD: char = '\u{e617}';
    pub const REREAD: char = '\u{e145}';
}

pub fn palette(ui: &Ui) -> &'static Palette {
    if ui.visuals().dark_mode {
        &DARK
    } else {
        &LIGHT
    }
}

pub fn strong(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(SEMIBOLD.into()))
}

pub fn icon(glyph: char, size: f32) -> RichText {
    RichText::new(glyph).font(FontId::new(size, FontFamily::Name(LUCIDE.into())))
}

/// Fonts, both palettes, and which of the two is showing.
pub fn install(ctx: &egui::Context, mode: Mode) {
    let mut fonts = FontDefinitions::default();
    for (name, bytes) in [
        (
            "Titillium Web",
            &include_bytes!("../../cie-gui/fonts/TitilliumWeb-Regular.ttf")[..],
        ),
        (
            SEMIBOLD,
            &include_bytes!("../../cie-gui/fonts/TitilliumWeb-SemiBold.ttf")[..],
        ),
        (
            LUCIDE,
            &include_bytes!("../../cie-gui/fonts/lucide.ttf")[..],
        ),
    ] {
        fonts
            .font_data
            .insert(name.into(), FontData::from_static(bytes).into());
    }
    // egui's own fonts stay behind Titillium, Hack last: it is the only one
    // with the arrows and triangles the pager and the action bar draw.
    let mut fallback = fonts.families[&FontFamily::Proportional].clone();
    fallback.push("Hack".into());
    let family = |first: &str| [vec![first.to_owned()], fallback.clone()].concat();
    fonts
        .families
        .insert(FontFamily::Proportional, family("Titillium Web"));
    fonts
        .families
        .insert(FontFamily::Name(SEMIBOLD.into()), family(SEMIBOLD));
    fonts
        .families
        .insert(FontFamily::Name(LUCIDE.into()), vec![LUCIDE.into()]);
    ctx.set_fonts(fonts);

    for (theme, p) in [(egui::Theme::Light, &LIGHT), (egui::Theme::Dark, &DARK)] {
        ctx.set_visuals_of(theme, visuals(theme, p));
        ctx.style_mut_of(theme, |style| {
            style.text_styles = [
                (TextStyle::Small, FontId::proportional(11.0)),
                (TextStyle::Body, FontId::proportional(14.0)),
                (TextStyle::Button, FontId::proportional(14.0)),
                (TextStyle::Monospace, FontId::monospace(13.0)),
                (TextStyle::Heading, strong(19.0)),
            ]
            .into();
            style.interaction.selectable_labels = false;
            style.spacing.button_padding = vec2(10.0, 4.0);
            style.spacing.interact_size.y = 26.0;
        });
    }
    ctx.set_theme(if mode.dark() {
        egui::Theme::Dark
    } else {
        egui::Theme::Light
    });
    // Ctrl +/-/0 zoom the page, not the whole interface.
    ctx.options_mut(|o| o.zoom_with_keyboard = false);
}

fn visuals(theme: egui::Theme, p: &Palette) -> Visuals {
    let mut v = theme.default_visuals();
    let radius = CornerRadius::same(RADIUS);
    let hairline = Stroke::new(1.0, p.border);

    for (w, fill) in [
        (&mut v.widgets.noninteractive, p.surface),
        (&mut v.widgets.inactive, p.pick),
        (&mut v.widgets.hovered, p.pick),
        (&mut v.widgets.active, p.pick),
        (&mut v.widgets.open, p.pick),
    ] {
        w.bg_fill = fill;
        w.weak_bg_fill = fill;
        w.bg_stroke = hairline;
        w.fg_stroke = Stroke::new(1.0, p.text);
        w.corner_radius = radius;
        w.expansion = 0.0;
    }
    v.widgets.noninteractive.bg_fill = p.surface;
    v.widgets.hovered.bg_stroke = Stroke::new(1.0, p.primary);
    v.widgets.active.bg_stroke = Stroke::new(1.0, p.primary);

    v.selection.bg_fill = p.primary.gamma_multiply(0.3);
    v.selection.stroke = Stroke::new(1.5, p.primary);
    v.hyperlink_color = p.primary;
    v.weak_text_color = Some(p.weak);
    v.error_fg_color = p.danger;
    v.panel_fill = p.surface;
    v.window_fill = p.surface;
    v.window_stroke = hairline;
    v.window_corner_radius = radius;
    v.menu_corner_radius = radius;
    v.extreme_bg_color = p.desk;
    v.text_edit_bg_color = Some(if theme == egui::Theme::Dark {
        p.desk
    } else {
        p.surface
    });
    // A disabled Firma has to read as unavailable without vanishing.
    v.disabled_alpha = 0.35;
    v
}

/// The application bar and the action bar: surface, no radius, the hairline
/// is the panel's own separator.
pub fn bar(ui: &Ui) -> egui::Frame {
    egui::Frame::new().fill(palette(ui).surface)
}

pub fn desk(ui: &Ui) -> egui::Frame {
    egui::Frame::new().fill(palette(ui).desk)
}

/// A raised panel: what the sidebar sections are made of.
pub fn card(ui: &Ui) -> egui::Frame {
    let p = palette(ui);
    egui::Frame::new()
        .fill(p.surface)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(RADIUS)
        .inner_margin(Margin::same(12))
}

/// Adds a stock button with the widget visuals restyled for it, so hover and
/// press states come from egui rather than being worked out here.
fn styled(
    ui: &mut Ui,
    padding: egui::Vec2,
    style: impl FnOnce(&mut Widgets, &Palette),
    button: egui::Button,
) -> Response {
    ui.scope(|ui| {
        let p = palette(ui);
        ui.spacing_mut().button_padding = padding;
        style(&mut ui.visuals_mut().widgets, p);
        ui.add(button)
    })
    .inner
}

fn paint(w: &mut Widgets, look: impl Fn(&mut egui::style::WidgetVisuals, bool)) {
    // A button that only senses hover is drawn with the noninteractive look.
    look(&mut w.noninteractive, false);
    look(&mut w.inactive, false);
    look(&mut w.hovered, true);
    look(&mut w.active, true);
}

/// The one primary action in the window.
pub fn primary(ui: &mut Ui, text: RichText, enabled: bool) -> Response {
    ui.add_enabled_ui(enabled, |ui| {
        styled(
            ui,
            vec2(28.0, 10.0),
            |w, p| {
                paint(w, |v, hot| {
                    v.weak_bg_fill = if hot { p.strong } else { p.primary };
                    v.bg_stroke = Stroke::NONE;
                    v.fg_stroke.color = Color32::WHITE;
                })
            },
            egui::Button::new(text),
        )
    })
    .inner
}

/// Everything that is not the primary action: outlined, never filled.
pub fn secondary(ui: &mut Ui, text: RichText) -> Response {
    styled(
        ui,
        vec2(10.0, 4.0),
        |w, p| {
            paint(w, |v, hot| {
                v.weak_bg_fill = if hot {
                    p.primary.gamma_multiply(0.1)
                } else {
                    Color32::TRANSPARENT
                };
                v.bg_stroke = Stroke::new(1.0, p.primary);
                v.fg_stroke.color = p.primary;
            })
        },
        egui::Button::new(text),
    )
}

/// A button that reads as a link: the third-rank actions in a card.
///
/// Not disabled the egui way when it cannot be pressed: that fades the blue,
/// and the design wants the grey of a dimmed text instead.
pub fn quiet<'a>(ui: &mut Ui, text: impl IntoAtoms<'a>, enabled: bool) -> Response {
    styled(
        ui,
        vec2(10.0, 4.0),
        |w, p| {
            paint(w, |v, hot| {
                v.fg_stroke.color = match (enabled, hot) {
                    (false, _) => p.text.gamma_multiply(0.4),
                    (true, true) => p.strong,
                    (true, false) => p.primary,
                }
            })
        },
        egui::Button::new(text).frame(false).sense(if enabled {
            Sense::click()
        } else {
            Sense::hover()
        }),
    )
}

/// A menu title, or anything else in a bar that reads as plain text until the
/// pointer is on it.
pub fn plain(ui: &mut Ui, text: RichText) -> Response {
    styled(
        ui,
        vec2(10.0, 7.0),
        |w, p| {
            paint(w, |v, _| {
                v.weak_bg_fill = p.primary.gamma_multiply(0.1);
                v.bg_stroke = Stroke::NONE;
                v.fg_stroke.color = p.text;
            })
        },
        egui::Button::new(text).frame_when_inactive(false),
    )
}

/// An icon toggle: quiet when off, filled when in force.
pub fn tool(ui: &mut Ui, glyph: char, chosen: bool) -> Response {
    styled(
        ui,
        vec2(8.0, 5.0),
        |w, p| {
            paint(w, |v, hot| {
                (v.weak_bg_fill, v.fg_stroke.color) = match (chosen, hot) {
                    (true, _) => (p.primary, Color32::WHITE),
                    (false, true) => (p.primary.gamma_multiply(0.1), p.text),
                    (false, false) => (Color32::TRANSPARENT, p.text),
                };
                v.bg_stroke = Stroke::NONE;
            })
        },
        egui::Button::new(icon(glyph, 14.0)).frame_when_inactive(chosen),
    )
}
