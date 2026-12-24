//! STEP and IGES import via `ogeom::io` → `kernel_api::ImportedModel`: the
//! reader is chosen by the file's extension, and everything after the read is
//! shared.
//!
//! Bodies come back one per placed occurrence, in the product tree's
//! preorder, each meshed here with its per-face colour table. With
//! `persist_brep_snapshot` set (the default) and inline meshing not forced,
//! each also carries a native snapshot blob.

use std::path::Path;
use std::time::Instant;

use kernel_api::{
    ImportedBody, ImportedModel, ImportedNode, ImportedNodeKind, KernelError, KernelResult,
    LengthUnit, TessellationSettings, TriMesh,
};

use ogeom::core::parallel::map_ordered;
use ogeom::doc::{Document, ProductId, ProductKind};
use ogeom::math::{Point, Transform, Vector};
use ogeom::topo::{Filter, Model, Shape, ShapeType, explore};
use tracing::{debug, info, warn};

use crate::{annotations, progress, tess};

pub fn import_step(
    path: &Path,
    detail: &TessellationSettings,
    force_inline_mesh: bool,
) -> KernelResult<ImportedModel> {
    if crate::mesh::is_mesh_file(path) {
        return crate::mesh::import_mesh(path);
    }
    let total = Instant::now();
    let bytes = std::fs::read(path)
        .map_err(|e| KernelError::Import(format!("failed to read {}: {e}", path.display())))?;
    // Part 21 is nominally ASCII, but exporters routinely write Latin-1 bytes
    // inside string literals (product names, authors). Decoding lossily keeps
    // those files importable; a replacement character can only ever land in a
    // name, never in geometry.
    let text = String::from_utf8_lossy(&bytes);

    let parse_start = Instant::now();
    let read = if is_iges(path) {
        read_iges_file(path, &bytes, &text)?
    } else {
        read_step_file(&text)?
    };
    let parse_ms = parse_start.elapsed().as_secs_f64() * 1000.0;
    let Read {
        document,
        solids,
        report,
        scale_mm,
    } = read;
    let source_unit = unit_from_scale(scale_mm);
    let document = &document;
    let model = document.model();

    let want_blob = detail.persist_brep_snapshot && !force_inline_mesh;

    let sources = body_sources(document, &solids);

    // Each body's work only reads the model (colours, the snapshot blob,
    // mesh and bounds), so the bodies go wide. Serializing the snapshot
    // dominates by two orders of magnitude, which is what makes this worth
    // threading.
    let loop_start = Instant::now();
    match sources.len() {
        1 => progress::context("Preparing 1 body"),
        n => progress::context(format_args!("Preparing {n} bodies")),
    }
    // Workers finish out of order; a shared counter keeps the announced
    // progress monotone regardless of which body lands when.
    let done = std::sync::atomic::AtomicU64::new(0);
    let body_count = sources.len() as u64;
    let computed = map_ordered(&sources, |i, source| -> KernelResult<ImportedBody> {
        progress::checkpoint().map_err(KernelError::Import)?;
        progress::stage_at(
            "bodies",
            done.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            body_count,
        );
        let shape = &source.shape;
        let face_colors = face_color_table(document, model, source.part, shape);

        let brep_blob = if want_blob {
            tess::write_blob(model, shape)?
        } else {
            Vec::new()
        };
        // Meshed here, from the model already in memory. Deferring it would
        // mean parsing every snapshot back afterwards, and re-parsing costs
        // several times what the meshing itself does.
        let mesh = tess::mesh_shape(model, shape, &face_colors, detail).unwrap_or_else(|e| {
            warn!(target: "printcad.kernel", body = i, "inline mesh failed: {e}");
            TriMesh::default()
        });

        let bounds_mm = tess::guaranteed_bounds(model, shape).map(|(lo, hi)| {
            (
                [lo.x as f32, lo.y as f32, lo.z as f32],
                [hi.x as f32, hi.y as f32, hi.z as f32],
            )
        });

        Ok(ImportedBody {
            name: source.name.clone(),
            mesh,
            brep_blob,
            face_colors,
            bounds_mm,
            health: Some(crate::health::diagnose(model, shape)),
            layers: annotations::layers_of(document, &source.placed()),
        })
    });
    let bodies = computed.into_iter().collect::<KernelResult<Vec<_>>>()?;
    let loop_ms = loop_start.elapsed().as_secs_f64() * 1000.0;

    let nodes = nodes_from_document(document, bodies.len());
    let placed: Vec<_> = sources.iter().map(BodySource::placed).collect();
    let annotations = annotations::annotations(document, &placed, is_iges(path));

    info!(
        "Imported {} `{}`: {} bodies, {} annotations, source unit {:?}, parse {:.1} ms, \
         bodies {:.1} ms, total {:.1} ms",
        if is_iges(path) { "IGES" } else { "STEP" },
        path.display(),
        bodies.len(),
        annotations.len(),
        source_unit,
        parse_ms,
        loop_ms,
        total.elapsed().as_secs_f64() * 1000.0,
    );

    Ok(ImportedModel {
        bodies,
        report,
        nodes,
        source_unit,
        annotations,
    })
}

