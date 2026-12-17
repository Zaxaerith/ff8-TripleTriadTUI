// SPDX-License-Identifier: GPL-3.0-only
//! Post-match card trade & settlement screen (`widgets/trade.rs`).
//!
//! Supports all 5 canonical FFVIII trade rules:
//! - `None`: no card exchange
//! - `One`: winner interactively selects 1 card from the loser's initial 5-card hand
//! - `Diff`: winner claims `min(5, 2 * winner_score - 10)` cards (interactive when human chooses `< 5`)
//! - `Direct`: displays every ownership transfer with explicit `Blue ← Red` / `Blue → Red` arrows
//!   (including 5-5 draws!)
//! - `All`: winner claims all 5 of the loser's initial cards.

use crate::data::{GameData, trade_rule_label};
use crate::input::PromptGlyphs;
use crate::renderer::halfblock::{
    CardBackdrop, CardCornerOverlay, GraphicsMode, render_card_surface,
};
use crate::renderer::sprite_loader::SpriteRegistry;
use crate::theme::ThemePalette;
use crate::widgets::{
    board::render_unicode_card_face,
    button_bar::{ButtonOrientation, ButtonSpec, HitRect, render_button_bar},
    draw_centered_text, render_ff8_panel, tr4, truncate_ellipsis,
};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
};
use ttt_core::{CardId, Locale, MatchOutcome, Owner, TradeRule, TradeSettlement};

/// Interactive state for the post-match Trade screen.
#[derive(Debug, Clone)]
pub struct TradeViewState {
    pub outcome: MatchOutcome,
    pub score_player: u8,
    pub score_opponent: u8,
    pub rule: TradeRule,
    /// When `Some`, a human winner is choosing `required_picks` slot indices from `candidate_cards`.
    pub manual_picker: Option<ManualTradePicker>,
    /// Final resolved transfers (present immediately for None/All/Direct/AI-pick, or once human confirms).
    pub settlement: Option<TradeSettlement>,
    pub button_cursor: usize,
}

#[derive(Debug, Clone)]
pub struct ManualTradePicker {
    pub winner: Owner,
    pub loser: Owner,
    pub candidate_cards: Vec<CardId>,
    pub required_picks: usize,
    pub cursor: usize,
    pub selected: Vec<bool>,
}

impl ManualTradePicker {
    pub fn selected_count(&self) -> usize {
        self.selected.iter().filter(|&&b| b).count()
    }

    pub fn selected_slots(&self) -> Vec<usize> {
        self.selected
            .iter()
            .enumerate()
            .filter_map(|(i, &b)| b.then_some(i))
            .collect()
    }

    pub fn toggle_current(&mut self) {
        if self.cursor >= self.selected.len() {
            return;
        }
        if self.required_picks == 1 {
            self.selected.fill(false);
            self.selected[self.cursor] = true;
            return;
        }
        if self.selected[self.cursor] {
            self.selected[self.cursor] = false;
        } else if self.selected_count() < self.required_picks {
            self.selected[self.cursor] = true;
        }
    }
}

pub struct TradeRenderOutput {
    pub candidate_rects: Vec<HitRect>,
    pub button_rects: Vec<HitRect>,
}

