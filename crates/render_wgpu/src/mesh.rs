use std::collections::HashMap;
use std::mem::size_of;

use bytemuck::{Pod, Zeroable};
use egui_wgpu::wgpu;
use uuid::Uuid;

use crate::{BodySubmission, FrameSubmission, HighlightState, ViewportRect};

/// Per-vertex format shared by the mesh and pick pipelines. Albedo lives
/// per-vertex (`color`); [`BodySubmission::color`] scales it for bodies
/// without mesh vertex colours (sketches use white × tint).
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct MeshVertex {
    pub(crate) position: [f32; 3],
    pub(crate) normal: [f32; 3],
    pub(crate) color: [f32; 3],
}

/// One edge segment, drawn as an instanced quad: its two ends.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct EdgeSegment {
    pub(crate) a: [f32; 3],
    pub(crate) b: [f32; 3],
}

pub(crate) fn apply_highlight_color(base: [f32; 3], highlight: HighlightState) -> [f32; 3] {
    match highlight {
        HighlightState::None
        | HighlightState::SelectedPaint
        | HighlightState::CandidatePaint
        | HighlightState::AddedPaint
        | HighlightState::RemovedPaint
        | HighlightState::LinkedPaint => base,
        HighlightState::Hovered => [
            (base[0] * 1.2 + 0.1).min(1.0),
            (base[1] * 1.2 + 0.15).min(1.0),
            (base[2] * 1.2 + 0.2).min(1.0),
        ],
        HighlightState::PeerSelected => [
            (base[0] * 0.6 + 0.05).min(1.0),
            (base[1] * 0.7 + 0.25).min(1.0),
            (base[2] * 0.7 + 0.35).min(1.0),
        ],
        HighlightState::Selected => [
            (base[0] * 0.7 + 0.3).min(1.0),
            (base[1] * 0.7 + 0.2).min(1.0),
            (base[2] * 0.5).min(1.0),
        ],
        HighlightState::HoveredAndSelected => [
            (base[0] * 0.6 + 0.4).min(1.0),
            (base[1] * 0.6 + 0.35).min(1.0),
            (base[2] * 0.4 + 0.1).min(1.0),
        ],
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default, Pod, Zeroable)]
pub struct GpuLight {
    pub direction_intensity: [f32; 4],
    pub color_enabled: [f32; 4],
}

impl GpuLight {
    pub fn new(direction: [f32; 3], color: [f32; 3], intensity: f32, enabled: bool) -> Self {
        Self {
            direction_intensity: [direction[0], direction[1], direction[2], intensity],
            color_enabled: [
                color[0],
                color[1],
                color[2],
                if enabled { 1.0 } else { 0.0 },
            ],
        }
    }
}

#[derive(Clone, Copy)]
pub struct LightingData {
    pub main_light: GpuLight,
    pub backlight: GpuLight,
    pub fill_light: GpuLight,
    pub ambient_color: [f32; 3],
    pub ambient_intensity: f32,
    /// Blinn–Phong exponent (matches `LightingSettings::specular_shininess`).
    pub specular_shininess: f32,
    pub specular_intensity: f32,
    /// RGB of the face-boundary edges (not shaded).
    pub edge_line_color: [f32; 3],
    /// Requested width in pixels; clamped to [`EDGE_WIDTH_RANGE`] when drawing.
    pub edge_line_width: f32,
}

impl Default for LightingData {
    fn default() -> Self {
        Self {
            main_light: GpuLight::default(),
            backlight: GpuLight::default(),
            fill_light: GpuLight::default(),
            ambient_color: [0.0; 3],
            ambient_intensity: 0.0,
            specular_shininess: 64.0,
            specular_intensity: 0.0,
            edge_line_color: [0.08, 0.08, 0.08],
            edge_line_width: 3.0,
        }
    }
}

/// The widths an edge may be drawn at, in pixels. Edges are quads, so any
/// width draws; the range keeps a stray setting sensible.
pub(crate) const EDGE_WIDTH_RANGE: [f32; 2] = [1.0, 16.0];

/// What every scene shader reads, written once per frame; matches `Frame`
/// in `scene.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct FrameUniform {
    view_proj: [[f32; 4]; 4],
    camera_pos: [f32; 4],
    light_main: GpuLight,
    light_back: GpuLight,
    light_fill: GpuLight,
    ambient: [f32; 4],
    /// x = shininess exponent, y = specular intensity.
    shading: [f32; 4],
    /// The clipping plane, or [`NO_CLIP`].
    clip_plane: [f32; 4],
    /// The wedge's second plane, or [`NO_WEDGE`].
    clip_wedge: [f32; 4],
    /// xy = the viewport in pixels, z = the edge width in pixels.
    viewport: [f32; 4],
}

/// A clip plane that keeps everything: its distance is 1 at every point.
pub(crate) const NO_CLIP: [f32; 4] = [0.0, 0.0, 0.0, 1.0];

/// A wedge plane that cuts everything, its distance -1 at every point: with
/// it, the clipping plane alone decides what is cut away.
pub(crate) const NO_WEDGE: [f32; 4] = [0.0, 0.0, 0.0, -1.0];

impl FrameUniform {
    pub(crate) fn new(frame: &FrameSubmission, viewport: [f32; 2], pane: Pane) -> Self {
        let lights = &frame.lighting;
        let camera = pane.camera(frame);
        let p = camera.camera_pos;
        Self {
            view_proj: camera.view_proj,
            camera_pos: [p[0], p[1], p[2], 1.0],
            light_main: lights.main_light,
            light_back: lights.backlight,
            light_fill: lights.fill_light,
            ambient: [
                lights.ambient_color[0] * lights.ambient_intensity,
                lights.ambient_color[1] * lights.ambient_intensity,
                lights.ambient_color[2] * lights.ambient_intensity,
                1.0,
            ],
            shading: [
                lights.specular_shininess.max(1.0),
                lights.specular_intensity.max(0.0),
                0.0,
                0.0,
            ],
            clip_plane: frame.clip_plane.unwrap_or(NO_CLIP),
            clip_wedge: frame.clip_plane.and(frame.clip_wedge).unwrap_or(NO_WEDGE),
            viewport: [
                viewport[0].max(1.0),
                viewport[1].max(1.0),
                lights
                    .edge_line_width
                    .clamp(EDGE_WIDTH_RANGE[0], EDGE_WIDTH_RANGE[1]),
                0.0,
            ],
        }
    }
}

/// One body's draw data, at a dynamic offset; matches `Draw` in
/// `scene.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct DrawUniform {
    /// Column-major: the body's mesh to the scene; identity unless the
    /// mesh is shared.
    model: [[f32; 4]; 4],
    face_color: [f32; 4],
    edge_color: [f32; 4],
    object_id: [u32; 4],
    scalar: [f32; 4],
    under: [f32; 4],
    over: [f32; 4],
    none: [f32; 4],
    /// x: 1 for an open shell; y: the hatch's angle; z: 1 when hatched;
    /// w: 1 when the clipping plane leaves it whole.
    section: [f32; 4],
    /// x: paint pattern; y: 1 for a line body whose edges carry its opacity.
    paint: [u32; 4],
    /// x: ink-like technical shading; y: translucent X-ray material.
    styles: [f32; 4],
}

const IDENTITY: [[f32; 4]; 4] = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
    [0.0, 0.0, 0.0, 1.0],
];

/// `body`'s bounds where it is drawn: the cached mesh's, moved by its
/// instance's transform when it has one.
pub(crate) fn placed_bounds(
    body: &BodySubmission,
    cached: &CachedMesh,
) -> Option<([f32; 3], [f32; 3])> {
    let bounds = cached.bounds?;
    let Some(instance) = body.instance else {
        return Some(bounds);
    };
    Some(
        kernel_api::Aabb::from(bounds)
            .transformed(&instance.transform)
            .into(),
    )
}

