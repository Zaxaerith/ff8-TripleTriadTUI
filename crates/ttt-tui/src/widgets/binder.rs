// SPDX-License-Identifier: GPL-3.0-only
//! 110-Card Collection Binder & Career Deck Showcase widget (`widgets/binder.rs`, `docs/06` §4.4).
//!
//! Features:
//! - Top `Lv1`–`Lv10` ten-tab bar (`←/→` / `LB RB` / mouse click) + collection counters
//! - Left card list showing all 11 cards per level (with `[F]` filter: All / Uncollected / Owned / Rare)
//!   alongside live common inventory (`×N`) or singleton `RareHolder` world location
//! - Right `32×40` Hero pixel showcase (real-time Blue/Red PS1 gradient flippable) + card dossier
//!   + interactive 5-slot active Career battle deck strip (`Enter`/`Space` equips owned cards).

use crate::data::{GameData, category_label, format_seed_rank};
use crate::input::PromptGlyphs;
use crate::renderer::halfblock::{
    CardBackdrop, CardCornerOverlay, GraphicsMode, element_name, format_rank, render_card_surface,
};
use crate::renderer::sprite_loader::SpriteRegistry;
use crate::theme::ThemePalette;
use crate::widgets::{
    board::render_unicode_card_face,
    button_bar::{ButtonOrientation, ButtonSpec, HitRect, render_button_bar},
    render_ff8_panel, tr4, truncate_ellipsis,
};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Modifier, Style},
};
use ttt_core::{
    CARD_COUNT, CardId, CareerProfile, FIRST_RARE_CARD_ID, Locale, Owner, PUPU_CARD_ID,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BinderFilter {
    #[default]
    All,
    Uncollected,
    Owned,
    RareOnly,
}

impl BinderFilter {
    pub const fn next(self) -> Self {
        match self {
            Self::All => Self::Uncollected,
            Self::Uncollected => Self::Owned,
            Self::Owned => Self::RareOnly,
            Self::RareOnly => Self::All,
        }
    }

    pub const fn label(self, locale: Locale) -> &'static str {
        match self {
            Self::All => tr4(locale, "全部", "全部", "All", "すべて"),
            Self::Uncollected => tr4(locale, "未收集", "未收集", "Uncollected", "未所持"),
            Self::Owned => tr4(locale, "已持有", "已持有", "Owned", "所持済"),
            Self::RareOnly => tr4(
                locale,
                "稀有/特殊",
                "稀有/特殊",
                "Rare/Special",
                "レア/特殊",
            ),
        }
    }
}

#[derive(Debug, Clone)]
pub struct BinderState {
    pub level_tab: u8, // 1..=10
    pub card_cursor: usize,
    pub deck_slot_cursor: usize, // 0..5
    pub filter: BinderFilter,
    pub preview_owner: Owner,
}

impl Default for BinderState {
    fn default() -> Self {
        Self {
            level_tab: 1,
            card_cursor: 0,
            deck_slot_cursor: 0,
            filter: BinderFilter::All,
            preview_owner: Owner::Player,
        }
    }
}

impl BinderState {
    /// Return filtered card IDs for the current `level_tab` and `filter`.
    pub fn visible_cards(&self, profile: &CareerProfile, data: &GameData) -> Vec<CardId> {
        data.catalog
            .cards()
            .iter()
            .filter(|c| match self.filter {
                BinderFilter::RareOnly => c.is_rare_singleton || c.id == PUPU_CARD_ID,
                _ => c.level == self.level_tab,
            })
            .filter(|c| match self.filter {
                BinderFilter::All | BinderFilter::RareOnly => true,
                BinderFilter::Uncollected => profile.owned_count(c.id) == 0,
                BinderFilter::Owned => profile.owned_count(c.id) > 0,
            })
            .map(|c| c.id)
            .collect()
    }
}

pub struct BinderRenderOutput {
    pub level_tab_rects: Vec<HitRect>,
    pub card_row_rects: Vec<HitRect>,
    pub deck_slot_rects: Vec<HitRect>,
    pub button_rects: Vec<HitRect>,
}

