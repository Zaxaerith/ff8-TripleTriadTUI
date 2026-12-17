// SPDX-License-Identifier: GPL-3.0-only
//! Centralized dynamic input-device & keybind prompt glyph engine (`input/prompts.rs`).
//!
//! Tracks whether the user is currently interacting via Keyboard/Mouse or Gamepad and formats
//! consistent bracketed prompts (e.g. `[Enter]` / `[A]` / `[×]` / `[B]`, `[Esc]` / `[B]` / `[○]`,
//! `[Tab]` / `[X]` / `[□]` / `[Y]`, `[M]` / `[Y]` / `[△]` / `[X]`) while live-tracking custom
//! rebinds and `swap_confirm_cancel`.

use super::{ControlConfig, GamepadButtonToken, GamepadPromptStyle, RebindableAction};
use ttt_core::{Locale, i18n::pick4};

/// Currently active input modality driving on-screen button and status-bar glyphs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ActiveInputDevice {
    #[default]
    KeyboardMouse,
    Gamepad,
}

/// Precomputed dynamic prompt glyphs for the current frame's active input device,
/// controller style, `swap_confirm_cancel`, live `ControlConfig` bindings, and locale.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptGlyphs {
    device: ActiveInputDevice,
    style: GamepadPromptStyle,
    locale: Locale,
    confirm: String,
    cancel: String,
    inspect: String,
    render_mode: String,
    help: String,
    prev_next_tab: String,
    theme: String,
    dir_ud: String,
    dir_lr: String,
    dir_all: String,
}

#[allow(dead_code)]
impl PromptGlyphs {
    pub fn resolve(
        device: ActiveInputDevice,
        controls: &ControlConfig,
        detected_style: GamepadPromptStyle,
        locale: Locale,
    ) -> Self {
        let style = match controls.prompt_style {
            GamepadPromptStyle::Auto => match detected_style {
                GamepadPromptStyle::Auto => GamepadPromptStyle::Xbox,
                other => other,
            },
            explicit => explicit,
        };

        match device {
            ActiveInputDevice::KeyboardMouse => {
                let up = controls.first_key_label(RebindableAction::MoveUp);
                let dn = controls.first_key_label(RebindableAction::MoveDown);
                let lt = controls.first_key_label(RebindableAction::MoveLeft);
                let rt = controls.first_key_label(RebindableAction::MoveRight);

                let dir_ud = if up == "↑" && dn == "↓" {
                    match locale {
                        Locale::En => "[Up/Dn]".into(),
                        _ => "[↑/↓]".into(),
                    }
                } else {
                    format!("[{up}/{dn}]")
                };
                let dir_lr = if lt == "←" && rt == "→" {
                    match locale {
                        Locale::En => "[Lt/Rt]".into(),
                        _ => "[←/→]".into(),
                    }
                } else {
                    format!("[{lt}/{rt}]")
                };

                Self {
                    device,
                    style,
                    locale,
                    confirm: format!("[{}]", controls.first_key_label(RebindableAction::Confirm)),
                    cancel: format!("[{}]", controls.first_key_label(RebindableAction::Cancel)),
                    inspect: format!(
                        "[{}]",
                        controls.first_key_label(RebindableAction::InspectBoard)
                    ),
                    render_mode: format!(
                        "[{}]",
                        controls.first_key_label(RebindableAction::ToggleRenderMode)
                    ),
                    help: format!("[{}]", controls.first_key_label(RebindableAction::Help)),
                    prev_next_tab: "[ [/] ]".into(),
                    theme: "[T]".into(),
                    dir_ud,
                    dir_lr,
                    dir_all: pick4(locale, "[方向键]", "[方向鍵]", "[Arrows]", "[矢印]").into(),
                }
            }
            ActiveInputDevice::Gamepad => {
                let lb = GamepadButtonToken::LeftBumper.label(style);
                let rb = GamepadButtonToken::RightBumper.label(style);
                let sel = GamepadButtonToken::Select.label(style);
                Self {
                    device,
                    style,
                    locale,
                    confirm: format!(
                        "[{}]",
                        controls.gamepad_label(RebindableAction::Confirm, style)
                    ),
                    cancel: format!(
                        "[{}]",
                        controls.gamepad_label(RebindableAction::Cancel, style)
                    ),
                    inspect: format!(
                        "[{}]",
                        controls.gamepad_label(RebindableAction::InspectBoard, style)
                    ),
                    render_mode: format!(
                        "[{}]",
                        controls.gamepad_label(RebindableAction::ToggleRenderMode, style)
                    ),
                    help: format!(
                        "[{}]",
                        controls.gamepad_label(RebindableAction::Help, style)
                    ),
                    prev_next_tab: format!("[{lb}/{rb}]"),
                    theme: format!("[{sel}]"),
                    dir_ud: "[↕]".into(),
                    dir_lr: "[↔]".into(),
                    dir_all: pick4(locale, "[十字键]", "[十字鍵]", "[D-Pad]", "[十字キー]").into(),
                }
            }
        }
    }

