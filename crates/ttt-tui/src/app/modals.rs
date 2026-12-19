// SPDX-License-Identifier: GPL-3.0-only
//! Modal overlays: Pause Menu (with OSC 52 `TTPos` clipboard export), Help modal,
//! and Local 2P closed-hand privacy curtain (`app/modals.rs`).

use super::*;
use crate::widgets::{
    button_bar::{ButtonOrientation, ButtonSpec, render_button_bar, step_next, step_prev},
    draw_centered_text, render_ff8_panel, tr4, truncate_ellipsis,
};
use crossterm::event::KeyEvent;
use ratatui::{
    Frame,
    layout::Rect,
    style::{Modifier, Style},
};
use ttt_core::TTPos;

const PAUSE_ITEMS: usize = 5;

impl App {
    pub(super) fn handle_modal_key(&mut self, key: KeyEvent) {
        if let Some(action) = self.controls.resolve_key(key) {
            self.handle_modal_action(action);
        }
    }

    pub(super) fn handle_modal_action(&mut self, action: InputAction) {
        match self.modal.clone() {
            ActiveModal::None => {}
            ActiveModal::Help => match action {
                InputAction::Cancel | InputAction::Help | InputAction::Confirm => {
                    self.modal = ActiveModal::None;
                }
                InputAction::Quit => self.should_quit = true,
                _ => {}
            },
            ActiveModal::PauseMenu { cursor } => match action {
                InputAction::MoveUp => {
                    self.modal = ActiveModal::PauseMenu {
                        cursor: step_prev(cursor, PAUSE_ITEMS),
                    };
                }
                InputAction::MoveDown => {
                    self.modal = ActiveModal::PauseMenu {
                        cursor: step_next(cursor, PAUSE_ITEMS),
                    };
                }
                InputAction::Confirm => self.activate_pause_item(cursor),
                InputAction::Cancel => self.modal = ActiveModal::None,
                InputAction::Quit => self.should_quit = true,
                _ => {}
            },
            ActiveModal::RuleMixPrompt {
                npc_id,
                region,
                cursor,
            } => match action {
                InputAction::MoveLeft => {
                    self.modal = ActiveModal::RuleMixPrompt {
                        npc_id,
                        region,
                        cursor: step_prev(
                            cursor,
                            if self.career.exchange.rule_survey_tickets > 0
                                && self.rule_survey.is_none()
                            {
                                4
                            } else {
                                3
                            },
                        ),
                    };
                }
                InputAction::MoveRight => {
                    self.modal = ActiveModal::RuleMixPrompt {
                        npc_id,
                        region,
                        cursor: step_next(
                            cursor,
                            if self.career.exchange.rule_survey_tickets > 0
                                && self.rule_survey.is_none()
                            {
                                4
                            } else {
                                3
                            },
                        ),
                    };
                }
                InputAction::Confirm => self.activate_rule_mix_choice(npc_id, region, cursor),
                InputAction::Cancel => self.modal = ActiveModal::None,
                InputAction::Quit => self.should_quit = true,
                _ => {}
            },
            ActiveModal::CareerReport(_) => match action {
                InputAction::Confirm | InputAction::Cancel => {
                    self.modal = ActiveModal::None;
                    self.open_career_world();
                }
                InputAction::Quit => self.should_quit = true,
                _ => {}
            },
            ActiveModal::ConfirmResetCareer { cursor } => match action {
                InputAction::MoveLeft | InputAction::MoveRight => {
                    self.modal = ActiveModal::ConfirmResetCareer {
                        cursor: (cursor + 1) % 2,
                    };
                }
                InputAction::Confirm => {
                    self.modal = ActiveModal::None;
                    if cursor == 1 {
                        self.reset_career_now();
                    }
                }
                InputAction::Cancel => self.modal = ActiveModal::None,
                InputAction::Quit => self.should_quit = true,
                _ => {}
            },
        }
    }

