//! Two static silhouettes share a scale so the changed geometry stands out.

use egui::{Pos2, Stroke, Ui, Vec2, pos2, vec2};
use ui_kit::tokens::*;

#[derive(Clone, Copy)]
pub(super) enum Picture {
    Pad,
    Pocket,
    Bore,
    Round,
    Bevel,
    Copies,
    Mirror,
    Line,
    Circle,
    Rectangle,
    Trim,
    Dimension,
    Joint,
    Check,
    Shell,
    Move,
    Patch,
    Revolve,
    Loft,
    Sweep,
    Plane,
    Cut,
}

pub(super) fn pair(ui: &mut Ui, picture: Picture) {
    let (rect, _) = ui.allocate_exact_size(
        vec2(ui.available_width().min(266.0), 79.0),
        egui::Sense::hover(),
    );
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 4.0, BG0);
    for after in [false, true] {
        let center = pos2(
            rect.left() + rect.width() * if after { 0.75 } else { 0.25 },
            rect.top() + 31.0,
        );
        let at = |x: f32, y: f32| center + vec2(x, y);
        let base = Stroke::new(1.5, TEXT2);
        let accent = Stroke::new(2.0, ACCENT_HOVER);
        let edge = if after { accent } else { base };
        let line = |a: Pos2, b: Pos2, s| {
            p.line_segment([a, b], s);
        };
        let path = |points: &[[f32; 2]], s| {
            for pair in points.windows(2) {
                line(at(pair[0][0], pair[0][1]), at(pair[1][0], pair[1][1]), s);
            }
        };
        let block = |c: Pos2, size: Vec2, s| {
            p.rect_stroke(
                egui::Rect::from_center_size(c, size),
                1.0,
                s,
                egui::StrokeKind::Inside,
            );
        };
        let circle = |c: Pos2, r, s| {
            p.circle_stroke(c, r, s);
        };
        use Picture::*;
        match picture {
            Pad | Plane => {
                path(
                    &[[-30., 6.], [-10., -5.], [30., 6.], [10., 17.], [-30., 6.]],
                    base,
                );
                if after {
                    path(
                        &[
                            [-30., -11.],
                            [-10., -22.],
                            [30., -11.],
                            [10., 0.],
                            [-30., -11.],
                        ],
                        accent,
                    );
                    if matches!(picture, Pad) {
                        for (x, y) in [(-30., 6.), (10., 17.), (30., 6.)] {
                            line(at(x, y), at(x, y - 17.), accent);
                        }
                    }
                }
            }
            Pocket | Bore | Shell | Patch | Check => {
                block(center, vec2(62., 42.), base);
                if after {
                    match picture {
                        Bore => circle(center, 12., accent),
                        Pocket => block(center, vec2(28., 20.), accent),
                        Shell => block(center, vec2(52., 32.), accent),
                        Check => {
                            p.rect_filled(
                                egui::Rect::from_center_size(at(19., 0.), vec2(20., 38.)),
                                0.,
                                WARNING,
                            );
                        }
                        _ => line(at(-30., 20.), at(30., -20.), accent),
                    }
                } else if matches!(picture, Patch) {
                    circle(center, 11., base);
                } else if matches!(picture, Bore) {
                    p.circle_filled(center, 2., ACCENT);
                }
            }
            Bevel | Round => {
                path(&[[-29., -18.], [9., -18.]], base);
                path(&[[27., 0.], [27., 20.]], base);
                if !after {
                    path(&[[9., -18.], [27., -18.], [27., 0.]], base);
                } else if matches!(picture, Bevel) {
                    line(at(9., -18.), at(27., 0.), accent);
                } else {
                    path(
                        &[
                            [9., -18.],
                            [16., -16.6],
                            [21.7, -12.7],
                            [25.6, -7.],
                            [27., 0.],
                        ],
                        accent,
                    );
                }
            }
            Copies | Mirror | Move | Joint => {
                if !after || !matches!(picture, Move) {
                    block(at(-25., 0.), vec2(18., 28.), base);
                }
                if matches!(picture, Joint) {
                    block(at(if after { -7. } else { 25. }, 0.), vec2(18., 28.), edge);
                } else if after {
                    block(at(25., 0.), vec2(18., 28.), accent);
                    if matches!(picture, Copies) {
                        block(center, vec2(18., 28.), accent);
                    }
                    if matches!(picture, Mirror) {
                        line(at(0., -23.), at(0., 23.), base);
                    }
                }
            }
            Line | Circle | Rectangle | Dimension | Trim => {
                if matches!(picture, Dimension | Trim) {
                    line(
                        at(-28., 0.),
                        at(
                            if after && matches!(picture, Trim) {
                                6.
                            } else {
                                28.
                            },
                            0.,
                        ),
                        edge,
                    );
                }
                if matches!(picture, Trim) {
                    line(at(6., -20.), at(6., 20.), base);
                } else if matches!(picture, Dimension) {
                    if after {
                        line(at(-28., -10.), at(28., -10.), accent);
                        for x in [-28., 28.] {
                            line(at(x, -14.), at(x, -5.), accent);
                        }
                        p.text(
                            at(0., -20.),
                            egui::Align2::CENTER_CENTER,
                            "40",
                            ui_kit::sans(FONT_XS),
                            TEXT1,
                        );
                    }
                } else if matches!(picture, Circle) {
                    p.circle_filled(center, 2., TEXT2);
                    if after {
                        circle(center, 20., accent);
                    }
                } else {
                    for (x, y) in [(-27., 17.), (27., -17.)] {
                        p.circle_filled(at(x, y), 2., TEXT2);
                    }
                    if after {
                        if matches!(picture, Line) {
                            line(at(-27., 17.), at(27., -17.), accent);
                        } else {
                            block(center, vec2(54., 34.), accent);
                        }
                    }
                }
            }
            Cut => {
                block(at(-15., 0.), vec2(30., 40.), base);
                if !after {
                    block(at(15., 0.), vec2(30., 40.), base);
                }
                line(at(0., -24.), at(0., 24.), accent);
            }
            Revolve | Loft | Sweep => {
                let top = if matches!(picture, Loft) { 10. } else { 22. };
                let offset = if matches!(picture, Sweep) { 12. } else { 0. };
                line(at(-22., 18.), at(22., 18.), base);
                if !matches!(picture, Revolve) || after {
                    line(at(-top + offset, -18.), at(top + offset, -18.), edge);
                }
                if after {
                    for sign in [-1., 1.] {
                        line(at(sign * 22., 18.), at(sign * top + offset, -18.), accent);
                    }
                } else if matches!(picture, Revolve) {
                    line(at(0., -22.), at(0., 22.), base);
                    line(at(22., 18.), at(22., -18.), base);
                }
            }
        }
        p.text(
            at(0., 35.),
            egui::Align2::CENTER_CENTER,
            if after { "After" } else { "Before" },
            ui_kit::sans(FONT_XS),
            TEXT2,
        );
    }
}
