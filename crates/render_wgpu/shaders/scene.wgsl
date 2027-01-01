// The scene's shaders: shaded solids, face-boundary edges, the pick pass
// and the blit that puts the cached scene under the UI.
//
// The camera's `view_proj` is built for a framebuffer whose Y runs down
// (the app's convention); wgpu's clip space has Y up, so every vertex stage
// flips Y on the way out. Depth runs 0 to 1.
//
// The clipping plane is applied per fragment, by discarding what lies on its
// far side, so it works on every backend, the web's included. A wedge's
// second plane narrows the cut to what lies behind both.

struct Light {
    // xyz = direction, w = intensity.
    direction_intensity: vec4<f32>,
    // rgb = colour, a = enabled (>= 0.5).
    color_enabled: vec4<f32>,
}

// Written once per frame.
struct Frame {
    view_proj: mat4x4<f32>,
    camera_pos: vec4<f32>,
    light_main: Light,
    light_back: Light,
    light_fill: Light,
    // rgb = ambient colour times intensity.
    ambient: vec4<f32>,
    // x = specular exponent, y = specular intensity.
    shading: vec4<f32>,
    // Keeps dot(xyz, p) + w >= 0; (0, 0, 0, 1) keeps everything.
    clip_plane: vec4<f32>,
    // With the clipping plane, only what both have below zero is cut;
    // (0, 0, 0, -1) leaves the clipping plane alone.
    clip_wedge: vec4<f32>,
    // xy = the viewport's size in pixels, z = the edge width in pixels.
    viewport: vec4<f32>,
}

// One per body, at a dynamic offset.
struct Draw {
    // The body's mesh to the scene: identity, or the rigid motion of a
    // body drawing a mesh it shares.
    model: mat4x4<f32>,
    // rgb = the body's colour, highlight mixed in; a = opacity.
    face_color: vec4<f32>,
    // rgb = its edges' colour; a = 1 when a see-through draw keeps its
    // mesh's own colours.
    edge_color: vec4<f32>,
    // The body's id, its UUID as four words.
    object_id: vec4<u32>,
    scalar: vec4<f32>,
    under: vec4<f32>,
    over: vec4<f32>,
    none: vec4<f32>,
    // x = 1: an open shell, its inside lit; y = the cap's hatch angle;
    // z = 1: the cap is hatched; w = 1: the clipping plane leaves it whole.
    section: vec4<f32>,
    // x = neutral paint pattern; y = 1 for edges carrying a line body's alpha.
    paint: vec4<u32>,
    // x = technical illustration, y = translucent X-ray; model bodies only.
    styles: vec4<f32>,
}

@group(0) @binding(0) var<uniform> frame: Frame;
@group(1) @binding(0) var<uniform> draw: Draw;
@group(1) @binding(1) var ramp: texture_2d<f32>;
@group(1) @binding(2) var ramp_sampler: sampler;

fn to_clip(p: vec3<f32>) -> vec4<f32> {
    var c = frame.view_proj * vec4<f32>(p, 1.0);
    c.y = -c.y;
    return c;
}

fn placed(p: vec3<f32>) -> vec3<f32> {
    return (draw.model * vec4<f32>(p, 1.0)).xyz;
}

fn clip_distance(plane: vec4<f32>, p: vec3<f32>) -> f32 {
    return dot(plane.xyz, p) + plane.w;
}

fn cut_away(p: vec3<f32>) -> bool {
    return draw.section.w < 0.5
        && clip_distance(frame.clip_plane, p) < 0.0
        && clip_distance(frame.clip_wedge, p) < 0.0;
}

// Whether the cap seen at `p`, the inside of a cut solid, lies on the
// wedge's second plane: where the ray from the eye leaves the cut-away
// region, which is where the first of the two distances turns positive.
fn on_wedge_cap(p: vec3<f32>) -> bool {
    if (dot(frame.clip_wedge.xyz, frame.clip_wedge.xyz) == 0.0) {
        return false;
    }
    let eye = frame.camera_pos.xyz;
    let leaves = array<f32, 2>(
        leaving(clip_distance(frame.clip_plane, eye), clip_distance(frame.clip_plane, p)),
        leaving(clip_distance(frame.clip_wedge, eye), clip_distance(frame.clip_wedge, p)),
    );
    return leaves[1] < leaves[0];
}

