// SPDX-License-Identifier: GPL-3.0-only
//! Unified semantic input layer (`InputAction`), customizable keyboard/gamepad bindings
//! (`ControlConfig`), animation speed presets (`AnimSpeed`), and native multi-protocol
//! gamepad polling (`gilrs` + Windows `winmm.dll` companion driver).
//!
//! Triple Triad has no pass action, so QBT's `Pass` variant is intentionally absent.

pub mod gamepad;
pub mod prompts;
#[cfg(windows)]
mod winmm;

pub use prompts::{ActiveInputDevice, PromptGlyphs};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use ttt_core::{Locale, i18n::pick4};

/// Semantic gameplay & navigation actions decoupled from physical keyboard/mouse/gamepad hardware.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[allow(dead_code)]
pub enum InputAction {
    MoveUp,
    MoveDown,
    MoveLeft,
    MoveRight,
    Confirm,
    Cancel,
    InspectBoard,
    AgreeDraw,
    TogglePracticePreview,
    TogglePracticeEval,
    OpenChronicle,
    WorkshopPlaytest,
    ToggleRenderMode,
    NextTab,
    PrevTab,
    NextTheme,
    NextLocale,
    HotReloadAssets,
    Help,
    Quit,
    SelectSlot(usize),
}

/// Core actions exposed in System Settings for keyboard & gamepad rebinding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RebindableAction {
    MoveUp,
    MoveDown,
    MoveLeft,
    MoveRight,
    Confirm,
    Cancel,
    InspectBoard,
    ToggleRenderMode,
    Help,
}

impl RebindableAction {
    pub const ALL: [RebindableAction; 9] = [
        RebindableAction::MoveUp,
        RebindableAction::MoveDown,
        RebindableAction::MoveLeft,
        RebindableAction::MoveRight,
        RebindableAction::Confirm,
        RebindableAction::Cancel,
        RebindableAction::InspectBoard,
        RebindableAction::ToggleRenderMode,
        RebindableAction::Help,
    ];

    pub const fn to_input_action(self) -> InputAction {
        match self {
            RebindableAction::MoveUp => InputAction::MoveUp,
            RebindableAction::MoveDown => InputAction::MoveDown,
            RebindableAction::MoveLeft => InputAction::MoveLeft,
            RebindableAction::MoveRight => InputAction::MoveRight,
            RebindableAction::Confirm => InputAction::Confirm,
            RebindableAction::Cancel => InputAction::Cancel,
            RebindableAction::InspectBoard => InputAction::InspectBoard,
            RebindableAction::ToggleRenderMode => InputAction::ToggleRenderMode,
            RebindableAction::Help => InputAction::Help,
        }
    }

    #[allow(dead_code)]
    pub const fn label(self, locale: Locale) -> &'static str {
        match self {
            RebindableAction::MoveUp => {
                pick4(locale, "上移光标", "上移游標", "Move Up", "上へ移動")
            }
            RebindableAction::MoveDown => {
                pick4(locale, "下移光标", "下移游標", "Move Down", "下へ移動")
            }
            RebindableAction::MoveLeft => {
                pick4(locale, "左移光标", "左移游標", "Move Left", "左へ移動")
            }
            RebindableAction::MoveRight => {
                pick4(locale, "右移光标", "右移游標", "Move Right", "右へ移動")
            }
            RebindableAction::Confirm => pick4(
                locale,
                "确认 / 选牌 / 落子",
                "確認 / 選牌 / 落子",
                "Confirm / Select / Place",
                "決定 / 選択 / 配置",
            ),
            RebindableAction::Cancel => pick4(
                locale,
                "取消 / 返回",
                "取消 / 返回",
                "Cancel / Back",
                "キャンセル / 戻る",
            ),
            RebindableAction::InspectBoard => pick4(
                locale,
                "检视棋盘 / 卡牌详情",
                "檢視棋盤 / 卡牌詳情",
                "Inspect Board / Card",
                "盤面確認 / カード詳細",
            ),
            RebindableAction::ToggleRenderMode => pick4(
                locale,
                "切换像素 / 字符渲染",
                "切換像素 / 字元渲染",
                "Toggle Pixel / Text Mode",
                "ピクセル / 文字切替",
            ),
            RebindableAction::Help => pick4(
                locale,
                "帮助 / 按键说明",
                "說明 / 按鍵指南",
                "Help / Controls",
                "ヘルプ / 操作一覧",
            ),
        }
    }
}

