//! Similar geometry in the seed's body. The host owns the preview and selection.

use ui_kit::tokens::{FIELD_WIDTH, FONT_SM, SPACE_1, SPACE_2, TEXT2};
use ui_kit::widgets::{
    ChipLook, Note, QtyField, check_row, chip, note_card, overline, small_secondary_button, text,
};

use crate::contract::{SimilarAction, SimilarKind, SimilarView, UiCommand};

pub(super) fn draw(ui: &mut egui::Ui, view: &SimilarView, commands: &mut Vec<UiCommand>) {
    let mut send = |action| commands.push(UiCommand::Similar(action));
    ui.horizontal(|ui| {
        overline(ui, "Body");
        ui.add(egui::Label::new(view.body.as_str()).truncate());
    });
    ui.add_space(SPACE_2);
    overline(ui, "Match by");
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = SPACE_1;
        for &kind in &view.kinds {
            let selected = kind == view.kind;
            let look = ChipLook {
                selected,
                ..Default::default()
            };
            let response = chip(ui, kind.label(), look);
            note(ui, &response, || format!("similar:kind:{kind:?}"));
            if !selected && response.clicked() {
                send(SimilarAction::Kind(kind));
            }
        }
    });
    ui.horizontal(|ui| {
        ui.label(text("Tolerance", FONT_SM, TEXT2));
        let mut value = view.tolerance;
        let field = if view.kind.angular() {
            QtyField::degrees(&mut value).range(0.0..=90.0).speed(0.1)
        } else {
            QtyField::mm(&mut value).range(0.0..=1.0e6).speed(0.01)
        };
        let edit = field
            .width((ui.available_width() - 2.0 * SPACE_2 - 2.0).min(FIELD_WIDTH))
            .decimals(4)
            .show_settling(ui);
        if let Some(response) = edit.response {
            note(ui, &response, || "similar:tolerance".into());
        }
        if edit.changed && value != view.tolerance {
            send(SimilarAction::Tolerance(value));
        }
    });
    ui.add_space(SPACE_2);
    if let Some(error) = &view.error {
        note_card(ui, Note::Error, None, error);
    }
    if view.busy || view.error.is_some() {
        return;
    }
    let included = view.rows.iter().filter(|row| row.included).count();
    let total = view.rows.len();
    ui.horizontal_wrapped(|ui| {
        ui.label(text(
            format!("{included} of {total} included"),
            FONT_SM,
            TEXT2,
        ));
        for (label, all) in [("All", true), ("None", false)] {
            let response = small_secondary_button(ui, label);
            note(ui, &response, || {
                format!("similar:{}", label.to_ascii_lowercase())
            });
            if response.clicked() {
                send(SimilarAction::All(all));
            }
        }
    });

    let item = if view.kind == SimilarKind::Holes {
        "Hole at face"
    } else if view.edge {
        "Edge"
    } else {
        "Face"
    };
    let mut hovered = None;
    ui_kit::lazy::rows(ui, "similar", |ui, rows| {
        for (index, row) in view.rows.iter().enumerate() {
            rows.row(ui, index, false, |ui| {
                let id = row.id;
                let seed = if index == 0 { " (seed)" } else { "" };
                let label = format!("{item} {}{seed}", u64::from(id) + 1);
                let mut on = row.included;
                let response = check_row(ui, &mut on, &label);
                note(ui, &response, || format!("similar:row:{id}"));
                if response.changed() {
                    send(SimilarAction::Include(id, on));
                }
                if response.hovered() {
                    hovered = Some(id);
                }
            });
        }
    });
    if hovered != view.hovered {
        send(SimilarAction::Hover(hovered));
    }
}

fn note(ui: &egui::Ui, response: &egui::Response, name: impl FnOnce() -> String) {
    let rect = response.rect.intersect(ui.clip_rect());
    if rect.is_positive() {
        super::widget_map::note(ui.ctx(), name, rect);
    }
}
