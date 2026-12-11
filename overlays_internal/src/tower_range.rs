//! # Tower Range Overlay
//!
//! Uploads tower coverage from [`ReachIndex`] and highlighted [`Reach`] components (those marked
//! with [`ReachHighlight`]) to GPU storage buffers for `tower_range_map.wesl`.
//!
//! ## Architecture
//! - **Separate buffers:** Coverage and highlights refresh independently—coverage when
//!   `ReachIndex::version_of(ReachKind::Tower)` advances, highlights when [`ReachHighlight`] is
//!   added/removed or a highlighted entity's [`Reach`] changes.
//! - **Per-level canvases:** One [`MapCanvasBundle`] per terrain [`AltitudeLevel`], all sharing
//!   the same storage buffers. Each cell renders only on the canvas of the highest terrain layer
//!   reached there (for coverage, circles only contribute in cells near their boundary; for
//!   highlights, blocked cells render on the top `OnElevation` canvas so they appear above
//!   obstacles). Outlines depend only on cell coverage, not level, so stepping across altitudes
//!   draws no seam.
//! - **Circular reaches:** Rendered from their [`ReachContour::Ring`] boundary only; interior
//!   terrain cutouts inside a circular reach are not outlined.

use bevy::{
    asset::AssetEventSystems,
    camera::visibility::VisibilitySystems,
    input::common_conditions::input_just_released,
    prelude::*,
    reflect::TypePath,
    render::{
        render_resource::AsBindGroup,
        storage::ShaderBuffer,
    },
    shader::ShaderRef,
    sprite_render::{AlphaMode2d, Material2d, Material2dPlugin},
};

use game_core::{prelude::{AltitudeLevel, DrawLevel, GridCoords, MapInfo, ZDepth}, request_flag::RequestFlag};
use grids::prelude::GridVersion;
use indexes::{reach::{Reach, ReachChanged, ReachContour, ReachLayerMask}, reach_index::{ReachIndex, ReachKind, ReachKinds}};
use overlays::tower_range::{ReachHighlight, TowerRangeOverlayConfig};
use states::prelude::MapLoadingStage;
use visuals::{canvas::MapCanvasBundle, specialize_with_shared_gpu};

pub(crate) struct TowerRangeOverlayPlugin;
impl Plugin for TowerRangeOverlayPlugin {
    fn build(&self, app: &mut App) {
        app
            .add_plugins(Material2dPlugin::<TowerRangeMaterial>::default())
            .init_resource::<TowerRangeOverlayConfig>()
            .init_resource::<RequestFlag<ReachHighlightRefresh>>()
            .add_systems(OnEnter(MapLoadingStage::LoadResources), TowerRangeOverlay::create)
            .add_systems(Update, (|mut config: ResMut<TowerRangeOverlayConfig>| { config.is_overlay_globally_enabled ^= true; }).run_if(input_just_released(KeyCode::Digit8)))
            .add_systems(PostUpdate, (
                update_visibility.before(VisibilitySystems::VisibilityPropagate),
                (
                    refresh_coverage,
                    refresh_highlights.run_if(RequestFlag::<ReachHighlightRefresh>::is_requested),
                ).run_if(is_overlay_shown).before(AssetEventSystems),
            ))
            .add_observer(on_add_reach_highlight_request_highlight_refresh)
            .add_observer(on_remove_reach_highlight_request_highlight_refresh)
            .add_observer(on_reach_changed_request_highlight_refresh);
    }
}

/// Outline width in cells, used as the margin when finding circle edges.
/// Must match `OUTLINE_RATIO` in `assets/shaders/overlays/tower_range_map.wesl`.
const OUTLINE_RATIO: f32 = 2.0 / 16.0;

/// Flag marker requesting a refresh of the highlight storage buffers.
struct ReachHighlightRefresh;

fn on_add_reach_highlight_request_highlight_refresh(
    _trigger: On<Add<ReachHighlight>>,
    mut highlight_refresh_requested: ResMut<RequestFlag<ReachHighlightRefresh>>,
) {
    highlight_refresh_requested.request();
}

