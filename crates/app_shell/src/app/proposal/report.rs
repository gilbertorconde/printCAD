//! Window-free findings from the built documents used to review a proposal.

use std::collections::{BTreeMap, BTreeSet};

use core_document::{BodyId, Document, DocumentService, FeatureNode};
use kernel_api::{KernelQueries, PhysicalProperties, TriMesh};
use settings::PrintingSettings;

type Bounds = ([f64; 3], [f64; 3]);

pub(super) fn report(
    before: &Document,
    after: &Document,
    registry: &DocumentService,
    printing: &PrintingSettings,
) -> Vec<String> {
    let mut lines = Vec::new();
    feature_changes(before, after, registry, &mut lines);
    build_findings(before, after, registry, &mut lines);
    geometry_changes(before, after, &mut lines);
    print_findings(after, registry, printing, &mut lines);
    lines.push(
        "Uncertainty: mesh bounds and closure describe the built review copy, not a sliced print. \
         Self-intersections, body collisions, minimum wall thickness, supports, adhesion and \
         material/nozzle limits are not verified; closure alone does not prove printability."
            .into(),
    );
    lines.sort();
    lines
}

fn feature_label(node: &FeatureNode, registry: &DocumentService) -> String {
    let kind = registry
        .feature_info(node)
        .map(|info| info.kind_label)
        .unwrap_or_else(|| node.workbench_id.as_str().to_owned());
    format!("{:?} ({kind}, {})", node.name, node.id.0)
}

fn feature_changes(
    before: &Document,
    after: &Document,
    registry: &DocumentService,
    lines: &mut Vec<String>,
) {
    for (id, node) in before.feature_tree().all_nodes() {
        if after.get_feature_meta(*id).is_none() {
            lines.push(format!(
                "Feature removed: {}",
                feature_label(node, registry)
            ));
            parameter_changes(Some((before, node)), None, registry, lines);
        }
    }
    for (id, node) in after.feature_tree().all_nodes() {
        let label = feature_label(node, registry);
        let Some(old) = before.get_feature_meta(*id) else {
            lines.push(format!("Feature added: {label}"));
            parameter_changes(None, Some((after, node)), registry, lines);
            continue;
        };
        let mut changes = Vec::new();
        if old.name != node.name {
            changes.push(format!("name {:?} → {:?}", old.name, node.name));
        }
        if old.workbench_id != node.workbench_id {
            changes.push(format!(
                "kind {} → {}",
                old.workbench_id.as_str(),
                node.workbench_id.as_str()
            ));
        }
        if old.data != node.data {
            changes.push("feature data changed".into());
        }
        if before.feature_values(*id) != after.feature_values(*id) {
            changes.push("evaluated values changed".into());
        }
        if old.formulas != node.formulas {
            changes.push("formulas changed".into());
        }
        if old.suppressed != node.suppressed {
            changes.push(format!(
                "suppressed {} → {}",
                old.suppressed, node.suppressed
            ));
        }
        if old.visible != node.visible {
            changes.push(format!("visible {} → {}", old.visible, node.visible));
        }
        if old.body != node.body {
            changes.push("owning body changed".into());
        }
        if old.seq != node.seq {
            changes.push(format!("history order {} → {}", old.seq, node.seq));
        }
        if old.marks != node.marks {
            changes.push("tree organisation changed".into());
        }
        if before.feature_tree().dependencies(*id) != after.feature_tree().dependencies(*id) {
            changes.push("dependencies changed".into());
        }
        if !changes.is_empty() {
            lines.push(format!("Feature edited: {label}: {}", changes.join("; ")));
        }
        parameter_changes(Some((before, old)), Some((after, node)), registry, lines);
    }
}

fn parameters(
    source: Option<(&Document, &FeatureNode)>,
    registry: &DocumentService,
) -> BTreeMap<String, (String, String)> {
    let mut values = BTreeMap::new();
    let Some((doc, node)) = source else {
        return values;
    };
    for parameter in registry.parameters(node) {
        let unit = parameter.dim.unit_text("mm");
        let value = doc
            .feature_values(node.id)
            .and_then(|data| data.pointer(&parameter.pointer))
            .and_then(serde_json::Value::as_f64)
            .map(|v| v / parameter.scale)
            .filter(|v| v.is_finite());
        let mut text = value.map_or_else(
            || "unavailable".into(),
            |v| {
                if unit.is_empty() {
                    v.to_string()
                } else {
                    format!("{v} {unit}")
                }
            },
        );
        if let Some(formula) = node.formulas.get(&parameter.key) {
            text.push_str(&format!(" (formula {formula:?})"));
        }
        values.insert(parameter.key, (parameter.label, text));
    }
    values
}

