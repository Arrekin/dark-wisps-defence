//! # Lamp Tower
//!
//! Light evolution of the Field tower. Spawns a [`LampField`] that competes for territory with
//! other fields, plus a [`LampBulb`] child entity drawn over the tower sprite.
//!
//! `LampBulb` tracks operational state and on/off [`GameClock`] timestamps so the bulb shader
//! drives its warm-up flicker and cool-down ember purely on the GPU.

use bevy::{
    prelude::*,
    reflect::TypePath,
    render::render_resource::{AsBindGroup, BlendState, ShaderType},
    sprite_render::MaterialExtension2d,
};

use almanach::{AlmanachRegistrations, AttackRangeInfo, BuildingInfo, prelude::*};
use alteration::{
    effects::prelude::*,
    modifiers::prelude::*,
};
use buildings::prelude::*;
use fields::{
    field::GeneratedField,
    prelude::*,
};
use game_core::prelude::*;
use grids::placement::{PlaceRequest, PlaceResult, PlacementObject, PlacementSession};
use hud::prelude::{IndicatorDisplay, IndicatorType, Indicators};
use indexes::reach::{ReachRule, ReachShape};
use logging::prelude::*;
use persistence::prelude::*;
use resources::prelude::*;
use session::GameClock;
use shards::prelude::*;
use states::prelude::*;
use visuals::{
    clock::ClockInstant,
    lane::{LaneMaterial, LaneMaterialHandle, LanePlugin, LaneVisual},
    shader::seed_from_entity,
};

use crate::common::*;

pub(crate) struct TowerLampPlugin;
impl Plugin for TowerLampPlugin {
    fn build(&self, app: &mut App) {
        let almanach_info = BuilderTowerLamp::almanach_info(app.world().resource::<AssetServer>());
        app
            .add_plugins(LanePlugin::<LampBulb>::default())
            .add_systems(PostStartup, set_lamp_bulb_sprite)
            .add_observer(BuilderTowerLamp::on_builder_add_spawn_tower_lamp)
            .add_observer(on_tower_lamp_place_request_do_so)
            .add_systems(CollectSave, collect_tower_lamps)
            .register_loader(MapLoadingStage::SpawnMapElements, "tower_lamps", load_tower_lamps)
            .register_building(BuildingType::Tower(TowerType::Lamp), almanach_info);
    }
}

// Field size
/// Radius in cells. The half-cell fraction aligns the rim with cell borders along the grid axes.
const FIELD_RANGE_CELLS: f32 = 7.5;

// Bulb
/// Bulb quad scale relative to the tower sprite, giving light room to spill past the sprite bounds.
/// Mirrors `QUAD_SCALE` in `assets/shaders/towers/lamp/bulb.wesl`.
const BULB_QUAD_SCALE: f32 = 2.;

#[derive(Component, SSS)]
pub(crate) struct BuilderTowerLamp {
    pub grid_position: GridPosition,
    /// Custom integrity points, or `None` to use the fresh-spawn baseline.
    pub integrity_points: Option<IntegrityPoints>,
    /// Set when the player disabled this building. `None` on fresh spawn.
    pub disabled_by_player: Option<DisabledByPlayer>,
}

impl BuilderTowerLamp {
    pub fn almanach_info(asset_server: &AssetServer) -> BuildingInfo {
        BuildingInfo {
            name: "Lamp".to_string(),
            description: "Shines a lamp over the space its field claims. Has no effect yet.".to_string(),
            sprite: asset_server.load("buildings/tower_field.png"),
            top_sprite: None,
            grid_imprint: GridImprint::Plus { extents: 1 },
            attack_range: Some(AttackRangeInfo::new(ReachShape::Circle, ReachRule::ALL_ENCOMPASSING)),
            cost: vec![ResourceAmount::new(ResourceType::DarkOre, 500)],
            baseline: ModifierContributions::from([
                (ModifierType::MaxIntegrityPoints, 100.),
                (ModifierType::MaxAttackRange, FIELD_RANGE_CELLS),
            ]),
            sockets: vec![
                ("field_range".into(), ShardSocket::new(ShardType::Reach, "Field range", ModifierType::MaxAttackRange, [2., 4., 6.])),
            ],
        }
    }

    pub fn new(grid_position: GridPosition) -> Self { Self { grid_position, integrity_points: None, disabled_by_player: None } }
    pub fn with_integrity_points(mut self, integrity_points: f32) -> Self {
        self.integrity_points = Some(IntegrityPoints::new(integrity_points));
        self
    }
    pub fn with_disabled_by_player(mut self, disabled_by_player: bool) -> Self {
        self.disabled_by_player = disabled_by_player.then_some(DisabledByPlayer);
        self
    }