fn on_remove_reach_highlight_request_highlight_refresh(
    _trigger: On<Remove<ReachHighlight>>,
    mut highlight_refresh_requested: ResMut<RequestFlag<ReachHighlightRefresh>>,
) {
    highlight_refresh_requested.request();
}

fn on_reach_changed_request_highlight_refresh(
    trigger: On<ReachChanged>,
    mut highlight_refresh_requested: ResMut<RequestFlag<ReachHighlightRefresh>>,
    highlighted: Query<(), With<ReachHighlight>>,
) {
    if highlighted.contains(trigger.entity) { highlight_refresh_requested.request(); }
}

/// Returns `true` when the overlay is globally enabled or any entity is highlighted.
fn is_overlay_shown(
    overlay_config: Res<TowerRangeOverlayConfig>,
    highlighted: Query<(), With<ReachHighlight>>,
) -> bool {
    overlay_config.is_overlay_globally_enabled || !highlighted.is_empty()
}

fn update_visibility(
    overlay_config: Res<TowerRangeOverlayConfig>,
    mut visibility: Single<&mut Visibility, With<TowerRangeOverlay>>,
    highlighted: Query<(), With<ReachHighlight>>,
) {
    visibility.set_if_neq(if is_overlay_shown(overlay_config, highlighted) { Visibility::Inherited } else { Visibility::Hidden });
}

#[derive(Asset, AsBindGroup, TypePath, Debug, Clone, Default)]
struct TowerRangeMaterial {
    #[storage(0, read_only)]
    cells: Handle<ShaderBuffer>,
    /// Circle geometry indexed by `ReachSlot` index.
    #[storage(1, read_only)]
    circles: Handle<ShaderBuffer>,
    /// Circle slot indexes grouped by cell, addressed by each cell's start offset and count.
    #[storage(2, read_only)]
    circle_indexes: Handle<ShaderBuffer>,
    /// Terrain layer rendered by this canvas ([`AltitudeLevel::three_layer_index_gpu`]).
    #[uniform(3)]
    altitude_index: u32,
    /// One [`ReachHighlightCell`] per map cell.
    #[storage(4, read_only)]
    highlight_cells: Handle<ShaderBuffer>,
    /// Circular contours for highlighted reaches; zeroed entries are ignored by the shader.
    #[storage(5, read_only)]
    highlight_circles: Handle<ShaderBuffer>,
}
impl Material2d for TowerRangeMaterial {
    fn fragment_shader() -> ShaderRef {
        "shaders/overlays/tower_range_map.wesl".into()
    }

    fn alpha_mode(&self) -> AlphaMode2d {
        AlphaMode2d::Blend
    }

    specialize_with_shared_gpu!();
}

/// Root entity owning shared shader buffers and overlay visibility; children are per-level canvases.
#[derive(Component)]
struct TowerRangeOverlay {
    /// Template material whose buffer handles are shared by all per-level canvases.
    template: TowerRangeMaterial,
    /// Last `ReachKind::Tower` index version uploaded to the coverage buffers.
    shown_version: Option<GridVersion>,
}
impl TowerRangeOverlay {
    fn create(
        mut commands: Commands,
        map_info: Res<MapInfo>,
        mut materials: ResMut<Assets<TowerRangeMaterial>>,
        mut buffers: ResMut<Assets<ShaderBuffer>>,
        mut highlight_refresh_requested: ResMut<RequestFlag<ReachHighlightRefresh>>,
    ) {
        highlight_refresh_requested.request();
        commands.despawn_all::<With<TowerRangeOverlay>>();

        // Bind an initialized buffer on the material's spawn frame.
        let template = TowerRangeMaterial {
            cells: buffers.add(ShaderBuffer::from(vec![TowerRangeCell::default(); map_info.grid_bounds.area()])),
            // Storage buffers cannot be empty, so these start with one unused row.
            circles: buffers.add(ShaderBuffer::from(vec![TowerRangeCircle::default()])),
            circle_indexes: buffers.add(ShaderBuffer::from(vec![0u32])),
            highlight_cells: buffers.add(ShaderBuffer::from(vec![ReachHighlightCell::default(); map_info.grid_bounds.area()])),
            highlight_circles: buffers.add(ShaderBuffer::from(vec![TowerRangeCircle::default()])),
            ..default()
        };
        commands.spawn((
            TowerRangeOverlay { template: template.clone(), shown_version: None },
            Transform::default(),
            Visibility::Hidden,
        )).with_children(|overlay| {
            for level in AltitudeLevel::THREE_LAYERS {
                let material = materials.add(TowerRangeMaterial { altitude_index: level.three_layer_index_gpu(), ..template.clone() });
                overlay.spawn((MapCanvasBundle::new(material, &map_info), TowerRangeOverlayCanvas, DrawLevel::from(level)));
            }
        });
    }
}

