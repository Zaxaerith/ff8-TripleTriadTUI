// SPDX-License-Identifier: GPL-3.0-only
//! Complete 3×3 Triple Triad tabletop match lifecycle, two-stage input (`SelectCard` → `PlaceCard`
//! and `InspectBoard`), non-blocking `MatchPresenter` beats, Local 2P closed-hand privacy curtain,
//! background AI / external TTI worker polling, fair Multi-PV analysis, and post-match Trade flow.

use super::*;
use crate::data::{REGION_PRESETS, format_rules_summary, rule_flag_label, trade_rule_label};
use crate::presenter::PresenterCommand;
use crate::tti_client::{AiMoveJob, MultiPvJob};
use crate::widgets::{
    board::{BoardRenderParams, LayoutBreakpoint, PlacementPreview, render_board},
    button_bar::{ButtonOrientation, ButtonSpec, render_button_bar, step_next, step_prev},
    card_detail::{DetailPanelParams, render_compact_log_strip, render_detail_sidebar},
    hand::{HandRenderParams, render_hand_panel},
    render_ff8_panel, tr4,
    trade::{ManualTradePicker, TradeViewState, render_trade_screen},
    truncate_ellipsis,
};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Modifier, Style},
};
use ttt_ai::{GoalMode, SearchConfig};
use ttt_core::{
    MatchConfig, MatchOutcome, MatchPhase, MoveAction, Owner, RuleFlags, TradeRule,
    diff_claim_count, element_modifier, resolve_trade,
};

impl App {
    pub fn start_quick_match(&mut self) {
        self.match_seed_counter = self.match_seed_counter.wrapping_add(1);
        let seed = self.match_seed_counter;
        let rules = self.quick_cfg.rules;

        let (p_hand, o_hand) = if rules.has(RuleFlags::RANDOM)
            || self.quick_cfg.deck_mode == DeckDealMode::BalancedRandom
        {
            let ph = self.data.draw_tier_hand(1, 10, seed);
            let oh = self
                .data
                .draw_matched_opponent_hand(ph, seed.wrapping_add(77));
            (ph, oh)
        } else {
            let ph = self.quick_cfg.player_deck;
            let oh = match self.quick_cfg.mode {
                MatchMode::Local2P => self.quick_cfg.opponent_deck,
                MatchMode::VsAi(_) | MatchMode::VsExternalTti => self
                    .data
                    .draw_matched_opponent_hand(ph, seed.wrapping_add(31)),
            };
            (ph, oh)
        };

        let cfg = MatchConfig {
            seed,
            rules,
            profile: self.quick_cfg.profile,
            trade_rule: self.quick_cfg.trade_rule,
            ..MatchConfig::default()
        };

        let state = match MatchState::new(cfg, p_hand, o_hand) {
            Ok(state) => state,
            Err(_) => {
                // Never crash the game on a malformed setup: report and return to the Hub.
                self.push_toast(tr4(
                    self.locale,
                    "对局初始化失败：卡组数据无效",
                    "對局初始化失敗：卡組資料無效",
                    "Failed to start match: invalid deck data",
                    "対戦の初期化に失敗しました：デッキデータが無効です",
                ));
                self.screen = ScreenMode::Hub;
                return;
            }
        };
        let label = format!(
            "Quick · {} · {}",
            format_rules_summary(rules, self.locale),
            trade_rule_label(self.quick_cfg.trade_rule, self.locale)
        );
        self.launch_match_state(state, ActiveMatchContext::QuickMatch, label);
    }

    pub(super) fn launch_match_state(
        &mut self,
        state: MatchState,
        context: ActiveMatchContext,
        start_log_label: String,
    ) {
        let first_turn = state.first_turn();
        self.clear_chronicle_pending();
        self.match_context = context;
        self.practice.result = None;
        if !matches!(
            self.match_context,
            ActiveMatchContext::QuickMatch | ActiveMatchContext::WorkshopPlaytest
        ) || self.quick_cfg.mode == MatchMode::Local2P
        {
            self.practice.preview_enabled = false;
            self.practice.eval_enabled = false;
            self.multipv_enabled = false;
        }
        self.match_state = Some(state);
        self.presenter.reset();
        self.play_state = PlayInputState::SelectCard;
        self.hand_cursor = 0;
        self.locked_hand_slot = None;
        self.board_cursor = 4;
        self.hotseat_curtain = None;
        self.trade_state = None;
        self.trade_career_finalized = false;
        self.ai_job = None;
        self.multipv_job = None;
        self.multipv_result = None;
        self.modal = ActiveModal::None;
        self.match_log.clear();
        self.match_log.push(start_log_label);

        self.screen = ScreenMode::Tabletop;
        self.presenter
            .start_coin_toss(first_turn, self.controls.anim_speed);
        self.drain_instant_presentation();
    }

    pub(super) fn rematch_current_context(&mut self) {
        match self.match_context.clone() {
            ActiveMatchContext::QuickMatch => self.start_quick_match(),
            ActiveMatchContext::Tournament { .. } => self.launch_tournament_match(),
            ActiveMatchContext::WorkshopPlaytest => self.launch_workshop_playtest(),
            ActiveMatchContext::Draft { .. } => self.launch_draft_match(),
            ActiveMatchContext::CareerNpc { npc_id, .. } => {
                self.initiate_career_npc_challenge(npc_id);
            }
            ActiveMatchContext::CareerTrial { trial_id, .. } => {
                self.start_career_trial_match(&trial_id);
            }
        }
    }

    pub(super) fn is_human_turn(&self) -> bool {
        let Some(ref st) = self.match_state else {
            return false;
        };
        if !matches!(st.phase(), MatchPhase::InProgress) {
            return false;
        }
        match self.quick_cfg.mode {
            MatchMode::Local2P => true,
            MatchMode::VsAi(_) | MatchMode::VsExternalTti => st.turn() == Owner::Player,
        }
    }

    pub(super) fn active_human_side(&self) -> Owner {
        match self.quick_cfg.mode {
            MatchMode::Local2P => self
                .match_state
                .as_ref()
                .map(MatchState::turn)
                .unwrap_or(Owner::Player),
            MatchMode::VsAi(_) | MatchMode::VsExternalTti => Owner::Player,
        }
    }

