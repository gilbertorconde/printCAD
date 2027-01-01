use crate::contract::{PrintAction, PrintCheck, PrintReport, UiCommand};
use ui_kit::{
    sans_semibold,
    tokens::*,
    widgets::{primary_button, secondary_button},
};

fn outcome(check: &PrintCheck) -> &'static str {
    if !check.findings.is_empty() {
        "Failed"
    } else if check.measured == 0 || !check.missing.is_empty() {
        "Not checked"
    } else if check.sampled {
        "Sampled · no finding"
    } else {
        "Passed"
    }
}

pub(super) fn draw(
    ui: &mut egui::Ui,
    report: &PrintReport,
    profile: &str,
    commands: &mut Vec<UiCommand>,
) {
    let mut action = None;
    egui::Panel::right("print_check")
        .default_size(330.)
        .size_range(255.0..=500.0)
        .resizable(true)
        .frame(egui::Frame::new().fill(BG1).inner_margin(12))
        .show(ui, |ui| {
            super::panel_contents(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        egui::RichText::new("Check for printing").font(sans_semibold(FONT_MD)),
                    );
                    if secondary_button(ui, "Close").clicked() {
                        action = Some(PrintAction::Close);
                    }
                });
                ui.label(format!("{profile} · Visible bodies · +Z up"));
                if !matches!(report, PrintReport::Pending)
                    && primary_button(ui, "Check again").clicked()
                {
                    action = Some(PrintAction::Run);
                }
                ui.separator();
                egui::ScrollArea::vertical().show(ui, |ui| match report {
                    PrintReport::Pending => {
                        ui.spinner();
                        ui.label("Pending · Checking geometry…");
                    }
                    PrintReport::Stale => {
                        ui.label("Stale · Geometry or settings changed. Check again.");
                    }
                    PrintReport::Unavailable(why) => {
                        ui.label(format!("Not checked · {why}"));
                    }
                    PrintReport::Ready(rows) => {
                        for (i, row) in rows.iter().enumerate() {
                            ui.label(egui::RichText::new(&row.label).font(sans_semibold(FONT_SM)));
                            ui.label(&row.threshold);
                            let sampled = if row.sampled
                                && (!row.findings.is_empty() || !row.missing.is_empty())
                            {
                                " · Sampled"
                            } else {
                                ""
                            };
                            ui.label(format!(
                                "{}{sampled} · {} checked · {} findings",
                                outcome(row),
                                row.measured,
                                row.findings.len()
                            ));
                            for reason in &row.missing {
                                ui.label(format!("Not checked · {reason}"));
                            }
                            for (j, finding) in row.findings.iter().enumerate() {
                                ui.label(&finding.description);
                                let zoom = secondary_button(ui, "Zoom");
                                super::widget_map::note(
                                    ui.ctx(),
                                    || format!("print-zoom:{i}:{j}"),
                                    zoom.rect,
                                );
                                if zoom.clicked() {
                                    action = Some(PrintAction::Zoom(i, j));
                                }
                            }
                            ui.separator();
                        }
                    }
                });
            });
        });
    if let Some(action) = action {
        commands.push(UiCommand::PrintCheck(action));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn partial_or_sampled_evidence_cannot_pass() {
        let mut check = PrintCheck {
            label: "Clearances".into(),
            threshold: "0.2 mm".into(),
            measured: 0,
            sampled: false,
            missing: vec![],
            findings: vec![],
        };
        assert_eq!(outcome(&check), "Not checked");
        check.measured = 1;
        assert_eq!(outcome(&check), "Passed");
        check.sampled = true;
        assert_eq!(outcome(&check), "Sampled · no finding");
        check.missing.push("No solid".into());
        assert_eq!(outcome(&check), "Not checked");
        check.findings.push(crate::contract::PrintFinding {
            description: "Gap 0.1 mm".into(),
            bounds: [[0.; 3]; 2],
        });
        assert_eq!(outcome(&check), "Failed");
    }
}
