//! DXF drawings read and written by the kernel, as typed 2D curves and
//! texts on layers (`kernel_api::Drawing2d`).

use kernel_api::{Drawing2d, DrawingCurve, DrawingShape, DrawingText, KernelError, KernelResult};
use ogeom::io::dxf::{
    DxfCurve, DxfEntities, DxfEntity, DxfLabel, DxfText, DxfUnit, read_dxf_entities,
};
use ogeom::math::{Point2, Vector2};

/// The curves of DXF text: what the kernel's reader finds, each marked
/// hidden or not, in the drawing's own coordinates, with its unit.
///
/// # Errors
///
/// `KernelError::Import` when the text is not a DXF.
pub fn read_dxf(text: &str) -> KernelResult<Drawing2d> {
    let read = read_dxf_entities(text)
        .map_err(|e| KernelError::Import(format!("the DXF could not be read: {e}")))?;
    let xy = |p: Point2| [p.x, p.y];
    let curves = read
        .entities
        .into_iter()
        .map(|entity| {
            let shape = match entity.curve {
                DxfCurve::Line { start, end } => DrawingShape::Polyline {
                    points: vec![xy(start), xy(end)],
                    bulges: Vec::new(),
                    closed: false,
                },
                DxfCurve::Arc {
                    centre,
                    radius,
                    start_angle,
                    end_angle,
                } => DrawingShape::Arc {
                    centre: xy(centre),
                    radius,
                    start_angle,
                    end_angle,
                },
                DxfCurve::Circle { centre, radius } => DrawingShape::Circle {
                    centre: xy(centre),
                    radius,
                },
                DxfCurve::Ellipse {
                    centre,
                    major,
                    ratio,
                    start_param,
                    end_param,
                } => DrawingShape::Ellipse {
                    centre: xy(centre),
                    major: [major.x, major.y],
                    ratio,
                    start_param,
                    end_param,
                },
                DxfCurve::Polyline { vertices, closed } => DrawingShape::Polyline {
                    points: vertices.iter().map(|(p, _)| xy(*p)).collect(),
                    bulges: vertices.iter().map(|(_, b)| *b).collect(),
                    closed,
                },
                DxfCurve::Spline {
                    degree,
                    knots,
                    control_points,
                    weights,
                    closed,
                } => {
                    let points = control_points.into_iter().map(xy).collect();
                    if knots.is_empty() {
                        DrawingShape::Spline { points, closed }
                    } else {
                        DrawingShape::BSpline {
                            degree,
                            knots,
                            points,
                            weights,
                            closed,
                        }
                    }
                }
            };
            DrawingCurve {
                hidden: entity.hidden,
                shape,
                layer: entity.layer,
            }
        })
        .collect();
    let texts = read
        .texts
        .into_iter()
        .map(|label| DrawingText {
            at: xy(label.text.at),
            height: label.text.height,
            angle: label.text.angle,
            text: label.text.text,
            layer: label.layer,
        })
        .collect();
    Ok(Drawing2d {
        unit_mm: read.unit_mm,
        curves,
        texts,
    })
}

