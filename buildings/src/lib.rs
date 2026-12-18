use std::time::Duration;

use bevy::prelude::*;

use alteration::modifiers::prelude::{AttackDamage, AttackRange, AttackSpeed, MaxIntegrityPoints, ModifierBank};
use game_core::prelude::{AutoGridSnap, BuildingType, DrawLevel, MapBound, TowerType, ZDepth};
use indexes::reach_index::ReachKind;
use targeting::{AutoTarget, Targetable, TargetingPaused};
use weaponry::lob::LobPreview;

/// Marker for tower buildings. Starts with [`TargetingPaused`] until the tower becomes operational.
#[derive(Component, Default)]
#[require(Building, AttackRange, ReachKind::Tower, TargetingPaused)]
pub struct Tower;

#[derive(Component, Clone, Debug, Default)]
#[require(AutoGridSnap, ZDepth::Building, DrawLevel::OnGround, MaxIntegrityPoints, MapBound, ModifierBank, Targetable::BUILDING)]
pub struct Building;

#[derive(Component)]
#[require(Building, BuildingType = BuildingType::MainBase)]
pub struct MainBase;

#[derive(Component)]
#[require(Building, BuildingType = BuildingType::EnergyRelay)]
pub struct EnergyRelay;

#[derive(Component)]
#[require(Building, BuildingType = BuildingType::MiningComplex)]
pub struct MiningComplex;

#[derive(Component)]
#[require(Building, BuildingType = BuildingType::Forge)]
pub struct Forge;

/// Building that owns and manages expedition drones.
/// Drones link back via HomeBase relationship; this component tracks capacity.
#[derive(Component)]
#[require(Building, BuildingType = BuildingType::ExplorationCenter)]
pub struct ExplorationCenter {
    pub max_drone_slots: usize,
}
impl ExplorationCenter {
    pub fn new(max_drone_slots: usize) -> Self {
        Self { max_drone_slots }
    }
}

#[derive(Component)]
#[require(Tower, BuildingType = BuildingType::Tower(TowerType::Blaster), AttackSpeed, AttackDamage, TowerShootingTimer, AutoTarget::NEAREST_WISP)]
pub struct TowerBlaster;

#[derive(Component)]
#[require(Tower, BuildingType = BuildingType::Tower(TowerType::Cannon), AttackSpeed, AttackDamage, TowerShootingTimer, LobPreview, AutoTarget::NEAREST_WISP)]
pub struct TowerCannon;

#[derive(Component)]
#[require(Tower, BuildingType = BuildingType::Tower(TowerType::RocketLauncher), AttackSpeed, AttackDamage, TowerShootingTimer, AutoTarget::NEAREST_WISP)]
pub struct TowerRocketLauncher;

#[derive(Component)]
#[require(Tower, BuildingType = BuildingType::Tower(TowerType::Emitter), AttackSpeed, AttackDamage, TowerShootingTimer)]
pub struct TowerEmitter;

#[derive(Component)]
#[require(Tower, BuildingType = BuildingType::Tower(TowerType::Field))]
pub struct TowerField;

#[derive(Component)]
#[require(Tower, BuildingType = BuildingType::Tower(TowerType::Crucible))]
pub struct TowerCrucible;

#[derive(Component)]
#[require(Tower, BuildingType = BuildingType::Tower(TowerType::Lamp))]
pub struct TowerLamp;

#[derive(Component)]
#[require(Tower, BuildingType = BuildingType::Tower(TowerType::Flamethrower), AttackDamage, AutoTarget::NEAREST_WISP)]
pub struct TowerFlamethrower;

#[derive(Component)]
#[require(Tower, BuildingType = BuildingType::Tower(TowerType::Laser), AttackDamage, AutoTarget::NEAREST_WISP)]
pub struct TowerLaser;

#[derive(Component)]
#[require(Tower, BuildingType = BuildingType::Tower(TowerType::BlazeMortar), AttackSpeed, AttackDamage, TowerShootingTimer, LobPreview, AutoTarget::NEAREST_WISP)]
pub struct TowerBlazeMortar;

#[derive(Component)]
#[require(Tower, BuildingType = BuildingType::Tower(TowerType::Inferno), AttackSpeed, TowerShootingTimer)]
pub struct TowerInferno;

#[derive(Component)]
#[require(Tower, BuildingType = BuildingType::Tower(TowerType::Starwell), AttackSpeed, TowerShootingTimer)]
pub struct TowerStarwell;

#[derive(Component)]
#[require(Tower, BuildingType = BuildingType::Tower(TowerType::NapalmBattery), AttackSpeed, TowerShootingTimer, LobPreview, AutoTarget::NEAREST_WISP)]
pub struct TowerNapalmBattery;

#[derive(Component)]
#[require(Tower, BuildingType = BuildingType::Tower(TowerType::Skyflare), AttackSpeed, TowerShootingTimer, LobPreview, AutoTarget::RANDOM_WISP)]
pub struct TowerSkyflare;

/// Fires a beam along one of the four cardinal lanes.
#[derive(Component)]
#[require(Tower, BuildingType = BuildingType::Tower(TowerType::Sunlance), AttackSpeed, AttackDamage, TowerShootingTimer)]
pub struct TowerSunlance;

#[derive(Component, Clone, Default)]
#[require(AttackSpeed)]
pub struct TowerShootingTimer(pub Timer);
impl TowerShootingTimer {
    /// A timer `elapsed` seconds into its reload.
    pub fn from_elapsed(elapsed: f32) -> Self {
        let mut timer = Timer::default();
        timer.set_elapsed(Duration::from_secs_f32(elapsed));
        Self(timer)
    }
}

pub mod prelude {
    pub use super::{
        Building,
        EnergyRelay,
        ExplorationCenter,
        Forge,
        MainBase,
        MiningComplex,
        Tower,
        TowerBlaster,
        TowerBlazeMortar,
        TowerCannon,
        TowerCrucible,
        TowerEmitter,
        TowerField,
        TowerFlamethrower,
        TowerInferno,
        TowerLamp,
        TowerLaser,
        TowerNapalmBattery,
        TowerRocketLauncher,
        TowerShootingTimer,
        TowerSkyflare,
        TowerStarwell,
        TowerSunlance,
    };
}
