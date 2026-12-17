// SPDX-License-Identifier: GPL-3.0-only
//! FFVIII 8-Region Pixel World Map widget (`widgets/world_map.rs`).
//!
//! Renders `assets/sprites/maps/ff8_world.px` via `SpriteRegistry`, dynamically selecting the
//! crispest HD resolution section (`160×90` on wide screens, `96×54` on medium screens, falling
//! back to `detail()` largest available section), or gracefully degrading to a crisp stylized
//! Unicode world chart on `TextOnly` / compact terminals. Plots all 8 `RegionId` coordinates
//! aligned with the frozen Wave 4 coordinate contract, live selection highlight, carried-rule
//! marker, and the **Queen of Cards crown (`♛`)**.

use crate::data::GameData;
use crate::renderer::halfblock::{CardBackdrop, GraphicsMode, render_grid_with_backdrop};
use crate::renderer::px3::{PixelGrid, PxSprite};
use crate::renderer::sprite_loader::SpriteRegistry;
use crate::theme::ThemePalette;
use crate::widgets::{button_bar::HitRect, render_ff8_panel, tr4, truncate_ellipsis};
use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Color, Modifier, Style},
};
use ttt_core::{CareerProfile, Locale, RegionId};
use unicode_width::UnicodeWidthStr;

/// Normalized `(x, y)` coordinates in `[0.0, 1.0]` for the 8 FFVIII regions on the world map.
/// Frozen cross-track contract shared with `W4-D1` (`assets/sprites/maps/ff8_world.px`).
pub const fn region_map_coords(region: RegionId) -> (f32, f32) {
    match region {
        RegionId::Dollet => (0.24, 0.26),
        RegionId::Galbadia => (0.18, 0.52),
        RegionId::Balamb => (0.41, 0.44),
        RegionId::Trabia => (0.60, 0.19),
        RegionId::Fh => (0.56, 0.54),
        RegionId::Centra => (0.48, 0.80),
        RegionId::Esthar => (0.79, 0.52),
        RegionId::Lunar => (0.87, 0.16),
    }
}

/// Select the crispest available resolution section of `ff8_world.px` for `map_rect`:
/// - Wide viewports (`width >= 60 && height >= 22`): prefer `160×90` → `96×54` → `detail()` (largest)
/// - Medium viewports: prefer `96×54` → `160×90` → `detail()` (largest)
pub fn select_world_map_section(
    sprite: &PxSprite,
    render_w: u16,
    render_h: u16,
) -> Option<&PixelGrid> {
    if render_w >= 60 && render_h >= 22 {
        sprite
            .get_section(160, 90)
            .or_else(|| sprite.get_section(96, 54))
            .or_else(|| sprite.detail())
    } else {
        sprite
            .get_section(96, 54)
            .or_else(|| sprite.get_section(160, 90))
            .or_else(|| sprite.detail())
    }
}

