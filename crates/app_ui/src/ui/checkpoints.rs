use super::widget_map;
use crate::contract::{CheckpointAction as Action, Checkpoints, UiCommand};
use egui::Context;
use ui_kit::{
    tokens::*,
    widgets::{destructive_button, primary_button, secondary_button},
};

fn hit(r: egui::Response, id: &str) -> bool {
    widget_map::note(&r.ctx, || format!("checkpoint:{id}"), r.rect);
    r.clicked()
}

pub(super) fn draw(ctx: &Context, state: &Checkpoints, saved: bool, commands: &mut Vec<UiCommand>) {
    let id = egui::Id::new("checkpoints");
    let mut name = ctx
        .data_mut(|d| d.remove_temp::<String>(id))
        .unwrap_or_default();
    let mut remove = ctx.data_mut(|d| d.remove_temp::<uuid::Uuid>(id));
    let mut action = None;
    let frame = egui::Frame::new()
        .fill(BG1)
        .stroke(egui::Stroke::new(1., BORDER_STRONG))
        .corner_radius(RADIUS_LG as u8)
        .shadow(SHADOW_DIALOG)
        .inner_margin(18);
    egui::Modal::new(id).frame(frame).show(ctx,|ui|{
        ui.set_width(520_f32.min(ctx.content_rect().width()-56.));
        ui.spacing_mut().item_spacing.y=SPACE_2;
        if let Some(label)=&state.warning {
            ui.heading("This clears Undo and Redo");
            ui.strong(label);
            ui.label("A recovery point keeps this document before the action. Open it later as a separate copy from File › Checkpoints.");
        }else{ui.heading("Checkpoints");}
        if let Some(error)=&state.error {ui.colored_label(DANGER,error);}
        if state.busy {ui.horizontal(|ui|{ui.spinner();ui.label("Working…");});return;}
        if state.warning.is_some(){
            ui.horizontal_wrapped(|ui|{
                if hit(primary_button(ui,"Save point and continue"),"protect"){action=Some(Action::Protect);}
                if hit(destructive_button(ui,"Continue without"),"proceed"){action=Some(Action::Proceed);}
                if hit(secondary_button(ui,"Cancel"),"cancel"){action=Some(Action::Close);}
            });
            return;
        }
        ui.horizontal_wrapped(|ui|{
            let text=ui.add(egui::TextEdit::singleline(&mut name).hint_text("Checkpoint name").desired_width(295.));
            widget_map::note(ui.ctx(),||"checkpoint:name".into(),text.rect);
            let enter=text.lost_focus() && ui.input(|i|i.key_pressed(egui::Key::Enter));
            let save=ui.add_enabled_ui(!name.trim().is_empty(),|ui|hit(primary_button(ui,"Save checkpoint"),"save")).inner;
            if (save||enter)&& !name.trim().is_empty(){action=Some(Action::Save(std::mem::take(&mut name)));}
        });
        if let Some(message)=&state.message {ui.label(message);}
        if saved {
            ui.horizontal_wrapped(|ui|{
                if hit(secondary_button(ui,"Compare with last save"),"compare"){action=Some(Action::Compare);}
                if hit(secondary_button(ui,"Open last save as copy"),"last"){action=Some(Action::OpenSaved);}
            });
        } else {ui.weak("Save the document to compare against its file.");}
        egui::ScrollArea::vertical().max_height(ctx.content_rect().height()*0.45).show(ui,|ui|{
            if let Some(changes)=&state.changes {
                ui.separator();ui.strong("Changes since last save");ui.weak("Editable data only. Mesh and asset bytes are not compared.");
                if changes.is_empty(){ui.label("No editable model or settings changes detected.");}
                for line in changes {ui.label(line);}
            }
            ui.separator();ui.strong("Saved on this device");
            ui.label("Copies open in a new tab. Your current work stays open.");
            if state.points.is_empty(){ui.weak("No checkpoints yet.");}
            for (index,p) in state.points.iter().enumerate(){
                ui.push_id(p.id,|ui|{
                    ui.separator();ui.strong(&p.name);
                    let time=super::property_panel::format_created(p.saved_ms as i64);
                    ui.label(format!("{} · {time} UTC",p.document));
                    if let Some(file)=&p.file {ui.weak(file.display().to_string());}
                    ui.horizontal_wrapped(|ui|{
                        if remove==Some(p.id){
                            if hit(destructive_button(ui,"Delete checkpoint"),"delete"){action=Some(Action::Remove(p.id));remove=None;}
                            if secondary_button(ui,"Keep").clicked(){remove=None;}
                        }else{
                            if hit(secondary_button(ui,"Open copy"),&format!("open:{index}")){action=Some(Action::Open(p.id));}
                            if hit(secondary_button(ui,"Delete…"),&format!("remove:{index}")){remove=Some(p.id);}
                        }
                    });
                });
            }
        });
        ui.separator();
        if hit(secondary_button(ui,"Close"),"close"){action=Some(Action::Close);}
    });
    if !state.busy && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        action = Some(Action::Close);
    }
    if !matches!(
        action,
        Some(Action::Close | Action::Open(_) | Action::OpenSaved)
    ) {
        ctx.data_mut(|d| {
            d.insert_temp(id, name);
            if let Some(point) = remove {
                d.insert_temp(id, point);
            }
        });
    }
    if let Some(action) = action {
        commands.push(UiCommand::Checkpoint(action));
    }
}
