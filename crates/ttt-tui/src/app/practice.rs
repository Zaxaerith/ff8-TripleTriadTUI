// SPDX-License-Identifier: GPL-3.0-only
//! Practice-only tactical simulation and background position evaluation.

use super::*;
use crate::widgets::board::PlacementPreview;
use ratatui::{buffer::Buffer, layout::Rect};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use ttt_ai::PositionEvalSummary;
use ttt_core::{BotView, MatchPhase, MoveAction, simulate_move_preview};

#[derive(Default)]
pub(super) struct PracticeUi {
    pub preview_enabled: bool,
    pub eval_enabled: bool,
    job: Option<(BotView, Receiver<PositionEvalSummary>)>,
    pub result: Option<(BotView, PositionEvalSummary)>,
}

impl App {
    pub(super) fn practice_allowed(&self) -> bool {
        match self.screen {
            ScreenMode::Tabletop => {
                matches!(
                    self.match_context,
                    ActiveMatchContext::QuickMatch | ActiveMatchContext::WorkshopPlaytest
                ) && self.quick_cfg.mode != MatchMode::Local2P
            }
            ScreenMode::Tutorial => self.tutorial.view == tutorial::TutorialView::Play,
            ScreenMode::Puzzles => self.puzzles.view == puzzles::PuzzleView::Play,
            _ => false,
        }
    }

    fn practice_state(&self) -> Option<&MatchState> {
        if !self.practice_allowed() {
            return None;
        }
        match self.screen {
            ScreenMode::Tabletop => self.match_state.as_ref(),
            ScreenMode::Tutorial => self.tutorial.session.as_ref().map(|s| s.state()),
            ScreenMode::Puzzles => self.puzzles.session.as_ref().map(|s| s.state()),
            _ => None,
        }
    }

    pub(super) fn toggle_practice(&mut self, action: InputAction) {
        if !self.practice_allowed() {
            self.practice.preview_enabled = false;
            self.practice.eval_enabled = false;
            self.practice.result = None;
            self.push_toast(self.ui("practice.disabled_in_ranked"));
            return;
        }
        match action {
            InputAction::TogglePracticePreview => {
                self.practice.preview_enabled = !self.practice.preview_enabled
            }
            InputAction::TogglePracticeEval => {
                self.practice.eval_enabled = !self.practice.eval_enabled;
                self.practice.result = None;
            }
            _ => unreachable!(),
        }
    }

    pub(super) fn tick_practice(&mut self) {
        if !self.practice_allowed() {
            self.practice.preview_enabled = false;
            self.practice.eval_enabled = false;
        }
        let view = self
            .practice_state()
            .filter(|_| self.practice.eval_enabled)
            .filter(|st| matches!(st.phase(), MatchPhase::InProgress))
            .map(|st| st.to_bot_view(st.turn()));
        if self
            .practice
            .result
            .as_ref()
            .is_some_and(|(old, _)| Some(old) != view.as_ref())
        {
            self.practice.result = None;
        }
        if let Some((key, receiver)) = self.practice.job.take() {
            match receiver.try_recv() {
                Ok(result) if Some(&key) == view.as_ref() => {
                    self.practice.result = Some((key, result))
                }
                Err(TryRecvError::Empty) => self.practice.job = Some((key, receiver)),
                _ => {}
            }
        }
        if let Some(view) = view
            && self.practice.job.is_none()
            && self.practice.result.is_none()
        {
            let worker_view = view.clone();
            let catalog = self.data.catalog;
            let threads = self.ai_threads.count();
            let (tx, rx) = channel();
            std::thread::spawn(move || {
                let result = ttt_ai::quick_position_eval(&worker_view, catalog, 100, threads, 42);
                let _ = tx.send(result);
            });
            self.practice.job = Some((view, rx));
        }
    }

    pub(super) fn practice_preview(
        &self,
        state: &MatchState,
        slot: Option<usize>,
        cell: CellIdx,
        placing: bool,
    ) -> Option<PlacementPreview> {
        if !self.practice_allowed()
            || !self.practice.preview_enabled
            || !placing
            || state.turn() != Owner::Player
        {
            return None;
        }
        simulate_move_preview(
            state,
            MoveAction {
                hand_slot: slot? as u8,
                cell,
            },
            self.data.catalog,
        )
        .ok()
    }

    pub(super) fn practice_height(&self) -> u16 {
        if !self.practice_allowed() {
            return 0;
        }
        u16::from(self.practice.preview_enabled) + u16::from(self.practice.eval_enabled) * 2
    }

