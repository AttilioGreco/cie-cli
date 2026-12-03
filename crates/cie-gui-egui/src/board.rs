//! The desk: the page with the signature box over it, and the pager under it.
//!
//! Everything about the box is in fractions of the page (`0..1`, y
//! downwards), as in cie-gui's `view::stamp` and `view::board`.

use eframe::egui::{
    self, Align2, Color32, CursorIcon, FontId, Painter, Pos2, Rect, RichText, Sense, Shape, Stroke,
    StrokeKind, TextureOptions, Ui, UiBuilder, pos2, vec2,
};
use rust_i18n::t;

use cie_firma::{Drawn, Ink, Vertical};

use crate::preview::{Grab, move_stamp, resize_stamp};
use crate::snap::{self, Anchors, Drag};
use crate::state::State;
use crate::theme::{self, icon};

/// Side of the corner grips, in pixels, and how much bigger the place to grab
/// one is than what is drawn.
pub(crate) const GRIP: f32 = 6.0;
pub(crate) const SLACK: f32 = 1.8;

/// Room around the sheet, and the pager's row under it.
const PAD: f32 = 20.0;
const PAGER: f32 = 32.0;

pub fn desk(state: &mut State, ui: &mut Ui) {
    if state.bytes.is_none() {
        return empty(state, ui);
    }
    if !state.shows_preview() {
        let why = if state.document.is_none() && state.open_error.is_some() {
            t!("document.unreadable")
        } else {
            t!("document.not_a_pdf")
        };
        ui.centered_and_justified(|ui| ui.label(RichText::new(why).weak()));
        return;
    }

    // At 1:1 the page fits and nothing scrolls, so the wheel turns pages.
    // Zoomed in it belongs to the scroll area.
    if state.zoom <= 1.0 && ui.rect_contains_pointer(ui.max_rect()) {
        let turns: Vec<bool> = ui.input(|i| {
            i.events
                .iter()
                .filter_map(|e| match e {
                    egui::Event::MouseWheel {
                        delta, modifiers, ..
                    } if delta.y != 0.0 && !modifiers.command => Some(delta.y < 0.0),
                    _ => None,
                })
                .collect()
        });
        for forward in turns {
            state.turn(forward);
        }
    }

    let whole = ui.max_rect();
    let room = Rect::from_min_max(
        whole.min + vec2(PAD, 16.0 + PAD),
        whole.max - vec2(PAD, 16.0 + PAGER + 8.0 + PAD),
    );
    ui.scope_builder(UiBuilder::new().max_rect(room), |ui| sheet(state, ui));

    let row = Rect::from_min_size(
        pos2(whole.left(), room.bottom() + PAD + 8.0),
        vec2(whole.width(), PAGER),
    );
    ui.scope_builder(UiBuilder::new().max_rect(row), |ui| pager(state, ui));
}

fn empty(state: &mut State, ui: &mut Ui) {
    ui.add_space((ui.available_height() - 72.0).max(0.0) / 2.0);
    ui.vertical_centered(|ui| {
        ui.spacing_mut().item_spacing.y = 16.0;
        ui.heading(t!("document.drop_here"));
        if theme::secondary(ui, RichText::new(t!("document.or_choose")).size(16.0)).clicked() {
            state.choose_document();
        }
    });
}

