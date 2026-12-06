//! # Reach
//!
//! Cached spatial reach for static seekers: which cells and terrain layers a seeker can hit, along
//! with each cell's distance. Generators resolve terrain rules against the [`ObstacleGrid`] up
//! front and bake the reachable layers into the cache, so target queries only intersect 8×8 chunk
//! bitmasks against `TargetGrid` without reading the obstacle grid.
//!
//! ## Architecture
//! - [`Reach`] stores a dense cell table over the bounding box of reached cells plus a sparse list
//!   of non-empty 8×8 chunks sorted by minimum distance. Nearest-first queries stop as soon as no
//!   remaining chunk can beat the best candidate.
//! - Callers rebuild a reach by opening a [`ReachWriter`] against the [`ObstacleGrid`], running
//!   one or more `fill_*` generators, and calling [`ReachWriter::finish`]. Each generator supplies
//!   its own shape and layer rules (an [`AltitudeLevel`] scope or a [`RayStepFn`]).
//! - [`AreaReach`] and [`LaneReach`] opt seekers into automatic rebuilds when attack range stats
//!   or terrain change. [`LaneReach`] casts rays along lane ranges using a per-seeker [`RayStepFn`].

use bevy::prelude::*;

use game_core::prelude::{AltitudeLevel, AreaRange, EdgeSide, GridArea, GridCoords};
use grids::{base::{GridCell, GridStack}, chunks::ChunkLayout};

use crate::{obstacles::ObstacleGrid, search::scratch::{SEARCH_SCRATCH, SearchScratch}};

/// Systems that rebuild reaches after their inputs change.
#[derive(SystemSet, Clone, Copy, Eq, PartialEq, Hash, Debug)]
pub struct ReachSyncSystems;

/// Automatically rebuilds the seeker's [`Reach`] via [`ReachWriter::fill_area_range`] whenever
/// attack range stats change (and when terrain changes, if `altitude` is [`AltitudeLevel::TopLevel`]).
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
#[component(immutable)]
#[require(Reach)]
pub struct AreaReach {
    pub altitude: AltitudeLevel,
}
impl AreaReach {
    pub const TOP_LEVEL: Self = Self { altitude: AltitudeLevel::TopLevel };
    pub const ALL_ENCOMPASSING: Self = Self { altitude: AltitudeLevel::AllEncompassing };
}

/// Evaluates how a cardinal ray travelling toward [`EdgeSide`] interacts with a cell in [`ObstacleGrid`].
pub type RayStepFn = fn(&ObstacleGrid, GridCoords, EdgeSide) -> RayStep;

/// Outcome of a ray entering a single cell.
///
/// The combination of `layers` and `goes_on` covers four cases:
/// - Hit and continue: `layers` non-empty, `goes_on = true`
/// - Hit and stop on this cell: `layers` non-empty, `goes_on = false`
/// - Pass over without hitting ([`Self::CROSSED`]): `layers` empty, `goes_on = true`
/// - Blocked before entering ([`Self::BLOCKED`]): `layers` empty, `goes_on = false`
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RayStep {
    /// Terrain layers hit in this cell.
    pub layers: GridStack<bool>,
    /// Whether the ray continues into the next cell.
    pub goes_on: bool,
}
impl RayStep {
    /// Passes over the cell without hitting any layer and continues.
    pub const CROSSED: Self = Self { layers: [false; AltitudeLevel::THREE_LAYERS.len()], goes_on: true };
    /// Stops before the cell without hitting any layer.
    pub const BLOCKED: Self = Self { layers: [false; AltitudeLevel::THREE_LAYERS.len()], goes_on: false };

    /// Creates a step that hits the given terrain layers (non-terrain scopes are ignored).
    pub fn new(reached: &[AltitudeLevel], goes_on: bool) -> Self {
        Self { layers: AltitudeLevel::THREE_LAYERS.map(|layer| reached.contains(&layer)), goes_on }
    }

    /// Returns `true` if the ray hits at least one terrain layer in this cell.
    pub fn reaches(self) -> bool {
        self.layers.contains(&true)
    }
}

