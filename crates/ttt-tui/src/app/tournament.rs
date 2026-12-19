// SPDX-License-Identifier: GPL-3.0-only
//! Persistent standalone SeeD cup using the authoritative tournament bracket.

use super::*;
use crate::data::{ai_tier_to_difficulty, format_rules_summary};
use crate::renderer::halfblock::{CardBackdrop, render_grid_with_backdrop};
use crate::storage::TournamentSave;
use crate::widgets::{
    button_bar::{ButtonOrientation, ButtonSpec, render_button_bar, step_next, step_prev},
    render_ff8_panel,
};
use ratatui::{buffer::Buffer, layout::Rect};
use std::time::{SystemTime, UNIX_EPOCH};
use ttt_core::{AiTier, MatchOutcome, TournamentRound, TournamentRunState, TournamentStatus};

pub(super) struct TournamentUi {
    pub save: TournamentSave,
    pub home: bool,
    pub cursor: usize,
    pub round_view: usize,
    pub seed: String,
    pub deck_choice: usize,
    pub previous_mode: Option<MatchMode>,
}

fn random_seed() -> String {
    (SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos() as u64)
        .to_string()
}

impl TournamentUi {
    pub fn new(save: TournamentSave) -> Self {
        Self {
            save,
            home: true,
            cursor: 0,
            round_view: 0,
            seed: random_seed(),
            deck_choice: 0,
            previous_mode: None,
        }
    }
}

