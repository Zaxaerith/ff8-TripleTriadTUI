// SPDX-License-Identifier: GPL-3.0-only
//! Frozen foundational types for `ttt-core` (Contract 1).
//! Parallel workers may extend this module with new types/methods, but MUST NOT
//! break existing public variants or field signatures during Wave 1.

use serde::{Deserialize, Serialize};

/// Canonical FFVIII card ID (`0..=109`), matching PS1 `g_tripleTriadCardStats`.
pub type CardId = u8;

/// Board cell index (`0..=8`, row-major: `row * 3 + col`, 0=NW, 4=Center, 8=SE).
pub type CellIdx = u8;

/// Card owner / seat matching PS1 `SLUS-008.92` (`0 = Opponent/Red`, `1 = Player/Blue`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum Owner {
    /// Red side (PS1 Player 0, left hand).
    Opponent = 0,
    /// Blue side (PS1 Player 1, right hand).
    Player = 1,
}

impl Owner {
    #[inline]
    pub const fn flip(self) -> Self {
        match self {
            Self::Opponent => Self::Player,
            Self::Player => Self::Opponent,
        }
    }

    #[inline]
    pub const fn index(self) -> usize {
        self as usize
    }

    /// Single-character `TTPos` code (`'B'` for Player/Blue, `'R'` for Opponent/Red).
    #[inline]
    pub const fn to_ttpos_char(self) -> char {
        match self {
            Self::Player => 'B',
            Self::Opponent => 'R',
        }
    }

    /// Lowercase `TTPos` original-owner suffix (`'b'` for Player, `'r'` for Opponent).
    #[inline]
    pub const fn to_ttpos_origin_char(self) -> char {
        match self {
            Self::Player => 'b',
            Self::Opponent => 'r',
        }
    }

    /// Parse uppercase `'B'`/`'R'` `TTPos` owner code.
    #[inline]
    pub const fn from_ttpos_char(c: char) -> Option<Self> {
        match c {
            'B' => Some(Self::Player),
            'R' => Some(Self::Opponent),
            _ => None,
        }
    }

    /// Parse lowercase `'b'`/`'r'` `TTPos` original-owner suffix.
    #[inline]
    pub const fn from_ttpos_origin_char(c: char) -> Option<Self> {
        match c {
            'b' => Some(Self::Player),
            'r' => Some(Self::Opponent),
            _ => None,
        }
    }
}

/// Cardinal edge directions aligned with PS1 `be_object2.c` (`dir ^ 1` is opposite).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum Dir {
    Up = 0,
    Down = 1,
    Left = 2,
    Right = 3,
}

impl Dir {
    pub const ALL: [Self; 4] = [Self::Up, Self::Down, Self::Left, Self::Right];

    #[inline]
    pub const fn opposite(self) -> Self {
        match self {
            Self::Up => Self::Down,
            Self::Down => Self::Up,
            Self::Left => Self::Right,
            Self::Right => Self::Left,
        }
    }

    #[inline]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    #[inline]
    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Up),
            1 => Some(Self::Down),
            2 => Some(Self::Left),
            3 => Some(Self::Right),
            _ => None,
        }
    }

    /// Neighboring board cell in this direction, or `None` if facing a board wall.
    #[inline]
    pub const fn neighbor(self, cell: CellIdx) -> Option<CellIdx> {
        if cell >= 9 {
            return None;
        }
        let row = cell / 3;
        let col = cell % 3;
        match self {
            Self::Up => {
                if row > 0 {
                    Some(cell - 3)
                } else {
                    None
                }
            }
            Self::Down => {
                if row < 2 {
                    Some(cell + 3)
                } else {
                    None
                }
            }
            Self::Left => {
                if col > 0 {
                    Some(cell - 1)
                } else {
                    None
                }
            }
            Self::Right => {
                if col < 2 {
                    Some(cell + 1)
                } else {
                    None
                }
            }
        }
    }

    #[inline]
    pub const fn is_horizontal(self) -> bool {
        matches!(self, Self::Left | Self::Right)
    }
}

