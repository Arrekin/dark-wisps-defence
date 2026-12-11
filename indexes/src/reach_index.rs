//! # Reach Index
//!
//! Reverse spatial index mapping cells to the entities whose [`Reach`] covers them (the inverse
//! of [`Reach`]). Automatically indexes every entity with [`Reach`] and [`ReachKind`] unless
//! marked with [`SkipIndexingReach`]; queries filter by [`ReachKinds`].
//!
//! ## Architecture
//! - Each cell stores the covering entities and the terrain layers each reaches there.
//! - Each indexed entry caches its previously indexed 8×8 chunk masks so updates diff old vs. new
//!   masks chunk by chunk and touch only changed cells.
//! - Per-kind, per-layer [`ChunkBitGrid`] occupancy masks answer presence and layer-mask queries
//!   in O(1) without scanning cell lists.

use bevy::{ecs::entity::EntityHashMap, prelude::*};
use smallvec::SmallVec;
use strum::{EnumCount, EnumIter, IntoEnumIterator};

use game_core::prelude::{AltitudeLevel, Bounds, GridArea, GridCoords, GridPosition};
use grids::{GridVersion, base::{BaseGrid, GridCell, GridSingle, GridStack}, chunks::{ChunkBitGrid, ChunkLayout}, slot_index::{Slot, Slots}};

use crate::reach::{Reach, ReachChunk, ReachContour, ReachLayerMask};

/// Category of an entity's [`Reach`] in [`ReachIndex`].
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq, Hash, EnumCount, EnumIter)]
#[component(immutable)]
pub enum ReachKind {
    Tower,
}
impl ReachKind {
    const fn bit(self) -> u8 {
        1 << self as u8
    }
}

/// Opts an entity's [`Reach`] out of [`ReachIndex`].
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct SkipIndexingReach;

/// Bitset of [`ReachKind`] values.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ReachKinds(u8);
impl ReachKinds {
    pub const NONE: Self = Self(0);
    pub const TOWER: Self = Self(ReachKind::Tower.bit());
    pub const ALL: Self = Self((1 << ReachKind::COUNT) - 1);

    pub const fn contains(self, kind: ReachKind) -> bool {
        self.0 & kind.bit() != 0
    }
    /// Returns this set with `kind` added.
    pub const fn with(self, kind: ReachKind) -> Self {
        Self(self.0 | kind.bit())
    }
    pub fn iter(self) -> impl Iterator<Item = ReachKind> {
        ReachKind::iter().filter(move |&kind| self.contains(kind))
    }
}
impl From<ReachKind> for ReachKinds {
    fn from(kind: ReachKind) -> Self {
        Self(kind.bit())
    }
}

/// Stable slot handle for an indexed entity; freed for reuse when the entity is removed.
pub type ReachSlot = Slot<IndexedReach>;

/// Index entry for a single entity's [`Reach`].
#[derive(Clone, Debug)]
pub struct IndexedReach {
    pub entity: Entity,
    pub kind: ReachKind,
    pub contour: ReachContour,
    pub slot: ReachSlot,
    /// Currently indexed chunks, sorted by `chunk_index`.
    chunks: Vec<ReachChunk>,
}

/// Per-cell reference to an [`IndexedReach`] and the layers it covers there.
#[derive(Clone, Copy, Debug)]
struct ListedReach {
    slot: ReachSlot,
    kind: ReachKind,
    /// Reached terrain layers in this cell (always non-empty).
    layers: ReachLayerMask,
}