/// Automatically rebuilds the seeker's [`Reach`] via [`ReachWriter::fill_rays`] whenever attack
/// range stats or terrain change. Produces an empty reach if the seeker's range has no lanes.
#[derive(Component, Clone, Copy, Debug)]
#[component(immutable)]
#[require(Reach)]
pub struct LaneReach {
    pub step: RayStepFn,
}

/// One cell of a [`Reach`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ReachCell {
    /// Distance in the generator's metric (grid steps, or nearest-point distance in cells for
    /// circles). `f32::INFINITY` when out of reach.
    pub distance: f32,
    /// Terrain layers on which this cell is reachable.
    pub layers: GridStack<bool>,
    /// Whether this cell lies on the reach boundary.
    pub edge: bool,
}
impl ReachCell {
    pub const OUT_OF_REACH: Self = Self { distance: f32::INFINITY, layers: [false; AltitudeLevel::THREE_LAYERS.len()], edge: false };

    /// Returns `true` if this cell is reachable on any layer.
    pub fn is_in_reach(self) -> bool {
        self.layers.contains(&true)
    }
    /// Returns `true` if this cell is reachable on `layer` (must be a terrain layer).
    pub fn is_in_reach_on(self, layer: AltitudeLevel) -> bool {
        *self.layers.at(layer)
    }
}
impl Default for ReachCell {
    fn default() -> Self { Self::OUT_OF_REACH }
}

/// An 8×8 chunk containing at least one reachable cell.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ReachChunk {
    pub(crate) chunk_index: usize,
    /// Minimum distance among all reachable cells in this chunk.
    pub(crate) min_distance: f32,
    /// Bitmasks of reachable cells per terrain layer.
    pub(crate) masks: GridStack<u64>,
}

/// Cached set of cells and terrain layers reachable by a static seeker.
#[derive(Component, Clone, Debug, Default)]
pub struct Reach {
    /// Tight bounding box enclosing all reachable cells.
    bounding_box: GridArea,
    /// Dense cell table indexed in `bounding_box.iter()` order.
    cells: Vec<ReachCell>,
    /// Non-empty chunks sorted by ascending `min_distance`.
    pub(crate) chunks: Vec<ReachChunk>,
}
impl Reach {
    /// Returns the [`ReachCell`] at `coords`, or [`ReachCell::OUT_OF_REACH`] if outside the
    /// bounding box.
    pub fn cell(&self, coords: GridCoords) -> ReachCell {
        self.bounding_box.local_index_of(coords)
            .and_then(|index| self.cells.get(index).copied())
            .unwrap_or(ReachCell::OUT_OF_REACH)
    }

    /// Begins rebuilding the reach against `obstacle_grid`. Written cells replace the existing
    /// reach when [`ReachWriter::finish`] is called.
    pub fn rebuild<'a>(&'a mut self, obstacle_grid: &'a ObstacleGrid) -> ReachWriter<'a> {
        let layout = ChunkLayout::new(obstacle_grid.bounds);
        ReachWriter { reach: self, layout, obstacle_grid, written: Vec::new() }
    }
}

