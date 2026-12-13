//! # Lamp Field
//!
//! Spawns [`LampField`] entities via [`BuilderLampField`]. Like other fields, a lamp field claims
//! territory in the shared field index; gameplay effects are not implemented yet.
//!
//! Each field carries a [`LampFieldLight`] visual (radial ray shell + boundary rim/seam glow).
//! The shader clips to owned territory via the shared field index and adapts the outer rim to
//! terrain elevation (`assets/shaders/visuals/terrain_rim.wesl`). Because it renders in the paint
//! pass (`LaneParts::PAINT`), the entity's `Transform` scale sizes its quad.

use bevy::{prelude::*, reflect::TypePath, render::render_resource::{BlendState, ShaderType}};

use fields::{
    field::FieldGeneratedBy,
    prelude::*,
};
use game_core::prelude::{DrawLevel, ZDepth};
use indexes::fields::FieldSlot;
use visuals::{
    lane::{LanePlugin, LaneVisual},
    shader::ADDITIVE_BLENDING,
};

use crate::field::PIT_REACH;

pub(crate) struct LampFieldPlugin;
impl Plugin for LampFieldPlugin {
    fn build(&self, app: &mut App) {
        app
            .add_plugins(LanePlugin::<LampFieldLight>::default())
            .add_observer(on_builder_add_spawn_lamp_field)
            .add_systems(Update, update_lamp_field_lights.after(crate::field::resize_fields));
    }
}

// Light
/// Spill-glow margin beyond the outer rim over unclaimed ground, in world pixels.
/// Mirrors `OUTER_REACH` in `assets/shaders/fields/lamp_field.wesl`.
const OUTER_REACH: f32 = 5.;

fn on_builder_add_spawn_lamp_field(
    trigger: On<Add<BuilderLampField>>,
    mut commands: Commands,
    builders: Query<&BuilderLampField>,
) {
    let entity = trigger.entity;
    let Ok(builder) = builders.get(entity) else { return; };

    commands.entity(entity)
        .remove::<BuilderLampField>()
        .insert((
            LampField,
            FieldGeneratedBy(builder.tower_entity),
            Transform::from_translation(builder.world_position.extend(0.)),
            LampFieldLight::default(),
        ));
}

// ── Light ──────────────────────────────────────────────────────────────────────────────

/// Light visual stored on the lamp field entity. Field order and types mirror `Instance` in
/// `assets/shaders/fields/lamp_field.wesl`.
#[derive(Component, ShaderType, TypePath, Clone, Default, PartialEq)]
#[require(ZDepth::AirEffect, DrawLevel::Airborne)]
pub(crate) struct LampFieldLight {
    /// Full field radius, at least as large as the current field radius. Follows positive target
    /// radii and retains its value while the field folds to zero.
    radius: f32,
    /// Current field radius divided by the full radius; dims the light as the field folds.
    progress: f32,
    /// Index slot used to read the field's centre and current radius on the GPU.
    slot: u32,
}
impl LaneVisual for LampFieldLight {
    const LABEL: &'static str = "lamp_field_light";
    const LOOK: &'static str = "shaders::fields::lamp_field";

    fn blend() -> BlendState {
        ADDITIVE_BLENDING
    }
}

fn update_lamp_field_lights(
    mut fields: Query<(&Field, &FieldSlot, &mut LampFieldLight, &mut Transform)>,
) {
    for (field, slot, mut light, mut transform) in fields.iter_mut() {
        // A folding field keeps its previous full size, so the light dims as it shrinks.
        let full_radius = if field.target_radius > 0. { field.target_radius } else { light.radius };
        let radius = full_radius.max(field.current_radius);
        let progress = if radius > 0. { field.current_radius / radius } else { 0. };
        light.set_if_neq(LampFieldLight { radius, progress, slot: slot.index });
        let scaled = transform.with_scale(Vec2::splat(2. * (radius + PIT_REACH + OUTER_REACH)).extend(1.));
        transform.set_if_neq(scaled);
    }
}