/// Serializable keyboard binding token.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", content = "val", rename_all = "snake_case")]
pub enum KeyToken {
    Up,
    Down,
    Left,
    Right,
    Enter,
    Space,
    Esc,
    Backspace,
    Tab,
    F(u8),
    Char(char),
}

impl KeyToken {
    pub fn from_key_code(code: KeyCode) -> Option<Self> {
        match code {
            KeyCode::Up => Some(KeyToken::Up),
            KeyCode::Down => Some(KeyToken::Down),
            KeyCode::Left => Some(KeyToken::Left),
            KeyCode::Right => Some(KeyToken::Right),
            KeyCode::Enter => Some(KeyToken::Enter),
            KeyCode::Char(' ') => Some(KeyToken::Space),
            KeyCode::Esc => Some(KeyToken::Esc),
            KeyCode::Backspace => Some(KeyToken::Backspace),
            KeyCode::Tab => Some(KeyToken::Tab),
            KeyCode::F(n) if (1..=12).contains(&n) => Some(KeyToken::F(n)),
            KeyCode::Char(c) if !c.is_control() => Some(KeyToken::Char(c.to_ascii_lowercase())),
            _ => None,
        }
    }

    pub fn label(self) -> String {
        match self {
            KeyToken::Up => "↑".into(),
            KeyToken::Down => "↓".into(),
            KeyToken::Left => "←".into(),
            KeyToken::Right => "→".into(),
            KeyToken::Enter => "Enter".into(),
            KeyToken::Space => "Space".into(),
            KeyToken::Esc => "Esc".into(),
            KeyToken::Backspace => "Bksp".into(),
            KeyToken::Tab => "Tab".into(),
            KeyToken::F(n) => format!("F{n}"),
            KeyToken::Char(c) => c.to_ascii_uppercase().to_string(),
        }
    }
}

/// Logical gamepad button normalized across Xbox (XInput), DualShock/DualSense, Switch Pro,
/// and generic DirectInput/HID devices.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GamepadButtonToken {
    South,
    East,
    West,
    North,
    DPadUp,
    DPadDown,
    DPadLeft,
    DPadRight,
    LeftBumper,
    RightBumper,
    Start,
    Select,
}

impl GamepadButtonToken {
    pub const fn label(self, style: GamepadPromptStyle) -> &'static str {
        let resolved = match style {
            GamepadPromptStyle::Auto => GamepadPromptStyle::Xbox,
            other => other,
        };
        match (resolved, self) {
            (GamepadPromptStyle::PlayStation, GamepadButtonToken::South) => "×",
            (GamepadPromptStyle::PlayStation, GamepadButtonToken::East) => "○",
            (GamepadPromptStyle::PlayStation, GamepadButtonToken::West) => "□",
            (GamepadPromptStyle::PlayStation, GamepadButtonToken::North) => "△",
            (GamepadPromptStyle::PlayStation, GamepadButtonToken::LeftBumper) => "L1",
            (GamepadPromptStyle::PlayStation, GamepadButtonToken::RightBumper) => "R1",
            (GamepadPromptStyle::PlayStation, GamepadButtonToken::Start) => "Opt",
            (GamepadPromptStyle::PlayStation, GamepadButtonToken::Select) => "Share",
            (GamepadPromptStyle::Switch, GamepadButtonToken::South) => "B",
            (GamepadPromptStyle::Switch, GamepadButtonToken::East) => "A",
            (GamepadPromptStyle::Switch, GamepadButtonToken::West) => "Y",
            (GamepadPromptStyle::Switch, GamepadButtonToken::North) => "X",
            (GamepadPromptStyle::Switch, GamepadButtonToken::LeftBumper) => "L",
            (GamepadPromptStyle::Switch, GamepadButtonToken::RightBumper) => "R",
            (GamepadPromptStyle::Switch, GamepadButtonToken::Start) => "+",
            (GamepadPromptStyle::Switch, GamepadButtonToken::Select) => "-",
            (_, GamepadButtonToken::South) => "A",
            (_, GamepadButtonToken::East) => "B",
            (_, GamepadButtonToken::West) => "X",
            (_, GamepadButtonToken::North) => "Y",
            (_, GamepadButtonToken::LeftBumper) => "LB",
            (_, GamepadButtonToken::RightBumper) => "RB",
            (_, GamepadButtonToken::Start) => "Menu",
            (_, GamepadButtonToken::Select) => "View",
            (_, GamepadButtonToken::DPadUp) => "D-Up",
            (_, GamepadButtonToken::DPadDown) => "D-Dn",
            (_, GamepadButtonToken::DPadLeft) => "D-Lt",
            (_, GamepadButtonToken::DPadRight) => "D-Rt",
        }
    }
}

