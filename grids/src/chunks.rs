//! # Chunk Bitmasks
//!
//! Tiles a bounded 2D grid into 8×8 chunks where each chunk is a single `u64` bitmask.
//! Shared by spatial occupancy indexes and cached reaches so their chunk and bit layouts match.

use game_core::prelude::{Bounds, GridArea, GridCoords};

const CHUNK_SHIFT: usize = 3;
const CHUNK_SIDE: usize = 1 << CHUNK_SHIFT;
const LOCAL_COORD_MASK: usize = CHUNK_SIDE - 1;

/// Tiling of a bounded grid into 8×8 chunks.
///
/// Each chunk holds 64 cells in row-major order (`bit = local_y * 8 + local_x`). Maps whose
/// dimensions are not multiples of 8 leave padding bits in the right and top chunks that no
/// in-bounds cell maps to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ChunkLayout {
    pub bounds: Bounds,
    chunks_x: usize,
    chunks_y: usize,
}
impl ChunkLayout {
    pub fn new(bounds: impl Into<Bounds>) -> Self {
        let bounds = bounds.into();
        let chunks_x = (bounds.width as usize).div_ceil(CHUNK_SIDE);
        let chunks_y = (bounds.height as usize).div_ceil(CHUNK_SIDE);
        Self { bounds, chunks_x, chunks_y }
    }

    pub const fn chunk_count(self) -> usize { self.chunks_x * self.chunks_y }

    /// Returns `(chunk_index, bit_mask)` for `coords`. Coordinates must be in bounds.
    pub fn locate(self, coords: GridCoords) -> (usize, u64) {
        let x = coords.x as usize;
        let y = coords.y as usize;
        let chunk_index = (y >> CHUNK_SHIFT) * self.chunks_x + (x >> CHUNK_SHIFT);
        let bit_index = ((y & LOCAL_COORD_MASK) << CHUNK_SHIFT) | (x & LOCAL_COORD_MASK);
        (chunk_index, 1u64 << bit_index)
    }

    /// Returns `(chunk_index, bit_mask)` for `coords`, or `None` outside bounds.
    pub fn locate_checked(self, coords: GridCoords) -> Option<(usize, u64)> {
        self.bounds.contains(coords).then(|| self.locate(coords))
    }

    /// Reconstructs the coordinates of `bit_index` (`0..64`) inside `chunk_index`.
    pub fn coords(self, chunk_index: usize, bit_index: u32) -> GridCoords {
        let bit_index = bit_index as usize;
        self.chunk_origin(chunk_index).shifted(((bit_index & LOCAL_COORD_MASK) as i32, (bit_index >> CHUNK_SHIFT) as i32))
    }

    /// Iterates the coordinates of every set bit in `mask` within `chunk_index`.
    pub fn iter_mask_coords(self, chunk_index: usize, mask: u64) -> ChunkMaskCoordsIter {
        ChunkMaskCoordsIter { origin: self.chunk_origin(chunk_index), mask }
    }

    /// Iterates the chunk indices overlapping `area`'s bounding box within the layout's bounds.
    pub fn chunk_indices_in(self, area: GridArea) -> impl Iterator<Item = usize> + use<> {
        let chunks_x = self.chunks_x;
        area.bounding_box_within(self.bounds).into_iter().flat_map(move |bounding_box| {
            let Bounds { width, height } = bounding_box.imprint.into();
            let GridCoords { x: min_x, y: min_y } = bounding_box.origin.coords;
            let chunk_xs = (min_x as usize >> CHUNK_SHIFT)..=((min_x + width - 1) as usize >> CHUNK_SHIFT);
            let chunk_ys = (min_y as usize >> CHUNK_SHIFT)..=((min_y + height - 1) as usize >> CHUNK_SHIFT);
            chunk_ys.flat_map(move |chunk_y| chunk_xs.clone().map(move |chunk_x| chunk_y * chunks_x + chunk_x))
        })
    }

    /// Coordinates of the cell with the smallest `x` and `y` in `chunk_index`.
    fn chunk_origin(self, chunk_index: usize) -> GridCoords {
        GridCoords::new(
            ((chunk_index % self.chunks_x) << CHUNK_SHIFT) as i32,
            ((chunk_index / self.chunks_x) << CHUNK_SHIFT) as i32,
        )
    }
}

/// Iterates the [`GridCoords`] of set bits inside one 8×8 chunk mask.
pub struct ChunkMaskCoordsIter {
    origin: GridCoords,
    mask: u64,
}
impl Iterator for ChunkMaskCoordsIter {
    type Item = GridCoords;
    fn next(&mut self) -> Option<GridCoords> {
        if self.mask == 0 { return None; }
        let bit = self.mask.trailing_zeros() as usize;
        self.mask &= self.mask - 1;
        Some(self.origin.shifted(((bit & LOCAL_COORD_MASK) as i32, (bit >> CHUNK_SHIFT) as i32)))
    }
}

/// Dense 8×8 chunk bitmask grid tracking one boolean bit per in-bounds cell.
#[derive(Clone, Debug, Default)]
pub struct ChunkBitGrid {
    pub layout: ChunkLayout,
    chunks: Vec<u64>,
}
impl ChunkBitGrid {
    pub fn new(bounds: impl Into<Bounds>) -> Self {
        let layout = ChunkLayout::new(bounds);
        Self { chunks: vec![0; layout.chunk_count()], layout }
    }

