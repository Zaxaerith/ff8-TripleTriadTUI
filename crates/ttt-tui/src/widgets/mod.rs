// SPDX-License-Identifier: GPL-3.0-only
//! Modular TUI widgets, CJK-safe (`unicode-width`) text truncation & centering,
//! OSC 52 terminal clipboard formatting, integer-grid layout helpers (Contract 5),
//! and FFVIII PS1 beveled silver-gray menu panel framing.

pub mod binder;
pub mod board;
pub mod button_bar;
pub mod card_detail;
pub mod hand;
pub mod trade;
pub mod world_map;

use crate::theme::ThemePalette;
use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Modifier, Style},
};
use ttt_core::{Locale, i18n::pick4};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// Characters banned by Contract 5 due to inconsistent width/overlap in Windows Terminal.
#[cfg(test)]
#[allow(dead_code)]
pub const BANNED_SYMBOLS: [char; 6] = ['♦', '♠', '♥', '♣', '❖', '✦'];

/// Pick localized UI string across all 4 supported locales (`zh-Hans` / `zh-Hant` / `en` / `ja`).
#[inline]
pub const fn tr4<'a>(
    locale: Locale,
    zh_hans: &'a str,
    zh_hant: &'a str,
    en: &'a str,
    ja: &'a str,
) -> &'a str {
    pick4(locale, zh_hans, zh_hant, en, ja)
}

/// Truncate a UTF-8 string so its terminal display width never exceeds `max_width` columns.
pub fn truncate_width(s: &str, max_width: usize) -> String {
    if max_width == 0 {
        return String::new();
    }
    let mut out = String::new();
    let mut width = 0;
    for ch in s.chars() {
        let cw = ch.width().unwrap_or(0);
        if width + cw > max_width {
            break;
        }
        out.push(ch);
        width += cw;
    }
    out
}

/// Truncate a UTF-8 string with a trailing `…` if it exceeds `max_width` display columns.
pub fn truncate_ellipsis(s: &str, max_width: usize) -> String {
    if s.width() <= max_width {
        return s.to_string();
    }
    if max_width <= 1 {
        return truncate_width(s, max_width);
    }
    let mut out = truncate_width(s, max_width - 1);
    out.push('…');
    out
}

/// Draw a single line of text horizontally centered inside `area` at row `y`,
/// strictly clipped to `area.width` using `unicode-width`.
pub fn draw_centered_text(buf: &mut Buffer, area: Rect, y: u16, text: &str, style: Style) {
    if area.width == 0 || y < area.y || y >= area.y + area.height {
        return;
    }
    let clipped = truncate_width(text, area.width as usize);
    let text_w = clipped.width() as u16;
    let x = area.x + area.width.saturating_sub(text_w) / 2;
    buf.set_string(x, y, clipped, style);
}

/// Pure-Rust standard Base64 encoder (RFC 4648) for OSC 52 terminal clipboard copy.
#[allow(dead_code)]
pub fn encode_base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0];
        let b1 = if chunk.len() > 1 { chunk[1] } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] } else { 0 };
        let n = (u32::from(b0) << 16) | (u32::from(b1) << 8) | u32::from(b2);
        out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

/// Format an ANSI OSC 52 clipboard write sequence (`\x1b]52;c;<base64>\x07`).
#[allow(dead_code)]
pub fn format_osc52_clipboard(text: &str) -> String {
    format!("\x1b]52;c;{}\x07", encode_base64(text.as_bytes()))
}

