//! # Skyflare
//!
//! Damage, persistence and look of the [`Skyflare`] projectile. While the star falls, its sparks rain on a
//! square that closes in on the target cell ([`RAIN`]). At the end it bursts once over the full square.
//!
//! Rain and burst hit wisps on the tops of the cells they cover, regardless of walls. Their damage is
//! fixed and independent of tower modifiers.
//!
//! The look is two child visuals, [`SkyflareLight`] and [`SkyflareSparks`]. Both animate in their
//! shaders from the launch time, so their data stays as set at spawn.

use bevy::{prelude::*, reflect::TypePath, render::render_resource::{BlendState, ShaderType}};

use game_core::prelude::{AltitudeLevel, CELL_SIZE, DamageMessage, DrawLevel, GridArea, GridCoords, GridImprint, ZDepth};
use indexes::{prelude::ObstacleGrid, targets::{TargetGrid, TargetKinds}};
use logging::prelude::*;
use persistence::{prelude::*, rusqlite};
use session::{GameClock, TimeBound};
use states::prelude::{GameState, MapLoadingStage};
use visuals::{
    clock::ClockInstant,
    lane::{LaneParts, LanePlugin, LaneVisual},
    shader::{ADDITIVE_BLENDING, seed_from_entity},
};
use weaponry::prelude::*;

pub(crate) struct SkyflarePlugin;
impl Plugin for SkyflarePlugin {
    fn build(&self, app: &mut App) {
        app
            .add_plugins((LanePlugin::<SkyflareLight>::default(), LanePlugin::<SkyflareSparks>::default()))
            .add_systems(Update, deal_skyflare_damage.run_if(in_state(GameState::Running)))
            .add_observer(on_builder_add_spawn_skyflare)
            .add_systems(CollectSave, collect_skyflares)
            .register_loader(MapLoadingStage::SpawnMapElements, "skyflares", load_skyflares);
    }
}

// Timeline, in seconds after launch
const IGNITES_AT: f32 = Skyflare::FLIGHT_TIME;
const BURSTS_AT: f32 = IGNITES_AT + Skyflare::FALL_TIME;
/// How long the flare outlives its burst, while the burst's light fades.
const AFTERGLOW_TIME: f32 = 1.2;

// Damage
const RAIN_DAMAGE_PER_SECOND: f32 = 6.;
const BURST_DAMAGE: f32 = 10.;
/// Cells the burst reaches from the target cell in each direction.
const BURST_EXTENTS: i32 = 3;
/// Stages of the rain in order. The first starts when the first sparks land; each lasts until the
/// next one starts, the last until the burst. The times follow where the sparks of
/// `assets/shaders/weaponry/skyflare_sparks.wesl` land.
const RAIN: [RainStage; 3] = [
    RainStage { starts_at: IGNITES_AT + 1.0, extents: 3 },
    RainStage { starts_at: IGNITES_AT + 1.5, extents: 2 },
    RainStage { starts_at: IGNITES_AT + 2.4, extents: 1 },
];

struct RainStage {
    starts_at: f32,
    /// Cells the rain reaches from the target cell in each direction.
    extents: i32,
}

/// Damage to every cell top in the square reaching `extents` cells from the target cell.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Strike {
    extents: i32,
    amount: f32,
}

/// The strikes a flare deals after `from` and up to and including `to`, in seconds after launch.
fn strikes_between(from: f32, to: f32) -> impl Iterator<Item = Strike> {
    let rain = RAIN.into_iter().enumerate().filter_map(move |(index, stage)| {
        let ends_at = RAIN.get(index + 1).map_or(BURSTS_AT, |next| next.starts_at);
        let seconds = to.min(ends_at) - from.max(stage.starts_at);
        (seconds > 0.).then_some(Strike { extents: stage.extents, amount: RAIN_DAMAGE_PER_SECOND * seconds })
    });
    let burst = (from < BURSTS_AT && BURSTS_AT <= to).then_some(Strike { extents: BURST_EXTENTS, amount: BURST_DAMAGE });
    rain.chain(burst)
}