impl DrawUniform {
    fn new(body: &BodySubmission, lighting: &LightingData, is_line_body: bool) -> Self {
        let face = apply_highlight_color(body.color, body.highlight);
        // Face-boundary edges take the body's edge colour, else the
        // scene's; a line body has nothing else to show its own colour with.
        let edge = if is_line_body {
            face
        } else {
            body.edge_color.unwrap_or(lighting.edge_line_color)
        };
        Self {
            model: body.instance.map_or(IDENTITY, |i| i.transform),
            face_color: [face[0], face[1], face[2], body.opacity.clamp(0.0, 1.0)],
            edge_color: [
                edge[0],
                edge[1],
                edge[2],
                if body.vertex_colors { 1.0 } else { 0.0 },
            ],
            object_id: uuid_to_u32s(body.id),
            scalar: [0.0, 1.0, 0.0, -1.0],
            under: [0.0; 4],
            over: [0.0; 4],
            none: [0.0; 4],
            section: [
                if body.section.open { 1.0 } else { 0.0 },
                body.section.hatch.unwrap_or(0.0),
                if body.section.hatch.is_some() {
                    1.0
                } else {
                    0.0
                },
                if body.section.uncut { 1.0 } else { 0.0 },
            ],
            paint: [
                if body.scalar.is_some() {
                    0
                } else {
                    match body.highlight {
                        HighlightState::SelectedPaint => 1,
                        HighlightState::CandidatePaint => 2,
                        HighlightState::AddedPaint => 3,
                        HighlightState::RemovedPaint => 4,
                        HighlightState::LinkedPaint => 5,
                        _ => 0,
                    }
                },
                u32::from(is_line_body),
                0,
                0,
            ],
            styles: [0.0; 4],
        }
    }

    fn apply_effects(&mut self, body: &BodySubmission, effects: crate::SceneEffects) {
        if (!effects.technical && !effects.xray) || !style_body(body) {
            return;
        }
        let technical = effects.technical
            && body.opacity >= 1.0
            && !body.vertex_colors
            && body.mesh.colors.is_empty();
        self.styles[0] = if technical { 1.0 } else { 0.0 };
        self.styles[1] = if effects.xray { 1.0 } else { 0.0 };
        if technical && body.edge_color.is_none() {
            self.edge_color[..3].copy_from_slice(&[0.035, 0.045, 0.065]);
        }
    }
}

/// Whether `body` draws as nothing but its edges, in its own colour: a
/// mesh of lines alone (a sketch), or a wireframe whose mesh carries
/// edges (a solid's face boundaries, a datum's outline).
fn draws_as_lines(body: &BodySubmission, cached: &CachedMesh) -> bool {
    cached.index_count == 0 || (body.is_wireframe && cached.edge_segments > 0)
}

/// Style model surfaces, not paint, guides, scalar analysis or line bodies.
fn style_body(body: &BodySubmission) -> bool {
    body.pickable
        && body.opacity > 0.0
        && !body.is_wireframe
        && !body.on_top
        && !body.front_only
        && body.scalar.is_none()
        && (body.mesh.indices.len() >= 3
            || (body.mesh.edges.is_empty() && body.mesh.positions.len() >= 3))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ScenePhase {
    All,
    Surfaces,
    Decorations,
}

impl ScenePhase {
    fn draws_faces(self, body: &BodySubmission, index_count: u32) -> bool {
        if self == Self::All {
            return true;
        }
        let surface = body.pickable
            && body.opacity >= 1.0
            && !body.is_wireframe
            && !body.on_top
            && !body.front_only
            && body.scalar.is_none()
            && !body.vertex_colors
            && body.mesh.colors.is_empty()
            && index_count > 0;
        match self {
            Self::All => true,
            Self::Surfaces => surface,
            Self::Decorations => !surface,
        }
    }
}

pub(crate) fn uuid_to_u32s(uuid: Uuid) -> [u32; 4] {
    let b = uuid.as_bytes();
    [
        u32::from_le_bytes([b[0], b[1], b[2], b[3]]),
        u32::from_le_bytes([b[4], b[5], b[6], b[7]]),
        u32::from_le_bytes([b[8], b[9], b[10], b[11]]),
        u32::from_le_bytes([b[12], b[13], b[14], b[15]]),
    ]
}

pub(crate) fn u32s_to_uuid(values: [u32; 4]) -> Uuid {
    let mut bytes = [0u8; 16];
    for (i, v) in values.iter().enumerate() {
        bytes[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
    }
    Uuid::from_bytes(bytes)
}

/// Vertex-count threshold above which the parallel CPU pack path wins.
/// Below it the rayon dispatch overhead dominates the actual copy.
const PARALLEL_PACK_THRESHOLD: usize = 16_384;

/// The six clip planes of a column-vector `view_proj`, Gribb–Hartmann form:
/// each plane is `[a, b, c, d]` with `a·x + b·y + c·z + d >= 0` inside.
/// Works for any convention baked into the matrix (including our Y-flip),
/// because the planes are extracted from the very matrix the vertex shader
/// applies.
pub(crate) fn frustum_planes(m: &[[f32; 4]; 4]) -> [[f32; 4]; 6] {
    // m is column-major (as handed to the GPU): m[col][row].
    let row = |r: usize| [m[0][r], m[1][r], m[2][r], m[3][r]];
    let (r0, r1, r2, r3) = (row(0), row(1), row(2), row(3));
    let add = |a: [f32; 4], b: [f32; 4]| [a[0] + b[0], a[1] + b[1], a[2] + b[2], a[3] + b[3]];
    let sub = |a: [f32; 4], b: [f32; 4]| [a[0] - b[0], a[1] - b[1], a[2] - b[2], a[3] - b[3]];
    [
        add(r3, r0), // left
        sub(r3, r0), // right
        add(r3, r1), // bottom
        sub(r3, r1), // top
        r2,          // near (depth 0..1)
        sub(r3, r2), // far
    ]
}

/// Approximate on-screen extent of an AABB, in pixels: the NDC spread of its
/// corners scaled by the viewport. Corners behind the camera make the answer
/// conservative (large), never small: a body near the eye keeps its edges.
pub(crate) fn aabb_screen_px(
    m: &[[f32; 4]; 4],
    lo: [f32; 3],
    hi: [f32; 3],
    vp_width: f32,
    vp_height: f32,
) -> f32 {
    let mut min = [f32::INFINITY; 2];
    let mut max = [f32::NEG_INFINITY; 2];
    for p in kernel_api::Aabb::new(lo, hi).corners() {
        let clip: [f32; 4] =
            core::array::from_fn(|r| m[0][r] * p[0] + m[1][r] * p[1] + m[2][r] * p[2] + m[3][r]);
        if clip[3] <= 1e-6 {
            return f32::INFINITY;
        }
        let ndc = [clip[0] / clip[3], clip[1] / clip[3]];
        for a in 0..2 {
            min[a] = min[a].min(ndc[a]);
            max[a] = max[a].max(ndc[a]);
        }
    }
    (((max[0] - min[0]) * 0.5 * vp_width).abs()).max(((max[1] - min[1]) * 0.5 * vp_height).abs())
}

/// Conservative AABB-vs-frustum test: true when the box is entirely outside
/// at least one plane (definitely invisible); false means "maybe visible".
pub(crate) fn aabb_outside_frustum(planes: &[[f32; 4]; 6], lo: [f32; 3], hi: [f32; 3]) -> bool {
    planes.iter().any(|p| {
        let x = if p[0] >= 0.0 { hi[0] } else { lo[0] };
        let y = if p[1] >= 0.0 { hi[1] } else { lo[1] };
        let z = if p[2] >= 0.0 { hi[2] } else { lo[2] };
        p[0] * x + p[1] * y + p[2] * z + p[3] < 0.0
    })
}

/// What the last `draw` actually submitted, for the frame log.
#[derive(Debug, Default, Clone, Copy)]
pub struct DrawStats {
    pub bodies_drawn: u32,
    pub bodies_culled: u32,
    pub triangle_indices: u64,
    pub edge_indices: u64,
}

/// GPU buffers for a single body, kept alive across frames so a static mesh
/// only ever uploads once. Keyed by `BodySubmission::id` and invalidated when
/// `BodySubmission::revision` advances. wgpu keeps a buffer alive until the
/// GPU is done with it, so replacing or dropping one needs no deferral.
pub(crate) struct CachedMesh {
    /// Object-space AABB of the uploaded positions, for frustum culling.
    /// `None` for an empty mesh.
    pub(crate) bounds: Option<([f32; 3], [f32; 3])>,
    vertex_buffer: Option<wgpu::Buffer>,
    index_buffer: Option<wgpu::Buffer>,
    pub(crate) index_count: u32,
    edge_buffer: Option<wgpu::Buffer>,
    /// Segments in `edge_buffer`.
    edge_segments: u32,
    /// The mesh's edge indices, two per segment, for the frame log.
    pub(crate) edge_index_count: u32,
    revision: u64,
    scalar_revision: Option<u64>,
}

/// Per-body GPU buffer cache shared by the scene and pick passes. A body's
/// `CachedMesh` re-uploads when its mesh or scalar revision changes;
/// pan, orbit and hover all hit the cache.
pub(crate) struct MeshCache {
    entries: HashMap<(Uuid, bool), CachedMesh>,
}

impl MeshCache {
    pub(crate) fn new() -> Self {
        Self {
            entries: HashMap::new(),
        }
    }

    /// The buffers `body` draws from: its own, or the shared mesh's.
    pub(crate) fn of(&self, body: &BodySubmission) -> Option<&CachedMesh> {
        self.entries.get(&(body.mesh_key(), body.scalar.is_some()))
    }

    /// Make sure `body` has up-to-date GPU buffers. Re-uploads on revision
    /// mismatch; a single hashmap probe on a hit.
    pub(crate) fn ensure_uploaded(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        body: &BodySubmission,
    ) {
        let fresh = self
            .entries
            .get(&(body.mesh_key(), body.scalar.is_some()))
            .is_some_and(|c| {
                c.revision == body.revision
                    && c.scalar_revision == body.scalar.as_ref().map(|s| s.revision)
            });
        if !fresh {
            self.upload_body(device, queue, body);
        }
    }

    /// Upload (or refresh) a body's GPU buffers, reusing the existing
    /// allocations when their capacity permits.
    fn upload_body(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, body: &BodySubmission) {
        let mesh = body.mesh.as_ref();
        let vertex_count = mesh.positions.len();
        let vertex_at = |i: usize| MeshVertex {
            position: mesh.positions[i],
            normal: mesh.normals.get(i).copied().unwrap_or([0.0, 1.0, 0.0]),
            color: body.scalar.as_ref().map_or_else(
                || mesh.colors.get(i).copied().unwrap_or([1.0, 1.0, 1.0]),
                |field| {
                    // An unmeasured value goes up as a flag the shader reads
                    // in its own lane: GPU compilers may treat NaN as equal to
                    // itself.
                    let v = field.values.get(i).copied().unwrap_or(f32::NAN);
                    if v.is_nan() {
                        [0.0, 1.0, 0.0]
                    } else {
                        [v, 0.0, 0.0]
                    }
                },
            ),
        };
        let vertices: Vec<MeshVertex> = if vertex_count >= PARALLEL_PACK_THRESHOLD {
            use rayon::prelude::*;
            (0..vertex_count).into_par_iter().map(vertex_at).collect()
        } else {
            (0..vertex_count).map(vertex_at).collect()
        };
        // No triangles and no edges means an implicit triangle list over
        // the positions; edges alone mean a line body with nothing solid.
        let indices: Vec<u32> = if mesh.indices.is_empty() && mesh.edges.is_empty() {
            (0..vertex_count as u32).collect()
        } else {
            mesh.indices.clone()
        };
        let segments: Vec<EdgeSegment> = mesh
            .edges
            .as_chunks::<2>()
            .0
            .iter()
            .filter_map(|pair| {
                Some(EdgeSegment {
                    a: *mesh.positions.get(pair[0] as usize)?,
                    b: *mesh.positions.get(pair[1] as usize)?,
                })
            })
            .collect();

        let entry = self
            .entries
            .entry((body.mesh_key(), body.scalar.is_some()))
            .or_insert_with(|| CachedMesh {
                bounds: None,
                vertex_buffer: None,
                index_buffer: None,
                index_count: 0,
                edge_buffer: None,
                edge_segments: 0,
                edge_index_count: 0,
                revision: u64::MAX,
                scalar_revision: None,
            });
        write_into(
            device,
            queue,
            &mut entry.vertex_buffer,
            bytemuck::cast_slice(&vertices),
            wgpu::BufferUsages::VERTEX,
            "mesh vertices",
        );
        write_into(
            device,
            queue,
            &mut entry.index_buffer,
            bytemuck::cast_slice(&indices),
            wgpu::BufferUsages::INDEX,
            "mesh indices",
        );
        write_into(
            device,
            queue,
            &mut entry.edge_buffer,
            bytemuck::cast_slice(&segments),
            wgpu::BufferUsages::VERTEX,
            "mesh edges",
        );
        entry.index_count = indices.len() as u32;
        entry.edge_segments = segments.len() as u32;
        entry.edge_index_count = mesh.edges.len() as u32;
        entry.bounds = mesh.positions.iter().fold(None, |acc, p| {
            let (mut lo, mut hi) = acc.unwrap_or((*p, *p));
            for a in 0..3 {
                lo[a] = lo[a].min(p[a]);
                hi[a] = hi[a].max(p[a]);
            }
            Some((lo, hi))
        });
        entry.revision = body.revision;
        entry.scalar_revision = body.scalar.as_ref().map(|s| s.revision);
    }

    /// True if at least one cache entry is no longer in the alive set, so a
    /// stable scene skips the sweep.
    pub(crate) fn has_dead_entries(&self, alive: &[(Uuid, bool)]) -> bool {
        if self.entries.len() > alive.len() {
            return true;
        }
        let alive: std::collections::HashSet<_> = alive.iter().collect();
        self.entries.keys().any(|key| !alive.contains(key))
    }

    /// Drop every entry whose id is not in `alive`.
    pub(crate) fn retain_only(&mut self, alive: &[(Uuid, bool)]) {
        let alive: std::collections::HashSet<_> = alive.iter().collect();
        self.entries.retain(|key, _| alive.contains(key));
    }
}

/// Write `data` into `slot`, growing the buffer to the next power of two
/// when it is too small. Empty data leaves the slot as it is.
fn write_into(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    slot: &mut Option<wgpu::Buffer>,
    data: &[u8],
    usage: wgpu::BufferUsages,
    label: &str,
) {
    if data.is_empty() {
        return;
    }
    let needed = data.len() as u64;
    if slot.as_ref().is_none_or(|b| b.size() < needed) {
        *slot = Some(device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: needed.next_power_of_two().max(1024),
            usage: usage | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        }));
    }
    if let Some(buffer) = slot {
        queue.write_buffer(buffer, 0, data);
    }
}

