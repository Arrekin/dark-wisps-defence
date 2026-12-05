use bevy::prelude::*;

use game_core::prelude::MapInfo;
use indexes::targets::TargetGrid;
use states::prelude::MapLoadingStage;

pub(crate) struct TargetGridPlugin;
impl Plugin for TargetGridPlugin {
    fn build(&self, app: &mut App) {
        app
            .init_resource::<TargetGrid>()
            .add_systems(OnExit(MapLoadingStage::LoadMapInfo), create_target_grid);
    }
}

fn create_target_grid(
    mut commands: Commands,
    map_info: Res<MapInfo>,
) {
    commands.insert_resource(TargetGrid::new_with_size(map_info.grid_bounds));
}