/// What a reader hands the shared import path: the document it built, the
/// solids to make bodies of, what it had to say, and the file's scale.
struct Read {
    document: Document,
    solids: Vec<Shape>,
    report: kernel_api::ImportReport,
    scale_mm: f64,
}

/// Whether a path names an IGES file, by its extension.
pub fn is_iges(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("iges") || e.eq_ignore_ascii_case("igs"))
}

/// Read a STEP file, healing the faces it could not trim where the fit
/// stays within the import cap.
fn read_step_file(text: &str) -> KernelResult<Read> {
    progress::context("Reading STEP");
    let mut import = ogeom::io::step::read_step(text, tess::tolerances())
        .map_err(|e| KernelError::Import(format!("STEP read failed: {e}")))?;

    // A thousand true lines nobody can act on one by one: they go into the
    // report the app writes out, and reach the terminal only when asked.
    for warning in &import.report.warnings {
        debug!(target: "printcad.kernel", "STEP import warning: {warning}");
    }
    let report = kernel_api::ImportReport {
        kernel: format!("ogeom {}", ogeom::VERSION),
        summary: import
            .report
            .summary
            .iter()
            .map(|kind| kernel_api::ImportWarningKind {
                kind: kind.kind.to_string(),
                count: kind.count,
                worst: kind.worst,
                exemplar: kind.exemplar,
            })
            .collect(),
        warnings: import.report.warnings.clone(),
        untrimmed_faces: import
            .report
            .untrimmed_faces
            .iter()
            .map(|f| f.entity)
            .collect(),
        skipped: import
            .report
            .skipped
            .iter()
            .map(|(keyword, count)| (keyword.clone(), *count))
            .collect(),
    };
    if !import.report.untrimmed_faces.is_empty() {
        // The structured form of the warnings above: STEP entity ids of faces
        // whose boundary could not be trimmed to the surface, so their bodies
        // will draw with gaps. Named so a user can find them in the source
        // file rather than guess from prose.
        let faces = &import.report.untrimmed_faces;
        let shown = faces
            .iter()
            .take(16)
            .map(|f| f.entity.to_string())
            .collect::<Vec<_>>();
        warn!(
            target: "printcad.kernel",
            count = faces.len(),
            "faces read without a complete trim and will draw with gaps; \
             STEP entity ids: #{}{}",
            shown.join(", #"),
            if faces.len() > shown.len() { ", …" } else { "" }
        );
    }
    if !import.report.skipped.is_empty() {
        info!(
            target: "printcad.kernel",
            skipped = ?import.report.skipped,
            "STEP entities not visited by the reader"
        );
    }

    if !import.report.untrimmed_faces.is_empty() {
        let healed = heal_untrimmed_faces(&mut import.document, &import.report.untrimmed_faces);
        if healed > 0 {
            info!(
                target: "printcad.kernel",
                healed,
                of = import.report.untrimmed_faces.len(),
                "untrimmed faces healed at the import cap; they draw instead of leaving gaps"
            );
        }
    }

    Ok(Read {
        scale_mm: import.report.scale_mm,
        document: import.document,
        solids: import.solids,
        report,
    })
}