/// Render the 8-region world map inside `area` and return the clickable `HitRect` for each region
/// (indexed by `RegionId::ALL`).
#[allow(clippy::too_many_arguments)]
pub fn render_world_map(
    buf: &mut Buffer,
    area: Rect,
    selected_region: RegionId,
    profile: &CareerProfile,
    data: &GameData,
    sprites: &SpriteRegistry,
    theme: &ThemePalette,
    locale: Locale,
    graphics_mode: GraphicsMode,
) -> [HitRect; 8] {
    let mut pins = [Rect::default(); 8];
    let title = tr4(
        locale,
        "FFVIII 世界地图 · 8 大规则区 (♛ 女王位置)",
        "FFVIII 世界地圖 · 8 大規則區 (♛ 女王位置)",
        "FFVIII World Map · 8 Rule Regions (♛ Queen)",
        "FFVIII ワールドマップ · 8地域 (♛ クイーン)",
    );
    let inner = render_ff8_panel(buf, area, Some(title), true, theme);
    if inner.width < 16 || inner.height < 6 {
        return pins;
    }

    // Reserve 1 bottom legend row when there is room; on compact viewports (80×24) the
    // legend yields to the map so the halfblock chart still gets its 10 rows.
    let show_legend = inner.height >= 12;
    let map_h = if show_legend {
        inner.height.saturating_sub(1)
    } else {
        inner.height
    };
    let map_rect = Rect::new(inner.x, inner.y, inner.width, map_h);
    let legend_y = inner.y + map_h;

    let map_sprite = sprites
        .get_by_slug("ff8_world")
        .and_then(|s| select_world_map_section(&s.sprite, map_rect.width, map_rect.height));

    if graphics_mode == GraphicsMode::Halfblock
        && map_sprite.is_some()
        && map_rect.width >= 24
        && map_rect.height >= 10
    {
        render_grid_with_backdrop(
            buf,
            map_rect,
            map_sprite,
            CardBackdrop::Solid(Color::Rgb(0x16, 0x26, 0x3A)),
            theme,
            GraphicsMode::Halfblock,
            true,
            "",
        );
    } else {
        render_unicode_world_backdrop(buf, map_rect, theme);
    }

    // Plot all 8 canonical region pins
    let plate_bg = Color::Rgb(0x14, 0x1A, 0x28);
    let queen_loc = profile.world_rules.queen_location;
    let carried_loc = profile.world_rules.carried_region;

    for (idx, region) in RegionId::ALL.into_iter().enumerate() {
        let (nx, ny) = region_map_coords(region);
        let px = map_rect.x + ((map_rect.width.saturating_sub(2) as f32) * nx).round() as u16;
        let py = map_rect.y + ((map_rect.height.saturating_sub(1) as f32) * ny).round() as u16;

        let is_selected = region == selected_region;
        let is_queen = region == queen_loc;
        let is_carried = region == carried_loc;
        let will_mix = profile.world_rules.would_offer_rule_mix(region);

        let reg_name = data.region_name(region, locale);
        let short_name = truncate_ellipsis(reg_name, 8);
        let prefix = if is_selected {
            "★"
        } else if is_carried {
            "●"
        } else {
            "○"
        };
        let suffix = if is_queen {
            "♛"
        } else if will_mix {
            "!"
        } else {
            ""
        };
        let tag = format!("{prefix}{short_name}{suffix}");
        let tag_w = (tag.width() as u16).min(map_rect.width);
        let draw_x = px.saturating_sub(tag_w / 2).clamp(
            map_rect.x,
            map_rect.x + map_rect.width.saturating_sub(tag_w),
        );
        let draw_y = py.clamp(map_rect.y, map_rect.y + map_rect.height.saturating_sub(1));

        let style = if is_selected {
            Style::default()
                .fg(theme.select_fg)
                .bg(theme.select_bg)
                .add_modifier(Modifier::BOLD)
        } else if is_queen {
            Style::default()
                .fg(theme.warning)
                .bg(plate_bg)
                .add_modifier(Modifier::BOLD)
        } else if will_mix {
            Style::default().fg(theme.accent).bg(plate_bg)
        } else {
            Style::default().fg(theme.text).bg(plate_bg)
        };

        buf.set_string(draw_x, draw_y, &tag, style);
        pins[idx] = Rect::new(draw_x, draw_y, tag_w.max(1), 1);
    }

    // Bottom legend line
    if !show_legend {
        return pins;
    }
    let legend = tr4(
        locale,
        "★当前选中  ●携带规则来源  ♛卡牌女王  !异地规则将触发混合",
        "★目前選中  ●攜帶規則來源  ♛卡牌女王  !異地規則將觸發混合",
        "★Selected  ●Carried Origin  ♛Queen of Cards  !Rule Mix Alert",
        "★選択中  ●持込元  ♛カードクイーン  !ルール混合発生",
    );
    buf.set_string(
        inner.x,
        legend_y,
        truncate_ellipsis(legend, inner.width as usize),
        Style::default().fg(theme.text_muted).bg(theme.panel_bg_alt),
    );

    pins
}

