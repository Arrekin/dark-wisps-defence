//! # Lob
//!
//! Parabolic projectile trajectories ([`LobArc`]), flight progression ([`Lob`], [`LobArcProgress`]),
//! and flight preview state ([`LobPreview`], [`LobPreviewFlight`], [`LobPreviewScope`],
//! [`LobPreviewShown`]).
//!
//! Launchers construct [`LobArc`]s through a [`LobProfile`], which derives peak height from launch
//! angle and horizontal distance (with a soft cap at `max_apex`) and flight duration from gravity.
//!
//! Adding [`Lob`] to an entity advances its [`LobArcProgress`] and ground [`Transform`] each frame
//! and triggers [`LobLanded`] on arrival.

use bevy::prelude::*;

/// Sharpness of the transition from uncapped peak height to `max_apex`.
const APEX_CAP_HARDNESS: f32 = 4.;

/// Ballistic parameters used by a launcher to construct [`LobArc`] trajectories.
#[derive(Component, Clone, Copy, Debug)]
pub struct LobProfile {
    /// Launch angle in radians. Sets the uncapped apex: `distance * tan(angle) / 4`.
    pub launch_angle: f32,
    /// Downward acceleration in world units/s². Sets flight duration: `sqrt(8 * apex / gravity)`.
    pub gravity: f32,
    /// Soft cap on peak height, in world units.
    pub max_apex: f32,
}
impl LobProfile {
    /// Computes the trajectory from `origin` to `target`.
    pub fn arc(&self, origin: Vec2, target: Vec2) -> LobArc {
        let distance = origin.distance(target).max(1.);
        let uncapped_apex = distance * self.launch_angle.tan() / 4.;
        let apex = uncapped_apex / (1. + (uncapped_apex / self.max_apex).powf(APEX_CAP_HARDNESS)).powf(1. / APEX_CAP_HARDNESS);
        let duration = (8. * apex / self.gravity).sqrt();
        LobArc::new(origin, target, duration, apex)
    }
}

/// Parabolic trajectory between `origin` and `target` with fixed `duration` and peak height `apex`.
#[derive(Component, Clone, Copy, Debug, PartialEq)]
#[component(immutable)]
#[require(LobArcProgress)]
pub struct LobArc {
    pub origin: Vec2,
    pub target: Vec2,
    /// Total flight time in seconds.
    pub duration: f32,
    /// Peak height above ground, in world units.
    pub apex: f32,
}
impl LobArc {
    pub fn new(origin: Vec2, target: Vec2, duration: f32, apex: f32) -> Self {
        Self { origin, target, duration, apex }
    }

    /// Fraction of the trajectory covered in `seconds`.
    pub fn progress_over(&self, seconds: f32) -> f32 {
        if self.duration <= 0. { return 1.; }
        seconds / self.duration
    }

    /// Unit ground-plane direction from `origin` toward `target`.
    pub fn heading(&self) -> Vec2 {
        (self.target - self.origin).normalize_or(Vec2::X)
    }

    /// Ground position and height at normalized `progress` (`0.0` at origin, `1.0` at target).
    pub fn sample(&self, progress: f32) -> LobSample {
        LobSample {
            ground_position: self.origin.lerp(self.target, progress),
            height: 4. * self.apex * progress * (1. - progress),
        }
    }

    /// 3D speed at `progress` normalized to the launch/landing speed (`1.0` at endpoints, minimum at
    /// the apex).
    pub fn speed_ratio(&self, progress: f32) -> f32 {
        let distance = self.origin.distance(self.target);
        let launch = distance.hypot(4. * self.apex);
        if launch <= 0. { return 1.; }
        distance.hypot(4. * self.apex * (1. - 2. * progress)) / launch
    }
}

#[derive(Clone, Copy, Debug)]
pub struct LobSample {
    /// Point on the ground directly below the projectile.
    pub ground_position: Vec2,
    /// Height above ground, in world units.
    pub height: f32,
}

/// Normalized progress along a [`LobArc`], from `0.0` (origin) to `1.0` (target).
#[derive(Component, Clone, Copy, Default, Debug, PartialEq)]
pub struct LobArcProgress(pub f32);
impl LobArcProgress {
    pub fn is_at_target(&self) -> bool {
        self.0 >= 1.
    }

