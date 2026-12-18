import bevy_sprite_render::mesh2d::vertex_output::VertexOutput;
import package::shaders::common::color::display_to_linear;
import package::shaders::visuals::drop_shadow_cast::disc;
import package::shaders::weaponry::lob_preview_dots::{
    Flight, SHAPE_SKYFLARE, dot_gaps, dot_presence, dot_progress, flight_at, last_dot,
};
import package::shaders::weaponry::skyflare_common::swell;

// Airborne dot trail for a lob preview.
//
// Perspective scaling enlarges and brightens dots with height, as the flying projectile is drawn:
// - A lobbed projectile also shifts outward from the chord midpoint along the `origin -> aim`
//   line, compressing dot spacing near launch and landing while keeping the projected path colinear
//   with the ground chord.
// - A Skyflare's ball stays over its ground position.

// Field order and types mirror `LobPreviewBody` in weaponry_internal/src/lob_preview_paths.rs.
struct Instance {
    flight: Flight,
};

// ── Perspective ──────────────────────────────────────────────────────────────
// Mirrored by `CAMERA_HEIGHT` and `MAX_VISUAL_HEIGHT` in weaponry_internal/src/lob.rs.
const CAMERA_HEIGHT: f32 = 320.0;
const MAX_VISUAL_HEIGHT: f32 = 0.85;
const END_GAP: f32 = 0.15;  // endpoint dot spacing as a fraction of uniform ground spacing

// ── Dots ─────────────────────────────────────────────────────────────────────
// Mirrored by `BODY_DOT_DIAMETER` in weaponry_internal/src/lob_preview_paths.rs.
const DOT_DIAMETER: f32 = 4.0;  // diameter at ground level, in world units
const ALPHA_LOW: f32 = 0.35;    // opacity at ground level (`scale = 1`)
const ALPHA_HIGH: f32 = 0.8;    // opacity at `scale >= 2`
const COLOR: vec3<f32> = vec3<f32>(1.0, 0.7, 0.4);  // warm orange, display space

// Drawn centre and perspective scale at `progress` along `flight`.
fn drawn_at(flight: Flight, progress: f32) -> vec3<f32> {
    let point = flight_at(flight, progress);
    if flight.shape == SHAPE_SKYFLARE {
        return vec3<f32>(point.xy, swell(point.z));
    }
    let midpoint = 0.5 * (flight.origin + flight.aim);
    let visual_apex = clamp(flight.apex, 1.0, CAMERA_HEIGHT * MAX_VISUAL_HEIGHT);
    // Endpoint screen speed / ground speed = 1 - 2 * stretch * apex / CAMERA_HEIGHT.
    let stretch = (1.0 - END_GAP) * CAMERA_HEIGHT / (2.0 * visual_apex);
    let scale = CAMERA_HEIGHT / (CAMERA_HEIGHT - min(point.z, CAMERA_HEIGHT * MAX_VISUAL_HEIGHT));
    return vec3<f32>(point.xy + (point.xy - midpoint) * stretch * (scale - 1.0), scale);
}

fn look(mesh: VertexOutput, path: Instance) -> vec4<f32> {
    let p = mesh.world_position.xy;
    let gaps = dot_gaps(path.flight);

    var alpha = 0.0;
    for (var index = 0u; index <= last_dot(gaps); index++) {
        let progress = dot_progress(index, gaps);
        let presence = dot_presence(progress);
        if presence <= 0.0 { continue; }
        let drawn = drawn_at(path.flight, progress);
        let scale = drawn.z;
        let coverage = disc(length(p - drawn.xy) / (0.5 * DOT_DIAMETER * scale));
        let dot_alpha = mix(ALPHA_LOW, ALPHA_HIGH, min(scale - 1.0, 1.0));
        alpha = max(alpha, coverage * dot_alpha * presence);
    }
    return vec4<f32>(display_to_linear(COLOR), alpha);
}
