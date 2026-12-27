use cie_firma::{Align, Facts, Piece, Vertical};
use eframe::egui::{
    self, CursorIcon, Id, Layout, Margin, Modal, PointerButton, Pos2, Rect, Response, RichText,
    Sense, Shape, Stroke, StrokeKind, TextEdit, Ui, vec2,
};
use rust_i18n::t;

use crate::board::{GRIP, SLACK, corners, grip, paint_grips, paint_guides, paint_stamp, share};
use crate::preview::{Grab, move_stamp, resize_stamp};
use crate::snap::{self, Anchors, Drag};
use crate::state::State;
use crate::theme::{self, icon};

const PANEL: (f32, f32) = (900.0, 620.0);
const PALETTE_WIDTH: f32 = 170.0;
const FOOTER_HEIGHT: f32 = 64.0;
const BOARD_PADDING: i8 = 16;
const BOX_MARGIN: f32 = 10.0;

pub fn panel(state: &mut State, ui: &Ui) {
    let frame = theme::card(ui).inner_margin(Margin::same(20));
    Modal::new(Id::unique("templates"))
        .frame(frame)
        .show(ui.ctx(), |ui| {
            let margin = frame.total_margin().sum();
            ui.set_width(PANEL.0 - margin.x);
            ui.set_height(PANEL.1 - margin.y);
            ui.spacing_mut().item_spacing.y = 14.0;

            header(state, ui);
            let height = ui.available_height() - FOOTER_HEIGHT - ui.spacing().item_spacing.y;
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 16.0;
                palette(state, ui);
                ui.vertical(|ui| {
                    let top = ui.cursor().top();
                    ui.spacing_mut().item_spacing.y = 6.0;
                    toolbar(state, ui);
                    let height = height - (ui.cursor().top() - top);
                    theme::desk(ui)
                        .inner_margin(Margin::same(BOARD_PADDING))
                        .show(ui, |ui| {
                            canvas(state, ui, height - 2.0 * f32::from(BOARD_PADDING))
                        });
                });
            });
            footer(state, ui);
        });
}

fn header(state: &mut State, ui: &mut Ui) {
    ui.label(RichText::new(t!("template.title")).font(theme::strong(17.0)));
    ui.horizontal(|ui| {
        let active = state.settings.active;
        let mut chosen = active;
        egui::ComboBox::from_id_salt("template")
            .width(220.0)
            .truncate()
            .show_index(ui, &mut chosen, state.settings.templates.len(), |index| {
                &state.settings.templates[index].name
            });

        let mut name = state.settings.active().name.clone();
        let field = ui.add(TextEdit::singleline(&mut name).desired_width(200.0));
        if field.changed() {
            state.rename_template(name);
        }
        if field.lost_focus() {
            state.settle();
        }
        if chosen != active {
            state.choose_template(chosen);
        }

        ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
            if tool(
                ui,
                icon::REMOVE,
                t!("template.delete"),
                false,
                state.settings.templates.len() > 1,
            )
            .clicked()
            {
                state.delete_template();
                state.settle();
            }
            if tool(ui, icon::DUPLICATE, t!("template.duplicate"), false, true).clicked() {
                state.duplicate_template();
                state.settle();
            }
            if tool(ui, icon::ADD, t!("template.add"), false, true).clicked() {
                state.add_template();
                state.settle();
            }
        });
    });
}

fn palette(state: &mut State, ui: &mut Ui) {
    ui.with_layout(
        Layout::top_down(egui::Align::LEFT).with_cross_justify(true),
        |ui| {
            ui.set_width(PALETTE_WIDTH);
            ui.spacing_mut().item_spacing.y = 8.0;
            ui.label(RichText::new(t!("template.add_piece")).font(theme::strong(12.0)));
            for (label, piece) in [
                (t!("template.piece_caption"), Piece::Caption),
                (t!("template.piece_holder"), Piece::Holder),
                (t!("template.piece_tax_code"), Piece::TaxCode),
                (t!("template.piece_date"), Piece::Date),
                (t!("template.piece_reason"), Piece::Reason),
                (
                    t!("template.piece_text"),
                    Piece::Text {
                        content: t!("template.piece_text_default").into_owned(),
                    },
                ),
                (t!("template.piece_image"), Piece::Image),
            ] {
                if theme::secondary(ui, RichText::new(label).size(13.0)).clicked() {
                    state.add_piece(piece);
                    state.settle();
                }
            }
            ui.label(RichText::new(t!("template.piece_hint")).size(11.0).weak());
        },
    );
}

