//! The visible, as-modelled bodies are checked on a worker. Neither unfinished
//! builds nor a report for another profile can supply a passing result.
mod process;
mod topology;

use super::{measure::inspection::Target, session::DocumentSession};
use crate::{
    PrintCadApp,
    contract::{PrintAction, PrintCheck, PrintFinding, PrintReport},
};
use core_document::{BodyPlacement, Document, jobs::Job};
use kernel_api::TriMesh;
use settings::PrintProfile;
use std::{
    hash::{Hash, Hasher},
    sync::Arc,
};

struct Part {
    name: String,
    mesh: Arc<TriMesh>,
    target: Option<Target>,
    blob: Option<Arc<Vec<u8>>>,
    placement: BodyPlacement,
}

struct Check(PrintCheck);
impl Check {
    fn new(label: &str, threshold: String) -> Self {
        Self(PrintCheck {
            label: label.into(),
            threshold,
            measured: 0,
            sampled: false,
            missing: Vec::new(),
            findings: Vec::new(),
        })
    }
    fn measured(&mut self, count: usize) {
        self.0.measured += count;
    }
    fn sampled(&mut self) {
        self.0.sampled = true;
    }
    fn skip(&mut self, reason: String) {
        self.0.missing.push(reason);
    }
    fn fail(&mut self, description: String, bounds: [[f32; 3]; 2]) {
        self.0.findings.push(PrintFinding {
            description,
            bounds,
        });
    }
}

fn bounds(points: impl IntoIterator<Item = [f32; 3]>) -> Option<[[f32; 3]; 2]> {
    let mut points = points.into_iter();
    let first = points.next()?;
    let mut lo = first;
    let mut hi = first;
    for p in points {
        for i in 0..3 {
            lo[i] = lo[i].min(p[i]);
            hi[i] = hi[i].max(p[i]);
        }
    }
    Some([lo, hi])
}
fn around(point: [f32; 3], radius: f32) -> [[f32; 3]; 2] {
    [point.map(|v| v - radius), point.map(|v| v + radius)]
}

fn volume(parts: &[Part], profile: &PrintProfile) -> Check {
    let [x, y, z] = profile.bed_mm;
    let mut check = Check::new(
        "Build volume",
        format!("{x} × {y} × {z} mm · as oriented, one part at a time"),
    );
    for p in parts {
        let Some(region @ [lo, hi]) = bounds(p.mesh.positions.iter().copied()) else {
            check.skip(format!("{}: no vertices", p.name));
            continue;
        };
        let [w, d, h] = std::array::from_fn(|i| hi[i] - lo[i]);
        check.measured(1);
        if w > x || d > y || h > z {
            check.fail(
                format!("{}: {w:.2} × {d:.2} × {h:.2} mm exceeds the bed", p.name),
                region,
            );
        }
    }
    check
}

fn stamp(doc: &Document) -> u64 {
    let mut key = std::collections::hash_map::DefaultHasher::new();
    doc.id().hash(&mut key);
    doc.mutation_seq().hash(&mut key);
    for body in doc
        .bodies()
        .iter()
        .filter(|b| doc.imported_body_effective_visible(b.id))
    {
        body.id.hash(&mut key);
        if let Some(g) = doc.derived().imported_geometry(body.id) {
            (g.revision, Arc::as_ptr(&g.mesh)).hash(&mut key);
        }
    }
    key.finish()
}

fn ready(tab: &DocumentSession) -> bool {
    tab.builds.quiet()
        && tab.builds.previews.is_empty()
        && !tab.jobs.mesh_histories.pending()
        && tab.jobs.shapes.is_empty()
        && tab.jobs.repairs.is_empty()
        && tab.jobs.refines.is_empty()
        && tab.jobs.solids.is_empty()
        && !tab.tools.print_layout_shown
}

fn run(doc: &Document, profile: PrintProfile) -> Result<Job<Vec<PrintCheck>>, String> {
    let mut parts = Vec::new();
    let mut missing = Vec::new();
    for (_, node) in doc.feature_tree().all_nodes() {
        if !node.suppressed
            && node
                .body
                .is_none_or(|b| doc.imported_body_effective_visible(b))
            && let Some(reason) = doc.derived().error(node.id)
        {
            missing.push(format!("{}: {reason}", node.name));
        }
    }
    for body in doc
        .bodies()
        .iter()
        .filter(|b| doc.imported_body_effective_visible(b.id))
    {
        let Some(g) = doc.derived().imported_geometry(body.id) else {
            missing.push(format!("{}: no built shape", body.name));
            continue;
        };
        if g.health.as_ref().is_some_and(|h| h.is_broken()) {
            missing.push(format!("{}: broken shape", body.name));
            continue;
        }
        parts.push(Part {
            name: body.name.clone(),
            mesh: g.mesh.clone(),
            target: Target::new(doc, body.id),
            blob: doc.derived().imported_brep_blob_arc(body.id),
            placement: doc.body_placement(body.id),
        });
    }
    if parts.is_empty() {
        return Err(if missing.is_empty() {
            "No visible bodies to check".into()
        } else {
            missing.join("; ")
        });
    }
    Job::spawn("print check", 1, move |_, stop| {
        parts.retain(|p| {
            let mesh = &p.mesh;
            let valid = !mesh.indices.is_empty()
                && mesh.indices.len().is_multiple_of(3)
                && mesh
                    .indices
                    .iter()
                    .all(|&i| (i as usize) < mesh.positions.len())
                && mesh.positions.iter().flatten().all(|v| v.is_finite());
            if !valid {
                missing.push(format!("{}: incomplete mesh", p.name));
            }
            valid
        });
        if parts.is_empty() {
            return Err(missing.join("; "));
        }
        let mut checks = vec![volume(&parts, &profile)];
        checks.extend(topology::checks(&parts, &profile, stop));
        checks.extend(process::checks(&parts, &profile, stop));
        Ok(checks
            .into_iter()
            .map(|mut check| {
                check.0.missing.extend(missing.iter().cloned());
                check.0
            })
            .collect())
    })
    .map_err(|e| e.to_string())
}

