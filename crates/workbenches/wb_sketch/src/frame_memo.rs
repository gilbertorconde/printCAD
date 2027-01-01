//! What one frame's hooks read of the edited sketch, worked out once and
//! shared by every hook that asks while nothing it was worked out from has
//! changed: the sketch read from the document, the overlays, the
//! constraint glyphs and where a click at the pointer lands.
//!
//! The sketch read holds while the document's content stamp, the edited
//! sketch and a label's drag stay, across frames: the stamp moves with
//! everything the document derives (a solved formula, a projection
//! followed). The rest holds while the tab state's stamp and the content
//! stamp stay; the overlays, glyphs and landing also need the same
//! settings and the same view. Any mutable borrow of the tab state takes
//! a fresh stamp ([`Stamped`]), and `on_frame` takes one every frame, so
//! those never outlive the frame they were made in.
//!
//! What draws the most is kept across frames instead, keyed by exactly
//! what it reads: the drawn sketch's content ([`ContentKey`], numbered by
//! comparing each sketch shown with the last), the view ([`ViewKey`]) and
//! the values of the tab state it takes ([`BaseKey`], [`GlyphKey`]). The
//! elements, axes and loose ends hold while the pointer moves; the
//! constraint glyphs hold while the pointer moves and the view and the
//! sketch stay.

use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use core_document::WorkbenchRuntimeContext;

use crate::{SketchFeature, SketchOptions, overlay::Overlays, relations::Relations};

static STAMPS: AtomicU64 = AtomicU64::new(1);

fn fresh_stamp() -> u64 {
    STAMPS.fetch_add(1, Ordering::Relaxed)
}

/// A value whose every mutable borrow takes a stamp no other borrow has
/// had, so what was worked out from it can tell whether it may have
/// changed since.
pub(crate) struct Stamped<T> {
    value: T,
    stamp: u64,
}

impl<T: Default> Default for Stamped<T> {
    fn default() -> Self {
        Self {
            value: T::default(),
            stamp: fresh_stamp(),
        }
    }
}

impl<T> From<T> for Stamped<T> {
    fn from(value: T) -> Self {
        Self {
            value,
            stamp: fresh_stamp(),
        }
    }
}

impl<T> Stamped<T> {
    pub(crate) fn stamp(&self) -> u64 {
        self.stamp
    }
}

impl<T> std::ops::Deref for Stamped<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.value
    }
}

impl<T> std::ops::DerefMut for Stamped<T> {
    fn deref_mut(&mut self) -> &mut T {
        self.stamp = fresh_stamp();
        &mut self.value
    }
}

/// What a frame's reads of the tab state and the document depend on.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct SketchKey {
    tab: u64,
    content: (u64, u64, u64),
}

impl SketchKey {
    pub(crate) fn of(tab: u64, ctx: &WorkbenchRuntimeContext) -> Self {
        Self {
            tab,
            content: ctx.document.content_stamp(),
        }
    }
}

/// What the edited sketch as read from the document depends on: the
/// document's content, which sketch, and where a dragged label is.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct ActiveKey {
    content: (u64, u64, u64),
    sketch: Option<core_document::FeatureId>,
    label: Option<(uuid::Uuid, [f64; 2])>,
}

impl ActiveKey {
    pub(crate) fn of(
        ctx: &WorkbenchRuntimeContext,
        sketch: Option<core_document::FeatureId>,
        label: Option<(uuid::Uuid, [f64; 2])>,
    ) -> Self {
        Self {
            content: ctx.document.content_stamp(),
            sketch,
            label,
        }
    }

    /// The key with no label held: what nothing of a label's place
    /// depends on.
    pub(crate) fn without_label(self) -> Self {
        Self {
            label: None,
            ..self
        }
    }
}