fn parameter_changes(
    before: Option<(&Document, &FeatureNode)>,
    after: Option<(&Document, &FeatureNode)>,
    registry: &DocumentService,
    lines: &mut Vec<String>,
) {
    let old = parameters(before, registry);
    let new = parameters(after, registry);
    let keys: BTreeSet<_> = old.keys().chain(new.keys()).collect();
    let Some((_, node)) = after.or(before) else {
        return;
    };
    let label = feature_label(node, registry);
    for key in keys {
        let a = old.get(key);
        let b = new.get(key);
        if a == b {
            continue;
        }
        let name = b.or(a).map(|(name, _)| name.as_str()).unwrap_or(key);
        let a = a.map_or("absent", |(_, text)| text.as_str());
        let b = b.map_or("absent", |(_, text)| text.as_str());
        lines.push(format!("Parameter: {label}: {name}: {a} → {b}"));
    }
}

fn build_findings(
    before: &Document,
    after: &Document,
    registry: &DocumentService,
    lines: &mut Vec<String>,
) {
    let mut failed = false;
    for (id, node) in after.feature_tree().all_nodes() {
        let label = feature_label(node, registry);
        let old_error = before
            .derived()
            .error(*id)
            .map(str::to_owned)
            .or_else(|| before.build_formula_error(*id));
        let error = after
            .derived()
            .error(*id)
            .map(str::to_owned)
            .or_else(|| after.build_formula_error(*id));
        if let Some(error) = &error {
            failed = true;
            let state = if old_error.as_ref() == Some(error) {
                "already present"
            } else {
                "new or changed"
            };
            lines.push(format!("Rebuild error ({state}): {label}: {error}"));
        } else if let Some(old_error) = old_error {
            lines.push(format!("Rebuild error resolved: {label}: {old_error}"));
        }
        if let Some(warning) =
            registry.feature_warning(after, Some(&kernel_ogeom::QUERIES), *id, node)
        {
            lines.push(format!("Rebuild warning: {label}: {warning}"));
        }
        if node.dirty && !node.suppressed {
            failed = true;
            lines.push(format!(
                "Rebuild incomplete: {label} is still dirty; measurements may be stale."
            ));
        }
    }
    if failed {
        lines.push("Uncertainty: rebuild errors or pending features mean geometry can be a retained earlier shape or a partial build; geometric and print findings do not validate the requested final shape.".into());
    }
}

fn bounds_text((low, high): Bounds) -> String {
    let size: [f64; 3] = std::array::from_fn(|i| high[i] - low[i]);
    format!(
        "{:.3} × {:.3} × {:.3} mm; min [{:.3}, {:.3}, {:.3}] mm, max [{:.3}, {:.3}, {:.3}] mm",
        size[0], size[1], size[2], low[0], low[1], low[2], high[0], high[1], high[2],
    )
}

fn body_bounds(doc: &Document, body: BodyId) -> Option<Bounds> {
    let (low, high) = doc.derived().imported_geometry(body)?.bounds()?;
    let bounds = (low.map(f64::from), high.map(f64::from));
    valid_bounds(bounds).then_some(bounds)
}

fn valid_bounds((low, high): Bounds) -> bool {
    (0..3).all(|i| low[i].is_finite() && high[i].is_finite() && low[i] <= high[i])
}

fn measured(doc: &Document, body: BodyId) -> Result<PhysicalProperties, String> {
    let blob = doc
        .derived()
        .imported_brep_blob(body)
        .ok_or("no built solid snapshot")?;
    let properties = kernel_ogeom::QUERIES
        .measure(blob)
        .map_err(|e| e.to_string())?;
    if !properties.area_mm2.is_finite()
        || properties.area_mm2 < 0.0
        || properties
            .volume_mm3
            .is_some_and(|v| !v.is_finite() || v < 0.0)
    {
        return Err("kernel returned invalid physical measurements".into());
    }
    Ok(properties)
}