fn tool(
    ui: &mut Ui,
    glyph: char,
    label: impl Into<egui::WidgetText>,
    chosen: bool,
    enabled: bool,
) -> Response {
    let response = ui
        .add_enabled_ui(enabled, |ui| theme::tool(ui, glyph, chosen))
        .inner;
    if enabled {
        response.on_hover_text(label)
    } else {
        response.on_disabled_hover_text(label)
    }
}

fn toolbar(state: &mut State, ui: &mut Ui) {
    let selected = state.selected;
    let placed = selected
        .and_then(|index| state.settings.active().pieces.get(index))
        .cloned();
    let picture = placed.as_ref().is_some_and(|p| p.piece == Piece::Image);
    let text = placed.as_ref().filter(|_| !picture);

    // Keep the row the same height so selecting a piece cannot move the board.
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        for (glyph, align, label) in [
            (icon::ALIGN_LEFT, Align::Left, t!("template.left")),
            (icon::ALIGN_CENTRE, Align::Centre, t!("template.centre")),
            (icon::ALIGN_RIGHT, Align::Right, t!("template.right")),
        ] {
            let chosen = placed.as_ref().is_some_and(|p| p.align == align);
            if tool(ui, glyph, label, chosen, placed.is_some()).clicked() {
                state.set_piece_align(align);
                state.settle();
            }
        }
        ui.separator();
        for (glyph, vertical, label) in [
            (icon::ALIGN_TOP, Vertical::Top, t!("template.top")),
            (icon::ALIGN_MIDDLE, Vertical::Middle, t!("template.middle")),
            (icon::ALIGN_BOTTOM, Vertical::Bottom, t!("template.bottom")),
        ] {
            let chosen = picture && placed.as_ref().is_some_and(|p| p.vertical == vertical);
            if tool(ui, glyph, label, chosen, picture).clicked() {
                state.set_piece_vertical(vertical);
                state.settle();
            }
        }
        ui.separator();
        let bold = text.is_some_and(|p| p.bold);
        if tool(ui, icon::BOLD, t!("template.bold"), bold, text.is_some()).clicked() {
            state.set_piece_bold(!bold);
            state.settle();
        }
        ui.label(theme::icon(icon::SIZE, 15.0))
            .on_hover_text(t!("template.size"));
        let size_id = ui.make_persistent_id(("piece-size", state.settings.active, selected));
        // Keep unfinished input while typing so formatting does not move the caret.
        let mut size = ui
            .data_mut(|data| data.remove_temp::<String>(size_id))
            .unwrap_or_else(|| text.map(|p| format!("{:.1}", p.size)).unwrap_or_default());
        let field = ui.add_enabled(
            text.is_some(),
            TextEdit::singleline(&mut size)
                .id(size_id)
                .desired_width(56.0),
        );
        if field.changed()
            && let Ok(points) = size.trim().replace(',', ".").parse::<f32>()
            && points.is_finite()
        {
            state.resize_piece(points);
        }
        if field.has_focus() {
            ui.data_mut(|data| data.insert_temp(size_id, size));
        }
        if field.lost_focus() {
            state.settle();
        }
        ui.separator();

        // Only free text has words of its own.
        let content = placed.as_ref().and_then(|p| match &p.piece {
            Piece::Text { content } => Some(content.clone()),
            _ => None,
        });
        let free = content.is_some();
        let mut content = content.unwrap_or_default();
        let field = ui.add_enabled(
            free,
            TextEdit::singleline(&mut content)
                .id_salt(("piece-text", state.settings.active, selected))
                .hint_text(t!("template.content"))
                .desired_width((ui.available_width() - 34.0).max(0.0)),
        );
        if field.changed() {
            state.set_piece_text(content);
        }
        if field.lost_focus() {
            state.settle();
        }
        if tool(
            ui,
            icon::REMOVE,
            t!("template.remove_piece"),
            false,
            selected.is_some(),
        )
        .clicked()
        {
            state.remove_piece();
            state.settle();
        }
    });
}

