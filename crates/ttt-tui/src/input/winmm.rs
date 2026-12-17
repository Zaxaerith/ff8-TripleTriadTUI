// SPDX-License-Identifier: GPL-3.0-only
//! Pure-Rust Windows `winmm.dll` multi-protocol gamepad driver (`joyGetNumDevs` /
//! `joyGetDevCapsW` / `joyGetPosEx`) requiring zero external crates and zero Win32 window focus.
//!
//! Directly reads Sony DualShock 4 / DualSense (`VID 0x054C`), Nintendo Switch Pro (`VID 0x057E`),
//! and generic DirectInput/HID controllers while automatically skipping Microsoft/XInput devices
//! already handled by `gilrs` (`xinput` backend) to prevent double-triggering.

use super::{GamepadButtonToken, GamepadPromptStyle};
use std::mem::size_of;
use std::time::Duration;

const JOYERR_NOERROR: u32 = 0;
const JOY_RETURNALL: u32 = 0x0000_00FF;
const JOY_POVCENTERED: u32 = 65535;
const MAXPNAMELEN: usize = 32;
const MAX_JOYSTICKOEMVXDNAME: usize = 260;

const VID_MICROSOFT: u16 = 0x045E;
const VID_SONY: u16 = 0x054C;
const VID_NINTENDO: u16 = 0x057E;

const STICK_ENGAGE_DEADZONE: f32 = 0.45;
const STICK_RELEASE_DEADZONE: f32 = 0.30;
const REPEAT_INITIAL_MS: u64 = 280;
const REPEAT_INTERVAL_MS: u64 = 110;

#[repr(C)]
struct JoyCapsW {
    w_mid: u16,
    w_pid: u16,
    sz_pname: [u16; MAXPNAMELEN],
    w_xmin: u32,
    w_xmax: u32,
    w_ymin: u32,
    w_ymax: u32,
    w_zmin: u32,
    w_zmax: u32,
    w_num_buttons: u32,
    w_period_min: u32,
    w_period_max: u32,
    w_rmin: u32,
    w_rmax: u32,
    w_umin: u32,
    w_umax: u32,
    w_vmin: u32,
    w_vmax: u32,
    w_caps: u32,
    w_max_axes: u32,
    w_num_axes: u32,
    w_max_buttons: u32,
    sz_reg_key: [u16; MAXPNAMELEN],
    sz_oem_vxd: [u16; MAX_JOYSTICKOEMVXDNAME],
}

#[repr(C)]
struct JoyInfoEx {
    dw_size: u32,
    dw_flags: u32,
    dw_xpos: u32,
    dw_ypos: u32,
    dw_zpos: u32,
    dw_rpos: u32,
    dw_upos: u32,
    dw_vpos: u32,
    dw_buttons: u32,
    dw_button_number: u32,
    dw_pov: u32,
    dw_reserved1: u32,
    dw_reserved2: u32,
}

