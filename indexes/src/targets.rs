//! # Target Grid
//!
//! Spatial index of targetable entities by cell and terrain layer. Alongside per-cell entity lists,
//! it maintains 8×8 chunk occupancy bitmasks per [`TargetKind`] and layer so reach queries can skip
//! empty cells and irrelevant target kinds with bitwise checks.

use std::ops::Range;

use bevy::prelude::*;
use smallvec::SmallVec;
use strum::{EnumCount, EnumIter, IntoEnumIterator};

use game_core::prelude::{AltitudeLevel, Bounds, GridArea, GridCoords, GridPosition};
use grids::{base::{BaseGrid, GridCell, GridStack}, chunks::{ChunkBitGrid, ChunkLayout}};

use crate::reach::{Reach, ReachChunk};

/// Category of a targetable entity.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, EnumCount, EnumIter)]
pub enum TargetKind {
    Wisp,
    Building,
}
impl TargetKind {
    /// Returns `true` if entities of this kind can occupy multiple cells.
    pub const fn can_span_cells(self) -> bool {
        matches!(self, Self::Building)
    }

    const fn bit(self) -> u8 {
        1 << self as u8
    }
}

/// Bitset of [`TargetKind`] values.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct TargetKinds(u8);
impl TargetKinds {
    pub const NONE: Self = Self(0);
    pub const WISP: Self = Self(TargetKind::Wisp.bit());
    pub const BUILDING: Self = Self(TargetKind::Building.bit());
    pub const ALL: Self = Self((1 << TargetKind::COUNT) - 1);

    pub const fn contains(self, kind: TargetKind) -> bool {
        self.0 & kind.bit() != 0
    }
    /// Returns this set with `kind` added.
    pub const fn with(self, kind: TargetKind) -> Self {
        Self(self.0 | kind.bit())
    }
    pub fn iter(self) -> impl Iterator<Item = TargetKind> {
        TargetKind::iter().filter(move |&kind| self.contains(kind))
    }
}
impl From<TargetKind> for TargetKinds {
    fn from(kind: TargetKind) -> Self {
        Self(kind.bit())
    }
}

/// Target found inside a [`Reach`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ReachedTarget {
    pub entity: Entity,
    pub kind: TargetKind,
    /// Cell and terrain layer where the target was matched.
    pub position: GridPosition,
    /// See [`crate::reach::ReachCell::distance`].
    pub distance: f32,
}

/// Spatial index mapping each cell and terrain layer to the targetable entities occupying it.
///
/// Multi-cell entities are indexed in every cell they cover. Entities only exist on the three
/// terrain layers (`Underground`, `OnGround`, `OnElevation`), and each `(kind, layer)` occupancy
/// bit is set whenever at least one entity of that kind is present in that cell and layer.
#[derive(Resource, Default)]
pub struct TargetGrid {
    cells: BaseGrid<GridStack<Vec<(Entity, TargetKind)>>, ()>,
    /// Indexed by `TargetKind as usize`, then by layer.
    occupancy: [GridStack<ChunkBitGrid>; TargetKind::COUNT],
}
impl TargetGrid {
    pub fn new_with_size(bounds: impl Into<Bounds>) -> Self {
        let bounds = bounds.into();
        Self {
            cells: BaseGrid::new_with_size(bounds),
            occupancy: std::array::from_fn(|_| std::array::from_fn(|_| ChunkBitGrid::new(bounds))),
        }
    }

    pub fn bounds(&self) -> Bounds {
        self.cells.bounds
    }

    /// Returns the chunk layout used to index [`Self::layer_mask`].
    pub fn layout(&self) -> ChunkLayout {
        self.occupancy[0][0].layout
    }

    /// Inserts `entity` into every cell of `area` at `area.origin.level`. All cells must be in
    /// bounds and the level must be a terrain layer.
    pub fn insert(&mut self, area: GridArea, entity: Entity, kind: TargetKind) {
        for position in area.positions() {
            self.cells[position].push((entity, kind));
            self.occupancy[kind as usize].at_mut(position.level).set(position.coords);
        }
    }

