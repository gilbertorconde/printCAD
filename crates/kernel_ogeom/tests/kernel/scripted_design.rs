//! Design commands run as a script, the body built by the kernel and
//! measured: what a script's `pc.doc.rebuild()` and `pc.doc.measure`
//! answer.

use core_document::{BodyId, Document};
use kernel_api::{FaceProbe, KernelQueries, PhysicalProperties};
use kernel_ogeom::OgeomKernel;
use scripting::ScriptEngine;

use super::common::{benches, try_chain};

#[cfg(feature = "heavy-tests")]
use super::common::settle_as_host;

/// Run `script` on a document with one body, `BODY` in it standing for
/// the body's id, and build the body: its snapshot.
fn built(script: &str) -> Result<Vec<u8>, String> {
    let mut document = Document::new("scripted");
    let body: BodyId = document.create_body(None);
    let mut host = benches(document);
    let out = ScriptEngine::new().run_script(
        &script.replace("BODY", &body.0.to_string()),
        "part.lua",
        &mut host,
    );
    assert_eq!(out.error, None);
    let ops = wb_design::body_build_ops(&host.document, body)
        .map_err(|e| e.message)?
        .ops;
    try_chain(&ops)
        .map(|b| b.brep_blob)
        .map_err(|e| e.to_string())
}

fn measured(blob: &[u8]) -> PhysicalProperties {
    OgeomKernel::new().physical_properties(blob).unwrap()
}

#[test]
fn two_rail_inputs_replay_and_reopen_with_their_order_and_shape() {
    let mut original = Document::new("transition");
    let body = original.create_body(None);
    original.take_pending_ops();
    let mut host = benches(original.clone());
    let script = r#"
        local p = pc.sketch.new{body = "BODY", plane = "XY"}
        pc.sketch.rect{sketch = p, x = 0, y = 0, width = 4, height = 2}
        local function line(x, finish)
            local s = pc.sketch.new{body = "BODY", plane = "XZ"}
            pc.sketch.line{sketch = s, x1 = x, y1 = 0, x2 = finish, y2 = 12}
            return s
        end
        local a, b = line(0, 0), line(4, 8)
        pc.design.two_rail{sketch = p, first_rail = a, second_rail = b}
    "#;
    let out = ScriptEngine::new().run_script(
        &script.replace("BODY", &body.0.to_string()),
        "rails.lua",
        &mut host,
    );
    assert_eq!(out.error, None);
    for op in host.document.take_pending_ops() {
        original.apply_remote_op(&op);
    }
    let bytes = host
        .document
        .save_to_bytes(core_document::Compression::Zstd)
        .unwrap();
    let reopened = Document::load_from_bytes(bytes).unwrap();
    for doc in [&original, &reopened] {
        let ops = wb_design::body_build_ops(doc, body).unwrap().ops;
        let kernel_api::SolidOp::SweepTwoRails {
            first_rail,
            second_rail,
            ..
        } = &ops[0]
        else {
            panic!("{ops:?}")
        };
        for (rail, x) in [(first_rail, 0.), (second_rail, 4.)] {
            let kernel_api::ProfileSegment::Line { start, .. } = rail.wires[0].segments[0] else {
                panic!("{rail:?}")
            };
            assert_eq!(start, [x, 0.]);
        }
        let result = try_chain(&ops).unwrap();
        assert!((measured(&result.brep_blob).volume_mm3.unwrap() - 224.).abs() < 1e-4);
    }
}

const BORED_PAD: &str = r#"
    local b = "BODY"
    local s = pc.sketch.new{body = b, plane = "XY"}
    pc.sketch.rect{sketch = s, x = 0, y = 0, width = 20, height = 10}
    pc.design.pad{sketch = s, length = 5}
    local h = pc.sketch.new{body = b, plane = "XY", offset = 5}
    pc.sketch.circle{sketch = h, x = 10, y = 5, radius = 2}
    pc.design.pocket{sketch = h, through_all = true}
"#;

#[test]
fn a_bore_pocketed_through_a_pad_is_deleted() {
    let blob = built(&format!(
        "{BORED_PAD}
        pc.design.delete_faces{{body = b, face_point = {{12, 5, 2.5}}, face_normal = {{-1, 0, 0}}}}"
    ))
    .unwrap();
    let volume = measured(&blob).volume_mm3.unwrap();
    assert!((volume - 1000.0).abs() < 1e-3, "the plate whole: {volume}");
}

