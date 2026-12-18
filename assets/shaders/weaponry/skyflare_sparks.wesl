// Sparks of a Skyflare, one quad per spark.
//
// - Rain: shed at full strength while the star falls. Every spark is thrown with the same power, so
//   under a high star it reaches anywhere in the lit square, and the lower the star, the closer it
//   lands. Each leaves an ember where it lands.
// - Burst: all the star has left, thrown at once over the whole square.
//
// A spark draws as the trace of its flight: it arcs over and lands, and its trail breaks up behind
// it. Seen from above, the arms leave straight and hook over as they drop.

import bevy_sprite_render::mesh2d::vertex_output::VertexOutput;
import package::shaders::common::clock::{ClockInstant, game_time_since};
import package::shaders::common::hash::{HASH_GOLDEN, hash_mix, hash_unit};
import package::shaders::common::lane_quad::LaneQuad;
import package::shaders::weaponry::skyflare_common::{
    END_HEIGHT, FALL_TIME, FLIGHT_TIME, HALF_SIDE, OPEN_HEIGHT, TRAIL_TINT, WHITE, segment_place, star_height, swell,
};

// Field order and types mirror `SkyflareSparks` in weaponry_internal/src/skyflare.rs.
struct Instance {
    aim: vec2<f32>,            // centre of the lit square, world units
    launched: ClockInstant,    // on the game clock
    seed: f32,
};

// Quads. Their sum mirrors `SkyflareSparks::QUADS_PER_INSTANCE` in weaponry_internal/src/skyflare.rs.
const RAIN_SPARKS: u32 = 380u;        // shed evenly over the whole fall
const BURST_SPARKS: u32 = 130u;

const FILL: f32 = 0.97;               // share of the lit square the landings spread over
const QUAD_PADDING: f32 = 8.0;        // space around a trail for its width and its ember, world units
const SEGMENTS: u32 = 9u;             // straight pieces a trail is drawn with

// Rain
const LAST_SHED: f32 = 0.06;          // pause in shedding before the burst, s
const RAIN_GAIN: f32 = 1.4;
const RAIN_GRAVITY: f32 = 620.0;      // units/s²
const THROW_LOW: f32 = 45.0;          // upward speed of a thrown spark, units/s
const THROW_HIGH: f32 = 120.0;
const RAIN_ROUND: f32 = 1.9;          // how early a spark spends its outward speed: higher drops steeper at the rim
const RAIN_CURL: f32 = 0.45;          // widest turn between the star and the landing, either way, rad
const TRAIL_SHARE: f32 = 0.55;        // share of its flight a spark's trail shows

// Burst
const BURST_GAIN: f32 = 2.6;
const BURST_GRAVITY: f32 = 1200.0;
const BURST_THROW: f32 = 370.0;       // units/s
const BURST_ROUND: f32 = 2.4;
const BURST_CURL: f32 = 0.14;         // widest turn, either way, rad: just enough not to look ruled
const BURST_TRAIL: f32 = 0.55;        // s
const BURST_BURNOUT: f32 = 3.5;       // how much faster a trail burns out once its spark has landed
const BURST_LOOSENESS: f32 = 0.05;    // scatter of the evenly spread landings, in sides of the square

// Trail
const ARM_WIDTH: f32 = 0.62;          // at the ground, world units
const GRAIN_RATE: f32 = 26.0;         // grains a trail breaks into, per s of flight
const DEPTH_SHADE: f32 = 0.5;         // dimming at the ground relative to the ignition height

// Ember
const EMBER_LIFE: f32 = 0.25;         // s
const EMBER_GAIN: f32 = 1.4;

struct Spark {
    age: f32,         // s since it was thrown; runs faster while a burst trail burns out
    bearing: f32,     // direction it leaves the star in, rad; turned back by its curl, so it ends at its landing place
    reach: f32,       // ground distance from `aim` to its landing
    height: f32,      // star height when thrown
    up: f32,          // upward speed when thrown, units/s
    gravity: f32,     // units/s²
    flight: f32,      // s until it lands
    curl: f32,        // turn on its way, rad
    round: f32,       // how early it spends its outward speed; see `RAIN_ROUND`
    trail: f32,       // s of flight the trail shows
    gain: f32,
    ember_life: f32,  // s
    key: u32,
};

fn roll(key: u32, salt: u32, instance: Instance) -> f32 {
    return hash_unit(hash_mix(hash_mix(key * HASH_GOLDEN + u32(instance.seed * 977.0)) + salt));
}

