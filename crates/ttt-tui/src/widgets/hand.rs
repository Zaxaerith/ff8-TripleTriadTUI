// SPDX-License-Identifier: GPL-3.0-only
//! Vertical Opponent (Red, left) and Player (Blue, right) hand dock widgets (`widgets/hand.rs`).
//!
//! Renders classic FFVIII finger cursor (`☞` / `▸`), 4-way mini rank cross, card name, level,
//! element badge, and strictly hides unrevealed opponent cards when `Open` is off or during
//! Local 2P privacy curtains.

use crate::data::GameData;
use crate::renderer::halfblock::{
    CardBackdrop, GraphicsMode, element_badge, format_rank, render_grid_with_backdrop,
};
use crate::renderer::px3::PixelGrid;
use crate::theme::ThemePalette;
use crate::widgets::{button_bar::HitRect, render_ff8_panel, tr4, truncate_ellipsis};
use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Color, Modifier, Style},
};
use ttt_core::{Element, HandEntry, Locale, Owner};

pub struct HandRenderParams<'a> {
    pub side: Owner,
    pub hand: &'a [HandEntry],
    pub data: &'a GameData,
    pub theme: &'a ThemePalette,
    pub locale: Locale,
    pub show_faces: bool,
    pub card_back: Option<&'a PixelGrid>,
    pub graphics_mode: GraphicsMode,
    pub is_active_turn: bool,
    pub interactive_cursor: Option<usize>,
    pub locked_slot: Option<usize>,
    /// Optional tutorial-guided hand slot highlighted with a golden beacon.
    pub guided_slot: Option<usize>,
    pub owner_label: &'a str,
}

