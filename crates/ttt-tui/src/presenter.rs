// SPDX-License-Identifier: GPL-3.0-only
//! Frame-driven non-blocking match animation state machine (`MatchPresenter`).
//!
//! Zero `thread::sleep`: every beat advances deterministically via `tick(dt, speed)`
//! supporting `AnimSpeed::{Normal, Fast, Instant}` and instant fast-forward (`skip_current`).
//!
//! Sequence covered:
//! 1. `CoinToss` (opening pointer spin -> announces first mover)
//! 2. `SuddenDeathSwap` (tie-breaker element re-roll & first-mover inversion)
//! 3. `CardSlideIn` (newly placed card highlight + elemental `+1`/`-1` pop)
//! 4. `SpecialBanner` (`SAME!` / `PLUS!` metallic center banner, Same takes precedence)
//! 5. `FlipWave(wave_idx)` (wave 0 = `initial_flips`, wave 1+ = `combo_waves`, directional
//!    horizontal/vertical squeeze via `FlipEvent::is_horizontal()` switching color at midpoint)
//! 6. `MatchFinish` (`YOU WIN` / `YOU LOSE` / `DRAW` banner -> transitions to Trade screen).

use crate::input::AnimSpeed;
use crate::theme::ThemePalette;
use crate::widgets::tr4;
use ratatui::style::Color;
use std::time::Duration;
use ttt_core::{
    CaptureCause, CellIdx, FlipEvent, Locale, MatchOutcome, MoveResolution, Owner, SpecialBanner,
};

const COIN_TOSS_MS: u64 = 380;
const SUDDEN_DEATH_MS: u64 = 520;
const CARD_SLIDE_MS: u64 = 180;
const SPECIAL_BANNER_MS: u64 = 380;
const FLIP_WAVE_MS: u64 = 240;
const MATCH_FINISH_MS: u64 = 480;

/// Axis along which a card visually squeezes while flipping.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlipAxis {
    Horizontal,
    Vertical,
}

/// Active per-cell flip animation state consumed by `widgets/board.rs`.
#[derive(Debug, Clone, Copy, PartialEq)]
#[allow(dead_code)]
pub struct FlipVisual {
    pub axis: FlipAxis,
    /// `0.0` at full width/height, `1.0` at peak squeeze (midpoint), returning to `0.0`.
    pub squeeze: f32,
    pub past_midpoint: bool,
    pub cause: CaptureCause,
}

/// Visual highlight applied to a board cell during presentation beats.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CellHighlight {
    Placed,
    SpecialFlash,
    Flipping,
}

/// Centered metallic FFVIII banner rendered over the board.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BannerSpec {
    pub title: String,
    pub subtitle: String,
    pub accent: Color,
}

/// Callback command emitted when a presentation phase completes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PresenterCommand {
    CoinTossFinished,
    MovePresentationFinished,
    SuddenDeathReady,
    MatchFinishReady,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PresentationPhase {
    Idle,
    CoinToss {
        first_turn: Owner,
        elapsed_ms: u64,
        duration_ms: u64,
    },
    SuddenDeathSwap {
        next_round: u8,
        next_first: Owner,
        remaining_ms: u64,
    },
    CardSlideIn {
        resolution: Box<MoveResolution>,
        remaining_ms: u64,
        duration_ms: u64,
    },
    SpecialBanner {
        banner: SpecialBanner,
        resolution: Box<MoveResolution>,
        remaining_ms: u64,
    },
    FlipWave {
        wave_index: usize,
        waves: Vec<Vec<FlipEvent>>,
        resolution: Box<MoveResolution>,
        elapsed_ms: u64,
        duration_ms: u64,
    },
    MatchFinish {
        outcome: MatchOutcome,
        score_player: u8,
        score_opponent: u8,
        remaining_ms: u64,
    },
}

#[derive(Debug, Clone)]
pub struct MatchPresenter {
    pub phase: PresentationPhase,
}

impl Default for MatchPresenter {
    fn default() -> Self {
        Self::new()
    }
}

impl MatchPresenter {
    pub const fn new() -> Self {
        Self {
            phase: PresentationPhase::Idle,
        }
    }

    pub fn reset(&mut self) {
        self.phase = PresentationPhase::Idle;
    }

