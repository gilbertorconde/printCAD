//! Export: the document's bodies written as STEP, IGES, STL or 3MF.
//!
//! STEP carries the exact shapes, one part per body, gathered into one
//! kernel model, and the bodies' notes as drawn callouts: a leader from
//! the point to the label, named by the note's text and carrying it as
//! text, naming the faces the note is about on its own part. IGES carries
//! the same parts without notes, each solid as one solid entity or, for a
//! reader that takes no IGES solid, as its trimmed faces. The mesh
//! formats carry triangles: a body with a shape is meshed afresh at the
//! export's own tolerance (a print wants a finer mesh than the viewport),
//! placed where it sits and welded by the kernel in double precision, so a
//! closed solid arrives as a closed mesh rather than as faces that merely
//! touch. A body pressed with a surface finish or scaled for shrinkage, and
//! a mesh body, go out as their meshes, welded by position.

use std::collections::HashMap;
use std::path::Path;

use kernel_api::{KernelError, KernelResult, TessellationSettings, TriMesh};
use ogeom::math::{Point, Transform, Vector};
use ogeom::topo::{Model, Shape, Triangulation};

use crate::convert::{point, vector};
use crate::{mesh_intake, progress, tess};

mod pmi;
#[cfg(test)]
mod review_tests;

/// Semantic annotations of an exported body, with probes in its own frame.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ExportPmi {
    pub body: usize,
    pub annotations: kernel_api::SemanticPmi,
}

/// A file format export writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    Step,
    /// STEP with every surface and curve a NURBS: exact where one is, fitted
    /// within [`NURBS_TOLERANCE`] where not, for a reader that takes no other.
    StepNurbs,
    /// IGES with each solid one manifold solid entity (186).
    Iges,
    /// IGES with each solid written as its trimmed faces (144), for a
    /// reader that takes no IGES solid; it sews them back into the solid.
    IgesFaces,
    Stl,
    ThreeMf,
}

/// How far a surface fitted for a NURBS-only STEP may stray, in millimetres.
pub const NURBS_TOLERANCE: f64 = 1e-3;

impl ExportFormat {
    pub const ALL: [ExportFormat; 6] = [
        ExportFormat::Step,
        ExportFormat::StepNurbs,
        ExportFormat::Iges,
        ExportFormat::IgesFaces,
        ExportFormat::Stl,
        ExportFormat::ThreeMf,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ExportFormat::Step => "STEP",
            ExportFormat::StepNurbs => "STEP (NURBS)",
            ExportFormat::Iges => "IGES",
            ExportFormat::IgesFaces => "IGES (faces)",
            ExportFormat::Stl => "STL",
            ExportFormat::ThreeMf => "3MF",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            ExportFormat::Step | ExportFormat::StepNurbs => "step",
            ExportFormat::Iges | ExportFormat::IgesFaces => "igs",
            ExportFormat::Stl => "stl",
            ExportFormat::ThreeMf => "3mf",
        }
    }

    /// Whether the format carries triangles, and so a mesh tolerance.
    pub fn is_mesh(self) -> bool {
        matches!(self, ExportFormat::Stl | ExportFormat::ThreeMf)
    }

    /// The format a file name asks for, by extension.
    pub fn of_path(path: &Path) -> Option<Self> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        match ext.as_str() {
            "step" | "stp" => Some(ExportFormat::Step),
            "igs" | "iges" => Some(ExportFormat::Iges),
            "stl" => Some(ExportFormat::Stl),
            "3mf" => Some(ExportFormat::ThreeMf),
            _ => None,
        }
    }
}

/// One body to write: its name, its shape snapshot when it has one, and
/// the mesh the viewport draws.
pub struct ExportBody<'a> {
    pub name: String,
    pub brep: Option<&'a [u8]>,
    /// Where the snapshot's shape sits in the document, when the body is
    /// placed: a rigid row-major 4×4 matrix. The viewport's mesh is placed
    /// already.
    pub transform: Option<[[f64; 4]; 4]>,
    pub mesh: &'a TriMesh,
    /// What a mesh file writes of the body's faces once meshed, in the
    /// body's own frame, before it is placed (a surface texture pressed
    /// in); `None` writes them as meshed.
    pub finish: Option<&'a (dyn Fn(TriMesh) -> TriMesh + Sync)>,
    /// What a mesh file writes scaled by, per axis of the document's frame,
    /// about the body's middle where it sits: a printer's shrinkage made up
    /// for. STEP writes the body as drawn.
    pub scale: Option<[f64; 3]>,
    /// How much larger a mesh file draws the solid's round holes and
    /// bosses in radius, mm, `[holes, bosses]`: a printer that prints
    /// them off made up for, before the scale. STEP writes the body as
    /// drawn, and a body without a solid as it is.
    pub rounds: Option<[f64; 2]>,
    /// The colours the body shows in, for a format that carries colour
    /// (3MF; STL has none).
    pub colors: Option<ExportColors>,
}

/// The colours a body shows in, sRGB from 0 to 1: its own, and single
/// faces' over it, each by its index among the shape's faces (the index
/// `TriMesh::faces` gives a triangle's face); with them the name of the
/// material it is made of, which 3MF writes as its base material's name.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ExportColors {
    pub body: [f32; 3],
    pub faces: Vec<(u32, [f32; 3])>,
    pub material: Option<String>,
}

/// A note written with a body to STEP: its text, the point its leader
/// starts at and where its label stands, in the body's own frame.
#[derive(Debug, Clone, PartialEq)]
pub struct ExportNote {
    /// Which of the bodies it is on, by index.
    pub body: usize,
    pub text: String,
    pub at: [f32; 3],
    pub label: [f32; 3],
    /// Points on the faces the note is about, in the body's own frame:
    /// the callout names the face of the body's shape each lies on, so a
    /// reader ties the note to that face of that part.
    pub faces: Vec<[f64; 3]>,
}

/// What an export wrote.
#[derive(Debug)]
pub struct Exported {
    pub bytes: Vec<u8>,
    /// Bodies written.
    pub written: usize,
    /// Bodies the format could not carry, by name: a mesh body in STEP.
    pub skipped: Vec<String>,
    /// Triangles written, for the mesh formats.
    pub triangles: usize,
    /// Semantic annotations not written, by body and name: none of their
    /// probes landed on a face of the body's shape.
    pub annotations_left_out: Vec<String>,
    /// What the writer left out or carried only in part, a sentence each.
    pub warnings: Vec<String>,
}

