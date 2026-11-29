//! New villagers: a project that adds a villager to the game, exported as a
//! mod, rather than changing one the game has.

use std::collections::BTreeMap;
use std::fmt;

use mint_core::Project;

/// Export target option of a new villager: its mod's name.
pub const OPTION_MOD: &str = "mod";
/// Export target option of a new villager: its villager slot.
pub const OPTION_SLOT: &str = "slot";
/// Export target option of a new villager: its in-game name.
pub const OPTION_NAME: &str = "name";
/// Export target option of a new villager: its catchphrase.
pub const OPTION_CATCHPHRASE: &str = "catchphrase";
/// Export target option of a new villager: its personality.
pub const OPTION_PERSONALITY: &str = "personality";

const NEW_VILLAGER_OPTIONS: [&str; 5] = [
    OPTION_MOD,
    OPTION_SLOT,
    OPTION_NAME,
    OPTION_CATCHPHRASE,
    OPTION_PERSONALITY,
];

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum VillagerError {
    #[error(
        "the mod name {0:?} must start with a lowercase letter, followed by lowercase letters, digits, or _"
    )]
    ModName(String),
    #[error("the villager slot {0:?} must be a number from 0 to {max}", max = VillagerSlot::COUNT - 1)]
    Slot(String),
    #[error("the {field} is empty")]
    EmptyText { field: &'static str },
    #[error("the {field} {text:?} is longer than the game's {max} characters")]
    LongText {
        field: &'static str,
        text: String,
        max: usize,
    },
    #[error("the {field} {text:?} has {ch:?}, which the game shows as another character")]
    BadCharacter {
        field: &'static str,
        text: String,
        ch: char,
    },
    #[error("{0:?} is not a personality; the personalities are {list}", list = Personality::ALL.map(Personality::key).join(", "))]
    Personality(String),
    #[error("the project's new villager options lack {0:?}")]
    Missing(&'static str),
}

/// The name of a mod, which also prefixes the C symbols it defines.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModName(String);

impl ModName {
    pub fn new(name: &str) -> Result<Self, VillagerError> {
        let mut chars = name.chars();
        let ok = chars.next().is_some_and(|c| c.is_ascii_lowercase())
            && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
        if ok {
            Ok(Self(name.to_owned()))
        } else {
            Err(VillagerError::ModName(name.to_owned()))
        }
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The prefix of the C symbols the mod defines, which no symbol of the
    /// game's starts with.
    #[must_use]
    pub fn symbol_prefix(&self) -> String {
        format!("mod_{}", self.0)
    }
}

impl fmt::Display for ModName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// One of the places a new villager can take in the game's villager list,
/// which fixes its villager ID. Saves store villagers by ID, so a villager
/// keeps its slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct VillagerSlot(u8);

impl VillagerSlot {
    /// The game marks "no villager" with name ID 0xFF, and the 238 original
    /// villager list entries come first, so 17 more fit.
    pub const COUNT: u8 = 17;

    pub fn new(slot: u8) -> Result<Self, VillagerError> {
        if slot < Self::COUNT {
            Ok(Self(slot))
        } else {
            Err(VillagerError::Slot(slot.to_string()))
        }
    }

    pub fn parse(text: &str) -> Result<Self, VillagerError> {
        text.trim()
            .parse::<u8>()
            .map_err(|_| VillagerError::Slot(text.to_owned()))
            .and_then(Self::new)
    }

    #[must_use]
    pub fn get(self) -> u8 {
        self.0
    }

    /// The villager's ID in the game.
    #[must_use]
    pub fn villager_id(self) -> u16 {
        0xE0EE + u16::from(self.0)
    }
}

/// Text the game shows, of at most `N` characters, each of which the game
/// draws as the ASCII character it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GameText<const N: usize>(String);

/// The ASCII characters the game's character set has at their ASCII codes;
/// the rest of printable ASCII (`#`, `*`, `[`, and others) draw as accented
/// letters or symbols.
fn shows_as_ascii(c: char) -> bool {
    c.is_ascii_alphanumeric() || " !\"%&'(),-.:<=>?@_".contains(c)
}

impl<const N: usize> GameText<N> {
    pub fn new(field: &'static str, text: &str) -> Result<Self, VillagerError> {
        if text.is_empty() {
            return Err(VillagerError::EmptyText { field });
        }
        if let Some(ch) = text.chars().find(|&c| !shows_as_ascii(c)) {
            return Err(VillagerError::BadCharacter {
                field,
                text: text.to_owned(),
                ch,
            });
        }
        if text.len() > N {
            return Err(VillagerError::LongText {
                field,
                text: text.to_owned(),
                max: N,
            });
        }
        Ok(Self(text.to_owned()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The game's bytes for the text, padded with spaces as the game pads
    /// names.
    #[must_use]
    pub fn bytes(&self) -> [u8; N] {
        let mut out = [b' '; N];
        out[..self.0.len()].copy_from_slice(self.0.as_bytes());
        out
    }
}

/// A villager's kind of character, which picks its dialogue.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Personality {
    Normal,
    Peppy,
    Lazy,
    Jock,
    Cranky,
    Snooty,
}

impl Personality {
    pub const ALL: [Self; 6] = [
        Self::Normal,
        Self::Peppy,
        Self::Lazy,
        Self::Jock,
        Self::Cranky,
        Self::Snooty,
    ];

    /// How a project names the personality.
    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Peppy => "peppy",
            Self::Lazy => "lazy",
            Self::Jock => "jock",
            Self::Cranky => "cranky",
            Self::Snooty => "snooty",
        }
    }

    pub fn parse(key: &str) -> Result<Self, VillagerError> {
        Self::ALL
            .into_iter()
            .find(|p| p.key() == key)
            .ok_or_else(|| VillagerError::Personality(key.to_owned()))
    }

    /// The decomp's name for it.
    pub(crate) fn c_name(self) -> &'static str {
        match self {
            Self::Normal => "mNpc_LOOKS_GIRL",
            Self::Peppy => "mNpc_LOOKS_KO_GIRL",
            Self::Lazy => "mNpc_LOOKS_BOY",
            Self::Jock => "mNpc_LOOKS_SPORT_MAN",
            Self::Cranky => "mNpc_LOOKS_GRIM_MAN",
            Self::Snooty => "mNpc_LOOKS_NANIWA_LADY",
        }
    }

    pub(crate) fn from_c_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.c_name() == name)
    }
}