    /// The 64-bit mask for `chunk_index`.
    pub fn chunk_mask(&self, chunk_index: usize) -> u64 { self.chunks[chunk_index] }

    /// Sets the bit for `coords`. Coordinates must be in bounds.
    pub fn set(&mut self, coords: GridCoords) {
        let (chunk_index, bit_mask) = self.layout.locate(coords);
        self.chunks[chunk_index] |= bit_mask;
    }

    /// Clears the bit for `coords`. Coordinates must be in bounds.
    pub fn clear(&mut self, coords: GridCoords) {
        let (chunk_index, bit_mask) = self.layout.locate(coords);
        self.chunks[chunk_index] &= !bit_mask;
    }

    /// Returns `true` if `coords` is in bounds and its bit is set.
    pub fn contains(&self, coords: GridCoords) -> bool {
        let Some((chunk_index, bit_mask)) = self.layout.locate_checked(coords) else { return false; };
        self.chunks[chunk_index] & bit_mask != 0
    }

    /// Clears all bits while keeping the allocation.
    pub fn reset(&mut self) {
        self.chunks.fill(0);
    }
}

#[cfg(test)]
mod tests {
    use game_core::prelude::{AltitudeLevel, GridImprint};

    use super::*;

    #[test]
    fn non_multiple_of_eight_dimensions_round_trip_every_cell() {
        let bounds = Bounds::new(20, 14);
        let layout = ChunkLayout::new(bounds);
        assert_eq!(layout.chunks_x, 3);
        assert_eq!(layout.chunks_y, 2);
        assert_eq!(layout.chunk_count(), 6);

        for coords in bounds.iter() {
            let (chunk_index, bit_mask) = layout.locate(coords);
            assert!(chunk_index < layout.chunk_count());
            assert_eq!(bit_mask.count_ones(), 1);
            assert_eq!(layout.coords(chunk_index, bit_mask.trailing_zeros()), coords);
        }
        assert!(layout.locate_checked(GridCoords::new(-1, 0)).is_none());
        assert!(layout.locate_checked(GridCoords::new(20, 0)).is_none());
        assert!(layout.locate_checked(GridCoords::new(0, 14)).is_none());
    }

    #[test]
    fn set_clear_and_mask_iteration() {
        let mut grid = ChunkBitGrid::new(Bounds::new(20, 14));
        let points = [
            GridCoords::new(0, 0),
            GridCoords::new(7, 7),
            GridCoords::new(8, 0),
            GridCoords::new(12, 6),
            GridCoords::new(19, 13),
        ];
        for coords in points {
            assert!(!grid.contains(coords));
            grid.set(coords);
            assert!(grid.contains(coords));
        }

        grid.clear(GridCoords::new(7, 7));
        assert!(!grid.contains(GridCoords::new(7, 7)));
        assert!(grid.contains(GridCoords::new(0, 0)));

        let layout = grid.layout;
        let mut collected: Vec<GridCoords> = (0..layout.chunk_count())
            .flat_map(|chunk_index| layout.iter_mask_coords(chunk_index, grid.chunk_mask(chunk_index)))
            .collect();
        collected.sort_by_key(|coords| (coords.y, coords.x));

        assert_eq!(collected, [
            GridCoords::new(0, 0),
            GridCoords::new(8, 0),
            GridCoords::new(12, 6),
            GridCoords::new(19, 13),
        ]);

        grid.reset();
        assert!(grid.chunks.iter().all(|&mask| mask == 0));
    }

    #[test]
    fn chunk_indices_in_clamps_and_handles_disjoint_areas() {
        let layout = ChunkLayout::new(Bounds::new(20, 14));

        // Disjoint areas yield nothing.
        let negative = GridArea::new(GridCoords::new(-5, -5).at(AltitudeLevel::OnGround), GridImprint::square(3));
        assert_eq!(layout.chunk_indices_in(negative).count(), 0);
        let past_edge = GridArea::new(GridCoords::new(20, 0).at(AltitudeLevel::OnGround), GridImprint::square(2));
        assert_eq!(layout.chunk_indices_in(past_edge).count(), 0);

        // Single cell at (12, 6) sits in chunk (1, 0) -> index 1.
        let single = GridArea::cell(GridCoords::new(12, 6).at(AltitudeLevel::OnGround));
        assert_eq!(layout.chunk_indices_in(single).collect::<Vec<_>>(), vec![1]);

        // Crosses chunk boundary (7..=9, 7..=9) -> chunks (0,0), (1,0), (0,1), (1,1) = [0, 1, 3, 4].
        let straddle = GridArea::new(GridCoords::new(7, 7).at(AltitudeLevel::OnGround), GridImprint::square(3));
        assert_eq!(layout.chunk_indices_in(straddle).collect::<Vec<_>>(), vec![0, 1, 3, 4]);

        // Partially out of bounds clamps to the covered in-bounds chunks.
        let overflow = GridArea::new(GridCoords::new(15, 10).at(AltitudeLevel::OnGround), GridImprint::square(10));
        assert_eq!(layout.chunk_indices_in(overflow).collect::<Vec<_>>(), vec![4, 5]);

        // Empty map layout never panics.
        let empty = ChunkLayout::new(Bounds::default());
        assert_eq!(empty.chunk_indices_in(single).count(), 0);
    }
}
