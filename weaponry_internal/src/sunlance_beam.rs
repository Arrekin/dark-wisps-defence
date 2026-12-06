//! # Sunlance Beam
//!
//! Damage and rendering for [`SunlanceBeam`] bursts. The owning generator controls when bursts
//! start and stop; this module advances active bursts, applies tick damage, and drives the beam
//! visual.
//!
//! Beams are not persisted and are recreated by their owning tower on load (any in-progress burst
//! is lost across save/load).
//!
//! ## Damage
//!
//! Each tick queries the generator's [`Reach`] after [`ReachSyncSystems`], so terrain changes
//! mid-burst immediately update which wisps are hit.
//!
//! ## Visuals
//!
//! [`SunlanceBeamLight`] is a child lane visual whose shader animates ignition and fade-out from
//! two [`ClockInstant`] timestamps recorded on burst start and end. While firing, it re-walks the
//! active lane with the generator's [`LaneReach`] step function so beam length tracks mid-burst
//! terrain changes; after firing ends, it holds its final span during the fade-out.

use bevy::{prelude::*, reflect::TypePath, render::render_resource::{BlendState, ShaderType}};

use alteration::modifiers::prelude::{AttackAreaRange, AttackDamage};
use game_core::prelude::{CELL_SIZE, DamageMessage, DrawLevel, EdgeSide, GridCoords, Property, ZDepth};
use indexes::{
    obstacles::ObstacleGrid,
    reach::{LaneReach, RayStep, Reach, ReachSyncSystems, walk_lane},
    targets::TargetKinds,
};
use session::GameClock;
use states::prelude::GameState;
use targeting::prelude::TargetQuery;
use visuals::{
    clock::ClockInstant,
    lane::{LanePlugin, LaneVisual},
    shader::{ADDITIVE_BLENDING, seed_from_entity},
};
use weaponry::sunlance_beam::{SunlanceBeam, SunlanceBeamGeneratedBy, SunlanceBeamSystems};

pub(crate) struct SunlanceBeamPlugin;
impl Plugin for SunlanceBeamPlugin {
    fn build(&self, app: &mut App) {
        app
            .add_plugins(LanePlugin::<SunlanceBeamLight>::default())
            .configure_sets(Update, SunlanceBeamSystems.after(ReachSyncSystems))
            .add_systems(Update, (
                burn_sunlance_lanes.in_set(SunlanceBeamSystems).run_if(in_state(GameState::Running)),
                update_sunlance_beam_lights.after(SunlanceBeamSystems),
            ))
            .add_observer(on_add_sunlance_beam_spawn_light);
    }
}

// Beam visual geometry and timing
/// Quad overhang past each end of the beam, in world units.
const LIGHT_MESH_PAD: f32 = 48.;
/// Quad half-width perpendicular to the beam, in world units.
const LIGHT_MESH_HALF_WIDTH: f32 = 48.;
/// Seconds the beam mesh stays visible after a burst ends to allow the shader's `FADE` to finish
/// (`assets/shaders/weaponry/sunlance_beam.wesl`).
const AFTERGLOW_DURATION: f64 = 0.5;

/// GPU instance data for a [`SunlanceBeam`] child visual.
/// Field order and types must match `Instance` in `assets/shaders/weaponry/sunlance_beam.wesl`.
#[derive(Component, ShaderType, TypePath, Clone, Default, PartialEq)]
#[require(ZDepth::SunlanceBeam, DrawLevel::OnGround, SunlanceBeamLightState)]
struct SunlanceBeamLight {
    /// Game clock instant when the latest burst started.
    fired: ClockInstant,
    /// Game clock instant when the latest burst ended (at or before `fired` while active).
    released: ClockInstant,
    seed: f32,
    /// Distance from muzzle to the end of the lit lane, in world units.
    length: f32,
    pad: f32,
    half_width: f32,
    /// `1.0` if an obstacle terminates the beam at `length`, `0.0` if it ends at max range or map border.
    end_blocked: f32,
}
impl LaneVisual for SunlanceBeamLight {
    const LABEL: &'static str = "sunlance_beam";
    const LOOK: &'static str = "shaders::weaponry::sunlance_beam";

    fn blend() -> BlendState {
        ADDITIVE_BLENDING
    }
}

/// Tracks the previous burst state so [`SunlanceBeamLight`] stamps clock instants only on transitions.
#[derive(Component, Default)]
struct SunlanceBeamLightState {
    lit: Option<EdgeSide>,
    /// Game time when the latest burst ended, or `None` while firing or before the first burst.
    released_at: Option<f64>,
}

/// Computes the visual length of a lane walk as `(lit_cells, blocked)`.
///
/// Counts every cell the beam crosses, plus the terminating cell itself if the beam hits it
/// (e.g. a rising wall ramp). `blocked` is `true` if the walk ended on a step with `!goes_on`.
fn lit_extent(walk: impl Iterator<Item = (usize, GridCoords, RayStep)>) -> (usize, bool) {
    let mut lit_cells = 0;
    let mut blocked = false;
    for (distance, _, answer) in walk {
        if answer.goes_on || answer.reaches() { lit_cells = distance; }
        blocked = !answer.goes_on;
    }
    (lit_cells, blocked)
}

