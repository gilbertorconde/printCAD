//! Project dimensions into the pane that owns each endpoint.
use core_document::{
    BodyId, Document, Unit,
    expr::{Quantity, mm_per},
};
use render_wgpu::{BodySubmission, HighlightState};
use uuid::Uuid;

use super::{MeasureChain, Reading, picks::Origin, smart};
use crate::{
    PrintCadApp,
    contract::{MeasureBar, MeasureDimension, MeasureEntry, MeasureMode as Mode, MeasureRow},
};

fn formatted(q: Quantity, unit: Unit, precision: usize) -> String {
    let value = q.value / mm_per(unit).powi(i32::from(q.dim.length));
    format!(
        "{value:.precision$} {}",
        q.dim.unit_text(unit.short_label())
    )
}

fn notice(
    chain: &MeasureChain,
    mode: Mode,
    rows: &[MeasureRow],
    doc: &Document,
    bed: [f32; 3],
) -> String {
    if chain.picks.is_empty() {
        return String::new();
    }
    if mode != Mode::Auto
        && let Some(Err(e)) = &chain.report
    {
        return e.clone();
    }
    if let Some(Ok(report)) = &chain.report {
        return report.status.clone();
    }
    if let Some(gap) = &chain.gap {
        match &gap.found {
            None => return "Finding closest points…".into(),
            Some(Err(e)) => return format!("Minimum unavailable: {e}"),
            _ => {}
        }
    }
    if mode == Mode::Bounds
        && let Some([lo, hi]) = chain.bounds(doc)
    {
        return if (0..3).all(|i| hi[i] - lo[i] <= bed[i]) {
            "Fits build volume in this orientation"
        } else {
            "Exceeds build volume in this orientation"
        }
        .into();
    }
    if mode == Mode::Clearance && chain.pair.is_none() {
        return "Pick a second body".into();
    }
    if rows.is_empty() {
        return match mode {
            Mode::Diameter => "Pick a circle or round face",
            Mode::Angle => "Pick two directions or three points",
            Mode::Path => "Pick edges or two or more points",
            Mode::Area => "Pick a face or a closed, planar boundary",
            Mode::Bounds => "Pick a body",
            Mode::Thickness | Mode::Clearance => "Measuring…",
            _ => "Pick another element",
        }
        .into();
    }
    if chain
        .picks
        .iter()
        .any(|p| p.source.as_ref().is_some_and(|s| s.mesh_area))
    {
        return "Area from selected mesh triangles".into();
    }
    String::new()
}

