// Starwell tower light visual across three render passes (`Band::Placement`):
// - `overlay`: grades the captured scene beneath the range as an additive delta (`graded - beneath`),
//   excluding a clearance radius around tracked wisps so wisps keep their own colors.
//   - Charging: brightens along a filmic shoulder, desaturates toward monochrome, then ramps
//     contrast and luminance-gradient edge lines near full charge.
//   - Discharging: pulls exposure radially into each receiving wisp, briefly eclipses (darkens)
//     the drained area, then recovers.
//   - Sinking back: fades exposure smoothly back to zero from `charge_age` with no eclipse.
// - `displace`: pinches the scene inward around each receiving wisp during discharge.
// - `look`: additively paints rising stars (projected from a virtual camera above the tower),
//   curved comet streaks during discharge, and four-arm star flares on receiving wisps.

import bevy_sprite_render::mesh2d::vertex_output::VertexOutput;
import bevy_sprite_render::mesh2d::view_bindings::globals;
import package::shaders::common::beneath::beneath_at_world;
import package::shaders::common::clock::{ClockInstant, game_time_since, wrap_rate};
import package::shaders::common::core::{PI, TAU};
import package::shaders::common::displacement::world_offset_to_uv;
import package::shaders::common::hash::{hash_mix, hash_unit};

// Mirrors `MAX_LIGHT_TAKERS` in buildings_internal/src/towers/emitter/tower_starwell.rs.
const MAX_WISPS: u32 = 16u;

// Phases. Mirror `StarwellLight::CHARGING`, `DISCHARGING` and `SINKING_BACK` in
// buildings_internal/src/towers/emitter/tower_starwell.rs.
const PHASE_CHARGING: u32 = 0u;
const PHASE_DISCHARGING: u32 = 1u;
const PHASE_SINKING_BACK: u32 = 2u;

// Mirrors `StarwellLight` in buildings_internal/src/towers/emitter/tower_starwell.rs.
struct Instance {
    center: vec2<f32>,           // tower center, world px
    phase_start: ClockInstant,   // game-clock timestamp when the current phase began
    radius: f32,                 // attack range radius, world px
    seed: f32,
    charge_age: f32,             // charge seconds accumulated before discharging or sinking back
    phase: u32,
    wisp_count: u32,
    // First `wisp_count` world positions: receiving targets during `PHASE_DISCHARGING` (>= 1),
    // or nearest wisps in reach to mask out of the scene overlay otherwise.
    wisps: array<vec2<f32>, MAX_WISPS>,
};

// Phase durations, s. Mirror `CHARGE_TIME`, `DISCHARGE_TIME` (`PULL_TIME + ECLIPSE_HOLD +
// RECOVER_TIME`), and `SINK_BACK_TIME` (`SETTLE_TIME`) in tower_starwell.rs.
const CHARGE_TIME: f32 = 3.2;
const PULL_TIME: f32 = 0.4;
const ECLIPSE_HOLD: f32 = 0.25;
const RECOVER_TIME: f32 = 0.9;
const SETTLE_TIME: f32 = 0.8;

// Exposure & monochrome grading
const EXPOSURE_STOPS: f32 = 1.6;      // exposure boost at full charge, stops
const WHITE_POINT: f32 = 2.0;         // soft-shoulder asymptote
const FILM_LIFT: f32 = 0.05;          // black-level lift at full exposure
const MONO_START: f32 = 0.3;          // exposure where desaturation begins
const FINAL_START: f32 = 0.7;         // exposure where late-charge contrast & edge lines ramp in
const CONTRAST: f32 = 1.7;            // luminance contrast exponent at full exposure
const FLAT_DIM: f32 = 0.3;            // darkening applied to non-edge areas at full exposure
const EDGE_GAIN: f32 = 1.4;           // edge-line brightness at full exposure
const EDGE_STEP: f32 = 1.5;           // finite-difference sample offset for edge detection, px
const MONO_TINT: vec3<f32> = vec3<f32>(0.96, 0.97, 1.0);