/// Collects cells for a [`Reach`] rebuild. Generators write into it, and [`Self::finish`]
/// commits the result.
pub struct ReachWriter<'a> {
    reach: &'a mut Reach,
    layout: ChunkLayout,
    obstacle_grid: &'a ObstacleGrid,
    written: Vec<(GridCoords, ReachCell)>,
}
impl ReachWriter<'_> {
    /// Records `coords` as reachable at `distance` on `layers`, overwriting any earlier write for
    /// the same cell. No-op when `layers` has no active layer.
    fn add(&mut self, coords: GridCoords, distance: f32, layers: GridStack<bool>, edge: bool) {
        let cell = ReachCell { distance, layers, edge };
        if cell.is_in_reach() { self.written.push((coords, cell)); }
    }

    /// Resolves which terrain layers at `coords` match `altitude` (a single layer, the cell's top
    /// layer for `TopLevel`, all three for `AllEncompassing`, or none for `Airborne`).
    fn layers_in_scope(&self, coords: GridCoords, altitude: AltitudeLevel) -> GridStack<bool> {
        AltitudeLevel::THREE_LAYERS.map(|layer| self.obstacle_grid.matches_altitude(coords.at(layer), altitude))
    }

    /// Commits all written cells into the [`Reach`] and rebuilds its sorted chunk masks.
    pub fn finish(self) {
        let Self { reach, layout, written, .. } = self;
        reach.cells.clear();
        reach.chunks.clear();
        let mut written_coords = written.iter().map(|&(coords, _)| IVec2::from(coords));
        let Some(first) = written_coords.next() else {
            reach.bounding_box = GridArea::default();
            return;
        };
        let (low, high) = written_coords.fold((first, first), |(low, high), coords| (low.min(coords), high.max(coords)));
        let bounding_box = GridArea::spanning(low.into(), high.into(), AltitudeLevel::default());
        reach.bounding_box = bounding_box;
        reach.cells.resize(bounding_box.imprint.cell_count() as usize, ReachCell::OUT_OF_REACH);
        for (coords, cell) in written {
            let index = bounding_box.local_index_of(coords).expect("the bounding box encloses every written cell");
            reach.cells[index] = cell;
        }

        reach.chunks.extend(layout.chunk_indices_in(bounding_box).map(|chunk_index| ReachChunk {
            chunk_index,
            min_distance: f32::INFINITY,
            masks: GridStack::default(),
        }));
        for (coords, cell) in bounding_box.iter().zip(&reach.cells) {
            if !cell.is_in_reach() { continue; }
            let (chunk_index, bit) = layout.locate(coords);
            let slot = reach.chunks.binary_search_by_key(&chunk_index, |chunk| chunk.chunk_index).expect("the bounding box's chunks hold every cell in it");
            let chunk = &mut reach.chunks[slot];
            chunk.min_distance = chunk.min_distance.min(cell.distance);
            for layer in AltitudeLevel::THREE_LAYERS {
                if cell.is_in_reach_on(layer) { *chunk.masks.at_mut(layer) |= bit; }
            }
        }
        reach.chunks.retain(|chunk| chunk.masks.iter().any(|&mask| mask != 0));
        reach.chunks.sort_by(|first, second| first.min_distance.total_cmp(&second.min_distance));
    }
}

impl ReachWriter<'_> {
    /// Writes every cell covered by `range` on the terrain layers matching `altitude`, ignoring
    /// obstacles. Marks edge cells according to [`AreaRange::is_edge_cell`].
    pub fn fill_area_range(mut self, range: AreaRange, altitude: AltitudeLevel) -> Self {
        for coords in range.bounding_box().iter_in_bounds(self.layout.bounds) {
            if !range.reaches_cell(coords) { continue; }
            let layers = self.layers_in_scope(coords, altitude);
            self.add(coords, range.cell_distance(coords), layers, range.is_edge_cell(coords));
        }
        self
    }

    /// Flood-fills cells within `[min, max]` cardinal steps of `start` on the terrain layers
    /// matching `altitude`, expanding only into cells where `passable` returns `true`.
    ///
    /// Cells inside `start` or closer than `min` are traversed but excluded from the reach. Edge
    /// cells are those at `max` steps (and at `min` steps when `min > 0`).
    ///
    /// `passable` must not start another search, as the shared thread-local scratch stays borrowed.
    pub fn fill_bfs_cells(mut self, start: GridArea, min: usize, max: usize, altitude: AltitudeLevel, mut passable: impl FnMut(GridCoords) -> bool) -> Self {
        let bounds = self.layout.bounds;
        SEARCH_SCRATCH.with_borrow_mut(|SearchScratch { coords_visited, coords_distance_queue, .. }| {
            coords_visited.resize_and_clear(bounds);
            coords_distance_queue.clear();
            for coords in start.iter_in_bounds(bounds) {
                coords_visited.set_visited(coords);
                coords_distance_queue.push_back((0, coords));
            }
            while let Some((distance, coords)) = coords_distance_queue.pop_front() {
                if distance == max { continue; }
                for next in bounds.cardinal_neighbors(coords) {
                    if coords_visited.is_visited(next) || !passable(next) { continue; }
                    coords_visited.set_visited(next);
                    let next_distance = distance + 1;
                    if next_distance >= min {
                        let edge = next_distance == max || (min > 0 && next_distance == min);
                        let layers = self.layers_in_scope(next, altitude);
                        self.add(next, next_distance as f32, layers, edge);
                    }
                    coords_distance_queue.push_back((next_distance, next));
                }
            }
        });
        self
    }

    /// Casts a ray along each enabled lane of `range` via [`walk_lane`] and writes every reached
    /// cell at distance `>= ceil(range.min)`.
    ///
    /// Distance is the step count from the lane start, including crossed-over cells. Edge cells are
    /// each lane's farthest reached cell and, when `range.min > 0`, the cell at `ceil(range.min)`.
    pub fn fill_rays(mut self, range: AreaRange, step: RayStepFn) -> Self {
        let min = range.min.ceil() as usize;
        for side in range.lane_sides().iter() {
            let mut last_reached = None;
            for (distance, coords, answer) in walk_lane(self.obstacle_grid, &range, side, step) {
                if distance < min || !answer.reaches() { continue; }
                self.add(coords, distance as f32, answer.layers, min > 0 && distance == min);
                last_reached = Some((coords, distance as f32, answer.layers));
            }
            if let Some((reached, distance, layers)) = last_reached { self.add(reached, distance, layers, true); }
        }
        self
    }
}