#[allow(clippy::too_many_arguments)]
pub fn render_trade_screen(
    frame: &mut Frame,
    area: Rect,
    trade: &TradeViewState,
    data: &GameData,
    sprites: &SpriteRegistry,
    theme: &ThemePalette,
    locale: Locale,
    graphics_mode: GraphicsMode,
    glyphs: &PromptGlyphs,
) -> TradeRenderOutput {
    let mut candidate_rects = Vec::new();
    let buf = frame.buffer_mut();

    // Fill root bg
    for y in area.y..(area.y + area.height) {
        for x in area.x..(area.x + area.width) {
            buf[(x, y)]
                .set_symbol(" ")
                .set_style(Style::default().fg(theme.text).bg(theme.bg));
        }
    }

    let header_h = 5u16.min(area.height);
    let footer_h = 3u16.min(area.height.saturating_sub(header_h));
    let body_h = area.height.saturating_sub(header_h + footer_h);

    let header_rect = Rect::new(area.x, area.y, area.width, header_h);
    let body_rect = Rect::new(area.x, area.y + header_h, area.width, body_h);
    let footer_rect = Rect::new(area.x, area.y + header_h + body_h, area.width, footer_h);

    // 1. Header Banner
    let title = tr4(
        locale,
        "战后结算 · 夺卡交易 (Trade Settlement)",
        "戰後結算 · 奪卡交易 (Trade Settlement)",
        "Post-Match Trade Settlement",
        "対戦結果・トレード精算",
    );
    let h_inner = render_ff8_panel(buf, header_rect, Some(title), true, theme);
    if h_inner.height >= 1 {
        let (outcome_str, accent) = match trade.outcome {
            MatchOutcome::Win(Owner::Player) => (
                tr4(
                    locale,
                    "★ 蓝方胜利 (BLUE VICTORY) ★",
                    "★ 藍方勝利 (BLUE VICTORY) ★",
                    "★ BLUE (PLAYER) VICTORY ★",
                    "★ 青 (プレイヤー) 勝利 ★",
                ),
                theme.player_blue,
            ),
            MatchOutcome::Win(Owner::Opponent) => (
                tr4(
                    locale,
                    "◆ 红方获胜 (RED VICTORY) ◆",
                    "◆ 紅方獲勝 (RED VICTORY) ◆",
                    "◆ RED (OPPONENT) VICTORY ◆",
                    "◆ 赤 (相手) 勝利 ◆",
                ),
                theme.opponent_red,
            ),
            MatchOutcome::Draw => (
                tr4(
                    locale,
                    "─ 平局 (DRAW) ─",
                    "─ 平局 (DRAW) ─",
                    "─ DRAW ─",
                    "─ 引き分け ─",
                ),
                theme.accent,
            ),
        };
        let summary = format!(
            "{outcome_str}    RED {} : {} BLUE    [{}]",
            trade.score_opponent,
            trade.score_player,
            trade_rule_label(trade.rule, locale),
        );
        draw_centered_text(
            buf,
            h_inner,
            h_inner.y,
            &summary,
            Style::default()
                .fg(accent)
                .bg(theme.panel_bg)
                .add_modifier(Modifier::BOLD),
        );
    }
    if h_inner.height >= 2 {
        let sub = if let Some(ref picker) = trade.manual_picker {
            let winner_tag = match picker.winner {
                Owner::Player => tr4(locale, "蓝方", "藍方", "Blue", "青"),
                Owner::Opponent => tr4(locale, "红方", "紅方", "Red", "赤"),
            };
            format!(
                "{winner_tag} {} ({}/{}) · {} {}",
                tr4(
                    locale,
                    "请选择要夺取的对手卡牌",
                    "請選擇要奪取的對手卡牌",
                    "select card(s) to claim from loser's hand",
                    "獲得するカードを選択してください",
                ),
                picker.selected_count(),
                picker.required_picks,
                glyphs.dir_lr(),
                glyphs.confirm(),
            )
        } else if trade.rule == TradeRule::Direct && trade.outcome == MatchOutcome::Draw {
            tr4(
                locale,
                "Direct 规则：即便 5-5 平局仍按终盘归属交换卡牌！",
                "Direct 規則：即便 5-5 平局仍按終盤歸屬交換卡牌！",
                "Direct Rule: cards still change hands by final board ownership even on 5-5 Draw!",
                "ダイレクト規約：5-5 引き分けでも最終所有権で交換発生！",
            )
            .to_string()
        } else {
            tr4(
                locale,
                "交易结算完成，可立即再来一局或返回大厅",
                "交易結算完成，可立即再來一局或返回大廳",
                "Settlement complete. Start a rematch or return to Hub.",
                "精算完了。再戦またはハブへ戻れます。",
            )
            .to_string()
        };
        draw_centered_text(
            buf,
            h_inner,
            h_inner.y + h_inner.height - 1,
            &sub,
            Style::default().fg(theme.text_muted).bg(theme.panel_bg_alt),
        );
    }

    // 2. Body: Interactive Card Picker OR Final Transfer List
    let b_inner = render_ff8_panel(buf, body_rect, None, false, theme);
    if let Some(ref picker) = trade.manual_picker {
        let n = picker.candidate_cards.len().max(1) as u16;
        let gap = 1u16;
        let avail_w = b_inner.width.saturating_sub(gap * (n.saturating_sub(1)));
        let card_w = (avail_w / n).clamp(10, 18);
        let card_h = b_inner.height.saturating_sub(3).clamp(6, 12);
        let total_w = card_w * n + gap * (n.saturating_sub(1));
        let ox = b_inner.x + b_inner.width.saturating_sub(total_w) / 2;
        let oy = b_inner.y + b_inner.height.saturating_sub(card_h + 2) / 2;

        for (i, &cid) in picker.candidate_cards.iter().enumerate() {
            let x = ox + (i as u16) * (card_w + gap);
            let rect = Rect::new(x, oy, card_w, card_h);
            candidate_rects.push(rect);

            let is_cur = picker.cursor == i;
            let is_sel = picker.selected.get(i).copied().unwrap_or(false);
            let border_fg = if is_sel {
                theme.positive
            } else if is_cur {
                theme.accent
            } else {
                theme.border
            };

            let inner_c =
                draw_simple_box(buf, rect, border_fg, theme.panel_bg_alt, is_cur || is_sel);
            let card = data.card(cid);
            let name = data.card_name(cid, locale);
            let overlay = CardCornerOverlay::new(
                [
                    card.ranks.up,
                    card.ranks.right,
                    card.ranks.down,
                    card.ranks.left,
                ],
                card.element,
                0,
                Some(picker.loser),
            );
            let backdrop = CardBackdrop::from_owner(picker.loser);
            let grid = sprites
                .get_by_id(cid)
                .or_else(|| sprites.get_by_slug(&card.slug))
                .and_then(|s| s.board());

            if graphics_mode == GraphicsMode::Halfblock
                && grid.is_some()
                && inner_c.width >= 10
                && inner_c.height >= 6
            {
                render_card_surface(
                    buf,
                    inner_c,
                    grid,
                    backdrop,
                    Some(&overlay),
                    Some(name),
                    theme,
                    GraphicsMode::Halfblock,
                );
            } else {
                render_unicode_card_face(buf, inner_c, name, backdrop, &overlay, theme);
            }

            // Status tag beneath card
            let tag_y = oy + card_h;
            if tag_y < b_inner.y + b_inner.height {
                let tag = if is_sel {
                    tr4(locale, "★ 已选夺取", "★ 已選奪取", "★ CLAIM", "★ 選択済")
                } else if is_cur {
                    tr4(locale, "☞ 选中", "☞ 選中", "☞ CURSOR", "☞ 選択")
                } else {
                    ""
                };
                if !tag.is_empty() {
                    draw_centered_text(
                        buf,
                        Rect::new(x, tag_y, card_w, 1),
                        tag_y,
                        tag,
                        Style::default()
                            .fg(if is_sel { theme.positive } else { theme.accent })
                            .bg(theme.panel_bg_alt)
                            .add_modifier(Modifier::BOLD),
                    );
                }
            }
        }
    } else if let Some(ref settlement) = trade.settlement {
        if settlement.transfers.is_empty() {
            let msg = tr4(
                locale,
                "本局无卡牌易主（无交易规则或双方未交换）",
                "本局無卡牌易主（無交易規則或雙方未交換）",
                "No cards changed hands in this match.",
                "カードの移動はありませんでした。",
            );
            draw_centered_text(
                buf,
                b_inner,
                b_inner.y + b_inner.height / 2,
                msg,
                Style::default().fg(theme.text_muted).bg(theme.panel_bg_alt),
            );
        } else {
            let mut cy = b_inner.y + 1;
            for tr in &settlement.transfers {
                if cy >= b_inner.y + b_inner.height {
                    break;
                }
                let card = data.card(tr.card_id);
                let name = data.card_name(tr.card_id, locale);
                let (arrow, fg) = match (tr.from, tr.to) {
                    (Owner::Opponent, Owner::Player) => (
                        tr4(
                            locale,
                            "蓝方获得 ◀── 红方",
                            "藍方獲得 ◀── 紅方",
                            "BLUE GAINED ◀── RED",
                            "青 獲得 ◀── 赤",
                        ),
                        theme.player_blue,
                    ),
                    (Owner::Player, Owner::Opponent) => (
                        tr4(
                            locale,
                            "蓝方失去 ──▶ 红方",
                            "藍方失去 ──▶ 紅方",
                            "BLUE LOST ──▶ RED",
                            "青 喪失 ──▶ 赤",
                        ),
                        theme.opponent_red,
                    ),
                    _ => ("──", theme.text),
                };
                let line = format!("  {arrow}   #{:03} {} (Lv{})", card.id, name, card.level);
                draw_centered_text(
                    buf,
                    b_inner,
                    cy,
                    &truncate_ellipsis(&line, b_inner.width as usize),
                    Style::default()
                        .fg(fg)
                        .bg(theme.panel_bg_alt)
                        .add_modifier(Modifier::BOLD),
                );
                cy += 2;
            }
        }
    }

    // 3. Bottom ButtonBar (zero fake buttons!)
    let button_rects = if let Some(ref picker) = trade.manual_picker {
        let ready = picker.selected_count() == picker.required_picks;
        let lbl_confirm = tr4(
            locale,
            "[Enter] 确认夺卡",
            "[Enter] 確認奪卡",
            "[Enter] Confirm Claim",
            "[Enter] 獲得確定",
        );
        let lbl_hub = tr4(
            locale,
            "[Esc] 跳过返回",
            "[Esc] 跳過返回",
            "[Esc] Return to Hub",
            "[Esc] ハブへ戻る",
        );
        let specs = [
            ButtonSpec::new(lbl_confirm, theme.positive).enabled(ready),
            ButtonSpec::new(lbl_hub, theme.border),
        ];
        render_button_bar(
            frame,
            footer_rect,
            &specs,
            trade.button_cursor,
            true,
            ButtonOrientation::Horizontal,
            2,
            theme,
            glyphs,
        )
    } else {
        let lbl_rematch = tr4(
            locale,
            "[R] 再来一局",
            "[R] 再來一局",
            "[R] Rematch",
            "[R] 再戦",
        );
        let lbl_setup = tr4(
            locale,
            "[S] 更改规则",
            "[S] 更改規則",
            "[S] Change Rules",
            "[S] ルール変更",
        );
        let lbl_hub = tr4(
            locale,
            "[Esc] 返回大厅",
            "[Esc] 返回大廳",
            "[Esc] Return to Hub",
            "[Esc] ハブへ戻る",
        );
        let specs = [
            ButtonSpec::new(lbl_rematch, theme.accent),
            ButtonSpec::new(lbl_setup, theme.accent_alt),
            ButtonSpec::new(lbl_hub, theme.border),
        ];
        render_button_bar(
            frame,
            footer_rect,
            &specs,
            trade.button_cursor,
            true,
            ButtonOrientation::Horizontal,
            2,
            theme,
            glyphs,
        )
    };

    TradeRenderOutput {
        candidate_rects,
        button_rects,
    }
}

