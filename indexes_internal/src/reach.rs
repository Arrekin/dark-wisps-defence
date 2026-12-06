use bevy::prelude::*;

use alteration::modifiers::prelude::{AttackAreaRange, AttackRangeType, MaxAttackRange, MinAttackRange};
use game_core::prelude::AltitudeLevel;
use grids::{GridVersion, ObstacleChangeSystems};
use indexes::{obstacles::ObstacleGrid, reach::{AreaReach, LaneReach, Reach, ReachSyncSystems}};

pub(crate) struct ReachPlugin;
impl Plugin for ReachPlugin {
    fn build(&self, app: &mut App) {
        app
            .configure_sets(Update, ReachSyncSystems.after(ObstacleChangeSystems))
            .add_systems(Update, (rebuild_area_reaches, rebuild_lane_reaches).in_set(ReachSyncSystems))
            .add_observer(on_insert_reach_input_rebuild_area_reach)
            .add_observer(on_insert_reach_input_rebuild_lane_reach);
    }
}

/// Rebuilds the seeker's area reach when an attack range stat or its `AreaReach` is inserted.
fn on_insert_reach_input_rebuild_area_reach(
    trigger: On<Insert<(AttackRangeType, MinAttackRange, MaxAttackRange, AreaReach)>>,
    obstacle_grid: Res<ObstacleGrid>,
    mut seekers: Query<(&mut Reach, &AreaReach, AttackAreaRange)>,
) {
    let Ok((mut reach, area_reach, attack_range)) = seekers.get_mut(trigger.entity) else { return; };
    reach.rebuild(&obstacle_grid).fill_area_range(attack_range.area_range(), area_reach.altitude).finish();
}

/// Rebuilds the seeker's lane reach when an attack range stat or its `LaneReach` is inserted.
fn on_insert_reach_input_rebuild_lane_reach(
    trigger: On<Insert<(AttackRangeType, MinAttackRange, MaxAttackRange, LaneReach)>>,
    obstacle_grid: Res<ObstacleGrid>,
    mut seekers: Query<(&mut Reach, &LaneReach, AttackAreaRange)>,
) {
    let Ok((mut reach, lane_reach, attack_range)) = seekers.get_mut(trigger.entity) else { return; };
    reach.rebuild(&obstacle_grid).fill_rays(attack_range.area_range(), lane_reach.step).finish();
}

/// Rebuilds `TopLevel` area reaches when terrain changes.
fn rebuild_area_reaches(
    obstacle_grid: Res<ObstacleGrid>,
    mut seekers: Query<(&mut Reach, &AreaReach, AttackAreaRange)>,
    mut built_version: Local<GridVersion>,
) {
    if *built_version == obstacle_grid.version { return; }
    *built_version = obstacle_grid.version;
    for (mut reach, area_reach, attack_range) in seekers.iter_mut() {
        if area_reach.altitude != AltitudeLevel::TopLevel { continue; }
        reach.rebuild(&obstacle_grid).fill_area_range(attack_range.area_range(), area_reach.altitude).finish();
    }
}

/// Rebuilds lane reaches when terrain changes.
fn rebuild_lane_reaches(
    obstacle_grid: Res<ObstacleGrid>,
    mut seekers: Query<(&mut Reach, &LaneReach, AttackAreaRange)>,
    mut built_version: Local<GridVersion>,
) {
    if *built_version == obstacle_grid.version { return; }
    *built_version = obstacle_grid.version;
    for (mut reach, lane_reach, attack_range) in seekers.iter_mut() {
        reach.rebuild(&obstacle_grid).fill_rays(attack_range.area_range(), lane_reach.step).finish();
    }
}