    pub fn is_blocking(&self) -> bool {
        !matches!(self.phase, PresentationPhase::Idle)
    }

    pub fn start_coin_toss(&mut self, first_turn: Owner, speed: AnimSpeed) {
        let duration_ms = speed.scale_ms(COIN_TOSS_MS);
        self.phase = PresentationPhase::CoinToss {
            first_turn,
            elapsed_ms: 0,
            duration_ms,
        };
    }

    pub fn start_sudden_death_swap(&mut self, next_round: u8, next_first: Owner, speed: AnimSpeed) {
        self.phase = PresentationPhase::SuddenDeathSwap {
            next_round,
            next_first,
            remaining_ms: speed.scale_ms(SUDDEN_DEATH_MS),
        };
    }

    pub fn start_move_resolution(&mut self, resolution: MoveResolution, speed: AnimSpeed) {
        let duration_ms = speed.scale_ms(CARD_SLIDE_MS);
        self.phase = PresentationPhase::CardSlideIn {
            resolution: Box::new(resolution),
            remaining_ms: duration_ms,
            duration_ms,
        };
    }

    pub fn start_match_finish(
        &mut self,
        outcome: MatchOutcome,
        score_player: u8,
        score_opponent: u8,
        speed: AnimSpeed,
    ) {
        self.phase = PresentationPhase::MatchFinish {
            outcome,
            score_player,
            score_opponent,
            remaining_ms: speed.scale_ms(MATCH_FINISH_MS),
        };
    }

    /// Advance the active animation phase by `dt`. Returns a `PresenterCommand` when a beat
    /// finishes and hands control back to `App`.
    pub fn tick(&mut self, dt: Duration, speed: AnimSpeed) -> Option<PresenterCommand> {
        let dt_ms = dt.as_millis() as u64;
        let phase = std::mem::replace(&mut self.phase, PresentationPhase::Idle);

        match phase {
            PresentationPhase::Idle => None,
            PresentationPhase::CoinToss {
                first_turn,
                elapsed_ms,
                duration_ms,
            } => {
                let next_elapsed = elapsed_ms.saturating_add(dt_ms);
                if next_elapsed >= duration_ms {
                    Some(PresenterCommand::CoinTossFinished)
                } else {
                    self.phase = PresentationPhase::CoinToss {
                        first_turn,
                        elapsed_ms: next_elapsed,
                        duration_ms,
                    };
                    None
                }
            }
            PresentationPhase::SuddenDeathSwap {
                next_round,
                next_first,
                remaining_ms,
            } => {
                if dt_ms >= remaining_ms {
                    Some(PresenterCommand::SuddenDeathReady)
                } else {
                    self.phase = PresentationPhase::SuddenDeathSwap {
                        next_round,
                        next_first,
                        remaining_ms: remaining_ms - dt_ms,
                    };
                    None
                }
            }
            PresentationPhase::CardSlideIn {
                resolution,
                remaining_ms,
                duration_ms,
            } => {
                if dt_ms >= remaining_ms {
                    if let Some(banner) = resolution.banner() {
                        self.phase = PresentationPhase::SpecialBanner {
                            banner,
                            resolution,
                            remaining_ms: speed.scale_ms(SPECIAL_BANNER_MS),
                        };
                        None
                    } else {
                        self.enter_flip_waves_or_finish(resolution, speed)
                    }
                } else {
                    self.phase = PresentationPhase::CardSlideIn {
                        resolution,
                        remaining_ms: remaining_ms - dt_ms,
                        duration_ms,
                    };
                    None
                }
            }
            PresentationPhase::SpecialBanner {
                banner,
                resolution,
                remaining_ms,
            } => {
                if dt_ms >= remaining_ms {
                    self.enter_flip_waves_or_finish(resolution, speed)
                } else {
                    self.phase = PresentationPhase::SpecialBanner {
                        banner,
                        resolution,
                        remaining_ms: remaining_ms - dt_ms,
                    };
                    None
                }
            }
            PresentationPhase::FlipWave {
                wave_index,
                waves,
                resolution,
                elapsed_ms,
                duration_ms,
            } => {
                let next_elapsed = elapsed_ms.saturating_add(dt_ms);
                if next_elapsed >= duration_ms {
                    if wave_index + 1 < waves.len() {
                        let next_dur = speed.scale_ms(FLIP_WAVE_MS);
                        self.phase = PresentationPhase::FlipWave {
                            wave_index: wave_index + 1,
                            waves,
                            resolution,
                            elapsed_ms: 0,
                            duration_ms: next_dur,
                        };
                        None
                    } else {
                        Some(PresenterCommand::MovePresentationFinished)
                    }
                } else {
                    self.phase = PresentationPhase::FlipWave {
                        wave_index,
                        waves,
                        resolution,
                        elapsed_ms: next_elapsed,
                        duration_ms,
                    };
                    None
                }
            }
            PresentationPhase::MatchFinish {
                outcome,
                score_player,
                score_opponent,
                remaining_ms,
            } => {
                if dt_ms >= remaining_ms {
                    Some(PresenterCommand::MatchFinishReady)
                } else {
                    self.phase = PresentationPhase::MatchFinish {
                        outcome,
                        score_player,
                        score_opponent,
                        remaining_ms: remaining_ms - dt_ms,
                    };
                    None
                }
            }
        }
    }

