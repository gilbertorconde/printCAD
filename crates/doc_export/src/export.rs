//! Writing bodies out: the export dialog's options (`ExportDraft`), the
//! bodies owned for the writer thread, their colours, notes and PMI, a
//! file per body, the print layout's copies, the slicer's command line,
//! and what the log says of an export.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use kernel_api::{LinearDeflectionMode, TessellationSettings, TriMesh};
use kernel_ogeom::export::{
    ExportBody, ExportColors, ExportFormat, ExportNote, ExportPmi, Exported, ReviewMesh,
    export_for_review, export_with_metadata,
};

/// The export dialog's options.
#[derive(Debug, Clone)]
pub struct ExportDraft {
    pub format: ExportFormat,
    /// Only the selected body, rather than every visible one.
    pub selected_only: bool,
    /// The mesh formats' tolerance.
    pub detail: TessellationSettings,
    /// One file per configuration, each named after it.
    pub every_configuration: bool,
    /// Bodies' surface textures pressed into the mesh formats.
    pub textures: bool,
    /// The print layout rather than the bodies where they sit: each part
    /// flat on the bed, as many as the parts list prints.
    pub layout: bool,
    /// One file per body (per copy, laid out), each named after it, in a
    /// folder, rather than one file of them all.
    pub per_body: bool,
}

impl Default for ExportDraft {
    fn default() -> Self {
        Self {
            format: ExportFormat::ThreeMf,
            selected_only: false,
            every_configuration: false,
            textures: true,
            layout: false,
            per_body: false,
            // A print resolves far finer than a screen: a hundredth of a
            // millimetre off the true surface and a few degrees per facet.
            detail: TessellationSettings {
                linear_deflection_mode: LinearDeflectionMode::AbsoluteMm,
                chord_tolerance: 0.01,
                angular_tolerance_deg: 5.0,
                ..TessellationSettings::default()
            },
        }
    }
}

/// One body's share of an export, owned so the writer thread can hold it.
pub struct OwnedBody {
    pub body: core_document::BodyId,
    pub name: String,
    pub brep: Option<Arc<Vec<u8>>>,
    /// Where the body sits, for its kernel shape; `None` when it has not
    /// moved.
    pub transform: Option<[[f64; 4]; 4]>,
    pub mesh: Arc<TriMesh>,
    /// The body's surface textures, to press into its mesh.
    pub pressing: Option<crate::textures::Pressing>,
    /// The body's shown notes, in its own frame; their `body` is set as
    /// the export takes them.
    pub notes: Vec<ExportNote>,
    /// The colours it shows in.
    pub colors: Option<ExportColors>,
}

/// The colours `body` shows in: its own (the one it was given, else the
/// default look) and each face's given or imported colour over it.
pub fn body_colors(
    document: &core_document::Document,
    body: core_document::BodyId,
) -> ExportColors {
    let entry = document.body(body);
    let own = entry.and_then(|b| b.display).unwrap_or_default().color;
    let mut faces: Vec<(u32, [f32; 3])> = document
        .derived()
        .imported_brep_face_colors(body)
        .unwrap_or_default()
        .iter()
        .enumerate()
        .map(|(i, c)| (i as u32, *c))
        .collect();
    if let (Some(entry), Some((mesh, _))) = (entry, document.derived().local_geometry(body)) {
        let count = mesh.faces.iter().max().map_or(0, |m| m + 1);
        for index in 0..count {
            if let Some(c) = entry.face_colors.iter().find(|c| c.is_face(&mesh, index)) {
                faces.retain(|(i, _)| *i != index);
                faces.push((index, c.color));
            }
        }
    }
    faces.sort_by_key(|(i, _)| *i);
    ExportColors {
        body: own,
        faces,
        material: entry
            .and_then(|b| b.material.as_ref())
            .map(|m| m.name.clone()),
    }
}

/// The notes a body's export carries, in the body's frame: those shown
/// (a note on a sketch while the sketch shows), each as its label reads,
/// on its face as the body is built now (or its sketch as evaluated) and
/// naming that face, then a callout of each cosmetic thread, its
/// designation at its bore's mouth, naming the bore.
pub fn body_notes(
    document: &core_document::Document,
    body: core_document::BodyId,
) -> Vec<ExportNote> {
    let local = document.derived().local_geometry(body);
    let mesh = local.as_ref().map(|(mesh, _)| mesh.as_ref());
    let notes = document
        .body_notes(body)
        .iter()
        .filter(|note| {
            !note.hidden
                && note.sketch.is_none_or(|anchor| {
                    document
                        .get_feature_meta(anchor.feature)
                        .is_none_or(|node| node.visible)
                })
        })
        .map(|note| {
            let placed = match note.sketch {
                Some(_) => document.note_placed_in_body(body, note),
                None => note.placed(mesh),
            };
            let (at, label) = (placed.at, placed.label);
            ExportNote {
                body: 0,
                text: document.note_text(note),
                at,
                label,
                faces: note.face.map(|_| at.map(f64::from)).into_iter().collect(),
            }
        });
    let threads = document.derived().body_threads(body).map(|thread| {
        let (at, label) = thread.leader();
        ExportNote {
            body: 0,
            text: thread.label(),
            at,
            label,
            faces: vec![thread.on_wall()],
        }
    });
    notes.chain(threads).collect()
}

/// The notes of the owned bodies at `indices`, as the kernel's export
/// takes them: each on its body's place among them.
pub fn export_notes(bodies: &[OwnedBody], indices: &[usize]) -> Vec<ExportNote> {
    indices
        .iter()
        .enumerate()
        .flat_map(|(at, &i)| {
            bodies[i].notes.iter().map(move |note| ExportNote {
                body: at,
                ..note.clone()
            })
        })
        .collect()
}

/// Gather the benches' world-space annotations and take them into each
/// source body's frame, before the export's own placement is applied.
pub fn export_pmi(
    document: &core_document::Document,
    registry: &core_document::DocumentService,
    bodies: &[OwnedBody],
    format: ExportFormat,
) -> Vec<ExportPmi> {
    if format.is_mesh() {
        return Vec::new();
    }
    bodies
        .iter()
        .enumerate()
        .filter_map(|(index, body)| {
            body.brep.as_ref()?;
            let mut annotations = registry.semantic_pmi(document, body.body);
            if annotations.is_empty() {
                return None;
            }
            let placement = document.body_placement(body.body);
            let rotation = placement.quat().as_dquat().inverse();
            let translation = placement.offset().as_dvec3();
            annotations
                .map_points(|p| (rotation * (glam::DVec3::from_array(p) - translation)).to_array());
            Some(ExportPmi {
                body: index,
                annotations,
            })
        })
        .collect()
}

impl OwnedBody {
    /// What a mesh file writes of the body's faces: its textures pressed
    /// in at the export's detail.
    fn finish(&self) -> Option<Finish<'_>> {
        let pressing = self.pressing.as_ref()?;
        Some(Box::new(move |mesh: TriMesh| {
            pressing.apply(&mesh, surface_texture::Detail::EXPORT)
        }))
    }
}

