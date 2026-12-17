// SPDX-License-Identifier: GPL-3.0-only
//! Balamb Garden 5-Lesson Interactive Triple Triad Tutorial UI (`app/tutorial.rs`).
//!
//! Driven strictly by `ttt_core::tutorial` (`TutorialCatalog`, `TutorialSession`,
//! `TutorialProgress`, `CoachingFeedback`):
//! - Lesson select view (`TutorialView::Select`): left 5-lesson list + right 3-section briefing
//! - Interactive classroom view (`TutorialView::Play`): reuses uniform 3×3 board & non-blocking
//!   `MatchPresenter`, highlights recommended hand slot & target cell, displays 4-language
//!   instructor bubbles and gentle `CoachingFeedback` on deviations, and persists graduation
//!   progress with a 1-click launch straight into Career World Tour.

use super::*;
use crate::data::format_rules_summary;
use crate::presenter::{MatchPresenter, PresenterCommand};
use crate::widgets::{
    board::{BoardRenderParams, LayoutBreakpoint, PlacementPreview, render_board},
    button_bar::{ButtonOrientation, ButtonSpec, render_button_bar, step_next, step_prev},
    draw_centered_text,
    hand::{HandRenderParams, render_hand_panel},
    render_ff8_panel, tr4, truncate_ellipsis,
};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Modifier, Style},
};
use ttt_core::{
    CellIdx, CoachingFeedback, LocalizedText, MoveAction, MoveResolution, Owner, TTPos,
    TUTORIAL_LESSON_COUNT, TutorialCatalog, TutorialSession, TutorialStepResult, element_modifier,
    resolve_placement,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TutorialView {
    #[default]
    Select,
    Play,
}

#[derive(Debug, Clone)]
pub struct TutorialUiState {
    pub view: TutorialView,
    pub lesson_cursor: usize,
    pub session: Option<TutorialSession>,
    pub presenter: MatchPresenter,
    pub pending_opp_reply: Option<MoveResolution>,
    pub play_state: PlayInputState,
    pub hand_cursor: usize,
    pub locked_hand_slot: Option<usize>,
    pub board_cursor: CellIdx,
    pub coaching: Option<CoachingFeedback>,
    pub last_success_note: Option<LocalizedText>,
    pub complete_cursor: usize,
}

impl Default for TutorialUiState {
    fn default() -> Self {
        Self {
            view: TutorialView::Select,
            lesson_cursor: 0,
            session: None,
            presenter: MatchPresenter::new(),
            pending_opp_reply: None,
            play_state: PlayInputState::SelectCard,
            hand_cursor: 0,
            locked_hand_slot: None,
            board_cursor: 4,
            coaching: None,
            last_success_note: None,
            complete_cursor: 0,
        }
    }
}

impl App {
    pub fn open_tutorial(&mut self, return_to: ScreenMode) {
        self.prev_screen_before_tutorial = return_to;
        self.tutorial.view = TutorialView::Select;
        if let Some(next_idx) = self.tutorial_progress.next_incomplete_lesson() {
            self.tutorial.lesson_cursor = next_idx;
        } else {
            self.tutorial.lesson_cursor = 0;
        }
        self.screen = ScreenMode::Tutorial;
    }

    pub fn start_tutorial_lesson(&mut self, lesson_idx: usize) {
        let idx = lesson_idx.min(TUTORIAL_LESSON_COUNT.saturating_sub(1));
        match TutorialSession::new(idx) {
            Ok(session) => {
                self.tutorial.lesson_cursor = idx;
                self.tutorial.view = TutorialView::Play;
                self.tutorial.presenter.reset();
                self.tutorial.pending_opp_reply = None;
                self.tutorial.coaching = None;
                self.tutorial.last_success_note = None;
                self.tutorial.complete_cursor = 0;
                self.tutorial.session = Some(session);
                self.sync_tutorial_cursors();
            }
            Err(err) => {
                self.push_toast(format!(
                    "{} {err}",
                    tr4(
                        self.locale,
                        "教学错误：",
                        "教學錯誤：",
                        "Tutorial error:",
                        "チュートリアルエラー："
                    )
                ));
            }
        }
    }

    fn sync_tutorial_cursors(&mut self) {
        self.tutorial.play_state = PlayInputState::SelectCard;
        self.tutorial.locked_hand_slot = None;
        if let Some(ref session) = self.tutorial.session {
            let hand_len = session.state().hand(Owner::Player).len();
            if let Some(expected) = session.expected_move() {
                if usize::from(expected.hand_slot) < hand_len {
                    self.tutorial.hand_cursor = usize::from(expected.hand_slot);
                } else {
                    self.tutorial.hand_cursor = 0;
                }
                self.tutorial.board_cursor = expected.cell;
            } else {
                self.tutorial.hand_cursor = 0;
            }
        }
    }

    pub(super) fn tick_tutorial(&mut self, dt: Duration) {
        if self.tutorial.view != TutorialView::Play || !matches!(self.modal, ActiveModal::None) {
            return;
        }
        let speed = self.controls.anim_speed;
        if let Some(PresenterCommand::MovePresentationFinished) =
            self.tutorial.presenter.tick(dt, speed)
        {
            self.on_tutorial_anim_beat_finished();
        }
    }

    fn drain_tutorial_instant_anim(&mut self) {
        if self.controls.anim_speed != crate::input::AnimSpeed::Instant {
            return;
        }
        for _ in 0..16 {
            if !self.tutorial.presenter.is_blocking() {
                break;
            }
            if let Some(PresenterCommand::MovePresentationFinished) = self
                .tutorial
                .presenter
                .tick(Duration::ZERO, crate::input::AnimSpeed::Instant)
            {
                self.on_tutorial_anim_beat_finished();
            }
        }
    }

    fn on_tutorial_anim_beat_finished(&mut self) {
        if let Some(opp_res) = self.tutorial.pending_opp_reply.take() {
            self.tutorial
                .presenter
                .start_move_resolution(opp_res, self.controls.anim_speed);
            self.drain_tutorial_instant_anim();
            return;
        }
        if let Some(ref session) = self.tutorial.session
            && !session.is_completed()
        {
            self.sync_tutorial_cursors();
        }
    }

    pub fn submit_tutorial_move(&mut self, action: MoveAction) {
        let Some(ref mut session) = self.tutorial.session else {
            return;
        };
        if session.is_completed() {
            return;
        }
        match session.apply_move(action, self.data.catalog) {
            Ok(TutorialStepResult::GuidedRetry(feedback)) => {
                self.tutorial.coaching = Some(feedback);
                // Keep player in SelectCard if wrong slot, or PlaceCard if wrong cell
                if matches!(feedback, CoachingFeedback::WrongHandSlot { .. }) {
                    self.tutorial.locked_hand_slot = None;
                    self.tutorial.play_state = PlayInputState::SelectCard;
                }
            }
            Ok(TutorialStepResult::Accepted {
                player_resolution,
                opp_reply,
                success_note,
                lesson_completed,
                ..
            }) => {
                self.tutorial.coaching = None;
                self.tutorial.last_success_note = Some(success_note);
                self.tutorial.locked_hand_slot = None;
                self.tutorial.play_state = PlayInputState::SelectCard;
                self.tutorial.pending_opp_reply = opp_reply.map(|(_, res)| res);

                if lesson_completed {
                    let idx = usize::from(session.lesson().index);
                    self.tutorial_progress.mark_completed(idx);
                    self.tutorial.complete_cursor = 0;
                    self.save_settings_quietly();
                }

                self.tutorial
                    .presenter
                    .start_move_resolution(player_resolution, self.controls.anim_speed);
                self.drain_tutorial_instant_anim();
            }
            Err(err) => {
                self.push_toast(format!(
                    "{} {err}",
                    tr4(
                        self.locale,
                        "教学落子无效：",
                        "教學落子無效：",
                        "Tutorial move error:",
                        "チュートリアル無効な手："
                    )
                ));
            }
        }
    }

    pub(super) fn handle_tutorial_action(&mut self, action: InputAction) {
        match self.tutorial.view {
            TutorialView::Select => self.handle_tutorial_select_action(action),
            TutorialView::Play => self.handle_tutorial_play_action(action),
        }
    }

    fn handle_tutorial_select_action(&mut self, action: InputAction) {
        match action {
            InputAction::MoveUp => {
                self.tutorial.lesson_cursor =
                    step_prev(self.tutorial.lesson_cursor, TUTORIAL_LESSON_COUNT);
            }
            InputAction::MoveDown => {
                self.tutorial.lesson_cursor =
                    step_next(self.tutorial.lesson_cursor, TUTORIAL_LESSON_COUNT);
            }
            InputAction::Confirm => {
                let idx = self.tutorial.lesson_cursor;
                self.start_tutorial_lesson(idx);
            }
            InputAction::Cancel => self.screen = self.prev_screen_before_tutorial,
            InputAction::Quit => self.should_quit = true,
            _ => {}
        }
    }

    fn handle_tutorial_play_action(&mut self, action: InputAction) {
        if self.tutorial.presenter.is_blocking() {
            if action == InputAction::Confirm
                && let Some(PresenterCommand::MovePresentationFinished) =
                    self.tutorial.presenter.skip_current()
            {
                self.on_tutorial_anim_beat_finished();
            } else if action == InputAction::Cancel {
                self.tutorial.view = TutorialView::Select;
            }
            return;
        }

        let completed = self
            .tutorial
            .session
            .as_ref()
            .is_some_and(TutorialSession::is_completed);
        if completed {
            match action {
                InputAction::MoveLeft | InputAction::MoveUp => {
                    self.tutorial.complete_cursor = step_prev(self.tutorial.complete_cursor, 3);
                }
                InputAction::MoveRight | InputAction::MoveDown => {
                    self.tutorial.complete_cursor = step_next(self.tutorial.complete_cursor, 3);
                }
                InputAction::Confirm => {
                    self.activate_tutorial_complete_button(self.tutorial.complete_cursor);
                }
                InputAction::Cancel => self.tutorial.view = TutorialView::Select,
                InputAction::Quit => self.should_quit = true,
                _ => {}
            }
            return;
        }

        let hand_len = self
            .tutorial
            .session
            .as_ref()
            .map(|s| s.state().hand(Owner::Player).len())
            .unwrap_or(0);

        match self.tutorial.play_state {
            PlayInputState::SelectCard => match action {
                InputAction::MoveUp => {
                    if hand_len > 0 {
                        self.tutorial.hand_cursor = step_prev(self.tutorial.hand_cursor, hand_len);
                    }
                }
                InputAction::MoveDown => {
                    if hand_len > 0 {
                        self.tutorial.hand_cursor = step_next(self.tutorial.hand_cursor, hand_len);
                    }
                }
                InputAction::SelectSlot(slot) if slot < hand_len => {
                    self.tutorial.hand_cursor = slot;
                    self.lock_tutorial_card();
                }
                InputAction::Confirm => self.lock_tutorial_card(),
                InputAction::InspectBoard => {
                    self.tutorial.play_state = PlayInputState::InspectBoard;
                }
                InputAction::Cancel => self.tutorial.view = TutorialView::Select,
                InputAction::Quit => self.should_quit = true,
                _ => {}
            },
            PlayInputState::PlaceCard => match action {
                InputAction::MoveUp => {
                    self.tutorial.board_cursor =
                        move_board_cursor(self.tutorial.board_cursor, 0, -1);
                }
                InputAction::MoveDown => {
                    self.tutorial.board_cursor =
                        move_board_cursor(self.tutorial.board_cursor, 0, 1);
                }
                InputAction::MoveLeft => {
                    self.tutorial.board_cursor =
                        move_board_cursor(self.tutorial.board_cursor, -1, 0);
                }
                InputAction::MoveRight => {
                    self.tutorial.board_cursor =
                        move_board_cursor(self.tutorial.board_cursor, 1, 0);
                }
                InputAction::Confirm => {
                    if let Some(slot) = self.tutorial.locked_hand_slot {
                        self.submit_tutorial_move(MoveAction {
                            hand_slot: slot as u8,
                            cell: self.tutorial.board_cursor,
                        });
                    }
                }
                InputAction::Cancel => {
                    self.tutorial.locked_hand_slot = None;
                    self.tutorial.play_state = PlayInputState::SelectCard;
                }
                InputAction::Quit => self.should_quit = true,
                _ => {}
            },
            PlayInputState::InspectBoard => match action {
                InputAction::MoveUp => {
                    self.tutorial.board_cursor =
                        move_board_cursor(self.tutorial.board_cursor, 0, -1);
                }
                InputAction::MoveDown => {
                    self.tutorial.board_cursor =
                        move_board_cursor(self.tutorial.board_cursor, 0, 1);
                }
                InputAction::MoveLeft => {
                    self.tutorial.board_cursor =
                        move_board_cursor(self.tutorial.board_cursor, -1, 0);
                }
                InputAction::MoveRight => {
                    self.tutorial.board_cursor =
                        move_board_cursor(self.tutorial.board_cursor, 1, 0);
                }
                InputAction::InspectBoard | InputAction::Cancel | InputAction::Confirm => {
                    self.tutorial.play_state = PlayInputState::SelectCard;
                }
                InputAction::Quit => self.should_quit = true,
                _ => {}
            },
        }
    }

    pub(super) fn lock_tutorial_card(&mut self) {
        let Some(ref session) = self.tutorial.session else {
            return;
        };
        let hand_len = session.state().hand(Owner::Player).len();
        if hand_len == 0 {
            return;
        }
        let slot = self.tutorial.hand_cursor.min(hand_len - 1);
        // Gentle early feedback if the player locks the wrong card slot!
        if let Some(step) = session.current_step()
            && slot as u8 != step.expected_move.hand_slot
        {
            self.tutorial.coaching = Some(CoachingFeedback::WrongHandSlot {
                expected_slot: step.expected_move.hand_slot,
                expected_cell: step.expected_move.cell,
                message: step.wrong_slot_hint,
            });
            return;
        }
        self.tutorial.coaching = None;
        self.tutorial.locked_hand_slot = Some(slot);
        self.tutorial.play_state = PlayInputState::PlaceCard;
    }

    pub(super) fn activate_tutorial_complete_button(&mut self, idx: usize) {
        let cur_idx = self
            .tutorial
            .session
            .as_ref()
            .map(|s| usize::from(s.lesson().index))
            .unwrap_or(self.tutorial.lesson_cursor);
        let has_next = cur_idx + 1 < TUTORIAL_LESSON_COUNT;
        match idx {
            0 => {
                if has_next {
                    self.start_tutorial_lesson(cur_idx + 1);
                } else {
                    self.open_career_world();
                }
            }
            1 => self.start_tutorial_lesson(cur_idx),
            _ => self.tutorial.view = TutorialView::Select,
        }
    }

    pub(super) fn activate_tutorial_play_footer(&mut self, idx: usize) {
        match idx {
            0 => {
                if let Some(ref session) = self.tutorial.session
                    && let Some(expected) = session.expected_move()
                {
                    self.tutorial.hand_cursor = usize::from(expected.hand_slot);
                    self.tutorial.board_cursor = expected.cell;
                    self.push_toast(tr4(
                        self.locale,
                        "已将光标定位至推荐手牌与落子格！",
                        "已將游標定位至推薦手牌與落子格！",
                        "Cursor snapped to the recommended card & target cell!",
                        "推奨カードと配置先へカーソルを合わせました！",
                    ));
                }
            }
            1 => {
                let idx = self.tutorial.lesson_cursor;
                self.start_tutorial_lesson(idx);
            }
            2 => self.dispatch_action(InputAction::ToggleRenderMode),
            _ => self.tutorial.view = TutorialView::Select,
        }
    }

    fn tutorial_placement_preview(&self) -> Option<PlacementPreview> {
        let session = self.tutorial.session.as_ref()?;
        if self.tutorial.play_state != PlayInputState::PlaceCard {
            return None;
        }
        let slot = self.tutorial.locked_hand_slot?;
        let st = session.state();
        if st.board()[usize::from(self.tutorial.board_cursor)].is_some() {
            return None;
        }
        let entry = st.hand(Owner::Player).get(slot)?;
        let card = self.data.card(entry.card_id);
        let mut board_copy = *st.board();
        let outcome = resolve_placement(
            &mut board_copy,
            st.cell_elements(),
            st.rules(),
            st.profile(),
            Owner::Player,
            entry.initial_owner,
            entry.card_id,
            self.tutorial.board_cursor,
            self.data.catalog,
        );
        let emod = element_modifier(
            st.rules(),
            card.element,
            st.cell_elements()[usize::from(self.tutorial.board_cursor)],
        );
        let mut captured: Vec<CellIdx> = outcome.initial_flips.iter().map(|f| f.cell).collect();
        let mut combo_count = 0usize;
        for w in &outcome.combo_waves {
            combo_count += w.len();
            for f in w {
                captured.push(f.cell);
            }
        }
        Some(PlacementPreview {
            target_cell: self.tutorial.board_cursor,
            element_mod: emod,
            captured_cells: captured,
            triggers_same: outcome.triggered_same,
            triggers_plus: outcome.triggered_plus,
            combo_count,
        })
    }

    pub(super) fn render_tutorial(&mut self, frame: &mut Frame, area: Rect, theme: &ThemePalette) {
        match self.tutorial.view {
            TutorialView::Select => self.render_tutorial_select(frame, area, theme),
            TutorialView::Play => self.render_tutorial_play(frame, area, theme),
        }
    }

    fn render_tutorial_select(&mut self, frame: &mut Frame, area: Rect, theme: &ThemePalette) {
        let glyphs = self.glyphs();
        let header_h = 3u16;
        let footer_h = 3u16;
        let body_h = area.height.saturating_sub(header_h + footer_h);
        let header = Rect::new(area.x, area.y, area.width, header_h);
        let body = Rect::new(area.x, area.y + header_h, area.width, body_h);
        let footer = Rect::new(area.x, area.y + header_h + body_h, area.width, footer_h);

        let done_count = self.tutorial_progress.completed_count();
        let grad_tag = if self.tutorial_progress.is_all_completed() {
            tr4(
                self.locale,
                "★ 巴拉姆学园牌手毕业！",
                "★ 巴拉姆學園牌手畢業！",
                "★ Balamb Garden Graduate!",
                "★ バラムガーデン卒業！",
            )
        } else {
            tr4(
                self.locale,
                "按顺序掌握 FFVIII 九宫幻卡全部核心规则",
                "按順序掌握 FFVIII 九宮幻卡全部核心規則",
                "Master every canonical FFVIII Triple Triad mechanic step-by-step",
                "FFVIII トリプルトライアドの基本〜応用ルールを段階習得",
            )
        };
        let h_title = format!(
            "{} ({done_count}/{TUTORIAL_LESSON_COUNT})",
            tr4(
                self.locale,
                "巴拉姆学园 · 5 课互动教学",
                "巴拉姆學園 · 5 課互動教學",
                "Balamb Garden · 5-Lesson Interactive Tutorial",
                "バラムガーデン · 全5課チュートリアル",
            )
        );
        let h_inner = render_ff8_panel(frame.buffer_mut(), header, Some(&h_title), true, theme);
        if h_inner.height >= 1 {
            frame.buffer_mut().set_string(
                h_inner.x + 1,
                h_inner.y,
                truncate_ellipsis(grad_tag, h_inner.width.saturating_sub(2) as usize),
                Style::default()
                    .fg(if self.tutorial_progress.is_all_completed() {
                        theme.positive
                    } else {
                        theme.accent_alt
                    })
                    .bg(theme.panel_bg)
                    .add_modifier(Modifier::BOLD),
            );
        }

        let left_w = (body.width * 46 / 100).clamp(32, 54).min(body.width);
        let left = Rect::new(body.x, body.y, left_w, body.height);
        let right = Rect::new(
            body.x + left_w,
            body.y,
            body.width.saturating_sub(left_w),
            body.height,
        );

        let catalog = TutorialCatalog::canonical();
        let lessons = catalog.lessons();
        let l_inner = render_ff8_panel(
            frame.buffer_mut(),
            left,
            Some(tr4(
                self.locale,
                "课程目录 (↑↓ 选择 · Enter 开课)",
                "課程目錄 (↑↓ 選擇 · Enter 開課)",
                "Curriculum (Up/Dn Select · Enter Start)",
                "カリキュラム (↑↓選択 · Enter開始)",
            )),
            true,
            theme,
        );

        let buf = frame.buffer_mut();
        let row_step: u16 = if l_inner.height >= 12 { 2 } else { 1 };
        for (idx, lesson) in lessons.iter().enumerate() {
            let y = l_inner.y + (idx as u16) * row_step + u16::from(row_step > 1);
            if y >= l_inner.y + l_inner.height {
                break;
            }
            let r = Rect::new(l_inner.x, y, l_inner.width, 1);
            self.hits.list_rows.push(r);
            let sel = idx == self.tutorial.lesson_cursor;
            let done = self.tutorial_progress.is_lesson_completed(idx);
            let bg = if sel { theme.select_bg } else { theme.panel_bg };
            let st = if sel {
                Style::default()
                    .fg(theme.select_fg)
                    .bg(bg)
                    .add_modifier(Modifier::BOLD)
            } else if done {
                Style::default().fg(theme.positive).bg(bg)
            } else {
                Style::default().fg(theme.text).bg(bg)
            };
            for x in r.x..(r.x + r.width) {
                buf[(x, y)].set_symbol(" ").set_style(st);
            }
            let ptr = if sel { "☞ " } else { "  " };
            let mark = if done { "✓" } else { "○" };
            let line = format!(
                "{ptr}{mark} {:02}. {}",
                idx + 1,
                lesson.title.get(self.locale)
            );
            buf.set_string(r.x, y, truncate_ellipsis(&line, r.width as usize), st);
        }

        // Right 3-section lesson briefing
        let r_inner = render_ff8_panel(
            buf,
            right,
            Some(tr4(
                self.locale,
                "课程简报与教学要点",
                "課程簡報與教學要點",
                "Lesson Briefing & Objectives",
                "レッスン概要・習得ポイント",
            )),
            false,
            theme,
        );
        if let Some(lesson) = lessons.get(self.tutorial.lesson_cursor) {
            let mut cy = r_inner.y;
            let max_y = r_inner.y + r_inner.height;
            let max_w = r_inner.width.saturating_sub(2) as usize;
            let done = self
                .tutorial_progress
                .is_lesson_completed(self.tutorial.lesson_cursor);

            // Section 1: Identity & completion badge
            let badge = if done {
                tr4(
                    self.locale,
                    "[✓ 已完成]",
                    "[✓ 已完成]",
                    "[✓ COMPLETED]",
                    "[✓ 修了済]",
                )
            } else {
                tr4(
                    self.locale,
                    "[○ 待修习]",
                    "[○ 待修習]",
                    "[○ INCOMPLETE]",
                    "[○ 未修了]",
                )
            };
            if cy < max_y {
                let hdr = format!("{}  {badge}", lesson.title.get(self.locale));
                buf.set_string(
                    r_inner.x + 1,
                    cy,
                    truncate_ellipsis(&hdr, max_w),
                    Style::default()
                        .fg(theme.accent)
                        .bg(theme.panel_bg)
                        .add_modifier(Modifier::BOLD),
                );
                cy += 1;
            }
            if cy < max_y {
                buf.set_string(
                    r_inner.x + 1,
                    cy,
                    truncate_ellipsis(lesson.subtitle.get(self.locale), max_w),
                    Style::default().fg(theme.accent_alt).bg(theme.panel_bg),
                );
                cy += 2;
            }

            // Section 2: Rules & step count
            if let Ok(pos) = TTPos::parse(lesson.initial_ttpos)
                && cy < max_y
            {
                let rule_line = format!(
                    "{}: {}  │  {}: {}",
                    tr4(
                        self.locale,
                        "本课规则",
                        "本課規則",
                        "Lesson Rules",
                        "適用ルール"
                    ),
                    format_rules_summary(pos.rules, self.locale),
                    tr4(
                        self.locale,
                        "演练步数",
                        "演練步數",
                        "Guided Steps",
                        "演習ステップ"
                    ),
                    lesson.steps.len(),
                );
                buf.set_string(
                    r_inner.x + 1,
                    cy,
                    truncate_ellipsis(&rule_line, max_w),
                    Style::default().fg(theme.warning).bg(theme.panel_bg),
                );
                cy += 2;
            }

            // Section 3: Summary text wrapped cleanly
            for line in wrap_text_cols(lesson.summary.get(self.locale), max_w) {
                if cy >= max_y.saturating_sub(2) {
                    break;
                }
                buf.set_string(
                    r_inner.x + 1,
                    cy,
                    line,
                    Style::default().fg(theme.text).bg(theme.panel_bg_alt),
                );
                cy += 1;
            }

            if self.tutorial_progress.is_all_completed() && cy + 1 < max_y {
                let grad_tip = tr4(
                    self.locale,
                    "★ 你已完成全部 5 课教学！按下方「进入职业生涯」立即开启 8 地区世界巡礼！",
                    "★ 你已完成全部 5 課教學！按下方「進入職業生涯」立即開啟 8 地區世界巡禮！",
                    "★ All 5 lessons cleared! Jump straight into the 8-Region Career World Tour below!",
                    "★ 全5課クリア達成！下のボタンから8地域キャリア巡礼へ出発しよう！",
                );
                buf.set_string(
                    r_inner.x + 1,
                    max_y - 1,
                    truncate_ellipsis(grad_tip, max_w),
                    Style::default()
                        .fg(theme.positive)
                        .bg(theme.panel_bg_alt)
                        .add_modifier(Modifier::BOLD),
                );
            }
        }

        let specs = [
            ButtonSpec::new(
                tr4(
                    self.locale,
                    "[Enter] 开始本课",
                    "[Enter] 開始本課",
                    "[Enter] Start Lesson",
                    "[Enter] 受講開始",
                ),
                theme.positive,
            ),
            ButtonSpec::new(
                tr4(
                    self.locale,
                    "[C] 进入职业生涯",
                    "[C] 進入職業生涯",
                    "[C] Go to Career",
                    "[C] キャリアへ",
                ),
                theme.accent,
            ),
            ButtonSpec::new(
                tr4(
                    self.locale,
                    "[Esc] 返回",
                    "[Esc] 返回",
                    "[Esc] Back",
                    "[Esc] 戻る",
                ),
                theme.border,
            ),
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
            &glyphs,
        );
    }

    fn render_tutorial_play(&mut self, frame: &mut Frame, area: Rect, theme: &ThemePalette) {
        let Some(session) = self.tutorial.session.clone() else {
            self.tutorial.view = TutorialView::Select;
            return;
        };
        let glyphs = self.glyphs();
        let bp = LayoutBreakpoint::classify(area.width, area.height);
        let lesson = session.lesson();
        let st = session.state();

        let hud_h = if matches!(bp, LayoutBreakpoint::L0Compact) {
            2u16
        } else {
            3u16
        };
        let coach_h = if matches!(bp, LayoutBreakpoint::L0Compact) {
            3u16
        } else {
            4u16
        };
        let footer_h = 3u16;
        let body_h = area.height.saturating_sub(hud_h + coach_h + footer_h);

        let hud_rect = Rect::new(area.x, area.y, area.width, hud_h);
        let coach_rect = Rect::new(area.x, area.y + hud_h, area.width, coach_h);
        let body_rect = Rect::new(area.x, area.y + hud_h + coach_h, area.width, body_h);
        let footer_rect = Rect::new(
            area.x,
            area.y + hud_h + coach_h + body_h,
            area.width,
            footer_h,
        );

        // 1. Top Lesson HUD
        let sp = st.score(Owner::Player);
        let so = st.score(Owner::Opponent);
        let step_num = (session.current_step_index() + 1).min(lesson.steps.len());
        let hud_title = format!(
            "{} {}/{} · {} · {}/{}",
            tr4(
                self.locale,
                "巴拉姆教学",
                "巴拉姆教學",
                "Tutorial",
                "チュートリアル"
            ),
            lesson.index + 1,
            TUTORIAL_LESSON_COUNT,
            lesson.title.get(self.locale),
            step_num,
            lesson.steps.len(),
        );
        let preview = self.tutorial_placement_preview();
        let expected_move = session.expected_move();

        {
            let buf = frame.buffer_mut();
            let h_inner = render_ff8_panel(buf, hud_rect, Some(&hud_title), true, theme);
            if h_inner.height >= 1 {
                let status = format!(
                    " {}  │  ◆ {}: {so} : {sp} :{} ■",
                    format_rules_summary(st.rules(), self.locale),
                    tr4(self.locale, "红", "紅", "RED", "赤"),
                    tr4(self.locale, "蓝", "藍", "BLUE", "青"),
                );
                buf.set_string(
                    h_inner.x,
                    h_inner.y,
                    truncate_ellipsis(&status, h_inner.width as usize),
                    Style::default()
                        .fg(theme.status_fg)
                        .bg(theme.panel_bg)
                        .add_modifier(Modifier::BOLD),
                );
            }

            // 2. Coaching Callout Bubble (gentle feedback > step prompt > success note)
            let (coach_title, coach_text, coach_fg) = if let Some(fb) = self.tutorial.coaching {
                (
                    tr4(
                        self.locale,
                        "⚠ 教官纠偏提示",
                        "⚠ 教官糾偏提示",
                        "⚠ Instructor Coaching",
                        "⚠ 教官アドバイス",
                    ),
                    fb.message().get(self.locale),
                    theme.warning,
                )
            } else if let Some(step) = session.current_step() {
                (
                    tr4(
                        self.locale,
                        "★ 巴拉姆教官引导",
                        "★ 巴拉姆教官引導",
                        "★ Balamb Instructor Guide",
                        "★ 教官ガイド",
                    ),
                    step.prompt.get(self.locale),
                    theme.accent,
                )
            } else if let Some(note) = self.tutorial.last_success_note {
                (
                    tr4(
                        self.locale,
                        "✓ 本课过关评语",
                        "✓ 本課過關評語",
                        "✓ Lesson Cleared!",
                        "✓ レッスン達成！",
                    ),
                    note.get(self.locale),
                    theme.positive,
                )
            } else {
                ("", "", theme.text)
            };
            let c_inner = render_ff8_panel(buf, coach_rect, Some(coach_title), true, theme);
            for (i, line) in wrap_text_cols(coach_text, c_inner.width.saturating_sub(2) as usize)
                .into_iter()
                .enumerate()
            {
                let y = c_inner.y + i as u16;
                if y >= c_inner.y + c_inner.height {
                    break;
                }
                buf.set_string(
                    c_inner.x + 1,
                    y,
                    line,
                    Style::default()
                        .fg(coach_fg)
                        .bg(theme.panel_bg)
                        .add_modifier(Modifier::BOLD),
                );
            }

            // 3. Responsive 3-column Board + Hands
            let hand_w = match bp {
                LayoutBreakpoint::L3Cinema => 28u16,
                LayoutBreakpoint::L2Standard => 24u16,
                LayoutBreakpoint::L1Medium => 20u16,
                LayoutBreakpoint::L0Compact | LayoutBreakpoint::TooSmall => 18u16,
            };
            let board_w = body_rect.width.saturating_sub(hand_w * 2).max(34);
            let left_w = body_rect.width.saturating_sub(board_w) / 2;
            let right_w = body_rect.width.saturating_sub(board_w + left_w);

            let left_rect = Rect::new(body_rect.x, body_rect.y, left_w, body_rect.height);
            let center_rect =
                Rect::new(body_rect.x + left_w, body_rect.y, board_w, body_rect.height);
            let right_rect = Rect::new(
                body_rect.x + left_w + board_w,
                body_rect.y,
                right_w,
                body_rect.height,
            );

            let opp_label = tr4(
                self.locale,
                "巴拉姆教官",
                "巴拉姆教官",
                "Instructor",
                "教官",
            );
            let player_label = tr4(
                self.locale,
                "学员手牌",
                "學員手牌",
                "Cadet Hand",
                "候補生手札",
            );

            self.hits.opponent_hand_rects = render_hand_panel(
                buf,
                left_rect,
                &HandRenderParams {
                    side: Owner::Opponent,
                    hand: st.hand(Owner::Opponent),
                    data: &self.data,
                    theme,
                    locale: self.locale,
                    show_faces: true,
                    is_active_turn: st.turn() == Owner::Opponent,
                    interactive_cursor: None,
                    locked_slot: None,
                    guided_slot: None,
                    owner_label: opp_label,
                },
            );

            let interactive = !self.tutorial.presenter.is_blocking() && !session.is_completed();
            let geom = render_board(
                buf,
                center_rect,
                &BoardRenderParams {
                    state: st,
                    data: &self.data,
                    sprites: &self.sprites,
                    presenter: &self.tutorial.presenter,
                    theme,
                    locale: self.locale,
                    bp,
                    graphics_mode: self.graphics_mode,
                    cursor_cell: self.tutorial.board_cursor,
                    board_cursor_active: interactive
                        && matches!(
                            self.tutorial.play_state,
                            PlayInputState::PlaceCard | PlayInputState::InspectBoard
                        ),
                    placing_mode: self.tutorial.play_state == PlayInputState::PlaceCard,
                    inspect_mode: self.tutorial.play_state == PlayInputState::InspectBoard,
                    preview: preview.as_ref(),
                    guided_cell: interactive
                        .then_some(expected_move)
                        .flatten()
                        .map(|m| m.cell),
                },
            );
            self.hits.board_cells = geom.cells;

            self.hits.player_hand_rects = render_hand_panel(
                buf,
                right_rect,
                &HandRenderParams {
                    side: Owner::Player,
                    hand: st.hand(Owner::Player),
                    data: &self.data,
                    theme,
                    locale: self.locale,
                    show_faces: true,
                    is_active_turn: st.turn() == Owner::Player,
                    interactive_cursor: (interactive
                        && self.tutorial.play_state == PlayInputState::SelectCard)
                        .then_some(self.tutorial.hand_cursor),
                    locked_slot: interactive
                        .then_some(self.tutorial.locked_hand_slot)
                        .flatten(),
                    guided_slot: interactive
                        .then_some(expected_move)
                        .flatten()
                        .map(|m| usize::from(m.hand_slot)),
                    owner_label: player_label,
                },
            );
        }

        // 4. Footer ButtonBar
        let specs = [
            ButtonSpec::new(
                tr4(
                    self.locale,
                    "[H] 聚焦推荐步",
                    "[H] 聚焦推薦步",
                    "[H] Focus Target",
                    "[H] 推奨フォーカス",
                ),
                theme.warning,
            ),
            ButtonSpec::new(
                tr4(
                    self.locale,
                    "[R] 重置本课",
                    "[R] 重置本課",
                    "[R] Reset Lesson",
                    "[R] やり直す",
                ),
                theme.accent_alt,
            ),
            ButtonSpec::new(
                tr4(
                    self.locale,
                    "[M] 像素/字",
                    "[M] 像素/字",
                    "[M] Mode",
                    "[M] 表示",
                ),
                theme.accent,
            ),
            ButtonSpec::new(
                tr4(
                    self.locale,
                    "[Esc] 课程列表",
                    "[Esc] 課程列表",
                    "[Esc] Lessons",
                    "[Esc] 課程一覧",
                ),
                theme.border,
            ),
        ];
        self.hits.button_rects = render_button_bar(
            frame,
            footer_rect,
            &specs,
            0,
            false,
            ButtonOrientation::Horizontal,
            1,
            theme,
            &glyphs,
        );

        // 5. Lesson Completed / All-5 Graduation Overlay
        if session.is_completed() && !self.tutorial.presenter.is_blocking() {
            let w = 60u16.min(area.width.saturating_sub(4));
            let h = 12u16.min(area.height.saturating_sub(2));
            let rect = Rect::new(
                area.x + area.width.saturating_sub(w) / 2,
                area.y + area.height.saturating_sub(h) / 2,
                w,
                h,
            );
            let all_done = self.tutorial_progress.is_all_completed();
            let title = if all_done {
                tr4(
                    self.locale,
                    "★ 恭喜毕业！全部 5 课巴拉姆教学已掌握！",
                    "★ 恭喜畢業！全部 5 課巴拉姆教學已掌握！",
                    "★ GRADUATED! All 5 Balamb Lessons Cleared!",
                    "★ 卒業おめでとう！全5課クリア達成！",
                )
            } else {
                tr4(
                    self.locale,
                    "✓ 本课通关！",
                    "✓ 本課通關！",
                    "✓ Lesson Complete!",
                    "✓ レッスン修了！",
                )
            };
            let inner = render_ff8_panel(frame.buffer_mut(), rect, Some(title), true, theme);
            {
                let buf = frame.buffer_mut();
                if let Some(note) = self.tutorial.last_success_note {
                    for (i, line) in wrap_text_cols(
                        note.get(self.locale),
                        inner.width.saturating_sub(2) as usize,
                    )
                    .into_iter()
                    .enumerate()
                    {
                        let y = inner.y + 1 + i as u16;
                        if y + 3 >= inner.y + inner.height {
                            break;
                        }
                        draw_centered_text(
                            buf,
                            inner,
                            y,
                            &line,
                            Style::default().fg(theme.text).bg(theme.panel_bg),
                        );
                    }
                }
            }

            let has_next = usize::from(lesson.index) + 1 < TUTORIAL_LESSON_COUNT;
            let primary_lbl = if has_next {
                tr4(self.locale, "下一课", "下一課", "Next Lesson", "次の課へ")
            } else {
                tr4(
                    self.locale,
                    "直通职业生涯！",
                    "直通職業生涯！",
                    "Start Career!",
                    "キャリアへ出発！",
                )
            };
            let btn_specs = [
                ButtonSpec::new(primary_lbl, theme.positive),
                ButtonSpec::new(
                    tr4(
                        self.locale,
                        "重练本课",
                        "重練本課",
                        "Replay Lesson",
                        "もう一度",
                    ),
                    theme.accent_alt,
                ),
                ButtonSpec::new(
                    tr4(self.locale, "返回课表", "返回課表", "Lesson List", "一覧へ"),
                    theme.border,
                ),
            ];
            let btn_area = Rect::new(
                inner.x,
                inner.y + inner.height.saturating_sub(3),
                inner.width,
                3u16.min(inner.height),
            );
            self.hits.modal_button_rects = render_button_bar(
                frame,
                btn_area,
                &btn_specs,
                self.tutorial.complete_cursor,
                true,
                ButtonOrientation::Horizontal,
                1,
                theme,
                &glyphs,
            );
        }
    }
}

pub(super) fn wrap_text_cols(text: &str, max_cols: usize) -> Vec<String> {
    if max_cols < 6 {
        return vec![text.to_string()];
    }
    let mut lines = Vec::new();
    let mut cur = String::new();
    let mut cur_w = 0usize;
    for ch in text.chars() {
        if ch == '\n' {
            lines.push(std::mem::take(&mut cur));
            cur_w = 0;
            continue;
        }
        let cw = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
        if cur_w + cw > max_cols {
            lines.push(std::mem::take(&mut cur));
            cur_w = 0;
        }
        cur.push(ch);
        cur_w += cw;
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    lines
}

#[cfg(test)]
mod tutorial_e2e_tests {
    use super::*;
    use crate::input::AnimSpeed;
    use crate::theme::ThemeId;
    use crossterm::event::{
        KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
    };
    use ratatui::{Terminal, backend::TestBackend};

    const SIZES: [(u16, u16); 3] = [(80, 24), (120, 40), (160, 50)];

    struct Harness {
        app: App,
        term: Terminal<TestBackend>,
    }

    impl Harness {
        fn new(w: u16, h: u16) -> Self {
            let mut app = App::new_in_memory(Some(Locale::ZhHans), Some(ThemeId::FF8Classic));
            app.controls.anim_speed = AnimSpeed::Normal;
            let term = Terminal::new(TestBackend::new(w, h)).expect("TestBackend terminal");
            Self { app, term }
        }

        fn draw(&mut self) {
            let app = &mut self.app;
            self.term
                .draw(|f| app.render(f))
                .expect("tutorial frame must render without panic");
        }

        fn press(&mut self, code: KeyCode) {
            self.app.on_key(KeyEvent::new(code, KeyModifiers::NONE));
            self.draw();
        }

        fn click_rect(&mut self, rect: Rect) {
            let col = rect.x + rect.width / 2;
            let row = rect.y + rect.height / 2;
            self.app.on_mouse(MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: col,
                row,
                modifiers: KeyModifiers::NONE,
            });
            self.draw();
        }

        fn mouse_scroll(&mut self, down: bool) {
            let kind = if down {
                MouseEventKind::ScrollDown
            } else {
                MouseEventKind::ScrollUp
            };
            self.app.on_mouse(MouseEvent {
                kind,
                column: 1,
                row: 1,
                modifiers: KeyModifiers::NONE,
            });
            self.draw();
        }

        /// Pump real frame ticks (16 ms) until the presenter and opponent reply settle.
        fn pump_anim(&mut self) {
            for _ in 0..600 {
                self.app.tick(Duration::from_millis(16));
                self.draw();
                if !self.app.tutorial.presenter.is_blocking()
                    && self.app.tutorial.pending_opp_reply.is_none()
                {
                    return;
                }
            }
            panic!("tutorial animation did not settle");
        }

        fn expected(&self) -> MoveAction {
            self.app
                .tutorial
                .session
                .as_ref()
                .and_then(|s| s.expected_move())
                .expect("active tutorial step with expected move")
        }

        /// Move `board_cursor` to `target` using real arrow key presses only.
        fn navigate_board_keys(&mut self, target: CellIdx) {
            for _ in 0..12 {
                if self.app.tutorial.board_cursor == target {
                    return;
                }
                let cur = self.app.tutorial.board_cursor;
                let (cr, cc) = (cur / 3, cur % 3);
                let (tr, tc) = (target / 3, target % 3);
                let code = if cr != tr {
                    if (tr + 3 - cr) % 3 == 1 {
                        KeyCode::Down
                    } else {
                        KeyCode::Up
                    }
                } else if (tc + 3 - cc) % 3 == 1 {
                    KeyCode::Right
                } else {
                    KeyCode::Left
                };
                self.press(code);
            }
            panic!("failed to navigate board cursor to {target}");
        }

        /// Move `hand_cursor` to `target` using real arrow key presses only.
        fn navigate_hand_keys(&mut self, target: usize, hand_len: usize) {
            for _ in 0..hand_len + 2 {
                if self.app.tutorial.hand_cursor == target {
                    return;
                }
                let cur = self.app.tutorial.hand_cursor;
                if (target + hand_len - cur) % hand_len == 1 {
                    self.press(KeyCode::Down);
                } else {
                    self.press(KeyCode::Up);
                }
            }
            panic!("failed to navigate hand cursor to {target}");
        }
    }

    fn drive_lesson_with_keys(h: &mut Harness, lesson_idx: usize) {
        h.app.open_tutorial(ScreenMode::Hub);
        h.draw();
        for _ in 0..lesson_idx {
            h.press(KeyCode::Down);
        }
        assert_eq!(h.app.tutorial.lesson_cursor, lesson_idx);
        h.press(KeyCode::Enter);
        assert_eq!(h.app.tutorial.view, TutorialView::Play);
        h.draw();

        let mut guard = 0usize;
        while let Some(session) = h.app.tutorial.session.as_ref()
            && !session.is_completed()
        {
            guard += 1;
            assert!(guard < 40, "lesson {lesson_idx} failed to progress");
            let hand_len = session.state().hand(Owner::Player).len();
            let expected = h.expected();
            let exp_slot = usize::from(expected.hand_slot);
            assert!(exp_slot < hand_len);

            // --- SelectCard: wrong hand slot triggers gentle coaching, no crash ---
            if hand_len > 1 {
                h.navigate_hand_keys((exp_slot + 1) % hand_len, hand_len);
                h.press(KeyCode::Enter);
                assert!(matches!(
                    h.app.tutorial.coaching,
                    Some(CoachingFeedback::WrongHandSlot { .. })
                ));
                assert_eq!(h.app.tutorial.play_state, PlayInputState::SelectCard);
            }

            // --- SelectCard: lock the recommended card ---
            h.navigate_hand_keys(exp_slot, hand_len);
            h.press(KeyCode::Enter);
            assert_eq!(h.app.tutorial.play_state, PlayInputState::PlaceCard);
            assert_eq!(h.app.tutorial.locked_hand_slot, Some(exp_slot));
            // Preview frame while hovering the guided cell (the old panic site).
            h.navigate_board_keys(expected.cell);
            h.draw();

            // --- PlaceCard: wrong cell triggers coaching, then Cancel returns to SelectCard ---
            let wrong_cell = (expected.cell + 1) % 9;
            h.navigate_board_keys(wrong_cell);
            h.press(KeyCode::Enter);
            assert!(matches!(
                h.app.tutorial.coaching,
                Some(CoachingFeedback::WrongCell { .. })
            ));
            assert_eq!(h.app.tutorial.play_state, PlayInputState::PlaceCard);
            h.press(KeyCode::Esc);
            assert_eq!(h.app.tutorial.play_state, PlayInputState::SelectCard);

            // --- SelectCard → PlaceCard → Confirm correct cell ---
            h.navigate_hand_keys(exp_slot, hand_len);
            h.press(KeyCode::Enter);
            h.navigate_board_keys(expected.cell);
            h.press(KeyCode::Enter);
            assert!(h.app.tutorial.coaching.is_none());
            // Exercise the fast-forward (Space) path on the first beat of each lesson.
            if guard == 1 && h.app.tutorial.presenter.is_blocking() {
                h.press(KeyCode::Char(' '));
            }
            h.pump_anim();
        }

        assert!(
            h.app
                .tutorial
                .session
                .as_ref()
                .is_some_and(TutorialSession::is_completed)
        );
        assert!(h.app.tutorial_progress.is_lesson_completed(lesson_idx));
        // Completion overlay renders with 3 focusable buttons.
        h.draw();
        assert_eq!(h.app.hits.modal_button_rects.len(), 3);
        h.press(KeyCode::Right);
        h.press(KeyCode::Left);
        h.press(KeyCode::Up);
        h.press(KeyCode::Down);
    }

    #[test]
    fn all_five_lessons_keyboard_flow_renders_every_frame_across_three_sizes() {
        for &(w, h) in &SIZES {
            for lesson_idx in 0..TUTORIAL_LESSON_COUNT {
                let mut harness = Harness::new(w, h);
                drive_lesson_with_keys(&mut harness, lesson_idx);
                if lesson_idx == TUTORIAL_LESSON_COUNT - 1 && (w, h) == (120, 40) {
                    // Graduation button on lesson 5 jumps straight into Career World.
                    harness.press(KeyCode::Enter);
                    assert_eq!(harness.app.screen, ScreenMode::CareerWorld);
                } else if (w, h) == (80, 24) && lesson_idx == 0 {
                    // Next Lesson button advances straight to lesson 2.
                    harness.press(KeyCode::Enter);
                    assert_eq!(harness.app.tutorial.view, TutorialView::Play);
                    assert_eq!(harness.app.tutorial.lesson_cursor, 1);
                }
            }
        }
    }

    #[test]
    fn lesson_two_mouse_only_flow_with_wrong_slot_and_wrong_cell_coaching() {
        let mut h = Harness::new(120, 40);
        h.app.open_tutorial(ScreenMode::Hub);
        h.draw();
        // Wheel scroll works in lesson select list, then reset to lesson 0 with Up.
        h.mouse_scroll(true);
        assert_eq!(h.app.tutorial.lesson_cursor, 1);
        h.mouse_scroll(false);
        assert_eq!(h.app.tutorial.lesson_cursor, 0);
        // Click the lesson 2 row directly.
        let row = h.app.hits.list_rows[1];
        h.click_rect(row);
        assert_eq!(h.app.tutorial.view, TutorialView::Play);
        assert_eq!(h.app.tutorial.lesson_cursor, 1);
        h.draw();

        let mut guard = 0usize;
        while let Some(session) = h.app.tutorial.session.as_ref()
            && !session.is_completed()
        {
            guard += 1;
            assert!(guard < 40);
            let hand_len = session.state().hand(Owner::Player).len();
            let expected = h.expected();
            let exp_slot = usize::from(expected.hand_slot);
            assert_eq!(h.app.hits.player_hand_rects.len(), hand_len);

            // Wrong hand slot click → coaching, stays in SelectCard.
            if hand_len > 1 {
                let wrong_rect = h.app.hits.player_hand_rects[(exp_slot + 1) % hand_len];
                h.click_rect(wrong_rect);
                assert!(matches!(
                    h.app.tutorial.coaching,
                    Some(CoachingFeedback::WrongHandSlot { .. })
                ));
                assert_eq!(h.app.tutorial.play_state, PlayInputState::SelectCard);
            }
            // Click correct hand card → locks & enters PlaceCard.
            let good_rect = h.app.hits.player_hand_rects[exp_slot];
            h.click_rect(good_rect);
            assert_eq!(h.app.tutorial.play_state, PlayInputState::PlaceCard);

            // Click wrong board cell → coaching only.
            let wrong_cell = ((expected.cell + 1) % 9) as usize;
            let wrong_cell_rect = h.app.hits.board_cells[wrong_cell];
            h.click_rect(wrong_cell_rect);
            assert!(matches!(
                h.app.tutorial.coaching,
                Some(CoachingFeedback::WrongCell { .. })
            ));
            assert_eq!(h.app.tutorial.play_state, PlayInputState::PlaceCard);

            // Click the correct board cell → move accepted.
            let good_cell_rect = h.app.hits.board_cells[usize::from(expected.cell)];
            h.click_rect(good_cell_rect);
            assert!(h.app.tutorial.coaching.is_none());
            h.pump_anim();
        }
        assert!(
            h.app
                .tutorial
                .session
                .as_ref()
                .is_some_and(TutorialSession::is_completed)
        );
        h.draw();
        assert_eq!(h.app.hits.modal_button_rects.len(), 3);
        // Click the "Replay Lesson" overlay button (index 1) → lesson restarts cleanly.
        let replay_btn = h.app.hits.modal_button_rects[1];
        h.click_rect(replay_btn);
        assert_eq!(h.app.tutorial.view, TutorialView::Play);
        assert!(
            !h.app
                .tutorial
                .session
                .as_ref()
                .is_some_and(TutorialSession::is_completed)
        );
        h.draw();
    }
}
