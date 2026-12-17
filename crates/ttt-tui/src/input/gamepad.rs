// SPDX-License-Identifier: GPL-3.0-only
//! Unified multi-protocol gamepad manager:
//! - Cross-platform `gilrs 0.11` (`xinput` on Windows covering Xbox / 8BitDo-X / Steam Input;
//!   native `evdev` / IOKit on Linux & macOS)
//! - Windows companion `winmm.dll` driver covering PS4 DualShock 4, PS5 DualSense, Switch Pro,
//!   and generic DirectInput/HID pads without needing Win32 window focus
//! - Terminal focus isolation (DECSET 1004): `on_focus_lost()` clears held/repeat directional state
//!   and `drain_while_unfocused()` consumes queued hardware events without dispatching to `App`.
//! - Headless/no-gamepad safe: initializes silently with zero errors when no controllers exist.

#[cfg(windows)]
use super::winmm::WinmmPoller;
use super::{GamepadButtonToken, GamepadPromptStyle};
use gilrs::{Axis, Button, EventType, Gilrs};
use std::time::Duration;

pub const STICK_ENGAGE_DEADZONE: f32 = 0.45;
pub const STICK_RELEASE_DEADZONE: f32 = 0.30;
const REPEAT_INITIAL_MS: u64 = 280;
const REPEAT_INTERVAL_MS: u64 = 110;

const DPAD_UP_BIT: u8 = 1 << 0;
const DPAD_DOWN_BIT: u8 = 1 << 1;
const DPAD_LEFT_BIT: u8 = 1 << 2;
const DPAD_RIGHT_BIT: u8 = 1 << 3;

/// Pure directional + repeat state tracker shared by live `gilrs` polling and headless unit tests.
#[derive(Debug, Default, Clone)]
pub(crate) struct DirectionalState {
    pub(crate) stick_x: f32,
    pub(crate) stick_y: f32,
    dpad_mask: u8,
    dpad_last: Option<GamepadButtonToken>,
    pub(crate) held_dir: Option<GamepadButtonToken>,
    /// Direction already held while unfocused — suppressed until released or changed after refocus.
    suppressed_dir: Option<GamepadButtonToken>,
    repeat_timer_ms: u64,
    pub(crate) repeating: bool,
}

impl DirectionalState {
    pub(crate) fn clear_all(&mut self) {
        self.stick_x = 0.0;
        self.stick_y = 0.0;
        self.dpad_mask = 0;
        self.dpad_last = None;
        self.held_dir = None;
        self.suppressed_dir = None;
        self.repeat_timer_ms = 0;
        self.repeating = false;
    }

    pub(crate) fn on_focus_lost(&mut self) {
        self.clear_all();
    }

    pub(crate) fn press_dpad(&mut self, dir: GamepadButtonToken) {
        self.dpad_mask |= dpad_bit(dir);
        self.dpad_last = Some(dir);
    }

    pub(crate) fn release_dpad(&mut self, dir: GamepadButtonToken) {
        self.dpad_mask &= !dpad_bit(dir);
        if self.dpad_last == Some(dir) {
            self.dpad_last = fallback_dpad_from_mask(self.dpad_mask);
        }
    }

    pub(crate) fn current_dir(&self) -> Option<GamepadButtonToken> {
        let dpad = self
            .dpad_last
            .filter(|d| (self.dpad_mask & dpad_bit(*d)) != 0)
            .or_else(|| fallback_dpad_from_mask(self.dpad_mask));
        if dpad.is_some() {
            return dpad;
        }
        let stick_held = self.held_dir.is_some() && self.dpad_mask == 0;
        stick_to_dir(self.stick_x, self.stick_y, stick_held)
    }

    /// Record any currently held direction as suppressed while unfocused so regaining focus
    /// never replays an input that started in the background.
    pub(crate) fn drain_unfocused(&mut self) {
        let cur = self.current_dir();
        self.held_dir = None;
        self.repeat_timer_ms = 0;
        self.repeating = false;
        self.suppressed_dir = cur;
    }

    pub(crate) fn advance(&mut self, dt_ms: u64, out: &mut Vec<GamepadButtonToken>) {
        let cur_dir = self.current_dir();
        if let Some(sup) = self.suppressed_dir {
            if cur_dir == Some(sup) {
                return;
            }
            self.suppressed_dir = None;
        }

        match cur_dir {
            Some(dir) if Some(dir) == self.held_dir => {
                self.repeat_timer_ms = self.repeat_timer_ms.saturating_add(dt_ms);
                let threshold = if self.repeating {
                    REPEAT_INTERVAL_MS
                } else {
                    REPEAT_INITIAL_MS
                };
                if self.repeat_timer_ms >= threshold {
                    self.repeat_timer_ms -= threshold;
                    self.repeating = true;
                    out.push(dir);
                }
            }
            Some(dir) => {
                self.held_dir = Some(dir);
                self.repeat_timer_ms = 0;
                self.repeating = false;
                out.push(dir);
            }
            None => {
                self.held_dir = None;
                self.repeat_timer_ms = 0;
                self.repeating = false;
            }
        }
    }
}

