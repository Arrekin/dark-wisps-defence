//! # Starwell Tower
//!
//! Light evolution of the Emitter. When a wisp enters range, the tower charges for a fixed duration
//! and then discharges into up to [`MAX_LIGHT_TAKERS`] nearest wisps in range. Wisps that leave
//! before the charge completes escape. Gameplay effects (applying Radiant) are not implemented yet.
//!
//! ## State Machine
//! [`StarwellState`] tracks the current phase and its [`GameClock`] start timestamp:
//! - `Idle` -> `Charging` when operational, `TowerShootingTimer` is finished, and a wisp is in reach.
//! - `Charging` ([`CHARGE_TIME`]) -> `Discharging` with the nearest wisps in reach, or `SinkingBack`
//!   if none remain. Losing [`IsOperational`] mid-charge also transitions immediately to `SinkingBack`.
//! - `Discharging` ([`DISCHARGE_TIME`]) -> `Idle`, resetting `TowerShootingTimer` at the end so a
//!   new charge cannot overlap an active discharge. Plays to completion even if power is lost.
//! - `SinkingBack` ([`SINK_BACK_TIME`]) -> `Idle` without triggering cooldown. Plays to completion.
//!
//! Post-charge transitions anchor `started_at` to `charge_started_at + CHARGE_TIME` rather than
//! `clock.now()`, chaining phases on the game clock without frame-boundary gaps.
//!
//! Saves persist `TowerShootingTimer` but not [`StarwellState`]: a tower saved mid-charge or
//! mid-discharge reloads `Idle` with a finished timer and begins charging again once a wisp is in
//! reach.
//!
//! ## Visual
//! A child [`StarwellLight`] entity (hidden while `Idle`) renders the scene-grading cut and stars.
//! The shader derives phase animation from `phase_start`, while [`feed_starwell_lights`] updates
//! range and wisp positions each frame: nearest wisps in reach during `Charging`/`SinkingBack` (so
//! the shader excludes them from overexposure) and the captured targets during `Discharging`.

use bevy::{
    prelude::*,
    reflect::TypePath,
    render::render_resource::{BlendState, ShaderType},
};

use almanach::{AttackRangeInfo, BuildingInfo, prelude::*};
use alteration::{
    effects::prelude::*,
    modifiers::prelude::*,
};
use buildings::prelude::*;
use game_core::prelude::*;
use grids::placement::{PlaceRequest, PlaceResult, PlacementObject, PlacementSession};
use hud::prelude::{IndicatorDisplay, IndicatorType, Indicators};
use indexes::{reach::{Reach, ReachRule, ReachShape}, targets::TargetKinds};
use logging::prelude::*;
use persistence::prelude::*;
use resources::prelude::*;
use session::GameClock;
use shards::prelude::*;
use states::prelude::*;
use targeting::{Targetable, prelude::TargetQuery};
use visuals::{
    clock::ClockInstant,
    lane::{LaneParts, LanePlugin, LaneVisual},
    shader::{ADDITIVE_BLENDING, seed_from_entity},
};
use wisps::prelude::Wisp;

use crate::common::*;

pub(crate) struct TowerStarwellPlugin;
impl Plugin for TowerStarwellPlugin {
    fn build(&self, app: &mut App) {
        let almanach_info = BuilderTowerStarwell::almanach_info(app.world().resource::<AssetServer>());
        app
            .add_plugins(LanePlugin::<StarwellLight>::default())
            .add_systems(Update, (
                drive_starwells.after(TowerAimSystems),
                feed_starwell_lights,
            ).chain().run_if(in_state(GameState::Running)))
            .add_observer(BuilderTowerStarwell::on_builder_add_spawn_tower_starwell)
            .add_observer(on_tower_starwell_place_request_do_so)
            .add_observer(on_remove_is_operational_end_charge)
            .add_observer(on_insert_starwell_state_show_light)
            .add_systems(CollectSave, collect_tower_starwells)
            .register_loader(MapLoadingStage::SpawnMapElements, "tower_starwells", load_tower_starwells)
            .register_building(BuildingType::Tower(TowerType::Starwell), almanach_info);
    }
}

// Phase durations, in seconds. Mirror `CHARGE_TIME`, `PULL_TIME + ECLIPSE_HOLD + RECOVER_TIME`,
// and `SETTLE_TIME` in `assets/shaders/towers/starwell/light.wesl`.
const CHARGE_TIME: f32 = 3.2;
const DISCHARGE_TIME: f32 = 1.55;
const SINK_BACK_TIME: f32 = 0.8;

// Discharge
/// Maximum number of nearest wisps in range that receive a discharge.
/// Mirrors `MAX_WISPS` in `assets/shaders/towers/starwell/light.wesl`.
const MAX_LIGHT_TAKERS: usize = 16;

