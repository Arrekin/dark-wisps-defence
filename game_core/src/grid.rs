use bevy::prelude::*;
use serde::{Deserialize, Serialize};
use strum::{AsRefStr, EnumIter, EnumString, IntoEnumIterator};

use crate::{altitude::AltitudeLevel, prelude::SSS};

pub const CELL_SIZE: f32 = 32.;

const CARDINAL_DIRECTIONS: [(i32, i32); 4] = [EdgeSide::Top.direction(), EdgeSide::Right.direction(), EdgeSide::Bottom.direction(), EdgeSide::Left.direction()];

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize)]
pub struct Bounds {
    pub width: i32,
    pub height: i32,
}
impl Bounds {
    pub const fn new(width: i32, height: i32) -> Self { Self { width, height } }
    pub const fn area(self) -> usize { (self.width * self.height) as usize }

    pub fn contains(self, coords: GridCoords) -> bool {
        coords.x >= 0 && coords.x < self.width && coords.y >= 0 && coords.y < self.height
    }
    /// Converts a cell count to world-space size.
    pub fn world_size(self) -> Vec2 {
        Vec2::new(self.width as f32 * CELL_SIZE, self.height as f32 * CELL_SIZE)
    }
    pub fn index(self, coords: GridCoords) -> usize {
        (coords.y * self.width + coords.x) as usize
    }
    pub fn index_checked(self, coords: GridCoords) -> Option<usize> {
        self.contains(coords).then(|| self.index(coords))
    }
    pub fn cardinal_neighbors(self, coords: GridCoords) -> impl Iterator<Item = GridCoords> {
        CARDINAL_DIRECTIONS.iter()
            .map(move |&direction| coords.shifted(direction))
            .filter(move |cell| self.contains(*cell))
    }
    /// Iterates every cell as local coords `(0,0)..(width-1,height-1)`, row-major with `x` fastest.
    /// The position of each item equals the [`Self::index`] of that cell, so `enumerate` yields indices.
    pub fn iter(self) -> impl Iterator<Item = GridCoords> {
        (0..self.height).flat_map(move |y| (0..self.width).map(move |x| GridCoords::new(x, y)))
    }
}

impl From<(i32, i32)> for Bounds {
    fn from((width, height): (i32, i32)) -> Self { Self { width, height } }
}
impl From<Bounds> for UVec2 {
    fn from(bounds: Bounds) -> Self {
        UVec2::new(bounds.width as u32, bounds.height as u32)
    }
}

/// Shared map identity and dimensions, used to size grids and position the camera.
#[derive(Resource, Default, Clone, SSS, Serialize)]
pub struct MapInfo {
    pub grid_bounds: Bounds,
    pub name: String,
}
impl MapInfo {
    pub fn new(name: impl Into<String>, grid_bounds: impl Into<Bounds>) -> Self {
        Self {
            grid_bounds: grid_bounds.into(),
            name: name.into(),
        }
    }
    pub fn world_size(&self) -> Vec2 {
        self.grid_bounds.world_size()
    }
}

