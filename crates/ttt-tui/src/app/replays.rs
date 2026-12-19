// SPDX-License-Identifier: GPL-3.0-only
//! Match Replay Viewer & Top-5 Multi-PV Fair Analysis UI (`app/replays.rs`).
//!
//! Reads `replays/*.json` via `Storage::list_replays()`, deterministically reconstructs every ply
//! across multi-round Sudden Death transitions and post-match Trade settlements, supports
//! frame-driven auto-playback (zero `thread::sleep`), `[T]` Top-5 Multi-PV fair analysis strictly
//! from `&BotView` (with WDL win-rate bar & PV), and `[C]` OSC 52 `TTPos` clipboard export.

use super::*;
use crate::data::{format_rules_summary, rule_flag_label, trade_rule_label};
use crate::presenter::MatchPresenter;
use crate::storage::SavedReplayEntry;
use crate::tti_client::MultiPvJob;
use crate::widgets::{
    board::{BoardRenderParams, LayoutBreakpoint, render_board},
    button_bar::{ButtonOrientation, ButtonSpec, render_button_bar, step_next, step_prev},
    hand::{HandRenderParams, render_hand_panel},
    render_ff8_panel, tr4, truncate_ellipsis,
};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use ttt_ai::{
    AiDifficulty, CoachConfig, CoachPlyAnalysis, GoalMode, MultiPvEntry, ReplayCoachReport,
    SearchConfig, SearchResult,
};
use ttt_core::{
    CardCatalog, MatchConfig, MatchOutcome, MatchPhase, MatchState, MoveAction, MoveResolution,
    Owner, ReplayRecord, RoundOutcome, TTPos, TradeRule,
};

const AUTOPLAY_STEP_MS: u64 = 950;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ReplayView {
    #[default]
    List,
    Watch,
}

#[derive(Debug, Clone)]
pub struct ReplaySnapshot {
    pub state: MatchState,
    pub round_index: usize,
    pub ply_in_round: usize,
    pub last_move: Option<(MoveAction, MoveResolution)>,
    pub sudden_death_transition: bool,
}

/// Deterministically reconstruct every step snapshot of a `ReplayRecord`,
/// including multi-round `Sudden Death` carry-overs and move flip resolutions.
pub fn build_replay_snapshots(
    record: &ReplayRecord,
    catalog: &CardCatalog,
) -> Result<Vec<ReplaySnapshot>, String> {
    if record.schema_version != 1 {
        return Err(format!(
            "unsupported replay schema {}",
            record.schema_version
        ));
    }
    let cfg = MatchConfig {
        seed: record.seed,
        rules: record.rules,
        profile: record.profile,
        trade_rule: record.trade_rule,
        no_claim: record.no_claim,
        first_turn: Some(record.initial_first_turn),
        max_sudden_death_rounds: record.max_sudden_death_rounds,
        custom_initial_elements: record.initial_elements_override,
        opponent_pool_prior: None,
        player_pool_prior: None,
    };
    let mut state = MatchState::new(
        cfg,
        record.initial_player_hand,
        record.initial_opponent_hand,
    )
    .map_err(|e| format!("replay init failed: {e}"))?;

    let mut snaps = Vec::new();
    snaps.push(ReplaySnapshot {
        state: state.clone(),
        round_index: 0,
        ply_in_round: 0,
        last_move: None,
        sudden_death_transition: false,
    });

    for (r_idx, round) in record.rounds.iter().enumerate() {
        for (p_idx, &mv) in round.moves.iter().enumerate() {
            let res = state
                .apply_move(mv, catalog)
                .map_err(|e| format!("replay step r{r_idx} p{p_idx} failed: {e}"))?;
            snaps.push(ReplaySnapshot {
                state: state.clone(),
                round_index: r_idx,
                ply_in_round: p_idx + 1,
                last_move: Some((mv, res)),
                sudden_death_transition: false,
            });
        }
        if matches!(round.outcome, RoundOutcome::SuddenDeathTriggered { .. })
            && r_idx + 1 < record.rounds.len()
        {
            state
                .advance_sudden_death()
                .map_err(|e| format!("replay sudden death advance failed: {e}"))?;
            snaps.push(ReplaySnapshot {
                state: state.clone(),
                round_index: r_idx + 1,
                ply_in_round: 0,
                last_move: None,
                sudden_death_transition: true,
            });
        }
    }

    Ok(snaps)
}

pub struct ReplayUiState {
    pub view: ReplayView,
    pub entries: Vec<SavedReplayEntry>,
    pub list_cursor: usize,
    pub active_label: String,
    pub active_record: Option<ReplayRecord>,
    pub snapshots: Vec<ReplaySnapshot>,
    pub step_cursor: usize,
    pub autoplay: bool,
    pub autoplay_accum_ms: u64,
    pub multipv_enabled: bool,
    pub multipv_job: Option<MultiPvJob>,
    pub multipv_step_key: Option<usize>,
    pub multipv_result: Option<SearchResult>,
    pub idle_presenter: MatchPresenter,
    pub coach_report: Option<ReplayCoachReport>,
    coach_job: Option<Receiver<ReplayCoachReport>>,
    pub coach_show: bool,
    coach_started_ms: u64,
}

impl Default for ReplayUiState {
    fn default() -> Self {
        Self {
            view: ReplayView::List,
            entries: Vec::new(),
            list_cursor: 0,
            active_label: String::new(),
            active_record: None,
            snapshots: Vec::new(),
            step_cursor: 0,
            autoplay: false,
            autoplay_accum_ms: 0,
            multipv_enabled: false,
            multipv_job: None,
            multipv_step_key: None,
            multipv_result: None,
            idle_presenter: MatchPresenter::new(),
            coach_report: None,
            coach_job: None,
            coach_show: false,
            coach_started_ms: 0,
        }
    }
}

impl App {
    pub fn open_replays(&mut self, return_to: ScreenMode) {
        self.prev_screen_before_replays = return_to;
        self.refresh_replay_entries();
        self.replays.view = ReplayView::List;
        self.replays.autoplay = false;
        self.replays.multipv_job = None;
        self.screen = ScreenMode::Replays;
    }

    pub fn refresh_replay_entries(&mut self) {
        self.replays.entries = self.storage.list_replays();
        if self.replays.entries.is_empty() {
            self.replays.list_cursor = 0;
        } else {
            self.replays.list_cursor = self
                .replays
                .list_cursor
                .min(self.replays.entries.len().saturating_sub(1));
        }
    }