    pub(super) fn dismiss_hotseat_curtain(&mut self) {
        if let Some(curtain) = self.hotseat_curtain.take() {
            self.play_state = PlayInputState::SelectCard;
            self.locked_hand_slot = None;
            let len = self
                .match_state
                .as_ref()
                .map(|s| s.hand(curtain.next_side).len())
                .unwrap_or(0);
            if len == 0 {
                self.hand_cursor = 0;
            } else if self.hand_cursor >= len {
                self.hand_cursor = len - 1;
            }
        }
    }

    pub(super) fn toggle_multipv(&mut self) {
        if !self.practice_allowed() {
            self.push_toast(self.ui("practice.disabled_in_ranked"));
            return;
        }
        self.multipv_enabled = !self.multipv_enabled;
        self.multipv_job = None;
        self.multipv_result = None;
        if self.multipv_enabled {
            self.maybe_spawn_multipv();
            self.push_toast(tr4(
                self.locale,
                "公平 Multi-PV 分析：开启",
                "公平 Multi-PV 分析：開啟",
                "Multi-PV Fair Analysis: ON",
                "公平 Multi-PV 解析：ON",
            ));
        } else {
            self.push_toast(tr4(
                self.locale,
                "公平 Multi-PV 分析：关闭",
                "公平 Multi-PV 分析：關閉",
                "Multi-PV Fair Analysis: OFF",
                "公平 Multi-PV 解析：OFF",
            ));
        }
    }

    pub(super) fn tick_tabletop(&mut self, dt: Duration) {
        if !matches!(self.modal, ActiveModal::None) || self.hotseat_curtain.is_some() {
            return;
        }

        // 1. Advance non-blocking presentation animation state machine
        let speed = self.controls.anim_speed;
        if let Some(cmd) = self.presenter.tick(dt, speed) {
            self.handle_presenter_command(cmd);
        }

        // 2. Poll non-blocking background AI / TTI worker thread
        if !self.presenter.is_blocking()
            && let Some(ref job) = self.ai_job
            && let Some(result) = job.try_poll()
        {
            self.ai_job = None;
            if let Some(decision) = result {
                if let Some(note) = decision.fallback_notice {
                    self.push_toast(note);
                }
                let tag = if decision.nodes > 0 {
                    format!(
                        "{} ({}ms/{}n)",
                        decision.source_label, decision.elapsed_ms, decision.nodes
                    )
                } else {
                    format!("{} ({}ms)", decision.source_label, decision.elapsed_ms)
                };
                self.commit_move_and_animate(decision.action, Some(&tag));
            }
        }

        // 3. Poll non-blocking Multi-PV analysis thread
        if let Some(ref job) = self.multipv_job
            && let Some(res) = job.try_poll()
        {
            let key = job.ply_key;
            self.multipv_job = None;
            if let Some(ref st) = self.match_state
                && (st.sudden_death_round(), st.ply()) == key
            {
                self.multipv_result = Some(res);
            }
        }
    }

    fn drain_instant_presentation(&mut self) {
        if self.controls.anim_speed != crate::input::AnimSpeed::Instant {
            return;
        }
        for _ in 0..32 {
            if !self.presenter.is_blocking() {
                break;
            }
            if let Some(cmd) = self
                .presenter
                .tick(Duration::ZERO, crate::input::AnimSpeed::Instant)
            {
                self.handle_presenter_command(cmd);
            }
        }
    }

    pub(super) fn handle_presenter_command(&mut self, cmd: PresenterCommand) {
        let speed = self.controls.anim_speed;
        match cmd {
            PresenterCommand::CoinTossFinished => {
                self.begin_active_turn(true);
            }
            PresenterCommand::MovePresentationFinished => {
                let Some(ref st) = self.match_state else {
                    return;
                };
                match st.phase() {
                    MatchPhase::InProgress => self.begin_active_turn(false),
                    MatchPhase::SuddenDeathPending { next_round } => {
                        let next_first = st.first_turn().flip();
                        self.match_log.push(format!(
                            "5-5 {} → {} R{next_round}!",
                            tr4(self.locale, "平局", "平局", "Draw", "引き分け"),
                            rule_flag_label(RuleFlags::SUDDEN_DEATH, self.locale)
                        ));
                        self.presenter
                            .start_sudden_death_swap(next_round, next_first, speed);
                        self.drain_instant_presentation();
                    }
                    MatchPhase::Finished(outcome) => {
                        let sp = st.score(Owner::Player);
                        let so = st.score(Owner::Opponent);
                        self.presenter.start_match_finish(outcome, sp, so, speed);
                        self.drain_instant_presentation();
                    }
                }
            }
            PresenterCommand::SuddenDeathReady => {
                let advanced = match self.match_state.as_mut() {
                    Some(st) => st.advance_sudden_death().is_ok(),
                    None => false,
                };
                if !advanced {
                    // Never continue into a desynced Sudden Death round: bail out cleanly.
                    self.push_toast(tr4(
                        self.locale,
                        "加时赛切换失败，已返回主菜单",
                        "加時賽切換失敗，已返回主選單",
                        "Sudden Death swap failed — returning to the Hub",
                        "サドンデス切替に失敗しました（ハブへ戻ります）",
                    ));
                    self.match_state = None;
                    self.hotseat_curtain = None;
                    self.screen = ScreenMode::Hub;
                    return;
                }
                self.multipv_result = None;
                self.multipv_job = None;
                self.begin_active_turn(true);
            }
            PresenterCommand::MatchFinishReady => {
                self.enter_trade_screen();
            }
        }
    }

