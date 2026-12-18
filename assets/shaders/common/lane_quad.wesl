import bevy_sprite_render::mesh2d::{vertex_output::VertexOutput, view_bindings::view};

// A quad in world space: its two edge vectors and its centre.
// Field order and types mirror `LaneQuad` in visuals/src/cut_lane.rs.
struct LaneQuad {
    x_axis: vec2<f32>,
    y_axis: vec2<f32>,
    center: vec2<f32>,
};

// Returns a corner in [-0.5, 0.5] for vertex indices 0..5, forming two triangles.
fn quad_corner(vertex_index: u32) -> vec2<f32> {
    // Bit `vertex_index` of each mask says whether that vertex sits on the positive side.
    let x = f32((0x16u >> vertex_index) & 1u) - 0.5;
    let y = f32((0x34u >> vertex_index) & 1u) - 0.5;
    return vec2<f32>(x, y);
}

// Builds Bevy's 2D vertex output for a `corner` in [-0.5, 0.5] of `quad`, drawn at world depth `z`.
// UVs run over the quad, U rightward and V downward.
fn lane_quad_vertex(quad: LaneQuad, corner: vec2<f32>, z: f32, instance_index: u32) -> VertexOutput {
    let world = quad.center + quad.x_axis * corner.x + quad.y_axis * corner.y;
    var out: VertexOutput;
    out.world_position = vec4<f32>(world, z, 1.0);
    out.position = view.clip_from_world * out.world_position;
    out.world_normal = vec3<f32>(0.0, 0.0, 1.0);
    out.uv = vec2<f32>(corner.x + 0.5, 0.5 - corner.y);
    out.instance_index = instance_index;
    return out;
}