/// Reverse spatial index mapping cells to the entities whose [`Reach`] covers them.
///
/// Altitude arguments passed to queries must be concrete terrain layers
/// ([`AltitudeLevel::THREE_LAYERS`]).
#[derive(Resource, Default)]
pub struct ReachIndex {
    entries: Slots<IndexedReach>,
    entity_slots: EntityHashMap<ReachSlot>,
    /// Per-cell list of covering reaches; each slot appears at most once per cell.
    cells: BaseGrid<GridSingle<Vec<ListedReach>>, ()>,
    /// Per-kind, per-layer cell occupancy bitmasks, indexed by `ReachKind as usize`.
    occupancy: [GridStack<ChunkBitGrid>; ReachKind::COUNT],
    /// Monotonic version counter per `ReachKind`, indexed by `ReachKind as usize`.
    versions: [GridVersion; ReachKind::COUNT],
}
impl ReachIndex {
    pub fn new_with_size(bounds: impl Into<Bounds>) -> Self {
        let bounds = bounds.into();
        Self {
            cells: BaseGrid::new_with_size(bounds),
            occupancy: std::array::from_fn(|_| std::array::from_fn(|_| ChunkBitGrid::new(bounds))),
            ..default()
        }
    }

    pub fn bounds(&self) -> Bounds {
        self.cells.bounds
    }

    /// Returns the chunk layout used to index [`Self::layer_mask`].
    pub fn layout(&self) -> ChunkLayout {
        self.occupancy[0][0].layout
    }

    /// Version counter incremented whenever a reach of `kind` is upserted or removed.
    pub fn version_of(&self, kind: ReachKind) -> GridVersion {
        self.versions[kind as usize]
    }

    /// Raw slot table indexed by [`ReachSlot`]; freed slots are `None`.
    pub fn slots(&self) -> &[Option<IndexedReach>] {
        self.entries.as_slice()
    }

    /// Returns the index entry for `entity`, or `None` if not indexed.
    pub fn get(&self, entity: Entity) -> Option<&IndexedReach> {
        self.entries.get(*self.entity_slots.get(&entity)?)
    }

    /// Iterates reaches of `kinds` covering `coords` with their reached layers (empty if out of
    /// bounds).
    pub fn listed_at(&self, coords: GridCoords, kinds: ReachKinds) -> impl Iterator<Item = (&IndexedReach, ReachLayerMask)> {
        self.cells.get(coords).into_iter()
            .flat_map(|cell| cell.iter())
            .filter(move |listed| kinds.contains(listed.kind))
            .filter_map(|listed| self.entries.get(listed.slot).map(|entry| (entry, listed.layers)))
    }

    /// Iterates all cells covered on any terrain layer by at least one reach of `kinds`.
    pub fn reached_cells(&self, kinds: ReachKinds) -> impl Iterator<Item = GridCoords> {
        let layout = self.layout();
        (0..layout.chunk_count()).flat_map(move |chunk_index| {
            let reached = AltitudeLevel::THREE_LAYERS.into_iter()
                .fold(0, |mask, layer| mask | self.layer_mask(chunk_index, kinds, layer));
            layout.iter_mask_coords(chunk_index, reached)
        })
    }

    /// Iterates entities of `kinds` covering `position` (empty if out of bounds).
    pub fn entities_reaching(&self, position: GridPosition, kinds: ReachKinds) -> impl Iterator<Item = Entity> {
        self.listed_at(position.coords, kinds)
            .filter(move |(_, layers)| layers.contains(position.level))
            .map(|(entry, _)| entry.entity)
    }

    /// Iterates entities of `kinds` whose reach covers `world_position` on `level` and whose
    /// contour admits it.
    pub fn entities_containing(&self, world_position: Vec2, level: AltitudeLevel, kinds: ReachKinds) -> impl Iterator<Item = Entity> {
        self.listed_at(GridCoords::from_world_position(world_position), kinds)
            .filter(move |(entry, layers)| layers.contains(level) && entry.contour.admits(world_position))
            .map(|(entry, _)| entry.entity)
    }

    /// Iterates unique entities of `kinds` covering any cell of `area` at `area.origin.level`.
    pub fn entities_reaching_area(&self, area: GridArea, kinds: ReachKinds) -> impl Iterator<Item = Entity> {
        let mut seen = SmallVec::<[Entity; 16]>::new();
        area.positions()
            .flat_map(move |position| self.entities_reaching(position, kinds))
            .filter(move |&entity| {
                if seen.contains(&entity) { return false; }
                seen.push(entity);
                true
            })
    }