/// The pipeline variants of the scene pass. They share the vertex format,
/// the bind groups and the layout; they differ in shaders, topology,
/// polygon mode, culling, blending and depth state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MeshPipelineMode {
    /// Standard solid mesh pass (triangle list, fill, no culling, depth
    /// write on).
    Solid,
    /// A solid cut by the clipping plane whose caps stand on the plane
    /// (`SectionLook::solid`), drawn after the solid pass: its back faces
    /// where the stencil says its inside is what shows, at the depth of
    /// the plane in front of them, so the cap hides what lies behind it.
    SolidCut,
    /// Triangle wireframe overlay drawn on top of the solid pass with depth
    /// bias: a wireframe body whose mesh carries no edges.
    WireframeTriangles,
    /// Triangle wireframe over everything, blended at the body's opacity.
    WireframeTrianglesOnTop,
    /// The solid pass again, but blended over what is already there and
    /// never writing depth: for bodies drawn with an opacity under 1.0,
    /// after every opaque body and its edges.
    Translucent,
    /// As `Translucent`, its back faces culled: a see-through solid whose
    /// winding is its own (a feature's preview), one layer deep rather than
    /// every face behind it.
    TranslucentFront,
    /// As `Translucent` with no depth test: drawn over everything, for
    /// what the scene would hide and must show.
    OnTop,
    /// X-ray boundaries blend through model faces without writing depth.
    XrayEdges,
    /// Face-boundary outlines as instanced quads. Two-sided, depth-tested
    /// (`LessEqual`, depth write off); a small bias and the clip-space pull
    /// in `vs_edge` limit coplanar z-fight.
    Edges,
    /// Line overlays over everything, blended at the body's opacity.
    EdgesOnTop,
    /// Restore nearest model depth after X-ray colour passes for overlay occlusion.
    XrayDepth,
    /// Restore cap depth without painting an opaque cap.
    XrayDepthCut,
}

/// Builds and draws the scene: the shaded solids, their edges, the overlays
/// and the pick pass, out of the shared [`MeshCache`].
pub(crate) struct MeshRenderer {
    solid: wgpu::RenderPipeline,
    solid_cut: wgpu::RenderPipeline,
    wireframe: wgpu::RenderPipeline,
    edges: wgpu::RenderPipeline,
    edges_on_top: wgpu::RenderPipeline,
    wireframe_on_top: wgpu::RenderPipeline,
    translucent: wgpu::RenderPipeline,
    translucent_front: wgpu::RenderPipeline,
    on_top: wgpu::RenderPipeline,
    xray_edges: wgpu::RenderPipeline,
    xray_depth: wgpu::RenderPipeline,
    xray_depth_cut: wgpu::RenderPipeline,
    pick: wgpu::RenderPipeline,
    /// Whether `pick` also writes the triangle drawn.
    picks_primitives: bool,
    frame_buffer: wgpu::Buffer,
    frame_bind_group: wgpu::BindGroup,
    /// The side pane's frame uniform: its camera, the rest as the frame's.
    side_frame_buffer: wgpu::Buffer,
    side_frame_bind_group: wgpu::BindGroup,
    draw_layout: wgpu::BindGroupLayout,
    draw_buffer: wgpu::Buffer,
    draw_bind_group: wgpu::BindGroup,
    /// Bytes between two bodies' draw data: the device's uniform offset
    /// alignment.
    draw_stride: u64,
    ramps: crate::ramp::RampAtlas,
    ramp_groups: Vec<wgpu::BindGroup>,
    body_groups: Vec<usize>,
}