#[log_tags(Tag::GameSave)]
fn collect_skyflares(
    skyflares: Query<(Entity, &Skyflare)>,
    mut save: SaveWriter,
) {
    if skyflares.is_empty() { return; }

    #[debug_dev("Saving {} skyflares", rows.len())]
    let rows: Vec<(u32, Vec2, GridCoords, f64, f32)> = skyflares
        .iter()
        .map(|(entity, skyflare)| (entity.index_u32(), skyflare.origin, skyflare.target, skyflare.launched_at, skyflare.dealt_until))
        .collect();
    save.submit(move |ctx| {
        for (id, origin, target, launched_at, dealt_until) in rows {
            ctx.register_entity(id)?;
            ctx.tx.execute(
                "INSERT OR REPLACE INTO skyflares (id, origin_x, origin_y, target_x, target_y, launched_at, dealt_until) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                rusqlite::params![id, origin.x, origin.y, target.x, target.y, launched_at, dealt_until],
            )?;
        }
        Ok(())
    });
}

fn load_skyflares(ctx: &mut LoadContext) -> LoadResult {
    ctx.for_each_entity("SELECT id, origin_x, origin_y, target_x, target_y, launched_at, dealt_until FROM skyflares", |ctx, _, entity, row| {
        let origin = Vec2::new(row.get(1)?, row.get(2)?);
        let target = GridCoords::new(row.get(3)?, row.get(4)?);
        let builder = BuilderSkyflare::new(origin, target, row.get(5)?).with_dealt_until(row.get(6)?);
        ctx.insert(entity, builder);
        Ok(())
    })
}

fn on_builder_add_spawn_skyflare(
    trigger: On<Add<BuilderSkyflare>>,
    mut commands: Commands,
    builders: Query<&BuilderSkyflare>,
) {
    let entity = trigger.entity;
    let Ok(&BuilderSkyflare { origin, target, launched_at, dealt_until }) = builders.get(entity) else { return; };
    let aim = target.world_center();
    let launched = ClockInstant::at(launched_at);
    let seed = seed_from_entity(entity);

    commands.entity(entity)
        .remove::<BuilderSkyflare>()
        .insert((
            Skyflare { origin, target, launched_at, dealt_until },
            Transform::from_translation(aim.extend(0.)),
            TimeBound::new(launched_at, launched_at + f64::from(BURSTS_AT + AFTERGLOW_TIME)),
            children![
                (SkyflareLight { origin, aim, launched, seed }, SkyflareLight::fit(origin, aim)),
                SkyflareSparks { aim, launched, seed },
            ],
        ));
}

// ── Look ───────────────────────────────────────────────────────────────────────────────

/// The ball, the star and their light on the world beneath. Child of a [`Skyflare`].
///
/// Field order and types mirror `Instance` in `assets/shaders/weaponry/skyflare_light.wesl`.
#[derive(Component, ShaderType, TypePath, Clone)]
#[require(ZDepth::WorldLight, DrawLevel::Airborne)]
struct SkyflareLight {
    /// Launch point, in world units.
    origin: Vec2,
    /// Centre of the target cell, in world units.
    aim: Vec2,
    launched: ClockInstant,
    seed: f32,
}
impl SkyflareLight {
    /// Farthest the light reaches from the flight path, in world units.
    const REACH: f32 = 210.;

    /// Fits the unit quad around the flight from `origin` to `aim`, for a parent at `aim`.
    fn fit(origin: Vec2, aim: Vec2) -> Transform {
        let path = aim - origin;
        Transform {
            translation: (-path / 2.).extend(0.),
            rotation: Quat::from_rotation_z(path.to_angle()),
            scale: Vec3::new(path.length() + 2. * Self::REACH, 2. * Self::REACH, 1.),
        }
    }
}
impl LaneVisual for SkyflareLight {
    const LABEL: &'static str = "skyflare_light";
    const LOOK: &'static str = "shaders::weaponry::skyflare_light";
    const PARTS: LaneParts = LaneParts::PAINT.and(LaneParts::OVERLAY);