// Discharge drain & pinch
const DRAIN_REACH: f32 = 2.2;         // radial advection distance at end of pull, in range radii
const SHARE_SOFTNESS: f32 = 36.0;     // soft-Voronoi blend width between nearby wisps, px
const PINCH: f32 = 6.0;               // peak inward displacement per wisp (also total cap), px
const PINCH_REACH: f32 = 28.0;        // radius of peak pinch displacement, px
const PINCH_TIME: f32 = PULL_TIME + 0.15; // total pinch duration from discharge start, s

// Rising stars
const STAR_COUNT: u32 = 110u;
const STAR_SIZE: f32 = 1.0;           // base core radius before perspective scaling, px
const STAR_GAIN: f32 = 2.2;
const CROSS_GAIN: f32 = 0.5;
const CROSS_LENGTH: f32 = 4.0;        // base cross-arm length before perspective scaling, px
const IGNITION_FLARE: f32 = 1.5;      // extra brightness multiplier on star ignition
const TWINKLE_RATE: f32 = 6.0;        // rad/s
const STAR_SPREAD: f32 = 0.9;         // max ground spawn radius, in range radii
// Projected outer star radius is `STAR_SPREAD * CAMERA / (CAMERA - CLIMB)` range radii;
// mirrors `LIGHT_SPREAD` in tower_starwell.rs.
const CLIMB: f32 = 200.0;             // max star climb height, px
const LOWEST_PEAK: f32 = 0.5;         // minimum peak height as a fraction of `CLIMB`
const LOW_SCALE: f32 = 0.2;           // size multiplier near the ground
const HIGH_SCALE: f32 = 2.0;          // size multiplier at `CLIMB`
const CAMERA: f32 = 700.0;            // virtual camera height for star projection & swell, px
const APPEAR_TIME: f32 = 0.12;        // fade-in duration per star, s
const STAR_TINT: vec3<f32> = vec3<f32>(0.95, 0.96, 1.0);

// Discharge comets
const FREEZE_TIME: f32 = 0.07;        // pre-snap hold duration, s
const TRAVEL_TIME: f32 = 0.22;        // comet flight duration, s
const STRAGGLER_SHARE: f32 = 0.15;    // fraction of stars delayed as stragglers
const STRAGGLER_DELAY: f32 = 0.16;    // max extra delay for stragglers, s
const CURVE: f32 = 0.25;              // max lateral Bezier bow as a fraction of path length
const TAIL_TIME: f32 = 0.06;          // comet tail length in seconds of flight
const COMET_WIDTH: f32 = 0.7;         // px
const COMET_GAIN: f32 = 1.4;
const ANTICIPATION_GAIN: f32 = 1.8;   // extra brightness during the pre-snap freeze

// Post-drain eclipse
const ECLIPSE_DEPTH: f32 = 0.55;      // peak darkening fraction

// Absorption flare on receiving wisps, timed after stragglers land
const FLARE_DELAY: f32 = 0.45;        // seconds after discharge start
const FLARE_GAIN: f32 = 3.0;
const FLARE_LIFE: f32 = 0.15;         // exponential decay constant, s
const FLARE_ARM: f32 = 16.0;          // peak glint arm length, px

// Radius around each tracked wisp excluded from exposure and eclipse grading, px
const WISP_CLEARANCE: f32 = 13.0;

const WHITE: vec3<f32> = vec3<f32>(1.0, 0.97, 0.92);

fn ease_in(x: f32) -> f32 {
    return x * x;
}

fn range_mask(offset: vec2<f32>, radius: f32) -> f32 {
    return 1.0 - smoothstep(radius * 0.8, radius, length(offset));
}

fn luminance(color: vec3<f32>) -> f32 {
    return dot(color, vec3<f32>(0.2126, 0.7152, 0.0722));
}

// Normalized exposure in [0, 1] at `position`, `charge_age` seconds into charging.
fn exposure_at(position: vec2<f32>, charge_age: f32, starwell: Instance) -> f32 {
    let charge = clamp(charge_age / CHARGE_TIME, 0.0, 1.0);
    return pow(charge, 1.6) * range_mask(position - starwell.center, starwell.radius);
}