/// What a mesh file writes of one body's faces once meshed.
pub type Finish<'a> = Box<dyn Fn(TriMesh) -> TriMesh + Sync + 'a>;

/// Borrow the owned bodies at `indices` as the kernel's export takes
/// them, their finishes kept alive beside them.
pub fn borrowed<'a>(
    bodies: &'a [OwnedBody],
    finishes: &'a [Option<Finish<'a>>],
    indices: &[usize],
    scale: Option<[f64; 3]>,
    rounds: Option<[f64; 2]>,
) -> Vec<ExportBody<'a>> {
    indices
        .iter()
        .map(|&i| {
            let b = &bodies[i];
            ExportBody {
                name: b.name.clone(),
                brep: b.brep.as_deref().map(Vec::as_slice),
                transform: b.transform,
                mesh: &b.mesh,
                finish: finishes[i]
                    .as_deref()
                    .map(|f| f as &(dyn Fn(TriMesh) -> TriMesh + Sync)),
                scale,
                rounds,
                colors: b.colors.clone(),
            }
        })
        .collect()
}

/// The files an export writes: each its path and the owned bodies in it,
/// by index. One file of them all, or with `per_body` one per body in the
/// folder `path` names, each named after its body.
pub fn export_files(
    path: &Path,
    bodies: &[OwnedBody],
    format: ExportFormat,
    per_body: bool,
) -> Vec<(PathBuf, Vec<usize>)> {
    if per_body {
        let names: Vec<&str> = bodies.iter().map(|b| b.name.as_str()).collect();
        per_body_paths(path, &names, format)
            .into_iter()
            .enumerate()
            .map(|(i, path)| (path, vec![i]))
            .collect()
    } else {
        vec![(with_extension(path, format), (0..bodies.len()).collect())]
    }
}

/// A file in `folder` for each of `names`, named after it as a file name
/// may be (`file_stem_of`), a number added to a name another took first,
/// whatever its case.
pub fn per_body_paths(folder: &Path, names: &[&str], format: ExportFormat) -> Vec<PathBuf> {
    let mut taken = std::collections::HashSet::new();
    names
        .iter()
        .map(|name| {
            let stem = file_stem_of(name);
            let mut candidate = stem.clone();
            let mut n = 1;
            while !taken.insert(candidate.to_lowercase()) {
                n += 1;
                candidate = format!("{stem}-{n}");
            }
            folder.join(format!("{candidate}.{}", format.extension()))
        })
        .collect()
}

/// A file held for review: its exact bytes and the meshes those bytes carry.
/// Preparing it does not write to `path`; [`commit_files`] writes it unchanged.
pub struct PreparedFile {
    pub path: PathBuf,
    pub output: Exported,
    /// Each mesh's index names the original [`OwnedBody`] slice.
    pub previews: Vec<ReviewMesh>,
}

/// Generate every file for review without creating or replacing any output.
/// A generation failure discards the prepared files without writing them.
pub fn prepare_files(
    bodies: &[OwnedBody],
    semantic: &[ExportPmi],
    files: Vec<(PathBuf, Vec<usize>)>,
    draft: &ExportDraft,
    compensation: (Option<[f64; 3]>, Option<[f64; 2]>),
) -> Result<Vec<PreparedFile>, String> {
    generate_files(bodies, semantic, files, draft, compensation, true)
        .map(|(path, result)| match result {
            Ok((output, previews)) => Ok(PreparedFile {
                path,
                output,
                previews,
            }),
            Err(e) if draft.per_body => Err(format!("{}: {e}", path.display())),
            Err(e) => Err(e),
        })
        .collect()
}

/// Write the reviewed bytes without generating geometry again. Each file is
/// replaced atomically, with its outcome returned in the prepared order.
pub fn commit_files(files: Vec<PreparedFile>) -> Vec<(PathBuf, Result<Exported, String>)> {
    files
        .into_iter()
        .map(|PreparedFile { path, output, .. }| {
            let result = write_file(&path, output);
            (path, result)
        })
        .collect()
}

/// Write each of `files` from `bodies` as `draft` says: its bodies, their
/// notes and their annotations. Each file's outcome, in order; a file
/// written goes in whole or not at all. Files are generated and written
/// one at a time, without retaining review meshes.
pub fn write_files(
    bodies: &[OwnedBody],
    semantic: &[ExportPmi],
    files: Vec<(PathBuf, Vec<usize>)>,
    draft: &ExportDraft,
    compensation: (Option<[f64; 3]>, Option<[f64; 2]>),
) -> Vec<(PathBuf, Result<Exported, String>)> {
    generate_files(bodies, semantic, files, draft, compensation, false)
        .map(|(path, result)| {
            let result = result.and_then(|(output, _)| write_file(&path, output));
            (path, result)
        })
        .collect()
}

fn write_file(path: &Path, output: Exported) -> Result<Exported, String> {
    app_platform::write(path, &output.bytes)
        .map(|()| output)
        .map_err(|e| format!("could not write the file: {e}"))
}

fn generate_files<'a>(
    bodies: &'a [OwnedBody],
    semantic: &'a [ExportPmi],
    files: Vec<(PathBuf, Vec<usize>)>,
    draft: &'a ExportDraft,
    (scale, rounds): (Option<[f64; 3]>, Option<[f64; 2]>),
    review: bool,
) -> impl Iterator<Item = (PathBuf, Result<(Exported, Vec<ReviewMesh>), String>)> + 'a {
    let finishes: Vec<_> = bodies.iter().map(OwnedBody::finish).collect();
    files.into_iter().map(move |(path, indices)| {
        let borrowed = borrowed(bodies, &finishes, &indices, scale, rounds);
        let notes = export_notes(bodies, &indices);
        let semantic: Vec<ExportPmi> = semantic
            .iter()
            .filter_map(|p| {
                let at = indices.iter().position(|i| *i == p.body)?;
                Some(ExportPmi {
                    body: at,
                    annotations: p.annotations.clone(),
                })
            })
            .collect();
        let application = match core_document::stamp::writer_version() {
            "" => "printCAD".to_string(),
            version => format!("printCAD {version}"),
        };
        // A file name may hold control characters, which XML cannot.
        let title: Option<String> = path.file_stem().map(|s| {
            s.to_string_lossy()
                .chars()
                .filter(|c| !c.is_control())
                .collect()
        });
        let mut metadata = vec![("Application", application.as_str())];
        if let Some(title) = title.as_deref() {
            metadata.push(("Title", title));
        }
        let result = if review {
            export_for_review(
                &borrowed,
                &notes,
                &semantic,
                &metadata,
                draft.format,
                &draft.detail,
            )
            .map(|(output, mut previews)| {
                for preview in &mut previews {
                    preview.index = indices[preview.index];
                }
                (output, previews)
            })
        } else {
            export_with_metadata(
                &borrowed,
                &notes,
                &semantic,
                &metadata,
                draft.format,
                &draft.detail,
            )
            .map(|output| (output, Vec::new()))
        }
        .map_err(|e| e.to_string());
        (path, result)
    })
}

/// What the log says of an export thread that ended without an outcome.
pub const EXPORT_STOPPED: &str = "The export stopped without writing the file";

