//! The 3D printing page: the printer's build volume, the slicer and the
//! print layout's gap.

use super::*;

/// The printer's build volume (what the print-bed overlay draws and the
/// print layout fills), the slicer and the layout's gap.
pub(super) fn printing_page(ui: &mut Ui, state: &mut PreferencesState, filter: &str) {
    profile_controls(ui, state, filter);
    let printing = &mut state.draft.printing;
    let [x, y, z] = &mut printing.active.bed_mm;
    pref_group(
        ui,
        "Build volume",
        vec![
            PrefRow::qty(
                "Bed width (X)",
                QtyField::mm(x).range(10.0..=2000.0).speed(1.0).decimals(0),
            ),
            PrefRow::qty(
                "Bed depth (Y)",
                QtyField::mm(y).range(10.0..=2000.0).speed(1.0).decimals(0),
            ),
            PrefRow::qty(
                "Build height (Z)",
                QtyField::mm(z).range(10.0..=2000.0).speed(1.0).decimals(0),
            ),
            PrefRow::toggle(
                "Origin at the bed centre",
                &mut printing.active.origin_center,
            )
            .hint("Off, the origin is the bed's front-left corner"),
            PrefRow::toggle("Show the print bed", &mut printing.show_bed)
                .hint("Draw the build volume around the model; the toolbar toggles it too"),
        ],
        filter,
    );
    process(ui, &mut printing.active, filter);
    fit_calibration(ui, &mut printing.active, filter);
    shrinkage(ui, &mut printing.active, filter);
    let command = &mut printing.slicer_command;
    pref_group(
        ui,
        "Slicer",
        vec![
            PrefRow::new("Slicer command", |ui| {
                ui.add(
                    egui::TextEdit::singleline(command)
                        .hint_text("the system's app for the file")
                        .desired_width(260.0)
                        .font(mono(FONT_SM)),
                )
                .changed()
            })
            .hint("Send to slicer (Ctrl+P) runs this with the model's file; {file} places it"),
            PrefRow::select(
                "Format",
                "prefs_slicer_format",
                &mut printing.slicer_format,
                &[
                    (SlicerFormat::ThreeMf, "3MF: one named object per body"),
                    (SlicerFormat::Stl, "STL: triangles only"),
                ],
            ),
            PrefRow::toggle("Send the print layout", &mut printing.slicer_layout).hint(
                "Each part flat on the bed, as many as the parts list prints, rather than the \
             bodies where they sit",
            ),
        ],
        filter,
    );
    pref_group(
        ui,
        "Print layout",
        vec![
            PrefRow::qty(
                "Gap between parts",
                QtyField::mm(&mut printing.layout_gap_mm)
                    .range(0.0..=50.0)
                    .speed(0.5),
            )
            .hint("Half of it is kept from the bed's edges"),
        ],
        filter,
    );
}

fn profile_controls(ui: &mut Ui, state: &mut PreferencesState, filter: &str) {
    let printing = &mut state.draft.printing;
    let name = &mut state.profile_name;
    let options: Vec<_> = std::iter::once(&printing.active)
        .chain(&printing.others)
        .enumerate()
        .map(|(i, p)| (i, p.name.as_str()))
        .collect();
    let mut selected = 0;
    let mut copy = None;
    pref_group(
        ui,
        "Printer and material",
        vec![
            PrefRow::select(
                "Active profile",
                "printing_profile",
                &mut selected,
                &options,
            )
            .hint("Changes stay with this profile. Apply or OK saves all profiles."),
            PrefRow::new("Profile name", |ui| {
                let valid = printing.name_available(name);
                ui.add_enabled_ui(valid, |ui| {
                    if secondary_button(ui, "Save as")
                        .on_hover_text("Copy the current profile, then edit the copy")
                        .clicked()
                    {
                        copy = Some(true);
                    }
                    if secondary_button(ui, "Rename").clicked() {
                        copy = Some(false);
                    }
                });
                ui.add(
                    egui::TextEdit::singleline(name)
                        .char_limit(40)
                        .hint_text("New unique name")
                        .desired_width(155.),
                )
                .changed()
            })
            .hint("Use Save as before changing the copy. Include the material in its name."),
        ],
        filter,
    );
    if selected != 0 {
        printing.switch_profile(selected - 1);
        name.clear();
    } else if let Some(copy) = copy
        && printing.name_profile(name, copy)
    {
        name.clear();
    }
}

fn process(ui: &mut Ui, p: &mut settings::PrintProfile, filter: &str) {
    fn mm(v: &mut f64) -> QtyField<'_> {
        QtyField::mm(v).range(0.001..=100.).speed(0.01).decimals(3)
    }
    pref_group(
        ui,
        "Process limits",
        vec![
            PrefRow::qty("Nozzle diameter", mm(&mut p.nozzle_mm)),
            PrefRow::qty("Layer height", mm(&mut p.layer_mm)),
            PrefRow::qty("Extrusion width", mm(&mut p.extrusion_mm)),
            PrefRow::qty("Minimum wall", mm(&mut p.min_wall_mm))
                .hint("Threshold for sketch and body wall checks"),
            PrefRow::qty("Minimum detail", mm(&mut p.min_detail_mm)),
        ],
        filter,
    );
    let [press, slide, loose] = &mut p.fit_mm;
    fn fit(v: &mut f64) -> QtyField<'_> {
        QtyField::offset(v)
            .range(-10.0..=10.0)
            .speed(0.005)
            .decimals(3)
    }
    pref_group(
        ui,
        "Nominal fit reference values",
        vec![
            PrefRow::qty("Press fit", fit(press))
                .hint("Reference only, not calibration. Per side; negative means interference."),
            PrefRow::qty("Sliding fit", fit(slide)).hint("Reference only, not a calibrated target"),
            PrefRow::qty("Loose fit", fit(loose)).hint("Reference only, not a calibrated target"),
        ],
        filter,
    );
}

