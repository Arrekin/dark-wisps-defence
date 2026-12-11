import bevy_sprite_render::mesh2d::vertex_output::VertexOutput;
import package::shaders::common::core::{CELL_SIZE, TAU};
import package::shaders::common::map_info::{grid_bounds, grid_contains, grid_index};
import package::shaders::grids::obstacles::LEVEL_ON_ELEVATION;

// Tower range overlay fragment shader.
//
// Each canvas renders one terrain layer (`altitude_index`):
// - Coverage and covered highlights draw on the canvas matching the highest layer reached in each cell.
// - Blocked highlight cells always draw on the top `LEVEL_ON_ELEVATION` canvas, above blocking terrain.
// - Outlines depend only on cell membership, not layer, so altitude steps draw no seam.
//
// Visual styles:
// - Cell/lane coverage draws dim dashed borders where neighboring coverage signatures differ.
// - Circular coverage draws dim dashed arcs from each cell's listed circle slots.
// - Highlighted ranges draw bright dashed outlines (including along map borders) over an inward-fading glow.
// - Highlighted blocked cells draw a distinct grey fill and outline.

// Field order and types must match `TowerRangeCell` in overlays_internal/src/tower_range.rs.
struct TowerRangeCell {
    // XOR of the entity indexes of towers whose cell or lane ranges cover this cell.
    signature: u32,
    // Number of cell and lane ranges covering this cell.
    cover_count: u32,
    // Offset of this cell's first entry in `circle_indexes`.
    circle_start: u32,
    // Number of circle slot indexes stored for this cell.
    circle_count: u32,
    // Layers reached here by cell/lane ranges or nearby circle outlines (bit = `LEVEL_*` index).
    layers: u32,
}

// Circular range geometry in world units; zeroed for free slots and non-circular reaches.
// Field order and types must match `TowerRangeCircle` in overlays_internal/src/tower_range.rs.
struct TowerRangeCircle {
    center: vec2<f32>,
    min_radius: f32,
    max_radius: f32,
}

// Highlighted reach state for one map cell.
// Field order and types must match `ReachHighlightCell` in overlays_internal/src/tower_range.rs.
struct ReachHighlightCell {
    // Layers covered by highlighted reaches in this cell (bit = `LEVEL_*` index).
    layers: u32,
    // Highest-priority `HIGHLIGHT_*` state in this cell.
    kind: u32,
}

// Values of `ReachHighlightCell::kind`.
const HIGHLIGHT_NONE: u32 = 0u;
// Terrain blocks a highlighted range in this cell.
const HIGHLIGHT_BLOCKED: u32 = 1u;
// Covered by a highlighted cell or lane range.
const HIGHLIGHT_COVERED: u32 = 2u;

@group(2) @binding(0) var<storage, read> cells: array<TowerRangeCell>;
@group(2) @binding(1) var<storage, read> circles: array<TowerRangeCircle>;
// Circle slot indexes grouped by cell, addressed by each cell's start offset and count.
@group(2) @binding(2) var<storage, read> circle_indexes: array<u32>;
// Terrain layer (`LEVEL_*` in grids/obstacles.wesl) rendered by this canvas.
@group(2) @binding(3) var<uniform> altitude_index: u32;
@group(2) @binding(4) var<storage, read> highlight_cells: array<ReachHighlightCell>;
// Circular contours for highlighted reaches; zeroed entries are ignored.
@group(2) @binding(5) var<storage, read> highlight_circles: array<TowerRangeCircle>;

// Rendering constants
// Outline width in cells. Must match `OUTLINE_RATIO` in overlays_internal/src/tower_range.rs.
const OUTLINE_RATIO: f32 = 2.0 / 16.0;
const ARC_WIDTH: f32 = OUTLINE_RATIO * CELL_SIZE; // World units

// Half-width of each dash gap, as a fraction of one cell edge.
const GAP_HALF: f32 = 0.070;

const BASE_COLOR: vec4<f32> = vec4<f32>(0.0, 0.0, 0.0, 0.0); // Transparent
const OUTLINE_COLOR: vec4<f32> = vec4<f32>(1.0, 1.0, 1.0, 0.03); // White, dim
const HIGHLIGHT_OUTLINE_COLOR: vec4<f32> = vec4<f32>(0.0, 1.0, 1.0, 0.9); // Bright cyan

