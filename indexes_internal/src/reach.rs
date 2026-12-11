use bevy::prelude::*;

use alteration::modifiers::prelude::AttackRange;
use game_core::prelude::GridArea;
use grids::{GridVersion, ObstacleChangeSystems};
use indexes::{obstacles::ObstacleGrid, reach::{Reach, ReachChanged, ReachScratch, ReachSource, ReachSyncSystems}};

pub(crate) struct ReachPlugin;
impl Plugin for ReachPlugin {
    fn build(&self, app: &mut App) {
        app
            .configure_sets(Update, ReachSyncSystems.after(ObstacleChangeSystems))
            .add_systems(Update, rebuild_reaches.in_set(ReachSyncSystems))
            .add_observer(on_insert_attack_range_update_reach_source);
    }
}

/// Syncs updated [`AttackRange`] min/max limits into the entity's [`ReachSource`].
fn on_insert_attack_range_update_reach_source(
    trigger: On<Insert<AttackRange>>,
    mut commands: Commands,
    sources: Query<(&ReachSource, &AttackRange)>,
) {
    let Ok((&source, attack_range)) = sources.get(trigger.entity) else { return; };
    commands.entity(trigger.entity).insert(ReachSource { min: attack_range.min, max: attack_range.max, ..source });
}

/// Rebuilds reaches whose [`ReachSource`] or [`GridArea`] changed, plus terrain-dependent reaches
/// when [`ObstacleGrid`] changes.
fn rebuild_reaches(
    mut commands: Commands,
    obstacle_grid: Res<ObstacleGrid>,
    mut reaches: Query<(Entity, &mut Reach, Ref<ReachSource>, Ref<GridArea>)>,
    mut built_version: Local<GridVersion>,
    mut scratch: Local<ReachScratch>,
) {
    let terrain_changed = *built_version != obstacle_grid.version;
    *built_version = obstacle_grid.version;
    for (entity, mut reach, source, area) in reaches.iter_mut() {
        let is_stale = source.is_changed() || area.is_changed() || (terrain_changed && source.rule.reads_terrain());
        if is_stale && reach.rebuild(*source, *area, &obstacle_grid, &mut scratch) {
            commands.trigger(ReachChanged { entity });
        }
    }
}