    pub fn open_replay_entry(&mut self, idx: usize) {
        let Some(entry) = self.replays.entries.get(idx).cloned() else {
            return;
        };
        match build_replay_snapshots(&entry.record, self.data.catalog) {
            Ok(snaps) => {
                self.replays.active_label = entry.label;
                self.replays.active_record = Some(entry.record);
                self.replays.snapshots = snaps;
                self.replays.step_cursor = 0;
                self.replays.autoplay = false;
                self.replays.autoplay_accum_ms = 0;
                self.replays.multipv_job = None;
                self.replays.multipv_result = None;
                self.replays.multipv_step_key = None;
                self.replays.coach_job = None;
                self.replays.coach_report = None;
                self.replays.coach_show = false;
                self.replays.view = ReplayView::Watch;
                if self.replays.multipv_enabled {
                    self.spawn_replay_multipv();
                }
            }
            Err(err) => {
                self.push_toast(format!(
                    "{} {err}",
                    tr4(
                        self.locale,
                        "录像加载失败：",
                        "錄像載入失敗：",
                        "Replay load error:",
                        "リプレイ読込エラー："
                    )
                ));
            }
        }
    }

    pub fn replay_step_to(&mut self, new_step: usize) {
        if self.replays.snapshots.is_empty() {
            return;
        }
        let max_idx = self.replays.snapshots.len() - 1;
        let clamped = new_step.min(max_idx);
        if clamped != self.replays.step_cursor {
            self.replays.step_cursor = clamped;
            self.replays.autoplay_accum_ms = 0;
            self.replays.multipv_job = None;
            self.replays.multipv_result = None;
            self.replays.multipv_step_key = None;
            if self.replays.multipv_enabled {
                self.spawn_replay_multipv();
            }
        }
    }

    pub fn toggle_replay_autoplay(&mut self) {
        if self.replays.snapshots.is_empty() {
            return;
        }
        self.replays.autoplay = !self.replays.autoplay;
        self.replays.autoplay_accum_ms = 0;
        if self.replays.autoplay && self.replays.step_cursor + 1 >= self.replays.snapshots.len() {
            self.replay_step_to(0);
        }
    }

    pub fn toggle_replay_multipv(&mut self) {
        self.replays.multipv_enabled = !self.replays.multipv_enabled;
        self.replays.multipv_job = None;
        self.replays.multipv_result = None;
        self.replays.multipv_step_key = None;
        if self.replays.multipv_enabled {
            self.spawn_replay_multipv();
            self.push_toast(tr4(
                self.locale,
                "Top-5 Multi-PV 公平复盘分析已开启",
                "Top-5 Multi-PV 公平復盤分析已開啟",
                "Top-5 Multi-PV Fair Analysis: ON",
                "Top-5 Multi-PV 公平解析：オン",
            ));
        } else {
            self.push_toast(tr4(
                self.locale,
                "Top-5 Multi-PV 复盘分析已关闭",
                "Top-5 Multi-PV 復盤分析已關閉",
                "Top-5 Multi-PV Fair Analysis: OFF",
                "Top-5 Multi-PV 解析：オフ",
            ));
        }
    }

    pub fn copy_current_replay_ttpos(&mut self) {
        let Some(snap) = self.replays.snapshots.get(self.replays.step_cursor) else {
            return;
        };
        let ttpos = TTPos::from_match_state(&snap.state).to_string();
        self.copy_to_clipboard(&ttpos);
    }

