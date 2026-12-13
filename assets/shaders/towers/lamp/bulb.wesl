// Lamp tower bulb visual, composited with premultiplied alpha over the tower sprite.
//
// While lit, a white-hot core masks the sprite's dark orb (`alpha > 0`) while surrounding light
// adds purely (`alpha = 0`): a slowly breathing volumetric haze, a faint inner `ray_shell`
// echoing the field's outer rays, and warm spill light onto the sprite's metal. When powered off,
// the core clears to reveal the sprite's orb with a fading orange ember.

import bevy_sprite_render::mesh2d::{vertex_output::VertexOutput, view_bindings::globals};
import package::shaders::common::clock::{ClockInstant, clock_seconds_between, game_time_since, wrap_rate};
import package::shaders::common::core::TAU;
import package::shaders::towers::lamp::ray_shell::{RayShell, ray_shell};

// Field order and types mirror `LampBulb` in buildings_internal/src/towers/field/tower_lamp.rs.
struct Instance {
    switched_on: ClockInstant,   // game clock when the bulb last switched on
    switched_off: ClockInstant,  // game clock when the bulb last switched off
    lit: u32,                    // 1 while operational, 0 otherwise
    seed: f32,
};

// Tower sprite supplied by `LampBulbMaterial`.
@group(2) @binding(1) var sprite_texture: texture_2d<f32>;
@group(2) @binding(2) var sprite_sampler: sampler;

// Quad scale relative to the sprite; mirrors `BULB_QUAD_SCALE` in tower_lamp.rs.
const QUAD_SCALE: f32 = 2.0;
const SPRITE_SIZE: f32 = 96.0;   // world px, the Lamp's 3x3-cell imprint

// Offset in world px from sprite center, y-up.
fn bulb_local(mesh: VertexOutput) -> vec2<f32> {
    return vec2<f32>(mesh.uv.x - 0.5, 0.5 - mesh.uv.y) * SPRITE_SIZE * QUAD_SCALE;
}

// Samples the tower sprite inside its bounds; returns transparent outside.
fn sprite_at(mesh: VertexOutput) -> vec4<f32> {
    let uv = (mesh.uv - 0.5) * QUAD_SCALE + 0.5;
    let inside = all(uv >= vec2<f32>(0.0)) && all(uv <= vec2<f32>(1.0));
    let sprite = textureSampleLevel(sprite_texture, sprite_sampler, clamp(uv, vec2<f32>(0.0), vec2<f32>(1.0)), 0.0);
    return select(vec4<f32>(0.0), sprite, inside);
}

// Fades spill light to zero before reaching the quad boundary.
fn quad_window(local: vec2<f32>) -> f32 {
    let reach = max(abs(local.x), abs(local.y)) / (0.5 * SPRITE_SIZE * QUAD_SCALE);
    return 1.0 - smoothstep(0.55, 0.95, reach);
}

// Linear light palette
const WHITE: vec3<f32> = vec3<f32>(1.0, 0.97, 0.9);
const GOLD: vec3<f32> = vec3<f32>(1.0, 0.86, 0.62);
const ICE: vec3<f32> = vec3<f32>(0.7, 0.85, 1.0);
const EMBER: vec3<f32> = vec3<f32>(1.0, 0.45, 0.15);

// Core
const CORE_RADIUS: f32 = 8.0;      // Gaussian falloff radius of the core, px
const HEART_GAIN: f32 = 3.0;
const COVER_RADIUS: f32 = 10.0;    // radius over which the lit core masks the sprite's dark orb, px

// Powered-off ember
const EMBER_GAIN: f32 = 1.2;
const EMBER_RADIUS: f32 = 6.0;     // px

// Inner ray shell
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
const BODY_GAIN: f32 = 0.12;
const CORE_GAIN: f32 = 0.25;
const TIP_SHIFT: f32 = 0.6;        // blend toward ICE at ray tips

// Scattered glow & metallic spill
const GLOW_BASE: f32 = 12.0;       // virtual source offset for haze normalization, px (smaller = tighter core)
const GLOW_GAIN: f32 = 1.2;        // glow intensity at the center
const GLOW_FALLOFF: f32 = 1.0;     // haze exponent (>1 concentrates glow near the core)
const GLOW_WARM_AT: f32 = 24.0;    // radius where glow shifts from white to champagne before gold, px
const GLOW_REACH: f32 = 80.0;      // outer radius where the glow reaches zero, px
const BREATH: f32 = 0.06;          // sinusoidal glow modulation amplitude
const BREATH_RATE: f32 = 0.25;     // Hz
const METAL_GAIN: f32 = 1.6;       // warm spill-light intensity on the tower sprite

// Power-state transitions
const WARM_UP: f32 = 0.45;         // strike flicker duration after switch-on, s
const COOL: f32 = 0.35;            // time for the lit glow to extinguish after switch-off, s
const EMBER_COOL: f32 = 2.5;       // exponential decay time constant for the post-shutdown ember, s

// Line integral of 1/r² along a vertical sightline `d` px from a point source inside a haze
// sphere of `radius`, normalized to 1 at `d = GLOW_BASE`.
fn scattered(d: f32, radius: f32) -> f32 {
    let chord = sqrt(max(radius * radius - d * d, 0.0));
    let line = 2.0 * atan2(chord, d) / max(d, 0.001);
    let at_base = 2.0 * atan2(sqrt(radius * radius - GLOW_BASE * GLOW_BASE), GLOW_BASE) / GLOW_BASE;
    return line / at_base;
}

// Bulb intensity in [0, 1] `age` seconds after switch-on, with a brief strike flicker over `WARM_UP` s.
fn warm_up(age: f32, seed: f32) -> f32 {
    let rise = smoothstep(0.0, WARM_UP, age);
    let stutter = step(0.5, fract(age * 23.0 + seed)) * (1.0 - rise);
    return rise * (1.0 - 0.6 * stutter) + 0.35 * stutter;
}

// Current lit intensity (`level`, 0..1) and cooling `ember` intensity.
struct BulbState {
    level: f32,
    ember: f32,
};

// Computes current bulb and ember levels. Switching off extinguishes the lit glow smoothly within
// `COOL` s (avoiding a long HDR tail) and decays the ember over `EMBER_COOL` s.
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

    // White-hot core (masks the sprite's orb via alpha) and cooling ember when off.
    let core = WHITE * HEART_GAIN * exp(-(d * d) / (CORE_RADIUS * CORE_RADIUS));
    let cover = (1.0 - smoothstep(COVER_RADIUS - 2.0, COVER_RADIUS, d)) * state.level;
    let ember = EMBER * EMBER_GAIN * exp(-(d * d) / (EMBER_RADIUS * EMBER_RADIUS)) * state.ember;

    // Breathing volumetric haze, inner ray shell, and metallic sprite spill.
    let breath = 1.0 + BREATH * sin(time * wrap_rate(BREATH_RATE, TAU) + bulb.seed);
    // Soften distance by `GLOW_BASE` at `d = 0` so the 1/r² haze integral stays finite and blends smoothly into the core.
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
