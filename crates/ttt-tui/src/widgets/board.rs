// SPDX-License-Identifier: GPL-3.0-only
//! Responsive integer-uniform 3×3 Triple Triad board widget (`widgets/board.rs`).
//!
//! Strictly enforces Contract 5 Red Line 1: all 9 cells share identical integer `(cell_w, cell_h)`
//! centered inside the warm walnut tabletop mat (zero `Constraint::Ratio`).
//! Supports breakpoints `L3Cinema`, `L2Standard` (`18×12` = `54×36`), `L1Medium` (`14×9`),
//! and `L0Compact` (`11×6` pure Unicode), live directional flip squeeze (`Horizontal`/`Vertical`),
//! elemental tile badges, capture preview, and centered FFVIII metallic banners.

use crate::data::GameData;
use crate::presenter::{BannerSpec, CellHighlight, FlipAxis, MatchPresenter};
use crate::renderer::halfblock::{
    CardBackdrop, CardCornerOverlay, GraphicsMode, element_badge, element_name, format_rank,
    render_card_surface,
};
use crate::renderer::sprite_loader::SpriteRegistry;
use crate::theme::ThemePalette;
use crate::widgets::{
    button_bar::HitRect, draw_centered_text, render_ff8_panel, tr4, truncate_ellipsis,
};
use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Color, Modifier, Style},
};
use ttt_core::{CellIdx, Element, Locale, MatchState, Owner, element_modifier};

/// Responsive terminal layout tier aligned with `docs/06-tui-and-visual-design.md`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayoutBreakpoint {
    /// `W >= 156 && H >= 48` (4-column cinema layout)
    L3Cinema,
    /// `W >= 116 && H >= 38` (3-column standard desktop, `18×12` cells = `54×36` board)
    L2Standard,
    /// `W >= 96 && H >= 28` (3-column medium window)
    L1Medium,
    /// `W >= 80 && H >= 24` (compact / SSH pure-Unicode fallback)
    L0Compact,
    /// `< 80×24` (minimum-size warning guard)
    TooSmall,
}

impl LayoutBreakpoint {
    pub const fn classify(width: u16, height: u16) -> Self {
        if width < 80 || height < 24 {
            Self::TooSmall
        } else if width >= 156 && height >= 48 {
            Self::L3Cinema
        } else if width >= 116 && height >= 38 {
            Self::L2Standard
        } else if width >= 96 && height >= 28 {
            Self::L1Medium
        } else {
            Self::L0Compact
        }
    }
}

/// Strictly uniform integer geometry for the 3×3 board.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BoardGeometry {
    pub cell_w: u16,
    pub cell_h: u16,
    pub board_rect: Rect,
    pub cells: [HitRect; 9],
}

/// Compute strictly uniform integer single-cell dimensions and center the 3×3 board inside `area`.
/// Never uses `Constraint::Ratio`, guaranteeing zero 1-column/row jitter at any terminal size.
pub fn compute_board_geometry(area: Rect, bp: LayoutBreakpoint) -> BoardGeometry {
    let (max_cw, max_ch) = match bp {
        LayoutBreakpoint::L3Cinema => (22u16, 14u16),
        LayoutBreakpoint::L2Standard => (18u16, 12u16),
        LayoutBreakpoint::L1Medium => (14u16, 9u16),
        LayoutBreakpoint::L0Compact | LayoutBreakpoint::TooSmall => (11u16, 6u16),
    };

    let cell_w = (area.width / 3).min(max_cw).max(3);
    let cell_h = (area.height / 3).min(max_ch).max(3);

    let total_w = cell_w * 3;
    let total_h = cell_h * 3;
    let ox = area.x + area.width.saturating_sub(total_w) / 2;
    let oy = area.y + area.height.saturating_sub(total_h) / 2;

    let mut cells = [Rect::default(); 9];
    for r in 0..3u16 {
        for c in 0..3u16 {
            cells[(r * 3 + c) as usize] =
                Rect::new(ox + c * cell_w, oy + r * cell_h, cell_w, cell_h);
        }
    }

    BoardGeometry {
        cell_w,
        cell_h,
        board_rect: Rect::new(ox, oy, total_w, total_h),
        cells,
    }
}

/// Read-only capture prediction shown when hovering an empty cell in `PlaceCard` mode.
pub type PlacementPreview = ttt_core::MovePreview;