// Light quad
/// Projected reach of the farthest rising star, in multiples of tower range.
/// Mirrors `STAR_SPREAD * CAMERA / (CAMERA - CLIMB)` in `assets/shaders/towers/starwell/light.wesl`.
const LIGHT_SPREAD: f32 = 1.26;
/// Extra quad padding past `LIGHT_SPREAD`, in world units, for star cross arms and targets
/// moving out of range during discharge.
const LIGHT_MARGIN: f32 = 40.;

/// Active phase of a Starwell's charge/discharge cycle. `started_at` fields are [`GameClock`]
/// timestamps.
#[derive(Component, Debug)]
#[component(immutable)]
pub(crate) enum StarwellState {
    Idle,
    Charging { started_at: f64 },
    /// Discharging into `wisps` (captured at charge completion, nearest first).
    Discharging { started_at: f64, wisps: Vec<Entity> },
    /// Aborting a charge that reached `charge_age` seconds without discharging.
    SinkingBack { started_at: f64, charge_age: f32 },
}

#[derive(Component, SSS)]
pub(crate) struct BuilderTowerStarwell {
    pub grid_position: GridPosition,
    /// Custom integrity points, or `None` to use the fresh-spawn baseline.
    pub integrity_points: Option<IntegrityPoints>,
    /// Set when the player disabled this building. `None` on fresh spawn.
    pub disabled_by_player: Option<DisabledByPlayer>,
    /// Saved cooldown progress. `None` on fresh spawn.
    pub shooting_timer: Option<TowerShootingTimer>,
}

