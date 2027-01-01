//! The active bench's floating card: its declared widgets in a card over
//! the view beside the point it gives, drawn with a task panel's widgets
//! laid out compact, with OK and Cancel at the bottom. It is opaque and
//! above the bench's drawing. Automatic placement avoids geometry, labels
//! and other cards; dragging the title keeps a user-chosen position inside
//! the viewport. Enter is OK and Escape Cancel while the card has the keys;
//! both close through `UiCommand::CloseCard`, which the host answers with
//! the bench's `CardClose` and the undo step.
//!
//! A readout card (one with a `hint`, the values a tool draws with) is
//! drawn the same way with the hint in place of OK and Cancel; the keys
//! and the pointer stay with the bench. One card shows at a time: the
//! bench's readout only while it offers no other card.

use egui::{Area, Context, Key, Pos2, Rect, Vec2};
use ui_kit::tokens::*;
use ui_kit::widgets::{Card, Note, note_card, primary_button, secondary_button};

use super::host_ctx::{PanelWriteback, flush_ctx_logs, panel_ctx};
use crate::contract::HostCtxParams;
use crate::ui::ActiveWorkbench;

/// How far the card keeps from the point it is beside, logical pixels.
const GAP: f32 = 16.0;

/// About how large a card is before it has been drawn once.
const SIZE_GUESS: Vec2 = Vec2::new(240.0, 140.0);

/// The card's widest, logical pixels.
const MAX_WIDTH: f32 = 260.0;

/// What the bench draws on the view this frame, in physical pixels from
/// the viewport's corner: what the card keeps clear of.
#[derive(Clone, Copy)]
pub struct Drawn<'a> {
    pub lines: &'a [core_document::ScreenSpaceOverlay],
    pub marks: &'a [core_document::ScreenSpaceMark],
    pub labels: &'a [core_document::ScreenSpaceLabel],
}

/// A side of the point the card can stand on, in the order tried when
/// the drawing gives no reason to prefer one: x and y are -1, 0 or 1.
const SIDES: [(i8, i8); 8] = [
    (1, 1),
    (1, -1),
    (-1, 1),
    (-1, -1),
    (1, 0),
    (-1, 0),
    (0, 1),
    (0, -1),
];

/// How much better an automatic position must be before a card moves.
const STAY: f32 = 60.0;

/// A card on screen this frame: its id, whether its OK is held back, and
/// what its widgets left for the host.
pub struct Shown {
    pub id: String,
    pub refused: bool,
    /// A readout: no OK or Cancel, nothing for the host to keep.
    pub readout: bool,
    pub writeback: PanelWriteback,
    /// OK (true) or Cancel this frame, for after the writeback's requests.
    pub close: Option<bool>,
}

/// What the card keeps between frames: UI-local.
#[derive(Default)]
pub struct CardState {
    /// The card drawn last frame: a new id gives its field the keys.
    drawn: Option<String>,
    /// The widget inside the card that had the keys as last frame ended.
    focus: Option<egui::Id>,
    placement: CardPlacement,
}

/// Automatic placement follows the drawing; an explicit drag wins until
/// this card closes. The chosen position survives a temporarily small view.
#[derive(Clone, Default)]
pub(super) struct CardPlacement {
    manual: Option<Pos2>,
    grab_offset: Option<Vec2>,
    previous: Option<Rect>,
    anchor: Option<Pos2>,
}

pub(super) fn card_room(viewport: Rect) -> Rect {
    viewport.shrink2(Vec2::new(
        SPACE_2.min(viewport.width().max(0.0) / 4.0),
        SPACE_2.min(viewport.height().max(0.0) / 4.0),
    ))
}

fn constrained(pos: Pos2, size: Vec2, room: Rect) -> Rect {
    let size = size.min(room.size()).max(Vec2::ZERO);
    Rect::from_min_size(pos.clamp(room.min, (room.max - size).max(room.min)), size)
}