    pub fn on_builder_add_spawn_tower_lamp(
        trigger: On<Add<BuilderTowerLamp>>,
        mut commands: Commands,
        almanach: Res<Almanach>,
        builders: Query<&BuilderTowerLamp>,
    ) {
        let entity = trigger.entity;
        let Ok(builder) = builders.get(entity) else { return; };

        let building_info = almanach.get_building_info(BuildingType::Tower(TowerType::Lamp));

        let area = GridArea::new(builder.grid_position, building_info.grid_imprint);
        let bulb_size = building_info.grid_imprint.world_size() * BULB_QUAD_SCALE;
        commands.entity(entity)
            .remove::<BuilderTowerLamp>()
            .insert_some(building_info.reach_source())
            .insert_some(builder.integrity_points)
            .insert_some(builder.disabled_by_player)
            .insert((
                TowerLamp,
                building_info.world_sprite(),
                area,
                NeedsPower,
                related![Indicators[
                    IndicatorType::NoPower,
                    IndicatorType::DisabledByPlayer,
                ]],
                related![EffectInstances[
                    (building_info.baseline.clone(), BaselineEffect),
                ]],
                children![
                    IndicatorDisplay::default(),
                    (
                        LampBulb { seed: seed_from_entity(entity), ..default() },
                        Transform::from_scale(bulb_size.extend(1.)),
                        Visibility::Hidden,
                    ),
                ],
            ))
            .observe(Self::on_insert_attack_range_resize_lamp_field)
            .observe(on_technical_state_changed_recompute_operational)
            .observe(Self::on_add_is_operational_unfold_lamp_field)
            .observe(Self::on_remove_is_operational_fold_lamp_field)
            .observe(Self::on_add_is_operational_switch_on_bulb)
            .observe(Self::on_remove_is_operational_switch_off_bulb);
        commands.spawn(BuilderLampField::new(entity, area.world_center()));
        for (content_id, socket) in &building_info.sockets {
            commands.trigger(ShardSocketUpsert::new(entity, content_id.clone(), socket.clone()));
        }
        commands.trigger(TechnicalStateChanged { entity, kind: TechnicalChange::JustSpawned });
    }

    fn on_insert_attack_range_resize_lamp_field(
        trigger: On<Insert<AttackRange>>,
        towers: Query<(&GeneratedField, &AttackRange), With<IsOperational>>,
        mut fields: Query<&mut Field>,
    ) {
        let Ok((generated_field, attack_range)) = towers.get(trigger.entity) else { return; };
        let Ok(mut field) = fields.get_mut(generated_field.field()) else { return; };
        field.target_radius = attack_range.max_in_world_units();
    }

    fn on_add_is_operational_unfold_lamp_field(
        trigger: On<Add<IsOperational>>,
        towers: Query<(&GeneratedField, &AttackRange)>,
        mut fields: Query<&mut Field>,
    ) {
        let Ok((generated_field, attack_range)) = towers.get(trigger.entity) else { return; };
        let Ok(mut field) = fields.get_mut(generated_field.field()) else { return; };
        field.target_radius = attack_range.max_in_world_units();
    }

    fn on_remove_is_operational_fold_lamp_field(
        trigger: On<Remove<IsOperational>>,
        towers: Query<&GeneratedField>,
        mut fields: Query<&mut Field>,
    ) {
        let Ok(generated_field) = towers.get(trigger.entity) else { return; };
        let Ok(mut field) = fields.get_mut(generated_field.field()) else { return; };
        field.target_radius = 0.;
    }

    fn on_add_is_operational_switch_on_bulb(
        trigger: On<Add<IsOperational>>,
        clock: Res<GameClock>,
        towers: Query<&Children>,
        mut bulbs: Query<(&mut LampBulb, &mut Visibility)>,
    ) {
        let Ok(children) = towers.get(trigger.entity) else { return; };
        for &child in children {
            let Ok((mut bulb, mut visibility)) = bulbs.get_mut(child) else { continue; };
            bulb.switch_on(clock.now());
            *visibility = Visibility::Inherited;
        }
    }

    fn on_remove_is_operational_switch_off_bulb(
        trigger: On<Remove<IsOperational>>,
        clock: Res<GameClock>,
        towers: Query<&Children>,
        mut bulbs: Query<&mut LampBulb>,
    ) {
        let Ok(children) = towers.get(trigger.entity) else { return; };
        for &child in children {
            let Ok(mut bulb) = bulbs.get_mut(child) else { continue; };
            bulb.switch_off(clock.now());
        }
    }
}

// ── Bulb ───────────────────────────────────────────────────────────────────────────────