/// The page, fitted to the room and then zoomed; past the room it scrolls.
fn sheet(state: &mut State, ui: &mut Ui) {
    let Some(doc) = &state.document else { return };
    let room = ui.max_rect().size();
    let ratio = doc.aspect_ratio(state.page);
    let fit = if room.x / ratio > room.y {
        vec2(room.y * ratio, room.y)
    } else {
        vec2(room.x, room.x / ratio)
    };
    let size = fit * state.zoom;
    if !(size.x >= 1.0 && size.y >= 1.0) {
        return;
    }

    let key = (state.page, state.render_width());
    if state.page_image.as_ref().is_none_or(|(k, _)| *k != key) {
        let image = doc.render(state.page, key.1);
        // Mipmaps: the bitmap is far wider than the page on screen, and plain
        // linear filtering would shimmer the text.
        let options = TextureOptions::LINEAR.with_mipmap_mode(Some(egui::TextureFilter::Linear));
        state.page_image = Some((key, ui.ctx().load_texture("pagina", image, options)));
    }

    egui::ScrollArea::both().auto_shrink(false).show(ui, |ui| {
        let (area, _) = ui.allocate_exact_size(size.max(room), Sense::hover());
        let page = Rect::from_center_size(area.center(), size);
        if let Some((_, texture)) = &state.page_image {
            ui.painter().image(
                texture.id(),
                page,
                Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        }
        stamp(state, ui, page);
    });
}

/// The box: dragged by its body, resized by its corners, latching on to the
/// page's lines unless Alt says otherwise.
fn stamp(state: &mut State, ui: &mut Ui, page: Rect) {
    let Some(doc) = &state.document else { return };
    let page_pt = doc.display_size(state.page);
    let boxed = share(page, state.stamp);
    let id = ui.scope_id().with("stamp");

    // Register the boxes in paint order so the active box and its grips win overlaps.
    let mut picked = None;
    for (index, &(on_page, stamp)) in state.placed.iter().enumerate() {
        if on_page != state.page {
            continue;
        }
        let rect = share(page, stamp);
        let response = ui.interact(rect, id.with(("placed", index)), Sense::click());
        if response.hovered() && ui.rect_contains_pointer(rect) {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        if response.clicked()
            && let Some(at) = response
                .interact_pointer_pos()
                .filter(|&p| response.interact_rect.contains(p))
        {
            picked = Some((index, at));
        }
    }

    let body = ui.interact(boxed, id, Sense::drag());
    let mut held = vec![(body, Grab::Body)];
    // After the body, so the corners win where the two overlap.
    let reach = vec2(
        (boxed.width() / 3.0).min(grip(boxed) * SLACK),
        (boxed.height() / 3.0).min(grip(boxed) * SLACK),
    );
    for (i, corner) in corners(boxed).into_iter().enumerate() {
        let r = ui.interact(
            Rect::from_center_size(corner, reach * 2.0),
            id.with(i),
            Sense::drag(),
        );
        held.push((r, Grab::Corner(i)));
    }
    let picked = picked.filter(|&(_, at)| !held.iter().any(|(r, _)| r.interact_rect.contains(at)));

    let anchors = Anchors::page(page_pt);
    // Alt inverts the setting rather than only switching latching off.
    let latching = state.settings.snapping != ui.input(|i| i.modifiers.alt);
    let reach = if latching {
        (
            snap::REACH_PX / page.width(),
            snap::REACH_PX / page.height(),
        )
    } else {
        (0.0, 0.0)
    };

    for (response, grab) in held {
        let cursor = match grab {
            _ if response.dragged() => CursorIcon::Grabbing,
            Grab::Body => CursorIcon::Grab,
            Grab::Corner(0 | 3) => CursorIcon::ResizeNwSe,
            Grab::Corner(_) => CursorIcon::ResizeNeSw,
        };
        let response = response.on_hover_cursor(cursor);

        if response.drag_started() {
            state.drag = Some(Drag::from(state.stamp));
        }
        if response.dragged() {
            let moved = match grab {
                Grab::Body => {
                    let delta = response.drag_delta();
                    let Some(drag) = state.drag.as_mut() else {
                        continue;
                    };
                    drag.slide(
                        (delta.x / page.width(), delta.y / page.height()),
                        &anchors,
                        reach,
                        move_stamp,
                    )
                }
                Grab::Corner(i) => {
                    let Some(p) = response.interact_pointer_pos() else {
                        continue;
                    };
                    let at = (
                        (p.x - page.left()) / page.width(),
                        (p.y - page.top()) / page.height(),
                    );
                    resize_stamp(state.stamp, i, snap::point(at, &anchors, reach))
                }
            };
            // Only while something latches: a guide on a box put down by hand
            // would claim a snap that was switched off.
            state.guides = if latching {
                snap::touching(moved, &anchors)
            } else {
                Default::default()
            };
            state.stamp_changed(moved);
        }
        // The box was moved a frame at a time; the template keeps the size it
        // ended up at.
        if response.drag_stopped() {
            state.drag = None;
            state.guides = Default::default();
            state.settle();
        }
    }

    if let Some((index, _)) = picked {
        state.pick_stamp(index);
    }
    paint_stamps(state, ui, page, page_pt.0);
}

fn paint_stamps(state: &State, ui: &Ui, page: Rect, page_width_pt: f32) {
    let painter = ui.painter();
    let accent = theme::palette(ui).primary;

    let facts = cie_firma::Facts::preview(
        state.known_holder().as_ref(),
        (!state.reason.trim().is_empty()).then(|| state.reason.trim()),
    );
    let pieces = state.settings.active().resolve(&facts);
    let paint = |stamp: [f32; 4], opacity| {
        let rect = share(page, stamp);
        let box_width_pt = (stamp[2] - stamp[0]) * page_width_pt;
        paint_stamp(state, painter, rect, &pieces, box_width_pt, opacity);
        rect
    };
    for &(_, stamp) in state
        .placed
        .iter()
        .filter(|(on_page, _)| *on_page == state.page)
    {
        painter.rect_stroke(
            paint(stamp, 0.8),
            0.0,
            Stroke::new(1.0, accent.gamma_multiply(0.45)),
            StrokeKind::Middle,
        );
    }

    let boxed = paint(state.stamp, 1.0);
    painter.rect_stroke(boxed, 0.0, Stroke::new(1.5, accent), StrokeKind::Middle);
    paint_grips(painter, boxed, grip(boxed), accent);

    // Across the page, not the box: what they say is where the box landed on
    // the sheet.
    paint_guides(painter, page, &state.guides, accent);
}

pub(crate) fn paint_grips(painter: &Painter, rect: Rect, side: f32, color: Color32) {
    for c in corners(rect) {
        painter.rect_filled(Rect::from_center_size(c, vec2(side, side)), 0.0, color);
    }
}

pub(crate) fn paint_guides(
    painter: &Painter,
    area: Rect,
    (xs, ys): &(Vec<f32>, Vec<f32>),
    accent: Color32,
) {
    // Dashed so a guide along an outline still reads.
    let stroke = Stroke::new(1.0, accent.gamma_multiply(0.9));
    for x in xs {
        let at = area.left() + x * area.width();
        painter.extend(Shape::dashed_line(
            &[pos2(at, area.top()), pos2(at, area.bottom())],
            stroke,
            4.0,
            3.0,
        ));
    }
    for y in ys {
        let at = area.top() + y * area.height();
        painter.extend(Shape::dashed_line(
            &[pos2(area.left(), at), pos2(area.right(), at)],
            stroke,
            4.0,
            3.0,
        ));
    }
}

/// `box_width_pt` turns a type size in points into pixels, so a box dragged
/// twice as wide shows type at the size it will really be printed at.
pub(crate) fn paint_stamp(
    state: &State,
    painter: &Painter,
    boxed: Rect,
    pieces: &[Drawn],
    box_width_pt: f32,
    opacity: f32,
) {
    let template = state.settings.active();
    let mut painter = painter.clone();
    painter.multiply_opacity(opacity);
    if template.background {
        painter.rect_filled(boxed, 0.0, Color32::WHITE);
    }
    if template.border {
        painter.rect_stroke(
            boxed,
            0.0,
            Stroke::new(1.0, Color32::from_gray(51)),
            StrokeKind::Inside,
        );
    }

    let px_per_pt = boxed.width() / box_width_pt.max(1.0);
    for drawn in pieces {
        let area = share(boxed, drawn.placed.rect);
        // The renderer clips to the piece's rectangle, so the preview does too.
        let painter = painter.with_clip_rect(area);
        match &drawn.ink {
            Ink::Picture => {
                let Some(signature) = &state.signature else {
                    continue;
                };
                let (w, h) = cie_firma::fit(
                    signature.image.aspect_ratio(),
                    (area.width(), area.height()),
                );
                let slack = (area.width() - w, area.height() - h);
                let min = pos2(
                    area.left() + cie_firma::across(drawn.placed.align, slack.0),
                    area.top()
                        + match drawn.placed.vertical {
                            Vertical::Top => 0.0,
                            Vertical::Middle => slack.1 / 2.0,
                            Vertical::Bottom => slack.1,
                        },
                );
                painter.image(
                    signature.texture.id(),
                    Rect::from_min_size(min, vec2(w, h)),
                    Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)),
                    Color32::WHITE,
                );
            }
            Ink::Line(text) => {
                // ponytail: half-pixel steps, so a box being resized does not
                // fill the font atlas with a size per frame.
                let size = (drawn.placed.size * px_per_pt * 2.0).round() / 2.0;
                if size < 4.0 {
                    continue;
                }
                // Placed by the width Helvetica will give the line, not the
                // width Titillium gives it here.
                let width = drawn.placed.width_of(text) * px_per_pt;
                let x = area.left() + cie_firma::across(drawn.placed.align, area.width() - width);
                let font = if drawn.placed.bold {
                    theme::strong(size)
                } else {
                    FontId::proportional(size)
                };
                painter.text(
                    pos2(x, area.top()),
                    Align2::LEFT_TOP,
                    text,
                    font,
                    Color32::BLACK,
                );
            }
            Ink::Nothing => {}
        }
    }
}

