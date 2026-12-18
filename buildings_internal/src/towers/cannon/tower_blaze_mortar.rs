//! # Blaze Mortar Tower
//!
//! Fire evolution of the Cannon. Trades slow reloads for wide-area damage, lobbing fireballs
//! at its target wisp's next cell. Each impact hits a 3x3 area with reduced damage in the
//! surrounding one-cell ring.

use bevy::prelude::*;

use almanach::{AttackRangeInfo, BuildingInfo, prelude::*};
use alteration::{
    effects::prelude::*,
    modifiers::prelude::*,
};
use buildings::prelude::*;
use game_core::prelude::*;
use grids::placement::{PlaceRequest, PlaceResult, PlacementObject, PlacementSession};
use hud::prelude::{IndicatorDisplay, IndicatorType, Indicators};
use indexes::reach::{ReachRule, ReachShape};
use logging::prelude::*;
use persistence::prelude::*;
use resources::prelude::*;
use shards::prelude::*;
use states::prelude::*;
use targeting::prelude::TargetLock;
use weaponry::{lob::LobProfile, prelude::*};

use crate::{common::*, towers::lob_preview::{TowerLobPreviewSystems, sync_lob_preview_with_predictive_aiming}};

pub(crate) struct TowerBlazeMortarPlugin;
impl Plugin for TowerBlazeMortarPlugin {
    fn build(&self, app: &mut App) {
        let almanach_info = BuilderTowerBlazeMortar::almanach_info(app.world().resource::<AssetServer>());
        app
            .add_systems(Update, (
                shoot_targets.after(TowerAimSystems).run_if(in_state(GameState::Running)),
                sync_lob_preview_with_predictive_aiming::<TowerBlazeMortar>.in_set(TowerLobPreviewSystems),
            ))
            .add_observer(BuilderTowerBlazeMortar::on_builder_add_spawn_tower_blaze_mortar)
            .add_observer(on_tower_blaze_mortar_place_request_do_so)
            .add_systems(CollectSave, collect_tower_blaze_mortars)
            .register_loader(MapLoadingStage::SpawnMapElements, "tower_blaze_mortars", load_tower_blaze_mortars)
            .register_building(BuildingType::Tower(TowerType::BlazeMortar), almanach_info);
    }
}

/// The arc of every shot this tower fires.
const BLAZE_MORTAR_LOB: LobProfile = LobProfile {
    launch_angle: 65_f32.to_radians(),
    gravity: 1700.,
    max_apex: 7. * CELL_SIZE,
};

#[derive(Component, SSS)]
pub(crate) struct BuilderTowerBlazeMortar {
    pub grid_position: GridPosition,
    /// Custom integrity points, or `None` to use the fresh-spawn baseline.
    pub integrity_points: Option<IntegrityPoints>,
    /// Set when the player disabled this building. `None` on fresh spawn.
    pub disabled_by_player: Option<DisabledByPlayer>,
    /// Saved reload progress. `None` on fresh spawn.
    pub shooting_timer: Option<TowerShootingTimer>,
}

impl BuilderTowerBlazeMortar {
    pub fn almanach_info(asset_server: &AssetServer) -> BuildingInfo {
        BuildingInfo {
            name: "Blaze Mortar".to_string(),
            description: "Lobs fireballs that burst over a wide area. Hits hard, reloads slowly.".to_string(),
            sprite: asset_server.load("buildings/tower_cannon.png"),
            top_sprite: None,
            grid_imprint: GridImprint::square(3),
            attack_range: Some(AttackRangeInfo::new(ReachShape::Cells, ReachRule::TOP_LEVEL)),
            cost: vec![ResourceAmount::new(ResourceType::DarkOre, 350)],
            baseline: ModifierContributions::from([
                (ModifierType::MaxIntegrityPoints, 100.),
                (ModifierType::MaxAttackRange, 15.),
                (ModifierType::AttackSpeed, 0.3),
                (ModifierType::AttackDamage, 70.),
            ]),
            sockets: vec![
                ("attack_speed".into(), ShardSocket::new(ShardType::Speed, "Attack speed", ModifierType::AttackSpeed, [0.15, 0.3, 0.45])),
                ("attack_range".into(), ShardSocket::new(ShardType::Reach, "Attack range", ModifierType::MaxAttackRange, [2., 4., 6.])),
                ("damage".into(), ShardSocket::new(ShardType::Strength, "Damage", ModifierType::AttackDamage, [15., 30., 45.])),
            ],
        }
    }

    pub fn new(grid_position: GridPosition) -> Self {
        Self { grid_position, integrity_points: None, disabled_by_player: None, shooting_timer: None }
    }
    pub fn with_integrity_points(mut self, integrity_points: f32) -> Self {
        self.integrity_points = Some(IntegrityPoints::new(integrity_points));
        self
    }
    pub fn with_disabled_by_player(mut self, disabled_by_player: bool) -> Self {
        self.disabled_by_player = disabled_by_player.then_some(DisabledByPlayer);
        self
    }
    pub fn with_shooting_elapsed(mut self, elapsed: f32) -> Self {
        self.shooting_timer = Some(TowerShootingTimer::from_elapsed(elapsed));
        self
    }