/// A finished export, for the log.
pub struct ExportOutcome {
    /// Each file and what writing it came to.
    pub files: Vec<(PathBuf, Result<kernel_ogeom::export::Exported, String>)>,
    /// The slicer command to open the file with once written, when the
    /// export was a send to the slicer.
    pub open_with: Option<String>,
}

/// `path` with the format's extension, unless it already names one the
/// format answers to.
pub fn with_extension(path: &Path, format: ExportFormat) -> PathBuf {
    if ExportFormat::of_path(path).map(ExportFormat::extension) == Some(format.extension()) {
        path.to_path_buf()
    } else {
        let mut name = path.as_os_str().to_owned();
        name.push(".");
        name.push(format.extension());
        PathBuf::from(name)
    }
}

/// The parts among `parts` that have a body of `bodies`.
pub fn parts_of(
    parts: Vec<core_document::PrintPart>,
    bodies: &[core_document::BodyId],
) -> Vec<core_document::PrintPart> {
    parts
        .into_iter()
        .filter(|p| p.bodies.iter().any(|b| bodies.contains(b)))
        .collect()
}

/// Log how an export went, and open it in the slicer it was for when
/// `open` and it was written.
pub fn report_export(outcome: ExportOutcome, open: bool) {
    let ExportOutcome { files, open_with } = outcome;
    let single = files.len() == 1;
    for (path, result) in files {
        let exported = match result {
            Ok(exported) => exported,
            Err(err) => {
                app_log::error(format!("Export to {} failed: {err}", path.display()));
                continue;
            }
        };
        let mut line = format!(
            "Exported {} to {}",
            match exported.written {
                1 => "1 body".to_string(),
                n => format!("{n} bodies"),
            },
            path.display()
        );
        if exported.triangles > 0 {
            line.push_str(&format!(" ({} triangles)", exported.triangles));
        }
        app_log::info(line);
        if !exported.skipped.is_empty() {
            app_log::warn(format!(
                "Left out, as meshes have no exact shape to write: {}",
                exported.skipped.join(", ")
            ));
        }
        if !exported.annotations_left_out.is_empty() {
            app_log::warn(format!(
                "Annotations left out, as they lie on no face of their body: {}",
                exported.annotations_left_out.join(", ")
            ));
        }
        for warning in &exported.warnings {
            app_log::warn(warning.clone());
        }
        if let Some(command) = open_with.as_deref().filter(|_| open && single) {
            match open_in_slicer(command, &path) {
                Ok(program) => app_log::info(format!("Opened it with {program}")),
                Err(err) => app_log::error(format!(
                    "Could not open it in the slicer: {err}. Set the slicer \
                     in Preferences › 3D printing."
                )),
            }
        }
    }
}

/// The copies of a print layout, each its body's shape where the layout
/// puts it, named as the layout names them.
pub fn layout_bodies(
    document: &core_document::Document,
    layout: &doc_render::print_layout::Layout,
    textured: bool,
) -> Vec<OwnedBody> {
    let mut pictures = crate::textures::Pictures::new();
    layout
        .pieces
        .iter()
        .filter_map(|piece| {
            let pressing = textured
                .then(|| crate::textures::Pressing::of(document, piece.body, &mut pictures))
                .flatten();
            let brep = document.derived().imported_brep_blob_arc(piece.body);
            let (local, _) = document.derived().local_geometry(piece.body)?;
            if local.indices.is_empty() {
                return None;
            }
            Some(match brep {
                Some(brep) => OwnedBody {
                    body: piece.body,
                    name: piece.name.clone(),
                    brep: Some(brep),
                    transform: Some(piece.placement.rows()),
                    mesh: local,
                    pressing,
                    notes: body_notes(document, piece.body),
                    colors: Some(body_colors(document, piece.body)),
                },
                // A mesh body has only its triangles: pressed in its own
                // frame, then moved to the bed.
                None => {
                    let pressed = match &pressing {
                        Some(pressing) => pressing.apply(&local, surface_texture::Detail::EXPORT),
                        None => (*local).clone(),
                    };
                    OwnedBody {
                        body: piece.body,
                        name: piece.name.clone(),
                        brep: None,
                        transform: None,
                        mesh: Arc::new(piece.placement.mesh(&pressed)),
                        pressing: None,
                        notes: Vec::new(),
                        colors: Some(body_colors(document, piece.body)),
                    }
                }
            })
        })
        .collect()
}

/// A document name as a file name: letters, digits and a few marks kept,
/// anything else a dash.
pub fn file_stem_of(name: &str) -> String {
    let stem: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '-'
            }
        })
        .collect();
    if stem.trim_matches('-').is_empty() {
        "model".to_string()
    } else {
        stem
    }
}

/// A command line split into words: spaces separate, double quotes hold a
/// word with spaces together.
pub fn command_words(command: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quoted = false;
    let mut started = false;
    for c in command.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                started = true;
            }
            c if c.is_whitespace() && !quoted => {
                if started {
                    words.push(std::mem::take(&mut word));
                    started = false;
                }
            }
            c => {
                word.push(c);
                started = true;
            }
        }
    }
    if started {
        words.push(word);
    }
    words
}

/// The program and arguments that open `file` with `command`: `{file}`
/// stands for the path, which otherwise goes last; an empty command hands
/// the file to the system's application for its type.
pub fn slicer_invocation(command: &str, file: &Path) -> (String, Vec<String>) {
    let mut words = command_words(command);
    if words.is_empty() {
        words.push(local_ipc::SYSTEM_OPENER.to_string());
    }
    let file = file.display().to_string();
    let program = words.remove(0);
    let named = words.iter().any(|w| w.contains("{file}"));
    let mut args: Vec<String> = words
        .into_iter()
        .map(|w| w.replace("{file}", &file))
        .collect();
    if !named {
        args.push(file);
    }
    (program, args)
}

/// The slicers this run started that are still running, and when the
/// latest was handed its file.
pub static SLICERS: std::sync::Mutex<(usize, Option<std::time::Instant>)> =
    std::sync::Mutex::new((0, None));

/// How long a slicer handed a file is given to read it. A slicer started
/// through the system's opener outlives the process this run watches, so
/// the time is what keeps its file until it has loaded.
pub const SLICER_READS_WITHIN: std::time::Duration = std::time::Duration::from_secs(60);

/// Whether the files handed to slicers may go: none of the slicers
/// started is still running (one may load its file again), and the
/// latest was handed its file long enough ago to have read it.
pub fn slicer_files_may_go(
    running: usize,
    handed: Option<std::time::Instant>,
    now: std::time::Instant,
) -> bool {
    running == 0 && handed.is_none_or(|at| now.duration_since(at) >= SLICER_READS_WITHIN)
}