/// Eight canonical FFVIII card/tile elements plus `None`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum Element {
    #[default]
    None = 0,
    Earth = 1,
    Fire = 2,
    Water = 3,
    Poison = 4,
    Holy = 5,
    Thunder = 6,
    Wind = 7,
    Ice = 8,
}

impl Element {
    /// Legacy non-none enumeration order (preserved for Wave 1 backwards compatibility).
    /// For PS1 `SLUS-008.92` hardware bit order (`1 << bit`), use [`Element::PS1_BIT_ORDER`].
    pub const ALL_NON_NONE: [Self; 8] = [
        Self::Earth,
        Self::Fire,
        Self::Water,
        Self::Poison,
        Self::Holy,
        Self::Thunder,
        Self::Wind,
        Self::Ice,
    ];

    /// Canonical 1999 PS1 `SLUS-008.92` (`g_tripleTriadCardStats` & VRAM `tpage 0xC`)
    /// 8-element bit order (`1 << bit`, `bit = 0..8`, T1/T2 verified).
    pub const PS1_BIT_ORDER: [Self; 8] = [
        Self::Fire,    // bit 0 (0x01)
        Self::Ice,     // bit 1 (0x02)
        Self::Thunder, // bit 2 (0x04)
        Self::Earth,   // bit 3 (0x08)
        Self::Poison,  // bit 4 (0x10)
        Self::Wind,    // bit 5 (0x20)
        Self::Water,   // bit 6 (0x40)
        Self::Holy,    // bit 7 (0x80)
    ];

    /// Map a 0..8 index in [`Element::ALL_NON_NONE`] (Wave 1 compatibility).
    /// For exact PS1 `SLUS-008.92` bit indices, use [`Element::from_ps1_bit`].
    #[inline]
    pub const fn from_bit_index(bit: u8) -> Option<Self> {
        if bit < 8 {
            Some(Self::ALL_NON_NONE[bit as usize])
        } else {
            None
        }
    }

    /// Return the canonical PS1 `SLUS-008.92` bit index (`0..8`) for this element,
    /// or `None` for `Element::None` (T1/T2 verified).
    #[inline]
    pub const fn ps1_bit_index(self) -> Option<u8> {
        match self {
            Self::None => None,
            Self::Fire => Some(0),
            Self::Ice => Some(1),
            Self::Thunder => Some(2),
            Self::Earth => Some(3),
            Self::Poison => Some(4),
            Self::Wind => Some(5),
            Self::Water => Some(6),
            Self::Holy => Some(7),
        }
    }

    /// Return the PS1 one-hot element byte (`1 << bit`, or `0x00` for `Element::None`).
    #[inline]
    pub const fn ps1_bitmask(self) -> u8 {
        match self.ps1_bit_index() {
            Some(bit) => 1u8 << bit,
            None => 0,
        }
    }

    /// Map a canonical PS1 bit index (`0..8`) to its [`Element`] (T1/T2 verified).
    #[inline]
    pub const fn from_ps1_bit(bit: u8) -> Option<Self> {
        if bit < 8 {
            Some(Self::PS1_BIT_ORDER[bit as usize])
        } else {
            None
        }
    }

    /// Decode a PS1 one-hot element byte (`0x00` -> `Element::None`, `1 << bit` -> element).
    #[inline]
    pub const fn from_ps1_bitmask(mask: u8) -> Option<Self> {
        if mask == 0 {
            Some(Self::None)
        } else if mask.is_power_of_two() {
            Self::from_ps1_bit(mask.trailing_zeros() as u8)
        } else {
            None
        }
    }

    /// Single-character `TTPos` element code (Contract 4).
    #[inline]
    pub const fn to_ttpos_char(self) -> char {
        match self {
            Self::None => '.',
            Self::Fire => 'F',
            Self::Ice => 'I',
            Self::Thunder => 'T',
            Self::Earth => 'E',
            Self::Poison => 'P',
            Self::Wind => 'W',
            Self::Water => 'A',
            Self::Holy => 'H',
        }
    }

