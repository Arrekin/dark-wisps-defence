import bevy_sprite_render::mesh2d::vertex_output::VertexOutput;
import bevy_sprite_render::mesh2d::view_bindings::globals;
import package::shaders::common::clock::{ClockInstant, game_time_since};
import package::shaders::common::noise::noise_2d;

// Sunlance beam: a solid golden column with a white-hot core and crisp edges. High-speed streaks
// and pulsing surges travel down the lane to convey forward momentum. On ignition the beam shoots
// across the lane nearly instantaneously; on release it narrows to a thread and fades out.
//
// Local coordinates are in world units: `s` runs along the lane (0 at muzzle, `length` at far end)
// and `u` runs perpendicular to it. Burst envelope (ignition, initial flash, fade-out) uses the game
// clock; continuous motion (breathing, streaks, surges, impact flicker) uses `globals.time` so an
// active beam stays animated while paused. Uses additive blending.

// Must match `SunlanceBeamLight` in weaponry_internal/src/sunlance_beam.rs.
struct Instance {
    fired: ClockInstant,    // game clock when burst started
    released: ClockInstant, // game clock when burst ended (at or before `fired` while active)
    seed: f32,
    length: f32,            // muzzle to far end of lit lane, in world units
    pad: f32,               // quad overhang past each end, in world units
    half_width: f32,        // quad half-width, in world units
    end_blocked: f32,       // 1.0 if terminated by an obstacle at `length`, 0.0 otherwise
};

// ── Burst ────────────────────────────────────────────────────────────────────
const IGNITE_SPEED: f32 = 8000.0;  // world units/s for the ignition front
const FADE: f32 = 0.3;             // seconds to thin and fade out after release
const SNAP: f32 = 1.5;             // initial brightness boost on ignition
const SNAP_DECAY: f32 = 0.08;      // seconds for the ignition flash to decay

// ── Colour ───────────────────────────────────────────────────────────────────
const TINT_R: f32 = 1.0;           // primary golden tint for body, halo, and floor light
const TINT_G: f32 = 0.76;
const TINT_B: f32 = 0.38;

// ── Body ─────────────────────────────────────────────────────────────────────
const BODY_HALF: f32 = 12.0;       // column half-width, in world units
const EDGE_SOFT: f32 = 1.5;
const BODY_GAIN: f32 = 0.6;
const CORE_SHARE: f32 = 0.28;      // white core half-width as a fraction of BODY_HALF
const CORE_GAIN: f32 = 0.9;        // additive white core intensity
const BREATH: f32 = 0.06;          // subtle brightness modulation amplitude
const BREATH_RATE: f32 = 2.0;      // approximate modulation rate, in Hz

// ── Momentum ─────────────────────────────────────────────────────────────────
const STREAK_GAIN: f32 = 0.7;      // intensity of high-speed streaks
const STREAK_SPEED: f32 = 1200.0;  // world units/s
const STREAK_LENGTH: f32 = 70.0;   // noise stretch along the lane, in world units
const STREAK_WIDTH: f32 = 1.6;     // noise spacing across the lane, in world units
const STREAK_SHARPNESS: f32 = 4.0; // exponent isolating the brightest streaks
const SURGE_GAIN: f32 = 0.35;      // intensity of travelling surge pulses
const SURGE_SPEED: f32 = 900.0;    // world units/s
const SURGE_SPACING: f32 = 220.0;  // distance between surges, in world units
const SURGE_WAKE: f32 = 0.35;      // trailing decay length as a fraction of SURGE_SPACING

// ── Floor light ──────────────────────────────────────────────────────────────
const HALO_WIDTH: f32 = 5.0;       // tight glow outside the column edge, in world units
const HALO_GAIN: f32 = 0.25;
const FLOOR_WIDTH: f32 = 20.0;     // wider spill cast onto surrounding floor, in world units
const FLOOR_GAIN: f32 = 0.1;

// ── Ends ─────────────────────────────────────────────────────────────────────
const MUZZLE_GAIN: f32 = 1.5;
const MUZZLE_RADIUS: f32 = 13.0;
const SPLASH_GAIN: f32 = 1.6;      // impact glare when stopped by an obstacle
const SPLASH_RADIUS: f32 = 15.0;
const OPEN_TAPER: f32 = 20.0;      // fade-out length at an unblocked far end, in world units

