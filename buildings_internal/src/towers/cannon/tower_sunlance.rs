//! # Sunlance Tower
//!
//! Light evolution of the Cannon. Fires a ground-height beam burst along one of the four cardinal
//! lanes, damaging every wisp reached along that lane.
//!
//! ## Architecture
//! - Reach uses [`LaneReach`] with [`beam_step`] rather than a fixed `AltitudeLevel` scope: the
//!   beam passes over pits and excavated ramps, hits ground-level open cells, hits elevated wisps
//!   on a wall ramp rising along its direction, and stops at walls and buildings.
//! - Each tower owns one [`SunlanceBeam`] (via [`GeneratedSunlanceBeam`]) that handles burst
//!   timing, damage ticks, and beam visuals.
//!
//! ## Aiming and State Machine
//! Sunlance bypasses `AutoTarget`, `TargetLock`, and `SmoothTurret`. A single state machine
//! ([`SunlanceState`]) coordinates lane selection, turret rotation, and firing:
//! - While `Settled`, the tower fires if its current lane has a target and reload is ready;
//!   otherwise it ratchets 90° toward the nearest occupied lane.
//! - While `Ratcheting`, the turret winds into a catch, strains, and snaps 90° into the next lane,
//!   then re-evaluates targets on arrival.
//! - While `Firing`, the tower stays locked to its lane until the beam finishes its burst.
//!
//! [`SunlanceState`] is immutable so its `Insert` observer acts as the transition hook: entering
//! `Firing` starts the beam and resets/pauses the reload timer; entering any other state stops the
//! beam and resumes reloading.
//!
//! [`TargetingPaused`] halts the driver (including mid-ratchet) and, if added during `Firing`,
//! immediately transitions the tower to `Settled` to shut off the beam.

use std::f32::consts::{FRAC_PI_2, TAU};

use bevy::{
    prelude::*,
    sprite::Anchor,
};

use almanach::{BuildingInfo, prelude::*};
use alteration::{
    effects::prelude::*,
    modifiers::prelude::*,
};
use buildings::prelude::*;
use game_core::prelude::*;
use grids::placement::{PlaceRequest, PlaceResult, PlacementObject, PlacementSession};
use hud::prelude::{IndicatorDisplay, IndicatorType, Indicators};
use indexes::{obstacles::{GridStructure, ObstacleGrid}, reach::{LaneReach, RayStep, Reach}, targets::TargetKinds};
use logging::prelude::*;
use map_objects::StructureShape;
use persistence::prelude::*;
use resources::prelude::*;
use shards::prelude::*;
use states::prelude::*;
use targeting::{TargetQuery, TargetingPaused};
use weaponry::{prelude::*, sunlance_beam::{GeneratedSunlanceBeam, SunlanceBeamSystems}};

use crate::{common::*, common_systems::rotate_tower_top};

pub(crate) struct TowerSunlancePlugin;
impl Plugin for TowerSunlancePlugin {
    fn build(&self, app: &mut App) {
        let almanach_info = BuilderTowerSunlance::almanach_info(app.world().resource::<AssetServer>());
        app
            .add_systems(Update, drive_sunlances
                .in_set(TowerAimSystems)
                .before(rotate_tower_top)
                .before(SunlanceBeamSystems)
                .run_if(in_state(GameState::Running)))
            .add_observer(BuilderTowerSunlance::on_builder_add_spawn_tower_sunlance)
            .add_observer(on_tower_sunlance_place_request_do_so)
            .add_observer(on_insert_sunlance_state_apply)
            .add_observer(on_add_targeting_paused_settle_sunlance)
            .add_systems(CollectSave, collect_tower_sunlances)
            .register_loader(MapLoadingStage::SpawnMapElements, "tower_sunlances", load_tower_sunlances)
            .register_building(BuildingType::Tower(TowerType::Sunlance), almanach_info);
    }
}

