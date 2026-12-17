// SPDX-License-Identifier: GPL-3.0-only
//! Pure-Rust 24-bit TrueColor Halfblock (`▀`/`▄`) pixel renderer with:
//! - Aspect-ratio-preserving scaling for non-square `.px v3` grids (`32×40`, `16×20`, `8×8`, ...)
//! - Real-time transparent `.` compositing against PS1 `POLY_G4` Blue / Red / Dimmed / Neutral
//!   vertical gradients (without ever tinting opaque foreground sprite pixels)
//! - High-contrast top-left 4-way rank cross (`U / L R / D`), top-right element badge,
//!   bottom-right `+1`/`-1` elemental modifier, and bottom-left colorblind-accessible faction glyph.

use crate::renderer::px3::{PixelGrid, Rgb};
use crate::theme::{CardGradient, ThemePalette};
use crate::widgets::{draw_centered_text, truncate_width};
use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Color, Modifier, Style},
};
use serde::{Deserialize, Serialize};
use ttt_core::{Element, Locale, Owner, i18n::pick4};
use unicode_width::UnicodeWidthStr;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GraphicsMode {
    #[default]
    Halfblock,
    TextOnly,
}

impl GraphicsMode {
    pub const fn toggle(self) -> Self {
        match self {
            GraphicsMode::Halfblock => GraphicsMode::TextOnly,
            GraphicsMode::TextOnly => GraphicsMode::Halfblock,
        }
    }

    pub const fn label(self, locale: Locale) -> &'static str {
        match self {
            GraphicsMode::Halfblock => pick4(
                locale,
                "像素 Halfblock",
                "像素 Halfblock",
                "Pixel Halfblock",
                "ピクセル Halfblock",
            ),
            GraphicsMode::TextOnly => pick4(
                locale,
                "纯字符 TextOnly",
                "純字元 TextOnly",
                "Text Only",
                "文字のみ TextOnly",
            ),
        }
    }
}

/// Real-time backdrop painted beneath transparent `.` pixels on a card face.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[allow(dead_code)]
pub enum CardBackdrop {
    /// Player (Blue) PS1 vertical gradient (`#C0E0FF -> #6888C8 -> #304080` in `ff8-classic`).
    #[default]
    Blue,
    /// Opponent (Red) PS1 vertical gradient (`#FFC0E0 -> #C46078 -> #803040` in `ff8-classic`).
    Red,
    /// Dimmed / unselectable PS1 vertical gradient (`#607080 -> #3C4860 -> #182040`).
    Dimmed,
    /// Neutral tabletop mat gradient (for card backs / empty showcase slots).
    NeutralMat,
    /// Flat solid color.
    Solid(Color),
    /// Inherit terminal native background (`Color::Reset`).
    Transparent,
    /// Explicit custom 3-stop vertical gradient.
    CustomGradient(CardGradient),
}

#[allow(dead_code)]
impl CardBackdrop {
    pub const fn from_owner(owner: Owner) -> Self {
        match owner {
            Owner::Player => Self::Blue,
            Owner::Opponent => Self::Red,
        }
    }

    pub const fn next_preview(self) -> Self {
        match self {
            Self::Blue => Self::Red,
            Self::Red => Self::Dimmed,
            Self::Dimmed => Self::NeutralMat,
            _ => Self::Blue,
        }
    }