fn geometry_changes(before: &Document, after: &Document, lines: &mut Vec<String>) {
    let bodies: BTreeSet<_> = before
        .bodies()
        .iter()
        .chain(after.bodies())
        .map(|b| b.id)
        .collect();
    for id in bodies {
        let body = after
            .body(id)
            .or_else(|| before.body(id))
            .expect("listed body");
        let label = format!("{:?} ({})", body.name, id.0);
        let a = body_bounds(before, id);
        let b = body_bounds(after, id);
        lines.push(format!(
            "Geometry bounds: {label}: {} → {} (document axes; retained bounds or mesh estimate)",
            a.map_or_else(|| "unavailable".into(), bounds_text),
            b.map_or_else(|| "unavailable".into(), bounds_text),
        ));
        let old = measured(before, id);
        let new = measured(after, id);
        let property_text = |result: &Result<PhysicalProperties, String>| match result {
            Ok(p) => format!(
                "volume {}; area {:.6} mm² ({})",
                p.volume_mm3.filter(|v| v.is_finite()).map_or_else(
                    || "unavailable (no positive enclosed volume)".into(),
                    |v| format!("{v:.6} mm³"),
                ),
                p.area_mm2,
                if p.approximate {
                    "kernel tessellation estimate"
                } else {
                    "kernel analytic measure"
                },
            ),
            Err(error) => format!("unavailable ({error})"),
        };
        let mut line = format!(
            "Geometry measure: {label}: {} → {}",
            property_text(&old),
            property_text(&new)
        );
        if let (Ok(a), Ok(b)) = (old, new) {
            if let (Some(a), Some(b)) = (a.volume_mm3, b.volume_mm3)
                && a.is_finite()
                && b.is_finite()
            {
                line.push_str(&format!("; volume Δ {:+.6} mm³", b - a));
            }
            if a.area_mm2.is_finite() && b.area_mm2.is_finite() {
                line.push_str(&format!("; area Δ {:+.6} mm²", b.area_mm2 - a.area_mm2));
            }
        }
        lines.push(line);
    }
}

fn mesh_bounds(mesh: &TriMesh, placement: core_document::BodyPlacement) -> Option<Bounds> {
    if mesh.positions.is_empty() || mesh.indices.is_empty() {
        return None;
    }
    let turn = placement.quat();
    let offset = placement.offset();
    let mut low = [f64::INFINITY; 3];
    let mut high = [f64::NEG_INFINITY; 3];
    for point in &mesh.positions {
        let p = (turn * glam::Vec3::from_array(*point) + offset).to_array();
        for i in 0..3 {
            if !p[i].is_finite() {
                return None;
            }
            low[i] = low[i].min(f64::from(p[i]));
            high[i] = high[i].max(f64::from(p[i]));
        }
    }
    Some((low, high))
}

fn bed_finding(
    name: &str,
    bounds: Option<Bounds>,
    printing: &settings::PrintProfile,
    scale: [f64; 3],
    lines: &mut Vec<String>,
) {
    let Some((mut low, mut high)) = bounds else {
        lines.push(format!(
            "Print bed fit: {name}: unavailable (no finite built mesh bounds)."
        ));
        return;
    };
    for i in 0..3 {
        let mid = (low[i] + high[i]) / 2.0;
        let half = (high[i] - low[i]) * scale[i] / 2.0;
        low[i] = mid - half;
        high[i] = mid + half;
    }
    let bed_low = if printing.origin_center {
        [
            -f64::from(printing.bed_mm[0]) / 2.0,
            -f64::from(printing.bed_mm[1]) / 2.0,
            0.0,
        ]
    } else {
        [0.0; 3]
    };
    let bed_high: [f64; 3] = std::array::from_fn(|i| bed_low[i] + f64::from(printing.bed_mm[i]));
    let mut outside = Vec::new();
    for (i, axis) in ["X", "Y", "Z"].into_iter().enumerate() {
        if low[i] < bed_low[i] - 0.001 {
            outside.push(format!("{axis} below bed by {:.3} mm", bed_low[i] - low[i]));
        }
        if high[i] > bed_high[i] + 0.001 {
            outside.push(format!(
                "{axis} above limit by {:.3} mm",
                high[i] - bed_high[i]
            ));
        }
    }
    let verdict = if outside.is_empty() {
        "inside configured build volume within 0.001 mm (mesh estimate)".into()
    } else {
        format!("outside configured build volume: {}", outside.join("; "))
    };
    lines.push(format!(
        "Print bed fit: {name}: {verdict}; {}",
        bounds_text((low, high))
    ));
}