    pub fn on_builder_add_spawn_tower_blaze_mortar(
        trigger: On<Add<BuilderTowerBlazeMortar>>,
        mut commands: Commands,
        almanach: Res<Almanach>,
        builders: Query<&BuilderTowerBlazeMortar>,
    ) {
        let entity = trigger.entity;
        let Ok(builder) = builders.get(entity) else { return; };

        let building_info = almanach.get_building_info(BuildingType::Tower(TowerType::BlazeMortar));

        commands.entity(entity)
            .remove::<BuilderTowerBlazeMortar>()
            .insert_some(building_info.reach_source())
            .insert_some(builder.integrity_points)
            .insert_some(builder.disabled_by_player)
            .insert_some(builder.shooting_timer.clone())
            .insert((
                TowerBlazeMortar,
                BLAZE_MORTAR_LOB,
                building_info.world_sprite(),
                GridArea::new(builder.grid_position, building_info.grid_imprint),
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
            .observe(on_technical_state_changed_recompute_operational);
        for (content_id, socket) in &building_info.sockets {
            commands.trigger(ShardSocketUpsert::new(entity, content_id.clone(), socket.clone()));
        }
        commands.trigger(TechnicalStateChanged { entity, kind: TechnicalChange::JustSpawned });
    }
}

fn on_tower_blaze_mortar_place_request_do_so(
    trigger: On<PlaceRequest>,
    mut rules: BuildingPlacementRules,
    placement_sessions: Query<(&PlacementObject, Option<&GridArea>), With<PlacementSession>>,
) {
    let Ok((&PlacementObject(MapObject::Building(building_type @ BuildingType::Tower(TowerType::BlazeMortar))), area)) = placement_sessions.get(trigger.placement_session) else { return };
    let outcome = area.ok_or(PlaceResult::InvalidSession).and_then(|&area| rules.place(building_type, area, BuilderTowerBlazeMortar::new));
    trigger.report(&mut rules.commands, outcome);
}

#[log_tags(Tag::GameSave)]
fn collect_tower_blaze_mortars(
    towers: Query<(Entity, &GridArea, &IntegrityPoints, Has<DisabledByPlayer>, &TowerShootingTimer), With<TowerBlazeMortar>>,
    mut save: SaveWriter,
) {
    if towers.is_empty() { return; }

    #[debug_dev("Saving {} blaze mortars", rows.len())]
    let rows: Vec<(u32, GridPosition, f32, bool, f32)> = towers
        .iter()
        .map(|(entity, area, integrity_points, disabled_by_player, shooting_timer)| {
            (
                entity.index_u32(),
                area.origin,
                integrity_points.current,
                disabled_by_player,
                shooting_timer.0.elapsed_secs(),
            )
        })
        .collect();
    save.submit(move |ctx| {
        for (id, grid_position, integrity_points, disabled_by_player, shooting_elapsed) in rows {
            ctx.save_marker("tower_blaze_mortars", id)?;
            ctx.save_grid_position(id, grid_position)?;
            ctx.save_integrity_points(id, integrity_points)?;
            ctx.save_shooting_elapsed(id, shooting_elapsed)?;
            if disabled_by_player {
                ctx.save_disabled_by_player(id)?;
            }
        }
        Ok(())
    });
}

fn load_tower_blaze_mortars(ctx: &mut LoadContext) -> LoadResult {
    ctx.for_each_entity("SELECT id FROM tower_blaze_mortars", |ctx, old_id, entity, _| {
        let grid_position = ctx.grid_position(old_id)?;
        let integrity_points = ctx.integrity_points(old_id)?;
        let disabled_by_player = ctx.disabled_by_player(old_id)?;
        let shooting_elapsed = ctx.shooting_elapsed(old_id)?;
        let builder = BuilderTowerBlazeMortar::new(grid_position)
            .with_integrity_points(integrity_points)
            .with_disabled_by_player(disabled_by_player)
            .with_shooting_elapsed(shooting_elapsed);
        ctx.insert(entity, builder);
        Ok(())
    })
}

fn shoot_targets(
    mut commands: Commands,
    predictive_aim: PredictiveAim,
    mut tower_blaze_mortars: Query<(Entity, &Transform, &LobProfile, &mut TowerShootingTimer, &TargetLock, &AttackDamage), (With<TowerBlazeMortar>, With<IsOperational>)>,
) {
    for (tower, transform, lob_profile, mut timer, lock, attack_damage) in tower_blaze_mortars.iter_mut() {
        if !timer.0.is_finished() { continue; }
        let Some(aim_coords) = lock.entity().and_then(|wisp| predictive_aim.next_cell(wisp)) else { continue; };

        let arc = lob_profile.arc(transform.translation.xy(), aim_coords.world_center());
        commands.spawn(BuilderFireball::new(arc, *attack_damage).with_shooter(tower));
        timer.0.reset();
    }
}
