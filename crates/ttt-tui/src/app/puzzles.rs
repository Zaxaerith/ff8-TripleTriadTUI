// SPDX-License-Identifier: GPL-3.0-only
//! Curated 32-Puzzle Endgame Hall & Challenge UI (`app/puzzles.rs`).
//!
//! Driven strictly by `ttt_core::puzzles` (`PuzzleCatalog`, `PuzzleSession`, `PuzzleProgress`):
//! - Left scrollable 32-puzzle list with difficulty tags, solved star `★`, rule icons & `[F]` filter
//! - Right 3-section dossier (Victory Goal, Active Rules & Move Budget, Tactical Briefing)
//! - Interactive 3×3 challenge board with `[H]` tiered hints, `[R]` instant reset, `[C]` OSC 52
//!   `TTPos` copy, non-blocking animations, Victory/Retry overlay with 1-click Next Puzzle, and
//!   persistent completion tracking via `storage.rs`.

use super::*;
use crate::app::tutorial::wrap_text_cols;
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
    CellIdx, MoveAction, MoveResolution, Owner, PuzzleCatalog, PuzzleDef, PuzzleDifficulty,
    PuzzleGoal, PuzzleSession, PuzzleStatus, TTPos, element_modifier, resolve_placement,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PuzzleView {
    #[default]
    Select,
    Play,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PuzzleDifficultyFilter {
    #[default]
    All,
    Intro,
    Tactical,
    Expert,
    Master,
}

impl PuzzleDifficultyFilter {
    pub const fn next(self) -> Self {
        match self {
            Self::All => Self::Intro,
            Self::Intro => Self::Tactical,
            Self::Tactical => Self::Expert,
            Self::Expert => Self::Master,
            Self::Master => Self::All,
        }
    }

    pub const fn label(self, locale: Locale) -> &'static str {
        match self {
            Self::All => tr4(locale, "全部 (32)", "全部 (32)", "All (32)", "全て (32)"),
            Self::Intro => puzzle_difficulty_label(PuzzleDifficulty::Intro, locale),
            Self::Tactical => puzzle_difficulty_label(PuzzleDifficulty::Tactical, locale),
            Self::Expert => puzzle_difficulty_label(PuzzleDifficulty::Expert, locale),
            Self::Master => puzzle_difficulty_label(PuzzleDifficulty::Master, locale),
        }
    }

    pub const fn matches(self, diff: PuzzleDifficulty) -> bool {
        match self {
            Self::All => true,
            Self::Intro => matches!(diff, PuzzleDifficulty::Intro),
            Self::Tactical => matches!(diff, PuzzleDifficulty::Tactical),
            Self::Expert => matches!(diff, PuzzleDifficulty::Expert),
            Self::Master => matches!(diff, PuzzleDifficulty::Master),
        }
    }
}

pub const fn puzzle_difficulty_label(diff: PuzzleDifficulty, locale: Locale) -> &'static str {
    match diff {
        PuzzleDifficulty::Intro => tr4(locale, "入门", "入門", "Intro", "入門"),
        PuzzleDifficulty::Tactical => tr4(locale, "战术", "戰術", "Tactical", "戦術"),
        PuzzleDifficulty::Expert => tr4(locale, "专家", "專家", "Expert", "上級"),
        PuzzleDifficulty::Master => tr4(locale, "大师", "大師", "Master", "達人"),
    }
}

#[derive(Debug, Clone)]
pub struct PuzzleUiState {
    pub view: PuzzleView,
    pub filter: PuzzleDifficultyFilter,
    pub list_cursor: usize,
    pub session: Option<PuzzleSession>,
    pub presenter: MatchPresenter,
    pub pending_opp_reply: Option<MoveResolution>,
    pub play_state: PlayInputState,
    pub hand_cursor: usize,
    pub locked_hand_slot: Option<usize>,
    pub board_cursor: CellIdx,
    pub result_cursor: usize,
}

impl Default for PuzzleUiState {
    fn default() -> Self {
        Self {
            view: PuzzleView::Select,
            filter: PuzzleDifficultyFilter::All,
            list_cursor: 0,
            session: None,
            presenter: MatchPresenter::new(),
            pending_opp_reply: None,
            play_state: PlayInputState::SelectCard,
            hand_cursor: 0,
            locked_hand_slot: None,
            board_cursor: 4,
            result_cursor: 0,
        }
    }
}

impl App {
    pub fn open_puzzles(&mut self, return_to: ScreenMode) {
        self.prev_screen_before_puzzles = return_to;
        self.puzzles.view = PuzzleView::Select;
        self.screen = ScreenMode::Puzzles;
    }

