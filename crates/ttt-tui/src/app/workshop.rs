// SPDX-License-Identifier: GPL-3.0-only
//! Workshop position editing and asynchronous exact puzzle verification.

use super::*;
use crate::data::{ALL_RULE_FLAGS, rule_flag_label};
use crate::widgets::button_bar::{
    ButtonOrientation, ButtonSpec, render_button_bar, step_next, step_prev,
};
use crate::widgets::render_ff8_panel;
use ratatui::{buffer::Buffer, layout::Rect};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use ttt_ai::{PuzzleVerdict, PuzzleVerificationReport};
use ttt_core::{Element, WorkshopDraft, WorkshopEditor};

pub struct WorkshopUi {
    pub editor: WorkshopEditor,
    pub cursor: usize,
    pub official: u16,
    pub report: Option<PuzzleVerificationReport>,
    previous_mode: Option<MatchMode>,
    job: Option<Receiver<PuzzleVerificationReport>>,
}

impl Default for WorkshopUi {
    fn default() -> Self {
        Self {
            editor: WorkshopEditor::with_draft(
                WorkshopDraft::from_official_puzzle_number(1).expect("official puzzle 1"),
            ),
            cursor: 0,
            official: 1,
            report: None,
            previous_mode: None,
            job: None,
        }
    }
}

#[derive(Clone, Copy)]
enum Field {
    Official,
    Cell(usize),
    Hand(Owner, usize),
    Turn,
    Rule(u8),
    Verify,
    Playtest,
    Undo,
    Redo,
    Copy,
}

impl App {
    pub(super) fn open_workshop(&mut self) {
        self.screen = ScreenMode::Workshop;
    }

    pub(super) fn handle_workshop_key(&mut self, key: KeyEvent) -> bool {
        match key.code {
            KeyCode::Char('p' | 'P') => {
                self.dispatch_action(InputAction::WorkshopPlaytest);
                true
            }
            KeyCode::Char('v' | 'V') => {
                self.start_workshop_verification();
                true
            }
            _ => false,
        }
    }