// Ratchet animation tuning (wind-up -> strain against catch -> snap 90° into next lane)
/// Duration of the wind-up into the catch, in seconds.
const RATCHET_WIND_UP: f32 = 0.35;
/// Duration spent straining against the catch, in seconds.
const RATCHET_STRAIN: f32 = 0.25;
/// Duration of the 90° snap into the target lane, in seconds.
const RATCHET_FLICK: f32 = 0.06;
/// Angle turned into the catch before straining, in radians.
const RATCHET_STRAIN_ANGLE: f32 = 12_f32.to_radians();
/// Peak oscillation amplitude while straining, in radians.
const RATCHET_TREMOR_ANGLE: f32 = 1.5_f32.to_radians();
/// Oscillation frequency while straining, in Hz.
const RATCHET_TREMOR_FREQUENCY: f32 = 25.;

#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
#[component(immutable)]
#[require(SunlanceRatchet)]
enum SunlanceState {
    /// Idle and aligned with the given lane.
    Settled(EdgeSide),
    /// Rotating 90° from `from` to an adjacent lane `to`.
    Ratcheting { from: EdgeSide, to: EdgeSide },
    /// Actively firing a beam burst along the given lane.
    Firing(EdgeSide),
}

/// Tracks turret rotation progress during [`SunlanceState::Ratcheting`] across three phases:
/// wind-up into the catch, straining tremor, and 90° snap.
#[derive(Component, Default)]
struct SunlanceRatchet {
    elapsed: f32,
}
impl SunlanceRatchet {
    fn start(&mut self) {
        self.elapsed = 0.;
    }

    /// Advances the ratchet by `delta` seconds.
    ///
    /// Returns the unsigned angular offset from the starting lane in radians, or `None` once the
    /// 90° turn completes.
    fn advance(&mut self, delta: f32) -> Option<f32> {
        self.elapsed += delta;
        if self.elapsed < RATCHET_WIND_UP {
            let progress = self.elapsed / RATCHET_WIND_UP;
            return Some(RATCHET_STRAIN_ANGLE * (1. - (1. - progress).powi(2)));
        }
        let straining = self.elapsed - RATCHET_WIND_UP;
        if straining < RATCHET_STRAIN {
            return Some(RATCHET_STRAIN_ANGLE + RATCHET_TREMOR_ANGLE * (TAU * RATCHET_TREMOR_FREQUENCY * straining).sin());
        }
        let flicking = straining - RATCHET_STRAIN;
        (flicking < RATCHET_FLICK).then(|| RATCHET_STRAIN_ANGLE.lerp(FRAC_PI_2, flicking / RATCHET_FLICK))
    }
}

/// Distance to the nearest reachable target in each cardinal lane, indexed by `EdgeSide as usize`.
#[derive(Default)]
struct LaneTargets([Option<f32>; 4]);
impl LaneTargets {
    fn add(&mut self, side: EdgeSide, distance: f32) {
        let nearest = &mut self.0[side as usize];
        *nearest = Some(nearest.map_or(distance, |nearest| nearest.min(distance)));
    }

    fn nearest(&self, side: EdgeSide) -> Option<f32> {
        self.0[side as usize]
    }

    fn holds(&self, side: EdgeSide) -> bool {
        self.nearest(side).is_some()
    }

    /// Picks the next adjacent lane to ratchet into from `facing`, or `None` to stay put.
    ///
    /// Stays put if `facing` already has a target or all lanes are empty. Otherwise prefers
    /// adjacent lanes over the opposite lane (choosing the one with the nearer target, breaking
    /// ties counter-clockwise). If only the opposite lane is occupied, steps counter-clockwise.
    fn next_flick(&self, facing: EdgeSide) -> Option<EdgeSide> {
        if self.holds(facing) { return None; }
        let (counter_clockwise, clockwise) = (facing.counter_clockwise(), facing.clockwise());
        match (self.nearest(counter_clockwise), self.nearest(clockwise)) {
            (Some(counter_clockwise_nearest), Some(clockwise_nearest)) if clockwise_nearest < counter_clockwise_nearest => Some(clockwise),
            (Some(_), _) => Some(counter_clockwise),
            (None, Some(_)) => Some(clockwise),
            (None, None) => self.holds(facing.opposite()).then_some(counter_clockwise),
        }
    }
}

