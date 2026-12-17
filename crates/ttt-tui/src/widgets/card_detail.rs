// SPDX-License-Identifier: GPL-3.0-only
//! Card detail inspector, match event log, and fair Multi-PV analysis sidebar (`widgets/card_detail.rs`).
//!
//! Strictly respects Contract 3: Multi-PV lines are computed exclusively from `&BotView`
//! and never shown in Local 2P hotseat games.

use crate::data::{GameData, category_label};
use crate::renderer::halfblock::{
    CardBackdrop, CardCornerOverlay, GraphicsMode, element_name, format_rank, render_card_surface,
};
use crate::renderer::sprite_loader::SpriteRegistry;
use crate::theme::ThemePalette;
use crate::widgets::{render_ff8_panel, tr4, truncate_ellipsis};
use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Modifier, Style},
};
use ttt_ai::SearchResult;
use ttt_core::{CardId, Locale, Owner};

pub struct DetailPanelParams<'a> {
    pub card_id: Option<CardId>,
    pub owner: Owner,
    pub element_mod: i8,
    pub data: &'a GameData,
    pub sprites: &'a SpriteRegistry,
    pub theme: &'a ThemePalette,
    pub locale: Locale,
    pub graphics_mode: GraphicsMode,
    pub match_log: &'a [String],
    pub multipv_enabled: bool,
    pub multipv_result: Option<&'a SearchResult>,
    pub multipv_thinking: bool,
    pub ai_thinking_label: Option<&'a str>,
}

/// Render the L3 fourth-column card inspector + Multi-PV + battle log panel.
pub fn render_detail_sidebar(buf: &mut Buffer, area: Rect, params: &DetailPanelParams<'_>) {
    let theme = params.theme;
    let title = tr4(
        params.locale,
        "卡牌详情与战况分析",
        "卡牌詳情與戰況分析",
        "Card Detail & Analysis",
        "カード詳細・解析",
    );
    let inner = render_ff8_panel(buf, area, Some(title), false, theme);
    if inner.width < 12 || inner.height < 8 {
        return;
    }

    let mut cy = inner.y;
    let max_y = inner.y + inner.height;

    // 1. Portrait (when height allows, render 16x20 or 32x40 pixel card)
    if let Some(cid) = params.card_id {
        let card = params.data.card(cid);
        let name = params.data.card_name(cid, params.locale);
        let backdrop = CardBackdrop::from_owner(params.owner);
        let overlay = CardCornerOverlay::new(
            [
                card.ranks.up,
                card.ranks.right,
                card.ranks.down,
                card.ranks.left,
            ],
            card.element,
            params.element_mod,
            Some(params.owner),
        );

        let portrait_h = if inner.height >= 34 && inner.width >= 32 {
            20
        } else if inner.height >= 18 && inner.width >= 16 {
            10
        } else {
            0
        };
        if portrait_h > 0 {
            let portrait_w = if portrait_h == 20 { 32 } else { 16 };
            let px = inner.x + inner.width.saturating_sub(portrait_w) / 2;
            let prect = Rect::new(px, cy, portrait_w, portrait_h);
            let grid = params
                .sprites
                .get_by_id(cid)
                .or_else(|| params.sprites.get_by_slug(&card.slug))
                .and_then(|s| {
                    if portrait_h == 20 {
                        s.detail()
                    } else {
                        s.board()
                    }
                });
            render_card_surface(
                buf,
                prect,
                grid,
                backdrop,
                Some(&overlay),
                None,
                theme,
                params.graphics_mode,
            );
            cy += portrait_h + 1;
        }

        let header = format!("#{:03} {} (Lv{})", card.id, name, card.level);
        if cy < max_y {
            buf.set_string(
                inner.x,
                cy,
                truncate_ellipsis(&header, inner.width as usize),
                Style::default()
                    .fg(theme.accent)
                    .bg(theme.panel_bg_alt)
                    .add_modifier(Modifier::BOLD),
            );
            cy += 1;
        }
        let stats = format!(
            "{} · {} {} {} {} · {}",
            category_label(card.category, params.locale),
            format_rank(card.ranks.up),
            format_rank(card.ranks.right),
            format_rank(card.ranks.down),
            format_rank(card.ranks.left),
            element_name(card.element, params.locale),
        );
        if cy < max_y {
            buf.set_string(
                inner.x,
                cy,
                truncate_ellipsis(&stats, inner.width as usize),
                Style::default().fg(theme.text).bg(theme.panel_bg_alt),
            );
            cy += 2;
        }
    }

    // 2. AI Thinking pulse banner if active
    if let Some(thinking) = params.ai_thinking_label
        && cy < max_y
    {
        buf.set_string(
            inner.x,
            cy,
            truncate_ellipsis(thinking, inner.width as usize),
            Style::default()
                .fg(theme.warning)
                .bg(theme.panel_bg_alt)
                .add_modifier(Modifier::BOLD),
        );
        cy += 2;
    }

    // 3. Optional fair Multi-PV analysis ([X])
    if params.multipv_enabled && cy + 2 < max_y {
        let hdr = tr4(
            params.locale,
            "── Multi-PV 公平分析 [X] ──",
            "── Multi-PV 公平分析 [X] ──",
            "── Multi-PV Fair Analysis [X] ──",
            "── Multi-PV 公平解析 [X] ──",
        );
        buf.set_string(
            inner.x,
            cy,
            truncate_ellipsis(hdr, inner.width as usize),
            Style::default()
                .fg(theme.accent_alt)
                .bg(theme.panel_bg_alt)
                .add_modifier(Modifier::BOLD),
        );
        cy += 1;

        if params.multipv_thinking {
            let msg = tr4(
                params.locale,
                "分析计算中...",
                "分析計算中...",
                "Analyzing...",
                "解析中...",
            );
            buf.set_string(
                inner.x,
                cy,
                truncate_ellipsis(msg, inner.width as usize),
                Style::default().fg(theme.warning).bg(theme.panel_bg_alt),
            );
            cy += 2;
        } else if let Some(res) = params.multipv_result {
            for entry in res.lines.iter().take(4) {
                if cy >= max_y {
                    break;
                }
                let r = entry.best_move.cell / 3 + 1;
                let c = entry.best_move.cell % 3 + 1;
                let exact_tag = if entry.exact { "=" } else { "" };
                let line = format!(
                    "#{}: [{}]→({r},{c}) {}{:+.1} d{}",
                    entry.rank,
                    entry.best_move.hand_slot + 1,
                    exact_tag,
                    entry.score_diff,
                    entry.depth,
                );
                buf.set_string(
                    inner.x,
                    cy,
                    truncate_ellipsis(&line, inner.width as usize),
                    Style::default().fg(theme.text).bg(theme.panel_bg_alt),
                );
                cy += 1;
            }
            cy += 1;
        }
    }

    // 4. Recent Battle Log
    if cy + 1 < max_y {
        let log_hdr = tr4(
            params.locale,
            "── 战况记录 ──",
            "── 戰況記錄 ──",
            "── Match Log ──",
            "── 対戦ログ ──",
        );
        buf.set_string(
            inner.x,
            cy,
            truncate_ellipsis(log_hdr, inner.width as usize),
            Style::default().fg(theme.text_muted).bg(theme.panel_bg_alt),
        );
        cy += 1;

        let avail = (max_y - cy) as usize;
        let start = params.match_log.len().saturating_sub(avail);
        for entry in &params.match_log[start..] {
            if cy >= max_y {
                break;
            }
            buf.set_string(
                inner.x,
                cy,
                truncate_ellipsis(entry, inner.width as usize),
                Style::default().fg(theme.text_muted).bg(theme.panel_bg_alt),
            );
            cy += 1;
        }
    }
}

