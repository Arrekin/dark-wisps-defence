//! # Targeting
//!
//! Shared targeting components and queries for towers, projectiles, and effects.
//!
//! ## Architecture
//! - [`Targetable`] marks entities that can be targeted. `targeting_internal` indexes them in
//!   `TargetGrid` on `Insert`/`Discard`; systems that move targetable entities update `TargetGrid`
//!   via `relocate` or `relocate_area` alongside `GridArea`.
//! - [`TargetQuery`] resolves targetable entities inside a [`Reach`] or across the map, pairing
//!   `TargetGrid` lookups with world positions and reach contours.
//! - [`AutoTarget`] opts a seeker into automatic single-target locking via [`TargetLock`]. Seekers
//!   with custom targeting rules omit [`AutoTarget`] and query [`TargetQuery`] directly.

use bevy::prelude::*;

use game_core::prelude::GridPosition;
use indexes::{reach::Reach, targets::{TargetKind, TargetKinds}};

mod query;

pub use query::{Candidate, TargetQuery};

pub mod prelude {
    pub use super::{TargetLock, TargetQuery};
}

/// Systems that acquire targets and update [`TargetLock`].
#[derive(SystemSet, Clone, Copy, Eq, PartialEq, Hash, Debug)]
pub struct TargetingSystems;

/// Marks an entity as targetable and classifies its [`TargetKind`].
///
/// `targeting_internal` keeps `TargetGrid` synced on `Insert`/`Discard`. Moving entities must
/// update `TargetGrid` via `relocate` or `relocate_area` when their `GridArea` changes.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
#[component(immutable)]
pub struct Targetable(pub TargetKind);
impl Targetable {
    pub const WISP: Self = Self(TargetKind::Wisp);
    pub const BUILDING: Self = Self(TargetKind::Building);
}

/// Current target locked by a single-target seeker.
///
/// Immutable so lock transitions can be observed via `Insert<TargetLock>`. Writers should use
/// `insert_if_neq` to avoid spurious notifications when the lock has not changed.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[component(immutable)]
pub enum TargetLock {
    #[default]
    None,
    Entity(Entity),
    Cell(GridPosition),
}
impl TargetLock {
    pub fn entity(self) -> Option<Entity> {
        match self {
            Self::Entity(entity) => Some(entity),
            Self::None | Self::Cell(_) => None,
        }
    }
}

/// Opts a seeker into automatic single-target locking.
///
/// Holds the current [`TargetLock`] while that target remains in [`Reach`]; otherwise locks onto
/// the target of `kinds` that `pick` selects.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
#[require(TargetLock, Reach)]
pub struct AutoTarget {
    pub kinds: TargetKinds,
    pub pick: TargetPick,
}
impl AutoTarget {
    pub const NEAREST_WISP: Self = Self { kinds: TargetKinds::WISP, pick: TargetPick::Nearest };
    pub const RANDOM_WISP: Self = Self { kinds: TargetKinds::WISP, pick: TargetPick::Random };
}

/// How an [`AutoTarget`] seeker chooses among the eligible targets in its [`Reach`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TargetPick {
    Nearest,
    /// Every target has an equal chance.
    Random,
}

/// Suspends targeting for this seeker (both [`AutoTarget`] and custom targeting systems) without
/// clearing its [`TargetLock`].
#[derive(Component, Default)]
pub struct TargetingPaused;
