use crate::contract::{OrientationAction as Action, OrientationView, UiCommand};
use glam::DVec3;
use ui_kit::{
    sans_semibold,
    tokens::*,
    widgets::{QtyField, primary_button, secondary_button},
};

fn angle(load: [f64; 3], down: [f64; 3]) -> Option<f64> {
    let load = DVec3::from_array(load).try_normalize()?;
    let down = DVec3::from_array(down).try_normalize()?;
    Some(load.dot(down).abs().min(1.).asin().to_degrees())
}

fn vector(ui: &mut egui::Ui, label: &str, v: &mut [f64; 3]) -> bool {
    ui.label(label);
    let mut changed = false;
    for (axis, value) in ["X", "Y", "Z"].into_iter().zip(v) {
        ui.label(axis);
        changed |= QtyField::new(value)
            .speed(0.05)
            .decimals(2)
            .width(58.)
            .show(ui);
    }
    changed
}

pub(super) fn draw(
    ui: &mut egui::Ui,
    view: &OrientationView,
    doc: &core_document::Document,
    profile: &settings::PrintProfile,
    commands: &mut Vec<UiCommand>,
) {
    let mut send = |a| commands.push(UiCommand::Orientations(a));
    egui::Panel::bottom("orientations").resizable(true).default_size(310.).min_size(150.)
        .frame(egui::Frame::new().fill(BG1).inner_margin(10)).show(ui,|ui|{
        super::panel_contents(ui,|ui|{
            ui.horizontal_wrapped(|ui|{
                ui.label(egui::RichText::new("Compare orientations").font(sans_semibold(FONT_MD)));
                if secondary_button(ui,"Close").clicked(){send(Action::Close);}
                let compare=secondary_button(ui,"Compare selection").on_hover_text("Select a body or flat faces on one body in the design");
                super::widget_map::note(ui.ctx(),||"orientation:compare".into(),compare.rect);
                if compare.clicked(){send(Action::Compare);}
                ui.label(format!("{} · {} · {:.3} mm layers",view.name,profile.name,profile.layer_mm));
                if view.pending {ui.spinner();ui.label("Calculating…");}
            });
            egui::ScrollArea::vertical().id_salt("poses").show(ui,|ui|{
                ui.horizontal_wrapped(|ui|{
                    let mut load=view.load;
                    if vector(ui,"Load in part axes",&mut load){send(Action::Load(load));}
                    ui.separator();
                    let mut custom=view.custom;
                    let changed=vector(ui,"Down",&mut custom);
                    if changed {send(Action::EditDown(custom));}
                    let add=secondary_button(ui,"Add direction");
                    super::widget_map::note(ui.ctx(),||"orientation:add".into(),add.rect);
                    if add.clicked(){send(Action::Custom(custom));}
                });
                if let Some(why)=&view.message {ui.label(why);}
                if view.rows.is_empty(){return;}
                let current=view.part.and_then(|body|doc.body_print_rest(body));
                egui::ScrollArea::horizontal().id_salt("orientations_table").show(ui,|ui|{
                    egui::Grid::new("orientation_metrics").striped(true).spacing([16.,4.]).show(ui,|ui|{
                        for title in ["Orientation","Down · part XYZ","Contact mm²","Unsupported mm²","Height mm","Layers","Stair-step mm²","Load to layers","Print choice"] {ui.strong(title);}
                        ui.end_row();
                        for (i,c) in view.rows.iter().enumerate(){
                            let [x,y,z]=c.down;
                            ui.label(&c.label);
                            ui.label(format!("{x:.3}, {y:.3}, {z:.3}"));
                            ui.label(format!("{:.2}",c.contact_mm2));
                            ui.label(format!("{:.2}",c.unsupported_mm2));
                            ui.label(format!("{:.3}",c.height_mm));
                            ui.label(c.layers.to_string());
                            ui.label(format!("{:.2}",c.finish_mm2));
                            ui.label(angle(view.load,c.down).map_or_else(||"Load not set".into(),|a|format!("{a:.1}°")));
                            if current==Some(c.rest){ui.strong("Applied");}else{
                                let apply=primary_button(ui,"Apply");
                                super::widget_map::note(ui.ctx(),||format!("orientation:apply:{i}"),apply.rect);
                                if apply.clicked(){send(Action::Apply(i));}
                            }
                            ui.end_row();
                        }
                    });
                });
                ui.label("Estimates: unsupported faces slope down over 45° past vertical. Stair-step area covers slopes 5°–85° to the bed, not measured roughness.");
                ui.label("0° means load along layers, 90° across them. This is not a strength prediction. Apply changes print layout only.");
            });
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn layer_angle_requires_a_load_and_is_independent_of_sign_and_magnitude() {
        let down = [0., 0., -1.];
        assert_eq!(angle([0.; 3], down), None);
        assert_eq!(angle([1., 0., 0.], down), Some(0.));
        assert_eq!(angle([0., 0., 3.], down), Some(90.));
        for z in [2., -2.] {
            assert!((angle([2., 0., z], down).unwrap() - 45.).abs() < 1e-9);
        }
    }
}