// Fades to zero before the quad edges to prevent hard clipping.
fn edge_window(beam: Instance, s: f32, u: f32) -> f32 {
    let across = 1.0 - smoothstep(0.55, 1.0, abs(u) / beam.half_width);
    let along = smoothstep(-beam.pad, -0.45 * beam.pad, s) * (1.0 - smoothstep(beam.length + 0.45 * beam.pad, beam.length + beam.pad, s));
    return across * along;
}

fn look(mesh: VertexOutput, beam: Instance) -> vec4<f32> {
    let s = mesh.uv.x * (beam.length + 2.0 * beam.pad) - beam.pad;
    let u = (0.5 - mesh.uv.y) * 2.0 * beam.half_width;
    let since_fired = game_time_since(beam.fired);
    let since_released = game_time_since(beam.released);
    let firing = since_released >= since_fired;
    let t = since_fired;                                    // seconds since burst started
    let off_for = select(since_released, 0.0, firing);      // seconds since burst ended
    if (t < 0.0 || off_for > FADE) {
        return vec4<f32>(0.0);
    }
    let time = globals.time;
    let tint = vec3<f32>(TINT_R, TINT_G, TINT_B);
    let fade = clamp(off_for / FADE, 0.0, 1.0);
    let level = (1.0 - fade * fade) * (1.0 + SNAP * exp(-t / SNAP_DECAY));

    // Longitudinal envelope: ignition front and blocked vs. open far-end falloff.
    let front = t * IGNITE_SPEED;
    let lit = 1.0 - smoothstep(front - 12.0, front + 4.0, s);
    let blocked = beam.end_blocked;
    let open_end = 1.0 - smoothstep(beam.length - OPEN_TAPER, beam.length, s);
    let hard_end = 1.0 - smoothstep(beam.length - 1.0, beam.length + 1.0, s);
    let end_shape = mix(open_end, hard_end, blocked);
    let along = smoothstep(-2.0, 1.0, s) * lit * end_shape;

    // Static column profile: flat-topped golden body, white core, and outer floor spill.
    let half = BODY_HALF * mix(1.0, 0.08, fade);
    let ax = abs(u);
    let body = 1.0 - smoothstep(half - EDGE_SOFT, half + EDGE_SOFT, ax);
    let core_x = u / max(half * CORE_SHARE, 0.5);
    let core = exp(-core_x * core_x);
    let breath = 1.0 + BREATH * (noise_2d(vec2<f32>(time * BREATH_RATE, beam.seed * 1.7)) - 0.5) * 2.0;
    var color = tint * body * BODY_GAIN;
    color += vec3<f32>(1.0) * core * CORE_GAIN;
    let outside = max(ax - half, 0.0);
    color += tint * (exp(-outside / HALO_WIDTH) * HALO_GAIN + exp(-outside / FLOOR_WIDTH) * FLOOR_GAIN);

    // Forward motion: stretched streaks and pulsing surges travelling down the column.
    let streak_noise = noise_2d(vec2<f32>((s - time * STREAK_SPEED) / STREAK_LENGTH, u / STREAK_WIDTH + beam.seed));
    let streaks = pow(clamp(streak_noise, 0.0, 1.0), STREAK_SHARPNESS) * 2.0;
    let surge_phase = fract((s - time * SURGE_SPEED) / SURGE_SPACING);
    let surge = (1.0 - smoothstep(0.9, 1.0, surge_phase)) * exp(-(1.0 - surge_phase) / SURGE_WAKE) / exp(-0.1 / SURGE_WAKE);
    let inside = body * (1.0 - fade);
    color += mix(vec3<f32>(1.0), tint, 0.3) * streaks * STREAK_GAIN * inside;
    color += mix(vec3<f32>(1.0), tint, 0.5) * surge * SURGE_GAIN * inside * (0.4 + 0.6 * core);
    color *= along * level * breath;

    // Muzzle flare and impact glare at a blocked far end.
    let muzzle = vec2<f32>(s, u) / MUZZLE_RADIUS;
    color += mix(vec3<f32>(1.0), tint, 0.3) * exp(-dot(muzzle, muzzle)) * MUZZLE_GAIN * level;
    let reached = smoothstep(beam.length - 8.0, beam.length, front);
    let splash = vec2<f32>(s - beam.length, u * 0.7) / SPLASH_RADIUS;
    let splash_flicker = 0.8 + 0.4 * noise_2d(vec2<f32>(time * 20.0, beam.seed));
    color += mix(vec3<f32>(1.0), tint, 0.4) * exp(-dot(splash, splash)) * SPLASH_GAIN * splash_flicker * blocked * reached * level;

    return vec4<f32>(color * edge_window(beam, s, u), 0.0);
}
