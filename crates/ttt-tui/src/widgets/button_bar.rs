// SPDX-License-Identifier: GPL-3.0-only
//! Reusable focusable button bar widget (`widgets/button_bar.rs`, Contract 5).
//!
//! Every clickable button on screen belongs to a focusable `ButtonBar` with registered `HitRect`s:
//! - Clearly distinguishes focused buttons (`BorderType::Double` + `▸` indicator + bold highlight)
//!   from unfocused buttons (`BorderType::Plain` / `Rounded` + muted border/text), eliminating "fake buttons".
//! - Adapts button prompts dynamically to `PromptGlyphs` (Keyboard/Mouse vs Xbox/PlayStation/Switch
//!   gamepad + custom rebinds & `swap_confirm_cancel`).
//! - Supports keyboard navigation, gamepad navigation, and mouse hover/click synchronization.

use crate::input::PromptGlyphs;
use crate::theme::ThemePalette;
use crate::widgets::{draw_centered_text, truncate_ellipsis};
use ratatui::{
    Frame,
    layout::{Position, Rect},
    style::{Color, Modifier, Style},
    widgets::{Block, BorderType, Borders},
};
use unicode_width::UnicodeWidthStr;

/// Alias representing a clickable mouse hit region returned by `ButtonBar`.
pub type HitRect = Rect;

/// Layout direction for a group of focusable buttons.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub enum ButtonOrientation {
    Horizontal,
    Vertical,
}

/// Declarative descriptor for one button inside a `ButtonBar`.
#[derive(Debug, Clone, Copy)]
pub struct ButtonSpec<'a> {
    pub label: &'a str,
    pub accent: Color,
    pub enabled: bool,
}

impl<'a> ButtonSpec<'a> {
    pub const fn new(label: &'a str, accent: Color) -> Self {
        Self {
            label,
            accent,
            enabled: true,
        }
    }

    #[allow(dead_code)]
    pub const fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
}

/// Move focus backward with clean wrap-around.
pub const fn step_prev(cursor: usize, count: usize) -> usize {
    if count == 0 {
        0
    } else {
        (cursor % count + count - 1) % count
    }
}

/// Move focus forward with clean wrap-around.
pub const fn step_next(cursor: usize, count: usize) -> usize {
    if count == 0 { 0 } else { (cursor + 1) % count }
}

/// Return the index of the button rectangle containing `pos` (for mouse hover & click sync).
pub fn hover_index(rects: &[HitRect], pos: Position) -> Option<usize> {
    rects.iter().position(|r| r.contains(pos))
}

/// Split an optional leading `[KEY] ` keyboard shortcut prefix from a button label.
fn split_kb_prefix(raw: &str) -> (Option<&str>, &str) {
    let trimmed = raw.trim_start();
    if let Some(rest) = trimmed.strip_prefix('[')
        && let Some(end) = rest.find(']')
    {
        let token = &rest[..end];
        let after = rest[end + 1..].trim_start();
        if !token.is_empty()
            && !after.is_empty()
            && token.chars().count() <= 14
            && token.chars().all(|c| {
                c.is_ascii_alphanumeric()
                    || matches!(c, '+' | '/' | '-' | '_' | '?' | '←' | '→' | '↑' | '↓')
            })
        {
            return (Some(token), after);
        }
    }
    (None, trimmed)
}

fn is_confirm_token(tok: &str) -> bool {
    matches!(
        tok,
        "Enter" | "ENTER" | "Space" | "SPACE" | "Enter/Space" | "Enter/A"
    )
}

fn is_cancel_token(tok: &str) -> bool {
    matches!(tok, "Esc" | "ESC" | "Esc/B")
}