/// Crisp fallback Unicode maritime map when `ff8_world.px` is absent or in `TextOnly` mode.
fn render_unicode_world_backdrop(buf: &mut Buffer, area: Rect, theme: &ThemePalette) {
    let sea_bg = Color::Rgb(0x14, 0x22, 0x34);
    let sea_fg = Color::Rgb(0x28, 0x44, 0x62);
    let land_fg = Color::Rgb(0x3C, 0x58, 0x48);

    for y in area.y..(area.y + area.height) {
        for x in area.x..(area.x + area.width) {
            let wave = if (x + y * 2) % 7 == 0 { "~" } else { " " };
            buf[(x, y)]
                .set_symbol(wave)
                .set_style(Style::default().fg(sea_fg).bg(sea_bg));
        }
    }

    // Subtle landmass shading around the 4 continents + Balamb island
    let continents: [(f32, f32, f32, f32); 5] = [
        (0.20, 0.44, 0.16, 0.24), // Galbadia / Dollet west continent
        (0.40, 0.45, 0.08, 0.10), // Balamb island
        (0.62, 0.20, 0.14, 0.12), // Trabia north
        (0.49, 0.80, 0.15, 0.12), // Centra south
        (0.78, 0.50, 0.16, 0.22), // Esthar east
    ];
    for (cx, cy, rx, ry) in continents {
        for y in area.y..(area.y + area.height) {
            let ny = (y - area.y) as f32 / area.height.max(1) as f32;
            for x in area.x..(area.x + area.width) {
                let nx = (x - area.x) as f32 / area.width.max(1) as f32;
                let dx = (nx - cx) / rx;
                let dy = (ny - cy) / ry;
                if dx * dx + dy * dy <= 1.0 {
                    buf[(x, y)]
                        .set_symbol("░")
                        .set_style(Style::default().fg(land_fg).bg(sea_bg));
                }
            }
        }
    }

    // Subtle orbital arc in upper-right for Lunar Gate
    let lunar_x = area.x + (area.width * 76 / 100);
    let lunar_y = area.y + 1;
    if lunar_x < area.x + area.width && lunar_y < area.y + area.height {
        buf[(lunar_x, lunar_y)]
            .set_symbol("◌")
            .set_style(Style::default().fg(theme.border_subtle).bg(sea_bg));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::renderer::px3::{PxSource, Rgb};
    use std::collections::BTreeMap;

    fn dummy_grid(w: usize, h: usize) -> PixelGrid {
        PixelGrid::new(w, h, vec![Some(Rgb(0x20, 0x40, 0x60)); w * h])
    }

    #[test]
    fn hd_world_map_section_selector_prefers_160x90_wide_and_96x54_medium() {
        let mut sections = BTreeMap::new();
        sections.insert((160, 90), dummy_grid(160, 90));
        sections.insert((96, 54), dummy_grid(96, 54));
        let sprite = PxSprite {
            format: "px3".into(),
            id: None,
            slug: "ff8_world".into(),
            source: PxSource::OriginalTtt,
            style: "map".into(),
            palette: BTreeMap::new(),
            sections,
            warnings: Vec::new(),
        };

        let wide = select_world_map_section(&sprite, 78, 28).unwrap();
        assert_eq!((wide.width, wide.height), (160, 90));

        let medium = select_world_map_section(&sprite, 48, 18).unwrap();
        assert_eq!((medium.width, medium.height), (96, 54));

        // Fallback when only custom section exists
        let mut fallback_sections = BTreeMap::new();
        fallback_sections.insert((80, 44), dummy_grid(80, 44));
        let fallback_sprite = PxSprite {
            sections: fallback_sections,
            ..sprite
        };
        let fb = select_world_map_section(&fallback_sprite, 80, 30).unwrap();
        assert_eq!((fb.width, fb.height), (80, 44));
    }

    #[test]
    fn region_map_coords_match_frozen_wave4_contract() {
        assert_eq!(region_map_coords(RegionId::Dollet), (0.24, 0.26));
        assert_eq!(region_map_coords(RegionId::Galbadia), (0.18, 0.52));
        assert_eq!(region_map_coords(RegionId::Balamb), (0.41, 0.44));
        assert_eq!(region_map_coords(RegionId::Trabia), (0.60, 0.19));
        assert_eq!(region_map_coords(RegionId::Fh), (0.56, 0.54));
        assert_eq!(region_map_coords(RegionId::Centra), (0.48, 0.80));
        assert_eq!(region_map_coords(RegionId::Esthar), (0.79, 0.52));
        assert_eq!(region_map_coords(RegionId::Lunar), (0.87, 0.16));
    }
}