/// What the overlays and glyphs depend on beyond the sketch: the settings
/// and everything of the view and the pointer a hook's context carries.
#[derive(Clone, PartialEq)]
pub(crate) struct DrawKey {
    sketch: SketchKey,
    options: SketchOptions,
    camera: ([f32; 3], [f32; 3]),
    viewport: (u32, u32, u32, u32),
    pixels_per_point: f32,
    view_proj: Option<[[f32; 4]; 4]>,
    side_pane: Option<core_document::SidePaneView>,
    cursor: Option<(f32, f32)>,
    keys: (bool, bool, bool),
    palette: core_document::SketchPalette,
    kernel: Option<usize>,
    active: Option<core_document::FeatureId>,
    active_plane: Option<kernel_api::ProfilePlane>,
    selected_body: Option<uuid::Uuid>,
    selected_face: Option<core_document::FaceRef>,
    selected_edges: Vec<core_document::EdgeRef>,
    hovered_point: Option<[f32; 3]>,
    hovered_face: Option<core_document::FaceRef>,
    hovered_edge: Option<core_document::EdgeRef>,
    hovered_vertex: Option<core_document::VertexRef>,
    hovered_base_plane: Option<core_document::BasePlane>,
    undo_entry: Option<core_document::history::JournalEntryId>,
}

impl DrawKey {
    pub(crate) fn of(
        sketch: SketchKey,
        options: SketchOptions,
        ctx: &WorkbenchRuntimeContext,
    ) -> Self {
        Self {
            sketch,
            options,
            camera: (ctx.camera_position, ctx.camera_target),
            viewport: ctx.viewport,
            pixels_per_point: ctx.pixels_per_point,
            view_proj: ctx.view_proj,
            side_pane: ctx.side_pane.clone(),
            cursor: ctx.cursor_viewport_pos,
            keys: (ctx.ctrl_down, ctx.shift_down, ctx.alt_down),
            palette: ctx.sketch_palette,
            kernel: ctx
                .kernel
                .map(|k| std::ptr::from_ref(k).cast::<()>() as usize),
            active: ctx.active_document_object,
            active_plane: ctx.active_object_plane,
            selected_body: ctx.selected_body_id,
            selected_face: ctx.selected_face,
            selected_edges: ctx.selected_edges.clone(),
            hovered_point: ctx.hovered_world_pos,
            hovered_face: ctx.hovered_face,
            hovered_edge: ctx.hovered_edge,
            hovered_vertex: ctx.hovered_vertex,
            hovered_base_plane: ctx.hovered_base_plane,
            undo_entry: ctx.undo_entry,
        }
    }
}

/// What a drawn sketch holds, as numbers: `shape` the same while the
/// sketch and its plane stay but for where its labels sit, `labels` the
/// same while those stay too.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct ContentKey {
    pub shape: u64,
    pub labels: u64,
}

/// Numbers each sketch drawn by comparing it with the last two: a
/// sketch equal to one of them keeps its numbers. Two, as an open card's
/// draft is drawn while the panel reads the stored sketch.
#[derive(Default)]
struct Contents(RefCell<Vec<(Arc<SketchFeature>, ContentKey)>>);

impl Contents {
    fn of(&self, feature: &Arc<SketchFeature>) -> ContentKey {
        let mut kept = self.0.borrow_mut();
        if let Some((_, key)) = kept.iter().find(|(f, _)| Arc::ptr_eq(f, feature)) {
            return *key;
        }
        let same = kept
            .iter()
            .position(|(f, _)| f.plane == feature.plane && f.sketch.eq_but_labels(&feature.sketch));
        let key = match same {
            Some(i) => {
                let (f, key) = kept.remove(i);
                let labels = f
                    .sketch
                    .constraints
                    .iter()
                    .zip(&feature.sketch.constraints)
                    .all(|(a, b)| a.label_offset == b.label_offset);
                ContentKey {
                    shape: key.shape,
                    labels: if labels { key.labels } else { fresh_stamp() },
                }
            }
            None => ContentKey {
                shape: fresh_stamp(),
                labels: fresh_stamp(),
            },
        };
        kept.insert(0, (Arc::clone(feature), key));
        kept.truncate(2);
        key
    }
}

/// What a sketch's projection to the screen reads of the view.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct ViewKey {
    camera: ([f32; 3], [f32; 3]),
    viewport: (u32, u32, u32, u32),
    pixels_per_point: f32,
    view_proj: Option<[[f32; 4]; 4]>,
}

impl ViewKey {
    pub(crate) fn of(ctx: &WorkbenchRuntimeContext) -> Self {
        Self {
            camera: (ctx.camera_position, ctx.camera_target),
            viewport: ctx.viewport,
            pixels_per_point: ctx.pixels_per_point,
            view_proj: ctx.view_proj,
        }
    }
}

