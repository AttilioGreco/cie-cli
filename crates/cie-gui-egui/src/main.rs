//! Signing with the CIE, with the document in front of you - the egui port.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod board;
mod editor;
mod preview;
#[path = "../../cie-gui/src/settings.rs"]
mod settings;
mod sidebar;
mod sign;
#[path = "../../cie-gui/src/snap.rs"]
mod snap;
mod state;
mod theme;

use cie_lib::Presence;
use eframe::egui::containers::menu::{MenuBar, MenuButton};
use eframe::egui::{self, Align, Button, Key, KeyboardShortcut, Layout, Modifiers, RichText, Ui};
use rust_i18n::t;

use state::{Phase, State};
use theme::{Mode, icon};

rust_i18n::i18n!("../../locales", fallback = "it");

/// The application bar, and the action bar under everything.
const BAR: f32 = 40.0;
const ACTION_BAR: f32 = 64.0;
/// Fixed on purpose: the page has all the elasticity that matters.
const SIDEBAR: f32 = 340.0;

fn main() -> eframe::Result {
    // Silent unless RUST_LOG asks: the reader problems only show up in the field.
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();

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
        about_panel(self, ui);
        if self.templates_open && matches!(self.phase, Phase::Idle) {
            editor::panel(self, ui);
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        // A drag release or focus change might never arrive before closing.
        self.settle();
    }
}