/// Snaps the entity's `Transform` to the world center of its `GridArea`.
/// The snap happens when `GridArea` is inserted. Mutating `GridArea` in place does not snap.
#[derive(Component, Default)]
#[require(Transform)]
pub struct AutoGridSnap;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Deserialize)]
pub struct GridCoords {
    pub x: i32,
    pub y: i32,
}
impl GridCoords {
    pub const fn new(x: i32, y: i32) -> Self { Self { x, y } }
    pub fn from_transform(transform: &Transform) -> Self {
        Self::from_world_position(transform.translation.xy())
    }
    pub fn from_world_position(world_coords: Vec2) -> Self {
        Self {
            x: (world_coords.x / CELL_SIZE).floor() as i32,
            y: (world_coords.y / CELL_SIZE).floor() as i32,
        }
    }
    pub fn to_world_position(self) -> Vec2 {
        Vec2::new(self.x as f32 * CELL_SIZE, self.y as f32 * CELL_SIZE)
    }
    pub fn world_center(self) -> Vec2 {
        self.to_world_position() + Vec2::splat(CELL_SIZE / 2.)
    }
    pub fn world_rect(self) -> Rect {
        let min = self.to_world_position();
        Rect::from_corners(min, min + Vec2::splat(CELL_SIZE))
    }
    /// Combines these coordinates with an altitude level.
    pub const fn at(self, level: AltitudeLevel) -> GridPosition {
        GridPosition { coords: self, level }
    }
    pub fn shifted(self, (dx, dy): (i32, i32)) -> Self {
        Self {
            x: self.x + dx,
            y: self.y + dy,
        }
    }
    /// Returns the neighboring cell across `side`, without checking map bounds.
    pub fn neighbor(self, side: EdgeSide) -> Self {
        self.shifted(side.direction())
    }
    pub fn manhattan_distance(self, other: Self) -> i32 {
        (self.x - other.x).abs() + (self.y - other.y).abs()
    }
}
impl From<(i32, i32)> for GridCoords {
    fn from(coords: (i32, i32)) -> Self {
        Self {
            x: coords.0,
            y: coords.1,
        }
    }
}
impl From<GridCoords> for (i32, i32) {
    fn from(coords: GridCoords) -> Self {
        (coords.x, coords.y)
    }
}
impl From<GridCoords> for IVec2 {
    fn from(coords: GridCoords) -> Self {
        IVec2::new(coords.x, coords.y)
    }
}
impl From<IVec2> for GridCoords {
    fn from(vector: IVec2) -> Self {
        Self::new(vector.x, vector.y)
    }
}
impl std::fmt::Display for GridCoords {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "({}, {})", self.x, self.y)
    }
}

/// A cardinal side of a grid cell or the map, ordered clockwise from the top.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, EnumIter, EnumString, AsRefStr)]
pub enum EdgeSide {
    #[default]
    Top,
    Right,
    Bottom,
    Left,
}
impl EdgeSide {
    /// The four diagonal offsets, each expressed as a pair of cardinal sides.
    pub const DIAGONALS: [(Self, Self); 4] = [
        (Self::Right, Self::Top),
        (Self::Right, Self::Bottom),
        (Self::Left, Self::Top),
        (Self::Left, Self::Bottom),
    ];

    pub const fn opposite(self) -> Self {
        match self {
            Self::Top => Self::Bottom,
            Self::Right => Self::Left,
            Self::Bottom => Self::Top,
            Self::Left => Self::Right,
        }
    }
    /// Returns the grid offset across this side; positive y points up.
    pub const fn direction(self) -> (i32, i32) {
        match self {
            Self::Top => (0, 1),
            Self::Right => (1, 0),
            Self::Bottom => (0, -1),
            Self::Left => (-1, 0),
        }
    }

    /// The bit representing this side in [`EdgeSides`].
    const fn bit(self) -> u8 {
        1 << self as u8
    }
}

/// A set of cardinal sides of a grid cell.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct EdgeSides(u8);
impl EdgeSides {
    pub const NONE: Self = Self(0);
    pub const ALL: Self = Self(0b1111);

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }
    pub const fn contains(self, side: EdgeSide) -> bool {
        self.0 & side.bit() != 0
    }
    /// Returns this set with `side` added.
    pub const fn with(self, side: EdgeSide) -> Self {
        Self(self.0 | side.bit())
    }
    /// Returns this set with `side` added if absent or removed if present.
    pub const fn toggled(self, side: EdgeSide) -> Self {
        Self(self.0 ^ side.bit())
    }
    /// Iterates over the included sides clockwise from the top.
    pub fn iter(self) -> impl Iterator<Item = EdgeSide> {
        EdgeSide::iter().filter(move |side| self.contains(*side))
    }
    /// A bitmask with bits 0–3 representing top, right, bottom, and left.
    pub const fn bits(self) -> u8 {
        self.0
    }
}
impl FromIterator<EdgeSide> for EdgeSides {
    fn from_iter<I: IntoIterator<Item = EdgeSide>>(sides: I) -> Self {
        sides.into_iter().fold(Self::NONE, Self::with)
    }
}

/// Grid coordinates paired with an altitude level.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct GridPosition {
    pub coords: GridCoords,
    pub level: AltitudeLevel,
}

impl GridPosition {
    /// Offsets the coordinates while preserving the altitude level.
    pub fn shifted(self, offset: (i32, i32)) -> Self {
        Self { coords: self.coords.shifted(offset), level: self.level }
    }
}
impl std::fmt::Display for GridPosition {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {:?}", self.coords, self.level)
    }
}

