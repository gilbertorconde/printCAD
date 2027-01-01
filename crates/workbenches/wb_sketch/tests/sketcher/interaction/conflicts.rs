use super::*;
use sketch_model::sketch::{ConstraintKind, Line};

fn conflicting_length() -> Harness {
    let mut h = Harness::sketching();
    h.frames_close = true;
    h.edit_sketch(|s| {
        let a = point(s, 0., 0.);
        let b = point(s, 25., 0.);
        let line = s.add_geometry(GeometryElement::Line(Line::new(a, b)));
        s.add_constraint(ConstraintKind::Length { line, length: 20. });
        s.constraints[0].name = Some("Bracket span".into());
        for point in [a, b] {
            let position = s.point_position(point).unwrap();
            s.add_constraint(ConstraintKind::FixedPoint { point, position });
        }
        s.unsolved = true;
    });
    h.frame();
    h
}

fn press(h: &mut Harness, action: &str) {
    h.panel_event(bench_api::PanelEvent::Button {
        id: format!("conflict.{action}"),
    });
    let start = std::time::Instant::now();
    while h.wb.busy() {
        h.frame();
        assert!(start.elapsed().as_secs() < 10);
        std::thread::yield_now();
    }
    h.frame();
}

#[test]
fn a_conflicting_length_can_be_muted_or_removed_only_after_preview() {
    for choice in ["deactivate", "remove"] {
        let mut h = conflicting_length();
        let original = h.sketch();
        press(&mut h, "explain");
        assert!(
            h.overlays()
                .iter()
                .any(|line| same_color(line.color, pal().constraint))
        );
        press(&mut h, "apply");
        press(&mut h, choice);
        assert_eq!(h.sketch(), original);
        press(&mut h, "apply");
        let solved = h.sketch();
        assert!(sketch_model::solver::holds(&solved));
        assert_eq!(
            solved
                .constraints
                .iter()
                .find(|c| c.id == original.constraints[0].id)
                .map(|c| c.active),
            (choice == "deactivate").then_some(false)
        );
        assert_eq!(solved.geometry, original.geometry);
        h.history(false);
        assert_eq!(h.sketch(), original);
        h.history(true);
        assert_eq!(h.sketch(), solved);
    }
}

#[test]
fn a_changed_target_or_sketch_invalidates_the_trial() {
    let mut h = conflicting_length();
    let original = h.sketch();
    press(&mut h, "explain");
    press(&mut h, "deactivate");
    h.panel_event(bench_api::PanelEvent::Choice {
        id: "conflict.target".into(),
        index: 2,
    });
    press(&mut h, "apply");
    assert_eq!(h.sketch(), original);
    press(&mut h, "remove");
    assert!(
        h.overlays()
            .iter()
            .any(|line| same_color(line.color, pal().preview))
    );
    assert_eq!(h.sketch(), original);
    h.edit_sketch(|s| {
        point(s, 37., 12.);
    });
    let changed = h.sketch();
    press(&mut h, "apply");
    assert_eq!(h.sketch(), changed);
}
