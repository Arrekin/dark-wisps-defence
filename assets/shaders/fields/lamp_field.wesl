// Lamp field light, marking the field's territory in two parts:
// - The shell: the outer shell of the bulb's rays, standing on a sphere around the lamp, long where
//   they lie near the ground and short where they rise toward the eye, carrying spindle flares
//   outward. They fade over the tower and before the boundary.
// - The rise: a glow rising from the rim and every seam up a dome of the field's radius,
//   brightest at the boundary and fading as it climbs, so it marks where the territory ends. It is
//   painted by height on the dome, so it packs tight at the edge, where the dome rises steeply, and
//   thins inward.

import bevy_sprite_render::mesh2d::{vertex_output::VertexOutput, view_bindings::globals};
import package::shaders::common::core::CELL_SIZE;
import package::shaders::fields::fields::{FieldShape, NO_FIELD, field_boundary, field_owners_at, field_shapes};
import package::shaders::towers::lamp::ray_shell::{RayShell, ray_shell};
import package::shaders::visuals::terrain_rim::{pit_reach_at, terrain_rim, top_shift_at};

// Field order and types mirror `LampFieldLight` in fields_internal/src/lamp_field.rs.
struct Instance {
    radius: f32,
    progress: f32,
    // Index slot containing the field's centre and current radius.
    slot: u32,
};

// Where a point lies relative to the field's territory:
// - `mine`: the field owns the point.
// - `other_owner`: another field owns the point.
// - `rim`: distance in world px to the terrain-adjusted outer rim, positive inside.
// - `seam`: distance to the nearest seam with a neighbouring field, or a large value.
// - `offset`: from the field's centre to the point.
struct Place {
    mine: bool,
    other_owner: bool,
    rim: f32,
    seam: f32,
    offset: vec2<f32>,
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

// The field index finds a neighbour's seam only within `FIELD_INDEX_MARGIN` (one cell, in
// indexes/src/fields.rs) of that neighbour's area, so light measured from a seam must end
// within `SEAM_REACH` of it, or it steps where the index's cells change.
const SEAM_REACH: f32 = 28.0;

// Rays fade over the tower's body, which its bulb lights.
const TOWER_REACH: f32 = 44.0;   // px from the centre, inside the Field sprite's arms

// Colour, in linear light
const WHITE: vec3<f32> = vec3<f32>(1.0, 0.97, 0.9);
const GOLD: vec3<f32> = vec3<f32>(1.0, 0.86, 0.62);
const IVORY: vec3<f32> = vec3<f32>(0.82, 0.87, 1.0);
const ICE: vec3<f32> = vec3<f32>(0.6, 0.8, 1.0);

// Outer shell, sized in fractions of the field's radius
const SHELL_RADIUS: f32 = 0.62;    // where the rays stand
const REACH: f32 = 0.12;           // a ray's reach past the shell along its direction
const CAMERA: f32 = 2.2;           // above the lamp, for how rising rays swell
const BODY_GAIN: f32 = 0.14;
const CORE_GAIN: f32 = 0.2;
const TIP_SHIFT: f32 = 0.8;        // toward ice-blue at the rays' tips
const BEAM_END: f32 = 22.0;        // px inside the rim where rays have faded out; seams cut them

// Rise
const LINE_GAIN: f32 = 0.5;        // the crisp foot line along the boundary
const LINE_WIDTH: f32 = 0.9;       // px
const RISE_GAIN: f32 = 0.6;        // the glow at the boundary
const RISE_FADE: f32 = 22.0;       // px of height over which the glow fades as it climbs
const EDGE_ON: f32 = 6.0;          // px of height over which the brighter edge-on foot fades
const EDGE_ON_GAIN: f32 = 1.2;     // extra glow at the foot, where the dome is seen edge-on
const SEAM_SHARE: f32 = 0.8;       // seam glows relative to the rim's
const RIM_SOFTNESS: f32 = 0.6;     // px the foot line carries on past the rim, smoothing its edge
const REACH_CLEARANCE: f32 = 10.0; // px from a neighbouring field's rim within which the rim stops widening over pits
const TOP_BLEND: f32 = 8.0;        // px around walls and buildings over which the glow eases into their stepped rim
const OUTER_GLOW: f32 = 0.12;      // light past the rim over unclaimed ground
const OUTER_REACH: f32 = 5.0;      // px; mirrors `OUTER_REACH` in fields_internal/src/lamp_field.rs

// The rim's inward step over walls and buildings at `world_position`, easing in over `TOP_BLEND`
// px around them, so light measured from it bends smoothly where the rim steps.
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

// How far the rim widens over a pit at `world_position`: the terrain's reach, eased away within
// `REACH_CLEARANCE` of a neighbouring field's rim so two widened rims meet where their seam starts.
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

// The glow at a point under a dome, and the dome's height there.
struct Rise {
    glow: f32,
    height: f32,
};

// The glow `distance` px inside a boundary of a dome of `radius`, with its foot line `line_at` px
// inside the boundary's exact edge. A point `distance` inside sits under the dome at height
// sqrt(2 r d - d²), which the glow is painted by.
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
    // The glow follows the circle, widened over pits and eased in over walls; the foot line
    // follows the exact rim.
    let reach = clear_reach(world_position, field.slot);
    let exact_rim = terrain_rim(world_position, dome_radius - distance_from_center, reach);
    let eased_rim = dome_radius - distance_from_center + reach - eased_top_shift(world_position);
    if !place.mine {
        // Over pits the dome reaches past the territory down to its widened rim, and glows there
        // as inside. Past the rim, stepped over walls and widened over pits, the foot line
        // carries on briefly, so its edge is smooth.
        if exact_rim > 0.0 {
            return vec4<f32>(WHITE * rise(eased_rim, exact_rim, dome_radius).glow * unfold, 0.0);
        }
        let past = -exact_rim;
        let edge = rise(0.0, 0.0, dome_radius).glow * exp(-(past * past) / (RIM_SOFTNESS * RIM_SOFTNESS));
        let glow = OUTER_GLOW * exp(-past / 1.8) * (1.0 - smoothstep(0.0, OUTER_REACH, past));
        return vec4<f32>((WHITE * edge + mix(GOLD, ICE, 0.5) * glow) * unfold, 0.0);
    }

    // The outer shell of rays, faded over the tower and before the rim.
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

    // The glow along the rim and every seam, measured from the nearer boundary so it turns the
    // corner cleanly where a seam meets the rim.
    let on_seam = place.seam < place.rim;
    let boundary_rise = rise(min(eased_rim, place.seam), min(exact_rim, place.seam), dome_radius);
    let sheet = boundary_rise.glow * select(1.0, SEAM_SHARE, on_seam);
    let champagne = mix(GOLD, vec3<f32>(1.0), 0.55);
    let warmed = mix(WHITE, champagne, smoothstep(0.0, 8.0, boundary_rise.height));
    let rise_color = mix(warmed, mix(GOLD, ICE, 0.25), smoothstep(8.0, 2.5 * RISE_FADE, boundary_rise.height));
    light += rise_color * sheet;
    return vec4<f32>(light * unfold, 0.0);
}