/// Start the slicer on `file` beside the app, and say which program ran.
pub fn open_in_slicer(command: &str, file: &Path) -> std::io::Result<String> {
    let (program, args) = slicer_invocation(command, file);
    let mut child = local_ipc::background(&mut std::process::Command::new(&program))
        .args(&args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()?;
    {
        let mut slicers = SLICERS.lock().unwrap_or_else(|e| e.into_inner());
        slicers.0 += 1;
        slicers.1 = Some(std::time::Instant::now());
    }
    // Collected when it exits, so it never lingers as a finished process.
    std::thread::spawn(move || {
        let _ = child.wait();
        let mut slicers = SLICERS.lock().unwrap_or_else(|e| e.into_inner());
        slicers.0 = slicers.0.saturating_sub(1);
    });
    Ok(program)
}

/// The bodies an export of `draft` writes: the copies of `layout` when
/// given (laid out of the parts `listed` alone, when listed), else those
/// `listed`, else every visible body with geometry that
/// no bench calls bought; their textures with them when the draft presses
/// them into a mesh format. The dialog, the slicer and a script's export
/// all take their bodies here.
pub fn owned_bodies(
    (document, registry): (&core_document::Document, &core_document::DocumentService),
    draft: &ExportDraft,
    listed: Option<&[core_document::BodyId]>,
    layout: Option<&doc_render::print_layout::Layout>,
) -> Vec<OwnedBody> {
    let textured = draft.textures && draft.format.is_mesh();
    if let Some(layout) = layout {
        return layout_bodies(document, layout, textured);
    }
    let not_made = match listed {
        Some(_) => Vec::new(),
        None => registry.not_printed(document),
    };
    bodies_to_export(
        document,
        |id| match listed {
            Some(list) => list.contains(&id),
            None => document.imported_body_effective_visible(id) && !not_made.contains(&id),
        },
        textured,
    )
}

/// Write what `draft` asks for to `path` now, on this thread: `bodies` of
/// `document` (every one an export of everything takes when `None`), or
/// the copies of `layout` when given (those of `bodies`' parts alone, when
/// both are). A mesh format makes up for the printer as `compensation`
/// says, when given. With `draft.per_body`, `path` is the folder each
/// body's file goes in. What a script's export does: each file written,
/// or the first that failed.
pub fn export_document(
    (document, registry): (&core_document::Document, &core_document::DocumentService),
    path: PathBuf,
    draft: &ExportDraft,
    bodies: Option<Vec<core_document::BodyId>>,
    layout: Option<&doc_render::print_layout::Layout>,
    compensation: Option<&settings::PrintCompensation>,
) -> Result<Vec<(PathBuf, kernel_ogeom::export::Exported)>, String> {
    let format = draft.format;
    let owned = owned_bodies((document, registry), draft, bodies.as_deref(), layout);
    if owned.is_empty() {
        return Err("there is nothing to export".to_string());
    }
    let compensation = compensation.filter(|_| format.is_mesh());
    let scale = compensation.map(|c| c.scale);
    let rounds = compensation
        .map(|c| [c.holes, c.bosses])
        .filter(|r| r.iter().any(|d| *d != 0.0));
    let files = export_files(&path, &owned, format, draft.per_body);
    let semantic = export_pmi(document, registry, &owned, format);
    write_files(&owned, &semantic, files, draft, (scale, rounds))
        .into_iter()
        .map(|(path, result)| {
            result
                .map(|exported| (path.clone(), exported))
                .map_err(|e| {
                    if draft.per_body {
                        format!("{}: {e}", path.display())
                    } else {
                        e
                    }
                })
        })
        .collect()
}

/// What a script's export answers: where it wrote (the folder, for a file
/// per body, with each file), and how many bodies, left out and triangles.
pub fn export_answer(
    folder: Option<&Path>,
    files: &[(PathBuf, kernel_ogeom::export::Exported)],
) -> serde_json::Value {
    let path = folder
        .map(Path::to_path_buf)
        .or_else(|| files.first().map(|(p, _)| p.clone()))
        .unwrap_or_default();
    let mut answer = serde_json::json!({
        "path": path.display().to_string(),
        "written": files.iter().map(|(_, e)| e.written).sum::<usize>(),
        "skipped": files.iter().flat_map(|(_, e)| e.skipped.clone()).collect::<Vec<_>>(),
        "triangles": files.iter().map(|(_, e)| e.triangles).sum::<usize>(),
    });
    if folder.is_some() {
        answer["files"] = files
            .iter()
            .map(|(p, _)| serde_json::json!(p.display().to_string()))
            .collect();
    }
    answer
}

/// The bodies of `document` that `take` accepts and that have geometry,
/// in tree order, their surface textures with them when `textured`.
pub fn bodies_to_export(
    document: &core_document::Document,
    take: impl Fn(core_document::BodyId) -> bool,
    textured: bool,
) -> Vec<OwnedBody> {
    let mut pictures = crate::textures::Pictures::new();
    let mut out: Vec<(usize, OwnedBody)> = document
        .derived()
        .imported_geometries()
        .filter(|(id, geometry)| !geometry.mesh.indices.is_empty() && take(**id))
        .map(|(id, geometry)| {
            let order = document
                .bodies()
                .iter()
                .position(|b| b.id == *id)
                .unwrap_or(usize::MAX);
            let name = document
                .bodies()
                .get(order)
                .map(|b| b.name.clone())
                .unwrap_or_else(|| format!("Body {}", &id.0.to_string()[..8]));
            (
                order,
                OwnedBody {
                    body: *id,
                    name,
                    brep: document.derived().imported_brep_blob_arc(*id),
                    transform: {
                        let placement = document.body_placement(*id);
                        (!placement.is_identity()).then(|| placement.rows())
                    },
                    mesh: Arc::clone(&geometry.mesh),
                    pressing: textured
                        .then(|| crate::textures::Pressing::of(document, *id, &mut pictures))
                        .flatten(),
                    notes: body_notes(document, *id),
                    colors: Some(body_colors(document, *id)),
                },
            )
        })
        .collect();
    out.sort_by_key(|(order, body)| (*order, body.name.clone()));
    out.into_iter().map(|(_, body)| body).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 10 mm box built by the kernel, its top face textured.
    fn textured_box(textured: bool) -> core_document::Document {
        use kernel_api::{BooleanOp, Placement, PrimitiveKind, SolidOp};
        let built = kernel_ogeom::OgeomKernel::new()
            .execute_solid_chain(kernel_ogeom::ChainRequest::new(
                &[SolidOp::Primitive {
                    kind: PrimitiveKind::Box {
                        length: 10.0,
                        width: 10.0,
                        height: 10.0,
                    },
                    placement: Placement::default(),
                    op: BooleanOp::NewSolid,
                }],
                &TessellationSettings::default(),
            ))
            .unwrap();
        let mut doc = core_document::Document::new("t");
        let body = doc.create_body(None);
        let mesh = Arc::new(built.mesh.clone());
        let top = mesh
            .indices
            .as_chunks::<3>()
            .0
            .iter()
            .zip(&mesh.faces)
            .find(|(t, _)| {
                t.iter()
                    .all(|i| (mesh.positions[*i as usize][2] - 10.0).abs() < 1e-4)
            })
            .map(|(_, f)| *f)
            .unwrap();
        doc.derived_mut()
            .set_imported_geometry(body, crate::test_support::geometry(Arc::clone(&mesh)));
        doc.derived_mut()
            .set_imported_brep_data(body, built.brep_blob, Vec::new());
        if textured {
            doc.set_body_textures(
                body,
                vec![core_document::FaceTexture {
                    texture: surface_texture::Texture {
                        tile_mm: 2.0,
                        depth_mm: 0.5,
                        ..Default::default()
                    },
                    faces: vec![core_document::FaceKey::of(&mesh, top)],
                }],
            );
        }
        doc
    }

    /// What exporting `doc` as `format` writes, the file taken away again.
    fn export(
        doc: &core_document::Document,
        format: ExportFormat,
        layout: Option<&doc_render::print_layout::Layout>,
    ) -> kernel_ogeom::export::Exported {
        let path = std::env::temp_dir().join(format!("export-{}", uuid::Uuid::new_v4()));
        let mut files = export_document(
            (doc, &core_document::DocumentService::default()),
            path,
            &ExportDraft {
                format,
                ..Default::default()
            },
            None,
            layout,
            None,
        )
        .unwrap();
        let (path, exported) = files.remove(0);
        let _ = std::fs::remove_file(path);
        exported
    }

    /// A binary STL's triangle count and the corners of its bounds.
    fn stl_bounds(bytes: &[u8]) -> (usize, [f32; 3], [f32; 3]) {
        let count = u32::from_le_bytes(bytes[80..84].try_into().unwrap()) as usize;
        let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
        for t in 0..count {
            for v in 0..3 {
                let at = 84 + t * 50 + 12 + v * 12;
                for k in 0..3 {
                    let c =
                        f32::from_le_bytes(bytes[at + k * 4..at + k * 4 + 4].try_into().unwrap());
                    lo[k] = lo[k].min(c);
                    hi[k] = hi[k].max(c);
                }
            }
        }
        (count, lo, hi)
    }

    fn tetra(x: f32) -> TriMesh {
        TriMesh {
            positions: vec![
                [x, 0.0, 0.0],
                [x + 10.0, 0.0, 0.0],
                [x, 10.0, 0.0],
                [x, 0.0, 10.0],
            ],
            indices: vec![0, 2, 1, 0, 1, 3, 0, 3, 2, 1, 2, 3],
            ..Default::default()
        }
    }

    #[test]
    fn prepared_files_commit_reviewed_bytes_and_original_body_indices() {
        let mut doc = core_document::Document::new("review");
        for (name, x) in [("Left", 0.0), ("Middle", 20.0), ("Right", 40.0)] {
            let body = doc.create_body(Some(name.into()));
            doc.derived_mut()
                .set_imported_geometry(body, crate::test_support::geometry(tetra(x)));
        }
        let bodies = bodies_to_export(&doc, |_| true, false);
        let folder = std::env::temp_dir().join(format!("export-review-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&folder).unwrap();
        let paths = [folder.join("Ends.stl"), folder.join("Middle.stl")];
        let prepared = prepare_files(
            &bodies,
            &[],
            vec![(paths[0].clone(), vec![2, 0]), (paths[1].clone(), vec![1])],
            &ExportDraft {
                format: ExportFormat::Stl,
                ..Default::default()
            },
            (Some([1.2, 1.0, 1.0]), None),
        )
        .unwrap();
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 0);
        let indices: Vec<Vec<_>> = prepared
            .iter()
            .map(|file| file.previews.iter().map(|mesh| mesh.index).collect())
            .collect();
        assert_eq!(indices, [vec![2, 0], vec![1]]);
        for file in &prepared {
            let corners: Vec<_> = file
                .previews
                .iter()
                .flat_map(|preview| {
                    preview
                        .mesh
                        .indices
                        .iter()
                        .map(|&i| preview.mesh.positions[i as usize])
                })
                .collect();
            let written: Vec<_> = stl_triangles(&file.output.bytes)
                .into_iter()
                .flatten()
                .collect();
            assert!(same_corners(&corners, &written));
            assert!(file.previews.iter().all(|mesh| mesh.deviation_mm.is_none()));
        }
        let (_, lo, hi) = stl_bounds(&prepared[0].output.bytes);
        // A 20% X compensation expands each 10 mm body by 1 mm at either end.
        assert!((lo[0] + 1.0).abs() < 1e-4 && (hi[0] - 51.0).abs() < 1e-4);
        let bytes: Vec<_> = prepared
            .iter()
            .map(|file| file.output.bytes.clone())
            .collect();
        drop(bodies);
        drop(doc);
        let committed = commit_files(prepared);
        for (i, (path, result)) in committed.into_iter().enumerate() {
            assert_eq!(path, paths[i]);
            let output = result.unwrap();
            assert_eq!(output.bytes, bytes[i]);
            assert_eq!(std::fs::read(path).unwrap(), bytes[i]);
        }
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_failed_preparation_leaves_existing_files_untouched() {
        let doc = textured_box(false);
        let bodies = bodies_to_export(&doc, |_| true, false);
        let folder = std::env::temp_dir().join(format!("export-review-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&folder).unwrap();
        let existing = folder.join("Existing.stl");
        std::fs::write(&existing, b"existing output").unwrap();
        let files = vec![
            (existing.clone(), vec![0]),
            (folder.join("Empty.stl"), vec![]),
            (folder.join("After.stl"), vec![0]),
        ];
        let draft = ExportDraft {
            format: ExportFormat::Stl,
            ..Default::default()
        };
        let result = prepare_files(&bodies, &[], files.clone(), &draft, (None, None));
        let error = result.err().expect("an empty mesh export is refused");
        assert!(error.contains("no body has triangles to write"), "{error}");
        assert_eq!(std::fs::read(&existing).unwrap(), b"existing output");
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1);

        // Direct exports retain writes on either side of a failed file.
        let written = write_files(&bodies, &[], files, &draft, (None, None));
        for i in [0, 2] {
            let (path, result) = &written[i];
            let output = result.as_ref().unwrap();
            assert_eq!(std::fs::read(path).unwrap(), output.bytes);
            assert_eq!(stl_bounds(&output.bytes).1, [0.0, 0.0, 0.0]);
        }
        let error = written[1].1.as_ref().unwrap_err();
        assert!(error.contains("no body has triangles to write"), "{error}");
        assert!(!folder.join("Empty.stl").exists());
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn committing_prepared_files_reports_each_write_failure_and_continues() {
        let doc = textured_box(false);
        let bodies = bodies_to_export(&doc, |_| true, false);
        let folder = std::env::temp_dir().join(format!("export-review-{}", uuid::Uuid::new_v4()));
        let paths = [folder.join("blocked/Bad.stl"), folder.join("Good.stl")];
        let prepared = prepare_files(
            &bodies,
            &[],
            paths.iter().map(|path| (path.clone(), vec![0])).collect(),
            &ExportDraft {
                format: ExportFormat::Stl,
                ..Default::default()
            },
            (None, None),
        )
        .unwrap();
        assert!(
            !folder.exists(),
            "preparation creates no output directories"
        );
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("blocked"), b"not a directory").unwrap();
        let mut committed = commit_files(prepared).into_iter();
        let (path, result) = committed.next().unwrap();
        assert_eq!(path, paths[0]);
        let error = result.unwrap_err();
        assert!(error.starts_with("could not write the file:"), "{error}");
        let (path, result) = committed.next().unwrap();
        assert_eq!(path, paths[1]);
        assert_eq!(std::fs::read(path).unwrap(), result.unwrap().bytes);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn prepared_textured_meshes_match_the_compensated_output() {
        let doc = textured_box(true);
        let bodies = bodies_to_export(&doc, |_| true, true);
        let path = std::env::temp_dir().join(format!("export-review-{}.stl", uuid::Uuid::new_v4()));
        let prepared = prepare_files(
            &bodies,
            &[],
            vec![(path.clone(), vec![0])],
            &ExportDraft {
                format: ExportFormat::Stl,
                ..Default::default()
            },
            (Some([1.2, 1.0, 1.0]), None),
        )
        .unwrap();
        assert!(!path.exists());
        let file = &prepared[0];
        let mesh = &file.previews[0].mesh;
        let corners: Vec<_> = mesh
            .indices
            .iter()
            .map(|&i| mesh.positions[i as usize])
            .collect();
        let written: Vec<_> = stl_triangles(&file.output.bytes)
            .into_iter()
            .flatten()
            .collect();
        assert!(same_corners(&corners, &written));
        let (_, lo, hi) = stl_bounds(&file.output.bytes);
        assert!((lo[0] + 1.0).abs() < 1e-3 && (hi[0] - 11.0).abs() < 1e-3);
        assert!(hi[2] > 10.3 && hi[2] <= 10.5 + 1e-3, "{hi:?}");
    }

    /// An STL of a textured box carries the texture: many more triangles,
    /// and the top raised by up to the texture's depth.
    #[test]
    fn a_mesh_export_presses_the_texture_in() {
        let top_of = |bytes: &[u8]| stl_bounds(bytes).2[2];
        let plain = export(&textured_box(false), ExportFormat::Stl, None);
        let textured = export(&textured_box(true), ExportFormat::Stl, None);
        assert!(
            textured.triangles > plain.triangles * 20,
            "{} vs {}",
            textured.triangles,
            plain.triangles
        );
        let (plain_top, textured_top) = (top_of(&plain.bytes), top_of(&textured.bytes));
        assert!((plain_top - 10.0).abs() < 1e-3, "{plain_top}");
        assert!(
            textured_top > 10.3 && textured_top <= 10.5 + 1e-3,
            "{textured_top}"
        );
    }

    /// An export of the print layout writes every copy where the layout
    /// puts it: three boxes side by side on the bed, the model untouched.
    #[test]
    fn a_layout_export_writes_each_copy_on_the_bed() {
        use doc_render::print_layout::{LayoutSettings, RestCache, lay_out};
        let mut doc = textured_box(false);
        let body = doc.bodies()[0].id;
        doc.set_body_placement(
            body,
            core_document::BodyPlacement::new(
                glam::Quat::IDENTITY,
                glam::Vec3::new(500.0, 0.0, 40.0),
            ),
        );
        let parts = [core_document::PrintPart {
            name: "Box".into(),
            bodies: vec![body],
            count: 3,
        }];
        let settings = LayoutSettings {
            bed_mm: [100.0, 100.0, 100.0],
            origin_center: false,
            gap_mm: 4.0,
        };
        let layout = lay_out(
            &doc,
            &parts,
            &settings,
            &kernel_ogeom::QUERIES,
            &mut RestCache::default(),
        );
        let exported = export(&doc, ExportFormat::Stl, Some(&layout));
        assert_eq!(exported.written, 3);
        let (_, lo, hi) = stl_bounds(&exported.bytes);
        // Three 10 mm boxes 4 mm apart, 2 mm in from the bed's corner.
        assert!(
            (lo[0] - 2.0).abs() < 1e-3 && (hi[0] - 40.0).abs() < 1e-3,
            "{lo:?} {hi:?}"
        );
        assert!(lo[2].abs() < 1e-3 && (hi[2] - 10.0).abs() < 1e-3);
        assert!(
            doc.body_placement(body).offset().x > 499.0,
            "the body stays put"
        );
    }

    /// A binary STL's triangles, each its three corners.
    fn stl_triangles(bytes: &[u8]) -> Vec<[[f32; 3]; 3]> {
        let count = u32::from_le_bytes(bytes[80..84].try_into().unwrap()) as usize;
        let float = |at: usize| f32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
        (0..count)
            .map(|t| {
                let at = 84 + t * 50 + 12;
                std::array::from_fn(|v| std::array::from_fn(|k| float(at + v * 12 + k * 4)))
            })
            .collect()
    }

    /// The corners of the triangles of `bytes` whose first corner's x
    /// lies in `range`, each moved by `map`.
    fn corners_in(
        bytes: &[u8],
        range: std::ops::Range<f32>,
        map: impl Fn([f32; 3]) -> [f32; 3],
    ) -> Vec<[f32; 3]> {
        stl_triangles(bytes)
            .into_iter()
            .filter(|t| range.contains(&t[0][0]))
            .flatten()
            .map(map)
            .collect()
    }

    /// Whether two lists of corners are the same mesh, whatever the
    /// triangles' order and winding: as many corners, each of `a` within a
    /// micrometre of one of `b`.
    fn same_corners(a: &[[f32; 3]], b: &[[f32; 3]]) -> bool {
        let cell = |p: [f32; 3]| p.map(|c| (c * 1000.0).round() as i64);
        let cells: std::collections::HashSet<[i64; 3]> = b.iter().map(|p| cell(*p)).collect();
        a.len() == b.len()
            && a.iter().all(|p| {
                let [x, y, z] = cell(*p);
                (-1..=1).any(|dx| {
                    (-1..=1).any(|dy| (-1..=1).any(|dz| cells.contains(&[x + dx, y + dy, z + dz])))
                })
            })
    }

    /// A textured box's array of copies exports textured: every copy as
    /// the box itself, through a plain export and the print layout alike,
    /// whichever of the part's bodies the layout prints.
    #[test]
    fn an_array_of_a_textured_body_exports_every_copy_textured() {
        use doc_render::print_layout::{LayoutSettings, RestCache, lay_out};
        let single = export(&textured_box(true), ExportFormat::Stl, None);
        let mut doc = textured_box(true);
        let body = doc.bodies()[0].id;
        doc.create_copy_array(
            body,
            core_document::ArrayPattern::Linear {
                direction: [1.0, 0.0, 0.0],
                spacing: 20.0,
            },
            3,
        )
        .unwrap();
        let copies = doc.copies_of(body);
        assert_eq!(copies.len(), 2);

        let plain = export(&doc, ExportFormat::Stl, None);
        assert_eq!(plain.written, 3);
        assert_eq!(
            plain.triangles,
            single.triangles * 3,
            "each copy is textured"
        );
        let source = corners_in(&single.bytes, -1.0..11.0, |p| p);
        for n in 1..=2 {
            let x = 20.0 * n as f32;
            let copy = corners_in(&plain.bytes, x - 1.0..x + 11.0, |p| [p[0] - x, p[1], p[2]]);
            assert!(
                same_corners(&copy, &source),
                "copy {n} is the box, texture and all"
            );
        }

        // The layout's part lists a copy first: it prints that body's shape.
        let parts = [core_document::PrintPart {
            name: "Box".into(),
            bodies: vec![copies[0], body, copies[1]],
            count: 3,
        }];
        let settings = LayoutSettings {
            bed_mm: [100.0, 100.0, 100.0],
            origin_center: false,
            gap_mm: 4.0,
        };
        let layout = lay_out(
            &doc,
            &parts,
            &settings,
            &kernel_ogeom::QUERIES,
            &mut RestCache::default(),
        );
        assert_eq!(layout.pieces[0].body, copies[0]);
        let laid = export(&doc, ExportFormat::Stl, Some(&layout));
        assert_eq!(laid.written, 3);
        assert_eq!(laid.triangles, plain.triangles, "the layout agrees");
    }

    /// A mirrored copy of a textured box exports the mirror image of the
    /// box's texture, not the pattern pressed afresh where the copy lies.
    #[test]
    fn a_mirrored_copy_exports_its_source_texture_mirrored() {
        use kernel_api::KernelQueries;
        let mut doc = textured_box(true);
        let body = doc.bodies()[0].id;
        // A texture whose pattern is not symmetric about the plane: a turn
        // of 30° on the knurl.
        let mut textures = doc.bodies()[0].textures.clone();
        textures[0].texture.rotation_deg = 30.0;
        doc.set_body_textures(body, textures);
        let plane = core_document::MirrorPlane {
            point: [17.0, 0.0, 0.0],
            normal: [1.0, 0.0, 0.0],
        };
        let copy = doc.create_mirrored_copy(body, plane, None).unwrap();
        for (id, from, local) in doc.copies_awaiting_shape() {
            let blob = kernel_ogeom::QUERIES
                .mirror(
                    &from,
                    local.point.map(f64::from),
                    local.normal.map(f64::from),
                )
                .unwrap();
            assert!(doc.derived_mut().set_mirrored_shape(id, &from, blob));
        }
        assert!(doc.derived().imported_brep_blob_arc(copy).is_some());

        let exported = export(&doc, ExportFormat::Stl, None);
        assert_eq!(exported.written, 2);
        let source = corners_in(&exported.bytes, -1.0..11.0, |p| p);
        let mirrored = corners_in(&exported.bytes, 23.0..35.0, |p| [34.0 - p[0], p[1], p[2]]);
        assert!(source.len() > 1000, "the box is textured");
        assert!(
            same_corners(&mirrored, &source),
            "the copy is the box mirrored, texture and all"
        );
    }

    /// STEP carries drawn thread callouts and the benches' semantic PMI;
    /// both refer to the placed body's faces.
    #[test]
    fn a_step_export_writes_thread_callouts_and_semantic_pmi() {
        let mut doc = textured_box(false);
        let body = doc.bodies()[0].id;
        doc.set_body_placement(
            body,
            core_document::BodyPlacement::new(
                glam::Quat::IDENTITY,
                glam::Vec3::new(100.0, 0.0, 0.0),
            ),
        );
        doc.derived_mut()
            .set_cosmetic_threads(vec![core_document::ThreadCallout {
                feature: core_document::FeatureId::new(),
                body,
                designation: "M6".into(),
                mouth: [5.0, 5.0, 10.0],
                axis: [0.0, 0.0, -1.0],
                radius: 2.5,
            }]);
        struct Bench;
        impl core_document::Workbench for Bench {
            fn descriptor(&self) -> core_document::WorkbenchDescriptor {
                core_document::WorkbenchDescriptor::new("test.pmi", "PMI", "")
            }
            fn configure(&self, _: &mut core_document::WorkbenchContext) {}
        }

        impl core_document::BenchFeatures for Bench {}

        impl core_document::BenchTools for Bench {}

        impl core_document::BenchPanels for Bench {}

        impl core_document::BenchBuild for Bench {}

        impl core_document::BenchParameters for Bench {}

        impl core_document::BenchOutput for Bench {
            fn semantic_pmi(
                &self,
                _: &core_document::Document,
                _: core_document::BodyId,
            ) -> core_document::SemanticPmi {
                core_document::SemanticPmi {
                    tolerances: vec![core_document::PmiTolerance {
                        kind: "flatness".into(),
                        magnitude: 0.05,
                        at: vec![[105.0, 5.0, 10.0]],
                        ..Default::default()
                    }],
                    ..Default::default()
                }
            }
        }

        impl core_document::BenchCommands for Bench {}
        let mut registry = core_document::DocumentService::default();
        registry.register_workbench(Box::new(Bench)).unwrap();
        let path = std::env::temp_dir().join(format!("export-pmi-{}.step", uuid::Uuid::new_v4()));
        let (_, exported) = export_document(
            (&doc, &registry),
            path.clone(),
            &ExportDraft {
                format: ExportFormat::Step,
                ..Default::default()
            },
            None,
            None,
            None,
        )
        .unwrap()
        .remove(0);
        std::fs::remove_file(path).unwrap();
        let text = String::from_utf8(exported.bytes).unwrap();
        assert!(text.contains("FLATNESS_TOLERANCE("));
        assert!(text.contains("DRAUGHTING_CALLOUT('M6 thread'"), "{text}");
        let (at, _) = doc.derived().cosmetic_threads()[0].leader();
        let rim = format!("({:?},", f64::from(at[0]) + 100.0);
        let list = text
            .lines()
            .find(|l| l.contains("COORDINATES_LIST('M6 thread'"))
            .expect("the leader is written");
        assert!(list.contains(&rim), "{list} starts at {rim}");

        let mesh_body = doc.create_body(Some("Mesh only".into()));
        doc.derived_mut()
            .set_imported_geometry(mesh_body, crate::test_support::geometry(tetra(200.0)));
        let bodies = bodies_to_export(&doc, |_| true, false);
        let semantic = export_pmi(&doc, &registry, &bodies, ExportFormat::Step);
        let path =
            std::env::temp_dir().join(format!("export-review-{}.step", uuid::Uuid::new_v4()));
        let file = prepare_files(
            &bodies,
            &semantic,
            vec![(path.clone(), vec![1, 0])],
            &ExportDraft {
                format: ExportFormat::Step,
                ..Default::default()
            },
            (None, None),
        )
        .unwrap()
        .remove(0);
        assert!(!path.exists());
        assert!(
            file.previews.is_empty(),
            "exact formats have no mesh review"
        );
        assert_eq!(file.output.written, 1);
        assert_eq!(file.output.skipped, ["Mesh only"]);
        let text = String::from_utf8(file.output.bytes).unwrap();
        assert!(text.contains("FLATNESS_TOLERANCE("));
        assert!(text.contains("DRAUGHTING_CALLOUT('M6 thread'"), "{text}");
        let list = text
            .lines()
            .find(|line| line.contains("COORDINATES_LIST('M6 thread'"))
            .expect("the prepared leader is written");
        assert!(list.contains(&rim), "{list} starts at {rim}");
    }

    /// A script's export of everything takes the bodies the dialog's does,
    /// leaving out what a bench says is bought, and presses textures in
    /// only when asked to.
    #[test]
    fn a_script_export_leaves_out_bought_bodies_and_unticked_textures() {
        struct Bought;
        impl core_document::Workbench for Bought {
            fn descriptor(&self) -> core_document::WorkbenchDescriptor {
                core_document::WorkbenchDescriptor::new("test.bought", "Bought", "")
            }
            fn configure(&self, _: &mut core_document::WorkbenchContext) {}
        }

        impl core_document::BenchFeatures for Bought {}

        impl core_document::BenchTools for Bought {}

        impl core_document::BenchPanels for Bought {}

        impl core_document::BenchBuild for Bought {}

        impl core_document::BenchParameters for Bought {}

        impl core_document::BenchOutput for Bought {
            fn not_printed(
                &self,
                document: &core_document::Document,
                _: &[core_document::WorkbenchId],
            ) -> Vec<core_document::BodyId> {
                document.bodies().iter().map(|b| b.id).collect()
            }
        }

        impl core_document::BenchCommands for Bought {}
        let doc = textured_box(true);
        let body = doc.bodies()[0].id;
        let mut registry = core_document::DocumentService::default();
        registry.register_workbench(Box::new(Bought)).unwrap();
        let stl = |textures: bool| ExportDraft {
            format: ExportFormat::Stl,
            textures,
            ..Default::default()
        };
        let path = std::env::temp_dir().join(format!("export-{}.stl", uuid::Uuid::new_v4()));
        let everything = export_document(
            (&doc, &registry),
            path.clone(),
            &stl(true),
            None,
            None,
            None,
        );
        assert_eq!(
            everything.err().as_deref(),
            Some("there is nothing to export")
        );

        let untextured = export_document(
            (&doc, &registry),
            path.clone(),
            &stl(false),
            Some(vec![body]),
            None,
            None,
        )
        .unwrap()
        .remove(0)
        .1;
        let plain = export(&textured_box(false), ExportFormat::Stl, None);
        let _ = std::fs::remove_file(&path);
        assert_eq!(untextured.triangles, plain.triangles);
    }

    #[test]
    fn the_slicer_command_takes_the_file_where_it_says_or_last() {
        let file = Path::new("/tmp/printcad/slicer/part.3mf");
        let (program, args) = slicer_invocation("", file);
        assert_eq!(program, local_ipc::SYSTEM_OPENER);
        assert_eq!(args, ["/tmp/printcad/slicer/part.3mf"]);
        let (program, args) = slicer_invocation("\"/opt/My Slicer/run\" --single", file);
        assert_eq!(program, "/opt/My Slicer/run");
        assert_eq!(args, ["--single", "/tmp/printcad/slicer/part.3mf"]);
        let (_, args) = slicer_invocation("slice --load={file} --go", file);
        assert_eq!(args, ["--load=/tmp/printcad/slicer/part.3mf", "--go"]);

        // Its files go at exit only once no slicer may still be reading one.
        let now = std::time::Instant::now();
        let long_ago = now.checked_sub(SLICER_READS_WITHIN * 2);
        assert!(slicer_files_may_go(0, None, now));
        assert!(slicer_files_may_go(0, long_ago, now));
        assert!(!slicer_files_may_go(0, Some(now), now), "just handed over");
        assert!(!slicer_files_may_go(1, long_ago, now), "still running");
    }

    /// A file per body is named after its body as a file name may be, a
    /// number added to a name taken already, whatever its case.
    #[test]
    fn a_file_per_body_is_named_after_its_body() {
        let folder = Path::new("/t/out");
        let names = ["Bracket", "bracket", "Lid/2", "Lid 2", "  "];
        let paths = per_body_paths(folder, &names, ExportFormat::ThreeMf);
        let files: Vec<_> = paths
            .iter()
            .map(|p| p.strip_prefix(folder).unwrap().to_str().unwrap())
            .collect();
        assert_eq!(
            files,
            [
                "Bracket.3mf",
                "bracket-2.3mf",
                "Lid-2.3mf",
                "Lid-2-2.3mf",
                "model.3mf"
            ]
        );
    }

    /// A file per body writes each body alone into the folder, every one
    /// whole, and the answer names each file.
    #[test]
    fn an_export_of_a_file_per_body_writes_each_alone() {
        let mut doc = core_document::Document::new("t");
        for (name, x) in [("Left", 0.0), ("Right", 50.0)] {
            let body = doc.create_body(Some(name.into()));
            doc.derived_mut()
                .set_imported_geometry(body, crate::test_support::geometry(tetra(x)));
        }
        let folder = std::env::temp_dir().join(format!("export-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&folder).unwrap();
        let draft = ExportDraft {
            format: ExportFormat::Stl,
            per_body: true,
            ..Default::default()
        };
        let files = export_document(
            (&doc, &core_document::DocumentService::default()),
            folder.clone(),
            &draft,
            None,
            None,
            None,
        )
        .unwrap();
        let answer = export_answer(Some(&folder), &files);
        let written: Vec<(String, usize, f32)> = files
            .iter()
            .map(|(path, exported)| {
                let bytes = std::fs::read(path).unwrap();
                let (count, lo, _) = stl_bounds(&bytes);
                assert_eq!(count, exported.triangles);
                let name = path.file_name().unwrap().to_string_lossy().into_owned();
                (name, exported.written, lo[0])
            })
            .collect();
        let _ = std::fs::remove_dir_all(&folder);
        assert_eq!(
            written,
            [("Left.stl".into(), 1, 0.0), ("Right.stl".into(), 1, 50.0)]
        );
        assert_eq!(answer["written"], 2);
        assert_eq!(answer["files"].as_array().map(Vec::len), Some(2));
        assert_eq!(answer["path"], folder.display().to_string());
    }

    /// The selection's parts are those with a selected body among theirs,
    /// a copy's selection taking its source's part.
    #[test]
    fn the_selection_keeps_the_parts_it_touches() {
        let id = || core_document::BodyId(uuid::Uuid::new_v4());
        let (bracket, copy, lid) = (id(), id(), id());
        let part = |name: &str, bodies: Vec<core_document::BodyId>| core_document::PrintPart {
            name: name.into(),
            bodies,
            count: 1,
        };
        let parts = vec![part("Bracket", vec![bracket, copy]), part("Lid", vec![lid])];
        let kept = parts_of(parts, &[copy]);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].name, "Bracket");
    }

    #[test]
    fn a_document_name_becomes_a_safe_file_name() {
        assert_eq!(file_stem_of("Bracket v2"), "Bracket-v2");
        assert_eq!(file_stem_of("a/b"), "a-b");
        assert_eq!(file_stem_of("   "), "model");
    }

    #[test]
    fn a_file_name_takes_the_format_s_extension_unless_it_has_it() {
        let p = |s: &str| PathBuf::from(s);
        assert_eq!(
            with_extension(&p("/t/a.3mf"), ExportFormat::ThreeMf),
            p("/t/a.3mf")
        );
        assert_eq!(
            with_extension(&p("/t/a.STP"), ExportFormat::Step),
            p("/t/a.STP")
        );
        assert_eq!(with_extension(&p("/t/a"), ExportFormat::Stl), p("/t/a.stl"));
        assert_eq!(
            with_extension(&p("/t/a.stl"), ExportFormat::ThreeMf),
            p("/t/a.stl.3mf")
        );
    }
}
