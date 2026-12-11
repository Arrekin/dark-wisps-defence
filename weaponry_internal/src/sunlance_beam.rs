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
//! two [`ClockInstant`] timestamps recorded on burst start and end. While firing, it derives the
//! lit lane length from the generator's [`Reach`] so mid-burst terrain changes resize the beam
//! immediately; after firing ends, it holds its final span during fade-out.

use bevy::{prelude::*, reflect::TypePath, render::render_resource::{BlendState, ShaderType}};

use alteration::modifiers::prelude::AttackDamage;
use game_core::prelude::{CELL_SIZE, DamageMessage, DrawLevel, EdgeSide, GridArea, Property, ZDepth};
use indexes::{reach::{Reach, ReachSyncSystems}, targets::TargetKinds};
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

/// Measures the lit span along `side` of `area` as `(lit_cells, blocked)`.
///
/// `lit_cells` counts contiguous in-reach cells starting from `area`; `blocked` is `true` if
/// terrain blocks the immediately following cell.
fn lit_extent(reach: &Reach, area: &GridArea, side: EdgeSide) -> (usize, bool) {
    let lit_cells = area.lane(side).take_while(|&coords| reach.cell(coords).is_in_reach()).count();
    let blocked = area.lane(side).nth(lit_cells).is_some_and(|next| reach.cell(next).blocked);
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
    generators: Query<(&AttackDamage, &Reach, &GridArea)>,
) {
    for (mut beam, generated_by) in beams.iter_mut() {
        let Some(side) = beam.lit_side() else { continue; };
        let ticks = beam.advance(time.delta_secs());
        if ticks == 0 { continue; }
        let Ok((attack_damage, reach, area)) = generators.get(generated_by.0) else { continue; };
        let amount = attack_damage.get() * ticks as f32;
        for candidate in target_query.in_reach(reach, TargetKinds::WISP) {
            if area.lane_of(candidate.position.coords) != Some(side) { continue; }
            damage_messages.write(DamageMessage { target: candidate.entity, amount });
        }
    }
}

fn update_sunlance_beam_lights(
    clock: Res<GameClock>,
    mut lights: Query<(&ChildOf, &mut SunlanceBeamLight, &mut SunlanceBeamLightState, &mut Transform, &mut Visibility)>,
    beams: Query<(&SunlanceBeam, &SunlanceBeamGeneratedBy)>,
    generators: Query<(&Reach, &GridArea)>,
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
            && let Ok((reach, area)) = generators.get(generated_by.0)
        {
            let (lit_cells, blocked) = lit_extent(reach, area, side);
            next.length = lit_cells as f32 * CELL_SIZE;
            next.end_blocked = f32::from(blocked);
            let direction = IVec2::from(side.direction()).as_vec2();
            let muzzle = area.lane_start(side).world_center() + direction * CELL_SIZE * 0.5;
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
    use game_core::prelude::{AltitudeLevel, Bounds, EdgeSides, GridCoords};
    use indexes::{obstacles::ObstacleGrid, reach::{CellRuleFn, CellRuling, ReachLayerMask, ReachRule, ReachShape, ReachSource}};

    use super::*;

    const BOUNDS: Bounds = Bounds::new(20, 10);
    const OPEN: CellRuling = CellRuling::passing(ReachLayerMask::ON_GROUND);
    /// A wall ramp rising along the lane.
    const RISING: CellRuling = CellRuling::ending(ReachLayerMask::ON_ELEVATION);

    /// Lit extent of the right lane of a single-cell tower at (`x`, 5) with range `max`.
    fn right_lane(x: i32, max: f32, cell_rule: CellRuleFn) -> (usize, bool) {
        let obstacle_grid = ObstacleGrid::new_with_size(BOUNDS);
        let area = GridArea::cell(GridCoords::new(x, 5).at(AltitudeLevel::OnGround));
        let shape = ReachShape::Lanes(EdgeSides::NONE.with(EdgeSide::Right));
        let source = ReachSource::new(shape, 0., max, ReachRule::PerCell(cell_rule));
        let reach = Reach::new(source, area, &obstacle_grid);
        lit_extent(&reach, &area, EdgeSide::Right)
    }

    #[test]
    fn light_spans_the_lane_in_reach() {
        assert_eq!(right_lane(0, 3., |_, _, _| OPEN), (3, false), "open lane");
        assert_eq!(right_lane(0, 5., |_, cell, _| if cell.x == 3 { CellRuling::BLOCKED } else { OPEN }), (2, true), "ends before a wall");
        assert_eq!(right_lane(0, 5., |_, cell, _| if cell.x == 2 { RISING } else { OPEN }), (2, true), "ends on a rising ramp");
        assert_eq!(right_lane(0, 3., |_, cell, _| if cell.x == 3 { RISING } else { OPEN }), (3, false), "a rising ramp at the maximum does not cut the lane");
        assert_eq!(right_lane(0, 5., |_, _, _| CellRuling::BLOCKED), (0, true), "a wall next to the tower");
        assert_eq!(right_lane(17, 5., |_, _, _| OPEN), (2, false), "the map border");
        assert_eq!(right_lane(19, 5., |_, _, _| OPEN), (0, false), "the map border next to the tower");
    }
}
