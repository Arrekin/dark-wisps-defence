//! # Targeting Internal
//!
//! Registers and removes [`Targetable`] entities in [`TargetGrid`] on lifecycle transitions and
//! runs [`AutoTarget`] acquisition.

use bevy::prelude::*;

use alteration::modifiers::prelude::AttackAreaRange;
use game_core::prelude::GridArea;
use indexes::{reach::{Reach, ReachSyncSystems}, targets::TargetGrid};
use states::prelude::GameState;
use targeting::{AutoTarget, TargetLock, TargetQuery, Targetable, TargetingPaused, TargetingSystems};

pub struct TargetingPlugin;
impl Plugin for TargetingPlugin {
    fn build(&self, app: &mut App) {
        app
            .configure_sets(Update, TargetingSystems.after(ReachSyncSystems))
            .add_systems(Update, acquire_auto_targets.in_set(TargetingSystems).run_if(in_state(GameState::Running)))
            .add_observer(on_insert_targetable_insert_into_target_grid)
            .add_observer(on_discard_targetable_remove_from_target_grid);
    }
}

fn on_insert_targetable_insert_into_target_grid(
    trigger: On<Insert<Targetable>>,
    mut target_grid: ResMut<TargetGrid>,
    targetables: Query<(&Targetable, &GridArea)>,
) {
    let Ok((targetable, area)) = targetables.get(trigger.entity) else { return; };
    target_grid.insert(*area, trigger.entity, targetable.0);
}

fn on_discard_targetable_remove_from_target_grid(
    trigger: On<Discard<Targetable>>,
    mut target_grid: ResMut<TargetGrid>,
    targetables: Query<&GridArea>,
) {
    let Ok(area) = targetables.get(trigger.entity) else { return; };
    target_grid.remove(*area, trigger.entity);
}

/// Holds each auto-targeting seeker's lock while its target stays in reach, and otherwise locks on
/// the nearest target. The seeker's attack range is the range its reach was built from.
fn acquire_auto_targets(
    mut commands: Commands,
    target_query: TargetQuery,
    seekers: Query<(Entity, &AutoTarget, &Reach, &TargetLock, AttackAreaRange), Without<TargetingPaused>>,
) {
    for (seeker, auto_target, reach, &lock, attack_range) in seekers.iter() {
        let range = attack_range.area_range();
        if let TargetLock::Entity(target) = lock && target_query.is_target_in_reach(reach, target, auto_target.kinds, &range) {
            continue;
        }
        let new_lock = target_query.nearest_in_reach(reach, auto_target.kinds, &range).map_or(TargetLock::None, |candidate| TargetLock::Entity(candidate.entity));
        commands.entity(seeker).insert_if_neq(new_lock);
    }
}

#[cfg(test)]
mod tests {
    use bevy::ecs::system::RunSystemOnce;

    use alteration::modifiers::prelude::{AttackRangeType, MaxAttackRange, MinAttackRange};
    use game_core::prelude::{AltitudeLevel, AreaRange, Bounds, CELL_SIZE, GridCoords, GridImprint, Property, RangeType};
    use indexes::{obstacles::ObstacleGrid, targets::{TargetKind, TargetKinds}};

    use super::*;

    const BOUNDS: Bounds = Bounds::new(40, 30);

    fn test_app() -> App {
        let mut app = App::new();
        app
            .insert_resource(ObstacleGrid::new_with_size(BOUNDS))
            .insert_resource(TargetGrid::new_with_size(BOUNDS))
            .add_systems(Update, acquire_auto_targets)
            .add_observer(on_insert_targetable_insert_into_target_grid)
            .add_observer(on_discard_targetable_remove_from_target_grid);
        app
    }

    /// Spawns a seeker on the ground whose reach and attack range stats both come from `range`.
    fn spawn_seeker(app: &mut App, auto_target: AutoTarget, range: AreaRange) -> Entity {
        let mut reach = Reach::default();
        reach.rebuild(AltitudeLevel::OnGround, app.world().resource::<ObstacleGrid>()).fill_area_range(range).finish();
        app.world_mut().spawn((
            auto_target,
            reach,
            range.area,
            AttackRangeType(range.range_type),
            MinAttackRange::new(range.min),
            MaxAttackRange::new(range.max),
        )).id()
    }

    fn lock(app: &App, seeker: Entity) -> TargetLock {
        *app.world().get::<TargetLock>(seeker).expect("seeker has a lock")
    }

    fn spawn_target(world: &mut World, kind: TargetKind, area: GridArea, world_position: Vec2) -> Entity {
        world.spawn((Targetable(kind), area, Transform::from_translation(world_position.extend(0.)))).id()
    }

    #[test]
    fn targetable_observers_sync_insert_replace_and_despawn() {
        let mut app = test_app();
        let area = GridArea::cell(GridCoords::new(5, 5).at(AltitudeLevel::OnGround));
        let entity = spawn_target(app.world_mut(), TargetKind::Wisp, area, area.world_center());
        assert_eq!(app.world().resource::<TargetGrid>().targets_at(area.origin, TargetKinds::WISP).count(), 1);

        // Replacing Targetable unlists the old kind and inserts the new one.
        app.world_mut().entity_mut(entity).insert(Targetable(TargetKind::Building));
        assert_eq!(app.world().resource::<TargetGrid>().targets_at(area.origin, TargetKinds::WISP).count(), 0);
        assert_eq!(app.world().resource::<TargetGrid>().targets_at(area.origin, TargetKinds::BUILDING).count(), 1);

        // Despawning removes the entity from TargetGrid.
        app.world_mut().despawn(entity);
        assert_eq!(app.world().resource::<TargetGrid>().targets_at(area.origin, TargetKinds::ALL).count(), 0);
    }