/// Pages on the left, zoom on the right, latching last.
fn pager(state: &mut State, ui: &mut Ui) {
    centred_row(ui, |ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        let step = |ui: &mut Ui, glyph: &str, enabled: bool| {
            theme::quiet(ui, RichText::new(glyph).size(14.0), enabled).clicked()
        };
        // The triangles come from the Hack fallback, which draws them small.
        let triangle = |ui: &mut Ui, glyph: &str, enabled: bool| {
            theme::quiet(ui, RichText::new(glyph).size(18.0), enabled).clicked()
        };

        if triangle(ui, "◀", state.page > 0) {
            state.turn(false);
        }
        ui.label(
            RichText::new(t!(
                "stamp.page",
                current = state.page + 1,
                total = state.page_count()
            ))
            .size(13.0),
        );
        if triangle(ui, "▶", state.page + 1 < state.page_count()) {
            state.turn(true);
        }
        ui.add_space(24.0);
        if step(ui, "−", state.zoom > 1.0) {
            state.zoom_by(Some(-1));
        }
        let percent = RichText::new(format!("{:.0}%", state.zoom * 100.0)).size(12.0);
        if theme::quiet(ui, percent, true).clicked() {
            state.zoom_by(None);
        }
        if step(ui, "+", state.zoom < 8.0) {
            state.zoom_by(Some(1));
        }
        ui.add_space(24.0);
        let snapping = state.settings.snapping;
        if theme::tool(ui, icon::SNAP, snapping).clicked() {
            state.set_snapping(!snapping);
        }
    });
}

