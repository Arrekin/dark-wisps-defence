//! # Reach
//!
//! Cached spatial reach storing which cells and terrain layers an entity can reach, along with
//! each cell's distance. Rebuilding resolves terrain rules against [`ObstacleGrid`] up front and
//! bakes reachable layers into 8×8 chunk bitmasks, so target queries intersect masks directly
//! against `TargetGrid` without reading terrain.
//!
//! ## Architecture
//! - [`Reach`] stores a dense cell table over the tight bounding box of reached and blocked cells,
//!   plus a sparse list of non-empty 8×8 chunks sorted by ascending minimum distance so
//!   nearest-first queries can terminate early.
//! - [`ReachContour`] defines the exact world-space boundary tested for positions inside edge cells.
//! - [`ReachSource`] configures how an entity's [`Reach`] is built (shape, min/max distance, and
//!   terrain rule) and triggers automatic rebuilds when inputs or relevant terrain change.
//! - [`Reach::rebuild`] runs the shape's generator against [`ObstacleGrid`], returns `true` if
//!   the cached reach changed, and [`ReachSyncSystems`] emits [`ReachChanged`] on changes.

use std::ops::{BitAnd, BitOr, BitOrAssign, BitXor};

use bevy::prelude::*;
use strum::IntoEnumIterator;

use game_core::prelude::{AltitudeLevel, CELL_SIZE, EdgeSide, EdgeSides, GridArea, GridCoords, GridPosition};
use grids::{base::{GridCell, GridStack}, chunks::ChunkLayout};

use crate::{obstacles::ObstacleGrid, search::scratch::{SEARCH_SCRATCH, SearchScratch}};

/// Systems that rebuild stale [`Reach`] components when their inputs or terrain change.
#[derive(SystemSet, Clone, Copy, Eq, PartialEq, Hash, Debug)]
pub struct ReachSyncSystems;

/// Triggered on an entity whenever its [`Reach`] changes after a rebuild.
#[derive(EntityEvent, Clone, Copy, Debug)]
pub struct ReachChanged {
    pub entity: Entity,
}

/// Bitmask of terrain layers (`Underground`, `OnGround`, `OnElevation`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ReachLayerMask(u8);
impl ReachLayerMask {
    pub const NONE: Self = Self(0);
    pub const UNDERGROUND: Self = Self::from_layer(AltitudeLevel::Underground);
    pub const ON_GROUND: Self = Self::from_layer(AltitudeLevel::OnGround);
    pub const ON_ELEVATION: Self = Self::from_layer(AltitudeLevel::OnElevation);
    pub const ALL: Self = Self((1 << AltitudeLevel::THREE_LAYERS.len()) - 1);

    /// Returns a mask containing only `layer` (must be in [`AltitudeLevel::THREE_LAYERS`]).
    pub const fn from_layer(layer: AltitudeLevel) -> Self {
        Self(1 << layer.three_layer_index())
    }
    /// Returns a mask of every terrain layer matching `holds`.
    pub fn from_fn(holds: impl Fn(AltitudeLevel) -> bool) -> Self {
        AltitudeLevel::THREE_LAYERS.into_iter()
            .filter(|&layer| holds(layer))
            .fold(Self::NONE, |mask, layer| mask | Self::from_layer(layer))
    }
    /// Returns `true` if `layer` (must be in [`AltitudeLevel::THREE_LAYERS`]) is set.
    pub const fn contains(self, layer: AltitudeLevel) -> bool {
        self.0 & Self::from_layer(layer).0 != 0
    }
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }
    /// Returns the highest set layer, or `None` when empty.
    pub fn highest(self) -> Option<AltitudeLevel> {
        AltitudeLevel::THREE_LAYERS.into_iter().rev().find(|&layer| self.contains(layer))
    }
    /// Iterates set layers from bottom to top.
    pub fn iter(self) -> impl Iterator<Item = AltitudeLevel> {
        AltitudeLevel::THREE_LAYERS.into_iter().filter(move |&layer| self.contains(layer))
    }
    /// Raw bitmask with bit `layer.three_layer_index()` set for each included layer.
    pub const fn bits(self) -> u8 {
        self.0
    }
}
impl BitAnd for ReachLayerMask {
    type Output = Self;
    fn bitand(self, other: Self) -> Self { Self(self.0 & other.0) }
}
impl BitOr for ReachLayerMask {
    type Output = Self;
    fn bitor(self, other: Self) -> Self { Self(self.0 | other.0) }
}
impl BitOrAssign for ReachLayerMask {
    fn bitor_assign(&mut self, other: Self) { *self = *self | other; }
}
impl BitXor for ReachLayerMask {
    type Output = Self;
    fn bitxor(self, other: Self) -> Self { Self(self.0 ^ other.0) }
}