// Time a spark thrown up at `up` from `height` takes to land, s.
fn flight_time(height: f32, up: f32, gravity: f32) -> f32 {
    return (up + sqrt(up * up + 2.0 * gravity * height)) / gravity;
}

// Bearing and distance from `aim` of a point in the lit square, given in [0, 1] on both axes.
fn square_place(point: vec2<f32>) -> vec2<f32> {
    let offset = (point * 2.0 - 1.0) * HALF_SIDE * FILL;
    return vec2<f32>(atan2(offset.y, offset.x), length(offset));
}

fn rain_spark(index: u32, fall: f32, instance: Instance) -> Spark {
    let birth = (f32(index) + roll(index, 1u, instance)) / f32(RAIN_SPARKS) * (FALL_TIME - LAST_SHED);
    let place = square_place(vec2<f32>(roll(index, 7u, instance), roll(index, 8u, instance)));
    let height = star_height(birth);
    let up = mix(THROW_LOW, THROW_HIGH, roll(index, 5u, instance));
    let flight = flight_time(height, up, RAIN_GRAVITY);
    let reach = place.y * flight / flight_time(OPEN_HEIGHT, up, RAIN_GRAVITY);
    // Either way round, between half of the widest turn and all of it.
    let turn = 2.0 * roll(index, 9u, instance) - 1.0;
    let curl = RAIN_CURL * select(-1.0, 1.0, turn >= 0.0) * mix(0.5, 1.0, abs(turn));
    return Spark(
        fall - birth, place.x - curl, reach, height, up, RAIN_GRAVITY, flight, curl, RAIN_ROUND,
        flight * TRAIL_SHARE, RAIN_GAIN, EMBER_LIFE, index,
    );
}

fn burst_spark(index: u32, key: u32, since_burst: f32, instance: Instance) -> Spark {
    // Evenly spread over the square and loosely placed, so the burst leaves no gaps.
    let even = vec2<f32>((f32(index) + 0.5) / f32(BURST_SPARKS), f32(reverseBits(index)) / 4294967296.0);
    let loose = BURST_LOOSENESS * (vec2<f32>(roll(key, 7u, instance), roll(key, 8u, instance)) - 0.5);
    let place = square_place(saturate(even + loose));
    let up = BURST_THROW * mix(0.65, 1.15, roll(key, 5u, instance));
    let flight = flight_time(END_HEIGHT, up, BURST_GRAVITY);
    let curl = BURST_CURL * (2.0 * roll(key, 9u, instance) - 1.0);
    let age = since_burst + max(since_burst - flight, 0.0) * (BURST_BURNOUT - 1.0);
    return Spark(
        age, place.x - curl, place.y, END_HEIGHT, up, BURST_GRAVITY, flight, curl, BURST_ROUND,
        BURST_TRAIL, BURST_GAIN, 0.0, key,
    );
}

fn spark_of(quad_index: u32, instance: Instance) -> Spark {
    let fall = game_time_since(instance.launched) - FLIGHT_TIME;
    if quad_index < RAIN_SPARKS {
        return rain_spark(quad_index, fall, instance);
    }
    return burst_spark(quad_index - RAIN_SPARKS, quad_index, fall - FALL_TIME, instance);
}

fn is_lit(spark: Spark) -> bool {
    return spark.age > 0.0 && spark.age <= spark.flight + max(spark.trail, spark.ember_life);
}

// Oldest and newest moment of the spark's flight its trail shows, s after it was thrown.
fn trail_span(spark: Spark) -> vec2<f32> {
    let newest = min(spark.age, spark.flight);
    return vec2<f32>(clamp(spark.age - spark.trail, 0.0, newest), newest);
}

// Drawn offset from `aim` and height of the spark `when` s after it was thrown.
fn spark_at(spark: Spark, when: f32) -> vec3<f32> {
    let u = clamp(when / spark.flight, 0.0, 1.0);
    let r = spark.reach * (1.0 - pow(1.0 - u, spark.round));
    // The arm leaves straight and hooks over as the spark drops.
    let angle = spark.bearing + spark.curl * u * u;
    let height = max(spark.height + spark.up * when - 0.5 * spark.gravity * when * when, 0.0);
    return vec3<f32>(vec2<f32>(cos(angle), sin(angle)) * r * swell(height), height);
}