/// Steps outward from [`AreaRange::lane_start`] along `side` for up to `floor(range.max)` cells,
/// evaluating `step` at each cell against `obstacle_grid`.
///
/// Yields `(distance, coords, ray_step)` for every entered cell, stopping after any cell where
/// `ray_step.goes_on` is `false` or at the map boundary.
pub fn walk_lane(
    obstacle_grid: &ObstacleGrid,
    range: &AreaRange,
    side: EdgeSide,
    step: RayStepFn,
) -> impl Iterator<Item = (usize, GridCoords, RayStep)> {
    let mut coords = range.lane_start(side);
    let mut stopped = false;
    (1..=range.max.floor() as usize).map_while(move |distance| {
        if stopped { return None; }
        coords = coords.neighbor(side);
        if !obstacle_grid.bounds.contains(coords) { return None; }
        let answer = step(obstacle_grid, coords, side);
        stopped = !answer.goes_on;
        Some((distance, coords, answer))
    })
}

#[cfg(test)]
mod tests {
    use game_core::prelude::{Bounds, EdgeSides, GridImprint, RangeType};
    use map_objects::{StructureShape, prelude::ExcavationShape, wall_style::WallStyleKey};

    use super::*;

    const BOUNDS: Bounds = Bounds::new(40, 30);

    fn tower(x: i32, y: i32) -> GridArea {
        GridArea::cell(GridCoords::new(x, y).at(AltitudeLevel::OnGround))
    }

    fn cells_range(area: GridArea, min: f32, max: f32) -> AreaRange {
        AreaRange { range_type: RangeType::Cells, area, min, max }
    }

    fn wall(obstacle_grid: &mut ObstacleGrid, coords: GridCoords) {
        obstacle_grid.imprint_wall(GridArea::cell(coords.at(AltitudeLevel::OnGround)), Entity::PLACEHOLDER, WallStyleKey(0), StructureShape::default());
    }

    /// Reached cells on any layer, from the chunk masks.
    fn reached(reach: &Reach) -> Vec<GridCoords> {
        let layout = ChunkLayout::new(BOUNDS);
        let mut cells: Vec<_> = reach.chunks.iter()
            .flat_map(|chunk| layout.iter_mask_coords(chunk.chunk_index, chunk.masks.iter().fold(0, |all, mask| all | mask)))
            .collect();
        cells.sort_by_key(|cell| (cell.y, cell.x));
        cells
    }