#[test]
fn a_bore_moves_sideways() {
    let blob = built(
        r#"
        local b = "BODY"
        pc.design.primitive{body = b, kind = {Box = {length = 20, width = 10, height = 5}}}
        local h = pc.sketch.new{body = b, plane = "XY", offset = 5}
        pc.sketch.circle{sketch = h, x = 10, y = 5, radius = 2}
        pc.design.pocket{sketch = h, through_all = true}
        pc.design.move_faces{body = b, face_point = {12, 5, 2.5}, face_normal = {-1, 0, 0},
          translation = {3, 0, 0}}
        "#,
    )
    .unwrap();
    let m = measured(&blob);
    let bore = std::f64::consts::PI * 4.0 * 5.0;
    let volume = m.volume_mm3.unwrap();
    assert!((volume - (1000.0 - bore)).abs() < 1e-3, "{volume}");
    // The bore's axis at x = 13 pulls the centre of what is left that way.
    let centre_x = (1000.0 * 10.0 - bore * 13.0) / (1000.0 - bore);
    assert!(
        (m.centre_mm[0] - centre_x).abs() < 1e-3,
        "{:?}",
        m.centre_mm
    );
}

#[test]
fn a_rod_with_a_sharp_corner_has_a_centre_line() {
    let blob = built(
        r#"
        local b = "BODY"
        local profile = pc.sketch.new{body = b, plane = "XY"}
        pc.sketch.circle{sketch = profile, x = 0, y = 0, radius = 2}
        local path = pc.sketch.new{body = b, plane = "XZ"}
        pc.sketch.polyline{sketch = path, points = {{0, 0}, {0, 20}, {15, 20}}}
        pc.design.pipe{sketch = profile}
        "#,
    )
    .unwrap();
    let probe = |point: [f64; 3], normal: [f64; 3]| FaceProbe {
        name: 0,
        point,
        normal,
    };
    let line = kernel_ogeom::QUERIES
        .centre_line(
            &blob,
            &probe([0.0, 0.0, 0.0], [0.0, 0.0, -1.0]),
            &probe([15.0, 0.0, 20.0], [1.0, 0.0, 0.0]),
            0.02,
        )
        .unwrap();
    assert!(
        (line.length - 35.0).abs() < 0.05,
        "up 20, across 15: {}",
        line.length
    );
    assert!(
        line.points
            .iter()
            .any(|p| (p[0].powi(2) + p[1].powi(2) + (p[2] - 20.0).powi(2)).sqrt() < 0.05),
        "through the corner: {:?}",
        line.points
    );
}

#[test]
fn a_refined_bracket_with_a_hole_measures_exactly() {
    let blob = built(
        r#"
        local b = "BODY"
        local side = pc.sketch.new{body = b, plane = "XZ"}
        pc.sketch.polyline{sketch = side, closed = true,
          points = {{0, 0}, {40, 0}, {40, 5}, {5, 5}, {5, 30}, {0, 30}}}
        pc.design.pad{sketch = side, length = 30, reversed = true}
        pc.design.fillet{body = b, radius = 4,
          edges = {Edges = {{point = {5, 15, 5}, direction = {0, 1, 0}}}}}
        local foot = pc.sketch.new{body = b, plane = "XY", offset = 5}
        pc.sketch.circle{sketch = foot, x = 27, y = 15, radius = 1}
        pc.design.hole{sketch = foot, diameter = 5, through_all = true, refine = true}
        "#,
    )
    .unwrap();
    let m = measured(&blob);
    let pi = std::f64::consts::PI;
    let exact = 325.0 * 30.0 + (16.0 - 4.0 * pi) * 30.0 - pi * 6.25 * 5.0;
    assert!(!m.approximate, "measured on a tessellation");
    assert!((m.volume_mm3.unwrap() - exact).abs() < 1e-6, "{m:?}");
}

/// A helix of part of a turn, and of a turn and a half, measures exactly.
#[test]
fn a_helix_of_part_turns_measures_exactly() {
    for turns in [0.75, 1.5] {
        let blob = built(&format!(
            r#"
            local b = "BODY"
            local s = pc.sketch.new{{body = b, plane = "XZ"}}
            pc.sketch.rect{{sketch = s, x = 9, y = 0, width = 2, height = 2}}
            pc.design.helix{{sketch = s, mode = "PitchTurns", pitch = 3, turns = {turns}}}
            "#
        ))
        .unwrap();
        let m = measured(&blob);
        // A 2 x 2 square about a radius of 10, swept `turns` times round
        // with 1 mm between its coils.
        let exact = 4.0 * 2.0 * std::f64::consts::PI * 10.0 * turns;
        assert!(!m.approximate, "{turns} turns measured on a tessellation");
        assert!(
            (m.volume_mm3.unwrap() - exact).abs() < 1e-3,
            "{turns}: {m:?}"
        );
    }
}