impl CardPlacement {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn place(
        &mut self,
        ctx: &Context,
        area_id: egui::Id,
        viewport: Rect,
        at: Pos2,
        drawn: Drawn<'_>,
        ppp: f32,
        guess: Vec2,
        follow: bool,
    ) -> Rect {
        let room = card_room(viewport);
        let size = ctx
            .memory(|m| m.area_rect(area_id))
            .map_or(guess, |r| r.size())
            .min(room.size());
        let previous = self.previous.map(|r| {
            let delta = if follow {
                self.anchor.map_or(Vec2::ZERO, |anchor| at - anchor)
            } else {
                Vec2::ZERO
            };
            constrained(r.min + delta, size, room)
        });
        let rect = if let Some(pos) = self.manual.filter(|_| !follow) {
            constrained(pos, size, room)
        } else {
            let furniture: Vec<Rect> = ctx.memory(|m| {
                m.areas()
                    .visible_layer_ids()
                    .into_iter()
                    .filter(|layer| layer.order == super::VIEW_LAYER && layer.id != area_id)
                    .filter_map(|layer| m.area_rect(layer.id))
                    .filter(|r| r.is_positive() && r.intersects(viewport))
                    .collect()
            });
            best_rect(
                at,
                size,
                room,
                drawn,
                &furniture,
                viewport.min,
                ppp,
                previous,
            )
        };
        self.previous = Some(rect);
        self.anchor = Some(at);
        rect
    }
}

/// Only this header takes a card drag; entries and numeric drags below it
/// keep their own pointer gestures.
pub(super) fn card_header(
    ui: &mut egui::Ui,
    id: egui::Id,
    title: &str,
    icon: Option<&str>,
    height: f32,
) -> egui::Response {
    let (_, rect) = ui.allocate_space(Vec2::new(ui.available_width(), height));
    let response = ui
        .interact(rect, id.with("drag"), egui::Sense::drag())
        .on_hover_cursor(egui::CursorIcon::Grab)
        .on_hover_text("Drag to move this card");
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    let grip = Pos2::new(rect.left() + SPACE_1, rect.center().y);
    for y in [-SPACE_1 / 2.0, SPACE_1 / 2.0] {
        painter.line_segment(
            [grip + Vec2::new(0.0, y), grip + Vec2::new(SPACE_2, y)],
            egui::Stroke::new(1.0, TEXT3),
        );
    }
    let mut left = rect.left() + SPACE_2 + 2.0 * SPACE_1;
    if let Some(texture) = icon.and_then(|name| ui_kit::icon::texture(ui.ctx(), name)) {
        painter.image(
            texture.id(),
            Rect::from_center_size(
                Pos2::new(left + FONT_SM / 2.0, rect.center().y),
                Vec2::splat(FONT_SM),
            ),
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            TEXT2,
        );
        left += FONT_SM + SPACE_1;
    }
    painter.text(
        Pos2::new(left, rect.center().y),
        egui::Align2::LEFT_CENTER,
        title,
        ui_kit::sans_medium(FONT_SM),
        TEXT1,
    );
    response
}

impl CardPlacement {
    pub(super) fn drag(&mut self, response: &egui::Response, rect: Rect, room: Rect) {
        if response.drag_started() {
            self.grab_offset = response
                .ctx
                .input(|i| i.pointer.press_origin())
                .map(|origin| origin - rect.min);
        }
        if response.dragged()
            && let (Some(pointer), Some(offset)) =
                (response.interact_pointer_pos(), self.grab_offset)
        {
            response.ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
            self.manual = Some(constrained(pointer - offset, rect.size(), room).min);
            response.ctx.request_repaint();
        }
    }
}

/// The card's rect of `size` on `side` of `at`, inside `room`.
fn placed(at: Pos2, size: Vec2, side: (i8, i8), room: Rect) -> Rect {
    let along = |s: i8, at: f32, len: f32| match s {
        1 => at + GAP,
        -1 => at - GAP - len,
        _ => at - len / 2.0,
    };
    let min = Pos2::new(along(side.0, at.x, size.x), along(side.1, at.y, size.y));
    constrained(min, size, room)
}

/// Length of segment `a`-`b` inside `rect`.
fn length_inside(rect: Rect, a: Pos2, b: Pos2) -> f32 {
    let d = b - a;
    let (mut t0, mut t1) = (0.0_f32, 1.0_f32);
    for (p, q) in [
        (-d.x, a.x - rect.min.x),
        (d.x, rect.max.x - a.x),
        (-d.y, a.y - rect.min.y),
        (d.y, rect.max.y - a.y),
    ] {
        if p == 0.0 {
            if q < 0.0 {
                return 0.0;
            }
        } else {
            let t = q / p;
            if p < 0.0 {
                t0 = t0.max(t);
            } else {
                t1 = t1.min(t);
            }
        }
    }
    if t1 > t0 { (t1 - t0) * d.length() } else { 0.0 }
}