    #[test]
    fn cell_range_reaches_manhattan_ring_with_distances() {
        let obstacle_grid = ObstacleGrid::new_with_size(BOUNDS);
        let mut reach = Reach::default();
        reach.rebuild(&obstacle_grid).fill_area_range(cells_range(tower(20, 15), 2., 3.), AltitudeLevel::OnGround).finish();

        // Distance 2 and 3 rings around a single cell: 8 + 12 cells.
        assert_eq!(reached(&reach).len(), 20);
        assert_eq!(reach.cell(GridCoords::new(22, 15)).distance, 2.);
        assert_eq!(reach.cell(GridCoords::new(22, 16)).distance, 3.);
        assert!(!reach.cell(GridCoords::new(21, 15)).is_in_reach(), "inside the minimum");
        assert!(!reach.cell(GridCoords::new(24, 15)).is_in_reach(), "past the maximum");
        assert!(!reach.cell(GridCoords::new(0, 0)).is_in_reach(), "outside the bounding box");
        assert!(reach.chunks.windows(2).all(|pair| pair[0].min_distance <= pair[1].min_distance));
        assert_eq!(reach.bounding_box, GridArea::new(GridCoords::new(17, 12).at(AltitudeLevel::default()), GridImprint::square(7)));
        // Both rings are edges: the outer at the maximum, the inner at the positive minimum.
        assert!(reach.cell(GridCoords::new(22, 15)).edge && reach.cell(GridCoords::new(22, 16)).edge);

        reach.rebuild(&obstacle_grid).fill_area_range(cells_range(tower(20, 15), 0., 3.), AltitudeLevel::OnGround).finish();
        assert!(reach.cell(GridCoords::new(23, 15)).edge);
        assert!(!reach.cell(GridCoords::new(22, 15)).edge && !reach.cell(GridCoords::new(20, 15)).edge);
    }

    #[test]
    fn chunk_min_distance_bounds_its_cells() {
        let layout = ChunkLayout::new(BOUNDS);
        let obstacle_grid = ObstacleGrid::new_with_size(BOUNDS);
        let mut reach = Reach::default();
        reach.rebuild(&obstacle_grid).fill_area_range(cells_range(tower(20, 15), 0., 9.), AltitudeLevel::OnGround).finish();

        for chunk in reach.chunks.iter() {
            let distances: Vec<f32> = layout.iter_mask_coords(chunk.chunk_index, *chunk.masks.at(AltitudeLevel::OnGround)).map(|cell| reach.cell(cell).distance).collect();
            assert_eq!(distances.iter().copied().fold(f32::INFINITY, f32::min), chunk.min_distance);
        }
        assert_eq!(reach.chunks[0].min_distance, 0.);
    }

    #[test]
    fn altitude_scope_selects_layer_bits() {
        let mut obstacle_grid = ObstacleGrid::new_with_size(BOUNDS);
        let walled = GridCoords::new(21, 15);
        let pit = GridCoords::new(19, 15);
        wall(&mut obstacle_grid, walled);
        obstacle_grid.excavate(pit, ExcavationShape::Pit);
        let range = cells_range(tower(20, 15), 0., 2.);
        let mut reach = Reach::default();

        reach.rebuild(&obstacle_grid).fill_area_range(range, AltitudeLevel::TopLevel).finish();
        assert!(reach.cell(walled).is_in_reach_on(AltitudeLevel::OnElevation) && !reach.cell(walled).is_in_reach_on(AltitudeLevel::OnGround));
        assert!(reach.cell(pit).is_in_reach_on(AltitudeLevel::Underground) && !reach.cell(pit).is_in_reach_on(AltitudeLevel::OnGround));
        let open = GridCoords::new(20, 16);
        assert!(reach.cell(open).is_in_reach_on(AltitudeLevel::OnGround) && !reach.cell(open).is_in_reach_on(AltitudeLevel::OnElevation));

        reach.rebuild(&obstacle_grid).fill_area_range(range, AltitudeLevel::OnGround).finish();
        assert!(reach.cell(walled).is_in_reach_on(AltitudeLevel::OnGround) && !reach.cell(walled).is_in_reach_on(AltitudeLevel::OnElevation));

        reach.rebuild(&obstacle_grid).fill_area_range(range, AltitudeLevel::AllEncompassing).finish();
        assert!(AltitudeLevel::THREE_LAYERS.into_iter().all(|layer| reach.cell(pit).is_in_reach_on(layer)));

        reach.rebuild(&obstacle_grid).fill_area_range(range, AltitudeLevel::Airborne).finish();
        assert!(reach.chunks.is_empty());
        assert!(!reach.cell(open).is_in_reach());
    }