/// Format a button's visible text according to focus state, active input device, live rebinds,
/// and available inner width.
pub fn format_button_display(
    raw_label: &str,
    is_selected: bool,
    enabled: bool,
    max_width: usize,
    glyphs: &PromptGlyphs,
) -> String {
    let (kb_prefix, clean_label) = split_kb_prefix(raw_label);

    if glyphs.is_gamepad() {
        return if is_selected && enabled {
            format!("▸ {} {}", glyphs.confirm(), clean_label)
        } else {
            clean_label.to_string()
        };
    }

    match kb_prefix {
        None => {
            if is_selected && enabled {
                format!("▸ {} {}", glyphs.confirm(), clean_label)
            } else {
                clean_label.to_string()
            }
        }
        Some(tok) if is_confirm_token(tok) => {
            if is_selected && enabled {
                format!("▸ {} {}", glyphs.confirm(), clean_label)
            } else {
                format!("{} {}", glyphs.confirm(), clean_label)
            }
        }
        Some(tok) if is_cancel_token(tok) => {
            if is_selected && enabled {
                format!("▸ {} {}", glyphs.cancel(), clean_label)
            } else {
                format!("{} {}", glyphs.cancel(), clean_label)
            }
        }
        Some(tok) => {
            if is_selected && enabled {
                let with_both = format!("▸ {} [{tok}] {clean_label}", glyphs.confirm());
                if with_both.width() <= max_width {
                    with_both
                } else if glyphs.confirm() != "[Enter]" {
                    format!("▸ {} {clean_label}", glyphs.confirm())
                } else {
                    format!("▸ [{tok}] {clean_label}")
                }
            } else {
                format!("[{tok}] {clean_label}")
            }
        }
    }
}

/// Render a single button inside `rect` with Contract 5 unified focus styling.
pub fn render_button_in_rect(
    frame: &mut Frame,
    rect: HitRect,
    spec: &ButtonSpec<'_>,
    is_selected: bool,
    theme: &ThemePalette,
    glyphs: &PromptGlyphs,
) {
    if rect.width == 0 || rect.height == 0 {
        return;
    }

    let bg_fill = if is_selected && spec.enabled {
        theme.select_bg
    } else {
        theme.panel_bg
    };
    let (border_color, text_style) = if !spec.enabled {
        (
            theme.text_dim,
            Style::default().fg(theme.text_dim).bg(theme.panel_bg),
        )
    } else if is_selected {
        (
            spec.accent,
            Style::default()
                .fg(theme.select_fg)
                .bg(bg_fill)
                .add_modifier(Modifier::BOLD),
        )
    } else {
        (theme.border, Style::default().fg(theme.text).bg(bg_fill))
    };

    if rect.height >= 3 && rect.width >= 4 {
        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(if is_selected && spec.enabled {
                BorderType::Double
            } else {
                BorderType::Plain
            })
            .style(Style::default().bg(bg_fill))
            .border_style(Style::default().fg(border_color));
        let inner = block.inner(rect);
        frame.render_widget(block, rect);
        if inner.width > 0 && inner.height > 0 {
            let display = format_button_display(
                spec.label,
                is_selected,
                spec.enabled,
                inner.width as usize,
                glyphs,
            );
            let text_y = inner.y + inner.height / 2;
            draw_centered_text(
                frame.buffer_mut(),
                inner,
                text_y,
                &truncate_ellipsis(&display, inner.width as usize),
                text_style,
            );
        }
    } else {
        let display = format_button_display(
            spec.label,
            is_selected,
            spec.enabled,
            rect.width.saturating_sub(2) as usize,
            glyphs,
        );
        let compact = format!(" {display} ");
        let style = if is_selected && spec.enabled {
            Style::default()
                .fg(theme.select_fg)
                .bg(theme.select_bg)
                .add_modifier(Modifier::BOLD)
        } else if !spec.enabled {
            Style::default().fg(theme.text_dim).bg(theme.panel_bg)
        } else {
            Style::default().fg(theme.text).bg(theme.panel_bg)
        };
        let buf = frame.buffer_mut();
        for x in rect.x..(rect.x + rect.width) {
            buf[(x, rect.y + rect.height / 2)]
                .set_symbol(" ")
                .set_style(style);
        }
        draw_centered_text(
            buf,
            rect,
            rect.y + rect.height / 2,
            &truncate_ellipsis(&compact, rect.width as usize),
            style,
        );
    }
}

