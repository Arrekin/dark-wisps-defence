//! # Tower Lob Preview
//!
//! Populates [`LobPreviewFlight`] on towers with [`LobPreviewShown`] so the weaponry preview system
//! can render their next shot.
//!
//! Towers only carry [`LobPreviewFlight`] while their preview is shown. Each lob tower type registers
//! its aiming sync system in [`TowerLobPreviewSystems`], which runs after [`TowerAimSystems`] and before
//! [`LobPreviewSystems`].

use bevy::prelude::*;

use targeting::prelude::TargetLock;
use weaponry::lob::{LobPreviewFlight, LobPreviewShown, LobPreviewSystems, LobProfile};

use crate::common::{PredictiveAim, TowerAimSystems};

pub(crate) struct TowerLobPreviewPlugin;
impl Plugin for TowerLobPreviewPlugin {
    fn build(&self, app: &mut App) {
        app.configure_sets(Update, TowerLobPreviewSystems.after(TowerAimSystems).before(LobPreviewSystems));
    }
}

/// Updates [`LobPreviewFlight`] on towers with [`LobPreviewShown`].
#[derive(SystemSet, Clone, Copy, Eq, PartialEq, Hash, Debug)]
pub(crate) struct TowerLobPreviewSystems;

/// Updates [`LobPreviewFlight`] for previewed towers of type `T` to aim at their locked wisp's
/// predicted next cell. Removes [`LobPreviewFlight`] while the tower has no lock.
pub(crate) fn sync_lob_preview_with_predictive_aiming<T: Component>(
    mut commands: Commands,
    predictive_aim: PredictiveAim,
    towers: Query<(Entity, &Transform, &LobProfile, &TargetLock, Option<&LobPreviewFlight>), (With<T>, With<LobPreviewShown>)>,
) {
    for (tower, transform, lob_profile, &lock, current_flight) in towers.iter() {
        let Some(target) = lock.entity() else {
            if current_flight.is_some() { commands.entity(tower).remove::<LobPreviewFlight>(); }
            continue;
        };
        let Some(aim_coords) = predictive_aim.next_cell(target) else { continue; };
        let flight = LobPreviewFlight::from(lob_profile.arc(transform.translation.xy(), aim_coords.world_center()));
        if current_flight != Some(&flight) { commands.entity(tower).insert(flight); }
    }
}
