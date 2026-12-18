use bevy::{ecs::system::SystemParam, prelude::*};

use almanach::prelude::Almanach;
use alteration::modifiers::prelude::MovementSpeed;
use buildings::prelude::Tower;
use game_core::{math::angle_difference, prelude::*};
use grids::{
    base::GridCell,
    placement::{BeginPlacing, GridPlacerChanged, PlaceResult, PlacementFeedback, PlacementObject, PlacementValidity, ReservedCoords, UiPlacementSession},
    prelude::GridPath,
};
use hud::prelude::FocusedMapObject;
use indexes::{energy_supply::EnergySupply, prelude::{ObstacleCell, ObstacleGrid}, reach_index::{ReachKind, SkipIndexingReach}};
use logging::prelude::*;
use overlays::{
    energy_supply::{EnergySupplyOverlayConfig, EnergySupplyOverlaySecondaryMode},
    tower_range::ReachHighlight,
};
use persistence::{prelude::*, rusqlite};
use resources::prelude::Stock;
use states::AdminMode;
use targeting::prelude::TargetLock;
use wisps::prelude::Wisp;

/// Attaches a building image to a UI node or world entity.
#[log_tags(Tag::Build)]
pub(crate) fn on_object_face_request_draw_building(
    trigger: On<ObjectFaceRequest>,
    mut commands: Commands,
    almanach: Res<Almanach>,
    grid_imprints: Query<&GridImprint>,
) {
    let ObjectFaceRequest { entity, object: MapObject::Building(building_type), surface, alpha } = *trigger else { return };
    let building_info = almanach.get_building_info(building_type);

    match surface {
        FaceSurface::Ui => {
            commands.entity(entity).insert(ImageNode::new(building_info.sprite.clone()).with_color(Color::WHITE.with_alpha(alpha)));
        }
        FaceSurface::World => {
            #[warn_dev("Building face requested in the world for {entity}, which has no GridImprint or no longer exists")]
            let Ok(grid_imprint) = grid_imprints.get(entity) else { return };
            commands.entity(entity).insert(Sprite {
                image: building_info.sprite.clone(),
                custom_size: Some(grid_imprint.world_size()),
                color: Color::WHITE.with_alpha(alpha),
                ..default()
            });
        }
    }
}

/// Initializes [`GridArea`] on a building placement session at `trigger.origin` using the
/// building's Almanach imprint. On a [`UiPlacementSession`], also attaches a highlighted baseline
/// reach preview when the building has an attack range.
pub(crate) fn on_begin_placing_set_up_building_placement_session(
    trigger: On<BeginPlacing>,
    mut commands: Commands,
    almanach: Res<Almanach>,
    placement_sessions: Query<(&PlacementObject, Has<UiPlacementSession>)>,
) {
    let Ok((&PlacementObject(MapObject::Building(building_type)), is_ui_placement_session)) = placement_sessions.get(trigger.placement_session) else { return };
    let building_info = almanach.get_building_info(building_type);
    commands.entity(trigger.placement_session).insert(GridArea::new(trigger.origin, building_info.grid_imprint));
    if is_ui_placement_session && let Some(reach_source) = building_info.reach_source() {
        commands.entity(trigger.placement_session).insert((reach_source, ReachKind::Tower, SkipIndexingReach, ReachHighlight));
    }
}

/// Highlights energy suppliers covering the target area when placing a non-supplier consumer.
pub(crate) fn on_grid_placer_changed_highlight_area_suppliers(
    _trigger: On<GridPlacerChanged>,
    mut overlay_config: ResMut<EnergySupplyOverlayConfig>,
    ui_placement_session: Single<(&PlacementObject, &GridArea), With<UiPlacementSession>>,
) {
    let (&PlacementObject(MapObject::Building(building_type)), &area) = *ui_placement_session else { return };
    if !building_type.is_energy_consumer() || building_type.is_energy_supplier() { return; }
    overlay_config.secondary_mode = Some(EnergySupplyOverlaySecondaryMode::HighlightAreaSuppliers { area });
}

pub(crate) fn on_add_focused_map_object_highlight_tower_reach(
    trigger: On<Add<FocusedMapObject>>,
    mut commands: Commands,
    towers: Query<(), With<Tower>>,
) {
    if !towers.contains(trigger.entity) { return; }
    commands.entity(trigger.entity).insert(ReachHighlight);
}

pub(crate) fn on_remove_focused_map_object_clear_tower_reach_highlight(
    trigger: On<Remove<FocusedMapObject>>,
    mut commands: Commands,
) {
    commands.entity(trigger.entity).try_remove::<ReachHighlight>();
}