// Applies filmic overexposure, desaturation, and late-charge contrast + edge highlighting to `color` at `position`.
fn graded(position: vec2<f32>, color: vec3<f32>, exposure: f32) -> vec3<f32> {
    let gain = exp2(EXPOSURE_STOPS * exposure);
    let film = vec3<f32>(FILM_LIFT * exposure);
    let colored = WHITE_POINT * (vec3<f32>(1.0) - exp(-color * gain / WHITE_POINT)) + film;

    let left = luminance(beneath_at_world(position - vec2<f32>(EDGE_STEP, 0.0)).rgb);
    let right = luminance(beneath_at_world(position + vec2<f32>(EDGE_STEP, 0.0)).rgb);
    let down = luminance(beneath_at_world(position - vec2<f32>(0.0, EDGE_STEP)).rgb);
    let up = luminance(beneath_at_world(position + vec2<f32>(0.0, EDGE_STEP)).rgb);
    let edge = smoothstep(0.03, 0.25, length(vec2<f32>(right - left, up - down)));

    let final_moments = smoothstep(FINAL_START, 1.0, exposure);
    let mono = smoothstep(MONO_START, 1.0, exposure);
    let pivot = 0.18;
    var level = luminance(colored);
    level = pivot * pow(max(level, 0.0) / pivot, 1.0 + (CONTRAST - 1.0) * final_moments);
    level *= 1.0 - FLAT_DIM * final_moments * (1.0 - edge);
    level += EDGE_GAIN * edge * (0.25 * exposure + 0.75 * final_moments);
    // Re-apply the soft shoulder after contrast and edge boosts so bright surfaces retain detail.
    level = WHITE_POINT * (1.0 - exp(-level / WHITE_POINT));
    return mix(colored, MONO_TINT * level, mono);
}

// ── Cut ─────────────────────────────────────────────────────────────────────────────────────

// Outputs an additive scene delta (`graded - beneath`) so earlier overlays remain graded
// underneath and eclipse darkening works via negative values.
fn overlay(in: VertexOutput, starwell: Instance) -> vec4<f32> {
    let position = in.world_position.xy;
    let beneath = beneath_at_world(position);
    let since = game_time_since(starwell.phase_start);

    var nearest_distance = 1.0e9;
    for (var i = 0u; i < starwell.wisp_count; i++) {
        nearest_distance = min(nearest_distance, length(position - starwell.wisps[i]));
    }

    var exposure = 0.0;
    var eclipse = 0.0;
    if starwell.phase == PHASE_CHARGING {
        exposure = exposure_at(position, since, starwell);
    } else if starwell.phase == PHASE_SINKING_BACK {
        let settle = clamp(since / SETTLE_TIME, 0.0, 1.0);
        exposure = exposure_at(position, starwell.charge_age, starwell) * (1.0 - settle);
    } else {
        // Advect exposure outward from each receiving wisp (soft-Voronoi weighted) so light
        // appears pulled inward; points whose source exits the range transition into eclipse.
        let pull = clamp(since / PULL_TIME, 0.0, 1.0);
        let drain = ease_in(pull) * DRAIN_REACH * starwell.radius;
        var weight_sum = 0.0;
        var drained = 0.0;
        for (var i = 0u; i < starwell.wisp_count; i++) {
            let wisp = starwell.wisps[i];
            let d = length(position - wisp);
            let weight = exp(-(d - nearest_distance) / SHARE_SOFTNESS);
            if weight < 0.02 {
                continue;
            }
            let away = select(vec2<f32>(1.0, 0.0), (position - wisp) / d, d > 0.001);
            let source = wisp + away * (d + drain);
            let gain = min((d + drain) / max(d, 1.0), 1.6);
            exposure += weight * exposure_at(source, CHARGE_TIME, starwell) * gain;
            drained += weight * smoothstep(starwell.radius - 16.0, starwell.radius + 16.0, length(source - starwell.center));
            weight_sum += weight;
        }
        exposure = exposure / weight_sum * (1.0 - pull * 0.3);
        let recover = 1.0 - smoothstep(0.0, RECOVER_TIME, since - PULL_TIME - ECLIPSE_HOLD);
        eclipse = ECLIPSE_DEPTH * (drained / weight_sum) * recover * range_mask(position - starwell.center, starwell.radius + 20.0);
    }
    let clearance = smoothstep(WISP_CLEARANCE * 0.75, WISP_CLEARANCE, nearest_distance);
    exposure *= clearance;
    eclipse *= clearance;
    if exposure <= 0.0 && eclipse <= 0.0 {
        return vec4<f32>(0.0);
    }

    var exposed = graded(position, beneath.rgb, exposure);
    exposed *= 1.0 - eclipse;
    return vec4<f32>(exposed - beneath.rgb, 0.0);
}

