//! # Reach
//!
//! A static seeker's cached reach: the cells it can reach on each terrain layer, with each cell's
//! distance. Generators compute a reach cell by cell, and the writer bakes in the seeker's
//! altitude scope against the [`ObstacleGrid`]. Queries then intersect the reach's 8×8 chunk masks with
//! `TargetGrid` layer masks and never consult the obstacle grid.
//!
//! ## Architecture
//! - [`Reach`] keeps a dense cell table over the bounding box of its reached cells and a sparse list of non-empty chunks sorted by their nearest cell. A nearest-first walk
//!   stops once no remaining chunk can be closer than the best candidate.
//! - The caller opens a [`ReachWriter`] with the map context (altitude scope, obstacle grid), runs its generator methods (`fill_*`) and finishes it. A generator takes only
//!   its own shape inputs. A new shape adds a method and changes neither `Reach` nor its consumers.
//! - [`AreaReach`] opts a seeker into rebuilds from its attack range stats and from terrain changes.

use bevy::prelude::*;

use game_core::prelude::{AltitudeLevel, AreaRange, EdgeSide, GridArea, GridCoords};
use grids::{base::{GridCell, GridStack}, chunks::ChunkLayout};

use crate::{obstacles::ObstacleGrid, search::scratch::{SEARCH_SCRATCH, SearchScratch}};

/// Systems that rebuild reaches after their inputs change.
#[derive(SystemSet, Clone, Copy, Eq, PartialEq, Hash, Debug)]
pub struct ReachSyncSystems;

/// Rebuilds the seeker's [`Reach`] from its attack range stats when they change and, for
/// `TopLevel`, when terrain changes. `altitude` is the scope baked into the reach.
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

/// One cell of a [`Reach`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ReachCell {
    /// Distance in the generator's metric: grid steps, or the nearest point's distance in cells for
    /// circles. Infinite for cells out of reach.
    pub distance: f32,
    /// Terrain layers on which the cell is in reach.
    pub layers: GridStack<bool>,
    /// The cell lies on the reach's edge.
    pub edge: bool,
}
impl ReachCell {
    pub const OUT_OF_REACH: Self = Self { distance: f32::INFINITY, layers: [false; AltitudeLevel::THREE_LAYERS.len()], edge: false };

    /// Whether the cell is in reach on any layer.
    pub fn is_in_reach(self) -> bool {
        self.layers.contains(&true)
    }
    /// Whether the cell is in reach on `layer`, which must be a terrain layer.
    pub fn is_in_reach_on(self, layer: AltitudeLevel) -> bool {
        *self.layers.at(layer)
    }
}
impl Default for ReachCell {
    fn default() -> Self { Self::OUT_OF_REACH }
}

/// An 8×8 chunk holding reached cells.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ReachChunk {
    pub(crate) chunk_index: usize,
    /// Smallest distance among the chunk's reached cells. No cell in the chunk is closer.
    pub(crate) min_distance: f32,
    /// Reached cells per terrain layer.
    pub(crate) masks: GridStack<u64>,
}

/// The cells a static seeker reaches, per terrain layer.
#[derive(Component, Clone, Debug, Default)]
pub struct Reach {
    /// Rectangle enclosing every reached cell.
    bounding_box: GridArea,
    /// In the order of `bounding_box.iter()`.
    cells: Vec<ReachCell>,
    /// Non-empty chunks, nearest first.
    pub(crate) chunks: Vec<ReachChunk>,
}
impl Reach {
    /// The cell at `coords`, out of reach outside the bounding box.
    pub fn cell(&self, coords: GridCoords) -> ReachCell {
        self.bounding_box.local_index_of(coords)
            .and_then(|index| self.cells.get(index).copied())
            .unwrap_or(ReachCell::OUT_OF_REACH)
    }

    /// Starts a rebuild. The cells written to the returned writer replace the reach when it
    /// finishes. Each written cell is reached on the layers `altitude` selects for it: one terrain
    /// layer, the cell's top in `obstacle_grid` for `TopLevel`, all three for `AllEncompassing`,
    /// none for `Airborne`. The reach's chunks tile `obstacle_grid`'s bounds.
    pub fn rebuild<'a>(&'a mut self, altitude: AltitudeLevel, obstacle_grid: &'a ObstacleGrid) -> ReachWriter<'a> {
        let layout = ChunkLayout::new(obstacle_grid.bounds);
        ReachWriter { reach: self, layout, altitude, obstacle_grid, written: Vec::new() }
    }
}

