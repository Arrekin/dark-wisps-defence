import package::shaders::weaponry::skyflare_common::{FLIGHT_TIME, ball_at};

// Shared dot distribution and flight geometry for lob preview body and shadow shaders.
//
// Dots are spaced at `1 / gaps` increments of progress (`~DOT_SPACING` world units on the
// ground, capped at `MAX_DOTS`). Keeping `gaps` continuous makes existing dots stretch smoothly as
// the flight lengthens while new dots emerge from the end (`progress = 1`), rather than
// snapping all dots when the count changes. Dots fade in and out over `END_FADE` at both ends.

const DOT_SPACING: f32 = 12.0;  // target ground spacing between dots, in world units
const MAX_DOTS: u32 = 48;
const END_FADE: f32 = 0.04;     // progress fraction over which dots fade in at the start and out at the end

// Shapes of a flight. Mirror `DottedFlight::SHAPE_*` in weaponry_internal/src/lob_preview_paths.rs.
const SHAPE_PARABOLA: u32 = 0u;
const SHAPE_SKYFLARE: u32 = 1u;  // the ball's flight in `skyflare_common`, ending in the air above `aim`

// How the dots of a Skyflare's flight spread. At 1 they are evenly spaced in time and crowd over the
// target. Lower values leave more of them along the climb.
const SKYFLARE_SPREAD: f32 = 0.55;

// Field order and types mirror `DottedFlight` in weaponry_internal/src/lob_preview_paths.rs.
struct Flight {
    origin: vec2<f32>,
    aim: vec2<f32>,      // ground point under the flight's end; `target` is reserved in WGSL
    apex: f32,           // peak height above ground, in world units
    shape: u32,          // `SHAPE_*`
};

// Continuous number of `DOT_SPACING` intervals between `origin` and `aim`, clamped to `[1, MAX_DOTS - 1]`.
fn dot_gaps(flight: Flight) -> f32 {
    return clamp(distance(flight.origin, flight.aim) / DOT_SPACING, 1.0, f32(MAX_DOTS - 1u));
}

// Index of the final dot (clamped to `progress = 1.0` at the end).
fn last_dot(gaps: f32) -> u32 {
    return u32(ceil(gaps));
}

// Normalized progress along the flight in `[0, 1]` for dot `index`.
fn dot_progress(index: u32, gaps: f32) -> f32 {
    return min(f32(index) / gaps, 1.0);
}

// Endpoint fade factor in `[0, 1]` at `progress`, ramping over `END_FADE` from the start and the end.
fn dot_presence(progress: f32) -> f32 {
    return clamp(min(progress, 1.0 - progress) / END_FADE, 0.0, 1.0);
}

// Ground position and height above ground at `progress` (`[0, 1]`).
fn flight_at(flight: Flight, progress: f32) -> vec3<f32> {
    if flight.shape == SHAPE_SKYFLARE {
        let t = FLIGHT_TIME * (1.0 - pow(1.0 - progress, SKYFLARE_SPREAD));
        return ball_at(t, flight.origin, flight.aim);
    }
    return vec3<f32>(mix(flight.origin, flight.aim, progress), 4.0 * flight.apex * progress * (1.0 - progress));
}