/// What a project that adds a villager says about it. The villager is
/// otherwise its base villager's (the one the project was imported from):
/// its clothes, umbrella, house, and how it joins a town.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewVillager {
    pub mod_name: ModName,
    pub slot: VillagerSlot,
    pub name: GameText<8>,
    pub catchphrase: GameText<10>,
    pub personality: Personality,
}

impl NewVillager {
    /// The project's new villager, or `None` for a project that changes a
    /// villager the game has.
    pub fn of(project: &Project) -> Result<Option<Self>, VillagerError> {
        let options = &project.target().options;
        if !options.contains_key(OPTION_MOD) {
            return Ok(None);
        }
        let get = |key: &'static str| {
            options
                .get(key)
                .map(String::as_str)
                .ok_or(VillagerError::Missing(key))
        };
        Ok(Some(Self {
            mod_name: ModName::new(get(OPTION_MOD)?)?,
            slot: VillagerSlot::parse(get(OPTION_SLOT)?)?,
            name: GameText::new("name", get(OPTION_NAME)?)?,
            catchphrase: GameText::new("catchphrase", get(OPTION_CATCHPHRASE)?)?,
            personality: Personality::parse(get(OPTION_PERSONALITY)?)?,
        }))
    }

    /// `options` with this villager's in place of any new villager's.
    #[must_use]
    pub fn with_options(&self, options: &BTreeMap<String, String>) -> BTreeMap<String, String> {
        let mut out = options.clone();
        for (key, value) in [
            (OPTION_MOD, self.mod_name.as_str().to_owned()),
            (OPTION_SLOT, self.slot.get().to_string()),
            (OPTION_NAME, self.name.as_str().to_owned()),
            (OPTION_CATCHPHRASE, self.catchphrase.as_str().to_owned()),
            (OPTION_PERSONALITY, self.personality.key().to_owned()),
        ] {
            out.insert(key.to_owned(), value);
        }
        debug_assert!(NEW_VILLAGER_OPTIONS.iter().all(|k| out.contains_key(*k)));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn game_text_pads_and_refuses_what_the_game_shows_otherwise() {
        let name = GameText::<8>::new("name", "Wolfcat").unwrap();
        assert_eq!(&name.bytes(), b"Wolfcat ");
        assert!(GameText::<8>::new("name", "Wolfcat!").is_ok());
        assert!(matches!(
            GameText::<8>::new("name", "Wolfcat!!"),
            Err(VillagerError::LongText { max: 8, .. })
        ));
        assert!(matches!(
            GameText::<8>::new("name", "a#b"),
            Err(VillagerError::BadCharacter { ch: '#', .. })
        ));
        assert!(matches!(
            GameText::<8>::new("name", "é"),
            Err(VillagerError::BadCharacter { .. })
        ));
        assert_eq!(
            GameText::<8>::new("name", ""),
            Err(VillagerError::EmptyText { field: "name" })
        );
    }

    #[test]
    fn names_and_slots_are_checked() {
        assert!(ModName::new("wolf_cat2").is_ok());
        for bad in ["", "2cat", "Cat", "cat-2", "_cat"] {
            assert!(ModName::new(bad).is_err(), "{bad:?}");
        }
        assert_eq!(
            VillagerSlot::parse("16").map(VillagerSlot::villager_id),
            Ok(0xE0FE)
        );
        assert!(VillagerSlot::parse("17").is_err());
        assert!(VillagerSlot::parse("-1").is_err());
    }

    #[test]
    fn options_round_trip() {
        let v = NewVillager {
            mod_name: ModName::new("wolfcat").unwrap(),
            slot: VillagerSlot::new(3).unwrap(),
            name: GameText::new("name", "Wolfcat").unwrap(),
            catchphrase: GameText::new("catchphrase", "rawr").unwrap(),
            personality: Personality::Cranky,
        };
        let (mut project, _) = crate::roundtrip::synthetic_project();
        assert_eq!(NewVillager::of(&project), Ok(None));
        project.set_target_options(v.with_options(&project.target().options));
        assert_eq!(NewVillager::of(&project), Ok(Some(v)));
        let mut options = project.target().options.clone();
        options.remove(OPTION_SLOT);
        project.set_target_options(options);
        assert_eq!(
            NewVillager::of(&project),
            Err(VillagerError::Missing(OPTION_SLOT))
        );
    }
}