// How far along from the eye (0) to the point (1) a distance going from
// `at_eye` to `at_point` turns non-negative; past 1 when it never does.
fn leaving(at_eye: f32, at_point: f32) -> f32 {
    if (at_point < 0.0) {
        return 2.0;
    }
    if (at_eye >= 0.0) {
        return 0.0;
    }
    return at_eye / (at_eye - at_point);
}

// Whether the clipping plane cuts this body, so its inside shows as a cap.
fn is_cut() -> bool {
    return draw.section.w < 0.5 && dot(frame.clip_plane.xyz, frame.clip_plane.xyz) > 0.0;
}

// Sparse marks in physical pixels, independent of projection and mesh scale.
// Line bodies use distance along/across the screen-space edge, so a line
// parallel to a pattern's rows still carries the cue.
fn paint_color(color: vec3<f32>, pixel: vec2<f32>) -> vec3<f32> {
    if (draw.paint.x == 0u) {
        return color;
    }
    let cell = (fract(pixel / 16.0 + vec2<f32>(0.5)) - vec2<f32>(0.5)) * 16.0;
    var distance = 1.0;
    switch draw.paint.x {
        case 1u: {
            let dot_cell = (fract(pixel / 12.0 + vec2<f32>(0.5)) - vec2<f32>(0.5)) * 12.0;
            distance = length(dot_cell) - 1.25;
        }
        case 2u: {
            let stripe = fract(dot(pixel, vec2<f32>(0.70710678)) / 12.0);
            distance = min(stripe, 1.0 - stripe) * 12.0 - 0.65;
        }
        case 3u: {
            let p = abs(cell);
            distance = min(max(p.x - 3.0, p.y - 0.65), max(p.x - 0.65, p.y - 3.0));
        }
        case 4u: {
            let p = abs(cell);
            distance = max(p.x - 3.0, p.y - 0.65);
        }
        case 5u: {
            let pair = abs((fract(pixel.x / 14.0 + 0.5) - 0.5) * 14.0);
            distance = abs(pair - 1.5) - 0.55;
        }
        default: {
            return color;
        }
    }
    let mark = 1.0 - smoothstep(0.0, 0.6, distance);
    let luminance = dot(color, vec3<f32>(0.2126, 0.7152, 0.0722));
    let ink = select(vec3<f32>(1.0), vec3<f32>(0.0), luminance > 0.45);
    return mix(color, ink, 0.38 * mark);
}

// ---------------------------------------------------------------- solids

struct MeshOut {
    @builtin(position) position: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec3<f32>,
}

@vertex
fn vs_mesh(
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec3<f32>,
) -> MeshOut {
    var out: MeshOut;
    let world = placed(position);
    out.position = to_clip(world);
    out.world = world;
    out.normal = (draw.model * vec4<f32>(normal, 0.0)).xyz;
    out.color = color;
    return out;
}

fn lambert(light: Light, normal: vec3<f32>) -> vec3<f32> {
    if (light.color_enabled.a < 0.5) {
        return vec3<f32>(0.0);
    }
    let dir = normalize(light.direction_intensity.xyz);
    let ndotl = max(dot(normal, dir), 0.0);
    return light.color_enabled.rgb * light.direction_intensity.w * ndotl;
}

// Blinn-Phong highlight; stronger than Lambert alone for a shaded solid.
fn spec_one(light: Light, normal: vec3<f32>, half_vec: vec3<f32>, shininess: f32) -> vec3<f32> {
    if (light.color_enabled.a < 0.5) {
        return vec3<f32>(0.0);
    }
    let ndoth = max(dot(normal, half_vec), 0.0);
    return pow(ndoth, shininess) * light.direction_intensity.w * light.color_enabled.rgb;
}

fn scalar_color(v: f32, unmeasured: f32) -> vec3<f32> {
    if (unmeasured > 0.5) {
        return draw.none.rgb;
    }
    var t = (v - draw.scalar.x) / (draw.scalar.y - draw.scalar.x);
    if (t < 0.0) {
        return draw.under.rgb;
    }
    if (t > 1.0) {
        return draw.over.rgb;
    }
    // A band's middle, the range's top value in the last band, as
    // `metrology::ramp::span` places it (pinned by `ramp.rs`'s tests).
    if (draw.scalar.z > 0.0) {
        t = (min(floor(t * draw.scalar.z), draw.scalar.z - 1.0) + 0.5) / draw.scalar.z;
    }
    return textureSampleLevel(ramp, ramp_sampler, vec2<f32>(t, (draw.scalar.w + 0.5) / 16.0), 0.0).rgb;
}