#[derive(Component, SSS)]
pub(crate) struct BuilderTowerSunlance {
    pub grid_position: GridPosition,
    /// Custom integrity points, or `None` to use the fresh-spawn baseline.
    pub integrity_points: Option<IntegrityPoints>,
    /// Set when the player disabled this building. `None` on fresh spawn.
    pub disabled_by_player: Option<DisabledByPlayer>,
    /// Saved reload progress. `None` on fresh spawn.
    pub shooting_timer: Option<TowerShootingTimer>,
    /// Turret angle in radians (0 on fresh spawn); snapped to the nearest cardinal lane on spawn.
    pub top_angle: f32,
}
impl BuilderTowerSunlance {
    pub fn almanach_info(asset_server: &AssetServer) -> BuildingInfo {
        BuildingInfo {
            name: "Sunlance Tower".to_string(),
            description: "A massive beam along the four cardinal lanes. Roasts every wisp queued in a straight corridor.".to_string(),
            sprite: asset_server.load("buildings/tower_rocket_launcher.png"),
            top_sprite: Some(asset_server.load("buildings/tower_rocket_launcher_top.png")),
            grid_imprint: GridImprint::square(3),
            attack_range: AttackRangeType(RangeType::Lanes(EdgeSides::ALL)).into(),
            cost: vec![ResourceAmount::new(ResourceType::DarkOre, 250)],
            baseline: ModifierContributions::from([
                (ModifierType::MaxIntegrityPoints, 100.),
                (ModifierType::MaxAttackRange, 4.),
                (ModifierType::AttackSpeed, 0.25),
                (ModifierType::AttackDamage, 15.),
            ]),
            sockets: vec![
                ("attack_speed".into(), ShardSocket::new(ShardType::Speed, "Attack speed", ModifierType::AttackSpeed, [0.05, 0.1, 0.15])),
                ("attack_range".into(), ShardSocket::new(ShardType::Reach, "Attack range", ModifierType::MaxAttackRange, [1., 2., 3.])),
                ("damage".into(), ShardSocket::new(ShardType::Strength, "Damage", ModifierType::AttackDamage, [5., 10., 15.])),
            ],
        }
    }

