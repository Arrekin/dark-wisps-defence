//! Stat components, modifier types, and per-entity stat calculation via [`ModifierBank`].
//!
//! ## Future Directions
//!
//! The modifier model is intentionally simple for now. When new features outgrow fixed rules in
//! [`ModifierBank`], consider:
//! - **Per-bank aggregation config** — each [`ModifierBank`] carries its own aggregation rules.
//! - **Self-describing modifiers** — each modifier defines how it behaves, and the bank evaluates
//!   the full modifier family to compute the final stat value.

use bevy::prelude::*;
use smallvec::SmallVec;
use strum::{AsRefStr, EnumString};

use game_core::prelude::{CELL_SIZE, IntegrityPoints, Property};

use crate::effects::ModifierContributions;

pub mod prelude {
    pub use super::{
        AttackDamage, AttackRange, AttackSpeed,
        EnergySupplyRange, IncomingDamageMultiplier,
        MaxIntegrityPoints, ModifierBank, ModifierType, MovementSpeed, TurnSpeed,
    };
}

////////////////////////
//  MODIFIER TYPE
////////////////////////

/// Input channel for stat calculation. Effects contribute values keyed by `ModifierType`, which
/// [`ModifierBank`] aggregates into the target's stat components.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, EnumString, AsRefStr)]
pub enum ModifierType {
    AttackSpeed,
    MinAttackRange,
    MaxAttackRange,
    AttackDamage,
    MaxIntegrityPoints,
    MovementSpeedFlat,
    MovementSpeedSlowPercentage,
    EnergySupplyRange,
    IncomingDamageMultiplier,
    TurnSpeed,
}

#[derive(Component, Clone, Copy, PartialEq, Property)]
#[component(immutable)]
#[require(IntegrityPoints)]
pub struct MaxIntegrityPoints(f32);
impl Default for MaxIntegrityPoints {
    fn default() -> Self {
        Self::new(f32::MAX)
    }
}
#[derive(Component, Default, Clone, Copy, PartialEq, Property)]
#[component(immutable)]
pub struct MovementSpeed(f32);
#[derive(Component, Default, Clone, Copy, PartialEq, Property)]
#[component(immutable)]
pub struct AttackSpeed(f32);
#[derive(Component, Default, Clone, Copy, PartialEq, Property)]
#[component(immutable)]
pub struct AttackDamage(f32);
/// Attack range limits in cells. A positive `min` excludes the inner region.
#[derive(Component, Default, Clone, Copy, Debug, PartialEq)]
#[component(immutable)]
pub struct AttackRange {
    pub min: f32,
    pub max: f32,
}
impl AttackRange {
    pub fn max_in_world_units(&self) -> f32 {
        self.max * CELL_SIZE
    }
}
#[derive(Component, Default, Clone, Copy, PartialEq, Property)]
#[component(immutable)]
pub struct EnergySupplyRange(f32);
#[derive(Component, Clone, Copy, PartialEq, Property)]
#[component(immutable)]
pub struct IncomingDamageMultiplier(f32);
impl Default for IncomingDamageMultiplier {
    fn default() -> Self { Self::new(1.0) }
}
#[derive(Component, Default, Clone, Copy, PartialEq, Property)]
#[component(immutable)]
pub struct TurnSpeed(f32);

////////////////////////
//  MODIFIER BANK
////////////////////////

// Stat limits
/// Floor on materialized [`MovementSpeed`] so slowed entities never come to a full stop.
const MIN_MOVEMENT_SPEED: f32 = 4.0;

/// Per-entity store of active modifier contributions, grouped by [`ModifierType`] and identified by effect entity.
/// Aggregates each group and writes the resulting stat components.
///
/// Removing an effect visits only the groups of the modifiers it contributed. Groups stay once created, so a
/// returning modifier reuses its group.
#[derive(Component, Default)]
pub struct ModifierBank {
    groups: Vec<(ModifierType, SmallVec<[(Entity, f32); 4]>)>,
}
impl ModifierBank {
    fn insert(&mut self, effect_entity: Entity, modifier: ModifierType, value: f32) {
        let index = self.groups.iter().position(|(group_modifier, _)| *group_modifier == modifier).unwrap_or_else(|| {
            self.groups.push((modifier, SmallVec::new()));
            self.groups.len() - 1
        });
        self.groups[index].1.push((effect_entity, value));
    }

