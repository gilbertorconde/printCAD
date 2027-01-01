//! The note card: beside a note in the view, its text typed in place, or
//! the answer to its question. Enter saves (a new note is put down with
//! it), Escape drops what was typed; a note already down can be resolved,
//! opened again or deleted here.

use egui::{Area, Context, Key, Vec2};
use ui_kit::tokens::*;
use ui_kit::widgets::{Card, text};

use super::floating_card::{CardPlacement, Drawn, card_header, card_room};
use super::{TreeItemId, UiCommand};
use crate::contract::NoteCardView;

/// What is typed on the card, and the note it is for: its id and whether
/// it is a new one. UI-local.
pub type NoteDraft = Option<(core_document::NoteId, bool, String)>;

/// How wide the text field is, in logical pixels.
const FIELD: f32 = 280.0;

/// About how wide the card is with its row of buttons, in logical pixels.
const CARD_WIDTH: f32 = 340.0;

/// Draw the card for `view` in `viewport` (logical), `ppp` the UI's scale.
/// The title moves the card without taking gestures from its text field.
#[allow(clippy::too_many_arguments)]
pub fn draw(
    ctx: &Context,
    viewport: egui::Rect,
    ppp: f32,
    drawn: Drawn<'_>,
    view: &NoteCardView,
    draft: &mut NoteDraft,
    commands: &mut Vec<UiCommand>,
) {
    if !viewport.is_positive() {
        return;
    }
    let fresh = !matches!(draft, Some((id, new, _)) if *id == view.id && *new == view.new);
    if fresh {
        *draft = Some((view.id, view.new, view.text.clone()));
    }
    let Some((_, _, typed)) = draft.as_mut() else {
        return;
    };
    let at = view.at.map_or(viewport.center(), |[x, y]| {
        viewport.min + Vec2::new(x, y) / ppp.max(0.1)
    });
    let area_id = egui::Id::new("note_card");
    let placement_id = area_id.with("placement");
    let mut placement = if fresh {
        CardPlacement::default()
    } else {
        ctx.data_mut(|d| {
            d.get_temp::<CardPlacement>(placement_id)
                .unwrap_or_default()
        })
    };
    let room = card_room(viewport);
    let rect = placement.place(
        ctx,
        area_id,
        viewport,
        at,
        drawn,
        ppp.max(0.1),
        Vec2::new(CARD_WIDTH, 150.0),
        false,
    );
    let padding = SPACE_3.min(room.width() / 4.0).min(room.height() / 4.0);
    let content = (room.size() - Vec2::splat(2.0 * (padding + 1.0))).max(Vec2::ZERO);
    let header_height = (FONT_SM + SPACE_2).min(content.y);
    Area::new(area_id)
        .order(super::VIEW_LAYER)
        .movable(false)
        .fixed_pos(rect.min)
        .constrain_to(room)
        .show(ctx, |ui| {
            Card::floating().padding(padding).show(ui, |ui| {
                ui.set_width((CARD_WIDTH - 2.0 * (padding + 1.0)).min(content.x));
                ui.set_clip_rect(ui.clip_rect().intersect(room));
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
                ui.spacing_mut().item_spacing.y = SPACE_1;
                let mut title = format!("Note #{}", view.number);
                if view.author == core_document::NoteAuthor::Agent {
                    title.push_str(" · by the agent");
                }
                if view.resolved {
                    title.push_str(" · resolved");
                }
                let handle = card_header(ui, area_id, &title, None, header_height);
                placement.drag(&handle, rect, room);
                egui::ScrollArea::both()
                    .id_salt(area_id.with("body"))
                    .max_width(content.x)
                    .max_height((content.y - header_height - SPACE_1).max(0.0))
                    .min_scrolled_width(0.0)
                    .min_scrolled_height(0.0)
                    .show(ui, |ui| {
                        if view.lost {
                            ui.label(text(
                                "Lost: what it was put on is gone from the part",
                                FONT_XS,
                                DANGER,
                            ));
                        }
                        if view.from_file {
                            ui.label(text("Came with the file", FONT_XS, TEXT3));
                        }
                        if view.answering {
                            ui.label(text(format!("? {}", view.question), FONT_SM, WARNING));
                        }
                        let hint = if view.answering {
                            "Your answer"
                        } else {
                            "A note for the agent, or for people"
                        };
                        let field = ui.add(
                            egui::TextEdit::singleline(typed)
                                .id(area_id.with("text"))
                                .hint_text(hint)
                                .desired_width(FIELD.min(ui.available_width())),
                        );
                        if fresh {
                            field.request_focus();
                        }
                        let (enter, escape) =
                            ui.input(|i| (i.key_pressed(Key::Enter), i.key_pressed(Key::Escape)));
                        ui.horizontal_wrapped(|ui| {
                            let save = if view.answering { "Answer" } else { "Save" };
                            if ui_kit::widgets::primary_button(ui, save).clicked()
                                || (enter && field.lost_focus())
                            {
                                commands.push(UiCommand::SaveNoteCard(typed.clone()));
                            }
                            if ui_kit::widgets::secondary_button(ui, "Cancel").clicked() || escape {
                                commands.push(UiCommand::CloseNoteCard);
                            }
                            if !view.new {
                                let resolve = if view.resolved { "Reopen" } else { "Resolve" };
                                if ui_kit::widgets::secondary_button(ui, resolve).clicked() {
                                    commands.push(UiCommand::ResolveNote {
                                        note: view.id,
                                        resolved: (!view.resolved).then(String::new),
                                    });
                                }
                                if ui_kit::widgets::destructive_button(ui, "Delete").clicked() {
                                    commands.push(UiCommand::CloseNoteCard);
                                    commands
                                        .push(UiCommand::DeleteTreeItem(TreeItemId::Note(view.id)));
                                }
                            }
                        });
                    });
            });
        });
    ctx.data_mut(|d| d.insert_temp(placement_id, placement));
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Pos2, Rect};

    fn frame(
        ctx: &Context,
        viewport: Rect,
        view: &NoteCardView,
        draft: &mut NoteDraft,
        events: Vec<Event>,
        labels: &[core_document::ScreenSpaceLabel],
    ) -> Vec<UiCommand> {
        let mut commands = Vec::new();
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(viewport),
                events,
                ..Default::default()
            },
            |ui| {
                draw(
                    ui.ctx(),
                    viewport,
                    1.0,
                    Drawn {
                        lines: &[],
                        marks: &[],
                        labels,
                    },
                    view,
                    draft,
                    &mut commands,
                );
            },
        );
        output.textures_delta.clear();
        commands
    }

    fn button(pos: Pos2, pressed: bool) -> Event {
        Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        }
    }

    #[test]
    fn note_header_drag_survives_geometry_changes_and_a_small_viewport() {
        let ctx = Context::default();
        ui_kit::theme::apply_theme(&ctx);
        let viewport = Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0));
        let mut view = NoteCardView {
            id: core_document::NoteId::new(),
            number: 1,
            new: false,
            text: String::new(),
            answering: false,
            question: String::new(),
            resolved: false,
            author: core_document::NoteAuthor::User,
            lost: false,
            from_file: false,
            at: Some([650.0, 450.0]),
        };
        let mut draft = None;
        for _ in 0..4 {
            frame(&ctx, viewport, &view, &mut draft, vec![], &[]);
        }
        frame(
            &ctx,
            viewport,
            &view,
            &mut draft,
            vec![Event::Text("placed".into())],
            &[],
        );
        assert_eq!(draft.as_ref().unwrap().2, "placed");
        let area_id = egui::Id::new("note_card");
        let original = ctx.memory(|m| m.area_rect(area_id)).unwrap();

        // Selecting text is not a card drag.
        let field = ctx.read_response(area_id.with("text")).unwrap().rect;
        let start = field.left_center() + Vec2::new(SPACE_2, 0.0);
        let end = start + Vec2::new(30.0, 0.0);
        for events in [
            vec![Event::PointerMoved(start), button(start, true)],
            vec![Event::PointerMoved(end)],
            vec![button(end, false)],
        ] {
            frame(&ctx, viewport, &view, &mut draft, events, &[]);
        }
        assert!(
            ctx.memory(|m| m.area_rect(area_id))
                .unwrap()
                .min
                .distance(original.min)
                < 1.0
        );

        let start = ctx
            .read_response(area_id.with("drag"))
            .unwrap()
            .rect
            .center();
        let delta = Vec2::new(-100.0, -100.0);
        let end = start + delta;
        for events in [
            vec![Event::PointerMoved(start), button(start, true)],
            vec![Event::PointerMoved(end)],
            vec![button(end, false)],
            vec![],
        ] {
            frame(&ctx, viewport, &view, &mut draft, events, &[]);
        }
        let chosen = ctx.memory(|m| m.area_rect(area_id)).unwrap();
        assert!(
            chosen.min.distance(original.min + delta) < 1.0,
            "{original:?} -> {chosen:?}"
        );

        view.at = Some([20.0, 20.0]);
        let label = core_document::ScreenSpaceLabel::new(
            [chosen.center().x, chosen.center().y],
            "Dimension beneath the deliberately placed card",
            [1.0; 3],
            20.0,
        );
        frame(&ctx, viewport, &view, &mut draft, vec![], &[label]);
        assert!(
            ctx.memory(|m| m.area_rect(area_id))
                .unwrap()
                .min
                .distance(chosen.min)
                < 1.0
        );

        let small = Rect::from_min_size(Pos2::ZERO, Vec2::new(220.0, 140.0));
        for _ in 0..4 {
            frame(&ctx, small, &view, &mut draft, vec![], &[]);
        }
        let compact = ctx.memory(|m| m.area_rect(area_id)).unwrap();
        assert!(card_room(small).contains_rect(compact), "{compact:?}");
        for _ in 0..4 {
            frame(&ctx, viewport, &view, &mut draft, vec![], &[]);
        }
        assert!(
            ctx.memory(|m| m.area_rect(area_id))
                .unwrap()
                .min
                .distance(chosen.min)
                < 1.0
        );

        ctx.memory_mut(|m| m.request_focus(area_id.with("text")));
        frame(&ctx, viewport, &view, &mut draft, vec![], &[]);
        let commands = frame(
            &ctx,
            viewport,
            &view,
            &mut draft,
            vec![Event::Key {
                key: Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Default::default(),
            }],
            &[],
        );
        assert!(
            commands
                .iter()
                .any(|c| matches!(c, UiCommand::SaveNoteCard(s) if s == "placed"))
        );
    }
}
