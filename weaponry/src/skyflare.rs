//! # Skyflare
//!
//! A ball of light lobbed high above its target cell, where it ignites into a star that falls onto
//! the cell and bursts. [`Skyflare::launched_at`] fixes the whole timeline: [`Skyflare::FLIGHT_TIME`]
//! of flight, then [`Skyflare::FALL_TIME`] of falling, then the burst.

use bevy::prelude::*;

use game_core::prelude::{GridCoords, SSS};

use super::components::Projectile;

#[derive(Component)]
#[require(Projectile)]
pub struct Skyflare {
    /// Launch point, in world units.
    pub origin: Vec2,
    /// The cell it falls onto.
    pub target: GridCoords,
    /// Launch time in absolute game-clock seconds.
    pub launched_at: f64,
    /// Seconds after launch up to which its damage has been dealt.
    pub dealt_until: f32,
}
impl Skyflare {
    /// Seconds from launch to ignition.
    pub const FLIGHT_TIME: f32 = 1.9;
    /// Seconds from ignition to the burst.
    pub const FALL_TIME: f32 = 2.7;

    /// Moves `dealt_until` to the game time `now`. Returns the span it covered, in seconds after launch.
    ///
    /// Consecutive spans share their ends, so every moment of the timeline is covered exactly once,
    /// even where the game clock and the calling system skip different frames around a pause.
    pub fn advance_to(&mut self, now: f64) -> (f32, f32) {
        let from = self.dealt_until;
        self.dealt_until = (now - self.launched_at) as f32;
        (from, self.dealt_until)
    }
}

#[derive(Component, SSS)]
pub struct BuilderSkyflare {
    pub origin: Vec2,
    pub target: GridCoords,
    pub launched_at: f64,
    /// Saved damage progress. 0 on fresh spawn.
    pub dealt_until: f32,
}
impl BuilderSkyflare {
    pub fn new(origin: Vec2, target: GridCoords, launched_at: f64) -> Self {
        Self { origin, target, launched_at, dealt_until: 0. }
    }
    pub fn with_dealt_until(mut self, dealt_until: f32) -> Self {
        self.dealt_until = dealt_until;
        self
    }
}