    fn remove(&mut self, effect_entity: Entity, modifier: ModifierType) {
        let Some((_, contributions)) = self.groups.iter_mut().find(|(group_modifier, _)| *group_modifier == modifier) else { return; };
        let Some(index) = contributions.iter().position(|(entry_effect, _)| *entry_effect == effect_entity) else { return; };
        contributions.swap_remove(index);
    }

    /// Combines active contributions for `modifier`, defaulting to its identity value when empty.
    fn aggregate(&self, modifier: ModifierType) -> f32 {
        let values = self.groups.iter()
            .find(|(group_modifier, _)| *group_modifier == modifier)
            .into_iter()
            .flat_map(|(_, contributions)| contributions.iter().map(|&(_, value)| value));
        match modifier {
            ModifierType::AttackSpeed
            | ModifierType::MinAttackRange
            | ModifierType::MaxAttackRange
            | ModifierType::AttackDamage
            | ModifierType::MaxIntegrityPoints
            | ModifierType::MovementSpeedFlat
            | ModifierType::EnergySupplyRange
            | ModifierType::TurnSpeed => values.fold(0.0, |acc, v| acc + v),
            ModifierType::MovementSpeedSlowPercentage => values.fold(0.0, f32::max),
            ModifierType::IncomingDamageMultiplier => values.fold(1.0, f32::max),
        }
    }

    fn attack_range(&self) -> AttackRange {
        AttackRange {
            min: self.aggregate(ModifierType::MinAttackRange),
            max: self.aggregate(ModifierType::MaxAttackRange),
        }
    }

    fn movement_speed(&self) -> MovementSpeed {
        let flat = self.aggregate(ModifierType::MovementSpeedFlat);
        let slow = self.aggregate(ModifierType::MovementSpeedSlowPercentage);
        MovementSpeed::new((flat * (1.0 - slow / 100.0)).max(MIN_MOVEMENT_SPEED))
    }

    /// Recomputes the stat component affected by `modifier` and inserts it if its value changed.
    fn materialize(&self, modifier: ModifierType, entity_commands: &mut EntityCommands) {
        let value = || self.aggregate(modifier);
        match modifier {
            ModifierType::AttackSpeed => entity_commands.insert_if_neq(AttackSpeed::new(value())),
            ModifierType::MinAttackRange | ModifierType::MaxAttackRange => entity_commands.insert_if_neq(self.attack_range()),
            ModifierType::AttackDamage => entity_commands.insert_if_neq(AttackDamage::new(value())),
            ModifierType::MaxIntegrityPoints => entity_commands.insert_if_neq(MaxIntegrityPoints::new(value())),
            ModifierType::MovementSpeedFlat | ModifierType::MovementSpeedSlowPercentage => {
                entity_commands.insert_if_neq(self.movement_speed())
            }
            ModifierType::EnergySupplyRange => entity_commands.insert_if_neq(EnergySupplyRange::new(value())),
            ModifierType::IncomingDamageMultiplier => entity_commands.insert_if_neq(IncomingDamageMultiplier::new(value())),
            ModifierType::TurnSpeed => entity_commands.insert_if_neq(TurnSpeed::new(value())),
        };
    }

    /// Applies all contributions from an effect instance to this bank and re-materializes affected stats.
    pub fn apply_contributions(
        &mut self,
        effect_entity: Entity,
        contributions: &ModifierContributions,
        entity_commands: &mut EntityCommands,
    ) {
        for (modifier, value) in contributions.iter() {
            self.insert(effect_entity, modifier, value);
        }
        // Materialize after inserting all contributions so composite stats see the complete update.
        for (modifier, _) in contributions.iter() {
            self.materialize(modifier, entity_commands);
        }
    }

    /// Removes all contributions from an effect instance from this bank and re-materializes affected stats.
    pub fn remove_contributions(
        &mut self,
        effect_entity: Entity,
        contributions: &ModifierContributions,
        entity_commands: &mut EntityCommands,
    ) {
        for (modifier, _) in contributions.iter() {
            self.remove(effect_entity, modifier);
        }
        // Materialize after removing all contributions so composite stats see the complete update.
        for (modifier, _) in contributions.iter() {
            self.materialize(modifier, entity_commands);
        }
    }
}
