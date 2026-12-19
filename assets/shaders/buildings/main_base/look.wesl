// Main Base look: the unlit sprite is the surface, and light multiplies it.
//
// Multiplying keeps the painting's contrast: dark gaps stay dark and edges stay crisp wherever
// light falls. Eight reflector lamps on the inner walls each throw a cone of warm light onto the
// floor towards the base's centre. The emissive map adds what glows by itself (cyan strips, the
// core, the lamp heads) and, in its alpha, the soft cyan spill those emitters throw on nearby
// surfaces.
//
// Lamps burn with a faint, slow breath, and now and then one goes out for a moment and stutters
// back on. The cyan core beats, and each beat reaches a pixel after the time the pulse needs to
// travel there from the centre, so the light flows outward through the building.

import bevy_sprite_render::mesh2d::{vertex_output::VertexOutput, view_bindings::globals};
import package::shaders::common::clock::{wrap_period, wrap_rate};
import package::shaders::common::core::TAU;
import package::shaders::common::hash::{hash_coords, hash_mix, hash_unit};

// Field order and types mirror `MainBaseLook` in buildings_internal/src/main_base.rs.
struct Instance {
    seed: f32,
};

// The base sprite, supplied by `MainBaseLookMaterial`.
@group(2) @binding(1) var surface_texture: texture_2d<f32>;
@group(2) @binding(2) var surface_sampler: sampler;
// Emitted light in rgb, cyan spill strength in alpha; buildings/main_base_emissive.png.
@group(2) @binding(3) var emissive_texture: texture_2d<f32>;
@group(2) @binding(4) var emissive_sampler: sampler;

const SPRITE_SIZE: f32 = 192.0;  // sprite px; every px value here is in sprite px (x right, y down)

// Domain salt for lamp outage rolls.
const OUTAGE_SALT: u32 = 0x6a09e667u;

// Reflector heads and the way each one faces.
const LAMP_COUNT: i32 = 8;
const LAMP_HEADS = array<vec2<f32>, 8>(
    vec2<f32>(63.5, 30.5), vec2<f32>(130.5, 30.5),
    vec2<f32>(63.5, 164.5), vec2<f32>(129.5, 164.5),
    vec2<f32>(36.5, 59.5), vec2<f32>(156.5, 59.5),
    vec2<f32>(36.5, 133.5), vec2<f32>(156.5, 134.5),
);
const LAMP_AIMS = array<vec2<f32>, 8>(
    vec2<f32>(0.0, 1.0), vec2<f32>(0.0, 1.0),
    vec2<f32>(0.0, -1.0), vec2<f32>(0.0, -1.0),
    vec2<f32>(1.0, 0.0), vec2<f32>(-1.0, 0.0),
    vec2<f32>(1.0, 0.0), vec2<f32>(-1.0, 0.0),
);

// Lamp light
const LAMP_COLOR: vec3<f32> = vec3<f32>(1.0, 0.74, 0.46);
const LAMP_GAIN: f32 = 3.0;         // light at the brightest point of a cone, over the surface
const LAMP_REACH: f32 = 38.0;       // px a cone reaches before it fades out
const CONE_WIDTH: f32 = 0.75;       // radians from a cone's axis to its edge
const HEAD_GLOW_RADIUS: f32 = 5.0;  // px of light all around a head, on the fixture itself
const HEAD_GLOW_GAIN: f32 = 0.8;
const HEAD_GAIN: f32 = 1.0;         // brightness of the lamp heads in the emissive map

// Lamp life
const LAMP_LOW: f32 = 0.93;         // intensity at the bottom of a lamp's slow breath
const LAMP_PERIOD: f32 = 6.0;       // seconds per breath
const OUTAGE_INTERVAL: f32 = 9.0;   // seconds per roll of each lamp's outage chance
const OUTAGE_CHANCE: f32 = 0.12;    // chance a lamp goes out within one interval
const OUTAGE_LENGTH: f32 = 0.55;    // mean seconds a lamp stays out
const OUTAGE_STUTTER: f32 = 0.8;    // depth of the blink as a lamp comes back on

// Cyan light
const CYAN_COLOR: vec3<f32> = vec3<f32>(0.35, 0.8, 1.0);
const SPILL_GAIN: f32 = 0.5;        // cyan spill on surfaces at full emitter strength
const EMITTER_GAIN: f32 = 1.0;      // brightness of the cyan emitters in the emissive map

// Core beat
const CORE_RADIUS: f32 = 22.0;      // px from the centre treated as the core
const CORE_LOW: f32 = 0.65;         // core intensity between beats
const CORE_PEAK: f32 = 1.4;         // intensity a beat adds at its crest
const BEAT_PERIOD: f32 = 2.6;       // seconds between beats
const BEAT_DECAY: f32 = 5.0;        // 1/s, how fast a beat fades
const SECOND_BEAT: f32 = 0.45;      // strength of the echo beat that follows each beat
const ECHO_DELAY: f32 = 0.26;       // seconds from a beat to its echo

// Cyan conduits
const CONDUIT_LOW: f32 = 0.56;      // conduit intensity between pulses
const CONDUIT_PEAK: f32 = 1.1;      // intensity a passing pulse adds
const PULSE_SPEED: f32 = 110.0;     // px/s the beat travels outward
const CONDUIT_BREATH: f32 = 0.14;   // depth of a slow breath under the pulses
const CONDUIT_BREATH_PERIOD: f32 = 7.0;