@fragment
fn fs_mesh(in: MeshOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    return shade_mesh(in, front, draw.scalar.w >= 0.0);
}

// A solid's cap of section on the clipping plane: its back faces, drawn
// where the solid pass's stencil says its inside is what shows, at the
// depth of the point on the plane in front of them, so the cap hides what
// lies behind it (the inside's edges) as a face there would.
struct CutOut {
    @location(0) color: vec4<f32>,
    @builtin(frag_depth) depth: f32,
}

@fragment
fn fs_mesh_cut(in: MeshOut, @builtin(front_facing) front: bool) -> CutOut {
    var out: CutOut;
    out.color = shade_mesh(in, front, draw.scalar.w >= 0.0);
    out.depth = cap_depth(in);
    return out;
}

// X-ray colour draws every layer first; these stages restore occlusion
// for ordinary lines and overlays without painting over that colour.
@fragment
fn fs_mesh_depth(in: MeshOut) -> @location(0) vec4<f32> {
    if (cut_away(in.world)) {
        discard;
    }
    return vec4<f32>(0.0);
}

@fragment
fn fs_mesh_depth_cut(in: MeshOut) -> CutOut {
    if (cut_away(in.world)) {
        discard;
    }
    var out: CutOut;
    out.color = vec4<f32>(0.0);
    out.depth = cap_depth(in);
    return out;
}

fn cap_depth(in: MeshOut) -> f32 {
    var plane = frame.clip_plane;
    if (on_wedge_cap(in.world)) {
        plane = frame.clip_wedge;
    }
    return clamp(plane_depth(plane, in.world), 0.0, in.position.z);
}

// The depth of the point on `plane` that the same pixel as `p` sees: along
// the line of world points the view projects onto that pixel, whatever
// the projection.
fn plane_depth(plane: vec4<f32>, p: vec3<f32>) -> f32 {
    let m = frame.view_proj;
    let c = m * vec4<f32>(p, 1.0);
    let r0 = vec3<f32>(m[0][0], m[1][0], m[2][0]);
    let r1 = vec3<f32>(m[0][1], m[1][1], m[2][1]);
    let r3 = vec3<f32>(m[0][3], m[1][3], m[2][3]);
    // Moving along `ray` keeps x / w and y / w where they are.
    let ray = cross(c.w * r0 - c.x * r3, c.w * r1 - c.y * r3);
    let along = dot(plane.xyz, ray);
    if (abs(along) < 1e-12) {
        return c.z / c.w;
    }
    let q = p - ray * (clip_distance(plane, p) / along);
    let cq = m * vec4<f32>(q, 1.0);
    if (cq.w <= 0.0) {
        return 0.0;
    }
    return cq.z / cq.w;
}

@fragment
fn fs_wire(in: MeshOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    return shade_mesh(in, front, false);
}