/// The pick pass's attachments: the id, and the depth's bits as a colour.
/// Both integer formats, which every backend renders to.
pub(crate) const PICK_ID_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba32Uint;
pub(crate) const PICK_DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R32Uint;
/// The pick pass's third attachment, where the device numbers primitives:
/// the triangle under each texel, plus one.
pub(crate) const PICK_PRIMITIVE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R32Uint;
/// The scene's depth, with the stencil that marks where a solid's cap of
/// section shows (`MeshPipelineMode::SolidCut`). Every device has it; its
/// depth is as fine as a 32-bit float's where the scene's depths gather,
/// toward 1.
pub(crate) const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth24PlusStencil8;
/// The pick pass's depth test, which needs no stencil.
pub(crate) const PICK_DEPTH_TEST_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

/// The scene's shaders with the pick stage that writes the triangle drawn,
/// which needs the device's primitive index.
pub(crate) const PRIMITIVE_PICK_SOURCE: &str = concat!(
    "enable primitive_index;\n",
    include_str!("../shaders/scene.wgsl"),
    include_str!("../shaders/pick_primitive.wgsl"),
);

impl MeshRenderer {
    pub(crate) fn new(
        device: &wgpu::Device,
        color_format: wgpu::TextureFormat,
        msaa_samples: u32,
        polygon_line: bool,
        picks_primitives: bool,
    ) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("scene shaders"),
            source: wgpu::ShaderSource::Wgsl(include_str!("../shaders/scene.wgsl").into()),
        });
        let frame_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("frame uniform"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: wgpu::BufferSize::new(size_of::<FrameUniform>() as u64),
                },
                count: None,
            }],
        });
        let draw_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("draw uniform"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: true,
                        min_binding_size: wgpu::BufferSize::new(size_of::<DrawUniform>() as u64),
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("scene"),
            bind_group_layouts: &[Some(&frame_layout), Some(&draw_layout)],
            immediate_size: 0,
        });
        let frame_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("frame uniform"),
            size: size_of::<FrameUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let frame_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("frame uniform"),
            layout: &frame_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: frame_buffer.as_entire_binding(),
            }],
        });
        let side_frame_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("side pane frame uniform"),
            size: size_of::<FrameUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let side_frame_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("side pane frame uniform"),
            layout: &frame_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: side_frame_buffer.as_entire_binding(),
            }],
        });
        let align = u64::from(device.limits().min_uniform_buffer_offset_alignment);
        let draw_stride = (size_of::<DrawUniform>() as u64).next_multiple_of(align);
        let ramps = crate::ramp::RampAtlas::new(device);
        let (draw_buffer, draw_bind_group) =
            draw_slots(device, &draw_layout, draw_stride, 64, &ramps);

        let pipeline = |mode| {
            mesh_pipeline(
                device,
                &layout,
                &shader,
                color_format,
                msaa_samples,
                mode,
                polygon_line,
            )
        };
        let pick = if picks_primitives {
            let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("pick shaders"),
                source: wgpu::ShaderSource::Wgsl(PRIMITIVE_PICK_SOURCE.into()),
            });
            pick_pipeline(device, &layout, &shader, true)
        } else {
            pick_pipeline(device, &layout, &shader, false)
        };
        Self {
            solid: pipeline(MeshPipelineMode::Solid),
            solid_cut: pipeline(MeshPipelineMode::SolidCut),
            wireframe: pipeline(MeshPipelineMode::WireframeTriangles),
            edges: pipeline(MeshPipelineMode::Edges),
            edges_on_top: pipeline(MeshPipelineMode::EdgesOnTop),
            wireframe_on_top: pipeline(MeshPipelineMode::WireframeTrianglesOnTop),
            translucent: pipeline(MeshPipelineMode::Translucent),
            translucent_front: pipeline(MeshPipelineMode::TranslucentFront),
            on_top: pipeline(MeshPipelineMode::OnTop),
            xray_edges: pipeline(MeshPipelineMode::XrayEdges),
            xray_depth: pipeline(MeshPipelineMode::XrayDepth),
            xray_depth_cut: pipeline(MeshPipelineMode::XrayDepthCut),
            pick,
            picks_primitives,
            frame_buffer,
            frame_bind_group,
            side_frame_buffer,
            side_frame_bind_group,
            draw_layout,
            draw_buffer,
            draw_bind_group,
            draw_stride,
            ramps,
            ramp_groups: Vec::new(),
            body_groups: Vec::new(),
        }
    }

    /// Write the frame's uniform and every body's draw data, one slot per
    /// body in submission order. Both passes read them.
    pub(crate) fn write_uniforms(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        cache: &MeshCache,
        frame: &FrameSubmission,
        viewport: [f32; 2],
    ) {
        queue.write_buffer(
            &self.frame_buffer,
            0,
            bytemuck::bytes_of(&FrameUniform::new(frame, viewport, Pane::Main)),
        );
        if frame.side_pane.is_some() {
            queue.write_buffer(
                &self.side_frame_buffer,
                0,
                bytemuck::bytes_of(&FrameUniform::new(frame, viewport, Pane::Side)),
            );
        }
        let count = frame.bodies.len().max(1) as u64;
        if self.draw_buffer.size() < count * self.draw_stride {
            let slots = count.next_power_of_two();
            (self.draw_buffer, self.draw_bind_group) = draw_slots(
                device,
                &self.draw_layout,
                self.draw_stride,
                slots,
                &self.ramps,
            );
        }
        self.ramp_groups.clear();
        self.ramp_groups.push(self.draw_bind_group.clone());
        self.body_groups.clear();
        let stride = self.draw_stride as usize;
        let mut bytes = vec![0u8; frame.bodies.len() * stride];
        for (i, body) in frame.bodies.iter().enumerate() {
            let line_body = cache.of(body).is_some_and(|c| draws_as_lines(body, c));
            let mut draw = DrawUniform::new(body, &frame.lighting, line_body);
            draw.apply_effects(body, frame.effects);
            if let Some(field) = &body.scalar {
                let row = self.ramps.row(queue, &field.ramp).unwrap_or_else(|| {
                    self.ramps = crate::ramp::RampAtlas::new(device);
                    self.draw_bind_group =
                        draw_group(device, &self.draw_layout, &self.draw_buffer, &self.ramps);
                    self.ramp_groups.push(self.draw_bind_group.clone());
                    self.ramps
                        .row(queue, &field.ramp)
                        .expect("a fresh ramp atlas has room")
                });
                draw.scalar = [
                    field.range[0],
                    field.range[1],
                    field.bands as f32,
                    row as f32,
                ];
                let rgba = |rgb: [f32; 3]| [rgb[0], rgb[1], rgb[2], 0.0];
                draw.under = rgba(field.under);
                draw.over = rgba(field.over);
                draw.none = rgba(field.none);
            }
            self.body_groups.push(self.ramp_groups.len() - 1);
            bytes[i * stride..i * stride + size_of::<DrawUniform>()]
                .copy_from_slice(bytemuck::bytes_of(&draw));
        }
        if !bytes.is_empty() {
            queue.write_buffer(&self.draw_buffer, 0, &bytes);
        }
    }

    fn bind_body(&self, pass: &mut wgpu::RenderPass<'_>, index: usize) {
        let offset = (index as u64 * self.draw_stride) as u32;
        pass.set_bind_group(1, &self.ramp_groups[self.body_groups[index]], &[offset]);
    }

    fn draw_body(&self, pass: &mut wgpu::RenderPass<'_>, cached: &CachedMesh, index: usize) {
        let (Some(vertices), Some(indices)) = (&cached.vertex_buffer, &cached.index_buffer) else {
            return;
        };
        self.bind_body(pass, index);
        pass.set_vertex_buffer(0, vertices.slice(..));
        pass.set_index_buffer(indices.slice(..), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(0..cached.index_count, 0, 0..1);
    }

    fn draw_body_edges(&self, pass: &mut wgpu::RenderPass<'_>, cached: &CachedMesh, index: usize) {
        let Some(segments) = &cached.edge_buffer else {
            return;
        };
        self.bind_body(pass, index);
        pass.set_vertex_buffer(0, segments.slice(..));
        pass.draw(0..6, 0..cached.edge_segments);
    }

    /// The caps of section of the opaque bodies cut with their caps on
    /// the plane, after the solid pass has marked where each shows.
    fn draw_caps(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        cache: &MeshCache,
        frame: &FrameSubmission,
        visible: &[bool],
        opaque: &dyn Fn(&BodySubmission) -> bool,
    ) {
        let mut set = None;
        for (i, body) in frame.bodies.iter().enumerate() {
            let reference = cap_reference(frame, i);
            if reference == 0 || !visible[i] || !opaque(body) {
                continue;
            }
            let Some(cached) = cache.of(body).filter(|c| c.index_count > 0) else {
                continue;
            };
            let depth_only = frame.effects.xray && style_body(body);
            if set != Some(depth_only) {
                pass.set_pipeline(if depth_only {
                    &self.xray_depth_cut
                } else {
                    &self.solid_cut
                });
                set = Some(depth_only);
            }
            pass.set_stencil_reference(reference);
            self.draw_body(pass, cached, i);
        }
        pass.set_stencil_reference(0);
    }

    /// Draw the scene into `pass`, its viewport already set. Every pass
    /// shares one frustum-culling verdict per body.
    pub(crate) fn draw(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        cache: &MeshCache,
        frame: &FrameSubmission,
        viewport: [f32; 2],
        grids: &crate::grid::GridPipeline,
        pane: Pane,
    ) -> DrawStats {
        let phase = if !frame.effects.xray && crate::effects::enabled(frame.effects) {
            ScenePhase::Surfaces
        } else {
            ScenePhase::All
        };
        self.draw_phase(pass, cache, frame, viewport, grids, pane, phase)
    }

    /// Draw protected colours, lines and overlays over the effected scene,
    /// testing against the original model depth, without resubmitting solids.
    pub(crate) fn draw_decorations(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        cache: &MeshCache,
        frame: &FrameSubmission,
        viewport: [f32; 2],
        grids: &crate::grid::GridPipeline,
        pane: Pane,
    ) -> DrawStats {
        if frame.effects.xray || !crate::effects::enabled(frame.effects) {
            return DrawStats::default();
        }
        self.draw_phase(
            pass,
            cache,
            frame,
            viewport,
            grids,
            pane,
            ScenePhase::Decorations,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_phase(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        cache: &MeshCache,
        frame: &FrameSubmission,
        viewport: [f32; 2],
        grids: &crate::grid::GridPipeline,
        pane: Pane,
        phase: ScenePhase,
    ) -> DrawStats {
        let bodies = &frame.bodies;
        if bodies.is_empty() {
            if pane == Pane::Main && phase != ScenePhase::Surfaces {
                grids.draw(pass);
            }
            return DrawStats::default();
        }
        let view_proj = pane.camera(frame).view_proj;
        let planes = frustum_planes(&view_proj);
        let frame_group = self.frame_group(pane);
        let mut stats = DrawStats::default();
        // Below this on-screen size a body's edge hairlines are subpixel
        // noise. Override via PRINTCAD_EDGE_MIN_PX (0 disables it).
        let edge_min_px = std::env::var("PRINTCAD_EDGE_MIN_PX")
            .ok()
            .and_then(|v| v.parse::<f32>().ok())
            .unwrap_or(24.0);
        let visible: Vec<bool> = bodies
            .iter()
            .map(|body| {
                if !pane.draws(frame, body) {
                    return false;
                }
                let outside = cache
                    .of(body)
                    .and_then(|c| placed_bounds(body, c))
                    .is_some_and(|(lo, hi)| aabb_outside_frustum(&planes, lo, hi));
                if outside && phase != ScenePhase::Decorations {
                    stats.bodies_culled += 1;
                }
                !outside
            })
            .collect();
        let edges_eligible: Vec<bool> = bodies
            .iter()
            .zip(&visible)
            .map(|(body, v)| {
                // Line bodies (sketches, wireframes) are all edges: never
                // skipped for size.
                phase != ScenePhase::Surfaces
                    && *v
                    && cache.of(body).is_none_or(|c| {
                        draws_as_lines(body, c)
                            || placed_bounds(body, c).is_none_or(|(lo, hi)| {
                                edge_min_px <= 0.0
                                    || aabb_screen_px(&view_proj, lo, hi, viewport[0], viewport[1])
                                        >= edge_min_px
                            })
                    })
            })
            .collect();
        pass.set_bind_group(0, frame_group, &[]);

        // A set of bodies drawn as faces in one pipeline.
        let faces = |pass: &mut wgpu::RenderPass<'_>,
                     stats: &mut DrawStats,
                     pipeline: &wgpu::RenderPipeline,
                     pick: &dyn Fn(&BodySubmission) -> bool| {
            if !bodies.iter().zip(&visible).any(|(b, v)| *v && pick(b)) {
                return;
            }
            pass.set_pipeline(pipeline);
            for (i, body) in bodies.iter().enumerate() {
                if !visible[i] || !pick(body) {
                    continue;
                }
                let Some(cached) = cache
                    .of(body)
                    .filter(|c| c.index_count > 0 && phase.draws_faces(body, c.index_count))
                else {
                    continue;
                };
                stats.bodies_drawn += 1;
                stats.triangle_indices += u64::from(cached.index_count);
                pass.set_stencil_reference(cap_reference(frame, i));
                self.draw_body(pass, cached, i);
            }
        };

        // Opaque guides and analytical materials retain their normal depth.
        let xray = |b: &BodySubmission| frame.effects.xray && style_body(b);
        let opaque = |b: &BodySubmission| {
            !b.is_wireframe
                && !b.on_top
                && b.opacity >= 1.0
                && !xray(b)
                && cache
                    .of(b)
                    .is_some_and(|c| phase.draws_faces(b, c.index_count))
        };
        faces(pass, &mut stats, &self.solid, &opaque);
        self.draw_caps(pass, cache, frame, &visible, &opaque);

        if frame.effects.xray {
            // The grid lies beneath the translucent model, while ordinary
            // lines and paints draw after its nearest depth is restored.
            if pane == Pane::Main {
                grids.draw(pass);
                pass.set_bind_group(0, frame_group, &[]);
            }
            faces(pass, &mut stats, &self.translucent, &xray);
            if frame.draw_edges && std::env::var_os("PRINTCAD_NO_EDGES").is_none() {
                pass.set_pipeline(&self.xray_edges);
                for (i, body) in bodies.iter().enumerate() {
                    if !edges_eligible[i] || !xray(body) {
                        continue;
                    }
                    let Some(cached) = cache.of(body).filter(|c| c.edge_segments > 0) else {
                        continue;
                    };
                    stats.edge_indices += u64::from(cached.edge_index_count);
                    self.draw_body_edges(pass, cached, i);
                }
            }
            // These draws write no colour and do not count as scene geometry.
            pass.set_pipeline(&self.xray_depth);
            for (i, body) in bodies.iter().enumerate() {
                if !visible[i] || !xray(body) || body.opacity < 1.0 {
                    continue;
                }
                let Some(cached) = cache.of(body).filter(|c| c.index_count > 0) else {
                    continue;
                };
                pass.set_stencil_reference(cap_reference(frame, i));
                self.draw_body(pass, cached, i);
            }
            self.draw_caps(pass, cache, frame, &visible, &|body| {
                xray(body) && body.opacity >= 1.0
            });
        }

        // The frame says whether edges draw (the draw style); the
        // experiment hook PRINTCAD_NO_EDGES=1 forces them off.
        let force_off = !frame.draw_edges || std::env::var_os("PRINTCAD_NO_EDGES").is_some();
        // A line body (a sketch, a guide, a wireframe with edges) is
        // nothing but its edges and draws whatever the style; a solid's
        // boundary edges follow it.
        let draws_edges = |body: &BodySubmission, cached: &CachedMesh| {
            cached.edge_segments > 0 && (draws_as_lines(body, cached) || !force_off)
        };
        // A see-through body drawn one layer deep has its edges drawn after
        // its faces, over them; a wireframe has no faces to wait for.
        let edges_later = |b: &BodySubmission| {
            !b.is_wireframe
                && b.front_only
                && b.opacity < 1.0
                && cache.of(b).is_some_and(|c| !draws_as_lines(b, c))
        };
        let edges_now = |b: &BodySubmission| !b.on_top && !xray(b) && !edges_later(b);
        if bodies.iter().enumerate().any(|(i, b)| {
            edges_eligible[i] && edges_now(b) && cache.of(b).is_some_and(|c| draws_edges(b, c))
        }) {
            pass.set_pipeline(&self.edges);
            // Solids' boundary edges first, then line bodies: a sketch drawn
            // along a solid's own edges ties with them in depth, and the
            // later draw wins the tie, so the sketch shows.
            for lines in [false, true] {
                for (i, body) in bodies.iter().enumerate() {
                    if !edges_eligible[i] || !edges_now(body) {
                        continue;
                    }
                    let Some(cached) = cache
                        .of(body)
                        .filter(|c| draws_edges(body, c) && draws_as_lines(body, c) == lines)
                    else {
                        continue;
                    };
                    stats.edge_indices += u64::from(cached.edge_index_count);
                    self.draw_body_edges(pass, cached, i);
                }
            }
        }

        // A wireframe whose mesh carries no edges (a scan) shows its
        // triangles instead.
        faces(pass, &mut stats, &self.wireframe, &|b| {
            b.is_wireframe && !b.on_top && cache.of(b).is_some_and(|c| c.edge_segments == 0)
        });

        // Grids show through translucent bodies while staying behind their
        // tint. Their pipeline binds its own uniforms at group zero.
        if pane == Pane::Main && !frame.effects.xray && phase != ScenePhase::Surfaces {
            grids.draw(pass);
        }
        pass.set_bind_group(0, frame_group, &[]);

        // Translucent bodies last, over everything opaque and its edges:
        // blended, depth-tested, never writing depth. Those drawn one layer
        // deep come after, in their own pipeline, then their edges.
        let translucent =
            |b: &BodySubmission| !b.is_wireframe && !b.on_top && b.opacity < 1.0 && !xray(b);
        faces(pass, &mut stats, &self.translucent, &|b| {
            translucent(b) && !b.front_only
        });
        faces(pass, &mut stats, &self.translucent_front, &|b| {
            translucent(b) && b.front_only
        });
        let late_edges = |b: &BodySubmission| translucent(b) && edges_later(b);
        if bodies.iter().enumerate().any(|(i, b)| {
            edges_eligible[i] && late_edges(b) && cache.of(b).is_some_and(|c| draws_edges(b, c))
        }) {
            pass.set_pipeline(&self.edges);
            for (i, body) in bodies.iter().enumerate() {
                if !edges_eligible[i] || !late_edges(body) {
                    continue;
                }
                let Some(cached) = cache.of(body).filter(|c| draws_edges(body, c)) else {
                    continue;
                };
                stats.edge_indices += u64::from(cached.edge_index_count);
                self.draw_body_edges(pass, cached, i);
            }
        }

        // Over everything, depth or not.
        faces(pass, &mut stats, &self.on_top, &|b| {
            b.on_top && !b.is_wireframe && cache.of(b).is_some_and(|c| !draws_as_lines(b, c))
        });
        faces(pass, &mut stats, &self.wireframe_on_top, &|b| {
            b.on_top && b.is_wireframe && cache.of(b).is_some_and(|c| c.edge_segments == 0)
        });
        if bodies.iter().enumerate().any(|(i, b)| {
            edges_eligible[i] && b.on_top && cache.of(b).is_some_and(|c| draws_edges(b, c))
        }) {
            pass.set_pipeline(&self.edges_on_top);
            for (i, body) in bodies.iter().enumerate() {
                if !edges_eligible[i] || !body.on_top {
                    continue;
                }
                let Some(cached) = cache.of(body).filter(|c| draws_edges(body, c)) else {
                    continue;
                };
                stats.edge_indices += u64::from(cached.edge_index_count);
                self.draw_body_edges(pass, cached, i);
            }
        }
        stats
    }

    /// The frame uniform a pane's passes read.
    fn frame_group(&self, pane: Pane) -> &wgpu::BindGroup {
        match pane {
            Pane::Main => &self.frame_bind_group,
            Pane::Side => &self.side_frame_bind_group,
        }
    }

    /// Whether the pick pass writes the triangle drawn, into a third
    /// attachment of [`PICK_PRIMITIVE_FORMAT`].
    pub(crate) fn picks_primitives(&self) -> bool {
        self.picks_primitives
    }

    /// Draw every pickable body's id into the pick pass. Only what the host
    /// marked pickable: a selection overlay sits on or above the face it
    /// marks and would take the pick from it.
    pub(crate) fn draw_pick(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        cache: &MeshCache,
        frame: &FrameSubmission,
        pane: Pane,
    ) {
        pass.set_pipeline(&self.pick);
        pass.set_bind_group(0, self.frame_group(pane), &[]);
        for (i, body) in frame.bodies.iter().enumerate() {
            if !body.pickable || !pane.draws(frame, body) {
                continue;
            }
            if let Some(cached) = cache.of(body).filter(|c| c.index_count > 0) {
                self.draw_body(pass, cached, i);
            }
        }
    }
}

/// Which pane of the view a pass draws: the viewport, or the pane beside
/// it, each drawing its own share of the bodies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Pane {
    Main,
    Side,
}

impl Pane {
    /// The pane of `frame` window pixel `(x, y)` lies in.
    pub(crate) fn at(frame: &FrameSubmission, x: u32, y: u32) -> Self {
        if frame
            .side_pane
            .as_ref()
            .is_some_and(|side| side.contains(x, y))
        {
            Pane::Side
        } else {
            Pane::Main
        }
    }

    /// The camera this pane of `frame` draws with.
    pub(crate) fn camera(self, frame: &FrameSubmission) -> crate::PaneCamera {
        match (self, &frame.side_pane) {
            (Pane::Side, Some(side)) => side.camera_in(frame),
            _ => crate::PaneCamera {
                view_proj: frame.view_proj,
                camera_pos: frame.camera_pos,
            },
        }
    }

    /// Where this pane of `frame` sits in the window, `main` being the
    /// viewport's rect.
    pub(crate) fn rect(self, frame: &FrameSubmission, main: ViewportRect) -> ViewportRect {
        match (self, &frame.side_pane) {
            (Pane::Side, Some(side)) => side.rect,
            _ => main,
        }
    }

    /// Whether `body` draws in this pane of `frame`.
    pub(crate) fn draws(self, frame: &FrameSubmission, body: &BodySubmission) -> bool {
        let beside = frame
            .side_pane
            .as_ref()
            .is_some_and(|side| side.bodies.contains(&body.id));
        match self {
            Pane::Main => !beside,
            Pane::Side => beside,
        }
    }
}

/// A uniform buffer of `slots` draw slots and its bind group.
fn draw_slots(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    stride: u64,
    slots: u64,
    ramps: &crate::ramp::RampAtlas,
) -> (wgpu::Buffer, wgpu::BindGroup) {
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("draw uniforms"),
        size: stride * slots,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let bind_group = draw_group(device, layout, &buffer, ramps);
    (buffer, bind_group)
}

fn draw_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    buffer: &wgpu::Buffer,
    ramps: &crate::ramp::RampAtlas,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("draw uniforms"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer,
                    offset: 0,
                    size: wgpu::BufferSize::new(size_of::<DrawUniform>() as u64),
                }),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(&ramps.view),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(&ramps.sampler),
            },
        ],
    })
}