    pub const fn label(self, locale: Locale) -> &'static str {
        match self {
            Self::Blue => pick4(
                locale,
                "蓝方 Player",
                "藍方 Player",
                "Blue (Player)",
                "青 (プレイヤー)",
            ),
            Self::Red => pick4(
                locale,
                "红方 Opponent",
                "紅方 Opponent",
                "Red (Opponent)",
                "赤 (相手)",
            ),
            Self::Dimmed => pick4(
                locale,
                "暗化 Dimmed",
                "暗化 Dimmed",
                "Dimmed",
                "暗転 Dimmed",
            ),
            Self::NeutralMat => pick4(
                locale,
                "桌垫 Neutral",
                "桌墊 Neutral",
                "Neutral Mat",
                "マット Neutral",
            ),
            Self::Solid(_) => pick4(locale, "纯色", "純色", "Solid", "単色"),
            Self::Transparent => pick4(locale, "透明", "透明", "Transparent", "透過"),
            Self::CustomGradient(_) => {
                pick4(locale, "自定义渐变", "自訂漸層", "Custom", "カスタム")
            }
        }
    }

    /// Sample the backdrop color at pixel row `py` out of `total_px_h`.
    pub fn sample_color(self, py: usize, total_px_h: usize, theme: &ThemePalette) -> Color {
        match self {
            Self::Blue => theme.blue_gradient.sample_color(py, total_px_h),
            Self::Red => theme.red_gradient.sample_color(py, total_px_h),
            Self::Dimmed => theme.dim_gradient.sample_color(py, total_px_h),
            Self::NeutralMat => theme.neutral_gradient.sample_color(py, total_px_h),
            Self::Solid(c) => c,
            Self::Transparent => Color::Reset,
            Self::CustomGradient(g) => g.sample_color(py, total_px_h),
        }
    }

    /// Sample the backdrop RGB tuple if this backdrop is a gradient or RGB solid.
    pub fn sample_rgb(self, py: usize, total_px_h: usize, theme: &ThemePalette) -> Option<Rgb> {
        match self.sample_color(py, total_px_h, theme) {
            Color::Rgb(r, g, b) => Some(Rgb(r, g, b)),
            _ => None,
        }
    }
}

/// Overlay metadata rendered over the corners of a card face.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CardCornerOverlay {
    /// Four-way ranks in canonical Contract 6 order: `[UP, RIGHT, DOWN, LEFT]` (`1..=10`).
    pub ranks: [u8; 4],
    pub element: Element,
    /// Elemental tile modifier (`-1`, `0`, `+1`).
    pub element_mod: i8,
    /// Optional owner for colorblind-safe corner glyph (`■` Blue / `◆` Red).
    pub owner: Option<Owner>,
    pub show_ranks: bool,
}

impl CardCornerOverlay {
    pub const fn new(
        ranks: [u8; 4],
        element: Element,
        element_mod: i8,
        owner: Option<Owner>,
    ) -> Self {
        Self {
            ranks,
            element,
            element_mod,
            owner,
            show_ranks: true,
        }
    }
}

/// Format a Triple Triad card rank (`1..=9` -> `'1'..='9'`, `10` -> `'A'`).
#[inline]
pub const fn format_rank(rank: u8) -> char {
    match rank {
        1 => '1',
        2 => '2',
        3 => '3',
        4 => '4',
        5 => '5',
        6 => '6',
        7 => '7',
        8 => '8',
        9 => '9',
        10 => 'A',
        _ => '?',
    }
}

/// Return a Windows-Terminal-safe ASCII/Unicode badge & color for an FFVIII element.
pub const fn element_badge(el: Element) -> (&'static str, Color) {
    match el {
        Element::None => ("", Color::Reset),
        Element::Fire => ("FR", Color::Rgb(0xFF, 0x74, 0x3C)),
        Element::Ice => ("IC", Color::Rgb(0x7C, 0xE2, 0xFF)),
        Element::Thunder => ("TH", Color::Rgb(0xFF, 0xE0, 0x52)),
        Element::Earth => ("EA", Color::Rgb(0xD2, 0x9C, 0x58)),
        Element::Poison => ("PO", Color::Rgb(0xC6, 0x78, 0xF0)),
        Element::Wind => ("WN", Color::Rgb(0x78, 0xE8, 0x9A)),
        Element::Water => ("WT", Color::Rgb(0x5A, 0xB8, 0xFF)),
        Element::Holy => ("HL", Color::Rgb(0xFF, 0xFA, 0xC8)),
    }
}

/// Localized full name for an FFVIII element.
#[allow(dead_code)]
pub const fn element_name(el: Element, locale: Locale) -> &'static str {
    match el {
        Element::None => pick4(locale, "无", "無", "None", "無"),
        Element::Earth => pick4(locale, "地", "地", "Earth", "地"),
        Element::Fire => pick4(locale, "火", "火", "Fire", "炎"),
        Element::Water => pick4(locale, "水", "水", "Water", "水"),
        Element::Poison => pick4(locale, "毒", "毒", "Poison", "毒"),
        Element::Holy => pick4(locale, "圣", "聖", "Holy", "聖"),
        Element::Thunder => pick4(locale, "雷", "雷", "Thunder", "雷"),
        Element::Wind => pick4(locale, "风", "風", "Wind", "風"),
        Element::Ice => pick4(locale, "冰", "冰", "Ice", "冷気"),
    }
}