#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub enum GridImprint {
    Rectangle { width: i32, height: i32 },
    /// Plus/cross shape. `extents` cells in each cardinal direction from the center.
    /// Bounding box is (2*extents+1) × (2*extents+1).
    Plus { extents: i32 },
}
impl GridImprint {
    pub const fn square(side: i32) -> Self {
        GridImprint::Rectangle { width: side, height: side }
    }
    /// Square of `reach` cells in each direction around a middle cell.
    pub const fn square_of_reach(reach: i32) -> Self {
        Self::square(2 * reach + 1)
    }

    pub const fn cell_count(self) -> i32 {
        match self {
            GridImprint::Rectangle { width, height } => width * height,
            GridImprint::Plus { extents } => 4 * extents + 1,
        }
    }

    pub fn world_size(self) -> Vec2 {
        Bounds::from(self).world_size()
    }
    pub fn world_center(self) -> Vec2 {
        self.world_size() / 2.
    }

    /// Short imprint label: `3×3` for a rectangle, and a plus's bounding box as `Plus 3×3`.
    pub fn label(self) -> String {
        let Bounds { width, height } = self.into();
        match self {
            GridImprint::Rectangle { .. } => format!("{width}×{height}"),
            GridImprint::Plus { .. } => format!("Plus {width}×{height}"),
        }
    }

    /// Local cell at `index` of a plus: the vertical bar bottom to top, then the horizontal bar left to right without its center.
    const fn plus_cell(extents: i32, index: i32) -> (i32, i32) {
        let column_length = 2 * extents + 1;
        if index < column_length { return (extents, index); }
        let row_index = index - column_length;
        let x = if row_index < extents { row_index } else { row_index + 1 };
        (x, extents)
    }
}

impl Default for GridImprint {
    fn default() -> Self {
        GridImprint::square(1)
    }
}
impl From<GridImprint> for Bounds {
    fn from(imprint: GridImprint) -> Self {
        match imprint {
            GridImprint::Rectangle { width, height } => Self { width, height },
            GridImprint::Plus { extents } => { let side = 2 * extents + 1; Self { width: side, height: side } }
        }
    }
}

/// An imprint placed at the coordinates and altitude of `origin`.
///
/// Replace this component to notify `Insert<GridArea>` observers. In-place mutations skip them.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GridArea {
    /// Coordinates of the bounding box's bottom-left cell and the altitude of the whole area.
    pub origin: GridPosition,
    pub imprint: GridImprint,
}
impl GridArea {
    pub fn new(origin: GridPosition, imprint: GridImprint) -> Self {
        Self { origin, imprint }
    }
    pub fn cell(origin: GridPosition) -> Self {
        Self::new(origin, GridImprint::default())
    }
    /// Places `imprint` at the zero origin, in its own local space.
    pub fn local(imprint: GridImprint, level: AltitudeLevel) -> Self {
        Self::new(GridCoords::default().at(level), imprint)
    }
    /// Places `imprint` with `center` as its middle cell. An even side puts `center` just above or right of the middle.
    pub fn centered_on(center: GridPosition, imprint: GridImprint) -> Self {
        let Bounds { width, height } = imprint.into();
        Self::new(center.shifted((-(width / 2), -(height / 2))), imprint)
    }
    /// Rectangle with `low` and `high` as its inclusive bottom-left and top-right cells.
    pub fn spanning(low: GridCoords, high: GridCoords, level: AltitudeLevel) -> Self {
        Self::new(low.at(level), GridImprint::Rectangle { width: high.x - low.x + 1, height: high.y - low.y + 1 })
    }
    /// Smallest rectangle of cells that contains `rect`.
    pub fn covering(rect: Rect, level: AltitudeLevel) -> Self {
        Self::spanning(GridCoords::from_world_position(rect.min), GridCoords::from_world_position(rect.max), level)
    }
    /// Smallest grid rectangle enclosing the circle. `center` and `radius` use world units.
    pub fn covering_circle(center: Vec2, radius: f32, level: AltitudeLevel) -> Self {
        Self::covering(Rect::from_center_half_size(center, Vec2::splat(radius)), level)
    }
    /// Returns this area at a different altitude.
    pub fn at_level(self, level: AltitudeLevel) -> Self {
        Self::new(self.origin.coords.at(level), self.imprint)
    }