fn displace(in: VertexOutput, starwell: Instance) -> vec4<f32> {
    if starwell.phase != PHASE_DISCHARGING {
        return vec4<f32>(0.0);
    }
    let position = in.world_position.xy;
    let since = game_time_since(starwell.phase_start);
    if since >= PINCH_TIME {
        return vec4<f32>(0.0);
    }
    let envelope = sin(clamp(since / PINCH_TIME, 0.0, 1.0) * PI);
    var offset = vec2<f32>(0.0);
    for (var i = 0u; i < starwell.wisp_count; i++) {
        let to_wisp = starwell.wisps[i] - position;
        let d = length(to_wisp);
        if d < 0.5 {
            continue;
        }
        // Offset away from the wisp so the sample pulls outer pixels inward (pinch distortion).
        let falloff = (d / PINCH_REACH) * exp(1.0 - d / PINCH_REACH);
        offset -= to_wisp / d * PINCH * falloff;
    }
    // Clamp combined displacement to a single wisp's pinch so dense groups do not over-warp.
    offset *= min(1.0, PINCH / max(length(offset), 1e-4));
    return vec4<f32>(world_offset_to_uv(offset * envelope), 0.0, 0.0);
}

// ── Stars ───────────────────────────────────────────────────────────────────────────────────

struct Star {
    ground: vec2<f32>,  // ground anchor position, world px
    appear: f32,        // ignition time during charge, s
    climb_rate: f32,    // exponential climb rate, 1/s
    peak: f32,          // asymptotic climb height, px
    salt: u32,
};

fn star_of(index: u32, starwell: Instance) -> Star {
    let salt = hash_mix(index * 0x9e3779b9u + u32(starwell.seed * 977.0));
    let distance_from_center = starwell.radius * STAR_SPREAD * sqrt(mix(0.04, 1.0, hash_unit(salt)));
    let angle = hash_unit(hash_mix(salt + 1u)) * TAU;
    let ground = starwell.center + vec2<f32>(cos(angle), sin(angle)) * distance_from_center;
    // Bias ignition toward late charge (sqrt distribution) and climb faster for late-igniting stars.
    let appear = CHARGE_TIME * 0.9 * sqrt(hash_unit(hash_mix(salt + 2u)));
    let climb_rate = mix(0.35, 1.8, appear / CHARGE_TIME);
    let peak = CLIMB * mix(LOWEST_PEAK, 1.0, hash_unit(hash_mix(salt + 9u)));
    return Star(ground, appear, climb_rate, peak, salt);
}

fn star_height(star: Star, time: f32) -> f32 {
    return star.peak * (1.0 - exp(-max(time - star.appear, 0.0) * star.climb_rate));
}

// Projects a point `height` px above `ground` through a virtual camera centered over the tower.
fn projected(ground: vec2<f32>, height: f32, starwell: Instance) -> vec2<f32> {
    return starwell.center + (ground - starwell.center) * CAMERA / (CAMERA - height);
}