    /// Returns `true` if any reach of `kinds` covers `position`.
    pub fn any_reaching(&self, position: GridPosition, kinds: ReachKinds) -> bool {
        kinds.iter().any(|kind| self.occupancy[kind as usize].at(position.level).contains(position.coords))
    }

    /// Returns `true` if any reach of `kinds` covers any cell of `area` at `area.origin.level`.
    pub fn any_reaching_area(&self, area: GridArea, kinds: ReachKinds) -> bool {
        area.positions().any(|position| self.any_reaching(position, kinds))
    }

    /// Returns the 64-bit occupancy mask for `chunk_index` on `layer`, ORed across `kinds`.
    pub fn layer_mask(&self, chunk_index: usize, kinds: ReachKinds, layer: AltitudeLevel) -> u64 {
        kinds.iter().fold(0, |mask, kind| mask | self.occupancy[kind as usize].at(layer).chunk_mask(chunk_index))
    }

    /// Indexes or updates `entity`'s `reach` under `kind`. `reach` must match this index's bounds.
    pub fn upsert(&mut self, entity: Entity, kind: ReachKind, reach: &Reach) {
        if self.get(entity).is_some_and(|entry| entry.kind != kind) { self.remove(entity); }
        let slot = *self.entity_slots.entry(entity).or_insert_with(|| self.entries.allocate());
        let mut chunks = reach.chunks.clone();
        chunks.sort_unstable_by_key(|chunk| chunk.chunk_index);
        let old_chunks = self.entries.get_mut(slot).map(|entry| std::mem::take(&mut entry.chunks)).unwrap_or_default();
        self.relist(slot, kind, &old_chunks, &chunks);
        self.entries.set(slot, IndexedReach { entity, kind, contour: reach.contour, slot, chunks });
        self.advance_version(kind);
    }

    /// Removes `entity` from the index if present.
    pub fn remove(&mut self, entity: Entity) {
        let Some(slot) = self.entity_slots.remove(&entity) else { return; };
        let Some(IndexedReach { kind, chunks, .. }) = self.entries.free(slot) else { return; };
        self.relist(slot, kind, &chunks, &[]);
        self.advance_version(kind);
    }

    fn advance_version(&mut self, kind: ReachKind) {
        let version = &mut self.versions[kind as usize];
        *version = version.wrapping_add(1);
    }

    /// Diffs `old_chunks` against `new_chunks` (both sorted by `chunk_index`) and updates only
    /// changed cells.
    fn relist(&mut self, slot: ReachSlot, kind: ReachKind, old_chunks: &[ReachChunk], new_chunks: &[ReachChunk]) {
        let layout = self.layout();
        let mut old_chunks = old_chunks.iter().peekable();
        let mut new_chunks = new_chunks.iter().peekable();
        while let Some(chunk_index) = old_chunks.peek().into_iter().chain(new_chunks.peek()).map(|chunk| chunk.chunk_index).min() {
            let old_masks = old_chunks.next_if(|chunk| chunk.chunk_index == chunk_index).map(|chunk| chunk.masks).unwrap_or_default();
            let new_masks = new_chunks.next_if(|chunk| chunk.chunk_index == chunk_index).map(|chunk| chunk.masks).unwrap_or_default();
            let differing = AltitudeLevel::THREE_LAYERS.into_iter().fold(0, |mask, layer| mask | (old_masks.at(layer) ^ new_masks.at(layer)));
            for coords in layout.iter_mask_coords(chunk_index, differing) {
                let (_, bit) = layout.locate(coords);
                let layers = ReachLayerMask::from_fn(|layer| new_masks.at(layer) & bit != 0);
                self.set_layers(slot, kind, coords, layers);
            }
        }
    }

