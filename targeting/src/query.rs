use bevy::{ecs::system::SystemParam, prelude::*};
use nanorand::Rng;

use game_core::prelude::{AltitudeLevel, CELL_SIZE, GridArea, GridPosition};
use indexes::{obstacles::ObstacleGrid, reach::{Reach, ReachContour}, targets::{ReachedTarget, TargetGrid, TargetKind, TargetKinds}};

use crate::Targetable;

/// A target returned by [`TargetQuery`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Candidate {
    pub entity: Entity,
    pub kind: TargetKind,
    /// Cell and terrain layer where the target was matched.
    pub position: GridPosition,
    pub world_position: Vec2,
    /// Distance in cells: the reach cell's distance for reach queries, or straight-line distance
    /// from `origin` for [`TargetQuery::all`] and [`TargetQuery::get`].
    pub distance: f32,
}

/// Queries [`Targetable`] entities inside a [`Reach`] or anywhere on the map. Reach queries
/// filter candidates with [`Reach::admits`].
///
/// Reads `GridArea` and `Transform` on targetable entities. Systems that also mutate those
/// components must add `Without<Targetable>` to their mutable queries to avoid ECS access conflicts.
#[derive(SystemParam)]
pub struct TargetQuery<'w, 's> {
    target_grid: Res<'w, TargetGrid>,
    obstacle_grid: Res<'w, ObstacleGrid>,
    targetables: Query<'w, 's, (Entity, &'static Targetable, &'static GridArea, &'static Transform)>,
}
impl TargetQuery<'_, '_> {
    /// Iterates targets of `kinds` in `reach`, ordered chunk-by-chunk from the nearest chunk.
    pub fn in_reach<'a>(&'a self, reach: &'a Reach, kinds: TargetKinds) -> impl Iterator<Item = Candidate> + 'a {
        self.target_grid.in_reach(reach, kinds, |target| self.candidate(reach, target))
    }

    /// Returns the nearest target of `kinds` in `reach`.
    pub fn nearest_in_reach(&self, reach: &Reach, kinds: TargetKinds) -> Option<Candidate> {
        self.target_grid.nearest_in_reach(reach, kinds, |target| self.candidate(reach, target))
    }

    /// Returns a random target of `kinds` in `reach`, each with an equal chance.
    pub fn random_in_reach(&self, reach: &Reach, kinds: TargetKinds) -> Option<Candidate> {
        let mut rng = nanorand::tls_rng();
        // Reservoir sampling: the n-th target replaces the pick with probability 1/n.
        self.in_reach(reach, kinds).zip(1u32..)
            .filter(|&(_, seen)| rng.generate_range(0..seen) == 0)
            .last()
            .map(|(candidate, _)| candidate)
    }

    /// Returns up to `count` targets of `kinds` in `reach`, nearest first.
    pub fn nearest_in_reach_up_to(&self, reach: &Reach, kinds: TargetKinds, count: usize) -> Vec<Candidate> {
        self.target_grid.nearest_in_reach_up_to(reach, kinds, count, |target| self.candidate(reach, target))
    }

    /// Returns `true` if any target of `kinds` is in `reach`.
    pub fn any_in_reach(&self, reach: &Reach, kinds: TargetKinds) -> bool {
        match reach.contour {
            ReachContour::Cells => self.target_grid.any_in_reach(reach, kinds),
            ReachContour::Ring { .. } => self.in_reach(reach, kinds).next().is_some(),
        }
    }

    /// Returns `true` if `entity` is a [`Targetable`] of `kinds` in `reach`.
    pub fn is_target_in_reach(&self, reach: &Reach, entity: Entity, kinds: TargetKinds) -> bool {
        let Ok((_, &Targetable(kind), &area, transform)) = self.targetables.get(entity) else { return false; };
        kinds.contains(kind) && area.positions().any(|position| reach.admits(position, transform.translation.xy()))
    }

    /// Iterates all targets of `kinds` on the map whose position matches `altitude` (see
    /// [`ObstacleGrid::matches_altitude`]). Yields each entity once with its straight-line distance
    /// from `origin` in cells.
    pub fn all(&self, origin: Vec2, kinds: TargetKinds, altitude: AltitudeLevel) -> impl Iterator<Item = Candidate> + '_ {
        self.targetables.iter().filter_map(move |targetable| self.matching(targetable, origin, kinds, altitude))
    }

    /// Looks up a single `entity` using the same kind, altitude, and distance rules as [`Self::all`].
    pub fn get(&self, entity: Entity, origin: Vec2, kinds: TargetKinds, altitude: AltitudeLevel) -> Option<Candidate> {
        self.matching(self.targetables.get(entity).ok()?, origin, kinds, altitude)
    }

    fn matching(&self, (entity, &Targetable(kind), &area, transform): (Entity, &Targetable, &GridArea, &Transform), origin: Vec2, kinds: TargetKinds, altitude: AltitudeLevel) -> Option<Candidate> {
        if !kinds.contains(kind) { return None; }
        let position = area.positions().find(|&position| self.obstacle_grid.matches_altitude(position, altitude))?;
        let world_position = transform.translation.xy();
        Some(Candidate {
            entity,
            kind,
            position,
            world_position,
            distance: world_position.distance(origin) / CELL_SIZE,
        })
    }

    fn candidate(&self, reach: &Reach, target: ReachedTarget) -> Option<Candidate> {
        let ReachedTarget { entity, kind, position, distance } = target;
        let (.., transform) = self.targetables.get(entity).ok()?;
        let world_position = transform.translation.xy();
        reach.admits(position, world_position).then_some(Candidate { entity, kind, position, world_position, distance })
    }
}