/// What [`crate::overlay::build_base`] reads.
#[derive(Clone, PartialEq)]
pub(crate) struct BaseKey {
    pub shape: u64,
    pub view: ViewKey,
    pub options: SketchOptions,
    pub palette: core_document::SketchPalette,
    pub selected: std::collections::HashSet<uuid::Uuid>,
    /// The selected constraints and the one in hand, whose geometry
    /// draws as theirs.
    pub constraints: std::collections::HashSet<uuid::Uuid>,
    pub constraint: Option<uuid::Uuid>,
    pub hovered: Option<uuid::Uuid>,
    pub idle: bool,
    pub drawing: bool,
    pub nodes: Option<crate::node_edit::NodeView>,
}

/// What the constraint glyphs read: the sketch with its labels, the view,
/// the constraints lit and those a formula sets, the palette and the
/// settings.
#[derive(Clone, PartialEq)]
pub(crate) struct GlyphKey {
    pub content: ContentKey,
    pub view: ViewKey,
    pub options: SketchOptions,
    pub palette: core_document::SketchPalette,
    pub parked: bool,
    pub lit: std::collections::HashSet<uuid::Uuid>,
    pub bound: std::collections::HashSet<uuid::Uuid>,
    pub aligned: bool,
    pub related: Option<std::collections::HashSet<uuid::Uuid>>,
}

/// What the view draws of the constraint glyphs.
pub(crate) struct GlyphDraw {
    pub lines: Vec<core_document::ScreenSpaceOverlay>,
    pub marks: Vec<core_document::ScreenSpaceMark>,
    pub labels: Vec<core_document::ScreenSpaceLabel>,
}

/// One value kept with the key it was worked out under.
struct Slot<K, V>(RefCell<Option<(K, V)>>);

impl<K, V> Default for Slot<K, V> {
    fn default() -> Self {
        Self(RefCell::new(None))
    }
}

impl<K: PartialEq, V: Clone> Slot<K, V> {
    /// The value kept under `key`, or `make`'s, kept in its place.
    fn get(&self, key: K, make: impl FnOnce() -> V) -> V {
        if let Some((kept, value)) = &*self.0.borrow()
            && *kept == key
        {
            return value.clone();
        }
        let value = make();
        *self.0.borrow_mut() = Some((key, value.clone()));
        value
    }

    fn clear(&mut self) {
        *self.0.get_mut() = None;
    }
}

/// The frame's memos.
#[derive(Default)]
pub(crate) struct FrameMemo {
    active: Slot<ActiveKey, Option<Arc<SketchFeature>>>,
    displayed: Slot<SketchKey, Option<Arc<SketchFeature>>>,
    contents: Contents,
    base: Slot<BaseKey, Arc<Overlays>>,
    overlays: Slot<DrawKey, (Arc<Overlays>, Arc<Overlays>)>,
    glyphs: Slot<GlyphKey, Arc<GlyphDraw>>,
    frame_glyphs: Slot<DrawKey, Arc<GlyphDraw>>,
    relations: Slot<u64, Arc<Relations>>,
    landing: Slot<(DrawKey, [u64; 2]), Landing>,
    #[cfg(feature = "egui")]
    row_text: Slot<ActiveKey, Arc<crate::panel::RowText>>,
    arrangement: RefCell<crate::glyphs::Arrangement>,
}

/// Where a click at the pointer lands, and the snap that took it there.
type Landing = (crate::sketch::Vec2D, Option<crate::snap::Snap>);

impl FrameMemo {
    /// Where a click at the pointer, as `key` names it, lands.
    pub(crate) fn landing(
        &self,
        key: (DrawKey, [u64; 2]),
        make: impl FnOnce() -> Landing,
    ) -> Landing {
        self.landing.get(key, make)
    }

    /// The element list's row text for the sketch read under `key`.
    #[cfg(feature = "egui")]
    pub(crate) fn row_text(
        &self,
        key: ActiveKey,
        make: impl FnOnce() -> crate::panel::RowText,
    ) -> Arc<crate::panel::RowText> {
        self.row_text.get(key, || Arc::new(make()))
    }

    /// The relations of the sketch whose shape is numbered `key`.
    pub(crate) fn relations(&self, key: u64, make: impl FnOnce() -> Relations) -> Arc<Relations> {
        self.relations.get(key, || Arc::new(make()))
    }