    pub(super) fn activate_pause_item(&mut self, idx: usize) {
        self.modal = ActiveModal::None;
        match idx {
            // 0: Resume
            0 => {}
            // 1: Copy current TTPos via OSC 52 clipboard
            1 => {
                if let Some(ref st) = self.match_state {
                    let pos_str = if self.quick_cfg.mode == MatchMode::Local2P {
                        TTPos::from_match_state(st).to_string()
                    } else {
                        st.to_bot_view(Owner::Player).to_ttpos().to_string()
                    };
                    self.copy_to_clipboard(&pos_str);
                }
            }
            // 2: System Settings
            2 => self.open_settings(),
            // 3: Restart Match
            3 => self.rematch_current_context(),
            // 4: Return to Career World or Play Hub
            _ => {
                self.ai_job = None;
                self.multipv_job = None;
                self.multipv_result = None;
                self.trade_state = None;
                self.hotseat_curtain = None;
                self.locked_hand_slot = None;
                self.clear_chronicle_pending();
                if matches!(self.match_context, ActiveMatchContext::Tournament { .. }) {
                    self.leave_tournament_match();
                } else if self.match_context == ActiveMatchContext::WorkshopPlaytest {
                    self.leave_workshop_playtest();
                } else if matches!(self.match_context, ActiveMatchContext::Draft { .. }) {
                    self.leave_draft_match();
                } else if self.match_context != ActiveMatchContext::QuickMatch {
                    self.open_career_world();
                } else {
                    self.screen = ScreenMode::Hub;
                }
            }
        }
    }

    pub(super) fn render_active_modal(
        &mut self,
        frame: &mut Frame,
        area: Rect,
        theme: &ThemePalette,
    ) {
        match self.modal.clone() {
            ActiveModal::None => {}
            ActiveModal::PauseMenu { cursor } => {
                self.render_pause_modal(frame, area, cursor, theme)
            }
            ActiveModal::Help => self.render_help_modal(frame, area, theme),
            ActiveModal::RuleMixPrompt {
                npc_id,
                region,
                cursor,
            } => self.render_rule_mix_modal(frame, area, &npc_id, region, cursor, theme),
            ActiveModal::CareerReport(view) => {
                self.render_career_report_modal(frame, area, &view, theme)
            }
            ActiveModal::ConfirmResetCareer { cursor } => {
                self.render_confirm_reset_career_modal(frame, area, cursor, theme)
            }
        }
    }

    fn render_pause_modal(
        &mut self,
        frame: &mut Frame,
        area: Rect,
        cursor: usize,
        theme: &ThemePalette,
    ) {
        let glyphs = self.glyphs();
        let w = 44u16.min(area.width.saturating_sub(4));
        let h = 15u16.min(area.height.saturating_sub(2));
        let rect = Rect::new(
            area.x + area.width.saturating_sub(w) / 2,
            area.y + area.height.saturating_sub(h) / 2,
            w,
            h,
        );
        let title = tr4(
            self.locale,
            "对局菜单 · PAUSE",
            "對局選單 · PAUSE",
            "Match Menu · PAUSE",
            "ポーズメニュー",
        );
        let inner = render_ff8_panel(frame.buffer_mut(), rect, Some(title), true, theme);

        let specs = [
            ButtonSpec::new(
                tr4(
                    self.locale,
                    "继续对局 Resume",
                    "繼續對局 Resume",
                    "Resume Match",
                    "対戦に戻る",
                ),
                theme.positive,
            ),
            ButtonSpec::new(
                tr4(
                    self.locale,
                    "复制当前局面 TTPos (OSC 52)",
                    "複製目前局面 TTPos (OSC 52)",
                    "Copy Position TTPos (OSC 52)",
                    "局面 TTPos コピー",
                ),
                theme.accent_alt,
            ),
            ButtonSpec::new(
                tr4(
                    self.locale,
                    "系统设置 Settings",
                    "系統設定 Settings",
                    "System Settings",
                    "システム設定",
                ),
                theme.accent,
            ),
            ButtonSpec::new(
                tr4(
                    self.locale,
                    "重新开局 Restart",
                    "重新開局 Restart",
                    "Restart Match",
                    "最初からやり直す",
                ),
                theme.warning,
            ),
            ButtonSpec::new(
                tr4(
                    self.locale,
                    "返回大厅 Return to Hub",
                    "返回大廳 Return to Hub",
                    "Return to Hub",
                    "ハブへ戻る",
                ),
                theme.opponent_red,
            ),
        ];
        self.hits.modal_button_rects = render_button_bar(
            frame,
            inner,
            &specs,
            cursor,
            true,
            ButtonOrientation::Vertical,
            1,
            theme,
            &glyphs,
        );
    }