#[link(name = "winmm")]
unsafe extern "system" {
    fn joyGetNumDevs() -> u32;
    fn joyGetDevCapsW(u_joy_id: usize, pjc: *mut JoyCapsW, cbjc: u32) -> u32;
    fn joyGetPosEx(u_joy_id: u32, pji: *mut JoyInfoEx) -> u32;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DeviceLayout {
    PlayStation,
    Switch,
    GenericHid,
}

#[derive(Debug, Clone, Default)]
struct SlotState {
    prev_buttons: u32,
    held_dir: Option<GamepadButtonToken>,
    suppressed_dir: Option<GamepadButtonToken>,
    repeat_timer_ms: u64,
    repeating: bool,
}

pub struct WinmmPoller {
    slots: Vec<SlotState>,
    pub detected_style: Option<GamepadPromptStyle>,
    pub detected_name: Option<String>,
}

impl WinmmPoller {
    pub fn new() -> Self {
        let count = unsafe { joyGetNumDevs() }.min(16) as usize;
        Self {
            slots: vec![SlotState::default(); count],
            detected_style: None,
            detected_name: None,
        }
    }

    /// Clear all held/repeat directional states when the terminal loses focus.
    pub fn on_focus_lost(&mut self) {
        for slot in &mut self.slots {
            slot.held_dir = None;
            slot.suppressed_dir = None;
            slot.repeat_timer_ms = 0;
            slot.repeating = false;
        }
    }

    /// Snapshot hardware button & directional states while unfocused without emitting any events,
    /// so presses made in another window never replay when focus returns.
    pub fn drain_while_unfocused(&mut self, xinput_active: bool) {
        self.detected_style = None;
        self.detected_name = None;

        for id in 0..self.slots.len() {
            let mut caps: JoyCapsW = unsafe { std::mem::zeroed() };
            let cap_res = unsafe { joyGetDevCapsW(id, &mut caps, size_of::<JoyCapsW>() as u32) };
            if cap_res != JOYERR_NOERROR {
                self.slots[id] = SlotState::default();
                continue;
            }

            let name = decode_utf16_z(&caps.sz_pname);
            if is_xinput_device(caps.w_mid, &name, xinput_active) {
                self.slots[id] = SlotState::default();
                continue;
            }

            let mut info: JoyInfoEx = unsafe { std::mem::zeroed() };
            info.dw_size = size_of::<JoyInfoEx>() as u32;
            info.dw_flags = JOY_RETURNALL;
            let pos_res = unsafe { joyGetPosEx(id as u32, &mut info) };
            if pos_res != JOYERR_NOERROR {
                self.slots[id] = SlotState::default();
                continue;
            }

            let layout = classify_layout(caps.w_mid, &name);
            if self.detected_style.is_none() {
                self.detected_style = Some(match layout {
                    DeviceLayout::PlayStation => GamepadPromptStyle::PlayStation,
                    DeviceLayout::Switch => GamepadPromptStyle::Switch,
                    DeviceLayout::GenericHid => GamepadPromptStyle::Xbox,
                });
                self.detected_name = Some(if name.is_empty() {
                    format!("HID {:04X}:{:04X}", caps.w_mid, caps.w_pid)
                } else {
                    name
                });
            }

            let cur_dir = decode_direction(
                info.dw_pov,
                info.dw_xpos,
                info.dw_ypos,
                caps.w_xmin,
                caps.w_xmax,
                caps.w_ymin,
                caps.w_ymax,
                false,
            );
            let slot = &mut self.slots[id];
            slot.prev_buttons = info.dw_buttons;
            slot.held_dir = None;
            slot.suppressed_dir = cur_dir;
            slot.repeat_timer_ms = 0;
            slot.repeating = false;
        }
    }

    /// Poll all non-XInput Windows multimedia joysticks/gamepads and return newly pressed
    /// (plus held-repeat directional) `GamepadButtonToken` events.
    pub fn poll(&mut self, dt: Duration, xinput_active: bool) -> Vec<GamepadButtonToken> {
        let mut out = Vec::new();
        let dt_ms = dt.as_millis() as u64;
        self.detected_style = None;
        self.detected_name = None;

        for id in 0..self.slots.len() {
            let mut caps: JoyCapsW = unsafe { std::mem::zeroed() };
            let cap_res = unsafe { joyGetDevCapsW(id, &mut caps, size_of::<JoyCapsW>() as u32) };
            if cap_res != JOYERR_NOERROR {
                self.slots[id] = SlotState::default();
                continue;
            }

            let name = decode_utf16_z(&caps.sz_pname);
            if is_xinput_device(caps.w_mid, &name, xinput_active) {
                self.slots[id] = SlotState::default();
                continue;
            }

            let mut info: JoyInfoEx = unsafe { std::mem::zeroed() };
            info.dw_size = size_of::<JoyInfoEx>() as u32;
            info.dw_flags = JOY_RETURNALL;
            let pos_res = unsafe { joyGetPosEx(id as u32, &mut info) };
            if pos_res != JOYERR_NOERROR {
                self.slots[id] = SlotState::default();
                continue;
            }

            let layout = classify_layout(caps.w_mid, &name);
            if self.detected_style.is_none() {
                self.detected_style = Some(match layout {
                    DeviceLayout::PlayStation => GamepadPromptStyle::PlayStation,
                    DeviceLayout::Switch => GamepadPromptStyle::Switch,
                    DeviceLayout::GenericHid => GamepadPromptStyle::Xbox,
                });
                self.detected_name = Some(if name.is_empty() {
                    format!("HID {:04X}:{:04X}", caps.w_mid, caps.w_pid)
                } else {
                    name
                });
            }

            let slot = &mut self.slots[id];
            let newly_pressed = info.dw_buttons & !slot.prev_buttons;
            slot.prev_buttons = info.dw_buttons;

            if newly_pressed != 0 {
                collect_mapped_buttons(newly_pressed, layout, &mut out);
            }

            let cur_dir = decode_direction(
                info.dw_pov,
                info.dw_xpos,
                info.dw_ypos,
                caps.w_xmin,
                caps.w_xmax,
                caps.w_ymin,
                caps.w_ymax,
                slot.held_dir.is_some(),
            );

            if let Some(sup) = slot.suppressed_dir {
                if cur_dir == Some(sup) {
                    continue;
                }
                slot.suppressed_dir = None;
            }

            match cur_dir {
                Some(dir) if Some(dir) == slot.held_dir => {
                    slot.repeat_timer_ms = slot.repeat_timer_ms.saturating_add(dt_ms);
                    let threshold = if slot.repeating {
                        REPEAT_INTERVAL_MS
                    } else {
                        REPEAT_INITIAL_MS
                    };
                    if slot.repeat_timer_ms >= threshold {
                        slot.repeat_timer_ms -= threshold;
                        slot.repeating = true;
                        out.push(dir);
                    }
                }
                Some(dir) => {
                    slot.held_dir = Some(dir);
                    slot.repeat_timer_ms = 0;
                    slot.repeating = false;
                    out.push(dir);
                }
                None => {
                    slot.held_dir = None;
                    slot.repeat_timer_ms = 0;
                    slot.repeating = false;
                }
            }
        }

        out
    }
}

fn decode_utf16_z(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len]).trim().to_string()
}