/// Per-level canvas child of [`TowerRangeOverlay`].
#[derive(Component)]
#[require(ZDepth::OverlayTowerRange)]
struct TowerRangeOverlayCanvas;

fn refresh_coverage(
    mut buffers: ResMut<Assets<ShaderBuffer>>,
    reach_index: Res<ReachIndex>,
    mut overlay: Single<&mut TowerRangeOverlay>,
    mut circle_indexes: Local<Vec<u32>>,
) {
    let version = reach_index.version_of(ReachKind::Tower);
    if overlay.shown_version.replace(version) == Some(version) { return; }

    circle_indexes.clear();
    if let Some(mut cells) = buffers.get_mut(&overlay.template.cells) {
        let bounds = reach_index.bounds();
        cells.clear();
        cells.extend(std::iter::repeat_n(TowerRangeCell::default(), bounds.area()));
        let Some(table) = cells.cast_slice_mut::<TowerRangeCell>() else { return; };
        for coords in reach_index.reached_cells(ReachKinds::TOWER) {
            table[bounds.index(coords)] = TowerRangeCell::new(&reach_index, coords, &mut circle_indexes);
        }
    }
    if let Some(mut circles) = buffers.get_mut(&overlay.template.circles) {
        circles.clear();
        circles.extend(
            reach_index.slots().iter()
                .map(|slot| slot.as_ref().and_then(|reach| TowerRangeCircle::new(reach.contour)).unwrap_or_default())
                // Storage buffers cannot be empty.
                .chain(std::iter::once(TowerRangeCircle::default())),
        );
    }
    if let Some(mut buffer) = buffers.get_mut(&overlay.template.circle_indexes) {
        // Storage buffers cannot be empty.
        if circle_indexes.is_empty() { circle_indexes.push(0); }
        buffer.clear();
        buffer.extend_from_slice(&circle_indexes);
    }
}

fn refresh_highlights(
    mut buffers: ResMut<Assets<ShaderBuffer>>,
    mut highlight_refresh_requested: ResMut<RequestFlag<ReachHighlightRefresh>>,
    map_info: Res<MapInfo>,
    overlay: Single<&TowerRangeOverlay>,
    highlighted_reaches: Query<&Reach, With<ReachHighlight>>,
) {
    highlight_refresh_requested.clear();
    let bounds = map_info.grid_bounds;
    if let Some(mut highlight_cells) = buffers.get_mut(&overlay.template.highlight_cells) {
        highlight_cells.clear();
        highlight_cells.extend(std::iter::repeat_n(ReachHighlightCell::default(), bounds.area()));
        let Some(table) = highlight_cells.cast_slice_mut::<ReachHighlightCell>() else { return; };
        for reach in highlighted_reaches.iter() {
            for (coords, cell) in reach.iter_in_reach() {
                let Some(index) = bounds.index_checked(coords) else { continue; };
                table[index].layers |= u32::from(cell.layers.bits());
                if reach.contour == ReachContour::Cells { table[index].kind = ReachHighlightCell::COVERED; }
            }
            for coords in reach.iter_blocked() {
                let Some(index) = bounds.index_checked(coords) else { continue; };
                table[index].kind = table[index].kind.max(ReachHighlightCell::BLOCKED);
            }
        }
    }
    if let Some(mut highlight_circles) = buffers.get_mut(&overlay.template.highlight_circles) {
        highlight_circles.clear();
        // Leading zeroed entry guarantees a non-empty storage buffer.
        highlight_circles.extend(std::iter::once(TowerRangeCircle::default()).chain(highlighted_reaches.iter().filter_map(|reach| TowerRangeCircle::new(reach.contour))));
    }
}