/// A row centred across the available width. egui lays out left to right in
/// one pass, so the width comes from the previous frame.
fn centred_row(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    let id = ui.scope_id().with("centred_row");
    let width: f32 = ui.ctx().data(|d| d.get_temp(id)).unwrap_or_default();
    let rect = ui.max_rect();
    let left = rect.center().x - width / 2.0;
    let child = Rect::from_min_max(pos2(left, rect.top()), pos2(rect.right(), rect.bottom()));
    let used = ui
        .scope_builder(
            UiBuilder::new()
                .max_rect(child)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
            add,
        )
        .response
        .rect
        .width();
    if (used - width).abs() > 0.5 {
        ui.ctx().data_mut(|d| d.insert_temp(id, used));
        ui.ctx().request_discard("centring the pager");
    }
}

pub(crate) fn share(outer: Rect, [x0, y0, x1, y1]: [f32; 4]) -> Rect {
    Rect::from_min_max(
        outer.min + vec2(x0 * outer.width(), y0 * outer.height()),
        outer.min + vec2(x1 * outer.width(), y1 * outer.height()),
    )
}

/// In the order `Grab::Corner` counts them: top left, top right, bottom left,
/// bottom right.
pub(crate) fn corners(r: Rect) -> [Pos2; 4] {
    [
        r.left_top(),
        r.right_top(),
        r.left_bottom(),
        r.right_bottom(),
    ]
}

/// [`GRIP`] on a box with room for it, a third of the shorter side otherwise,
/// so a small box keeps a body to take hold of.
pub(crate) fn grip(r: Rect) -> f32 {
    GRIP.min(r.width() / 3.0).min(r.height() / 3.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_small_box_keeps_a_body_to_take_hold_of() {
        let tiny = Rect::from_min_size(Pos2::ZERO, vec2(9.0, 30.0));
        assert_eq!(grip(tiny), 3.0);
        let roomy = Rect::from_min_size(Pos2::ZERO, vec2(200.0, 60.0));
        assert_eq!(grip(roomy), GRIP);
    }
}
