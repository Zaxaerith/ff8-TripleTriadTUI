// SPDX-License-Identifier: GPL-3.0-only
//! SeeD expedition menu, drafting, battles and reward selection.

use super::*;
use crate::data::{ALL_RULE_FLAGS, ai_tier_to_difficulty, format_rules_summary, rule_flag_label};
use crate::renderer::halfblock::{CardBackdrop, render_grid_with_backdrop};
use crate::storage::DraftSave;
use crate::widgets::button_bar::{
    ButtonOrientation, ButtonSpec, render_button_bar, step_next, step_prev,
};
use crate::widgets::render_ff8_panel;
use ratatui::{buffer::Buffer, layout::Rect};
use ttt_core::{
    DRAFT_ABOLISH_COST, DRAFT_HONOR_BONUS, DRAFT_REGIONS, DraftMode, DraftPhase, DraftReward,
    MatchOutcome,
};

pub struct DraftUi {
    pub save: DraftSave,
    pub cursor: usize,
    home: bool,
    seed: String,
    abandon_confirm: bool,
    reward_selection: RewardSelection,
    previous_mode: Option<MatchMode>,
}

impl DraftUi {
    pub fn new(save: DraftSave) -> Self {
        Self {
            save,
            cursor: 0,
            home: true,
            seed: String::new(),
            abandon_confirm: false,
            reward_selection: RewardSelection::Menu,
            previous_mode: None,
        }
    }
}

#[derive(Clone, Copy)]
enum Choice {
    Seed,
    Start(DraftMode),
    Resume,
    Abandon,
    Pick(usize),
    Launch,
    Capture,
    Abolish,
    RewardCard(usize),
    Replace(usize),
    Rule(u8),
    Honor,
    Home,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RewardSelection {
    Menu,
    Capture,
    Replace(usize),
    Abolish,
}

impl App {
    pub(super) fn ui(&self, key: &str) -> &'static str {
        self.data.i18n.ui[key].get(self.locale)
    }

    pub(super) fn open_draft(&mut self) {
        self.screen = ScreenMode::Draft;
        self.draft.home = true;
        self.draft.cursor = 0;
        self.draft.abandon_confirm = false;
        self.draft.reward_selection = RewardSelection::Menu;
    }