fn label_rect(label: &core_document::ScreenSpaceLabel, origin: Pos2, ppp: f32) -> Rect {
    let size = label.size / ppp;
    let width = label
        .text
        .lines()
        .map(|l| l.chars().count())
        .max()
        .unwrap_or(0) as f32;
    let height = label.text.lines().count().max(1) as f32;
    Rect::from_center_size(
        origin + Vec2::from(label.pos) / ppp,
        Vec2::new(0.7 * size * width, 1.2 * size * height) + Vec2::splat(SPACE_2),
    )
}

/// How much of the bench's drawing `rect` would hide: the length of
/// strong lines under it, and its marks and labels, each label counted
/// as a long line since it is what the card most often edits.
fn hidden(rect: Rect, drawn: Drawn<'_>, origin: Pos2, ppp: f32) -> f32 {
    let at = |p: [f32; 2]| origin + Vec2::new(p[0], p[1]) / ppp;
    let lines: f32 = drawn
        .lines
        .iter()
        .filter(|l| l.alpha >= 0.3)
        .map(|l| length_inside(rect, at(l.start), at(l.end)) * l.alpha)
        .sum();
    let marks = drawn
        .marks
        .iter()
        .filter(|m| rect.contains(at(m.pos)))
        .count() as f32;
    let labels = drawn
        .labels
        .iter()
        .filter(|label| rect.intersects(label_rect(label, origin, ppp)))
        .count() as f32;
    lines + 20.0 * marks + 120.0 * labels
}

/// Try the point's sides, the view's corners, and lanes beside cards and
/// dimension labels. A crowded view still gets the least-obstructed fit.
#[allow(clippy::too_many_arguments)]
fn best_rect(
    at: Pos2,
    size: Vec2,
    room: Rect,
    drawn: Drawn<'_>,
    furniture: &[Rect],
    origin: Pos2,
    ppp: f32,
    previous: Option<Rect>,
) -> Rect {
    let ppp = ppp.max(0.1);
    let mut best = constrained(at + Vec2::splat(GAP), size, room);
    let mut cost = (true, f32::INFINITY);
    let mut consider = |pos: Pos2| {
        let rect = constrained(pos, size, room);
        let covered: f32 = furniture
            .iter()
            .map(|f| f.expand(SPACE_1).intersect(rect))
            .filter(|r| r.is_positive())
            .map(|r| r.area())
            .sum();
        let moved = previous.map_or(0.0, |p| {
            if p.min.distance(rect.min) < 1.0 {
                0.0
            } else {
                STAY
            }
        });
        let distance = (at - rect.clamp(at)).length();
        let candidate = (
            rect.expand(GAP / 2.0).contains(at),
            hidden(rect, drawn, origin, ppp) + covered + 0.05 * distance + moved,
        );
        if (!candidate.0 && cost.0) || (candidate.0 == cost.0 && candidate.1 < cost.1) {
            best = rect;
            cost = candidate;
        }
    };
    if let Some(previous) = previous {
        consider(previous.min);
    }
    for side in SIDES {
        consider(placed(at, size, side, room).min);
    }
    for corner in [room.min, room.right_top(), room.left_bottom(), room.max] {
        consider(Pos2::new(
            if corner.x == room.min.x {
                corner.x
            } else {
                corner.x - size.x
            },
            if corner.y == room.min.y {
                corner.y
            } else {
                corner.y - size.y
            },
        ));
    }
    for obstacle in furniture.iter().copied().chain(
        drawn
            .labels
            .iter()
            .map(|label| label_rect(label, origin, ppp)),
    ) {
        let obstacle = obstacle.expand(SPACE_2);
        for x in [obstacle.left() - size.x, obstacle.right()] {
            for y in [
                at.y - size.y / 2.0,
                obstacle.top(),
                obstacle.bottom() - size.y,
            ] {
                consider(Pos2::new(x, y));
            }
        }
        for y in [obstacle.top() - size.y, obstacle.bottom()] {
            for x in [
                at.x - size.x / 2.0,
                obstacle.left(),
                obstacle.right() - size.x,
            ] {
                consider(Pos2::new(x, y));
            }
        }
    }
    best
}