/// Cell coverage and circle list offsets for the GPU.
/// Field order and types must match `TowerRangeCell` in `assets/shaders/overlays/tower_range_map.wesl`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable, Default)]
struct TowerRangeCell {
    /// XOR of the entity indexes of towers whose cell or lane ranges cover this cell.
    signature: u32,
    /// Number of cell and lane ranges covering this cell.
    cover_count: u32,
    /// Offset of this cell's first entry in the circle indexes buffer.
    circle_start: u32,
    /// Number of circle slot indexes stored for this cell.
    circle_count: u32,
    /// [`ReachLayerMask::bits`] of layers reached here by cell/lane ranges or by circles whose
    /// outline nears this cell.
    layers: u32,
}
impl TowerRangeCell {
    /// Aggregates tower coverage for `coords` and appends nearby circle slot indices to
    /// `circle_indexes`.
    fn new(index: &ReachIndex, coords: GridCoords, circle_indexes: &mut Vec<u32>) -> Self {
        let mut cell = Self { circle_start: circle_indexes.len() as u32, ..default() };
        let mut reached = ReachLayerMask::NONE;
        for (reach, layers) in index.listed_at(coords, ReachKinds::TOWER) {
            match reach.contour {
                ReachContour::Cells => {
                    reached |= layers;
                    cell.signature ^= reach.entity.index_u32();
                    cell.cover_count += 1;
                }
                ReachContour::Ring { .. } => {
                    if reach.contour.crosses_cell(coords, OUTLINE_RATIO) {
                        reached |= layers;
                        circle_indexes.push(reach.slot.index);
                    }
                }
            }
        }
        cell.layers = reached.bits().into();
        cell.circle_count = circle_indexes.len() as u32 - cell.circle_start;
        cell
    }
}

/// Circular range geometry in world units; zeroed for free slots and non-circular reaches.
/// Field order and types must match `TowerRangeCircle` in `assets/shaders/overlays/tower_range_map.wesl`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable, Default)]
struct TowerRangeCircle {
    center: Vec2,
    min_radius: f32,
    max_radius: f32,
}
impl TowerRangeCircle {
    /// Extracts circle geometry from a `Ring` contour, or returns `None` for `Cells`.
    fn new(contour: ReachContour) -> Option<Self> {
        match contour {
            ReachContour::Cells => None,
            ReachContour::Ring { center, min_radius, max_radius } => Some(Self { center, min_radius, max_radius }),
        }
    }
}

/// Highlighted reach state for a single map cell.
/// Field order and types must match `ReachHighlightCell` in `assets/shaders/overlays/tower_range_map.wesl`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable, Default)]
struct ReachHighlightCell {
    /// [`ReachLayerMask::bits`] of layers covered by highlighted reaches in this cell.
    layers: u32,
    /// Highest-priority highlight state in this cell: `0` (none), [`Self::BLOCKED`], or [`Self::COVERED`].
    kind: u32,
}
impl ReachHighlightCell {
    /// Terrain blocks a highlighted reach in this cell.
    const BLOCKED: u32 = 1;
    /// Covered by a highlighted reach with a [`ReachContour::Cells`] contour.
    const COVERED: u32 = 2;
}