    fn draft_choices(&self) -> Vec<(Choice, String)> {
        let run = self.draft.save.run.as_ref();
        if self.draft.home {
            if self.draft.abandon_confirm {
                return vec![
                    (Choice::Abandon, self.ui("action.yes").into()),
                    (Choice::Home, self.ui("action.no").into()),
                ];
            }
            let mut rows = vec![(
                Choice::Seed,
                format!(
                    "{}: {}  [0–9] [⌫] · {}: 🎲",
                    self.ui("daily.seed"),
                    if self.draft.seed.is_empty() {
                        "🎲"
                    } else {
                        &self.draft.seed
                    },
                    self.ui("action.confirm"),
                ),
            )];
            if run.is_some_and(|r| !r.phase().is_finished()) {
                rows.push((Choice::Resume, self.ui("draft.resume").into()));
                rows.push((Choice::Abandon, self.ui("draft.abandon").into()));
            } else {
                for mode in [DraftMode::Standard, DraftMode::Hardcore] {
                    rows.push((
                        Choice::Start(mode),
                        self.ui(match mode {
                            DraftMode::Standard => "draft.mode_standard",
                            DraftMode::Hardcore => "draft.mode_hardcore",
                        })
                        .into(),
                    ));
                }
                if let Some(run) = run {
                    rows.push((
                        Choice::Resume,
                        self.ui(if run.phase() == DraftPhase::Completed {
                            "draft.victory"
                        } else {
                            "draft.defeated"
                        })
                        .into(),
                    ));
                }
            }
            return rows;
        }
        let run = run.expect("active expedition");
        match run.phase() {
            DraftPhase::Drafting => run
                .current_offer()
                .unwrap()
                .iter()
                .enumerate()
                .map(|(slot, &id)| (Choice::Pick(slot), self.card_summary(id)))
                .collect(),
            DraftPhase::Ready | DraftPhase::InBattle => vec![(
                Choice::Launch,
                self.ui(if run.phase() == DraftPhase::InBattle {
                    "draft.resume"
                } else {
                    "daily.start"
                })
                .into(),
            )],
            DraftPhase::Reward => {
                let options = run.reward_options().unwrap();
                match self.draft.reward_selection {
                    RewardSelection::Menu => {
                        let mut rows =
                            vec![(Choice::Capture, self.ui("draft.reward_capture").into())];
                        if options.abolishable_rules.0 != 0 && run.points() >= DRAFT_ABOLISH_COST {
                            rows.push((
                                Choice::Abolish,
                                format!(
                                    "{} (-{DRAFT_ABOLISH_COST})",
                                    self.ui("draft.reward_abolish")
                                ),
                            ));
                        }
                        if options.honor_available {
                            rows.push((
                                Choice::Honor,
                                format!("{} +{DRAFT_HONOR_BONUS}", self.ui("draft.reward_honor")),
                            ));
                        }
                        rows
                    }
                    RewardSelection::Capture => options
                        .opponent_hand
                        .iter()
                        .enumerate()
                        .map(|(slot, &id)| (Choice::RewardCard(slot), self.card_summary(id)))
                        .collect(),
                    RewardSelection::Replace(_) => run
                        .deck()
                        .iter()
                        .enumerate()
                        .map(|(slot, &id)| {
                            (
                                Choice::Replace(slot),
                                format!("{} · {}", slot + 1, self.card_summary(id)),
                            )
                        })
                        .collect(),
                    RewardSelection::Abolish => ALL_RULE_FLAGS
                        .into_iter()
                        .filter(|&flag| options.abolishable_rules.has(flag))
                        .map(|flag| {
                            (
                                Choice::Rule(flag),
                                format!(
                                    "{} (-{DRAFT_ABOLISH_COST})",
                                    rule_flag_label(flag, self.locale)
                                ),
                            )
                        })
                        .collect(),
                }
            }
            DraftPhase::Completed | DraftPhase::Failed => {
                vec![(Choice::Home, self.ui("draft.start").into())]
            }
        }
    }

    pub(super) fn handle_draft_seed_key(&mut self, key: KeyEvent) -> bool {
        if !self.draft.home || self.draft.cursor != 0 || self.draft.abandon_confirm {
            return false;
        }
        match key.code {
            KeyCode::Char(c @ '0'..='9') => {
                let mut next = self.draft.seed.clone();
                next.push(c);
                if next.len() <= 20 && next.parse::<u64>().is_ok() {
                    self.draft.seed = next;
                }
                true
            }
            KeyCode::Backspace => {
                self.draft.seed.pop();
                true
            }
            _ => false,
        }
    }