/// Exact world-space boundary of a [`Reach`], used to refine membership inside edge cells.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum ReachContour {
    /// Boundary follows grid cell edges; every position in a reached cell is admitted.
    #[default]
    Cells,
    /// Circular ring with inclusive world-space radii; `min_radius == 0.0` produces a filled disk.
    Ring { center: Vec2, min_radius: f32, max_radius: f32 },
}
impl ReachContour {
    /// Returns `true` if `world_position` lies inside this contour (`Cells` always returns `true`).
    pub fn admits(&self, world_position: Vec2) -> bool {
        match *self {
            Self::Cells => true,
            Self::Ring { center, min_radius, max_radius } => (min_radius..=max_radius).contains(&world_position.distance(center)),
        }
    }

    /// Returns `true` if a ring boundary intersects `coords` within `margin` cells (`Cells` always
    /// returns `false`).
    pub fn crosses_cell(&self, coords: GridCoords, margin: f32) -> bool {
        match *self {
            Self::Cells => false,
            Self::Ring { center, min_radius, max_radius } => {
                let (nearest, farthest) = coords.world_distances_from(center);
                let margin = margin * CELL_SIZE;
                let crosses = |radius: f32| nearest <= radius + margin && radius - margin <= farthest;
                crosses(max_radius) || (min_radius > 0. && crosses(min_radius))
            }
        }
    }
}

/// Configuration paired with an entity's [`GridArea`] to build its [`Reach`].
///
/// Automatically triggers a rebuild when this component or `GridArea` changes, and on
/// [`ObstacleGrid`] changes when [`ReachRule::reads_terrain`] is `true`.
#[derive(Component, Clone, Copy, Debug)]
#[component(immutable)]
#[require(Reach)]
pub struct ReachSource {
    pub shape: ReachShape,
    /// Minimum distance in cells. Step-based shapes round up (`ceil`).
    pub min: f32,
    /// Maximum distance in cells. Step-based shapes round down (`floor`).
    pub max: f32,
    pub rule: ReachRule,
}
impl ReachSource {
    pub fn new(shape: ReachShape, min: f32, max: f32, rule: ReachRule) -> Self {
        Self { shape, min, max, rule }
    }
}

/// Geometry of a [`Reach`] and the distance metric for its limits.
#[derive(Clone, Copy, Debug)]
pub enum ReachShape {
    /// Manhattan distance (cardinal steps) from the area; each cell is evaluated independently.
    Cells,
    /// Euclidean distance from the area's world center; each cell is evaluated independently.
    Circle,
    /// Single-cell rays extending outward from the midpoint of each enabled side, stopping where
    /// the rule blocks or ends. Imprints should have odd width for top/bottom lanes and odd height
    /// for left/right lanes.
    Lanes(EdgeSides),
    /// Breadth-first flood fill in cardinal steps around blocked cells, excluding the area's own
    /// cells.
    Bfs,
}

/// Terrain resolution rule for each cell visited when building a [`Reach`].
#[derive(Clone, Copy, Debug)]
pub enum ReachRule {
    /// Matches layers using [`ObstacleGrid::matches_altitude`]; terrain never blocks propagation.
    Level(AltitudeLevel),
    /// Evaluates each cell via a callback that selects reached layers and can stop propagation.
    PerCell(CellRuleFn),
}
impl ReachRule {
    pub const TOP_LEVEL: Self = Self::Level(AltitudeLevel::TopLevel);
    pub const ALL_ENCOMPASSING: Self = Self::Level(AltitudeLevel::AllEncompassing);

    /// Evaluates `coords` against `obstacle_grid`. `side` is the step direction for routed shapes
    /// (`Lanes`, `Bfs`), or `None` for non-routed shapes (`Cells`, `Circle`).
    pub fn ruling(self, obstacle_grid: &ObstacleGrid, coords: GridCoords, side: Option<EdgeSide>) -> CellRuling {
        match self {
            Self::Level(altitude) => CellRuling::passing(
                ReachLayerMask::from_fn(|layer| obstacle_grid.matches_altitude(coords.at(layer), altitude)),
            ),
            Self::PerCell(cell_rule) => cell_rule(obstacle_grid, coords, side),
        }
    }

    /// Returns `true` if this rule's output depends on [`ObstacleGrid`] state.
    pub fn reads_terrain(self) -> bool {
        match self {
            Self::Level(altitude) => altitude == AltitudeLevel::TopLevel,
            Self::PerCell(_) => true,
        }
    }
}

/// Callback used by [`ReachRule::PerCell`]; see [`ReachRule::ruling`].
pub type CellRuleFn = fn(&ObstacleGrid, GridCoords, Option<EdgeSide>) -> CellRuling;

/// Result of evaluating a single cell against a [`ReachRule`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellRuling {
    /// Terrain layers reached in this cell.
    pub layers: ReachLayerMask,
    /// Whether routed shapes (`Lanes`, `Bfs`) may continue past this cell.
    pub goes_on: bool,
}
impl CellRuling {
    /// Reaches no layers here, but lets routed shapes pass through.
    pub const CROSSED: Self = Self::passing(ReachLayerMask::NONE);
    /// Reaches no layers and stops propagation before entering this cell.
    pub const BLOCKED: Self = Self::ending(ReachLayerMask::NONE);

