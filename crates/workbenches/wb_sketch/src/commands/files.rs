//! DXF and SVG in, and DXF, SVG and CSV out.

use core_document::{
    Args, CommandArgs, CommandError, CommandResult, CommandSpec, CommandTable, FeatureId,
    ParamKind, WorkbenchRuntimeContext,
};
use serde_json::json;

use crate::SketchWorkbench;
use crate::drawing::{self, LAYER_CONSTRUCTION, LAYER_EDGES, LAYER_ELEMENTS, Lines};
use crate::feature::SketchFeature;
use crate::sketch::Sketch;

use super::{add_sketch, load, pictures, placing, save, sketch};

/// These commands, each spec beside what runs it.
pub(super) fn table(t: &mut CommandTable<SketchWorkbench>) {
    t.add(
        placing(CommandSpec::new(
            "sketch.import_dxf",
            "Make a sketch of a DXF drawing: import lines, arcs, circles, ellipses, polylines \
             and B-splines as sketch curves, join fit-only points with lines, and mark hidden \
             curves as construction. Ends that meet share one point",
        ))
        .param("path", ParamKind::String, "The DXF file")
        .optional(
            "scale",
            ParamKind::Number,
            "Millimetres per drawing unit; the drawing's own unit when left out, else 1",
        )
        .returns("the sketch's id")
        .agent_always_asks(),
        |args, ctx| import_dxf(&Args(args), ctx),
    );
    t.add(
        placing(CommandSpec::new(
            "sketch.import_svg",
            "Make sketch geometry of an SVG drawing: paths, lines, polylines, polygons, \
             rectangles, circles and ellipses as sketch lines, arcs, circles, ellipses and \
             B-splines, hidden or dashed ones as construction, ends that meet sharing one \
             point; in the sketch given or being edited, else in a new one",
        ))
        .param("path", ParamKind::String, "The SVG file")
        .optional("sketch", ParamKind::Id, "The sketch it goes in")
        .optional(
            "scale",
            ParamKind::Number,
            "Millimetres per user unit; from width, height and viewBox, else 25.4/96",
        )
        .optional(
            "width",
            ParamKind::Number,
            "Scale the drawing to this width in millimetres, instead of scale",
        )
        .optional(
            "center",
            ParamKind::Bool,
            "Put the bounds' middle on the origin",
        )
        .optional("x", ParamKind::Number, "Then shift along sketch X, mm; 0")
        .optional("y", ParamKind::Number, "Then shift along sketch Y, mm; 0")
        .returns(
            "{sketch, scale, size = {width, height}, lines, arcs, circles, ellipses, \
             splines, construction, skipped = {text, images, other, uses, degenerate}}",
        )
        .agent_always_asks(),
        |args, ctx| import_svg(&Args(args), ctx),
    );
    t.add_on(
        sketch(CommandSpec::new(
            "sketch.export_dxf",
            "Sketch as layered DXF",
        ))
        .param("path", ParamKind::String, "The file to write")
        .optional("units", ParamKind::String, "mm or inch (mm)")
        .returns("{path, units, curves, construction, edges, notes}")
        .agent_always_asks(),
        export_dxf,
    );
    t.add_on(
        sketch(CommandSpec::new("sketch.export_svg", "Sketch as SVG"))
            .param("path", ParamKind::String, "The file to write")
            .returns("{path, curves, construction}")
            .agent_always_asks(),
        export_svg,
    );
    t.add_on(
        sketch(CommandSpec::new(
            "sketch.export_csv",
            "Elements and dimensions as CSV",
        ))
        .returns("{csv, rows}")
        .read_only(),
        export_csv,
    );
    t.explain(prose());
}

/// The notes, related commands and examples of this file's commands.
pub(super) fn prose() -> &'static core_document::CommandProse {
    static PROSE: std::sync::OnceLock<core_document::CommandProse> = std::sync::OnceLock::new();
    core_document::CommandProse::once(&PROSE, "files.md", include_str!("files.md"), &[])
}