    pub(super) fn toggle_replay_coach(&mut self) {
        self.replays.coach_show = !self.replays.coach_show;
        if !self.replays.coach_show
            || self.replays.coach_report.is_some()
            || self.replays.coach_job.is_some()
        {
            return;
        }
        let Some(record) = self.replays.active_record.clone() else {
            return;
        };
        let catalog = self.data.catalog;
        let config = CoachConfig {
            threads: self.ai_threads.count(),
            ..CoachConfig::default()
        };
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(ttt_ai::analyze_replay(&record, catalog, &config));
        });
        self.replays.coach_job = Some(rx);
        self.replays.coach_started_ms = self.anim_clock_ms;
        self.replays.autoplay = false;
    }

    fn coach_turning_step(&self) -> Option<usize> {
        let report = self.replays.coach_report.as_ref()?;
        let point = report
            .plies
            .iter()
            .find(|p| Some(p.ply_index) == report.turning_point_ply)?;
        self.replays.snapshots.iter().position(|snap| {
            snap.round_index == point.round_index && snap.ply_in_round == point.round_ply + 1
        })
    }

    pub(super) fn jump_coach_turning_point(&mut self) {
        if let Some(step) = self.coach_turning_step() {
            self.replays.autoplay = false;
            self.replay_step_to(step);
            self.replays.coach_show = true;
        }
    }

    pub(super) fn jump_coach_ply(&mut self, round: usize, ply: usize) {
        if let Some(step) = self
            .replays
            .snapshots
            .iter()
            .position(|snap| snap.round_index == round && snap.ply_in_round == ply + 1)
        {
            self.replays.autoplay = false;
            self.replay_step_to(step);
        }
    }

    fn coach_ply(&self, snap: &ReplaySnapshot) -> Option<&CoachPlyAnalysis> {
        let ply = snap.ply_in_round.checked_sub(1)?;
        self.replays
            .coach_report
            .as_ref()?
            .plies
            .iter()
            .find(|p| p.round_index == snap.round_index && p.round_ply == ply)
    }

    fn spawn_replay_multipv(&mut self) {
        let Some(snap) = self.replays.snapshots.get(self.replays.step_cursor) else {
            return;
        };
        if !matches!(snap.state.phase(), MatchPhase::InProgress) {
            return;
        }
        // Contract 3: strictly construct sanitized `&BotView` for the side to move!
        let view = snap.state.to_bot_view(snap.state.turn());
        let mut cfg = SearchConfig::for_difficulty(
            AiDifficulty::CcMaster,
            snap.state
                .seed()
                .wrapping_add((self.replays.step_cursor as u32) * 29),
        );
        cfg.threads = self.ai_threads.count();
        cfg.multipv = 5;
        cfg.movetime_ms = Some(180);
        cfg.goal = match snap.state.trade_rule() {
            TradeRule::Diff | TradeRule::All => GoalMode::MaxDiff,
            TradeRule::Direct => GoalMode::DirectSafe,
            TradeRule::None | TradeRule::One => GoalMode::WinOnly,
        };
        self.replays.multipv_step_key = Some(self.replays.step_cursor);
        self.replays.multipv_result = None;
        self.replays.multipv_job = Some(MultiPvJob::spawn(view, (*self.data.catalog).clone(), cfg));
    }

    pub(super) fn tick_replays(&mut self, dt: Duration) {
        if self.replays.view != ReplayView::Watch || !matches!(self.modal, ActiveModal::None) {
            return;
        }
        if let Some(job) = &self.replays.coach_job {
            match job.try_recv() {
                Ok(report) => {
                    self.replays.coach_report = Some(report);
                    self.replays.coach_job = None;
                    self.push_toast(self.ui("coach.analysis_complete"));
                }
                Err(TryRecvError::Disconnected) => {
                    self.replays.coach_job = None;
                    self.push_toast(format!("⚠ {}", self.ui("coach.start")));
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        // Poll non-blocking Top-5 Multi-PV worker
        if let Some(ref job) = self.replays.multipv_job
            && let Some(res) = job.try_poll()
        {
            self.replays.multipv_job = None;
            if self.replays.multipv_step_key == Some(self.replays.step_cursor) {
                self.replays.multipv_result = Some(res);
            }
        }
        // Frame-driven auto-play timer (zero thread::sleep!)
        if self.replays.autoplay {
            self.replays.autoplay_accum_ms = self
                .replays
                .autoplay_accum_ms
                .saturating_add(dt.as_millis() as u64);
            if self.replays.autoplay_accum_ms >= AUTOPLAY_STEP_MS {
                self.replays.autoplay_accum_ms = 0;
                if self.replays.step_cursor + 1 < self.replays.snapshots.len() {
                    let next = self.replays.step_cursor + 1;
                    self.replay_step_to(next);
                } else {
                    self.replays.autoplay = false;
                }
            }
        }
    }

    pub(super) fn handle_replays_action(&mut self, action: InputAction) {
        match self.replays.view {
            ReplayView::List => {
                let count = self.replays.entries.len();
                match action {
                    InputAction::MoveUp => {
                        if count > 0 {
                            self.replays.list_cursor = step_prev(self.replays.list_cursor, count);
                        }
                    }
                    InputAction::MoveDown => {
                        if count > 0 {
                            self.replays.list_cursor = step_next(self.replays.list_cursor, count);
                        }
                    }
                    InputAction::Confirm => {
                        if count > 0 {
                            self.open_replay_entry(self.replays.list_cursor);
                        }
                    }
                    InputAction::Cancel => self.screen = self.prev_screen_before_replays,
                    InputAction::Quit => self.should_quit = true,
                    _ => {}
                }
            }
            ReplayView::Watch => match action {
                InputAction::MoveUp => self.toggle_replay_coach(),
                InputAction::MoveDown => self.jump_coach_turning_point(),
                InputAction::MoveLeft | InputAction::PrevTab => {
                    self.replays.autoplay = false;
                    let prev = self.replays.step_cursor.saturating_sub(1);
                    self.replay_step_to(prev);
                }
                InputAction::MoveRight | InputAction::NextTab => {
                    self.replays.autoplay = false;
                    let next = self.replays.step_cursor + 1;
                    self.replay_step_to(next);
                }
                InputAction::Confirm => self.toggle_replay_autoplay(),
                InputAction::Cancel => {
                    self.replays.autoplay = false;
                    self.replays.multipv_job = None;
                    self.replays.view = ReplayView::List;
                }
                InputAction::Quit => self.should_quit = true,
                _ => {}
            },
        }
    }

    pub(super) fn activate_replay_watch_footer(&mut self, idx: usize) {
        match idx {
            0 => self.handle_replays_action(InputAction::MoveLeft),
            1 => self.handle_replays_action(InputAction::MoveRight),
            2 => self.toggle_replay_autoplay(),
            3 => self.toggle_replay_multipv(),
            4 => self.copy_current_replay_ttpos(),
            5 => self.handle_replays_action(InputAction::Cancel),
            6 => self.handle_replays_action(InputAction::MoveUp),
            7 => self.handle_replays_action(InputAction::MoveDown),
            _ => {}
        }
    }

    pub(super) fn render_replays(&mut self, frame: &mut Frame, area: Rect, theme: &ThemePalette) {
        match self.replays.view {
            ReplayView::List => self.render_replays_list(frame, area, theme),
            ReplayView::Watch => self.render_replays_watch(frame, area, theme),
        }
    }

    fn render_replays_list(&mut self, frame: &mut Frame, area: Rect, theme: &ThemePalette) {
        let glyphs = self.glyphs();
        let header_h = 3u16;
        let footer_h = 3u16;
        let body_h = area.height.saturating_sub(header_h + footer_h);
        let header = Rect::new(area.x, area.y, area.width, header_h);
        let body = Rect::new(area.x, area.y + header_h, area.width, body_h);
        let footer = Rect::new(area.x, area.y + header_h + body_h, area.width, footer_h);

        let h_title = format!(
            "{} ({})",
            tr4(
                self.locale,
                "录像复盘库与 Multi-PV AI 分析",
                "錄像復盤庫與 Multi-PV AI 分析",
                "Match Replay Archive & Multi-PV Analysis",
                "リプレイ再生＆Multi-PV 解析",
            ),
            self.replays.entries.len(),
        );
        let h_inner = render_ff8_panel(frame.buffer_mut(), header, Some(&h_title), true, theme);
        if h_inner.height >= 1 {
            let note = self.status_toast.as_deref().unwrap_or(tr4(
                self.locale,
                "每场对局自动归档至 replays/；支持单步回放、多轮加赛、交易明细与 Top-5 Multi-PV 分析。",
                "每場對局自動歸檔至 replays/；支援單步回放、多輪加賽、交易明細與 Top-5 Multi-PV 分析。",
                "Every finished match is archived to replays/; step through extra rounds, Trade & Top-5 Multi-PV.",
                "対局終了ごとに自動保存。延長戦・トレード・Top-5 Multi-PV 解析に対応。",
            ));
            frame.buffer_mut().set_string(
                h_inner.x + 1,
                h_inner.y,
                truncate_ellipsis(note, h_inner.width.saturating_sub(2) as usize),
                Style::default().fg(theme.status_fg).bg(theme.panel_bg),
            );
        }

        let left_w = (body.width * 56 / 100).clamp(38, 72).min(body.width);
        let left = Rect::new(body.x, body.y, left_w, body.height);
        let right = Rect::new(
            body.x + left_w,
            body.y,
            body.width.saturating_sub(left_w),
            body.height,
        );

        let replay_count = self.replays.entries.len();
        let list_title = format!(
            "{} ({}/{})",
            tr4(
                self.locale,
                "最近对局录像 (最新在前)",
                "最近對局錄像 (最新在前)",
                "Saved Replays (Newest First)",
                "保存済リプレイ (新着順)",
            ),
            if replay_count == 0 {
                0
            } else {
                self.replays.list_cursor.min(replay_count - 1) + 1
            },
            replay_count,
        );
        let l_inner = render_ff8_panel(frame.buffer_mut(), left, Some(&list_title), true, theme);

        let buf = frame.buffer_mut();
        if self.replays.entries.is_empty() {
            let empty_msg = tr4(
                self.locale,
                "尚无本地对局录像。完成任意一局快速对局或职业生涯对局后将自动保存！",
                "尚無本地對局錄像。完成任意一局快速對局或職業生涯對局後將自動保存！",
                "No replays saved yet. Complete any Quick Match or Career duel to archive one automatically!",
                "リプレイがまだありません。クイック対戦またはキャリア対局を完了すると自動保存されます！",
            );
            buf.set_string(
                l_inner.x + 1,
                l_inner.y + 1,
                truncate_ellipsis(empty_msg, l_inner.width.saturating_sub(2) as usize),
                Style::default().fg(theme.text_muted).bg(theme.panel_bg),
            );
        } else {
            let max_rows = l_inner.height as usize;
            let clamped = self
                .replays
                .list_cursor
                .min(self.replays.entries.len().saturating_sub(1));
            self.replays.list_cursor = clamped;
            let scroll = if clamped >= max_rows && max_rows > 0 {
                clamped + 1 - max_rows
            } else {
                0
            };
            for (row_idx, entry) in self
                .replays
                .entries
                .iter()
                .skip(scroll)
                .take(max_rows)
                .enumerate()
            {
                let y = l_inner.y + row_idx as u16;
                let r = Rect::new(l_inner.x, y, l_inner.width, 1);
                self.hits.list_rows.push(r);
                let real_idx = scroll + row_idx;
                let sel = real_idx == clamped;
                let bg = if sel { theme.select_bg } else { theme.panel_bg };
                let (res_tag, fg) = match entry.record.final_outcome {
                    Some(MatchOutcome::Win(Owner::Player)) => {
                        (tr4(self.locale, "胜", "勝", "W", "勝"), theme.positive)
                    }
                    Some(MatchOutcome::Win(Owner::Opponent)) => {
                        (tr4(self.locale, "负", "負", "L", "負"), theme.opponent_red)
                    }
                    Some(MatchOutcome::Draw) => {
                        (tr4(self.locale, "平", "平", "D", "分"), theme.warning)
                    }
                    None => ("?", theme.text_muted),
                };
                let st = if sel {
                    Style::default()
                        .fg(theme.select_fg)
                        .bg(bg)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(fg).bg(bg)
                };
                for x in r.x..(r.x + r.width) {
                    buf[(x, y)].set_symbol(" ").set_style(st);
                }
                let ptr = if sel { "☞ " } else { "  " };
                let last_r = entry.record.rounds.last();
                let score_s = last_r
                    .map(|lr| format!("{}:{}", lr.score_player, lr.score_opponent))
                    .unwrap_or_else(|| "-:-".into());
                let rounds_n = entry.record.rounds.len();
                let line = format!("{ptr}[{res_tag} {score_s} · R{rounds_n}] {}", entry.label);
                buf.set_string(r.x, y, truncate_ellipsis(&line, r.width as usize), st);
            }
        }

        // Right summary panel
        let r_inner = render_ff8_panel(
            buf,
            right,
            Some(tr4(
                self.locale,
                "录像档案详情",
                "錄像檔案詳情",
                "Replay Summary",
                "リプレイ詳細",
            )),
            false,
            theme,
        );
        if let Some(entry) = self.replays.entries.get(self.replays.list_cursor) {
            let rec = &entry.record;
            let mut cy = r_inner.y;
            let max_y = r_inner.y + r_inner.height;
            let max_w = r_inner.width.saturating_sub(2) as usize;
            let total_moves: usize = rec.rounds.iter().map(|r| r.moves.len()).sum();
            let details = [
                entry.label.clone(),
                format!(
                    "{}: {}",
                    tr4(self.locale, "规则组合", "規則組合", "Rules", "ルール"),
                    format_rules_summary(rec.rules, self.locale),
                ),
                format!(
                    "{}: {}  │  {}: {} ({} {})",
                    tr4(self.locale, "交易规则", "交易規則", "Trade", "トレード"),
                    trade_rule_label(rec.trade_rule, self.locale),
                    tr4(self.locale, "总轮数", "總輪數", "Rounds", "ラウンド"),
                    rec.rounds.len(),
                    total_moves,
                    tr4(self.locale, "手", "手", "plies", "手"),
                ),
                format!(
                    "{}: {}",
                    tr4(self.locale, "归档文件", "歸檔檔案", "Archive", "ファイル"),
                    entry.filename,
                ),
            ];
            for (i, line) in details.iter().enumerate() {
                if cy >= max_y {
                    break;
                }
                buf.set_string(
                    r_inner.x + 1,
                    cy,
                    truncate_ellipsis(line, max_w),
                    Style::default()
                        .fg(if i == 0 { theme.accent } else { theme.text })
                        .bg(theme.panel_bg),
                );
                cy += 1;
            }
            if let Some(ref ts) = rec.trade_settlement
                && !ts.transfers.is_empty()
                && cy + 1 < max_y
            {
                cy += 1;
                let thdr = tr4(
                    self.locale,
                    "── 战后交易流向 ──",
                    "── 戰後交易流向 ──",
                    "── Trade Transfers ──",
                    "── トレード結果 ──",
                );
                buf.set_string(
                    r_inner.x + 1,
                    cy,
                    truncate_ellipsis(thdr, max_w),
                    Style::default().fg(theme.warning).bg(theme.panel_bg_alt),
                );
                cy += 1;
                for tr in &ts.transfers {
                    if cy >= max_y {
                        break;
                    }
                    let arrow = if tr.to == Owner::Player {
                        tr4(self.locale, "→ 蓝方", "→ 藍方", "→ BLUE", "→ 青")
                    } else {
                        tr4(self.locale, "→ 红方", "→ 紅方", "→ RED", "→ 赤")
                    };
                    let tline =
                        format!("  {} {arrow}", self.data.card_name(tr.card_id, self.locale));
                    buf.set_string(
                        r_inner.x + 1,
                        cy,
                        truncate_ellipsis(&tline, max_w),
                        Style::default().fg(theme.text_muted).bg(theme.panel_bg_alt),
                    );
                    cy += 1;
                }
            }
        }

        let specs = [
            ButtonSpec::new(
                tr4(
                    self.locale,
                    "[Enter] 播放复盘",
                    "[Enter] 播放復盤",
                    "[Enter] Watch Replay",
                    "[Enter] 再生",
                ),
                theme.positive,
            )
            .enabled(!self.replays.entries.is_empty()),
            ButtonSpec::new(
                tr4(
                    self.locale,
                    "[R] 刷新列表",
                    "[R] 刷新列表",
                    "[R] Refresh",
                    "[R] 更新",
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

    fn render_replays_watch(&mut self, frame: &mut Frame, area: Rect, theme: &ThemePalette) {
        let Some(snap) = self
            .replays
            .snapshots
            .get(self.replays.step_cursor)
            .cloned()
        else {
            self.replays.view = ReplayView::List;
            return;
        };
        let glyphs = self.glyphs();
        let bp = LayoutBreakpoint::classify(area.width, area.height);
        let total_steps = self.replays.snapshots.len().saturating_sub(1);
        let total_rounds = self
            .replays
            .active_record
            .as_ref()
            .map(|r| r.rounds.len())
            .unwrap_or(1);

        let hud_h = if matches!(bp, LayoutBreakpoint::L0Compact) {
            2u16
        } else {
            3u16
        };
        let footer_h = 6u16;
        let body_h = area.height.saturating_sub(hud_h + footer_h);
        let hud_rect = Rect::new(area.x, area.y, area.width, hud_h);
        let body_rect = Rect::new(area.x, area.y + hud_h, area.width, body_h);
        let footer_rect = Rect::new(area.x, area.y + hud_h + body_h, area.width, footer_h);

        let st = &snap.state;
        let sp = st.score(Owner::Player);
        let so = st.score(Owner::Opponent);
        let play_badge = if self.replays.autoplay {
            tr4(
                self.locale,
                "▶ 自动播放",
                "▶ 自動播放",
                "▶ AUTO",
                "▶ 自動再生",
            )
        } else {
            tr4(
                self.locale,
                "⏸ 步进复盘",
                "⏸ 步進復盤",
                "⏸ STEP",
                "⏸ 一時停止",
            )
        };
        let sd_tag = if snap.round_index > 0 {
            format!(" · SD#{}", snap.round_index)
        } else {
            String::new()
        };
        let grade = self.coach_ply(&snap).map_or("", |p| p.grade.symbol());
        let hud_title = format!(
            "{} · R{}/{total_rounds}{sd_tag} P{}/9 · {}/{total_steps} · {play_badge} {grade}",
            self.replays.active_label,
            snap.round_index + 1,
            snap.ply_in_round,
            self.replays.step_cursor,
        );

        {
            let buf = frame.buffer_mut();
            let h_inner = render_ff8_panel(buf, hud_rect, Some(&hud_title), true, theme);
            if h_inner.height >= 1 {
                let status = if let Some(ref toast) = self.status_toast {
                    toast.clone()
                } else {
                    format!(
                        " ◆ {}: {so} : {sp} :{} ■  │  {}  │  {}",
                        tr4(self.locale, "红", "紅", "RED", "赤"),
                        tr4(self.locale, "蓝", "藍", "BLUE", "青"),
                        format_rules_summary(st.rules(), self.locale),
                        trade_rule_label(st.trade_rule(), self.locale),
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

            if self.replays.coach_show {
                self.render_coach_panel(buf, body_rect, &snap, theme);
            } else {
                // Layout: Opponent Hand + 3×3 Board + Player Hand + Right Multi-PV / Move Analysis Panel
                let show_analysis_col = body_rect.width >= 104;
                let analysis_w = if show_analysis_col {
                    (body_rect.width * 28 / 100).clamp(30, 44)
                } else {
                    0
                };
                let play_w = body_rect.width.saturating_sub(analysis_w);
                let hand_w = match bp {
                    LayoutBreakpoint::L3Cinema => 24u16,
                    LayoutBreakpoint::L2Standard => 20u16,
                    LayoutBreakpoint::L1Medium => 18u16,
                    LayoutBreakpoint::L0Compact | LayoutBreakpoint::TooSmall => 16u16,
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

                render_hand_panel(
                    buf,
                    left_rect,
                    &HandRenderParams {
                        card_back: self
                            .sprites
                            .card_back(&self.career.exchange.equipped_card_back)
                            .and_then(|s| s.board()),
                        graphics_mode: self.graphics_mode,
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
                        owner_label: tr4(self.locale, "红方手牌", "紅方手牌", "Red Hand", "赤手札"),
                    },
                );

                let last_cell = snap.last_move.as_ref().map(|(mv, _)| mv.cell);
                let geom = render_board(
                    buf,
                    center_rect,
                    &BoardRenderParams {
                        state: st,
                        data: &self.data,
                        sprites: &self.sprites,
                        presenter: &self.replays.idle_presenter,
                        theme,
                        locale: self.locale,
                        bp,
                        graphics_mode: self.graphics_mode,
                        cursor_cell: last_cell.unwrap_or(4),
                        board_cursor_active: last_cell.is_some(),
                        placing_mode: false,
                        inspect_mode: false,
                        preview: None,
                        guided_cell: None,
                    },
                );
                self.hits.board_cells = geom.cells;

                render_hand_panel(
                    buf,
                    right_rect,
                    &HandRenderParams {
                        card_back: self
                            .sprites
                            .card_back(&self.career.exchange.equipped_card_back)
                            .and_then(|s| s.board()),
                        graphics_mode: self.graphics_mode,
                        side: Owner::Player,
                        hand: st.hand(Owner::Player),
                        data: &self.data,
                        theme,
                        locale: self.locale,
                        show_faces: true,
                        is_active_turn: st.turn() == Owner::Player,
                        interactive_cursor: None,
                        locked_slot: None,
                        guided_slot: None,
                        owner_label: tr4(
                            self.locale,
                            "蓝方手牌",
                            "藍方手牌",
                            "Blue Hand",
                            "青手札",
                        ),
                    },
                );

                if show_analysis_col {
                    let a_rect = Rect::new(
                        body_rect.x + play_w,
                        body_rect.y,
                        analysis_w,
                        body_rect.height,
                    );
                    self.render_replay_analysis_sidebar(buf, a_rect, &snap, theme);
                }
            }
        }

        // Bottom ButtonBar
        let pv_lbl = if self.replays.multipv_enabled {
            tr4(
                self.locale,
                "[T] Top-5:开",
                "[T] Top-5:開",
                "[T] Top-5:ON",
                "[T] 解析:ON",
            )
        } else {
            tr4(
                self.locale,
                "[T] Top-5:关",
                "[T] Top-5:關",
                "[T] Top-5:OFF",
                "[T] 解析:OFF",
            )
        };
        let specs = [
            ButtonSpec::new(
                tr4(
                    self.locale,
                    "[←] 上一步",
                    "[←] 上一步",
                    "[←] Prev",
                    "[←] 前へ",
                ),
                theme.accent_alt,
            ),
            ButtonSpec::new(
                tr4(
                    self.locale,
                    "[→] 下一步",
                    "[→] 下一步",
                    "[→] Next",
                    "[→] 次へ",
                ),
                theme.accent_alt,
            ),
            ButtonSpec::new(
                if self.replays.autoplay {
                    tr4(
                        self.locale,
                        "[Space] 暂停",
                        "[Space] 暫停",
                        "[Space] Pause",
                        "[Space] 停止",
                    )
                } else {
                    tr4(
                        self.locale,
                        "[Space] 播放",
                        "[Space] 播放",
                        "[Space] Play",
                        "[Space] 再生",
                    )
                },
                theme.positive,
            ),
            ButtonSpec::new(pv_lbl, theme.warning),
            ButtonSpec::new(
                tr4(
                    self.locale,
                    "[C] 复制TTPos",
                    "[C] 複製TTPos",
                    "[C] TTPos",
                    "[C] TTPos",
                ),
                theme.player_blue,
            ),
            ButtonSpec::new(
                tr4(
                    self.locale,
                    "[Esc] 列表",
                    "[Esc] 列表",
                    "[Esc] List",
                    "[Esc] 一覧",
                ),
                theme.border,
            ),
        ];
        self.hits.button_rects = render_button_bar(
            frame,
            Rect::new(footer_rect.x, footer_rect.y, footer_rect.width, 3),
            &specs,
            0,
            false,
            ButtonOrientation::Horizontal,
            1,
            theme,
            &glyphs,
        );
        let action_prompt = |action| {
            if glyphs.is_gamepad() {
                self.controls.gamepad_label(action, glyphs.style())
            } else {
                self.controls.first_key_label(action)
            }
        };
        let coach_label = format!(
            "{} [{}]",
            if self.replays.coach_job.is_some() {
                self.ui("coach.analyzing")
            } else if self.replays.coach_show {
                self.ui("action.back")
            } else {
                self.ui("coach.start")
            },
            action_prompt(crate::input::RebindableAction::MoveUp)
        );
        let jump_label = format!(
            "{} [{}]",
            self.ui(
                if self
                    .coach_turning_step()
                    .is_some_and(|step| step < self.replays.step_cursor)
                {
                    "coach.previous_turning_point"
                } else {
                    "coach.next_turning_point"
                }
            ),
            action_prompt(crate::input::RebindableAction::MoveDown)
        );
        let coach_specs = [
            ButtonSpec::new(&coach_label, theme.accent),
            ButtonSpec::new(&jump_label, theme.warning).enabled(
                self.coach_turning_step().is_some_and(|step| {
                    step != self.replays.step_cursor || !self.replays.coach_show
                }),
            ),
        ];
        self.hits.button_rects.extend(render_button_bar(
            frame,
            Rect::new(footer_rect.x, footer_rect.y + 3, footer_rect.width, 3),
            &coach_specs,
            0,
            false,
            ButtonOrientation::Horizontal,
            1,
            theme,
            &glyphs,
        ));
    }

    fn render_coach_panel(
        &mut self,
        buf: &mut ratatui::buffer::Buffer,
        area: Rect,
        snap: &ReplaySnapshot,
        theme: &ThemePalette,
    ) {
        let inner = render_ff8_panel(buf, area, Some(self.ui("coach.title")), true, theme);
        let style = Style::default().fg(theme.text).bg(theme.panel_bg);
        if let Some(report) = &self.replays.coach_report {
            let summary = format!(
                "{} · ■ {:.1}% ({})   ◆ {:.1}% ({})",
                self.ui("coach.accuracy"),
                report.player.accuracy_pct,
                report.player.analyzed_plies,
                report.opponent.accuracy_pct,
                report.opponent.analyzed_plies
            );
            buf.set_string(
                inner.x,
                inner.y,
                truncate_ellipsis(&summary, inner.width as usize),
                style,
            );
            let left_w = inner.width / 2;
            let chart = Rect::new(inner.x, inner.y + 1, left_w, inner.height.saturating_sub(1));
            let detail = Rect::new(chart.right(), chart.y, inner.width - left_w, chart.height);
            buf.set_string(
                chart.x,
                chart.y,
                truncate_ellipsis(self.ui("coach.score_chart"), chart.width as usize),
                style,
            );
            // Plot signed net card difference on a common -10..+10 scale.
            let offset = self.replays.active_record.as_ref().map_or(0, |r| {
                r.rounds
                    .iter()
                    .take(snap.round_index)
                    .map(|round| round.moves.len())
                    .sum::<usize>()
            });
            for (ply, score) in report
                .player_score_trend
                .iter()
                .skip(offset)
                .take(9)
                .enumerate()
            {
                let y = chart.y + 1 + ply as u16;
                if y >= chart.bottom() {
                    break;
                }
                let idx = offset + ply;
                let analysis = report.plies.iter().find(|p| p.ply_index == idx);
                let grade = analysis.map_or("—", |p| p.grade.symbol());
                let move_desc = analysis.map_or("—".into(), |p| {
                    format!("{}→{}", p.played_move.hand_slot + 1, p.played_move.cell + 1)
                });
                let line = if let Some(score) = score {
                    let n = score.abs().round().clamp(0.0, 10.0) as usize;
                    let negative = if *score < 0.0 {
                        "-".repeat(n)
                    } else {
                        String::new()
                    };
                    let positive = if *score > 0.0 {
                        "+".repeat(n)
                    } else {
                        String::new()
                    };
                    format!(
                        "{:>2} {:<2} {:<3} {:>10}|{:<10} {score:+.1}",
                        ply + 1,
                        grade,
                        move_desc,
                        negative,
                        positive
                    )
                } else {
                    format!("{:>2} {:<2} {move_desc}", ply + 1, grade)
                };
                let rect = Rect::new(chart.x, y, chart.width, 1);
                self.hits.list_rows.push(rect);
                let row_style = if snap.ply_in_round == ply + 1 {
                    Style::default().fg(theme.select_fg).bg(theme.select_bg)
                } else {
                    style
                };
                for x in rect.x..rect.right() {
                    buf[(x, y)].set_style(row_style).set_symbol(" ");
                }
                buf.set_string(
                    rect.x,
                    y,
                    truncate_ellipsis(&line, rect.width as usize),
                    row_style,
                );
            }
            let selected = self.coach_ply(snap);
            let mut lines = vec![self.ui("coach.turning_point_tip").to_owned()];
            if let Some(p) = selected {
                let move_txt = |m: MoveAction| {
                    format!(
                        "#{} → ({},{})",
                        m.hand_slot + 1,
                        m.cell / 3 + 1,
                        m.cell % 3 + 1
                    )
                };
                lines.push(format!(
                    "{} {}",
                    p.grade.symbol(),
                    self.ui(&format!("coach.grade_{}", p.grade.code()))
                ));
                lines.push(format!(
                    "{} {} ({:+.1})",
                    self.ui("coach.played_move"),
                    move_txt(p.played_move),
                    p.played_diff
                ));
                lines.push(format!(
                    "{} {} ({:+.1})",
                    self.ui("coach.best_move"),
                    move_txt(p.best_move),
                    p.best_diff
                ));
                lines.push(format!("{}: {:.1}", self.ui("coach.score_loss"), p.loss));
                lines.push(format!(
                    "PV {}",
                    p.best_pv
                        .iter()
                        .map(|&m| move_txt(m))
                        .collect::<Vec<_>>()
                        .join(" · ")
                ));
            }
            if !report.skipped_plies.is_empty() {
                lines.push(format!(
                    "⚠ {}/{}",
                    report.skipped_plies.len(),
                    report.player_score_trend.len()
                ));
            }
            let mut y = detail.y;
            for line in lines {
                for row in super::tutorial::wrap_text_cols(&line, detail.width as usize) {
                    if y >= detail.bottom() {
                        return;
                    }
                    buf.set_string(
                        detail.x,
                        y,
                        truncate_ellipsis(&row, detail.width as usize),
                        style,
                    );
                    y += 1;
                }
            }
        } else {
            let elapsed = self
                .anim_clock_ms
                .saturating_sub(self.replays.coach_started_ms);
            let line = if self.replays.coach_job.is_some() {
                format!(
                    "{} {} · {:.1}s",
                    self.ui("coach.analyzing"),
                    [".", "..", "..."][(elapsed / 300 % 3) as usize],
                    elapsed as f32 / 1000.0
                )
            } else {
                self.ui("coach.start").to_owned()
            };
            buf.set_string(
                inner.x,
                inner.y,
                truncate_ellipsis(&line, inner.width as usize),
                style,
            );
        }
    }

    fn render_replay_analysis_sidebar(
        &self,
        buf: &mut ratatui::buffer::Buffer,
        area: Rect,
        snap: &ReplaySnapshot,
        theme: &ThemePalette,
    ) {
        let title = tr4(
            self.locale,
            "步进明细与 Top-5 Multi-PV",
            "步進明細與 Top-5 Multi-PV",
            "Step Detail & Top-5 Multi-PV",
            "棋譜詳細・Top-5 Multi-PV",
        );
        let inner = render_ff8_panel(buf, area, Some(title), false, theme);
        if inner.width < 12 || inner.height < 6 {
            return;
        }
        let mut cy = inner.y;
        let max_y = inner.y + inner.height;
        let max_w = inner.width.saturating_sub(1) as usize;

        // 1. Current step event summary
        let step_desc = if snap.sudden_death_transition {
            format!(
                "★ {} {} #{}",
                rule_flag_label(ttt_core::RuleFlags::SUDDEN_DEATH, self.locale),
                tr4(self.locale, "加赛", "加賽", "Round", "第",),
                snap.round_index
            )
        } else if let Some((mv, ref res)) = snap.last_move {
            let who = match res.actor {
                Owner::Player => tr4(self.locale, "蓝方", "藍方", "Blue", "青"),
                Owner::Opponent => tr4(self.locale, "红方", "紅方", "Red", "赤"),
            };
            let cname = self.data.card_name(res.card_id, self.locale);
            let r = mv.cell / 3 + 1;
            let c = mv.cell % 3 + 1;
            let mut tags = String::new();
            if res.triggered_same {
                tags.push_str(&format!(
                    " {}!",
                    rule_flag_label(ttt_core::RuleFlags::SAME, self.locale)
                ));
            } else if res.triggered_plus {
                tags.push_str(&format!(
                    " {}!",
                    rule_flag_label(ttt_core::RuleFlags::PLUS, self.locale)
                ));
            }
            let flips = res.total_flips();
            if flips > 0 {
                tags.push_str(&format!(" ×{flips}"));
            }
            format!("{who}: {cname} → ({r},{c}){tags}")
        } else {
            tr4(
                self.locale,
                "开局初始局面 (按 → 步进或 Space 播放)",
                "開局初始局面 (按 → 步進或 Space 播放)",
                "Opening position (Right to step / Space to play)",
                "初期盤面 (→で進む / Spaceで自動再生)",
            )
            .to_string()
        };
        if cy < max_y {
            buf.set_string(
                inner.x,
                cy,
                truncate_ellipsis(&step_desc, max_w),
                Style::default()
                    .fg(theme.accent)
                    .bg(theme.panel_bg)
                    .add_modifier(Modifier::BOLD),
            );
            cy += 2;
        }

        // 2. Final Trade Settlement if on the last snapshot
        if self.replays.step_cursor + 1 == self.replays.snapshots.len()
            && let Some(ref rec) = self.replays.active_record
            && let Some(ref ts) = rec.trade_settlement
            && cy + 1 < max_y
        {
            let thdr = tr4(
                self.locale,
                "── 终局交易结算 ──",
                "── 終局交易結算 ──",
                "── Trade Settlement ──",
                "── トレード精算 ──",
            );
            buf.set_string(
                inner.x,
                cy,
                truncate_ellipsis(thdr, max_w),
                Style::default().fg(theme.warning).bg(theme.panel_bg),
            );
            cy += 1;
            if ts.transfers.is_empty() {
                if cy < max_y {
                    let none_s = tr4(
                        self.locale,
                        "  (无卡牌易主)",
                        "  (無卡牌易主)",
                        "  (No card transfers)",
                        "  (移動なし)",
                    );
                    buf.set_string(
                        inner.x,
                        cy,
                        truncate_ellipsis(none_s, max_w),
                        Style::default().fg(theme.text_muted).bg(theme.panel_bg),
                    );
                    cy += 1;
                }
            } else {
                for tr in &ts.transfers {
                    if cy >= max_y {
                        break;
                    }
                    let side = if tr.to == Owner::Player {
                        "→■"
                    } else {
                        "→◆"
                    };
                    let s = format!("  {} {side}", self.data.card_name(tr.card_id, self.locale));
                    buf.set_string(
                        inner.x,
                        cy,
                        truncate_ellipsis(&s, max_w),
                        Style::default().fg(theme.positive).bg(theme.panel_bg),
                    );
                    cy += 1;
                }
            }
            cy += 1;
        }

        // 3. Top-5 Multi-PV Fair Analysis (`[T]`)
        if cy < max_y {
            let pv_hdr = tr4(
                self.locale,
                "── Top-5 公平 AI 复盘 [T] ──",
                "── Top-5 公平 AI 復盤 [T] ──",
                "── Top-5 Fair Multi-PV [T] ──",
                "── Top-5 公平 AI 解析 [T] ──",
            );
            buf.set_string(
                inner.x,
                cy,
                truncate_ellipsis(pv_hdr, max_w),
                Style::default()
                    .fg(theme.accent_alt)
                    .bg(theme.panel_bg_alt)
                    .add_modifier(Modifier::BOLD),
            );
            cy += 1;
        }

        if !self.replays.multipv_enabled {
            if cy < max_y {
                let off_hint = tr4(
                    self.locale,
                    "按 [T] 实时计算当前局面 Top-5 候选着法、WDL 胜率条与主变 PV。",
                    "按 [T] 即時計算目前局面 Top-5 候選著法、WDL 勝率條與主變 PV。",
                    "Press [T] to compute Top-5 fair BotView moves, WDL bars & PV.",
                    "[T]キーで現局面の Top-5 候補手・WDL勝率バー・読み筋を表示。",
                );
                buf.set_string(
                    inner.x,
                    cy,
                    truncate_ellipsis(off_hint, max_w),
                    Style::default().fg(theme.text_muted).bg(theme.panel_bg_alt),
                );
            }
            return;
        }

        if !matches!(snap.state.phase(), MatchPhase::InProgress) {
            if cy < max_y {
                let fin = tr4(
                    self.locale,
                    "(本轮已结束，请步退至对局中进行分析)",
                    "(本輪已結束，請步退至對局中進行分析)",
                    "(Round ended — step back to analyze moves)",
                    "(対局終了 — 前の手に戻って解析)",
                );
                buf.set_string(
                    inner.x,
                    cy,
                    truncate_ellipsis(fin, max_w),
                    Style::default().fg(theme.text_muted).bg(theme.panel_bg_alt),
                );
            }
            return;
        }

        if self.replays.multipv_job.is_some() {
            if cy < max_y {
                let busy = tr4(
                    self.locale,
                    "ttt-engine 正在计算 Top-5 候选着法...",
                    "ttt-engine 正在計算 Top-5 候選著法...",
                    "ttt-engine computing Top-5 lines...",
                    "ttt-engine Top-5 候補手を解析中...",
                );
                buf.set_string(
                    inner.x,
                    cy,
                    truncate_ellipsis(busy, max_w),
                    Style::default().fg(theme.warning).bg(theme.panel_bg_alt),
                );
            }
            return;
        }

        if let Some(ref res) = self.replays.multipv_result {
            for entry in res.lines.iter().take(5) {
                if cy >= max_y {
                    break;
                }
                render_multipv_row(buf, inner.x, &mut cy, max_y, max_w, entry, theme);
            }
        }
    }
}

fn render_multipv_row(
    buf: &mut ratatui::buffer::Buffer,
    x: u16,
    cy: &mut u16,
    max_y: u16,
    max_w: usize,
    entry: &MultiPvEntry,
    theme: &ThemePalette,
) {
    let r = entry.best_move.cell / 3 + 1;
    let c = entry.best_move.cell % 3 + 1;
    let exact = if entry.exact { "=" } else { "" };
    let head = format!(
        "#{}: [{}]→({r},{c}) {exact}{:+.1} d{}",
        entry.rank,
        entry.best_move.hand_slot + 1,
        entry.score_diff,
        entry.depth,
    );
    buf.set_string(
        x,
        *cy,
        truncate_ellipsis(&head, max_w),
        Style::default()
            .fg(if entry.rank == 1 {
                theme.accent
            } else {
                theme.text
            })
            .bg(theme.panel_bg_alt)
            .add_modifier(if entry.rank == 1 {
                Modifier::BOLD
            } else {
                Modifier::empty()
            }),
    );
    *cy += 1;

    // Visual WDL win-rate bar + compact percentage
    if *cy < max_y {
        let [w, d, l] = entry.wdl_permille;
        let bar_cols = 10usize;
        let w_n = (usize::from(w) * bar_cols + 500) / 1000;
        let d_n = (usize::from(d) * bar_cols + 500) / 1000;
        let w_n = w_n.min(bar_cols);
        let d_n = d_n.min(bar_cols.saturating_sub(w_n));
        let l_n = bar_cols.saturating_sub(w_n + d_n);
        let mut bx = x + 2;
        for _ in 0..w_n {
            if bx < x + max_w as u16 {
                buf[(bx, *cy)]
                    .set_symbol("█")
                    .set_style(Style::default().fg(theme.positive).bg(theme.panel_bg_alt));
                bx += 1;
            }
        }
        for _ in 0..d_n {
            if bx < x + max_w as u16 {
                buf[(bx, *cy)]
                    .set_symbol("▓")
                    .set_style(Style::default().fg(theme.warning).bg(theme.panel_bg_alt));
                bx += 1;
            }
        }
        for _ in 0..l_n {
            if bx < x + max_w as u16 {
                buf[(bx, *cy)].set_symbol("░").set_style(
                    Style::default()
                        .fg(theme.opponent_red)
                        .bg(theme.panel_bg_alt),
                );
                bx += 1;
            }
        }
        let pct = format!(" W{} D{} L{}", w / 10, d / 10, l / 10);
        let rem = max_w.saturating_sub((bx - x) as usize);
        if rem > 0 {
            buf.set_string(
                bx,
                *cy,
                truncate_ellipsis(&pct, rem),
                Style::default()
                    .fg(Color::Rgb(0xC8, 0xD2, 0xE2))
                    .bg(theme.panel_bg_alt),
            );
        }
        *cy += 1;
    }

    // Principal variation line (up to 4 moves)
    if *cy < max_y && !entry.pv.is_empty() {
        let pv_tokens: Vec<String> = entry
            .pv
            .iter()
            .take(4)
            .map(|m| format!("{}@{}", m.hand_slot + 1, m.cell + 1))
            .collect();
        let pv_s = format!("  PV: {}", pv_tokens.join(" → "));
        buf.set_string(
            x,
            *cy,
            truncate_ellipsis(&pv_s, max_w),
            Style::default().fg(theme.text_muted).bg(theme.panel_bg_alt),
        );
        *cy += 1;
    }
}