    #[test]
    fn circle_marks_cells_its_boundaries_cross() {
        let obstacle_grid = ObstacleGrid::new_with_size(BOUNDS);
        let range = AreaRange { range_type: RangeType::Circle, area: tower(20, 15), min: 0., max: 4. };
        let mut reach = Reach::default();
        reach.rebuild(&obstacle_grid).fill_area_range(range, AltitudeLevel::OnGround).finish();

        let center = reach.cell(GridCoords::new(20, 15));
        assert!(center.is_in_reach() && !center.edge && center.distance == 0.);
        // The radius ends 3.5 cells past the centre cell's edge, inside cell (24, 15).
        let crossed = reach.cell(GridCoords::new(24, 15));
        assert!(crossed.is_in_reach() && crossed.edge);
        assert_eq!(crossed.distance, 3.5);
        assert!(!reach.cell(GridCoords::new(23, 15)).edge);
        assert!(!reach.cell(GridCoords::new(25, 15)).is_in_reach());
    }

    #[test]
    fn lane_range_writes_nominal_lanes() {
        let mut obstacle_grid = ObstacleGrid::new_with_size(BOUNDS);
        wall(&mut obstacle_grid, GridCoords::new(22, 15));
        let range = AreaRange { range_type: RangeType::Lanes(EdgeSides::NONE.with(EdgeSide::Right).with(EdgeSide::Top)), area: tower(20, 15), min: 0., max: 3. };
        let mut reach = Reach::default();
        reach.rebuild(&obstacle_grid).fill_area_range(range, AltitudeLevel::OnGround).finish();

        // Obstacles do not clip the lanes: the wall's cell is reached like any other.
        let expected: Vec<_> = [(20, 16), (20, 17), (20, 18), (21, 15), (22, 15), (23, 15)].map(GridCoords::from).into();
        let mut actual = reached(&reach);
        actual.sort_by_key(|cell| (cell.x, cell.y));
        assert_eq!(actual, expected);
        assert_eq!(reach.cell(GridCoords::new(20, 17)).distance, 2.);
        assert!(reach.cell(GridCoords::new(23, 15)).edge && !reach.cell(GridCoords::new(22, 15)).edge);
    }

    #[test]
    fn reach_at_map_corner_stays_on_map() {
        let obstacle_grid = ObstacleGrid::new_with_size(BOUNDS);
        let mut reach = Reach::default();
        reach.rebuild(&obstacle_grid).fill_area_range(cells_range(tower(0, 0), 0., 3.), AltitudeLevel::OnGround).finish();
        // The quarter diamond with radius 3 inside the map: 1 + 2 + 3 + 4 cells.
        assert_eq!(reached(&reach).len(), 10);
        assert!(!reach.cell(GridCoords::new(-1, 0)).is_in_reach());
    }

    #[test]
    fn bfs_measures_around_walls_and_skips_sealed_pockets() {
        let layout = ChunkLayout::new(BOUNDS);
        let mut obstacle_grid = ObstacleGrid::new_with_size(BOUNDS);
        // A wall column at x = 11 for y in 0..=12 splits chunk (1, 0), which spans x 8..=15 and
        // y 0..=7. The way around passes y = 13.
        for y in 0..=12 { wall(&mut obstacle_grid, GridCoords::new(11, y)); }
        // A sealed pocket at (2, 10).
        for (x, y) in [(1, 10), (3, 10), (2, 9), (2, 11)] { wall(&mut obstacle_grid, GridCoords::new(x, y)); }
        let mut reach = Reach::default();
        let passable = |cell: GridCoords| obstacle_grid.cell(cell).is_open_ground();
        reach.rebuild(&obstacle_grid).fill_bfs_cells(tower(9, 5), 0, 30, AltitudeLevel::OnGround, passable).finish();

        assert!(!reach.cell(GridCoords::new(9, 5)).is_in_reach(), "start cell");
        assert_eq!(reach.cell(GridCoords::new(10, 5)).distance, 1.);
        assert!(!reach.cell(GridCoords::new(11, 5)).is_in_reach(), "wall");
        assert!(!reach.cell(GridCoords::new(2, 10)).is_in_reach(), "sealed pocket");
        // Around the wall: up 8 to y = 13, across 3 to x = 12, down 8 to y = 5.
        assert_eq!(reach.cell(GridCoords::new(12, 5)).distance, 19.);
        // Both sides share chunk (1, 0); its bound is the near side's nearest cell.
        let (chunk_index, far_bit) = layout.locate(GridCoords::new(12, 5));
        let chunk = reach.chunks.iter().find(|chunk| chunk.chunk_index == chunk_index).expect("reached chunk");
        assert_eq!(chunk.min_distance, 1.);
        assert_ne!(chunk.masks.at(AltitudeLevel::OnGround) & far_bit, 0);
        assert_eq!(chunk.masks.at(AltitudeLevel::OnGround) & layout.locate(GridCoords::new(11, 5)).1, 0);
    }