    fn workshop_side(&self, side: Owner) -> &'static str {
        match side {
            Owner::Player => self.ui("match.player_blue"),
            Owner::Opponent => self.ui("match.opponent_red"),
        }
    }

    fn workshop_fields(&self) -> Vec<(Field, String)> {
        let draft = self.workshop.editor.draft();
        let mut rows = vec![
            (
                Field::Official,
                format!(
                    "{} #{}",
                    self.ui("workshop.clone_official"),
                    self.workshop.official
                ),
            ),
            (
                Field::Turn,
                format!(
                    "{}: {}",
                    self.ui("workshop.turn_to_move"),
                    self.workshop_side(draft.turn)
                ),
            ),
        ];
        rows.extend(draft.board.iter().enumerate().map(|(i, cell)| {
            (
                Field::Cell(i),
                format!(
                    "({},{}) · {}",
                    i / 3 + 1,
                    i % 3 + 1,
                    cell.map_or_else(
                        || self
                            .ui(crate::data::element_ui_key(draft.cell_elements[i]))
                            .to_owned(),
                        |c| format!(
                            "{} {}",
                            self.workshop_side(c.owner),
                            self.card_summary(c.card_id)
                        )
                    )
                ),
            )
        }));
        for side in [Owner::Player, Owner::Opponent] {
            rows.extend(draft.hand(side).iter().enumerate().map(|(slot, &id)| {
                (
                    Field::Hand(side, slot),
                    format!(
                        "{} {} · {}",
                        self.workshop_side(side),
                        slot + 1,
                        self.card_summary(id)
                    ),
                )
            }));
        }
        rows.extend(ALL_RULE_FLAGS.into_iter().map(|flag| {
            (
                Field::Rule(flag),
                format!(
                    "[{}] {}",
                    if draft.rules.has(flag) { "✓" } else { " " },
                    rule_flag_label(flag, self.locale)
                ),
            )
        }));
        rows.extend([
            (Field::Verify, self.ui("workshop.verify_button").into()),
            (Field::Playtest, self.ui("workshop.playtest").into()),
            (Field::Undo, self.ui("workshop.undo").into()),
            (Field::Redo, self.ui("workshop.redo").into()),
            (Field::Copy, self.ui("workshop.export_ttpos").into()),
        ]);
        rows
    }

    pub(super) fn handle_workshop_action(&mut self, action: InputAction) {
        let fields = self.workshop_fields();
        match action {
            InputAction::MoveUp => {
                self.workshop.cursor = step_prev(self.workshop.cursor, fields.len())
            }
            InputAction::MoveDown => {
                self.workshop.cursor = step_next(self.workshop.cursor, fields.len())
            }
            InputAction::MoveLeft | InputAction::MoveRight | InputAction::Confirm => {
                if let Some(&(field, _)) = fields.get(self.workshop.cursor) {
                    self.edit_workshop_field(field, action);
                }
            }
            InputAction::InspectBoard => self.start_workshop_verification(),
            InputAction::WorkshopPlaytest => self.launch_workshop_playtest(),
            InputAction::PrevTab => self.workshop_undo(),
            InputAction::NextTab => self.workshop_redo(),
            InputAction::Cancel => self.screen = ScreenMode::Hub,
            InputAction::Quit => self.should_quit = true,
            _ => {}
        }
    }

    fn invalidate_verification(&mut self) {
        self.workshop.job = None;
        self.workshop.report = None;
    }

    fn workshop_undo(&mut self) {
        if self.workshop.editor.undo() {
            self.invalidate_verification();
        }
    }
    fn workshop_redo(&mut self) {
        if self.workshop.editor.redo() {
            self.invalidate_verification();
        }
    }

    fn edit_workshop_field(&mut self, field: Field, action: InputAction) {
        let confirm = action == InputAction::Confirm;
        let forward = action != InputAction::MoveLeft;
        let step_card = |id: CardId| {
            (usize::from(id) + if forward { 1 } else { ttt_core::CARD_COUNT - 1 })
                .rem_euclid(ttt_core::CARD_COUNT) as CardId
        };
        match field {
            Field::Official if confirm => {
                let draft = WorkshopDraft::from_official_puzzle_number(self.workshop.official)
                    .expect("valid puzzle number");
                self.workshop.editor.edit_replace_draft(draft);
                self.invalidate_verification();
            }
            Field::Official => {
                self.workshop.official = (usize::from(self.workshop.official - 1)
                    + if forward { 1 } else { 31 })
                .rem_euclid(32) as u16
                    + 1;
            }
            Field::Turn => {
                let turn = self.workshop.editor.draft().turn.flip();
                self.workshop.editor.edit_set_turn(turn);
                self.invalidate_verification();
            }
            Field::Rule(flag) => {
                self.workshop.editor.edit_toggle_rule(flag);
                self.invalidate_verification();
            }
            Field::Cell(i) => {
                let result = self.workshop.editor.apply(|draft| {
                    if let Some(mut card) = draft.board[i] {
                        if confirm {
                            card.owner = card.owner.flip();
                        } else {
                            card.card_id = step_card(card.card_id);
                        }
                        draft.set_cell(i as u8, Some(card))?;
                    } else {
                        let elements = [
                            Element::None,
                            Element::Earth,
                            Element::Fire,
                            Element::Water,
                            Element::Poison,
                            Element::Holy,
                            Element::Thunder,
                            Element::Wind,
                            Element::Ice,
                        ];
                        let idx = elements
                            .iter()
                            .position(|&e| e == draft.cell_elements[i])
                            .unwrap();
                        draft.set_element(i as u8, elements[(idx + 1) % elements.len()])?;
                    }
                    Ok(())
                });
                match result {
                    Ok(()) => self.invalidate_verification(),
                    Err(_) => self.push_toast(self.ui("workshop.invalid")),
                }
            }
            Field::Hand(side, slot) => {
                let mut hand = self.workshop.editor.draft().hand(side).to_vec();
                hand[slot] = step_card(hand[slot]);
                match self.workshop.editor.edit_set_hand(side, hand) {
                    Ok(()) => self.invalidate_verification(),
                    Err(_) => self.push_toast(self.ui("workshop.invalid")),
                }
            }
            Field::Verify if confirm => self.start_workshop_verification(),
            Field::Playtest if confirm => self.dispatch_action(InputAction::WorkshopPlaytest),
            Field::Undo if confirm => self.workshop_undo(),
            Field::Redo if confirm => self.workshop_redo(),
            Field::Copy if confirm => match self.workshop.editor.draft().to_ttpos_string() {
                Ok(pos) => self.copy_to_clipboard(&pos),
                Err(_) => self.push_toast(self.ui("workshop.invalid")),
            },
            _ => {}
        }
    }

    pub(super) fn start_workshop_verification(&mut self) {
        if self.workshop.job.is_some() {
            return;
        }
        let state = match self.workshop.editor.draft().to_match_state(1) {
            Ok(state) => state,
            Err(_) => {
                self.push_toast(self.ui("workshop.invalid"));
                return;
            }
        };
        let view = state.to_bot_view(state.turn());
        let catalog = self.data.catalog;
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(ttt_ai::verify_puzzle(&view, catalog, 3_000));
        });
        self.workshop.job = Some(rx);
        self.workshop.report = None;
    }

    pub(super) fn tick_workshop(&mut self) {
        if let Some(job) = &self.workshop.job {
            match job.try_recv() {
                Ok(report) => {
                    self.workshop.report = Some(report);
                    self.workshop.job = None;
                }
                Err(TryRecvError::Disconnected) => {
                    self.workshop.job = None;
                    self.push_toast(self.ui("workshop.verify_unknown"));
                }
                Err(TryRecvError::Empty) => {}
            }
        }
    }

    pub(super) fn activate_workshop_footer(&mut self, idx: usize) {
        match idx {
            0 => self.handle_workshop_action(InputAction::InspectBoard),
            1 => self.handle_workshop_action(InputAction::PrevTab),
            2 => self.handle_workshop_action(InputAction::NextTab),
            4 => self.dispatch_action(InputAction::WorkshopPlaytest),
            _ => self.handle_workshop_action(InputAction::Cancel),
        }
    }

    pub(super) fn launch_workshop_playtest(&mut self) {
        let state = match self
            .workshop
            .editor
            .draft()
            .to_match_state(self.match_seed_counter)
        {
            Ok(state) => state,
            Err(_) => {
                self.push_toast(self.ui("workshop.invalid"));
                return;
            }
        };
        self.workshop
            .previous_mode
            .get_or_insert(self.quick_cfg.mode);
        self.quick_cfg.mode = MatchMode::VsAi(AiDifficulty::SeeD);
        self.launch_match_state(
            state,
            ActiveMatchContext::WorkshopPlaytest,
            self.ui("workshop.playtest").to_owned(),
        );
    }

    pub(super) fn finish_workshop_playtest(&mut self, outcome: ttt_core::MatchOutcome) {
        let label = match outcome {
            ttt_core::MatchOutcome::Win(Owner::Player) => self.ui("match.you_win"),
            ttt_core::MatchOutcome::Win(Owner::Opponent) => self.ui("match.you_lose"),
            ttt_core::MatchOutcome::Draw => self.ui("match.draw"),
        };
        self.leave_workshop_playtest();
        self.push_toast(label);
    }

    pub(super) fn leave_workshop_playtest(&mut self) {
        if let Some(mode) = self.workshop.previous_mode.take() {
            self.quick_cfg.mode = mode;
        }
        self.match_context = ActiveMatchContext::QuickMatch;
        self.match_state = None;
        self.presenter.reset();
        self.ai_job = None;
        self.multipv_job = None;
        self.multipv_result = None;
        self.screen = ScreenMode::Workshop;
    }

    fn render_workshop_report(&self, buf: &mut Buffer, area: Rect, theme: &ThemePalette) {
        let inner = render_ff8_panel(
            buf,
            area,
            Some(self.ui("workshop.verify_button")),
            true,
            theme,
        );
        let draft = self.workshop.editor.draft();
        let mut lines = vec![draft.effective_title(self.locale)];
        if self.workshop.job.is_some() {
            lines.push(format!(
                "{} {}",
                self.ui("workshop.verify_running"),
                [".", "..", "..."][(self.anim_clock_ms / 300 % 3) as usize]
            ));
        } else if let Some(report) = &self.workshop.report {
            let verdict = match report.verdict {
                PuzzleVerdict::ForcedWin => "workshop.verify_win",
                PuzzleVerdict::ForcedDraw => "workshop.verify_draw",
                PuzzleVerdict::ForcedLoss => "workshop.verify_loss",
                PuzzleVerdict::Unresolved => "workshop.verify_unknown",
            };
            lines.push(format!("◆ {}", self.ui(verdict)));
            if report.verdict == PuzzleVerdict::ForcedWin {
                lines.push(
                    self.ui(if report.is_unique_winning_move {
                        "workshop.verify_unique"
                    } else {
                        "workshop.verify_multiple"
                    })
                    .into(),
                );
            }
            lines.push(format!(
                "{}: {}",
                self.ui("workshop.verify_stars"),
                "★".repeat(report.suggested_stars as usize)
            ));
            if let Some(mv) = report.best_move {
                let card = draft.hand(draft.turn)[usize::from(mv.hand_slot)];
                lines.push(self.ui("workshop.verify_best_move").into());
                lines.push(format!(
                    "{} → ({},{})",
                    self.card_summary(card),
                    mv.cell / 3 + 1,
                    mv.cell % 3 + 1
                ));
            }
            lines.push(format!(
                "Δ {}",
                report
                    .best_score_diff
                    .map_or("—".into(), |d| format!("{d:+.2}"))
            ));
            lines.push(format!("{} ms", report.elapsed_ms));
        } else {
            let issues = draft.validate();
            lines.push(
                self.ui(if issues.is_empty() {
                    "workshop.valid"
                } else {
                    "workshop.invalid"
                })
                .into(),
            );
            lines.extend(issues.iter().map(|issue| {
                self.ui(&format!("workshop.issue_{}", issue.code()))
                    .to_owned()
            }));
            lines.push(self.ui("workshop.subtitle").into());
        }
        let style = Style::default().fg(theme.text).bg(theme.panel_bg);
        let mut y = inner.y;
        for line in lines {
            for row in super::tutorial::wrap_text_cols(&line, inner.width as usize) {
                if y >= inner.bottom() {
                    return;
                }
                buf.set_string(
                    inner.x,
                    y,
                    truncate_ellipsis(&row, inner.width as usize),
                    style,
                );
                y += 1;
            }
        }
    }

    pub(super) fn render_workshop(&mut self, frame: &mut Frame, area: Rect, theme: &ThemePalette) {
        let footer = Rect::new(area.x, area.bottom() - 3, area.width, 3);
        let body = Rect::new(area.x, area.y, area.width, area.height - 3);
        let left_w = body.width * 53 / 100;
        let editor = render_ff8_panel(
            frame.buffer_mut(),
            Rect::new(body.x, body.y, left_w, body.height),
            Some(self.ui("workshop.title")),
            true,
            theme,
        );
        let rows: Vec<_> = self.workshop_fields().into_iter().map(|(_, s)| s).collect();
        self.workshop.cursor = self.workshop.cursor.min(rows.len() - 1);
        self.render_choice_rows(
            frame.buffer_mut(),
            editor,
            &rows,
            self.workshop.cursor,
            theme,
        );
        self.render_workshop_report(
            frame.buffer_mut(),
            Rect::new(body.x + left_w, body.y, body.width - left_w, body.height),
            theme,
        );
        let verify = format!(
            "{} {}",
            self.ui("workshop.verify_button"),
            if self.glyphs().is_gamepad() {
                self.glyphs().inspect().to_owned()
            } else {
                "[V]".to_string()
            }
        );
        let back = format!("[Esc] {}", self.ui("action.back"));
        let specs = [
            ButtonSpec::new(&verify, theme.positive).enabled(self.workshop.job.is_none()),
            ButtonSpec::new(self.ui("workshop.undo"), theme.accent)
                .enabled(self.workshop.editor.can_undo()),
            ButtonSpec::new(self.ui("workshop.redo"), theme.accent)
                .enabled(self.workshop.editor.can_redo()),
            ButtonSpec::new(&back, theme.border),
            ButtonSpec::new(self.ui("workshop.playtest"), theme.player_blue)
                .enabled(self.workshop.editor.draft().is_playable()),
        ];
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
}