    pub fn new(grid_position: GridPosition) -> Self {
        Self { grid_position, integrity_points: None, disabled_by_player: None, shooting_timer: None, top_angle: 0. }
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
    pub fn with_top_angle(mut self, angle: f32) -> Self {
        self.top_angle = angle;
        self
    }

    pub fn on_builder_add_spawn_tower_sunlance(
        trigger: On<Add<BuilderTowerSunlance>>,
        mut commands: Commands,
        almanach: Res<Almanach>,
        builders: Query<&BuilderTowerSunlance>,
    ) {
        let entity = trigger.entity;
        let Ok(builder) = builders.get(entity) else { return; };

        let building_info = almanach.get_building_info(BuildingType::Tower(TowerType::Sunlance));
        let area = GridArea::new(builder.grid_position, building_info.grid_imprint);
        let world_size = area.imprint.world_size();
        let facing = EdgeSide::nearest_to_angle(builder.top_angle);

        commands.entity(entity)
            .remove::<BuilderTowerSunlance>()
            .insert_some(building_info.attack_range)
            .insert_some(builder.integrity_points)
            .insert_some(builder.disabled_by_player)
            .insert_some(builder.shooting_timer.clone())
            .insert((
                TowerSunlance,
                LaneReach { step: beam_step },
                building_info.world_sprite(),
                area,
                TowerTopRotation { current_angle: facing.angle() },
                SunlanceState::Settled(facing),
                NeedsPower,
                related![Indicators[
                    IndicatorType::NoPower,
                    IndicatorType::DisabledByPlayer,
                ]],
                related![EffectInstances[
                    (building_info.baseline.clone(), BaselineEffect),
                ]],
                related![GeneratedSunlanceBeam[SunlanceBeam::default()]],
                related![TowerTop[(
                    Sprite {
                        image: building_info.top_sprite.clone().expect("Sunlance Tower defines a top sprite"),
                        custom_size: Some(Vec2::new(world_size.x * 1.52 * 0.5, world_size.y * 0.5)),
                        ..default()
                    },
                    Anchor(Vec2::new(-0.20, 0.0)),
                    Transform::from_translation(area.world_center().extend(0.)),
                )]],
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

/// Terrain interaction rules for a Sunlance beam travelling at ground height toward `side`:
/// - Flat open ground: hits `OnGround` and continues.
/// - Open ground without a flat floor (pits, excavated ramps): passes over without hitting.
/// - Wall ramp rising in the beam's direction (`high_side == side`): hits `OnElevation` and stops.
/// - Any other wall or building: blocked before entering the cell.
fn beam_step(obstacle_grid: &ObstacleGrid, coords: GridCoords, side: EdgeSide) -> RayStep {
    let cell = obstacle_grid.cell(coords);
    match cell.on_ground {
        GridStructure::Empty if cell.has_flat_ground() => RayStep::new(&[AltitudeLevel::OnGround], true),
        GridStructure::Empty => RayStep::CROSSED,
        GridStructure::Wall { shape: StructureShape::Ramp { high_side }, .. } if high_side == side => RayStep::new(&[AltitudeLevel::OnElevation], false),
        _ => RayStep::BLOCKED,
    }
}

/// Advances each active Sunlance tower's state machine: selects a target lane, steps ratchet
/// rotation, fires when settled and reloaded, and returns to `Settled` when a burst finishes.
fn drive_sunlances(
    mut commands: Commands,
    time: Res<Time>,
    target_query: TargetQuery,
    mut towers: Query<
        (Entity, &SunlanceState, &mut SunlanceRatchet, &mut TowerTopRotation, &TowerShootingTimer, &Reach, AttackAreaRange, &GeneratedSunlanceBeam),
        Without<TargetingPaused>,
    >,
    beams: Query<&SunlanceBeam>,
) {
    for (tower, &state, mut ratchet, mut top_rotation, shooting_timer, reach, attack_range, generated_beam) in towers.iter_mut() {
        let next_state = match state {
            SunlanceState::Settled(facing) => {
                let range = attack_range.area_range();
                let mut lanes = LaneTargets::default();
                for candidate in target_query.in_reach(reach, TargetKinds::WISP) {
                    let Some(side) = range.lane_of(candidate.position.coords) else { continue; };
                    lanes.add(side, candidate.distance);
                }
                if lanes.holds(facing) {
                    if !shooting_timer.0.is_finished() { continue; }
                    SunlanceState::Firing(facing)
                } else {
                    let Some(to) = lanes.next_flick(facing) else { continue; };
                    ratchet.start();
                    SunlanceState::Ratcheting { from: facing, to }
                }
            }
            SunlanceState::Ratcheting { from, to } => {
                if let Some(turn) = ratchet.advance(time.delta_secs()) {
                    let turn_direction = if to == from.counter_clockwise() { 1. } else { -1. };
                    top_rotation.current_angle = from.angle() + turn_direction * turn;
                    continue;
                }
                top_rotation.current_angle = to.angle();
                SunlanceState::Settled(to)
            }
            SunlanceState::Firing(side) => {
                let Ok(beam) = beams.get(generated_beam.beam()) else { continue; };
                if beam.lit_side().is_some() { continue; }
                SunlanceState::Settled(side)
            }
        };
        commands.entity(tower).insert(next_state);
    }
}

/// Syncs the beam and reload timer to [`SunlanceState`] transitions: starts the beam and
/// resets/pauses reload on `Firing`; stops the beam and resumes reload on any other state.
fn on_insert_sunlance_state_apply(
    trigger: On<Insert<SunlanceState>>,
    mut beams: Query<&mut SunlanceBeam>,
    mut towers: Query<(&SunlanceState, &mut TowerShootingTimer, &GeneratedSunlanceBeam)>,
) {
    let Ok((&state, mut shooting_timer, generated_beam)) = towers.get_mut(trigger.entity) else { return; };
    let Ok(mut beam) = beams.get_mut(generated_beam.beam()) else { return; };
    if let SunlanceState::Firing(side) = state {
        beam.fire(side);
        shooting_timer.0.reset();
        shooting_timer.0.pause();
    } else {
        beam.put_out();
        shooting_timer.0.unpause();
    }
}

/// Returns a firing Sunlance to [`SunlanceState::Settled`] when paused so its beam shuts off immediately.
fn on_add_targeting_paused_settle_sunlance(
    trigger: On<Add<TargetingPaused>>,
    mut commands: Commands,
    towers: Query<&SunlanceState>,
) {
    let Ok(&SunlanceState::Firing(side)) = towers.get(trigger.entity) else { return; };
    commands.entity(trigger.entity).insert(SunlanceState::Settled(side));
}

fn on_tower_sunlance_place_request_do_so(
    trigger: On<PlaceRequest>,
    mut rules: BuildingPlacementRules,
    placement_sessions: Query<(&PlacementObject, Option<&GridArea>), With<PlacementSession>>,
) {
    let Ok((&PlacementObject(MapObject::Building(building_type @ BuildingType::Tower(TowerType::Sunlance))), area)) = placement_sessions.get(trigger.placement_session) else { return };
    let outcome = area.ok_or(PlaceResult::InvalidSession).and_then(|&area| rules.place(building_type, area, BuilderTowerSunlance::new));
    trigger.report(&mut rules.commands, outcome);
}

#[log_tags(Tag::GameSave)]
fn collect_tower_sunlances(
    towers: Query<(Entity, &GridArea, &IntegrityPoints, Has<DisabledByPlayer>, &TowerShootingTimer, &TowerTopRotation), With<TowerSunlance>>,
    mut save: SaveWriter,
) {
    if towers.is_empty() { return; }

    #[debug_dev("Saving {} tower sunlances", rows.len())]
    let rows: Vec<(u32, GridPosition, f32, bool, f32, f32)> = towers
        .iter()
        .map(|(entity, area, integrity_points, disabled_by_player, shooting_timer, top_rotation)| {
            (
                entity.index_u32(),
                area.origin,
                integrity_points.current,
                disabled_by_player,
                shooting_timer.0.elapsed_secs(),
                top_rotation.current_angle,
            )
        })
        .collect();
    save.submit(move |ctx| {
        for (id, grid_position, integrity_points, disabled_by_player, shooting_elapsed, top_angle) in rows {
            ctx.save_marker("tower_sunlances", id)?;
            ctx.save_grid_position(id, grid_position)?;
            ctx.save_integrity_points(id, integrity_points)?;
            ctx.save_shooting_elapsed(id, shooting_elapsed)?;
            ctx.save_top_angle(id, top_angle)?;
            if disabled_by_player {
                ctx.save_disabled_by_player(id)?;
            }
        }
        Ok(())
    });
}

fn load_tower_sunlances(ctx: &mut LoadContext) -> LoadResult {
    ctx.for_each_entity("SELECT id FROM tower_sunlances", |ctx, old_id, entity, _| {
        let grid_position = ctx.grid_position(old_id)?;
        let integrity_points = ctx.integrity_points(old_id)?;
        let disabled_by_player = ctx.disabled_by_player(old_id)?;
        let shooting_elapsed = ctx.shooting_elapsed(old_id)?;
        let top_angle = ctx.top_angle(old_id)?;
        let builder = BuilderTowerSunlance::new(grid_position)
            .with_integrity_points(integrity_points)
            .with_disabled_by_player(disabled_by_player)
            .with_shooting_elapsed(shooting_elapsed)
            .with_top_angle(top_angle);
        ctx.insert(entity, builder);
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use map_objects::{prelude::ExcavationShape, wall_style::WallStyleKey};

    use super::*;

    const BOUNDS: Bounds = Bounds::new(40, 30);

    fn wall(obstacle_grid: &mut ObstacleGrid, coords: GridCoords, shape: StructureShape) {
        obstacle_grid.imprint_wall(GridArea::cell(coords.at(AltitudeLevel::OnGround)), Entity::PLACEHOLDER, WallStyleKey(0), shape);
    }

    fn ramp(high_side: EdgeSide) -> StructureShape {
        StructureShape::Ramp { high_side }
    }

    fn hollowed(sides: EdgeSides) -> StructureShape {
        StructureShape::Flat { hollowed_sides: sides }
    }

    fn lanes(targets: &[(EdgeSide, f32)]) -> LaneTargets {
        let mut lanes = LaneTargets::default();
        for &(side, distance) in targets { lanes.add(side, distance); }
        lanes
    }

    #[test]
    fn turret_keeps_a_lane_holding_a_target() {
        assert_eq!(lanes(&[(EdgeSide::Right, 4.), (EdgeSide::Top, 1.)]).next_flick(EdgeSide::Right), None);
        assert_eq!(lanes(&[]).next_flick(EdgeSide::Right), None, "no targets anywhere");
    }

    #[test]
    fn turret_flicks_into_the_closest_lane_by_turns() {
        assert_eq!(lanes(&[(EdgeSide::Bottom, 4.), (EdgeSide::Left, 1.)]).next_flick(EdgeSide::Right), Some(EdgeSide::Bottom), "a side lane before a nearer target behind");
        assert_eq!(lanes(&[(EdgeSide::Top, 3.), (EdgeSide::Bottom, 2.), (EdgeSide::Bottom, 4.)]).next_flick(EdgeSide::Right), Some(EdgeSide::Bottom), "both side lanes: the nearer target");
        assert_eq!(lanes(&[(EdgeSide::Top, 2.), (EdgeSide::Bottom, 2.)]).next_flick(EdgeSide::Right), Some(EdgeSide::Top), "a tie goes counter-clockwise");
        assert_eq!(lanes(&[(EdgeSide::Left, 3.)]).next_flick(EdgeSide::Right), Some(EdgeSide::Top), "only behind: counter-clockwise through a side lane");
        assert_eq!(lanes(&[(EdgeSide::Right, 3.)]).next_flick(EdgeSide::Bottom), Some(EdgeSide::Right));
    }

    #[test]
    fn ratchet_strains_then_flicks_a_quarter_turn() {
        let mut ratchet = SunlanceRatchet::default();
        ratchet.start();
        assert_eq!(ratchet.advance(0.), Some(0.));
        let mut turns = Vec::new();
        while let Some(turn) = ratchet.advance(0.01) { turns.push(turn); }
        let straining_until = ((RATCHET_WIND_UP + RATCHET_STRAIN) / 0.01) as usize;
        assert!(turns[..straining_until].iter().all(|&turn| turn <= RATCHET_STRAIN_ANGLE + RATCHET_TREMOR_ANGLE), "held at the catch until the flick");
        assert!(turns.iter().all(|&turn| (0. ..FRAC_PI_2).contains(&turn)));
        assert!(ratchet.elapsed >= RATCHET_WIND_UP + RATCHET_STRAIN + RATCHET_FLICK);
    }

    #[test]
    fn beam_runs_at_ground_height() {
        let mut obstacle_grid = ObstacleGrid::new_with_size(BOUNDS);
        let at = |x| GridCoords::new(x, 15);
        let ore = at(1);
        let pit = at(2);
        let excavated_ramp = at(3);
        let tunnel = at(4);
        let refilled = at(5);
        obstacle_grid.imprint_dark_ore(GridArea::cell(ore.at(AltitudeLevel::Underground)), Entity::PLACEHOLDER);
        obstacle_grid.excavate(pit, ExcavationShape::Pit);
        obstacle_grid.excavate(excavated_ramp, ExcavationShape::Shaped(ramp(EdgeSide::Left)));
        obstacle_grid.excavate(tunnel, ExcavationShape::Shaped(hollowed(EdgeSides::NONE.with(EdgeSide::Left).with(EdgeSide::Right))));
        obstacle_grid.excavate(refilled, ExcavationShape::Shaped(StructureShape::default()));

        let ground = RayStep::new(&[AltitudeLevel::OnGround], true);
        assert_eq!(beam_step(&obstacle_grid, at(0), EdgeSide::Right), ground, "open ground");
        assert_eq!(beam_step(&obstacle_grid, ore, EdgeSide::Right), ground, "ore");
        assert_eq!(beam_step(&obstacle_grid, pit, EdgeSide::Right), RayStep::CROSSED, "pit");
        assert_eq!(beam_step(&obstacle_grid, excavated_ramp, EdgeSide::Right), RayStep::CROSSED, "excavated ramp met at its crest");
        assert_eq!(beam_step(&obstacle_grid, excavated_ramp, EdgeSide::Left), RayStep::CROSSED, "excavated ramp met at its foot");
        assert_eq!(beam_step(&obstacle_grid, tunnel, EdgeSide::Right), ground, "tunnel beneath");
        assert_eq!(beam_step(&obstacle_grid, refilled, EdgeSide::Right), ground, "refilled excavation");
    }

    #[test]
    fn beam_ends_at_walls_and_buildings() {
        let mut obstacle_grid = ObstacleGrid::new_with_size(BOUNDS);
        let solid = GridCoords::new(1, 15);
        let walled_tunnel = GridCoords::new(2, 15);
        let rising_right = GridCoords::new(3, 15);
        let building = GridCoords::new(4, 15);
        wall(&mut obstacle_grid, solid, StructureShape::default());
        wall(&mut obstacle_grid, walled_tunnel, hollowed(EdgeSides::NONE.with(EdgeSide::Left).with(EdgeSide::Right)));
        wall(&mut obstacle_grid, rising_right, ramp(EdgeSide::Right));
        obstacle_grid.imprint_building(GridArea::cell(building.at(AltitudeLevel::OnGround)), Entity::PLACEHOLDER, BuildingType::Tower(TowerType::Sunlance));

        assert_eq!(beam_step(&obstacle_grid, solid, EdgeSide::Right), RayStep::BLOCKED, "wall");
        assert_eq!(beam_step(&obstacle_grid, walled_tunnel, EdgeSide::Right), RayStep::BLOCKED, "wall with a tunnel along the lane");
        assert_eq!(beam_step(&obstacle_grid, building, EdgeSide::Right), RayStep::BLOCKED, "building");
        assert_eq!(beam_step(&obstacle_grid, rising_right, EdgeSide::Right), RayStep::new(&[AltitudeLevel::OnElevation], false), "wall ramp rising along the lane");
        for side in [EdgeSide::Left, EdgeSide::Top, EdgeSide::Bottom] {
            assert_eq!(beam_step(&obstacle_grid, rising_right, side), RayStep::BLOCKED, "wall ramp met moving {side:?}");
        }
    }

    #[test]
    fn beam_lane_counts_crossed_cells_and_ends_on_a_rising_ramp() {
        let mut obstacle_grid = ObstacleGrid::new_with_size(BOUNDS);
        // A 3×3 tower spanning (10, 14)..=(12, 16); its right lane runs along y = 15 from x = 13.
        let area = GridArea::new(GridCoords::new(10, 14).at(AltitudeLevel::OnGround), GridImprint::square(3));
        let at = |x| GridCoords::new(x, 15);
        obstacle_grid.excavate(at(14), ExcavationShape::Pit);
        wall(&mut obstacle_grid, at(16), ramp(EdgeSide::Right));
        // A wall on the left lane, two cells out.
        wall(&mut obstacle_grid, GridCoords::new(8, 15), StructureShape::default());
        let range = AreaRange { range_type: RangeType::Lanes(EdgeSides::ALL), area, min: 0., max: 6. };
        let mut reach = Reach::default();
        reach.rebuild(&obstacle_grid).fill_rays(range, beam_step).finish();

        assert!(reach.cell(at(13)).is_in_reach_on(AltitudeLevel::OnGround));
        assert!(!reach.cell(at(14)).is_in_reach(), "pit passed over");
        assert_eq!(reach.cell(at(15)).distance, 3., "the pit counts toward the length");
        let ramp_cell = reach.cell(at(16));
        assert!(ramp_cell.is_in_reach_on(AltitudeLevel::OnElevation) && !ramp_cell.is_in_reach_on(AltitudeLevel::OnGround));
        assert!(ramp_cell.edge && ramp_cell.distance == 4.);
        assert!(!reach.cell(at(17)).is_in_reach(), "the rising ramp ends the beam");

        assert!(reach.cell(at(9)).is_in_reach() && reach.cell(at(9)).edge, "last cell before the wall");
        assert!(!reach.cell(at(8)).is_in_reach() && !reach.cell(at(7)).is_in_reach(), "the wall ends the beam before it");

        assert_eq!(reach.cell(GridCoords::new(11, 22)).distance, 6., "open lane runs its full length");
        assert!(!reach.cell(GridCoords::new(11, 23)).is_in_reach());
        assert!(!reach.cell(GridCoords::new(13, 16)).is_in_reach(), "off every lane");
    }
}