/// A pad made from an outline whose last line stops 0.05 short of where
/// the first starts joins the two ends in the step that makes it, and
/// builds the closed outline; a gap far wider than that is left open, and
/// the pad names what is loose.
#[test]
fn a_pad_closes_an_outline_that_nearly_meets() {
    let pad = |gap: f64| {
        built(&format!(
            r#"
            local s = pc.sketch.new{{body = "BODY", plane = "XY"}}
            pc.sketch.polyline{{sketch = s, closed = false, points = {{
              {{0, 0}}, {{20, 0}}, {{20, 10}}, {{0, 10}}, {{0, {gap}}},
            }}}}
            pc.design.pad{{sketch = s, length = 5}}
            "#
        ))
    };
    let blob = pad(0.05).expect("the outline closes");
    let volume = measured(&blob).volume_mm3.unwrap();
    assert!((volume - 1000.0).abs() < 1.0, "{volume}");
    assert!(pad(3.0).is_err(), "a 3 mm gap is no near miss");
}

/// Letters carried straight onto a cylinder's side across its seam stand
/// out: the seam halves a letter into narrow pieces, whose slabs are told
/// from the solid by the exact shape.
#[test]
fn text_projected_across_a_cylinders_seam_stands_out() {
    let blob = built(
        r#"
        local b = "BODY"
        pc.design.primitive{body = b,
          kind = {Cylinder = {radius = 10, height = 20, angle_deg = 360}}}
        pc.design.text{body = b, text = "LLL", size = 4, height = 0.5,
          face_point = {10, 0, 10}, face_normal = {1, 0, 0}}
        "#,
    )
    .unwrap();
    let volume = measured(&blob).volume_mm3.unwrap();
    let whole = std::f64::consts::PI * 100.0 * 20.0;
    assert!(volume > whole + 1.0, "letters added: {volume}");
}

/// `letters` straight letters spread round a whole Ø20 cylinder and sunk
/// in, each cutting as much as one alone does.
#[cfg(feature = "heavy-tests")]
fn letters_cut_alike(letters: usize) {
    let removed = |text: &str| {
        let blob = built(&format!(
            r#"
            local b = "BODY"
            pc.design.primitive{{body = b,
              kind = {{Cylinder = {{radius = 10, height = 20, angle_deg = 360}}}}}}
            pc.design.text{{body = b, text = "{text}", size = 4, mode = "Deboss",
              height = 0.5, wrap = true, radius = 10, full_turn = true,
              face_point = {{0, -10, 10}}, face_normal = {{0, -1, 0}}}}
            "#
        ))
        .unwrap();
        std::f64::consts::PI * 100.0 * 20.0 - measured(&blob).volume_mm3.unwrap()
    };
    let (one, all) = (removed("L"), removed(&"L".repeat(letters)));
    assert!(one > 0.1, "a letter cut: {one}");
    assert!(
        (all - letters as f64 * one).abs() <= 0.01 * all,
        "each letter cut round the turn: {all} against {one} for one"
    );
}