    /// Updates `slot`'s reached `layers` at `coords` (removing it if empty) and refreshes occupancy
    /// bits.
    fn set_layers(&mut self, slot: ReachSlot, kind: ReachKind, coords: GridCoords, layers: ReachLayerMask) {
        let listed = &mut self.cells[coords];
        match listed.iter().position(|entry| entry.slot == slot) {
            Some(index) if layers.is_empty() => { listed.swap_remove(index); }
            Some(index) => listed[index].layers = layers,
            None => listed.push(ListedReach { slot, kind, layers }),
        }
        let reached = listed.iter()
            .filter(|entry| entry.kind == kind)
            .fold(ReachLayerMask::NONE, |reached, entry| reached | entry.layers);
        for layer in AltitudeLevel::THREE_LAYERS {
            let occupancy = self.occupancy[kind as usize].at_mut(layer);
            if reached.contains(layer) { occupancy.set(coords); } else { occupancy.clear(coords); }
        }
    }
}

#[cfg(test)]
mod tests {
    use game_core::prelude::{CELL_SIZE, EdgeSide, EdgeSides};
    use map_objects::{StructureShape, wall_style::WallStyleKey};

    use super::*;
    use crate::{obstacles::ObstacleGrid, reach::{CellRuling, ReachRule, ReachShape, ReachSource}};

    const BOUNDS: Bounds = Bounds::new(40, 30);

    /// Reaches the ground and stops before any cell whose top is not the ground.
    fn ground_until_wall(obstacle_grid: &ObstacleGrid, coords: GridCoords, _side: Option<EdgeSide>) -> CellRuling {
        if obstacle_grid.top_position(coords).level == AltitudeLevel::OnGround {
            CellRuling::passing(ReachLayerMask::ON_GROUND)
        } else {
            CellRuling::BLOCKED
        }
    }

    fn entities<const N: usize>() -> [Entity; N] {
        let mut world = World::new();
        std::array::from_fn(|_| world.spawn_empty().id())
    }

    fn area(x: i32, y: i32) -> GridArea {
        GridArea::cell(GridCoords::new(x, y).at(AltitudeLevel::OnGround))
    }

    fn right_lane() -> ReachSource {
        ReachSource::new(ReachShape::Lanes(EdgeSides::NONE.with(EdgeSide::Right)), 0., 5., ReachRule::PerCell(ground_until_wall))
    }

    fn cells(rule: ReachRule) -> ReachSource {
        ReachSource::new(ReachShape::Cells, 0., 2., rule)
    }

    fn wall(obstacle_grid: &mut ObstacleGrid, coords: GridCoords) {
        obstacle_grid.imprint_wall(GridArea::cell(coords.at(AltitudeLevel::OnGround)), Entity::PLACEHOLDER, WallStyleKey(0), StructureShape::default());
    }

    /// Cells listing `entity` on `layer`.
    fn listed_cells(index: &ReachIndex, entity: Entity, layer: AltitudeLevel) -> Vec<GridCoords> {
        index.bounds().iter().filter(|&coords| index.entities_reaching(coords.at(layer), ReachKinds::ALL).any(|listed| listed == entity)).collect()
    }

    fn lane_cells(xs: std::ops::RangeInclusive<i32>) -> Vec<GridCoords> {
        xs.map(|x| GridCoords::new(x, 15)).collect()
    }

    #[track_caller]
    fn assert_occupancy_matches_listings(index: &ReachIndex) {
        for layer in AltitudeLevel::THREE_LAYERS {
            for coords in index.bounds().iter() {
                let (chunk_index, bit) = index.layout().locate(coords);
                let listed = index.entities_reaching(coords.at(layer), ReachKinds::TOWER).next().is_some();
                assert_eq!(index.any_reaching(coords.at(layer), ReachKinds::TOWER), listed, "{coords:?} on {layer:?}");
                assert_eq!(index.layer_mask(chunk_index, ReachKinds::TOWER, layer) & bit != 0, listed, "{coords:?} on {layer:?}");
            }
        }
    }