/// Shared ground, power, and cost checks for building placement.
///
/// Valid sites can be claimed by paying the cost and reserving their cells. Missing power is
/// reported in feedback but does not prevent placement.
#[derive(SystemParam)]
pub(crate) struct BuildingPlacementRules<'w, 's> {
    pub(crate) commands: Commands<'w, 's>,
    pub(crate) almanach: Res<'w, Almanach>,
    pub(crate) obstacle_grid: Res<'w, ObstacleGrid>,
    pub(crate) energy_supply: Res<'w, EnergySupply>,
    pub(crate) reserved_coords: ResMut<'w, ReservedCoords>,
    stock: ResMut<'w, Stock>,
    admin_mode: Res<'w, State<AdminMode>>,
}

impl BuildingPlacementRules<'_, '_> {
    /// Checks ground, reservations, power, and affordability for `building_type` at `area`.
    /// A valid site without power is reported as `ValidUnpowered`.
    pub(crate) fn feedback(&self, building_type: BuildingType, area: GridArea) -> PlacementFeedback {
        self.with_cost_check(self.with_power_check(self.placeable_ground_feedback(area), area), building_type)
    }

    /// Requires unreserved, placeable ground throughout `area`.
    pub(crate) fn placeable_ground_feedback(&self, area: GridArea) -> PlacementFeedback {
        PlacementFeedback::every_cell(area, &self.reserved_coords, |coords| {
            self.obstacle_grid.get(coords).is_some_and(ObstacleCell::is_placeable_ground)
        })
    }

    /// Changes `Valid` to `ValidUnpowered` when `area` has no power.
    pub(crate) fn with_power_check(&self, feedback: PlacementFeedback, area: GridArea) -> PlacementFeedback {
        if feedback.validity == PlacementValidity::Valid && !self.energy_supply.grid.is_area_powered(area) {
            return feedback.with_validity(PlacementValidity::ValidUnpowered);
        }
        feedback
    }

    /// Sets affordability from the building's Almanach cost and current stock.
    /// Admin placement is always affordable.
    pub(crate) fn with_cost_check(&self, feedback: PlacementFeedback, building_type: BuildingType) -> PlacementFeedback {
        let cost = &self.almanach.get_building_info(building_type).cost;
        feedback.with_affordability(self.admin_mode.get().is_enabled() || self.stock.has_all(cost))
    }

    /// Validates `validity`, deducts the building's cost (unless in [`AdminMode`]), reserves
    /// `area`, and spawns the builder returned by `make_builder(area.origin)`.
    ///
    /// Returns `Err` without charging or reserving if `validity` is [`PlacementValidity::Invalid`]
    /// or stock is insufficient.
    #[log_tags(Tag::Build)]
    pub(crate) fn claim<B: Bundle>(
        &mut self,
        building_type: BuildingType,
        area: GridArea,
        validity: PlacementValidity,
        make_builder: impl FnOnce(GridPosition) -> B,
    ) -> Result<(), PlaceResult> {
        let building_info = self.almanach.get_building_info(building_type);

        #[info_player("'{}' cannot be placed at {}", building_info.name, area.origin)]
        if validity == PlacementValidity::Invalid { return Err(PlaceResult::Invalid); }
        #[info_player("Not enough resources")]
        if !self.admin_mode.get().is_enabled() && !self.stock.try_remove_all(&building_info.cost) { return Err(PlaceResult::CannotAfford); }

        #[info_player("'{}' placed at {}", building_info.name, area.origin)]
        self.reserved_coords.reserve(area);
        self.commands.spawn(make_builder(area.origin));
        Ok(())
    }

    /// Validates `building_type` at `area` using [`Self::feedback`] and claims the site.
    pub(crate) fn place<B: Bundle>(&mut self, building_type: BuildingType, area: GridArea, make_builder: impl FnOnce(GridPosition) -> B) -> Result<(), PlaceResult> {
        let validity = self.feedback(building_type, area).validity;
        self.claim(building_type, area, validity, make_builder)
    }

    /// Updates [`PlacementFeedback`] for buildings that use the shared placement rules (towers,
    /// exploration center, and forge).
    pub(crate) fn update_feedback(
        mut rules: BuildingPlacementRules,
        ui_placement_session: Single<(Entity, &PlacementObject, &GridArea), With<UiPlacementSession>>,
    ) {
        let (ui_placement_session_entity, &PlacementObject(MapObject::Building(building_type)), &area) = *ui_placement_session else { return };
        let (BuildingType::Tower(_) | BuildingType::ExplorationCenter | BuildingType::Forge) = building_type else { return };
        let feedback = rules.feedback(building_type, area);
        rules.commands.entity(ui_placement_session_entity).insert_if_neq(feedback);
    }
}