    /// Reaches `layers` and allows propagation to continue.
    pub const fn passing(layers: ReachLayerMask) -> Self {
        Self { layers, goes_on: true }
    }
    /// Reaches `layers` and stops propagation on this cell.
    pub const fn ending(layers: ReachLayerMask) -> Self {
        Self { layers, goes_on: false }
    }
}

/// Cached reach state for a single grid cell.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ReachCell {
    /// Distance in the shape's metric (cardinal steps, or nearest-point distance in cells for
    /// circles). `f32::INFINITY` when not reached.
    pub distance: f32,
    /// Terrain layers reachable in this cell.
    pub layers: ReachLayerMask,
    /// True when this cell lies on the reach boundary (refined against [`Reach::contour`] for exact
    /// checks).
    pub edge: bool,
    /// True when the cell is within range limits but blocked by the [`ReachRule`].
    pub blocked: bool,
}
impl ReachCell {
    pub const OUT_OF_REACH: Self = Self { distance: f32::INFINITY, layers: ReachLayerMask::NONE, edge: false, blocked: false };
    pub const BLOCKED: Self = Self { blocked: true, ..Self::OUT_OF_REACH };

    /// Returns `true` if at least one terrain layer is reachable in this cell.
    pub fn is_in_reach(self) -> bool {
        !self.layers.is_empty()
    }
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

/// Cached cells, terrain layers, and contour an entity can reach.
#[derive(Component, Clone, Debug, Default)]
pub struct Reach {
    pub contour: ReachContour,
    /// Tight bounding box enclosing all reachable and blocked cells.
    bounding_box: GridArea,
    /// Dense cell table indexed in `bounding_box.iter()` order.
    cells: Vec<ReachCell>,
    /// Non-empty chunks sorted by ascending `min_distance`.
    pub(crate) chunks: Vec<ReachChunk>,
}
impl Reach {
    /// Builds a new [`Reach`] from `source` around `area`. Use [`Self::rebuild`] to update an
    /// existing reach in place.
    pub fn new(source: ReachSource, area: GridArea, obstacle_grid: &ObstacleGrid) -> Self {
        let mut reach = Self::default();
        reach.rebuild(source, area, obstacle_grid, &mut default());
        reach
    }

    /// Returns the [`ReachCell`] at `coords`, or [`ReachCell::OUT_OF_REACH`] if outside the
    /// cached bounding box.
    pub fn cell(&self, coords: GridCoords) -> ReachCell {
        self.bounding_box.local_index_of(coords)
            .and_then(|index| self.cells.get(index).copied())
            .unwrap_or(ReachCell::OUT_OF_REACH)
    }

    /// Returns `true` if `position` (on a terrain layer) is reached and, for edge cells,
    /// `world_position` falls inside [`Self::contour`].
    pub fn admits(&self, position: GridPosition, world_position: Vec2) -> bool {
        let cell = self.cell(position.coords);
        cell.layers.contains(position.level) && (!cell.edge || self.contour.admits(world_position))
    }

    /// Iterates all cells reachable on at least one terrain layer.
    pub fn iter_in_reach(&self) -> impl Iterator<Item = (GridCoords, ReachCell)> {
        self.bounding_box.iter().zip(self.cells.iter().copied()).filter(|(_, cell)| cell.is_in_reach())
    }

    /// Iterates all cells marked blocked within range.
    pub fn iter_blocked(&self) -> impl Iterator<Item = GridCoords> {
        self.bounding_box.iter().zip(&self.cells).filter(|(_, cell)| cell.blocked).map(|(coords, _)| coords)
    }

    /// Rebuilds this reach from `source` around `area`, returning `true` if the contour or cell
    /// table changed.
    pub fn rebuild(
        &mut self,
        source: ReachSource,
        area: GridArea,
        obstacle_grid: &ObstacleGrid,
        scratch: &mut ReachScratch,
    ) -> bool {
        let ReachSource { shape, min, max, rule } = source;
        let limits = StepLimits { min: min.ceil() as usize, max: max.floor() as usize };
        scratch.written.clear();
        let mut writer = ReachWriter { obstacle_grid, rule, written: &mut scratch.written };
        let mut contour = ReachContour::Cells;
        match shape {
            ReachShape::Cells => writer.fill_cells(area, limits),
            ReachShape::Circle => contour = writer.fill_circle(area.world_center(), min * CELL_SIZE, max * CELL_SIZE),
            ReachShape::Lanes(sides) => writer.fill_lanes(area, sides, limits),
            ReachShape::Bfs => writer.fill_bfs(area, limits),
        }

        let bounding_box = scratch.build_cells();
        if self.contour == contour && self.bounding_box == bounding_box && self.cells == scratch.cells { return false; }
        self.contour = contour;
        self.bounding_box = bounding_box;
        self.cells.clone_from(&scratch.cells);
        self.rebuild_chunks(ChunkLayout::new(obstacle_grid.bounds));
        true
    }