/// A sketch of the DXF drawing at `path`, placed as `sketch.new` places
/// one and named after the file unless `name` says otherwise.
fn import_dxf(a: &Args, ctx: &mut WorkbenchRuntimeContext) -> CommandResult {
    let path = std::path::Path::new(a.string("path")?);
    let given_scale = a.opt_number("scale")?;
    if given_scale.is_some_and(|s| !(s > 0.0 && s.is_finite())) {
        return Err(CommandError::bad("scale", "must be more than zero"));
    }
    let bytes = std::fs::read(path)
        .map_err(|e| CommandError::bad("path", format!("could not be read: {e}")))?;
    // DXF text is often Latin-1 in its strings; the geometry is ASCII.
    let text = String::from_utf8_lossy(&bytes);
    let kernel = ctx
        .kernel
        .ok_or_else(|| CommandError::failed("there is no kernel to read the drawing"))?;
    let drawing = kernel
        .read_dxf(&text)
        .map_err(|e| CommandError::failed(e.to_string()))?;
    let name = match a.opt_string("name")? {
        Some(name) => name.to_string(),
        None => path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| crate::SketchWorkbench::next_sketch_name(ctx.document)),
    };
    // The scale given, else the drawing's own unit, else millimetres.
    let scale = given_scale.or(drawing.unit_mm).unwrap_or(1.0);
    let mut sketch = Sketch::new(name);
    for curve in &drawing.curves {
        if let kernel_api::DrawingShape::BSpline {
            degree,
            points,
            knots,
            weights,
            closed,
        } = &curve.shape
            && (!(1..=crate::spline::MAX_DEGREE as usize).contains(degree)
                || points.len() <= *degree
                || knots.len() != points.len() + degree + 1
                || knots.iter().any(|k| !k.is_finite())
                || knots.windows(2).any(|k| k[0] > k[1])
                || knots[*degree] >= knots[points.len()]
                || (*closed
                    && (points.first() != points.last()
                        || knots[0] != knots[*degree]
                        || knots[points.len()] != knots[knots.len() - 1]))
                || weights.as_ref().is_some_and(|w| {
                    w.len() != points.len() || w.iter().any(|v| *v <= 0.0 || !v.is_finite())
                }))
        {
            return Err(CommandError::failed(
                "the DXF spline has an unsupported degree, knots or weights",
            ));
        }
    }
    let added = crate::dxf::add_drawing(&mut sketch, &drawing, scale);
    if added.curves() == 0 {
        return Err(CommandError::failed(
            "the drawing has no curves to bring in",
        ));
    }
    crate::solver::solve(&mut sketch);
    let id = add_sketch(a, ctx, sketch, None)?;
    let mut parts: Vec<String> = [
        (added.lines, "lines"),
        (added.arcs, "arcs"),
        (added.circles, "circles"),
        (added.ellipses, "ellipses"),
        (added.splines, "splines"),
    ]
    .iter()
    .filter(|(n, _)| *n > 0)
    .map(|(n, what)| format!("{n} {what}"))
    .collect();
    if added.construction > 0 {
        parts.push(format!("{} of them construction", added.construction));
    }
    if added.fit_splines > 0 {
        parts.push(format!(
            "{} spline(s) as lines through fit points",
            added.fit_splines
        ));
    }
    ctx.log_info(format!(
        "Imported {} at {scale} mm a unit: {}",
        path.display(),
        parts.join(", ")
    ));
    Ok(json!(id.0.to_string()))
}

