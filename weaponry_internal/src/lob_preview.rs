//! # Lob Preview
//!
//! Manages [`LobPreviewScope`] and [`LobPreviewShown`] lifecycle, and eases displayed flights toward
//! each entity's [`LobPreviewFlight`].
//!
//! Focusing a [`LobPreview`] entity scopes the preview to that entity unless [`LobPreviewScope::Global`]
//! is active. Pressing `Digit9` toggles [`LobPreviewScope::Global`], restoring the focused entity's
//! scope when turned off.
//!
//! When [`LobPreviewScope`] changes, [`LobPreviewShown`] is added or removed to match while preserving
//! existing [`LobPreviewShown`] state on entities that remain in scope.

use bevy::{input::common_conditions::input_just_released, prelude::*};

use hud::prelude::FocusedMapObject;
use weaponry::lob::{LobPreview, LobPreviewFlight, LobPreviewScope, LobPreviewShown, LobPreviewSystems};

pub(crate) struct LobPreviewPlugin;
impl Plugin for LobPreviewPlugin {
    fn build(&self, app: &mut App) {
        app
            .init_resource::<LobPreviewScope>()
            .add_systems(Update, (
                apply_lob_preview_scope.run_if(resource_changed::<LobPreviewScope>),
                ease_lob_preview_flights.run_if(any_with_component::<LobPreviewShown>),
            ).chain().in_set(LobPreviewSystems))
            .add_systems(Update, toggle_global_lob_preview.run_if(input_just_released(KeyCode::Digit9)).before(LobPreviewSystems))
            .add_observer(on_insert_focused_map_object_scope_lob_preview)
            .add_observer(on_remove_focused_map_object_unscope_lob_preview)
            .add_observer(on_add_lob_preview_show_if_in_scope)
            .add_observer(on_remove_lob_preview_shown_remove_flight)
            .add_observer(on_remove_lob_preview_flight_clear_shown);
    }
}

// Easing
/// Exponential smoothing rate toward a new flight, in inverse seconds.
const SETTLE_RATE: f32 = 8.;
/// World-unit gap below which a shown flight snaps onto its entity's `LobPreviewFlight`.
const SNAP_DISTANCE: f32 = 0.1;

fn on_insert_focused_map_object_scope_lob_preview(
    trigger: On<Insert<FocusedMapObject>>,
    mut scope: ResMut<LobPreviewScope>,
    previews: Query<(), With<LobPreview>>,
) {
    if !previews.contains(trigger.entity) || *scope == LobPreviewScope::Global { return; }
    scope.set_if_neq(LobPreviewScope::Entity(trigger.entity));
}

fn on_remove_focused_map_object_unscope_lob_preview(
    trigger: On<Remove<FocusedMapObject>>,
    mut scope: ResMut<LobPreviewScope>,
) {
    if *scope != LobPreviewScope::Entity(trigger.entity) { return; }
    *scope = LobPreviewScope::None;
}

/// Toggles [`LobPreviewScope::Global`], falling back to the focused [`LobPreview`] entity when disabled.
fn toggle_global_lob_preview(
    mut scope: ResMut<LobPreviewScope>,
    focused: Option<Single<Entity, (With<FocusedMapObject>, With<LobPreview>)>>,
) {
    *scope = match *scope {
        LobPreviewScope::Global => focused.map_or(LobPreviewScope::None, |focused| LobPreviewScope::Entity(*focused)),
        _ => LobPreviewScope::Global,
    };
}

fn apply_lob_preview_scope(
    mut commands: Commands,
    scope: Res<LobPreviewScope>,
    previews: Query<(Entity, Has<LobPreviewShown>), With<LobPreview>>,
) {
    for (entity, is_shown) in previews.iter() {
        match (scope.covers(entity), is_shown) {
            (true, false) => { commands.entity(entity).insert(LobPreviewShown::default()); }
            (false, true) => { commands.entity(entity).remove::<LobPreviewShown>(); }
            _ => {}
        }
    }
}

fn on_add_lob_preview_show_if_in_scope(
    trigger: On<Add<LobPreview>>,
    mut commands: Commands,
    scope: Res<LobPreviewScope>,
) {
    if !scope.covers(trigger.entity) { return; }
    commands.entity(trigger.entity).insert(LobPreviewShown::default());
}

/// Removes [`LobPreviewFlight`] when the preview is hidden, so re-showing it snaps to the new aim instead
/// of easing from a stale one.
fn on_remove_lob_preview_shown_remove_flight(
    trigger: On<Remove<LobPreviewShown>>,
    mut commands: Commands,
) {
    commands.entity(trigger.entity).try_remove::<LobPreviewFlight>();
}

fn on_remove_lob_preview_flight_clear_shown(
    trigger: On<Remove<LobPreviewFlight>>,
    mut previews: Query<&mut LobPreviewShown>,
) {
    let Ok(mut shown) = previews.get_mut(trigger.entity) else { return; };
    shown.flight = None;
}

fn ease_lob_preview_flights(
    time: Res<Time>,
    mut previews: Query<(&LobPreviewFlight, &mut LobPreviewShown)>,
) {
    let settle = 1. - (-SETTLE_RATE * time.delta_secs()).exp();
    for (flight, mut shown) in previews.iter_mut() {
        match shown.flight {
            None => shown.flight = Some(*flight),
            Some(shown_flight) if shown_flight == *flight => {}
            Some(shown_flight) => {
                let eased = shown_flight.lerp(flight, settle);
                shown.flight = Some(if eased.gap(flight) < SNAP_DISTANCE { *flight } else { eased });
            }
        }
    }
}
