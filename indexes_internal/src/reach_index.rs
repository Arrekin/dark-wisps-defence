use bevy::prelude::*;

use game_core::prelude::MapInfo;
use indexes::{reach::{Reach, ReachChanged}, reach_index::{ReachIndex, ReachKind, SkipIndexingReach}};
use states::prelude::MapLoadingStage;

pub(crate) struct ReachIndexPlugin;
impl Plugin for ReachIndexPlugin {
    fn build(&self, app: &mut App) {
        app
            .init_resource::<ReachIndex>()
            .add_systems(OnExit(MapLoadingStage::LoadMapInfo), |mut commands: Commands, map_info: Res<MapInfo>| { commands.insert_resource(ReachIndex::new_with_size(map_info.grid_bounds)); })
            .add_observer(on_reach_changed_update_reach_index)
            .add_observer(on_remove_reach_remove_from_reach_index);
    }
}

fn on_reach_changed_update_reach_index(
    trigger: On<ReachChanged>,
    mut reach_index: ResMut<ReachIndex>,
    reaches: Query<(&ReachKind, &Reach), Without<SkipIndexingReach>>,
) {
    let Ok((&kind, reach)) = reaches.get(trigger.entity) else { return; };
    reach_index.upsert(trigger.entity, kind, reach);
}

fn on_remove_reach_remove_from_reach_index(
    trigger: On<Remove<Reach>>,
    mut reach_index: ResMut<ReachIndex>,
) {
    reach_index.remove(trigger.entity);
}