    /// Rebuilds the distance-sorted 8×8 chunk list from the dense cell table.
    fn rebuild_chunks(&mut self, layout: ChunkLayout) {
        let Self { bounding_box, cells, chunks, .. } = self;
        chunks.clear();
        chunks.extend(layout.chunk_indices_in(*bounding_box).map(|chunk_index| ReachChunk {
            chunk_index,
            min_distance: f32::INFINITY,
            masks: GridStack::default(),
        }));
        for (coords, cell) in bounding_box.iter().zip(cells.iter()) {
            if !cell.is_in_reach() { continue; }
            let (chunk_index, bit) = layout.locate(coords);
            let Ok(slot) = chunks.binary_search_by_key(&chunk_index, |chunk| chunk.chunk_index) else { continue; };
            let chunk = &mut chunks[slot];
            chunk.min_distance = chunk.min_distance.min(cell.distance);
            for layer in cell.layers.iter() { *chunk.masks.at_mut(layer) |= bit; }
        }
        chunks.retain(|chunk| chunk.masks.iter().any(|&mask| mask != 0));
        chunks.sort_by(|first, second| first.min_distance.total_cmp(&second.min_distance));
    }
}

/// Reusable buffers for [`Reach::rebuild`] to avoid per-rebuild allocations.
#[derive(Default)]
pub struct ReachScratch {
    written: Vec<(GridCoords, ReachCell)>,
    /// Scratch buffer for the dense cell table before committing to [`Reach::cells`].
    cells: Vec<ReachCell>,
}
impl ReachScratch {
    /// Packs `written` into the dense `cells` table and returns its tight bounding box.
    fn build_cells(&mut self) -> GridArea {
        let Self { written, cells } = self;
        cells.clear();
        let mut written_coords = written.iter().map(|&(coords, _)| IVec2::from(coords));
        let Some(first) = written_coords.next() else { return GridArea::default(); };
        let (low, high) = written_coords.fold((first, first), |(low, high), coords| (low.min(coords), high.max(coords)));
        let bounding_box = GridArea::spanning(low.into(), high.into(), AltitudeLevel::default());
        cells.resize(bounding_box.imprint.cell_count() as usize, ReachCell::OUT_OF_REACH);
        for &(coords, cell) in written.iter() {
            let Some(index) = bounding_box.local_index_of(coords) else { continue; };
            cells[index] = cell;
        }
        bounding_box
    }
}

/// Inclusive min/max limits in whole grid steps.
#[derive(Clone, Copy)]
struct StepLimits {
    min: usize,
    max: usize,
}
impl StepLimits {
    fn contains(self, steps: usize) -> bool {
        (self.min..=self.max).contains(&steps)
    }
    /// Returns `true` if `steps` lies on the outer (`max`) or positive inner (`min`) boundary.
    fn is_edge(self, steps: usize) -> bool {
        steps == self.max || (self.min > 0 && steps == self.min)
    }
}

/// Accumulates cells during a [`Reach::rebuild`] pass.
struct ReachWriter<'a> {
    obstacle_grid: &'a ObstacleGrid,
    rule: ReachRule,
    written: &'a mut Vec<(GridCoords, ReachCell)>,
}
impl ReachWriter<'_> {
    fn ruling(&self, coords: GridCoords, side: Option<EdgeSide>) -> CellRuling {
        self.rule.ruling(self.obstacle_grid, coords, side)
    }

    /// Records `coords` as reachable or blocked according to `ruling`; [`CellRuling::CROSSED`]
    /// cells are skipped.
    fn add(&mut self, coords: GridCoords, distance: f32, ruling: CellRuling, edge: bool) {
        let cell = match ruling {
            CellRuling::BLOCKED => ReachCell::BLOCKED,
            CellRuling::CROSSED => return,
            CellRuling { layers, .. } => ReachCell { distance, layers, edge, blocked: false },
        };
        self.written.push((coords, cell));
    }

    /// Evaluates every in-bounds cell within `limits` Manhattan steps of `area`. Ignores `goes_on`.
    fn fill_cells(&mut self, area: GridArea, limits: StepLimits) {
        for coords in area.bounding_box_extended(limits.max as i32).iter_in_bounds(self.obstacle_grid.bounds) {
            let distance = area.distance_to(coords) as usize;
            if !limits.contains(distance) { continue; }
            self.add(coords, distance as f32, self.ruling(coords, None), limits.is_edge(distance));
        }
    }

    /// Evaluates every in-bounds cell overlapping the world-space ring `[min_radius, max_radius]`
    /// around `center`, returning its [`ReachContour::Ring`]. Ignores `goes_on`.
    fn fill_circle(&mut self, center: Vec2, min_radius: f32, max_radius: f32) -> ReachContour {
        let contour = ReachContour::Ring { center, min_radius, max_radius };
        let area = GridArea::covering_circle(center, max_radius, AltitudeLevel::default());
        for coords in area.iter_in_bounds(self.obstacle_grid.bounds) {
            let (nearest, farthest) = coords.world_distances_from(center);
            if nearest >= max_radius || farthest <= min_radius { continue; }
            self.add(coords, nearest / CELL_SIZE, self.ruling(coords, None), contour.crosses_cell(coords, 0.));
        }
        contour
    }

    /// Flood-fills in-bounds cells within `limits` cardinal steps of `start`, passing each step's
    /// direction to the rule.
    ///
    /// Cells inside `start` or below `limits.min` are traversed without being recorded.
    /// [`CellRuling::BLOCKED`] cells stay unvisited (so another approach direction may still enter
    /// them) and are not marked blocked; cells with `goes_on == false` are recorded but not
    /// expanded further.
    fn fill_bfs(&mut self, start: GridArea, limits: StepLimits) {
        let bounds = self.obstacle_grid.bounds;
        SEARCH_SCRATCH.with_borrow_mut(|SearchScratch { coords_visited, coords_distance_queue, .. }| {
            coords_visited.resize_and_clear(bounds);
            coords_distance_queue.clear();
            for coords in start.iter_in_bounds(bounds) {
                coords_visited.set_visited(coords);
                coords_distance_queue.push_back((0, coords));
            }
            while let Some((distance, coords)) = coords_distance_queue.pop_front() {
                if distance == limits.max { continue; }
                for side in EdgeSide::iter() {
                    let next = coords.neighbor(side);
                    if !bounds.contains(next) || coords_visited.is_visited(next) { continue; }
                    let ruling = self.ruling(next, Some(side));
                    if ruling == CellRuling::BLOCKED { continue; }
                    coords_visited.set_visited(next);
                    let next_distance = distance + 1;
                    if limits.contains(next_distance) {
                        self.add(next, next_distance as f32, ruling, limits.is_edge(next_distance));
                    }
                    if ruling.goes_on { coords_distance_queue.push_back((next_distance, next)); }
                }
            }
        });
    }

    /// Walks each enabled lane outward from `area` up to `limits.max` steps or the map border,
    /// passing the lane's direction to the rule.
    ///
    /// Distance counts all steps from the lane start, including crossed cells. Once the rule stops
    /// propagation (`goes_on == false`), all remaining in-bounds cells up to `limits.max` are
    /// recorded as blocked. Marks both boundary-step cells and each lane's farthest reached cell
    /// as edges.
    fn fill_lanes(&mut self, area: GridArea, sides: EdgeSides, limits: StepLimits) {
        for side in sides.iter() {
            let lane_start = self.written.len();
            let mut goes_on = true;
            for (distance, coords) in (1..=limits.max).zip(area.lane(side)) {
                if !self.obstacle_grid.bounds.contains(coords) { break; }
                let ruling = if goes_on { self.ruling(coords, Some(side)) } else { CellRuling::BLOCKED };
                goes_on = ruling.goes_on;
                if limits.contains(distance) { self.add(coords, distance as f32, ruling, limits.is_edge(distance)); }
            }
            let farthest = self.written[lane_start..].iter_mut().rfind(|(_, cell)| cell.is_in_reach());
            if let Some((_, farthest)) = farthest { farthest.edge = true; }
        }
    }
}

