//! A script's export arguments, read into the dialog's options.

use core_document::{Args, CommandError};

/// The format an export names, else the one its path's extension says.
pub fn export_format(
    name: Option<&str>,
    path: &std::path::Path,
) -> Result<kernel_ogeom::export::ExportFormat, CommandError> {
    use kernel_ogeom::export::ExportFormat;
    match name {
        Some(name) => match name.to_ascii_lowercase().as_str() {
            "step" | "stp" => Ok(ExportFormat::Step),
            "step_nurbs" => Ok(ExportFormat::StepNurbs),
            "iges" | "igs" => Ok(ExportFormat::Iges),
            "iges_faces" => Ok(ExportFormat::IgesFaces),
            "stl" => Ok(ExportFormat::Stl),
            "3mf" => Ok(ExportFormat::ThreeMf),
            _ => Err(CommandError::bad(
                "format",
                "must be step, step_nurbs, iges, iges_faces, stl or 3mf",
            )),
        },
        None => ExportFormat::of_path(path).ok_or_else(|| {
            CommandError::bad(
                "format",
                "is needed when the path has no .step, .igs, .stl or .3mf",
            )
        }),
    }
}

/// The export a script's arguments ask for, as the File › Export dialog's
/// options: each one left out as the dialog first opens on it.
pub fn export_draft(a: &Args, path: &std::path::Path) -> Result<crate::ExportDraft, CommandError> {
    let mut draft = crate::ExportDraft {
        format: export_format(a.opt_string("format")?, path)?,
        ..Default::default()
    };
    if let Some(tolerance) = a.opt_number("tolerance")? {
        draft.detail.chord_tolerance = tolerance as f32;
    }
    if let Some(angle) = a.opt_number("angle")? {
        draft.detail.angular_tolerance_deg = angle as f32;
    }
    draft.detail.min_edge = a.opt_number("min_edge")?.map(|v| v as f32);
    draft.detail.max_edge = a.opt_number("max_edge")?.map(|v| v as f32);
    draft
        .detail
        .validate_edge_limits()
        .map_err(CommandError::failed)?;
    if let Some(textures) = a.opt_bool("textures")? {
        draft.textures = textures;
    }
    draft.layout = a.opt_bool("layout")? == Some(true);
    draft.per_body = a.opt_bool("per_body")? == Some(true);
    Ok(draft)
}