    pub(super) fn handle_draft_action(&mut self, action: InputAction) {
        let choices = self.draft_choices();
        match action {
            InputAction::MoveUp => self.draft.cursor = step_prev(self.draft.cursor, choices.len()),
            InputAction::MoveDown => {
                self.draft.cursor = step_next(self.draft.cursor, choices.len())
            }
            InputAction::MoveLeft | InputAction::MoveRight
                if self.draft.home && self.draft.cursor == 0 && !self.draft.abandon_confirm =>
            {
                let n = self.draft.seed.parse::<u64>().unwrap_or(0);
                self.draft.seed = if action == InputAction::MoveLeft {
                    n.saturating_sub(1)
                } else {
                    n.saturating_add(1)
                }
                .to_string();
            }
            InputAction::MoveLeft => {
                self.draft.cursor = step_prev(self.draft.cursor, choices.len())
            }
            InputAction::MoveRight => {
                self.draft.cursor = step_next(self.draft.cursor, choices.len())
            }
            InputAction::SelectSlot(slot) if !self.draft.home && slot < choices.len() => {
                self.draft.cursor = slot;
                self.handle_draft_action(InputAction::Confirm);
            }
            InputAction::Confirm => {
                if let Some(&(choice, _)) = choices.get(self.draft.cursor) {
                    self.activate_draft_choice(choice);
                }
            }
            InputAction::Cancel => {
                if self.draft.reward_selection != RewardSelection::Menu {
                    self.draft.reward_selection = match self.draft.reward_selection {
                        RewardSelection::Replace(_) => RewardSelection::Capture,
                        _ => RewardSelection::Menu,
                    };
                    self.draft.cursor = 0;
                } else if std::mem::take(&mut self.draft.abandon_confirm) {
                    self.draft.cursor = 0;
                } else if self.draft.home {
                    self.screen = ScreenMode::Hub;
                } else {
                    self.open_draft();
                }
            }
            InputAction::Quit => self.should_quit = true,
            _ => {}
        }
    }

    fn activate_draft_choice(&mut self, choice: Choice) {
        match choice {
            Choice::Seed => {
                self.draft.seed.clear();
                return;
            }
            Choice::Start(mode) => {
                let seed = self.draft.seed.parse().unwrap_or_else(|_| {
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .expect("clock after epoch")
                        .as_nanos() as u64
                });
                self.draft.save.run = Some(self.draft.save.history.start_run(seed, mode));
                self.draft.home = false;
            }
            Choice::Resume => self.draft.home = false,
            Choice::Abandon => {
                if self.draft.abandon_confirm {
                    self.draft.save.run = None;
                    self.draft.abandon_confirm = false;
                } else {
                    self.draft.abandon_confirm = true;
                    self.draft.cursor = 1;
                    return;
                }
            }
            Choice::Home => {
                self.draft.home = true;
                self.draft.abandon_confirm = false;
            }
            Choice::Pick(slot) => {
                let run = self.draft.save.run.as_mut().unwrap();
                run.pick_card(slot).expect("offered card is valid");
            }
            Choice::Launch => {
                self.launch_draft_match();
                return;
            }
            Choice::Capture => self.draft.reward_selection = RewardSelection::Capture,
            Choice::Abolish => self.draft.reward_selection = RewardSelection::Abolish,
            Choice::RewardCard(slot) => {
                self.draft.reward_selection = RewardSelection::Replace(slot)
            }
            Choice::Replace(deck_slot) => {
                let RewardSelection::Replace(opponent_slot) = self.draft.reward_selection else {
                    unreachable!("replacement selection")
                };
                self.redeem_draft_reward(DraftReward::TakeCard {
                    opponent_slot,
                    deck_slot,
                });
                return;
            }
            Choice::Rule(rule_bit) => {
                self.redeem_draft_reward(DraftReward::AbolishRule { rule_bit });
                return;
            }
            Choice::Honor => {
                self.redeem_draft_reward(DraftReward::Honor);
                return;
            }
        }
        self.draft.cursor = 0;
        self.save_settings_quietly();
    }

    fn redeem_draft_reward(&mut self, reward: DraftReward) {
        self.draft
            .save
            .run
            .as_mut()
            .unwrap()
            .choose_reward(reward)
            .expect("offered reward is valid");
        self.draft.reward_selection = RewardSelection::Menu;
        self.draft.cursor = 0;
        self.persist_draft_result();
    }

