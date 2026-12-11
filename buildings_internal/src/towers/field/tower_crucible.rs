//! # Crucible Tower
//!
//! The Field tower's fire evolution: a dome of heat. It generates a `CrucibleField`, which shares
//! space with every other field.

use bevy::prelude::*;

use almanach::{AttackRangeInfo, BuildingInfo, prelude::*};
use alteration::{
    effects::prelude::*,
    modifiers::prelude::*,
};
use buildings::prelude::*;
use fields::{
    field::GeneratedField,
    prelude::*,
};
use game_core::prelude::*;
use grids::placement::{PlaceRequest, PlaceResult, PlacementObject, PlacementSession};
use hud::prelude::{IndicatorDisplay, IndicatorType, Indicators};
use indexes::reach::{ReachRule, ReachShape};
use logging::prelude::*;
use persistence::prelude::*;
use resources::prelude::*;
use shards::prelude::*;
use states::prelude::*;

use crate::common::*;

pub(crate) struct TowerCruciblePlugin;
impl Plugin for TowerCruciblePlugin {
    fn build(&self, app: &mut App) {
        let almanach_info = BuilderTowerCrucible::almanach_info(app.world().resource::<AssetServer>());
        app
            .add_observer(BuilderTowerCrucible::on_builder_add_spawn_tower_crucible)
            .add_observer(on_tower_crucible_place_request_do_so)
            .add_systems(CollectSave, collect_tower_crucibles)
            .register_loader(MapLoadingStage::SpawnMapElements, "tower_crucibles", load_tower_crucibles)
            .register_building(BuildingType::Tower(TowerType::Crucible), almanach_info);
    }
}

// Field size
/// Radius in cells. The half-cell fraction aligns the rim with cell borders along the grid axes.
const FIELD_RANGE_CELLS: f32 = 7.5;

#[derive(Component, SSS)]
pub(crate) struct BuilderTowerCrucible {
    pub grid_position: GridPosition,
    /// Custom integrity points, or `None` to use the fresh-spawn baseline.
    pub integrity_points: Option<IntegrityPoints>,
    /// Set when the player disabled this building. `None` on fresh spawn.
    pub disabled_by_player: Option<DisabledByPlayer>,
}

impl BuilderTowerCrucible {
    pub fn almanach_info(asset_server: &AssetServer) -> BuildingInfo {
        BuildingInfo {
            name: "Crucible".to_string(),
            description: "Projects a dome of heat. Has no effect yet.".to_string(),
            sprite: asset_server.load("buildings/tower_field.png"),
            top_sprite: None,
            grid_imprint: GridImprint::Plus { extents: 1 },
            attack_range: Some(AttackRangeInfo::new(ReachShape::Circle, ReachRule::ALL_ENCOMPASSING)),
            cost: vec![ResourceAmount::new(ResourceType::DarkOre, 500)],
            baseline: ModifierContributions::from([
                (ModifierType::MaxIntegrityPoints, 100.),
                (ModifierType::MaxAttackRange, FIELD_RANGE_CELLS),
            ]),
            sockets: vec![
                ("field_range".into(), ShardSocket::new(ShardType::Reach, "Field range", ModifierType::MaxAttackRange, [2., 4., 6.])),
            ],
        }
    }

    pub fn new(grid_position: GridPosition) -> Self { Self { grid_position, integrity_points: None, disabled_by_player: None } }
    pub fn with_integrity_points(mut self, integrity_points: f32) -> Self {
        self.integrity_points = Some(IntegrityPoints::new(integrity_points));
        self
    }
    pub fn with_disabled_by_player(mut self, disabled_by_player: bool) -> Self {
        self.disabled_by_player = disabled_by_player.then_some(DisabledByPlayer);
        self
    }