fn footer(state: &mut State, ui: &mut Ui) {
    ui.spacing_mut().item_spacing.y = 8.0;
    ui.horizontal(|ui| {
        ui.label(RichText::new(t!("template.box_size")).size(12.0));
        for side in 0..2 {
            if side == 1 {
                ui.label(RichText::new('×').size(12.0));
            }
            let mut mm = state.box_size[side].clone();
            let field = ui.add(TextEdit::singleline(&mut mm).desired_width(52.0));
            if field.changed() {
                state.set_box_size(side, mm);
            }
            if field.lost_focus() {
                state.settle();
            }
        }
        ui.label(RichText::new(t!("template.millimetres")).size(12.0));
        ui.separator();
        let mut background = state.settings.active().background;
        if ui
            .checkbox(
                &mut background,
                RichText::new(t!("template.background")).size(12.0),
            )
            .changed()
        {
            state.set_template_background(background);
            state.settle();
        }
        let mut border = state.settings.active().border;
        if ui
            .checkbox(&mut border, RichText::new(t!("template.border")).size(12.0))
            .changed()
        {
            state.set_template_border(border);
            state.settle();
        }
        ui.label(RichText::new(t!("template.paper_hint")).size(11.0).weak());
        ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
            let snapping = state.settings.snapping;
            if tool(ui, icon::SNAP, t!("template.snapping"), snapping, true).clicked() {
                state.set_snapping(!snapping);
            }
        });
    });
    ui.horizontal(|ui| {
        if let Some(path) = &state.settings.active().image {
            let name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let mut label = RichText::new(&name).size(12.0);
            let missing = state.signature.is_none();
            if missing {
                label = label.color(theme::palette(ui).danger);
            }
            ui.label(RichText::new(t!("template.picture")).size(12.0));
            let file = ui.add_sized([220.0, 26.0], egui::Label::new(label).truncate());
            if missing {
                file.on_hover_text(t!("template.picture_missing"));
            } else {
                file.on_hover_text(name);
            }
            if theme::quiet(ui, t!("document.change"), true).clicked() {
                state.choose_signature_image();
                state.settle();
            }
            if theme::quiet(ui, t!("signature.remove"), true).clicked() {
                state.remove_signature_image();
                state.settle();
            }
        } else if theme::quiet(ui, t!("signature.choose"), true).clicked() {
            state.choose_signature_image();
            state.settle();
        }
        ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
            if theme::primary(ui, RichText::new(t!("sign.close")), true).clicked() {
                state.settle();
                state.selected = None;
                state.templates_open = false;
                cancel_drag(ui.ctx());
            }
        });
    });
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Target {
    Piece(usize, Grab),
    Box { wide: bool, tall: bool },
}

#[derive(Clone, Copy)]
struct Hold {
    target: Target,
    last: Pos2,
    // Keep the opposite corner and the scale from the press as the box changes.
    boxed: Rect,
    size_mm: [f32; 2],
    rect: [f32; 4],
    travel: Drag,
}

fn drag_id() -> Id {
    Id::unique("template-drag")
}

pub fn cancel_drag(ctx: &egui::Context) {
    ctx.data_mut(|data| data.remove::<Hold>(drag_id()));
}