/// Draw an FFVIII PS1-inspired beveled metallic silver-gray menu box directly into `buf`
/// and return the usable inner `Rect`.
///
/// Visual structure:
/// - Top & left border use bright beveled highlight (`border_focus` when focused, `border` otherwise)
/// - Bottom & right border use subtle shadow (`border_subtle` / `border_shadow`) for authentic bevel depth
/// - Interior alternates smoothly between `panel_bg` (top half) and `panel_bg_alt` (lower half)
/// - Optional title is placed cleanly on the top edge with CJK-safe clipping.
pub fn render_ff8_panel(
    buf: &mut Buffer,
    area: Rect,
    title: Option<&str>,
    focused: bool,
    theme: &ThemePalette,
) -> Rect {
    if area.width == 0 || area.height == 0 {
        return Rect::default();
    }

    let hi_border = if focused {
        theme.border_focus
    } else {
        theme.border
    };
    let lo_border = if focused {
        theme.border
    } else {
        theme.border_subtle
    };

    let mid_row = area.y + area.height / 2;

    // Fill interior two-tone metallic panel shading
    for y in area.y..(area.y + area.height) {
        let row_bg = if y < mid_row {
            theme.panel_bg
        } else {
            theme.panel_bg_alt
        };
        let fill = Style::default().fg(theme.text).bg(row_bg);
        for x in area.x..(area.x + area.width) {
            buf[(x, y)].set_symbol(" ").set_style(fill);
        }
    }

    if area.width < 2 || area.height < 2 {
        return area;
    }

    let x0 = area.x;
    let x1 = area.x + area.width - 1;
    let y0 = area.y;
    let y1 = area.y + area.height - 1;

    let top_style = Style::default().fg(hi_border).bg(theme.panel_bg);
    let bot_style = Style::default().fg(lo_border).bg(theme.panel_bg_alt);

    // Corners (sharp classic FFVIII menu bevel)
    buf[(x0, y0)].set_symbol("┌").set_style(top_style);
    buf[(x1, y0)].set_symbol("┐").set_style(top_style);
    buf[(x0, y1)].set_symbol("└").set_style(bot_style);
    buf[(x1, y1)].set_symbol("┘").set_style(bot_style);

    // Top & bottom horizontal rails
    for x in (x0 + 1)..x1 {
        buf[(x, y0)].set_symbol("─").set_style(top_style);
        buf[(x, y1)].set_symbol("─").set_style(bot_style);
    }

    // Left (bright bevel) & right (shaded bevel) vertical rails
    for y in (y0 + 1)..y1 {
        let row_bg = if y < mid_row {
            theme.panel_bg
        } else {
            theme.panel_bg_alt
        };
        buf[(x0, y)]
            .set_symbol("│")
            .set_style(Style::default().fg(hi_border).bg(row_bg));
        buf[(x1, y)]
            .set_symbol("│")
            .set_style(Style::default().fg(lo_border).bg(row_bg));
    }

    // Optional title embedded in top rail
    if let Some(title) = title
        && !title.is_empty()
        && area.width >= 6
    {
        let max_title_w = (area.width - 4) as usize;
        let clipped = truncate_ellipsis(title, max_title_w);
        let label = format!(" {clipped} ");
        let title_style = Style::default()
            .fg(if focused { theme.accent } else { theme.text })
            .bg(theme.panel_bg)
            .add_modifier(Modifier::BOLD);
        buf.set_string(x0 + 1, y0, label, title_style);
    }

    Rect::new(
        area.x + 1,
        area.y + 1,
        area.width.saturating_sub(2),
        area.height.saturating_sub(2),
    )
}

/// Compute exact integer-aligned centered cell rectangles for an `N×M` grid (Contract 5 Red Line 1:
/// never uses `Constraint::Ratio`, eliminating 1-column/row jitter on odd terminal widths).
#[allow(dead_code)]
pub fn compute_centered_grid_rects(
    area: Rect,
    cols: u16,
    rows: u16,
    cell_w: u16,
    cell_h: u16,
) -> Vec<Rect> {
    if cols == 0 || rows == 0 || cell_w == 0 || cell_h == 0 {
        return Vec::new();
    }
    let total_w = cols.saturating_mul(cell_w);
    let total_h = rows.saturating_mul(cell_h);
    let start_x = area.x + area.width.saturating_sub(total_w) / 2;
    let start_y = area.y + area.height.saturating_sub(total_h) / 2;

    let mut rects = Vec::with_capacity((cols as usize) * (rows as usize));
    for r in 0..rows {
        for c in 0..cols {
            rects.push(Rect::new(
                start_x + c * cell_w,
                start_y + r * cell_h,
                cell_w,
                cell_h,
            ));
        }
    }
    rects
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::ThemeId;

    #[test]
    fn wide_cjk_truncation_never_exceeds_display_columns() {
        let s = "九宫幻卡 Triple Triad 斯考尔";
        for max_w in 0..=28 {
            let t = truncate_width(s, max_w);
            assert!(t.width() <= max_w, "truncate_width exceeded {max_w}: '{t}'");
            let e = truncate_ellipsis(s, max_w);
            assert!(
                e.width() <= max_w,
                "truncate_ellipsis exceeded {max_w}: '{e}'"
            );
        }
        assert_eq!(truncate_width("九宫幻卡", 3), "九");
        assert_eq!(truncate_ellipsis("九宫幻卡", 5), "九宫…");
    }

    #[test]
    fn osc52_base64_and_integer_grid_helpers_work_deterministically() {
        assert_eq!(encode_base64(b"TTPos"), "VFRQb3M=");
        assert_eq!(format_osc52_clipboard("TTPos"), "\x1b]52;c;VFRQb3M=\x07");

        // 3x3 board centered inside 57x37 -> exact 18x12 cells, zero jitter
        let rects = compute_centered_grid_rects(Rect::new(0, 0, 57, 37), 3, 3, 18, 12);
        assert_eq!(rects.len(), 9);
        for r in &rects {
            assert_eq!((r.width, r.height), (18, 12));
        }
        assert_eq!(rects[0].x, 1);
        assert_eq!(rects[1].x, 19);
        assert_eq!(rects[2].x, 37);

        // FF8 beveled panel returns inner rect cleanly
        let area = Rect::new(0, 0, 20, 6);
        let mut buf = Buffer::empty(area);
        let inner = render_ff8_panel(
            &mut buf,
            area,
            Some("Balamb"),
            true,
            &ThemeId::FF8Classic.palette(),
        );
        assert_eq!(inner, Rect::new(1, 1, 18, 4));
        assert_eq!(buf[(0, 0)].symbol(), "┌");
        assert_eq!(buf[(19, 5)].symbol(), "┘");
    }
}