fn on_add_sunlance_beam_spawn_light(
    trigger: On<Add<SunlanceBeam>>,
    mut commands: Commands,
) {
    commands.entity(trigger.entity).insert(children![(
        SunlanceBeamLight {
            seed: seed_from_entity(trigger.entity),
            pad: LIGHT_MESH_PAD,
            half_width: LIGHT_MESH_HALF_WIDTH,
            ..default()
        },
        Visibility::Hidden,
    )]);
}

fn burn_sunlance_lanes(
    mut damage_messages: MessageWriter<DamageMessage>,
    time: Res<Time>,
    target_query: TargetQuery,
    mut beams: Query<(&mut SunlanceBeam, &SunlanceBeamGeneratedBy)>,
    generators: Query<(&AttackDamage, &Reach, AttackAreaRange)>,
) {
    for (mut beam, generated_by) in beams.iter_mut() {
        let Some(side) = beam.lit_side() else { continue; };
        let ticks = beam.advance(time.delta_secs());
        if ticks == 0 { continue; }
        let Ok((attack_damage, reach, attack_range)) = generators.get(generated_by.0) else { continue; };
        let range = attack_range.area_range();
        let amount = attack_damage.get() * ticks as f32;
        for candidate in target_query.in_reach(reach, TargetKinds::WISP) {
            if range.lane_of(candidate.position.coords) != Some(side) { continue; }
            damage_messages.write(DamageMessage { target: candidate.entity, amount });
        }
    }
}

fn update_sunlance_beam_lights(
    clock: Res<GameClock>,
    obstacle_grid: Res<ObstacleGrid>,
    mut lights: Query<(&ChildOf, &mut SunlanceBeamLight, &mut SunlanceBeamLightState, &mut Transform, &mut Visibility)>,
    beams: Query<(&SunlanceBeam, &SunlanceBeamGeneratedBy)>,
    generators: Query<(&LaneReach, AttackAreaRange)>,
) {
    let now = clock.now();
    for (child_of, mut light, mut state, mut transform, mut visibility) in lights.iter_mut() {
        let Ok((beam, generated_by)) = beams.get(child_of.parent()) else { continue; };
        let mut next = light.clone();

        let lit = beam.lit_side();
        if lit != state.lit {
            if lit.is_some() {
                next.fired = ClockInstant::at(now);
                state.released_at = None;
            } else {
                next.released = ClockInstant::at(now);
                state.released_at = Some(now);
            }
            state.lit = lit;
        }

        if let Some(side) = lit
            && let Ok((lane_reach, attack_range)) = generators.get(generated_by.0)
        {
            let range = attack_range.area_range();
            let start = range.lane_start(side);
            let (lit_cells, blocked) = lit_extent(walk_lane(&obstacle_grid, &range, side, lane_reach.step));
            next.length = lit_cells as f32 * CELL_SIZE;
            next.end_blocked = if blocked { 1. } else { 0. };
            let direction = IVec2::from(side.direction()).as_vec2();
            let muzzle = start.world_center() + direction * CELL_SIZE * 0.5;
            transform.set_if_neq(Transform {
                translation: (muzzle + direction * next.length * 0.5).extend(transform.translation.z),
                rotation: Quat::from_rotation_z(side.angle()),
                scale: Vec3::new(next.length + 2. * LIGHT_MESH_PAD, 2. * LIGHT_MESH_HALF_WIDTH, 1.),
            });
        }

        let shown = lit.is_some() || state.released_at.is_some_and(|released_at| now - released_at < AFTERGLOW_DURATION);
        visibility.set_if_neq(if shown { Visibility::Inherited } else { Visibility::Hidden });
        light.set_if_neq(next);
    }
}

#[cfg(test)]
mod tests {
    use game_core::prelude::AltitudeLevel;

    use super::*;

    fn walk(steps: &[(&[AltitudeLevel], bool)]) -> impl Iterator<Item = (usize, GridCoords, RayStep)> {
        steps.iter().enumerate().map(|(index, &(reached, goes_on))| {
            (index + 1, GridCoords::new(index as i32, 0), RayStep::new(reached, goes_on))
        })
    }

    #[test]
    fn light_spans_crossed_cells_and_a_reached_stop() {
        let ground: &[AltitudeLevel] = &[AltitudeLevel::OnGround];
        let elevation: &[AltitudeLevel] = &[AltitudeLevel::OnElevation];
        assert_eq!(lit_extent(walk(&[(ground, true), (&[], true), (ground, true)])), (3, false), "open lane, a pit passed over");
        assert_eq!(lit_extent(walk(&[(ground, true), (&[], true), (&[], false)])), (2, true), "ends before a wall");
        assert_eq!(lit_extent(walk(&[(ground, true), (elevation, false)])), (2, true), "ends on a rising ramp");
        assert_eq!(lit_extent(walk(&[(&[], false)])), (0, true), "a wall next to the tower");
        assert_eq!(lit_extent(walk(&[])), (0, false), "the map border next to the tower");
    }
}
