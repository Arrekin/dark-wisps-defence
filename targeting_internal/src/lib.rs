//! # Targeting Internal
//!
//! Keeps [`TargetGrid`] synced with [`Targetable`] entities and runs [`AutoTarget`] acquisition.

use bevy::prelude::*;

use game_core::prelude::GridArea;
use indexes::{reach::{Reach, ReachSyncSystems}, targets::TargetGrid};
use states::prelude::GameState;
use targeting::{AutoTarget, TargetLock, TargetPick, TargetQuery, Targetable, TargetingPaused, TargetingSystems};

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

/// Updates [`TargetLock`] for active [`AutoTarget`] seekers: keeps the current lock while valid,
/// otherwise locks onto the target in reach that the seeker's [`TargetPick`] selects.
fn acquire_auto_targets(
    mut commands: Commands,
    target_query: TargetQuery,
    seekers: Query<(Entity, &AutoTarget, &Reach, &TargetLock), Without<TargetingPaused>>,
) {
    for (seeker, auto_target, reach, &lock) in seekers.iter() {
        if let TargetLock::Entity(target) = lock && target_query.is_target_in_reach(reach, target, auto_target.kinds) {
            continue;
        }
        let picked = match auto_target.pick {
            TargetPick::Nearest => target_query.nearest_in_reach(reach, auto_target.kinds),
            TargetPick::Random => target_query.random_in_reach(reach, auto_target.kinds),
        };
        let new_lock = picked.map_or(TargetLock::None, |candidate| TargetLock::Entity(candidate.entity));
        commands.entity(seeker).insert_if_neq(new_lock);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use bevy::ecs::system::RunSystemOnce;

    use game_core::prelude::{AltitudeLevel, Bounds, CELL_SIZE, GridCoords, GridImprint};
    use indexes::{obstacles::ObstacleGrid, reach::{ReachRule, ReachShape, ReachSource}, targets::{TargetKind, TargetKinds}};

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

    fn ground_cell(x: i32, y: i32) -> GridArea {
        GridArea::cell(GridCoords::new(x, y).at(AltitudeLevel::OnGround))
    }

    /// Spawns a seeker on the ground reaching `max` cells around `area`.
    fn spawn_seeker(app: &mut App, auto_target: AutoTarget, shape: ReachShape, area: GridArea, max: f32) -> Entity {
        let source = ReachSource::new(shape, 0., max, ReachRule::Level(AltitudeLevel::OnGround));
        let reach = Reach::new(source, area, app.world().resource::<ObstacleGrid>());
        app.world_mut().spawn((auto_target, reach)).id()
    }

    fn lock(app: &App, seeker: Entity) -> TargetLock {
        *app.world().get::<TargetLock>(seeker).expect("seeker has a lock")
    }

    /// Spawns a target at the world center of `area`.
    fn spawn_target(world: &mut World, kind: TargetKind, area: GridArea) -> Entity {
        world.spawn((Targetable(kind), area, Transform::from_translation(area.world_center().extend(0.)))).id()
    }

    #[test]
    fn targetable_observers_sync_insert_replace_and_despawn() {
        let mut app = test_app();
        let area = ground_cell(5, 5);
        let entity = spawn_target(app.world_mut(), TargetKind::Wisp, area);
        assert_eq!(app.world().resource::<TargetGrid>().targets_at(area.origin, TargetKinds::WISP).count(), 1);

        // Replacing Targetable removes the old kind and inserts the new one.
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
        let tower_area = ground_cell(20, 15);
        let seeker = spawn_seeker(&mut app, AutoTarget::NEAREST_WISP, ReachShape::Cells, tower_area, 6.);

        let far = spawn_target(app.world_mut(), TargetKind::Wisp, ground_cell(25, 15));
        app.update();
        assert_eq!(lock(&app, seeker), TargetLock::Entity(far));

        // A nearer wisp enters reach, but the sticky lock holds on `far`.
        let near = spawn_target(app.world_mut(), TargetKind::Wisp, ground_cell(21, 15));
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
    fn random_pick_reaches_every_target_in_reach_and_keeps_its_lock() {
        let mut app = test_app();
        let seeker = spawn_seeker(&mut app, AutoTarget::RANDOM_WISP, ReachShape::Cells, ground_cell(20, 15), 6.);
        let in_reach = [(21, 15), (25, 15), (20, 11)].map(|(x, y)| spawn_target(app.world_mut(), TargetKind::Wisp, ground_cell(x, y)));
        spawn_target(app.world_mut(), TargetKind::Wisp, ground_cell(35, 15));

        let mut picked = BTreeSet::new();
        for _ in 0..200 {
            app.update();
            let target = lock(&app, seeker).entity().expect("a wisp is in reach");
            app.update();
            assert_eq!(lock(&app, seeker), TargetLock::Entity(target), "the lock holds until released");
            picked.insert(target);
            app.world_mut().entity_mut(seeker).insert(TargetLock::None);
        }
        assert_eq!(picked, BTreeSet::from(in_reach));
    }

    #[test]
    fn cell_range_outer_ring_accepts_multi_cell_building_whose_center_is_past_max() {
        let mut app = test_app();
        let tower_area = ground_cell(10, 10);
        let seeker = spawn_seeker(&mut app, AutoTarget { kinds: TargetKinds::BUILDING, pick: TargetPick::Nearest }, ReachShape::Cells, tower_area, 3.);

        // 3×3 building with left edge at x = 13 (distance 3, edge cell) and center at x = 14 (distance 4).
        let building_area = GridArea::new(GridCoords::new(13, 9).at(AltitudeLevel::OnGround), GridImprint::square(3));
        let building = spawn_target(app.world_mut(), TargetKind::Building, building_area);
        app.update();
        assert_eq!(lock(&app, seeker), TargetLock::Entity(building));
    }

    #[test]
    fn circle_range_checks_exact_position_on_edge_cells() {
        let mut app = test_app();
        let tower_area = ground_cell(20, 15);
        let seeker = spawn_seeker(&mut app, AutoTarget::NEAREST_WISP, ReachShape::Circle, tower_area, 4.);

        // Cell (24, 15) is crossed by radius 4 (spans 3.5..4.5 cells from center).
        let outside_point = tower_area.world_center() + Vec2::new(4.25 * CELL_SIZE, 0.);
        let wisp = spawn_target(app.world_mut(), TargetKind::Wisp, ground_cell(24, 15));
        app.world_mut().get_mut::<Transform>(wisp).unwrap().translation = outside_point.extend(0.);
        app.update();
        assert_eq!(lock(&app, seeker), TargetLock::None);

        // Moving inside the circle within the same edge cell locks on.
        let inside_point = tower_area.world_center() + Vec2::new(3.75 * CELL_SIZE, 0.);
        app.world_mut().get_mut::<Transform>(wisp).unwrap().translation = inside_point.extend(0.);
        app.update();
        assert_eq!(lock(&app, seeker), TargetLock::Entity(wisp));
    }

    #[test]
    fn circle_counts_a_building_with_any_cell_fully_inside() {
        let mut app = test_app();
        let tower_area = ground_cell(20, 15);
        let seeker = spawn_seeker(&mut app, AutoTarget { kinds: TargetKinds::BUILDING, pick: TargetPick::Nearest }, ReachShape::Circle, tower_area, 3.9);

        // A 3×3 building with its center 4 cells away, and cells both on the rim and inside it.
        let building_area = GridArea::new(GridCoords::new(15, 14).at(AltitudeLevel::OnGround), GridImprint::square(3));
        let building = spawn_target(app.world_mut(), TargetKind::Building, building_area);

        let (any_in_reach, in_reach) = app.world_mut().run_system_once(move |query: TargetQuery, reaches: Query<&Reach>| {
            let reach = reaches.get(seeker).expect("seeker has a reach");
            let in_reach: Vec<_> = query.in_reach(reach, TargetKinds::BUILDING).map(|candidate| candidate.entity).collect();
            (query.any_in_reach(reach, TargetKinds::BUILDING), in_reach)
        }).unwrap();
        assert!(any_in_reach);
        assert_eq!(in_reach, [building], "yielded once, though its first reached cell is on the rim");
    }

    #[test]
    fn query_all_yields_multi_cell_entities_once_and_respects_altitude() {
        let mut app = test_app();
        let building_area = GridArea::new(GridCoords::new(5, 5).at(AltitudeLevel::OnGround), GridImprint::square(3));
        let building = spawn_target(app.world_mut(), TargetKind::Building, building_area);
        let underground_area = GridArea::cell(GridCoords::new(10, 10).at(AltitudeLevel::Underground));
        spawn_target(app.world_mut(), TargetKind::Wisp, underground_area);

        let found = app.world_mut().run_system_once(|query: TargetQuery| {
            query.all(Vec2::ZERO, TargetKinds::ALL, AltitudeLevel::TopLevel).map(|candidate| candidate.entity).collect::<Vec<_>>()
        }).unwrap();
        assert_eq!(found, vec![building]);
    }
}
