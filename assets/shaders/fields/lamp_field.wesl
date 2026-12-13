// Lamp field light visual, marking owned territory in two additive layers:
// - Ray shell: outer `ray_shell` around the tower, faded over the tower body and before the
//   territory boundary.
// - Boundary rise: a crisp foot line and dome-height-mapped glow along the outer rim and seams
//   with neighboring fields. Evaluating falloff against dome height `sqrt(2rd - d²)` naturally
//   compresses the glow at the steep edge and stretches it softly inward.

import bevy_sprite_render::mesh2d::{vertex_output::VertexOutput, view_bindings::globals};
import package::shaders::common::core::CELL_SIZE;
import package::shaders::fields::fields::{FieldShape, NO_FIELD, field_boundary, field_owners_at, field_shapes};
import package::shaders::towers::lamp::ray_shell::{RayShell, ray_shell};
import package::shaders::visuals::terrain_rim::{pit_reach_at, terrain_rim, top_shift_at};

// Field order and types mirror `LampFieldLight` in fields_internal/src/lamp_field.rs.
struct Instance {
    radius: f32,
    progress: f32,
    // Index slot containing the field's center and current radius.
    slot: u32,
};

// Point classification relative to this field's territory.
struct Place {
    mine: bool,          // inside this field's owned territory
    other_owner: bool,   // owned by another field
    rim: f32,            // signed distance to terrain-adjusted outer rim, world px (>0 inside)
    seam: f32,           // distance to nearest shared seam with a neighbor (1e9 if none), world px
    offset: vec2<f32>,   // vector from field center to point, world px
};

fn place_of(world_position: vec2<f32>, field: Instance, shape: FieldShape) -> Place {
    let offset = world_position - shape.center;
    let owner = field_owners_at(world_position).first.slot;
    if owner != field.slot {
        return Place(false, owner != NO_FIELD, 0.0, 1.0e9, offset);
    }
    let boundary = field_boundary(field.slot, world_position);
    let rim = terrain_rim(world_position, boundary.rim, pit_reach_at(world_position));
    let edge = min(rim, boundary.first.distance);
    return Place(edge > 0.0, false, rim, boundary.first.distance, offset);
}

// The field index only tracks neighbor seams within `FIELD_INDEX_MARGIN` (one cell, in
// indexes/src/fields.rs), so seam-driven glow must fade to zero by `SEAM_REACH` to avoid
// hard steps at cell boundaries.
const SEAM_REACH: f32 = 28.0;

// Inner fade radius so field rays clear the tower sprite (lit by `bulb.wesl`), px.
const TOWER_REACH: f32 = 44.0;

// Linear light palette
const WHITE: vec3<f32> = vec3<f32>(1.0, 0.97, 0.9);
const GOLD: vec3<f32> = vec3<f32>(1.0, 0.86, 0.62);
const IVORY: vec3<f32> = vec3<f32>(0.82, 0.87, 1.0);
const ICE: vec3<f32> = vec3<f32>(0.6, 0.8, 1.0);

// Outer ray shell (fractions of field radius unless noted)
const SHELL_RADIUS: f32 = 0.62;    // hemisphere origin radius
const REACH: f32 = 0.12;           // 3D ray length past the hemisphere
const CAMERA: f32 = 2.2;           // virtual camera height for perspective scaling
const BODY_GAIN: f32 = 0.14;
const CORE_GAIN: f32 = 0.2;
const TIP_SHIFT: f32 = 0.8;        // blend toward ICE at ray tips
const BEAM_END: f32 = 22.0;        // inward fade distance from the outer rim, px (seams clip hard)

// Boundary rise
const LINE_GAIN: f32 = 0.5;        // crisp foot-line intensity along the boundary
const LINE_WIDTH: f32 = 0.9;       // foot-line Gaussian width, px
const RISE_GAIN: f32 = 0.6;        // base boundary glow intensity
const RISE_FADE: f32 = 22.0;       // dome-height decay constant for the boundary glow, px
const EDGE_ON: f32 = 6.0;          // dome-height decay constant for the edge-on foot boost, px
const EDGE_ON_GAIN: f32 = 1.2;     // extra glow multiplier near height 0 where the dome is edge-on
const SEAM_SHARE: f32 = 0.8;       // seam glow intensity relative to the outer rim
const RIM_SOFTNESS: f32 = 0.6;     // outward Gaussian anti-aliasing width past the rim, px
const REACH_CLEARANCE: f32 = 10.0; // distance from a neighbor's rim over which pit widening tapers off, px
const TOP_BLEND: f32 = 8.0;        // blend distance around walls/buildings to smooth their stepped rim, px
const OUTER_GLOW: f32 = 0.12;      // spill glow intensity outside the rim over unclaimed ground
const OUTER_REACH: f32 = 5.0;      // spill glow cutoff, px; mirrors `OUTER_REACH` in fields_internal/src/lamp_field.rs

// Smooths the discrete inward rim shift over walls and buildings across a `TOP_BLEND`-px border
// so boundary glow bends instead of stepping sharply.
fn eased_top_shift(world_position: vec2<f32>) -> f32 {
    let cell = vec2<i32>(floor(world_position / CELL_SIZE));
    var shift = 0.0;
    for (var dy = -1; dy <= 1; dy++) {
        for (var dx = -1; dx <= 1; dx++) {
            let near = cell + vec2<i32>(dx, dy);
            let near_shift = top_shift_at(near);
            if near_shift <= 0.0 { continue; }
            let from_cell = abs(world_position - (vec2<f32>(near) + 0.5) * CELL_SIZE) - vec2<f32>(0.5 * CELL_SIZE);
            let gap = length(max(from_cell, vec2<f32>(0.0)));
            shift = max(shift, near_shift * (1.0 - smoothstep(0.0, TOP_BLEND, gap)));
        }
    }
    return shift;
}