fn canvas(state: &mut State, ui: &mut Ui, height: f32) {
    let (response, painter) = ui.allocate_painter(
        vec2(ui.available_width(), height.max(1.0)),
        Sense::click_and_drag(),
    );
    let room = response.rect.shrink(BOX_MARGIN);
    let (width, height) = state.box_size_pt();
    let (w, h) = cie_firma::fit(width / height, (room.width(), room.height()));
    let fitted = Rect::from_center_size(room.center(), vec2(w, h));
    let rects: Vec<_> = state
        .settings
        .active()
        .pieces
        .iter()
        .map(|p| p.rect)
        .collect();
    let mut hold = ui.data_mut(|data| data.get_temp::<Hold>(drag_id()));
    let mut guides = Default::default();

    let (pressed, down, focused) = ui.input(|i| {
        (
            i.pointer.button_pressed(PointerButton::Primary),
            i.pointer.primary_down(),
            i.focused,
        )
    });
    let pos = response.interact_pointer_pos();
    if let Some(p) = pos
        && ((pressed && response.is_pointer_button_down_on())
            || response.clicked_by(PointerButton::Primary) && hold.is_none())
    {
        let start = ui.input(|i| i.pointer.press_origin()).unwrap_or(p);
        hold = target_at(fitted, &rects, state.selected, start).map(|target| {
            let mut rect = [0.0; 4];
            if let Target::Piece(index, _) = target {
                state.select_piece(Some(index));
                rect = rects[index];
            }
            Hold {
                target,
                last: start,
                boxed: fitted,
                size_mm: state.settings.active().size_mm,
                rect,
                travel: Drag::from(rect),
            }
        });
        if hold.is_none() {
            state.select_piece(None);
        }
    }

    let mut boxed = fitted;
    if let Some(drag) = &mut hold {
        match drag.target {
            Target::Box { wide, tall } => {
                // Refitting during a stretch feeds the new scale back into the drag.
                let scale = drag.boxed.width() / drag.size_mm[0];
                if let Some(p) = pos
                    && p != drag.last
                    && focused
                {
                    state.stretch_box(stretched(
                        drag.boxed.center(),
                        scale,
                        drag.size_mm,
                        p,
                        wide,
                        tall,
                    ));
                }
                let [w, h] = state.settings.active().size_mm;
                boxed = Rect::from_center_size(drag.boxed.center(), vec2(w, h) * scale);
            }
            Target::Piece(index, grab) if state.selected == Some(index) => {
                let latching = state.settings.snapping != ui.input(|i| i.modifiers.alt);
                let anchors = Anchors::around(&rects, Some(index));
                if let Some(p) = pos
                    && p != drag.last
                    && focused
                {
                    let reach = if latching {
                        (
                            snap::REACH_PX / boxed.width(),
                            snap::REACH_PX / boxed.height(),
                        )
                    } else {
                        (0.0, 0.0)
                    };
                    let moved = match grab {
                        Grab::Body => {
                            let delta = p - drag.last;
                            drag.travel.slide(
                                (delta.x / boxed.width(), delta.y / boxed.height()),
                                &anchors,
                                reach,
                                move_stamp,
                            )
                        }
                        Grab::Corner(corner) => {
                            let at = (
                                (p.x - boxed.left()) / boxed.width(),
                                (p.y - boxed.top()) / boxed.height(),
                            );
                            resize_stamp(drag.rect, corner, snap::point(at, &anchors, reach))
                        }
                    };
                    state.move_piece(moved);
                }
                if latching && response.dragged() {
                    guides = snap::touching(state.settings.active().pieces[index].rect, &anchors);
                }
            }
            Target::Piece(..) => {}
        }
        if let Some(p) = pos {
            drag.last = p;
        }
        if down && focused {
            ui.data_mut(|data| data.insert_temp(drag_id(), *drag));
        } else {
            cancel_drag(ui.ctx());
            state.settle();
            hold = None;
            guides = Default::default();
            let (width, height) = state.box_size_pt();
            let (w, h) = cie_firma::fit(width / height, (room.width(), room.height()));
            boxed = Rect::from_center_size(room.center(), vec2(w, h));
        }
    }

    if let Some(p) = ui.input(|i| i.pointer.hover_pos())
        && (response.hovered() || hold.is_some())
    {
        let target = hold
            .map(|drag| drag.target)
            .or_else(|| target_at(boxed, &rects, state.selected, p));
        ui.ctx().set_cursor_icon(match target {
            Some(Target::Piece(_, Grab::Body)) if hold.is_some() => CursorIcon::Grabbing,
            Some(Target::Piece(_, Grab::Body)) => CursorIcon::Grab,
            Some(Target::Piece(_, Grab::Corner(0 | 3))) => CursorIcon::ResizeNwSe,
            Some(Target::Piece(_, Grab::Corner(_))) => CursorIcon::ResizeNeSw,
            Some(Target::Box {
                wide: true,
                tall: true,
            }) => {
                let centre = boxed.center();
                if (p.x < centre.x) == (p.y < centre.y) {
                    CursorIcon::ResizeNwSe
                } else {
                    CursorIcon::ResizeNeSw
                }
            }
            Some(Target::Box { wide: true, .. }) => CursorIcon::ResizeHorizontal,
            Some(Target::Box { .. }) => CursorIcon::ResizeVertical,
            None => CursorIcon::Default,
        });
    }

    // Compose keeps the rectangles of pieces whose contents are empty.
    let facts = Facts::preview(
        state.known_holder().as_ref(),
        (!state.reason.trim().is_empty()).then(|| state.reason.trim()),
    );
    let template = state.settings.active();
    let pieces = template.compose(&facts);
    paint_stamp(state, &painter, boxed, &pieces, state.box_size_pt().0, 1.0);

    let palette = theme::palette(ui);
    let edge = palette.text.gamma_multiply(0.45);
    if !template.border {
        // There still has to be an edge to take hold of.
        painter.extend(Shape::dashed_line(
            &[
                boxed.left_top(),
                boxed.right_top(),
                boxed.right_bottom(),
                boxed.left_bottom(),
                boxed.left_top(),
            ],
            Stroke::new(1.0, edge),
            5.0,
            4.0,
        ));
    }
    // The sheet is under these only when the template paints it.
    let accent = if template.background {
        palette.on_paper
    } else {
        palette.primary
    };
    for (index, piece) in pieces.iter().enumerate() {
        let rect = share(boxed, piece.placed.rect);
        let selected = state.selected == Some(index);
        let stroke = if selected {
            Stroke::new(1.5, accent)
        } else {
            Stroke::new(1.0, accent.gamma_multiply(0.25))
        };
        painter.rect_stroke(rect, 0.0, stroke, StrokeKind::Middle);
        if selected {
            paint_grips(&painter, rect, grip(rect), accent);
        }
    }
    paint_grips(&painter, boxed, GRIP, edge);
    paint_guides(&painter, boxed, &guides, accent);
}