fn fit_calibration(ui: &mut Ui, p: &mut settings::PrintProfile, filter: &str) {
    fn limit<'a>(label: &'static str, value: &'a mut Option<f64>) -> PrefRow<'a> {
        PrefRow::new(label, move |ui| {
            let id = ui.next_auto_id().with(label);
            let mut text = ui
                .data_mut(|data| data.remove_temp::<String>(id))
                .unwrap_or_else(|| value.map(|n| n.to_string()).unwrap_or_default());
            let field = ui.add(
                egui::TextEdit::singleline(&mut text)
                    .hint_text("Measured mm")
                    .desired_width(120.)
                    .font(mono(FONT_SM)),
            );
            if field.changed() {
                *value = text.trim().parse::<f64>().ok().filter(|v| v.is_finite());
            }
            if field.has_focus() {
                ui.data_mut(|data| data.insert_temp(id, text));
            }
            field.changed()
        })
    }
    pref_block(ui, &["fit", "calibration", "clearance"], filter, |ui| {
        ui.label(
            "Fit calibration belongs to this printer and material profile. Enter measured lower \
             and upper clearances per side in mm, then enable Use measured range. Negative values \
             mean interference. There are no universal targets; nominal reference values are \
             not calibration.",
        );
    });
    for (kind, saved) in settings::FitKind::ALL
        .into_iter()
        .zip(&mut p.fit_calibration)
    {
        let mut draft = saved.clone().unwrap_or_default();
        let [lower, upper] = draft.range_mm;
        let valid = matches!((lower,upper),(Some(lo),Some(hi)) if lo.is_finite() && hi.is_finite() && lo<=hi);
        let status = if !valid {
            "Not calibrated · enter ordered limits"
        } else if !draft.enabled {
            "Disabled — not calibrated"
        } else {
            "Calibrated"
        };
        let [lower, upper] = &mut draft.range_mm;
        let class_filter =
            if pref_matches(filter, &[kind.label(), "fit", "calibration", "clearance"]) {
                ""
            } else {
                filter
            };
        if pref_group(
            ui,
            kind.label(),
            vec![
                limit("Lower limit",lower)
                    .hint("Measured per-side clearance; negative values mean interference"),
                limit("Upper limit",upper)
                    .hint("Measured per-side clearance; must be at least the lower limit"),
                PrefRow::new("Calibration", |ui| {
                    ui.checkbox(&mut draft.enabled, "Use measured range").changed()
                })
                .hint("Opt in only after measuring this printer and material. Invalid ranges are never used."),
                PrefRow::new("Status", |ui| {
                    ui.label(RichText::new(status).font(sans(FONT_SM)).color(TEXT2));
                    false
                }),
            ],
            class_filter,
        ) {
            *saved = Some(draft);
        }
    }
}

fn shrinkage(ui: &mut Ui, p: &mut settings::PrintProfile, filter: &str) {
    let mut fresh = settings::PrintCompensation::default();
    let c = p.compensation.as_mut().unwrap_or(&mut fresh);
    let mut enabled = p.apply_compensation;
    let [x, y, z] = &mut c.scale;
    let mut rows = vec![
        PrefRow::toggle("Make up for shrinkage", &mut enabled)
            .hint("Apply to STL, 3MF and Send to slicer only"),
    ];
    for (label, factor) in [("Shrinkage X", x), ("Shrinkage Y", y), ("Shrinkage Z", z)] {
        rows.push(
            PrefRow::new(label, move |ui| {
                let mut percent = 100. * (1. - 1. / *factor);
                let changed = QtyField::new(&mut percent)
                    .unit("%")
                    .range(-100.0..=50.0)
                    .speed(0.01)
                    .decimals(3)
                    .show(ui);
                if changed {
                    *factor = 1. / (1. - percent / 100.);
                }
                changed
            })
            .hint("Measured contraction; negative for expansion"),
        );
    }
    for (label, offset) in [("Holes", &mut c.holes), ("Bosses", &mut c.bosses)] {
        rows.push(
            PrefRow::qty(
                label,
                QtyField::new(offset)
                    .unit("mm")
                    .range(-1.0..=1.0)
                    .speed(0.005)
                    .decimals(3),
            )
            .hint("Radius correction; negative makes the feature smaller"),
        );
    }
    if pref_group(ui, "Shrinkage and compensation", rows, filter) {
        p.apply_compensation = enabled;
        if p.compensation.is_none() {
            p.compensation = Some(fresh);
        }
    }
}