    #[test]
    fn auto_target_keeps_sticky_lock_and_respects_pause() {
        let mut app = test_app();
        let tower_area = GridArea::cell(GridCoords::new(20, 15).at(AltitudeLevel::OnGround));
        let range = AreaRange { range_type: RangeType::Cells, area: tower_area, min: 0., max: 6. };
        let seeker = spawn_seeker(&mut app, AutoTarget::WISPS, range);

        let far_area = GridArea::cell(GridCoords::new(25, 15).at(AltitudeLevel::OnGround));
        let far = spawn_target(app.world_mut(), TargetKind::Wisp, far_area, far_area.world_center());
        app.update();
        assert_eq!(lock(&app, seeker), TargetLock::Entity(far));

        // A nearer wisp enters reach, but the sticky lock holds on `far`.
        let near_area = GridArea::cell(GridCoords::new(21, 15).at(AltitudeLevel::OnGround));
        let near = spawn_target(app.world_mut(), TargetKind::Wisp, near_area, near_area.world_center());
        app.update();
        assert_eq!(lock(&app, seeker), TargetLock::Entity(far));

        // Pausing prevents retargeting even if the locked target disappears.
        app.world_mut().entity_mut(seeker).insert(TargetingPaused);
        app.world_mut().despawn(far);
        app.update();
        assert_eq!(lock(&app, seeker), TargetLock::Entity(far));

        // Resuming acquires `near`.
        app.world_mut().entity_mut(seeker).remove::<TargetingPaused>();
        app.update();
        assert_eq!(lock(&app, seeker), TargetLock::Entity(near));
    }

    #[test]
    fn cell_range_outer_ring_accepts_multi_cell_building_whose_center_is_past_max() {
        let mut app = test_app();
        let tower_area = GridArea::cell(GridCoords::new(10, 10).at(AltitudeLevel::OnGround));
        let range = AreaRange { range_type: RangeType::Cells, area: tower_area, min: 0., max: 3. };
        let seeker = spawn_seeker(&mut app, AutoTarget { kinds: TargetKinds::BUILDING }, range);

        // 3×3 building with left edge at x = 13 (distance 3, edge cell) and center at x = 14 (distance 4).
        let building_area = GridArea::new(GridCoords::new(13, 9).at(AltitudeLevel::OnGround), GridImprint::square(3));
        let building = spawn_target(app.world_mut(), TargetKind::Building, building_area, building_area.world_center());
        app.update();
        assert_eq!(lock(&app, seeker), TargetLock::Entity(building));
    }

    #[test]
    fn circle_range_checks_exact_position_on_edge_cells() {
        let mut app = test_app();
        let tower_area = GridArea::cell(GridCoords::new(20, 15).at(AltitudeLevel::OnGround));
        let range = AreaRange { range_type: RangeType::Circle, area: tower_area, min: 0., max: 4. };
        let seeker = spawn_seeker(&mut app, AutoTarget::WISPS, range);

        // Cell (24, 15) is crossed by radius 4 (spans 3.5..4.5 cells from center).
        let edge_area = GridArea::cell(GridCoords::new(24, 15).at(AltitudeLevel::OnGround));
        let outside_point = tower_area.world_center() + Vec2::new(4.25 * CELL_SIZE, 0.);
        let wisp = spawn_target(app.world_mut(), TargetKind::Wisp, edge_area, outside_point);
        app.update();
        assert_eq!(lock(&app, seeker), TargetLock::None);

        // Moving inside the circle within the same edge cell locks on.
        let inside_point = tower_area.world_center() + Vec2::new(3.75 * CELL_SIZE, 0.);
        app.world_mut().get_mut::<Transform>(wisp).unwrap().translation = inside_point.extend(0.);
        app.update();
        assert_eq!(lock(&app, seeker), TargetLock::Entity(wisp));
    }

    #[test]
    fn query_all_yields_multi_cell_entities_once_and_respects_altitude() {
        let mut app = test_app();
        let building_area = GridArea::new(GridCoords::new(5, 5).at(AltitudeLevel::OnGround), GridImprint::square(3));
        let building = spawn_target(app.world_mut(), TargetKind::Building, building_area, building_area.world_center());
        let underground_area = GridArea::cell(GridCoords::new(10, 10).at(AltitudeLevel::Underground));
        let _underground = spawn_target(app.world_mut(), TargetKind::Wisp, underground_area, underground_area.world_center());

        let found = app.world_mut().run_system_once(|query: TargetQuery| {
            query.all(Vec2::ZERO, TargetKinds::ALL, AltitudeLevel::TopLevel).map(|candidate| candidate.entity).collect::<Vec<_>>()
        }).unwrap();
        assert_eq!(found, vec![building]);
    }
}