fn target_at(boxed: Rect, rects: &[[f32; 4]], selected: Option<usize>, p: Pos2) -> Option<Target> {
    if let Some(index) = selected
        && let Some(&rect) = rects.get(index)
    {
        let rect = share(boxed, rect);
        let reach = (rect.size() / 3.0).min(vec2(1.0, 1.0) * (grip(rect) * SLACK));
        if let Some(corner) = corners(rect)
            .iter()
            .position(|&c| Rect::from_center_size(c, reach * 2.0).contains(p))
        {
            return Some(Target::Piece(index, Grab::Corner(corner)));
        }
    }

    // Give the interior to the pieces, even when they sit against an edge.
    let reach = GRIP * SLACK;
    if boxed.expand(reach).contains(p) && !boxed.shrink(1.0).contains(p) {
        let wide = (p.x - boxed.left()).abs().min((p.x - boxed.right()).abs()) <= reach;
        let tall = (p.y - boxed.top()).abs().min((p.y - boxed.bottom()).abs()) <= reach;
        return Some(Target::Box { wide, tall });
    }

    rects
        .iter()
        .rposition(|&rect| share(boxed, rect).contains(p))
        .map(|index| Target::Piece(index, Grab::Body))
}

fn stretched(
    centre: Pos2,
    scale: f32,
    mut size: [f32; 2],
    p: Pos2,
    wide: bool,
    tall: bool,
) -> [f32; 2] {
    // The box is centred, so pulling one edge adds the same distance on both sides.
    if wide {
        size[0] = 2.0 * (p.x - centre.x).abs() / scale;
    }
    if tall {
        size[1] = 2.0 * (p.y - centre.y).abs() / scale;
    }
    size
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::pos2;

    #[test]
    fn editor_hits_selected_grips_then_box_edges_then_topmost_piece() {
        let boxed = Rect::from_min_max(pos2(0.0, 0.0), pos2(100.0, 100.0));
        let pieces = [[0.0, 0.0, 0.7, 0.7], [0.0, 0.0, 0.8, 0.8]];
        assert_eq!(
            target_at(boxed, &pieces, Some(0), pos2(0.0, 0.0)),
            Some(Target::Piece(0, Grab::Corner(0)))
        );
        assert_eq!(
            target_at(boxed, &pieces, None, pos2(-3.0, -3.0)),
            Some(Target::Box {
                wide: true,
                tall: true
            })
        );
        assert_eq!(
            target_at(boxed, &pieces, Some(0), pos2(5.0, 40.0)),
            Some(Target::Piece(1, Grab::Body))
        );
        assert_eq!(target_at(boxed, &pieces, None, pos2(90.0, 90.0)), None);
    }

    #[test]
    fn editor_stretches_only_the_held_axes_at_the_original_scale() {
        assert_eq!(
            stretched(
                pos2(100.0, 50.0),
                2.0,
                [80.0, 30.0],
                pos2(40.0, 95.0),
                true,
                false
            ),
            [60.0, 30.0]
        );
        assert_eq!(
            stretched(
                pos2(100.0, 50.0),
                2.0,
                [80.0, 30.0],
                pos2(40.0, 95.0),
                true,
                true
            ),
            [60.0, 45.0]
        );
    }
}