/// A drawing as an R2000 DXF: each curve and text as itself on its layer,
/// each hidden curve dashed, the unit from `unit_mm`.
///
/// # Errors
///
/// `KernelError::InvalidInput` when the unit is neither millimetres nor inches,
/// or the kernel refuses a layer's name or a curve.
pub fn write_dxf_drawing(drawing: &Drawing2d) -> KernelResult<String> {
    let unit = match drawing.unit_mm {
        None => DxfUnit::Unitless,
        Some(1.0) => DxfUnit::Millimetre,
        Some(25.4) => DxfUnit::Inch,
        Some(mm) => {
            return Err(KernelError::InvalidInput(format!(
                "a DXF is written in millimetres or inches, not {mm} mm units"
            )));
        }
    };
    let layer = |name: &str| {
        if name.is_empty() {
            String::from("0")
        } else {
            name.to_owned()
        }
    };
    let p = |q: [f64; 2]| Point2::new(q[0], q[1]);
    let mut entities = Vec::with_capacity(drawing.curves.len());
    for curve in &drawing.curves {
        let shape = match &curve.shape {
            DrawingShape::Polyline {
                points,
                bulges,
                closed,
            } => DxfCurve::Polyline {
                vertices: points
                    .iter()
                    .enumerate()
                    .map(|(i, q)| (p(*q), bulges.get(i).copied().unwrap_or(0.0)))
                    .collect(),
                closed: *closed,
            },
            DrawingShape::Arc {
                centre,
                radius,
                start_angle,
                end_angle,
            } => DxfCurve::Arc {
                centre: p(*centre),
                radius: *radius,
                start_angle: *start_angle,
                end_angle: *end_angle,
            },
            DrawingShape::Circle { centre, radius } => DxfCurve::Circle {
                centre: p(*centre),
                radius: *radius,
            },
            DrawingShape::Ellipse {
                centre,
                major,
                ratio,
                start_param,
                end_param,
            } => DxfCurve::Ellipse {
                centre: p(*centre),
                major: Vector2::new(major[0], major[1]),
                ratio: *ratio,
                start_param: *start_param,
                end_param: *end_param,
            },
            DrawingShape::Spline { points, closed } => DxfCurve::Spline {
                degree: 3,
                knots: Vec::new(),
                control_points: points.iter().map(|q| p(*q)).collect(),
                weights: None,
                closed: *closed,
            },
            DrawingShape::BSpline {
                degree,
                knots,
                points,
                weights,
                closed,
            } => DxfCurve::Spline {
                degree: *degree,
                knots: knots.clone(),
                control_points: points.iter().map(|q| p(*q)).collect(),
                weights: weights.clone(),
                closed: *closed,
            },
        };
        entities.push(DxfEntity {
            layer: layer(&curve.layer),
            hidden: curve.hidden,
            curve: shape,
        });
    }
    let texts = drawing
        .texts
        .iter()
        .map(|text| DxfLabel {
            layer: layer(&text.layer),
            text: DxfText {
                at: p(text.at),
                height: text.height,
                angle: text.angle,
                text: text.text.clone(),
            },
        })
        .collect();
    DxfEntities {
        insunits: Some(unit.insunits()),
        unit_mm: drawing.unit_mm,
        entities,
        texts,
    }
    .to_dxf()
    .map_err(|e| KernelError::InvalidInput(format!("the DXF could not be written: {e}")))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn mixed_layer_keeps_each_curves_style_scale_and_defining_geometry() {
        let curve = |layer: &str, hidden, shape| DrawingCurve {
            layer: layer.into(),
            hidden,
            shape,
        };
        let mut sheet = Drawing2d {
            unit_mm: None,
            curves: vec![
                curve(
                    "Fold",
                    false,
                    DrawingShape::Polyline {
                        points: vec![[1.0, 2.0], [4.0, 5.0], [7.0, 2.0]],
                        bulges: vec![0.5, -0.25, 0.0],
                        closed: false,
                    },
                ),
                curve(
                    "Fold",
                    true,
                    DrawingShape::Arc {
                        centre: [3.0, 4.0],
                        radius: 2.5,
                        start_angle: 0.0,
                        end_angle: std::f64::consts::FRAC_PI_2,
                    },
                ),
                curve(
                    "FOLD",
                    false,
                    DrawingShape::BSpline {
                        degree: 2,
                        knots: vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
                        points: vec![[0.0, 0.0], [1.0, 2.0], [2.0, 0.0]],
                        weights: Some(vec![1.0, 0.75, 1.0]),
                        closed: false,
                    },
                ),
                curve(
                    "Fold",
                    false,
                    DrawingShape::Spline {
                        points: vec![[0.0, 0.0], [3.0, 4.0], [4.0, 1.0], [7.0, 1.0]],
                        closed: false,
                    },
                ),
            ],
            texts: vec![DrawingText {
                layer: "Fold".into(),
                at: [2.0, -1.0],
                height: 0.5,
                angle: std::f64::consts::FRAC_PI_2,
                text: "Bend A".into(),
            }],
        };
        for unit in [None, Some(1.0), Some(25.4)] {
            sheet.unit_mm = unit;
            let text = write_dxf_drawing(&sheet).unwrap();
            assert_eq!(read_dxf(&text).unwrap(), sheet);
        }
        sheet.unit_mm = Some(10.0);
        assert!(matches!(
            write_dxf_drawing(&sheet),
            Err(KernelError::InvalidInput(_))
        ));
        sheet.unit_mm = None;
        sheet.curves[0].layer = "Hidden".into();
        assert!(matches!(
            write_dxf_drawing(&sheet),
            Err(KernelError::InvalidInput(_))
        ));
    }

    #[test]
    fn lines_and_polylines_come_through_marked_hidden_or_not() {
        let text = ogeom::io::dxf::write_dxf(
            &[vec![Point2::new(0.0, 0.0), Point2::new(4.0, 0.0)]],
            &[vec![Point2::new(1.0, 1.0), Point2::new(2.0, 3.5)]],
        );
        let drawing = read_dxf(&text).unwrap();
        let shown: Vec<(bool, Vec<[f64; 2]>)> = drawing
            .curves
            .into_iter()
            .map(|c| match c.shape {
                DrawingShape::Polyline { points, .. } => (c.hidden, points),
                other => panic!("a polyline, not {other:?}"),
            })
            .collect();
        assert!(
            shown.contains(&(false, vec![[0.0, 0.0], [4.0, 0.0]])),
            "{shown:?}"
        );
        assert!(
            shown.contains(&(true, vec![[1.0, 1.0], [2.0, 3.5]])),
            "{shown:?}"
        );
    }
}