    pub const fn is_gamepad(&self) -> bool {
        matches!(self.device, ActiveInputDevice::Gamepad)
    }

    pub const fn device(&self) -> ActiveInputDevice {
        self.device
    }

    pub const fn style(&self) -> GamepadPromptStyle {
        self.style
    }

    pub const fn locale(&self) -> Locale {
        self.locale
    }

    pub fn confirm(&self) -> &str {
        &self.confirm
    }

    pub fn cancel(&self) -> &str {
        &self.cancel
    }

    pub fn inspect(&self) -> &str {
        &self.inspect
    }

    pub fn render_mode(&self) -> &str {
        &self.render_mode
    }

    pub fn help(&self) -> &str {
        &self.help
    }

    pub fn prev_next_tab(&self) -> &str {
        &self.prev_next_tab
    }

    pub fn theme(&self) -> &str {
        &self.theme
    }

    pub fn dir_ud(&self) -> &str {
        &self.dir_ud
    }

    pub fn dir_lr(&self) -> &str {
        &self.dir_lr
    }

    pub fn dir_all(&self) -> &str {
        &self.dir_all
    }

    /// Format a cancel/back hint that mentions right-click only when in Keyboard/Mouse mode.
    pub fn cancel_or_rclick(&self) -> String {
        if self.is_gamepad() {
            self.cancel.clone()
        } else {
            let inner = self.cancel.trim_start_matches('[').trim_end_matches(']');
            match self.locale {
                Locale::ZhHans => format!("[{inner}/右键]"),
                Locale::ZhHant => format!("[{inner}/右鍵]"),
                Locale::En => format!("[{inner}/RClick]"),
                Locale::Ja => format!("[{inner}/右クリック]"),
            }
        }
    }

    /// Replace hardcoded `[Enter]` / `[Esc]` / `[Tab]` / `[M]` / `[?]` placeholders with live active-device glyphs.
    pub fn format_inline_keys(&self, text: &str) -> String {
        text.replace("[Enter]", self.confirm())
            .replace("[Esc]", self.cancel())
            .replace("[Tab]", self.inspect())
            .replace("[M]", self.render_mode())
            .replace("[?]", self.help())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_glyphs_adapt_across_keyboard_xbox_ps_switch_and_swap() {
        let mut cfg = ControlConfig::default();

        let kb = PromptGlyphs::resolve(
            ActiveInputDevice::KeyboardMouse,
            &cfg,
            GamepadPromptStyle::Xbox,
            Locale::En,
        );
        assert_eq!(kb.confirm(), "[Enter]");
        assert_eq!(kb.cancel(), "[Esc]");
        assert_eq!(kb.render_mode(), "[M]");
        assert!(!kb.is_gamepad());

        let ps = PromptGlyphs::resolve(
            ActiveInputDevice::Gamepad,
            &cfg,
            GamepadPromptStyle::PlayStation,
            Locale::Ja,
        );
        assert_eq!(ps.confirm(), "[×]");
        assert_eq!(ps.cancel(), "[○]");
        assert_eq!(ps.inspect(), "[□]");
        assert_eq!(ps.render_mode(), "[△]");
        assert_eq!(ps.prev_next_tab(), "[L1/R1]");

        // Swap confirm/cancel (e.g. Japanese PlayStation ○=confirm, ×=cancel)
        cfg.swap_confirm_cancel = true;
        let ps_swapped = PromptGlyphs::resolve(
            ActiveInputDevice::Gamepad,
            &cfg,
            GamepadPromptStyle::PlayStation,
            Locale::Ja,
        );
        assert_eq!(ps_swapped.confirm(), "[○]");
        assert_eq!(ps_swapped.cancel(), "[×]");

        let sw = PromptGlyphs::resolve(
            ActiveInputDevice::Gamepad,
            &cfg,
            GamepadPromptStyle::Switch,
            Locale::ZhHans,
        );
        assert_eq!(sw.confirm(), "[A]");
        assert_eq!(sw.cancel(), "[B]");
        assert_eq!(sw.prev_next_tab(), "[L/R]");
    }
}