    pub fn filtered_puzzles(&self) -> Vec<&'static PuzzleDef> {
        PuzzleCatalog::canonical()
            .all()
            .iter()
            .filter(|p| self.puzzles.filter.matches(p.difficulty))
            .collect()
    }

    pub fn start_puzzle(&mut self, def: &'static PuzzleDef) {
        match PuzzleSession::new(def) {
            Ok(session) => {
                self.puzzles.view = PuzzleView::Play;
                self.puzzles.presenter.reset();
                self.puzzles.pending_opp_reply = None;
                self.puzzles.play_state = PlayInputState::SelectCard;
                self.puzzles.hand_cursor = 0;
                self.puzzles.locked_hand_slot = None;
                self.puzzles.result_cursor = 0;
                self.puzzles.board_cursor = (0..9u8)
                    .find(|&c| session.state().board()[usize::from(c)].is_none())
                    .unwrap_or(4);
                self.puzzles.session = Some(session);
            }
            Err(err) => {
                self.push_toast(format!(
                    "{} {err}",
                    tr4(
                        self.locale,
                        "残局错误：",
                        "殘局錯誤：",
                        "Puzzle error:",
                        "パズルエラー："
                    )
                ));
            }
        }
    }

    pub fn reset_current_puzzle(&mut self) {
        if let Some(ref session) = self.puzzles.session {
            let def = session.puzzle();
            self.start_puzzle(def);
            self.push_toast(tr4(
                self.locale,
                "已重置本关残局至初始局面",
                "已重置本關殘局至初始局面",
                "Puzzle reset to initial position",
                "詰めパズルを初期盤面にリセットしました",
            ));
        }
    }

    pub fn reveal_puzzle_hint(&mut self) {
        let Some(ref mut session) = self.puzzles.session else {
            return;
        };
        if let Some(hint) = session.reveal_next_hint(self.locale) {
            let n = session.hints_revealed();
            let total = session.puzzle().hints.len();
            self.push_toast(format!(
                "{} ({n}/{total}): {hint}",
                tr4(self.locale, "提示", "提示", "Hint", "ヒント")
            ));
        } else {
            self.push_toast(tr4(
                self.locale,
                "本关全部提示已展开完毕",
                "本關全部提示已展開完畢",
                "All hints for this puzzle are already revealed",
                "この問題のヒントは全て表示済です",
            ));
        }
    }

    pub fn copy_current_puzzle_ttpos(&mut self) {
        let ttpos = if let Some(ref session) = self.puzzles.session {
            TTPos::from_match_state(session.state()).to_string()
        } else if let Some(def) = self
            .filtered_puzzles()
            .get(self.puzzles.list_cursor)
            .copied()
        {
            def.ttpos.to_string()
        } else {
            return;
        };
        self.copy_to_clipboard(&ttpos);
    }

    pub(super) fn tick_puzzles(&mut self, dt: Duration) {
        if self.puzzles.view != PuzzleView::Play || !matches!(self.modal, ActiveModal::None) {
            return;
        }
        let speed = self.controls.anim_speed;
        if let Some(PresenterCommand::MovePresentationFinished) =
            self.puzzles.presenter.tick(dt, speed)
        {
            self.on_puzzle_anim_beat_finished();
        }
    }

    fn drain_puzzle_instant_anim(&mut self) {
        if self.controls.anim_speed != crate::input::AnimSpeed::Instant {
            return;
        }
        for _ in 0..16 {
            if !self.puzzles.presenter.is_blocking() {
                break;
            }
            if let Some(PresenterCommand::MovePresentationFinished) = self
                .puzzles
                .presenter
                .tick(Duration::ZERO, crate::input::AnimSpeed::Instant)
            {
                self.on_puzzle_anim_beat_finished();
            }
        }
    }

    fn on_puzzle_anim_beat_finished(&mut self) {
        if let Some(opp_res) = self.puzzles.pending_opp_reply.take() {
            self.puzzles
                .presenter
                .start_move_resolution(opp_res, self.controls.anim_speed);
            self.drain_puzzle_instant_anim();
            return;
        }
        if let Some(ref session) = self.puzzles.session {
            let hand_len = session.state().hand(Owner::Player).len();
            if hand_len == 0 {
                self.puzzles.hand_cursor = 0;
            } else if self.puzzles.hand_cursor >= hand_len {
                self.puzzles.hand_cursor = hand_len - 1;
            }
            if session.state().board()[usize::from(self.puzzles.board_cursor)].is_some()
                && let Some(empty) =
                    (0..9u8).find(|&c| session.state().board()[usize::from(c)].is_none())
            {
                self.puzzles.board_cursor = empty;
            }
        }
    }

    pub fn submit_puzzle_move(&mut self, action: MoveAction) {
        let Some(ref mut session) = self.puzzles.session else {
            return;
        };
        if session.status() != PuzzleStatus::InProgress {
            return;
        }
        match session.apply_player_move(action, self.data.catalog) {
            Ok(outcome) => {
                self.puzzles.locked_hand_slot = None;
                self.puzzles.play_state = PlayInputState::SelectCard;
                self.puzzles.pending_opp_reply = outcome.opp_reply.map(|(_, res)| res);

                if outcome.status == PuzzleStatus::Solved {
                    let pid = session.puzzle().id;
                    let hints = session.hints_revealed() as u8;
                    self.puzzle_progress.record_solve(pid, hints);
                    self.puzzles.result_cursor = 0;
                    self.save_settings_quietly();
                } else if outcome.status == PuzzleStatus::Failed {
                    self.puzzles.result_cursor = 0;
                }

                self.puzzles
                    .presenter
                    .start_move_resolution(outcome.player_resolution, self.controls.anim_speed);
                self.drain_puzzle_instant_anim();
            }
            Err(err) => {
                self.push_toast(format!(
                    "{} {err}",
                    tr4(
                        self.locale,
                        "落子无效：",
                        "落子無效：",
                        "Move error:",
                        "無効な手："
                    )
                ));
            }
        }
    }

    pub(super) fn handle_puzzles_action(&mut self, action: InputAction) {
        match self.puzzles.view {
            PuzzleView::Select => self.handle_puzzles_select_action(action),
            PuzzleView::Play => self.handle_puzzles_play_action(action),
        }
    }

    fn handle_puzzles_select_action(&mut self, action: InputAction) {
        let list = self.filtered_puzzles();
        let count = list.len();
        match action {
            InputAction::MoveUp => {
                if count > 0 {
                    self.puzzles.list_cursor = step_prev(self.puzzles.list_cursor, count);
                }
            }
            InputAction::MoveDown => {
                if count > 0 {
                    self.puzzles.list_cursor = step_next(self.puzzles.list_cursor, count);
                }
            }
            InputAction::PrevTab | InputAction::MoveLeft => {
                self.cycle_puzzle_filter();
            }
            InputAction::NextTab | InputAction::MoveRight => {
                self.cycle_puzzle_filter();
            }
            InputAction::Confirm => {
                let idx = self.puzzles.list_cursor.min(count.saturating_sub(1));
                if let Some(&def) = list.get(idx) {
                    self.start_puzzle(def);
                }
            }
            InputAction::Cancel => self.screen = self.prev_screen_before_puzzles,
            InputAction::Quit => self.should_quit = true,
            _ => {}
        }
    }

    pub(super) fn cycle_puzzle_filter(&mut self) {
        self.puzzles.filter = self.puzzles.filter.next();
        self.puzzles.list_cursor = 0;
        self.push_toast(format!(
            "{}: {}",
            tr4(
                self.locale,
                "残局难度筛选",
                "殘局難度篩選",
                "Puzzle Filter",
                "難易度絞込"
            ),
            self.puzzles.filter.label(self.locale)
        ));
    }

    fn handle_puzzles_play_action(&mut self, action: InputAction) {
        if self.puzzles.presenter.is_blocking() {
            if action == InputAction::Confirm
                && let Some(PresenterCommand::MovePresentationFinished) =
                    self.puzzles.presenter.skip_current()
            {
                self.on_puzzle_anim_beat_finished();
            } else if action == InputAction::Cancel {
                self.puzzles.view = PuzzleView::Select;
            }
            return;
        }

        let status = self
            .puzzles
            .session
            .as_ref()
            .map(PuzzleSession::status)
            .unwrap_or(PuzzleStatus::InProgress);

        if status != PuzzleStatus::InProgress {
            match action {
                InputAction::MoveLeft | InputAction::MoveUp => {
                    self.puzzles.result_cursor = step_prev(self.puzzles.result_cursor, 3);
                }
                InputAction::MoveRight | InputAction::MoveDown => {
                    self.puzzles.result_cursor = step_next(self.puzzles.result_cursor, 3);
                }
                InputAction::Confirm => {
                    self.activate_puzzle_result_button(self.puzzles.result_cursor);
                }
                InputAction::Cancel => self.puzzles.view = PuzzleView::Select,
                InputAction::Quit => self.should_quit = true,
                _ => {}
            }
            return;
        }

        let hand_len = self
            .puzzles
            .session
            .as_ref()
            .map(|s| s.state().hand(Owner::Player).len())
            .unwrap_or(0);

        match self.puzzles.play_state {
            PlayInputState::SelectCard => match action {
                InputAction::MoveUp => {
                    if hand_len > 0 {
                        self.puzzles.hand_cursor = step_prev(self.puzzles.hand_cursor, hand_len);
                    }
                }
                InputAction::MoveDown => {
                    if hand_len > 0 {
                        self.puzzles.hand_cursor = step_next(self.puzzles.hand_cursor, hand_len);
                    }
                }
                InputAction::SelectSlot(slot) if slot < hand_len => {
                    self.puzzles.hand_cursor = slot;
                    self.lock_puzzle_card();
                }
                InputAction::Confirm => self.lock_puzzle_card(),
                InputAction::InspectBoard => {
                    self.puzzles.play_state = PlayInputState::InspectBoard;
                }
                InputAction::Cancel => self.puzzles.view = PuzzleView::Select,
                InputAction::Quit => self.should_quit = true,
                _ => {}
            },
            PlayInputState::PlaceCard => match action {
                InputAction::MoveUp => {
                    self.puzzles.board_cursor = move_board_cursor(self.puzzles.board_cursor, 0, -1);
                }
                InputAction::MoveDown => {
                    self.puzzles.board_cursor = move_board_cursor(self.puzzles.board_cursor, 0, 1);
                }
                InputAction::MoveLeft => {
                    self.puzzles.board_cursor = move_board_cursor(self.puzzles.board_cursor, -1, 0);
                }
                InputAction::MoveRight => {
                    self.puzzles.board_cursor = move_board_cursor(self.puzzles.board_cursor, 1, 0);
                }
                InputAction::Confirm => {
                    if let Some(slot) = self.puzzles.locked_hand_slot {
                        self.submit_puzzle_move(MoveAction {
                            hand_slot: slot as u8,
                            cell: self.puzzles.board_cursor,
                        });
                    }
                }
                InputAction::Cancel => {
                    self.puzzles.locked_hand_slot = None;
                    self.puzzles.play_state = PlayInputState::SelectCard;
                }
                InputAction::Quit => self.should_quit = true,
                _ => {}
            },
            PlayInputState::InspectBoard => match action {
                InputAction::MoveUp => {
                    self.puzzles.board_cursor = move_board_cursor(self.puzzles.board_cursor, 0, -1);
                }
                InputAction::MoveDown => {
                    self.puzzles.board_cursor = move_board_cursor(self.puzzles.board_cursor, 0, 1);
                }
                InputAction::MoveLeft => {
                    self.puzzles.board_cursor = move_board_cursor(self.puzzles.board_cursor, -1, 0);
                }
                InputAction::MoveRight => {
                    self.puzzles.board_cursor = move_board_cursor(self.puzzles.board_cursor, 1, 0);
                }
                InputAction::InspectBoard | InputAction::Cancel | InputAction::Confirm => {
                    self.puzzles.play_state = PlayInputState::SelectCard;
                }
                InputAction::Quit => self.should_quit = true,
                _ => {}
            },
        }
    }

    pub(super) fn lock_puzzle_card(&mut self) {
        let Some(ref session) = self.puzzles.session else {
            return;
        };
        let hand_len = session.state().hand(Owner::Player).len();
        if hand_len == 0 {
            return;
        }
        let slot = self.puzzles.hand_cursor.min(hand_len - 1);
        self.puzzles.locked_hand_slot = Some(slot);
        self.puzzles.play_state = PlayInputState::PlaceCard;
        if session.state().board()[usize::from(self.puzzles.board_cursor)].is_some()
            && let Some(empty) =
                (0..9u8).find(|&c| session.state().board()[usize::from(c)].is_none())
        {
            self.puzzles.board_cursor = empty;
        }
    }

    pub(super) fn activate_puzzle_result_button(&mut self, idx: usize) {
        let Some(ref session) = self.puzzles.session else {
            self.puzzles.view = PuzzleView::Select;
            return;
        };
        let status = session.status();
        let cur_num = session.puzzle().number;
        match (status, idx) {
            (PuzzleStatus::Solved, 0) => {
                if let Some(next_def) = PuzzleCatalog::canonical().by_number(cur_num + 1) {
                    self.start_puzzle(next_def);
                } else {
                    self.puzzles.view = PuzzleView::Select;
                }
            }
            (PuzzleStatus::Solved, 1) => self.reset_current_puzzle(),
            (PuzzleStatus::Failed, 0) => self.reset_current_puzzle(),
            (PuzzleStatus::Failed, 1) => {
                self.reset_current_puzzle();
                self.reveal_puzzle_hint();
            }
            _ => self.puzzles.view = PuzzleView::Select,
        }
    }

    pub(super) fn activate_puzzle_play_footer(&mut self, idx: usize) {
        match idx {
            0 => self.reveal_puzzle_hint(),
            1 => self.reset_current_puzzle(),
            2 => self.copy_current_puzzle_ttpos(),
            3 => self.dispatch_action(InputAction::ToggleRenderMode),
            _ => self.puzzles.view = PuzzleView::Select,
        }
    }

    fn format_puzzle_goal(&self, goal: PuzzleGoal) -> String {
        match goal {
            PuzzleGoal::Win => tr4(
                self.locale,
                "赢下本局 (蓝方 ≥ 6:4)",
                "贏下本局 (藍方 ≥ 6:4)",
                "Win the round (Blue >= 6-4)",
                "勝利する (青 6-4 以上)",
            )
            .to_string(),
            PuzzleGoal::WinByAtLeast(margin) => {
                let blue_min = (10 + margin).div_ceil(2);
                let red_max = 10u8.saturating_sub(blue_min);
                format!(
                    "{} (≥ {blue_min}:{red_max})",
                    tr4(
                        self.locale,
                        "大胜目标",
                        "大勝目標",
                        "Win by margin",
                        "大勝条件"
                    )
                )
            }
            PuzzleGoal::DrawOrWin => tr4(
                self.locale,
                "守平或反胜 (≥ 5:5)",
                "守平或反勝 (≥ 5:5)",
                "Draw or Win (>= 5-5)",
                "引き分け以上 (5-5 以上)",
            )
            .to_string(),
            PuzzleGoal::PreserveCard(cid) => format!(
                "{} 「{}」 (≥ 5:5)",
                tr4(
                    self.locale,
                    "保住己方卡牌",
                    "保住己方卡牌",
                    "Preserve card",
                    "カード防衛"
                ),
                self.data.card_name(cid, self.locale),
            ),
        }
    }

    fn puzzle_placement_preview(&self) -> Option<PlacementPreview> {
        let session = self.puzzles.session.as_ref()?;
        if self.puzzles.play_state != PlayInputState::PlaceCard {
            return None;
        }
        let slot = self.puzzles.locked_hand_slot?;
        let st = session.state();
        if st.board()[usize::from(self.puzzles.board_cursor)].is_some() {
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
            self.puzzles.board_cursor,
            self.data.catalog,
        );
        let emod = element_modifier(
            st.rules(),
            card.element,
            st.cell_elements()[usize::from(self.puzzles.board_cursor)],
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
            target_cell: self.puzzles.board_cursor,
            element_mod: emod,
            captured_cells: captured,
            triggers_same: outcome.triggered_same,
            triggers_plus: outcome.triggered_plus,
            combo_count,
        })
    }

    pub(super) fn render_puzzles(&mut self, frame: &mut Frame, area: Rect, theme: &ThemePalette) {
        match self.puzzles.view {
            PuzzleView::Select => self.render_puzzles_select(frame, area, theme),
            PuzzleView::Play => self.render_puzzles_play(frame, area, theme),
        }
    }

    fn render_puzzles_select(&mut self, frame: &mut Frame, area: Rect, theme: &ThemePalette) {
        let glyphs = self.glyphs();
        let header_h = 3u16;
        let footer_h = 3u16;
        let body_h = area.height.saturating_sub(header_h + footer_h);
        let header = Rect::new(area.x, area.y, area.width, header_h);
        let body = Rect::new(area.x, area.y + header_h, area.width, body_h);
        let footer = Rect::new(area.x, area.y + header_h + body_h, area.width, footer_h);

        let total_puzzles = PuzzleCatalog::canonical().all().len();
        let solved_total = self.puzzle_progress.solved_count();
        let h_title = format!(
            "{} · ★ {solved_total}/{total_puzzles} · [F] {}",
            tr4(
                self.locale,
                "32 关官方级残局谜题大厅",
                "32 關官方級殘局謎題大廳",
                "32-Puzzle Official Endgame Hall",
                "全32問 詰め幻卡パズル道場",
            ),
            self.puzzles.filter.label(self.locale),
        );
        let h_inner = render_ff8_panel(frame.buffer_mut(), header, Some(&h_title), true, theme);
        if h_inner.height >= 1 {
            let sub = self.status_toast.as_deref().unwrap_or(tr4(
                self.locale,
                "全部 32 关均通过确定性求解校验；挑战精准 Same / Plus / Wall / Combo 破局！",
                "全部 32 關均通過確定性求解校驗；挑戰精準 Same / Plus / Wall / Combo 破局！",
                "All 32 puzzles are deterministically verified; master Same / Plus / Wall / Combo!",
                "全32問すべて確定検証済！セイム・プラス・壁・コンボの詰み筋を見抜け！",
            ));
            frame.buffer_mut().set_string(
                h_inner.x + 1,
                h_inner.y,
                truncate_ellipsis(sub, h_inner.width.saturating_sub(2) as usize),
                Style::default()
                    .fg(if self.status_toast.is_some() {
                        theme.warning
                    } else {
                        theme.status_fg
                    })
                    .bg(theme.panel_bg),
            );
        }

        let left_w = (body.width * 50 / 100).clamp(36, 62).min(body.width);
        let left = Rect::new(body.x, body.y, left_w, body.height);
        let right = Rect::new(
            body.x + left_w,
            body.y,
            body.width.saturating_sub(left_w),
            body.height,
        );

        let list = self.filtered_puzzles();
        let clamped = self.puzzles.list_cursor.min(list.len().saturating_sub(1));
        self.puzzles.list_cursor = clamped;

        let list_title = format!(
            "{} ({}/{})",
            tr4(
                self.locale,
                "残局目录",
                "殘局目錄",
                "Puzzle List",
                "問題リスト",
            ),
            if list.is_empty() { 0 } else { clamped + 1 },
            list.len(),
        );
        let l_inner = render_ff8_panel(frame.buffer_mut(), left, Some(&list_title), true, theme);

        let buf = frame.buffer_mut();
        let max_rows = l_inner.height as usize;
        let scroll = if clamped >= max_rows && max_rows > 0 {
            clamped + 1 - max_rows
        } else {
            0
        };

        for (row_idx, &def) in list.iter().skip(scroll).take(max_rows).enumerate() {
            let y = l_inner.y + row_idx as u16;
            let r = Rect::new(l_inner.x, y, l_inner.width, 1);
            self.hits.list_rows.push(r);
            let real_idx = scroll + row_idx;
            let sel = real_idx == clamped;
            let solved = self.puzzle_progress.is_solved(def.id);
            let bg = if sel {
                theme.select_bg
            } else if y < left.y + left.height / 2 {
                theme.panel_bg
            } else {
                theme.panel_bg_alt
            };
            let fg = if sel {
                theme.select_fg
            } else if solved {
                theme.positive
            } else {
                theme.text
            };
            let st = if sel {
                Style::default().fg(fg).bg(bg).add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(fg).bg(bg)
            };
            for x in r.x..(r.x + r.width) {
                buf[(x, y)].set_symbol(" ").set_style(st);
            }
            let ptr = if sel { "☞" } else { " " };
            let star = if solved { "★" } else { "○" };
            let diff_s = puzzle_difficulty_label(def.difficulty, self.locale);
            let line = format!(
                "{ptr}{star} #{:02} [{diff_s}] {}",
                def.number,
                def.title.get(self.locale),
            );
            buf.set_string(r.x, y, truncate_ellipsis(&line, r.width as usize), st);
        }

        // Right 3-section tactical dossier
        let r_inner = render_ff8_panel(
            buf,
            right,
            Some(tr4(
                self.locale,
                "残局档案与战术简报",
                "殘局檔案與戰術簡報",
                "Puzzle Dossier & Briefing",
                "パズル詳細・戦術ブリーフィング",
            )),
            false,
            theme,
        );
        if let Some(&def) = list.get(clamped) {
            let mut cy = r_inner.y;
            let max_y = r_inner.y + r_inner.height;
            let max_w = r_inner.width.saturating_sub(2) as usize;
            let solved = self.puzzle_progress.is_solved(def.id);

            if cy < max_y {
                let hdr = format!(
                    "#{:02} {}  [{}]",
                    def.number,
                    def.title.get(self.locale),
                    puzzle_difficulty_label(def.difficulty, self.locale),
                );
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
                let status_line = if solved {
                    let best_h = self
                        .puzzle_progress
                        .best_hints_used
                        .get(def.id)
                        .copied()
                        .unwrap_or(0);
                    format!(
                        "★ {} ({}: {best_h})",
                        tr4(self.locale, "已通关", "已通關", "SOLVED", "クリア済"),
                        tr4(
                            self.locale,
                            "最少提示",
                            "最少提示",
                            "Best hints",
                            "最小ヒント"
                        ),
                    )
                } else {
                    tr4(
                        self.locale,
                        "○ 尚未通关",
                        "○ 尚未通關",
                        "○ Unsolved",
                        "○ 未クリア",
                    )
                    .to_string()
                };
                buf.set_string(
                    r_inner.x + 1,
                    cy,
                    truncate_ellipsis(&status_line, max_w),
                    Style::default()
                        .fg(if solved {
                            theme.positive
                        } else {
                            theme.text_muted
                        })
                        .bg(theme.panel_bg),
                );
                cy += 2;
            }

            if cy < max_y {
                let goal_line = format!(
                    "{}: {}",
                    tr4(
                        self.locale,
                        "通关目标",
                        "通關目標",
                        "Victory Goal",
                        "勝利条件"
                    ),
                    self.format_puzzle_goal(def.goal),
                );
                buf.set_string(
                    r_inner.x + 1,
                    cy,
                    truncate_ellipsis(&goal_line, max_w),
                    Style::default()
                        .fg(theme.warning)
                        .bg(theme.panel_bg)
                        .add_modifier(Modifier::BOLD),
                );
                cy += 1;
            }
            if let Ok(pos) = TTPos::parse(def.ttpos)
                && cy < max_y
            {
                let rules_line = format!(
                    "{}: {}  │  {}: {}",
                    tr4(
                        self.locale,
                        "激活规则",
                        "啟動規則",
                        "Active Rules",
                        "適用ルール"
                    ),
                    format_rules_summary(pos.rules, self.locale),
                    tr4(self.locale, "限定手数", "限定手數", "Max Moves", "制限手数"),
                    def.max_player_moves,
                );
                buf.set_string(
                    r_inner.x + 1,
                    cy,
                    truncate_ellipsis(&rules_line, max_w),
                    Style::default().fg(theme.accent_alt).bg(theme.panel_bg),
                );
                cy += 2;
            }

            for line in wrap_text_cols(def.briefing.get(self.locale), max_w) {
                if cy >= max_y.saturating_sub(1) {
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

            if max_y > r_inner.y + 1 {
                let hint_info = format!(
                    "{}: {}  │  [C] TTPos",
                    tr4(
                        self.locale,
                        "内置分级提示",
                        "內建分級提示",
                        "Tiered Hints",
                        "段階ヒント"
                    ),
                    def.hints.len(),
                );
                buf.set_string(
                    r_inner.x + 1,
                    max_y - 1,
                    truncate_ellipsis(&hint_info, max_w),
                    Style::default().fg(theme.text_muted).bg(theme.panel_bg_alt),
                );
            }
        }

        let specs = [
            ButtonSpec::new(
                tr4(
                    self.locale,
                    "[Enter] 挑战本关",
                    "[Enter] 挑戰本關",
                    "[Enter] Solve Puzzle",
                    "[Enter] 挑戦",
                ),
                theme.positive,
            ),
            ButtonSpec::new(
                tr4(
                    self.locale,
                    "[F] 切换难度",
                    "[F] 切換難度",
                    "[F] Filter",
                    "[F] 難易度",
                ),
                theme.accent,
            ),
            ButtonSpec::new(
                tr4(
                    self.locale,
                    "[C] 复制 TTPos",
                    "[C] 複製 TTPos",
                    "[C] Copy TTPos",
                    "[C] TTPosコピー",
                ),
                theme.accent_alt,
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

    fn render_puzzles_play(&mut self, frame: &mut Frame, area: Rect, theme: &ThemePalette) {
        let Some(session) = self.puzzles.session.clone() else {
            self.puzzles.view = PuzzleView::Select;
            return;
        };
        let glyphs = self.glyphs();
        let bp = LayoutBreakpoint::classify(area.width, area.height);
        let def = session.puzzle();
        let st = session.state();

        let hud_h = if matches!(bp, LayoutBreakpoint::L0Compact) {
            2u16
        } else {
            3u16
        };
        let footer_h = 3u16;
        let body_h = area.height.saturating_sub(hud_h + footer_h);
        let hud_rect = Rect::new(area.x, area.y, area.width, hud_h);
        let body_rect = Rect::new(area.x, area.y + hud_h, area.width, body_h);
        let footer_rect = Rect::new(area.x, area.y + hud_h + body_h, area.width, footer_h);

        let sp = st.score(Owner::Player);
        let so = st.score(Owner::Opponent);
        let moves_left = def
            .max_player_moves
            .saturating_sub(session.player_moves_used());
        let goal_str = self.format_puzzle_goal(def.goal);
        let hud_title = format!(
            "#{} {} · {} · {}",
            def.number,
            def.title.get(self.locale),
            format_rules_summary(st.rules(), self.locale),
            puzzle_difficulty_label(def.difficulty, self.locale),
        );
        let preview = self.puzzle_placement_preview();

        {
            let buf = frame.buffer_mut();
            let h_inner = render_ff8_panel(buf, hud_rect, Some(&hud_title), true, theme);
            if h_inner.height >= 1 {
                let status = if let Some(ref toast) = self.status_toast {
                    toast.clone()
                } else {
                    format!(
                        " ◆ {}: {so} : {sp} :{} ■  │  {goal_str}  │  {}: {moves_left}",
                        tr4(self.locale, "红", "紅", "RED", "赤"),
                        tr4(self.locale, "蓝", "藍", "BLUE", "青"),
                        tr4(self.locale, "剩余手数", "剩餘手數", "Moves Left", "残手数"),
                    )
                };
                buf.set_string(
                    h_inner.x,
                    h_inner.y,
                    truncate_ellipsis(&status, h_inner.width as usize),
                    Style::default()
                        .fg(if self.status_toast.is_some() {
                            theme.warning
                        } else {
                            theme.status_fg
                        })
                        .bg(theme.panel_bg)
                        .add_modifier(Modifier::BOLD),
                );
            }

            // Responsive column split: include right Hint/Briefing sidebar on L2/L3
            let show_sidebar = matches!(
                bp,
                LayoutBreakpoint::L2Standard | LayoutBreakpoint::L3Cinema
            ) && body_rect.width >= 116;
            let sidebar_w = if show_sidebar {
                (body_rect.width * 24 / 100).clamp(26, 38)
            } else {
                0
            };
            let play_w = body_rect.width.saturating_sub(sidebar_w);
            let hand_w = match bp {
                LayoutBreakpoint::L3Cinema => 24u16,
                LayoutBreakpoint::L2Standard => 20u16,
                LayoutBreakpoint::L1Medium => 19u16,
                LayoutBreakpoint::L0Compact | LayoutBreakpoint::TooSmall => 17u16,
            };
            let board_w = play_w.saturating_sub(hand_w * 2).max(33);
            let left_w = play_w.saturating_sub(board_w) / 2;
            let right_w = play_w.saturating_sub(board_w + left_w);

            let left_rect = Rect::new(body_rect.x, body_rect.y, left_w, body_rect.height);
            let center_rect =
                Rect::new(body_rect.x + left_w, body_rect.y, board_w, body_rect.height);
            let right_rect = Rect::new(
                body_rect.x + left_w + board_w,
                body_rect.y,
                right_w,
                body_rect.height,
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
                    owner_label: tr4(self.locale, "残局守方", "殘局守方", "Defender", "相手"),
                },
            );

            let interactive = !self.puzzles.presenter.is_blocking()
                && session.status() == PuzzleStatus::InProgress;
            let geom = render_board(
                buf,
                center_rect,
                &BoardRenderParams {
                    state: st,
                    data: &self.data,
                    sprites: &self.sprites,
                    presenter: &self.puzzles.presenter,
                    theme,
                    locale: self.locale,
                    bp,
                    graphics_mode: self.graphics_mode,
                    cursor_cell: self.puzzles.board_cursor,
                    board_cursor_active: interactive
                        && matches!(
                            self.puzzles.play_state,
                            PlayInputState::PlaceCard | PlayInputState::InspectBoard
                        ),
                    placing_mode: self.puzzles.play_state == PlayInputState::PlaceCard,
                    inspect_mode: self.puzzles.play_state == PlayInputState::InspectBoard,
                    preview: preview.as_ref(),
                    guided_cell: None,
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
                        && self.puzzles.play_state == PlayInputState::SelectCard)
                        .then_some(self.puzzles.hand_cursor),
                    locked_slot: interactive
                        .then_some(self.puzzles.locked_hand_slot)
                        .flatten(),
                    guided_slot: None,
                    owner_label: tr4(self.locale, "破局手牌", "破局手牌", "Your Hand", "手札"),
                },
            );

            if show_sidebar {
                let sb_rect = Rect::new(
                    body_rect.x + play_w,
                    body_rect.y,
                    sidebar_w,
                    body_rect.height,
                );
                let sb_inner = render_ff8_panel(
                    buf,
                    sb_rect,
                    Some(tr4(
                        self.locale,
                        "目标与提示",
                        "目標與提示",
                        "Goal & Hints",
                        "目標・ヒント",
                    )),
                    false,
                    theme,
                );
                let mut cy = sb_inner.y;
                let max_y = sb_inner.y + sb_inner.height;
                let max_w = sb_inner.width.saturating_sub(1) as usize;
                for line in wrap_text_cols(&goal_str, max_w) {
                    if cy >= max_y {
                        break;
                    }
                    buf.set_string(
                        sb_inner.x,
                        cy,
                        line,
                        Style::default()
                            .fg(theme.warning)
                            .bg(theme.panel_bg)
                            .add_modifier(Modifier::BOLD),
                    );
                    cy += 1;
                }
                cy += 1;
                for line in wrap_text_cols(def.briefing.get(self.locale), max_w) {
                    if cy >= max_y {
                        break;
                    }
                    buf.set_string(
                        sb_inner.x,
                        cy,
                        line,
                        Style::default().fg(theme.text).bg(theme.panel_bg),
                    );
                    cy += 1;
                }
                cy += 1;
                let hints = session.revealed_hints(self.locale);
                if cy < max_y {
                    let h_hdr = format!(
                        "── {} ({}/{}) [H] ──",
                        tr4(self.locale, "提示", "提示", "Hints", "ヒント"),
                        hints.len(),
                        def.hints.len(),
                    );
                    buf.set_string(
                        sb_inner.x,
                        cy,
                        truncate_ellipsis(&h_hdr, max_w),
                        Style::default().fg(theme.accent_alt).bg(theme.panel_bg_alt),
                    );
                    cy += 1;
                }
                for (i, htxt) in hints.iter().enumerate() {
                    let prefix = format!("{}. {htxt}", i + 1);
                    for line in wrap_text_cols(&prefix, max_w) {
                        if cy >= max_y {
                            break;
                        }
                        buf.set_string(
                            sb_inner.x,
                            cy,
                            line,
                            Style::default().fg(theme.positive).bg(theme.panel_bg_alt),
                        );
                        cy += 1;
                    }
                }
            }
        }

        // Footer ButtonBar
        let specs = [
            ButtonSpec::new(
                tr4(
                    self.locale,
                    "[H] 提示",
                    "[H] 提示",
                    "[H] Hint",
                    "[H] ヒント",
                ),
                theme.warning,
            ),
            ButtonSpec::new(
                tr4(
                    self.locale,
                    "[R] 重置",
                    "[R] 重置",
                    "[R] Reset",
                    "[R] リセット",
                ),
                theme.accent_alt,
            ),
            ButtonSpec::new(
                tr4(
                    self.locale,
                    "[C] 复制TTPos",
                    "[C] 複製TTPos",
                    "[C] Copy TTPos",
                    "[C] TTPos",
                ),
                theme.player_blue,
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
                    "[Esc] 关卡表",
                    "[Esc] 關卡表",
                    "[Esc] Puzzles",
                    "[Esc] 一覧",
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

        // Solved / Failed Overlay
        if session.status() != PuzzleStatus::InProgress && !self.puzzles.presenter.is_blocking() {
            let solved = session.status() == PuzzleStatus::Solved;
            let w = 58u16.min(area.width.saturating_sub(4));
            let h = 11u16.min(area.height.saturating_sub(2));
            let rect = Rect::new(
                area.x + area.width.saturating_sub(w) / 2,
                area.y + area.height.saturating_sub(h) / 2,
                w,
                h,
            );
            let title = if solved {
                tr4(
                    self.locale,
                    "★ 残局破局成功！PUZZLE SOLVED!",
                    "★ 殘局破局成功！PUZZLE SOLVED!",
                    "★ PUZZLE SOLVED!",
                    "★ 詰めパズル攻略成功！",
                )
            } else {
                tr4(
                    self.locale,
                    "未达成目标 — 再试一次！",
                    "未達成目標 — 再試一次！",
                    "Goal Not Met — Try Again!",
                    "条件未達成 — 再挑戦しよう！",
                )
            };
            let inner = render_ff8_panel(frame.buffer_mut(), rect, Some(title), true, theme);
            let summary = if solved {
                format!(
                    "#{} {} · ◆ {so} : {sp} ■ ({}: {})",
                    def.number,
                    def.title.get(self.locale),
                    tr4(self.locale, "使用提示", "使用提示", "Hints", "ヒント数"),
                    session.hints_revealed(),
                )
            } else {
                format!(
                    "{}: {goal_str} (◆ {so} : {sp} ■)",
                    tr4(self.locale, "目标", "目標", "Goal", "条件"),
                )
            };
            draw_centered_text(
                frame.buffer_mut(),
                inner,
                inner.y + 2,
                &summary,
                Style::default()
                    .fg(if solved {
                        theme.positive
                    } else {
                        theme.warning
                    })
                    .bg(theme.panel_bg)
                    .add_modifier(Modifier::BOLD),
            );

            let has_next = PuzzleCatalog::canonical()
                .by_number(def.number + 1)
                .is_some();
            let btn_specs = if solved {
                [
                    ButtonSpec::new(
                        if has_next {
                            tr4(self.locale, "下一关", "下一關", "Next Puzzle", "次の問題へ")
                        } else {
                            tr4(
                                self.locale,
                                "返回关卡表",
                                "返回關卡表",
                                "Puzzle List",
                                "一覧へ",
                            )
                        },
                        theme.positive,
                    ),
                    ButtonSpec::new(
                        tr4(self.locale, "再战本关", "再戰本關", "Replay", "もう一度"),
                        theme.accent_alt,
                    ),
                    ButtonSpec::new(
                        tr4(self.locale, "关卡列表", "關卡列表", "List", "一覧"),
                        theme.border,
                    ),
                ]
            } else {
                [
                    ButtonSpec::new(
                        tr4(self.locale, "立即重试", "立即重試", "Retry", "リトライ"),
                        theme.warning,
                    ),
                    ButtonSpec::new(
                        tr4(
                            self.locale,
                            "重置并看提示",
                            "重置並看提示",
                            "Reset + Hint",
                            "ヒント付再挑戦",
                        ),
                        theme.accent,
                    ),
                    ButtonSpec::new(
                        tr4(self.locale, "关卡列表", "關卡列表", "List", "一覧"),
                        theme.border,
                    ),
                ]
            };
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
                self.puzzles.result_cursor,
                true,
                ButtonOrientation::Horizontal,
                1,
                theme,
                &glyphs,
            );
        }
    }
}