fn print_findings(
    doc: &Document,
    registry: &DocumentService,
    printing: &PrintingSettings,
    lines: &mut Vec<String>,
) {
    let visible: Vec<_> = doc
        .bodies()
        .iter()
        .filter(|body| doc.imported_body_effective_visible(body.id))
        .collect();
    for body in &visible {
        let name = format!("{:?} ({})", body.name, body.id.0);
        let Some(geometry) = doc.derived().imported_geometry(body.id) else {
            lines.push(format!(
                "Print closure: {name}: unavailable (no built geometry)."
            ));
            continue;
        };
        let mesh = &geometry.mesh;
        let invalid = !mesh.indices.len().is_multiple_of(3)
            || mesh
                .indices
                .iter()
                .any(|&i| i as usize >= mesh.positions.len())
            || mesh.positions.iter().flatten().any(|v| !v.is_finite());
        let closure = if invalid {
            "unavailable: mesh contains invalid indices, coordinates or triangle records".into()
        } else {
            match kernel_ogeom::QUERIES.mesh_health(mesh) {
                Ok(health) => {
                    let verdict = if health.closed && health.non_manifold == 0 {
                        "closed by kernel welded-mesh topology"
                    } else {
                        "NOT closed as a manifold solid"
                    };
                    let volume =
                        if health.closed && health.non_manifold == 0 && health.volume.is_finite() {
                            format!(
                                "; signed mesh volume {:.6} mm³ ({})",
                                health.volume,
                                if health.volume > 0.0 {
                                    "outward net winding"
                                } else {
                                    "non-positive volume; solid orientation not established"
                                }
                            )
                        } else {
                            "; enclosed volume unavailable".into()
                        };
                    format!(
                        "{verdict}: {} triangles, {} open edges, {} boundary loops, {} non-manifold locations{volume}; self-intersections unverified",
                        health.triangles, health.open_edges, health.holes, health.non_manifold
                    )
                }
                Err(error) => format!("unavailable: kernel mesh check failed: {error}"),
            }
        };
        lines.push(format!("Print closure: {name}: {closure}."));
        if let Some(health) = &geometry.health {
            lines.push(format!("Print shape health: {name}: {}", health.describe()));
        }
        if !body.textures.is_empty() {
            lines.push(format!("Print uncertainty: {name}: surface finishes are not baked into these bounds or closure checks."));
        }
    }
    if visible.is_empty() {
        lines.push("Print finding: no visible bodies to assess.".into());
    }
    let profile = &printing.active;
    if profile.bed_mm.iter().any(|v| !v.is_finite() || *v <= 0.0) {
        lines.push("Print bed fit: unavailable: configured bed dimensions must be finite positive millimetres.".into());
        return;
    }
    let compensation = profile
        .compensation
        .as_ref()
        .filter(|_| profile.apply_compensation);
    let scale = compensation.map_or([1.0; 3], |c| c.scale);
    if scale.iter().any(|v| !v.is_finite() || *v <= 0.0) {
        lines.push("Print bed fit: unavailable: enabled compensation has a non-finite or non-positive scale.".into());
        return;
    }
    lines.push(format!(
        "Print settings: bed {:.3} × {:.3} × {:.3} mm; {} origin; {}; export scale [{:.6}, {:.6}, {:.6}].",
        profile.bed_mm[0], profile.bed_mm[1], profile.bed_mm[2],
        if profile.origin_center { "centred" } else { "corner" },
        if printing.slicer_layout { "slicer print layout" } else { "as-modelled positions" },
        scale[0], scale[1], scale[2],
    ));
    if let Some(c) = compensation.filter(|c| c.holes != 0.0 || c.bosses != 0.0) {
        lines.push(format!("Print uncertainty: enabled round-feature compensation (holes {:+.6} mm, bosses {:+.6} mm in radius) is not simulated; bed-fit estimates are provisional.", c.holes, c.bosses));
    }
    if printing.slicer_layout {
        if !printing.layout_gap_mm.is_finite() || printing.layout_gap_mm < 0.0 {
            lines.push("Print layout: unavailable: configured gap must be finite non-negative millimetres.".into());
            return;
        }
        use doc_render::print_layout::{LayoutSettings, RestCache, lay_out, parts_to_print};
        let settings = LayoutSettings::of(printing);
        let layout = lay_out(
            doc,
            &parts_to_print(doc, registry),
            &settings,
            &kernel_ogeom::QUERIES,
            &mut RestCache::default(),
        );
        lines.push(format!(
            "Print layout: {} copies on {} plates; gap {:.3} mm (before export compensation).",
            layout.pieces.len(),
            layout.plates,
            printing.layout_gap_mm
        ));
        for (kind, names) in [
            ("footprint including gap exceeds bed", &layout.too_big),
            ("exceeds build height", &layout.too_tall),
            ("unbuilt part omitted", &layout.unbuilt),
            (
                "chosen resting face unavailable; automatic orientation used",
                &layout.rest_lost,
            ),
        ] {
            for name in names {
                lines.push(format!("Print layout finding: {name:?}: {kind}."));
            }
        }
        for piece in &layout.pieces {
            let bounds = doc
                .derived()
                .local_geometry(piece.body)
                .and_then(|(mesh, _)| mesh_bounds(&mesh, piece.placement))
                .map(|(mut low, mut high)| {
                    let shift = piece.plate as f64 * settings.plate_step();
                    low[0] -= shift;
                    high[0] -= shift;
                    (low, high)
                });
            bed_finding(
                &format!("{:?}, plate {}", piece.name, piece.plate + 1),
                bounds,
                profile,
                scale,
                lines,
            );
        }
        if scale != [1.0; 3] {
            lines.push("Print uncertainty: layout packing precedes export compensation; compensated inter-part gaps and collisions are not verified.".into());
        }
    } else {
        for body in visible {
            let bounds = doc
                .derived()
                .imported_geometry(body.id)
                .and_then(|g| mesh_bounds(&g.mesh, core_document::BodyPlacement::IDENTITY));
            bed_finding(
                &format!("{:?} (as modelled)", body.name),
                bounds,
                profile,
                scale,
                lines,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn registry() -> DocumentService {
        let mut registry = DocumentService::default();
        workbenches::register_all_workbenches(&mut registry).unwrap();
        registry.set_kernel(&kernel_ogeom::QUERIES);
        registry
    }

    fn build(doc: &mut Document, registry: &DocumentService) {
        build_driver::build_all(
            doc,
            registry,
            &mut kernel_ogeom::OgeomKernel::new(),
            &kernel_api::TessellationSettings::default(),
            &mut (),
        );
    }

    fn model(registry: &DocumentService) -> (Document, BodyId, core_document::FeatureId) {
        let mut doc = Document::new("review");
        let body = doc.create_body(Some("Bracket".into()));
        let handles =
            bench_fixtures::open_sketch_scene(&mut doc, Some(body), bench_fixtures::Scene::Pad)
                .unwrap();
        build(&mut doc, registry);
        assert!(doc.derived().imported_geometry(body).is_some());
        assert!(doc.derived().error(handles.feature).is_none());
        (doc, body, handles.feature)
    }

    #[test]
    fn reports_formula_dimension_and_measured_growth_on_a_built_pad() {
        let registry = registry();
        let (before, _, pad) = model(&registry);
        let parameter = registry.parameter_named(&before, pad, "length").unwrap();
        let mut after = before.clone();
        after
            .set_feature_formula(pad, &parameter.key, Some("40 mm".into()))
            .unwrap();
        build(&mut after, &registry);
        let lines = report(&before, &after, &registry, &PrintingSettings::default());
        assert!(lines.windows(2).all(|pair| pair[0] <= pair[1]));
        assert!(
            lines
                .iter()
                .any(|s| s.starts_with("Feature edited:") && s.contains("\"Pad\""))
        );
        assert!(
            lines
                .iter()
                .any(|s| s.starts_with("Parameter:")
                    && s.contains("20 mm → 40 mm (formula \"40 mm\")")),
            "{lines:#?}"
        );
        assert!(
            lines.iter().any(|s| s.starts_with("Geometry bounds:")
                && s.contains("80.000 × 24.000 × 20.000 mm")
                && s.contains("80.000 × 24.000 × 40.000 mm")),
            "{lines:#?}"
        );
        let expected_growth = (80.0 * 24.0 - std::f64::consts::PI * 7.2_f64.powi(2)) * 20.0;
        let measure = lines
            .iter()
            .find(|s| s.starts_with("Geometry measure:"))
            .unwrap();
        let delta: f64 = measure
            .split("volume Δ ")
            .nth(1)
            .unwrap()
            .split_whitespace()
            .next()
            .unwrap()
            .parse()
            .unwrap();
        assert!(
            (delta - expected_growth).abs() < expected_growth * 0.005,
            "{measure}"
        );
    }

    #[test]
    fn distinguishes_feature_additions_removals_and_real_formula_build_failure() {
        let registry = registry();
        let (before, _, pad) = model(&registry);
        let mut after = before.clone();
        after.remove_feature(pad).unwrap();
        let body = after.create_body(Some("Replacement".into()));
        let added =
            bench_fixtures::open_sketch_scene(&mut after, Some(body), bench_fixtures::Scene::Pad)
                .unwrap()
                .feature;
        let parameter = registry.parameter_named(&after, added, "length").unwrap();
        after
            .set_feature_formula(added, &parameter.key, Some("MissingObject.length".into()))
            .unwrap();
        build(&mut after, &registry);
        let lines = report(&before, &after, &registry, &PrintingSettings::default());
        assert!(
            lines
                .iter()
                .any(|s| s.starts_with("Feature removed:") && s.contains(&pad.0.to_string()))
        );
        assert!(
            lines
                .iter()
                .any(|s| s.starts_with("Feature added:") && s.contains(&added.0.to_string()))
        );
        assert!(
            lines
                .iter()
                .any(|s| s.starts_with("Rebuild error (new or changed):")
                    && s.contains("MissingObject")),
            "{lines:#?}"
        );
        assert!(lines.iter().any(|s| s.contains("partial build")));
    }

    #[test]
    fn checks_closed_and_open_real_meshes_against_compensated_centred_bed() {
        let registry = registry();
        let (before, body, _) = model(&registry);
        let mut after = before.clone();
        let mut mesh = (*before.derived().imported_geometry(body).unwrap().mesh).clone();
        mesh.indices.truncate(mesh.indices.len() - 3);
        let open = after.create_mesh_body("Open scan".into(), &mesh).unwrap();
        after
            .derived_mut()
            .set_imported_geometry(open, crate::test_support::geometry(mesh));
        let printing = PrintingSettings {
            active: settings::PrintProfile {
                bed_mm: [100.0, 100.0, 100.0],
                origin_center: true,
                apply_compensation: true,
                compensation: Some(settings::PrintCompensation {
                    scale: [2.0, 1.0, 1.0],
                    holes: 0.0,
                    bosses: 0.0,
                    from: "coupon".into(),
                }),
                ..Default::default()
            },
            ..PrintingSettings::default()
        };
        let lines = report(&before, &after, &registry, &printing);
        assert!(
            lines
                .iter()
                .any(|s| s.starts_with("Print closure: \"Bracket\"") && s.contains(": closed by")),
            "{lines:#?}"
        );
        assert!(
            lines
                .iter()
                .any(|s| s.starts_with("Print closure: \"Open scan\"") && s.contains("NOT closed")),
            "{lines:#?}"
        );
        assert!(
            lines
                .iter()
                .any(|s| s.starts_with("Print bed fit: \"Bracket\"")
                    && s.contains("X above limit by 70.000 mm")
                    && s.contains("160.000 × 24.000 × 20.000 mm")),
            "{lines:#?}"
        );
        assert!(
            lines
                .iter()
                .any(|s| s.contains("closure alone does not prove printability"))
        );
    }

    #[test]
    fn uses_the_real_print_layout_and_reports_missing_shape_measurements() {
        let registry = registry();
        let (before, body, _) = model(&registry);
        let mut after = Document::new("mesh review");
        let mesh = &before.derived().imported_geometry(body).unwrap().mesh;
        let mesh_body = after.create_mesh_body("Mesh bracket".into(), mesh).unwrap();
        after
            .derived_mut()
            .set_imported_geometry(mesh_body, crate::test_support::geometry(mesh.clone()));
        after.set_body_print_rest(mesh_body, Some(core_document::PrintRest::AsModelled));
        let printing = PrintingSettings {
            active: settings::PrintProfile {
                bed_mm: [50.0, 50.0, 10.0],
                ..Default::default()
            },
            slicer_layout: true,
            ..PrintingSettings::default()
        };
        let lines = report(&before, &after, &registry, &printing);
        assert!(
            lines
                .iter()
                .any(|s| s.starts_with("Print layout:") && s.contains("1 copies on 1 plates")),
            "{lines:#?}"
        );
        assert!(
            lines
                .iter()
                .any(|s| s.contains("footprint including gap exceeds bed")),
            "{lines:#?}"
        );
        assert!(
            lines.iter().any(|s| s.contains("exceeds build height")),
            "{lines:#?}"
        );
        assert!(
            lines
                .iter()
                .any(|s| s.starts_with("Geometry measure: \"Mesh bracket\"")
                    && s.contains("no built solid snapshot")),
            "{lines:#?}"
        );
    }
}