/// Controller prompt glyph style (`Auto` picks based on connected VID/PID).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GamepadPromptStyle {
    #[default]
    Auto,
    Xbox,
    PlayStation,
    Switch,
}

#[allow(dead_code)]
impl GamepadPromptStyle {
    pub const fn next(self) -> Self {
        match self {
            GamepadPromptStyle::Auto => GamepadPromptStyle::Xbox,
            GamepadPromptStyle::Xbox => GamepadPromptStyle::PlayStation,
            GamepadPromptStyle::PlayStation => GamepadPromptStyle::Switch,
            GamepadPromptStyle::Switch => GamepadPromptStyle::Auto,
        }
    }

    pub const fn label(self, locale: Locale) -> &'static str {
        match self {
            GamepadPromptStyle::Auto => pick4(
                locale,
                "自动识别 Auto",
                "自動辨識 Auto",
                "Auto Detect",
                "自動判別 Auto",
            ),
            GamepadPromptStyle::Xbox => "Xbox (A/B/X/Y)",
            GamepadPromptStyle::PlayStation => "PlayStation (×/○/□/△)",
            GamepadPromptStyle::Switch => "Switch (A/B/X/Y)",
        }
    }
}

/// Frame-driven match presentation pacing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[allow(dead_code)]
pub enum AnimSpeed {
    #[default]
    Normal,
    Fast,
    Instant,
}

#[allow(dead_code)]
impl AnimSpeed {
    pub const fn next(self) -> Self {
        match self {
            AnimSpeed::Normal => AnimSpeed::Fast,
            AnimSpeed::Fast => AnimSpeed::Instant,
            AnimSpeed::Instant => AnimSpeed::Normal,
        }
    }

    pub const fn prev(self) -> Self {
        match self {
            AnimSpeed::Normal => AnimSpeed::Instant,
            AnimSpeed::Fast => AnimSpeed::Normal,
            AnimSpeed::Instant => AnimSpeed::Fast,
        }
    }

    pub const fn scale_ms(self, base_ms: u64) -> u64 {
        match self {
            AnimSpeed::Normal => base_ms,
            AnimSpeed::Fast => {
                let scaled = (base_ms * 45) / 100;
                if base_ms == 0 {
                    0
                } else if scaled < 16 {
                    16
                } else {
                    scaled
                }
            }
            AnimSpeed::Instant => 0,
        }
    }

    pub const fn label(self, locale: Locale) -> &'static str {
        match self {
            AnimSpeed::Normal => pick4(
                locale,
                "标准 Normal (1.0×)",
                "標準 Normal (1.0×)",
                "Normal (1.0x)",
                "標準 Normal (1.0×)",
            ),
            AnimSpeed::Fast => pick4(
                locale,
                "快速 Fast (0.45×)",
                "快速 Fast (0.45×)",
                "Fast (0.45x)",
                "高速 Fast (0.45×)",
            ),
            AnimSpeed::Instant => pick4(
                locale,
                "极速 Instant (0ms)",
                "極速 Instant (0ms)",
                "Instant (0ms)",
                "瞬間 Instant (0ms)",
            ),
        }
    }
}

