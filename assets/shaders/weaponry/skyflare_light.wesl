// The light of a Skyflare: the ball, the star it becomes, and what they light below. Its sparks are
// drawn by `skyflare_sparks`.
//
// - `overlay`: adds light to the scene beneath. A pool of light follows the ball and then the star:
//   wide and faint under a high one, closing in and brightening as it sinks. The colours of the lit
//   square rise while the star burns and flash at the burst.
// - `look`: the ball with its trail, and the star with its four arms, shrinking as it sinks away
//   from the eye.
//
// Flight, fall and burst follow the game clock. The ball's churning and the flicker run on
// `globals.time`, so a flare stays alive while the game is paused.

import bevy_sprite_render::mesh2d::vertex_output::VertexOutput;
import bevy_sprite_render::mesh2d::view_bindings::globals;
import package::shaders::common::beneath::beneath_at_world;
import package::shaders::common::clock::{ClockInstant, game_time_since, wrap_rate};
import package::shaders::common::core::TAU;
import package::shaders::common::hash::{hash_mix, hash_unit};
import package::shaders::common::noise::{noise_fbm_2d, noise_fbm_2d_drift};
import package::shaders::weaponry::skyflare_common::{
    FALL_TIME, FLIGHT_TIME, HALF_SIDE, OPEN_HEIGHT, TRAIL_TINT, WHITE, ball_at, segment_place, star_height, swell,
};

// Field order and types mirror `SkyflareLight` in weaponry_internal/src/skyflare.rs.
struct Instance {
    origin: vec2<f32>,         // launch point, world units
    aim: vec2<f32>,            // centre of the lit square, world units
    launched: ClockInstant,    // on the game clock
    seed: f32,
};

// Ball
const BALL_SIZE: f32 = 1.25;          // radius relative to the star's core
const BALL_FADE: f32 = 0.16;          // s the ball takes to give way to the star
const BALL_TRAIL: f32 = 0.42;         // s
const BALL_TRAIL_SEGMENTS: u32 = 12u;
const BALL_REACH: f32 = 90.0;         // no light of the ball or its trail is drawn beyond this, world units
const GRAIN_RATE: f32 = 34.0;         // grains its trail breaks into, per s of flight
const STRAIN_TIME: f32 = 0.35;        // s before ignition in which the ball heats up and the star's arms push out
const TREMBLE_RATE: f32 = 70.0;       // of the straining ball, rad/s
const CHURN_DRIFT: vec2<f32> = vec2<f32>(3.0, -2.0);

// Star
const STAR_GAIN: f32 = 3.0;
const STAR_CORE: f32 = 1.7;           // radius at the ground, world units
const STAR_ARM: f32 = 13.0;           // at the ground, world units
const EARLY_ARM: f32 = 0.35;          // share of their length the arms reach through the ball before it ignites
const STAR_SHRINK: f32 = 3.0;         // how strongly the star's size follows its height: 1 is true perspective
const CALM_UNREST: f32 = 0.06;        // depth of the star's flicker at ignition
const LAST_UNREST: f32 = 0.35;        // and at the burst
const FLASH_GAIN: f32 = 5.0;
const FLASH_ARM: f32 = 60.0;          // world units
const FLASH_FADE: f32 = 0.08;         // s

// Light on the lit square
const SCENE_GAIN: f32 = 0.7;
const SCENE_FILL: f32 = 0.0015;       // light on a black surface
const FLASH_LIGHT: f32 = 2.5;         // brightness of the burst relative to the star at its end

// Pool of light on the ground, from a high star down to the burst
const GROUND_WIDE: f32 = 78.0;        // radius under a high star, world units
const GROUND_TIGHT: f32 = 15.0;       // radius at the burst
const GROUND_FAINT: f32 = 0.05;       // brightness under a high star
const GROUND_BRIGHT: f32 = 0.70;      // brightness at the burst
const GROUND_GATHER: f32 = 2.0;       // how much brighter the ball's pool gets as it narrows
const GROUND_STEADY: f32 = 0.92;      // share of the pool's brightness that does not flicker
const GROUND_GAIN: f32 = 3.0;         // how much the light raises the scene's own colours
const GROUND_MOTTLE: f32 = 0.3;       // unevenness of the ground in the light
const GROUND_TINT: vec3<f32> = vec3<f32>(1.0, 0.88, 0.70);

// In [-1, 1].
fn flicker(instance: Instance) -> f32 {
    let time = globals.time;
    return sin(time * wrap_rate(31.0, TAU) + instance.seed) * sin(time * wrap_rate(13.0, TAU) + instance.seed);
}

// Radius of the star's core at `height`.
fn core_size(height: f32) -> f32 {
    return STAR_CORE * pow(swell(height), 0.6 * STAR_SHRINK);
}

fn arm_length(height: f32) -> f32 {
    return STAR_ARM * pow(swell(height), STAR_SHRINK);
}

