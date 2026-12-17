// SPDX-License-Identifier: GPL-3.0-only
//! Seven terminal themes (`ThemeId` + `ThemePalette`) centered on 1999 PS1 *Final Fantasy VIII*.
//!
//! - Default signature theme: `ThemeId::FF8Classic` (cool silver-gray beveled menus, warm walnut
//!   tabletop mat, and exact `ff8-decomp` `be_object2.c` `POLY_G4` Blue/Red/Dimmed card gradients).
//! - Themes govern UI chrome and card backdrop gradients while NEVER tinting opaque `.px v3`
//!   sprite pixels.

use ratatui::style::Color;
use serde::{Deserialize, Serialize};
use ttt_core::{Locale, i18n::pick4};

/// Exact PS1 `SLUS-008.92` `be_object2.c` `POLY_G4` Blue (Player) card top RGB (`#C0E0FF`).
pub const PS1_BLUE_TOP: (u8, u8, u8) = (0xC0, 0xE0, 0xFF);
/// PS1 Blue (Player) card mid RGB (`#6888C8`).
pub const PS1_BLUE_MID: (u8, u8, u8) = (0x68, 0x88, 0xC8);
/// Exact PS1 `SLUS-008.92` `be_object2.c` `POLY_G4` Blue (Player) card bottom RGB (`#304080`).
pub const PS1_BLUE_BOTTOM: (u8, u8, u8) = (0x30, 0x40, 0x80);

/// Exact PS1 `SLUS-008.92` `be_object2.c` `POLY_G4` Red (Opponent) card top RGB (`#FFC0E0`).
pub const PS1_RED_TOP: (u8, u8, u8) = (0xFF, 0xC0, 0xE0);
/// PS1 Red (Opponent) card mid RGB (`#C46078`).
pub const PS1_RED_MID: (u8, u8, u8) = (0xC4, 0x60, 0x78);
/// Exact PS1 `SLUS-008.92` `be_object2.c` `POLY_G4` Red (Opponent) card bottom RGB (`#803040`).
pub const PS1_RED_BOTTOM: (u8, u8, u8) = (0x80, 0x30, 0x40);

/// Exact PS1 `SLUS-008.92` dimmed/unselectable card top RGB (`#607080`).
pub const PS1_DIM_TOP: (u8, u8, u8) = (0x60, 0x70, 0x80);
/// PS1 dimmed card mid RGB (`#3C4860`).
pub const PS1_DIM_MID: (u8, u8, u8) = (0x3C, 0x48, 0x60);
/// Exact PS1 `SLUS-008.92` dimmed/unselectable card bottom RGB (`#182040`).
pub const PS1_DIM_BOTTOM: (u8, u8, u8) = (0x18, 0x20, 0x40);

/// Three-stop vertical RGB gradient used to composite transparent `.` pixels on card surfaces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CardGradient {
    pub top: (u8, u8, u8),
    pub mid: (u8, u8, u8),
    pub bottom: (u8, u8, u8),
}

impl CardGradient {
    pub const fn new(top: (u8, u8, u8), mid: (u8, u8, u8), bottom: (u8, u8, u8)) -> Self {
        Self { top, mid, bottom }
    }

    /// Sample vertical gradient at pixel row `y` out of `height` total pixel rows.
    /// Row `0` yields `self.top`; row `height - 1` yields `self.bottom`.
    pub fn sample(self, y: usize, height: usize) -> (u8, u8, u8) {
        if height <= 1 || y == 0 {
            return self.top;
        }
        let max_y = height - 1;
        if y >= max_y {
            return self.bottom;
        }

        // Fixed-point interpolation across [0, 1000] to stay deterministic & integer-clean.
        let t_milli = (y * 1000) / max_y;
        if t_milli <= 500 {
            lerp_rgb(self.top, self.mid, t_milli * 2, 1000)
        } else {
            lerp_rgb(self.mid, self.bottom, (t_milli - 500) * 2, 1000)
        }
    }

    pub fn sample_color(self, y: usize, height: usize) -> Color {
        let (r, g, b) = self.sample(y, height);
        Color::Rgb(r, g, b)
    }
}