#[cfg(test)]
mod tests {
    use game_core::prelude::{Bounds, GridImprint};
    use map_objects::{StructureShape, prelude::ExcavationShape, wall_style::WallStyleKey};

    use super::*;

    const BOUNDS: Bounds = Bounds::new(40, 30);
    const ON_GROUND: ReachRule = ReachRule::Level(AltitudeLevel::OnGround);
    const PASSING: CellRuling = CellRuling::passing(ReachLayerMask::ON_GROUND);
    const ENDING: CellRuling = CellRuling::ending(ReachLayerMask::ON_GROUND);

    fn tower(x: i32, y: i32) -> GridArea {
        GridArea::cell(GridCoords::new(x, y).at(AltitudeLevel::OnGround))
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
        let reach = Reach::new(ReachSource::new(ReachShape::Cells, 2., 3., ON_GROUND), tower(20, 15), &obstacle_grid);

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

        let reach = Reach::new(ReachSource::new(ReachShape::Cells, 0., 3., ON_GROUND), tower(20, 15), &obstacle_grid);
        assert!(reach.cell(GridCoords::new(23, 15)).edge);
        assert!(!reach.cell(GridCoords::new(22, 15)).edge && !reach.cell(GridCoords::new(20, 15)).edge);
    }

    #[test]
    fn chunk_min_distance_bounds_its_cells() {
        let layout = ChunkLayout::new(BOUNDS);
        let obstacle_grid = ObstacleGrid::new_with_size(BOUNDS);
        let reach = Reach::new(ReachSource::new(ReachShape::Cells, 0., 9., ON_GROUND), tower(20, 15), &obstacle_grid);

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
        let build_at = |altitude| Reach::new(ReachSource::new(ReachShape::Cells, 0., 2., ReachRule::Level(altitude)), tower(20, 15), &obstacle_grid);

        let reach = build_at(AltitudeLevel::TopLevel);
        let open = GridCoords::new(20, 16);
        assert_eq!(reach.cell(walled).layers, ReachLayerMask::ON_ELEVATION);
        assert_eq!(reach.cell(pit).layers, ReachLayerMask::UNDERGROUND);
        assert_eq!(reach.cell(open).layers, ReachLayerMask::ON_GROUND);

        let reach = build_at(AltitudeLevel::OnGround);
        assert_eq!(reach.cell(walled).layers, ReachLayerMask::ON_GROUND);

        let reach = build_at(AltitudeLevel::AllEncompassing);
        assert_eq!(reach.cell(pit).layers, ReachLayerMask::ALL);

        let reach = build_at(AltitudeLevel::Airborne);
        assert_eq!(reach.iter_blocked().count(), 0);
        assert!(reach.chunks.is_empty());
        assert!(!reach.cell(open).is_in_reach());
    }

