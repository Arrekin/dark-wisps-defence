use bevy::prelude::*;

use game_core::prelude::{EdgeSide, MapBound};

// ── Relationships ──────────────────────────────────────────────────────────────────────

#[derive(Component)]
#[relationship(relationship_target = GeneratedSunlanceBeam)]
pub struct SunlanceBeamGeneratedBy(pub Entity);

#[derive(Component)]
#[relationship_target(relationship = SunlanceBeamGeneratedBy, linked_spawn)]
pub struct GeneratedSunlanceBeam(Entity);
impl GeneratedSunlanceBeam {
    pub fn beam(&self) -> Entity {
        self.0
    }
}

// ── System sets ────────────────────────────────────────────────────────────────────────

/// Advances active bursts and applies tick damage. Start or stop beams before this set, and read
/// beam state for visuals after it.
#[derive(SystemSet, Debug, Hash, PartialEq, Eq, Clone)]
pub struct SunlanceBeamSystems;

// ── SunlanceBeam ───────────────────────────────────────────────────────────────────────

// Burst timing
const BURST_DURATION: f32 = 2.;
/// Seconds between damage ticks (the first tick triggers immediately at `t = 0`).
const TICK_INTERVAL: f32 = 0.5;
const TICK_COUNT: u32 = (BURST_DURATION / TICK_INTERVAL) as u32;

/// Lane-aligned beam fired in timed bursts.
///
/// Each burst lasts `BURST_DURATION` seconds and deals `TICK_COUNT` damage ticks spaced
/// `TICK_INTERVAL` apart. Each tick applies the generator's `AttackDamage` to every wisp in the
/// generator's `Reach` along the active lane. Kept at `Transform::IDENTITY` so child visuals can
/// position themselves directly in world coordinates.
#[derive(Component, Default)]
#[require(MapBound, Transform, Visibility)]
pub struct SunlanceBeam {
    burst: Option<Burst>,
}

struct Burst {
    side: EdgeSide,
    /// Elapsed burst time in seconds.
    elapsed: f32,
    ticks_dealt: u32,
}

impl SunlanceBeam {
    /// Starts a new burst along `side`, replacing any active burst.
    pub fn fire(&mut self, side: EdgeSide) {
        self.burst = Some(Burst { side, elapsed: 0., ticks_dealt: 0 });
    }

    /// Immediately cancels any active burst.
    pub fn put_out(&mut self) {
        self.burst = None;
    }

    /// Returns the active lane side, or `None` when not firing.
    pub fn lit_side(&self) -> Option<EdgeSide> {
        self.burst.as_ref().map(|burst| burst.side)
    }

    /// Returns the number of damage ticks due at the current elapsed time, then advances the burst
    /// by `delta` seconds.
    ///
    /// Long frames do not drop ticks: any skipped ticks are returned on the next call, and the
    /// burst ends only after both `BURST_DURATION` has elapsed and all `TICK_COUNT` ticks have been
    /// emitted.
    pub fn advance(&mut self, delta: f32) -> u32 {
        let Some(burst) = &mut self.burst else { return 0; };
        let reached_ticks = ((burst.elapsed / TICK_INTERVAL) as u32 + 1).min(TICK_COUNT);
        let due = reached_ticks - burst.ticks_dealt;
        burst.ticks_dealt = reached_ticks;
        burst.elapsed += delta;
        if burst.elapsed >= BURST_DURATION && burst.ticks_dealt == TICK_COUNT {
            self.burst = None;
        }
        due
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Advances `beam` in fixed `delta` steps until the burst ends, recording the elapsed time of each tick.
    fn tick_times(beam: &mut SunlanceBeam, delta: f32) -> Vec<f32> {
        let mut times = Vec::new();
        let mut elapsed = 0.;
        while beam.lit_side().is_some() {
            for _ in 0..beam.advance(delta) { times.push(elapsed); }
            elapsed += delta;
        }
        times
    }

    #[test]
    fn burst_deals_four_ticks_over_two_seconds() {
        let mut beam = SunlanceBeam::default();
        beam.fire(EdgeSide::Top);
        assert_eq!(beam.lit_side(), Some(EdgeSide::Top));
        assert_eq!(tick_times(&mut beam, 0.25), vec![0., 0.5, 1., 1.5]);
        assert_eq!(beam.lit_side(), None);
        assert_eq!(beam.advance(1.), 0, "a dark beam deals nothing");
    }

    #[test]
    fn long_frames_catch_up_on_skipped_ticks() {
        let mut beam = SunlanceBeam::default();
        beam.fire(EdgeSide::Left);
        assert_eq!(beam.advance(1.4), 1);
        assert_eq!(beam.advance(0.7), 2, "the ticks at 0.5 and 1.0");
        assert_eq!(beam.lit_side(), Some(EdgeSide::Left), "the tick at 1.5 is still due");
        assert_eq!(beam.advance(0.1), 1);
        assert_eq!(beam.lit_side(), None);
    }

    #[test]
    fn put_out_ends_the_burst_and_fire_restarts_it() {
        let mut beam = SunlanceBeam::default();
        beam.fire(EdgeSide::Right);
        assert_eq!(beam.advance(0.6), 1);
        beam.put_out();
        assert_eq!(beam.lit_side(), None);
        assert_eq!(beam.advance(0.6), 0);
        beam.fire(EdgeSide::Bottom);
        assert_eq!(tick_times(&mut beam, 0.1).len(), 4);
    }
}