/// Import native sketch curves, storing only after parsing and placement succeed.
fn import_svg(a: &Args, ctx: &mut WorkbenchRuntimeContext) -> CommandResult {
    let path = std::path::Path::new(a.string("path")?);
    let given_scale = a.opt_number("scale")?;
    let width = a.opt_number("width")?;
    for (name, value) in [("scale", given_scale), ("width", width)] {
        if value.is_some_and(|v| !(v > 0.0 && v.is_finite())) {
            return Err(CommandError::bad(name, "must be more than zero"));
        }
    }
    if given_scale.is_some() && width.is_some() {
        return Err(CommandError::bad("width", "give scale or width, not both"));
    }
    let placing = [
        "body",
        "plane",
        "offset",
        "name",
        "attachment",
        "attachment_offset",
        "on",
        "normal",
        "origin",
        "x_axis",
    ]
    .iter()
    .any(|name| a.has(name));
    let target = match a.opt_id("sketch")? {
        Some(_) if placing => {
            return Err(CommandError::bad(
                "sketch",
                "a new sketch's placement cannot go with an existing sketch",
            ));
        }
        Some(id) => Some(FeatureId(id)),
        None if placing => None,
        None => ctx.active_document_object.filter(|id| {
            ctx.document
                .get_feature_meta(*id)
                .is_some_and(|node| node.workbench_id.as_str() == crate::KIND)
        }),
    };
    let center = a.opt_bool("center")?.unwrap_or(false);
    let offset = [
        a.opt_number("x")?.unwrap_or(0.0),
        a.opt_number("y")?.unwrap_or(0.0),
    ];
    let bytes = std::fs::read(path)
        .map_err(|e| CommandError::bad("path", format!("could not be read: {e}")))?;
    if bytes.starts_with(&[0x1f, 0x8b]) {
        return Err(CommandError::failed(
            "the file is compressed (.svgz); save it as plain SVG",
        ));
    }
    let text = String::from_utf8_lossy(&bytes);
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let mut drawing = crate::svg_import::read(text, given_scale).map_err(CommandError::failed)?;
    for warning in &drawing.warnings {
        ctx.log_warn(warning);
    }
    if drawing.curves.is_empty() {
        return Err(svg_no_curves(&drawing.skipped));
    }
    let size = drawing
        .place(width, center, offset)
        .map_err(CommandError::failed)?;
    let mut feature = match target {
        Some(id) => load(ctx, id)?,
        None => {
            let name = match a.opt_string("name")? {
                Some(name) => name.to_string(),
                None => path
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| SketchWorkbench::next_sketch_name(ctx.document)),
            };
            SketchFeature::new(Sketch::new(name), crate::sketch::SketchPlane::xy())
        }
    };
    let added = crate::svg_import::add_to_sketch(&mut feature.sketch, &drawing);
    drawing.skipped.degenerate += drawing.curves.len() - added.curves();
    if added.curves() == 0 {
        return Err(svg_no_curves(&drawing.skipped));
    }
    let answer = |id: FeatureId| {
        json!({
            "sketch": id.0.to_string(),
            "scale": drawing.scale,
            "size": {"width": size[0], "height": size[1]},
            "lines": added.lines,
            "arcs": added.arcs,
            "circles": added.circles,
            "ellipses": added.ellipses,
            "splines": added.splines,
            "construction": added.construction,
            "skipped": drawing.skipped,
        })
    };
    let result = match target {
        Some(id) => save(ctx, id, feature, answer(id))?,
        None => {
            crate::solver::solve(&mut feature.sketch);
            let id = add_sketch(a, ctx, feature.sketch, None)?;
            answer(id)
        }
    };
    let mut parts: Vec<String> = [
        (added.lines, "lines"),
        (added.arcs, "arcs"),
        (added.circles, "circles"),
        (added.ellipses, "ellipses"),
        (added.splines, "splines"),
    ]
    .into_iter()
    .filter(|(n, _)| *n > 0)
    .map(|(n, what)| format!("{n} {what}"))
    .collect();
    if added.construction > 0 {
        parts.push(format!("{} of them construction", added.construction));
    }
    let skipped = svg_skipped(&drawing.skipped);
    let omitted = if skipped.is_empty() {
        String::new()
    } else {
        format!("; left out {}", skipped.join(", "))
    };
    ctx.log_info(format!(
        "Imported {} at {} mm a unit: {}{omitted}",
        path.display(),
        drawing.scale,
        parts.join(", "),
    ));
    Ok(result)
}

fn svg_skipped(skipped: &crate::svg_import::Skipped) -> Vec<String> {
    [
        (skipped.text, "text elements (convert text to paths first)"),
        (
            skipped.images,
            "images (use sketch.image for raster pictures)",
        ),
        (skipped.other, "unsupported elements"),
        (skipped.uses, "unresolved use references"),
        (skipped.degenerate, "degenerate curves"),
    ]
    .into_iter()
    .filter(|(n, _)| *n > 0)
    .map(|(n, what)| format!("{n} {what}"))
    .collect()
}