    fn begin_active_turn(&mut self, is_round_start: bool) {
        let Some(ref st) = self.match_state else {
            return;
        };
        if !matches!(st.phase(), MatchPhase::InProgress) {
            return;
        }

        let turn = st.turn();
        self.play_state = PlayInputState::SelectCard;
        self.locked_hand_slot = None;
        let hand_len = st.hand(turn).len();
        if hand_len == 0 {
            self.hand_cursor = 0;
        } else if self.hand_cursor >= hand_len {
            self.hand_cursor = hand_len - 1;
        }
        // Pick first empty board cell near center as default placement cursor
        if st.board()[usize::from(self.board_cursor)].is_some()
            && let Some(empty) = (0..9u8).find(|&c| st.board()[usize::from(c)].is_none())
        {
            self.board_cursor = empty;
        }

        match self.quick_cfg.mode {
            MatchMode::Local2P => {
                // Show privacy curtain whenever Open is OFF so neither player peeks at the other's hand
                if !st.rules().has(RuleFlags::OPEN) {
                    self.hotseat_curtain = Some(HotseatCurtain { next_side: turn });
                } else if is_round_start {
                    self.hotseat_curtain = None;
                }
            }
            MatchMode::VsAi(diff) => {
                if turn == Owner::Opponent {
                    let view = st.to_bot_view(Owner::Opponent);
                    let mut cfg = SearchConfig::for_difficulty(
                        diff,
                        self.match_seed_counter
                            .wrapping_add(u32::from(st.ply()) * 13),
                    );
                    cfg.threads = self.ai_threads.count();
                    cfg.goal = goal_for_trade(st.trade_rule());
                    self.ai_job = Some(AiMoveJob::spawn(
                        view,
                        (*self.data.catalog).clone(),
                        cfg,
                        None,
                    ));
                } else {
                    self.maybe_spawn_multipv();
                }
            }
            MatchMode::VsExternalTti => {
                if turn == Owner::Opponent {
                    let view = st.to_bot_view(Owner::Opponent);
                    let mut cfg = SearchConfig::for_difficulty(
                        AiDifficulty::SeeD,
                        self.match_seed_counter
                            .wrapping_add(u32::from(st.ply()) * 13),
                    );
                    cfg.threads = self.ai_threads.count();
                    cfg.goal = goal_for_trade(st.trade_rule());
                    self.ai_job = Some(AiMoveJob::spawn(
                        view,
                        (*self.data.catalog).clone(),
                        cfg,
                        self.external_engine_cmd.clone(),
                    ));
                } else {
                    self.maybe_spawn_multipv();
                }
            }
        }
    }

    fn maybe_spawn_multipv(&mut self) {
        if !self.multipv_enabled || !self.practice_allowed() {
            return;
        }
        let Some(ref st) = self.match_state else {
            return;
        };
        if !matches!(st.phase(), MatchPhase::InProgress) || st.turn() != Owner::Player {
            return;
        }
        // Contract 3: Strictly pass sanitized `&BotView`!
        let view = st.to_bot_view(Owner::Player);
        let mut cfg =
            SearchConfig::for_difficulty(AiDifficulty::CcMaster, st.seed().wrapping_add(9));
        cfg.threads = self.ai_threads.count();
        cfg.multipv = 4;
        cfg.goal = goal_for_trade(st.trade_rule());
        self.multipv_result = None;
        self.multipv_job = Some(MultiPvJob::spawn(view, (*self.data.catalog).clone(), cfg));
    }

    pub(super) fn commit_move_and_animate(&mut self, action: MoveAction, actor_tag: Option<&str>) {
        let Some(ref mut st) = self.match_state else {
            return;
        };
        let board_before = *st.board();
        let res = match st.apply_move(action, self.data.catalog) {
            Ok(r) => r,
            Err(err) => {
                let label = tr4(
                    self.locale,
                    "落子无效",
                    "落子無效",
                    "Move error",
                    "着手エラー",
                );
                self.push_toast(format!("{label}: {err}"));
                return;
            }
        };

        self.record_chronicle_ply(&res, &board_before);
        self.multipv_job = None;
        self.multipv_result = None;
        self.locked_hand_slot = None;
        self.play_state = PlayInputState::SelectCard;

        let card_name = self.data.card_name(res.card_id, self.locale);
        let side_s = match res.actor {
            Owner::Player => "B",
            Owner::Opponent => actor_tag.unwrap_or("R"),
        };
        let r = res.cell / 3 + 1;
        let c = res.cell % 3 + 1;
        let mut entry = format!("{side_s}: {card_name}→({r},{c})");
        if res.triggered_same {
            entry.push_str(&format!(
                " {}!",
                rule_flag_label(RuleFlags::SAME, self.locale)
            ));
        } else if res.triggered_plus {
            entry.push_str(&format!(
                " {}!",
                rule_flag_label(RuleFlags::PLUS, self.locale)
            ));
        }
        let flips = res.total_flips();
        if flips > 0 {
            entry.push_str(&format!(" ×{flips}"));
        }
        self.match_log.push(entry);

        self.presenter
            .start_move_resolution(res, self.controls.anim_speed);
        self.drain_instant_presentation();
    }

    pub(super) fn can_offer_agreed_draw(&self) -> bool {
        self.screen == ScreenMode::Tabletop
            && matches!(self.modal, ActiveModal::None)
            && self.hotseat_curtain.is_none()
            && self
                .match_state
                .as_ref()
                .is_some_and(MatchState::can_agree_draw)
    }

    fn agreed_draw_label(&self) -> String {
        let glyphs = self.glyphs();
        let key = if glyphs.is_gamepad() {
            GamepadButtonToken::RightBumper.label(glyphs.style())
        } else {
            "D"
        };
        format!(
            "{} [{key}]",
            tr4(
                self.locale,
                "协商和局",
                "協商和局",
                "Agree Draw",
                "合意引き分け"
            )
        )
    }