/// Aspect-ratio-preserving pixel dimensions inside `area` (`area.width` cols × `area.height * 2` px).
pub fn compute_scaled_pixel_dims(src_w: usize, src_h: usize, area: Rect) -> (usize, usize) {
    let avail_w = area.width as usize;
    let avail_h = (area.height as usize) * 2;
    if src_w == 0 || src_h == 0 || avail_w == 0 || avail_h == 0 {
        return (0, 0);
    }

    if src_w == src_h {
        let side = (avail_w.min(avail_h).min(src_w)) & !1;
        return (side, side);
    }

    let (mut dst_w, mut dst_h) = if avail_w * src_h <= avail_h * src_w {
        let w = avail_w.min(src_w);
        let h = (w * src_h) / src_w;
        (w, h)
    } else {
        let h = avail_h.min(src_h);
        let w = (h * src_w) / src_h;
        (w, h)
    };

    dst_w = dst_w.min(avail_w);
    dst_h = dst_h.min(avail_h);
    if dst_h >= 2 {
        dst_h &= !1;
    }
    (dst_w, dst_h)
}

/// Fill an entire `Rect` with the smooth vertical Halfblock gradient of `backdrop`.
pub fn fill_backdrop_gradient(
    buf: &mut Buffer,
    area: Rect,
    backdrop: CardBackdrop,
    theme: &ThemePalette,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    if matches!(backdrop, CardBackdrop::Transparent) {
        return;
    }
    let total_px_h = (area.height as usize) * 2;
    for cy in 0..area.height {
        let py_top = (cy as usize) * 2;
        let py_bot = py_top + 1;
        let top_c = backdrop.sample_color(py_top, total_px_h, theme);
        let bot_c = backdrop.sample_color(py_bot, total_px_h, theme);
        let y = area.y + cy;
        for cx in 0..area.width {
            let x = area.x + cx;
            if top_c == bot_c {
                buf[(x, y)]
                    .set_symbol(" ")
                    .set_style(Style::default().bg(top_c));
            } else {
                buf[(x, y)]
                    .set_symbol("▀")
                    .set_style(Style::default().fg(top_c).bg(bot_c));
            }
        }
    }
}