fn svg_no_curves(skipped: &crate::svg_import::Skipped) -> CommandError {
    let skipped = svg_skipped(skipped);
    let mut message = "the drawing has no curves to bring in".to_string();
    if !skipped.is_empty() {
        message.push_str("; left out ");
        message.push_str(&skipped.join(", "));
    }
    CommandError::failed(message)
}

fn export_csv(
    bench: &mut SketchWorkbench,
    args: &CommandArgs,
    ctx: &mut WorkbenchRuntimeContext,
) -> CommandResult {
    let a = Args(args);
    let feature = load(ctx, FeatureId(a.id("sketch")?))?;
    let sketch = &feature.sketch;
    let pictures = pictures(sketch, ctx, &bench.tab.picture_edges);
    let trace = drawing::traceability(sketch, &feature.plane, &pictures, "mm");
    let (csv, rows) = drawing::csv(sketch, &trace);
    Ok(json!({"csv": csv, "rows": rows}))
}

/// The sketch an export draws, the file it writes and the sketch's curves
/// as lines (drawn, then construction), refused when it has none.
fn drawing_of<'a>(
    a: &'a Args,
    ctx: &WorkbenchRuntimeContext,
) -> Result<(SketchFeature, &'a str, Lines, Lines), CommandError> {
    let feature = load(ctx, FeatureId(a.id("sketch")?))?;
    let path = a.string("path")?;
    let (drawn, guides) = drawing::polylines(&feature.sketch);
    if drawn.is_empty() && guides.is_empty() {
        return Err(CommandError::failed("the sketch has no curves to write"));
    }
    Ok((feature, path, drawn, guides))
}

/// Write `text` to `path`.
fn write_to(path: &str, text: String) -> Result<(), CommandError> {
    std::fs::write(path, text).map_err(|e| CommandError::failed(format!("{path}: {e}")))
}

fn export_svg(
    bench: &mut SketchWorkbench,
    args: &CommandArgs,
    ctx: &mut WorkbenchRuntimeContext,
) -> CommandResult {
    let a = Args(args);
    let (feature, path, drawn, guides) = drawing_of(&a, ctx)?;
    let sketch = &feature.sketch;
    let pictures = pictures(sketch, ctx, &bench.tab.picture_edges);
    let trace = drawing::traceability(sketch, &feature.plane, &pictures, "mm");
    write_to(path, drawing::svg(&drawn, &guides, &trace))?;
    Ok(json!({"path": path, "curves": drawn.len(), "construction": guides.len()}))
}

fn export_dxf(
    bench: &mut SketchWorkbench,
    args: &CommandArgs,
    ctx: &mut WorkbenchRuntimeContext,
) -> CommandResult {
    let a = Args(args);
    let (feature, path, _, _) = drawing_of(&a, ctx)?;
    let sketch = &feature.sketch;
    let inches = match a.opt_string("units")? {
        None | Some("mm") => false,
        Some("inch") => true,
        Some(_) => return Err(CommandError::bad("units", "is mm or inch")),
    };
    let unit = if inches { "inch" } else { "mm" };
    let pictures = pictures(sketch, ctx, &bench.tab.picture_edges);
    let trace = drawing::traceability(sketch, &feature.plane, &pictures, unit);
    let sheet = drawing::sheet(sketch, &pictures, &trace, inches);
    let text = ctx
        .kernel
        .ok_or_else(|| CommandError::failed("there is no kernel to write with"))?
        .write_dxf_drawing(&sheet)
        .map_err(|e| CommandError::failed(e.to_string()))?;
    write_to(path, text)?;
    let on = |layer: &str| sheet.curves.iter().filter(|c| c.layer == layer).count();
    Ok(json!({
        "path": path,
        "units": unit,
        "curves": on(LAYER_ELEMENTS),
        "construction": on(LAYER_CONSTRUCTION),
        "edges": on(LAYER_EDGES),
        "notes": sheet.texts.len(),
    }))
}