#[inline]
fn lerp_channel(a: u8, b: u8, num: usize, den: usize) -> u8 {
    let a = a as i32;
    let b = b as i32;
    let delta = b - a;
    let val = a + (delta * (num as i32) + (den as i32) / 2 * delta.signum()) / (den as i32);
    val.clamp(0, 255) as u8
}

#[inline]
fn lerp_rgb(a: (u8, u8, u8), b: (u8, u8, u8), num: usize, den: usize) -> (u8, u8, u8) {
    (
        lerp_channel(a.0, b.0, num, den),
        lerp_channel(a.1, b.1, num, den),
        lerp_channel(a.2, b.2, num, den),
    )
}

/// Seven selectable Triple Triad TUI terminal themes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ThemeId {
    /// Default: 1999 PS1 FFVIII Balamb silver-gray menus + warm walnut mat + hardware `POLY_G4` cards.
    #[default]
    #[serde(alias = "ff8", alias = "classic", alias = "ff8_classic")]
    FF8Classic,
    /// Balamb Garden morning slate & linen green.
    #[serde(alias = "balamb", alias = "balamb_garden")]
    BalambGarden,
    /// Deling City amber-black night & burgundy velvet.
    #[serde(alias = "deling", alias = "deling_night")]
    DelingNight,
    /// Esthar pearl-indigo & restrained ice crystal.
    #[serde(alias = "esthar", alias = "esthar_crystal")]
    EstharCrystal,
    /// Deep space iron-black & blood-moon Lunar Cry.
    #[serde(alias = "lunar", alias = "lunar_cry")]
    LunarCry,
    /// Classic 1980s warm Amber CRT terminal.
    #[serde(
        rename = "amber",
        alias = "amber-crt",
        alias = "amber_crt",
        alias = "crt"
    )]
    AmberCrt,
    /// High-contrast monochrome accessibility theme (colorblind & SSH friendly).
    #[serde(alias = "monochrome", alias = "bw")]
    Mono,
}

impl ThemeId {
    pub const ALL: [ThemeId; 7] = [
        ThemeId::FF8Classic,
        ThemeId::BalambGarden,
        ThemeId::DelingNight,
        ThemeId::EstharCrystal,
        ThemeId::LunarCry,
        ThemeId::AmberCrt,
        ThemeId::Mono,
    ];