fn shade_mesh(in: MeshOut, front: bool, mapped: bool) -> vec4<f32> {
    if (cut_away(in.world)) {
        discard;
    }
    // A translucent draw is paint over a surface: its colour is the paint's
    // alone, not the material's underneath.
    let tint = draw.face_color;
    var opacity = tint.a;
    if (draw.styles.y > 0.5) {
        opacity *= 0.14;
    }
    var albedo = in.color * tint.rgb;
    if ((tint.a < 1.0 && draw.edge_color.a < 0.5 && draw.styles.y < 0.5) || draw.scalar.w >= 0.0) {
        albedo = tint.rgb;
    }
    if (mapped) {
        albedo = scalar_color(in.color.x, in.color.y);
    }
    // Under a clipping plane, the inside of a cut solid shows through the
    // cut: its back faces draw as a flat, darker section so the cut reads
    // as material rather than as a hollow shell.
    // An open shell (a scan) has no inside to show: its back faces draw
    // lit, as the shell they are.
    if (!front && is_cut() && draw.section.x < 0.5) {
        // The wedge's two caps take two shades, so its corner reads.
        var cap = albedo * select(0.55, 0.42, on_wedge_cap(in.world));
        if (draw.section.z > 0.5) {
            let along = dot(in.position.xy, vec2<f32>(cos(draw.section.y), sin(draw.section.y)));
            if (fract(along / 8.0) < 0.2) {
                cap = albedo * 0.32;
            }
        }
        return vec4<f32>(paint_color(cap, in.position.xy), opacity);
    }
    var n = normalize(in.normal);
    if (!front) {
        n = -n;
    }
    let view_dir = normalize(frame.camera_pos.xyz - in.world);
    let shininess = max(frame.shading.x, 1.0);
    let spec_k = frame.shading.y;

    let diffuse = frame.ambient.rgb
        + lambert(frame.light_main, n)
        + lambert(frame.light_back, n)
        + lambert(frame.light_fill, n);

    if (mapped) {
        return vec4<f32>(mix(albedo, albedo * diffuse, 0.6), tint.a);
    }
    if (draw.styles.x > 0.5) {
        // Discrete paper-and-ink tones describe form without a glossy lobe.
        // The material tint carries selection and hover through every band.
        let lightness = dot(diffuse, vec3<f32>(0.2126, 0.7152, 0.0722));
        var tone = 0.42;
        if (lightness > 0.30) { tone = 0.62; }
        if (lightness > 0.60) { tone = 0.82; }
        if (lightness > 0.90) { tone = 0.96; }
        let facing = abs(dot(n, view_dir));
        tone *= mix(0.78, 1.0, smoothstep(0.0, 0.28, facing));
        let paper = mix(vec3<f32>(0.94, 0.96, 1.0), albedo, 0.55);
        let ink = albedo * 0.12 + vec3<f32>(0.025, 0.035, 0.055);
        return vec4<f32>(paint_color(mix(ink, paper, tone), in.position.xy), opacity);
    }
    if (draw.styles.y > 0.5) {
        // Every front, rear and interior layer blends without writing depth.
        // Grazing surfaces carry more density; face centres stay see-through.
        let facing = abs(dot(n, view_dir));
        let density = mix(0.7, 1.6, (1.0 - facing) * (1.0 - facing));
        let color = clamp(albedo * (0.65 + 0.35 * facing), vec3<f32>(0.0), vec3<f32>(1.0));
        return vec4<f32>(paint_color(color, in.position.xy), opacity * density);
    }
    var spec_sum = vec3<f32>(0.0);
    if (spec_k > 1e-6) {
        let l0 = normalize(frame.light_main.direction_intensity.xyz);
        let l1 = normalize(frame.light_back.direction_intensity.xyz);
        let l2 = normalize(frame.light_fill.direction_intensity.xyz);
        spec_sum += spec_one(frame.light_main, n, normalize(l0 + view_dir), shininess);
        spec_sum += spec_one(frame.light_back, n, normalize(l1 + view_dir), shininess);
        spec_sum += spec_one(frame.light_fill, n, normalize(l2 + view_dir), shininess);
    }
    // Neutral grey specular tint, not multiplied by the albedo.
    let spec_tint = vec3<f32>(0.52);
    let color = clamp(albedo * diffuse + spec_k * spec_tint * spec_sum, vec3<f32>(0.0), vec3<f32>(1.0));
    return vec4<f32>(paint_color(color, in.position.xy), tint.a);
}

// ----------------------------------------------------------------- edges

// Edges are pulled toward the eye so they win the depth tie with the faces
// they bound: half of a line's width lies over a face, which a face seen at
// a slant would otherwise cover. The pull is this many pixels' worth of
// distance where the line stands, so a line keeps its width near the eye
// and far from it, in any window. Keep it small: a large pull lets lines
// show through what should hide them.
const EDGE_PULL_PX: f32 = 3.0;

// `c`'s z (in clip space) moved `px` pixels' worth toward the eye. The
// view's height in clip space per unit of distance is the length of the
// matrix's y row (1 / tan of half the field of view, or 2 / the height an
// orthographic view shows), so a pixel spans `2 / (y_row * height)` of the
// distance to the eye, or of a unit in an orthographic view.
fn pulled_z(c: vec4<f32>, px: f32) -> f32 {
    let m = frame.view_proj;
    let y_row = length(vec3<f32>(m[0][1], m[1][1], m[2][1]));
    let z_row = vec3<f32>(m[0][2], m[1][2], m[2][2]);
    let w_row = vec3<f32>(m[0][3], m[1][3], m[2][3]);
    let span = px * 2.0 / (y_row * frame.viewport.y);
    if (length(w_row) > 0.5) {
        // Perspective: z = a w + b, the eye at w = 0 has z = b, and moving
        // a share k of the way to it adds k b.
        let b = c.z - dot(z_row, w_row) * c.w;
        return c.z + span * b;
    }
    return c.z - span * length(z_row) * c.w;
}

struct EdgeOut {
    @builtin(position) position: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) @interpolate(linear) line_pixel: vec2<f32>,
}

