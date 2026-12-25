//! What things are made of, and what follows from it for their weight, their grip, the rain on them and a blow.

use serde::{Deserialize, Serialize};

/// What something is made of. One name for it in the whole engine.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum MadeOf {
    /// Found out from what else is known of the thing: its painted layer, its material, or a word in their names.
    #[default]
    Auto,
    Stone,
    Brick,
    Gravel,
    Sand,
    Earth,
    Mud,
    Grass,
    Wood,
    Metal,
    Glass,
    Clay,
    Cloth,
    Ice,
    Snow,
    Flesh,
    Plastic,
}

/// How a blow parts it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Breaks {
    /// It gives way, or is too tough.
    Never,
    /// Into lumps.
    Lumps,
    /// Along its grain, into long pieces.
    Splinters,
    /// Into thin and sharp ones that run out from the blow.
    Shards,
    /// Into grains and dust.
    Crumbs,
}

/// What flies up when something hits it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RisesFrom {
    Nothing,
    Dust,
    RedDust,
    Stones,
    Sand,
    Crumbs,
    Clods,
    Blades,
    Splinters,
    Sparks,
    Shards,
    Threads,
    Chips,
    Snow,
}

/// What is known of a kind.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Facts {
    /// Kilograms of a cubic metre of it, without holes.
    pub density: f32,
    pub friction: f32,
    /// How much water it takes in, from 0 for none to 1.
    pub soaks: f32,
    /// What is left of its colour when it is soaked, from 0 to 1.
    pub wet_color: f32,
    /// How well it burns when it is dry, from 0 for not at all to 1.
    pub burns: f32,
    pub breaks: Breaks,
    pub rises: RisesFrom,
    /// The kind that a step on it and rain sound like, where it has no sounds of its own.
    pub sounds: MadeOf,
}

impl MadeOf {
    /// All of them, in the order of their numbers.
    pub const ALL: [Self; 17] = [
        Self::Auto,
        Self::Stone,
        Self::Brick,
        Self::Gravel,
        Self::Sand,
        Self::Earth,
        Self::Mud,
        Self::Grass,
        Self::Wood,
        Self::Metal,
        Self::Glass,
        Self::Clay,
        Self::Cloth,
        Self::Ice,
        Self::Snow,
        Self::Flesh,
        Self::Plastic,
    ];
    /// As documents and scripts write them, in the same order.
    pub const NAMES: [&'static str; 17] = [
        "auto", "stone", "brick", "gravel", "sand", "earth", "mud", "grass", "wood", "metal", "glass", "clay", "cloth", "ice", "snow",
        "flesh", "plastic",
    ];

    pub fn name(self) -> &'static str {
        Self::NAMES[self as usize]
    }

    /// `None` for [`Auto`](Self::Auto).
    pub fn known(self) -> Option<Self> {
        (self != Self::Auto).then_some(self)
    }

    /// By a word in the name of a layer, a material or a tag, such as `Old_Planks-02`. The first word that says it counts.
    pub fn of_name(name: &str) -> Option<Self> {
        let mut word = String::new();
        let mut before = ' ';
        for letter in name.chars().chain([' ']) {
            // `RustyIron` is two words as well.
            let ends = !letter.is_alphabetic() || letter.is_uppercase() && before.is_lowercase();
            if ends && !word.is_empty() {
                if let Some(found) = of_word(&word) {
                    return Some(found);
                }
                word.clear();
            }
            if letter.is_alphabetic() {
                word.extend(letter.to_lowercase());
            }
            before = letter;
        }
        None
    }

    /// Of something that nobody knows more about it has those of stone.
    pub fn facts(self) -> &'static Facts {
        &FACTS[(self as usize).max(1) - 1]
    }
}

fn of_word(word: &str) -> Option<MadeOf> {
    let one = |word: &str| {
        Some(match word {
            "stone" | "rock" | "concrete" | "cement" | "asphalt" | "tarmac" | "cobble" | "cobblestone" | "marble" | "granite" | "slate"
            | "pavement" | "paving" | "boulder" | "cliff" | "plaster" | "stucco" => MadeOf::Stone,
            "brick" => MadeOf::Brick,
            "gravel" | "pebble" | "rubble" => MadeOf::Gravel,
            "sand" | "beach" | "dune" => MadeOf::Sand,
            "earth" | "dirt" | "soil" => MadeOf::Earth,
            "mud" | "swamp" => MadeOf::Mud,
            "grass" | "lawn" | "meadow" | "moss" | "leaf" | "leave" | "foliage" => MadeOf::Grass,
            "wood" | "wooden" | "plank" | "timber" | "oak" | "pine" | "bark" | "log" | "crate" | "parquet" | "plywood" => MadeOf::Wood,
            "metal" | "iron" | "steel" | "copper" | "brass" | "bronze" | "aluminium" | "aluminum" | "chrome" | "gold" | "silver"
            | "tin" => MadeOf::Metal,
            "glass" | "window" => MadeOf::Glass,
            "clay" | "ceramic" | "terracotta" | "porcelain" | "pottery" | "tile" => MadeOf::Clay,
            "cloth" | "fabric" | "carpet" | "cotton" | "linen" | "wool" | "leather" | "canvas" | "awning" | "curtain" => MadeOf::Cloth,
            "ice" => MadeOf::Ice,
            "snow" => MadeOf::Snow,
            "flesh" | "skin" | "meat" => MadeOf::Flesh,
            "plastic" | "rubber" | "vinyl" => MadeOf::Plastic,
            _ => return None,
        })
    };
    // Also more than one of them.
    one(word).or_else(|| one(word.strip_suffix('s')?))
}