const MESH_ATTRIBUTES: [wgpu::VertexAttribute; 3] =
    wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32x3];
const EDGE_ATTRIBUTES: [wgpu::VertexAttribute; 2] =
    wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3];
const PICK_ATTRIBUTES: [wgpu::VertexAttribute; 1] = wgpu::vertex_attr_array![0 => Float32x3];

fn mesh_pipeline(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    color_format: wgpu::TextureFormat,
    msaa_samples: u32,
    mode: MeshPipelineMode,
    polygon_line: bool,
) -> wgpu::RenderPipeline {
    use MeshPipelineMode as M;
    let edges = matches!(mode, M::Edges | M::EdgesOnTop | M::XrayEdges);
    let wireframe = matches!(mode, M::WireframeTriangles | M::WireframeTrianglesOnTop);
    let vertex_layout = if edges {
        wgpu::VertexBufferLayout {
            array_stride: size_of::<EdgeSegment>() as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &EDGE_ATTRIBUTES,
        }
    } else {
        wgpu::VertexBufferLayout {
            array_stride: size_of::<MeshVertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &MESH_ATTRIBUTES,
        }
    };
    // Wireframes and edges pull slightly toward the camera so `LessEqual`
    // passes against coplanar solid depth. Too much bias and edges show
    // through what should hide them.
    let bias = match mode {
        M::WireframeTriangles | M::WireframeTrianglesOnTop => wgpu::DepthBiasState {
            constant: 1,
            slope_scale: 1.0,
            clamp: 0.0,
        },
        M::Edges | M::EdgesOnTop | M::XrayEdges => wgpu::DepthBiasState {
            constant: -1,
            slope_scale: 0.0,
            clamp: 0.0,
        },
        _ => wgpu::DepthBiasState::default(),
    };
    // Back-face culling is off for solids: STEP files from mainstream CAD
    // exporters regularly contain faces wound inward, and culling them
    // makes holes. The fragment shader shades both sides. A see-through
    // solid of consistent winding shows one layer, and a wireframe its
    // front.
    let cull_mode = match mode {
        M::WireframeTriangles | M::WireframeTrianglesOnTop | M::TranslucentFront => {
            Some(wgpu::Face::Back)
        }
        M::SolidCut | M::XrayDepthCut => Some(wgpu::Face::Front),
        _ => None,
    };
    let polygon_mode = if wireframe && polygon_line {
        wgpu::PolygonMode::Line
    } else {
        wgpu::PolygonMode::Fill
    };
    let (depth_write, depth_compare) = match mode {
        M::Solid | M::XrayDepth => (true, wgpu::CompareFunction::Less),
        M::SolidCut | M::XrayDepthCut => (true, wgpu::CompareFunction::Always),
        M::OnTop | M::EdgesOnTop | M::WireframeTrianglesOnTop => {
            (false, wgpu::CompareFunction::Always)
        }
        M::Translucent | M::TranslucentFront | M::WireframeTriangles | M::Edges | M::XrayEdges => {
            (false, wgpu::CompareFunction::LessEqual)
        }
    };
    let blend =
        (edges || wireframe || matches!(mode, M::Translucent | M::TranslucentFront | M::OnTop))
            .then_some(wgpu::BlendState {
                color: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::SrcAlpha,
                    dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                    operation: wgpu::BlendOperation::Add,
                },
                alpha: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::One,
                    dst_factor: wgpu::BlendFactor::Zero,
                    operation: wgpu::BlendOperation::Add,
                },
            });
    let (vs, fs) = if edges {
        ("vs_edge", "fs_edge")
    } else if wireframe {
        ("vs_mesh", "fs_wire")
    } else if mode == M::XrayDepth {
        ("vs_mesh", "fs_mesh_depth")
    } else if mode == M::XrayDepthCut {
        ("vs_mesh", "fs_mesh_depth_cut")
    } else if mode == M::SolidCut {
        ("vs_mesh", "fs_mesh_cut")
    } else {
        ("vs_mesh", "fs_mesh")
    };
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(&format!("scene {mode:?}")),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some(vs),
            compilation_options: Default::default(),
            buffers: &[Some(vertex_layout)],
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            strip_index_format: None,
            front_face: wgpu::FrontFace::Ccw,
            cull_mode,
            unclipped_depth: false,
            polygon_mode,
            conservative: false,
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: Some(depth_write),
            depth_compare: Some(depth_compare),
            stencil: stencil_of(mode),
            bias,
        }),
        multisample: wgpu::MultisampleState {
            count: msaa_samples,
            mask: !0,
            alpha_to_coverage_enabled: false,
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(fs),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: color_format,
                blend,
                write_mask: if matches!(mode, M::XrayDepth | M::XrayDepthCut) {
                    wgpu::ColorWrites::empty()
                } else {
                    wgpu::ColorWrites::ALL
                },
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

/// The stencil reference of body `i` of `frame`: one to 255 for a body
/// whose cap stands on the clipping plane, zero for any other. Two such
/// bodies share one only past 255 of them.
fn cap_reference(frame: &FrameSubmission, i: usize) -> u32 {
    let capped = |b: &BodySubmission| b.section.solid && !b.section.open && !b.section.uncut;
    if frame.clip_plane.is_none() || !capped(&frame.bodies[i]) {
        return 0;
    }
    let n = frame.bodies[..i].iter().filter(|b| capped(b)).count();
    (n % 255) as u32 + 1
}

/// The solid pass leaves in the stencil, under each pixel, the reference
/// of the body whose back face shows there (zero where a front face
/// does); the cap pass draws a body's cap where its own reference stands.
fn stencil_of(mode: MeshPipelineMode) -> wgpu::StencilState {
    let face = |compare, pass_op| wgpu::StencilFaceState {
        compare,
        fail_op: wgpu::StencilOperation::Keep,
        depth_fail_op: wgpu::StencilOperation::Keep,
        pass_op,
    };
    let (front, back) = match mode {
        MeshPipelineMode::Solid | MeshPipelineMode::XrayDepth => (
            face(wgpu::CompareFunction::Always, wgpu::StencilOperation::Zero),
            face(
                wgpu::CompareFunction::Always,
                wgpu::StencilOperation::Replace,
            ),
        ),
        MeshPipelineMode::SolidCut | MeshPipelineMode::XrayDepthCut => {
            let equal = face(wgpu::CompareFunction::Equal, wgpu::StencilOperation::Keep);
            (equal, equal)
        }
        _ => return wgpu::StencilState::default(),
    };
    wgpu::StencilState {
        front,
        back,
        read_mask: 0xff,
        write_mask: 0xff,
    }
}

fn pick_pipeline(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    primitives: bool,
) -> wgpu::RenderPipeline {
    let target = |format| {
        Some(wgpu::ColorTargetState {
            format,
            blend: None,
            write_mask: wgpu::ColorWrites::ALL,
        })
    };
    let targets = [
        target(PICK_ID_FORMAT),
        target(PICK_DEPTH_FORMAT),
        target(PICK_PRIMITIVE_FORMAT),
    ];
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("pick"),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_pick"),
            compilation_options: Default::default(),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: size_of::<MeshVertex>() as u64,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &PICK_ATTRIBUTES,
            })],
        },
        // Both sides rasterize, as in the scene pass: a face wound inward
        // is drawn all the same, so it must pick all the same.
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            cull_mode: None,
            ..Default::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: PICK_DEPTH_TEST_FORMAT,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::Less),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }),
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(if primitives {
                "fs_pick_primitive"
            } else {
                "fs_pick"
            }),
            compilation_options: Default::default(),
            targets: if primitives { &targets } else { &targets[..2] },
        }),
        multiview_mask: None,
        cache: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uniforms_are_laid_out_as_the_shader_reads_them() {
        // `Frame` in scene.wgsl: a mat4, six vec4s and three lights of two.
        assert_eq!(size_of::<FrameUniform>(), 64 + 16 * 6 + 32 * 3);
        assert_eq!(size_of::<FrameUniform>() % 16, 0);
        // `Draw`: a mat4, nine float vec4s and one uint vec4.
        assert_eq!(size_of::<DrawUniform>(), 64 + 16 * 10);
        assert_eq!(std::mem::offset_of!(DrawUniform, scalar), 112);
        assert_eq!(std::mem::offset_of!(DrawUniform, none), 160);
        assert_eq!(std::mem::offset_of!(DrawUniform, paint), 192);
        assert_eq!(std::mem::offset_of!(DrawUniform, styles), 208);
        assert_eq!(size_of::<MeshVertex>(), 36);
        assert_eq!(size_of::<EdgeSegment>(), 24);
    }

    #[test]
    fn a_uuid_survives_the_round_trip_through_the_id_target() {
        let id = Uuid::new_v4();
        assert_eq!(u32s_to_uuid(uuid_to_u32s(id)), id);
    }

    #[test]
    fn a_box_behind_the_camera_is_culled_and_one_ahead_is_not() {
        // Identity: the visible box is x, y in -1..1 and depth 0..1.
        let m = [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ];
        let planes = frustum_planes(&m);
        assert!(!aabb_outside_frustum(&planes, [-0.5; 3], [0.5; 3]));
        assert!(aabb_outside_frustum(
            &planes,
            [2.0, 2.0, 0.2],
            [3.0, 3.0, 0.4]
        ));
        assert!(aabb_outside_frustum(
            &planes,
            [-0.5, -0.5, -2.0],
            [0.5, 0.5, -1.0]
        ));
        assert!((aabb_screen_px(&m, [-0.5; 3], [0.5; 3], 200.0, 100.0) - 100.0).abs() < 1e-4);
    }

    #[test]
    fn line_and_paint_draws_keep_their_colour_alpha_and_pick_identity() {
        let mut body = BodySubmission {
            scalar: None,
            id: Uuid::new_v4(),
            revision: 0,
            mesh: std::sync::Arc::new(kernel_api::TriMesh::default()),
            color: [0.2, 0.4, 0.6],
            opacity: 1.0,
            highlight: HighlightState::None,
            is_wireframe: false,
            pickable: true,
            on_top: false,
            edge_color: None,
            front_only: false,
            vertex_colors: false,
            instance: None,
            section: Default::default(),
        };
        let lighting = LightingData::default();
        let line = DrawUniform::new(&body, &lighting, true);
        assert_eq!(&line.edge_color[..3], &[0.2, 0.4, 0.6]);
        let solid = DrawUniform::new(&body, &lighting, false);
        assert_eq!(&solid.edge_color[..3], &lighting.edge_line_color);
        assert_eq!(solid.object_id, uuid_to_u32s(body.id));
        assert_eq!(solid.paint, [0, 0, 0, 0]);
        assert_eq!(line.paint, [0, 1, 0, 0]);
        let paints = [
            (HighlightState::SelectedPaint, 1),
            (HighlightState::CandidatePaint, 2),
            (HighlightState::AddedPaint, 3),
            (HighlightState::RemovedPaint, 4),
            (HighlightState::LinkedPaint, 5),
        ];
        for (highlight, pattern) in paints {
            body.highlight = highlight;
            for color in [[0.0; 3], [1.0; 3], [0.2, 0.4, 0.6]] {
                body.color = color;
                for (opacity, alpha) in [(-0.5, 0.0), (0.25, 0.25), (1.5, 1.0)] {
                    body.opacity = opacity;
                    for is_line in [false, true] {
                        let draw = DrawUniform::new(&body, &lighting, is_line);
                        assert_eq!(&draw.face_color[..3], &color, "{highlight:?}");
                        assert_eq!(draw.face_color[3], alpha);
                        assert_eq!(draw.object_id, uuid_to_u32s(body.id));
                        assert_eq!(draw.paint, [pattern, u32::from(is_line), 0, 0]);
                        let edge = if is_line {
                            color
                        } else {
                            lighting.edge_line_color
                        };
                        assert_eq!(&draw.edge_color[..3], &edge);
                    }
                }
            }
        }
        body.scalar = Some(crate::ScalarField {
            values: std::sync::Arc::from([0.0]),
            revision: 0,
            range: [-1.0, 1.0],
            bands: 0,
            ramp: std::sync::Arc::from([[0.0; 3], [1.0; 3]]),
            under: [0.0; 3],
            over: [1.0; 3],
            none: [0.5; 3],
        });
        for (highlight, _) in paints {
            body.highlight = highlight;
            let draw = DrawUniform::new(&body, &lighting, false);
            assert_eq!(draw.paint[0], 0, "a quantitative ramp must remain unmarked");
            assert_eq!(&draw.face_color[..3], &body.color);
        }
    }

    #[test]
    fn style_uniforms_keep_model_identity_selection_and_clipping() {
        let body = model_body();
        let lighting = LightingData::default();
        let plain = DrawUniform::new(&body, &lighting, false);
        for (technical, xray) in [(false, false), (true, false), (false, true), (true, true)] {
            let mut styled = DrawUniform::new(&body, &lighting, false);
            styled.apply_effects(
                &body,
                crate::SceneEffects {
                    technical,
                    xray,
                    ..Default::default()
                },
            );
            assert_eq!(
                styled.styles[..2],
                [technical as u8 as f32, xray as u8 as f32]
            );
            assert_eq!(styled.object_id, plain.object_id);
            assert_eq!(styled.model, plain.model);
            assert_eq!(styled.face_color, plain.face_color);
            assert_eq!(styled.section, plain.section);
            assert_eq!(styled.edge_color[..3], body.edge_color.unwrap());
            if !technical && !xray {
                assert_eq!(bytemuck::bytes_of(&styled), bytemuck::bytes_of(&plain));
            }
        }
    }

    #[test]
    fn xray_keeps_imported_colour_variation_and_original_opacity() {
        let lighting = LightingData::default();
        for (vertex_colors, opacity) in [(false, 1.0), (true, 1.0), (false, 0.65), (true, 0.65)] {
            let mut body = model_body();
            body.opacity = opacity;
            body.vertex_colors = vertex_colors;
            std::sync::Arc::make_mut(&mut body.mesh).colors =
                vec![[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
            let plain = DrawUniform::new(&body, &lighting, false);
            let mut styled = plain;
            styled.apply_effects(
                &body,
                crate::SceneEffects {
                    technical: true,
                    xray: true,
                    ..Default::default()
                },
            );
            assert_eq!(styled.styles[..2], [0.0, 1.0]);
            assert_eq!(styled.face_color, plain.face_color);
            assert_eq!(styled.face_color[3], opacity);
            assert_eq!(styled.edge_color, plain.edge_color);
        }
    }

    #[test]
    fn style_uniforms_leave_special_materials_and_lines_untouched() {
        let effects = crate::SceneEffects {
            technical: true,
            xray: true,
            ..Default::default()
        };
        let lighting = LightingData::default();
        let base = model_body();
        let changes: [fn(&mut BodySubmission); 7] = [
            |b: &mut BodySubmission| b.pickable = false,
            |b: &mut BodySubmission| b.opacity = 0.0,
            |b: &mut BodySubmission| b.is_wireframe = true,
            |b: &mut BodySubmission| b.on_top = true,
            |b: &mut BodySubmission| b.front_only = true,
            |b: &mut BodySubmission| {
                let mesh = std::sync::Arc::make_mut(&mut b.mesh);
                mesh.indices.clear();
                mesh.edges = vec![0, 1];
            },
            |b: &mut BodySubmission| {
                b.scalar = Some(crate::ScalarField {
                    values: vec![0.0; 3].into(),
                    revision: 1,
                    range: [0.0, 1.0],
                    bands: 0,
                    ramp: vec![[0.0; 3], [1.0; 3]].into(),
                    under: [0.0; 3],
                    over: [1.0; 3],
                    none: [0.5; 3],
                });
            },
        ];
        for change in changes {
            let mut body = base.clone();
            change(&mut body);
            let plain = DrawUniform::new(&body, &lighting, false);
            let mut styled = plain;
            styled.apply_effects(&body, effects);
            assert_eq!(bytemuck::bytes_of(&styled), bytemuck::bytes_of(&plain));
            let index_count = body.mesh.indices.len() as u32;
            assert!(!ScenePhase::Surfaces.draws_faces(&body, index_count));
            assert!(ScenePhase::Decorations.draws_faces(&body, index_count));
        }
        let mut ordinary = base;
        ordinary.edge_color = None;
        let mut styled = DrawUniform::new(&ordinary, &lighting, false);
        styled.apply_effects(&ordinary, effects);
        assert!(styled.edge_color[..3].iter().all(|c| *c < 0.08));
        assert!(ScenePhase::Surfaces.draws_faces(&ordinary, 3));
        assert!(!ScenePhase::Decorations.draws_faces(&ordinary, 3));
    }

    #[test]
    fn depth_effect_phases_submit_each_face_once_and_protect_material_colours() {
        let changes: [fn(&mut BodySubmission); 5] = [
            |_| {},
            |b| b.opacity = 0.5,
            |b| b.vertex_colors = true,
            |b| std::sync::Arc::make_mut(&mut b.mesh).colors = vec![[1.0, 0.0, 0.0]; 3],
            |b| b.pickable = false,
        ];
        for (i, change) in changes.into_iter().enumerate() {
            let mut body = model_body();
            change(&mut body);
            let before = ScenePhase::Surfaces.draws_faces(&body, 3);
            let after = ScenePhase::Decorations.draws_faces(&body, 3);
            assert_eq!(before as u8 + after as u8, 1);
            assert_eq!(before, i == 0);
            assert!(ScenePhase::All.draws_faces(&body, 3));
        }
        let body = model_body();
        assert!(!ScenePhase::Surfaces.draws_faces(&body, 0));
        assert!(ScenePhase::Decorations.draws_faces(&body, 0));
    }

    fn model_body() -> BodySubmission {
        BodySubmission {
            id: Uuid::new_v4(),
            revision: 1,
            mesh: std::sync::Arc::new(kernel_api::TriMesh {
                positions: vec![[-0.5, -0.5, 0.2], [0.5, -0.5, 0.2], [0.0, 0.5, 0.2]],
                indices: vec![0, 1, 2],
                ..Default::default()
            }),
            scalar: None,
            color: [0.2, 0.4, 0.6],
            opacity: 1.0,
            highlight: HighlightState::HoveredAndSelected,
            is_wireframe: false,
            pickable: true,
            on_top: false,
            edge_color: Some([0.4, 0.1, 0.2]),
            front_only: false,
            vertex_colors: false,
            instance: Some(crate::MeshInstance {
                key: Uuid::new_v4(),
                transform: IDENTITY,
            }),
            section: crate::SectionLook {
                hatch: Some(0.7),
                solid: true,
                ..Default::default()
            },
        }
    }
}