/// Draw the active bench's card in `viewport` (logical), if it has one,
/// else its `readout` card, if it has that.
#[allow(clippy::too_many_arguments)]
pub fn draw(
    ctx: &Context,
    viewport: Rect,
    drawn: Drawn<'_>,
    state: &mut CardState,
    readout: Option<&bench_api::FloatingCard>,
    active_workbench: &ActiveWorkbench,
    document: &mut core_document::Document,
    registry: &mut core_document::DocumentService,
    host: &HostCtxParams,
    active_document_object: Option<core_document::FeatureId>,
) -> Option<Shown> {
    if !viewport.is_positive() {
        return None;
    }
    let wb = registry.workbench_mut(&active_workbench.0).ok()?;
    let mut pctx = panel_ctx(document, host, active_document_object);
    let Some(card) = wb.floating_card(&pctx).or_else(|| readout.cloned()) else {
        *state = CardState::default();
        return None;
    };
    let reads = card.hint.is_some();
    let ppp = host.pixels_per_point.max(0.1);
    let point = card
        .at
        .and_then(|at| pctx.world_to_viewport(at))
        .map(|(x, y)| [x, y])
        .or(card.screen);
    let at = point.map_or(viewport.center(), |[x, y]| {
        viewport.min + Vec2::new(x, y) / ppp
    });
    let fresh = state.drawn.as_deref() != Some(card.id.as_str());
    if fresh {
        state.placement = CardPlacement::default();
    }
    let area_id = egui::Id::new(("floating_card", &card.id));
    let room = card_room(viewport);
    let rect = state
        .placement
        .place(ctx, area_id, viewport, at, drawn, ppp, SIZE_GUESS, reads);
    let padding = SPACE_2.min(room.width() / 4.0).min(room.height() / 4.0);
    let content = (room.size() - Vec2::splat(2.0 * (padding + 1.0))).max(Vec2::ZERO);
    let header_height = (FONT_SM + SPACE_2).min(content.y);
    let focus_before = ctx.memory(|m| m.focused());
    // The card has the keys when nothing else does, or one of its fields
    // did as the last frame ended.
    let keys = !reads && (focus_before.is_none() || (!fresh && focus_before == state.focus));
    let panel_id = egui::Id::new(("floating_card", &active_workbench.0, &card.id));
    let refused = card.refusal.is_some();
    let ok_label = if card.ok.is_empty() { "OK" } else { &card.ok };
    let mut out = None;
    let mut ok = false;
    let mut cancel = false;
    let area = Area::new(area_id)
        .order(super::VIEW_LAYER)
        .interactable(!reads)
        .movable(false)
        .fixed_pos(rect.min)
        .constrain_to(room)
        .show(ctx, |ui| {
            // Opaque: the drawing it stands over never shows through.
            Card::floating()
                .fill(BG1)
                .border(BORDER_STRONG)
                .padding(padding)
                .show(ui, |ui| {
                    ui.set_width(MAX_WIDTH.min(content.x));
                    ui.set_clip_rect(ui.clip_rect().intersect(room));
                    ui.spacing_mut().item_spacing.y = SPACE_1;
                    if !reads {
                        let handle = card_header(
                            ui,
                            area_id,
                            &card.title,
                            card.icon.as_deref(),
                            header_height,
                        );
                        state.placement.drag(&handle, rect, room);
                    } else if !card.title.is_empty() {
                        ui.label(
                            egui::RichText::new(&card.title)
                                .font(ui_kit::sans_medium(FONT_SM))
                                .color(TEXT1),
                        );
                    }
                    let heading = if !reads || !card.title.is_empty() {
                        header_height + SPACE_1
                    } else {
                        0.0
                    };
                    egui::ScrollArea::both()
                        .id_salt(area_id.with("body"))
                        .max_width(content.x.min(MAX_WIDTH))
                        .max_height((content.y - heading).max(0.0))
                        .min_scrolled_width(0.0)
                        .min_scrolled_height(0.0)
                        .show(ui, |ui| {
                            let shown = bench_panel::show_card(
                                ui,
                                panel_id,
                                &card.widgets,
                                Some(&*pctx.document),
                            );
                            if fresh
                                && !reads
                                && let Some(field) = &card.focus
                            {
                                bench_panel::focus_entry(ui, panel_id, &card.widgets, field);
                            }
                            out = Some(shown);
                            if let Some(why) = &card.refusal {
                                note_card(ui, Note::Warning, None, why);
                            }
                            match &card.hint {
                                Some(hint) => {
                                    ui.label(
                                        egui::RichText::new(hint)
                                            .font(ui_kit::sans(FONT_XXS))
                                            .color(TEXT3),
                                    );
                                }
                                None => {
                                    ui.add_space(SPACE_1);
                                    ui.horizontal_wrapped(|ui| {
                                        ok = ui
                                            .add_enabled_ui(!refused, |ui| {
                                                primary_button(ui, ok_label)
                                            })
                                            .inner
                                            .clicked();
                                        if !card.ok_only {
                                            cancel = secondary_button(ui, "Cancel").clicked();
                                        }
                                    });
                                }
                            }
                        });
                });
        });
    // Above the view's other furniture on its layer, whichever was last
    // brought forward; the bench's drawing is on the layer below.
    ctx.move_to_top(area.response.layer_id);
    let (enter, escape) = ctx.input(|i| (i.key_pressed(Key::Enter), i.key_pressed(Key::Escape)));
    if let Some(out) = out {
        let by_formula = out.write_formulas(&mut pctx);
        for event in out.events_besides(&by_formula) {
            wb.card_event(&mut pctx, event);
        }
    }
    // Escape is Cancel, or OK on a card with no Cancel unless OK is
    // held back.
    let escaped = keys && escape;
    let close = if cancel || (escaped && (!card.ok_only || refused)) {
        Some(false)
    } else if escaped {
        Some(true)
    } else {
        (!refused && (ok || (keys && enter))).then_some(true)
    };
    state.drawn = Some(card.id.clone());
    // Whether the widget with the keys lies in the card.
    let card_rect = area.response.rect;
    state.focus = ctx.memory(|m| m.focused()).filter(|id| {
        ctx.read_response(*id)
            .is_some_and(|r| card_rect.contains_rect(r.rect))
    });
    let writeback = PanelWriteback::take(&mut pctx, active_document_object);
    flush_ctx_logs(&mut pctx);
    Some(Shown {
        id: card.id,
        refused,
        readout: reads,
        writeback,
        close,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use core_document::{
        BenchBuild, BenchCommands, BenchFeatures, BenchOutput, BenchPanels, BenchParameters,
        BenchTools, Workbench, WorkbenchContext,
    };

    /// A bench offering `card`, if any, as its floating card.
    struct Bench {
        id: &'static str,
        card: Option<bench_api::FloatingCard>,
    }

    impl Workbench for Bench {
        fn descriptor(&self) -> core_document::WorkbenchDescriptor {
            core_document::WorkbenchDescriptor::new(self.id, self.id, "")
        }

        fn configure(&self, _context: &mut WorkbenchContext) {}
    }

    impl BenchFeatures for Bench {}

    impl BenchTools for Bench {}

    impl BenchPanels for Bench {
        fn floating_card(
            &mut self,
            _ctx: &core_document::WorkbenchRuntimeContext,
        ) -> Option<bench_api::FloatingCard> {
            self.card.clone()
        }
    }

    impl BenchBuild for Bench {}

    impl BenchParameters for Bench {}

    impl BenchOutput for Bench {}

    impl BenchCommands for Bench {}

    fn value(id: &str) -> bench_api::Widget {
        bench_api::Quantity {
            id: id.into(),
            label: id.into(),
            shown: Some("1.00".into()),
            held: Some(false),
            ..Default::default()
        }
        .into()
    }

    /// One card shows at a time: a bench's card puts its readout away,
    /// and the readout, shown alone, keeps no keys (Enter closes nothing).
    #[test]
    fn two_cards_never_show_at_once() {
        let edit = bench_api::FloatingCard {
            id: "edit".into(),
            title: "Size".into(),
            screen: Some([300.0, 200.0]),
            widgets: vec![value("w")],
            ..Default::default()
        };
        let readout = bench_api::FloatingCard {
            id: "readout".into(),
            screen: Some([100.0, 100.0]),
            widgets: vec![value("x"), value("y")],
            hint: Some("Tab next · Enter places it".into()),
            ..Default::default()
        };
        let mut registry = core_document::DocumentService::default();
        for (id, card) in [("wb.carded", Some(edit)), ("wb.plain", None)] {
            registry
                .register_workbench(Box::new(Bench { id, card }))
                .unwrap();
        }
        let viewport = Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0));
        let enter = egui::Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        };
        for (bench, want, reads) in [("wb.carded", "edit", false), ("wb.plain", "readout", true)] {
            let ctx = Context::default();
            ui_kit::theme::apply_theme(&ctx);
            let mut document = core_document::Document::new("t");
            let mut state = CardState::default();
            let active = ActiveWorkbench(core_document::WorkbenchId::from(bench));
            let mut last = None;
            // Areas show from their second frame; Enter comes on the third.
            for frame in 0..3 {
                let input = egui::RawInput {
                    screen_rect: Some(viewport),
                    events: if frame == 2 {
                        vec![enter.clone()]
                    } else {
                        vec![]
                    },
                    ..Default::default()
                };
                let mut output = ctx.run_ui(input, |ui| {
                    last = draw(
                        ui.ctx(),
                        viewport,
                        Drawn {
                            lines: &[],
                            marks: &[],
                            labels: &[],
                        },
                        &mut state,
                        Some(&readout),
                        &active,
                        &mut document,
                        &mut registry,
                        &HostCtxParams::default(),
                        None,
                    );
                });
                output.textures_delta.clear();
            }
            let shown = last.expect("a card");
            assert_eq!((shown.id.as_str(), shown.readout), (want, reads));
            let cards: Vec<egui::Id> = ctx.memory(|m| {
                m.areas()
                    .visible_layer_ids()
                    .into_iter()
                    .filter(|layer| layer.order == super::super::VIEW_LAYER)
                    .map(|layer| layer.id)
                    .collect()
            });
            assert_eq!(cards, [egui::Id::new(("floating_card", want))], "{bench}");
            assert_eq!(shown.close, (!reads).then_some(true), "Enter on {want}");
        }
    }

    /// Escape is a card's Cancel, and OK on a card with no Cancel, which
    /// draws OK alone; refused, even that card is dropped.
    #[test]
    fn escape_is_ok_on_a_card_with_no_cancel() {
        let viewport = Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0));
        let escape = egui::Event::Key {
            key: Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        };
        for (ok_only, refused, want) in [
            (false, false, Some(false)),
            (true, false, Some(true)),
            (true, true, Some(false)),
        ] {
            let card = bench_api::FloatingCard {
                id: "edit".into(),
                title: "Wall".into(),
                screen: Some([300.0, 200.0]),
                widgets: vec![value("w")],
                ok_only,
                refusal: refused.then(|| "Enter a wall greater than zero".into()),
                ..Default::default()
            };
            let mut registry = core_document::DocumentService::default();
            registry
                .register_workbench(Box::new(Bench {
                    id: "wb.carded",
                    card: Some(card),
                }))
                .unwrap();
            let ctx = Context::default();
            ui_kit::theme::apply_theme(&ctx);
            let mut document = core_document::Document::new("t");
            let mut state = CardState::default();
            let active = ActiveWorkbench(core_document::WorkbenchId::from("wb.carded"));
            let mut last = None;
            for frame in 0..3 {
                let input = egui::RawInput {
                    screen_rect: Some(viewport),
                    events: if frame == 2 {
                        vec![escape.clone()]
                    } else {
                        vec![]
                    },
                    ..Default::default()
                };
                let mut output = ctx.run_ui(input, |ui| {
                    last = draw(
                        ui.ctx(),
                        viewport,
                        Drawn {
                            lines: &[],
                            marks: &[],
                            labels: &[],
                        },
                        &mut state,
                        None,
                        &active,
                        &mut document,
                        &mut registry,
                        &HostCtxParams::default(),
                        None,
                    );
                });
                output.textures_delta.clear();
            }
            let shown = last.expect("the card");
            assert_eq!(shown.close, want, "ok_only {ok_only}, refused {refused}");
        }
    }

    fn line(start: [f32; 2], end: [f32; 2]) -> core_document::ScreenSpaceOverlay {
        core_document::ScreenSpaceOverlay {
            start,
            end,
            color: [1.0; 3],
            thickness: 1.0,
            alpha: 1.0,
            dash: None,
            dash_offset: 0.0,
        }
    }

    /// The card takes the side of its point where nothing is drawn, stays
    /// in the view, and never covers the point, even in a corner.
    #[test]
    fn a_card_stands_clear_of_the_drawing_and_its_point() {
        let room = Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0));
        let size = Vec2::new(200.0, 120.0);
        // A box below and to the right of the point, as a dimension's
        // label above the rectangle it measures.
        let lines = [
            line([400.0, 320.0], [700.0, 320.0]),
            line([700.0, 320.0], [700.0, 500.0]),
            line([700.0, 500.0], [400.0, 500.0]),
            line([400.0, 500.0], [400.0, 320.0]),
            line([450.0, 360.0], [650.0, 460.0]),
        ];
        let drawn = Drawn {
            lines: &lines,
            marks: &[],
            labels: &[],
        };
        let at = Pos2::new(550.0, 300.0);
        let rect = best_rect(at, size, room, drawn, &[], Pos2::ZERO, 1.0, None);
        assert_eq!(hidden(rect, drawn, Pos2::ZERO, 1.0), 0.0);
        for at in [
            Pos2::new(795.0, 595.0),
            Pos2::new(5.0, 5.0),
            Pos2::new(400.0, 300.0),
        ] {
            let empty = Drawn {
                lines: &[],
                marks: &[],
                labels: &[],
            };
            let rect = best_rect(at, size, room, empty, &[], Pos2::ZERO, 1.0, None);
            assert!(room.contains_rect(rect) && !rect.contains(at), "{at:?}");
        }
        // When no side can clear the point, the card still fits the view.
        let cramped = Rect::from_min_size(Pos2::new(20.0, 30.0), Vec2::new(100.0, 70.0));
        let rect = best_rect(
            cramped.center(),
            size,
            cramped,
            Drawn {
                lines: &[],
                marks: &[],
                labels: &[],
            },
            &[],
            cramped.min,
            1.0,
            None,
        );
        assert!(cramped.contains_rect(rect));
        assert_eq!(rect.size(), cramped.size());
    }

    #[test]
    fn crowded_anchor_uses_free_space_beyond_its_eight_sides() {
        let room = Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0));
        let furniture = [
            Rect::from_min_max(Pos2::ZERO, Pos2::new(400.0, 600.0)),
            Rect::from_min_max(Pos2::new(400.0, 300.0), room.max),
        ];
        // Physical label coordinates with a nonzero viewport origin at 2x scale.
        let labels = [core_document::ScreenSpaceLabel::new(
            [840.0, 320.0],
            "100 mm",
            [1.0; 3],
            40.0,
        )];
        let drawn = Drawn {
            lines: &[],
            marks: &[],
            labels: &labels,
        };
        let rect = best_rect(
            Pos2::new(400.0, 300.0),
            Vec2::new(200.0, 120.0),
            room,
            drawn,
            &furniture,
            Pos2::new(80.0, 40.0),
            2.0,
            None,
        );
        assert!(room.contains_rect(rect));
        for obstacle in furniture {
            assert!(!rect.intersect(obstacle).is_positive(), "{rect:?}");
        }
        assert_eq!(hidden(rect, drawn, Pos2::new(80.0, 40.0), 2.0), 0.0);
        assert!(!rect.expand(GAP / 2.0).contains(Pos2::new(400.0, 300.0)));
    }

    #[test]
    fn readout_keeps_following_the_pointer_after_settling() {
        let ctx = Context::default();
        ui_kit::theme::apply_theme(&ctx);
        let viewport = Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0));
        let mut registry = core_document::DocumentService::default();
        registry
            .register_workbench(Box::new(Bench {
                id: "wb.plain",
                card: None,
            }))
            .unwrap();
        let mut document = core_document::Document::new("t");
        let mut state = CardState::default();
        let mut card = bench_api::FloatingCard {
            id: "readout".into(),
            screen: Some([200.0, 150.0]),
            widgets: vec![value("x")],
            hint: Some("Click to place".into()),
            ..Default::default()
        };
        let mut before = None;
        for frame in 0..5 {
            if frame == 4 {
                card.screen = Some([360.0, 230.0]);
            }
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(viewport),
                    ..Default::default()
                },
                |ui| {
                    draw(
                        ui.ctx(),
                        viewport,
                        Drawn {
                            lines: &[],
                            marks: &[],
                            labels: &[],
                        },
                        &mut state,
                        Some(&card),
                        &ActiveWorkbench(core_document::WorkbenchId::from("wb.plain")),
                        &mut document,
                        &mut registry,
                        &HostCtxParams::default(),
                        None,
                    );
                },
            );
            output.textures_delta.clear();
            let rect = ctx
                .memory(|m| m.area_rect(egui::Id::new(("floating_card", "readout"))))
                .unwrap();
            if frame == 3 {
                before = Some(rect.min);
            } else if frame == 4 {
                let delta = rect.min - before.unwrap();
                assert!((delta - Vec2::new(160.0, 80.0)).length() < 1.0, "{delta:?}");
                assert!(viewport.contains_rect(rect));
            }
        }
    }
}