    fn blend() -> BlendState {
        ADDITIVE_BLENDING
    }

    fn overlay_blend() -> BlendState {
        ADDITIVE_BLENDING
    }
}

/// The rain's and the burst's sparks. Child of a [`Skyflare`].
///
/// Field order and types mirror `Instance` in `assets/shaders/weaponry/skyflare_sparks.wesl`.
#[derive(Component, ShaderType, TypePath, Clone)]
#[require(ZDepth::WorldLight, DrawLevel::Airborne)]
struct SkyflareSparks {
    /// Centre of the target cell, in world units.
    aim: Vec2,
    launched: ClockInstant,
    seed: f32,
}
impl LaneVisual for SkyflareSparks {
    const LABEL: &'static str = "skyflare_sparks";
    const LOOK: &'static str = "shaders::weaponry::skyflare_sparks";
    /// `RAIN_SPARKS + BURST_SPARKS` in the shader.
    const QUADS_PER_INSTANCE: u32 = 380 + 130;

    /// Covers sparks in mid-air, which perspective draws past the burst's square.
    fn quad_size() -> Vec2 {
        Vec2::splat(10. * CELL_SIZE)
    }

    fn blend() -> BlendState {
        ADDITIVE_BLENDING
    }
}

fn deal_skyflare_damage(
    mut damage_messages: MessageWriter<DamageMessage>,
    clock: Res<GameClock>,
    obstacle_grid: Res<ObstacleGrid>,
    target_grid: Res<TargetGrid>,
    mut skyflares: Query<&mut Skyflare>,
) {
    for mut skyflare in skyflares.iter_mut() {
        let (from, to) = skyflare.advance_to(clock.now());
        for Strike { extents, amount } in strikes_between(from, to) {
            let area = GridArea::centered_on(skyflare.target.at(AltitudeLevel::TopLevel), GridImprint::square_of_extents(extents));
            for top in obstacle_grid.tops_in(area) {
                for wisp in target_grid.entities_at(top, TargetKinds::WISP) {
                    damage_messages.write(DamageMessage { target: wisp, amount });
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Total damage `distance` cells from the target cell when the flare advances to each of `times` in turn.
    fn damage_at(distance: i32, times: impl IntoIterator<Item = f64>) -> f32 {
        let mut skyflare = Skyflare { origin: Vec2::ZERO, target: GridCoords::new(0, 0), launched_at: 100., dealt_until: 0. };
        times.into_iter()
            .flat_map(|time| {
                let (from, to) = skyflare.advance_to(100. + time);
                strikes_between(from, to)
            })
            .filter(|strike| strike.extents >= distance)
            .map(|strike| strike.amount)
            .sum()
    }

    fn assert_close(actual: f32, expected: f32) {
        assert!((actual - expected).abs() < 1e-2, "{actual} is not {expected}");
    }

    #[test]
    fn total_damage_grows_towards_the_centre_at_any_frame_rate() {
        for frame in [1. / 240., 1. / 60., 0.25, 1., 10.] {
            let times = || (1..).map(|index| f64::from(index) * frame).take_while(|&time| time < 10. + frame);
            assert_close(damage_at(0, times()), 20.2);
            assert_close(damage_at(1, times()), 20.2);
            assert_close(damage_at(2, times()), 18.4);
            assert_close(damage_at(3, times()), 13.);
            assert_close(damage_at(4, times()), 0.);
        }
    }

    #[test]
    fn flight_deals_no_damage() {
        assert_close(damage_at(0, [f64::from(IGNITES_AT)]), 0.);
    }

    #[test]
    fn burst_lands_once_when_the_clock_stands_still_or_jumps() {
        let burst = f64::from(BURSTS_AT);
        assert_close(damage_at(3, [burst - 0.01, burst + 0.01, burst + 0.01, burst + 0.02]), 13.);
        assert_close(damage_at(3, [burst, burst, burst + 0.02]), 13.);
        assert_close(damage_at(3, [burst - 0.01, burst - 0.01]), 3.);
    }
}