    /// The rectangle of cells around the area, at the same origin.
    pub fn bounding_box(&self) -> Self {
        match self.imprint {
            GridImprint::Rectangle { .. } => *self,
            GridImprint::Plus { extents } => Self::new(self.origin, GridImprint::square_of_reach(extents)),
        }
    }

    pub fn world_center(&self) -> Vec2 {
        self.origin.coords.to_world_position() + self.imprint.world_center()
    }
    pub fn world_rect(&self) -> Rect {
        let min = self.origin.coords.to_world_position();
        Rect::from_corners(min, min + self.imprint.world_size())
    }
    pub fn random_world_point(&self) -> Vec2 {
        use nanorand::Rng;
        let mut rng = nanorand::tls_rng();
        let local_offset = match self.imprint {
            GridImprint::Rectangle { .. } => Vec2::new(rng.generate(), rng.generate()) * self.imprint.world_size(),
            GridImprint::Plus { extents } => {
                let (cell_x, cell_y) = GridImprint::plus_cell(extents, rng.generate_range(0..self.imprint.cell_count()));
                Vec2::new(cell_x as f32 + rng.generate::<f32>(), cell_y as f32 + rng.generate::<f32>()) * CELL_SIZE
            }
        };
        self.origin.coords.to_world_position() + local_offset
    }

    /// The position of `coords` in [`Self::iter`], or `None` if the area does not contain it.
    pub fn local_index_of(&self, coords: GridCoords) -> Option<usize> {
        let local = coords.shifted((-self.origin.coords.x, -self.origin.coords.y));
        match self.imprint {
            GridImprint::Rectangle { .. } => Bounds::from(self.imprint).index_checked(local),
            GridImprint::Plus { extents } => {
                if !Bounds::from(self.imprint).contains(local) { return None; }
                let column_length = 2 * extents + 1;
                let index = if local.x == extents {
                    local.y
                } else if local.y == extents {
                    column_length + if local.x < extents { local.x } else { local.x - 1 }
                } else {
                    return None;
                };
                Some(index as usize)
            }
        }
    }
    /// Iterates all cells of the area. Does not check map bounds.
    pub fn iter(&self) -> GridAreaIter {
        GridAreaIter { area: *self, x: 0, y: 0 }
    }
    /// Iterates the positions of all cells of the area at the area's level. Does not check map
    /// bounds.
    pub fn positions(&self) -> impl Iterator<Item = GridPosition> + use<> {
        let level = self.origin.level;
        self.iter().map(move |coords| coords.at(level))
    }
    /// The rectangle of the area's bounding box inside `bounds`, or `None` if they do not overlap.
    pub fn bounding_box_within(&self, bounds: Bounds) -> Option<Self> {
        let Bounds { width, height } = self.imprint.into();
        let low = GridCoords::new(self.origin.coords.x.max(0), self.origin.coords.y.max(0));
        let high = GridCoords::new(
            (self.origin.coords.x + width - 1).min(bounds.width - 1),
            (self.origin.coords.y + height - 1).min(bounds.height - 1),
        );
        (low.x <= high.x && low.y <= high.y).then(|| Self::spanning(low, high, self.origin.level))
    }
    /// Iterates cells of the area, skipping any that fall outside `bounds`.
    pub fn iter_in_bounds(&self, bounds: Bounds) -> impl Iterator<Item = GridCoords> + use<> {
        self.iter().filter(move |coords| bounds.contains(*coords))
    }
    /// True if the area fits entirely within `bounds`.
    pub fn fits_in(&self, bounds: Bounds) -> bool {
        let Bounds { width, height } = self.imprint.into();
        bounds.contains(self.origin.coords) && bounds.contains(self.origin.coords.shifted((width - 1, height - 1)))
    }

