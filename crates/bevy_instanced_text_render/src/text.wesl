// GPU instanced text rendering shader for Bevy UI.
//
// Quad instances arrive in node-local logical px (top-left origin,
// +Y down). The vertex shader composes the per-batch affine and
// `view.clip_from_world` (UI ortho, physical px → NDC).

import bevy_render::view::View;

@group(0) @binding(0) var<uniform> view: View;

// Per-batch affine packed as rows of a 2×3 matrix:
//   affine_row0 = (m00, m01, t0)  → screen_x = m00*x + m01*y + t0
//   affine_row1 = (m10, m11, t1)  → screen_y = m10*x + m11*y + t1
struct BatchUniforms {
    affine_row0: vec3<f32>,
    affine_row1: vec3<f32>,
    clip_min: vec2<f32>,
    clip_max: vec2<f32>,
    clip_enabled: u32,
};

@group(2) @binding(0) var<uniform> batch: BatchUniforms;

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    // Local position within the quad (0..size) for rounded corner SDF.
    @location(2) local_pos: vec2<f32>,
    @location(3) quad_size: vec2<f32>,
    // Per-corner radii: [top_left, top_right, bottom_left, bottom_right].
    @location(4) corner_radii: vec4<f32>,
}

// Inverse sRGB transfer function.
fn srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
    let low = c / 12.92;
    let high = pow((c + vec3<f32>(0.055)) / 1.055, vec3<f32>(2.4));
    return select(high, low, c <= vec3<f32>(0.04045));
}

@vertex
fn vertex(
    @builtin(vertex_index) vertex_index: u32,
    @location(0) quad_position: vec2<f32>,
    @location(1) size: vec2<f32>,
    // Atlas UV rectangle: (min.x, min.y, max.x, max.y), unorm16.
    @location(2) uv_rect: vec4<f32>,
    // sRGB red/green/blue and linear alpha, unorm8.
    @location(3) packed_color: vec4<f32>,
    // Corner radii in 1/32 px.
    @location(4) packed_radii: vec4<u32>,
    // Draw-order bias (whole units) and skew (1/4096 units).
    @location(5) z_skew: vec2<i32>,
) -> VertexOutput {
    let uv_min = uv_rect.xy;
    let uv_max = uv_rect.zw;
    let color = vec4<f32>(srgb_to_linear(packed_color.rgb), packed_color.a);
    let corner_radii = vec4<f32>(packed_radii) * (1.0 / 32.0);
    let z_index = f32(z_skew.x);
    let skew = f32(z_skew.y) * (1.0 / 4096.0);

    // Unit-quad corners in triangle-list order with +Y down.
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 1.0),
        vec2<f32>(1.0, 1.0),
        vec2<f32>(0.0, 0.0),
        vec2<f32>(0.0, 0.0),
        vec2<f32>(1.0, 1.0),
        vec2<f32>(1.0, 0.0),
    );
    let unit_vertex = corners[vertex_index];

    var node_xy = quad_position + unit_vertex * size;
    // Italic shear — top of the quad leans right.
    node_xy.x += skew * (1.0 - unit_vertex.y) * size.y;

    let screen_xy = vec2<f32>(
        batch.affine_row0.x * node_xy.x + batch.affine_row0.y * node_xy.y + batch.affine_row0.z,
        batch.affine_row1.x * node_xy.x + batch.affine_row1.y * node_xy.y + batch.affine_row1.z,
    );

    // Bevy UI ortho: physical px → NDC. Small per-quad Z preserves
    // overlay ordering (selection bg beneath text, caret above) under
    // sort key. UI camera Z extends to UI_CAMERA_FAR (1000).
    let world_pos = vec4<f32>(screen_xy.x, screen_xy.y, z_index * 1e-4, 1.0);
    let clip_pos = view.clip_from_world * world_pos;

    let uv = mix(uv_min, uv_max, unit_vertex);

    var out: VertexOutput;
    out.position = clip_pos;
    out.uv = uv;
    out.color = color;
    out.local_pos = unit_vertex * size;
    out.quad_size = size;
    out.corner_radii = corner_radii;
    return out;
}

@group(1) @binding(0) var atlas_texture: texture_2d<f32>;
@group(1) @binding(1) var atlas_sampler: sampler;

// Pick the corner radius corresponding to `pos`'s quadrant.
// Quadrant selection: pos.y < 0 picks top corners (radii.xy),
// pos.y > 0 picks bottom corners (radii.zw).
fn pick_corner_radius(pos: vec2<f32>, radii: vec4<f32>) -> f32 {
    return select(
        select(radii.x, radii.y, pos.x > 0.0),
        select(radii.z, radii.w, pos.x > 0.0),
        pos.y > 0.0,
    );
}

// Rounded-rectangle SDF with per-corner radii. `pos` is centered on the quad.
fn rounded_rect_sdf_per_corner(
    pos: vec2<f32>,
    half_size: vec2<f32>,
    radii: vec4<f32>,
) -> f32 {
    let r = pick_corner_radius(pos, radii);
    let q = abs(pos) - half_size + vec2<f32>(r);
    return min(max(q.x, q.y), 0.0) + length(max(q, vec2<f32>(0.0))) - r;
}

@fragment
fn fragment(in: VertexOutput) -> @location(0) vec4<f32> {
    // Scissor-style clip against `batch.clip_*` in viewport-local physical
    // pixels (`in.position` is framebuffer-relative, so subtract `view.viewport.xy`).
    if batch.clip_enabled != 0u {
        let viewport_pos = in.position.xy - view.viewport.xy;
        if viewport_pos.x < batch.clip_min.x || viewport_pos.x > batch.clip_max.x
            || viewport_pos.y < batch.clip_min.y || viewport_pos.y > batch.clip_max.y {
            discard;
        }
    }

    var edge_alpha = 1.0;
    let max_radius = max(
        max(in.corner_radii.x, in.corner_radii.y),
        max(in.corner_radii.z, in.corner_radii.w),
    );
    if max_radius > 0.0 {
        let center = in.quad_size * 0.5;
        let max_corner = max(min(center.x, center.y), 0.0);
        let clamped_radii = clamp(in.corner_radii, vec4<f32>(0.0), vec4<f32>(max_corner));
        let pos = in.local_pos - center;
        let d = rounded_rect_sdf_per_corner(pos, center, clamped_radii);
        if d > 0.5 {
            discard;
        }
        // Anti-alias only the curved region; sharp edges keep alpha=1
        // so adjacent rows don't get half-transparent seams.
        let r = pick_corner_radius(pos, clamped_radii);
        let q = abs(pos) - center + vec2<f32>(r);
        let in_curve = r > 0.0 && q.x > 0.0 && q.y > 0.0;
        edge_alpha = select(1.0, 1.0 - smoothstep(-0.5, 0.5, d), in_curve);
    }

    let atlas_sample = textureSample(atlas_texture, atlas_sampler, in.uv);
    let alpha = atlas_sample.a * in.color.a * edge_alpha;

    if alpha < 0.01 {
        discard;
    }

    // Straight alpha output matching `BlendState::ALPHA_BLENDING`;
    // multiplying by `atlas_sample.rgb` tints white alpha masks while leaving
    // color glyphs untinted when `in.color.rgb == vec3(1.0)`.
    return vec4<f32>(in.color.rgb * atlas_sample.rgb, alpha);
}