/// All read-only inputs needed to draw the 3×3 board cleanly.
pub struct BoardRenderParams<'a> {
    pub state: &'a MatchState,
    pub data: &'a GameData,
    pub sprites: &'a SpriteRegistry,
    pub presenter: &'a MatchPresenter,
    pub theme: &'a ThemePalette,
    pub locale: Locale,
    pub bp: LayoutBreakpoint,
    pub graphics_mode: GraphicsMode,
    pub cursor_cell: CellIdx,
    pub board_cursor_active: bool,
    pub placing_mode: bool,
    pub inspect_mode: bool,
    pub preview: Option<&'a PlacementPreview>,
    /// Optional tutorial-guided target cell highlighted with a golden beacon.
    pub guided_cell: Option<CellIdx>,
}

/// Render the 3×3 Triple Triad board centered on a warm walnut tabletop mat and return `BoardGeometry`.
pub fn render_board(buf: &mut Buffer, area: Rect, params: &BoardRenderParams<'_>) -> BoardGeometry {
    let theme = params.theme;

    // Fill warm walnut / tabletop mat surface
    for y in area.y..(area.y + area.height) {
        for x in area.x..(area.x + area.width) {
            buf[(x, y)]
                .set_symbol(" ")
                .set_style(Style::default().fg(theme.text).bg(theme.board_mat));
        }
    }

    let inner = Rect::new(
        area.x.saturating_add(1),
        area.y.saturating_add(1),
        area.width.saturating_sub(2),
        area.height.saturating_sub(2),
    );
    let geom = compute_board_geometry(inner, params.bp);

    // Effective graphics mode: L0Compact automatically uses crisp Unicode character cards
    let effective_mode = if matches!(params.bp, LayoutBreakpoint::L0Compact)
        || geom.cell_w < 12
        || geom.cell_h < 7
    {
        GraphicsMode::TextOnly
    } else {
        params.graphics_mode
    };

    let board = params.state.board();
    let cell_elements = params.state.cell_elements();

    for idx in 0..9u8 {
        let cell_rect = geom.cells[usize::from(idx)];
        let is_cursor = params.board_cursor_active && params.cursor_cell == idx;
        let highlight = params.presenter.cell_highlight(idx);
        let flip_vis = params.presenter.cell_flip_visual(idx);
        let capture_cause = params.preview.and_then(|pv| {
            pv.initial_flips
                .iter()
                .chain(pv.combo_waves.iter().flatten())
                .find(|f| f.cell == idx)
                .map(|f| f.cause)
        });
        let is_capture_preview = capture_cause.is_some();
        let is_guided = params.guided_cell == Some(idx);

        let border_color = if is_cursor {
            if params.placing_mode {
                theme.accent
            } else {
                theme.border_focus
            }
        } else if let Some(cause) = capture_cause {
            match cause {
                ttt_core::CaptureCause::Basic => theme.positive,
                ttt_core::CaptureCause::Same => theme.warning,
                ttt_core::CaptureCause::Plus => theme.accent_alt,
                ttt_core::CaptureCause::Combo { .. } => theme.accent,
            }
        } else if is_guided {
            theme.warning
        } else if let Some(hl) = highlight {
            match hl {
                CellHighlight::Placed => theme.accent,
                CellHighlight::SpecialFlash => theme.warning,
                CellHighlight::Flipping => theme.border_focus,
            }
        } else if let Some(bc) = board[usize::from(idx)] {
            match params.presenter.visual_owner(idx, bc.owner) {
                Owner::Player => theme.player_blue,
                Owner::Opponent => theme.opponent_red,
            }
        } else {
            theme.board_grid
        };

        let double_border = is_cursor || is_guided || is_capture_preview || highlight.is_some();

        // Apply directional squeeze rect during FlipWave animation
        let draw_rect = if let Some(fv) = flip_vis {
            compute_squeezed_rect(cell_rect, fv.axis, fv.squeeze)
        } else {
            cell_rect
        };

        let card_inner =
            draw_cell_frame(buf, draw_rect, border_color, theme.board_mat, double_border);

        if let Some(bc) = board[usize::from(idx)] {
            let vis_owner = params.presenter.visual_owner(idx, bc.owner);
            let card_def = params.data.card(bc.card_id);
            let emod = element_modifier(
                params.state.rules(),
                card_def.element,
                cell_elements[usize::from(idx)],
            );
            let backdrop = CardBackdrop::from_owner(vis_owner);
            let overlay = CardCornerOverlay::new(
                [
                    card_def.ranks.up,
                    card_def.ranks.right,
                    card_def.ranks.down,
                    card_def.ranks.left,
                ],
                card_def.element,
                emod,
                Some(vis_owner),
            );
            let sprite_grid = params
                .sprites
                .get_by_id(bc.card_id)
                .or_else(|| params.sprites.get_by_slug(&card_def.slug))
                .and_then(|s| s.board());
            let name = params.data.card_name(bc.card_id, params.locale);

            if effective_mode == GraphicsMode::Halfblock
                && sprite_grid.is_some()
                && card_inner.width >= 6
                && card_inner.height >= 4
            {
                render_card_surface(
                    buf,
                    card_inner,
                    sprite_grid,
                    backdrop,
                    Some(&overlay),
                    Some(name),
                    theme,
                    GraphicsMode::Halfblock,
                );
            } else {
                render_unicode_card_face(buf, card_inner, name, backdrop, &overlay, theme);
            }

            if let Some(cause) = capture_cause
                && card_inner.width >= 4
                && card_inner.height >= 2
            {
                let tag = match cause {
                    ttt_core::CaptureCause::Basic => "★B".to_owned(),
                    ttt_core::CaptureCause::Same => "★S".to_owned(),
                    ttt_core::CaptureCause::Plus => "★P".to_owned(),
                    ttt_core::CaptureCause::Combo { wave } => format!("★C{wave}"),
                };
                let tag_rect = Rect::new(
                    card_inner.x,
                    card_inner.y + card_inner.height / 2,
                    card_inner.width,
                    1,
                );
                draw_centered_text(
                    buf,
                    tag_rect,
                    tag_rect.y,
                    &tag,
                    Style::default()
                        .fg(Color::Rgb(0x14, 0x18, 0x24))
                        .bg(border_color)
                        .add_modifier(Modifier::BOLD),
                );
            }
        } else {
            render_empty_cell(
                buf,
                card_inner,
                cell_elements[usize::from(idx)],
                is_cursor && params.placing_mode,
                is_guided,
                params.preview.filter(|pv| pv.cell == idx),
                params.locale,
                theme,
            );
        }
    }

    // Mode tag along top edge of tabletop mat (device-neutral so Xbox/PS/Switch prompts never conflict)
    let mode_tag = if params.placing_mode {
        tr4(
            params.locale,
            " ★ 落子选格 · 确认落子 / 取消退回选牌 ",
            " ★ 落子選格 · 確認落子 / 取消退回選牌 ",
            " ★ PLACE CARD · Confirm Place / Cancel Back ",
            " ★ 配置先選択 · 決定で配置 / キャンセルで戻る ",
        )
    } else if params.inspect_mode {
        tr4(
            params.locale,
            " ◎ 棋盘检视模式 · 移动浏览卡牌 / 取消返回 ",
            " ◎ 棋盤檢視模式 · 移動瀏覽卡牌 / 取消返回 ",
            " ◎ INSPECT BOARD · Move to Browse / Cancel Return ",
            " ◎ 盤面確認モード · 移動で閲覧 / キャンセルで戻る ",
        )
    } else {
        ""
    };
    if !mode_tag.is_empty() && area.width >= 10 {
        draw_centered_text(
            buf,
            Rect::new(area.x, area.y, area.width, 1),
            area.y,
            mode_tag,
            Style::default()
                .fg(theme.accent)
                .bg(theme.board_mat)
                .add_modifier(Modifier::BOLD),
        );
    }

    // Centered metallic FFVIII banner during CoinToss / Same / Plus / Combo / SD / MatchFinish
    if let Some(banner) = params.presenter.active_banner(params.locale, theme) {
        render_center_banner(buf, geom.board_rect, &banner, theme);
    }

    geom
}