// Fits a quad around the visible trail, turned along it.
fn quad(quad_index: u32, instance: Instance) -> LaneQuad {
    let spark = spark_of(quad_index, instance);
    if !is_lit(spark) {
        return LaneQuad(vec2<f32>(0.0), vec2<f32>(0.0), vec2<f32>(0.0));
    }
    let span = trail_span(spark);
    let head = spark_at(spark, span.y).xy;
    let chord = head - spark_at(spark, span.x).xy;
    let span_length = length(chord);
    let along = select(vec2<f32>(1.0, 0.0), chord / span_length, span_length > 0.001);
    let across = vec2<f32>(-along.y, along.x);
    var low = vec2<f32>(0.0);
    var high = vec2<f32>(0.0);
    for (var i = 1u; i <= SEGMENTS; i++) {
        let offset = spark_at(spark, mix(span.y, span.x, f32(i) / f32(SEGMENTS))).xy - head;
        let place = vec2<f32>(dot(offset, along), dot(offset, across));
        low = min(low, place);
        high = max(high, place);
    }
    let middle = (low + high) * 0.5;
    let size = high - low + 2.0 * QUAD_PADDING;
    return LaneQuad(along * size.x, across * size.y, instance.aim + head + along * middle.x + across * middle.y);
}

fn trail_light(local: vec2<f32>, spark: Spark) -> vec3<f32> {
    if spark.age > spark.flight + spark.trail {
        return vec3<f32>(0.0);
    }
    let span = trail_span(spark);
    let head = spark_at(spark, span.y);
    var nearest = 1e9;
    var when = span.y;
    var height = head.z;
    var previous = head;
    var previous_when = span.y;
    for (var i = 1u; i <= SEGMENTS; i++) {
        let current_when = mix(span.y, span.x, f32(i) / f32(SEGMENTS));
        let current = spark_at(spark, current_when);
        let place = segment_place(local, previous.xy, current.xy);
        if place.x < nearest {
            nearest = place.x;
            when = mix(previous_when, current_when, place.y);
            height = mix(previous.z, current.z, place.y);
        }
        previous = current;
        previous_when = current_when;
    }
    let cooling = (spark.age - when) / spark.trail;
    let width = ARM_WIDTH * pow(swell(height), 1.7) * mix(1.0, 0.5, cooling);
    let depth = mix(1.0 - DEPTH_SHADE, 1.0, saturate(height / OPEN_HEIGHT));
    // The trail is whole near its head and breaks into grains that go out one by one.
    let grain = hash_unit(hash_mix(u32(when * GRAIN_RATE) * 7919u + spark.key));
    let bead = exp(-pow((fract(when * GRAIN_RATE) - 0.5) * 3.2, 2.0)) * smoothstep(cooling - 0.15, cooling, grain) * 1.6;
    let broken = mix(1.0, bead, smoothstep(0.15, 0.5, cooling));
    // Faint near the star, where all arms overlap.
    let clear = mix(0.25, 1.0, smoothstep(0.0, 0.3, when / spark.flight));
    let line = exp(-pow(nearest / width, 2.0)) * broken * (1.0 - cooling) * clear;
    var light = mix(WHITE, TRAIL_TINT, smoothstep(0.0, 0.35, cooling)) * line * depth;
    if spark.age < spark.flight {
        let offset = local - head.xy;
        let tip = ARM_WIDTH * pow(swell(head.z), 1.4);
        light += WHITE * exp(-dot(offset, offset) / (tip * tip));
    }
    return light * spark.gain * mix(0.5, 1.25, hash_unit(hash_mix(spark.key + 77u)));
}

// Glow a spark leaves where it lands, flat on the ground.
fn ember_light(local: vec2<f32>, spark: Spark) -> vec3<f32> {
    let since = spark.age - spark.flight;
    if since <= 0.0 || since > spark.ember_life {
        return vec3<f32>(0.0);
    }
    let offset = local - spark_at(spark, spark.flight).xy;
    let d2 = dot(offset, offset);
    let left = 1.0 - since / spark.ember_life;
    return TRAIL_TINT * EMBER_GAIN * left * left * (exp(-d2 / 1.3) + 0.22 * exp(-d2 / 14.0));
}

fn look(mesh: VertexOutput, quad_index: u32, instance: Instance) -> vec4<f32> {
    let local = mesh.world_position.xy - instance.aim;
    let spark = spark_of(quad_index, instance);
    return vec4<f32>(trail_light(local, spark) + ember_light(local, spark), 0.0);
}