    /// Removes `entity` from every cell of `area` at `area.origin.level` and returns its kind, or
    /// `None` if it was not present. Out-of-bounds and absent cells are ignored.
    pub fn remove(&mut self, area: GridArea, entity: Entity) -> Option<TargetKind> {
        area.positions().fold(None, |kind, position| self.remove_at(position, entity).or(kind))
    }

    /// Moves a single-cell `entity` from `from` to `to`. `to` must be in bounds.
    pub fn relocate(&mut self, from: GridPosition, to: GridPosition, entity: Entity) {
        self.relocate_area(GridArea::cell(from), GridArea::cell(to), entity);
    }

    /// Moves `entity` from `from` to `to`. All cells in `to` must be in bounds.
    pub fn relocate_area(&mut self, from: GridArea, to: GridArea, entity: Entity) {
        if from == to { return; }
        let Some(kind) = self.remove(from, entity) else { return; };
        self.insert(to, entity, kind);
    }

    /// Iterates `(entity, kind)` pairs matching `kinds` at `position` (empty if out of bounds).
    ///
    /// Layer selection depends on `position.level`: a single terrain layer (`TopLevel` maps to
    /// `OnElevation` since this grid does not consult terrain), all three layers for
    /// `AllEncompassing`, or none for `Airborne`.
    pub fn targets_at(&self, position: GridPosition, kinds: TargetKinds) -> impl Iterator<Item = (Entity, TargetKind)> {
        self.listed(position.coords, Self::layers(position.level), kinds)
    }

    /// Like [`Self::targets_at`], yielding only entity IDs.
    pub fn entities_at(&self, position: GridPosition, kinds: TargetKinds) -> impl Iterator<Item = Entity> {
        self.targets_at(position, kinds).map(|(entity, _)| entity)
    }

    /// Iterates entities of `kinds` at `coords` on `lowest` and every terrain layer above it
    /// (empty if out of bounds).
    pub fn entities_from_level_upwards(&self, coords: GridCoords, lowest: AltitudeLevel, kinds: TargetKinds) -> impl Iterator<Item = Entity> {
        self.listed(coords, lowest.three_layer_index()..AltitudeLevel::THREE_LAYERS.len(), kinds).map(|(entity, _)| entity)
    }

    /// Returns `true` if any entity of `kinds` exists at `position` (using [`Self::targets_at`]
    /// layer rules).
    pub fn any_at(&self, position: GridPosition, kinds: TargetKinds) -> bool {
        self.targets_at(position, kinds).next().is_some()
    }

    /// Returns the 64-bit occupancy mask for `chunk_index` on `layer`, combining all kinds in
    /// `kinds`. `layer` must be a terrain layer.
    pub fn layer_mask(&self, chunk_index: usize, kinds: TargetKinds, layer: AltitudeLevel) -> u64 {
        kinds.iter().fold(0, |mask, kind| mask | self.occupancy[kind as usize].at(layer).chunk_mask(chunk_index))
    }