// One beat at `x` seconds after it strikes: a sharp rise and an exponential fade.
fn strike(x: f32) -> f32 {
    return smoothstep(0.0, 0.05, x) * exp(-x * BEAT_DECAY);
}

// Beat envelope at `time`, in [0, ~1]: a strike followed by a weaker echo.
fn beat(time: f32) -> f32 {
    let period = wrap_period(BEAT_PERIOD);
    let x = fract(time / period) * period;
    return strike(x) + SECOND_BEAT * strike(x - ECHO_DELAY);
}

// Intensity in [0, 1] that oscillates at `period` seconds with `phase` radians.
fn breath(time: f32, period: f32, phase: f32) -> f32 {
    return 0.5 + 0.5 * sin(time * wrap_rate(TAU / period, TAU) + phase);
}

// How far a lamp is out at `time`, in [0, 1]. Each interval rolls once per lamp whether the lamp
// goes out, when within the interval, and for how long; it then snaps off, stays dark, fades
// back on and blinks once more before it holds.
fn lamp_outage(time: f32, lamp_phase: f32) -> f32 {
    let period = wrap_period(OUTAGE_INTERVAL);
    let shifted = time + lamp_phase * period;
    let interval = floor(shifted / period);
    let x_in_interval = shifted - interval * period;
    let roll = hash_coords(vec2<f32>(interval, lamp_phase), OUTAGE_SALT);
    if hash_unit(roll) >= OUTAGE_CHANCE {
        return 0.0;
    }
    let dark_length = OUTAGE_LENGTH * (0.5 + hash_unit(hash_mix(roll ^ 0x1u)));
    let start = hash_unit(hash_mix(roll ^ 0x2u)) * max(period - dark_length - 0.6, 0.0);
    let x = x_in_interval - start;
    let dark = smoothstep(0.0, 0.04, x) * (1.0 - smoothstep(dark_length, dark_length + 0.12, x));
    let blink_at = dark_length + 0.22;
    let blink = smoothstep(blink_at, blink_at + 0.02, x) * (1.0 - smoothstep(blink_at + 0.07, blink_at + 0.1, x));
    return max(dark, OUTAGE_STUTTER * blink);
}

// How brightly lamp `index` burns at `time`, in [0, 1].
fn lamp_level(index: i32, time: f32, seed: f32) -> f32 {
    let lamp_phase = (f32(index) + 0.5) / f32(LAMP_COUNT);
    let steady = mix(LAMP_LOW, 1.0, breath(time, LAMP_PERIOD, (lamp_phase + seed) * TAU));
    return steady * (1.0 - lamp_outage(time, lamp_phase));
}

// Cyan intensity at `distance` px from the base's centre: the core's beat, and the same beat
// arriving later further out along the conduits.
fn cyan_level(distance: f32, time: f32) -> f32 {
    let core_weight = 1.0 - smoothstep(CORE_RADIUS * 0.7, CORE_RADIUS * 1.3, distance);
    let core = CORE_LOW + CORE_PEAK * beat(time);
    let arrival = time - max(distance - CORE_RADIUS, 0.0) / PULSE_SPEED;
    let conduit_breath = CONDUIT_BREATH * (1.0 - breath(time, CONDUIT_BREATH_PERIOD, 0.0));
    let conduit = CONDUIT_LOW + conduit_breath + CONDUIT_PEAK * beat(arrival);
    return mix(conduit, core, core_weight);
}

fn look(mesh: VertexOutput, base: Instance) -> vec4<f32> {
    let surface = textureSampleLevel(surface_texture, surface_sampler, mesh.uv, 0.0);
    let emissive = textureSampleLevel(emissive_texture, emissive_sampler, mesh.uv, 0.0);
    let time = globals.time;
    let pixel = mesh.uv * SPRITE_SIZE;
    let distance = length(pixel - vec2<f32>(SPRITE_SIZE * 0.5));

    var lamp_light = vec3<f32>(0.0);
    var head_level = 0.0;
    var nearest_head_distance = 1e6;
    for (var index = 0; index < LAMP_COUNT; index++) {
        let offset = pixel - LAMP_HEADS[index];
        let head_distance = length(offset);
        let level = lamp_level(index, time, base.seed);
        let facing = dot(offset, LAMP_AIMS[index]) / max(head_distance, 1e-3);
        let cone = smoothstep(cos(CONE_WIDTH), cos(CONE_WIDTH * 0.35), facing);
        let falloff = (1.0 - smoothstep(LAMP_REACH * 0.35, LAMP_REACH, head_distance))
            / (1.0 + head_distance * head_distance / 300.0);
        let head_glow = exp(-head_distance * head_distance / (HEAD_GLOW_RADIUS * HEAD_GLOW_RADIUS));
        lamp_light += LAMP_COLOR * level * (LAMP_GAIN * cone * falloff + HEAD_GLOW_GAIN * head_glow);
        if head_distance < nearest_head_distance {
            nearest_head_distance = head_distance;
            head_level = level;
        }
    }

    let cyan = cyan_level(distance, time);
    let spill = CYAN_COLOR * SPILL_GAIN * emissive.a * cyan;
    let lit = surface.rgb * (1.0 + lamp_light + spill);

    // Warm emission belongs to the nearest lamp head, cool emission to the core and conduits.
    let warm = step(emissive.b, emissive.r);
    let glow = emissive.rgb * mix(EMITTER_GAIN * cyan, HEAD_GAIN * head_level, warm);

    return vec4<f32>((lit + glow) * surface.a, surface.a);
}