impl App {
    pub(super) fn tournament_round_name(&self, round: TournamentRound) -> &'static str {
        self.ui(match round {
            TournamentRound::RoundOf16 => "tournament.round_16",
            TournamentRound::Quarterfinal => "tournament.quarterfinal",
            TournamentRound::Semifinal => "tournament.semifinal",
            TournamentRound::Final => "tournament.final",
        })
    }

    pub(super) fn open_tournament(&mut self) {
        self.screen = ScreenMode::Tournament;
        self.tournament.home = true;
        self.tournament.cursor = 0;
    }

    fn tournament_active(&self) -> bool {
        self.tournament
            .save
            .run
            .as_ref()
            .is_some_and(|r| !r.status().is_finished())
    }

    fn tournament_deck(&self) -> [CardId; 5] {
        match self.tournament.deck_choice {
            0 => [105, 106, 107, 108, 109],
            1 => self.quick_cfg.player_deck,
            _ => self.career.active_deck,
        }
    }

    pub(super) fn handle_tournament_seed_key(&mut self, key: KeyEvent) -> bool {
        if !self.tournament.home || self.tournament_active() || self.tournament.cursor != 0 {
            return false;
        }
        match key.code {
            KeyCode::Char(c) if c.is_ascii_digit() => {
                if self.tournament.seed.len() < 20 {
                    self.tournament.seed.push(c);
                }
                true
            }
            KeyCode::Backspace => {
                self.tournament.seed.pop();
                true
            }
            KeyCode::Delete => {
                self.tournament.seed.clear();
                true
            }
            _ => false,
        }
    }

    pub(super) fn handle_tournament_action(&mut self, action: InputAction) {
        if self.tournament.home {
            let active = self.tournament_active();
            let count = if active {
                1
            } else {
                3 + usize::from(self.tournament.save.run.is_some())
            };
            match action {
                InputAction::MoveUp => {
                    self.tournament.cursor = step_prev(self.tournament.cursor, count)
                }
                InputAction::MoveDown => {
                    self.tournament.cursor = step_next(self.tournament.cursor, count)
                }
                InputAction::MoveLeft | InputAction::MoveRight
                    if !active && self.tournament.cursor == 1 =>
                {
                    self.tournament.deck_choice = if action == InputAction::MoveLeft {
                        step_prev(self.tournament.deck_choice, 3)
                    } else {
                        step_next(self.tournament.deck_choice, 3)
                    };
                }
                InputAction::MoveLeft | InputAction::MoveRight
                    if !active && self.tournament.cursor == 0 =>
                {
                    let seed = self.tournament.seed.parse::<u64>().unwrap_or(0);
                    self.tournament.seed = if action == InputAction::MoveLeft {
                        seed.wrapping_sub(1)
                    } else {
                        seed.wrapping_add(1)
                    }
                    .to_string();
                }
                InputAction::Confirm if active => self.show_tournament_bracket(),
                InputAction::Confirm => match self.tournament.cursor {
                    0 => self.tournament.seed = random_seed(),
                    1 => self.tournament.deck_choice = step_next(self.tournament.deck_choice, 3),
                    2 => self.start_tournament(),
                    _ => self.show_tournament_bracket(),
                },
                InputAction::Cancel => self.screen = ScreenMode::Hub,
                InputAction::Quit => self.should_quit = true,
                _ => {}
            }
        } else {
            match action {
                InputAction::PrevTab | InputAction::MoveLeft => {
                    self.tournament.round_view = step_prev(self.tournament.round_view, 4)
                }
                InputAction::NextTab | InputAction::MoveRight => {
                    self.tournament.round_view = step_next(self.tournament.round_view, 4)
                }
                InputAction::Confirm if self.tournament_active() => self.launch_tournament_match(),
                InputAction::Confirm | InputAction::Cancel => {
                    self.tournament.home = true;
                    self.tournament.cursor = 0;
                }
                InputAction::Quit => self.should_quit = true,
                _ => {}
            }
        }
    }

    fn show_tournament_bracket(&mut self) {
        self.tournament.home = false;
        self.tournament.round_view = self
            .tournament
            .save
            .run
            .as_ref()
            .unwrap()
            .current_round()
            .index();
    }

    pub(super) fn start_tournament(&mut self) {
        let Ok(seed) = self.tournament.seed.parse::<u64>() else {
            self.push_toast(self.ui("tournament.seed_label"));
            return;
        };
        let deck = self.tournament_deck();
        let run = self
            .tournament
            .save
            .history
            .start_run(seed, deck)
            .expect("valid five-card roster");
        self.tournament.save.run = Some(run);
        self.show_tournament_bracket();
        self.save_settings_quietly();
    }

    pub(super) fn launch_tournament_match(&mut self) {
        let run = self.tournament.save.run.as_mut().expect("cup opened");
        let scout = run.current_opponent_scout().expect("active cup");
        let state = if run.match_started() {
            run.match_state(self.data.catalog)
        } else {
            run.start_match(self.data.catalog)
        };
        match state {
            Ok(state) => {
                self.tournament
                    .previous_mode
                    .get_or_insert(self.quick_cfg.mode);
                self.quick_cfg.mode = MatchMode::VsAi(ai_tier_to_difficulty(scout.ai_tier));
                self.save_settings_quietly();
                let label = format!(
                    "{} · {}",
                    self.tournament_round_name(scout.round),
                    self.data.npc_name(&scout.npc_id, self.locale)
                );
                self.launch_match_state(
                    state,
                    ActiveMatchContext::Tournament {
                        region_id: scout.match_region_id,
                    },
                    label,
                );
            }
            Err(_) => self.push_toast(self.ui("tournament.resume")),
        }
    }

    pub(super) fn finish_tournament_match(&mut self, outcome: MatchOutcome) {
        let _ = self.storage.save_replay(
            self.ui("tournament.title"),
            self.match_state.as_ref().unwrap().export_replay(None),
        );
        let run = self.tournament.save.run.as_mut().unwrap();
        let status = run
            .record_player_match_result(outcome)
            .expect("started tournament match");
        if status.is_finished() {
            self.tournament
                .save
                .history
                .record_finished(run)
                .expect("unrecorded cup result");
        }
        self.save_settings_quietly();
        self.leave_tournament_match();
        if outcome == MatchOutcome::Draw {
            self.push_toast(format!(
                "{} · {}",
                self.ui("match.draw"),
                self.ui("daily.retry")
            ));
        }
    }

    pub(super) fn leave_tournament_match(&mut self) {
        if let Some(mode) = self.tournament.previous_mode.take() {
            self.quick_cfg.mode = mode;
        }
        self.match_state = None;
        self.ai_job = None;
        self.multipv_job = None;
        self.multipv_result = None;
        self.presenter.reset();
        self.match_context = ActiveMatchContext::QuickMatch;
        self.screen = ScreenMode::Tournament;
        self.show_tournament_bracket();
    }

    fn tournament_name<'a>(&self, id: &'a str) -> &'a str {
        if id == ttt_core::tournament::TOURNAMENT_PLAYER_ID {
            self.ui("tournament.player_label")
        } else {
            self.data.npc_name(id, self.locale)
        }
    }

    fn tournament_line(
        &self,
        buf: &mut Buffer,
        area: Rect,
        row: u16,
        text: &str,
        fg: ratatui::style::Color,
        theme: &ThemePalette,
    ) {
        if row < area.height {
            buf.set_string(
                area.x,
                area.y + row,
                truncate_ellipsis(text, area.width as usize),
                Style::default().fg(fg).bg(theme.panel_bg),
            );
        }
    }

    pub(super) fn render_tournament(
        &mut self,
        frame: &mut Frame,
        area: Rect,
        theme: &ThemePalette,
    ) {
        let footer = Rect::new(area.x, area.bottom() - 3, area.width, 3);
        let body = Rect::new(area.x, area.y, area.width, area.height - 3);
        let title = self.ui("tournament.title");
        if self.tournament.home {
            let history = &self.tournament.save.history;
            let best = history
                .best_round
                .map(|r| self.tournament_round_name(r))
                .unwrap_or("—");
            let header = format!(
                "{} {} · {} {} · {} {best}",
                self.ui("tournament.history_titles"),
                history.championships,
                self.ui("tournament.history_runs"),
                history.total_runs,
                self.ui("tournament.history_best")
            );
            let inner = render_ff8_panel(frame.buffer_mut(), body, Some(title), true, theme);
            let header_lines = tutorial::wrap_text_cols(&header, inner.width as usize);
            for (row, line) in header_lines.iter().enumerate() {
                self.tournament_line(
                    frame.buffer_mut(),
                    inner,
                    row as u16,
                    line,
                    theme.accent,
                    theme,
                );
            }
            let start = header_lines.len() as u16 + 1;
            let active = self.tournament_active();
            let rows = if active {
                vec![self.ui("tournament.resume").to_owned()]
            } else {
                let seed = format!(
                    "{}: {}  ↔ / ⌫ / ↻ {}",
                    self.ui("tournament.seed_label"),
                    self.tournament.seed,
                    self.ui("action.confirm")
                );
                let deck_label = [
                    self.ui("meta.recommended_deck"),
                    self.ui("menu.quick_match"),
                    self.ui("menu.career"),
                ][self.tournament.deck_choice];
                let mut rows = vec![
                    seed,
                    format!("{} ◀ {deck_label} ▶", self.ui("draft.current_deck")),
                    self.ui("tournament.start").to_owned(),
                ];
                if self.tournament.save.run.is_some() {
                    rows.push(self.ui("tournament.bracket_title").to_owned());
                }
                rows
            };
            let left_w = inner.width / 2;
            let left = Rect::new(
                inner.x,
                inner.y + start,
                left_w,
                inner.height.saturating_sub(start),
            );
            let right = Rect::new(
                inner.x + left_w + 1,
                inner.y + start,
                inner.width.saturating_sub(left_w + 1),
                inner.height.saturating_sub(start),
            );
            let cursor = self.tournament.cursor.min(rows.len() - 1);
            self.render_choice_rows(frame.buffer_mut(), left, &rows, cursor, theme);
            let deck = if active {
                *self.tournament.save.run.as_ref().unwrap().player_deck()
            } else {
                self.tournament_deck()
            };
            self.tournament_line(
                frame.buffer_mut(),
                right,
                0,
                self.ui("draft.current_deck"),
                theme.accent,
                theme,
            );
            for (i, id) in deck.into_iter().enumerate() {
                self.tournament_line(
                    frame.buffer_mut(),
                    right,
                    i as u16 + 2,
                    &self.card_summary(id),
                    theme.text,
                    theme,
                );
            }
        } else {
            let run = self.tournament.save.run.as_ref().unwrap();
            let left_w = body.width * 3 / 5;
            let left = render_ff8_panel(
                frame.buffer_mut(),
                Rect::new(body.x, body.y, left_w, body.height),
                Some(self.ui("tournament.bracket_title")),
                true,
                theme,
            );
            let right = render_ff8_panel(
                frame.buffer_mut(),
                Rect::new(body.x + left_w, body.y, body.width - left_w, body.height),
                Some(self.ui("tournament.scout_title")),
                true,
                theme,
            );
            self.render_bracket(frame.buffer_mut(), left, run, theme);
            self.render_tournament_scout(frame.buffer_mut(), right, run, theme);
        }
        let primary = if self.tournament.home {
            self.ui("action.confirm")
        } else if self.tournament_active() {
            self.ui("tournament.next_match")
        } else {
            self.ui("action.confirm")
        };
        let mut specs = vec![
            ButtonSpec::new(primary, theme.positive),
            ButtonSpec::new(self.ui("action.back"), theme.border),
        ];
        if !self.tournament.home {
            specs.push(ButtonSpec::new("◀", theme.accent));
            specs.push(ButtonSpec::new("▶", theme.accent));
        }
        self.hits.button_rects = render_button_bar(
            frame,
            footer,
            &specs,
            0,
            false,
            ButtonOrientation::Horizontal,
            1,
            theme,
            &self.glyphs(),
        );
    }

    fn render_bracket(
        &self,
        buf: &mut Buffer,
        area: Rect,
        run: &TournamentRunState,
        theme: &ThemePalette,
    ) {
        let rounds = run.bracket();
        if area.height >= 32 && area.width >= 64 {
            let col_w = area.width / 4;
            for (r, round) in rounds.iter().enumerate() {
                let x = area.x + r as u16 * col_w;
                let col = Rect::new(x, area.y, col_w.saturating_sub(1), area.height);
                let heading = self.tournament_round_name(round.round);
                self.tournament_line(buf, col, 0, heading, theme.accent, theme);
                let stride = 4u16 << r;
                for (i, game) in round.matches.iter().enumerate() {
                    let y = 1 + i as u16 * stride + (stride / 2).saturating_sub(2);
                    for (side, slot) in game.slots.iter().enumerate() {
                        let name = slot
                            .map(|s| {
                                self.tournament_name(run.entrants()[s as usize].name_key_or_id())
                            })
                            .unwrap_or("—");
                        let mark = if side == 0 { "┌" } else { "└" };
                        let won = slot.is_some() && *slot == game.winner_slot;
                        let text = format!("{mark}{} {name}", if won { "✓" } else { "─" });
                        self.tournament_line(
                            buf,
                            col,
                            y + side as u16,
                            &text,
                            if *slot == Some(0) {
                                theme.player_blue
                            } else if won {
                                theme.positive
                            } else {
                                theme.text
                            },
                            theme,
                        );
                    }
                    if r < 3 && i % 2 == 0 {
                        let start = y + 1;
                        let end = start + stride;
                        let mid = start + stride / 2;
                        let line_style = Style::default().fg(theme.border_focus).bg(theme.panel_bg);
                        for row in start..=end {
                            if row < area.height {
                                let ch = if row == start {
                                    "┐"
                                } else if row == end {
                                    "┘"
                                } else if row == mid {
                                    "├"
                                } else {
                                    "│"
                                };
                                buf[(x + col_w - 1, area.y + row)]
                                    .set_symbol(ch)
                                    .set_style(line_style);
                            }
                        }
                    }
                }
            }
        } else {
            let round = &rounds[self.tournament.round_view];
            let label = format!(
                "◀ {} ({}/4) ▶",
                self.tournament_round_name(round.round),
                self.tournament.round_view + 1
            );
            self.tournament_line(buf, area, 0, &label, theme.accent, theme);
            for (i, game) in round.matches.iter().enumerate() {
                let names = game.slots.map(|slot| {
                    slot.map(|s| self.tournament_name(run.entrants()[s as usize].name_key_or_id()))
                        .unwrap_or("—")
                });
                let winner = if let Some(w) = game.winner_slot {
                    if game.slots[0] == Some(w) {
                        "◀"
                    } else {
                        "▶"
                    }
                } else {
                    "·"
                };
                let w = (area.width.saturating_sub(3) / 2) as usize;
                let text = format!(
                    "{} {winner} {}",
                    truncate_ellipsis(names[0], w),
                    truncate_ellipsis(names[1], w)
                );
                self.tournament_line(
                    buf,
                    area,
                    i as u16 + 2,
                    &text,
                    if game.slots.contains(&Some(0)) {
                        theme.player_blue
                    } else {
                        theme.text
                    },
                    theme,
                );
            }
        }
    }

    fn render_tournament_scout(
        &self,
        buf: &mut Buffer,
        area: Rect,
        run: &TournamentRunState,
        theme: &ThemePalette,
    ) {
        let mut y = 0;
        match run.status() {
            TournamentStatus::InProgress => {
                let scout = run.current_opponent_scout().unwrap();
                let name = self.data.npc_name(&scout.npc_id, self.locale);
                let pool = scout
                    .card_levels
                    .iter()
                    .map(u8::to_string)
                    .collect::<Vec<_>>()
                    .join(" · ");
                let lines = [
                    name.to_owned(),
                    self.tournament_round_name(scout.round).to_owned(),
                    self.data
                        .region_name(scout.match_region_id, self.locale)
                        .to_owned(),
                    format_rules_summary(scout.rules, self.locale),
                    self.ui(match scout.ai_tier {
                        AiTier::Novice => "ai_tier.novice",
                        AiTier::Tactician => "ai_tier.tactician",
                        AiTier::Seed => "ai_tier.seed",
                        AiTier::CcMaster => "ai_tier.cc_master",
                        AiTier::Grandmaster => "ai_tier.grandmaster",
                    })
                    .to_owned(),
                    format!("{} {pool}", self.ui("meta.level")),
                ];
                for line in &lines {
                    for part in tutorial::wrap_text_cols(line, area.width as usize) {
                        self.tournament_line(buf, area, y, &part, theme.text, theme);
                        y += 1;
                    }
                }
                if area.width >= 32
                    && area.height >= 31
                    && y + 15 <= area.height
                    && let Some(sprite) = self.sprites.portrait(&scout.npc_id)
                {
                    let portrait = Rect::new(area.x + (area.width - 24) / 2, area.y + y, 24, 15);
                    render_grid_with_backdrop(
                        buf,
                        portrait,
                        sprite.detail(),
                        CardBackdrop::Solid(theme.panel_bg),
                        theme,
                        self.graphics_mode,
                        true,
                        name,
                    );
                    y += 15;
                }
            }
            TournamentStatus::Champion => {
                self.tournament_line(
                    buf,
                    area,
                    y,
                    self.ui("tournament.champion"),
                    theme.positive,
                    theme,
                );
                y += 1;
            }
            TournamentStatus::Eliminated => {
                self.tournament_line(
                    buf,
                    area,
                    y,
                    self.ui("tournament.eliminated"),
                    theme.warning,
                    theme,
                );
                y += 1;
            }
        }
        let results = run.simulated_matches();
        if let Some(last) = results.last() {
            self.tournament_line(
                buf,
                area,
                y,
                self.tournament_round_name(last.round),
                theme.accent,
                theme,
            );
            y += 1;
            for game in results.iter().filter(|g| g.round == last.round) {
                let winner = self.tournament_name(&game.winner_name_key_or_id);
                let loser = self.tournament_name(&game.loser_name_key_or_id);
                let result = self
                    .ui("tournament.sim_result")
                    .replace("{winner}", winner)
                    .replace("{loser}", loser);
                let line = format!("{result} {}:{}", game.winner_score, game.loser_score);
                for part in tutorial::wrap_text_cols(&line, area.width as usize) {
                    self.tournament_line(buf, area, y, &part, theme.text, theme);
                    y += 1;
                }
            }
        }
    }
}