    pub(super) fn handle_tabletop_action(&mut self, action: InputAction) {
        if action == InputAction::AgreeDraw && self.can_offer_agreed_draw() {
            let state = self.match_state.as_mut().unwrap();
            let outcome = state.agree_draw().expect("eligible Sudden Death draw");
            self.ai_job = None;
            self.multipv_job = None;
            self.multipv_result = None;
            self.locked_hand_slot = None;
            self.match_log.push(
                tr4(
                    self.locale,
                    "协商和局",
                    "協商和局",
                    "Agreed draw",
                    "合意引き分け",
                )
                .to_owned(),
            );
            self.presenter.start_match_finish(
                outcome,
                state.score(Owner::Player),
                state.score(Owner::Opponent),
                self.controls.anim_speed,
            );
            self.drain_instant_presentation();
            return;
        }
        if self.presenter.is_blocking() {
            match action {
                InputAction::Confirm => {
                    if let Some(cmd) = self.presenter.skip_current() {
                        self.handle_presenter_command(cmd);
                    }
                }
                InputAction::Cancel => self.modal = ActiveModal::PauseMenu { cursor: 0 },
                InputAction::Quit => self.should_quit = true,
                _ => {}
            }
            return;
        }

        // While AI is thinking in background, allow Pause / Quit / InspectBoard without blocking
        if !self.is_human_turn() {
            match action {
                InputAction::Cancel => self.modal = ActiveModal::PauseMenu { cursor: 0 },
                InputAction::Quit => self.should_quit = true,
                _ => {}
            }
            return;
        }

        let side = self.active_human_side();
        let hand_len = self
            .match_state
            .as_ref()
            .map(|s| s.hand(side).len())
            .unwrap_or(0);

        match self.play_state {
            PlayInputState::SelectCard => match action {
                InputAction::MoveUp => {
                    if hand_len > 0 {
                        self.hand_cursor = step_prev(self.hand_cursor, hand_len);
                    }
                }
                InputAction::MoveDown => {
                    if hand_len > 0 {
                        self.hand_cursor = step_next(self.hand_cursor, hand_len);
                    }
                }
                InputAction::SelectSlot(idx) if idx < hand_len => {
                    self.hand_cursor = idx;
                    self.lock_selected_card();
                }
                InputAction::Confirm => self.lock_selected_card(),
                InputAction::InspectBoard => {
                    self.play_state = PlayInputState::InspectBoard;
                }
                InputAction::Cancel => self.modal = ActiveModal::PauseMenu { cursor: 0 },
                InputAction::Quit => self.should_quit = true,
                _ => {}
            },
            PlayInputState::PlaceCard => match action {
                InputAction::MoveUp => self.move_board_cursor(-1, 0),
                InputAction::MoveDown => self.move_board_cursor(1, 0),
                InputAction::MoveLeft => self.move_board_cursor(0, -1),
                InputAction::MoveRight => self.move_board_cursor(0, 1),
                InputAction::SelectSlot(idx) if idx < hand_len => {
                    self.hand_cursor = idx;
                    self.locked_hand_slot = Some(idx);
                }
                InputAction::Confirm => self.try_place_locked_card_at_cursor(),
                InputAction::Cancel => {
                    self.locked_hand_slot = None;
                    self.play_state = PlayInputState::SelectCard;
                }
                InputAction::InspectBoard => {
                    self.locked_hand_slot = None;
                    self.play_state = PlayInputState::InspectBoard;
                }
                InputAction::Quit => self.should_quit = true,
                _ => {}
            },
            PlayInputState::InspectBoard => match action {
                InputAction::MoveUp => self.move_board_cursor(-1, 0),
                InputAction::MoveDown => self.move_board_cursor(1, 0),
                InputAction::MoveLeft => self.move_board_cursor(0, -1),
                InputAction::MoveRight => self.move_board_cursor(0, 1),
                InputAction::Cancel | InputAction::InspectBoard | InputAction::Confirm => {
                    self.play_state = PlayInputState::SelectCard;
                }
                InputAction::Quit => self.should_quit = true,
                _ => {}
            },
        }
    }

    pub(super) fn lock_selected_card(&mut self) {
        let side = self.active_human_side();
        let hand_len = self
            .match_state
            .as_ref()
            .map(|s| s.hand(side).len())
            .unwrap_or(0);
        if hand_len == 0 {
            return;
        }
        let slot = self.hand_cursor.min(hand_len - 1);
        self.hand_cursor = slot;
        self.locked_hand_slot = Some(slot);
        self.play_state = PlayInputState::PlaceCard;

        // Jump cursor to an empty cell if currently resting on an occupied tile
        if let Some(ref st) = self.match_state
            && st.board()[usize::from(self.board_cursor)].is_some()
            && let Some(empty) = (0..9u8).find(|&c| st.board()[usize::from(c)].is_none())
        {
            self.board_cursor = empty;
        }
    }

    pub(super) fn try_place_locked_card_at_cursor(&mut self) {
        let Some(slot) = self.locked_hand_slot else {
            return;
        };
        let cell = self.board_cursor;
        let is_empty = self
            .match_state
            .as_ref()
            .is_some_and(|s| s.board()[usize::from(cell)].is_none());
        if !is_empty {
            self.push_toast(tr4(
                self.locale,
                "该格已有卡牌，请选择空位！",
                "該格已有卡牌，請選擇空位！",
                "Cell occupied — choose an empty tile!",
                "そのマスには既にカードがあります！",
            ));
            return;
        }
        self.commit_move_and_animate(
            MoveAction {
                hand_slot: slot as u8,
                cell,
            },
            None,
        );
    }

    fn move_board_cursor(&mut self, dr: i8, dc: i8) {
        let r = (self.board_cursor / 3) as i8;
        let c = (self.board_cursor % 3) as i8;
        let nr = (r + dr).clamp(0, 2) as u8;
        let nc = (c + dc).clamp(0, 2) as u8;
        self.board_cursor = nr * 3 + nc;
    }

    fn compute_placement_preview(&self) -> Option<PlacementPreview> {
        if self.presenter.is_blocking() {
            return None;
        }
        self.practice_preview(
            self.match_state.as_ref()?,
            self.locked_hand_slot,
            self.board_cursor,
            self.play_state == PlayInputState::PlaceCard,
        )
    }