pub struct GamepadManager {
    gilrs: Option<Gilrs>,
    #[cfg(windows)]
    winmm: WinmmPoller,
    dir_state: DirectionalState,
    pub detected_style: GamepadPromptStyle,
    pub connected_name: Option<String>,
}

impl GamepadManager {
    /// Silently initialize gamepad backends; never errors or panics if headless or no device is attached.
    pub fn new() -> Self {
        let gilrs = Gilrs::new().ok();
        let mut mgr = Self {
            gilrs,
            #[cfg(windows)]
            winmm: WinmmPoller::new(),
            dir_state: DirectionalState::default(),
            detected_style: GamepadPromptStyle::Xbox,
            connected_name: None,
        };
        mgr.refresh_connected_info();
        mgr
    }

    /// Clear all held/repeat directional states immediately when the terminal loses focus.
    pub fn on_focus_lost(&mut self) {
        self.dir_state.on_focus_lost();
        #[cfg(windows)]
        self.winmm.on_focus_lost();
    }

    /// Drain pending hardware events while the terminal is unfocused so queued presses never
    /// replay when focus returns, while keeping device connection metadata fresh.
    pub fn drain_while_unfocused(&mut self) {
        #[cfg(windows)]
        let mut xinput_active = false;

        if let Some(ref mut gilrs) = self.gilrs {
            while let Some(ev) = gilrs.next_event() {
                match ev.event {
                    EventType::ButtonPressed(btn, _) => {
                        if let Some(tok) = map_gilrs_button(btn)
                            && is_dpad(tok)
                        {
                            self.dir_state.press_dpad(tok);
                        }
                    }
                    EventType::ButtonReleased(btn, _) => {
                        if let Some(tok) = map_gilrs_button(btn)
                            && is_dpad(tok)
                        {
                            self.dir_state.release_dpad(tok);
                        }
                    }
                    EventType::AxisChanged(Axis::LeftStickX, val, _) => {
                        self.dir_state.stick_x = val;
                    }
                    EventType::AxisChanged(Axis::LeftStickY, val, _) => {
                        self.dir_state.stick_y = val;
                    }
                    EventType::Disconnected => {
                        self.dir_state.clear_all();
                    }
                    _ => {}
                }
            }

            #[cfg(windows)]
            for (_, pad) in gilrs.gamepads() {
                if pad.is_connected() {
                    xinput_active = true;
                    break;
                }
            }

            self.dir_state.drain_unfocused();
        }

        #[cfg(windows)]
        self.winmm.drain_while_unfocused(xinput_active);

        self.refresh_connected_info();
    }

    fn refresh_connected_info(&mut self) {
        self.connected_name = None;
        if let Some(ref gilrs) = self.gilrs {
            for (_, pad) in gilrs.gamepads() {
                if pad.is_connected() {
                    let name = pad.name().to_string();
                    self.detected_style = detect_style_from_gilrs(pad.vendor_id(), &name);
                    self.connected_name = Some(name);
                    return;
                }
            }
        }
        #[cfg(windows)]
        if let Some(style) = self.winmm.detected_style {
            self.detected_style = style;
            self.connected_name = self.winmm.detected_name.clone();
        }
    }

