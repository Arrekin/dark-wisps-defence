// The Skyflare's timeline and flight, shared by its light, its sparks and the preview of its flight.
//
// A ball of light leaves the tower, climbs, tips over and ignites above `aim` while it falls. The
// star it turns into keeps falling onto `aim` and bursts on the ground. Ball and star are one body:
// position, height and speed carry over at ignition.
//
// Heights and ground positions are in world units. The scene is seen straight from above by an eye
// `CAMERA` above the ground: higher points draw larger and spread away from `aim`.

import package::shaders::common::core::CELL_SIZE;

// Timeline, s. Mirrors `Skyflare::FLIGHT_TIME` and `Skyflare::FALL_TIME` in weaponry/src/skyflare.rs.
const FLIGHT_TIME: f32 = 1.9;         // from launch to ignition
const FALL_TIME: f32 = 2.7;           // from ignition to the burst

// Half side of the lit square. Mirrors `BURST_EXTENTS` in weaponry_internal/src/skyflare.rs.
const HALF_SIDE: f32 = 3.5 * CELL_SIZE;

// Height
const OPEN_HEIGHT: f32 = 225.0;       // at ignition
const END_HEIGHT: f32 = 8.0;          // at the burst
const FALL_EASE: f32 = 1.35;          // above 1, the star drops faster early than late
const CAMERA: f32 = 500.0;

// Ball
const DRAG: f32 = 1.8;                // how fast the air takes the ball's climb, 1/s: higher bends the path down sooner
const SINK_SPEED: f32 = 190.0;        // steady falling speed the ball settles toward, units/s
const BALL_SLOWING: f32 = 2.2;        // above 1, the ball loses ground speed on the way and comes to rest over `aim`
const BRAKE_TIME: f32 = 0.16;         // s the star takes to slow from the ball's fall to its own

const WHITE: vec3<f32> = vec3<f32>(1.0, 0.98, 0.94);
const TRAIL_TINT: vec3<f32> = vec3<f32>(1.0, 0.80, 0.50);

// How much larger a point at `height` draws than on the ground.
fn swell(height: f32) -> f32 {
    return CAMERA / (CAMERA - min(height, CAMERA * 0.7));
}

// Upward speed at launch plus `SINK_SPEED`, set so the ball is at `OPEN_HEIGHT` when it ignites.
fn ball_push() -> f32 {
    return (OPEN_HEIGHT + SINK_SPEED * FLIGHT_TIME) * DRAG / (1.0 - exp(-DRAG * FLIGHT_TIME));
}

// Height of the ball `t` s after launch: a throw slowed by the air. The path climbs at a slant, bends
// over the top and steepens into a steady fall, where its angle stops changing. Its peak and the
// `swell` there are mirrored by `SKYFLARE_APEX*` in weaponry_internal/src/lob_preview_paths.rs.
fn ball_height(t: f32) -> f32 {
    return ball_push() / DRAG * (1.0 - exp(-DRAG * t)) - SINK_SPEED * t;
}

// Ground position and height of the ball `t` s after it left `origin` for `aim`.
fn ball_at(t: f32, origin: vec2<f32>, aim: vec2<f32>) -> vec3<f32> {
    let flown = clamp(t, 0.0, FLIGHT_TIME);
    return vec3<f32>(mix(aim, origin, pow(1.0 - flown / FLIGHT_TIME, BALL_SLOWING)), ball_height(flown));
}

// Height of the star `fall` s after ignition. It starts at the ball's falling speed and settles into its own.
fn star_height(fall: f32) -> f32 {
    let left = 1.0 - clamp(fall / FALL_TIME, 0.0, 1.0);
    let ball_speed = SINK_SPEED - ball_push() * exp(-DRAG * FLIGHT_TIME);
    let star_speed = FALL_EASE * (OPEN_HEIGHT - END_HEIGHT) / FALL_TIME;
    let carried = (ball_speed - star_speed) * BRAKE_TIME * (1.0 - exp(-max(fall, 0.0) / BRAKE_TIME));
    return mix(END_HEIGHT, OPEN_HEIGHT, pow(left, FALL_EASE)) - carried * left;
}

// Distance from `p` to the segment `a..b`, and the place of its nearest point along it in [0, 1].
fn segment_place(p: vec2<f32>, a: vec2<f32>, b: vec2<f32>) -> vec2<f32> {
    let ab = b - a;
    let t = clamp(dot(p - a, ab) / max(dot(ab, ab), 1e-4), 0.0, 1.0);
    return vec2<f32>(length(p - a - ab * t), t);
}
