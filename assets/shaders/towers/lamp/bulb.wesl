// Lamp bulb. The bulb has no glass, only a white-hot core of light over the sprite's centre, the
// tower's identity, covering the sprite's dark orb while lit. Around it hangs a ball of scattered
// glow that lights the tower, strongest at the core and thinning to nothing, breathing slowly, with
// the inner shell of rays held faint inside it as a hint of the outer shell's geometry. Dark, the
// sprite's own orb shows with an ember cooling in it.

import bevy_sprite_render::mesh2d::{vertex_output::VertexOutput, view_bindings::globals};
import package::shaders::common::clock::{ClockInstant, clock_seconds_between, game_time_since, wrap_rate};
import package::shaders::common::core::TAU;
import package::shaders::towers::lamp::ray_shell::{RayShell, ray_shell};

// Field order and types mirror `LampBulb` in buildings_internal/src/towers/field/tower_lamp.rs.
struct Instance {
    switched_on: ClockInstant,   // game clock when the bulb last switched on
    switched_off: ClockInstant,  // game clock when the bulb last switched off
    lit: u32,                    // 1 while the tower works
    seed: f32,
};

// Tower sprite supplied by the bulb's material.
@group(2) @binding(1) var sprite_texture: texture_2d<f32>;
@group(2) @binding(2) var sprite_sampler: sampler;

// The quad is `QUAD_SCALE` times the sprite, centred on it.
const QUAD_SCALE: f32 = 2.0;
const SPRITE_SIZE: f32 = 96.0;   // world px, the Lamp's 3×3-cell imprint

// Position in world px from the sprite's centre, y up.
fn bulb_local(mesh: VertexOutput) -> vec2<f32> {
    return vec2<f32>(mesh.uv.x - 0.5, 0.5 - mesh.uv.y) * SPRITE_SIZE * QUAD_SCALE;
}

// The sprite's colour and alpha at a point of the quad; transparent outside the sprite.
fn sprite_at(mesh: VertexOutput) -> vec4<f32> {
    let uv = (mesh.uv - 0.5) * QUAD_SCALE + 0.5;
    let inside = all(uv >= vec2<f32>(0.0)) && all(uv <= vec2<f32>(1.0));
    let sprite = textureSampleLevel(sprite_texture, sprite_sampler, clamp(uv, vec2<f32>(0.0), vec2<f32>(1.0)), 0.0);
    return select(vec4<f32>(0.0), sprite, inside);
}

// Fades the light thrown past the sprite to zero before the quad's edge.
fn quad_window(local: vec2<f32>) -> f32 {
    let reach = max(abs(local.x), abs(local.y)) / (0.5 * SPRITE_SIZE * QUAD_SCALE);
    return 1.0 - smoothstep(0.55, 0.95, reach);
}

// Colour, in linear light
const WHITE: vec3<f32> = vec3<f32>(1.0, 0.97, 0.9);
const GOLD: vec3<f32> = vec3<f32>(1.0, 0.86, 0.62);
const ICE: vec3<f32> = vec3<f32>(0.7, 0.85, 1.0);
const EMBER: vec3<f32> = vec3<f32>(1.0, 0.45, 0.15);

// Core
const CORE_RADIUS: f32 = 8.0;      // px, the white-hot core's falloff
const HEART_GAIN: f32 = 3.0;
const COVER_RADIUS: f32 = 10.0;    // px of the sprite's orb the lit core hides

// Dark
const EMBER_GAIN: f32 = 1.2;
const EMBER_RADIUS: f32 = 6.0;     // px

// Inner shell: rays held faint in the glow
const INNER_SHELL: RayShell = RayShell(
    42.0,   // radius, px
    16.0,   // reach, px
    90.0,   // camera, px
    8.0,    // bands
    48.0,   // slots
    0.9,    // ray width, px
    0.8,    // highest elevation, rad
    0.8,    // flare gain
    0.5,    // rest glow
);
const BODY_GAIN: f32 = 0.12;      // the rays, faint in the glow
const CORE_GAIN: f32 = 0.25;
const TIP_SHIFT: f32 = 0.6;       // toward ice-blue at the rays' tips
// Glow around the core
const GLOW_BASE: f32 = 12.0;       // px; smaller gathers the glow tighter into the core
const GLOW_GAIN: f32 = 1.2;        // glow at the centre
const GLOW_FALLOFF: f32 = 1.0;     // above 1 gathers the glow toward the core
const GLOW_WARM_AT: f32 = 24.0;    // px where the glow has warmed from white to champagne; gold past it
const GLOW_REACH: f32 = 80.0;      // px from the centre where the glow ends
const BREATH: f32 = 0.06;          // how much the glow breathes
const BREATH_RATE: f32 = 0.25;     // Hz
const METAL_GAIN: f32 = 1.6;       // light on the sprite's metal