    #[test]
    fn circle_marks_cells_its_boundaries_cross() {
        let obstacle_grid = ObstacleGrid::new_with_size(BOUNDS);
        let reach = Reach::new(ReachSource::new(ReachShape::Circle, 0., 4., ON_GROUND), tower(20, 15), &obstacle_grid);

        let world_center = tower(20, 15).world_center();
        assert_eq!(reach.contour, ReachContour::Ring { center: world_center, min_radius: 0., max_radius: 4. * CELL_SIZE });
        let center = reach.cell(GridCoords::new(20, 15));
        assert!(center.is_in_reach() && !center.edge && center.distance == 0.);
        // The radius ends 3.5 cells past the center cell's edge, inside cell (24, 15).
        let crossed = reach.cell(GridCoords::new(24, 15));
        assert!(crossed.is_in_reach() && crossed.edge);
        assert_eq!(crossed.distance, 3.5);
        assert!(!reach.cell(GridCoords::new(23, 15)).edge);
        assert!(!reach.cell(GridCoords::new(25, 15)).is_in_reach());
    }

    #[test]
    fn circle_leaves_out_cells_it_only_touches() {
        let obstacle_grid = ObstacleGrid::new_with_size(BOUNDS);
        // The center is the corner between the area's four cells, so each radius ends on a cell border.
        let area = GridArea::new(GridCoords::new(20, 15).at(AltitudeLevel::OnGround), GridImprint::square(2));
        let reach = Reach::new(ReachSource::new(ReachShape::Circle, 0., 4., ON_GROUND), area, &obstacle_grid);
        assert_eq!(reach.bounding_box, GridArea::new(GridCoords::new(17, 12).at(AltitudeLevel::default()), GridImprint::square(8)));
    }

    #[test]
    fn layer_mask_holds_terrain_layers() {
        let mask = ReachLayerMask::from_fn(|layer| layer != AltitudeLevel::OnGround);
        assert_eq!(mask, ReachLayerMask::UNDERGROUND | ReachLayerMask::ON_ELEVATION);
        assert!(mask.contains(AltitudeLevel::Underground) && !mask.contains(AltitudeLevel::OnGround));
        assert_eq!(mask.iter().collect::<Vec<_>>(), [AltitudeLevel::Underground, AltitudeLevel::OnElevation]);
        assert_eq!(mask.highest(), Some(AltitudeLevel::OnElevation));
        assert_eq!(mask ^ ReachLayerMask::ALL, ReachLayerMask::ON_GROUND);
        assert!(ReachLayerMask::NONE.is_empty() && ReachLayerMask::NONE.highest().is_none());
    }

    #[test]
    fn contour_admits_positions_and_crosses_cells() {
        let center = tower(20, 15).world_center();
        let ring = ReachContour::Ring { center, min_radius: 2. * CELL_SIZE, max_radius: 4. * CELL_SIZE };
        for (cells, expected) in [(1.9, false), (2., true), (4., true), (4.1, false)] {
            assert_eq!(ring.admits(center + Vec2::X * cells * CELL_SIZE), expected, "{cells} cells from the centre");
        }
        // Cell x spans x - 20.5 to x - 19.5 cells from the center.
        for (x, expected) in [(20, false), (21, false), (22, true), (23, false), (24, true), (25, false)] {
            assert_eq!(ring.crosses_cell(GridCoords::new(x, 15), 0.), expected, "x = {x}");
        }
        assert!(ring.crosses_cell(GridCoords::new(25, 15), 0.5), "within the margin");
        assert!(ReachContour::Cells.admits(center) && !ReachContour::Cells.crosses_cell(GridCoords::new(24, 15), 0.125));
    }