#[allow(clippy::too_many_arguments)]
pub fn render_binder_screen(
    frame: &mut Frame,
    area: Rect,
    state: &BinderState,
    profile: &CareerProfile,
    data: &GameData,
    sprites: &SpriteRegistry,
    theme: &ThemePalette,
    locale: Locale,
    graphics_mode: GraphicsMode,
    glyphs: &PromptGlyphs,
    toast: Option<&str>,
) -> BinderRenderOutput {
    let mut level_tab_rects = Vec::with_capacity(10);
    let mut card_row_rects = Vec::new();
    let mut deck_slot_rects = Vec::with_capacity(5);

    let header_h = 4u16;
    let footer_h = 3u16;
    let body_h = area.height.saturating_sub(header_h + footer_h);
    let header_rect = Rect::new(area.x, area.y, area.width, header_h);
    let body_rect = Rect::new(area.x, area.y + header_h, area.width, body_h);
    let footer_rect = Rect::new(area.x, area.y + header_h + body_h, area.width, footer_h);

    let total_owned = profile.unique_owned_cards();
    let rares_owned = (FIRST_RARE_CARD_ID..CARD_COUNT as u8)
        .filter(|&cid| profile.owned_count(cid) > 0)
        .count();

    // 1. Header + Lv1..Lv10 Tabs
    {
        let buf = frame.buffer_mut();
        let hdr_title = format!(
            "{} ({}/110 · {} {}/33 · SeeD {} · [F] {})",
            tr4(
                locale,
                "110 卡收藏册",
                "110 卡收藏冊",
                "110-Card Binder",
                "110枚コレクション"
            ),
            total_owned,
            tr4(locale, "稀有", "稀有", "Rares", "レア"),
            rares_owned,
            format_seed_rank(profile.seed_rank),
            state.filter.label(locale),
        );
        let h_inner = render_ff8_panel(buf, header_rect, Some(&hdr_title), true, theme);
        if h_inner.height >= 1 && h_inner.width >= 20 {
            let tab_w = (h_inner.width / 10).max(4);
            for lv in 1..=10u8 {
                let x = h_inner.x + u16::from(lv - 1) * tab_w;
                if x >= h_inner.x + h_inner.width {
                    break;
                }
                let w = tab_w.min(h_inner.x + h_inner.width - x);
                let rect = Rect::new(x, h_inner.y, w, 1);
                level_tab_rects.push(rect);
                let active = state.filter != BinderFilter::RareOnly && state.level_tab == lv;
                let st = if active {
                    Style::default()
                        .fg(theme.select_fg)
                        .bg(theme.select_bg)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(theme.text_muted).bg(theme.panel_bg)
                };
                for cx in rect.x..(rect.x + rect.width) {
                    buf[(cx, rect.y)].set_symbol(" ").set_style(st);
                }
                let lbl = if active {
                    format!("[Lv{lv}]")
                } else {
                    format!(" Lv{lv} ")
                };
                buf.set_string(
                    rect.x,
                    rect.y,
                    truncate_ellipsis(&lbl, rect.width as usize),
                    st,
                );
            }
        }
        if h_inner.height >= 2 {
            // No baked key hints here: the footer ButtonBar below is the single source of
            // device-aware prompts (keyboard vs Xbox / PS / Switch).
            let fallback = format!(
                "{} Lv{} · {}: {} · {}/110",
                tr4(locale, "等级", "等級", "Level", "レベル"),
                state.level_tab,
                tr4(locale, "筛选", "篩選", "Filter", "絞込"),
                state.filter.label(locale),
                total_owned,
            );
            let sub = toast.unwrap_or(fallback.as_str());
            buf.set_string(
                h_inner.x,
                h_inner.y + 1,
                truncate_ellipsis(sub, h_inner.width as usize),
                Style::default()
                    .fg(if toast.is_some() {
                        theme.warning
                    } else {
                        theme.text_muted
                    })
                    .bg(theme.panel_bg_alt),
            );
        }
    }

    // 2. Body: Left Card List + Right Hero Showcase & Active 5-Card Career Deck
    let visible = state.visible_cards(profile, data);
    let left_w = (body_rect.width * 54 / 100)
        .clamp(36, 62)
        .min(body_rect.width);
    let left_rect = Rect::new(body_rect.x, body_rect.y, left_w, body_rect.height);
    let right_rect = Rect::new(
        body_rect.x + left_w,
        body_rect.y,
        body_rect.width.saturating_sub(left_w),
        body_rect.height,
    );

    {
        let buf = frame.buffer_mut();
        let list_cursor = state.card_cursor.min(visible.len().saturating_sub(1));
        let counter = if visible.is_empty() {
            "0/0".to_string()
        } else {
            format!("{}/{}", list_cursor + 1, visible.len())
        };
        let list_title = if state.filter == BinderFilter::RareOnly {
            format!(
                "{} ({counter})",
                tr4(
                    locale,
                    "全部稀有与特殊卡",
                    "全部稀有與特殊卡",
                    "All Rare & Special Cards",
                    "全レア・特殊カード"
                ),
            )
        } else {
            format!("Lv {} ({counter})", state.level_tab)
        };
        let l_inner = render_ff8_panel(buf, left_rect, Some(&list_title), true, theme);

        if visible.is_empty() {
            let empty = tr4(
                locale,
                "(当前筛选条件下无匹配卡牌)",
                "(目前篩選條件下無符合卡牌)",
                "(No cards match this filter)",
                "(該当カードなし)",
            );
            buf.set_string(
                l_inner.x,
                l_inner.y + 1,
                truncate_ellipsis(empty, l_inner.width as usize),
                Style::default().fg(theme.text_dim).bg(theme.panel_bg),
            );
        } else {
            let max_rows = l_inner.height as usize;
            let clamped = state.card_cursor.min(visible.len().saturating_sub(1));
            let scroll = if clamped >= max_rows {
                clamped + 1 - max_rows
            } else {
                0
            };

            for (row_idx, &cid) in visible.iter().skip(scroll).take(max_rows).enumerate() {
                let y = l_inner.y + row_idx as u16;
                let r = Rect::new(l_inner.x, y, l_inner.width, 1);
                card_row_rects.push(r);

                let real_idx = scroll + row_idx;
                let selected = real_idx == clamped;
                let owned = profile.owned_count(cid);
                let in_deck = profile.active_deck.contains(&cid);

                let bg = if selected {
                    theme.select_bg
                } else if y < left_rect.y + left_rect.height / 2 {
                    theme.panel_bg
                } else {
                    theme.panel_bg_alt
                };
                let fg = if selected {
                    theme.select_fg
                } else if owned > 0 {
                    theme.text
                } else {
                    theme.text_dim
                };
                let st = if selected {
                    Style::default().fg(fg).bg(bg).add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(fg).bg(bg)
                };
                for x in r.x..(r.x + r.width) {
                    buf[(x, y)].set_symbol(" ").set_style(st);
                }

                let card = data.card(cid);
                let name = data.card_name(cid, locale);
                let ptr = if selected { "☞" } else { " " };
                let deck_mark = if in_deck { "★" } else { " " };
                let status = if CareerProfile::is_singleton_card(cid) {
                    if let Some(holder) = profile.rare_holder(cid) {
                        data.format_rare_holder(holder, locale)
                    } else if owned > 0 {
                        "×1".to_string()
                    } else {
                        "×0".to_string()
                    }
                } else {
                    format!("×{owned}")
                };

                let line = format!(
                    "{ptr}{deck_mark}#{:03} {:<12} {}-{}-{}-{} {}",
                    card.id,
                    truncate_ellipsis(name, 12),
                    format_rank(card.ranks.up),
                    format_rank(card.ranks.right),
                    format_rank(card.ranks.down),
                    format_rank(card.ranks.left),
                    status,
                );
                buf.set_string(r.x, y, truncate_ellipsis(&line, r.width as usize), st);
            }
        }

        // Right panel: Hero 32x40 pixel showcase + card details + 5-slot Career deck
        let r_inner = render_ff8_panel(
            buf,
            right_rect,
            Some(tr4(
                locale,
                "32×40 像素展柜与生涯出战卡组",
                "32×40 像素展櫃與生涯出戰卡組",
                "32x40 Hero Showcase & Career Deck",
                "32×40 展示＆キャリアデッキ",
            )),
            false,
            theme,
        );

        let selected_cid = visible
            .get(state.card_cursor.min(visible.len().saturating_sub(1)))
            .copied();

        if let Some(cid) = selected_cid
            && r_inner.width >= 14
            && r_inner.height >= 10
        {
            let card = data.card(cid);
            let name = data.card_name(cid, locale);
            let owned = profile.owned_count(cid);
            let backdrop = if owned == 0 {
                CardBackdrop::Dimmed
            } else {
                CardBackdrop::from_owner(state.preview_owner)
            };
            let overlay = CardCornerOverlay::new(
                [
                    card.ranks.up,
                    card.ranks.right,
                    card.ranks.down,
                    card.ranks.left,
                ],
                card.element,
                0,
                Some(state.preview_owner),
            );

            // Reserve space below for details (4 lines) + 5-slot deck (6 lines)
            let reserve_below = 10u16.min(r_inner.height.saturating_sub(6));
            let avail_h = r_inner.height.saturating_sub(reserve_below);
            let (pw, ph) = if avail_h >= 20 && r_inner.width >= 32 {
                (32u16, 20u16)
            } else if avail_h >= 10 && r_inner.width >= 16 {
                (16u16, 10u16)
            } else {
                (r_inner.width.min(16), avail_h.clamp(5, 10))
            };
            let px = r_inner.x + r_inner.width.saturating_sub(pw) / 2;
            let prect = Rect::new(px, r_inner.y, pw, ph);
            let grid = sprites
                .get_by_id(cid)
                .or_else(|| sprites.get_by_slug(&card.slug))
                .and_then(|s| if ph >= 18 { s.detail() } else { s.board() });

            if graphics_mode == GraphicsMode::Halfblock && grid.is_some() {
                render_card_surface(
                    buf,
                    prect,
                    grid,
                    backdrop,
                    Some(&overlay),
                    Some(name),
                    theme,
                    GraphicsMode::Halfblock,
                );
            } else {
                render_unicode_card_face(buf, prect, name, backdrop, &overlay, theme);
            }

            let mut cy = r_inner.y + ph + 1;
            let max_y = r_inner.y + r_inner.height;
            if cy < max_y {
                let hdr = format!(
                    "#{:03} {}  (Lv{} {})",
                    card.id,
                    name,
                    card.level,
                    category_label(card.category, locale)
                );
                buf.set_string(
                    r_inner.x,
                    cy,
                    truncate_ellipsis(&hdr, r_inner.width as usize),
                    Style::default()
                        .fg(theme.accent)
                        .bg(theme.panel_bg_alt)
                        .add_modifier(Modifier::BOLD),
                );
                cy += 1;
            }
            if cy < max_y {
                let stats = format!(
                    "{}: {} {} {} {}  ·  {}: {}",
                    tr4(locale, "四向", "四向", "Ranks", "数値"),
                    format_rank(card.ranks.up),
                    format_rank(card.ranks.right),
                    format_rank(card.ranks.down),
                    format_rank(card.ranks.left),
                    tr4(locale, "属性", "屬性", "Elem", "属性"),
                    element_name(card.element, locale),
                );
                buf.set_string(
                    r_inner.x,
                    cy,
                    truncate_ellipsis(&stats, r_inner.width as usize),
                    Style::default().fg(theme.text).bg(theme.panel_bg_alt),
                );
                cy += 1;
            }
            if cy < max_y {
                let ownership_line = if let Some(holder) = profile.rare_holder(cid) {
                    format!(
                        "{}: {}",
                        tr4(locale, "世界归属", "世界歸屬", "Holder", "所在"),
                        data.format_rare_holder(holder, locale)
                    )
                } else {
                    format!(
                        "{}: ×{owned}",
                        tr4(locale, "库存数量", "庫存數量", "Owned", "所持数")
                    )
                };
                buf.set_string(
                    r_inner.x,
                    cy,
                    truncate_ellipsis(&ownership_line, r_inner.width as usize),
                    Style::default()
                        .fg(if owned > 0 {
                            theme.positive
                        } else {
                            theme.warning
                        })
                        .bg(theme.panel_bg_alt),
                );
                cy += 2;
            }

            // 5-Slot Career Active Battle Deck
            if cy < max_y {
                let d_hdr = tr4(
                    locale,
                    "── 生涯出战 5 卡卡组 (1-5 切槽 · Enter 替换) ──",
                    "── 生涯出戰 5 卡卡組 (1-5 切槽 · Enter 替換) ──",
                    "── Career 5-Card Deck (1-5 Slot · Enter Equip) ──",
                    "── キャリア出撃5枚 (1-5枠 · Enter入替) ──",
                );
                buf.set_string(
                    r_inner.x,
                    cy,
                    truncate_ellipsis(d_hdr, r_inner.width as usize),
                    Style::default().fg(theme.accent_alt).bg(theme.panel_bg_alt),
                );
                cy += 1;
            }
            for (slot, &dcid) in profile.active_deck.iter().enumerate() {
                if cy >= max_y {
                    break;
                }
                let srect = Rect::new(r_inner.x, cy, r_inner.width, 1);
                deck_slot_rects.push(srect);
                let is_cur = slot == state.deck_slot_cursor;
                let st = if is_cur {
                    Style::default()
                        .fg(theme.select_fg)
                        .bg(theme.select_bg)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(theme.text_muted).bg(theme.panel_bg_alt)
                };
                for x in srect.x..(srect.x + srect.width) {
                    buf[(x, cy)].set_symbol(" ").set_style(st);
                }
                let dcard = data.card(dcid);
                let line = format!(
                    "{} [{}] #{:03} {} (Lv{} {}-{}-{}-{})",
                    if is_cur { "▸" } else { " " },
                    slot + 1,
                    dcid,
                    data.card_name(dcid, locale),
                    dcard.level,
                    format_rank(dcard.ranks.up),
                    format_rank(dcard.ranks.right),
                    format_rank(dcard.ranks.down),
                    format_rank(dcard.ranks.left),
                );
                buf.set_string(
                    r_inner.x,
                    cy,
                    truncate_ellipsis(&line, r_inner.width as usize),
                    st,
                );
                cy += 1;
            }
        }
    }

    // 3. Bottom ButtonBar
    let chronicle_label = data.i18n.ui["menu.chronicle"].get(locale);
    let chronicle_label = format!(
        "{} {chronicle_label}",
        if glyphs.is_gamepad() {
            glyphs.inspect()
        } else {
            "[C]"
        }
    );
    let specs = [
        ButtonSpec::new(
            tr4(
                locale,
                "[Enter] 编入卡组",
                "[Enter] 編入卡組",
                "[Enter] Equip",
                "[Enter] 編成",
            ),
            theme.positive,
        ),
        ButtonSpec::new(
            tr4(
                locale,
                "[F] 切换筛选",
                "[F] 切換篩選",
                "[F] Filter",
                "[F] 絞込",
            ),
            theme.accent,
        ),
        ButtonSpec::new(
            tr4(
                locale,
                "[B] 蓝/红翻面",
                "[B] 藍/紅翻面",
                "[B] Flip B/R",
                "[B] 青赤反転",
            ),
            theme.player_blue,
        ),
        ButtonSpec::new(
            tr4(
                locale,
                "[Esc] 返回",
                "[Esc] 返回",
                "[Esc] Back",
                "[Esc] 戻る",
            ),
            theme.border,
        ),
        ButtonSpec::new(&chronicle_label, theme.accent_alt),
    ];
    let button_rects = render_button_bar(
        frame,
        footer_rect,
        &specs,
        0,
        false,
        ButtonOrientation::Horizontal,
        1,
        theme,
        glyphs,
    );

    BinderRenderOutput {
        level_tab_rects,
        card_row_rects,
        deck_slot_rects,
        button_rects,
    }
}