    pub(super) fn render_tabletop(
        &mut self,
        frame: &mut Frame,
        area: Rect,
        bp: LayoutBreakpoint,
        theme: &ThemePalette,
    ) {
        let Some(st) = self.match_state.clone() else {
            return;
        };
        let glyphs = self.glyphs();

        let hud_h = if matches!(bp, LayoutBreakpoint::L0Compact) {
            2u16
        } else {
            3u16
        };
        let footer_h = if matches!(bp, LayoutBreakpoint::L0Compact) {
            1u16
        } else {
            3u16
        };
        let practice_h = self.practice_height();
        let practice_buttons_h = u16::from(self.practice_allowed());
        let body_h = area
            .height
            .saturating_sub(hud_h + footer_h + practice_h + practice_buttons_h);

        let hud_rect = Rect::new(area.x, area.y, area.width, hud_h);
        let body_rect = Rect::new(area.x, area.y + hud_h, area.width, body_h);
        let practice_rect = Rect::new(area.x, area.y + hud_h + body_h, area.width, practice_h);
        let footer_rect = Rect::new(area.x, practice_rect.bottom(), area.width, footer_h);

        // 1. Top HUD Bar (Region/Rules/Trade, Score Red:Blue, Turn/Ply)
        self.render_tabletop_hud(frame.buffer_mut(), hud_rect, &st, bp, theme);

        // 2. Integer-calculated columns (L3 = 4-col, L2/L1/L0 = 3-col)
        let (left_w, board_w, right_w, detail_w) = match bp {
            LayoutBreakpoint::L3Cinema => {
                let d_w = 36u16;
                let b_w = 68u16;
                let rem = area.width.saturating_sub(d_w + b_w);
                let l_w = rem / 2;
                let r_w = rem - l_w;
                (l_w, b_w, r_w, d_w)
            }
            LayoutBreakpoint::L2Standard => {
                let b_w = 56u16.min(area.width.saturating_sub(40));
                let rem = area.width.saturating_sub(b_w);
                let l_w = rem / 2;
                let r_w = rem - l_w;
                (l_w, b_w, r_w, 0)
            }
            LayoutBreakpoint::L1Medium => {
                let b_w = 44u16.min(area.width.saturating_sub(36));
                let rem = area.width.saturating_sub(b_w);
                let l_w = rem / 2;
                let r_w = rem - l_w;
                (l_w, b_w, r_w, 0)
            }
            LayoutBreakpoint::L0Compact | LayoutBreakpoint::TooSmall => {
                let b_w = 35u16.min(area.width.saturating_sub(34));
                let rem = area.width.saturating_sub(b_w);
                let l_w = rem / 2;
                let r_w = rem - l_w;
                (l_w, b_w, r_w, 0)
            }
        };

        let left_rect = Rect::new(body_rect.x, body_rect.y, left_w, body_rect.height);
        let center_rect = Rect::new(body_rect.x + left_w, body_rect.y, board_w, body_rect.height);
        let right_rect = Rect::new(
            body_rect.x + left_w + board_w,
            body_rect.y,
            right_w,
            body_rect.height,
        );
        let detail_rect = Rect::new(
            body_rect.x + left_w + board_w + right_w,
            body_rect.y,
            detail_w,
            body_rect.height,
        );

        let curtain_active = self.hotseat_curtain.is_some();
        let is_open = st.rules().has(RuleFlags::OPEN);
        let (show_opp_faces, show_player_faces) = match self.quick_cfg.mode {
            MatchMode::Local2P => {
                if curtain_active {
                    (false, false)
                } else if is_open {
                    (true, true)
                } else {
                    (st.turn() == Owner::Opponent, st.turn() == Owner::Player)
                }
            }
            MatchMode::VsAi(_) | MatchMode::VsExternalTti => (is_open, true),
        };

        let opp_label = match self.quick_cfg.mode {
            MatchMode::Local2P => tr4(self.locale, "红方 (P2)", "紅方 (P2)", "Red (P2)", "赤 (2P)"),
            MatchMode::VsExternalTti => "TTI Engine",
            MatchMode::VsAi(_) => tr4(self.locale, "红方 (AI)", "紅方 (AI)", "Red (AI)", "赤 (AI)"),
        };
        let player_label = match self.quick_cfg.mode {
            MatchMode::Local2P => tr4(
                self.locale,
                "蓝方 (P1)",
                "藍方 (P1)",
                "Blue (P1)",
                "青 (1P)",
            ),
            _ => tr4(
                self.locale,
                "蓝方 (玩家)",
                "藍方 (玩家)",
                "Blue (You)",
                "青 (自分)",
            ),
        };

        // Split bottom of left panel for compact battle log on L1/L2 (when no 4th detail column)
        let (opp_hand_rect, compact_log_rect) = if detail_w == 0 && left_rect.height >= 22 {
            let log_h = 6u16;
            (
                Rect::new(
                    left_rect.x,
                    left_rect.y,
                    left_rect.width,
                    left_rect.height - log_h,
                ),
                Some(Rect::new(
                    left_rect.x,
                    left_rect.y + left_rect.height - log_h,
                    left_rect.width,
                    log_h,
                )),
            )
        } else {
            (left_rect, None)
        };

        let ai_thinking_text = self.ai_thinking_label();
        let preview = self.compute_placement_preview();

        {
            let buf = frame.buffer_mut();

            // Left: Opponent (Red) Hand
            let opp_interactive = self.quick_cfg.mode == MatchMode::Local2P
                && !curtain_active
                && !self.presenter.is_blocking()
                && st.turn() == Owner::Opponent;
            self.hits.opponent_hand_rects = render_hand_panel(
                buf,
                opp_hand_rect,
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
                    show_faces: show_opp_faces,
                    is_active_turn: st.turn() == Owner::Opponent,
                    interactive_cursor: (opp_interactive
                        && self.play_state == PlayInputState::SelectCard)
                        .then_some(self.hand_cursor),
                    locked_slot: opp_interactive.then_some(self.locked_hand_slot).flatten(),
                    guided_slot: None,
                    owner_label: opp_label,
                },
            );

            if let Some(log_r) = compact_log_rect {
                render_compact_log_strip(
                    buf,
                    log_r,
                    &self.match_log,
                    ai_thinking_text.as_deref(),
                    self.multipv_enabled,
                    self.multipv_result.as_ref(),
                    self.locale,
                    theme,
                );
            }

            // Center: 3×3 Integer-Uniform Board
            let geom = render_board(
                buf,
                center_rect,
                &BoardRenderParams {
                    state: &st,
                    data: &self.data,
                    sprites: &self.sprites,
                    presenter: &self.presenter,
                    theme,
                    locale: self.locale,
                    bp,
                    graphics_mode: self.graphics_mode,
                    cursor_cell: self.board_cursor,
                    board_cursor_active: matches!(
                        self.play_state,
                        PlayInputState::PlaceCard | PlayInputState::InspectBoard
                    ) && !self.presenter.is_blocking()
                        && !curtain_active,
                    placing_mode: self.play_state == PlayInputState::PlaceCard,
                    inspect_mode: self.play_state == PlayInputState::InspectBoard,
                    preview: preview.as_ref(),
                    guided_cell: None,
                },
            );
            self.hits.board_cells = geom.cells;

            // Right: Player (Blue) Hand
            let player_interactive = !curtain_active
                && !self.presenter.is_blocking()
                && st.turn() == Owner::Player
                && self.is_human_turn();
            self.hits.player_hand_rects = render_hand_panel(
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
                    show_faces: show_player_faces,
                    is_active_turn: st.turn() == Owner::Player,
                    interactive_cursor: (player_interactive
                        && self.play_state == PlayInputState::SelectCard)
                        .then_some(self.hand_cursor),
                    locked_slot: player_interactive
                        .then_some(self.locked_hand_slot)
                        .flatten(),
                    guided_slot: None,
                    owner_label: player_label,
                },
            );