// Blocked cells in a highlighted range.
const BLOCKED_OUTLINE_COLOR: vec4<f32> = vec4<f32>(0.6, 0.6, 0.6, 0.45); // Grey
const BLOCKED_FILL_COLOR: vec4<f32> = vec4<f32>(0.6, 0.6, 0.6, 0.06);

// Interior glow for highlighted ranges, fading inward from the boundary.
const GLOW_COLOR: vec3<f32> = vec3<f32>(0.0, 1.0, 1.0); // Cyan
const GLOW_EDGE_ALPHA: f32 = 0.12; // Just inside an edge
const GLOW_BASE_ALPHA: f32 = 0.025; // Away from the edges
const GLOW_FADE_CELLS: f32 = 1.5; // Distance over which the glow fades from edge to base
// Neighborhood radius for cell/lane boundary distance; must cover `GLOW_FADE_CELLS`.
const GLOW_SEARCH_CELLS: i32 = 2;

// Returns coverage at `coords`, clamping out-of-bounds reads to the nearest border cell so
// coverage draws no outline along the map border.
fn cell_at(coords: vec2<i32>) -> TowerRangeCell {
    let index = grid_index(clamp(coords, vec2<i32>(0), vec2<i32>(grid_bounds()) - 1));
    if index >= arrayLength(&cells) {
        return TowerRangeCell(0u, 0u, 0u, 0u, 0u);
    }
    return cells[index];
}

// Dash mask for a position along one cell edge, normalized to [0, 1].
// Gaps at 1/3 and 2/3 leave endpoints filled so adjacent edges join without breaks.
fn dash_on(along: f32) -> bool {
    let gap1 = abs(along - (1.0 / 3.0)) < GAP_HALF;
    let gap2 = abs(along - (2.0 / 3.0)) < GAP_HALF;
    return !(gap1 || gap2);
}

// Repeats the cell dash pattern around a ring, rounding the repeat count to close without a seam.
// Using the ring's radius keeps dashes aligned across the outline's width.
fn arc_dash_mask(to_pixel: vec2<f32>, radius: f32) -> bool {
    let cells_per_turn = round(TAU * radius / CELL_SIZE);
    return dash_on(fract(atan2(to_pixel.y, to_pixel.x) / TAU * cells_per_turn));
}

// Returns true if `world_position` lies on the dashed outer or inner ring outline of `circle`.
// Both outlines extend inward; `min_radius == 0` has no inner outline.
fn on_ring_edges(world_position: vec2<f32>, circle: TowerRangeCircle) -> bool {
    let to_pixel = world_position - circle.center;
    let distance = length(to_pixel);
    let on_max = distance <= circle.max_radius && distance >= circle.max_radius - ARC_WIDTH;
    let on_min = circle.min_radius > 0.0 && distance >= circle.min_radius && distance <= circle.min_radius + ARC_WIDTH;
    return (on_max && arc_dash_mask(to_pixel, circle.max_radius)) || (on_min && arc_dash_mask(to_pixel, circle.min_radius));
}

// Returns true if `world_position` lies on any circular coverage outline listed for `cell`.
fn on_circle_edge(cell: TowerRangeCell, world_position: vec2<f32>) -> bool {
    for (var entry = cell.circle_start; entry < cell.circle_start + cell.circle_count; entry++) {
        if on_ring_edges(world_position, circles[circle_indexes[entry]]) {
            return true;
        }
    }
    return false;
}

// Returns highlight state at `coords`, or `HIGHLIGHT_NONE` outside the map.
fn highlight_cell_at(coords: vec2<i32>) -> ReachHighlightCell {
    if !grid_contains(coords) {
        return ReachHighlightCell(0u, HIGHLIGHT_NONE);
    }
    let index = grid_index(coords);
    if index >= arrayLength(&highlight_cells) {
        return ReachHighlightCell(0u, HIGHLIGHT_NONE);
    }
    return highlight_cells[index];
}