fn compute_squeezed_rect(base: Rect, axis: FlipAxis, squeeze: f32) -> Rect {
    let clamped = squeeze.clamp(0.0, 0.85);
    match axis {
        FlipAxis::Horizontal => {
            let new_w = ((base.width as f32) * (1.0 - clamped)).round().max(3.0) as u16;
            let new_w = new_w.min(base.width);
            let ox = base.x + (base.width - new_w) / 2;
            Rect::new(ox, base.y, new_w, base.height)
        }
        FlipAxis::Vertical => {
            let new_h = ((base.height as f32) * (1.0 - clamped)).round().max(3.0) as u16;
            let new_h = new_h.min(base.height);
            let oy = base.y + (base.height - new_h) / 2;
            Rect::new(base.x, oy, base.width, new_h)
        }
    }
}

fn draw_cell_frame(buf: &mut Buffer, rect: Rect, fg: Color, bg: Color, double: bool) -> Rect {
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

/// Crisp pure-Unicode card face used for L0Compact, TextOnly mode, or cards without `.px v3` art yet.
/// Still paints the authentic vertical PS1 Blue/Red gradient so color ownership is unmistakable!
pub fn render_unicode_card_face(
    buf: &mut Buffer,
    area: Rect,
    name: &str,
    backdrop: CardBackdrop,
    overlay: &CardCornerOverlay,
    theme: &ThemePalette,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    // Paint smooth per-row PS1 gradient across the card surface
    let total_rows = area.height.max(1) as usize;
    for ry in 0..area.height {
        let bg = backdrop.sample_color(ry as usize, total_rows, theme);
        let st = Style::default().fg(theme.text).bg(bg);
        for rx in 0..area.width {
            buf[(area.x + rx, area.y + ry)]
                .set_symbol(" ")
                .set_style(st);
        }
    }

    // Overlay compact 4-way ranks + element badge + faction marker + ±1 modifier
    crate::renderer::halfblock::render_card_overlay(buf, area, overlay, theme);

    // Centered card name cleanly placed below rank cross (or right of cross on compact L0 cells)
    let plate_bg = Color::Rgb(0x14, 0x18, 0x24);
    let name_style = Style::default()
        .fg(Color::Rgb(0xFA, 0xFC, 0xFF))
        .bg(plate_bg)
        .add_modifier(Modifier::BOLD);

    if area.height >= 5 {
        let name_y = area.y + area.height - 2;
        let clipped = truncate_ellipsis(name, area.width as usize);
        draw_centered_text(buf, area, name_y, &clipped, name_style);
    } else if area.height >= 4 {
        let name_y = area.y + area.height - 1;
        let avail_x = area.x + 2;
        let avail_w = area.width.saturating_sub(4);
        if avail_w >= 3 {
            let clipped = truncate_ellipsis(name, avail_w as usize);
            draw_centered_text(
                buf,
                Rect::new(avail_x, name_y, avail_w, 1),
                name_y,
                &clipped,
                name_style,
            );
        }
    } else if area.width >= 7 {
        let avail_x = area.x + 3;
        let avail_w = area.width.saturating_sub(3);
        let clipped = truncate_ellipsis(name, avail_w as usize);
        draw_centered_text(
            buf,
            Rect::new(avail_x, area.y + 1, avail_w, 1),
            area.y + 1,
            &clipped,
            name_style,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn render_empty_cell(
    buf: &mut Buffer,
    area: Rect,
    elem: Element,
    is_place_target: bool,
    is_guided: bool,
    preview: Option<&PlacementPreview>,
    locale: Locale,
    theme: &ThemePalette,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let mid_y = area.y + area.height / 2;

    if elem != Element::None {
        let (code, color) = element_badge(elem);
        let el_name = element_name(elem, locale);
        let label = format!("[{code}]");
        draw_centered_text(
            buf,
            area,
            mid_y.saturating_sub(usize::from(area.height >= 4) as u16),
            &label,
            Style::default()
                .fg(color)
                .bg(theme.board_mat)
                .add_modifier(Modifier::BOLD),
        );
        if area.height >= 4 {
            draw_centered_text(
                buf,
                area,
                mid_y,
                el_name,
                Style::default().fg(color).bg(theme.board_mat),
            );
        }
    }

    if is_guided && !is_place_target {
        let guide_y = if elem != Element::None && area.height >= 5 {
            mid_y + 1
        } else {
            mid_y
        };
        let guide_tag = tr4(locale, "★推荐落子", "★推薦落子", "★HERE", "★配置先");
        draw_centered_text(
            buf,
            area,
            guide_y,
            guide_tag,
            Style::default()
                .fg(Color::Rgb(0x14, 0x18, 0x24))
                .bg(theme.warning)
                .add_modifier(Modifier::BOLD),
        );
    }

    if is_place_target {
        let place_y = if elem != Element::None && area.height >= 5 {
            mid_y + 1
        } else {
            mid_y
        };
        let label = if let Some(pv) = preview {
            let mut tags = Vec::new();
            let ui = &ttt_core::I18nTable::canonical().ui;
            if pv.triggered_same {
                tags.push(ui["practice.preview_same"].get(locale));
            } else if pv.triggered_plus {
                tags.push(ui["practice.preview_plus"].get(locale));
            }
            if pv.total_flips > 0 {
                if !tags.is_empty() && !pv.combo_waves.is_empty() {
                    format!("{}+C ×{}", tags[0], pv.total_flips)
                } else if tags.is_empty() {
                    format!("+{}", pv.total_flips)
                } else {
                    format!("{} ×{}", tags[0], pv.total_flips)
                }
            } else if pv.element_mod != 0 {
                format!(
                    "{} ({:+})",
                    ui["action.confirm"].get(locale),
                    pv.element_mod
                )
            } else {
                format!("[ {} ]", ui["action.confirm"].get(locale))
            }
        } else {
            tr4(locale, "[ 落子 ]", "[ 落子 ]", "[ PLACE ]", "[ 配置 ]").to_string()
        };
        draw_centered_text(
            buf,
            area,
            place_y,
            &truncate_ellipsis(&label, area.width as usize),
            Style::default()
                .fg(Color::Rgb(0x14, 0x18, 0x24))
                .bg(theme.accent)
                .add_modifier(Modifier::BOLD),
        );
    } else if elem == Element::None {
        draw_centered_text(
            buf,
            area,
            mid_y,
            "·",
            Style::default().fg(theme.board_grid).bg(theme.board_mat),
        );
    }
}

fn render_center_banner(
    buf: &mut Buffer,
    board_rect: Rect,
    banner: &BannerSpec,
    theme: &ThemePalette,
) {
    let bw = board_rect.width.clamp(24, 42).min(board_rect.width);
    let bh = 5u16.min(board_rect.height);
    if bw < 10 || bh < 3 {
        return;
    }
    let bx = board_rect.x + board_rect.width.saturating_sub(bw) / 2;
    let by = board_rect.y + board_rect.height.saturating_sub(bh) / 2;
    let rect = Rect::new(bx, by, bw, bh);

    let inner = render_ff8_panel(buf, rect, None, true, theme);
    if inner.height >= 1 {
        draw_centered_text(
            buf,
            inner,
            inner.y,
            &truncate_ellipsis(&banner.title, inner.width as usize),
            Style::default()
                .fg(banner.accent)
                .bg(theme.panel_bg)
                .add_modifier(Modifier::BOLD),
        );
    }
    if inner.height >= 2 && !banner.subtitle.is_empty() {
        draw_centered_text(
            buf,
            inner,
            inner.y + inner.height - 1,
            &truncate_ellipsis(&banner.subtitle, inner.width as usize),
            Style::default().fg(theme.text).bg(theme.panel_bg_alt),
        );
    }
}

/// Format a compact 4-rank summary string (`U/L-R/D`, e.g. `A/4-9/6`).
pub fn format_compact_ranks(up: u8, right: u8, down: u8, left: u8) -> String {
    format!(
        "{}/{}-{}/{}",
        format_rank(up),
        format_rank(left),
        format_rank(right),
        format_rank(down)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn board_geometry_is_strictly_uniform_across_all_breakpoints() {
        for &(w, h, expected_bp) in &[
            (160, 50, LayoutBreakpoint::L3Cinema),
            (120, 40, LayoutBreakpoint::L2Standard),
            (100, 30, LayoutBreakpoint::L1Medium),
            (80, 24, LayoutBreakpoint::L0Compact),
            (72, 20, LayoutBreakpoint::TooSmall),
        ] {
            let bp = LayoutBreakpoint::classify(w, h);
            assert_eq!(bp, expected_bp);
            if bp != LayoutBreakpoint::TooSmall {
                let area = Rect::new(20, 3, w.saturating_sub(40), h.saturating_sub(5));
                let geom = compute_board_geometry(area, bp);
                for cell in geom.cells {
                    assert_eq!(cell.width, geom.cell_w);
                    assert_eq!(cell.height, geom.cell_h);
                }
                // Check exact 3x3 tiling with zero overlap and zero 1-col jitter
                assert_eq!(geom.cells[1].x - geom.cells[0].x, geom.cell_w);
                assert_eq!(geom.cells[2].x - geom.cells[1].x, geom.cell_w);
                assert_eq!(geom.cells[3].y - geom.cells[0].y, geom.cell_h);
                assert_eq!(geom.cells[6].y - geom.cells[3].y, geom.cell_h);
            }
        }

        // Verify L2 standard desktop benchmark: 54x36 board -> exact 18x12 cells
        let l2 = compute_board_geometry(Rect::new(0, 0, 56, 36), LayoutBreakpoint::L2Standard);
        assert_eq!((l2.cell_w, l2.cell_h), (18, 12));
        assert_eq!((l2.board_rect.width, l2.board_rect.height), (54, 36));
    }
}