/// `text` spread round a whole cylinder built at radius 10, then the
/// cylinder's radius set to each of `radii`: the letters sit as they would
/// on a cylinder of that size from the start. Six letters round a 3 mm
/// cylinder say they do not fit.
#[cfg(feature = "heavy-tests")]
fn follows_its_radius(radii: &[f64], text: &str) {
    let script = |radius: f64, text: &str| {
        format!(
            r#"
            local b = "BODY"
            pc.design.primitive{{body = b,
              kind = {{Cylinder = {{radius = {radius}, height = 8, angle_deg = 360}}}}}}
            pc.design.text{{body = b, text = "{text}", size = 4, mode = "Deboss",
              height = 0.5, wrap = true, radius = {radius}, full_turn = true,
              face_point = {{0, -{radius}, 4}}, face_normal = {{0, -1, 0}}}}
            "#
        )
    };
    let run = |radius: f64| {
        let mut document = Document::new("scripted");
        let body: BodyId = document.create_body(None);
        let mut host = benches(document);
        let out = ScriptEngine::new().run_script(
            &script(radius, text).replace("BODY", &body.0.to_string()),
            "part.lua",
            &mut host,
        );
        assert_eq!(out.error, None);
        settle_as_host(&host.registry, &mut host.document);
        (host, body)
    };
    let measure = |document: &Document, body: BodyId| {
        measured(
            &document
                .derived()
                .imported_brep_blob_arc(body)
                .expect("a solid"),
        )
    };
    let mut failures = Vec::new();
    for &now in radii {
        let (mut host, body) = run(10.0);
        let primitive = wb_design::design_features_of_body(&host.document, body)
            .into_iter()
            .find(|(_, f)| matches!(f, wb_design::DesignFeature::Primitive { .. }))
            .expect("the cylinder")
            .0;
        let mut data = host.document.get_feature_data(primitive).unwrap().clone();
        *data
            .pointer_mut("/Primitive/kind/Cylinder/radius")
            .expect("a cylinder's radius") = serde_json::json!(now);
        host.document.update_feature_data(primitive, data).unwrap();
        host.document.mark_feature_dirty(primitive);
        settle_as_host(&host.registry, &mut host.document);
        let errors: Vec<String> = wb_design::design_features_of_body(&host.document, body)
            .into_iter()
            .filter_map(|(id, _)| host.document.derived().error(id).map(str::to_string))
            .collect();
        let got = measure(&host.document, body);
        let (fresh, fresh_body) = run(now);
        let want = measure(&fresh.document, fresh_body);
        let (v, w) = (got.volume_mm3.unwrap(), want.volume_mm3.unwrap());
        let centred = (0..3).all(|i| (got.centre_mm[i] - want.centre_mm[i]).abs() < 1e-3);
        if !errors.is_empty() || (v - w).abs() >= 1e-3 * w || !centred {
            failures.push(format!(
                "radius {now}: {errors:?} {v} against {w}, {:?} against {:?}",
                got.centre_mm, want.centre_mm
            ));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");

    let long = built(&script(1.5, "LLLLLL")).expect_err("six letters do not fit round 3 mm");
    assert!(long.contains("does not fit"), "{long}");
}

/// What needs a big model or a long build, compiled and run only with the
/// `heavy-tests` feature (`node scripts/test-budget.mjs --heavy`).
#[cfg(feature = "heavy-tests")]
mod heavy {
    use super::*;

    /// A letter spread round a whole cylinder made smaller, past where its face
    /// was picked, sits as it would on the smaller cylinder from the start, and
    /// text longer than the turn says it does not fit; two letters, and the
    /// cylinder made larger, are the heavy test's.
    #[test]
    fn text_round_a_whole_cylinder_follows_a_smaller_radius() {
        follows_its_radius(&[5.0], "L");
    }

    /// Two letters spread round a whole cylinder each cut as much as one alone
    /// does; four are the heavy test's.
    #[test]
    fn text_round_a_whole_cylinder_cuts_each_letter_alike() {
        letters_cut_alike(2);
    }

    /// Text spread round a whole cylinder, its letters sunk in: wrapped across
    /// the cylinder's seam, all the way round, every letter cutting as much as
    /// one alone does. Straight letters keep the wrap quick to build.
    #[test]
    fn text_round_a_whole_cylinder_is_sunk_into_it() {
        letters_cut_alike(4);
    }

    /// Text spread round a whole cylinder goes round the cylinder as it is
    /// built, not as it was when the text went on: made smaller (even past
    /// where its face was picked) or larger (past where its sketch stood, and
    /// so far an end cap lies nearer the pick than the side), the letters sit
    /// as they would on a cylinder of that size from the start. Text longer
    /// than the turn says it does not fit.
    #[test]
    fn text_round_a_whole_cylinder_follows_its_radius() {
        follows_its_radius(&[5.0, 30.0], "LL");
    }
}

/// The cone's side, radius 12 at its foot and 6 at its top 20 mm up, as a
/// primitive.
const CONE: &str = r#"
    pc.design.primitive{body = "BODY",
      kind = {Cone = {radius1 = 12, radius2 = 6, height = 20, angle_deg = 360}}}
"#;

/// The pieces "LLLL" wrapped onto the side of the cone `base` makes (the
/// shape of [`CONE`]) split off, turned `angle` degrees, as the sheet laid
/// along the cone's parallels reads them: each piece's least turn about
/// the axis times the radius where the text's middle lands (the sheet's
/// `x`, kept round that parallel) and its least length up the slant (the
/// sheet's `y`), in the order they go round.
fn letters_wrapped_on_a_cone(base: &str, angle: f64) -> Vec<(f64, f64)> {
    use ogeom::core::Tolerances;
    use ogeom::mesh::{Deflection, triangulate_face};
    use ogeom::topo::{ShapeType, explore_unique};
    let blob = built(&format!(
        r#"
        {base}
        pc.design.text{{body = "BODY", text = "LLLL", size = 3, mode = "Split", wrap = true,
          angle = {angle}, face_point = {{0, -9, 10}}, face_normal = {{0, -1, 0.3}}}}
        "#
    ))
    .unwrap();
    let (model, shape) = super::common::read_shape(&blob);
    let tol = Tolerances::millimetres();
    let fine = Deflection {
        chord: 1e-3,
        ..Deflection::default()
    };
    // The slant rises 20 over a run of 6.
    let slant = (20.0_f64 * 20.0 + 6.0 * 6.0).sqrt() / 20.0;
    let mut pieces: Vec<(f64, f64, f64, f64)> = Vec::new();
    for face in explore_unique(&model, &shape, ShapeType::Face).unwrap() {
        let drawn = triangulate_face(&model, &face, fine, tol).unwrap();
        let area: f64 = drawn
            .triangles
            .iter()
            .map(|t| {
                let [a, b, c] = t.map(|i| drawn.positions[i as usize]);
                (b - a).cross(c - a).magnitude() / 2.0
            })
            .sum();
        if area > 20.0 {
            continue;
        }
        let turn = |p: &ogeom::math::Point| p.y.atan2(p.x);
        let low_turn = drawn
            .positions
            .iter()
            .map(turn)
            .fold(f64::INFINITY, f64::min);
        let low_z = drawn
            .positions
            .iter()
            .map(|p| p.z)
            .fold(f64::INFINITY, f64::min);
        let high_z = drawn
            .positions
            .iter()
            .map(|p| p.z)
            .fold(f64::NEG_INFINITY, f64::max);
        pieces.push((low_turn, low_z, high_z, area));
    }
    assert_eq!(pieces.len(), 4, "a piece for each letter: {pieces:?}");
    pieces.sort_by(|a, b| a.0.total_cmp(&b.0));
    // The text's middle is the sheet's origin; the meridian is straight
    // and kept, so it lands halfway up the pieces' span.
    let low = pieces.iter().map(|p| p.1).fold(f64::INFINITY, f64::min);
    let high = pieces.iter().map(|p| p.2).fold(f64::NEG_INFINITY, f64::max);
    let r0 = 12.0 - 0.3 * (low + high) / 2.0;
    pieces
        .iter()
        .map(|&(turn, z, _, _)| (turn * r0, z * slant))
        .collect()
}

/// Text written on a cone runs round it, its baseline along a parallel,
/// and text turned by an angle keeps that angle to the parallels: the
/// letters, alike but for where they stand, are laid along the line the
/// angle gives, as far apart as the straight text's.
#[test]
fn text_on_a_cone_runs_round_it_at_its_angle() {
    let straight = letters_wrapped_on_a_cone(CONE, 0.0);
    let feet = straight.iter().map(|p| p.1);
    let spread =
        feet.clone().fold(f64::NEG_INFINITY, f64::max) - feet.fold(f64::INFINITY, f64::min);
    assert!(
        spread < 1e-3,
        "the letters stand at one height: {straight:?}"
    );
    let reach = straight[3].0 - straight[0].0;
    assert!(reach > 3.0, "the letters spread round: {straight:?}");

    let turned = letters_wrapped_on_a_cone(CONE, 20.0);
    let (dx, dy) = (turned[3].0 - turned[0].0, turned[3].1 - turned[0].1);
    let angle = dy.atan2(dx).to_degrees();
    assert!(
        (angle - 20.0).abs() < 0.05,
        "the baseline leans {angle} degrees"
    );
    assert!(
        (dx.hypot(dy) - reach).abs() < 1e-3 * reach,
        "{} against {reach} straight",
        dx.hypot(dy)
    );
}

/// Text on a ruled loft between two circles, the cone of [`CONE`], runs
/// round it as on the primitive.
#[test]
fn text_on_a_ruled_loft_between_circles_runs_round_it() {
    let loft = r#"
        local a = pc.sketch.new{body = "BODY", plane = "XY"}
        pc.sketch.circle{sketch = a, x = 0, y = 0, radius = 12}
        local c = pc.sketch.new{body = "BODY", plane = "XY", offset = 20}
        pc.sketch.circle{sketch = c, x = 0, y = 0, radius = 6}
        pc.design.loft{sketch = a, ruled = true, sections = {a, c}}
    "#;
    let letters = letters_wrapped_on_a_cone(loft, 0.0);
    let primitive = letters_wrapped_on_a_cone(CONE, 0.0);
    for (on_loft, on_primitive) in letters.iter().zip(&primitive) {
        assert!(
            (on_loft.0 - on_primitive.0).abs() < 1e-3 && (on_loft.1 - on_primitive.1).abs() < 1e-3,
            "{letters:?} on the loft, {primitive:?} on the primitive"
        );
    }
}