/// Compact bottom-of-hand card summary used on L1/L2 where there is no 4th sidebar column.
#[allow(clippy::too_many_arguments)]
pub fn render_compact_log_strip(
    buf: &mut Buffer,
    area: Rect,
    log: &[String],
    ai_thinking: Option<&str>,
    multipv_enabled: bool,
    multipv_result: Option<&SearchResult>,
    locale: Locale,
    theme: &ThemePalette,
) {
    let title = tr4(
        locale,
        "战况与提示",
        "戰況與提示",
        "Log & Hints",
        "ログ・ヒント",
    );
    let inner = render_ff8_panel(buf, area, Some(title), false, theme);
    if inner.width < 6 || inner.height == 0 {
        return;
    }

    let mut cy = inner.y;
    let max_y = inner.y + inner.height;

    if let Some(thinking) = ai_thinking
        && cy < max_y
    {
        buf.set_string(
            inner.x,
            cy,
            truncate_ellipsis(thinking, inner.width as usize),
            Style::default()
                .fg(theme.warning)
                .bg(theme.panel_bg)
                .add_modifier(Modifier::BOLD),
        );
        cy += 1;
    }

    if multipv_enabled
        && let Some(res) = multipv_result
        && let Some(best) = res.lines.first()
        && cy < max_y
    {
        let r = best.best_move.cell / 3 + 1;
        let c = best.best_move.cell % 3 + 1;
        let hint = format!(
            "PV1: [{}]→({r},{c}) {:+.1} d{}",
            best.best_move.hand_slot + 1,
            best.score_diff,
            best.depth
        );
        buf.set_string(
            inner.x,
            cy,
            truncate_ellipsis(&hint, inner.width as usize),
            Style::default().fg(theme.accent_alt).bg(theme.panel_bg),
        );
        cy += 1;
    }

    let avail = (max_y - cy) as usize;
    let start = log.len().saturating_sub(avail);
    for entry in &log[start..] {
        if cy >= max_y {
            break;
        }
        buf.set_string(
            inner.x,
            cy,
            truncate_ellipsis(entry, inner.width as usize),
            Style::default().fg(theme.text_muted).bg(theme.panel_bg_alt),
        );
        cy += 1;
    }
}