    fn render_help_modal(&self, frame: &mut Frame, area: Rect, theme: &ThemePalette) {
        let glyphs = self.glyphs();
        let w = area.width.saturating_sub(6).clamp(48, 76);
        let h = area.height.saturating_sub(4).clamp(14, 20);
        let rect = Rect::new(
            area.x + area.width.saturating_sub(w) / 2,
            area.y + area.height.saturating_sub(h) / 2,
            w,
            h,
        );
        let title = tr4(
            self.locale,
            "九宫幻卡操作指南 · Controls & Shortcuts",
            "九宮幻卡操作指南 · Controls & Shortcuts",
            "Triple Triad Controls & Shortcuts",
            "トリプルトライアド 操作一覧",
        );
        let inner = render_ff8_panel(frame.buffer_mut(), rect, Some(title), true, theme);
        let lines = [
            format!(
                "{} / 1-5 : {}",
                glyphs.dir_ud(),
                tr4(
                    self.locale,
                    "在手牌中选卡（支持 WASD / 方向键 / HJKL / 手柄 / 鼠标）",
                    "在手牌中選卡（支援 WASD / 方向鍵 / HJKL / 手把 / 滑鼠）",
                    "Select card in hand (Arrows / WASD / HJKL / Pad / Mouse)",
                    "手札選択 (矢印/WASD/HJKL/パッド/マウス)"
                )
            ),
            format!(
                "{} : {}",
                glyphs.confirm(),
                tr4(
                    self.locale,
                    "锁定手牌 → 落子 / 快进动画 / 确认菜单",
                    "鎖定手牌 → 落子 / 快進動畫 / 確認選單",
                    "Lock card -> Place / Skip animation / Confirm",
                    "カード選択 → 配置 / 演出スキップ / 決定"
                )
            ),
            format!(
                "{} : {}",
                glyphs.cancel_or_rclick(),
                tr4(
                    self.locale,
                    "退回选牌 / 打开对局菜单 / 返回上一页",
                    "退回選牌 / 開啟對局選單 / 返回上一頁",
                    "Back to hand / Pause Menu / Return",
                    "手札へ戻る / ポーズメニュー / 戻る"
                )
            ),
            format!(
                "{} : {}",
                glyphs.inspect(),
                tr4(
                    self.locale,
                    "进入棋盘自由检视模式，查看任意已落卡牌详情",
                    "進入棋盤自由檢視模式，查看任意已落卡牌詳情",
                    "Inspect Board (browse any placed card details)",
                    "盤面確認モード（配置済カードの詳細閲覧）"
                )
            ),
            format!(
                "[X] : {}",
                tr4(
                    self.locale,
                    "开关 Multi-PV 公平分析面板（严格基于 BotView，热座禁用）",
                    "開關 Multi-PV 公平分析面板（嚴格基於 BotView，熱座停用）",
                    "Toggle fair Multi-PV Analysis (BotView only, off in 2P)",
                    "Multi-PV 公平解析パネル切替 (ローカル2P無効)"
                )
            ),
            format!(
                "{} : {}",
                glyphs.render_mode(),
                tr4(
                    self.locale,
                    "热切 Halfblock 24-bit 像素卡面 / TextOnly 纯字符模式",
                    "熱切 Halfblock 24-bit 像素卡面 / TextOnly 純字元模式",
                    "Toggle Halfblock 24-bit Pixel / TextOnly mode",
                    "ピクセル / 文字モード切替"
                )
            ),
            format!(
                "[T] / [L] : {}",
                tr4(
                    self.locale,
                    "实时循环切换 7 套 FFVIII 主题 / 4 国语言",
                    "即時循環切換 7 套 FFVIII 主題 / 4 國語言",
                    "Cycle all 7 FFVIII themes / 4 languages",
                    "7テーマ切替 / 4言語切替"
                )
            ),
            format!(
                "[Ctrl+R] : {}",
                tr4(
                    self.locale,
                    "热重载外部 --assets-dir / assets_override/ 中的 .px v3 资产",
                    "熱重載外部 --assets-dir / assets_override/ 中的 .px v3 資產",
                    "Hot-reload external .px v3 sprites",
                    "外部 .px v3 アセット再読込"
                )
            ),
            format!(
                "[R] / [H] / [C] : {}",
                tr4(
                    self.locale,
                    "打开对局菜单 / 教学定位与残局提示 / OSC 52 复制 TTPos",
                    "開啟對局選單 / 教學定位與殘局提示 / OSC 52 複製 TTPos",
                    "Open Pause Menu / Hint or Focus / Copy TTPos via OSC 52",
                    "ポーズメニュー / ヒント・推奨フォーカス / TTPosコピー"
                )
            ),
            format!(
                "[←/→] / [Space] / [T] : {}",
                tr4(
                    self.locale,
                    "录像单步回放 / 自动播放暂停 / 录像页开关 Top-5 Multi-PV",
                    "錄像單步回放 / 自動播放暫停 / 錄像頁開關 Top-5 Multi-PV",
                    "Replay step / Autoplay pause / Toggle Top-5 Multi-PV in Replays",
                    "リプレイ送り / 自動再生停止 / Top-5 Multi-PV 切替"
                )
            ),
        ]
        .map(|line| glyphs.format_inline_keys(&line));

        let buf = frame.buffer_mut();
        for (i, line) in lines.iter().enumerate() {
            let y = inner.y + i as u16;
            if y >= inner.y + inner.height.saturating_sub(1) {
                break;
            }
            let bg = if y < rect.y + rect.height / 2 {
                theme.panel_bg
            } else {
                theme.panel_bg_alt
            };
            buf.set_string(
                inner.x + 1,
                y,
                truncate_ellipsis(line, inner.width.saturating_sub(2) as usize),
                Style::default().fg(theme.text).bg(bg),
            );
        }
        let close_hint = format!(
            "{} {}",
            glyphs.cancel_or_rclick(),
            tr4(
                self.locale,
                "关闭帮助",
                "關閉說明",
                "Close Help",
                "ヘルプを閉じる"
            )
        );
        draw_centered_text(
            buf,
            inner,
            inner.y + inner.height - 1,
            &close_hint,
            Style::default()
                .fg(theme.accent)
                .bg(theme.panel_bg_alt)
                .add_modifier(Modifier::BOLD),
        );
    }

