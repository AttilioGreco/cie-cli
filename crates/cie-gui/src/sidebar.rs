//! The column of cards: what is being signed, how, and where the box goes.

use std::borrow::Cow;

use eframe::egui::{self, Align, Label, Layout, RichText, Sense, Stroke, TextEdit, Ui, Vec2, vec2};
use rust_i18n::t;

use cie_firma::Piece;

use crate::state::{Kind, State};
use crate::theme;

pub fn show(state: &mut State, ui: &mut Ui) {
    egui::ScrollArea::vertical().show(ui, |ui| {
        egui::Frame::new()
            .inner_margin(egui::Margin::same(16))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 18.0;
                document(state, ui);
                kind(state, ui);
                if state.shows_preview() {
                    stamp(state, ui);
                    certification(state, ui);
                }
                if let Some(stored) = &state.card.stored {
                    let who = stored
                        .holder()
                        .unwrap_or_else(|| t!("keyring.stored").into_owned());
                    section(ui, t!("keyring.stored"), |ui| {
                        ui.spacing_mut().item_spacing.y = 6.0;
                        ui.label(RichText::new(who).size(13.0));
                        if theme::quiet(ui, RichText::new(t!("keyring.forget")).size(13.0), true)
                            .clicked()
                        {
                            state.forget();
                        }
                    });
                }
                if let Some(notice) = &state.notice {
                    ui.label(RichText::new(notice).size(12.0).weak());
                }
            });
    });
}

/// A titled card. Every section is one, which is what makes the column read
/// as a list of decisions instead of a wall of controls.
fn section(ui: &mut Ui, title: Cow<str>, body: impl FnOnce(&mut Ui)) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 6.0;
        ui.label(RichText::new(title).font(theme::strong(12.0)));
        theme::card(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            body(ui);
        });
    });
}

fn document(state: &mut State, ui: &mut Ui) {
    section(ui, t!("document.section"), |ui| {
        let (Some(path), Some(bytes)) = (&state.path, &state.bytes) else {
            if theme::secondary(ui, RichText::new(t!("document.choose")).size(16.0)).clicked() {
                state.choose_document();
            }
            return;
        };

        ui.spacing_mut().item_spacing.y = 4.0;
        ui.label(RichText::new(path.file_name().unwrap_or_default().to_string_lossy()).size(14.0));
        ui.label(
            RichText::new(size_and_pages(bytes.len(), state.page_count()))
                .size(12.0)
                .weak(),
        );
        if let Some(e) = &state.open_error {
            ui.label(RichText::new(e).size(12.0).color(theme::palette(ui).danger));
        }
        ui.add_space(4.0);
        if theme::quiet(ui, RichText::new(t!("document.change")).size(13.0), true).clicked() {
            state.choose_document();
        }
    });
}

fn size_and_pages(bytes: usize, pages: usize) -> String {
    let size = if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else {
        format!("{} KB", bytes.div_ceil(1024))
    };
    match pages {
        0 => size,
        1 => format!("{size} · {}", t!("document.one_page")),
        n => format!("{size} · {}", t!("document.pages", count = n)),
    }
}

/// The circle of a radio, and the gap between it and its label: the second
/// line starts under the first.
const RADIO: f32 = 15.0;
const RADIO_GAP: f32 = 8.0;

/// A radio with its name on one line and what it means on the next. The
/// whole block answers to a click, not just the circle.
///
/// Drawn by hand: egui's radio takes its label colour from the same stroke as
/// its dot, and the design wants a blue dot beside plain text.
fn choice<V: PartialEq>(
    ui: &mut Ui,
    current: &mut V,
    value: V,
    name: Cow<str>,
    what: Cow<str>,
) -> bool {
    let p = theme::palette(ui);
    let block = ui
        .vertical(|ui| {
            // Rows as tall as their text, not as a button.
            ui.spacing_mut().interact_size.y = 0.0;
            ui.spacing_mut().item_spacing.y = 1.0;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = RADIO_GAP;
                let (dot, _) = ui.allocate_exact_size(Vec2::splat(RADIO), Sense::hover());
                let painter = ui.painter();
                painter.circle_stroke(dot.center(), RADIO / 2.0 - 0.5, Stroke::new(1.0, p.primary));
                if *current == value {
                    painter.circle_filled(dot.center(), RADIO / 4.0, p.primary);
                }
                ui.label(RichText::new(name).size(14.0));
            });
            ui.horizontal(|ui| {
                ui.add_space(RADIO + RADIO_GAP);
                ui.add(Label::new(RichText::new(what).size(11.0).weak()).wrap());
            });
        })
        .response
        .interact(Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);

    let chosen = block.clicked() && *current != value;
    if chosen {
        *current = value;
    }
    chosen
}