/// Default observer for `TechnicalStateChanged`. Buildings that want default
/// "powered && !disabled → operational" behavior attach this. Buildings with
/// custom needs attach their own observer instead.
#[log_tags(Tag::Build)]
pub(crate) fn on_technical_state_changed_recompute_operational(
    trigger: On<TechnicalStateChanged>,
    mut commands: Commands,
    state: Query<(Has<IsPowered>, Has<DisabledByPlayer>, Has<IsOperational>)>,
) {
    let Ok((has_power, is_disabled, has_is_operational)) = state.get(trigger.entity) else { return; };
    let should_be_operational = has_power && !is_disabled;
    if should_be_operational != has_is_operational {
        if should_be_operational {
            #[debug_dev("Building {} became operational", trigger.entity)]
            commands.entity(trigger.entity).insert(IsOperational);
        } else {
            #[debug_dev("Building {} stopped being operational (powered: {has_power}, disabled: {is_disabled})", trigger.entity)]
            commands.entity(trigger.entity).remove::<IsOperational>();
        }
    }
}

/// Rotates tower turrets and syncs their sprites. Runs after targeting.
#[derive(SystemSet, Clone, Copy, Eq, PartialEq, Hash, Debug)]
pub(crate) struct TowerAimSystems;

/// Rotates a tower's [`TowerTopRotation`] toward its locked entity at `TurnSpeed`.
#[derive(Component, Default)]
#[require(TargetLock)]
pub(crate) struct SmoothTurret;

/// Freezes a [`SmoothTurret`] without changing its [`TargetLock`].
#[derive(Component, Default)]
pub(crate) struct TurretHold;

/// Target-leading helper for lobbed projectiles.
#[derive(SystemParam)]
pub(crate) struct PredictiveAim<'w, 's> {
    obstacle_grid: Res<'w, ObstacleGrid>,
    wisps: Query<'w, 's, (&'static GridPath, &'static GridArea, &'static MovementSpeed), With<Wisp>>,
}
impl PredictiveAim<'_, '_> {
    /// Returns the cell one step ahead of `wisp` on its path, stopping before the first building on it.
    pub(crate) fn next_cell(&self, wisp: Entity) -> Option<GridCoords> {
        let (grid_path, area, _) = self.wisps.get(wisp).ok()?;
        Some(self.cells_ahead(grid_path, area, 1))
    }

    /// Returns the cell `wisp` is expected to be in after `seconds` of following its path at its
    /// current [`MovementSpeed`], stopping before the first building on it.
    pub(crate) fn cell_after(&self, wisp: Entity, seconds: f32) -> Option<GridCoords> {
        let (grid_path, area, speed) = self.wisps.get(wisp).ok()?;
        Some(self.cells_ahead(grid_path, area, (speed.get() * seconds / CELL_SIZE).round() as usize))
    }

    /// Returns the cell `count` steps along `grid_path` from the wisp's current cell, stopping before
    /// the first building on it.
    fn cells_ahead(&self, grid_path: &GridPath, area: &GridArea, count: usize) -> GridCoords {
        let reached = grid_path.path.iter().copied()
            // The path still lists the cell a wisp has entered until it reaches the cell's center.
            .skip_while(|&step| step == area.origin)
            .take_while(|&step| !self.is_building(step))
            .take(count)
            .last();
        reached.unwrap_or(area.origin).coords
    }

    fn is_building(&self, position: GridPosition) -> bool {
        self.obstacle_grid.get(position.coords).is_some_and(|cell| cell.at(position.level).is_building())
    }
}

/// Rotating top sprite of a tower. Displays the tower's `TowerTopRotation`.
#[derive(Component)]
#[relationship(relationship_target = TowerTop)]
#[require(ZDepth::TowerTop, DrawLevel::OnGround)]
pub(crate) struct TowerTopOf(pub Entity);

#[derive(Component)]
#[relationship_target(relationship = TowerTopOf, linked_spawn)]
pub(crate) struct TowerTop(Entity);
impl TowerTop {
    pub fn top(&self) -> Entity {
        self.0
    }
}

#[derive(Component)]
pub(crate) struct TowerTopRotation {
    /// Radians.
    pub current_angle: f32,
}
impl TowerTopRotation {
    /// Angle within which the top counts as facing a direction, in radians.
    const FACING_TOLERANCE: f32 = std::f32::consts::PI / 72.;