/// Render a `.px v3` `PixelGrid` over a real-time `CardBackdrop` inside `area`.
///
/// - Transparent pixels (`.`) are dynamically composited against the card's vertical PS1 gradient.
/// - Opaque pixels retain their exact 24-bit TrueColor RGB values regardless of active theme.
/// - In `GraphicsMode::TextOnly` or ultra-small boxes, falls back gracefully to a crisp text card.
#[allow(clippy::too_many_arguments)]
pub fn render_grid_with_backdrop(
    buf: &mut Buffer,
    area: Rect,
    grid: Option<&PixelGrid>,
    backdrop: CardBackdrop,
    theme: &ThemePalette,
    mode: GraphicsMode,
    fill_entire_area: bool,
    fallback_label: &str,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }

    if fill_entire_area {
        fill_backdrop_gradient(buf, area, backdrop, theme);
    }

    let Some(grid) = grid.filter(|g| !g.is_empty()) else {
        render_text_card_body(buf, area, fallback_label, theme);
        return;
    };

    if mode == GraphicsMode::TextOnly {
        render_text_card_body(buf, area, fallback_label, theme);
        return;
    }

    let native_cw = grid.width as u16;
    let native_ch = grid.height.div_ceil(2) as u16;
    let total_area_px_h = (area.height as usize) * 2;

    if area.width >= native_cw && area.height >= native_ch {
        let ox = area.x + (area.width - native_cw) / 2;
        let oy = area.y + (area.height - native_ch) / 2;
        let cell_h = grid.height.div_ceil(2);
        for cy in 0..cell_h {
            let py_top = cy * 2;
            let py_bot = py_top + 1;
            let bg_row_top = if fill_entire_area {
                ((oy - area.y) as usize + cy) * 2
            } else {
                py_top
            };
            let bg_row_bot = bg_row_top + 1;
            let bg_h = if fill_entire_area {
                total_area_px_h
            } else {
                grid.height
            };
            let bg_top = backdrop.sample_color(bg_row_top, bg_h, theme);
            let bg_bot = backdrop.sample_color(bg_row_bot, bg_h, theme);
            for cx in 0..grid.width {
                let top = grid.get(cx, py_top);
                let bot = grid.get(cx, py_bot);
                write_composited_cell(
                    buf,
                    ox + cx as u16,
                    oy + cy as u16,
                    top,
                    bot,
                    bg_top,
                    bg_bot,
                );
            }
        }
        return;
    }

    if area.width < 6 || area.height < 3 {
        render_text_card_body(buf, area, fallback_label, theme);
        return;
    }

    let (dst_px_w, dst_px_h) = compute_scaled_pixel_dims(grid.width, grid.height, area);
    if dst_px_w < 2 || dst_px_h < 2 {
        render_text_card_body(buf, area, fallback_label, theme);
        return;
    }

    let dst_cw = dst_px_w as u16;
    let dst_ch = dst_px_h.div_ceil(2) as u16;
    let ox = area.x + area.width.saturating_sub(dst_cw) / 2;
    let oy = area.y + area.height.saturating_sub(dst_ch) / 2;

    for cy in 0..(dst_ch as usize) {
        let py_top = cy * 2;
        let py_bot = py_top + 1;
        let sy_top = (((py_top * 2 + 1) * grid.height) / (2 * dst_px_h)).min(grid.height - 1);
        let sy_bot = if py_bot < dst_px_h {
            Some((((py_bot * 2 + 1) * grid.height) / (2 * dst_px_h)).min(grid.height - 1))
        } else {
            None
        };

        let bg_row_top = if fill_entire_area {
            ((oy - area.y) as usize + cy) * 2
        } else {
            py_top
        };
        let bg_row_bot = bg_row_top + 1;
        let bg_h = if fill_entire_area {
            total_area_px_h
        } else {
            dst_px_h
        };
        let bg_top = backdrop.sample_color(bg_row_top, bg_h, theme);
        let bg_bot = backdrop.sample_color(bg_row_bot, bg_h, theme);

        for cx in 0..dst_px_w {
            let sx = (((cx * 2 + 1) * grid.width) / (2 * dst_px_w)).min(grid.width - 1);
            let top = grid.get(sx, sy_top);
            let bot = sy_bot.and_then(|sy| grid.get(sx, sy));
            write_composited_cell(
                buf,
                ox + cx as u16,
                oy + cy as u16,
                top,
                bot,
                bg_top,
                bg_bot,
            );
        }
    }
}

#[inline]
fn write_composited_cell(
    buf: &mut Buffer,
    x: u16,
    y: u16,
    top: Option<Rgb>,
    bot: Option<Rgb>,
    bg_top: Color,
    bg_bot: Color,
) {
    let fg_top = top.map(Rgb::to_color).unwrap_or(bg_top);
    let fg_bot = bot.map(Rgb::to_color).unwrap_or(bg_bot);

    let cell = &mut buf[(x, y)];
    if top.is_none() && bot.is_none() && bg_top == Color::Reset && bg_bot == Color::Reset {
        return;
    }
    if fg_top == fg_bot {
        cell.set_symbol(" ").set_style(Style::default().bg(fg_top));
    } else if fg_top == Color::Reset {
        cell.set_symbol("▄")
            .set_style(Style::default().fg(fg_bot).bg(Color::Reset));
    } else {
        cell.set_symbol("▀")
            .set_style(Style::default().fg(fg_top).bg(fg_bot));
    }
}

fn render_text_card_body(buf: &mut Buffer, area: Rect, label: &str, theme: &ThemePalette) {
    if area.width == 0 || area.height == 0 || label.is_empty() {
        return;
    }
    let mid_y = area.y + area.height / 2;
    let badge_bg = Color::Rgb(0x16, 0x1A, 0x24);
    let clipped = truncate_width(label, area.width as usize);
    let w = clipped.width() as u16;
    let x = area.x + area.width.saturating_sub(w) / 2;
    buf.set_string(
        x,
        mid_y,
        clipped,
        Style::default()
            .fg(theme.text)
            .bg(badge_bg)
            .add_modifier(Modifier::BOLD),
    );
}

