// Radial shell of 3D light rays projected top-down, shared by the Lamp's bulb (inner shell)
// and field (outer shell).
//
// Geometry:
// - Rays originate on a hemisphere of radius `radius` in `bands` elevation rings (0 to
//   `elevation_max`) and extend outward by `reach` along their 3D radial direction.
// - Seen from above, each ring projects at `cos(elevation)`: low rays appear long and far from
//   the center, while steep rays start closer and foreshorten, leaving the pole open.
// - Each ring starts with `slots` azimuth positions, rotated by `GOLDEN_FRACTION` of the slot
//   spacing per ring to avoid radial alignment. Higher rings stride by 2x then 4x (accelerated
//   by `THINNING`) to reduce density near the top while preserving symmetry.
// - Perspective scaling (`camera` px above the lamp) widens and brightens higher rays;
//   `DEPTH_SHADE` dims lower rings for depth separation.
//
// Animation & profile:
// - Ray tracks are stationary. On each ray's own periodic cycle, a spindle-shaped flare travels
//   from foot to tip in 3D (so steep rays appear slower in top-down projection) and fades out
//   before the tip, leaving `rest_glow` between pulses.
// - Cross-section is a narrow core inside a wider halo; a skewed random boost makes a few rays
//   stand out brighter than the rest.

import package::shaders::common::clock::wrap_rate;
import package::shaders::common::core::{PI, TAU};
import package::shaders::common::hash::{HASH_GOLDEN, hash_mix, hash_unit};

struct RayShell {
    radius: f32,          // hemisphere radius where rays start, px
    reach: f32,           // 3D ray length past the hemisphere, px
    camera: f32,          // virtual camera height above the lamp for perspective scaling, px
    bands: f32,           // number of elevation rings
    slots: f32,           // azimuth slots in the base ring
    ray_width: f32,       // base core width for a horizontal ray, px
    elevation_max: f32,   // top ring elevation above ground, rad
    flare_gain: f32,
    rest_glow: f32,       // baseline track intensity between flares
};

// Ray profile & animation
const FLARE_LIFE: f32 = 1.6;            // average foot-to-tip travel time, s
const FLARE_REST: f32 = 0.6;            // pause between flares, as a fraction of FLARE_LIFE
const FLARE_LENGTH: f32 = 0.45;         // flare length as a fraction of ray reach
const HALO_SPREAD: f32 = 2.2;           // halo-to-core width ratio
const SPINDLE_FLOOR: f32 = 0.15;        // minimum width ratio at the dim ends of a flare
const BRIGHT_SKEW: f32 = 4.0;           // exponent skewing random brightness toward dim (higher = rarer bright rays)
const BRIGHT_RANGE: f32 = 1.5;          // max additive brightness boost on standout rays
const DEPTH_SHADE: f32 = 0.55;          // darkening factor at elevation 0 relative to elevation_max
const THINNING: f32 = 3.0;              // ring-thinning rate relative to true spherical circumference
const MAX_SWELL: f32 = 4.0;             // perspective scale cap for high-elevation rays
const GOLDEN_FRACTION: f32 = 0.618034;  // per-ring azimuth offset in slot units to prevent alignment

// Hash salts, one per random property of a ray
const LIFE_SALT: u32 = 1u;
const PHASE_SALT: u32 = 2u;
const BRIGHT_SALT: u32 = 3u;

// Evaluates the ray shell at `local` (world px from lamp center).
// Returns `(foot_halo, tip_halo, core)`.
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
            // Unique ray ID as long as each ring has fewer than 131 slots.
            let ray = j * 131u + u32(k);
            let a = direction * shell.radius;
            let ab = direction * shell.reach;
            // Unclamped parametric position along the ray so flares fade smoothly past foot and tip.
            let along_line = dot(local - a, ab) / max(dot(ab, ab), 1.0e-4);
            let t = clamp(along_line, 0.0, 1.0);
            let scale = mix(foot_scale, tip_scale, t);
            // Periodic flare pulse traveling from foot to tip, windowed softly at both ends.
            let life = FLARE_LIFE * (0.7 + 0.6 * ray_random(ray, LIFE_SALT));
            let cycle = life * (1.0 + FLARE_REST);
            let age = fract(time * wrap_rate(1.0 / cycle, 1.0) + ray_random(ray, PHASE_SALT)) * (1.0 + FLARE_REST);
            let flare_at = smoothstep(0.0, 1.0, age) * 1.1;
            let from_flare = (along_line - flare_at) / FLARE_LENGTH;
            let track = smoothstep(-0.2, 0.35, along_line) * (1.0 - smoothstep(0.5, 1.1, along_line));
            let flare = exp(-from_flare * from_flare) * track * sin(PI * clamp(age, 0.0, 1.0));
            let glow = shell.rest_glow * track + shell.flare_gain * flare;
            // Taper width with intensity to give each flare a spindle profile.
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

// Deterministic value in [0, 1) for a ray property keyed by `salt`.
fn ray_random(ray: u32, salt: u32) -> f32 {
    return hash_unit(hash_mix(ray ^ (salt * HASH_GOLDEN)));
}