/// Glowing core and spill light drawn as a child of [`TowerLamp`]. Starts `Visibility::Hidden`
/// until the tower first becomes operational so an unpowered tower does not render a cooling ember.
///
/// Field layout mirrors `Instance` in `assets/shaders/towers/lamp/bulb.wesl`.
#[derive(Component, ShaderType, TypePath, Clone, Default)]
#[require(ZDepth::BuildingEffect, DrawLevel::OnGround)]
pub(crate) struct LampBulb {
    /// Game-clock timestamp when the bulb last switched on.
    switched_on: ClockInstant,
    /// Game-clock timestamp when the bulb last switched off.
    switched_off: ClockInstant,
    /// `1` while the tower is operational, `0` otherwise.
    lit: u32,
    seed: f32,
}
impl LampBulb {
    fn switch_on(&mut self, now: f64) {
        self.switched_on = ClockInstant::at(now);
        self.lit = 1;
    }

    fn switch_off(&mut self, now: f64) {
        self.switched_off = ClockInstant::at(now);
        self.lit = 0;
    }
}
impl LaneVisual for LampBulb {
    const LABEL: &'static str = "lamp_bulb";
    const LOOK: &'static str = "shaders::towers::lamp::bulb";
    type Material = LampBulbMaterial;

    /// Premultiplied alpha lets a single pass both mask the sprite's dark orb (`alpha > 0`)
    /// and add pure light (`alpha = 0`).
    fn blend() -> BlendState {
        BlendState::PREMULTIPLIED_ALPHA_BLENDING
    }
}

/// Supplies the tower sprite texture to the bulb shader for metallic spill lighting.
#[derive(Asset, AsBindGroup, TypePath, Clone, Default)]
pub(crate) struct LampBulbMaterial {
    #[texture(1)]
    #[sampler(2)]
    sprite: Option<Handle<Image>>,
}
impl MaterialExtension2d for LampBulbMaterial {}

/// Populates the shared bulb material with the Lamp tower sprite from the almanach.
fn set_lamp_bulb_sprite(
    registrations: Res<AlmanachRegistrations>,
    bulb_material: Res<LaneMaterialHandle<LampBulb>>,
    mut materials: ResMut<Assets<LaneMaterial<LampBulb>>>,
) {
    let building_info = &registrations.buildings[&BuildingType::Tower(TowerType::Lamp)];
    materials.get_mut(&bulb_material.0).unwrap().extension.sprite = Some(building_info.sprite.clone());
}

fn on_tower_lamp_place_request_do_so(
    trigger: On<PlaceRequest>,
    mut rules: BuildingPlacementRules,
    placement_sessions: Query<(&PlacementObject, Option<&GridArea>), With<PlacementSession>>,
) {
    let Ok((&PlacementObject(MapObject::Building(building_type @ BuildingType::Tower(TowerType::Lamp))), area)) = placement_sessions.get(trigger.placement_session) else { return };
    let outcome = area.ok_or(PlaceResult::InvalidSession).and_then(|&area| rules.place(building_type, area, BuilderTowerLamp::new));
    trigger.report(&mut rules.commands, outcome);
}

#[log_tags(Tag::GameSave)]
fn collect_tower_lamps(
    towers: Query<(Entity, &GridArea, &IntegrityPoints, Has<DisabledByPlayer>), With<TowerLamp>>,
    mut save: SaveWriter,
) {
    if towers.is_empty() { return; }

    #[debug_dev("Saving {} tower lamps", rows.len())]
    let rows: Vec<(u32, GridPosition, f32, bool)> = towers
        .iter()
        .map(|(entity, area, integrity_points, disabled_by_player)| {
            (
                entity.index_u32(),
                area.origin,
                integrity_points.current,
                disabled_by_player,
            )
        })
        .collect();
    save.submit(move |ctx| {
        for (id, grid_position, integrity_points, disabled_by_player) in rows {
            ctx.save_marker("tower_lamps", id)?;
            ctx.save_grid_position(id, grid_position)?;
            ctx.save_integrity_points(id, integrity_points)?;
            if disabled_by_player {
                ctx.save_disabled_by_player(id)?;
            }
        }
        Ok(())
    });
}

fn load_tower_lamps(ctx: &mut LoadContext) -> LoadResult {
    ctx.for_each_entity("SELECT id FROM tower_lamps", |ctx, old_id, entity, _| {
        let grid_position = ctx.grid_position(old_id)?;
        let integrity_points = ctx.integrity_points(old_id)?;
        let disabled_by_player = ctx.disabled_by_player(old_id)?;
        let builder = BuilderTowerLamp::new(grid_position)
            .with_integrity_points(integrity_points)
            .with_disabled_by_player(disabled_by_player);
        ctx.insert(entity, builder);
        Ok(())
    })
}