    #[test]
    fn bfs_minimum_walks_through_without_reaching() {
        let obstacle_grid = ObstacleGrid::new_with_size(BOUNDS);
        let mut reach = Reach::default();
        reach.rebuild(&obstacle_grid).fill_bfs_cells(tower(20, 15), 2, 3, AltitudeLevel::OnGround, |_| true).finish();
        assert!(!reach.cell(GridCoords::new(21, 15)).is_in_reach());
        assert_eq!(reach.cell(GridCoords::new(22, 15)).distance, 2.);
        assert_eq!(reach.cell(GridCoords::new(23, 15)).distance, 3.);
        assert!(!reach.cell(GridCoords::new(24, 15)).is_in_reach());
        assert!(reach.cell(GridCoords::new(22, 15)).edge && reach.cell(GridCoords::new(23, 15)).edge);
    }

    fn lanes(area: GridArea, sides: EdgeSides, min: f32, max: f32) -> AreaRange {
        AreaRange { range_type: RangeType::Lanes(sides), area, min, max }
    }

    fn ground(goes_on: bool) -> RayStep {
        RayStep::new(&[AltitudeLevel::OnGround], goes_on)
    }

    #[test]
    fn rays_follow_their_lanes_and_stop() {
        let obstacle_grid = ObstacleGrid::new_with_size(BOUNDS);
        let start = GridCoords::new(20, 15);
        let mut reach = Reach::default();
        reach.rebuild(&obstacle_grid).fill_rays(lanes(tower(20, 15), EdgeSides::ALL, 0., 5.), |_, cell, side| match side {
            EdgeSide::Top if cell.y == 17 => ground(false),
            EdgeSide::Left if cell.x == 18 => RayStep::BLOCKED,
            EdgeSide::Bottom if cell.y == 14 || cell.y == 10 => RayStep::CROSSED,
            EdgeSide::Bottom if cell.y == 13 => RayStep::new(&[AltitudeLevel::Underground, AltitudeLevel::OnGround], true),
            _ => ground(true),
        }).finish();

        let right = reach.cell(GridCoords::new(25, 15));
        assert_eq!(right.distance, 5.);
        assert!(!reach.cell(GridCoords::new(26, 15)).is_in_reach(), "past the maximum");
        assert!(right.edge && !reach.cell(GridCoords::new(24, 15)).edge);
        assert!(reach.cell(GridCoords::new(20, 17)).edge, "last cell");
        assert!(reach.cell(GridCoords::new(19, 15)).edge, "cell before a block");
        assert_eq!(reach.cell(GridCoords::new(20, 17)).distance, 2.);
        assert!(!reach.cell(GridCoords::new(20, 18)).is_in_reach(), "past the last cell");
        assert_eq!(reach.cell(GridCoords::new(19, 15)).distance, 1.);
        assert!(!reach.cell(GridCoords::new(18, 15)).is_in_reach(), "blocked");
        assert!(!reach.cell(GridCoords::new(21, 16)).is_in_reach(), "off every ray");
        assert!(!reach.cell(start).is_in_reach());

        // Crossed cells count toward distance without being reached; a cell may be reached on several layers.
        assert!(!reach.cell(GridCoords::new(20, 14)).is_in_reach(), "crossed");
        let both = reach.cell(GridCoords::new(20, 13));
        assert_eq!(both.distance, 2.);
        assert!(both.is_in_reach_on(AltitudeLevel::Underground) && both.is_in_reach_on(AltitudeLevel::OnGround) && !both.is_in_reach_on(AltitudeLevel::OnElevation));
        let last_reached = reach.cell(GridCoords::new(20, 11));
        assert!(last_reached.edge && last_reached.distance == 4., "last reached cell before a crossed one");
        assert!(!reach.cell(GridCoords::new(20, 10)).is_in_reach());

        // Rays end at the map border.
        reach.rebuild(&obstacle_grid).fill_rays(lanes(tower(1, 0), EdgeSides::NONE.with(EdgeSide::Left), 0., 5.), |_, _, _| ground(true)).finish();
        assert_eq!(reached(&reach), vec![GridCoords::new(0, 0)]);
    }