    fn enter_flip_waves_or_finish(
        &mut self,
        resolution: Box<MoveResolution>,
        speed: AnimSpeed,
    ) -> Option<PresenterCommand> {
        let mut waves: Vec<Vec<FlipEvent>> = Vec::new();
        if !resolution.initial_flips.is_empty() {
            waves.push(resolution.initial_flips.clone());
        }
        for combo in &resolution.combo_waves {
            if !combo.is_empty() {
                waves.push(combo.clone());
            }
        }
        if waves.is_empty() {
            Some(PresenterCommand::MovePresentationFinished)
        } else {
            let duration_ms = speed.scale_ms(FLIP_WAVE_MS);
            self.phase = PresentationPhase::FlipWave {
                wave_index: 0,
                waves,
                resolution,
                elapsed_ms: 0,
                duration_ms,
            };
            None
        }
    }

    /// Fast-forward the active animation cleanly (e.g. when player presses Confirm/Space).
    pub fn skip_current(&mut self) -> Option<PresenterCommand> {
        let phase = std::mem::replace(&mut self.phase, PresentationPhase::Idle);
        match phase {
            PresentationPhase::Idle => None,
            PresentationPhase::CoinToss { .. } => Some(PresenterCommand::CoinTossFinished),
            PresentationPhase::SuddenDeathSwap { .. } => Some(PresenterCommand::SuddenDeathReady),
            PresentationPhase::CardSlideIn { .. }
            | PresentationPhase::SpecialBanner { .. }
            | PresentationPhase::FlipWave { .. } => {
                Some(PresenterCommand::MovePresentationFinished)
            }
            PresentationPhase::MatchFinish { .. } => Some(PresenterCommand::MatchFinishReady),
        }
    }

    /// Return the owner color that `cell` should visually display right now.
    /// Cards scheduled to flip in the current move keep their pre-flip color until their wave's
    /// midpoint, producing authentic sequential PS1 flip waves!
    pub fn visual_owner(&self, cell: CellIdx, authoritative_owner: Owner) -> Owner {
        match &self.phase {
            PresentationPhase::CardSlideIn { resolution, .. }
            | PresentationPhase::SpecialBanner { resolution, .. } => {
                if resolution.initial_flips.iter().any(|ev| ev.cell == cell)
                    || resolution
                        .combo_waves
                        .iter()
                        .any(|w| w.iter().any(|ev| ev.cell == cell))
                {
                    authoritative_owner.flip()
                } else {
                    authoritative_owner
                }
            }
            PresentationPhase::FlipWave {
                wave_index,
                waves,
                elapsed_ms,
                duration_ms,
                ..
            } => {
                // Any cell in a strictly future wave has not flipped yet
                for future_wave in waves.iter().skip(wave_index + 1) {
                    if future_wave.iter().any(|ev| ev.cell == cell) {
                        return authoritative_owner.flip();
                    }
                }
                // Any cell in the current wave flips right at midpoint
                if let Some(cur) = waves.get(*wave_index)
                    && cur.iter().any(|ev| ev.cell == cell)
                    && *duration_ms > 0
                    && elapsed_ms.saturating_mul(2) < *duration_ms
                {
                    return authoritative_owner.flip();
                }
                authoritative_owner
            }
            _ => authoritative_owner,
        }
    }