// Four-arm glint with arms `arm` long and `width` thick, tapering to points.
fn glint(local: vec2<f32>, arm: f32, width: f32) -> f32 {
    let q = abs(local);
    if max(q.x, q.y) >= arm {
        return 0.0;
    }
    let along_x = 1.0 - q.x / arm;
    let along_y = 1.0 - q.y / arm;
    let horizontal = along_x * exp(-pow(q.y / (width * along_x + 0.25), 2.0));
    let vertical = along_y * exp(-pow(q.x / (width * along_y + 0.25), 2.0));
    return max(horizontal, vertical);
}

// ── Cut ──────────────────────────────────────────────────────────────────────

// Distance from `aim` measured so that the lit square's edge, with rounded corners, is at `HALF_SIDE`.
fn square_distance(local: vec2<f32>) -> f32 {
    let q = local * local;
    return pow(dot(q * q, q * q), 0.125);
}

// Brightness at `position` of a pool of light around `center`. The unevenness belongs to the ground,
// so a moving pool passes over it.
fn light_pool(position: vec2<f32>, center: vec2<f32>, radius: f32, brightness: f32) -> f32 {
    let offset = (position - center) / radius;
    let falloff = exp(-dot(offset, offset));
    if falloff < 0.001 {
        return 0.0;
    }
    let mottle = 1.0 + GROUND_MOTTLE * (noise_fbm_2d(position * 0.07, 3) - 0.5) * 2.0;
    return brightness * falloff * mottle;
}

// The ball's light on the ground: small and bright at the tower, spreading and thinning as the ball
// climbs, gathering again as it falls, and equal to the star's at ignition.
fn ball_pool(position: vec2<f32>, t: f32, instance: Instance) -> f32 {
    let ball = ball_at(t, instance.origin, instance.aim);
    let radius = mix(GROUND_TIGHT, GROUND_WIDE, ball.z / OPEN_HEIGHT);
    let brightness = min(GROUND_FAINT * pow(GROUND_WIDE / radius, GROUND_GATHER), GROUND_BRIGHT);
    return light_pool(position, ball.xy, radius, brightness * GROUND_STEADY) * smoothstep(0.0, 0.08, t);
}

// The star's light on the ground, `fall` s after ignition.
fn star_pool(position: vec2<f32>, fall: f32, instance: Instance) -> f32 {
    let sunk = clamp(fall / FALL_TIME, 0.0, 1.0);
    let radius = mix(GROUND_TIGHT, GROUND_WIDE, pow(1.0 - sunk, 1.3));
    let brightness = mix(GROUND_FAINT, GROUND_BRIGHT, pow(sunk, 2.2));
    return light_pool(position, instance.aim, radius, brightness * mix(1.0, flicker(instance), 1.0 - GROUND_STEADY));
}

// How much the lit square's own colours rise, `fall` s after ignition.
fn square_light(local: vec2<f32>, fall: f32) -> f32 {
    let d = square_distance(local);
    let since_burst = fall - FALL_TIME;
    if since_burst <= 0.0 {
        return (1.0 - smoothstep(HALF_SIDE * 0.25, HALF_SIDE, d)) * max(fall, 0.0) / FALL_TIME;
    }
    return FLASH_LIGHT * exp(-since_burst / 0.25) * (1.0 - smoothstep(HALF_SIDE * 0.5, HALF_SIDE * 1.04, d))
        * (1.0 - smoothstep(0.7, 1.2, since_burst));
}

fn overlay(in: VertexOutput, instance: Instance) -> vec4<f32> {
    let position = in.world_position.xy;
    let t = game_time_since(instance.launched);
    let fall = t - FLIGHT_TIME;
    var pool = 0.0;
    if fall < 0.0 {
        pool = ball_pool(position, t, instance);
    } else {
        // At the burst the pool lets go and fades.
        pool = star_pool(position, fall, instance) * exp(-max(fall - FALL_TIME, 0.0) / 0.18);
    }
    let square = square_light(position - instance.aim, fall);
    if pool <= 0.0 && square <= 0.0 {
        return vec4<f32>(0.0);
    }
    let beneath = beneath_at_world(position).rgb;
    let light = GROUND_TINT * pool * (vec3<f32>(1.0) + beneath * GROUND_GAIN)
        + WHITE * square * (beneath * SCENE_GAIN + vec3<f32>(SCENE_FILL));
    return vec4<f32>(light, 0.0);
}

// ── Paint ────────────────────────────────────────────────────────────────────

// How close the ball is to igniting, 0 until its fall has settled.
fn strain(t: f32) -> f32 {
    return smoothstep(FLIGHT_TIME - STRAIN_TIME, FLIGHT_TIME, t);
}