impl PrintCadApp {
    pub(crate) fn measure_view(&self) -> (Option<MeasureBar>, Vec<MeasureDimension>) {
        let tools = &self.session.tools;
        let book = &tools.measurements;
        if tools.measure.is_none() && (!book.pins_visible || book.history.is_empty()) {
            return (None, Vec::new());
        }
        let doc = &self.session.document;
        let unit = self.measure_unit();
        let camera = &self.session.view.camera;
        let scale = self.pixels_per_point();
        let vp = camera.viewport_info();
        let vp = (vp.0 as u32, vp.1 as u32, vp.2, vp.3);
        let side = self.side_pane_view(vp);
        let project = |body: Option<BodyId>, point: [f32; 3]| {
            let (x, y) = if let (Some(side), Some(id)) = (&side, body)
                && side.bodies.contains(&id.0)
            {
                let (x, y) = core_document::runtime::world_to_viewport(side.view_proj, vp, point)?;
                (x + side.offset.0, y + side.offset.1)
            } else {
                camera.world_to_viewport(point.into())?
            };
            Some([x / scale, y / scale])
        };
        let mut dims = Vec::new();
        let mut draw = |chain: &MeasureChain,
                        mode: Mode,
                        rows: &[MeasureRow],
                        id: u64,
                        offset: [f32; 2],
                        preview: bool| {
            let Some(last) = chain.last() else { return };
            let first = chain.pair.map_or(last, |[i, _]| &chain.picks[i]);
            let label = |r: &MeasureRow| formatted(r.quantity, unit, book.precision);
            let mut push = |ends: [[f32; 3]; 2],
                            owners: [Option<BodyId>; 2],
                            r: &MeasureRow,
                            slot: u64,
                            offset| {
                if let (Some(a), Some(b)) =
                    (project(owners[0], ends[0]), project(owners[1], ends[1]))
                {
                    dims.push(MeasureDimension {
                        id: slot,
                        ends: [a, b],
                        offset,
                        label: label(r),
                        preview,
                        highlighted: book.highlight == Some(slot),
                    });
                }
            };
            if mode == Mode::Bounds
                && let Some([lo, hi]) = chain.bounds(doc)
            {
                for (i, r) in rows.iter().enumerate().take(3) {
                    let mut end = lo;
                    end[i] = hi[i];
                    let slot = id | ((i as u64) << 62);
                    let delta = book
                        .axis_offset(slot)
                        .unwrap_or([offset, [36., 12.], [-50., 6.]][i]);
                    push([lo, end], [last.body(); 2], r, slot, delta);
                }
            } else if let Some(r) = rows.first() {
                let ends = match &chain.report {
                    Some(Ok(report)) => report.ends,
                    _ => smart::anchors(chain, &r.label),
                };
                let owners = if mode == Mode::Thickness || r.label.contains(" · ") {
                    [chain.row_pick(&r.label).and_then(|(pick, _)| pick.body()); 2]
                } else {
                    [first.body(), last.body()]
                };
                push(ends, owners, r, id, offset);
            }
        };
        let mut history = Vec::new();
        for saved in book.history.iter().rev() {
            let visible = saved.pinned && book.pins_visible && book.active != Some(saved.id);
            if !visible && tools.measure.is_none() {
                continue;
            }
            let rows = saved.rows.get_or_init(|| {
                if saved.stale {
                    Vec::new()
                } else {
                    saved.chain.rows(saved.mode, doc)
                }
            });
            if visible {
                draw(
                    &saved.chain,
                    saved.mode,
                    rows,
                    saved.id,
                    saved.offset,
                    false,
                );
            }
            if tools.measure.is_some() {
                let title = rows.first().map(|r| r.label.clone()).unwrap_or_else(|| {
                    format!("{:?} · {} picks", saved.mode, saved.chain.picks.len())
                });
                history.push(MeasureEntry {
                    id: saved.id,
                    title,
                    value: rows.first().map(|r| r.quantity),
                    pinned: saved.pinned,
                    stale: saved.stale,
                    repaired: saved.before_repair.is_some(),
                });
            }
        }
        let bar = tools.measure.as_ref().map(|active| {
            let preview = book.preview().is_some();
            let chain = book.preview().unwrap_or(active);
            let mut rows = chain.rows(book.mode, doc);
            draw(chain, book.mode, &rows, 0, book.offset, preview);
            if !preview {
                for r in &mut rows {
                    r.referenceable = chain.reference_kind(&r.label).is_some();
                }
            }
            let snap = chain
                .last()
                .and_then(|p| p.source.as_ref())
                .map(|s| {
                    s.snap.label().unwrap_or(match s.origin {
                        Origin::Edge(_) => "Edge",
                        Origin::Face(_) => "Face",
                    })
                })
                .unwrap_or("");
            let notice = if let Some(message) = book.map_message() {
                message.into()
            } else if !book.notice.is_empty() && (!preview || book.repairing().is_some()) {
                book.notice.clone()
            } else {
                notice(
                    chain,
                    book.mode,
                    &rows,
                    doc,
                    self.user_settings.printing.active.bed_mm,
                )
            };
            MeasureBar {
                repairing: book.repairing(),
                unit: doc.measure_unit(),
                document_unit: doc.display_unit(),
                labels: chain.labels(doc),
                pair: chain
                    .pair
                    .map(|pair| pair.map(|i| (i, chain.picks[i].pick.describe(unit).join(" · ")))),
                mode: book.mode,
                precision: book.precision,
                heatmap: book.heatmap,
                threshold_mm: book.threshold,
                rows,
                notice,
                preview,
                snap: snap.into(),
                history,
                pins_visible: book.pins_visible,
                can_send: !preview
                    && self
                        .gfx
                        .as_ref()
                        .is_some_and(|g| g.ui_layer.can_send_measure()),
            }
        });
        (bar, dims)
    }

    pub(crate) fn measure_paints(
        &self,
        submissions: &mut Vec<BodySubmission>,
        owners: &mut Vec<(Uuid, Uuid)>,
    ) {
        let tools = &self.session.tools;
        let book = &tools.measurements;
        let linked = book.highlight.map(|id| id & ((1 << 62) - 1));
        let mut paint = |p: &Reading, preview: bool, bright: bool| {
            let Some(s) = &p.source else { return };
            if !self
                .session
                .document
                .imported_body_effective_visible(s.body)
                || owners.iter().any(|(id, _)| *id == s.paint_id)
            {
                return;
            }
            let [r, g, b, _] = if preview {
                ui_kit::tokens::WARNING
            } else {
                ui_kit::tokens::ACCENT
            }
            .to_normalized_gamma_f32();
            let edge = matches!(s.origin, Origin::Edge(_));
            owners.push((s.paint_id, s.body.0));
            submissions.push(BodySubmission {
                id: s.paint_id,
                mesh: s.paint.clone(),
                revision: 0,
                color: [r, g, b],
                opacity: if edge {
                    1.
                } else if bright {
                    0.65
                } else {
                    0.32
                },
                highlight: HighlightState::None,
                is_wireframe: false,
                pickable: false,
                on_top: false,
                edge_color: None,
                front_only: false,
                vertex_colors: false,
                instance: None,
                scalar: None,
                section: Default::default(),
            });
        };
        if let Some(id) = linked
            && id != 0
            && let Some(saved) = book.history.iter().find(|s| s.id == id && !s.stale)
        {
            for p in &saved.chain.picks {
                paint(p, false, true)
            }
        }
        if let Some(chain) = &tools.measure {
            for (i, p) in chain.picks.iter().enumerate() {
                paint(
                    p,
                    false,
                    linked == Some(0) && chain.pair.is_none_or(|pair| pair.contains(&i)),
                );
            }
            if let Some(p) = book.preview().and_then(MeasureChain::last) {
                paint(p, true, true)
            }
        }
    }
}