fn draw_simple_box(
    buf: &mut ratatui::buffer::Buffer,
    rect: Rect,
    fg: Color,
    bg: Color,
    double: bool,
) -> Rect {
    if rect.width < 2 || rect.height < 2 {
        return rect;
    }
    let (tl, tr, bl, br, h, v) = if double {
        ("╔", "╗", "╚", "╝", "═", "║")
    } else {
        ("┌", "┐", "└", "┘", "─", "│")
    };
    let st = Style::default().fg(fg).bg(bg);
    let x0 = rect.x;
    let x1 = rect.x + rect.width - 1;
    let y0 = rect.y;
    let y1 = rect.y + rect.height - 1;
    buf[(x0, y0)].set_symbol(tl).set_style(st);
    buf[(x1, y0)].set_symbol(tr).set_style(st);
    buf[(x0, y1)].set_symbol(bl).set_style(st);
    buf[(x1, y1)].set_symbol(br).set_style(st);
    for x in (x0 + 1)..x1 {
        buf[(x, y0)].set_symbol(h).set_style(st);
        buf[(x, y1)].set_symbol(h).set_style(st);
    }
    for y in (y0 + 1)..y1 {
        buf[(x0, y)].set_symbol(v).set_style(st);
        buf[(x1, y)].set_symbol(v).set_style(st);
    }
    Rect::new(
        rect.x + 1,
        rect.y + 1,
        rect.width.saturating_sub(2),
        rect.height.saturating_sub(2),
    )
}