// Switching
const WARM_UP: f32 = 0.45;         // s
const COOL: f32 = 0.35;            // s the light takes to go out once switched off
const EMBER_COOL: f32 = 2.5;       // s

// Scattered light seen along a vertical line `d` px from a point source inside a ball of haze of
// `radius`: the integral of 1 / distance² along the chord, scaled to 1 at `GLOW_BASE` px.
fn scattered(d: f32, radius: f32) -> f32 {
    let chord = sqrt(max(radius * radius - d * d, 0.0));
    let line = 2.0 * atan2(chord, d) / max(d, 0.001);
    let at_base = 2.0 * atan2(sqrt(radius * radius - GLOW_BASE * GLOW_BASE), GLOW_BASE) / GLOW_BASE;
    return line / at_base;
}

// How lit the bulb is `age` seconds after switching on: it strikes with a stutter of flickers over
// `WARM_UP` seconds.
fn warm_up(age: f32, seed: f32) -> f32 {
    let rise = smoothstep(0.0, WARM_UP, age);
    let stutter = step(0.5, fract(age * 23.0 + seed)) * (1.0 - rise);
    return rise * (1.0 - 0.6 * stutter) + 0.35 * stutter;
}

// How lit the bulb is, from 0 (dark) to 1, and how hot its ember is.
struct BulbState {
    level: f32,
    ember: f32,
};

// Once switched off, the light the bulb had reached goes out within `COOL` seconds, so the HDR glow
// leaves no lingering tail, and its ember cools over `EMBER_COOL` seconds.
fn bulb_state(bulb: Instance) -> BulbState {
    if bulb.lit != 0u {
        return BulbState(warm_up(game_time_since(bulb.switched_on), bulb.seed), 0.0);
    }
    let reached = warm_up(clock_seconds_between(bulb.switched_on, bulb.switched_off), bulb.seed);
    let since_off = game_time_since(bulb.switched_off);
    let left = 1.0 - smoothstep(0.0, COOL, since_off);
    let level = reached * left * left;
    return BulbState(level, reached * exp(-since_off / EMBER_COOL) * (1.0 - level));
}

fn look(mesh: VertexOutput, bulb: Instance) -> vec4<f32> {
    let state = bulb_state(bulb);
    let local = bulb_local(mesh);
    let d = length(local);
    let sprite = sprite_at(mesh);
    let time = globals.time;

    // The core, covering the sprite's orb while lit.
    let core = WHITE * HEART_GAIN * exp(-(d * d) / (CORE_RADIUS * CORE_RADIUS));
    let cover = (1.0 - smoothstep(COVER_RADIUS - 2.0, COVER_RADIUS, d)) * state.level;
    let ember = EMBER * EMBER_GAIN * exp(-(d * d) / (EMBER_RADIUS * EMBER_RADIUS)) * state.ember;

    // A ball of scattered glow around the core, breathing, with the inner shell faint inside it.
    let breath = 1.0 + BREATH * sin(time * wrap_rate(BREATH_RATE, TAU) + bulb.seed);
    // Measured as if `GLOW_BASE` px from the source at the centre, so the glow swells smoothly into
    // the core.
    let haze = scattered(length(vec2<f32>(d, GLOW_BASE)), GLOW_REACH);
    let glow = GLOW_GAIN * breath * pow(haze, GLOW_FALLOFF) * (1.0 - smoothstep(0.5 * GLOW_REACH, GLOW_REACH, d));
    let champagne = mix(GOLD, WHITE, 0.55);
    let warmed = mix(WHITE, champagne, smoothstep(0.0, GLOW_WARM_AT, d));
    let glow_color = mix(warmed, GOLD * vec3<f32>(1.0, 0.92, 0.8), smoothstep(GLOW_WARM_AT, GLOW_REACH, d));
    var light = core + glow_color * glow;
    let rays = ray_shell(local, time, INNER_SHELL);
    light += BODY_GAIN * (GOLD * rays.x + mix(GOLD, ICE, TIP_SHIFT) * rays.y) + WHITE * CORE_GAIN * rays.z;
    light += sprite.rgb * sprite.a * GOLD * METAL_GAIN * exp(-max(d - CORE_RADIUS, 0.0) / 24.0);
    light *= state.level * quad_window(local);
    return vec4<f32>(light + ember * (1.0 - cover), cover);
}