impl State {
    /// Shortcuts and dropped files. A field with the cursor in it keeps its
    /// own arrows.
    fn input(&mut self, ctx: &egui::Context) {
        let pressed = |modifiers, key| ctx.input_mut(|i| i.consume_key(modifiers, key));
        if pressed(Modifiers::COMMAND, Key::Q) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        // The modal covers widget input, but these shortcuts and drops read raw events.
        if self.about_open {
            if pressed(Modifiers::NONE, Key::Escape) {
                self.about_open = false;
            }
            return;
        }
        if !matches!(self.phase, Phase::Idle) {
            return;
        }
        if self.templates_open
            && !egui::Popup::is_any_open(ctx)
            && pressed(Modifiers::NONE, Key::Escape)
        {
            editor::cancel_drag(ctx);
            self.escape();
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

        if pressed(Modifiers::COMMAND, Key::T) {
            self.show_templates();
        }
        // egui also matches unrequested Shift, so redo must get first refusal.
        if pressed(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z)
            || pressed(Modifiers::COMMAND, Key::Y)
        {
            self.redo();
        } else if pressed(Modifiers::COMMAND, Key::Z) {
            self.undo();
        }
        if self.templates_open
            && (pressed(Modifiers::NONE, Key::Delete) || pressed(Modifiers::NONE, Key::Backspace))
        {
            self.remove_piece();
            self.settle();
        }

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
fn app_bar(state: &mut State, ui: &mut Ui) {
    ui.horizontal_centered(|ui| {
        ui.spacing_mut().item_spacing.x = 20.0;
        MenuBar::new()
            .style(|style: &mut egui::Style| {
                egui::containers::menu::menu_style(style);
                style.spacing.button_padding = egui::vec2(10.0, 7.0);
            })
            .ui(ui, |ui| {
                let ctx = ui.ctx().clone();
                let title = |label| {
                    MenuButton::from_button(
                        Button::new(RichText::new(label).size(14.0)).frame_when_inactive(false),
                    )
                };
                let entry = |label, key| {
                    Button::new(label).shortcut_text(
                        ctx.format_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, key)),
                    )
                };

                title(t!("menu.file")).ui(ui, |ui| {
                    ui.set_min_width(220.0);
                    if ui.add(entry(t!("menu.open_document"), Key::O)).clicked() {
                        ui.close();
                        state.choose_document();
                    }
                    if state.path.is_some() && ui.add(entry(t!("menu.save_as"), Key::S)).clicked() {
                        ui.close();
                        state.choose_output();
                    }
                    if ui.add(entry(t!("menu.quit"), Key::Q)).clicked() {
                        ui.close();
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                });
                title(t!("menu.settings")).ui(ui, |ui| {
                    if ui.add(entry(t!("menu.templates"), Key::T)).clicked() {
                        ui.close();
                        state.show_templates();
                    }
                    ui.menu_button(t!("theme.title"), |ui| {
                        ui.set_min_width(160.0);
                        for (mode, label) in [
                            (Mode::System, t!("theme.system")),
                            (Mode::Light, t!("theme.light")),
                            (Mode::Dark, t!("theme.dark")),
                        ] {
                            let mut button = Button::new(label);
                            if state.mode == mode {
                                button = button.right_text("✓");
                            }
                            if ui.add(button).clicked() {
                                ui.close();
                                state.set_theme(mode);
                            }
                        }
                    });
                });
                if theme::plain(ui, RichText::new(t!("menu.about")).size(14.0)).clicked() {
                    state.settle();
                    state.templates_open = false;
                    state.selected = None;
                    state.about_open = true;
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    card_badge(state, ui)
                });
            });
    });
}

fn about_panel(state: &mut State, ui: &Ui) {
    if !state.about_open {
        return;
    }

    let git_authors = env!("CIE_GIT_AUTHORS");
    let (authors, separator) = if git_authors.is_empty() {
        (env!("CARGO_PKG_AUTHORS"), ':')
    } else {
        (git_authors, ';')
    };
    let frame = theme::card(ui).inner_margin(egui::Margin::same(24));
    egui::Modal::new(egui::Id::unique("about"))
        .frame(frame)
        .show(ui.ctx(), |ui| {
            ui.set_width(480.0 - frame.total_margin().sum().x);
            ui.spacing_mut().item_spacing.y = 14.0;
            ui.label(RichText::new(t!("app.title")).font(theme::strong(19.0)));
            ui.label(RichText::new(t!("about.tagline")).size(13.0).weak());
            egui::Grid::new("about_details")
                .spacing([8.0, 4.0])
                .min_col_width(110.0)
                .show(ui, |ui| {
                    let authors = authors
                        .split(separator)
                        .filter(|name| !name.is_empty())
                        .collect::<Vec<_>>()
                        .join("\n");
                    for (label, value) in [
                        (t!("about.version"), env!("CARGO_PKG_VERSION").into()),
                        (t!("about.build"), env!("CIE_GIT_DESCRIBE").into()),
                        (t!("about.authors"), authors.into()),
                        (t!("about.licence"), t!("about.mit")),
                        (t!("about.source"), env!("CARGO_PKG_REPOSITORY").into()),
                    ] {
                        if !value.is_empty() {
                            ui.label(RichText::new(label).size(12.0).weak());
                            ui.label(RichText::new(value).size(13.0));
                            ui.end_row();
                        }
                    }
                });
            ui.label(
                RichText::new(t!("sign.eku_warning"))
                    .size(12.0)
                    .color(theme::palette(ui).danger),
            );
            ui.label(RichText::new(t!("about.credits_egui")).size(11.0).weak());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if theme::primary(ui, RichText::new(t!("sign.close")), true).clicked() {
                    state.about_open = false;
                }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_closes_about_but_keeps_signing_open() {
        let ctx = egui::Context::default();
        let mut state = State::new(&ctx);
        theme::install(&ctx, state.mode);
        let escape = || egui::RawInput {
            events: vec![egui::Event::Key {
                key: Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            }],
            ..Default::default()
        };
        state.about_open = true;

        ctx.run_ui(escape(), |ui| {
            state.input(ui.ctx());
            about_panel(&mut state, ui);
        })
        .textures_delta
        .clear();

        assert!(!state.about_open);
        assert!(matches!(state.phase, Phase::Idle));

        state.phase = Phase::Running { step: 0 };
        ctx.run_ui(escape(), |ui| {
            state.input(ui.ctx());
            sign::panel(&mut state, ui);
        })
        .textures_delta
        .clear();

        assert!(matches!(state.phase, Phase::Running { step: 0 }));
    }
}