// Returns true if `world_position` lies on any highlighted circle outline or on a covered map border dash.
fn on_highlight_circle_edge(world_position: vec2<f32>, on_border_dash: bool) -> bool {
    for (var entry = 0u; entry < arrayLength(&highlight_circles); entry++) {
        let circle = highlight_circles[entry];
        if on_ring_edges(world_position, circle) {
            return true;
        }
        let distance = length(world_position - circle.center);
        if on_border_dash && circle.min_radius <= distance && distance <= circle.max_radius {
            return true;
        }
    }
    return false;
}

// Distance in cells from `cell_position` to the nearest non-covered cell, capped by `GLOW_SEARCH_CELLS`.
fn highlight_cells_edge_distance(cell_position: vec2<f32>) -> f32 {
    let coords = vec2<i32>(floor(cell_position));
    var nearest = f32(GLOW_SEARCH_CELLS + 1);
    for (var dy = -GLOW_SEARCH_CELLS; dy <= GLOW_SEARCH_CELLS; dy++) {
        for (var dx = -GLOW_SEARCH_CELLS; dx <= GLOW_SEARCH_CELLS; dx++) {
            let neighbor = coords + vec2<i32>(dx, dy);
            if highlight_cell_at(neighbor).kind == HIGHLIGHT_COVERED {
                continue;
            }
            let corner = vec2<f32>(neighbor);
            let outside = max(corner - cell_position, cell_position - (corner + 1.0));
            nearest = min(nearest, length(max(outside, vec2<f32>(0.0))));
        }
    }
    return nearest;
}

// Signed distance in cells from `cell_position` inside `circle` to its nearest boundary
// (including map borders); negative outside the circle.
fn highlight_circle_edge_distance(cell_position: vec2<f32>, circle: TowerRangeCircle) -> f32 {
    let distance = length(cell_position * CELL_SIZE - circle.center);
    let to_max = circle.max_radius - distance;
    let to_min = select(to_max, distance - circle.min_radius, circle.min_radius > 0.0);
    let bounds = vec2<f32>(grid_bounds());
    let to_border = min(min(cell_position.x, cell_position.y), min(bounds.x - cell_position.x, bounds.y - cell_position.y));
    return min(min(to_max, to_min) / CELL_SIZE, to_border);
}

// Glow alpha at `edge_distance` cells inside a highlighted range.
fn glow_alpha(edge_distance: f32) -> f32 {
    let near_edge = 1.0 - clamp(edge_distance / GLOW_FADE_CELLS, 0.0, 1.0);
    return mix(GLOW_BASE_ALPHA, GLOW_EDGE_ALPHA, near_edge * near_edge);
}

// Computes interior highlight glow (strongest across overlapping highlights), or transparent outside.
// `covers_cell` indicates coverage by a highlighted cell or lane range.
fn highlight_glow(cell_position: vec2<f32>, covers_cell: bool) -> vec4<f32> {
    var alpha = 0.0;
    if covers_cell {
        alpha = glow_alpha(highlight_cells_edge_distance(cell_position));
    }
    for (var entry = 0u; entry < arrayLength(&highlight_circles); entry++) {
        let edge_distance = highlight_circle_edge_distance(cell_position, highlight_circles[entry]);
        if edge_distance >= 0.0 {
            alpha = max(alpha, glow_alpha(edge_distance));
        }
    }
    if alpha <= 0.0 {
        return BASE_COLOR;
    }
    return vec4<f32>(GLOW_COLOR, alpha);
}

// Composites `top` over `bottom` using straight (non-premultiplied) alpha.
fn over(top: vec4<f32>, bottom: vec4<f32>) -> vec4<f32> {
    let alpha = top.a + bottom.a * (1.0 - top.a);
    if alpha <= 0.0 {
        return BASE_COLOR;
    }
    return vec4<f32>((top.rgb * top.a + bottom.rgb * bottom.a * (1.0 - top.a)) / alpha, alpha);
}

// Chooses which cell draws a shared border when coverage signatures differ.
// The cell with more coverage draws it. Tied counts above one use the larger signature;
// two cells each covered by one range both draw, preserving each range's outline.
fn draws_signature_edge(cell: TowerRangeCell, neighbor: TowerRangeCell) -> bool {
    return cell.cover_count > 0u && cell.signature != neighbor.signature
        && (cell.cover_count > neighbor.cover_count
            || (cell.cover_count == neighbor.cover_count && (cell.cover_count == 1u || cell.signature > neighbor.signature)));
}

