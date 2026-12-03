//! Signing with the CIE, with the document in front of you - the egui port.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod board;
mod preview;
#[path = "../../cie-gui/src/settings.rs"]
mod settings;
mod sidebar;
mod sign;
#[path = "../../cie-gui/src/snap.rs"]
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "Anchors::around is the template editor's, phase 4"
    )
)]
mod snap;
mod state;
mod theme;

use cie_lib::Presence;
use eframe::egui::{self, Align, Key, Layout, Modifiers, RichText, Ui};
use rust_i18n::t;

use state::{Phase, State};
use theme::icon;

rust_i18n::i18n!("../../locales", fallback = "it");

/// The application bar, and the action bar under everything.
const BAR: f32 = 40.0;
const ACTION_BAR: f32 = 64.0;
/// Fixed on purpose: the page has all the elasticity that matters.
const SIDEBAR: f32 = 340.0;

fn main() -> eframe::Result {
    // The desktop's language, falling back to Italian: this is a tool for an
    // Italian identity document.
    if let Some(lang) = std::env::var("LANG").ok().and_then(|l| {
        let code = l.split(['_', '.']).next()?.to_string();
        (!code.is_empty() && code != "C").then_some(code)
    }) {
        rust_i18n::set_locale(&lang);
    }

    let title = t!("app.title").into_owned();
    let mut viewport = egui::ViewportBuilder::default()
        .with_title(&title)
        .with_app_id("cie-gui")
        .with_inner_size([1280.0, 880.0])
        .with_min_inner_size([1000.0, 680.0]);
    if let Ok(icon) =
        eframe::icon_data::from_png_bytes(include_bytes!("../../cie-gui/icons/256x256.png"))
    {
        viewport = viewport.with_icon(icon);
    }

    eframe::run_native(
        &title,
        eframe::NativeOptions {
            viewport,
            renderer: eframe::Renderer::Glow,
            ..Default::default()
        },
        Box::new(|cc| {
            let state = State::new(&cc.egui_ctx);
            theme::install(&cc.egui_ctx, state.mode);
            Ok(Box::new(state))
        }),
    )
}

impl eframe::App for State {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.poll();
        self.input(ui.ctx());

        egui::Panel::top("app_bar")
            .exact_size(BAR)
            .resizable(false)
            .frame(theme::bar(ui).inner_margin(egui::Margin::symmetric(12, 0)))
            .show(ui, |ui| app_bar(self, ui));
        egui::Panel::bottom("action_bar")
            .exact_size(ACTION_BAR)
            .resizable(false)
            .frame(theme::bar(ui).inner_margin(egui::Margin::symmetric(16, 12)))
            .show(ui, |ui| action_bar(self, ui));
        egui::Panel::right("sidebar")
            .exact_size(SIDEBAR)
            .resizable(false)
            .frame(theme::bar(ui))
            .show(ui, |ui| sidebar::show(self, ui));
        egui::CentralPanel::default()
            .frame(theme::desk(ui))
            .show(ui, |ui| board::desk(self, ui));
        sign::panel(self, ui);
    }
}

impl State {
    /// Shortcuts and dropped files. Keys only count when no widget has the
    /// keyboard: a field with the cursor in it keeps its own arrows.
    fn input(&mut self, ctx: &egui::Context) {
        // The modal covers widget input, but these shortcuts and drops read raw events.
        if !matches!(self.phase, Phase::Idle) {
            return;
        }
        if let Some(path) = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .next()
        }) {
            self.open(path);
        }
        if ctx.memory(|m| m.focused().is_some()) {
            return;
        }

        let pressed = |modifiers, key| ctx.input_mut(|i| i.consume_key(modifiers, key));
        if pressed(Modifiers::NONE, Key::ArrowLeft) || pressed(Modifiers::NONE, Key::PageUp) {
            self.turn(false);
        }
        if pressed(Modifiers::NONE, Key::ArrowRight) || pressed(Modifiers::NONE, Key::PageDown) {
            self.turn(true);
        }
        if pressed(Modifiers::COMMAND, Key::Plus) || pressed(Modifiers::COMMAND, Key::Equals) {
            self.zoom_by(Some(1));
        }
        if pressed(Modifiers::COMMAND, Key::Minus) {
            self.zoom_by(Some(-1));
        }
        if pressed(Modifiers::COMMAND, Key::Num0) {
            self.zoom_by(None);
        }
        if pressed(Modifiers::COMMAND, Key::O) {
            self.choose_document();
        }
        if pressed(Modifiers::COMMAND, Key::S) {
            self.choose_output();
        }
    }
}

/// The menus on the left, and on the right who the card says you are.
///
/// ponytail: the titles open nothing yet; the menus arrive in phase 3.
fn app_bar(state: &mut State, ui: &mut Ui) {
    ui.horizontal_centered(|ui| {
        ui.spacing_mut().item_spacing.x = 20.0;
        for title in [t!("menu.file"), t!("menu.settings"), t!("menu.about")] {
            theme::plain(ui, RichText::new(title).size(14.0));
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            card_badge(state, ui)
        });
    });
}

/// The whole badge is a button: a reader plugged in after the window opened
/// is the ordinary case, and it has to be one click from being looked at again.
fn card_badge(state: &mut State, ui: &mut Ui) {
    let (label, known) = match (state.card.presence, &state.card.id) {
        (_, Some(id)) => {
            let who = state.card.stored.as_ref().and_then(|s| s.holder());
            (
                who.map_or_else(|| id.clone(), |who| format!("{who} · {id}")),
                true,
            )
        }
        _ if state.looking() => (t!("card.looking").into_owned(), false),
        (Presence::Card, None) => (t!("card.foreign").into_owned(), false),
        (Presence::Empty, _) => (t!("card.no_card").into_owned(), false),
        (Presence::NoReader, _) => (t!("card.no_reader").into_owned(), false),
        (Presence::Unknown, _) => (t!("card.unknown").into_owned(), false),
    };

    let p = theme::palette(ui);
    let glyph = theme::icon(
        if state.looking() {
            icon::REREAD
        } else {
            icon::CARD
        },
        14.0,
    )
    .color(if known {
        p.primary
    } else {
        p.text.gamma_multiply(0.55)
    });

    let face = (glyph, " ", RichText::new(label).size(13.0));
    if theme::quiet(ui, face, state.can_look())
        .on_hover_text(t!("card.reread"))
        .clicked()
    {
        state.look();
    }
}

/// Where the file will land, and the one button that matters.
fn action_bar(state: &mut State, ui: &mut Ui) {
    ui.horizontal_centered(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        if state.path.is_some() {
            ui.label(RichText::new("→").size(17.0));
            ui.label(RichText::new(state.output.display().to_string()).size(13.0));
            if theme::quiet(ui, RichText::new(t!("document.change")).size(16.0), true).clicked() {
                state.choose_output();
            }
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            sign_button(state, ui)
        });
    });
}

/// Firma, and - when it is dead - what it is waiting for.
fn sign_button(state: &mut State, ui: &mut Ui) {
    let face = RichText::new(t!("sign.action")).font(theme::strong(15.0));
    let response = theme::primary(ui, face, state.can_sign());
    if response.clicked() {
        state.sign();
    }

    // Nothing open explains itself from the middle of the desk.
    if state.can_sign() || state.bytes.is_none() || state.card.here() {
        return;
    }
    response.on_disabled_hover_text(match state.card.presence {
        Presence::NoReader => t!("sign.needs_reader"),
        _ => t!("sign.needs_card"),
    });
}