/// Read an IGES file. Its solids, and every surface group that sewed
/// closed, become bodies; surfaces that enclose no volume are left out,
/// and the log says how many. The kernel reads the file from disk, so the
/// files its external references name are found beside it; a file that
/// is not UTF-8 is read from its lossy text, without them.
fn read_iges_file(path: &Path, bytes: &[u8], text: &str) -> KernelResult<Read> {
    progress::context("Reading IGES");
    let import = if std::str::from_utf8(bytes).is_ok() {
        ogeom::io::read_iges_file(path, tess::tolerances())
    } else {
        ogeom::io::read_iges(text, tess::tolerances())
    }
    .map_err(|e| KernelError::Import(format!("IGES read failed: {e}")))?;
    for warning in &import.report.warnings {
        debug!(target: "printcad.kernel", "IGES import warning: {warning}");
    }
    if !import.sheets.is_empty() {
        warn!(
            target: "printcad.kernel",
            sheets = import.sheets.len(),
            "IGES surfaces that enclose no volume were left out; only solids become bodies"
        );
    }
    let report = kernel_api::ImportReport {
        kernel: format!("ogeom {}", ogeom::VERSION),
        summary: Vec::new(),
        warnings: import.report.warnings.clone(),
        untrimmed_faces: Vec::new(),
        skipped: import
            .report
            .skipped
            .iter()
            .map(|(keyword, count)| (keyword.clone(), *count))
            .collect(),
    };
    Ok(Read {
        scale_mm: import.report.scale_mm,
        document: import.document,
        solids: import.solids,
        report,
    })
}

fn unit_from_scale(scale_mm: f64) -> Option<LengthUnit> {
    const EPS: f64 = 1e-6;
    let close = |target: f64| (scale_mm - target).abs() < EPS * target.max(1.0);
    if close(1.0) {
        Some(LengthUnit::Millimetre)
    } else if close(10.0) {
        Some(LengthUnit::Centimetre)
    } else if close(1000.0) {
        Some(LengthUnit::Metre)
    } else if close(25.4) {
        Some(LengthUnit::Inch)
    } else if close(304.8) {
        Some(LengthUnit::Foot)
    } else {
        None
    }
}

/// Fit the trims the reader refused, at a wider cap than its own.
///
/// The reader heals boundary slop up to a millimetre and hands over the
/// faces it would not (`report.untrimmed_faces`); those faces refuse to
/// triangulate and draw as gaps. `fix_face_pcurves` is the instructed
/// follow-up: the same projection fit at the caller's cap, each fitted
/// edge's tolerance widened to the offset actually measured, so the model
/// records the true fit. A face past even this cap stays a gap and is
/// logged with its measured distance; silently stretching it into place
/// would misstate the geometry.
///
/// Returns how many of the handed-over faces now carry full trims.
fn heal_untrimmed_faces(
    document: &mut Document,
    untrimmed: &[ogeom::io::step::UntrimmedFace],
) -> usize {
    /// Generous against exporter slop, small against part scale: an edge
    /// this far off its surface is file damage worth drawing anyway; beyond
    /// it the gap is more honest than the stretch.
    const HEAL_CAP_MM: f64 = 5.0;

    let mut healed = 0usize;
    for refused in untrimmed {
        let outcome = ogeom::heal::fix_face_pcurves(
            document.model_mut(),
            &refused.face,
            HEAL_CAP_MM,
            tess::tolerances(),
        );
        match outcome {
            Ok(report) => {
                if report.refused.is_empty() {
                    if report.fitted > 0 {
                        healed += 1;
                        info!(
                            target: "printcad.kernel",
                            entity = refused.entity,
                            fitted = report.fitted,
                            worst_mm = report.worst,
                            "face healed: trims fitted at the import cap"
                        );
                    }
                } else {
                    for (_, offset) in &report.refused {
                        warn!(
                            target: "printcad.kernel",
                            entity = refused.entity,
                            offset_mm = offset,
                            cap_mm = HEAL_CAP_MM,
                            "edge beyond the healing cap; its face keeps drawing with a gap"
                        );
                    }
                }
            }
            Err(err) => {
                warn!(
                    target: "printcad.kernel",
                    entity = refused.entity,
                    "face heal failed: {err}"
                );
            }
        }
    }
    healed
}

/// One body to import: a shape, and who it belongs to.
struct BodySource {
    /// World-space shape. For an assembly this is the part's shape carried
    /// down through every placement above it.
    shape: Shape,
    /// The part product it came from, for colour inheritance.
    part: Option<ProductId>,
    name: Option<String>,
}

impl BodySource {
    fn placed(&self) -> annotations::PlacedBody<'_> {
        annotations::PlacedBody {
            shape: &self.shape,
            part: self.part,
        }
    }
}

