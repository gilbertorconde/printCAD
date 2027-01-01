// Source-depth declarations are specialized for single-sample or MSAA input.
// The depth resolve runs once, so neighborhood filters always load one value.
struct Effects {
    view_proj: mat4x4<f32>,
    inverse: mat4x4<f32>,
    viewport: vec4<f32>,
    ground_center_radius: vec4<f32>,
    ground_normal_enabled: vec4<f32>,
    options: vec4<f32>,
}

@group(0) @binding(0) var scene: texture_2d<f32>;
@group(0) @binding(1) var depths: texture_2d<f32>;
@group(0) @binding(2) var<uniform> effects: Effects;

@vertex
fn vs_effects(@builtin(vertex_index) vertex: u32) -> @builtin(position) vec4<f32> {
    let x = f32((vertex << 1u) & 2u);
    let y = f32(vertex & 2u);
    return vec4<f32>(x * 2.0 - 1.0, y * 2.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs_resolve(@builtin(position) position: vec4<f32>) -> @location(0) f32 {
    return load_source_depth(vec2<i32>(position.xy));
}

@fragment
fn fs_restore(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    return textureLoad(scene, vec2<i32>(position.xy), 0);
}

fn inside(pixel: vec2<f32>) -> bool {
    return all(pixel >= effects.viewport.xy)
        && all(pixel < effects.viewport.xy + effects.viewport.zw);
}

fn depth_at(pixel: vec2<f32>) -> f32 {
    if (!inside(pixel)) {
        return 1.0;
    }
    return textureLoad(depths, vec2<i32>(pixel), 0).r;
}

// The submitted matrix already includes the framebuffer's Y-down convention.
fn world_at(pixel: vec2<f32>, depth: f32) -> vec3<f32> {
    let uv = (pixel - effects.viewport.xy) / effects.viewport.zw;
    let world = effects.inverse * vec4<f32>(uv * 2.0 - 1.0, depth, 1.0);
    return world.xyz / world.w;
}

fn project(world: vec3<f32>) -> vec4<f32> {
    let clip = effects.view_proj * vec4<f32>(world, 1.0);
    let ndc = clip.xyz / clip.w;
    return vec4<f32>(effects.viewport.xy + (ndc.xy + 1.0) * 0.5 * effects.viewport.zw, ndc.z, clip.w);
}

const DIRECTIONS = array<vec2<f32>, 8>(
    vec2<f32>(1.0, 0.0), vec2<f32>(0.707107, 0.707107),
    vec2<f32>(0.0, 1.0), vec2<f32>(-0.707107, 0.707107),
    vec2<f32>(-1.0, 0.0), vec2<f32>(-0.707107, -0.707107),
    vec2<f32>(0.0, -1.0), vec2<f32>(0.707107, -0.707107),
);

fn surface_normal(pixel: vec2<f32>, world: vec3<f32>, depth: f32) -> vec3<f32> {
    let right = pixel + vec2<f32>(1.0, 0.0);
    let left = pixel - vec2<f32>(1.0, 0.0);
    let down = pixel + vec2<f32>(0.0, 1.0);
    let up = pixel - vec2<f32>(0.0, 1.0);
    // Prefer the neighbor on the same surface at depth discontinuities.
    var dx = world_at(right, depth_at(right)) - world;
    var dy = world_at(down, depth_at(down)) - world;
    if (abs(depth_at(left) - depth) < abs(depth_at(right) - depth)) {
        dx = world - world_at(left, depth_at(left));
    }
    if (abs(depth_at(up) - depth) < abs(depth_at(down) - depth)) {
        dy = world - world_at(up, depth_at(up));
    }
    let cross_normal = cross(dx, dy);
    let ray = world_at(pixel, 0.9999) - world_at(pixel, 0.0);
    if (dot(cross_normal, cross_normal) < 1e-30) {
        return -normalize(ray);
    }
    let normal = normalize(cross_normal);
    return normal * select(1.0, -1.0, dot(normal, ray) > 0.0);
}

fn ambient_occlusion(pixel: vec2<f32>, world: vec3<f32>, depth: f32, footprint: f32) -> f32 {
    let radius = effects.options.z;
    if (radius <= 0.0) {
        return 0.0;
    }
    let normal = surface_normal(pixel, world, depth);
    let pixel_radius = clamp(radius / footprint, 2.0, 48.0);
    var occlusion = 0.0;
    for (var i = 0u; i < 16u; i++) {
        let fraction = select(0.45, 1.0, i >= 8u);
        let sample_pixel = floor(pixel + DIRECTIONS[i % 8u] * pixel_radius * fraction) + 0.5;
        let sample_depth = depth_at(sample_pixel);
        if (sample_depth < 1.0) {
            let delta = world_at(sample_pixel, sample_depth) - world;
            let distance = length(delta);
            if (distance > footprint * 0.5 && distance < radius) {
                let cosine = max(dot(normal, delta / distance) - 0.12, 0.0);
                occlusion += cosine * (1.0 - smoothstep(radius * 0.25, radius, distance));
            }
        }
    }
    return min(occlusion * 0.045, 0.18);
}

fn silhouette(pixel: vec2<f32>, world: vec3<f32>, footprint: f32) -> f32 {
    let width = effects.options.x;
    var edge = 0.0;
    for (var r = 1u; r <= 4u; r++) {
        if (f32(r) > ceil(width)) {
            break;
        }
        for (var i = 0u; i < 8u; i++) {
            let sample_pixel = floor(pixel + DIRECTIONS[i] * f32(r)) + 0.5;
            // A pane boundary is not an object silhouette.
            if (!inside(sample_pixel)) {
                continue;
            }
            let sample_depth = depth_at(sample_pixel);
            var boundary = sample_depth >= 1.0;
            if (!boundary) {
                let difference = length(world_at(sample_pixel, sample_depth) - world);
                boundary = difference > max(effects.options.z * 0.5, footprint * f32(r) * 4.0);
            }
            if (boundary) {
                edge = max(edge, clamp(width - f32(r) + 1.0, 0.0, 1.0));
            }
        }
    }
    return edge;
}

// March a small cone from the floor toward the normal. Occluders come from
// visible model depths, not the bounding sphere; gaps retain their light.
fn floor_shadow(floor_world: vec3<f32>, normal: vec3<f32>, radius: f32) -> f32 {
    let center = effects.ground_center_radius.xyz;
    let tangent_seed = select(vec3<f32>(1.0, 0.0, 0.0), vec3<f32>(0.0, 1.0, 0.0), abs(normal.x) > 0.8);
    let u = normalize(cross(normal, tangent_seed));
    let v = cross(normal, u);
    var shadow = 0.0;
    for (var i = 0u; i < 8u; i++) {
        let disk = DIRECTIONS[i] * radius * 0.045;
        let offset = u * disk.x + v * disk.y;
        var blocked = 0.0;
        for (var step = 1u; step <= 10u; step++) {
            let height = radius * (f32(step) - 0.5) * 0.2;
            let probe = floor_world + normal * height + offset * (0.35 + height / radius);
            let projected = project(probe);
            if (projected.w <= 0.0 || projected.z < 0.0 || projected.z >= 1.0 || !inside(projected.xy)) {
                continue;
            }
            let sample_pixel = floor(projected.xy) + 0.5;
            let sample_depth = depth_at(sample_pixel);
            if (sample_depth >= 1.0 || sample_depth > projected.z) {
                continue;
            }
            let hit = world_at(sample_pixel, sample_depth);
            let above = dot(hit - center, normal);
            let lateral = hit - floor_world - normal * dot(hit - floor_world, normal);
            let softness = radius * (0.06 + max(above, 0.0) / radius * 0.06);
            // Screen-space rays can cross unrelated foreground geometry:
            // require a world-space hit close to the shadow's vertical cone.
            if (above >= -radius * 0.005 && above <= radius * 2.2) {
                let contact = 1.0 - smoothstep(softness * 0.25, softness, length(lateral));
                blocked = max(blocked, contact * exp(-max(above, 0.0) / radius * 0.7));
            }
        }
        shadow += blocked;
    }
    return min(shadow / 8.0, 1.0);
}

fn presentation_floor(pixel: vec2<f32>, depth: f32, color: vec4<f32>) -> vec4<f32> {
    let center = effects.ground_center_radius.xyz;
    let radius = effects.ground_center_radius.w;
    let normal = effects.ground_normal_enabled.xyz;
    let start = world_at(pixel, 0.0);
    let ray = world_at(pixel, 0.9999) - start;
    let along = dot(ray, normal);
    // The floor is one-sided and has no horizon singularity.
    if (along >= -length(ray) * 0.00001) {
        return color;
    }
    let t = dot(center - start, normal) / along;
    if (t < 0.0) {
        return color;
    }
    let world = start + ray * t;
    let projected = project(world);
    if (projected.w <= 0.0 || projected.z < 0.0 || projected.z >= 1.0 || projected.z >= depth) {
        return color;
    }
    let distance = length(world - center) / radius;
    let alpha = (1.0 - smoothstep(1.4, 2.8, distance)) * 0.9;
    if (alpha <= 0.0) {
        return color;
    }
    let shadow = floor_shadow(world, normal, radius);
    let floor_color = vec3<f32>(0.19, 0.20, 0.22) * (1.0 - shadow * 0.36);
    // Preserve linework and translucent paints already in the color image.
    let coverage = alpha * (1.0 - color.a);
    return vec4<f32>(color.rgb + floor_color * coverage, color.a + coverage);
}

@fragment
fn fs_effects(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let pixel = position.xy;
    var color = textureLoad(scene, vec2<i32>(pixel), 0);
    if (effects.options.w < 0.5) {
        return color;
    }
    let depth = depth_at(pixel);
    if (depth < 1.0 && (effects.options.x > 0.0 || effects.options.y > 0.5)) {
        let world = world_at(pixel, depth);
        let footprint = max(length(world_at(pixel + vec2<f32>(1.0, 0.0), depth) - world),
            length(world_at(pixel + vec2<f32>(0.0, 1.0), depth) - world));
        if (footprint > 0.0) {
            var shade = 1.0;
            if (effects.options.y > 0.5) {
                shade -= ambient_occlusion(pixel, world, depth, footprint);
            }
            if (effects.options.x > 0.0) {
                shade *= 1.0 - 0.7 * silhouette(pixel, world, footprint);
            }
            color = vec4<f32>(color.rgb * shade, color.a);
        }
    }
    if (effects.ground_normal_enabled.w > 0.5) {
        color = presentation_floor(pixel, depth, color);
    }
    return color;
}
