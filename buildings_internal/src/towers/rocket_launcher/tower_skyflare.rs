//! # Skyflare Tower
//!
//! Light evolution of the Rocket Launcher. Every shot lobs a [`Skyflare`] at a random wisp in range,
//! aimed at the cell the wisp will reach while the star falls. The flare keeps no tie to the tower.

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
use session::GameClock;
use shards::prelude::*;
use states::prelude::*;
use targeting::prelude::TargetLock;
use weaponry::{lob::{LobPreviewFlight, LobPreviewShape, LobPreviewShown}, prelude::*};

use crate::{common::*, towers::lob_preview::TowerLobPreviewSystems};

pub(crate) struct TowerSkyflarePlugin;
impl Plugin for TowerSkyflarePlugin {
    fn build(&self, app: &mut App) {
        let almanach_info = BuilderTowerSkyflare::almanach_info(app.world().resource::<AssetServer>());
        app
            .add_systems(Update, (
                // Runs before the shot releases the lock, so the preview glides to the next target.
                sync_lob_preview.in_set(TowerLobPreviewSystems).before(shoot_targets),
                shoot_targets.after(TowerAimSystems).run_if(in_state(GameState::Running)),
            ))
            .add_observer(BuilderTowerSkyflare::on_builder_add_spawn_tower_skyflare)
            .add_observer(on_tower_skyflare_place_request_do_so)
            .add_systems(CollectSave, collect_tower_skyflares)
            .register_loader(MapLoadingStage::SpawnMapElements, "tower_skyflares", load_tower_skyflares)
            .register_building(BuildingType::Tower(TowerType::Skyflare), almanach_info);
    }
}

/// How far ahead the tower aims, in seconds: halfway through the star's fall.
const AIM_LEAD: f32 = Skyflare::FLIGHT_TIME + Skyflare::FALL_TIME / 2.;

#[derive(Component, SSS)]
pub(crate) struct BuilderTowerSkyflare {
    pub grid_position: GridPosition,
    /// Custom integrity points, or `None` to use the fresh-spawn baseline.
    pub integrity_points: Option<IntegrityPoints>,
    /// Set when the player disabled this building. `None` on fresh spawn.
    pub disabled_by_player: Option<DisabledByPlayer>,
    /// Saved reload progress. `None` on fresh spawn.
    pub shooting_timer: Option<TowerShootingTimer>,
}

