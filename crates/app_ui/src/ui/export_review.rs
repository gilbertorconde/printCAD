use crate::contract::{ExportReview, UiCommand};
use ui_kit::{
    sans_semibold,
    tokens::*,
    widgets::{primary_button, secondary_button},
};

#[derive(Default)]
pub(super) struct State {
    id: uuid::Uuid,
    page: usize,
    image: Option<egui::TextureHandle>,
}
impl State {
    pub(super) fn draw(
        &mut self,
        ctx: &egui::Context,
        view: &ExportReview,
        commands: &mut Vec<UiCommand>,
    ) {
        if self.id != view.id {
            *self = Self {
                id: view.id,
                ..Default::default()
            };
        }
        let size = ctx.content_rect().size();
        let modal=egui::Modal::new(egui::Id::new("export_review")).show(ctx,|ui|{
            ui.set_width((size.x-64.).clamp(240.,720.));
            ui.horizontal_wrapped(|ui|{
                ui.label(egui::RichText::new(if view.slicer{"Slicer handoff"}else{"Export preview"}).font(sans_semibold(FONT_LG)));
                if !view.files.is_empty(){
                    let accept=primary_button(ui,if view.slicer{"Send to slicer"}else{"Write files"});
                    super::widget_map::note(ui.ctx(),||"export:accept".into(),accept.rect);
                    if accept.clicked(){commands.push(UiCommand::AcceptExport);}
                }
                let cancel=secondary_button(ui,"Cancel");
                super::widget_map::note(ui.ctx(),||"export:cancel".into(),cancel.rect);
                if cancel.clicked(){commands.push(UiCommand::CancelExport);}
            });
            ui.separator();
            let height=(size.y-160.).clamp(90.,565.);
            ui.set_min_height(height+48.);
            egui::ScrollArea::vertical().auto_shrink([false,false]).max_height(height).show(ui,|ui|{
                ui.label(&view.summary);
                if let Some(error)=&view.error {ui.colored_label(DANGER,error);}
                else if view.files.is_empty(){ui.spinner();ui.label("Preparing files for review…");}
                for warning in &view.warnings {ui.colored_label(WARNING,warning);}
                if view.files.len()>1 {
                    ui.horizontal_wrapped(|ui|{
                        if self.page>0 && secondary_button(ui,"Previous").clicked(){self.page-=1;self.image=None;}
                        ui.label(format!("File {} of {}",self.page+1,view.files.len()));
                        if self.page+1<view.files.len() && secondary_button(ui,"Next").clicked(){self.page+=1;self.image=None;}
                    });
                }
                let Some(file)=view.files.get(self.page) else{return;};
                ui.label(&file.path);
                ui.strong(&file.details);
                if let Some(image)=&file.image {
                    let texture=self.image.get_or_insert_with(||ctx.load_texture("output triangles",egui::ColorImage::from_rgba_unmultiplied([640,320],image),egui::TextureOptions::LINEAR));
                    ui.image((texture.id(),texture.size_vec2()*(ui.available_width()/640.).min(1.)));
                    ui.label("Generated triangles · deviation samples the source surface, not a guaranteed maximum.");
                }
                for row in &file.bodies {ui.label(row);}
            });
        });
        if modal.should_close() {
            commands.push(UiCommand::CancelExport);
        }
    }
}
