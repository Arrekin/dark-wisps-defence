use std::time::Duration;

use bevy::prelude::*;

use almanach::prelude::*;
use alteration::modifiers::prelude::*;
use buildings::prelude::*;
use game_core::prelude::*;
use grids::placement::PlacementFeedbackSystems;
use indexes::prelude::*;
use logging::prelude::*;
use states::prelude::*;
use targeting::{TargetLock, Targetable, TargetingPaused, TargetingSystems};
use visuals::prelude::*;

use crate::common::*;

pub(crate) struct CommonSystemsPlugin;
impl Plugin for CommonSystemsPlugin {
    fn build(&self, app: &mut App) {
        app
            .add_systems(PreUpdate, (
                tick_shooting_timers,
                destroy_dead_buildings,
            ).run_if(in_state(GameState::Running)))
            .configure_sets(Update, TowerAimSystems.after(TargetingSystems))
            .add_systems(Update, (
                drive_smooth_turrets.run_if(in_state(GameState::Running)),
                rotate_tower_top,
            ).chain().in_set(TowerAimSystems))
            .add_systems(Update, BuildingPlacementRules::update_feedback.in_set(PlacementFeedbackSystems))
            .add_observer(on_begin_placing_set_up_building_placement_session)
            .add_observer(on_grid_placer_changed_highlight_area_suppliers)
            .add_observer(on_grid_placer_changed_highlight_attack_range)
            .add_observer(on_insert_focused_map_object_highlight_tower_range)
            .add_observer(on_remove_focused_map_object_clear_tower_range_highlight)
            .add_observer(on_building_destroy_request_do_so)
            .add_observer(on_insert_building_imprint_on_obstacle_grid)
            .add_observer(on_discard_building_deprint_from_obstacle_grid)
            .add_observer(on_insert_is_operational_update_obstacle_grid)
            .add_observer(on_remove_is_operational_update_obstacle_grid)
            .add_observer(on_insert_attack_speed_sync_shooting_timer)
            .add_observer(on_remove_is_operational_reset_shooting_timer)
            .add_observer(on_add_is_operational_resume_targeting)
            .add_observer(on_remove_is_operational_pause_targeting)
            .add_observer(on_object_face_request_draw_building);
    }
}

fn on_insert_attack_speed_sync_shooting_timer(
    trigger: On<Insert<AttackSpeed>>,
    mut timers: Query<(&mut TowerShootingTimer, &AttackSpeed)>,
) {
    let Ok((mut timer, attack_speed)) = timers.get_mut(trigger.entity) else { return; };
    if attack_speed.get() == 0. { return; }
    timer.0.set_duration(Duration::from_secs_f32(1. / attack_speed.get()));
}

/// A tower that stops being operational loses its reload progress.
fn on_remove_is_operational_reset_shooting_timer(
    trigger: On<Remove<IsOperational>>,
    mut timers: Query<&mut TowerShootingTimer>,
) {
    let Ok(mut timer) = timers.get_mut(trigger.entity) else { return; };
    timer.0.reset();
}

fn tick_shooting_timers(
    time: Res<Time>,
    mut shooting_timers: Query<&mut TowerShootingTimer, With<IsOperational>>,
) {
    shooting_timers.iter_mut().for_each(|mut timer| { timer.0.tick(time.delta()); });
}

fn destroy_dead_buildings(
    mut commands: Commands,
    buildings: Query<(Entity, &IntegrityPoints), With<Building>>,
) {
    for (entity, integrity_points) in buildings.iter() {
        if integrity_points.is_dead() {
            commands.trigger(BuildingDestroyRequest(entity));
        }
    }
}

fn rotate_tower_top(
    towers: Query<(&TowerTopRotation, &TowerTop), (With<Tower>, Changed<TowerTopRotation>)>,
    mut tower_tops: Query<&mut Transform, With<TowerTopOf>>,
) {
    for (tower_top_rotation, tower_top) in towers.iter() {
        let Ok(mut tower_top_transform) = tower_tops.get_mut(tower_top.top()) else { continue; };
        tower_top_transform.rotation = Quat::from_rotation_z(tower_top_rotation.current_angle);
    }
}