/// Persistent user control & presentation settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ControlConfig {
    #[serde(default = "default_keyboard_bindings")]
    pub keyboard: BTreeMap<RebindableAction, Vec<KeyToken>>,
    #[serde(default = "default_gamepad_bindings")]
    pub gamepad: BTreeMap<RebindableAction, GamepadButtonToken>,
    #[serde(default)]
    pub prompt_style: GamepadPromptStyle,
    #[serde(default)]
    pub swap_confirm_cancel: bool,
    #[serde(default)]
    pub anim_speed: AnimSpeed,
}

impl Default for ControlConfig {
    fn default() -> Self {
        Self {
            keyboard: default_keyboard_bindings(),
            gamepad: default_gamepad_bindings(),
            prompt_style: GamepadPromptStyle::Auto,
            swap_confirm_cancel: false,
            anim_speed: AnimSpeed::Normal,
        }
    }
}

pub fn default_keyboard_bindings() -> BTreeMap<RebindableAction, Vec<KeyToken>> {
    let mut map = BTreeMap::new();
    map.insert(
        RebindableAction::MoveUp,
        vec![KeyToken::Up, KeyToken::Char('w')],
    );
    map.insert(
        RebindableAction::MoveDown,
        vec![KeyToken::Down, KeyToken::Char('s')],
    );
    map.insert(
        RebindableAction::MoveLeft,
        vec![KeyToken::Left, KeyToken::Char('a')],
    );
    map.insert(
        RebindableAction::MoveRight,
        vec![KeyToken::Right, KeyToken::Char('d')],
    );
    map.insert(
        RebindableAction::Confirm,
        vec![KeyToken::Enter, KeyToken::Space],
    );
    map.insert(
        RebindableAction::Cancel,
        vec![KeyToken::Esc, KeyToken::Backspace],
    );
    map.insert(
        RebindableAction::InspectBoard,
        vec![KeyToken::Tab, KeyToken::Char('i')],
    );
    map.insert(
        RebindableAction::ToggleRenderMode,
        vec![KeyToken::Char('m')],
    );
    map.insert(
        RebindableAction::Help,
        vec![KeyToken::Char('?'), KeyToken::F(1)],
    );
    map
}

pub fn default_gamepad_bindings() -> BTreeMap<RebindableAction, GamepadButtonToken> {
    let mut map = BTreeMap::new();
    map.insert(RebindableAction::MoveUp, GamepadButtonToken::DPadUp);
    map.insert(RebindableAction::MoveDown, GamepadButtonToken::DPadDown);
    map.insert(RebindableAction::MoveLeft, GamepadButtonToken::DPadLeft);
    map.insert(RebindableAction::MoveRight, GamepadButtonToken::DPadRight);
    map.insert(RebindableAction::Confirm, GamepadButtonToken::South);
    map.insert(RebindableAction::Cancel, GamepadButtonToken::East);
    map.insert(RebindableAction::InspectBoard, GamepadButtonToken::West);
    map.insert(
        RebindableAction::ToggleRenderMode,
        GamepadButtonToken::North,
    );
    map.insert(RebindableAction::Help, GamepadButtonToken::Start);
    map
}

#[allow(dead_code)]
impl ControlConfig {
    /// Ensure every action has at least one binding after loading from older/partial JSON saves.
    pub fn ensure_complete(&mut self) {
        for (act, keys) in default_keyboard_bindings() {
            let entry = self.keyboard.entry(act).or_default();
            if entry.is_empty() {
                *entry = keys;
            }
        }
        for (act, btn) in default_gamepad_bindings() {
            self.gamepad.entry(act).or_insert(btn);
        }
    }

    pub fn reset_defaults(&mut self) {
        *self = Self::default();
    }