    pub(super) fn practice_labels(&self) -> [String; 2] {
        let glyphs = self.glyphs();
        let (p, e) = if glyphs.is_gamepad() {
            (
                GamepadButtonToken::LeftBumper.label(glyphs.style()),
                if self.can_offer_agreed_draw() {
                    "E"
                } else {
                    GamepadButtonToken::RightBumper.label(glyphs.style())
                },
            )
        } else {
            ("P", "E")
        };
        [
            format!(
                "[{p}] {} · {}",
                self.ui("practice.overlay_toggle"),
                self.ui(if self.practice.preview_enabled {
                    "practice.overlay_on"
                } else {
                    "practice.overlay_off"
                })
            ),
            format!(
                "[{e}] {} {}",
                self.ui("practice.eval_toggle"),
                if self.practice.eval_enabled {
                    "✓"
                } else {
                    "○"
                }
            ),
        ]
    }

    pub(super) fn render_practice_buttons(
        &mut self,
        frame: &mut Frame,
        area: Rect,
        theme: &ThemePalette,
    ) {
        if !self.practice_allowed() {
            return;
        }
        let labels = self.practice_labels();
        let specs = [
            crate::widgets::button_bar::ButtonSpec::new(&labels[0], theme.accent),
            crate::widgets::button_bar::ButtonSpec::new(&labels[1], theme.player_blue),
        ];
        let hits = crate::widgets::button_bar::render_button_bar(
            frame,
            area,
            &specs,
            0,
            false,
            crate::widgets::button_bar::ButtonOrientation::Horizontal,
            1,
            theme,
            &self.glyphs(),
        );
        self.hits.button_rects.extend(hits);
    }

    pub(super) fn render_practice(
        &self,
        buf: &mut Buffer,
        area: Rect,
        preview: Option<&PlacementPreview>,
        theme: &ThemePalette,
    ) {
        if area.height == 0 {
            return;
        }
        let mut y = area.y;
        let style = Style::default().fg(theme.text).bg(theme.panel_bg);
        if self.practice.preview_enabled {
            let label = if let Some(p) = preview {
                let mut tags = Vec::new();
                if p.triggered_same {
                    tags.push(self.ui("practice.preview_same"));
                }
                if p.triggered_plus {
                    tags.push(self.ui("practice.preview_plus"));
                }
                if p.initial_flips
                    .iter()
                    .any(|f| matches!(f.cause, ttt_core::CaptureCause::Basic))
                {
                    tags.push(self.ui("practice.preview_basic"));
                }
                let flips = self
                    .ui("practice.preview_flips")
                    .replace("{count}", &p.total_flips.to_string());
                let waves = self
                    .ui("practice.preview_combo")
                    .replace("{waves}", &p.combo_waves.len().to_string());
                format!(
                    "{}  {flips} · {waves} · {} {}:{}",
                    tags.join(" + "),
                    self.ui("practice.preview_score"),
                    p.score_player,
                    p.score_opponent
                )
            } else {
                self.ui("practice.overlay_on").to_owned()
            };
            buf.set_string(
                area.x,
                y,
                truncate_ellipsis(&label, area.width as usize),
                style,
            );
            y += 1;
        }
        if self.practice.eval_enabled {
            let current = self.practice_state().map(|st| st.to_bot_view(st.turn()));
            let result = self
                .practice
                .result
                .as_ref()
                .filter(|(view, _)| Some(view) == current.as_ref())
                .map(|(_, r)| r);
            if let Some(r) = result {
                let [w, d, l] = r.player_wdl_permille;
                let label = format!(
                    "{} {:+.2} · {} {:.1}% / {} {:.1}% / {} {:.1}%",
                    self.ui("practice.eval_bar"),
                    r.player_score_diff,
                    self.ui("arena.wins"),
                    f32::from(w) / 10.0,
                    self.ui("arena.draws"),
                    f32::from(d) / 10.0,
                    self.ui("match.you_lose"),
                    f32::from(l) / 10.0
                );
                buf.set_string(
                    area.x,
                    y,
                    truncate_ellipsis(&label, area.width as usize),
                    style,
                );
                let blue =
                    (u32::from(area.width) * (u32::from(w) * 2 + u32::from(d)) / 2000) as u16;
                for x in 0..area.width {
                    buf[(area.x + x, y + 1)].set_symbol("━").set_style(
                        Style::default()
                            .fg(if x < blue {
                                theme.player_blue
                            } else {
                                theme.opponent_red
                            })
                            .bg(theme.panel_bg),
                    );
                }
            } else {
                buf.set_string(
                    area.x,
                    y,
                    truncate_ellipsis(self.ui("practice.eval_thinking"), area.width as usize),
                    style,
                );
            }
        }
    }
}