    pub(super) fn render_hotseat_curtain_modal(
        &self,
        frame: &mut Frame,
        area: Rect,
        curtain: HotseatCurtain,
        theme: &ThemePalette,
    ) {
        let glyphs = self.glyphs();
        let w = 52u16.min(area.width.saturating_sub(4));
        let h = 9u16.min(area.height.saturating_sub(2));
        let rect = Rect::new(
            area.x + area.width.saturating_sub(w) / 2,
            area.y + area.height.saturating_sub(h) / 2,
            w,
            h,
        );
        let (who, accent) = match curtain.next_side {
            Owner::Player => (
                tr4(
                    self.locale,
                    "■ 蓝方 (Player 1)",
                    "■ 藍方 (Player 1)",
                    "■ BLUE (PLAYER 1)",
                    "■ 青 (1P)",
                ),
                theme.player_blue,
            ),
            Owner::Opponent => (
                tr4(
                    self.locale,
                    "◆ 红方 (Player 2)",
                    "◆ 紅方 (Player 2)",
                    "◆ RED (PLAYER 2)",
                    "◆ 赤 (2P)",
                ),
                theme.opponent_red,
            ),
        };
        let title = tr4(
            self.locale,
            "本地双人 · 防窥隐私幕布",
            "本地雙人 · 防窺隱私幕布",
            "Local 2P · Privacy Curtain",
            "ローカル 2P · 手札保護幕",
        );
        let inner = render_ff8_panel(frame.buffer_mut(), rect, Some(title), true, theme);
        let buf = frame.buffer_mut();

        if inner.height >= 2 {
            draw_centered_text(
                buf,
                inner,
                inner.y + 1,
                &format!(
                    "{} {who}",
                    tr4(
                        self.locale,
                        "请交接给：",
                        "請交接給：",
                        "Pass controls to:",
                        "交代してください："
                    )
                ),
                Style::default()
                    .fg(accent)
                    .bg(theme.panel_bg)
                    .add_modifier(Modifier::BOLD),
            );
        }
        if inner.height >= 4 {
            draw_centered_text(
                buf,
                inner,
                inner.y + 3,
                tr4(
                    self.locale,
                    "双方暗牌已隐藏，确认对方离开视野后再翻开",
                    "雙方暗牌已隱藏，確認對方離開視野後再翻開",
                    "Hidden hands are masked. Confirm when ready to reveal.",
                    "手札は隠されています。準備ができたら確認を押してください。",
                ),
                Style::default().fg(theme.text_muted).bg(theme.panel_bg_alt),
            );
        }
        if inner.height >= 6 {
            let prompt = format!(
                "{} / {}",
                glyphs.confirm(),
                tr4(
                    self.locale,
                    "按确认键或点击任意位置显示手牌",
                    "按確認鍵或點擊任意位置顯示手牌",
                    "Press Confirm or click anywhere to reveal hand",
                    "決定キーまたはクリックで手札を表示"
                )
            );
            draw_centered_text(
                buf,
                inner,
                inner.y + 5,
                &prompt,
                Style::default()
                    .fg(theme.accent)
                    .bg(theme.panel_bg_alt)
                    .add_modifier(Modifier::BOLD),
            );
        }
    }
}