    #[test]
    fn rebuild_reports_whether_the_reach_changed() {
        let mut obstacle_grid = ObstacleGrid::new_with_size(BOUNDS);
        let mut reach = Reach::default();
        let mut rebuild = |obstacle_grid: &ObstacleGrid, source| reach.rebuild(source, tower(20, 15), obstacle_grid, &mut default());

        let source = ReachSource::new(ReachShape::Cells, 0., 3., ReachRule::TOP_LEVEL);
        assert!(rebuild(&obstacle_grid, source));
        assert!(!rebuild(&obstacle_grid, source), "an identical rebuild");
        wall(&mut obstacle_grid, GridCoords::new(30, 15));
        assert!(!rebuild(&obstacle_grid, source), "a wall out of range");
        wall(&mut obstacle_grid, GridCoords::new(21, 15));
        assert!(rebuild(&obstacle_grid, source), "a cell moving to another layer");

        assert!(rebuild(&obstacle_grid, ReachSource::new(ReachShape::Circle, 0., 4., ReachRule::TOP_LEVEL)));
        assert!(rebuild(&obstacle_grid, ReachSource::new(ReachShape::Circle, 0., 4.01, ReachRule::TOP_LEVEL)), "another contour with the same cells");
    }

    #[test]
    fn reach_at_map_corner_stays_on_map() {
        let obstacle_grid = ObstacleGrid::new_with_size(BOUNDS);
        let reach = Reach::new(ReachSource::new(ReachShape::Cells, 0., 3., ON_GROUND), tower(0, 0), &obstacle_grid);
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
        let open_ground = ReachRule::PerCell(|grid, cell, _| if grid.cell(cell).is_open_ground() { PASSING } else { CellRuling::BLOCKED });
        let reach = Reach::new(ReachSource::new(ReachShape::Bfs, 0., 30., open_ground), tower(9, 5), &obstacle_grid);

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
        let reach = Reach::new(ReachSource::new(ReachShape::Bfs, 1.5, 3.5, ON_GROUND), tower(20, 15), &obstacle_grid);
        assert!(!reach.cell(GridCoords::new(21, 15)).is_in_reach());
        assert_eq!(reach.cell(GridCoords::new(22, 15)).distance, 2.);
        assert_eq!(reach.cell(GridCoords::new(23, 15)).distance, 3.);
        assert!(!reach.cell(GridCoords::new(24, 15)).is_in_reach());
        assert!(reach.cell(GridCoords::new(22, 15)).edge && reach.cell(GridCoords::new(23, 15)).edge);
    }

    #[test]
    fn area_fill_asks_the_rule_without_a_direction() {
        let obstacle_grid = ObstacleGrid::new_with_size(BOUNDS);
        let reach = Reach::new(ReachSource::new(ReachShape::Cells, 0., 3., ReachRule::PerCell(|_, cell, side| {
            assert_eq!(side, None);
            match cell.x {
                21 => CellRuling::BLOCKED,
                22 => ENDING,
                _ => PASSING,
            }
        })), tower(20, 15), &obstacle_grid);

        assert!(!reach.cell(GridCoords::new(21, 15)).is_in_reach(), "blocked");
        assert_eq!(reach.cell(GridCoords::new(22, 15)).layers, ReachLayerMask::ON_GROUND, "reached where the route would stop");
        assert!(reach.cell(GridCoords::new(23, 15)).is_in_reach(), "no route to cut");
    }

    #[test]
    fn bfs_asks_the_rule_with_each_step() {
        let obstacle_grid = ObstacleGrid::new_with_size(BOUNDS);
        // Column x = 22 is entered only moving right, and the flood does not go on past it.
        let reach = Reach::new(ReachSource::new(ReachShape::Bfs, 0., 30., ReachRule::PerCell(|_, cell, side| match (cell.x, side) {
            (22, Some(EdgeSide::Right)) => CellRuling::ending(ReachLayerMask::ON_ELEVATION),
            (22, _) => CellRuling::BLOCKED,
            _ => PASSING,
        })), tower(20, 15), &obstacle_grid);

        let column = reach.cell(GridCoords::new(22, 3));
        assert_eq!((column.layers, column.distance), (ReachLayerMask::ON_ELEVATION, 14.));
        assert!((0..BOUNDS.height).all(|y| !reach.cell(GridCoords::new(23, y)).is_in_reach()), "the flood stops at the column");
        assert_eq!(reach.cell(GridCoords::new(21, 3)).distance, 13.);
    }