pub(super) struct Report {
    key: u64,
    profile: PrintProfile,
    job: Option<Job<Vec<PrintCheck>>>,
    pub(super) view: PrintReport,
}
impl Report {
    pub(super) fn busy(&self) -> bool {
        self.job.is_some()
    }
    fn current(&self, tab: &DocumentSession, profile: &PrintProfile) -> bool {
        &self.profile == profile && ready(tab) && self.key == stamp(&tab.document)
    }
}

impl PrintCadApp {
    pub(super) fn print_action(&mut self, action: PrintAction) {
        let tab = &mut self.session;
        let profile = &self.user_settings.printing.active;
        match action {
            PrintAction::Close => tab.tools.print_report = None,
            PrintAction::Run => {
                let result = if ready(tab) {
                    run(&tab.document, profile.clone())
                } else {
                    Err(
                        "Finish editing or laying out parts and wait for builds before checking."
                            .into(),
                    )
                };
                let (view, job) = match result {
                    Ok(job) => (PrintReport::Pending, Some(job)),
                    Err(why) => (PrintReport::Unavailable(why), None),
                };
                tab.tools.print_report = Some(Box::new(Report {
                    view,
                    job,
                    profile: profile.clone(),
                    key: stamp(&tab.document),
                }));
            }
            PrintAction::Zoom(i, j) => {
                let Some(report) = &tab.tools.print_report else {
                    return;
                };
                let PrintReport::Ready(checks) = &report.view else {
                    return;
                };
                if !report.current(tab, profile) {
                    return;
                }
                let Some(finding) = checks.get(i).and_then(|c| c.findings.get(j)) else {
                    return;
                };
                let [lo, hi] = finding.bounds;
                let (center, radius) =
                    super::view_fit::aabb_fit_center_radius(lo.into(), hi.into());
                tab.view
                    .camera
                    .reset_to_fit(center, radius, &self.user_settings.camera);
            }
        }
        self.redraw_needed = true;
    }
    pub(super) fn drive_print_check(&mut self) {
        let tab = &mut self.session;
        let Some(report) = tab.tools.print_report.as_ref() else {
            return;
        };
        if matches!(
            report.view,
            PrintReport::Unavailable(_) | PrintReport::Stale
        ) {
            return;
        }
        let current = report.current(tab, &self.user_settings.printing.active);
        let report = tab.tools.print_report.as_mut().unwrap();
        if !current {
            report.job = None;
            report.view = PrintReport::Stale;
        } else if let Some(answer) = report
            .job
            .as_ref()
            .and_then(|j| j.answer("Print check stopped"))
        {
            report.job = None;
            report.view = match answer {
                Ok(rows) => PrintReport::Ready(rows),
                Err(reason) => PrintReport::Unavailable(reason),
            };
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn size_check_uses_all_three_world_spans_without_assuming_the_bed_origin() {
        let mut plate = Part {
            name: "Plate".into(),
            mesh: Arc::new(TriMesh {
                positions: vec![[-120., -20., 1.], [100., 1., 1.], [0., 200., 251.]],
                indices: vec![0, 1, 2],
                ..Default::default()
            }),
            target: None,
            blob: None,
            placement: Default::default(),
        };
        let profile = PrintProfile::default();
        let fit = volume(std::slice::from_ref(&plate), &profile).0;
        assert_eq!(fit.measured, 1);
        assert!(fit.findings.is_empty());
        Arc::make_mut(&mut plate.mesh).positions[2][2] += 1.;
        let too_tall = volume(&[plate], &profile).0;
        assert_eq!(
            too_tall.findings[0].bounds,
            [[-120., -20., 1.], [100., 200., 252.]]
        );
    }

    #[test]
    fn empty_and_unbuilt_bodies_cannot_produce_a_green_report() {
        let mut doc = Document::new("Check");
        assert!(run(&doc, PrintProfile::default()).is_err());
        let key = stamp(&doc);
        doc.create_body(Some("Waiting".into()));
        assert_ne!(stamp(&doc), key);
        assert!(run(&doc, PrintProfile::default()).is_err());
    }
}