fn is_xinput_device(vid: u16, name: &str, xinput_active: bool) -> bool {
    if vid == VID_MICROSOFT {
        return true;
    }
    let lower = name.to_ascii_lowercase();
    if lower.contains("xbox") || lower.contains("xinput") {
        return true;
    }
    if xinput_active && lower.contains("microsoft pc-joystick") {
        return true;
    }
    false
}

fn classify_layout(vid: u16, name: &str) -> DeviceLayout {
    if vid == VID_SONY {
        return DeviceLayout::PlayStation;
    }
    if vid == VID_NINTENDO {
        return DeviceLayout::Switch;
    }
    let lower = name.to_ascii_lowercase();
    if lower.contains("dualshock")
        || lower.contains("dualsense")
        || lower.contains("playstation")
        || lower.contains("wireless controller")
    {
        return DeviceLayout::PlayStation;
    }
    if lower.contains("pro controller") || lower.contains("nintendo") || lower.contains("switch") {
        return DeviceLayout::Switch;
    }
    DeviceLayout::GenericHid
}

fn collect_mapped_buttons(mask: u32, layout: DeviceLayout, out: &mut Vec<GamepadButtonToken>) {
    match layout {
        DeviceLayout::PlayStation | DeviceLayout::Switch => {
            if mask & (1 << 1) != 0 {
                out.push(GamepadButtonToken::South);
            }
            if mask & (1 << 2) != 0 {
                out.push(GamepadButtonToken::East);
            }
            if mask & (1 << 0) != 0 {
                out.push(GamepadButtonToken::West);
            }
            if mask & (1 << 3) != 0 {
                out.push(GamepadButtonToken::North);
            }
            if mask & (1 << 4) != 0 {
                out.push(GamepadButtonToken::LeftBumper);
            }
            if mask & (1 << 5) != 0 {
                out.push(GamepadButtonToken::RightBumper);
            }
            if mask & (1 << 8) != 0 {
                out.push(GamepadButtonToken::Select);
            }
            if mask & (1 << 9) != 0 {
                out.push(GamepadButtonToken::Start);
            }
        }
        DeviceLayout::GenericHid => {
            if mask & (1 << 0) != 0 {
                out.push(GamepadButtonToken::South);
            }
            if mask & (1 << 1) != 0 {
                out.push(GamepadButtonToken::East);
            }
            if mask & (1 << 2) != 0 {
                out.push(GamepadButtonToken::West);
            }
            if mask & (1 << 3) != 0 {
                out.push(GamepadButtonToken::North);
            }
            if mask & (1 << 4) != 0 {
                out.push(GamepadButtonToken::LeftBumper);
            }
            if mask & (1 << 5) != 0 {
                out.push(GamepadButtonToken::RightBumper);
            }
            if mask & ((1 << 6) | (1 << 8)) != 0 {
                out.push(GamepadButtonToken::Select);
            }
            if mask & ((1 << 7) | (1 << 9)) != 0 {
                out.push(GamepadButtonToken::Start);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn decode_direction(
    pov: u32,
    xpos: u32,
    ypos: u32,
    xmin: u32,
    xmax: u32,
    ymin: u32,
    ymax: u32,
    already_held: bool,
) -> Option<GamepadButtonToken> {
    if pov != JOY_POVCENTERED && pov < 36000 {
        return match pov {
            0..=4500 | 31500..=35999 => Some(GamepadButtonToken::DPadUp),
            4501..=13500 => Some(GamepadButtonToken::DPadRight),
            13501..=22500 => Some(GamepadButtonToken::DPadDown),
            _ => Some(GamepadButtonToken::DPadLeft),
        };
    }

    let nx = normalize_axis(xpos, xmin, xmax);
    let ny = normalize_axis(ypos, ymin, ymax);
    let threshold = if already_held {
        STICK_RELEASE_DEADZONE
    } else {
        STICK_ENGAGE_DEADZONE
    };
    if nx.abs() < threshold && ny.abs() < threshold {
        return None;
    }
    if nx.abs() >= ny.abs() {
        if nx < 0.0 {
            Some(GamepadButtonToken::DPadLeft)
        } else {
            Some(GamepadButtonToken::DPadRight)
        }
    } else if ny < 0.0 {
        Some(GamepadButtonToken::DPadUp)
    } else {
        Some(GamepadButtonToken::DPadDown)
    }
}

fn normalize_axis(val: u32, min: u32, max: u32) -> f32 {
    if max <= min {
        return 0.0;
    }
    let span = (max - min) as f32;
    let clamped = val.clamp(min, max);
    ((clamped - min) as f32 / span) * 2.0 - 1.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn winmm_struct_sizes_match_win32_abi() {
        assert_eq!(size_of::<JoyCapsW>(), 728);
        assert_eq!(size_of::<JoyInfoEx>(), 52);
    }

    #[test]
    fn winmm_vid_classification_and_deduplication() {
        assert!(is_xinput_device(VID_MICROSOFT, "Xbox Controller", false));
        assert!(is_xinput_device(0x2DC8, "8BitDo XInput", false));
        assert!(!is_xinput_device(VID_SONY, "Wireless Controller", true));
        assert!(!is_xinput_device(VID_NINTENDO, "Pro Controller", true));

        assert_eq!(
            classify_layout(VID_SONY, "Wireless Controller"),
            DeviceLayout::PlayStation
        );
        assert_eq!(
            classify_layout(VID_NINTENDO, "Pro Controller"),
            DeviceLayout::Switch
        );
    }
}