    /// Signed shortest rotation from the current facing to `direction`, in radians.
    pub fn angle_to(&self, direction: Vec2) -> f32 {
        angle_difference(direction.to_angle(), self.current_angle)
    }
    /// Whether the top faces `direction` within [`Self::FACING_TOLERANCE`].
    pub fn is_facing(&self, direction: Vec2) -> bool {
        self.angle_to(direction).abs() <= Self::FACING_TOLERANCE
    }
}

#[derive(EntityEvent)]
pub(crate) struct BuildingDestroyRequest(pub Entity);

pub(crate) trait SaveTowerExtension {
    /// Writes how far into its reload the tower is to the shared `tower_shooting_timers` table.
    fn save_shooting_elapsed(&self, entity_id: u32, elapsed: f32) -> rusqlite::Result<()>;
    /// Writes the turret angle to the shared `tower_top_rotations` table.
    fn save_top_angle(&self, entity_id: u32, angle: f32) -> rusqlite::Result<()>;
}
impl SaveTowerExtension for SaveContext<'_> {
    fn save_shooting_elapsed(&self, entity_id: u32, elapsed: f32) -> rusqlite::Result<()> {
        self.tx.prepare_cached("INSERT OR REPLACE INTO tower_shooting_timers (entity_id, elapsed) VALUES (?1, ?2)")?.execute(rusqlite::params![entity_id, elapsed])?;
        Ok(())
    }
    fn save_top_angle(&self, entity_id: u32, angle: f32) -> rusqlite::Result<()> {
        self.tx.prepare_cached("INSERT OR REPLACE INTO tower_top_rotations (entity_id, angle) VALUES (?1, ?2)")?.execute(rusqlite::params![entity_id, angle])?;
        Ok(())
    }
}

pub(crate) trait LoadTowerExtension {
    fn shooting_elapsed(&self, old_id: u32) -> LoadResult<f32>;
    fn top_angle(&self, old_id: u32) -> LoadResult<f32>;
}
impl LoadTowerExtension for LoadContext<'_> {
    fn shooting_elapsed(&self, old_id: u32) -> LoadResult<f32> {
        self.conn.prepare_cached("SELECT elapsed FROM tower_shooting_timers WHERE entity_id = ?1")
            .and_then(|mut statement| statement.query_row([old_id], |row| row.get(0)))
            .map_err(LoadError::table_read("tower_shooting_timers"))
    }
    fn top_angle(&self, old_id: u32) -> LoadResult<f32> {
        self.conn.prepare_cached("SELECT angle FROM tower_top_rotations WHERE entity_id = ?1")
            .and_then(|mut statement| statement.query_row([old_id], |row| row.get(0)))
            .map_err(LoadError::table_read("tower_top_rotations"))
    }
}

#[cfg(test)]
mod tests {
    use bevy::ecs::system::RunSystemOnce;

    use super::*;

    #[test]
    fn aim_ahead_counts_cells_from_the_current_one_and_stops_before_buildings() {
        let on_ground = |x, y| GridCoords::new(x, y).at(AltitudeLevel::OnGround);
        let mut world = World::new();
        let mut obstacle_grid = ObstacleGrid::new_with_size(Bounds::new(20, 20));
        obstacle_grid.imprint_building(GridArea::cell(on_ground(6, 4)), world.spawn_empty().id(), BuildingType::EnergyRelay);
        world.insert_resource(obstacle_grid);

        let area = GridArea::cell(on_ground(2, 2));
        let mut spawn_wisp = |path: &[GridPosition]| world.spawn((
            Wisp,
            area,
            MovementSpeed::new(CELL_SIZE),
            GridPath { path: path.iter().copied().collect(), ..default() },
        )).id();
        let walking = spawn_wisp(&[on_ground(3, 2), on_ground(4, 3), on_ground(5, 4), on_ground(6, 4)]);
        let entering_its_cell = spawn_wisp(&[on_ground(2, 2), on_ground(3, 2), on_ground(4, 3)]);
        let stranded = spawn_wisp(&[]);

        world.run_system_once(move |predictive_aim: PredictiveAim| {
            let cell_after = |wisp, seconds| predictive_aim.cell_after(wisp, seconds).expect("the wisp exists");
            assert_eq!(cell_after(walking, 0.4), GridCoords::new(2, 2));
            assert_eq!(cell_after(walking, 1.), GridCoords::new(3, 2));
            assert_eq!(cell_after(walking, 2.), GridCoords::new(4, 3));
            assert_eq!(cell_after(walking, 10.), GridCoords::new(5, 4), "the wisp stops next to the building");
            assert_eq!(cell_after(entering_its_cell, 1.), GridCoords::new(3, 2));
            assert_eq!(cell_after(stranded, 10.), GridCoords::new(2, 2));

            let next_cell = |wisp| predictive_aim.next_cell(wisp).expect("the wisp exists");
            assert_eq!(next_cell(walking), GridCoords::new(3, 2));
            assert_eq!(next_cell(entering_its_cell), GridCoords::new(3, 2));
            assert_eq!(next_cell(stranded), GridCoords::new(2, 2));
        }).unwrap();
    }
}