/// Overlay high-contrast 4-way rank cross (top-left), element badge (top-right),
/// elemental `+1`/`-1` modifier (bottom-right), and colorblind faction glyph (bottom-left).
pub fn render_card_overlay(
    buf: &mut Buffer,
    area: Rect,
    overlay: &CardCornerOverlay,
    theme: &ThemePalette,
) {
    if area.width < 3 || area.height < 3 {
        return;
    }

    let plate_bg = Color::Rgb(0x14, 0x18, 0x24);
    let rank_style = |rank: u8| {
        if rank >= 10 {
            Style::default()
                .fg(theme.rank_ace)
                .bg(plate_bg)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default()
                .fg(Color::Rgb(0xF8, 0xFA, 0xFF))
                .bg(plate_bg)
                .add_modifier(Modifier::BOLD)
        }
    };

    if overlay.show_ranks {
        let up = format_rank(overlay.ranks[0]);
        let right = format_rank(overlay.ranks[1]);
        let down = format_rank(overlay.ranks[2]);
        let left = format_rank(overlay.ranks[3]);

        // Clear a tidy 3x3 dark translucent-look backing plate in top-left corner
        let plate_style = Style::default()
            .fg(Color::Rgb(0x70, 0x7A, 0x90))
            .bg(plate_bg);
        for dy in 0..3u16 {
            for dx in 0..3u16 {
                buf[(area.x + dx, area.y + dy)]
                    .set_symbol(" ")
                    .set_style(plate_style);
            }
        }
        buf[(area.x + 1, area.y)]
            .set_char(up)
            .set_style(rank_style(overlay.ranks[0]));
        buf[(area.x, area.y + 1)]
            .set_char(left)
            .set_style(rank_style(overlay.ranks[3]));
        buf[(area.x + 1, area.y + 1)]
            .set_symbol("·")
            .set_style(plate_style);
        buf[(area.x + 2, area.y + 1)]
            .set_char(right)
            .set_style(rank_style(overlay.ranks[1]));
        buf[(area.x + 1, area.y + 2)]
            .set_char(down)
            .set_style(rank_style(overlay.ranks[2]));
    }

    // Top-right element badge (only when area has room clear of the 3-col rank cross)
    if overlay.element != Element::None && area.width >= 6 {
        let (code, color) = element_badge(overlay.element);
        let bw = code.width() as u16;
        let x = area.x + area.width.saturating_sub(bw);
        buf.set_string(
            x,
            area.y,
            code,
            Style::default()
                .fg(color)
                .bg(plate_bg)
                .add_modifier(Modifier::BOLD),
        );
    }

    // Bottom-left colorblind-accessible faction glyph ('■' Blue / '◆' Red)
    if let Some(owner) = overlay.owner
        && area.height >= 4
    {
        let (glyph, fg) = match owner {
            Owner::Player => ("■", theme.player_blue),
            Owner::Opponent => ("◆", theme.opponent_red),
        };
        buf.set_string(
            area.x,
            area.y + area.height - 1,
            glyph,
            Style::default()
                .fg(fg)
                .bg(plate_bg)
                .add_modifier(Modifier::BOLD),
        );
    }

    // Bottom-right elemental modifier (+1 / -1)
    if overlay.element_mod != 0 && area.width >= 5 && area.height >= 4 {
        let (txt, fg) = if overlay.element_mod > 0 {
            ("+1", theme.positive)
        } else {
            ("-1", theme.negative)
        };
        let x = area.x + area.width.saturating_sub(2);
        buf.set_string(
            x,
            area.y + area.height - 1,
            txt,
            Style::default()
                .fg(fg)
                .bg(plate_bg)
                .add_modifier(Modifier::BOLD),
        );
    }
}