/// Render a vertical 5-slot hand panel and return the clickable `HitRect` for each card entry.
pub fn render_hand_panel(
    buf: &mut Buffer,
    area: Rect,
    params: &HandRenderParams<'_>,
) -> Vec<HitRect> {
    let theme = params.theme;
    let marker = match params.side {
        Owner::Player => "■",
        Owner::Opponent => "◆",
    };
    let title = format!("{marker} {} ({})", params.owner_label, params.hand.len());
    let inner = render_ff8_panel(buf, area, Some(&title), params.is_active_turn, theme);
    if inner.width < 6 || inner.height < 3 {
        return Vec::new();
    }

    let mut rects = Vec::with_capacity(params.hand.len());
    if params.hand.is_empty() {
        let empty = tr4(
            params.locale,
            "(无剩余手牌)",
            "(無剩餘手牌)",
            "(No cards)",
            "(手札なし)",
        );
        buf.set_string(
            inner.x,
            inner.y,
            truncate_ellipsis(empty, inner.width as usize),
            Style::default().fg(theme.text_dim).bg(theme.panel_bg),
        );
        return rects;
    }

    // Choose 3-row mini-card tiles when vertical space permits (L2/L3), else 1-row compact strips (L0/L1)
    let per_card_h: u16 = if inner.height >= 20 {
        4
    } else if inner.height >= 15 {
        3
    } else {
        1
    };

    let faction_color = match params.side {
        Owner::Player => theme.player_blue,
        Owner::Opponent => theme.opponent_red,
    };

    for (idx, entry) in params.hand.iter().enumerate() {
        let y = inner.y + (idx as u16) * per_card_h;
        if y >= inner.y + inner.height {
            break;
        }
        let h = per_card_h.min(inner.y + inner.height - y);
        let slot_rect = Rect::new(inner.x, y, inner.width, h);
        rects.push(slot_rect);

        let is_cursor = params.interactive_cursor == Some(idx);
        let is_locked = params.locked_slot == Some(idx);
        let is_guided = params.guided_slot == Some(idx);
        let face_visible = params.show_faces || entry.revealed;

        let bg = if is_locked || is_cursor {
            theme.select_bg
        } else if y < area.y + area.height / 2 {
            theme.panel_bg
        } else {
            theme.panel_bg_alt
        };

        // Fill slot background
        for sy in slot_rect.y..(slot_rect.y + slot_rect.height) {
            for sx in slot_rect.x..(slot_rect.x + slot_rect.width) {
                buf[(sx, sy)]
                    .set_symbol(" ")
                    .set_style(Style::default().fg(theme.text).bg(bg));
            }
        }

        let ptr = if is_locked {
            "★"
        } else if is_cursor {
            "☞"
        } else if is_guided {
            "★"
        } else {
            " "
        };

        if !face_visible {
            let hidden_txt = format!(
                "{ptr}{} [?] {}",
                if params.graphics_mode == GraphicsMode::Halfblock && params.card_back.is_none() {
                    "⚠"
                } else {
                    ""
                },
                tr4(params.locale, "暗牌", "暗牌", "Hidden", "伏せカード")
            );
            if params.graphics_mode == GraphicsMode::Halfblock
                && params.card_back.is_some()
                && slot_rect.height >= 3
            {
                let art = Rect::new(
                    slot_rect.x,
                    slot_rect.y,
                    (slot_rect.height * 3).min(slot_rect.width / 2),
                    slot_rect.height,
                );
                render_grid_with_backdrop(
                    buf,
                    art,
                    params.card_back,
                    CardBackdrop::Solid(bg),
                    theme,
                    params.graphics_mode,
                    true,
                    "",
                );
                let tx = art.right();
                buf.set_string(
                    tx,
                    slot_rect.y + slot_rect.height / 2,
                    truncate_ellipsis(&hidden_txt, slot_rect.right().saturating_sub(tx) as usize),
                    Style::default().fg(theme.text).bg(bg),
                );
                continue;
            }
            let st = Style::default().fg(theme.text_dim).bg(bg);
            buf.set_string(
                slot_rect.x,
                slot_rect.y + slot_rect.height / 2,
                truncate_ellipsis(&hidden_txt, slot_rect.width as usize),
                st,
            );
            continue;
        }

        let card = params.data.card(entry.card_id);
        let name = params.data.card_name(entry.card_id, params.locale);
        let name_style = if is_cursor || is_locked {
            Style::default()
                .fg(theme.select_fg)
                .bg(bg)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.text).bg(bg)
        };

        if h >= 3 {
            // 3-row FFVIII card entry:
            // Row 0: "☞ U  Name             Lv10"
            // Row 1: " L R [EL]               ■ "
            // Row 2: "  D                       "
            let u = format_rank(card.ranks.up);
            let r = format_rank(card.ranks.right);
            let d = format_rank(card.ranks.down);
            let l = format_rank(card.ranks.left);

            let rank_style = |val: u8| {
                Style::default()
                    .fg(if val >= 10 {
                        theme.rank_ace
                    } else {
                        theme.text
                    })
                    .bg(bg)
                    .add_modifier(Modifier::BOLD)
            };

            buf.set_string(
                slot_rect.x,
                slot_rect.y,
                ptr,
                Style::default()
                    .fg(if is_locked {
                        theme.warning
                    } else {
                        theme.accent
                    })
                    .bg(bg)
                    .add_modifier(Modifier::BOLD),
            );
            if slot_rect.width >= 5 {
                buf[(slot_rect.x + 3, slot_rect.y)]
                    .set_char(u)
                    .set_style(rank_style(card.ranks.up));
                buf[(slot_rect.x + 2, slot_rect.y + 1)]
                    .set_char(l)
                    .set_style(rank_style(card.ranks.left));
                buf[(slot_rect.x + 4, slot_rect.y + 1)]
                    .set_char(r)
                    .set_style(rank_style(card.ranks.right));
                buf[(slot_rect.x + 3, slot_rect.y + 2)]
                    .set_char(d)
                    .set_style(rank_style(card.ranks.down));
            }

            if slot_rect.width >= 8 {
                let info_x = slot_rect.x + 6;
                let info_w = slot_rect.width.saturating_sub(6) as usize;
                let line0 = format!("{} ", name);
                buf.set_string(
                    info_x,
                    slot_rect.y,
                    truncate_ellipsis(&line0, info_w),
                    name_style,
                );

                let mut meta = format!("Lv{}", card.level);
                if card.element != Element::None {
                    let (ec, _) = element_badge(card.element);
                    meta.push_str(&format!(" [{ec}]"));
                }
                let meta_fg = if card.element != Element::None {
                    element_badge(card.element).1
                } else {
                    theme.text_muted
                };
                buf.set_string(
                    info_x,
                    slot_rect.y + 1,
                    truncate_ellipsis(&meta, info_w),
                    Style::default().fg(meta_fg).bg(bg),
                );

                let slot_hint = if is_guided {
                    format!(
                        "[{}] {}",
                        idx + 1,
                        tr4(params.locale, "★推荐出牌", "★推薦出牌", "★PICK", "★推奨")
                    )
                } else {
                    format!("[{}] {marker}", idx + 1)
                };
                buf.set_string(
                    info_x,
                    slot_rect.y + 2,
                    truncate_ellipsis(&slot_hint, info_w),
                    Style::default()
                        .fg(if is_guided {
                            theme.warning
                        } else {
                            faction_color
                        })
                        .bg(bg)
                        .add_modifier(if is_guided {
                            Modifier::BOLD
                        } else {
                            Modifier::empty()
                        }),
                );
            }
            if h >= 4 {
                let sep_y = slot_rect.y + 3;
                let sep_style = Style::default().fg(theme.border_subtle).bg(bg);
                for sx in slot_rect.x..(slot_rect.x + slot_rect.width) {
                    buf[(sx, sep_y)].set_symbol("─").set_style(sep_style);
                }
            }
        } else {
            // Compact 1-line L0/L1 strip: "☞ A/4-9/6 Squall"
            let ranks_s = crate::widgets::board::format_compact_ranks(
                card.ranks.up,
                card.ranks.right,
                card.ranks.down,
                card.ranks.left,
            );
            let line = format!("{ptr}{ranks_s} {name}");
            buf.set_string(
                slot_rect.x,
                slot_rect.y,
                truncate_ellipsis(&line, slot_rect.width as usize),
                name_style,
            );
        }

        // Subtle left accent bar for locked or tutorial-guided card
        if is_locked || is_guided {
            for sy in slot_rect.y..(slot_rect.y + slot_rect.height) {
                buf[(slot_rect.x, sy)].set_style(
                    Style::default()
                        .fg(Color::Rgb(0xFF, 0xE8, 0x80))
                        .bg(bg)
                        .add_modifier(Modifier::BOLD),
                );
            }
        }
    }

    rects
}