// Trail along the flown path: whole behind the ball, then breaking into glitter.
fn ball_trail_light(position: vec2<f32>, t: f32, instance: Instance) -> vec3<f32> {
    var nearest = 1e9;
    var age = 0.0;     // share of the trail's length
    var height = 0.0;
    var previous = ball_at(t, instance.origin, instance.aim);
    for (var i = 1u; i <= BALL_TRAIL_SEGMENTS; i++) {
        let share = f32(i) / f32(BALL_TRAIL_SEGMENTS);
        let point = ball_at(t - share * BALL_TRAIL, instance.origin, instance.aim);
        let place = segment_place(position, previous.xy, point.xy);
        if place.x < nearest {
            nearest = place.x;
            age = share - (1.0 - place.y) / f32(BALL_TRAIL_SEGMENTS);
            height = mix(previous.z, point.z, place.y);
        }
        previous = point;
    }
    let when = max((t - age * BALL_TRAIL) * GRAIN_RATE, 0.0);
    let grain = hash_unit(hash_mix(hash_mix(u32(when)) + u32(instance.seed * 977.0)));
    let bead = exp(-pow((fract(when) - 0.5) * 3.0, 2.0)) * smoothstep(age - 0.2, age, grain) * 1.5;
    let width = 0.55 * core_size(height) * mix(1.0, 0.25, sqrt(age));
    let stroke = exp(-pow(nearest / width, 2.0)) * mix(1.0, bead, smoothstep(0.25, 0.6, age)) * (1.0 - age) * (1.0 - age);
    return mix(WHITE, TRAIL_TINT, smoothstep(0.0, 0.4, age)) * stroke * 0.9;
}

// The ball and its trail. The body is a warm ball with light churning inside. It turns white-hot as
// it falls, then gives way to the star.
fn ball_light(position: vec2<f32>, t: f32, instance: Instance) -> vec3<f32> {
    let ball = ball_at(t, instance.origin, instance.aim);
    let trail_end = ball_at(t - BALL_TRAIL, instance.origin, instance.aim);
    if t > FLIGHT_TIME + BALL_TRAIL || segment_place(position, ball.xy, trail_end.xy).x > BALL_REACH {
        return vec3<f32>(0.0);
    }
    let trail = ball_trail_light(position, t, instance);
    let fall = t - FLIGHT_TIME;
    let shown = smoothstep(0.0, 0.06, t) * (1.0 - smoothstep(0.0, BALL_FADE, fall));
    if shown <= 0.0 {
        return trail;
    }
    let push = strain(t);
    let height = select(ball.z, star_height(fall), fall > 0.0);
    let radius = BALL_SIZE * core_size(height) * (1.0 + 0.10 * push * sin(globals.time * wrap_rate(TREMBLE_RATE, TAU)));
    let offset = (position - ball.xy) / radius;
    let d = length(offset);
    let churn = noise_fbm_2d_drift(offset * 1.6 + vec2<f32>(0.0, instance.seed), globals.time, CHURN_DRIFT, 3);
    let rim = saturate(d * 0.75 + (churn - 0.5) * 1.5);
    let calm = mix(WHITE * 1.5, vec3<f32>(0.62, 0.52, 0.36), smoothstep(0.05, 0.95, rim));
    let surface = mix(calm, WHITE * 2.8, push * push);
    let cover = 1.0 - smoothstep(1.0 - 0.9 / radius, 1.0 + 0.9 / radius, d);
    let halo = (0.35 + 0.45 * push) * exp(-max(d - 1.0, 0.0) * 1.5) * (1.0 - cover);
    return trail * (1.0 - cover * shown) + (surface * cover + TRAIL_TINT * halo) * shown;
}

// The star's arms pushing out of the ball while it strains to ignite.
fn early_star_light(position: vec2<f32>, t: f32, instance: Instance) -> vec3<f32> {
    let push = strain(t);
    if push <= 0.0 {
        return vec3<f32>(0.0);
    }
    let ball = ball_at(t, instance.origin, instance.aim);
    let arm = arm_length(ball.z) * EARLY_ARM * push;
    return WHITE * STAR_GAIN * 0.5 * push * glint(position - ball.xy, arm, 0.6 * core_size(ball.z));
}

// The star `fall` s after ignition. It flickers harder as it nears its end, then flashes.
fn star_light(local: vec2<f32>, fall: f32, instance: Instance) -> vec3<f32> {
    let since_burst = fall - FALL_TIME;
    if since_burst >= 0.0 {
        return WHITE * FLASH_GAIN * exp(-since_burst / FLASH_FADE) * glint(local, FLASH_ARM, 2.5);
    }
    let height = star_height(fall);
    let core = core_size(height);
    let unrest = mix(CALM_UNREST, LAST_UNREST, fall / FALL_TIME);
    let arm = arm_length(height) * mix(1.0, flicker(instance), unrest) * mix(EARLY_ARM, 1.0, smoothstep(0.0, 0.18, fall));
    let risen = smoothstep(0.0, 0.1, fall);
    return WHITE * STAR_GAIN * (glint(local, arm, 0.6 * core) * mix(0.5, 1.0, risen) + exp(-dot(local, local) / (core * core)) * risen);
}

fn look(mesh: VertexOutput, instance: Instance) -> vec4<f32> {
    let position = mesh.world_position.xy;
    let t = game_time_since(instance.launched);
    var light = ball_light(position, t, instance);
    if t < FLIGHT_TIME {
        light += early_star_light(position, t, instance);
    } else {
        light += star_light(position - instance.aim, t - FLIGHT_TIME, instance);
    }
    return vec4<f32>(light, 0.0);
}