const fn facts(
    [density, friction, soaks, wet_color, burns]: [f32; 5],
    breaks: Breaks,
    rises: RisesFrom,
    sounds: MadeOf,
) -> Facts {
    Facts { density, friction, soaks, wet_color, burns, breaks, rises, sounds }
}

/// Without `Auto`.
const FACTS: [Facts; 16] = [
    facts([2_500.0, 0.7, 0.3, 0.6, 0.0], Breaks::Lumps, RisesFrom::Dust, MadeOf::Stone),
    facts([1_900.0, 0.7, 0.8, 0.5, 0.0], Breaks::Lumps, RisesFrom::RedDust, MadeOf::Stone),
    facts([1_700.0, 0.6, 0.5, 0.55, 0.0], Breaks::Crumbs, RisesFrom::Stones, MadeOf::Gravel),
    facts([1_600.0, 0.5, 0.9, 0.5, 0.0], Breaks::Crumbs, RisesFrom::Sand, MadeOf::Sand),
    facts([1_400.0, 0.6, 0.9, 0.45, 0.0], Breaks::Crumbs, RisesFrom::Crumbs, MadeOf::Earth),
    facts([1_700.0, 0.35, 1.0, 0.6, 0.0], Breaks::Never, RisesFrom::Clods, MadeOf::Mud),
    facts([1_200.0, 0.6, 0.5, 0.75, 0.5], Breaks::Never, RisesFrom::Blades, MadeOf::Grass),
    facts([600.0, 0.5, 0.6, 0.55, 0.7], Breaks::Splinters, RisesFrom::Splinters, MadeOf::Wood),
    facts([7_800.0, 0.4, 0.0, 1.0, 0.0], Breaks::Never, RisesFrom::Sparks, MadeOf::Metal),
    facts([2_500.0, 0.3, 0.0, 1.0, 0.0], Breaks::Shards, RisesFrom::Shards, MadeOf::Glass),
    facts([1_900.0, 0.6, 0.7, 0.6, 0.0], Breaks::Shards, RisesFrom::Shards, MadeOf::Clay),
    facts([300.0, 0.6, 1.0, 0.5, 0.9], Breaks::Never, RisesFrom::Threads, MadeOf::Cloth),
    facts([917.0, 0.05, 0.0, 1.0, 0.0], Breaks::Shards, RisesFrom::Chips, MadeOf::Ice),
    facts([300.0, 0.3, 1.0, 0.8, 0.0], Breaks::Crumbs, RisesFrom::Snow, MadeOf::Snow),
    facts([985.0, 0.6, 0.2, 0.85, 0.0], Breaks::Never, RisesFrom::Nothing, MadeOf::Earth),
    facts([950.0, 0.4, 0.0, 1.0, 0.3], Breaks::Lumps, RisesFrom::Nothing, MadeOf::Plastic),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_says_what_it_is_made_of() {
        for (name, kind) in [
            ("Old_Planks-02", Some(MadeOf::Wood)),
            ("RustyIron", Some(MadeOf::Metal)),
            ("paving stones", Some(MadeOf::Stone)),
            ("T_Grass_D", Some(MadeOf::Grass)),
            ("glasses", None),
            ("Stonehenge", None),
            ("", None),
        ] {
            assert_eq!(MadeOf::of_name(name), kind, "{name}");
        }
        for (at, kind) in MadeOf::ALL.into_iter().enumerate() {
            assert_eq!(kind as usize, at);
            assert_eq!(MadeOf::of_name(kind.name()), kind.known());
        }
    }

    /// What floats and what sinks, and that nothing has a number that can't be.
    #[test]
    fn the_facts_are_sound() {
        let floats = |kind: MadeOf| kind.facts().density < 1_000.0;
        assert!([MadeOf::Wood, MadeOf::Ice, MadeOf::Flesh, MadeOf::Plastic].into_iter().all(floats));
        assert!(![MadeOf::Stone, MadeOf::Metal, MadeOf::Glass, MadeOf::Clay].into_iter().any(floats));
        assert_eq!(MadeOf::Auto.facts(), MadeOf::Stone.facts());
        for kind in MadeOf::ALL {
            let facts = kind.facts();
            assert!([facts.soaks, facts.wet_color, facts.burns].iter().all(|part| (0.0..=1.0).contains(part)), "{kind:?}");
            assert!(facts.soaks > 0.0 || facts.wet_color == 1.0, "{kind:?} gets darker without any water in it");
        }
    }
}