impl BuilderTowerSkyflare {
    pub fn almanach_info(asset_server: &AssetServer) -> BuildingInfo {
        BuildingInfo {
            name: "Skyflare".to_string(),
            description: "Lobs flares at random wisps in range. Each bursts into a falling star that rains sparks on the area below.".to_string(),
            sprite: asset_server.load("buildings/tower_cannon.png"),
            top_sprite: None,
            grid_imprint: GridImprint::square(3),
            attack_range: Some(AttackRangeInfo::new(ReachShape::Cells, ReachRule::TOP_LEVEL)),
            cost: vec![ResourceAmount::new(ResourceType::DarkOre, 350)],
            baseline: ModifierContributions::from([
                (ModifierType::MaxIntegrityPoints, 100.),
                (ModifierType::MinAttackRange, 10.),
                (ModifierType::MaxAttackRange, 30.),
                (ModifierType::AttackSpeed, 0.2),
            ]),
            sockets: vec![
                ("attack_speed".into(), ShardSocket::new(ShardType::Speed, "Attack speed", ModifierType::AttackSpeed, [0.1, 0.2, 0.3])),
                ("attack_range".into(), ShardSocket::new(ShardType::Reach, "Attack range", ModifierType::MaxAttackRange, [2., 4., 6.])),
                ("projectile_speed".into(), ShardSocket::without_contributions(ShardType::Speed, "Projectile speed (no effect yet)")),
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

    pub fn on_builder_add_spawn_tower_skyflare(
        trigger: On<Add<BuilderTowerSkyflare>>,
        mut commands: Commands,
        almanach: Res<Almanach>,
        builders: Query<&BuilderTowerSkyflare>,
    ) {
        let entity = trigger.entity;
        let Ok(builder) = builders.get(entity) else { return; };

        let building_info = almanach.get_building_info(BuildingType::Tower(TowerType::Skyflare));

        commands.entity(entity)
            .remove::<BuilderTowerSkyflare>()
            .insert_some(building_info.reach_source())
            .insert_some(builder.integrity_points)
            .insert_some(builder.disabled_by_player)
            .insert_some(builder.shooting_timer.clone())
            .insert((
                TowerSkyflare,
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

fn on_tower_skyflare_place_request_do_so(
    trigger: On<PlaceRequest>,
    mut rules: BuildingPlacementRules,
    placement_sessions: Query<(&PlacementObject, Option<&GridArea>), With<PlacementSession>>,
) {
    let Ok((&PlacementObject(MapObject::Building(building_type @ BuildingType::Tower(TowerType::Skyflare))), area)) = placement_sessions.get(trigger.placement_session) else { return };
    let outcome = area.ok_or(PlaceResult::InvalidSession).and_then(|&area| rules.place(building_type, area, BuilderTowerSkyflare::new));
    trigger.report(&mut rules.commands, outcome);
}

#[log_tags(Tag::GameSave)]
fn collect_tower_skyflares(
    towers: Query<(Entity, &GridArea, &IntegrityPoints, Has<DisabledByPlayer>, &TowerShootingTimer), With<TowerSkyflare>>,
    mut save: SaveWriter,
) {
    if towers.is_empty() { return; }

    #[debug_dev("Saving {} tower skyflares", rows.len())]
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
            ctx.save_marker("tower_skyflares", id)?;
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

fn load_tower_skyflares(ctx: &mut LoadContext) -> LoadResult {
    ctx.for_each_entity("SELECT id FROM tower_skyflares", |ctx, old_id, entity, _| {
        let grid_position = ctx.grid_position(old_id)?;
        let integrity_points = ctx.integrity_points(old_id)?;
        let disabled_by_player = ctx.disabled_by_player(old_id)?;
        let shooting_elapsed = ctx.shooting_elapsed(old_id)?;
        let builder = BuilderTowerSkyflare::new(grid_position)
            .with_integrity_points(integrity_points)
            .with_disabled_by_player(disabled_by_player)
            .with_shooting_elapsed(shooting_elapsed);
        ctx.insert(entity, builder);
        Ok(())
    })
}

fn shoot_targets(
    mut commands: Commands,
    clock: Res<GameClock>,
    predictive_aim: PredictiveAim,
    mut tower_skyflares: Query<(Entity, &Transform, &mut TowerShootingTimer, &TargetLock), (With<TowerSkyflare>, With<IsOperational>)>,
) {
    for (tower, transform, mut timer, lock) in tower_skyflares.iter_mut() {
        if !timer.0.is_finished() { continue; }
        let Some(aim_coords) = lock.entity().and_then(|wisp| predictive_aim.cell_after(wisp, AIM_LEAD)) else { continue; };

        commands.spawn(BuilderSkyflare::new(transform.translation.xy(), aim_coords, clock.now()));
        timer.0.reset();
        // Releasing the lock makes every shot go to a newly picked wisp.
        commands.entity(tower).insert(TargetLock::None);
    }
}

/// Updates [`LobPreviewFlight`] on previewed towers to the shot they would fire now. Removes it while
/// the tower has no lock.
fn sync_lob_preview(
    mut commands: Commands,
    predictive_aim: PredictiveAim,
    towers: Query<(Entity, &Transform, &TargetLock, Option<&LobPreviewFlight>), (With<TowerSkyflare>, With<LobPreviewShown>)>,
) {
    for (tower, transform, lock, current_flight) in towers.iter() {
        let Some(wisp) = lock.entity() else {
            if current_flight.is_some() { commands.entity(tower).remove::<LobPreviewFlight>(); }
            continue;
        };
        let Some(aim_coords) = predictive_aim.cell_after(wisp, AIM_LEAD) else { continue; };
        let flight = LobPreviewFlight {
            origin: transform.translation.xy(),
            target: aim_coords.world_center(),
            shape: LobPreviewShape::Skyflare,
        };
        if current_flight != Some(&flight) { commands.entity(tower).insert(flight); }
    }
}