            // L3 Cinema 4th column: Card Detail + Fair Multi-PV + Log
            if detail_w > 0 {
                let (focus_cid, focus_owner, focus_emod) =
                    self.resolve_inspected_card(&st, show_opp_faces, show_player_faces);
                render_detail_sidebar(
                    buf,
                    detail_rect,
                    &DetailPanelParams {
                        card_id: focus_cid,
                        owner: focus_owner,
                        element_mod: focus_emod,
                        data: &self.data,
                        sprites: &self.sprites,
                        theme,
                        locale: self.locale,
                        graphics_mode: self.graphics_mode,
                        match_log: &self.match_log,
                        multipv_enabled: self.multipv_enabled,
                        multipv_result: self.multipv_result.as_ref(),
                        multipv_thinking: self.multipv_job.is_some(),
                        ai_thinking_label: ai_thinking_text.as_deref(),
                    },
                );
            }
        }

        self.render_practice(frame.buffer_mut(), practice_rect, preview.as_ref(), theme);
        // 3. Bottom Interactive ButtonBar (zero fake buttons!)
        let lbl_inspect = tr4(
            self.locale,
            "[I] 检视",
            "[I] 檢視",
            "[I] Inspect",
            "[I] 盤面",
        );
        let lbl_mode = tr4(
            self.locale,
            "[M] 像素/字",
            "[M] 像素/字",
            "[M] Mode",
            "[M] 表示",
        );
        let lbl_pv = if self.multipv_enabled {
            "[X] PV:ON"
        } else {
            "[X] PV:OFF"
        };
        let lbl_help = tr4(
            self.locale,
            "[?] 帮助",
            "[?] 說明",
            "[?] Help",
            "[?] ヘルプ",
        );
        let lbl_pause = tr4(
            self.locale,
            "[Esc] 菜单",
            "[Esc] 選單",
            "[Esc] Menu",
            "[Esc] メニュー",
        );

        let mut specs = vec![
            ButtonSpec::new(lbl_inspect, theme.accent),
            ButtonSpec::new(lbl_mode, theme.accent_alt),
            ButtonSpec::new(lbl_pv, theme.positive).enabled(self.practice_allowed()),
            ButtonSpec::new(lbl_help, theme.border_focus),
            ButtonSpec::new(lbl_pause, theme.border),
        ];
        let agreed_draw_label = self.agreed_draw_label();
        if self.can_offer_agreed_draw() {
            specs.push(ButtonSpec::new(&agreed_draw_label, theme.warning));
        }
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
        self.render_practice_buttons(
            frame,
            Rect::new(area.x, footer_rect.bottom(), area.width, practice_buttons_h),
            theme,
        );
    }

    fn render_tabletop_hud(
        &self,
        buf: &mut ratatui::buffer::Buffer,
        area: Rect,
        st: &MatchState,
        bp: LayoutBreakpoint,
        theme: &ThemePalette,
    ) {
        let region_tag = match &self.match_context {
            ActiveMatchContext::Draft { region_id }
            | ActiveMatchContext::Tournament { region_id }
            | ActiveMatchContext::CareerNpc { region_id, .. }
            | ActiveMatchContext::CareerTrial { region_id, .. } => {
                self.data.region_name(*region_id, self.locale)
            }
            ActiveMatchContext::WorkshopPlaytest => self.ui("workshop.playtest"),
            ActiveMatchContext::QuickMatch => match self.quick_cfg.region_preset_idx {
                Some(idx) => match REGION_PRESETS.get(idx) {
                    Some(preset) => self.data.region_name(preset.id, self.locale),
                    None => tr4(self.locale, "自定义", "自訂", "Custom", "カスタム"),
                },
                None => tr4(self.locale, "自定义", "自訂", "Custom", "カスタム"),
            },
        };
        let rules_str = format_rules_summary(st.rules(), self.locale);
        let trade_str = trade_rule_label(st.trade_rule(), self.locale);
        let sp = st.score(Owner::Player);
        let so = st.score(Owner::Opponent);
        let sd_suffix = if st.sudden_death_round() > 0 {
            format!(" · SD#{}", st.sudden_death_round())
        } else {
            String::new()
        };

        let turn_tag = if let Some(thinking) = self.ai_thinking_label() {
            thinking
        } else {
            match st.turn() {
                Owner::Player => tr4(
                    self.locale,
                    "■ 蓝方回合",
                    "■ 藍方回合",
                    "■ BLUE TURN",
                    "■ 青のターン",
                )
                .to_string(),
                Owner::Opponent => tr4(
                    self.locale,
                    "◆ 红方回合",
                    "◆ 紅方回合",
                    "◆ RED TURN",
                    "◆ 赤のターン",
                )
                .to_string(),
            }
        };

        let status = if self.can_offer_agreed_draw() {
            format!("{} · {turn_tag}", self.agreed_draw_label())
        } else {
            self.status_toast.clone().unwrap_or(turn_tag)
        };

        if matches!(bp, LayoutBreakpoint::L0Compact) {
            for y in area.y..(area.y + area.height) {
                for x in area.x..(area.x + area.width) {
                    buf[(x, y)]
                        .set_symbol(" ")
                        .set_style(Style::default().fg(theme.text).bg(theme.panel_bg));
                }
            }
            let row0 = format!(
                " {region_tag} | {rules_str} | {trade_str}   [◆ {so} : {sp} ■]   {}/9{sd_suffix}",
                st.ply()
            );
            buf.set_string(
                area.x,
                area.y,
                truncate_ellipsis(&row0, area.width as usize),
                Style::default()
                    .fg(theme.status_fg)
                    .bg(theme.panel_bg)
                    .add_modifier(Modifier::BOLD),
            );
            if area.height >= 2 {
                let row1 = format!(" {status}");
                buf.set_string(
                    area.x,
                    area.y + 1,
                    truncate_ellipsis(&row1, area.width as usize),
                    Style::default().fg(theme.accent).bg(theme.panel_bg_alt),
                );
            }
            return;
        }

        let title = format!(
            "{region_tag} · {rules_str} · {trade_str} · {}/9{sd_suffix}",
            st.ply()
        );
        let inner = render_ff8_panel(buf, area, Some(&title), true, theme);
        if inner.height == 0 {
            return;
        }
        let red_lbl = tr4(self.locale, "红", "紅", "RED", "赤");
        let blue_lbl = tr4(self.locale, "蓝", "藍", "BLUE", "青");
        let line = format!(" ◆ {red_lbl} {so}  :  {sp} {blue_lbl} ■   │   {status}");
        buf.set_string(
            inner.x,
            inner.y,
            truncate_ellipsis(&line, inner.width as usize),
            Style::default()
                .fg(theme.status_fg)
                .bg(theme.panel_bg)
                .add_modifier(Modifier::BOLD),
        );
    }

    fn ai_thinking_label(&self) -> Option<String> {
        let job = self.ai_job.as_ref()?;
        let dots = match (self.anim_clock_ms / 240) % 4 {
            0 => ".",
            1 => "..",
            2 => "...",
            _ => "",
        };
        let elapsed = job.started_at.elapsed().as_millis();
        Some(format!(
            "{}{dots} ({elapsed}ms)",
            tr4(
                self.locale,
                "对方思考中",
                "對方思考中",
                "Opponent thinking",
                "相手思考中",
            )
        ))
    }

    fn resolve_inspected_card(
        &self,
        st: &MatchState,
        show_opp_faces: bool,
        show_player_faces: bool,
    ) -> (Option<CardId>, Owner, i8) {
        if self.play_state == PlayInputState::InspectBoard
            && let Some(bc) = st.board()[usize::from(self.board_cursor)]
        {
            let card = self.data.card(bc.card_id);
            let emod = element_modifier(
                st.rules(),
                card.element,
                st.cell_elements()[usize::from(self.board_cursor)],
            );
            return (Some(bc.card_id), bc.owner, emod);
        }

        let side = self.active_human_side();
        let visible = match side {
            Owner::Player => show_player_faces,
            Owner::Opponent => show_opp_faces,
        };
        if !visible {
            return (None, side, 0);
        }
        let slot = self.locked_hand_slot.unwrap_or(self.hand_cursor);
        if let Some(entry) = st.hand(side).get(slot) {
            return (Some(entry.card_id), side, 0);
        }
        (None, side, 0)
    }

    // -----------------------------------------------------------------------
    // Post-Match Trade Settlement Flow
    // -----------------------------------------------------------------------

    fn enter_trade_screen(&mut self) {
        let Some(ref st) = self.match_state else {
            self.screen = ScreenMode::Hub;
            return;
        };
        let outcome = st.match_outcome().unwrap_or(MatchOutcome::Draw);
        self.record_chronicle_finish(outcome);
        if matches!(self.match_context, ActiveMatchContext::Tournament { .. }) {
            self.finish_tournament_match(outcome);
            return;
        }
        if self.match_context == ActiveMatchContext::WorkshopPlaytest {
            self.finish_workshop_playtest(outcome);
            return;
        }
        if matches!(self.match_context, ActiveMatchContext::Draft { .. }) {
            self.finish_draft_match(outcome);
            return;
        }
        let st = self.match_state.as_ref().unwrap();
        let rule = st.trade_rule();
        let sp = st.score(Owner::Player);
        let so = st.score(Owner::Opponent);

        let human_winner = match (outcome, self.quick_cfg.mode) {
            (MatchOutcome::Win(Owner::Player), _) => Some(Owner::Player),
            (MatchOutcome::Win(Owner::Opponent), MatchMode::Local2P) => Some(Owner::Opponent),
            _ => None,
        };

        let required_manual = match (rule, human_winner) {
            (TradeRule::One, Some(_)) => Some(1usize),
            (TradeRule::Diff, Some(winner)) => {
                let cnt = diff_claim_count(st.score(winner));
                if cnt > 0 && cnt < 5 { Some(cnt) } else { None }
            }
            _ => None,
        };

        let mut immediate_settlement: Option<ttt_core::TradeSettlement> = None;
        let trade_state = if let (Some(winner), Some(req)) = (human_winner, required_manual) {
            let loser = winner.flip();
            let candidates = st.initial_hand(loser).to_vec();
            let mut selected = vec![false; candidates.len()];
            if req == 1 && !selected.is_empty() {
                selected[0] = true;
            }
            TradeViewState {
                outcome,
                score_player: sp,
                score_opponent: so,
                rule,
                manual_picker: Some(ManualTradePicker {
                    winner,
                    loser,
                    candidate_cards: candidates,
                    required_picks: req,
                    cursor: 0,
                    selected,
                }),
                settlement: None,
                button_cursor: 0,
            }
        } else {
            let settlement = resolve_trade(st, None, self.data.catalog).ok();
            immediate_settlement = settlement.clone();
            TradeViewState {
                outcome,
                score_player: sp,
                score_opponent: so,
                rule,
                manual_picker: None,
                settlement,
                button_cursor: 0,
            }
        };

        self.trade_state = Some(trade_state);
        self.screen = ScreenMode::Trade;

        if let Some(ref set) = immediate_settlement
            && !self.trade_career_finalized
        {
            self.trade_career_finalized = true;
            self.finalize_career_after_trade(outcome, set);
        }
    }

    pub(super) fn handle_trade_action(&mut self, action: InputAction) {
        let Some(ref mut trade) = self.trade_state else {
            self.screen = ScreenMode::Hub;
            return;
        };

        if let Some(ref mut picker) = trade.manual_picker {
            let n = picker.candidate_cards.len().max(1);
            match action {
                InputAction::MoveLeft => {
                    picker.cursor = step_prev(picker.cursor, n);
                    if picker.required_picks == 1 {
                        picker.toggle_current();
                    }
                }
                InputAction::MoveRight => {
                    picker.cursor = step_next(picker.cursor, n);
                    if picker.required_picks == 1 {
                        picker.toggle_current();
                    }
                }
                InputAction::SelectSlot(idx) if idx < n => {
                    picker.cursor = idx;
                    picker.toggle_current();
                }
                InputAction::InspectBoard => picker.toggle_current(),
                InputAction::Confirm => {
                    if picker.required_picks > 1 && picker.selected_count() < picker.required_picks
                    {
                        picker.toggle_current();
                    }
                    if picker.selected_count() == picker.required_picks {
                        let slots = picker.selected_slots();
                        let outcome = trade.outcome;
                        if let Some(ref st) = self.match_state
                            && let Ok(res) = resolve_trade(st, Some(&slots), self.data.catalog)
                        {
                            let settled_clone = res.clone();
                            trade.settlement = Some(res);
                            trade.manual_picker = None;
                            trade.button_cursor = 0;
                            if !self.trade_career_finalized {
                                self.trade_career_finalized = true;
                                self.finalize_career_after_trade(outcome, &settled_clone);
                            }
                        }
                    }
                }
                InputAction::Cancel => self.exit_trade_screen(false),
                InputAction::Quit => self.should_quit = true,
                _ => {}
            }
            return;
        }

        // Settlement complete -> ButtonBar navigation ([Rematch] [Setup] [Hub])
        match action {
            InputAction::MoveLeft => trade.button_cursor = step_prev(trade.button_cursor, 3),
            InputAction::MoveRight => trade.button_cursor = step_next(trade.button_cursor, 3),
            InputAction::Confirm => {
                let idx = trade.button_cursor;
                self.activate_trade_button(idx);
            }
            InputAction::Cancel => self.exit_trade_screen(false),
            InputAction::Quit => self.should_quit = true,
            _ => {}
        }
    }

    /// Canonical exit from the Trade screen. If the manual picker is still open the pending
    /// trade is resolved deterministically first (current picks, or the first `required_picks`
    /// candidates when the selection is incomplete) so career rewards and replays are never
    /// silently dropped, then routes to Career World or the Hub (or Quick Setup when asked).
    pub(super) fn exit_trade_screen(&mut self, to_setup: bool) {
        let is_career = self.match_context != ActiveMatchContext::QuickMatch;
        let pending_slots: Option<Vec<usize>> = self.trade_state.as_ref().and_then(|t| {
            t.manual_picker.as_ref().map(|p| {
                let sel = p.selected_slots();
                if sel.len() == p.required_picks && !sel.is_empty() {
                    sel
                } else {
                    (0..p.required_picks.min(p.candidate_cards.len())).collect()
                }
            })
        });
        if let Some(slots) = pending_slots {
            let outcome = self
                .trade_state
                .as_ref()
                .map(|t| t.outcome)
                .unwrap_or(MatchOutcome::Draw);
            let resolved = self.match_state.as_ref().and_then(|st| {
                resolve_trade(st, Some(&slots), self.data.catalog)
                    .ok()
                    .or_else(|| resolve_trade(st, None, self.data.catalog).ok())
            });
            if let Some(res) = resolved {
                let settled = res.clone();
                if let Some(ref mut t) = self.trade_state {
                    t.settlement = Some(res);
                    t.manual_picker = None;
                    t.button_cursor = 0;
                }
                if !self.trade_career_finalized {
                    self.trade_career_finalized = true;
                    self.finalize_career_after_trade(outcome, &settled);
                }
            }
        }
        if is_career {
            self.open_career_world();
        } else if to_setup {
            self.screen = ScreenMode::QuickSetup;
        } else {
            self.screen = ScreenMode::Hub;
        }
    }

    pub(super) fn activate_trade_button(&mut self, idx: usize) {
        let is_picking = self
            .trade_state
            .as_ref()
            .is_some_and(|t| t.manual_picker.is_some());
        if is_picking {
            match idx {
                0 => self.handle_trade_action(InputAction::Confirm),
                _ => self.exit_trade_screen(false),
            }
        } else {
            match idx {
                0 => self.rematch_current_context(),
                1 => self.exit_trade_screen(true),
                _ => self.exit_trade_screen(false),
            }
        }
    }

    pub(super) fn render_trade(&mut self, frame: &mut Frame, area: Rect, theme: &ThemePalette) {
        let Some(ref trade) = self.trade_state else {
            return;
        };
        let glyphs = self.glyphs();
        let out = render_trade_screen(
            frame,
            area,
            trade,
            &self.data,
            &self.sprites,
            theme,
            self.locale,
            self.graphics_mode,
            &glyphs,
        );
        self.hits.trade_candidate_rects = out.candidate_rects;
        self.hits.button_rects = out.button_rects;
    }
}

const fn goal_for_trade(rule: TradeRule) -> GoalMode {
    match rule {
        TradeRule::Diff => GoalMode::MaxDiff,
        TradeRule::Direct => GoalMode::DirectSafe,
        TradeRule::None | TradeRule::One | TradeRule::All => GoalMode::WinOnly,
    }
}