/// Composite a complete Triple Triad card face (gradient backdrop + sprite + corner overlay + optional bottom caption).
#[allow(clippy::too_many_arguments)]
pub fn render_card_surface(
    buf: &mut Buffer,
    area: Rect,
    grid: Option<&PixelGrid>,
    backdrop: CardBackdrop,
    overlay: Option<&CardCornerOverlay>,
    caption: Option<&str>,
    theme: &ThemePalette,
    mode: GraphicsMode,
) {
    render_grid_with_backdrop(
        buf,
        area,
        grid,
        backdrop,
        theme,
        mode,
        true,
        caption.unwrap_or(""),
    );
    if let Some(ov) = overlay {
        render_card_overlay(buf, area, ov, theme);
    }
    if let Some(cap) = caption
        && !cap.is_empty()
        && mode == GraphicsMode::Halfblock
        && area.height >= 5
        && area.width >= 10
    {
        let inner_w = area.width.saturating_sub(4);
        let cap_rect = Rect::new(area.x + 2, area.y + area.height - 1, inner_w, 1);
        draw_centered_text(
            buf,
            cap_rect,
            cap_rect.y,
            cap,
            Style::default()
                .fg(Color::Rgb(0xF6, 0xF8, 0xFF))
                .bg(Color::Rgb(0x14, 0x18, 0x24)),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{PS1_BLUE_TOP, PS1_RED_TOP, ThemeId};

    #[test]
    fn transparent_pixels_composite_live_ps1_red_and_blue_gradients_without_tinting_opaque() {
        let theme = ThemeId::FF8Classic.palette();
        let opaque = Rgb(0x12, 0xEF, 0x34);
        // 4x4 grid: top-left (0,0) transparent, (1,0) opaque, bottom row transparent
        let mut pixels = vec![None; 16];
        pixels[1] = Some(opaque);
        let grid = PixelGrid::new(4, 4, pixels);

        // Render Blue
        let area = Rect::new(0, 0, 4, 2);
        let mut buf_blue = Buffer::empty(area);
        render_grid_with_backdrop(
            &mut buf_blue,
            area,
            Some(&grid),
            CardBackdrop::Blue,
            &theme,
            GraphicsMode::Halfblock,
            true,
            "Test",
        );
        // Cell (0,0) top pixel is transparent -> exact PS1 Blue top (#C0E0FF)
        assert_eq!(
            buf_blue[(0, 0)].fg,
            Color::Rgb(PS1_BLUE_TOP.0, PS1_BLUE_TOP.1, PS1_BLUE_TOP.2)
        );
        // Cell (1,0) top pixel is opaque -> exact untinted sprite RGB
        assert_eq!(buf_blue[(1, 0)].fg, opaque.to_color());

        // Render Red with the exact same sprite grid
        let mut buf_red = Buffer::empty(area);
        render_grid_with_backdrop(
            &mut buf_red,
            area,
            Some(&grid),
            CardBackdrop::Red,
            &theme,
            GraphicsMode::Halfblock,
            true,
            "Test",
        );
        assert_eq!(
            buf_red[(0, 0)].fg,
            Color::Rgb(PS1_RED_TOP.0, PS1_RED_TOP.1, PS1_RED_TOP.2)
        );
        assert_eq!(buf_red[(1, 0)].fg, opaque.to_color());
    }

    #[test]
    fn corner_overlay_places_four_way_ranks_and_element_badge() {
        let theme = ThemeId::FF8Classic.palette();
        let area = Rect::new(0, 0, 16, 10);
        let mut buf = Buffer::empty(area);
        let overlay = CardCornerOverlay::new([10, 9, 6, 4], Element::Fire, 1, Some(Owner::Player));
        render_card_overlay(&mut buf, area, &overlay, &theme);

        assert_eq!(buf[(1, 0)].symbol(), "A");
        assert_eq!(buf[(0, 1)].symbol(), "4");
        assert_eq!(buf[(2, 1)].symbol(), "9");
        assert_eq!(buf[(1, 2)].symbol(), "6");
        assert_eq!(buf[(14, 0)].symbol(), "F");
        assert_eq!(buf[(15, 0)].symbol(), "R");
        assert_eq!(buf[(0, 9)].symbol(), "■");
        assert_eq!(buf[(14, 9)].symbol(), "+");
        assert_eq!(buf[(15, 9)].symbol(), "1");
    }

    #[test]
    fn non_square_scaling_preserves_4_to_5_aspect_and_even_height() {
        let (w, h) = compute_scaled_pixel_dims(32, 40, Rect::new(0, 0, 16, 10));
        assert_eq!((w, h), (16, 20));

        let (w2, h2) = compute_scaled_pixel_dims(32, 40, Rect::new(0, 0, 20, 8));
        assert_eq!(h2 % 2, 0);
        assert!(w2 <= 20 && h2 <= 16);
    }
}