/// Collects the cells of a [`Reach`] being rebuilt. Generators write into it; [`Self::finish`]
/// replaces the reach with the written cells.
pub struct ReachWriter<'a> {
    reach: &'a mut Reach,
    layout: ChunkLayout,
    altitude: AltitudeLevel,
    obstacle_grid: &'a ObstacleGrid,
    written: Vec<(GridCoords, ReachCell)>,
}
impl ReachWriter<'_> {
    /// Reaches `coords` at `distance`, replacing any earlier write. `edge` is the cell's
    /// [`ReachCell::edge`]. `coords` must lie on the map.
    pub fn add(&mut self, coords: GridCoords, distance: f32, edge: bool) {
        let layers = AltitudeLevel::THREE_LAYERS.map(|layer| self.obstacle_grid.matches_altitude(coords.at(layer), self.altitude));
        let cell = ReachCell { distance, layers, edge };
        if cell.is_in_reach() { self.written.push((coords, cell)); }
    }

    /// Replaces the reach with the written cells and builds its chunk list.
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

/// How a ray treats the cell it enters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RayStep {
    /// The cell is reached and the ray continues.
    Pass,
    /// The cell is reached and the ray ends there.
    Last,
    /// The ray ends before the cell.
    Blocked,
}

impl ReachWriter<'_> {
    /// Writes the cells `range` reaches, ignoring obstacles. Edge cells are those
    /// [`AreaRange::is_edge_cell`] accepts.
    pub fn fill_area_range(mut self, range: AreaRange) -> Self {
        for coords in range.bounding_box().iter_in_bounds(self.layout.bounds) {
            if !range.reaches_cell(coords) { continue; }
            self.add(coords, range.cell_distance(coords), range.is_edge_cell(coords));
        }
        self
    }

    /// Writes the cells within `max` cardinal steps of `start`, stepping only into cells `passable`
    /// accepts. A cell's distance is its step count. Cells fewer than `min` steps away are stepped
    /// through but not reached. `start`'s own cells are not reached. Edge cells are those at `max`
    /// steps, and at `min` steps when `min` is positive.
    ///
    /// `passable` must not start another search: the shared search scratch stays borrowed throughout.
    pub fn fill_bfs_cells(mut self, start: GridArea, min: usize, max: usize, mut passable: impl FnMut(GridCoords) -> bool) -> Self {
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
                        self.add(next, next_distance as f32, edge);
                    }
                    coords_distance_queue.push_back((next_distance, next));
                }
            }
        });
        self
    }

    /// Writes the cells along straight cardinal rays. Each ray leaves its start cell across its side,
    /// takes up to `max` steps and asks `step` about every cell it enters. The map's border ends a ray.
    /// A cell's distance is its step count. Each ray's last reached cell is an edge cell.
    pub fn fill_rays(mut self, rays: &[(GridCoords, EdgeSide)], max: usize, mut step: impl FnMut(GridCoords, EdgeSide) -> RayStep) -> Self {
        let bounds = self.layout.bounds;
        for &(start, side) in rays {
            let mut coords = start;
            let mut last_reached = None;
            for distance in 1..=max {
                coords = coords.neighbor(side);
                if !bounds.contains(coords) { break; }
                let ray_step = step(coords, side);
                if ray_step == RayStep::Blocked { break; }
                self.add(coords, distance as f32, false);
                last_reached = Some((coords, distance as f32));
                if ray_step == RayStep::Last { break; }
            }
            if let Some((reached, distance)) = last_reached { self.add(reached, distance, true); }
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use game_core::prelude::{Bounds, GridImprint, RangeType};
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
        reach.rebuild(AltitudeLevel::OnGround, &obstacle_grid).fill_area_range(cells_range(tower(20, 15), 2., 3.)).finish();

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

        reach.rebuild(AltitudeLevel::OnGround, &obstacle_grid).fill_area_range(cells_range(tower(20, 15), 0., 3.)).finish();
        assert!(reach.cell(GridCoords::new(23, 15)).edge);
        assert!(!reach.cell(GridCoords::new(22, 15)).edge && !reach.cell(GridCoords::new(20, 15)).edge);
    }

    #[test]
    fn chunk_min_distance_bounds_its_cells() {
        let layout = ChunkLayout::new(BOUNDS);
        let obstacle_grid = ObstacleGrid::new_with_size(BOUNDS);
        let mut reach = Reach::default();
        reach.rebuild(AltitudeLevel::OnGround, &obstacle_grid).fill_area_range(cells_range(tower(20, 15), 0., 9.)).finish();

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

        reach.rebuild(AltitudeLevel::TopLevel, &obstacle_grid).fill_area_range(range).finish();
        assert!(reach.cell(walled).is_in_reach_on(AltitudeLevel::OnElevation) && !reach.cell(walled).is_in_reach_on(AltitudeLevel::OnGround));
        assert!(reach.cell(pit).is_in_reach_on(AltitudeLevel::Underground) && !reach.cell(pit).is_in_reach_on(AltitudeLevel::OnGround));
        let open = GridCoords::new(20, 16);
        assert!(reach.cell(open).is_in_reach_on(AltitudeLevel::OnGround) && !reach.cell(open).is_in_reach_on(AltitudeLevel::OnElevation));

        reach.rebuild(AltitudeLevel::OnGround, &obstacle_grid).fill_area_range(range).finish();
        assert!(reach.cell(walled).is_in_reach_on(AltitudeLevel::OnGround) && !reach.cell(walled).is_in_reach_on(AltitudeLevel::OnElevation));

        reach.rebuild(AltitudeLevel::AllEncompassing, &obstacle_grid).fill_area_range(range).finish();
        assert!(AltitudeLevel::THREE_LAYERS.into_iter().all(|layer| reach.cell(pit).is_in_reach_on(layer)));

        reach.rebuild(AltitudeLevel::Airborne, &obstacle_grid).fill_area_range(range).finish();
        assert!(reach.chunks.is_empty());
        assert!(!reach.cell(open).is_in_reach());
    }

    #[test]
    fn circle_marks_cells_its_boundaries_cross() {
        let obstacle_grid = ObstacleGrid::new_with_size(BOUNDS);
        let range = AreaRange { range_type: RangeType::Circle, area: tower(20, 15), min: 0., max: 4. };
        let mut reach = Reach::default();
        reach.rebuild(AltitudeLevel::OnGround, &obstacle_grid).fill_area_range(range).finish();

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
    fn reach_at_map_corner_stays_on_map() {
        let obstacle_grid = ObstacleGrid::new_with_size(BOUNDS);
        let mut reach = Reach::default();
        reach.rebuild(AltitudeLevel::OnGround, &obstacle_grid).fill_area_range(cells_range(tower(0, 0), 0., 3.)).finish();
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
        reach.rebuild(AltitudeLevel::OnGround, &obstacle_grid).fill_bfs_cells(tower(9, 5), 0, 30, passable).finish();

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
        reach.rebuild(AltitudeLevel::OnGround, &obstacle_grid).fill_bfs_cells(tower(20, 15), 2, 3, |_| true).finish();
        assert!(!reach.cell(GridCoords::new(21, 15)).is_in_reach());
        assert_eq!(reach.cell(GridCoords::new(22, 15)).distance, 2.);
        assert_eq!(reach.cell(GridCoords::new(23, 15)).distance, 3.);
        assert!(!reach.cell(GridCoords::new(24, 15)).is_in_reach());
        assert!(reach.cell(GridCoords::new(22, 15)).edge && reach.cell(GridCoords::new(23, 15)).edge);
    }

    #[test]
    fn rays_follow_their_sides_and_stop() {
        let obstacle_grid = ObstacleGrid::new_with_size(BOUNDS);
        let start = GridCoords::new(20, 15);
        let rays = [(start, EdgeSide::Right), (start, EdgeSide::Top), (start, EdgeSide::Left), (start, EdgeSide::Bottom)];
        let mut reach = Reach::default();
        reach.rebuild(AltitudeLevel::OnGround, &obstacle_grid).fill_rays(&rays, 5, |cell, side| match side {
            EdgeSide::Top if cell.y == 17 => RayStep::Last,
            EdgeSide::Left if cell.x == 18 => RayStep::Blocked,
            _ => RayStep::Pass,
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

        // Rays end at the map border.
        reach.rebuild(AltitudeLevel::OnGround, &obstacle_grid).fill_rays(&[(GridCoords::new(1, 0), EdgeSide::Left)], 5, |_, _| RayStep::Pass).finish();
        assert_eq!(reached(&reach), vec![GridCoords::new(0, 0)]);
    }
}