/// Turns each [`SmoothTurret`] not in [`TurretHold`] toward its locked entity.
fn drive_smooth_turrets(
    time: Res<Time>,
    mut towers: Query<(&mut TowerTopRotation, &TurnSpeed, &TargetLock, &Transform), (With<SmoothTurret>, Without<TurretHold>)>,
    targets: Query<&Transform, With<Targetable>>,
) {
    for (mut rotation, turn_speed, lock, tower_transform) in towers.iter_mut() {
        let Some(target_transform) = lock.entity().and_then(|target| targets.get(target).ok()) else { continue; };
        let angle_delta = rotation.angle_to(target_transform.translation.xy() - tower_transform.translation.xy());

        let rotation_delta = turn_speed.get() * time.delta_secs();
        let turn = angle_delta.clamp(-rotation_delta, rotation_delta);
        // Writing only an actual turn keeps `Changed<TowerTopRotation>` quiet for towers on target.
        if turn == 0. { continue; }
        rotation.current_angle += turn;
    }
}

/// A tower that becomes operational resumes targeting.
fn on_add_is_operational_resume_targeting(
    trigger: On<Add<IsOperational>>,
    mut commands: Commands,
    towers: Query<(), With<Tower>>,
) {
    if !towers.contains(trigger.entity) { return; }
    commands.entity(trigger.entity).remove::<TargetingPaused>();
}

/// A tower that stops being operational pauses targeting and drops its lock.
fn on_remove_is_operational_pause_targeting(
    trigger: On<Remove<IsOperational>>,
    mut commands: Commands,
    towers: Query<Has<TargetLock>, With<Tower>>,
) {
    if trigger.trigger().new_archetype.is_none() { return; }
    let Ok(has_lock) = towers.get(trigger.entity) else { return; };
    let mut tower_commands = commands.entity(trigger.entity);
    tower_commands.insert(TargetingPaused);
    if has_lock { tower_commands.insert_if_neq(TargetLock::None); }
}

#[log_tags(Tag::Build)]
fn on_insert_building_imprint_on_obstacle_grid(
    trigger: On<Insert<Building>>,
    mut obstacle_grid: ResMut<ObstacleGrid>,
    buildings: Query<(&GridArea, &BuildingType), With<Building>>,
) {
    let entity = trigger.entity;
    #[warn_dev("Building {entity} has no area or BuildingType; not imprinted on the obstacle grid")]
    let Ok((area, building_type)) = buildings.get(entity) else { return; };
    obstacle_grid.imprint_building(*area, entity, *building_type);
}

fn on_insert_is_operational_update_obstacle_grid(
    trigger: On<Insert<IsOperational>>,
    mut obstacle_grid: ResMut<ObstacleGrid>,
    buildings: Query<&GridArea, With<Building>>,
) {
    let Ok(area) = buildings.get(trigger.entity) else { return; };
    obstacle_grid.set_building_operational(*area, trigger.entity, true);
}

fn on_remove_is_operational_update_obstacle_grid(
    trigger: On<Remove<IsOperational>>,
    mut obstacle_grid: ResMut<ObstacleGrid>,
    buildings: Query<&GridArea, With<Building>>,
) {
    let Ok(area) = buildings.get(trigger.entity) else { return; };
    obstacle_grid.set_building_operational(*area, trigger.entity, false);
}

fn on_discard_building_deprint_from_obstacle_grid(
    trigger: On<Discard<Building>>,
    mut obstacle_grid: ResMut<ObstacleGrid>,
    buildings: Query<&GridArea, With<Building>>,
) {
    let Ok(area) = buildings.get(trigger.entity) else { return; };
    obstacle_grid.deprint(*area);
}

#[log_tags(Tag::Build)]
fn on_building_destroy_request_do_so(
    trigger: On<BuildingDestroyRequest>,
    mut commands: Commands,
    almanach: Res<Almanach>,
    buildings: Query<(&GridArea, &BuildingType), With<Building>>,
) {
    let building_to_destroy = trigger.0;
    let Ok((area, building_type)) = buildings.get(building_to_destroy) else { return; };

    #[info_player("'{}' destroyed at {}", almanach.get_building_info(*building_type).name, area.origin)]
    commands.entity(building_to_destroy).despawn();
    commands.spawn_batch(area.positions().map(BuilderExplosion));
}