// Each edge segment is one instance, drawn as a quad of six vertices the
// width of `frame.viewport.z` pixels, with square ends so a chain of
// segments meets without gaps at its corners. GPUs draw one-pixel lines
// only, on the web always; a quad draws any width everywhere.
@vertex
fn vs_edge(
    @builtin(vertex_index) vertex: u32,
    @location(0) a_own: vec3<f32>,
    @location(1) b_own: vec3<f32>,
) -> EdgeOut {
    var out: EdgeOut;
    let a = placed(a_own);
    let b = placed(b_own);
    var ca = to_clip(a);
    var cb = to_clip(b);
    var wa = a;
    var wb = b;
    // Clip the segment to the near plane (z >= 0) before dividing by w.
    if (ca.z < 0.0 && cb.z < 0.0) {
        out.position = vec4<f32>(2.0, 2.0, 2.0, 1.0);
        out.world = a;
        out.line_pixel = vec2<f32>(0.0);
        return out;
    }
    if (ca.z < 0.0) {
        let t = ca.z / (ca.z - cb.z);
        ca = mix(ca, cb, t);
        wa = mix(a, b, t);
    }
    if (cb.z < 0.0) {
        let t = cb.z / (cb.z - ca.z);
        cb = mix(cb, ca, t);
        wb = mix(b, a, t);
    }
    let half_size = frame.viewport.xy * 0.5;
    let sa = ca.xy / ca.w * half_size;
    let sb = cb.xy / cb.w * half_size;
    var dir = sb - sa;
    let len = length(dir);
    if (len < 1e-6) {
        dir = vec2<f32>(1.0, 0.0);
    } else {
        dir = dir / len;
    }
    // The width is measured along the screen axis nearer the line's
    // direction, as GPUs draw wide lines: a diagonal reads as thin as it
    // always has rather than heavier.
    let width = select(frame.viewport.z, max(frame.viewport.z, 3.0), draw.paint.x != 0u && draw.paint.y != 0u);
    let half_width = width * 0.5 * max(abs(dir.x), abs(dir.y));
    // Corners, as two triangles: 0 1 2, 2 1 3. Even corners lie on one
    // side of the segment, odd on the other; 2 and 3 are at `b`.
    var corners = array<u32, 6>(0u, 1u, 2u, 2u, 1u, 3u);
    let corner = corners[vertex % 6u];
    let at_b = corner >= 2u;
    let side = select(-1.0, 1.0, (corner & 1u) == 1u);
    let along = select(-1.0, 1.0, at_b);
    var c = select(ca, cb, at_b);
    let offset_px = vec2<f32>(-dir.y, dir.x) * side * half_width + dir * along * half_width;
    c = vec4<f32>(c.xy + offset_px / half_size * c.w, pulled_z(c, EDGE_PULL_PX), c.w);
    out.position = c;
    out.world = select(wa, wb, at_b);
    out.line_pixel = vec2<f32>(select(0.0, len, at_b) + along * half_width, side * half_width);
    return out;
}

@fragment
fn fs_edge(in: EdgeOut) -> @location(0) vec4<f32> {
    if (cut_away(in.world)) {
        discard;
    }
    if (draw.paint.y != 0u) {
        return vec4<f32>(paint_color(draw.edge_color.rgb, in.line_pixel), draw.face_color.a);
    }
    return vec4<f32>(draw.edge_color.rgb, select(1.0, 0.5, draw.styles.y > 0.5));
}

// ------------------------------------------------------------------ pick

struct PickOut {
    @builtin(position) position: vec4<f32>,
    @location(0) world: vec3<f32>,
}

@vertex
fn vs_pick(@location(0) position: vec3<f32>) -> PickOut {
    var out: PickOut;
    let world = placed(position);
    out.position = to_clip(world);
    out.world = world;
    return out;
}

struct PickTexel {
    @location(0) id: vec4<u32>,
    // The fragment's depth again, its bits in a colour target: a depth
    // texture cannot be copied in part, and the readback wants only the
    // cursor's neighbourhood. An integer target, since GL hardware cannot
    // render to a float one.
    @location(1) depth: u32,
}

// The body's id and its depth; the depth test keeps the nearest.
@fragment
fn fs_pick(in: PickOut) -> PickTexel {
    if (cut_away(in.world)) {
        discard;
    }
    var texel: PickTexel;
    texel.id = draw.object_id;
    texel.depth = bitcast<u32>(in.position.z);
    return texel;
}