    #[test]
    fn listings_follow_the_reach() {
        let mut obstacle_grid = ObstacleGrid::new_with_size(BOUNDS);
        let [tower] = entities();
        let mut index = ReachIndex::new_with_size(BOUNDS);

        index.upsert(tower, ReachKind::Tower, &Reach::new(right_lane(), area(20, 15), &obstacle_grid));
        assert_eq!(listed_cells(&index, tower, AltitudeLevel::OnGround), lane_cells(21..=25));
        assert_occupancy_matches_listings(&index);

        wall(&mut obstacle_grid, GridCoords::new(23, 15));
        index.upsert(tower, ReachKind::Tower, &Reach::new(right_lane(), area(20, 15), &obstacle_grid));
        assert_eq!(listed_cells(&index, tower, AltitudeLevel::OnGround), lane_cells(21..=22), "a wall cuts the lane before it");
        assert_occupancy_matches_listings(&index);

        index.upsert(tower, ReachKind::Tower, &Reach::new(right_lane(), area(0, 15), &obstacle_grid));
        assert_eq!(listed_cells(&index, tower, AltitudeLevel::OnGround), lane_cells(1..=5), "a lane in other chunks");
        assert_occupancy_matches_listings(&index);
    }

    #[test]
    fn cells_move_between_layers() {
        let mut obstacle_grid = ObstacleGrid::new_with_size(BOUNDS);
        let [tower] = entities();
        let walled = GridCoords::new(22, 15);
        let mut index = ReachIndex::new_with_size(BOUNDS);

        index.upsert(tower, ReachKind::Tower, &Reach::new(cells(ReachRule::TOP_LEVEL), area(20, 15), &obstacle_grid));
        wall(&mut obstacle_grid, walled);
        index.upsert(tower, ReachKind::Tower, &Reach::new(cells(ReachRule::TOP_LEVEL), area(20, 15), &obstacle_grid));
        assert!(!listed_cells(&index, tower, AltitudeLevel::OnGround).contains(&walled), "the wall top is the cell's top layer");
        assert_eq!(listed_cells(&index, tower, AltitudeLevel::OnElevation), [walled]);
        assert_occupancy_matches_listings(&index);

        index.upsert(tower, ReachKind::Tower, &Reach::new(cells(ReachRule::ALL_ENCOMPASSING), area(20, 15), &obstacle_grid));
        let listed: Vec<_> = index.listed_at(walled, ReachKinds::TOWER).map(|(entry, layers)| (entry.entity, layers)).collect();
        assert_eq!(listed, [(tower, ReachLayerMask::ALL)]);
        assert_occupancy_matches_listings(&index);
    }

    #[test]
    fn overlapping_reaches_keep_occupancy_until_the_last_is_removed() {
        let obstacle_grid = ObstacleGrid::new_with_size(BOUNDS);
        let [first, second, third] = entities();
        let mut index = ReachIndex::new_with_size(BOUNDS);
        let reach = Reach::new(right_lane(), area(20, 15), &obstacle_grid);
        index.upsert(first, ReachKind::Tower, &reach);
        index.upsert(second, ReachKind::Tower, &reach);
        let [first_slot, second_slot] = [first, second].map(|entity| index.get(entity).expect("indexed").slot);

        index.remove(first);
        assert!(index.get(first).is_none());
        assert_eq!(index.get(second).expect("indexed").slot, second_slot);
        assert_eq!(listed_cells(&index, second, AltitudeLevel::OnGround), lane_cells(21..=25));
        assert_occupancy_matches_listings(&index);

        index.upsert(third, ReachKind::Tower, &reach);
        assert_eq!(index.get(third).expect("indexed").slot, first_slot, "a freed slot is reused");
        assert_eq!(index.slots().len(), 2);

        index.remove(second);
        index.remove(third);
        assert_eq!(index.slots().iter().flatten().count(), 0);
        assert_occupancy_matches_listings(&index);
        assert!(!index.any_reaching(GridCoords::new(21, 15).at(AltitudeLevel::OnGround), ReachKinds::ALL));
    }