    #[test]
    fn rays_leave_from_the_middle_of_enabled_sides() {
        let obstacle_grid = ObstacleGrid::new_with_size(BOUNDS);
        // A 3×3 area spanning (20, 15)..=(22, 17), whose middle cell is (21, 16).
        let area = GridArea::new(GridCoords::new(20, 15).at(AltitudeLevel::OnGround), GridImprint::square(3));
        let mut reach = Reach::default();
        reach.rebuild(&obstacle_grid).fill_rays(lanes(area, EdgeSides::NONE.with(EdgeSide::Top).with(EdgeSide::Left), 0., 2.), |_, _, _| ground(true)).finish();

        assert_eq!(reached(&reach), [(18, 16), (19, 16), (21, 18), (21, 19)].map(GridCoords::from).into_iter().collect::<Vec<_>>());
        assert_eq!(reach.cell(GridCoords::new(18, 16)).distance, 2.);
        assert_eq!(reach.cell(GridCoords::new(21, 18)).distance, 1.);

        let cells = AreaRange { range_type: RangeType::Cells, area, min: 0., max: 2. };
        reach.rebuild(&obstacle_grid).fill_rays(cells, |_, _, _| ground(true)).finish();
        assert!(reach.chunks.is_empty(), "a cell range has no lanes");
    }

    #[test]
    fn rays_step_through_the_minimum_without_reaching() {
        let obstacle_grid = ObstacleGrid::new_with_size(BOUNDS);
        let range = lanes(tower(20, 15), EdgeSides::NONE.with(EdgeSide::Right), 2., 4.);
        let mut reach = Reach::default();
        reach.rebuild(&obstacle_grid).fill_rays(range, |_, _, _| ground(true)).finish();

        assert!(!reach.cell(GridCoords::new(21, 15)).is_in_reach());
        assert_eq!(reach.cell(GridCoords::new(22, 15)).distance, 2.);
        assert!(reach.cell(GridCoords::new(22, 15)).edge && reach.cell(GridCoords::new(24, 15)).edge);
        assert!(!reach.cell(GridCoords::new(23, 15)).edge);

        // A stop inside the minimum ends the ray before it reaches anything.
        reach.rebuild(&obstacle_grid).fill_rays(range, |_, cell, _| ground(cell.x != 21)).finish();
        assert!(reach.chunks.is_empty());
    }

    #[test]
    fn ray_steps_read_the_writers_obstacle_grid() {
        let mut obstacle_grid = ObstacleGrid::new_with_size(BOUNDS);
        wall(&mut obstacle_grid, GridCoords::new(23, 15));
        let mut reach = Reach::default();
        reach.rebuild(&obstacle_grid).fill_rays(lanes(tower(20, 15), EdgeSides::NONE.with(EdgeSide::Right), 0., 5.), |grid, cell, _| {
            let cell = grid.cell(cell);
            RayStep::new(&[cell.top_level()], !cell.has_structure())
        }).finish();

        assert!(reach.cell(GridCoords::new(22, 15)).is_in_reach_on(AltitudeLevel::OnGround));
        let walled = reach.cell(GridCoords::new(23, 15));
        assert!(walled.is_in_reach_on(AltitudeLevel::OnElevation) && walled.edge);
        assert!(!reach.cell(GridCoords::new(24, 15)).is_in_reach());
    }
}