    pub fn on_builder_add_spawn_tower_crucible(
        trigger: On<Add<BuilderTowerCrucible>>,
        mut commands: Commands,
        almanach: Res<Almanach>,
        builders: Query<&BuilderTowerCrucible>,
    ) {
        let entity = trigger.entity;
        let Ok(builder) = builders.get(entity) else { return; };

        let building_info = almanach.get_building_info(BuildingType::Tower(TowerType::Crucible));

        let area = GridArea::new(builder.grid_position, building_info.grid_imprint);
        commands.entity(entity)
            .remove::<BuilderTowerCrucible>()
            .insert_some(building_info.reach_source())
            .insert_some(builder.integrity_points)
            .insert_some(builder.disabled_by_player)
            .insert((
                TowerCrucible,
                building_info.world_sprite(),
                area,
                NeedsPower,
                related![Indicators[
                    IndicatorType::NoPower,
                    IndicatorType::DisabledByPlayer,
                ]],
                related![EffectInstances[
                    (building_info.baseline.clone(), BaselineEffect),
                ]],
                children![
                    IndicatorDisplay::default(),
                ],
            ))
            .observe(Self::on_insert_attack_range_resize_crucible_field)
            .observe(on_technical_state_changed_recompute_operational)
            .observe(Self::on_add_is_operational_unfold_crucible_field)
            .observe(Self::on_remove_is_operational_fold_crucible_field);
        commands.spawn(BuilderCrucibleField::new(entity, area.world_center()));
        for (content_id, socket) in &building_info.sockets {
            commands.trigger(ShardSocketUpsert::new(entity, content_id.clone(), socket.clone()));
        }
        commands.trigger(TechnicalStateChanged { entity, kind: TechnicalChange::JustSpawned });
    }

    fn on_insert_attack_range_resize_crucible_field(
        trigger: On<Insert<AttackRange>>,
        towers: Query<(&GeneratedField, &AttackRange), With<IsOperational>>,
        mut fields: Query<&mut Field>,
    ) {
        let Ok((generated_field, attack_range)) = towers.get(trigger.entity) else { return; };
        let Ok(mut field) = fields.get_mut(generated_field.field()) else { return; };
        field.target_radius = attack_range.max_in_world_units();
    }

    fn on_add_is_operational_unfold_crucible_field(
        trigger: On<Add<IsOperational>>,
        towers: Query<(&GeneratedField, &AttackRange)>,
        mut fields: Query<&mut Field>,
    ) {
        let Ok((generated_field, attack_range)) = towers.get(trigger.entity) else { return; };
        let Ok(mut field) = fields.get_mut(generated_field.field()) else { return; };
        field.target_radius = attack_range.max_in_world_units();
    }

    fn on_remove_is_operational_fold_crucible_field(
        trigger: On<Remove<IsOperational>>,
        towers: Query<&GeneratedField>,
        mut fields: Query<&mut Field>,
    ) {
        let Ok(generated_field) = towers.get(trigger.entity) else { return; };
        let Ok(mut field) = fields.get_mut(generated_field.field()) else { return; };
        field.target_radius = 0.;
    }
}

fn on_tower_crucible_place_request_do_so(
    trigger: On<PlaceRequest>,
    mut rules: BuildingPlacementRules,
    placement_sessions: Query<(&PlacementObject, Option<&GridArea>), With<PlacementSession>>,
) {
    let Ok((&PlacementObject(MapObject::Building(building_type @ BuildingType::Tower(TowerType::Crucible))), area)) = placement_sessions.get(trigger.placement_session) else { return };
    let outcome = area.ok_or(PlaceResult::InvalidSession).and_then(|&area| rules.place(building_type, area, BuilderTowerCrucible::new));
    trigger.report(&mut rules.commands, outcome);
}

#[log_tags(Tag::GameSave)]
fn collect_tower_crucibles(
    towers: Query<(Entity, &GridArea, &IntegrityPoints, Has<DisabledByPlayer>), With<TowerCrucible>>,
    mut save: SaveWriter,
) {
    if towers.is_empty() { return; }

    #[debug_dev("Saving {} tower crucibles", rows.len())]
    let rows: Vec<(u32, GridPosition, f32, bool)> = towers
        .iter()
        .map(|(entity, area, integrity_points, disabled_by_player)| {
            (
                entity.index_u32(),
                area.origin,
                integrity_points.current,
                disabled_by_player,
            )
        })
        .collect();
    save.submit(move |ctx| {
        for (id, grid_position, integrity_points, disabled_by_player) in rows {
            ctx.save_marker("tower_crucibles", id)?;
            ctx.save_grid_position(id, grid_position)?;
            ctx.save_integrity_points(id, integrity_points)?;
            if disabled_by_player {
                ctx.save_disabled_by_player(id)?;
            }
        }
        Ok(())
    });
}

fn load_tower_crucibles(ctx: &mut LoadContext) -> LoadResult {
    ctx.for_each_entity("SELECT id FROM tower_crucibles", |ctx, old_id, entity, _| {
        let grid_position = ctx.grid_position(old_id)?;
        let integrity_points = ctx.integrity_points(old_id)?;
        let disabled_by_player = ctx.disabled_by_player(old_id)?;
        let builder = BuilderTowerCrucible::new(grid_position)
            .with_integrity_points(integrity_points)
            .with_disabled_by_player(disabled_by_player);
        ctx.insert(entity, builder);
        Ok(())
    })
}