    pub(crate) fn active(
        &self,
        key: ActiveKey,
        read: impl FnOnce() -> Option<Arc<SketchFeature>>,
    ) -> Option<Arc<SketchFeature>> {
        self.active.get(key, read)
    }

    pub(crate) fn displayed(
        &self,
        key: SketchKey,
        read: impl FnOnce() -> Option<Arc<SketchFeature>>,
    ) -> Option<Arc<SketchFeature>> {
        self.displayed.get(key, read)
    }

    /// What `feature`'s content is numbered.
    pub(crate) fn content(&self, feature: &Arc<SketchFeature>) -> ContentKey {
        self.contents.of(feature)
    }

    pub(crate) fn base(&self, key: BaseKey, build: impl FnOnce() -> Overlays) -> Arc<Overlays> {
        self.base.get(key, || Arc::new(build()))
    }

    /// The frame's overlays, kept as the base and what follows the pointer
    /// over it.
    pub(crate) fn overlays(
        &self,
        key: DrawKey,
        build: impl FnOnce() -> (Arc<Overlays>, Arc<Overlays>),
    ) -> (Arc<Overlays>, Arc<Overlays>) {
        self.overlays.get(key, build)
    }

    pub(crate) fn glyphs(
        &self,
        key: GlyphKey,
        build: impl FnOnce() -> GlyphDraw,
    ) -> Arc<GlyphDraw> {
        self.glyphs.get(key, || Arc::new(build()))
    }

    /// The frame's glyphs, looked up once a frame.
    pub(crate) fn frame_glyphs(
        &self,
        key: DrawKey,
        find: impl FnOnce() -> Arc<GlyphDraw>,
    ) -> Arc<GlyphDraw> {
        self.frame_glyphs.get(key, find)
    }

    /// Forget everything: the tab state is being moved.
    pub(crate) fn clear(&mut self) {
        self.active.clear();
        self.displayed.clear();
        self.contents.0.get_mut().clear();
        self.base.clear();
        self.overlays.clear();
        self.glyphs.clear();
        self.frame_glyphs.clear();
        self.relations.clear();
        self.landing.clear();
        #[cfg(feature = "egui")]
        self.row_text.clear();
        *self.arrangement.get_mut() = Default::default();
    }

    /// The last arrangement of the constraint glyphs, which the next
    /// starts from.
    pub(crate) fn arrangement(&self) -> std::cell::RefMut<'_, crate::glyphs::Arrangement> {
        self.arrangement.borrow_mut()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core_document::{Document, EdgeRef, FaceRef, FeatureId, SidePaneView, VertexRef};

    struct NoKernel;
    impl kernel_api::KernelQueries for NoKernel {
        fn project_edge(
            &self,
            _brep: &[u8],
            _near: [f64; 3],
            _plane: &kernel_api::ProfilePlane,
        ) -> kernel_api::KernelResult<kernel_api::ProjectedEdge> {
            unreachable!("a key never asks the kernel")
        }
    }
    static KERNEL: NoKernel = NoKernel;

    type Change<'c> = &'c dyn Fn(&mut WorkbenchRuntimeContext);

    fn key(doc: &mut Document, tab: u64, options: SketchOptions, change: Change) -> DrawKey {
        let mut ctx =
            WorkbenchRuntimeContext::new(doc, [0.0, 0.0, 50.0], [0.0; 3], (0, 0, 800, 600));
        change(&mut ctx);
        DrawKey::of(SketchKey::of(tab, &ctx), options, &ctx)
    }