    #[test]
    fn version_advances_when_listed_or_removed() {
        let obstacle_grid = ObstacleGrid::new_with_size(BOUNDS);
        let [tower] = entities();
        let mut index = ReachIndex::new_with_size(BOUNDS);
        let mut reach = Reach::new(right_lane(), area(20, 15), &obstacle_grid);

        index.upsert(tower, ReachKind::Tower, &reach);
        let listed = index.version_of(ReachKind::Tower);

        reach.contour = ReachContour::Ring { center: Vec2::ZERO, min_radius: 0., max_radius: 1. };
        index.upsert(tower, ReachKind::Tower, &reach);
        let recontoured = index.version_of(ReachKind::Tower);
        assert_ne!(recontoured, listed, "another contour with the same cells");

        index.remove(tower);
        assert_ne!(index.version_of(ReachKind::Tower), recontoured);
    }

    #[test]
    fn queries_yield_only_the_kinds_asked_for() {
        let obstacle_grid = ObstacleGrid::new_with_size(BOUNDS);
        let [tower] = entities();
        let mut index = ReachIndex::new_with_size(BOUNDS);
        index.upsert(tower, ReachKind::Tower, &Reach::new(right_lane(), area(20, 15), &obstacle_grid));

        let position = GridCoords::new(21, 15).at(AltitudeLevel::OnGround);
        assert_eq!(index.entities_reaching(position, ReachKinds::TOWER).collect::<Vec<_>>(), [tower]);
        assert!(index.any_reaching(position, ReachKinds::TOWER));
        assert_eq!(index.entities_reaching(position, ReachKinds::NONE).count(), 0);
        assert!(!index.any_reaching(position, ReachKinds::NONE));
    }

    #[test]
    fn area_queries_yield_each_entity_once() {
        let obstacle_grid = ObstacleGrid::new_with_size(BOUNDS);
        let [first, second] = entities();
        let mut index = ReachIndex::new_with_size(BOUNDS);
        index.upsert(first, ReachKind::Tower, &Reach::new(right_lane(), area(20, 15), &obstacle_grid));
        index.upsert(second, ReachKind::Tower, &Reach::new(right_lane(), area(23, 15), &obstacle_grid));

        let queried = |level| GridArea::spanning(GridCoords::new(23, 14), GridCoords::new(25, 16), level);
        assert_eq!(index.entities_reaching_area(queried(AltitudeLevel::OnGround), ReachKinds::TOWER).collect::<Vec<_>>(), [first, second]);
        assert!(index.any_reaching_area(queried(AltitudeLevel::OnGround), ReachKinds::TOWER));
        assert!(!index.any_reaching_area(queried(AltitudeLevel::OnElevation), ReachKinds::TOWER), "a level out of reach");
    }

    #[test]
    fn circles_contain_exact_positions_in_reached_cells() {
        let obstacle_grid = ObstacleGrid::new_with_size(BOUNDS);
        let [tower] = entities();
        let mut index = ReachIndex::new_with_size(BOUNDS);
        let rule = ReachRule::PerCell(|_, coords, _| if coords.x == 22 { CellRuling::BLOCKED } else { CellRuling::passing(ReachLayerMask::ON_GROUND) });
        let source = ReachSource::new(ReachShape::Circle, 0., 4., rule);
        index.upsert(tower, ReachKind::Tower, &Reach::new(source, area(20, 15), &obstacle_grid));

        let center = area(20, 15).world_center();
        let contains = |cells: f32, level| index.entities_containing(center + Vec2::X * cells * CELL_SIZE, level, ReachKinds::TOWER).next().is_some();
        assert!(contains(1., AltitudeLevel::OnGround));
        assert!(!contains(1., AltitudeLevel::OnElevation), "a layer out of reach");
        assert!(!contains(2., AltitudeLevel::OnGround), "a cell cut by terrain");
        assert!(contains(3.9, AltitudeLevel::OnGround), "inside the circle in an edge cell");
        assert!(!contains(4.1, AltitudeLevel::OnGround), "outside the circle in an edge cell");
    }
}