// Returns true if this canvas owns the highest reached layer in `layers`.
fn is_drawn_here(layers: u32) -> bool {
    return firstLeadingBit(layers) == altitude_index;
}

@fragment
fn fragment(mesh: VertexOutput) -> @location(0) vec4<f32> {
    let cell_position = mesh.uv * vec2<f32>(grid_bounds());
    let coords = vec2<i32>(floor(cell_position));
    let cell = cell_at(coords);
    let highlight = highlight_cell_at(coords);
    let draws_coverage = is_drawn_here(cell.layers);
    let draws_highlight = select(is_drawn_here(highlight.layers), altitude_index == LEVEL_ON_ELEVATION, highlight.kind == HIGHLIGHT_BLOCKED);
    if !draws_coverage && !draws_highlight {
        return BASE_COLOR;
    }
    let world_position = cell_position * CELL_SIZE;
    let highlight_kind = select(HIGHLIGHT_NONE, highlight.kind, draws_highlight);
    var glow = BASE_COLOR;
    if draws_highlight {
        glow = highlight_glow(cell_position, highlight_kind == HIGHLIGHT_COVERED);
    }
    if highlight_kind == HIGHLIGHT_BLOCKED {
        glow = over(glow, BLOCKED_FILL_COLOR);
    }

    // Identify outline bands and the neighboring cells they border.
    let position_in_cell = fract(cell_position);
    let is_right_band = position_in_cell.x >= (1.0 - OUTLINE_RATIO);
    let is_top_band = position_in_cell.y >= (1.0 - OUTLINE_RATIO);
    let in_vertical_band = position_in_cell.x <= OUTLINE_RATIO || is_right_band;
    let in_horizontal_band = position_in_cell.y <= OUTLINE_RATIO || is_top_band;
    let beside = coords + vec2<i32>(select(-1, 1, is_right_band), 0);
    let above_or_below = coords + vec2<i32>(0, select(-1, 1, is_top_band));
    let diagonal = vec2<i32>(beside.x, above_or_below.y);

    // Draw outlines along edges where coverage or highlight state differs from the neighbor.
    let on_vertical_dash = in_vertical_band && dash_on(position_in_cell.y);
    let on_horizontal_dash = in_horizontal_band && dash_on(position_in_cell.x);
    // Map border outlines extend inward to stay visible on the map canvas.
    let on_border_dash = (on_vertical_dash && !grid_contains(beside)) || (on_horizontal_dash && !grid_contains(above_or_below));
    var on_highlight_outline = (on_vertical_dash && highlight_cell_at(beside).kind != highlight_kind)
        || (on_horizontal_dash && highlight_cell_at(above_or_below).kind != highlight_kind);
    var on_coverage_outline = (on_vertical_dash && draws_signature_edge(cell, cell_at(beside)))
        || (on_horizontal_dash && draws_signature_edge(cell, cell_at(above_or_below)));
    // Fill corners where coverage differs diagonally, even if neither side drew an outline.
    if in_vertical_band && in_horizontal_band {
        on_highlight_outline = on_highlight_outline || highlight_cell_at(diagonal).kind != highlight_kind;
        on_coverage_outline = on_coverage_outline || draws_signature_edge(cell, cell_at(diagonal));
    }

    // Highlight outlines take priority over coverage outlines drawn on the same canvas.
    let on_covered_outline = highlight_kind == HIGHLIGHT_COVERED && on_highlight_outline;
    if on_covered_outline || (draws_highlight && on_highlight_circle_edge(world_position, on_border_dash)) {
        return over(HIGHLIGHT_OUTLINE_COLOR, glow);
    }
    if highlight_kind == HIGHLIGHT_BLOCKED && on_highlight_outline {
        return over(BLOCKED_OUTLINE_COLOR, glow);
    }
    if draws_coverage && (on_coverage_outline || on_circle_edge(cell, world_position)) {
        return over(OUTLINE_COLOR, glow);
    }
    return glow;
}