    pub fn contains(&self, coords: GridCoords) -> bool {
        let local = coords.shifted((-self.origin.coords.x, -self.origin.coords.y));
        if !Bounds::from(self.imprint).contains(local) { return false; }
        match self.imprint {
            GridImprint::Rectangle { .. } => true,
            GridImprint::Plus { extents } => local.x == extents || local.y == extents,
        }
    }
    /// Manhattan distance from `coords` to the nearest cell of the area. Zero when covered.
    pub fn distance_to(&self, coords: GridCoords) -> i32 {
        let origin = self.origin.coords;
        let span_distance = |value: i32, start: i32, length: i32| (start - value).max(value - (start + length - 1)).max(0);
        match self.imprint {
            GridImprint::Rectangle { width, height } => {
                span_distance(coords.x, origin.x, width) + span_distance(coords.y, origin.y, height)
            }
            GridImprint::Plus { extents } => {
                let side = 2 * extents + 1;
                let to_vertical_bar = (coords.x - (origin.x + extents)).abs() + span_distance(coords.y, origin.y, side);
                let to_horizontal_bar = (coords.y - (origin.y + extents)).abs() + span_distance(coords.x, origin.x, side);
                to_vertical_bar.min(to_horizontal_bar)
            }
        }
    }

    /// Cells of `old` that `new` does not cover, and cells of `new` that `old` does not cover.
    pub fn diff(old: Self, new: Self) -> (impl Iterator<Item = GridCoords>, impl Iterator<Item = GridCoords>) {
        (old.iter().filter(move |cell| !new.contains(*cell)), new.iter().filter(move |cell| !old.contains(*cell)))
    }
}
impl IntoIterator for GridArea {
    type Item = GridCoords;
    type IntoIter = GridAreaIter;
    fn into_iter(self) -> GridAreaIter { self.iter() }
}
impl IntoIterator for &GridArea {
    type Item = GridCoords;
    type IntoIter = GridAreaIter;
    fn into_iter(self) -> GridAreaIter { self.iter() }
}

/// Walks the area's cells. Rectangle: row by row with `x` fastest.
/// Plus: the vertical bar bottom to top, then the horizontal bar left to right without its center.
pub struct GridAreaIter {
    area: GridArea,
    /// Rectangle: column. Plus: index for [`GridImprint::plus_cell`].
    x: i32,
    /// Rectangle: row. Unused for Plus.
    y: i32,
}
impl Iterator for GridAreaIter {
    type Item = GridCoords;
    fn next(&mut self) -> Option<GridCoords> {
        let origin = self.area.origin.coords;
        match self.area.imprint {
            GridImprint::Rectangle { width, height } => {
                if self.y >= height { return None; }
                let result = origin.shifted((self.x, self.y));
                self.x += 1;
                if self.x == width {
                    self.x = 0;
                    self.y += 1;
                }
                Some(result)
            }
            GridImprint::Plus { extents } => {
                if self.x >= self.area.imprint.cell_count() { return None; }
                let result = origin.shifted(GridImprint::plus_cell(extents, self.x));
                self.x += 1;
                Some(result)
            }
        }
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        let remaining = match self.area.imprint {
            GridImprint::Rectangle { width, height } => (height - self.y) * width - self.x,
            GridImprint::Plus { .. } => self.area.imprint.cell_count() - self.x,
        };
        (remaining as usize, Some(remaining as usize))
    }
}
impl ExactSizeIterator for GridAreaIter {}

/// Distance metric used to measure a range around a grid area.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RangeType {
    /// Cardinal grid steps from the nearest cell of the area.
    Cells,
    /// Euclidean distance from the area's world centre.
    Circle,
}

/// Region between inclusive `min` and `max` distances from `area`, measured using `range_type`.
///
/// Both limits use cells as the unit of distance. A positive minimum excludes the inner region.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AreaRange {
    pub range_type: RangeType,
    pub area: GridArea,
    pub min: f32,
    pub max: f32,
}
impl AreaRange {
    /// Tests whether `world_position` is in range.
    /// Cell ranges use the position's grid cell; circular ranges use its exact world position.
    pub fn contains(&self, world_position: Vec2) -> bool {
        let distance = match self.range_type {
            RangeType::Cells => self.area.distance_to(GridCoords::from_world_position(world_position)) as f32,
            RangeType::Circle => world_position.distance(self.area.world_center()) / CELL_SIZE,
        };
        self.spans(distance)
    }

    /// Distance from the range's area to the nearest point of the cell at `coords`, in cells: grid
    /// steps for cell ranges, Euclidean distance from the area's centre for circular ranges. No
    /// point of the cell is closer.
    pub fn cell_distance(&self, coords: GridCoords) -> f32 {
        match self.range_type {
            RangeType::Cells => self.area.distance_to(coords) as f32,
            RangeType::Circle => self.circle_distances_to_cell(coords).0,
        }
    }