// Pit-widening reach at `world_position`, tapered to zero within `REACH_CLEARANCE` of a
// neighbor's rim so adjacent widened rims meet cleanly at their seam.
fn clear_reach(world_position: vec2<f32>, slot: u32) -> f32 {
    let reach = pit_reach_at(world_position);
    if reach <= 0.0 {
        return 0.0;
    }
    let neighbour = field_boundary(slot, world_position).first;
    if neighbour.slot == NO_FIELD {
        return reach;
    }
    let other = field_shapes[neighbour.slot];
    let to_other_rim = abs(distance(world_position, other.center) - other.current_radius);
    return reach * smoothstep(0.0, REACH_CLEARANCE, to_other_rim);
}

// Boundary glow intensity and dome height at a point inside the rim.
struct Rise {
    glow: f32,
    height: f32,
};

// Computes boundary glow using smoothed distance `distance` for dome height `sqrt(2rd - d²)`
// and exact distance `line_at` for the crisp foot line.
fn rise(distance: f32, line_at: f32, radius: f32) -> Rise {
    let line = LINE_GAIN * exp(-line_at * line_at / (LINE_WIDTH * LINE_WIDTH));
    let d = clamp(distance, 0.0, radius);
    let height = sqrt(max(2.0 * radius * d - d * d, 0.0));
    let glow = RISE_GAIN * exp(-height / RISE_FADE) * (1.0 + EDGE_ON_GAIN * exp(-height / EDGE_ON));
    return Rise((line + glow) * (1.0 - smoothstep(0.6 * SEAM_REACH, SEAM_REACH, distance)), height);
}

fn look(mesh: VertexOutput, field: Instance) -> vec4<f32> {
    let shape = field_shapes[field.slot];
    if shape.current_radius <= 0.0 {
        return vec4<f32>(0.0);
    }
    let time = globals.time;
    let world_position = mesh.world_position.xy;
    let place = place_of(world_position, field, shape);
    if place.other_owner {
        return vec4<f32>(0.0);
    }
    let unfold = pow(field.progress, 0.6);
    let distance_from_center = length(place.offset);
    let dome_radius = shape.current_radius;
    // Glow follows the smoothed rim (pit-widened, wall-eased); the foot line tracks the exact rim.
    let reach = clear_reach(world_position, field.slot);
    let exact_rim = terrain_rim(world_position, dome_radius - distance_from_center, reach);
    let eased_rim = dome_radius - distance_from_center + reach - eased_top_shift(world_position);
    if !place.mine {
        // Unclaimed ground outside owned territory: pit-widened extensions still sit inside
        // `exact_rim` and render the normal dome rise; beyond `exact_rim`, render the softened
        // rim edge and faint spill glow.
        if exact_rim > 0.0 {
            return vec4<f32>(WHITE * rise(eased_rim, exact_rim, dome_radius).glow * unfold, 0.0);
        }
        let past = -exact_rim;
        let edge = rise(0.0, 0.0, dome_radius).glow * exp(-(past * past) / (RIM_SOFTNESS * RIM_SOFTNESS));
        let glow = OUTER_GLOW * exp(-past / 1.8) * (1.0 - smoothstep(0.0, OUTER_REACH, past));
        return vec4<f32>((WHITE * edge + mix(GOLD, ICE, 0.5) * glow) * unfold, 0.0);
    }

    // Outer ray shell, faded out over the tower body and before the outer rim.
    let past_tower = smoothstep(TOWER_REACH, 1.5 * TOWER_REACH, distance_from_center);
    let window = past_tower * smoothstep(0.0, BEAM_END, place.rim);
    let outer_shell = RayShell(
        SHELL_RADIUS * field.radius,
        REACH * field.radius,
        CAMERA * field.radius,
        9.0,    // bands
        64.0,   // slots
        1.5,    // ray width, px
        1.05,   // highest elevation, rad
        2.5,    // flare gain
        0.0,    // rest glow
    );
    let rays = ray_shell(place.offset, time, outer_shell) * window;
    let body = BODY_GAIN * (mix(IVORY, GOLD, 0.7) * rays.x + mix(GOLD, ICE, TIP_SHIFT) * rays.y);
    var light = body + mix(GOLD, vec3<f32>(1.0), 0.6) * CORE_GAIN * rays.z;

    // Boundary glow along rim and seams; taking min distance turns corners cleanly where a seam meets the rim.
    let on_seam = place.seam < place.rim;
    let boundary_rise = rise(min(eased_rim, place.seam), min(exact_rim, place.seam), dome_radius);
    let sheet = boundary_rise.glow * select(1.0, SEAM_SHARE, on_seam);
    let champagne = mix(GOLD, vec3<f32>(1.0), 0.55);
    let warmed = mix(WHITE, champagne, smoothstep(0.0, 8.0, boundary_rise.height));
    let rise_color = mix(warmed, mix(GOLD, ICE, 0.25), smoothstep(8.0, 2.5 * RISE_FADE, boundary_rise.height));
    light += rise_color * sheet;
    return vec4<f32>(light * unfold, 0.0);
}