    pub const fn code(self) -> &'static str {
        match self {
            ThemeId::FF8Classic => "ff8-classic",
            ThemeId::BalambGarden => "balamb-garden",
            ThemeId::DelingNight => "deling-night",
            ThemeId::EstharCrystal => "esthar-crystal",
            ThemeId::LunarCry => "lunar-cry",
            ThemeId::AmberCrt => "amber",
            ThemeId::Mono => "mono",
        }
    }

    pub const fn cli_help_list() -> &'static str {
        "ff8-classic | balamb-garden | deling-night | esthar-crystal | lunar-cry | amber | mono"
    }

    pub fn next(self) -> Self {
        let idx = Self::ALL.iter().position(|&t| t == self).unwrap_or(0);
        Self::ALL[(idx + 1) % Self::ALL.len()]
    }

    pub fn prev(self) -> Self {
        let idx = Self::ALL.iter().position(|&t| t == self).unwrap_or(0);
        Self::ALL[(idx + Self::ALL.len() - 1) % Self::ALL.len()]
    }

    /// Tolerant CLI parser for `--theme <name>`.
    pub fn from_code(raw: &str) -> Option<Self> {
        let norm = raw.trim().to_ascii_lowercase().replace('_', "-");
        match norm.as_str() {
            "ff8-classic" | "ff8classic" | "ff8" | "classic" | "default" | "ps1" => {
                Some(ThemeId::FF8Classic)
            }
            "balamb-garden" | "balambgarden" | "balamb" | "garden" => Some(ThemeId::BalambGarden),
            "deling-night" | "delingnight" | "deling" | "night" => Some(ThemeId::DelingNight),
            "esthar-crystal" | "estharcrystal" | "esthar" | "crystal" => {
                Some(ThemeId::EstharCrystal)
            }
            "lunar-cry" | "lunarcry" | "lunar" | "moon" => Some(ThemeId::LunarCry),
            "amber" | "amber-crt" | "ambercrt" | "crt" => Some(ThemeId::AmberCrt),
            "mono" | "monochrome" | "bw" | "high-contrast" => Some(ThemeId::Mono),
            _ => None,
        }
    }

    pub const fn label(self, locale: Locale) -> &'static str {
        match self {
            ThemeId::FF8Classic => pick4(
                locale,
                "FF8 经典银灰 FF8 Classic",
                "FF8 經典銀灰 FF8 Classic",
                "FF8 Classic (Balamb Silver)",
                "FF8 クラシック銀灰",
            ),
            ThemeId::BalambGarden => pick4(
                locale,
                "学园晨曦 Balamb Garden",
                "學園晨曦 Balamb Garden",
                "Balamb Garden",
                "バラムガーデン晨光",
            ),
            ThemeId::DelingNight => pick4(
                locale,
                "德林夜色 Deling Night",
                "德林夜色 Deling Night",
                "Deling Night",
                "デリングシティ夜景",
            ),
            ThemeId::EstharCrystal => pick4(
                locale,
                "埃斯塔晶穹 Esthar Crystal",
                "埃斯塔晶穹 Esthar Crystal",
                "Esthar Crystal",
                "エスタ・クリスタル",
            ),
            ThemeId::LunarCry => pick4(
                locale,
                "月之泪 Lunar Cry",
                "月之淚 Lunar Cry",
                "Lunar Cry",
                "ルナティック・パンドラ",
            ),
            ThemeId::AmberCrt => pick4(
                locale,
                "琥珀复古终端 Amber CRT",
                "琥珀復古終端 Amber CRT",
                "Amber CRT",
                "アンバー CRT",
            ),
            ThemeId::Mono => pick4(
                locale,
                "无障碍高对比 Mono",
                "無障礙高對比 Mono",
                "High-Contrast Mono",
                "高コントラスト白黒",
            ),
        }
    }

    pub const fn palette(self) -> ThemePalette {
        match self {
            ThemeId::FF8Classic => ThemePalette {
                bg: Color::Rgb(0x22, 0x25, 0x2B),
                panel_bg: Color::Rgb(0x4A, 0x4E, 0x56),
                panel_bg_alt: Color::Rgb(0x36, 0x3A, 0x42),
                board_mat: Color::Rgb(0x35, 0x2D, 0x25),
                board_grid: Color::Rgb(0x8C, 0x7A, 0x60),
                card_matte: Color::Rgb(0x4A, 0x3E, 0x32),
                border: Color::Rgb(0xC8, 0xCC, 0xD4),
                border_focus: Color::Rgb(0xF6, 0xF8, 0xFC),
                border_subtle: Color::Rgb(0x76, 0x7C, 0x86),
                border_shadow: Color::Rgb(0x20, 0x23, 0x2A),
                accent: Color::Rgb(0xF0, 0xE6, 0xB8),
                accent_alt: Color::Rgb(0xB8, 0xD4, 0xF8),
                select_bg: Color::Rgb(0x60, 0x6C, 0x84),
                select_fg: Color::Rgb(0xFF, 0xFF, 0xFF),
                text: Color::Rgb(0xF2, 0xF4, 0xF8),
                text_muted: Color::Rgb(0xC2, 0xC8, 0xD2),
                text_dim: Color::Rgb(0x8E, 0x94, 0xA0),
                player_blue: Color::Rgb(0x68, 0x88, 0xC8),
                opponent_red: Color::Rgb(0xC4, 0x60, 0x78),
                positive: Color::Rgb(0x84, 0xE8, 0xB4),
                negative: Color::Rgb(0xF0, 0x70, 0x78),
                warning: Color::Rgb(0xF2, 0xD2, 0x78),
                status_fg: Color::Rgb(0xE8, 0xEC, 0xF4),
                rank_ace: Color::Rgb(0xFF, 0xF0, 0xA8),
                blue_gradient: CardGradient::new(PS1_BLUE_TOP, PS1_BLUE_MID, PS1_BLUE_BOTTOM),
                red_gradient: CardGradient::new(PS1_RED_TOP, PS1_RED_MID, PS1_RED_BOTTOM),
                dim_gradient: CardGradient::new(PS1_DIM_TOP, PS1_DIM_MID, PS1_DIM_BOTTOM),
                neutral_gradient: CardGradient::new(
                    (0x4A, 0x3E, 0x32),
                    (0x35, 0x2D, 0x25),
                    (0x26, 0x20, 0x1A),
                ),
            },
            ThemeId::BalambGarden => ThemePalette {
                bg: Color::Rgb(0x1B, 0x24, 0x26),
                panel_bg: Color::Rgb(0x2F, 0x3A, 0x40),
                panel_bg_alt: Color::Rgb(0x24, 0x2E, 0x33),
                board_mat: Color::Rgb(0x26, 0x33, 0x30),
                board_grid: Color::Rgb(0x8C, 0x8A, 0x70),
                card_matte: Color::Rgb(0x2E, 0x3E, 0x3A),
                border: Color::Rgb(0x8A, 0xB8, 0xC8),
                border_focus: Color::Rgb(0xD2, 0xF0, 0xFA),
                border_subtle: Color::Rgb(0x52, 0x72, 0x7E),
                border_shadow: Color::Rgb(0x16, 0x1E, 0x22),
                accent: Color::Rgb(0xE8, 0xDC, 0x9C),
                accent_alt: Color::Rgb(0x98, 0xDC, 0xE8),
                select_bg: Color::Rgb(0x3E, 0x5E, 0x6A),
                select_fg: Color::Rgb(0xF6, 0xFC, 0xFF),
                text: Color::Rgb(0xEC, 0xF4, 0xF2),
                text_muted: Color::Rgb(0xB0, 0xC6, 0xC4),
                text_dim: Color::Rgb(0x74, 0x8E, 0x8C),
                player_blue: Color::Rgb(0x5A, 0xA0, 0xE0),
                opponent_red: Color::Rgb(0xD4, 0x5A, 0x6E),
                positive: Color::Rgb(0x8C, 0xEC, 0xA8),
                negative: Color::Rgb(0xF0, 0x72, 0x82),
                warning: Color::Rgb(0xF2, 0xD8, 0x84),
                status_fg: Color::Rgb(0xD4, 0xEA, 0xEC),
                rank_ace: Color::Rgb(0xFF, 0xF2, 0xB0),
                blue_gradient: CardGradient::new(
                    (0xB4, 0xE2, 0xFF),
                    (0x5A, 0xA0, 0xE0),
                    (0x24, 0x4E, 0x84),
                ),
                red_gradient: CardGradient::new(
                    (0xFF, 0xBC, 0xCA),
                    (0xD4, 0x5A, 0x6E),
                    (0x7E, 0x26, 0x38),
                ),
                dim_gradient: CardGradient::new(
                    (0x56, 0x68, 0x70),
                    (0x36, 0x44, 0x4C),
                    (0x1C, 0x26, 0x2C),
                ),
                neutral_gradient: CardGradient::new(
                    (0x34, 0x46, 0x42),
                    (0x26, 0x33, 0x30),
                    (0x1A, 0x24, 0x22),
                ),
            },
            ThemeId::DelingNight => ThemePalette {
                bg: Color::Rgb(0x18, 0x14, 0x1A),
                panel_bg: Color::Rgb(0x26, 0x22, 0x28),
                panel_bg_alt: Color::Rgb(0x1E, 0x1A, 0x20),
                board_mat: Color::Rgb(0x30, 0x1E, 0x22),
                board_grid: Color::Rgb(0x8A, 0x70, 0x48),
                card_matte: Color::Rgb(0x3C, 0x26, 0x2B),
                border: Color::Rgb(0xC8, 0xA8, 0x60),
                border_focus: Color::Rgb(0xF8, 0xDC, 0x92),
                border_subtle: Color::Rgb(0x74, 0x5E, 0x3A),
                border_shadow: Color::Rgb(0x12, 0x0E, 0x14),
                accent: Color::Rgb(0xF2, 0xCC, 0x78),
                accent_alt: Color::Rgb(0xA4, 0xB8, 0xE8),
                select_bg: Color::Rgb(0x5A, 0x34, 0x38),
                select_fg: Color::Rgb(0xFF, 0xEE, 0xC4),
                text: Color::Rgb(0xF4, 0xEC, 0xE0),
                text_muted: Color::Rgb(0xC0, 0xB0, 0x9C),
                text_dim: Color::Rgb(0x84, 0x74, 0x66),
                player_blue: Color::Rgb(0x58, 0x80, 0xD8),
                opponent_red: Color::Rgb(0xD8, 0x48, 0x58),
                positive: Color::Rgb(0x86, 0xDC, 0xA2),
                negative: Color::Rgb(0xF0, 0x62, 0x72),
                warning: Color::Rgb(0xF2, 0xC8, 0x68),
                status_fg: Color::Rgb(0xEC, 0xD6, 0xA4),
                rank_ace: Color::Rgb(0xFF, 0xE6, 0x98),
                blue_gradient: CardGradient::new(
                    (0xB0, 0xCE, 0xFF),
                    (0x58, 0x80, 0xD8),
                    (0x24, 0x34, 0x74),
                ),
                red_gradient: CardGradient::new(
                    (0xFF, 0xB2, 0xBE),
                    (0xD8, 0x48, 0x58),
                    (0x7C, 0x1E, 0x2A),
                ),
                dim_gradient: CardGradient::new(
                    (0x58, 0x50, 0x5C),
                    (0x38, 0x30, 0x3C),
                    (0x1C, 0x18, 0x22),
                ),
                neutral_gradient: CardGradient::new(
                    (0x42, 0x2B, 0x30),
                    (0x30, 0x1E, 0x22),
                    (0x20, 0x14, 0x18),
                ),
            },
            ThemeId::EstharCrystal => ThemePalette {
                bg: Color::Rgb(0x14, 0x1A, 0x26),
                panel_bg: Color::Rgb(0x24, 0x2C, 0x3C),
                panel_bg_alt: Color::Rgb(0x1C, 0x24, 0x32),
                board_mat: Color::Rgb(0x1C, 0x24, 0x30),
                board_grid: Color::Rgb(0x60, 0x88, 0xA0),
                card_matte: Color::Rgb(0x24, 0x30, 0x42),
                border: Color::Rgb(0x98, 0xD0, 0xE0),
                border_focus: Color::Rgb(0xDC, 0xF8, 0xFF),
                border_subtle: Color::Rgb(0x4E, 0x72, 0x88),
                border_shadow: Color::Rgb(0x0E, 0x14, 0x1E),
                accent: Color::Rgb(0xB4, 0xEC, 0xFF),
                accent_alt: Color::Rgb(0xD8, 0xC8, 0xF8),
                select_bg: Color::Rgb(0x32, 0x52, 0x72),
                select_fg: Color::Rgb(0xF4, 0xFC, 0xFF),
                text: Color::Rgb(0xEC, 0xF4, 0xFC),
                text_muted: Color::Rgb(0xA8, 0xC2, 0xD8),
                text_dim: Color::Rgb(0x6E, 0x88, 0xA0),
                player_blue: Color::Rgb(0x68, 0xB8, 0xF0),
                opponent_red: Color::Rgb(0xE0, 0x68, 0x90),
                positive: Color::Rgb(0x88, 0xF0, 0xC8),
                negative: Color::Rgb(0xF4, 0x78, 0xA0),
                warning: Color::Rgb(0xF6, 0xDE, 0x8C),
                status_fg: Color::Rgb(0xCE, 0xEE, 0xF8),
                rank_ace: Color::Rgb(0xFF, 0xFA, 0xC4),
                blue_gradient: CardGradient::new(
                    (0xC2, 0xEC, 0xFF),
                    (0x68, 0xB8, 0xF0),
                    (0x26, 0x54, 0x8C),
                ),
                red_gradient: CardGradient::new(
                    (0xFF, 0xC4, 0xDC),
                    (0xE0, 0x68, 0x90),
                    (0x84, 0x2C, 0x50),
                ),
                dim_gradient: CardGradient::new(
                    (0x52, 0x64, 0x7A),
                    (0x32, 0x40, 0x54),
                    (0x18, 0x22, 0x32),
                ),
                neutral_gradient: CardGradient::new(
                    (0x28, 0x34, 0x46),
                    (0x1C, 0x24, 0x30),
                    (0x14, 0x1A, 0x24),
                ),
            },
            ThemeId::LunarCry => ThemePalette {
                bg: Color::Rgb(0x0E, 0x0C, 0x12),
                panel_bg: Color::Rgb(0x1C, 0x1A, 0x20),
                panel_bg_alt: Color::Rgb(0x15, 0x13, 0x1A),
                board_mat: Color::Rgb(0x14, 0x12, 0x18),
                board_grid: Color::Rgb(0x70, 0x40, 0x48),
                card_matte: Color::Rgb(0x22, 0x1C, 0x26),
                border: Color::Rgb(0xA8, 0xA0, 0xB0),
                border_focus: Color::Rgb(0xF2, 0xD8, 0xDE),
                border_subtle: Color::Rgb(0x58, 0x4E, 0x60),
                border_shadow: Color::Rgb(0x08, 0x06, 0x0C),
                accent: Color::Rgb(0xF0, 0xB8, 0xB8),
                accent_alt: Color::Rgb(0xA8, 0xC4, 0xF4),
                select_bg: Color::Rgb(0x4C, 0x26, 0x32),
                select_fg: Color::Rgb(0xFC, 0xF0, 0xF4),
                text: Color::Rgb(0xEC, 0xE8, 0xF2),
                text_muted: Color::Rgb(0xAE, 0xA6, 0xB8),
                text_dim: Color::Rgb(0x74, 0x6C, 0x80),
                player_blue: Color::Rgb(0x78, 0xA0, 0xE8),
                opponent_red: Color::Rgb(0xE0, 0x50, 0x58),
                positive: Color::Rgb(0x88, 0xE0, 0xB0),
                negative: Color::Rgb(0xF4, 0x5C, 0x64),
                warning: Color::Rgb(0xF0, 0xC8, 0x7A),
                status_fg: Color::Rgb(0xDC, 0xD4, 0xE4),
                rank_ace: Color::Rgb(0xFF, 0xEC, 0xB4),
                blue_gradient: CardGradient::new(
                    (0xC0, 0xD8, 0xFF),
                    (0x78, 0xA0, 0xE8),
                    (0x28, 0x3A, 0x78),
                ),
                red_gradient: CardGradient::new(
                    (0xFF, 0xB4, 0xBC),
                    (0xE0, 0x50, 0x58),
                    (0x78, 0x1C, 0x24),
                ),
                dim_gradient: CardGradient::new(
                    (0x4E, 0x4C, 0x5C),
                    (0x30, 0x2E, 0x3A),
                    (0x16, 0x14, 0x1E),
                ),
                neutral_gradient: CardGradient::new(
                    (0x24, 0x20, 0x2A),
                    (0x14, 0x12, 0x18),
                    (0x0C, 0x0A, 0x10),
                ),
            },
            ThemeId::AmberCrt => ThemePalette {
                bg: Color::Rgb(0x10, 0x0B, 0x05),
                panel_bg: Color::Rgb(0x1A, 0x14, 0x0C),
                panel_bg_alt: Color::Rgb(0x14, 0x0F, 0x08),
                board_mat: Color::Rgb(0x14, 0x0F, 0x08),
                board_grid: Color::Rgb(0x88, 0x60, 0x20),
                card_matte: Color::Rgb(0x24, 0x1A, 0x0D),
                border: Color::Rgb(0xE8, 0xA8, 0x38),
                border_focus: Color::Rgb(0xFF, 0xD6, 0x74),
                border_subtle: Color::Rgb(0x8A, 0x60, 0x1E),
                border_shadow: Color::Rgb(0x0A, 0x07, 0x03),
                accent: Color::Rgb(0xFF, 0xCC, 0x62),
                accent_alt: Color::Rgb(0x70, 0xC8, 0xD8),
                select_bg: Color::Rgb(0x58, 0x3B, 0x10),
                select_fg: Color::Rgb(0xFF, 0xEC, 0xAC),
                text: Color::Rgb(0xFF, 0xE2, 0x9C),
                text_muted: Color::Rgb(0xD4, 0x9C, 0x46),
                text_dim: Color::Rgb(0x94, 0x68, 0x26),
                player_blue: Color::Rgb(0x70, 0xC8, 0xD8),
                opponent_red: Color::Rgb(0xF0, 0x68, 0x30),
                positive: Color::Rgb(0xB8, 0xE8, 0x70),
                negative: Color::Rgb(0xF8, 0x74, 0x38),
                warning: Color::Rgb(0xFF, 0xC8, 0x48),
                status_fg: Color::Rgb(0xFF, 0xCE, 0x68),
                rank_ace: Color::Rgb(0xFF, 0xF4, 0xC0),
                blue_gradient: CardGradient::new(
                    (0xA8, 0xE8, 0xF0),
                    (0x70, 0xC8, 0xD8),
                    (0x28, 0x5A, 0x68),
                ),
                red_gradient: CardGradient::new(
                    (0xFF, 0xBE, 0x84),
                    (0xF0, 0x68, 0x30),
                    (0x88, 0x2C, 0x10),
                ),
                dim_gradient: CardGradient::new(
                    (0x64, 0x52, 0x34),
                    (0x40, 0x32, 0x1E),
                    (0x20, 0x18, 0x0E),
                ),
                neutral_gradient: CardGradient::new(
                    (0x26, 0x1C, 0x0E),
                    (0x14, 0x0F, 0x08),
                    (0x0D, 0x09, 0x04),
                ),
            },
            ThemeId::Mono => ThemePalette {
                bg: Color::Rgb(0x00, 0x00, 0x00),
                panel_bg: Color::Rgb(0x00, 0x00, 0x00),
                panel_bg_alt: Color::Rgb(0x14, 0x14, 0x14),
                board_mat: Color::Rgb(0x00, 0x00, 0x00),
                board_grid: Color::Rgb(0xCC, 0xCC, 0xCC),
                card_matte: Color::Rgb(0x18, 0x18, 0x18),
                border: Color::Rgb(0xFF, 0xFF, 0xFF),
                border_focus: Color::Rgb(0xFF, 0xFF, 0xFF),
                border_subtle: Color::Rgb(0x88, 0x88, 0x88),
                border_shadow: Color::Rgb(0x40, 0x40, 0x40),
                accent: Color::Rgb(0xFF, 0xFF, 0xFF),
                accent_alt: Color::Rgb(0xCC, 0xCC, 0xCC),
                select_bg: Color::Rgb(0xFF, 0xFF, 0xFF),
                select_fg: Color::Rgb(0x00, 0x00, 0x00),
                text: Color::Rgb(0xFF, 0xFF, 0xFF),
                text_muted: Color::Rgb(0xCC, 0xCC, 0xCC),
                text_dim: Color::Rgb(0x88, 0x88, 0x88),
                player_blue: Color::Rgb(0x40, 0xA8, 0xFF),
                opponent_red: Color::Rgb(0xFF, 0x60, 0x50),
                positive: Color::Rgb(0xFF, 0xFF, 0xFF),
                negative: Color::Rgb(0xFF, 0x60, 0x50),
                warning: Color::Rgb(0xFF, 0xFF, 0xFF),
                status_fg: Color::Rgb(0xFF, 0xFF, 0xFF),
                rank_ace: Color::Rgb(0xFF, 0xFF, 0xFF),
                blue_gradient: CardGradient::new(
                    (0x88, 0xCC, 0xFF),
                    (0x40, 0xA8, 0xFF),
                    (0x14, 0x48, 0x8C),
                ),
                red_gradient: CardGradient::new(
                    (0xFF, 0xA8, 0x9C),
                    (0xFF, 0x60, 0x50),
                    (0x88, 0x20, 0x18),
                ),
                dim_gradient: CardGradient::new(
                    (0x66, 0x66, 0x66),
                    (0x3C, 0x3C, 0x3C),
                    (0x18, 0x18, 0x18),
                ),
                neutral_gradient: CardGradient::new(
                    (0x26, 0x26, 0x26),
                    (0x12, 0x12, 0x12),
                    (0x00, 0x00, 0x00),
                ),
            },
        }
    }
}