    /// Parse a single-character `TTPos` element code (Contract 4).
    #[inline]
    pub const fn from_ttpos_char(c: char) -> Option<Self> {
        match c {
            '.' => Some(Self::None),
            'F' => Some(Self::Fire),
            'I' => Some(Self::Ice),
            'T' => Some(Self::Thunder),
            'E' => Some(Self::Earth),
            'P' => Some(Self::Poison),
            'W' => Some(Self::Wind),
            'A' => Some(Self::Water),
            'H' => Some(Self::Holy),
            _ => None,
        }
    }
}

/// Rule bitmask aligned with PS1 `SLUS-008.92` `g_tripleTriadRules`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct RuleFlags(pub u8);

impl RuleFlags {
    pub const NONE: u8 = 0x00;
    pub const OPEN: u8 = 0x01;
    pub const SAME: u8 = 0x02;
    pub const PLUS: u8 = 0x04;
    pub const RANDOM: u8 = 0x08;
    pub const SUDDEN_DEATH: u8 = 0x10;
    pub const SAME_WALL: u8 = 0x40;
    pub const ELEMENTAL: u8 = 0x80;
    pub const VALID_MASK: u8 = Self::OPEN
        | Self::SAME
        | Self::PLUS
        | Self::RANDOM
        | Self::SUDDEN_DEATH
        | Self::SAME_WALL
        | Self::ELEMENTAL;

    #[inline]
    pub const fn empty() -> Self {
        Self(0)
    }

    #[inline]
    pub const fn from_bits(bits: u8) -> Self {
        Self(bits & Self::VALID_MASK)
    }

    #[inline]
    pub const fn has(self, flag: u8) -> bool {
        (self.0 & flag) != 0
    }

    #[inline]
    pub const fn with(self, flag: u8) -> Self {
        Self::from_bits(self.0 | flag)
    }

    #[inline]
    pub const fn without(self, flag: u8) -> Self {
        Self(self.0 & !flag)
    }

    /// `Same Wall` only takes effect when `Same` is also active (PS1 T1).
    #[inline]
    pub const fn same_wall_active(self) -> bool {
        self.has(Self::SAME) && self.has(Self::SAME_WALL)
    }
}

/// Rule fidelity profile (ADR-002).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleProfile {
    /// Default: 100% faithful to 1999 PS1 `SLUS-008.92` behavior.
    #[default]
    Ps1Canonical,
    /// Optional modern strict profile fixing PS1 Same/Plus/Combo edge quirks.
    ModernStrict,
}

impl RuleProfile {
    #[inline]
    pub const fn to_ttpos_str(self) -> &'static str {
        match self {
            Self::Ps1Canonical => "ps1",
            Self::ModernStrict => "mod",
        }
    }

    #[inline]
    pub fn from_ttpos_str(s: &str) -> Option<Self> {
        match s {
            "ps1" => Some(Self::Ps1Canonical),
            "mod" => Some(Self::ModernStrict),
            _ => None,
        }
    }
}

/// Post-match card trade rule aligned with PS1 `D_801A2C44`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum TradeRule {
    None = 0,
    #[default]
    One = 1,
    Diff = 2,
    Direct = 3,
    All = 4,
}

impl TradeRule {
    #[inline]
    pub const fn to_ttpos_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::One => "one",
            Self::Diff => "diff",
            Self::Direct => "dir",
            Self::All => "all",
        }
    }

    #[inline]
    pub fn from_ttpos_str(s: &str) -> Option<Self> {
        match s {
            "none" => Some(Self::None),
            "one" => Some(Self::One),
            "diff" => Some(Self::Diff),
            "dir" => Some(Self::Direct),
            "all" => Some(Self::All),
            _ => None,
        }
    }
}
