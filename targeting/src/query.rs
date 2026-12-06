use bevy::{ecs::system::SystemParam, prelude::*};

use game_core::prelude::{AltitudeLevel, AreaRange, CELL_SIZE, GridArea, GridPosition, RangeType};
use indexes::{obstacles::ObstacleGrid, reach::Reach, targets::{ReachedTarget, TargetGrid, TargetKind, TargetKinds}};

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
    /// True if the matched cell lies on the reach boundary (always `false` for [`TargetQuery::all`]
    /// and [`TargetQuery::get`]).
    pub edge: bool,
}

/// Queries [`Targetable`] entities inside a [`Reach`] or anywhere on the map.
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
    ///
    /// Does not filter circular edge cells against exact world bounds (call [`AreaRange::admits`] if needed).
    pub fn in_reach<'a>(&'a self, reach: &'a Reach, kinds: TargetKinds) -> impl Iterator<Item = Candidate> + 'a {
        self.target_grid.in_reach(reach, kinds).filter_map(|target| self.candidate(target))
    }

    /// Returns the nearest target of `kinds` in `reach`. For circular `range`s, targets in edge
    /// cells are checked against the circle's exact world-space bounds.
    pub fn nearest_in_reach(&self, reach: &Reach, kinds: TargetKinds, range: &AreaRange) -> Option<Candidate> {
        self.target_grid.nearest_in_reach(reach, kinds, |target| {
            self.candidate(target).filter(|candidate| range.admits(candidate.world_position, candidate.edge))
        })
    }

    /// Returns `true` if any target of `kinds` is in `reach`. For circular `range`s, targets in
    /// edge cells are checked against the circle's exact world-space bounds.
    pub fn any_in_reach(&self, reach: &Reach, kinds: TargetKinds, range: &AreaRange) -> bool {
        match range.range_type {
            RangeType::Cells | RangeType::Lanes(_) => self.target_grid.any_in_reach(reach, kinds),
            RangeType::Circle => self.in_reach(reach, kinds).any(|candidate| range.admits(candidate.world_position, candidate.edge)),
        }
    }

    /// Returns `true` if `entity` is a [`Targetable`] of `kinds` inside `reach`. For circular
    /// `range`s, edge-cell matches are checked against the circle's exact world-space bounds.
    pub fn is_target_in_reach(&self, reach: &Reach, entity: Entity, kinds: TargetKinds, range: &AreaRange) -> bool {
        let Ok((_, &Targetable(kind), &area, transform)) = self.targetables.get(entity) else { return false; };
        if !kinds.contains(kind) { return false; }
        area.positions().any(|position| {
            let cell = reach.cell(position.coords);
            cell.is_in_reach_on(position.level) && range.admits(transform.translation.xy(), cell.edge)
        })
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
            edge: false,
        })
    }

    fn candidate(&self, target: ReachedTarget) -> Option<Candidate> {
        let ReachedTarget { entity, kind, position, distance, edge } = target;
        let (.., transform) = self.targetables.get(entity).ok()?;
        Some(Candidate { entity, kind, position, world_position: transform.translation.xy(), distance, edge })
    }
}