/// Semantic color tokens for TUI chrome and real-time card gradient compositing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub struct ThemePalette {
    pub bg: Color,
    pub panel_bg: Color,
    /// Lower-half / alternate panel background used for FF8 silver-gray beveled shading.
    pub panel_bg_alt: Color,
    /// Warm walnut / tabletop mat surface behind the 3×3 board.
    pub board_mat: Color,
    /// Subtle brass / silver grid lines inside the 3×3 board.
    pub board_grid: Color,
    /// Neutral lifted matte behind non-faction sprites.
    pub card_matte: Color,
    pub border: Color,
    pub border_focus: Color,
    pub border_subtle: Color,
    pub border_shadow: Color,
    pub accent: Color,
    pub accent_alt: Color,
    pub select_bg: Color,
    pub select_fg: Color,
    pub text: Color,
    pub text_muted: Color,
    pub text_dim: Color,
    pub player_blue: Color,
    pub opponent_red: Color,
    pub positive: Color,
    pub negative: Color,
    pub warning: Color,
    pub status_fg: Color,
    /// Highlight color for `A` (rank 10) digits on card corners.
    pub rank_ace: Color,
    /// Vertical gradient for Player (Blue) cards.
    pub blue_gradient: CardGradient,
    /// Vertical gradient for Opponent (Red) cards.
    pub red_gradient: CardGradient,
    /// Vertical gradient for dimmed / unselectable cards.
    pub dim_gradient: CardGradient,
    /// Vertical gradient for neutral / card-back mat surfaces.
    pub neutral_gradient: CardGradient,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_theme_is_ff8_classic_with_exact_ps1_poly_g4_colors() {
        let def = ThemeId::default();
        assert_eq!(def, ThemeId::FF8Classic);
        assert_eq!(def.code(), "ff8-classic");

        let pal = def.palette();
        assert_eq!(pal.blue_gradient.top, (0xC0, 0xE0, 0xFF));
        assert_eq!(pal.blue_gradient.mid, (0x68, 0x88, 0xC8));
        assert_eq!(pal.blue_gradient.bottom, (0x30, 0x40, 0x80));

        assert_eq!(pal.red_gradient.top, (0xFF, 0xC0, 0xE0));
        assert_eq!(pal.red_gradient.mid, (0xC4, 0x60, 0x78));
        assert_eq!(pal.red_gradient.bottom, (0x80, 0x30, 0x40));

        assert_eq!(pal.dim_gradient.top, (0x60, 0x70, 0x80));
        assert_eq!(pal.dim_gradient.bottom, (0x18, 0x20, 0x40));
    }

    #[test]
    fn all_seven_themes_parse_from_cli_and_cycle_cleanly() {
        assert_eq!(ThemeId::ALL.len(), 7);
        let mut cur = ThemeId::FF8Classic;
        for expected in ThemeId::ALL {
            assert_eq!(cur, expected);
            assert_eq!(ThemeId::from_code(expected.code()), Some(expected));
            assert_eq!(
                ThemeId::from_code(&expected.code().to_uppercase()),
                Some(expected)
            );
            assert_eq!(
                ThemeId::from_code(&expected.code().replace('-', "_")),
                Some(expected)
            );
            for locale in Locale::ALL {
                assert!(!expected.label(locale).is_empty());
            }
            cur = cur.next();
        }
        assert_eq!(cur, ThemeId::FF8Classic);
        assert_eq!(ThemeId::FF8Classic.prev(), ThemeId::Mono);

        // Aliases & invalid values
        assert_eq!(ThemeId::from_code("ff8"), Some(ThemeId::FF8Classic));
        assert_eq!(ThemeId::from_code("balamb"), Some(ThemeId::BalambGarden));
        assert_eq!(ThemeId::from_code("deling"), Some(ThemeId::DelingNight));
        assert_eq!(ThemeId::from_code("esthar"), Some(ThemeId::EstharCrystal));
        assert_eq!(ThemeId::from_code("lunar"), Some(ThemeId::LunarCry));
        assert_eq!(ThemeId::from_code("amber-crt"), Some(ThemeId::AmberCrt));
        assert_eq!(ThemeId::from_code("monochrome"), Some(ThemeId::Mono));
        assert_eq!(ThemeId::from_code("nonexistent-theme"), None);
    }

    #[test]
    fn gradient_sampling_hits_exact_endpoints_and_monotonic_midpoint() {
        let g = ThemeId::FF8Classic.palette().blue_gradient;
        assert_eq!(g.sample(0, 40), PS1_BLUE_TOP);
        assert_eq!(g.sample(39, 40), PS1_BLUE_BOTTOM);

        let mid = g.sample(20, 41);
        assert_eq!(mid, PS1_BLUE_MID);

        // Monotonic darkening from top to bottom on blue gradient
        let top_row = g.sample(2, 20);
        let bot_row = g.sample(17, 20);
        assert!(top_row.0 > bot_row.0 && top_row.1 > bot_row.1 && top_row.2 > bot_row.2);
    }
}
