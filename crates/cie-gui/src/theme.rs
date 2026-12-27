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
use std::sync::LazyLock;

/// Which look the window wears. Same names the iced version wrote, so settings
/// files from before the move to egui still load.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    System,
    Light,
    Dark,
}

impl Mode {
    /// System follows the theme file first, then the desktop. A desktop that
    /// will not say is treated as light: the document in the middle of the
    /// window is white paper either way.
    pub fn dark(self) -> bool {
        self.resolve(PALETTES.2, || {
            matches!(dark_light::detect(), Ok(dark_light::Mode::Dark))
        })
    }

    fn resolve(self, file: Option<bool>, desktop: impl FnOnce() -> bool) -> bool {
        match self {
            Mode::Light => false,
            Mode::Dark => true,
            Mode::System => file.unwrap_or_else(desktop),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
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
    /// Outlines, grips and guides drawn over the white sheet.
    pub on_paper: Color32,
    /// Text and icons over the primary.
    pub on_primary: Color32,
    /// What a closed pick list is filled with.
    pub pick: Color32,
    pub success: Color32,
    pub danger: Color32,
}

const LIGHT: Palette = Palette {
    desk: Color32::from_rgb(0xF2, 0xF7, 0xFC),
    surface: Color32::WHITE,
    border: Color32::from_rgb(0xC5, 0xD2, 0xDE),
    text: Color32::from_rgb(0x17, 0x32, 0x4D),
    weak: Color32::from_rgb(0x7E, 0x96, 0xAE),
    primary: Color32::from_rgb(0x00, 0x66, 0xCC),
    strong: Color32::from_rgb(0x00, 0x52, 0xA3),
    on_paper: Color32::from_rgb(0x00, 0x66, 0xCC),
    on_primary: Color32::WHITE,
    pick: Color32::from_rgb(0xC7, 0xD8, 0xE8),
    success: Color32::from_rgb(0x00, 0x87, 0x58),
    danger: Color32::from_rgb(0xD9, 0x36, 0x4F),
};

const DARK: Palette = Palette {
    desk: Color32::from_rgb(0x16, 0x22, 0x2E),
    surface: Color32::from_rgb(0x22, 0x38, 0x4E),
    border: Color32::from_rgb(0x35, 0x50, 0x6B),
    text: Color32::from_rgb(0xE8, 0xEE, 0xF4),
    weak: Color32::from_rgb(0x78, 0x88, 0x9E),
    primary: Color32::from_rgb(0x4F, 0xA3, 0xFF),
    strong: Color32::from_rgb(0x7A, 0xBA, 0xFF),
    on_paper: Color32::from_rgb(0x4F, 0xA3, 0xFF),
    on_primary: Color32::WHITE,
    pick: Color32::from_rgb(0x16, 0x22, 0x2E),
    success: Color32::from_rgb(0x00, 0xCC, 0x85),
    danger: Color32::from_rgb(0xFF, 0x5E, 0x73),
};

/// The light and the dark palette, and whether the file asks for dark, after
/// the theme file: `theme.json` next to the settings, or else
/// `desktop-theme.json`, which several apps share. Read once, at start.
static PALETTES: LazyLock<(Palette, Palette, Option<bool>)> = LazyLock::new(|| {
    // Tests check the design's own colours, whatever the desktop uses.
    let file = if cfg!(test) { None } else { theme_file() };
    let (light, dark) = themed(file.as_deref());
    (light, dark, file_dark(file.as_deref()))
});

fn theme_file() -> Option<String> {
    let settings = crate::settings::path()?;
    let own = settings.with_file_name("theme.json");
    let shared = settings.parent()?.with_file_name("desktop-theme.json");
    [own, shared].iter().find_map(|p| std::fs::read_to_string(p).ok())
}

/// `None` when there is no file, or it does not name a mode.
fn file_dark(json: Option<&str>) -> Option<bool> {
    let file: serde_json::Value = serde_json::from_str(json?).ok()?;
    match file["mode"].as_str()? {
        "dark" => Some(true),
        "light" => Some(false),
        _ => None,
    }
}

/// The file describes one mode and leaves the other as designed. A colour that
/// is missing or wrong keeps the built-in one.
fn themed(json: Option<&str>) -> (Palette, Palette) {
    let (mut light, mut dark) = (LIGHT, DARK);
    let Some(json) = json else {
        return (light, dark);
    };
    let file: serde_json::Value = match serde_json::from_str(json) {
        Ok(file) => file,
        Err(error) => {
            eprintln!("theme file: {error}");
            return (light, dark);
        }
    };
    let p = if file["mode"] == "light" { &mut light } else { &mut dark };
    let color = |key: &str| Color32::from_hex(file["colors"][key].as_str()?).ok();
    for (key, slot) in [
        ("background", &mut p.desk),
        ("surface", &mut p.surface),
        ("border", &mut p.border),
        ("text", &mut p.text),
        ("muted", &mut p.weak),
        ("elevated", &mut p.pick),
        ("success", &mut p.success),
        ("error", &mut p.danger),
    ] {
        *slot = color(key).unwrap_or(*slot);
    }
    if let Some(accent) = color("accent") {
        p.primary = accent;
        // Under the pointer: a step towards the text, whichever the mode.
        p.strong = accent.lerp_to_gamma(p.text, 0.3);
        let [r, g, b, _] = accent.to_array().map(u32::from);
        let bright = 299 * r + 587 * g + 114 * b >= 150_000;
        p.on_primary = color("on_accent").unwrap_or(if bright { Color32::BLACK } else { Color32::WHITE });
        // A pale accent would vanish on the sheet, which stays white.
        p.on_paper = if contrast_with_white(accent) >= 2.5 {
            accent
        } else {
            LIGHT.primary
        };
    }
    (light, dark)
}

/// WCAG contrast ratio, from 1 (white) to 21 (black).
fn contrast_with_white(color: Color32) -> f32 {
    let c = egui::Rgba::from(color);
    1.05 / (0.2126 * c.r() + 0.7152 * c.g() + 0.0722 * c.b() + 0.05)
}

/// Bootstrap Italia is square: 4 px, not the 8-12 px of a rounded design.
pub const RADIUS: u8 = 4;

const SEMIBOLD: &str = "Titillium Web SemiBold";
const LUCIDE: &str = "lucide";

/// Lucide code points, as `scripts/lucide.py` cut the font.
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
        &PALETTES.1
    } else {
        &PALETTES.0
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
            &include_bytes!("../fonts/TitilliumWeb-Regular.ttf")[..],
        ),
        (
            SEMIBOLD,
            &include_bytes!("../fonts/TitilliumWeb-SemiBold.ttf")[..],
        ),
        (
            LUCIDE,
            &include_bytes!("../fonts/lucide.ttf")[..],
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

    for (theme, p) in [(egui::Theme::Light, &PALETTES.0), (egui::Theme::Dark, &PALETTES.1)] {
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
                    v.fg_stroke.color = p.on_primary;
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
                    (true, _) => (p.primary, p.on_primary),
                    (false, true) => (p.primary.gamma_multiply(0.1), p.text),
                    (false, false) => (Color32::TRANSPARENT, p.text),
                };
                v.bg_stroke = Stroke::NONE;
            })
        },
        egui::Button::new(icon(glyph, 14.0)).frame_when_inactive(chosen),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_file_or_a_broken_one_keeps_the_design() {
        assert_eq!(themed(None), (LIGHT, DARK));
        assert_eq!(themed(Some("not json")), (LIGHT, DARK));
    }

    #[test]
    fn the_file_colours_its_own_mode_one_key_at_a_time() {
        let (light, dark) = themed(Some(
            r##"{"mode":"dark","colors":{"accent":"#d8d8de","background":"#18181a","text":3}}"##,
        ));
        assert_eq!(light, LIGHT);
        assert_eq!(dark.desk, Color32::from_rgb(0x18, 0x18, 0x1A));
        assert_eq!(dark.text, DARK.text);
        // White on this accent could not be read.
        assert_eq!(dark.on_primary, Color32::BLACK);
    }

    #[test]
    fn system_follows_the_file_before_the_desktop() {
        let dark = file_dark(Some(r#"{"mode":"dark"}"#));
        assert!(Mode::System.resolve(dark, || false));
        let light = file_dark(Some(r#"{"mode":"light"}"#));
        assert!(!Mode::System.resolve(light, || true));
    }

    #[test]
    fn an_explicit_choice_beats_the_file() {
        assert!(!Mode::Light.resolve(Some(true), || true));
        assert!(Mode::Dark.resolve(Some(false), || false));
    }

    #[test]
    fn without_a_mode_the_desktop_decides() {
        for json in [
            None,
            Some("not json"),
            Some("{}"),
            Some(r#"{"mode":"auto"}"#),
        ] {
            let file = file_dark(json);
            assert!(Mode::System.resolve(file, || true));
            assert!(!Mode::System.resolve(file, || false));
        }
    }

    #[test]
    fn a_pale_accent_is_not_drawn_on_the_sheet() {
        let on_paper = |accent: &str| {
            let json = format!(r#"{{"mode":"dark","colors":{{"accent":"{accent}"}}}}"#);
            themed(Some(&json)).1.on_paper
        };
        assert_eq!(on_paper("#d8d8de"), LIGHT.primary);
        assert_eq!(on_paper("#803060"), Color32::from_rgb(0x80, 0x30, 0x60));
        let (light, dark) = themed(None);
        assert_eq!(light.on_paper, light.primary);
        assert_eq!(dark.on_paper, dark.primary);
    }
}