fn kind(state: &mut State, ui: &mut Ui) {
    section(ui, t!("kind.section"), |ui| {
        ui.spacing_mut().item_spacing.y = 12.0;
        let mut kind = state.kind;
        // PAdES only exists for a PDF that could be opened: offering it
        // otherwise is a button that fails on press.
        let mut changed = if state.document.is_some() {
            choice(
                ui,
                &mut kind,
                Kind::Pades,
                t!("kind.pades"),
                t!("kind.pades_what"),
            )
        } else {
            ui.label(RichText::new(t!("kind.pades_needs_pdf")).size(12.0).weak());
            false
        };
        changed |= choice(
            ui,
            &mut kind,
            Kind::P7m,
            t!("kind.p7m"),
            t!("kind.p7m_what"),
        );
        changed |= choice(
            ui,
            &mut kind,
            Kind::Detached,
            t!("kind.detached"),
            t!("kind.detached_what"),
        );
        if changed {
            state.set_kind(kind);
        }
    });
}

/// The box about to be signed on to this document: which template, what it
/// will say, where it sits.
fn stamp(state: &mut State, ui: &mut Ui) {
    section(ui, t!("stamp.section"), |ui| {
        ui.spacing_mut().item_spacing.y = 10.0;

        let mut chosen = state.settings.active;
        egui::ComboBox::from_id_salt("template")
            .selected_text(RichText::new(&state.settings.active().name).size(13.0))
            .width(ui.available_width())
            .show_ui(ui, |ui| {
                for (index, template) in state.settings.templates.iter().enumerate() {
                    ui.selectable_value(&mut chosen, index, &template.name);
                }
            });
        if chosen != state.settings.active {
            state.choose_template(chosen);
        }

        if theme::secondary(ui, RichText::new(t!("template.edit")).size(13.0)).clicked() {
            state.show_templates();
        }

        // A template whose picture has gone missing still signs - without the
        // picture. This is the only warning before it happens.
        if state.settings.active().holds(&Piece::Image) && state.signature.is_none() {
            let danger = theme::palette(ui).danger;
            ui.label(
                RichText::new(t!("template.picture_missing"))
                    .size(11.0)
                    .color(danger),
            );
        }

        ui.separator();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.label(RichText::new(t!("stamp.reason")).size(13.0));
            if ui
                .add(
                    TextEdit::singleline(&mut state.reason)
                        .desired_width(f32::INFINITY)
                        .margin(vec2(6.0, 5.0)),
                )
                .changed()
            {
                state.settle();
            }
        });
        if theme::quiet(
            ui,
            RichText::new(t!("stamp.add")).size(13.0),
            state.document.is_some(),
        )
        .clicked()
        {
            state.add_stamp();
        }
        if !state.placed.is_empty()
            && theme::quiet(ui, RichText::new(t!("stamp.remove")).size(13.0), true).clicked()
        {
            state.remove_stamp();
        }
        if !state.placed.is_empty() {
            ui.label(
                RichText::new(t!("stamp.box_count", count = state.placed.len() + 1))
                    .size(11.0)
                    .weak(),
            );
        }
        if theme::quiet(ui, RichText::new(t!("stamp.reset")).size(13.0), true).clicked() {
            state.propose_stamp();
        }
        ui.add(Label::new(RichText::new(t!("stamp.facsimile")).size(11.0).weak()).wrap());
    });
}

/// Certification: a permission written into the document, not part of the box.
fn certification(state: &mut State, ui: &mut Ui) {
    section(ui, t!("stamp.certify_section"), |ui| {
        ui.spacing_mut().item_spacing.y = 12.0;
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(
                vec2(ui.available_width() - 25.0, 0.0),
                Layout::top_down(Align::Min),
                |ui| {
                    ui.add(
                        Label::new(RichText::new(t!("stamp.certify_intro")).size(12.0).weak())
                            .wrap(),
                    )
                },
            );
            ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                help(ui, t!("stamp.certify_what"))
            });
        });

        // From the one that forbids nothing to the one that forbids everything.
        let levels = [
            (
                None,
                t!("stamp.certify_none"),
                t!("stamp.certify_none_what"),
            ),
            (Some(3), t!("stamp.certify_3"), t!("stamp.certify_3_what")),
            (Some(2), t!("stamp.certify_2"), t!("stamp.certify_2_what")),
            (Some(1), t!("stamp.certify_1"), t!("stamp.certify_1_what")),
        ];
        for (level, name, what) in levels {
            if choice(ui, &mut state.certify, level, name, what) {
                state.settle();
            }
        }
    });
}

/// A round `?` that explains a setting a moment after the pointer stops on it.
fn help(ui: &mut Ui, what: Cow<str>) {
    const SIDE: f32 = 17.0;
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(SIDE), Sense::hover());
    let p = theme::palette(ui);
    ui.painter().circle_stroke(
        rect.center(),
        SIDE / 2.0 - 0.5,
        Stroke::new(1.0, p.text.gamma_multiply(0.35)),
    );
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        "?",
        theme::strong(11.0),
        p.weak,
    );
    response.on_hover_ui(|ui| {
        ui.set_max_width(280.0);
        ui.label(RichText::new(what).size(12.0));
    });
}
