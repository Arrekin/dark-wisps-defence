//! # Targeting
//!
//! Shared targeting layer for towers, projectiles and effects: which entities are targetable,
//! queries for targets in a seeker's reach or across the map, and the lock single-target seekers
//! publish.
//!
//! ## Architecture
//! - [`Targetable`] entities are registered in `TargetGrid` on `Insert`/`Discard` by
//!   `targeting_internal`. Moving domains update `TargetGrid` directly via `relocate` /
//!   `relocate_area` in lockstep with `GridArea`.
//! - [`TargetQuery`] pairs `TargetGrid` reach queries with entity world positions and validates
//!   locks directly against `Reach` from ECS components.
//! - [`AutoTarget`] is opt-in default single-target acquisition publishing [`TargetLock`]. Seekers
//!   with bespoke rules omit it and call `TargetQuery` directly.

use bevy::prelude::*;

use game_core::prelude::GridPosition;
use indexes::{reach::Reach, targets::{TargetKind, TargetKinds}};

mod query;

pub use query::{Candidate, TargetQuery};

pub mod prelude {
    pub use super::{TargetLock, TargetQuery};
}

/// Systems choosing targets and writing [`TargetLock`].
#[derive(SystemSet, Clone, Copy, Eq, PartialEq, Hash, Debug)]
pub struct TargetingSystems;

/// Marks an entity as targetable of this kind.
///
/// `targeting_internal` inserts the entity into `TargetGrid` when inserted and removes it when
/// discarded. Moving entities keep `TargetGrid` in step via `TargetGrid::relocate` or `relocate_area`.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
#[component(immutable)]
pub struct Targetable(pub TargetKind);
impl Targetable {
    pub const WISP: Self = Self(TargetKind::Wisp);
    pub const BUILDING: Self = Self(TargetKind::Building);
}

/// What a single-target seeker is locked on. `None` means no lock.
///
/// Immutable: writers insert a new value only when it differs, so `Insert<TargetLock>` observers
/// hear every lock change and only those.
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

/// Opt-in default single-target acquisition: holds the current lock while the target stays in
/// [`Reach`], otherwise locks on the nearest eligible target of `kinds`. Needs the seeker's attack
/// range stats, which its reach is built from; seekers without them are not served.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
#[require(TargetLock, Reach)]
pub struct AutoTarget {
    pub kinds: TargetKinds,
}
impl AutoTarget {
    pub const WISPS: Self = Self { kinds: TargetKinds::WISP };
}

/// Pauses [`AutoTarget`] for the seeker without changing its [`TargetLock`].
#[derive(Component, Default)]
pub struct TargetingPaused;