    /// Poll raw logical gamepad buttons pressed or repeated during `dt`.
    pub fn poll_buttons(&mut self, dt: Duration) -> Vec<GamepadButtonToken> {
        let mut buttons = Vec::new();
        let dt_ms = dt.as_millis() as u64;
        #[cfg(windows)]
        let mut xinput_active = false;

        if let Some(ref mut gilrs) = self.gilrs {
            while let Some(ev) = gilrs.next_event() {
                match ev.event {
                    EventType::ButtonPressed(btn, _) => {
                        if let Some(tok) = map_gilrs_button(btn) {
                            if is_dpad(tok) {
                                self.dir_state.press_dpad(tok);
                            } else {
                                buttons.push(tok);
                            }
                        }
                    }
                    EventType::ButtonReleased(btn, _) => {
                        if let Some(tok) = map_gilrs_button(btn)
                            && is_dpad(tok)
                        {
                            self.dir_state.release_dpad(tok);
                        }
                    }
                    EventType::AxisChanged(Axis::LeftStickX, val, _) => {
                        self.dir_state.stick_x = val;
                    }
                    EventType::AxisChanged(Axis::LeftStickY, val, _) => {
                        self.dir_state.stick_y = val;
                    }
                    EventType::Disconnected => {
                        self.dir_state.clear_all();
                    }
                    EventType::Connected => {}
                    _ => {}
                }
            }

            #[cfg(windows)]
            for (_, pad) in gilrs.gamepads() {
                if pad.is_connected() {
                    xinput_active = true;
                    break;
                }
            }

            self.dir_state.advance(dt_ms, &mut buttons);
        }

        #[cfg(windows)]
        {
            let winmm_btns = self.winmm.poll(dt, xinput_active);
            buttons.extend(winmm_btns);
        }

        self.refresh_connected_info();
        buttons
    }
}

fn is_dpad(tok: GamepadButtonToken) -> bool {
    matches!(
        tok,
        GamepadButtonToken::DPadUp
            | GamepadButtonToken::DPadDown
            | GamepadButtonToken::DPadLeft
            | GamepadButtonToken::DPadRight
    )
}

const fn dpad_bit(tok: GamepadButtonToken) -> u8 {
    match tok {
        GamepadButtonToken::DPadUp => DPAD_UP_BIT,
        GamepadButtonToken::DPadDown => DPAD_DOWN_BIT,
        GamepadButtonToken::DPadLeft => DPAD_LEFT_BIT,
        GamepadButtonToken::DPadRight => DPAD_RIGHT_BIT,
        _ => 0,
    }
}

const fn fallback_dpad_from_mask(mask: u8) -> Option<GamepadButtonToken> {
    if mask & DPAD_UP_BIT != 0 {
        Some(GamepadButtonToken::DPadUp)
    } else if mask & DPAD_DOWN_BIT != 0 {
        Some(GamepadButtonToken::DPadDown)
    } else if mask & DPAD_LEFT_BIT != 0 {
        Some(GamepadButtonToken::DPadLeft)
    } else if mask & DPAD_RIGHT_BIT != 0 {
        Some(GamepadButtonToken::DPadRight)
    } else {
        None
    }
}

fn map_gilrs_button(btn: Button) -> Option<GamepadButtonToken> {
    match btn {
        Button::South => Some(GamepadButtonToken::South),
        Button::East => Some(GamepadButtonToken::East),
        Button::West => Some(GamepadButtonToken::West),
        Button::North => Some(GamepadButtonToken::North),
        Button::DPadUp => Some(GamepadButtonToken::DPadUp),
        Button::DPadDown => Some(GamepadButtonToken::DPadDown),
        Button::DPadLeft => Some(GamepadButtonToken::DPadLeft),
        Button::DPadRight => Some(GamepadButtonToken::DPadRight),
        Button::LeftTrigger => Some(GamepadButtonToken::LeftBumper),
        Button::RightTrigger => Some(GamepadButtonToken::RightBumper),
        Button::Start => Some(GamepadButtonToken::Start),
        Button::Select => Some(GamepadButtonToken::Select),
        _ => None,
    }
}

fn stick_to_dir(x: f32, y: f32, already_held: bool) -> Option<GamepadButtonToken> {
    let threshold = if already_held {
        STICK_RELEASE_DEADZONE
    } else {
        STICK_ENGAGE_DEADZONE
    };
    if x.abs() < threshold && y.abs() < threshold {
        return None;
    }
    // In gilrs, +Y is up and -Y is down
    if x.abs() >= y.abs() {
        if x < 0.0 {
            Some(GamepadButtonToken::DPadLeft)
        } else {
            Some(GamepadButtonToken::DPadRight)
        }
    } else if y > 0.0 {
        Some(GamepadButtonToken::DPadUp)
    } else {
        Some(GamepadButtonToken::DPadDown)
    }
}

fn detect_style_from_gilrs(vid: Option<u16>, name: &str) -> GamepadPromptStyle {
    match vid {
        Some(0x054C) => return GamepadPromptStyle::PlayStation,
        Some(0x057E) => return GamepadPromptStyle::Switch,
        Some(0x045E) => return GamepadPromptStyle::Xbox,
        _ => {}
    }
    let lower = name.to_ascii_lowercase();
    if lower.contains("dualshock")
        || lower.contains("dualsense")
        || lower.contains("playstation")
        || lower.contains("ps4")
        || lower.contains("ps5")
    {
        GamepadPromptStyle::PlayStation
    } else if lower.contains("nintendo") || lower.contains("switch") || lower.contains("pro con") {
        GamepadPromptStyle::Switch
    } else {
        GamepadPromptStyle::Xbox
    }
}