/// The bodies an import should produce.
///
/// **Placed occurrences, not `import.solids`.** The raw solids are one per
/// `MANIFOLD_SOLID_BREP` in part-local coordinates, so an assembly built from
/// them puts every part at its own origin: parts that look right on their
/// own, scattered in relation to each other. `occurrences_of` carries each
/// part's shape down through the placements above it, which is the whole
/// point of the product tree.
///
/// Files with no product structure still import: their solids stand in as
/// occurrences at identity.
fn body_sources(document: &Document, solids: &[Shape]) -> Vec<BodySource> {
    let mut out = Vec::new();
    for root in document.roots() {
        let Ok(occurrences) = document.occurrences_of(root) else {
            continue;
        };
        for occurrence in occurrences {
            // The trailing path segment is the instance name where the file
            // gave one, which is what a user recognises in the tree.
            let name = occurrence
                .path
                .rsplit('/')
                .next()
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            out.push(BodySource {
                shape: occurrence.shape,
                part: Some(occurrence.part),
                name,
            });
        }
    }
    if out.is_empty() {
        out.extend(solids.iter().map(|shape| BodySource {
            shape: shape.clone(),
            part: None,
            name: None,
        }));
    }
    out
}

/// Per-face RGB in face-exploration order, colour inheritance resolved
/// through the owning product; white where nothing is coloured.
fn face_color_table(
    document: &Document,
    model: &Model,
    product: Option<ProductId>,
    solid: &Shape,
) -> Vec<[f32; 3]> {
    let Ok(faces) = explore(model, solid, Filter::OfType(ShapeType::Face)) else {
        return Vec::new();
    };
    let mut any_colored = false;
    let colors: Vec<[f32; 3]> = faces
        .iter()
        .map(|face| {
            let colour = match product {
                Some(id) => document.resolved_colour(id, face),
                None => document.colour_of(face),
            };
            match colour {
                Some(c) => {
                    any_colored = true;
                    [c.r as f32, c.g as f32, c.b as f32]
                }
                None => tess::WHITE,
            }
        })
        .collect();
    if any_colored {
        colors
    } else {
        // No colour data at all: leave the table empty so the renderer's
        // body tint applies instead of forcing white.
        Vec::new()
    }
}

/// Rebuild the assembly tree as `ImportedNode`s. Products become
/// Assembly/Part nodes; assembly children become Instance nodes carrying the
/// placement, with the instanced product's subtree repeated beneath them.
/// Falls back to a flat "Body N" list when the document has no product tree.
fn nodes_from_document(document: &Document, body_count: usize) -> Vec<ImportedNode> {
    let mut nodes = Vec::new();
    let mut next_id = 1u64;
    // Bodies were produced by `occurrences_of`, whose flattening is a preorder
    // walk of the product tree. Mirroring that walk here means the n-th part
    // leaf we reach is the n-th body: an index correspondence rather than a
    // fragile match on names or shapes.
    let mut next_body = 0usize;

    #[expect(clippy::too_many_arguments)]
    fn walk(
        document: &Document,
        product_id: ProductId,
        parent: Option<u64>,
        next_id: &mut u64,
        next_body: &mut usize,
        nodes: &mut Vec<ImportedNode>,
        body_count: usize,
        depth: usize,
    ) {
        if depth > 64 {
            warn!(target: "printcad.kernel", "assembly tree deeper than 64 levels; truncated");
            return;
        }
        let Some(product) = document.get(product_id) else {
            return;
        };
        let id = *next_id;
        *next_id += 1;
        match &product.kind {
            ProductKind::Part { .. } => {
                let body_index = (*next_body < body_count).then(|| {
                    let index = *next_body;
                    *next_body += 1;
                    index
                });
                nodes.push(ImportedNode {
                    id,
                    parent_id: parent,
                    name: Some(product.name.clone()),
                    kind: ImportedNodeKind::Part,
                    visible: true,
                    body_index,
                    local_transform: None,
                });
            }
            ProductKind::Assembly { children } => {
                nodes.push(ImportedNode {
                    id,
                    parent_id: parent,
                    name: Some(product.name.clone()),
                    kind: ImportedNodeKind::Assembly,
                    visible: true,
                    body_index: None,
                    local_transform: None,
                });
                for instance in children {
                    let inst_id = *next_id;
                    *next_id += 1;
                    // Informational only: the geometry already carries this
                    // placement, because the body is the placed occurrence.
                    let local_transform = instance
                        .location
                        .composed(document.model().datums())
                        .ok()
                        .map(|t| matrix_rows(&t));
                    nodes.push(ImportedNode {
                        id: inst_id,
                        parent_id: Some(id),
                        name: instance.name.clone(),
                        kind: ImportedNodeKind::Instance,
                        visible: true,
                        body_index: None,
                        local_transform,
                    });
                    walk(
                        document,
                        instance.product,
                        Some(inst_id),
                        next_id,
                        next_body,
                        nodes,
                        body_count,
                        depth + 1,
                    );
                }
            }
        }
    }

    for root in document.roots() {
        walk(
            document,
            root,
            None,
            &mut next_id,
            &mut next_body,
            &mut nodes,
            body_count,
            0,
        );
    }

    if nodes.is_empty() && body_count > 0 {
        nodes.extend((0..body_count).map(|idx| ImportedNode {
            id: (idx + 1) as u64,
            parent_id: None,
            name: Some(format!("Body {}", idx + 1)),
            kind: ImportedNodeKind::Part,
            visible: true,
            body_index: Some(idx),
            local_transform: None,
        }));
    }
    nodes
}