    /// Everything of the context, the settings, the tab state and the
    /// document the drawing reads keys it apart; the same inputs key it
    /// alike.
    #[test]
    fn every_input_of_the_drawing_keys_it_apart() {
        let mut doc = Document::new("t");
        let options = SketchOptions::default();
        let plain = key(&mut doc, 1, options, &|_| {});
        assert!(key(&mut doc, 1, options, &|_| {}) == plain);
        let face = FaceRef {
            point: [1.0, 0.0, 0.0],
            normal: [0.0, 0.0, 1.0],
            surface: None,
            name: 7,
        };
        let edge = EdgeRef {
            point: [1.0, 0.0, 0.0],
            direction: [1.0, 0.0, 0.0],
            length_mm: 2.0,
            body: uuid::Uuid::nil(),
            circle: None,
            faces: [1, 2],
        };
        let vertex = VertexRef {
            point: [1.0, 2.0, 3.0],
            body: uuid::Uuid::nil(),
        };
        let pane = SidePaneView {
            bodies: Vec::new(),
            view_proj: [[1.0; 4]; 4],
            offset: (400.0, 0.0),
        };
        let plane = kernel_api::ProfilePlane {
            origin: [1.0, 0.0, 0.0],
            ..Default::default()
        };
        let changes: &[(&str, Change)] = &[
            ("camera", &|c| c.camera_position[0] = 1.0),
            ("target", &|c| c.camera_target[1] = 1.0),
            ("viewport", &|c| c.viewport.2 = 640),
            ("scale", &|c| c.pixels_per_point = 2.0),
            ("view", &|c| c.view_proj = Some([[1.0; 4]; 4])),
            ("side pane", &|c| c.side_pane = Some(pane.clone())),
            ("cursor", &|c| c.cursor_viewport_pos = Some((3.0, 4.0))),
            ("ctrl", &|c| c.ctrl_down = true),
            ("shift", &|c| c.shift_down = true),
            ("alt", &|c| c.alt_down = true),
            ("palette", &|c| c.sketch_palette.geometry = [0.5, 0.25, 0.0]),
            ("kernel", &|c| c.kernel = Some(&KERNEL)),
            ("active", &|c| {
                c.active_document_object = Some(FeatureId(uuid::Uuid::nil()))
            }),
            ("active plane", &|c| c.active_object_plane = Some(plane)),
            ("body", &|c| c.selected_body_id = Some(uuid::Uuid::nil())),
            ("face", &|c| c.selected_face = Some(face)),
            ("edges", &|c| c.selected_edges = vec![edge]),
            ("hovered point", &|c| {
                c.hovered_world_pos = Some([1.0, 2.0, 3.0])
            }),
            ("hovered face", &|c| c.hovered_face = Some(face)),
            ("hovered edge", &|c| c.hovered_edge = Some(edge)),
            ("hovered vertex", &|c| c.hovered_vertex = Some(vertex)),
            ("base plane", &|c| {
                c.hovered_base_plane = Some(core_document::BasePlane::XY)
            }),
        ];
        for (what, change) in changes {
            assert!(key(&mut doc, 1, options, *change) != plain, "{what}");
        }
        let hidden = SketchOptions {
            constraints_hidden: !options.constraints_hidden,
            ..options
        };
        assert!(key(&mut doc, 1, hidden, &|_| {}) != plain, "settings");
        assert!(key(&mut doc, 2, options, &|_| {}) != plain, "tab state");
        assert!(
            key(&mut Document::new("u"), 1, options, &|_| {}) != plain,
            "another document"
        );
        let sketch = crate::sketch::Sketch::new("s");
        let feature = SketchFeature::new(sketch, crate::sketch::SketchPlane::xy());
        doc.add_feature(feature, "s".into()).unwrap();
        assert!(key(&mut doc, 1, options, &|_| {}) != plain, "an edit");
    }

    /// A slot works its value out once for as long as its key holds.
    #[test]
    fn a_slot_keeps_its_value_while_its_key_holds() {
        let slot: Slot<u32, u32> = Slot::default();
        let made = std::cell::Cell::new(0);
        let make = |v: u32| {
            made.set(made.get() + 1);
            v
        };
        assert_eq!(slot.get(1, || make(10)), 10);
        assert_eq!(slot.get(1, || make(11)), 10);
        assert_eq!(made.get(), 1);
        assert_eq!(slot.get(2, || make(12)), 12);
        assert_eq!(made.get(), 2);
    }

    /// Reading never takes a new stamp; a mutable borrow always does.
    #[test]
    fn only_a_mutable_borrow_takes_a_new_stamp() {
        let mut value: Stamped<Vec<u32>> = Stamped::default();
        let first = value.stamp();
        assert!(value.is_empty());
        assert_eq!(value.stamp(), first);
        value.push(1);
        let second = value.stamp();
        assert_ne!(second, first);
        let _ = &mut *value;
        assert_ne!(value.stamp(), second);
        assert_ne!(Stamped::<u32>::default().stamp(), value.stamp());
    }
}