impl BuilderTowerStarwell {
    pub fn almanach_info(asset_server: &AssetServer) -> BuildingInfo {
        BuildingInfo {
            name: "Starwell".to_string(),
            description: "Gathers light into its range and gives it to the wisps inside. Has no effect yet.".to_string(),
            sprite: asset_server.load("buildings/tower_emitter.png"),
            top_sprite: None,
            grid_imprint: GridImprint::square(2),
            attack_range: Some(AttackRangeInfo::new(ReachShape::Circle, ReachRule::ALL_ENCOMPASSING)),
            cost: vec![ResourceAmount::new(ResourceType::DarkOre, 450)],
            baseline: ModifierContributions::from([
                (ModifierType::MaxIntegrityPoints, 100.),
                (ModifierType::MaxAttackRange, 4.),
                (ModifierType::AttackSpeed, 0.2),
            ]),
            sockets: vec![
                ("attack_speed".into(), ShardSocket::new(ShardType::Speed, "Attack speed", ModifierType::AttackSpeed, [0.05, 0.1, 0.15])),
                ("attack_range".into(), ShardSocket::new(ShardType::Reach, "Attack range", ModifierType::MaxAttackRange, [1., 2., 3.])),
                ("projectile_count".into(), ShardSocket::without_contributions(ShardType::Strength, "Projectile count (no effect yet)")),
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

    pub fn on_builder_add_spawn_tower_starwell(
        trigger: On<Add<BuilderTowerStarwell>>,
        mut commands: Commands,
        almanach: Res<Almanach>,
        builders: Query<&BuilderTowerStarwell>,
    ) {
        let entity = trigger.entity;
        let Ok(builder) = builders.get(entity) else { return; };

        let building_info = almanach.get_building_info(BuildingType::Tower(TowerType::Starwell));

        let area = GridArea::new(builder.grid_position, building_info.grid_imprint);
        commands.entity(entity)
            .remove::<BuilderTowerStarwell>()
            .insert_some(building_info.reach_source())
            .insert_some(builder.integrity_points)
            .insert_some(builder.disabled_by_player)
            .insert_some(builder.shooting_timer.clone())
            .insert((
                TowerStarwell,
                StarwellState::Idle,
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
                    (
                        StarwellLight::new(area.world_center(), seed_from_entity(entity)),
                        Visibility::Hidden,
                    ),
                ],
            ))
            .observe(on_technical_state_changed_recompute_operational);
        for (content_id, socket) in &building_info.sockets {
            commands.trigger(ShardSocketUpsert::new(entity, content_id.clone(), socket.clone()));
        }
        commands.trigger(TechnicalStateChanged { entity, kind: TechnicalChange::JustSpawned });
    }
}

fn on_tower_starwell_place_request_do_so(
    trigger: On<PlaceRequest>,
    mut rules: BuildingPlacementRules,
    placement_sessions: Query<(&PlacementObject, Option<&GridArea>), With<PlacementSession>>,
) {
    let Ok((&PlacementObject(MapObject::Building(building_type @ BuildingType::Tower(TowerType::Starwell))), area)) = placement_sessions.get(trigger.placement_session) else { return };
    let outcome = area.ok_or(PlaceResult::InvalidSession).and_then(|&area| rules.place(building_type, area, BuilderTowerStarwell::new));
    trigger.report(&mut rules.commands, outcome);
}

#[log_tags(Tag::GameSave)]
fn collect_tower_starwells(
    towers: Query<(Entity, &GridArea, &IntegrityPoints, Has<DisabledByPlayer>, &TowerShootingTimer), With<TowerStarwell>>,
    mut save: SaveWriter,
) {
    if towers.is_empty() { return; }

    #[debug_dev("Saving {} starwells", rows.len())]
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
            ctx.save_marker("tower_starwells", id)?;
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

fn load_tower_starwells(ctx: &mut LoadContext) -> LoadResult {
    ctx.for_each_entity("SELECT id FROM tower_starwells", |ctx, old_id, entity, _| {
        let grid_position = ctx.grid_position(old_id)?;
        let integrity_points = ctx.integrity_points(old_id)?;
        let disabled_by_player = ctx.disabled_by_player(old_id)?;
        let shooting_elapsed = ctx.shooting_elapsed(old_id)?;
        let builder = BuilderTowerStarwell::new(grid_position)
            .with_integrity_points(integrity_points)
            .with_disabled_by_player(disabled_by_player)
            .with_shooting_elapsed(shooting_elapsed);
        ctx.insert(entity, builder);
        Ok(())
    })
}

/// Advances Starwells to the next [`StarwellState`] when the current phase completes.
fn drive_starwells(
    mut commands: Commands,
    clock: Res<GameClock>,
    target_query: TargetQuery,
    mut towers: Query<(Entity, &Reach, &StarwellState, &mut TowerShootingTimer, Has<IsOperational>), With<TowerStarwell>>,
) {
    let now = clock.now();
    for (tower, reach, state, mut timer, is_operational) in towers.iter_mut() {
        let next_state = match *state {
            StarwellState::Idle => {
                if !is_operational || !timer.0.is_finished() { continue; }
                if !target_query.any_in_reach(reach, TargetKinds::WISP) { continue; }
                StarwellState::Charging { started_at: now }
            }
            StarwellState::Charging { started_at } => {
                let ended_at = started_at + CHARGE_TIME as f64;
                if now < ended_at { continue; }
                let wisps: Vec<Entity> = target_query.nearest_in_reach_up_to(reach, TargetKinds::WISP, MAX_LIGHT_TAKERS)
                    .into_iter()
                    .map(|candidate| candidate.entity)
                    .collect();
                if wisps.is_empty() {
                    StarwellState::SinkingBack { started_at: ended_at, charge_age: CHARGE_TIME }
                } else {
                    StarwellState::Discharging { started_at: ended_at, wisps }
                }
            }
            StarwellState::Discharging { started_at, .. } => {
                if now < started_at + DISCHARGE_TIME as f64 { continue; }
                timer.0.reset();
                StarwellState::Idle
            }
            StarwellState::SinkingBack { started_at, .. } => {
                if now < started_at + SINK_BACK_TIME as f64 { continue; }
                StarwellState::Idle
            }
        };
        commands.entity(tower).insert(next_state);
    }
}

fn on_remove_is_operational_end_charge(
    trigger: On<Remove<IsOperational>>,
    mut commands: Commands,
    clock: Res<GameClock>,
    towers: Query<&StarwellState, With<TowerStarwell>>,
) {
    if trigger.trigger().new_archetype.is_none() { return; }
    let Ok(&StarwellState::Charging { started_at }) = towers.get(trigger.entity) else { return; };
    let now = clock.now();
    commands.entity(trigger.entity).insert(StarwellState::SinkingBack { started_at: now, charge_age: (now - started_at) as f32 });
}

// ── Light ──────────────────────────────────────────────────────────────────────────────

/// GPU visual payload for a Starwell's light effect. Spawned as a child of [`TowerStarwell`] and
/// hidden while `Idle`. Field layout mirrors `Instance` in
/// `assets/shaders/towers/starwell/light.wesl`.
#[derive(Component, ShaderType, TypePath, Clone, Default)]
#[require(ZDepth::StarwellLight, DrawLevel::Airborne)]
pub(crate) struct StarwellLight {
    /// Tower center in world units.
    center: Vec2,
    /// Game-clock timestamp when the current phase began.
    phase_start: ClockInstant,
    /// Attack range radius in world units.
    radius: f32,
    seed: f32,
    /// Charge duration accumulated before entering `DISCHARGING` or `SINKING_BACK`, in seconds.
    charge_age: f32,
    /// [`Self::CHARGING`], [`Self::DISCHARGING`], or [`Self::SINKING_BACK`].
    phase: u32,
    wisp_count: u32,
    /// Active wisp world positions (first `wisp_count` entries): discharge targets during
    /// `DISCHARGING`, or nearest wisps in reach to exclude from scene grading otherwise.
    wisps: [Vec2; MAX_LIGHT_TAKERS],
}
impl StarwellLight {
    // Phases. Mirror `PHASE_*` in `assets/shaders/towers/starwell/light.wesl`.
    const CHARGING: u32 = 0;
    const DISCHARGING: u32 = 1;
    const SINKING_BACK: u32 = 2;

    fn new(center: Vec2, seed: f32) -> Self {
        Self { center, seed, ..default() }
    }

    /// Updates GPU phase fields from `state` and returns the matching `Visibility` (`Hidden` for `Idle`).
    fn show(&mut self, state: &StarwellState) -> Visibility {
        let (phase, started_at, charge_age) = match *state {
            StarwellState::Idle => return Visibility::Hidden,
            StarwellState::Charging { started_at } => (Self::CHARGING, started_at, 0.),
            StarwellState::Discharging { started_at, .. } => (Self::DISCHARGING, started_at, CHARGE_TIME),
            StarwellState::SinkingBack { started_at, charge_age } => (Self::SINKING_BACK, started_at, charge_age),
        };
        self.phase = phase;
        self.phase_start = ClockInstant::at(started_at);
        self.charge_age = charge_age;
        Visibility::Inherited
    }

    /// Copies up to [`MAX_LIGHT_TAKERS`] wisp positions into `self.wisps` and updates `wisp_count`.
    fn hold_wisps(&mut self, positions: impl IntoIterator<Item = Vec2>) {
        let mut count = 0;
        for (slot, position) in self.wisps.iter_mut().zip(positions) {
            *slot = position;
            count += 1;
        }
        self.wisp_count = count;
    }
}
impl LaneVisual for StarwellLight {
    const LABEL: &'static str = "starwell_light";
    const LOOK: &'static str = "shaders::towers::starwell::light";
    const PARTS: LaneParts = LaneParts::PAINT.and(LaneParts::DISPLACE).and(LaneParts::OVERLAY);

    fn blend() -> BlendState {
        ADDITIVE_BLENDING
    }

    /// Additive delta blend: the overlay shader outputs `graded - beneath`, using negative RGB to darken.
    fn overlay_blend() -> BlendState {
        ADDITIVE_BLENDING
    }
}

fn on_insert_starwell_state_show_light(
    trigger: On<Insert<StarwellState>>,
    towers: Query<(&StarwellState, &Children)>,
    mut lights: Query<(&mut StarwellLight, &mut Visibility)>,
) {
    let Ok((state, children)) = towers.get(trigger.entity) else { return; };
    for &child in children {
        let Ok((mut light, mut visibility)) = lights.get_mut(child) else { continue; };
        *visibility = light.show(state);
    }
}

/// Syncs each active [`StarwellLight`]'s range, quad scale, and tracked wisp positions.
fn feed_starwell_lights(
    target_query: TargetQuery,
    towers: Query<(&Reach, &AttackRange, &StarwellState), With<TowerStarwell>>,
    wisps: Query<&Transform, (With<Wisp>, Without<StarwellLight>)>,
    mut lights: Query<(&ChildOf, &mut StarwellLight, &mut Transform), Without<Targetable>>,
) {
    for (child_of, mut light, mut transform) in lights.iter_mut() {
        let Ok((reach, attack_range, state)) = towers.get(child_of.parent()) else { continue; };
        match state {
            StarwellState::Idle => continue,
            StarwellState::Discharging { wisps: takers, .. } => {
                // Keep the last known position for despawned targets so in-flight comets still land.
                let last_positions = light.wisps;
                light.hold_wisps(takers.iter().zip(last_positions).map(|(&taker, last)| {
                    wisps.get(taker).map_or(last, |wisp| wisp.translation.truncate())
                }));
            }
            StarwellState::Charging { .. } | StarwellState::SinkingBack { .. } => {
                let nearest = target_query.nearest_in_reach_up_to(reach, TargetKinds::WISP, MAX_LIGHT_TAKERS);
                light.hold_wisps(nearest.into_iter().map(|candidate| candidate.world_position));
            }
        }
        let radius = attack_range.max_in_world_units();
        light.radius = radius;
        let scaled = transform.with_scale(Vec2::splat(2. * (radius * LIGHT_SPREAD + LIGHT_MARGIN)).extend(1.));
        transform.set_if_neq(scaled);
    }
}