/// One body's final welded triangles, in document coordinates.
#[derive(Debug)]
pub struct ReviewMesh {
    /// Index in the input slice, including bodies that wrote no triangles.
    pub index: usize,
    /// The writer's triangle stream, with positions rounded to viewport f32.
    pub mesh: TriMesh,
    /// Maximum unsigned distance to the placed, original exact faces, sampled
    /// at vertices, edge midpoints and centroids of up to 256 evenly indexed
    /// triangles. This is a one-way sample, not a tolerance or error bound.
    /// Unavailable for mesh bodies, finishes, scale or round compensation,
    /// open meshes, or any unsupported, failed or non-finite face query.
    pub deviation_mm: Option<f64>,
}

/// Write `bodies` as `format`; `detail` sets the mesh formats' tolerance.
pub fn export(
    bodies: &[ExportBody<'_>],
    format: ExportFormat,
    detail: &TessellationSettings,
) -> KernelResult<Exported> {
    export_with_notes(bodies, &[], format, detail)
}

/// Write `bodies` as `format`, with `notes` on them where the format
/// carries them (STEP); `detail` sets the mesh formats' tolerance.
pub fn export_with_notes(
    bodies: &[ExportBody<'_>],
    notes: &[ExportNote],
    format: ExportFormat,
    detail: &TessellationSettings,
) -> KernelResult<Exported> {
    export_with_annotations(bodies, notes, &[], format, detail)
}

/// Write drawn notes and face-associated semantic PMI where the format
/// carries annotations (STEP). Mesh formats write geometry alone.
pub fn export_with_annotations(
    bodies: &[ExportBody<'_>],
    notes: &[ExportNote],
    semantic: &[ExportPmi],
    format: ExportFormat,
    detail: &TessellationSettings,
) -> KernelResult<Exported> {
    export_with_metadata(bodies, notes, semantic, &[], format, detail)
}

/// As [`export_with_annotations`], with `metadata` written as the model's
/// own where the format carries it (3MF: each name one of the core
/// specification's, such as `Title` or `Application`, given once).
pub fn export_with_metadata(
    bodies: &[ExportBody<'_>],
    notes: &[ExportNote],
    semantic: &[ExportPmi],
    metadata: &[(&str, &str)],
    format: ExportFormat,
    detail: &TessellationSettings,
) -> KernelResult<Exported> {
    match format {
        ExportFormat::Step => export_exact(bodies, notes, semantic, Exact::Step),
        ExportFormat::StepNurbs => export_exact(bodies, notes, semantic, Exact::StepNurbs),
        ExportFormat::Iges => export_exact(bodies, notes, semantic, Exact::Iges),
        ExportFormat::IgesFaces => export_exact(bodies, notes, semantic, Exact::IgesFaces),
        ExportFormat::Stl | ExportFormat::ThreeMf => {
            export_mesh(bodies, metadata, format, detail, None)
        }
    }
}

/// Prepare the same bytes as [`export_with_metadata`], with the final mesh
/// stream for review. Exact formats return their real output and no meshes.
/// Ordinary export neither allocates review meshes nor runs their queries.
pub fn export_for_review(
    bodies: &[ExportBody<'_>],
    notes: &[ExportNote],
    semantic: &[ExportPmi],
    metadata: &[(&str, &str)],
    format: ExportFormat,
    detail: &TessellationSettings,
) -> KernelResult<(Exported, Vec<ReviewMesh>)> {
    let mut reviews = Vec::new();
    let output = if format.is_mesh() {
        export_mesh(bodies, metadata, format, detail, Some(&mut reviews))?
    } else {
        export_with_metadata(bodies, notes, semantic, metadata, format, detail)?
    };
    Ok((output, reviews))
}

/// A rigid row-major 4×4 matrix.
type Matrix = [[f64; 4]; 4];

/// The formats that carry exact shapes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Exact {
    Step,
    StepNurbs,
    Iges,
    IgesFaces,
}

fn export_exact(
    bodies: &[ExportBody<'_>],
    notes: &[ExportNote],
    semantic: &[ExportPmi],
    kind: Exact,
) -> KernelResult<Exported> {
    let nurbs = kind == Exact::StepNurbs;
    let iges = matches!(kind, Exact::Iges | Exact::IgesFaces);
    let format = if iges { "IGES" } else { "STEP" };
    progress::context(if iges { "Writing IGES" } else { "Writing STEP" });
    let mut model = Model::new();
    let mut skipped = Vec::new();
    // Each distinct shape once, as a part in its own frame; each body an
    // instance of its part where the body sits.
    let mut shapes: Vec<(&[u8], String, Vec<Shape>)> = Vec::new();
    // The colours each part shows in: bodies share a part only when they
    // show the same.
    let mut part_colors: Vec<Option<&ExportColors>> = Vec::new();
    let mut placed: Vec<(usize, String, Option<Matrix>)> = Vec::new();
    // Each body's part, by the body's index.
    let mut part_of: Vec<Option<usize>> = Vec::with_capacity(bodies.len());
    let mut annotated_parts = std::collections::HashSet::new();
    for (index, body) in bodies.iter().enumerate() {
        progress::checkpoint()
            .map_err(|e| KernelError::Other(anyhow::anyhow!("export stopped: {e}")))?;
        let Some(blob) = body.brep else {
            skipped.push(body.name.clone());
            part_of.push(None);
            continue;
        };
        // Semantic PMI belongs to this body, not every copy of its shape.
        let annotated = semantic
            .iter()
            .any(|p| p.body == index && !p.annotations.is_empty());
        let shared = (!annotated)
            .then(|| {
                shapes.iter().enumerate().position(|(i, (b, _, _))| {
                    *b == blob
                        && !annotated_parts.contains(&i)
                        && part_colors[i] == body.colors.as_ref()
                })
            })
            .flatten();
        let part = match shared {
            Some(part) => part,
            None => {
                let text = std::str::from_utf8(blob).map_err(|_| {
                    KernelError::InvalidInput(format!("{}: snapshot is not UTF-8", body.name))
                })?;
                let absorbed = ogeom::io::native::read_into(&mut model, text).map_err(|e| {
                    KernelError::InvalidInput(format!(
                        "{}: snapshot failed to parse: {e}",
                        body.name
                    ))
                })?;
                let mut own = Vec::new();
                for shape in absorbed.shapes {
                    own.push(if nurbs {
                        ogeom::algo::to_nurbs_within(
                            &mut model,
                            &shape,
                            NURBS_TOLERANCE,
                            tess::tolerances(),
                        )
                        .map(|built| built.shape)
                        .map_err(|e| {
                            KernelError::Other(anyhow::anyhow!(
                                "{}: converting to NURBS failed: {e}",
                                body.name
                            ))
                        })?
                    } else {
                        shape
                    });
                }
                shapes.push((blob, body.name.clone(), own));
                part_colors.push(body.colors.as_ref());
                shapes.len() - 1
            }
        };
        if annotated {
            annotated_parts.insert(part);
        }
        placed.push((part, body.name.clone(), body.transform));
        part_of.push(Some(part));
    }
    if placed.is_empty() {
        return Err(KernelError::InvalidInput(format!(
            "no body has a shape to write as {format}"
        )));
    }
    let written = placed.len();
    let mut document = ogeom::doc::Document::over(model);
    let fail = |e: ogeom::core::OgeomError| {
        KernelError::Other(anyhow::anyhow!("{format} writing failed: {e}"))
    };
    // The shapes each part is written as: where its body sits when there
    // is one body, else in the part's own frame.
    let single = placed.len() == 1;
    let mut parts: Vec<Vec<Shape>> = shapes.iter().map(|(_, _, own)| own.clone()).collect();
    if single {
        // One body: the part itself, where it sits.
        let (part, name, transform) = placed.remove(0);
        let mut written = Vec::new();
        for shape in &shapes[part].2 {
            let shape = match &transform {
                Some(matrix) => crate::ops::pattern::moved(document.model_mut(), shape, matrix)
                    .map_err(|e| KernelError::Other(anyhow::anyhow!("{name}: {e}")))?,
                None => shape.clone(),
            };
            document.add_part(name.clone(), shape.clone());
            written.push(shape);
        }
        parts[part] = written;
    } else {
        let root = document.add_assembly("Assembly");
        let mut products = Vec::with_capacity(shapes.len());
        for (_, name, own) in &shapes {
            let product = match own.as_slice() {
                [one] => document.add_part(name.clone(), one.clone()),
                many => {
                    let group = document.add_assembly(name.clone());
                    for (i, shape) in many.iter().enumerate() {
                        let piece = document.add_part(format!("{name} {}", i + 1), shape.clone());
                        document
                            .add_instance(group, piece, Transform::IDENTITY, None)
                            .map_err(fail)?;
                    }
                    group
                }
            };
            products.push(product);
        }
        for (part, name, transform) in placed {
            let at = match &transform {
                Some(matrix) => crate::ops::pattern::rigid_of(matrix).ok_or_else(|| {
                    KernelError::InvalidInput(format!("{name}: its placement is not rigid"))
                })?,
                None => Transform::IDENTITY,
            };
            document
                .add_instance(root, products[part], at, Some(name))
                .map_err(fail)?;
        }
    }
    for (shapes, colors) in parts.iter().zip(&part_colors) {
        if let Some(colors) = colors {
            colour_part(&mut document, shapes, colors);
        }
    }
    if iges {
        let options =
            ogeom::io::IgesOptions::default().with_solids_as_faces(kind == Exact::IgesFaces);
        let deck =
            ogeom::io::write_iges_with(&document, options, tess::tolerances()).map_err(fail)?;
        let mut warnings = deck.warnings;
        let annotated = notes.len()
            + semantic
                .iter()
                .filter(|p| !p.annotations.is_empty())
                .count();
        if annotated > 0 {
            warnings.push(format!(
                "{annotated} note(s) and annotation set(s) left out: IGES carries the shapes \
                 alone, STEP carries them too"
            ));
        }
        return Ok(Exported {
            bytes: deck.text.into_bytes(),
            written,
            skipped,
            triangles: 0,
            annotations_left_out: Vec::new(),
            warnings,
        });
    }
    // Each note where its body sits: the drawing's coordinates are the
    // document's, the bodies' placements applied. Its words go as the
    // callout's text as well as its name, and the faces it is about as the
    // topology it describes, which ties it to its own part.
    for note in notes {
        let (Some(body), Some(Some(part))) = (bodies.get(note.body), part_of.get(note.body)) else {
            continue;
        };
        let place = |p: [f64; 3]| {
            let p = match &body.transform {
                Some(m) => std::array::from_fn(|r| {
                    m[r][0] * p[0] + m[r][1] * p[1] + m[r][2] * p[2] + m[r][3]
                }),
                None => p,
            };
            point(p)
        };
        let items = note
            .faces
            .iter()
            .filter_map(|&p| {
                let probe = if single { place(p) } else { point(p) };
                face_at(document.model_mut(), &parts[*part], probe)
            })
            .collect();
        document.pmi_mut().callouts.push(ogeom::doc::Callout {
            name: note.text.clone(),
            plane: None,
            polylines: vec![vec![
                place(note.at.map(f64::from)),
                place(note.label.map(f64::from)),
            ]],
            annotates: None,
            items,
            text: Some(note.text.clone()),
        });
    }
    let left_out = pmi::write(&mut document, bodies, semantic, &part_of, &parts, single);
    let text = ogeom::io::write_step(&document, tess::tolerances())
        .map_err(|e| KernelError::Other(anyhow::anyhow!("STEP writing failed: {e}")))?;
    Ok(Exported {
        bytes: text.into_bytes(),
        written,
        skipped,
        triangles: 0,
        annotations_left_out: left_out,
        warnings: Vec::new(),
    })
}

/// Colour a part's shapes as its body shows: the body's colour on each
/// shape, and a face's own on the face at its index among the faces of
/// the shapes, in exploration order (the order `TriMesh::faces` counts).
fn colour_part(document: &mut ogeom::doc::Document, shapes: &[Shape], colors: &ExportColors) {
    let colour = |[r, g, b]: [f32; 3]| ogeom::doc::Colour {
        r: f64::from(r),
        g: f64::from(g),
        b: f64::from(b),
        a: 1.0,
    };
    let mut faces = Vec::new();
    for shape in shapes {
        document.set_colour(shape, colour(colors.body));
        if !colors.faces.is_empty() {
            faces.extend(
                ogeom::topo::explore(
                    document.model(),
                    shape,
                    ogeom::topo::Filter::OfType(ogeom::topo::ShapeType::Face),
                )
                .unwrap_or_default(),
            );
        }
    }
    for (index, c) in &colors.faces {
        if let Some(face) = faces.get(*index as usize) {
            document.set_colour(face, colour(*c));
        }
    }
}

/// The face of `shapes` nearest `probe`, when it lies within a pick's
/// reach of it.
fn face_at(model: &mut Model, shapes: &[Shape], probe: Point) -> Option<ogeom::topo::TShapeId> {
    let pick = crate::probe::at_point(probe, 0);
    shapes
        .iter()
        .filter_map(|shape| {
            crate::probe::face_within(model, shape, &pick, crate::probe::Reach::Pick)
                .ok()
                .flatten()
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(face, _)| face.node())
}

/// `mesh` scaled by `scale` per axis about the middle of its bounds; its
/// normals turned to stay square to its faces.
fn scaled_mesh(mesh: &mut TriMesh, scale: [f64; 3]) {
    let Some((lo, hi)) = mesh.bounds() else {
        return;
    };
    let mid: [f64; 3] = std::array::from_fn(|k| (f64::from(lo[k]) + f64::from(hi[k])) / 2.0);
    for p in &mut mesh.positions {
        *p = std::array::from_fn(|k| (mid[k] + (f64::from(p[k]) - mid[k]) * scale[k]) as f32);
    }
    for n in &mut mesh.normals {
        let m: [f64; 3] = std::array::from_fn(|k| f64::from(n[k]) / scale[k]);
        let len = (m[0] * m[0] + m[1] * m[1] + m[2] * m[2]).sqrt().max(1e-12);
        *n = m.map(|c| (c / len) as f32);
    }
}

fn export_mesh(
    bodies: &[ExportBody<'_>],
    metadata: &[(&str, &str)],
    format: ExportFormat,
    detail: &TessellationSettings,
    mut reviews: Option<&mut Vec<ReviewMesh>>,
) -> KernelResult<Exported> {
    detail
        .validate_edge_limits()
        .map_err(|e| KernelError::InvalidInput(e.into()))?;
    progress::context(match format {
        ExportFormat::Stl => "Writing STL",
        _ => "Writing 3MF",
    });
    let mut meshes = Vec::with_capacity(bodies.len());
    for (index, body) in bodies.iter().enumerate() {
        progress::checkpoint()
            .map_err(|e| KernelError::Other(anyhow::anyhow!("export stopped: {e}")))?;
        let faces_wanted = body.colors.as_ref().is_some_and(|c| !c.faces.is_empty());
        if let Some(blob) = body
            .brep
            .filter(|_| body.finish.is_none() && body.scale.is_none())
        {
            match solid_triangles(body, blob, detail, faces_wanted) {
                Ok((tri, faces)) => {
                    if !tri.triangles.is_empty() {
                        let colours = body.colors.as_ref().map(|c| colours_of(c, &faces));
                        meshes.push((index, body.name.clone(), tri, colours, material_of(body)));
                    }
                    continue;
                }
                Err(e) if detail.has_edge_limits() => return Err(e),
                // Unsized exports can still draw the faces separately.
                Err(_) => {}
            }
        }
        let mesh = match body.brep {
            Some(blob) => {
                let mut scaled;
                let detail = if let (Some(scale), Some(max)) = (body.scale, detail.max_edge) {
                    scaled = detail.clone();
                    let stretch = scale.into_iter().map(f64::abs).fold(1.0, f64::max);
                    scaled.max_edge = Some((f64::from(max) / stretch) as f32);
                    &scaled
                } else {
                    detail
                };
                let mesh = match body.rounds.filter(|r| r.iter().any(|d| *d != 0.0)) {
                    Some([hole, boss]) => {
                        let (mut model, root) = tess::read_blob(blob)?;
                        let shape = crate::rounds::offset_rounds(&mut model, &root, hole, boss)
                            .map_err(|e| {
                                KernelError::Other(anyhow::anyhow!("{}: {e}", body.name))
                            })?;
                        tess::mesh_shape(&model, &shape, &[], detail)?
                    }
                    None => tess::tessellate_blob(blob, &[], detail)?,
                };
                let mut mesh = match body.finish {
                    Some(finish) => finish(mesh),
                    None => mesh,
                };
                if let Some(m) = &body.transform {
                    moved_mesh(&mut mesh, m);
                }
                mesh
            }
            None => match body.finish {
                Some(finish) => finish(body.mesh.clone()),
                None => body.mesh.clone(),
            },
        };
        let mut mesh = mesh;
        if let Some(scale) = body.scale {
            scaled_mesh(&mut mesh, scale);
        }
        if !mesh.indices.is_empty() {
            let (tri, faces) = welded(&mesh)?;
            if body.brep.is_some() && detail.has_edge_limits() {
                check_sized_export(&tri, detail, &body.name)?;
            }
            let colours = body.colors.as_ref().map(|c| colours_of(c, &faces));
            meshes.push((index, body.name.clone(), tri, colours, material_of(body)));
        }
    }
    if meshes.is_empty() {
        return Err(KernelError::InvalidInput(
            "no body has triangles to write".into(),
        ));
    }
    let triangles = meshes.iter().map(|(_, _, t, _, _)| t.triangles.len()).sum();
    let written = meshes.len();
    let bytes = match format {
        ExportFormat::Stl => {
            let mut soup = Triangulation::new();
            for (index, _, mesh, _, _) in &meshes {
                if let Some(reviews) = &mut reviews {
                    reviews.push(review_mesh(*index, &bodies[*index], mesh));
                }
                let base = soup.positions.len() as u32;
                soup.positions.extend_from_slice(&mesh.positions);
                soup.normals.extend_from_slice(&mesh.normals);
                soup.triangles
                    .extend(mesh.triangles.iter().map(|t| t.map(|i| i + base)));
            }
            ogeom::io::stl::write(&soup, ogeom::io::stl::Encoding::Binary)
                .map_err(|e| KernelError::Other(anyhow::anyhow!("STL writing failed: {e}")))?
        }
        _ => {
            let laid: Vec<_> = meshes
                .into_iter()
                .map(|(index, name, mut mesh, colours, material)| {
                    let (colour, mut colours) = match colours {
                        Some((body, faces)) => (Some(body), faces),
                        None => (None, None),
                    };
                    let volumes = match (&material, &mut colours) {
                        (Some(material), Some(colours)) => {
                            volumes_by_colour(&mut mesh, colours, &name, material)
                        }
                        _ => Vec::new(),
                    };
                    if let Some(reviews) = &mut reviews {
                        reviews.push(review_mesh(index, &bodies[index], &mesh));
                    }
                    let material = material.filter(|_| volumes.is_empty());
                    (name, mesh, colour, colours, material, volumes)
                })
                .collect();
            let objects: Vec<ogeom::io::threemf::Object<'_>> = laid
                .iter()
                .map(|(name, mesh, colour, colours, material, volumes)| {
                    ogeom::io::threemf::Object {
                        name: Some(name.clone()),
                        colour: *colour,
                        colours: colours.clone(),
                        material: material.clone(),
                        volumes: volumes.clone(),
                        ..ogeom::io::threemf::Object::new(mesh)
                    }
                })
                .collect();
            ogeom::io::threemf::write_3mf_with_metadata(&objects, metadata)
                .map_err(|e| KernelError::Other(anyhow::anyhow!("3MF writing failed: {e}")))?
        }
    };
    Ok(Exported {
        bytes,
        written,
        skipped: Vec::new(),
        annotations_left_out: Vec::new(),
        warnings: Vec::new(),
        triangles,
    })
}

fn review_mesh(index: usize, body: &ExportBody<'_>, tri: &Triangulation) -> ReviewMesh {
    ReviewMesh {
        index,
        deviation_mm: sampled_deviation(body, tri),
        mesh: TriMesh {
            positions: tri
                .positions
                .iter()
                .map(|p| p.to_array().map(|c| c as f32))
                .collect(),
            normals: tri
                .normals
                .iter()
                .map(|n| [n.x as f32, n.y as f32, n.z as f32])
                .collect(),
            indices: tri.triangles.iter().flatten().copied().collect(),
            ..Default::default()
        },
    }
}

fn sampled_deviation(body: &ExportBody<'_>, mesh: &Triangulation) -> Option<f64> {
    if body.finish.is_some()
        || body.scale.is_some()
        || body.rounds.is_some_and(|r| r.iter().any(|d| *d != 0.0))
        || mesh.triangles.is_empty()
        || !mesh.is_closed()
    {
        return None;
    }
    let (mut model, mut shape) = tess::read_blob(body.brep?).ok()?;
    if let Some(matrix) = &body.transform {
        let at = crate::ops::pattern::rigid_of(matrix)?;
        shape = ogeom::algo::transformed(&mut model, &shape, at).ok()?.shape;
    }
    let tol = tess::tolerances();
    let faces = ogeom::topo::explore_unique(&model, &shape, ogeom::topo::ShapeType::Face).ok()?;
    if faces.is_empty() {
        return None;
    }
    // Every face must participate; omitting an unsupported face would report
    // a distance to a different surface rather than to this solid.
    let queries = faces
        .iter()
        .map(|face| ogeom::algo::PointDistance::of(&model, face, tol))
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    let count = mesh.triangles.len().min(256);
    let mut maximum = 0.0_f64;
    for sample in 0..count {
        let index = if count == 1 {
            0
        } else {
            sample * (mesh.triangles.len() - 1) / (count - 1)
        };
        let [a, b, c] = mesh.triangles[index].map(|i| mesh.positions[i as usize]);
        let samples = [
            a,
            b,
            c,
            a + (b - a) * 0.5,
            b + (c - b) * 0.5,
            c + (a - c) * 0.5,
            a + ((b - a) + (c - a)) * (1.0 / 3.0),
        ];
        for point in samples {
            let mut nearest = f64::INFINITY;
            for query in &queries {
                let (distance, _) = query.nearest(point, tol).ok()?;
                if !distance.is_finite() || distance < 0.0 {
                    return None;
                }
                nearest = nearest.min(distance);
            }
            maximum = maximum.max(nearest);
        }
    }
    Some(maximum)
}

/// A body's solid meshed by the kernel where it sits, in double precision
/// and welded into one closed surface; with it, when `faces_wanted`, the
/// face (by its index among the shape's faces) each triangle lies on.
fn solid_triangles(
    body: &ExportBody<'_>,
    blob: &[u8],
    detail: &TessellationSettings,
    faces_wanted: bool,
) -> KernelResult<(Triangulation, Option<Vec<u32>>)> {
    let fail =
        |e: &dyn std::fmt::Display| KernelError::Other(anyhow::anyhow!("{}: {e}", body.name));
    let (mut model, root) = tess::read_blob(blob)?;
    let mut shape = match body.rounds.filter(|r| r.iter().any(|d| *d != 0.0)) {
        Some([hole, boss]) => {
            crate::rounds::offset_rounds(&mut model, &root, hole, boss).map_err(|e| fail(&e))?
        }
        None => root,
    };
    if let Some(m) = &body.transform {
        let at = crate::ops::pattern::rigid_of(m)
            .ok_or_else(|| KernelError::InvalidInput(format!("{}: not rigid", body.name)))?;
        shape = ogeom::algo::transformed(&mut model, &shape, at)
            .map_err(|e| fail(&e))?
            .shape;
    }
    let tol = tess::tolerances();
    let deflection = tess::deflection_for(&model, &shape, detail)?;
    let welded = ogeom::mesh::triangulate_with_faces(&model, &shape, deflection, None, tol)
        .map_err(|e| fail(&e))?;
    if detail.has_edge_limits() {
        check_sized_export(&welded.mesh, detail, &body.name)?;
    }
    let faces = faces_wanted.then_some(welded.triangle_faces);
    Ok((welded.mesh, faces))
}

fn check_sized_export(
    mesh: &Triangulation,
    detail: &TessellationSettings,
    name: &str,
) -> KernelResult<()> {
    if !mesh.deflection_met {
        return Err(KernelError::Other(anyhow::anyhow!(
            "{name}: edge limits prevented meeting the chord or angular tolerance"
        )));
    }
    if !mesh.is_closed() {
        return Err(KernelError::Other(anyhow::anyhow!(
            "{name}: the mesh is not closed at the requested edge lengths"
        )));
    }
    if let Some(max) = detail.max_edge {
        tess::check_lengths(&mesh.triangles, |i| mesh.positions[i], f64::from(max))?;
    }
    Ok(())
}

/// Move a mesh's points and normals by a rigid row-major matrix.
fn moved_mesh(mesh: &mut TriMesh, m: &[[f64; 4]; 4]) {
    let apply = |v: [f32; 3], w: f64| -> [f32; 3] {
        let v = v.map(f64::from);
        std::array::from_fn(|r| {
            (m[r][0] * v[0] + m[r][1] * v[1] + m[r][2] * v[2] + m[r][3] * w) as f32
        })
    };
    for p in &mut mesh.positions {
        *p = apply(*p, 1.0);
    }
    for n in &mut mesh.normals {
        *n = apply(*n, 0.0);
    }
}

/// The mesh with coincident vertices ([`mesh_intake::SAME_POINT`]) merged,
/// whatever face they came from: a solid's faces share their boundary, and
/// the file should say so. A sliver whose corners weld together is no
/// triangle. With it, the face each kept triangle came from, where the
/// mesh names its triangles' faces.
fn welded(mesh: &TriMesh) -> KernelResult<(Triangulation, Option<Vec<u32>>)> {
    let intake = mesh_intake::intake(
        mesh,
        mesh_intake::Weld::Compact(mesh_intake::SAME_POINT),
        mesh_intake::Degenerate::Drop,
    )?;
    let corners = mesh.indices.as_chunks::<3>().0;
    let faces = (mesh.faces.len() == corners.len()).then(|| {
        corners
            .iter()
            .zip(&mesh.faces)
            .filter(|(t, _)| {
                let [a, b, c] = t.map(|v| intake.vertex[v as usize]);
                a != b && b != c && c != a
            })
            .map(|(_, face)| *face)
            .collect()
    });
    let Triangulation {
        positions,
        triangles,
        ..
    } = intake.tri;
    let mut normals = vec![Vector::new(0.0, 0.0, 0.0); positions.len()];
    for t in &triangles {
        let [a, b, c] = t.map(|i| positions[i as usize]);
        let n = (b - a).cross(c - a);
        for i in t {
            normals[*i as usize] += n;
        }
    }
    let normals = normals
        .into_iter()
        .map(|n| {
            let len = n.dot(n).sqrt();
            if len > 0.0 {
                n * (1.0 / len)
            } else {
                Vector::new(0.0, 0.0, 1.0)
            }
        })
        .collect();
    Ok((
        Triangulation {
            positions,
            normals,
            triangles,
            ..Triangulation::new()
        },
        faces,
    ))
}

/// A body's colours as a 3MF object writes them: the body's own, and one
/// per triangle when single faces have their own and `faces` names each
/// triangle's face.
fn colours_of(
    colors: &ExportColors,
    faces: &Option<Vec<u32>>,
) -> ([f64; 4], Option<Vec<[f64; 4]>>) {
    let rgba = |c: [f32; 3]| [f64::from(c[0]), f64::from(c[1]), f64::from(c[2]), 1.0];
    let body = rgba(colors.body);
    let per_triangle = faces
        .as_ref()
        .filter(|_| !colors.faces.is_empty())
        .map(|faces| {
            let own: HashMap<u32, [f64; 4]> = colors
                .faces
                .iter()
                .map(|(face, c)| (*face, rgba(*c)))
                .collect();
            faces
                .iter()
                .map(|face| own.get(face).copied().unwrap_or(body))
                .collect()
        });
    (body, per_triangle)
}

/// The name of the material `body` is made of, as a 3MF base material
/// can hold it: without the characters XML cannot carry and trimmed. A
/// name that is empty then, or reads as a colour code (which the file
/// would take for an unnamed base material), is left out.
fn material_of(body: &ExportBody<'_>) -> Option<String> {
    let name: String = body
        .colors
        .as_ref()?
        .material
        .as_deref()?
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '\u{fffe}' | '\u{ffff}'))
        .collect();
    let name = name.trim();
    let colour_code = name.strip_prefix('#').is_some_and(|hex| {
        matches!(hex.len(), 3 | 4 | 6 | 8) && hex.chars().all(|c| c.is_ascii_hexdigit())
    });
    (!name.is_empty() && !colour_code && name != "ogeom:uncoloured").then(|| name.to_string())
}

/// A body whose faces show colours of their own, laid out for a 3MF that
/// names its material: its triangles grouped by colour, in the order the
/// colours first appear, each group one volume of the material (a base
/// material holds one colour, so the object itself names none).
fn volumes_by_colour(
    mesh: &mut Triangulation,
    colours: &mut Vec<[f64; 4]>,
    name: &str,
    material: &str,
) -> Vec<ogeom::io::threemf::ThreeMfVolume> {
    let key = |c: &[f64; 4]| c.map(f64::to_bits);
    let mut first_seen: HashMap<[u64; 4], usize> = HashMap::new();
    for c in colours.iter() {
        let next = first_seen.len();
        first_seen.entry(key(c)).or_insert(next);
    }
    let mut order: Vec<usize> = (0..colours.len()).collect();
    order.sort_by_key(|&t| first_seen[&key(&colours[t])]);
    let permute = |len: usize| order.len() == len;
    mesh.triangles = order.iter().map(|&t| mesh.triangles[t]).collect();
    if permute(mesh.corner_parameters.len()) {
        mesh.corner_parameters = order.iter().map(|&t| mesh.corner_parameters[t]).collect();
    }
    if permute(mesh.corner_normals.len()) {
        mesh.corner_normals = order.iter().map(|&t| mesh.corner_normals[t]).collect();
    }
    *colours = order.iter().map(|&t| colours[t]).collect();
    let mut volumes = Vec::with_capacity(first_seen.len());
    let mut start = 0;
    while start < colours.len() {
        let end = start
            + colours[start..]
                .iter()
                .take_while(|c| key(c) == key(&colours[start]))
                .count();
        volumes.push(ogeom::io::threemf::ThreeMfVolume {
            name: Some(name.to_string()),
            role: ogeom::io::threemf::ObjectRole::Model,
            triangles: start..end,
            material: Some(material.to_string()),
        });
        start = end;
    }
    volumes
}

/// A STEP file of one part, `part`, carrying `items` as construction
/// geometry and no solid.
pub fn construction_step(
    part: &str,
    items: &[kernel_api::ConstructionItem],
) -> KernelResult<Vec<u8>> {
    let document = construction_document(part, items)?;
    let text = ogeom::io::write_step(&document, tess::tolerances())
        .map_err(|e| KernelError::Other(anyhow::anyhow!("STEP writing failed: {e}")))?;
    Ok(text.into_bytes())
}

/// An IGES file carrying `items` as construction geometry, with writer warnings.
pub fn construction_iges(
    part: &str,
    items: &[kernel_api::ConstructionItem],
) -> KernelResult<kernel_api::IgesExport> {
    let document = construction_document(part, items)?;
    let written = ogeom::io::iges::write_iges_reported(&document, tess::tolerances())
        .map_err(|e| KernelError::Other(anyhow::anyhow!("IGES writing failed: {e}")))?;
    Ok(kernel_api::IgesExport {
        text: written.text,
        warnings: written.warnings,
    })
}

fn construction_document(
    part: &str,
    items: &[kernel_api::ConstructionItem],
) -> KernelResult<ogeom::doc::Document> {
    use kernel_api::ConstructionShape as S;
    use ogeom::doc::ConstructionGeometry as G;
    use ogeom::geom::{BSplineCurve, CircleCurve, Curve, PlaneSurface};
    use ogeom::math::{Circle, Direction, Frame, KnotVector, Plane};
    if items.is_empty() {
        return Err(KernelError::InvalidInput("nothing to write".into()));
    }
    let tol = tess::tolerances();
    let fail =
        |name: &str, e: ogeom::core::OgeomError| KernelError::InvalidInput(format!("{name}: {e}"));
    let point = |p: [f64; 3]| point(p);
    let direction = |v: [f64; 3]| Direction::new(vector(v), tol);
    let mut model = Model::new();
    let nothing = ogeom::algo::make_compound(&mut model, &[])
        .map_err(|e| fail(part, e))?
        .shape;
    let mut document = ogeom::doc::Document::over(model);
    let product = document.add_part(part.to_string(), nothing);
    for item in items {
        let name = item.name.as_str();
        let geometry = match &item.shape {
            S::Point(p) => G::Point(point(*p)),
            S::Axis { origin, z, x } => G::Axis(
                Frame::new(
                    point(*origin),
                    direction(*z).map_err(|e| fail(name, e))?,
                    direction(*x).map_err(|e| fail(name, e))?,
                    tol,
                )
                .map_err(|e| fail(name, e))?,
            ),
            S::Polyline { points, closed } => {
                let mut at: Vec<Point> = points.iter().map(|p| point(*p)).collect();
                if *closed && let Some(first) = at.first().copied() {
                    at.push(first);
                }
                let n = at.len();
                if n < 2 {
                    continue;
                }
                // Degree one, a knot at every point.
                let mut knots = vec![0.0];
                knots.extend((0..n).map(|i| i as f64));
                knots.push((n - 1) as f64);
                let curve = BSplineCurve::new(
                    KnotVector::new(knots, 1).map_err(|e| fail(name, e))?,
                    at,
                    tol,
                )
                .map_err(|e| fail(name, e))?;
                G::Curve {
                    curve: Curve::from(curve),
                    range: (0.0, (n - 1) as f64),
                }
            }
            S::Circle {
                centre,
                normal,
                radius,
            } => {
                let z = direction(*normal).map_err(|e| fail(name, e))?;
                let circle = Circle::new(Frame::about(point(*centre), z), *radius, tol)
                    .map_err(|e| fail(name, e))?;
                G::Curve {
                    curve: Curve::from(CircleCurve::new(circle)),
                    range: (0.0, std::f64::consts::TAU),
                }
            }
            S::Plane {
                origin,
                normal,
                x_axis,
                u,
                v,
            } => {
                let frame = Frame::new(
                    point(*origin),
                    direction(*normal).map_err(|e| fail(name, e))?,
                    direction(*x_axis).map_err(|e| fail(name, e))?,
                    tol,
                )
                .map_err(|e| fail(name, e))?;
                let surface = PlaneSurface::over(
                    Plane::new(frame),
                    (u[0].min(-1e3), u[1].max(1e3)),
                    (v[0].min(-1e3), v[1].max(1e3)),
                )
                .map_err(|e| fail(name, e))?;
                G::Surface {
                    surface: surface.into(),
                    u: (u[0], u[1]),
                    v: (v[0], v[1]),
                }
            }
        };
        document
            .add_construction(product, name, geometry)
            .map_err(|e| fail(name, e))?;
    }
    Ok(document)
}

#[cfg(test)]
mod tests {
    /// A closed tetrahedron as loose triangles: one corner written `0.0`
    /// in some and `-0.0` in another, two corners 1e-6 and 1e-7 mm off in
    /// one triangle each. Export and every kernel read of a mesh weld it
    /// into the same closed four points.
    #[test]
    fn export_and_intake_weld_alike() {
        let [o, a, b, c] = [
            [0.0, 0.0, 0.0],
            [10.0, 0.0, 0.0],
            [0.0, 10.0, 0.0],
            [0.0, 0.0, 10.0],
        ];
        let triangles = [
            [o, b, a],
            [[-0.0, 0.0, -0.0], [10.000001, 0.0, 0.0], c],
            [o, [1.0e-7, 0.0, 10.0], b],
            [a, b, c],
        ];
        let mesh = kernel_api::TriMesh {
            positions: triangles.concat(),
            indices: (0..12).collect(),
            ..Default::default()
        };
        let (exported, _) = super::welded(&mesh).unwrap();
        let read = crate::mesh_intake::welded(&mesh).unwrap();
        assert_eq!(exported.positions.len(), 4);
        assert_eq!(read.positions, exported.positions);
        assert_eq!(read.triangles, exported.triangles);
        let mut uses = std::collections::HashMap::new();
        for t in &read.triangles {
            for k in 0..3 {
                let (u, v) = (t[k], t[(k + 1) % 3]);
                *uses.entry((u.min(v), u.max(v))).or_insert(0) += 1;
            }
        }
        assert!(uses.values().all(|n| *n == 2), "open: {uses:?}");
    }

    #[test]
    fn edge_limits_survive_placement_and_welding_or_refuse_the_export() {
        use super::*;
        use ogeom::math::Frame;
        let tol = tess::tolerances();
        let mut model = Model::with_tolerances(tol);
        let detail = TessellationSettings {
            max_edge: Some(1.2),
            ..Default::default()
        };
        let mesh = TriMesh::default();
        for solid in [
            ogeom::algo::make_box(&mut model, Frame::WORLD, (5.0, 4.0, 3.0), tol)
                .unwrap()
                .shape,
            ogeom::algo::make_cylinder(&mut model, Frame::WORLD, 2.0, 5.0, tol)
                .unwrap()
                .shape,
        ] {
            let blob = tess::write_blob(&model, &solid).unwrap();
            let body = ExportBody {
                name: "placed".into(),
                brep: Some(&blob),
                mesh: &mesh,
                transform: Some([
                    [0., -1., 0., 40.],
                    [1., 0., 0., 0.],
                    [0., 0., 1., 0.],
                    [0., 0., 0., 1.],
                ]),
                finish: None,
                scale: None,
                rounds: None,
                colors: None,
            };
            let (tri, _) = solid_triangles(&body, &blob, &detail, false).unwrap();
            assert!(tri.is_closed() && tri.volume() > 0.0);
            assert!(tri.positions.iter().all(|p| p.x > 35.0));
            for t in &tri.triangles {
                let [a, b, c] = t.map(|i| tri.positions[i as usize]);
                for v in [a - b, b - c, c - a] {
                    assert!(v.magnitude() <= 1.200001);
                }
            }
            let impossible = TessellationSettings {
                max_edge: Some(0.00001),
                ..Default::default()
            };
            assert!(export(&[body], ExportFormat::Stl, &impossible).is_err());
        }
    }

    /// A placed box meshed for a file: closed, its volume the box's, where
    /// it is placed, and each triangle named by the face it lies on, so a
    /// face's own colour covers that face and nothing else.
    #[test]
    fn a_solid_is_meshed_closed_where_it_sits_each_triangle_on_its_face() {
        use ogeom::topo::{Filter, ShapeType, explore};
        let tol = crate::tess::tolerances();
        let mut model = ogeom::topo::Model::with_tolerances(tol);
        let solid = ogeom::algo::make_box(
            &mut model,
            ogeom::math::Frame::WORLD,
            (10.0, 20.0, 30.0),
            tol,
        )
        .unwrap()
        .shape;
        let faces = explore(&model, &solid, Filter::OfType(ShapeType::Face)).unwrap();
        // Each face's plane, as the axis it stands across and where.
        let planes: Vec<(usize, f64)> = faces
            .iter()
            .map(|face| {
                let mesh = ogeom::mesh::triangulate(
                    &model,
                    face,
                    ogeom::mesh::Deflection::for_tolerances(tol),
                    tol,
                )
                .unwrap();
                let p = mesh.positions[0];
                let q = mesh.positions[1..].iter();
                let axis = (0..3)
                    .find(|&k| {
                        q.clone()
                            .all(|r| (r.to_array()[k] - p.to_array()[k]).abs() < 1e-9)
                    })
                    .unwrap();
                (axis, p.to_array()[axis])
            })
            .collect();
        let blob = crate::tess::write_blob(&model, &solid).unwrap();
        let mut shift = [[0.0; 4]; 4];
        for (k, row) in shift.iter_mut().enumerate() {
            row[k] = 1.0;
        }
        shift[0][3] = 100.0;
        let mesh = kernel_api::TriMesh::default();
        let body = super::ExportBody {
            name: "box".into(),
            brep: Some(&blob),
            transform: Some(shift),
            mesh: &mesh,
            finish: None,
            scale: None,
            rounds: None,
            colors: None,
        };
        let (tri, named) = super::solid_triangles(
            &body,
            &blob,
            &kernel_api::TessellationSettings::default(),
            true,
        )
        .unwrap();
        assert!(tri.is_closed());
        assert!((tri.volume() - 6000.0).abs() < 1e-6, "{}", tri.volume());
        let named = named.unwrap();
        assert_eq!(named.len(), tri.triangles.len());
        for (t, face) in tri.triangles.iter().zip(&named) {
            let (axis, at) = planes[*face as usize];
            let at = if axis == 0 { at + 100.0 } else { at };
            for v in t {
                let p = tri.positions[*v as usize].to_array();
                assert!((p[axis] - at).abs() < 1e-9, "{p:?} off face {face}");
            }
        }
        let mut each: Vec<u32> = named.clone();
        each.sort_unstable();
        each.dedup();
        assert_eq!(each.len(), 6, "every face has triangles");
    }

    /// A box with a round hole through it: every welded triangle is named
    /// by the face it lies on, the hole's wall or one of the box's planes,
    /// one name per triangle.
    #[test]
    fn a_box_with_a_hole_names_each_welded_triangle_by_its_face() {
        use ogeom::math::{Direction, Frame, Point, Vector};
        use ogeom::topo::{Filter, ShapeType, explore};
        let tol = crate::tess::tolerances();
        let mut model = ogeom::topo::Model::with_tolerances(tol);
        let block = ogeom::algo::make_box(&mut model, Frame::WORLD, (10.0, 20.0, 30.0), tol)
            .unwrap()
            .shape;
        let z = Direction::new(Vector::new(0.0, 0.0, 1.0), tol).unwrap();
        let x = Direction::new(Vector::new(1.0, 0.0, 0.0), tol).unwrap();
        let frame = Frame::new(Point::new(5.0, 10.0, -1.0), z, x, tol).unwrap();
        let bore = ogeom::algo::make_cylinder(&mut model, frame, 3.0, 32.0, tol)
            .unwrap()
            .shape;
        let solid = ogeom::boolean::cut(&mut model, &block, &bore, tol)
            .unwrap()
            .shape;
        let faces = explore(&model, &solid, Filter::OfType(ShapeType::Face)).unwrap();
        // Whether a point lies on each face's surface: the wall 3 from the
        // hole's axis, a plane at its place across its axis.
        let on_wall = |p: [f64; 3]| ((p[0] - 5.0).hypot(p[1] - 10.0) - 3.0).abs() < 1e-6;
        let surfaces: Vec<Box<dyn Fn([f64; 3]) -> bool>> = faces
            .iter()
            .map(|face| {
                let mesh = ogeom::mesh::triangulate(
                    &model,
                    face,
                    ogeom::mesh::Deflection::for_tolerances(tol),
                    tol,
                )
                .unwrap();
                let points: Vec<[f64; 3]> = mesh.positions.iter().map(|p| p.to_array()).collect();
                if points.iter().all(|p| on_wall(*p)) {
                    return Box::new(on_wall) as Box<dyn Fn([f64; 3]) -> bool>;
                }
                let axis = (0..3)
                    .find(|&k| points.iter().all(|p| (p[k] - points[0][k]).abs() < 1e-9))
                    .expect("a plane across an axis");
                let at = points[0][axis];
                Box::new(move |p: [f64; 3]| (p[axis] - at).abs() < 1e-6)
            })
            .collect();
        let blob = crate::tess::write_blob(&model, &solid).unwrap();
        let mesh = kernel_api::TriMesh::default();
        let body = super::ExportBody {
            name: "holed".into(),
            brep: Some(&blob),
            transform: None,
            mesh: &mesh,
            finish: None,
            scale: None,
            rounds: None,
            colors: None,
        };
        let (tri, named) = super::solid_triangles(
            &body,
            &blob,
            &kernel_api::TessellationSettings::default(),
            true,
        )
        .unwrap();
        assert!(tri.is_closed());
        let named = named.unwrap();
        assert_eq!(named.len(), tri.triangles.len());
        for (t, face) in tri.triangles.iter().zip(&named) {
            for v in t {
                let p = tri.positions[*v as usize].to_array();
                assert!(surfaces[*face as usize](p), "{p:?} off face {face}");
            }
        }
        let mut each = named.clone();
        each.sort_unstable();
        each.dedup();
        assert_eq!(each.len(), faces.len(), "every face has triangles");
    }
}