    /// Rebind the primary keyboard key for `action`, removing any conflicting key from other actions.
    pub fn rebind_keyboard(&mut self, action: RebindableAction, key: KeyToken) {
        for (&other_act, keys) in self.keyboard.iter_mut() {
            if other_act != action {
                keys.retain(|&k| k != key);
            }
        }
        let entry = self.keyboard.entry(action).or_default();
        entry.retain(|&k| k != key);
        entry.insert(0, key);
        entry.truncate(3);
    }

    /// Rebind the logical gamepad button for `action`, swapping cleanly if another action held it.
    pub fn rebind_gamepad(&mut self, action: RebindableAction, btn: GamepadButtonToken) {
        let prev = self.gamepad.get(&action).copied();
        let conflict = self
            .gamepad
            .iter()
            .find(|&(&a, &b)| a != action && b == btn)
            .map(|(&a, _)| a);
        self.gamepad.insert(action, btn);
        if let (Some(other), Some(old_btn)) = (conflict, prev) {
            self.gamepad.insert(other, old_btn);
        }
    }

    pub fn primary_key_label(&self, action: RebindableAction) -> String {
        self.keyboard
            .get(&action)
            .map(|keys| {
                keys.iter()
                    .take(2)
                    .map(|k| k.label())
                    .collect::<Vec<_>>()
                    .join("/")
            })
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "-".into())
    }

    /// First (primary) keyboard binding label for compact dynamic prompts (`[Enter]`, `[Esc]`, `[I]`).
    pub fn first_key_label(&self, action: RebindableAction) -> String {
        self.keyboard
            .get(&action)
            .and_then(|keys| keys.first())
            .map(|k| k.label())
            .unwrap_or_else(|| "-".into())
    }

    pub fn effective_gamepad_button(&self, action: RebindableAction) -> GamepadButtonToken {
        let base = self
            .gamepad
            .get(&action)
            .copied()
            .unwrap_or(GamepadButtonToken::South);
        if !self.swap_confirm_cancel {
            return base;
        }
        match action {
            RebindableAction::Confirm => self
                .gamepad
                .get(&RebindableAction::Cancel)
                .copied()
                .unwrap_or(GamepadButtonToken::East),
            RebindableAction::Cancel => self
                .gamepad
                .get(&RebindableAction::Confirm)
                .copied()
                .unwrap_or(GamepadButtonToken::South),
            _ => base,
        }
    }

    pub fn gamepad_label(&self, action: RebindableAction, detected: GamepadPromptStyle) -> String {
        let style = match self.prompt_style {
            GamepadPromptStyle::Auto => detected,
            explicit => explicit,
        };
        self.effective_gamepad_button(action).label(style).into()
    }

    /// Resolve a `KeyEvent` into a semantic `InputAction` (including Ctrl shortcuts,
    /// tab navigation, theme/locale cycling, and configured rebindable actions).
    pub fn resolve_key(&self, key: KeyEvent) -> Option<InputAction> {
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            return match key.code {
                KeyCode::Char('c') | KeyCode::Char('C') => Some(InputAction::Quit),
                KeyCode::Char('r') | KeyCode::Char('R') => Some(InputAction::HotReloadAssets),
                _ => None,
            };
        }

        // Check user-customized rebinds first so they are never shadowed by global shortcuts
        if let Some(custom) = self.resolve_custom_rebound_key(key) {
            return Some(custom);
        }

        // Quick hand selection slots 1..=5
        if let KeyCode::Char(c) = key.code
            && ('1'..='5').contains(&c)
        {
            return Some(InputAction::SelectSlot((c as usize) - ('1' as usize)));
        }

        match key.code {
            KeyCode::BackTab | KeyCode::PageUp | KeyCode::Char('[') => {
                return Some(InputAction::PrevTab);
            }
            KeyCode::PageDown | KeyCode::Char(']') => return Some(InputAction::NextTab),
            KeyCode::Char('t') | KeyCode::Char('T') => return Some(InputAction::NextTheme),
            KeyCode::Char('l') | KeyCode::Char('L') => return Some(InputAction::NextLocale),
            KeyCode::Char('q') | KeyCode::Char('Q') => return Some(InputAction::Quit),
            _ => {}
        }

        let token = KeyToken::from_key_code(key.code)?;
        for act in RebindableAction::ALL {
            if self
                .keyboard
                .get(&act)
                .is_some_and(|keys| keys.contains(&token))
            {
                return Some(act.to_input_action());
            }
        }
        None
    }

    /// Resolve ONLY keys that were explicitly rebound away from defaults.
    pub fn resolve_custom_rebound_key(&self, key: KeyEvent) -> Option<InputAction> {
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            return None;
        }
        let token = KeyToken::from_key_code(key.code)?;
        let defaults = default_keyboard_bindings();
        for act in RebindableAction::ALL {
            if let Some(keys) = self.keyboard.get(&act)
                && keys.contains(&token)
                && defaults
                    .get(&act)
                    .is_none_or(|def_keys| !def_keys.contains(&token))
            {
                return Some(act.to_input_action());
            }
        }
        None
    }

    /// Resolve a logical gamepad button into a semantic `InputAction`, honoring `swap_confirm_cancel`.
    pub fn resolve_gamepad_button(&self, btn: GamepadButtonToken) -> Option<InputAction> {
        if self.effective_gamepad_button(RebindableAction::Confirm) == btn {
            return Some(InputAction::Confirm);
        }
        if self.effective_gamepad_button(RebindableAction::Cancel) == btn {
            return Some(InputAction::Cancel);
        }
        for act in RebindableAction::ALL {
            if matches!(act, RebindableAction::Confirm | RebindableAction::Cancel) {
                continue;
            }
            if self.effective_gamepad_button(act) == btn {
                return Some(act.to_input_action());
            }
        }
        match btn {
            GamepadButtonToken::LeftBumper => Some(InputAction::PrevTab),
            GamepadButtonToken::RightBumper => Some(InputAction::NextTab),
            GamepadButtonToken::Select => Some(InputAction::NextTheme),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_and_gamepad_resolution_covers_ttt_actions_without_pass() {
        let mut cfg = ControlConfig::default();

        assert_eq!(
            cfg.resolve_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL)),
            Some(InputAction::HotReloadAssets)
        );
        assert_eq!(
            cfg.resolve_key(KeyEvent::new(KeyCode::Char('t'), KeyModifiers::NONE)),
            Some(InputAction::NextTheme)
        );
        assert_eq!(
            cfg.resolve_key(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::NONE)),
            Some(InputAction::NextLocale)
        );
        assert_eq!(
            cfg.resolve_key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE)),
            Some(InputAction::ToggleRenderMode)
        );
        assert_eq!(
            cfg.resolve_key(KeyEvent::new(KeyCode::Char('?'), KeyModifiers::NONE)),
            Some(InputAction::Help)
        );
        assert_eq!(
            cfg.resolve_key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE)),
            Some(InputAction::Quit)
        );
        assert_eq!(
            cfg.resolve_key(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::NONE)),
            None,
            "Triple Triad has no Pass action"
        );

        // Swap confirm/cancel on gamepad
        assert_eq!(
            cfg.resolve_gamepad_button(GamepadButtonToken::South),
            Some(InputAction::Confirm)
        );
        assert_eq!(
            cfg.resolve_gamepad_button(GamepadButtonToken::East),
            Some(InputAction::Cancel)
        );
        cfg.swap_confirm_cancel = true;
        assert_eq!(
            cfg.resolve_gamepad_button(GamepadButtonToken::South),
            Some(InputAction::Cancel)
        );
        assert_eq!(
            cfg.resolve_gamepad_button(GamepadButtonToken::East),
            Some(InputAction::Confirm)
        );
        assert_eq!(
            cfg.resolve_gamepad_button(GamepadButtonToken::LeftBumper),
            Some(InputAction::PrevTab)
        );
        assert_eq!(
            cfg.resolve_gamepad_button(GamepadButtonToken::RightBumper),
            Some(InputAction::NextTab)
        );
    }
}