    /// Query active squeeze animation for `cell` during a `FlipWave`.
    pub fn cell_flip_visual(&self, cell: CellIdx) -> Option<FlipVisual> {
        let PresentationPhase::FlipWave {
            wave_index,
            waves,
            elapsed_ms,
            duration_ms,
            ..
        } = &self.phase
        else {
            return None;
        };
        let ev = waves.get(*wave_index)?.iter().find(|ev| ev.cell == cell)?;
        let progress = if *duration_ms == 0 {
            1.0
        } else {
            (*elapsed_ms as f32 / *duration_ms as f32).clamp(0.0, 1.0)
        };
        let squeeze = 1.0 - (progress * 2.0 - 1.0).abs();
        Some(FlipVisual {
            axis: if ev.is_horizontal() {
                FlipAxis::Horizontal
            } else {
                FlipAxis::Vertical
            },
            squeeze,
            past_midpoint: progress >= 0.5,
            cause: ev.cause,
        })
    }

    /// Query optional visual border highlight for `cell`.
    pub fn cell_highlight(&self, cell: CellIdx) -> Option<CellHighlight> {
        match &self.phase {
            PresentationPhase::CardSlideIn { resolution, .. } => {
                (resolution.cell == cell).then_some(CellHighlight::Placed)
            }
            PresentationPhase::SpecialBanner { resolution, .. } => {
                if resolution.cell == cell
                    || resolution.initial_flips.iter().any(|ev| ev.cell == cell)
                {
                    Some(CellHighlight::SpecialFlash)
                } else {
                    None
                }
            }
            PresentationPhase::FlipWave {
                wave_index, waves, ..
            } => waves.get(*wave_index).and_then(|w| {
                w.iter()
                    .any(|ev| ev.cell == cell)
                    .then_some(CellHighlight::Flipping)
            }),
            _ => None,
        }
    }