    pub(super) fn launch_draft_match(&mut self) {
        let run = self.draft.save.run.as_mut().expect("expedition");
        let stage = run.current_stage().expect("current stage").clone();
        let result = if run.phase() == DraftPhase::Ready {
            run.start_match()
        } else {
            run.match_state()
        };
        match result {
            Ok(state) => {
                self.draft.previous_mode.get_or_insert(self.quick_cfg.mode);
                self.quick_cfg.mode = MatchMode::VsAi(ai_tier_to_difficulty(stage.ai_tier));
                self.save_settings_quietly();
                let label = format!(
                    "{} · {}",
                    self.ui("draft.title"),
                    self.data.region_name(stage.region, self.locale)
                );
                self.launch_match_state(
                    state,
                    ActiveMatchContext::Draft {
                        region_id: stage.region,
                    },
                    label,
                );
            }
            Err(_) => self.push_toast(format!("⚠ {}", self.ui("draft.resume"))),
        }
    }

    pub(super) fn finish_draft_match(&mut self, outcome: MatchOutcome) {
        let _ = self.storage.save_replay(
            self.ui("draft.title"),
            self.match_state.as_ref().unwrap().export_replay(None),
        );
        self.draft
            .save
            .run
            .as_mut()
            .unwrap()
            .record_match_result(outcome)
            .expect("active expedition battle");
        self.persist_draft_result();
        self.leave_draft_match();
    }

    fn persist_draft_result(&mut self) {
        let run = self.draft.save.run.as_mut().unwrap();
        if run.phase().is_finished() {
            self.draft
                .save
                .history
                .record_finished(run)
                .expect("completed expedition is recorded once");
        }
        self.save_settings_quietly();
    }

    pub(super) fn leave_draft_match(&mut self) {
        if let Some(mode) = self.draft.previous_mode.take() {
            self.quick_cfg.mode = mode;
        }
        self.match_state = None;
        self.ai_job = None;
        self.multipv_job = None;
        self.multipv_result = None;
        self.presenter.reset();
        self.match_context = ActiveMatchContext::QuickMatch;
        self.screen = ScreenMode::Draft;
        self.draft.home = false;
        self.draft.cursor = 0;
    }

    pub(super) fn card_summary(&self, id: CardId) -> String {
        let card = self.data.card(id);
        let ranks = crate::widgets::board::format_compact_ranks(
            card.ranks.up,
            card.ranks.right,
            card.ranks.down,
            card.ranks.left,
        );
        let element = self.ui(crate::data::element_ui_key(card.element));
        format!(
            "{} {} {} {ranks} {element}",
            self.data.card_name(id, self.locale),
            self.ui("meta.level"),
            card.level
        )
    }

    pub(super) fn render_choice_rows(
        &mut self,
        buf: &mut Buffer,
        area: Rect,
        rows: &[String],
        cursor: usize,
        theme: &ThemePalette,
    ) {
        let scroll = cursor.saturating_sub(usize::from(area.height).saturating_sub(1));
        self.hits.list_rows.clear();
        self.hits.list_rows.resize(scroll, Rect::default());
        for (idx, row) in rows
            .iter()
            .enumerate()
            .skip(scroll)
            .take(area.height as usize)
        {
            let rect = Rect::new(area.x, area.y + (idx - scroll) as u16, area.width, 1);
            self.hits.list_rows.push(rect);
            let selected = idx == cursor;
            let style = if selected {
                Style::default().fg(theme.select_fg).bg(theme.select_bg)
            } else {
                Style::default().fg(theme.text).bg(theme.panel_bg)
            };
            for x in rect.x..rect.right() {
                buf[(x, rect.y)].set_style(style).set_symbol(" ");
            }
            let label = if selected {
                format!("☞ {row}")
            } else {
                format!("  {row}")
            };
            buf.set_string(
                rect.x,
                rect.y,
                truncate_ellipsis(&label, rect.width as usize),
                style,
            );
        }
    }