    #[test]
    fn lanes_run_until_the_rule_stops_them() {
        let obstacle_grid = ObstacleGrid::new_with_size(BOUNDS);
        let start = GridCoords::new(20, 15);
        let reach = Reach::new(ReachSource::new(ReachShape::Lanes(EdgeSides::ALL), 0., 5., ReachRule::PerCell(|_, cell, side| match side.expect("a lane has a direction") {
            EdgeSide::Top if cell.y == 17 => ENDING,
            EdgeSide::Left if cell.x == 18 => CellRuling::BLOCKED,
            EdgeSide::Bottom if cell.y == 14 || cell.y == 10 => CellRuling::CROSSED,
            EdgeSide::Bottom if cell.y == 13 => CellRuling::passing(ReachLayerMask::UNDERGROUND | ReachLayerMask::ON_GROUND),
            _ => PASSING,
        })), tower(20, 15), &obstacle_grid);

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
        assert!(!reach.cell(GridCoords::new(21, 16)).is_in_reach(), "off every lane");
        assert!(!reach.cell(start).is_in_reach());

        // Crossed cells count toward distance without being reached; a cell may be reached on several layers.
        assert!(!reach.cell(GridCoords::new(20, 14)).is_in_reach(), "crossed");
        let both = reach.cell(GridCoords::new(20, 13));
        assert_eq!((both.layers, both.distance), (ReachLayerMask::UNDERGROUND | ReachLayerMask::ON_GROUND, 2.));
        let last_reached = reach.cell(GridCoords::new(20, 11));
        assert!(last_reached.edge && last_reached.distance == 4., "last reached cell before a crossed one");
        assert!(!reach.cell(GridCoords::new(20, 10)).is_in_reach());

        // Lanes end at the map border.
        let reach = Reach::new(ReachSource::new(ReachShape::Lanes(EdgeSides::NONE.with(EdgeSide::Left)), 0., 5., ReachRule::PerCell(|_, _, _| PASSING)), tower(1, 0), &obstacle_grid);
        assert_eq!(reached(&reach), vec![GridCoords::new(0, 0)]);
    }

    #[test]
    fn lanes_are_blocked_past_the_cell_that_stops_them() {
        let blocked = |x: i32, max: f32, cell_rule: CellRuleFn| {
            let obstacle_grid = ObstacleGrid::new_with_size(BOUNDS);
            let source = ReachSource::new(ReachShape::Lanes(EdgeSides::NONE.with(EdgeSide::Right)), 0., max, ReachRule::PerCell(cell_rule));
            Reach::new(source, tower(x, 15), &obstacle_grid).iter_blocked().map(|coords| coords.x).collect::<Vec<_>>()
        };
        assert_eq!(blocked(20, 4., |_, _, _| PASSING), [], "an open lane");
        assert_eq!(blocked(20, 4., |_, cell, _| if cell.x == 22 { CellRuling::BLOCKED } else { PASSING }), [22, 23, 24]);
        assert_eq!(blocked(20, 4., |_, cell, _| if cell.x == 22 { CellRuling::CROSSED } else { PASSING }), [], "a crossed cell");
        assert_eq!(blocked(20, 4., |_, cell, _| if cell.x == 22 { ENDING } else { PASSING }), [23, 24], "the last cell is reached");
        assert_eq!(blocked(37, 4., |_, _, _| CellRuling::BLOCKED), [38, 39], "up to the map border");
    }

    #[test]
    fn moving_a_fully_blocked_reach_changes_it() {
        let obstacle_grid = ObstacleGrid::new_with_size(BOUNDS);
        let source = ReachSource::new(ReachShape::Lanes(EdgeSides::ALL), 0., 4., ReachRule::PerCell(|_, _, _| CellRuling::BLOCKED));
        let mut reach = Reach::new(source, tower(20, 15), &obstacle_grid);
        assert!(!reach.rebuild(source, tower(20, 15), &obstacle_grid, &mut default()));
        assert!(reach.rebuild(source, tower(21, 15), &obstacle_grid, &mut default()));
        assert!(reach.chunks.is_empty());
    }

    #[test]
    fn lanes_step_through_the_minimum_without_reaching() {
        let obstacle_grid = ObstacleGrid::new_with_size(BOUNDS);
        let lane = |rule| ReachSource::new(ReachShape::Lanes(EdgeSides::NONE.with(EdgeSide::Right)), 2., 4., rule);
        let reach = Reach::new(lane(ReachRule::PerCell(|_, _, _| PASSING)), tower(20, 15), &obstacle_grid);

        assert!(!reach.cell(GridCoords::new(21, 15)).is_in_reach());
        assert_eq!(reach.cell(GridCoords::new(22, 15)).distance, 2.);
        assert!(reach.cell(GridCoords::new(22, 15)).edge && reach.cell(GridCoords::new(24, 15)).edge);
        assert!(!reach.cell(GridCoords::new(23, 15)).edge);

        // A stop inside the minimum ends the lane before it reaches anything.
        let reach = Reach::new(lane(ReachRule::PerCell(|_, cell, _| if cell.x == 21 { ENDING } else { PASSING })), tower(20, 15), &obstacle_grid);
        assert!(reach.chunks.is_empty());
    }
}