    /// Maps targets of `kinds` in `reach` through `accept`, yielding each `Some` result
    /// chunk-by-chunk from the nearest chunk. Multi-cell entities are deduplicated and yielded at
    /// the first cell where `accept` returns `Some`.
    pub fn in_reach<'a, T>(
        &'a self,
        reach: &'a Reach,
        kinds: TargetKinds,
        mut accept: impl FnMut(ReachedTarget) -> Option<T>,
    ) -> impl Iterator<Item = T> {
        let mut seen = SmallVec::<[Entity; 16]>::new();
        reach.chunks.iter()
            .flat_map(move |chunk| self.in_reach_chunk(reach, chunk, kinds))
            .filter_map(move |target| {
                if seen.contains(&target.entity) { return None; }
                let value = accept(target)?;
                if target.kind.can_span_cells() { seen.push(target.entity); }
                Some(value)
            })
    }

    /// Returns the `accept` result for the nearest target of `kinds` in `reach` that `accept`
    /// accepts, breaking ties by iteration order.
    ///
    /// Stops once remaining chunks cannot improve on the current best distance, and only invokes
    /// `accept` for candidates closer than the current best.
    pub fn nearest_in_reach<T>(&self, reach: &Reach, kinds: TargetKinds, mut accept: impl FnMut(ReachedTarget) -> Option<T>) -> Option<T> {
        let mut nearest = None;
        let mut nearest_distance = f32::INFINITY;
        for chunk in reach.chunks.iter() {
            if chunk.min_distance >= nearest_distance { break; }
            for target in self.in_reach_chunk(reach, chunk, kinds) {
                if target.distance < nearest_distance && let Some(value) = accept(target) {
                    nearest_distance = target.distance;
                    nearest = Some(value);
                }
            }
        }
        nearest
    }

    /// Returns up to `count` accepted results for targets of `kinds` in `reach`, ordered nearest
    /// first with ties broken by iteration order. Multi-cell entities appear at most once, at
    /// their nearest accepted cell.
    ///
    /// Stops once remaining chunks cannot beat the farthest kept target, and only invokes
    /// `accept` for candidates closer than the current cutoff (and closer than any prior entry
    /// for the same entity).
    pub fn nearest_in_reach_up_to<T>(
        &self,
        reach: &Reach,
        kinds: TargetKinds,
        count: usize,
        mut accept: impl FnMut(ReachedTarget) -> Option<T>,
    ) -> Vec<T> {
        if count == 0 { return Vec::new(); }
        let mut nearest: Vec<(f32, Entity, T)> = Vec::with_capacity(count);
        // Distance threshold a candidate must beat to enter the top `count`.
        let bound = |nearest: &[(f32, Entity, T)]| nearest.get(count - 1).map_or(f32::INFINITY, |&(distance, ..)| distance);
        for chunk in reach.chunks.iter() {
            if chunk.min_distance >= bound(&nearest) { break; }
            for target in self.in_reach_chunk(reach, chunk, kinds) {
                if target.distance >= bound(&nearest) { continue; }
                let kept = nearest.iter().position(|&(_, entity, _)| entity == target.entity);
                if let Some(index) = kept && nearest[index].0 <= target.distance { continue; }
                let Some(value) = accept(target) else { continue; };
                if let Some(index) = kept { nearest.remove(index); }
                let index = nearest.partition_point(|&(distance, ..)| distance <= target.distance);
                nearest.insert(index, (target.distance, target.entity, value));
                nearest.truncate(count);
            }
        }
        nearest.into_iter().map(|(.., value)| value).collect()
    }

    /// Returns `true` if any target of `kinds` occupies any cell in `reach` (including edge cells).
    pub fn any_in_reach(&self, reach: &Reach, kinds: TargetKinds) -> bool {
        reach.chunks.iter().any(|chunk| {
            AltitudeLevel::THREE_LAYERS.into_iter().any(|layer| chunk.masks.at(layer) & self.layer_mask(chunk.chunk_index, kinds, layer) != 0)
        })
    }

    /// Maps `altitude` to the corresponding terrain layer index range.
    fn layers(altitude: AltitudeLevel) -> Range<usize> {
        match altitude {
            AltitudeLevel::Underground | AltitudeLevel::OnGround | AltitudeLevel::OnElevation | AltitudeLevel::TopLevel => {
                let layer = altitude.three_layer_index();
                layer..layer + 1
            }
            AltitudeLevel::AllEncompassing => 0..AltitudeLevel::THREE_LAYERS.len(),
            AltitudeLevel::Airborne => 0..0,
        }
    }

    /// Iterates matching `(entity, kind)` pairs at `coords` across the given terrain layer indices.
    fn listed(&self, coords: GridCoords, layers: Range<usize>, kinds: TargetKinds) -> impl Iterator<Item = (Entity, TargetKind)> {
        self.cells.get(coords).into_iter()
            .flat_map(move |cell| cell[layers.clone()].iter())
            .flat_map(move |listed| listed.iter().copied().filter(move |&(_, kind)| kinds.contains(kind)))
    }

    /// Removes `entity` from `position`, clearing its occupancy bit if no other entity of the same
    /// kind remains.
    fn remove_at(&mut self, position: GridPosition, entity: Entity) -> Option<TargetKind> {
        if !self.cells.bounds.contains(position.coords) { return None; }
        let listed = &mut self.cells[position];
        let index = listed.iter().position(|&(listed_entity, _)| listed_entity == entity)?;
        let (_, kind) = listed.swap_remove(index);
        if !listed.iter().any(|&(_, listed_kind)| listed_kind == kind) {
            self.occupancy[kind as usize].at_mut(position.level).clear(position.coords);
        }
        Some(kind)
    }

    /// Iterates targets of `kinds` inside a single [`ReachChunk`] across all terrain layers.
    fn in_reach_chunk<'a>(&'a self, reach: &'a Reach, chunk: &'a ReachChunk, kinds: TargetKinds) -> impl Iterator<Item = ReachedTarget> + 'a {
        let layout = self.layout();
        AltitudeLevel::THREE_LAYERS.into_iter().flat_map(move |layer| {
            let hits = chunk.masks.at(layer) & self.layer_mask(chunk.chunk_index, kinds, layer);
            layout.iter_mask_coords(chunk.chunk_index, hits).flat_map(move |coords| {
                let distance = reach.cell(coords).distance;
                let position = coords.at(layer);
                self.targets_at(position, kinds).map(move |(entity, kind)| ReachedTarget { entity, kind, position, distance })
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use game_core::prelude::{GridCoords, GridImprint};

    use crate::{obstacles::ObstacleGrid, reach::{ReachRule, ReachShape, ReachSource}};

    use super::*;

    const BOUNDS: Bounds = Bounds::new(20, 14);

    fn entities<const N: usize>() -> [Entity; N] {
        let mut world = World::new();
        std::array::from_fn(|_| world.spawn_empty().id())
    }

    #[test]
    fn kinds_keep_separate_occupancy() {
        let [wisp, building] = entities();
        let mut grid = TargetGrid::new_with_size(BOUNDS);
        let wisp_coords = GridCoords::new(1, 1);
        let building_coords = GridCoords::new(3, 1);
        grid.insert(GridArea::cell(wisp_coords.at(AltitudeLevel::OnGround)), wisp, TargetKind::Wisp);
        grid.insert(GridArea::cell(building_coords.at(AltitudeLevel::OnGround)), building, TargetKind::Building);

        let (chunk, wisp_bit) = grid.layout().locate(wisp_coords);
        let (_, building_bit) = grid.layout().locate(building_coords);
        assert_eq!(grid.layer_mask(chunk, TargetKinds::WISP, AltitudeLevel::OnGround), wisp_bit);
        assert_eq!(grid.layer_mask(chunk, TargetKinds::BUILDING, AltitudeLevel::OnGround), building_bit);
        assert_eq!(grid.layer_mask(chunk, TargetKinds::ALL, AltitudeLevel::OnGround), wisp_bit | building_bit);
        assert_eq!(grid.layer_mask(chunk, TargetKinds::NONE, AltitudeLevel::OnGround), 0);

        let position = building_coords.at(AltitudeLevel::OnGround);
        assert!(!grid.any_at(position, TargetKinds::WISP));
        assert!(grid.any_at(position, TargetKinds::BUILDING));
        assert_eq!(grid.targets_at(position, TargetKinds::WISP).count(), 0);
        assert_eq!(grid.targets_at(position, TargetKinds::BUILDING).collect::<Vec<_>>(), vec![(building, TargetKind::Building)]);
    }

    #[test]
    fn altitude_selects_layers() {
        let [underground, ground, elevated] = entities();
        let mut grid = TargetGrid::new_with_size(BOUNDS);
        let cell = GridCoords::new(9, 2);
        grid.insert(GridArea::cell(cell.at(AltitudeLevel::Underground)), underground, TargetKind::Wisp);
        grid.insert(GridArea::cell(cell.at(AltitudeLevel::OnGround)), ground, TargetKind::Wisp);
        grid.insert(GridArea::cell(cell.at(AltitudeLevel::OnElevation)), elevated, TargetKind::Wisp);

        let (chunk, cell_bit) = grid.layout().locate(cell);
        for layer in AltitudeLevel::THREE_LAYERS {
            assert_eq!(grid.layer_mask(chunk, TargetKinds::WISP, layer), cell_bit, "{layer:?}");
        }
        grid.remove(GridArea::cell(cell.at(AltitudeLevel::OnGround)), ground);
        assert_eq!(grid.layer_mask(chunk, TargetKinds::WISP, AltitudeLevel::OnGround), 0);
        assert_eq!(grid.layer_mask(chunk, TargetKinds::WISP, AltitudeLevel::Underground), cell_bit);
        grid.insert(GridArea::cell(cell.at(AltitudeLevel::OnGround)), ground, TargetKind::Wisp);

        let at = |altitude| grid.entities_at(cell.at(altitude), TargetKinds::WISP).collect::<Vec<_>>();
        assert_eq!(at(AltitudeLevel::OnGround), vec![ground]);
        assert_eq!(at(AltitudeLevel::AllEncompassing), vec![underground, ground, elevated]);
        assert_eq!(at(AltitudeLevel::TopLevel), vec![elevated]);
        assert_eq!(at(AltitudeLevel::Airborne), vec![]);

        let upwards = |lowest| grid.entities_from_level_upwards(cell, lowest, TargetKinds::WISP).collect::<Vec<_>>();
        assert_eq!(upwards(AltitudeLevel::Underground), vec![underground, ground, elevated]);
        assert_eq!(upwards(AltitudeLevel::OnElevation), vec![elevated]);
        assert_eq!(grid.entities_from_level_upwards(cell, AltitudeLevel::Underground, TargetKinds::BUILDING).count(), 0);
    }

    #[test]
    fn bit_stays_while_kind_remains_in_cell() {
        let [first, second, building] = entities();
        let mut grid = TargetGrid::new_with_size(BOUNDS);
        let position = GridCoords::new(12, 6).at(AltitudeLevel::OnGround);
        let area = GridArea::cell(position);
        grid.insert(area, first, TargetKind::Wisp);
        grid.insert(area, second, TargetKind::Wisp);
        grid.insert(area, building, TargetKind::Building);
        let (chunk, cell_bit) = grid.layout().locate(position.coords);

        grid.remove(area, first);
        assert_eq!(grid.layer_mask(chunk, TargetKinds::WISP, AltitudeLevel::OnGround), cell_bit);
        grid.remove(area, second);
        assert_eq!(grid.layer_mask(chunk, TargetKinds::WISP, AltitudeLevel::OnGround), 0);
        assert_eq!(grid.layer_mask(chunk, TargetKinds::BUILDING, AltitudeLevel::OnGround), cell_bit);

        // Removing an entity that is not present is a no-op.
        grid.remove(area, first);
        assert_eq!(grid.layer_mask(chunk, TargetKinds::BUILDING, AltitudeLevel::OnGround), cell_bit);
    }

    #[test]
    fn relocate_moves_entry_and_bits() {
        let [wisp] = entities();
        let mut grid = TargetGrid::new_with_size(BOUNDS);
        let from = GridCoords::new(7, 7).at(AltitudeLevel::OnGround);
        let to = GridCoords::new(8, 7).at(AltitudeLevel::OnElevation);
        grid.insert(GridArea::cell(from), wisp, TargetKind::Wisp);
        grid.relocate(from, to, wisp);

        let (from_chunk, _) = grid.layout().locate(from.coords);
        let (to_chunk, to_bit) = grid.layout().locate(to.coords);
        assert_ne!(from_chunk, to_chunk);
        assert!(AltitudeLevel::THREE_LAYERS.into_iter().all(|layer| grid.layer_mask(from_chunk, TargetKinds::WISP, layer) == 0));
        assert_eq!(grid.layer_mask(to_chunk, TargetKinds::WISP, AltitudeLevel::OnElevation), to_bit);
        assert_eq!(grid.targets_at(from, TargetKinds::WISP).count(), 0);
        assert_eq!(grid.targets_at(to, TargetKinds::WISP).collect::<Vec<_>>(), vec![(wisp, TargetKind::Wisp)]);
    }

    #[test]
    fn multi_cell_entity_is_listed_in_every_cell() {
        let [building] = entities();
        let mut grid = TargetGrid::new_with_size(BOUNDS);
        // Straddles chunks (0,0), (1,0), (0,1), (1,1).
        let area = GridArea::new(GridCoords::new(7, 7).at(AltitudeLevel::OnGround), GridImprint::square(2));
        grid.insert(area, building, TargetKind::Building);

        for cell in area.iter() {
            let (chunk, cell_bit) = grid.layout().locate(cell);
            assert_eq!(grid.layer_mask(chunk, TargetKinds::BUILDING, AltitudeLevel::OnGround) & cell_bit, cell_bit);
            assert_eq!(grid.targets_at(cell.at(AltitudeLevel::AllEncompassing), TargetKinds::ALL).collect::<Vec<_>>(), vec![(building, TargetKind::Building)]);
        }

        grid.remove(area, building);
        let layout = grid.layout();
        assert!((0..layout.chunk_count()).all(|chunk| AltitudeLevel::THREE_LAYERS.into_iter().all(|layer| grid.layer_mask(chunk, TargetKinds::ALL, layer) == 0)));
    }

    #[test]
    fn reach_queries_filter_by_kind_layer_and_distance() {
        let bounds = Bounds::new(40, 30);
        let [near, far, outside, elevated, building] = entities();
        let mut grid = TargetGrid::new_with_size(bounds);
        let near_area = GridArea::cell(GridCoords::new(21, 15).at(AltitudeLevel::OnGround));
        let far_area = GridArea::cell(GridCoords::new(20, 19).at(AltitudeLevel::OnGround));
        grid.insert(near_area, near, TargetKind::Wisp);
        grid.insert(far_area, far, TargetKind::Wisp);
        grid.insert(GridArea::cell(GridCoords::new(30, 15).at(AltitudeLevel::OnGround)), outside, TargetKind::Wisp);
        grid.insert(GridArea::cell(GridCoords::new(22, 15).at(AltitudeLevel::OnElevation)), elevated, TargetKind::Wisp);
        // Multi-cell building straddling chunk borders inside reach.
        grid.insert(GridArea::new(GridCoords::new(23, 15).at(AltitudeLevel::OnGround), GridImprint::square(2)), building, TargetKind::Building);

        let obstacle_grid = ObstacleGrid::new_with_size(bounds);
        let source = ReachSource::new(ReachShape::Cells, 0., 8., ReachRule::Level(AltitudeLevel::OnGround));
        let reach = Reach::new(source, GridArea::cell(GridCoords::new(20, 15).at(AltitudeLevel::OnGround)), &obstacle_grid);

        let mut wisps: Vec<_> = grid.in_reach(&reach, TargetKinds::WISP, Some).map(|target| (target.entity, target.distance)).collect();
        wisps.sort_by(|first, second| first.1.total_cmp(&second.1));
        assert_eq!(wisps, vec![(near, 1.), (far, 4.)]);
        assert!(grid.any_in_reach(&reach, TargetKinds::WISP));
        assert_eq!(grid.in_reach(&reach, TargetKinds::ALL, Some).filter(|target| target.entity == building).count(), 1);

        let nearest = grid.nearest_in_reach(&reach, TargetKinds::WISP, Some).expect("wisp in reach");
        assert_eq!(nearest.entity, near);
        let second = grid.nearest_in_reach(&reach, TargetKinds::WISP, |target| (target.entity != near).then_some(target)).expect("second wisp");
        assert_eq!(second.entity, far);
        assert_eq!(grid.nearest_in_reach(&reach, TargetKinds::WISP, |_| None::<ReachedTarget>), None);

        let nearest_entities = |kinds, count| grid.nearest_in_reach_up_to(&reach, kinds, count, Some).into_iter().map(|target| target.entity).collect::<Vec<_>>();
        assert_eq!(nearest_entities(TargetKinds::WISP, 1), vec![near]);
        assert_eq!(nearest_entities(TargetKinds::WISP, 5), vec![near, far]);
        assert_eq!(nearest_entities(TargetKinds::WISP, 0), Vec::<Entity>::new());
        assert_eq!(nearest_entities(TargetKinds::ALL, 5), vec![near, building, far]);
        let without_near = grid.nearest_in_reach_up_to(&reach, TargetKinds::WISP, 1, |target| (target.entity != near).then_some(target.entity));
        assert_eq!(without_near, vec![far]);

        grid.remove(near_area, near);
        grid.remove(far_area, far);
        assert!(!grid.any_in_reach(&reach, TargetKinds::WISP));
        assert!(grid.any_in_reach(&reach, TargetKinds::BUILDING));
    }
}
