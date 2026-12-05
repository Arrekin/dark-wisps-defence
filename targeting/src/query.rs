use bevy::{ecs::system::SystemParam, prelude::*};

use game_core::prelude::{AltitudeLevel, AreaRange, CELL_SIZE, GridArea, GridPosition, RangeType};
use indexes::{obstacles::ObstacleGrid, reach::Reach, targets::{ReachedTarget, TargetGrid, TargetKind, TargetKinds}};

use crate::Targetable;

/// A target returned by [`TargetQuery`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Candidate {
    pub entity: Entity,
    pub kind: TargetKind,
    /// Cell and layer the candidate was matched at.
    pub position: GridPosition,
    pub world_position: Vec2,
    /// Distance in cells: the reach cell's distance for reach queries, or straight-line distance
    /// from `origin` for [`TargetQuery::all`] and [`TargetQuery::get`].
    pub distance: f32,
    /// Whether the matched cell lies on the reach's edge. Always `false` for [`TargetQuery::all`]
    /// and [`TargetQuery::get`].
    pub edge: bool,
}

/// Queries targetable entities inside a [`Reach`] or across the map.
///
/// Reads `GridArea` and `Transform` of every [`Targetable`]. A system using it that also writes
/// `GridArea` or `Transform` must exclude targetables from that query.
#[derive(SystemParam)]
pub struct TargetQuery<'w, 's> {
    target_grid: Res<'w, TargetGrid>,
    obstacle_grid: Res<'w, ObstacleGrid>,
    targetables: Query<'w, 's, (Entity, &'static Targetable, &'static GridArea, &'static Transform)>,
}
impl TargetQuery<'_, '_> {
    /// Targets of `kinds` in `reach`, chunk by chunk from the nearest chunk.
    pub fn in_reach<'a>(&'a self, reach: &'a Reach, kinds: TargetKinds) -> impl Iterator<Item = Candidate> + 'a {
        self.target_grid.in_reach(reach, kinds).filter_map(|target| self.candidate(target))
    }

    /// Nearest target of `kinds` in a cell of `reach`, which `range` built. In an edge cell of a
    /// circular range, the circle must also contain the target's position.
    pub fn nearest_in_reach(&self, reach: &Reach, kinds: TargetKinds, range: &AreaRange) -> Option<Candidate> {
        self.target_grid.nearest_in_reach(reach, kinds, |target| {
            self.candidate(target).filter(|candidate| range.admits(candidate.world_position, candidate.edge))
        })
    }

    /// Whether any target of `kinds` is in a cell of `reach`, which `range` built. In an edge cell
    /// of a circular range, the circle must also contain the target's position.
    pub fn any_in_reach(&self, reach: &Reach, kinds: TargetKinds, range: &AreaRange) -> bool {
        match range.range_type {
            RangeType::Cells => self.target_grid.any_in_reach(reach, kinds),
            RangeType::Circle => self.in_reach(reach, kinds).any(|candidate| range.admits(candidate.world_position, candidate.edge)),
        }
    }

    /// Whether `entity` is a [`Targetable`] of `kinds` in a cell of `reach`, which `range` built.
    /// In an edge cell of a circular range, the circle must also contain its position.
    pub fn is_target_in_reach(&self, reach: &Reach, entity: Entity, kinds: TargetKinds, range: &AreaRange) -> bool {
        let Ok((_, &Targetable(kind), &area, transform)) = self.targetables.get(entity) else { return false; };
        if !kinds.contains(kind) { return false; }
        area.positions().any(|position| {
            let cell = reach.cell(position.coords);
            cell.is_in_reach_on(position.level) && range.admits(transform.translation.xy(), cell.edge)
        })
    }

    /// Targets of `kinds` anywhere on the map matching `altitude`: one terrain layer, each cell's
    /// top for `TopLevel`, all three for `AllEncompassing`, none for `Airborne`. Each entity is
    /// yielded once with straight-line distance from `origin`.
    pub fn all(&self, origin: Vec2, kinds: TargetKinds, altitude: AltitudeLevel) -> impl Iterator<Item = Candidate> + '_ {
        self.targetables.iter().filter_map(move |targetable| self.matching(targetable, origin, kinds, altitude))
    }

    /// `entity` as in [`Self::all`], if it is a [`Targetable`] of `kinds` matching `altitude`.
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