// Evaluates a star's core + twinkling cross at `position`, `height` px above ground and `star_age` s after ignition.
fn star_light(position: vec2<f32>, star: Star, height: f32, star_age: f32, gain: f32, starwell: Instance) -> vec3<f32> {
    let local = position - projected(star.ground, height, starwell);
    // Combine geometric perspective scale with a height-based size ramp so high stars read closer.
    let swell = CAMERA / (CAMERA - height) * mix(LOW_SCALE, HIGH_SCALE, clamp(height / CLIMB, 0.0, 1.0));
    let reach = CROSS_LENGTH * swell * 6.0;
    if abs(local.x) > reach || abs(local.y) > reach {
        return vec3<f32>(0.0);
    }
    let size = STAR_SIZE * swell;
    let arm = CROSS_LENGTH * swell;
    let d2 = dot(local, local);
    let cross = exp(-abs(local.y) / (0.5 * swell)) * exp(-abs(local.x) / arm) + exp(-abs(local.x) / (0.5 * swell)) * exp(-abs(local.y) / arm);
    let twinkle = 0.75 + 0.25 * sin(globals.time * wrap_rate(TWINKLE_RATE, TAU) + hash_unit(hash_mix(star.salt + 8u)) * TAU);
    let flare = 1.0 + IGNITION_FLARE * exp(-star_age / 0.15);
    return STAR_TINT * (STAR_GAIN * exp(-d2 / (size * size)) + CROSS_GAIN * cross) * twinkle * flare * gain;
}

// Index of the tracked wisp nearest `point`. Caller guarantees `wisp_count >= 1`.
fn nearest_wisp(point: vec2<f32>, starwell: Instance) -> u32 {
    var nearest = 0u;
    var nearest_distance = 1.0e9;
    for (var i = 0u; i < starwell.wisp_count; i++) {
        let d = length(point - starwell.wisps[i]);
        if d < nearest_distance {
            nearest_distance = d;
            nearest = i;
        }
    }
    return nearest;
}

fn bezier(a: vec2<f32>, control: vec2<f32>, b: vec2<f32>, t: f32) -> vec2<f32> {
    return mix(mix(a, control, t), mix(control, b, t), t);
}

// Returns `(distance, t)` from `p` to segment `ab`, with `t` clamped to `[0, 1]`.
fn segment_place(p: vec2<f32>, a: vec2<f32>, b: vec2<f32>) -> vec2<f32> {
    let ab = b - a;
    let t = clamp(dot(p - a, ab) / max(dot(ab, ab), 1e-4), 0.0, 1.0);
    return vec2<f32>(length(p - a - ab * t), t);
}

// Star light `age` seconds into charging.
fn rising_star_light(position: vec2<f32>, star: Star, age: f32, starwell: Instance) -> vec3<f32> {
    if age <= star.appear {
        return vec3<f32>(0.0);
    }
    let star_age = age - star.appear;
    let fade_in = smoothstep(0.0, APPEAR_TIME, star_age);
    let charge = clamp(age / CHARGE_TIME, 0.0, 1.0);
    return star_light(position, star, star_height(star, age), star_age, fade_in * mix(0.6, 1.0, charge), starwell);
}

// Star light `since` seconds into sinking back from `starwell.charge_age`.
fn sinking_star_light(position: vec2<f32>, star: Star, since: f32, starwell: Instance) -> vec3<f32> {
    if star.appear >= starwell.charge_age {
        return vec3<f32>(0.0);
    }
    let settle = clamp(since / SETTLE_TIME, 0.0, 1.0);
    let height = star_height(star, starwell.charge_age);
    let star_age = starwell.charge_age + since - star.appear;
    return star_light(position, star, height * (1.0 - settle), star_age, 1.0 - smoothstep(0.6, 1.0, settle), starwell);
}