    pub(super) fn render_draft(&mut self, frame: &mut Frame, area: Rect, theme: &ThemePalette) {
        let choices = self.draft_choices();
        let labels: Vec<_> = choices.iter().map(|(_, label)| label.clone()).collect();
        let run = self.draft.save.run.as_ref();
        let phase = run.map(|r| r.phase());
        let cursor = self.draft.cursor.min(choices.len().saturating_sub(1));
        let footer = Rect::new(area.x, area.bottom() - 3, area.width, 3);
        let summary = Rect::new(area.x, area.y, area.width, 7);
        let s = render_ff8_panel(
            frame.buffer_mut(),
            summary,
            Some(self.ui("draft.title")),
            true,
            theme,
        );
        let history = &self.draft.save.history;
        let mut header = vec![
            format!(
                "{}: {}/{} · {}: {} · {}: {}",
                self.ui("draft.completions"),
                history.completed_runs,
                history.total_runs,
                self.ui("draft.best_streak"),
                history.highest_win_streak,
                self.ui("draft.points"),
                history.best_points
            ),
            self.ui(if !self.draft.home && phase == Some(DraftPhase::Drafting) {
                "draft.pick_prompt"
            } else {
                "draft.subtitle"
            })
            .to_string(),
        ];
        if let Some(run) = run {
            header.push(format!(
                "{} · {}: {} · {}: {}",
                self.ui("draft.region_progress")
                    .replace("{cleared}", &run.cleared_stages().to_string()),
                self.ui("draft.points"),
                run.points(),
                self.ui("daily.seed"),
                run.seed()
            ));
            for (group, regions) in DRAFT_REGIONS.chunks(4).enumerate() {
                header.push(
                    regions
                        .iter()
                        .enumerate()
                        .map(|(i, &r)| {
                            format!(
                                "{}{}",
                                if group * 4 + i < run.cleared_stages() as usize {
                                    "✓"
                                } else {
                                    "○"
                                },
                                self.data.region_name(r, self.locale)
                            )
                        })
                        .collect::<Vec<_>>()
                        .join("  "),
                );
            }
        }
        let style = Style::default().fg(theme.text).bg(theme.panel_bg);
        for (i, row) in header.iter().enumerate().take(s.height as usize) {
            frame.buffer_mut().set_string(
                s.x,
                s.y + i as u16,
                truncate_ellipsis(row, s.width as usize),
                style,
            );
        }
        let content = Rect::new(
            area.x,
            summary.bottom(),
            area.width,
            footer.y - summary.bottom(),
        );
        let deck_width = (content.width / 3).min(36);
        let main = Rect::new(
            content.x,
            content.y,
            content.width - deck_width,
            content.height,
        );
        let deck = Rect::new(main.right(), content.y, deck_width, content.height);
        let d = render_ff8_panel(
            frame.buffer_mut(),
            deck,
            Some(self.ui("draft.current_deck")),
            false,
            theme,
        );
        if let Some(run) = run {
            for (i, &id) in run.deck().iter().enumerate().take(d.height as usize) {
                frame.buffer_mut().set_string(
                    d.x,
                    d.y + i as u16,
                    truncate_ellipsis(&self.card_summary(id), d.width as usize),
                    style,
                );
            }
            if d.height > 6 {
                let hint = if let RewardSelection::Replace(slot) = self.draft.reward_selection {
                    format!(
                        "{}: {}",
                        self.ui("draft.reward_capture"),
                        self.card_summary(run.reward_options().unwrap().opponent_hand[slot])
                    )
                } else if run.phase() == DraftPhase::Reward {
                    self.ui(match self.draft.reward_selection {
                        RewardSelection::Menu => "draft.reward_title",
                        RewardSelection::Capture => "draft.reward_capture",
                        RewardSelection::Abolish => "draft.abolish_prompt",
                        RewardSelection::Replace(_) => unreachable!("handled selected reward card"),
                    })
                    .to_owned()
                } else {
                    format!("{}: {}", self.ui("daily.retry"), run.retries_remaining())
                };
                for (i, row) in super::tutorial::wrap_text_cols(&hint, d.width as usize)
                    .iter()
                    .take(d.height.saturating_sub(6) as usize)
                    .enumerate()
                {
                    frame.buffer_mut().set_string(
                        d.x,
                        d.y + 6 + i as u16,
                        truncate_ellipsis(row, d.width as usize),
                        style,
                    );
                }
            }
        }
        let picking = !self.draft.home && phase == Some(DraftPhase::Drafting);
        let title = if self.draft.home {
            self.ui(if self.draft.abandon_confirm {
                "draft.abandon_prompt"
            } else if run.is_none_or(|r| r.phase().is_finished()) {
                "draft.start"
            } else {
                "draft.subtitle"
            })
            .to_owned()
        } else {
            let run = run.unwrap();
            match run.phase() {
                DraftPhase::Drafting => self
                    .ui("draft.round")
                    .replace("{round}", &(run.draft_round().unwrap() + 1).to_string()),
                DraftPhase::Reward => self
                    .ui(match self.draft.reward_selection {
                        RewardSelection::Menu => "draft.reward_title",
                        RewardSelection::Capture => "draft.reward_capture",
                        RewardSelection::Replace(_) => "draft.replace_prompt",
                        RewardSelection::Abolish => "draft.abolish_prompt",
                    })
                    .into(),
                DraftPhase::Completed => self.ui("draft.victory").into(),
                DraftPhase::Failed => self.ui("draft.defeated").into(),
                _ => {
                    let stage = run.current_stage().unwrap();
                    format!(
                        "{} · {}",
                        self.data.region_name(stage.region, self.locale),
                        format_rules_summary(stage.rules, self.locale)
                    )
                }
            }
        };
        let inner = render_ff8_panel(frame.buffer_mut(), main, Some(&title), true, theme);
        if picking {
            let offer = run.unwrap().current_offer().unwrap();
            let width = inner.width / 3;
            for (i, id) in offer.into_iter().enumerate() {
                let rect = Rect::new(inner.x + i as u16 * width, inner.y, width, inner.height);
                self.hits.list_rows.push(rect);
                let name = self.data.card_name(id, self.locale);
                let card_inner =
                    render_ff8_panel(frame.buffer_mut(), rect, Some(name), cursor == i, theme);
                let art_h = card_inner.height.saturating_sub(2);
                let art = Rect::new(card_inner.x, card_inner.y, card_inner.width, art_h);
                render_grid_with_backdrop(
                    frame.buffer_mut(),
                    art,
                    self.sprites.get_by_id(id).and_then(|s| s.detail()),
                    CardBackdrop::Blue,
                    theme,
                    self.graphics_mode,
                    true,
                    name,
                );
                let card = self.data.card(id);
                let ranks = crate::widgets::board::format_compact_ranks(
                    card.ranks.up,
                    card.ranks.right,
                    card.ranks.down,
                    card.ranks.left,
                );
                let element = self.ui(crate::data::element_ui_key(card.element));
                for (j, line) in [
                    format!("{} {} {ranks}", self.ui("meta.level"), card.level),
                    format!("[{}] {element}", i + 1),
                ]
                .iter()
                .enumerate()
                {
                    if art.bottom() + (j as u16) < card_inner.bottom() {
                        frame.buffer_mut().set_string(
                            card_inner.x,
                            art.bottom() + j as u16,
                            truncate_ellipsis(line, card_inner.width as usize),
                            style,
                        );
                    }
                }
            }
        } else {
            self.render_choice_rows(frame.buffer_mut(), inner, &labels, cursor, theme);
        }
        let confirm = format!("[Enter] {}", self.ui("action.confirm"));
        let back = format!("[Esc] {}", self.ui("action.back"));
        let specs = [
            ButtonSpec::new(&confirm, theme.positive),
            ButtonSpec::new(&back, theme.border),
        ];
        self.hits.button_rects = render_button_bar(
            frame,
            footer,
            &specs,
            0,
            false,
            ButtonOrientation::Horizontal,
            2,
            theme,
            &self.glyphs(),
        );
    }
}