    /// Advances progress by `fraction`, clamping at `1.0`.
    pub fn advance(&mut self, fraction: f32) {
        self.0 = (self.0 + fraction).min(1.);
    }
}

/// Marker for an active lob flight. Advances [`LobArcProgress`] and [`Transform`] along [`LobArc`]
/// each frame and triggers [`LobLanded`] on arrival.
#[derive(Component, Default)]
#[require(Transform)]
pub struct Lob;

/// Triggered on a [`Lob`] entity when its [`LobArcProgress`] reaches `1.0`.
#[derive(EntityEvent)]
pub struct LobLanded(pub Entity);

/// Opts an entity into flight preview rendering when covered by [`LobPreviewScope`].
#[derive(Component, Default)]
pub struct LobPreview;

/// The flight a [`LobPreview`] entity wants drawn: its next shot. Absent while it has none.
///
/// Removed when the entity's [`LobPreviewShown`] is removed.
#[derive(Component, Clone, Copy, Debug, PartialEq)]
#[component(immutable)]
pub struct LobPreviewFlight {
    pub origin: Vec2,
    pub target: Vec2,
    pub shape: LobPreviewShape,
}
impl LobPreviewFlight {
    /// Unit ground-plane direction from `origin` toward `target`.
    pub fn heading(&self) -> Vec2 {
        (self.target - self.origin).normalize_or(Vec2::X)
    }

    /// Linearly interpolates between `self` (`t = 0.0`) and `other` (`t = 1.0`). Flights of
    /// different shapes do not blend: the result has the shape of `other`.
    pub fn lerp(&self, other: &LobPreviewFlight, t: f32) -> LobPreviewFlight {
        let shape = match (self.shape, other.shape) {
            (LobPreviewShape::Parabola { apex }, LobPreviewShape::Parabola { apex: other_apex }) => {
                LobPreviewShape::Parabola { apex: apex.lerp(other_apex, t) }
            }
            (_, other_shape) => other_shape,
        };
        LobPreviewFlight { origin: self.origin.lerp(other.origin, t), target: self.target.lerp(other.target, t), shape }
    }

    /// Largest difference from `other` in origin, target or peak height, in world units.
    pub fn gap(&self, other: &LobPreviewFlight) -> f32 {
        let apex_gap = match (self.shape, other.shape) {
            (LobPreviewShape::Parabola { apex }, LobPreviewShape::Parabola { apex: other_apex }) => (apex - other_apex).abs(),
            _ => 0.,
        };
        self.origin.distance(other.origin).max(self.target.distance(other.target)).max(apex_gap)
    }
}
impl From<LobArc> for LobPreviewFlight {
    fn from(arc: LobArc) -> Self {
        Self { origin: arc.origin, target: arc.target, shape: LobPreviewShape::Parabola { apex: arc.apex } }
    }
}

/// How a previewed flight rises and falls between its origin and its target.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LobPreviewShape {
    /// The flight of a [`LobArc`].
    Parabola {
        /// Peak height above ground, in world units.
        apex: f32,
    },
    /// The flight of a [`Skyflare`](crate::skyflare::Skyflare)'s ball, ending in the air above the target.
    Skyflare,
}

/// Controls which [`LobPreview`] entities display their flight preview.
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LobPreviewScope {
    #[default]
    None,
    Global,
    Entity(Entity),
}
impl LobPreviewScope {
    pub fn covers(&self, entity: Entity) -> bool {
        match self {
            LobPreviewScope::None => false,
            LobPreviewScope::Global => true,
            LobPreviewScope::Entity(scoped) => *scoped == entity,
        }
    }
}

/// Added to [`LobPreview`] entities currently covered by [`LobPreviewScope`].
#[derive(Component, Default)]
pub struct LobPreviewShown {
    /// Currently displayed flight. Snaps to [`LobPreviewFlight`] when initialized from `None`, eases
    /// toward its subsequent changes, and resets to `None` when it is removed.
    pub flight: Option<LobPreviewFlight>,
}

/// Syncs [`LobPreviewShown`] with [`LobPreviewScope`] and eases displayed flights toward
/// [`LobPreviewFlight`]. Systems updating [`LobPreviewFlight`] should run before this set.
#[derive(SystemSet, Debug, Hash, PartialEq, Eq, Clone)]
pub struct LobPreviewSystems;