// Star light `since` seconds into discharge: brief freeze, then curved quadratic-Bezier comet into the nearest wisp.
fn snapping_star_light(position: vec2<f32>, star: Star, since: f32, starwell: Instance) -> vec3<f32> {
    let height = star_height(star, CHARGE_TIME);
    let star_age = CHARGE_TIME + since - star.appear;
    let start = projected(star.ground, height, starwell);
    let wisp = starwell.wisps[nearest_wisp(start, starwell)];
    let straggler = hash_unit(hash_mix(star.salt + 4u)) < STRAGGLER_SHARE;
    let delay_roll = hash_unit(hash_mix(star.salt + 5u));
    let delay = select(0.03 * delay_roll, STRAGGLER_DELAY * mix(0.5, 1.0, delay_roll), straggler);
    let travel_age = since - FREEZE_TIME - delay;
    if travel_age <= 0.0 {
        // Hold in place and brighten before launch.
        let tension = smoothstep(0.0, FREEZE_TIME, since);
        return star_light(position, star, height, star_age, 1.0 + ANTICIPATION_GAIN * tension, starwell);
    }
    let progress = travel_age / TRAVEL_TIME;
    if progress >= 1.0 {
        return vec3<f32>(0.0);
    }
    let path = wisp - start;
    let side = select(-1.0, 1.0, hash_unit(hash_mix(star.salt + 6u)) < 0.5);
    let control = start + path * 0.5 + vec2<f32>(-path.y, path.x) * CURVE * side * mix(0.4, 1.0, hash_unit(hash_mix(star.salt + 7u)));
    let head = bezier(start, control, wisp, progress * progress);
    let tail_progress = max(travel_age - TAIL_TIME, 0.0) / TRAVEL_TIME;
    let middle = bezier(start, control, wisp, pow((tail_progress + progress) * 0.5, 2.0));
    let tail = bezier(start, control, wisp, tail_progress * tail_progress);
    // Approximate the curved comet tail with two segments; taper width and brightness toward the tail.
    let back = segment_place(position, tail, middle);
    let front = segment_place(position, middle, head);
    let use_front = front.x < back.x;
    let d = select(back.x, front.x, use_front);
    let along = select(back.y * 0.5, 0.5 + front.y * 0.5, use_front);
    let width = COMET_WIDTH * mix(0.35, 1.0, along);
    let head_distance = length(position - head);
    return STAR_TINT * COMET_GAIN * (along * exp(-(d * d) / (width * width)) + 0.8 * exp(-(head_distance * head_distance) / 1.2));
}

fn stars_light(position: vec2<f32>, since: f32, starwell: Instance) -> vec3<f32> {
    var light = vec3<f32>(0.0);
    for (var i = 0u; i < STAR_COUNT; i++) {
        let star = star_of(i, starwell);
        if starwell.phase == PHASE_CHARGING {
            light += rising_star_light(position, star, since, starwell);
        } else if starwell.phase == PHASE_SINKING_BACK {
            light += sinking_star_light(position, star, since, starwell);
        } else {
            light += snapping_star_light(position, star, since, starwell);
        }
    }
    return light;
}

// ── Paint ───────────────────────────────────────────────────────────────────────────────────

fn look(mesh: VertexOutput, starwell: Instance) -> vec4<f32> {
    let position = mesh.world_position.xy;
    let since = game_time_since(starwell.phase_start);
    var light = stars_light(position, since, starwell);

    let flare_age = since - FLARE_DELAY;
    if starwell.phase == PHASE_DISCHARGING && flare_age >= 0.0 {
        // Four-arm absorption glint on each receiving wisp, echoing the Light wisp's silhouette.
        let flare = exp(-flare_age / FLARE_LIFE);
        let arm = FLARE_ARM * (0.4 + 0.6 * flare);
        for (var i = 0u; i < starwell.wisp_count; i++) {
            let local = position - starwell.wisps[i];
            let arms = exp(-abs(local.y) / 0.9) * exp(-abs(local.x) / arm) + exp(-abs(local.x) / 0.9) * exp(-abs(local.y) / arm);
            let core = exp(-dot(local, local) / 16.0);
            light += WHITE * FLARE_GAIN * flare * (arms + core);
        }
    }
    return vec4<f32>(light, 0.0);
}