    /// Return the active centered banner overlay (if any) for the current frame.
    pub fn active_banner(&self, locale: Locale, theme: &ThemePalette) -> Option<BannerSpec> {
        match &self.phase {
            PresentationPhase::Idle | PresentationPhase::CardSlideIn { .. } => None,
            PresentationPhase::CoinToss {
                first_turn,
                elapsed_ms,
                duration_ms,
            } => {
                let locked = *duration_ms == 0 || *elapsed_ms * 3 >= *duration_ms * 2;
                let shown_side = if locked {
                    *first_turn
                } else if (*elapsed_ms / 65).is_multiple_of(2) {
                    Owner::Player
                } else {
                    Owner::Opponent
                };
                let pointer = match shown_side {
                    Owner::Player => "──▶  BLUE (PLAYER)",
                    Owner::Opponent => "RED (OPPONENT)  ◀──",
                };
                let title = if locked {
                    match shown_side {
                        Owner::Player => tr4(
                            locale,
                            "先手确定 · 蓝方先行",
                            "先手確定 · 藍方先行",
                            "FIRST TURN · BLUE",
                            "先攻決定 · 青 (プレイヤー)",
                        ),
                        Owner::Opponent => tr4(
                            locale,
                            "先手确定 · 红方先行",
                            "先手確定 · 紅方先行",
                            "FIRST TURN · RED",
                            "先攻決定 · 赤 (相手)",
                        ),
                    }
                    .to_string()
                } else {
                    tr4(
                        locale,
                        "决定先手中...",
                        "決定先手中...",
                        "COIN TOSS...",
                        "先攻抽選中...",
                    )
                    .to_string()
                };
                Some(BannerSpec {
                    title,
                    subtitle: pointer.to_string(),
                    accent: match shown_side {
                        Owner::Player => theme.player_blue,
                        Owner::Opponent => theme.opponent_red,
                    },
                })
            }
            PresentationPhase::SuddenDeathSwap {
                next_round,
                next_first,
                ..
            } => {
                let who = match next_first {
                    Owner::Player => tr4(
                        locale,
                        "蓝方先手",
                        "藍方先手",
                        "Blue goes first",
                        "青が先攻",
                    ),
                    Owner::Opponent => {
                        tr4(locale, "红方先手", "紅方先手", "Red goes first", "赤が先攻")
                    }
                };
                Some(BannerSpec {
                    title: format!(
                        "★ {} · R{next_round} ★",
                        crate::data::rule_flag_label(ttt_core::RuleFlags::SUDDEN_DEATH, locale)
                    ),
                    subtitle: format!(
                        "{} · {who}",
                        tr4(
                            locale,
                            "5-5 平局加赛，元素重置",
                            "5-5 平局加賽，元素重置",
                            "5-5 Draw! Elements re-rolled",
                            "5-5 引き分け・属性再配置",
                        )
                    ),
                    accent: theme.warning,
                })
            }
            PresentationPhase::SpecialBanner {
                banner, resolution, ..
            } => {
                let rule = match banner {
                    SpecialBanner::Same if resolution.same_wall_used => {
                        ttt_core::RuleFlags::SAME_WALL
                    }
                    SpecialBanner::Same => ttt_core::RuleFlags::SAME,
                    SpecialBanner::Plus => ttt_core::RuleFlags::PLUS,
                };
                let title = format!("★ {}! ★", crate::data::rule_flag_label(rule, locale));
                let sub = if !resolution.combo_waves.is_empty() {
                    format!(
                        "{} + COMBO!",
                        tr4(
                            locale,
                            "触发特殊规则捕获",
                            "觸發特殊規則捕獲",
                            "Special Capture",
                            "特殊ルール発動",
                        )
                    )
                } else {
                    tr4(
                        locale,
                        "触发特殊规则捕获",
                        "觸發特殊規則捕獲",
                        "Special Capture",
                        "特殊ルール発動",
                    )
                    .to_string()
                };
                Some(BannerSpec {
                    title,
                    subtitle: sub,
                    accent: theme.accent,
                })
            }
            PresentationPhase::FlipWave {
                wave_index, waves, ..
            } => {
                if *wave_index == 0 {
                    return None;
                }
                let count = waves.get(*wave_index).map(Vec::len).unwrap_or(0);
                Some(BannerSpec {
                    title: format!("★  C O M B O !  (×{count})  ★"),
                    subtitle: format!(
                        "{} #{wave_index}",
                        tr4(locale, "连锁波次", "連鎖波次", "Chain Wave", "コンボ連鎖")
                    ),
                    accent: theme.warning,
                })
            }
            PresentationPhase::MatchFinish {
                outcome,
                score_player,
                score_opponent,
                ..
            } => {
                let (title, accent) = match outcome {
                    MatchOutcome::Win(Owner::Player) => (
                        tr4(
                            locale,
                            "★  Y O U   W I N  ·  蓝方胜利  ★",
                            "★  Y O U   W I N  ·  藍方勝利  ★",
                            "★  Y O U   W I N !  ★",
                            "★  Y O U   W I N !  ★",
                        ),
                        theme.player_blue,
                    ),
                    MatchOutcome::Win(Owner::Opponent) => (
                        tr4(
                            locale,
                            "◆  Y O U   L O S E  ·  红方获胜  ◆",
                            "◆  Y O U   L O S E  ·  紅方獲勝  ◆",
                            "◆  Y O U   L O S E  ◆",
                            "◆  Y O U   L O S E  ◆",
                        ),
                        theme.opponent_red,
                    ),
                    MatchOutcome::Draw => (
                        tr4(
                            locale,
                            "─  D R A W  ·  平局  ─",
                            "─  D R A W  ·  平局  ─",
                            "─  D R A W  ─",
                            "─  D R A W  ·  引き分け  ─",
                        ),
                        theme.accent,
                    ),
                };
                Some(BannerSpec {
                    title: title.to_string(),
                    subtitle: format!("RED {score_opponent}  :  {score_player} BLUE"),
                    accent,
                })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::ThemeId;
    use ttt_core::Dir;

    fn sample_same_combo_resolution() -> MoveResolution {
        MoveResolution {
            actor: Owner::Player,
            card_id: 109,
            cell: 4,
            element_mod: 1,
            triggered_same: true,
            triggered_plus: true, // Same must override Plus!
            same_wall_used: false,
            initial_flips: vec![FlipEvent {
                cell: 3,
                from_dir: Dir::Right.as_u8(),
                cause: CaptureCause::Same,
            }],
            combo_waves: vec![vec![FlipEvent {
                cell: 0,
                from_dir: Dir::Down.as_u8(),
                cause: CaptureCause::Combo { wave: 1 },
            }]],
            score_player: 7,
            score_opponent: 3,
            round_outcome: None,
        }
    }

    #[test]
    fn presenter_advances_slide_special_banner_and_sequential_directional_flip_waves() {
        let mut p = MatchPresenter::new();
        let theme = ThemeId::FF8Classic.palette();
        let res = sample_same_combo_resolution();
        p.start_move_resolution(res, AnimSpeed::Normal);

        // During CardSlideIn, neither cell 3 nor cell 0 has visually flipped yet
        assert_eq!(p.visual_owner(3, Owner::Player), Owner::Opponent);
        assert_eq!(p.visual_owner(0, Owner::Player), Owner::Opponent);

        // Finish CardSlideIn -> enters SpecialBanner with Same precedence over Plus
        assert_eq!(p.tick(Duration::from_millis(200), AnimSpeed::Normal), None);
        assert!(matches!(
            p.phase,
            PresentationPhase::SpecialBanner {
                banner: SpecialBanner::Same,
                ..
            }
        ));
        let banner = p.active_banner(Locale::En, &theme).unwrap();
        assert!(banner.title.contains("Same"));

        // Finish SpecialBanner -> enters FlipWave 0 (cell 3 horizontal flip)
        assert_eq!(p.tick(Duration::from_millis(400), AnimSpeed::Normal), None);
        assert!(matches!(
            p.phase,
            PresentationPhase::FlipWave { wave_index: 0, .. }
        ));

        // Before midpoint of wave 0: cell 3 still pre-flip color, horizontal axis, cell 0 still pre-flip
        assert_eq!(p.tick(Duration::from_millis(60), AnimSpeed::Normal), None);
        assert_eq!(p.visual_owner(3, Owner::Player), Owner::Opponent);
        assert_eq!(p.visual_owner(0, Owner::Player), Owner::Opponent);
        let vis3 = p.cell_flip_visual(3).unwrap();
        assert_eq!(vis3.axis, FlipAxis::Horizontal);
        assert!(!vis3.past_midpoint);

        // Past midpoint of wave 0: cell 3 switches to Player, cell 0 STILL pre-flip!
        assert_eq!(p.tick(Duration::from_millis(100), AnimSpeed::Normal), None);
        assert_eq!(p.visual_owner(3, Owner::Player), Owner::Player);
        assert_eq!(p.visual_owner(0, Owner::Player), Owner::Opponent);

        // Finish wave 0 -> enters Combo wave 1 (cell 0 vertical flip + COMBO banner)
        assert_eq!(p.tick(Duration::from_millis(100), AnimSpeed::Normal), None);
        assert!(matches!(
            p.phase,
            PresentationPhase::FlipWave { wave_index: 1, .. }
        ));
        let combo_banner = p.active_banner(Locale::En, &theme).unwrap();
        assert!(combo_banner.title.contains("C O M B O"));
        let vis0 = p.cell_flip_visual(0).unwrap();
        assert_eq!(vis0.axis, FlipAxis::Vertical);

        // Finish wave 1 -> emits MovePresentationFinished and returns to Idle
        assert_eq!(
            p.tick(Duration::from_millis(300), AnimSpeed::Normal),
            Some(PresenterCommand::MovePresentationFinished)
        );
        assert!(!p.is_blocking());
    }

    #[test]
    fn instant_speed_drains_all_beats_with_zero_sleep() {
        let mut p = MatchPresenter::new();
        p.start_coin_toss(Owner::Player, AnimSpeed::Instant);
        assert_eq!(
            p.tick(Duration::ZERO, AnimSpeed::Instant),
            Some(PresenterCommand::CoinTossFinished)
        );

        p.start_move_resolution(sample_same_combo_resolution(), AnimSpeed::Instant);
        let mut finished = false;
        for _ in 0..10 {
            if let Some(PresenterCommand::MovePresentationFinished) =
                p.tick(Duration::ZERO, AnimSpeed::Instant)
            {
                finished = true;
                break;
            }
        }
        assert!(finished);
    }
}
