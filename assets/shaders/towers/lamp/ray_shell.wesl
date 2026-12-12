// The lamp's shell of rays, shared by its bulb, which holds an inner shell faint in its glow, and by
// its field, which carries the outer shell over its territory.
//
// The shell is seen from straight above. Rays stand on a sphere in rings from the ground up, `slots`
// evenly spaced around the lowest rings, each ring turned by a golden fraction of the spacing so no
// two rings' rays line up seen from above. Higher rings keep every other position, then every
// fourth, as their circle shrinks, `THINNING` times sooner than a sphere's would, so the rays thin
// toward the top while the pattern stays symmetric. Rays nearer the ground burn dimmer, by
// `DEPTH_SHADE`, so the shell shades brighter toward the eye.
//
// Each ray points away from the lamp and reaches `reach` px past the sphere: lying near the ground
// a ray shows long and far out, and the higher it rises the nearer the centre it starts and the
// shorter it shows, so the rays draw a sphere open at the top. A ray swells and brightens as it
// rises, as if nearer a camera `camera` px above the lamp.
//
// The rays never move: each is a track that carries light. A flare blooms at its foot, runs out
// along the ray's 3D direction and dissolves before the tip, each ray on its own unhurried timing,
// so seen from above a flare crawls slower along a rising ray. A flare is a soft spindle, narrowing
// with its light to a point at both ends. Between flares a track keeps `rest_glow` of light. Across,
// a ray is a thin core in a wide faint halo, and a few rays burn far brighter than the rest.

import package::shaders::common::clock::wrap_rate;
import package::shaders::common::core::{PI, TAU};
import package::shaders::common::hash::{HASH_GOLDEN, hash_mix, hash_unit};

struct RayShell {
    radius: f32,          // px from the lamp where the rays stand
    reach: f32,           // px a ray reaches past the sphere, along its direction
    camera: f32,          // px above the lamp, for how rising rays swell
    bands: f32,           // rings of rays from the ground up
    slots: f32,           // rays in the lowest rings
    ray_width: f32,       // px across, for a ray lying flat
    elevation_max: f32,   // rad above the ground, highest ring
    flare_gain: f32,
    rest_glow: f32,       // a ray's glow between flares
};

// Light along the rays
const FLARE_LIFE: f32 = 1.6;       // s a flare takes from foot to tip, on average
const FLARE_REST: f32 = 0.6;       // of its life, the rest before a ray flares again
const FLARE_LENGTH: f32 = 0.45;    // of the ray, how long a flare is
const HALO_SPREAD: f32 = 2.2;      // halo width over the core's
const SPINDLE_FLOOR: f32 = 0.15;   // a flare's width at its faint ends, of its fullest
const BRIGHT_SKEW: f32 = 4.0;      // higher leaves fewer bright rays
const BRIGHT_RANGE: f32 = 1.5;     // extra brightness of the brightest rays
const DEPTH_SHADE: f32 = 0.55;     // how much dimmer the ground rings burn than the highest
const THINNING: f32 = 3.0;         // how much sooner than a sphere's the rings thin
const MAX_SWELL: f32 = 4.0;        // the most a ray swells as it rises toward the camera
const GOLDEN_FRACTION: f32 = 0.618034;  // of the spacing, each ring's turn over the ring below

// Hash salts, one per random property of a ray
const LIFE_SALT: u32 = 1u;
const PHASE_SALT: u32 = 2u;
const BRIGHT_SALT: u32 = 3u;

// Returns the rays' light toward their foot, toward their tip, and their cores, at `local` px from
// the lamp.
fn ray_shell(local: vec2<f32>, time: f32, shell: RayShell) -> vec3<f32> {
    var light = vec3<f32>(0.0);
    let distance_from_lamp = length(local);
    let angle = atan2(local.y, local.x);
    let tip = shell.radius + shell.reach;
    for (var j = 0u; j < u32(shell.bands); j++) {
        let band = f32(j);
        let elevation = (band + 0.5) / shell.bands * shell.elevation_max;
        let up = sin(elevation);
        let cos_elevation = cos(elevation);
        if distance_from_lamp > tip * cos_elevation + MAX_SWELL * shell.ray_width * HALO_SPREAD { continue; }
        let stride = exp2(clamp(floor(log2(1.0 / cos_elevation) * THINNING), 0.0, 2.0));
        let slots = shell.slots / stride;
        let band_shift = fract(band * GOLDEN_FRACTION);
        let depth = mix(1.0 - DEPTH_SHADE, 1.0, up / sin(shell.elevation_max));
        let foot_scale = shell.camera / max(shell.camera - shell.radius * up, shell.camera / MAX_SWELL);
        let tip_scale = shell.camera / max(shell.camera - tip * up, shell.camera / MAX_SWELL);
        let slot = floor((fract(angle / TAU + 1.0) * shell.slots - band_shift) / stride);
        for (var dk = -1; dk <= 1; dk++) {
            let k = (slot + f32(dk) + 2.0 * slots) % slots;
            let azimuth = (k * stride + band_shift) / shell.slots * TAU;
            let direction = vec2<f32>(cos(azimuth), sin(azimuth)) * cos_elevation;
            // Unique per ray while a ring holds fewer than 131 rays.
            let ray = j * 131u + u32(k);
            let a = direction * shell.radius;
            let ab = direction * shell.reach;
            // Along the ray's line, past its foot and tip too, so a flare has no hard ends.
            let along_line = dot(local - a, ab) / max(dot(ab, ab), 1.0e-4);
            let t = clamp(along_line, 0.0, 1.0);
            let scale = mix(foot_scale, tip_scale, t);
            // The flare: a soft pulse travelling from foot to tip over its life, then a rest. It
            // builds out of nothing as it leaves the foot and thins away toward the tip.
            let life = FLARE_LIFE * (0.7 + 0.6 * ray_random(ray, LIFE_SALT));
            let cycle = life * (1.0 + FLARE_REST);
            let age = fract(time * wrap_rate(1.0 / cycle, 1.0) + ray_random(ray, PHASE_SALT)) * (1.0 + FLARE_REST);
            let flare_at = smoothstep(0.0, 1.0, age) * 1.1;
            let from_flare = (along_line - flare_at) / FLARE_LENGTH;
            let track = smoothstep(-0.2, 0.35, along_line) * (1.0 - smoothstep(0.5, 1.1, along_line));
            let flare = exp(-from_flare * from_flare) * track * sin(PI * clamp(age, 0.0, 1.0));
            let glow = shell.rest_glow * track + shell.flare_gain * flare;
            // The ray narrows with its light, to a point at both ends of a flare.
            let spindle = SPINDLE_FLOOR + (1.0 - SPINDLE_FLOOR) * sqrt(min(glow / shell.flare_gain, 1.0));
            let width = shell.ray_width * HALO_SPREAD * scale * spindle;
            let x = length(local - a - ab * along_line) / max(width, 1.0e-3);
            if x >= 1.0 { continue; }
            let bright = pow(ray_random(ray, BRIGHT_SALT), BRIGHT_SKEW) * BRIGHT_RANGE + 1.0;
            let burn = glow * bright * scale * depth;
            let halo = exp(-x * x * 3.0) * (1.0 - x);
            let core = exp(-x * x * HALO_SPREAD * HALO_SPREAD * 6.0);
            light += vec3<f32>(halo * (1.0 - t), halo * t, core) * burn;
        }
    }
    return light;
}

// A random value in [0, 1) for one property of a ray, chosen by `salt`.
fn ray_random(ray: u32, salt: u32) -> f32 {
    return hash_unit(hash_mix(ray ^ (salt * HASH_GOLDEN)));
}