    /// Tests whether the range intersects the cell at `coords`, including its boundary.
    pub fn reaches_cell(&self, coords: GridCoords) -> bool {
        match self.range_type {
            RangeType::Cells => self.spans(self.area.distance_to(coords) as f32),
            RangeType::Circle => {
                let (nearest, farthest) = self.circle_distances_to_cell(coords);
                nearest <= self.max && self.min <= farthest
            }
        }
    }

    /// Tests whether the reached cell at `coords` lies on the range's edge. For cell ranges that
    /// is the maximum distance, and the minimum distance when the minimum is positive. For circular
    /// ranges it is a cell either boundary crosses.
    pub fn is_edge_cell(&self, coords: GridCoords) -> bool {
        match self.range_type {
            RangeType::Cells => {
                let distance = self.area.distance_to(coords) as f32;
                distance == self.max.floor() || (self.min > 0. && distance == self.min.ceil())
            }
            RangeType::Circle => self.crosses_edge(coords, 0.),
        }
    }

    /// Whether a target at `world_position`, in a cell the range reaches, lies within the range. Cell
    /// ranges admit every reached cell; circular ranges admit an edge cell's target only if the circle
    /// contains it.
    pub fn admits(&self, world_position: Vec2, in_edge_cell: bool) -> bool {
        match self.range_type {
            RangeType::Cells => true,
            RangeType::Circle => !in_edge_cell || self.contains(world_position),
        }
    }

    /// Tests whether either circular boundary intersects the cell within a radial tolerance of
    /// `margin` cells. Returns `false` for cell ranges.
    pub fn crosses_edge(&self, coords: GridCoords, margin: f32) -> bool {
        match self.range_type {
            RangeType::Cells => false,
            RangeType::Circle => {
                let (nearest, farthest) = self.circle_distances_to_cell(coords);
                let crosses = |radius: f32| nearest <= radius + margin && radius - margin <= farthest;
                crosses(self.max) || (self.min > 0. && crosses(self.min))
            }
        }
    }

    /// Grid rectangle enclosing the range. May include cells outside the range or map.
    pub fn bounding_box(&self) -> GridArea {
        match self.range_type {
            RangeType::Cells => {
                let reach = self.max.floor() as i32;
                let Bounds { width, height } = self.area.imprint.into();
                GridArea::new(
                    self.area.origin.shifted((-reach, -reach)),
                    GridImprint::Rectangle { width: width + 2 * reach, height: height + 2 * reach },
                )
            }
            RangeType::Circle => GridArea::covering_circle(self.area.world_center(), self.max * CELL_SIZE, self.area.origin.level),
        }
    }

    fn spans(&self, distance: f32) -> bool {
        self.min <= distance && distance <= self.max
    }

    /// Returns the nearest and farthest distances from the circle's centre to the cell, in cell widths.
    fn circle_distances_to_cell(&self, coords: GridCoords) -> (f32, f32) {
        let center = self.area.world_center();
        let cell = coords.world_rect();
        let nearest = center.clamp(cell.min, cell.max).distance(center) / CELL_SIZE;
        let farthest = ((center - cell.center()).abs() + cell.half_size()).length() / CELL_SIZE;
        (nearest, farthest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_index_of_follows_iteration_order() {
        let origin = GridCoords::new(3, -2).at(AltitudeLevel::OnGround);
        for imprint in [GridImprint::Rectangle { width: 4, height: 3 }, GridImprint::Plus { extents: 2 }, GridImprint::Plus { extents: 0 }] {
            let area = GridArea::new(origin, imprint);
            for (index, coords) in area.iter().enumerate() {
                assert_eq!(area.local_index_of(coords), Some(index), "{imprint:?} at {coords}");
            }
            let Bounds { width, height } = imprint.into();
            let outside = (-1..=height).flat_map(|y| (-1..=width).map(move |x| origin.coords.shifted((x, y))))
                .filter(|&coords| !area.contains(coords));
            for coords in outside {
                assert_eq!(area.local_index_of(coords), None, "{imprint:?} at {coords}");
            }
        }
    }
}