/// Pure focus-gating controller for unit-testing terminal FocusLost / FocusGained isolation.
#[cfg(test)]
#[derive(Debug, Default)]
struct FocusGateHarness {
    focused: bool,
    dir: DirectionalState,
    queued_face_buttons: Vec<GamepadButtonToken>,
}

#[cfg(test)]
impl FocusGateHarness {
    fn new() -> Self {
        Self {
            focused: true,
            dir: DirectionalState::default(),
            queued_face_buttons: Vec::new(),
        }
    }

    fn on_focus_lost(&mut self) {
        self.focused = false;
        self.dir.on_focus_lost();
        self.queued_face_buttons.clear();
    }

    fn on_focus_gained(&mut self) {
        self.focused = true;
    }

    fn feed_press(&mut self, tok: GamepadButtonToken) {
        if is_dpad(tok) {
            self.dir.press_dpad(tok);
        } else {
            self.queued_face_buttons.push(tok);
        }
    }

    fn feed_release(&mut self, tok: GamepadButtonToken) {
        if is_dpad(tok) {
            self.dir.release_dpad(tok);
        }
    }

    fn step(&mut self, dt_ms: u64) -> Vec<GamepadButtonToken> {
        if !self.focused {
            self.queued_face_buttons.clear();
            self.dir.drain_unfocused();
            return Vec::new();
        }
        let mut out = std::mem::take(&mut self.queued_face_buttons);
        self.dir.advance(dt_ms, &mut out);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn focus_lost_clears_repeat_and_drains_unfocused_inputs_without_replay() {
        let mut gate = FocusGateHarness::new();

        gate.feed_press(GamepadButtonToken::DPadDown);
        assert_eq!(gate.step(16), vec![GamepadButtonToken::DPadDown]);
        assert_eq!(gate.step(300), vec![GamepadButtonToken::DPadDown]);

        gate.on_focus_lost();
        assert_eq!(gate.dir.held_dir, None);
        assert!(!gate.dir.repeating);

        gate.feed_press(GamepadButtonToken::South);
        gate.feed_press(GamepadButtonToken::DPadUp);
        assert!(
            gate.step(100).is_empty(),
            "unfocused frames must never dispatch gamepad actions"
        );

        gate.on_focus_gained();
        assert!(
            gate.step(33).is_empty(),
            "focus return must not replay unfocused buttons or stuck background direction"
        );

        gate.feed_release(GamepadButtonToken::DPadUp);
        assert!(gate.step(33).is_empty());
        gate.feed_press(GamepadButtonToken::South);
        assert_eq!(gate.step(33), vec![GamepadButtonToken::South]);
    }

    #[test]
    fn multi_direction_dpad_roll_and_stick_hysteresis_behave_cleanly() {
        let mut dir = DirectionalState::default();
        let mut out = Vec::new();

        dir.press_dpad(GamepadButtonToken::DPadUp);
        dir.advance(16, &mut out);
        assert_eq!(out, vec![GamepadButtonToken::DPadUp]);
        out.clear();

        dir.press_dpad(GamepadButtonToken::DPadRight);
        dir.advance(16, &mut out);
        assert_eq!(out, vec![GamepadButtonToken::DPadRight]);
        out.clear();

        dir.release_dpad(GamepadButtonToken::DPadRight);
        dir.advance(16, &mut out);
        assert_eq!(out, vec![GamepadButtonToken::DPadUp]);
        out.clear();

        dir.release_dpad(GamepadButtonToken::DPadUp);
        dir.advance(16, &mut out);
        assert!(out.is_empty());

        // Stick hysteresis: 0.40 (< 0.45) does not engage, 0.50 engages, 0.35 (> 0.30) stays held
        dir.stick_x = 0.40;
        dir.advance(16, &mut out);
        assert!(out.is_empty());

        dir.stick_x = 0.50;
        dir.advance(16, &mut out);
        assert_eq!(out, vec![GamepadButtonToken::DPadRight]);
        out.clear();

        dir.stick_x = 0.35;
        dir.advance(16, &mut out);
        assert!(out.is_empty());
        assert_eq!(dir.held_dir, Some(GamepadButtonToken::DPadRight));

        dir.stick_x = 0.20;
        dir.advance(16, &mut out);
        assert_eq!(dir.held_dir, None);
    }
}
