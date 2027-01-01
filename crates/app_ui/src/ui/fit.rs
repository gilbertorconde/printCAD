use crate::contract::{FitAction, FitView, UiCommand};
use settings::{FitKind, PrintProfile};
use ui_kit::{
    sans_semibold,
    tokens::*,
    widgets::{overline, primary_button, secondary_button, select_field},
};

fn verdict(gap: f64, [low, high]: [f64; 2]) -> &'static str {
    if gap < low {
        "Too tight"
    } else if gap > high {
        "Too loose"
    } else {
        "Within range"
    }
}

pub(super) fn draw(
    ui: &mut egui::Ui,
    view: &FitView,
    profile: &PrintProfile,
    commands: &mut Vec<UiCommand>,
) {
    let mut send = |action| commands.push(UiCommand::Fit(action));
    egui::Panel::right("fit_assistant").resizable(true).default_size(315.).size_range(260.0..=480.0)
        .frame(egui::Frame::new().fill(BG1).inner_margin(12)).show(ui,|ui|{
            super::panel_contents(ui,|ui|{
                ui.horizontal_wrapped(|ui|{
                    ui.label(egui::RichText::new("Fit and tolerance").font(sans_semibold(FONT_MD)));
                    if secondary_button(ui,"Close").clicked(){send(FitAction::Close);}
                });
                ui.separator();
                egui::ScrollArea::vertical().show(ui,|ui|{
                    ui.label("Select each mating face in the view, then assign it below. Use opposing planes or a coaxial shaft and bore.");
                    for (letter,name,action) in [("A",&view.first,FitAction::UseFirst),("B",&view.second,FitAction::UseSecond)]{
                        ui.horizontal_wrapped(|ui|{
                            let response=secondary_button(ui,&format!("Set {letter}"));
                            super::widget_map::note(ui.ctx(),||format!("fit:{letter}"),response.rect);
                            if response.clicked(){send(action);}
                            ui.label(name.as_deref().unwrap_or("Not assigned"));
                        });
                    }
                    if let Some(message)=&view.message {ui.label(message);}
                    if view.first.is_some() && secondary_button(ui,"Clear pair").clicked(){send(FitAction::Reset);}
                    ui.separator();
                    overline(ui,"Printer and material");
                    ui.label(&profile.name);
                    let mut kind=view.kind;
                    if select_field(ui,"fit_class",&mut kind,&FitKind::ALL.map(|k|(k,k.label())),190.){send(FitAction::Kind(kind));}
                    if let Some((surface,gap))=view.reading {
                        ui.label(format!("{surface} · {gap:+.4} mm"));
                        ui.label("Per side. Negative clearance means interference.");
                    }
                    let Some(range @ [low,high])=profile.fit_range(view.kind) else {
                        ui.label("No valid calibration for this fit. Set the measured limits in Preferences › 3D printing. No target suggested.");return;
                    };
                    ui.label(format!("Calibrated: {low:+.4} to {high:+.4} mm"));
                    let Some((_,gap))=view.reading else{return;};
                    ui.label(verdict(gap,range));
                    let target=low.midpoint(high);
                    ui.label(format!("Midpoint {target:+.4} mm · change clearance by {:+.4} mm",target-gap));
                    let preview=primary_button(ui,if view.preview {"Hide adjustment"}else{"Preview adjustment"});
                    super::widget_map::note(ui.ctx(),||"fit:preview".into(),preview.rect);
                    if preview.clicked(){send(if view.preview{FitAction::Hide}else{FitAction::Preview});}
                    ui.label("The preview moves only the highlighted surface B. It does not edit the solid or check neighboring faces.");
                });
            });
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn interference_limits_are_signed_and_inclusive() {
        let press = [-0.12, -0.04];
        assert_eq!(verdict(-0.15, press), "Too tight");
        for gap in press {
            assert_eq!(verdict(gap, press), "Within range");
        }
        assert_eq!(verdict(0.04, press), "Too loose");
    }
}