/// Row-major 4×4 from a similarity transform, extracted through the public
/// apply surface so the private matrix layout stays private.
fn matrix_rows(t: &Transform) -> [[f32; 4]; 4] {
    let cx = t.apply_vector(Vector::new(1.0, 0.0, 0.0));
    let cy = t.apply_vector(Vector::new(0.0, 1.0, 0.0));
    let cz = t.apply_vector(Vector::new(0.0, 0.0, 1.0));
    let o = t.apply(Point::new(0.0, 0.0, 0.0));
    [
        [cx.x as f32, cy.x as f32, cz.x as f32, o.x as f32],
        [cx.y as f32, cy.y as f32, cz.y as f32, o.y as f32],
        [cx.z as f32, cy.z as f32, cz.z as f32, o.z as f32],
        [0.0, 0.0, 0.0, 1.0],
    ]
}

/// Whether a path names a `.brep` shape file, by its extension.
pub fn is_brep(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("brep"))
}

/// The shape `.brep` text holds, meshed and checked: a single solid where
/// the text holds one, in a compound or not; any other shape whole.
pub fn read_brep(
    text: &str,
    writer: Option<&str>,
    detail: &TessellationSettings,
) -> KernelResult<kernel_api::MeshSolidResult> {
    progress::context("Reading the shape");
    let (mut model, root) = ogeom::io::brep::read(text, tess::tolerances())
        .map_err(|e| KernelError::Import(format!("the shape could not be read: {e}")))?;
    // Plain cones have a single chart convention. For wrapped cones the
    // two conventions can both parse but give different physical lengths.
    if writer != Some(ogeom::VERSION) && model.geometry().surfaces().any(|(_, s)| wrapped_cone(s)) {
        return Err(KernelError::Import(
            "Cannot verify the trim convention of a trimmed or offset cone in this .brep. \
             Replace the shape with a STEP export from its original application."
                .into(),
        ));
    }
    // Flat faces carry no pcurves in the text: the kernel fits them.
    let faces = explore(&model, &root, Filter::OfType(ShapeType::Face))
        .map_err(|e| KernelError::Import(format!("the shape could not be walked: {e}")))?;
    for face in &faces {
        ogeom::heal::fix_face_pcurves(&mut model, face, 1.0, tess::tolerances())
            .map_err(|e| KernelError::Import(format!("a face could not be trimmed: {e}")))?;
    }
    // The text's tolerances held to what its curves and pcurves measure.
    ogeom::heal::repair_same_parameter(&mut model, &root, tess::tolerances())
        .map_err(|e| KernelError::Import(format!("the shape could not be measured: {e}")))?;
    let solids = explore(&model, &root, Filter::OfType(ShapeType::Solid))
        .map_err(|e| KernelError::Import(format!("the shape could not be walked: {e}")))?;
    let shape = match solids.as_slice() {
        [solid] => solid.clone(),
        _ => root,
    };
    let brep_blob = tess::write_blob(&model, &shape)?;
    let mesh = tess::mesh_shape(&model, &shape, &[], detail)
        .map_err(|e| KernelError::Other(anyhow::anyhow!("tessellation failed: {e}")))?;
    Ok(kernel_api::MeshSolidResult {
        brep_blob,
        face_colors: Vec::new(),
        bounds_mm: tess::solid_bounds(&model, &shape, &mesh),
        health: crate::health::diagnose(&model, &shape),
        closed: !solids.is_empty(),
        summary: Vec::new(),
        mesh,
    })
}

fn wrapped_cone(mut surface: &ogeom::geom::SurfaceGeometry) -> bool {
    use ogeom::geom::SurfaceGeometry;
    let mut wrapped = false;
    loop {
        surface = match surface {
            SurfaceGeometry::Trimmed(t) => t.basis(),
            SurfaceGeometry::Offset(o) => o.basis(),
            SurfaceGeometry::Cone(_) => return wrapped,
            _ => return false,
        };
        wrapped = true;
    }
}
