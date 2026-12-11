//! # Tower Range Overlay
//!
//! Draws all indexed tower ranges and highlights any entity marked with [`ReachHighlight`].
//! Visible while globally enabled or while at least one entity carries [`ReachHighlight`].

use bevy::prelude::*;

#[derive(Resource, Default)]
pub struct TowerRangeOverlayConfig {
    pub is_overlay_globally_enabled: bool,
}

/// Marks an entity so its `Reach` is highlighted on the tower range overlay.
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct ReachHighlight;