/// Render a horizontal or vertical `ButtonBar` inside `area`, returning the exact `HitRect`
/// of each button for mouse click & hover cursor synchronization.
#[allow(clippy::too_many_arguments)]
pub fn render_button_bar(
    frame: &mut Frame,
    area: Rect,
    buttons: &[ButtonSpec<'_>],
    cursor: usize,
    focused: bool,
    orientation: ButtonOrientation,
    gap: u16,
    theme: &ThemePalette,
    glyphs: &PromptGlyphs,
) -> Vec<HitRect> {
    let n = buttons.len();
    if n == 0 || area.width == 0 || area.height == 0 {
        return Vec::new();
    }

    let clamped = cursor.min(n - 1);
    let mut rects = Vec::with_capacity(n);

    match orientation {
        ButtonOrientation::Horizontal => {
            let total_gap = gap.saturating_mul((n - 1) as u16);
            let avail_w = area.width.saturating_sub(total_gap);
            let btn_w = (avail_w / (n as u16)).max(1);
            let total_w = btn_w.saturating_mul(n as u16).saturating_add(total_gap);
            let start_x = area.x + area.width.saturating_sub(total_w) / 2;
            let btn_h = area.height.min(3);
            let start_y = area.y + area.height.saturating_sub(btn_h) / 2;

            for (idx, spec) in buttons.iter().enumerate() {
                let x = start_x + (idx as u16) * (btn_w + gap);
                if x >= area.x + area.width {
                    break;
                }
                let w = btn_w.min((area.x + area.width).saturating_sub(x));
                let rect = Rect::new(x, start_y, w, btn_h);
                render_button_in_rect(frame, rect, spec, focused && idx == clamped, theme, glyphs);
                rects.push(rect);
            }
        }
        ButtonOrientation::Vertical => {
            let total_gap = gap.saturating_mul((n - 1) as u16);
            let avail_h = area.height.saturating_sub(total_gap);
            let btn_h = (avail_h / (n as u16)).clamp(1, 3);
            let total_h = btn_h.saturating_mul(n as u16).saturating_add(total_gap);
            let start_y = area.y + area.height.saturating_sub(total_h) / 2;

            for (idx, spec) in buttons.iter().enumerate() {
                let y = start_y + (idx as u16) * (btn_h + gap);
                if y >= area.y + area.height {
                    break;
                }
                let h = btn_h.min(area.y + area.height - y);
                let rect = Rect::new(area.x, y, area.width, h);
                render_button_in_rect(frame, rect, spec, focused && idx == clamped, theme, glyphs);
                rects.push(rect);
            }
        }
    }

    rects
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::{ActiveInputDevice, ControlConfig, GamepadPromptStyle};
    use ttt_core::Locale;

    #[test]
    fn button_bar_navigation_hit_testing_and_gamepad_formatting() {
        assert_eq!(step_next(0, 4), 1);
        assert_eq!(step_next(3, 4), 0);
        assert_eq!(step_prev(0, 4), 3);
        assert_eq!(step_prev(2, 4), 1);
        assert_eq!(step_next(0, 0), 0);
        assert_eq!(step_prev(0, 0), 0);

        let rects = vec![Rect::new(0, 10, 12, 3), Rect::new(14, 10, 12, 3)];
        assert_eq!(hover_index(&rects, Position::new(5, 11)), Some(0));
        assert_eq!(hover_index(&rects, Position::new(13, 11)), None);
        assert_eq!(hover_index(&rects, Position::new(20, 11)), Some(1));

        let cfg = ControlConfig::default();
        let kb = PromptGlyphs::resolve(
            ActiveInputDevice::KeyboardMouse,
            &cfg,
            GamepadPromptStyle::Xbox,
            Locale::En,
        );
        assert_eq!(
            format_button_display("[T] Theme", false, true, 24, &kb),
            "[T] Theme"
        );
        assert_eq!(
            format_button_display("[T] Theme", true, true, 24, &kb),
            "▸ [Enter] [T] Theme"
        );

        let ps = PromptGlyphs::resolve(
            ActiveInputDevice::Gamepad,
            &cfg,
            GamepadPromptStyle::PlayStation,
            Locale::En,
        );
        // Gamepad mode drops keyboard-only letter prefix on unfocused buttons and uses [×] on focused
        assert_eq!(
            format_button_display("[T] Theme", false, true, 24, &ps),
            "Theme"
        );
        assert_eq!(
            format_button_display("[T] Theme", true, true, 24, &ps),
            "▸ [×] Theme"
        );
    }
}
