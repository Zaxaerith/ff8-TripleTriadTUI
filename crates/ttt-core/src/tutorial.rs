// SPDX-License-Identifier: GPL-3.0-only
//! Balamb Garden 5-lesson deterministic interactive Triple Triad tutorial engine.
//!
//! Zero randomness, zero file I/O, full four-language (`zh-Hans`, `zh-Hant`, `en`, `ja`)
//! guidance, golden highlight targets, gentle coaching feedback on deviations, and
//! serializable completion progress.

use std::sync::OnceLock;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::cards::CardCatalog;
use crate::puzzles::LocalizedText;
use crate::rules::{TradeSettlement, resolve_trade};
use crate::state::{MatchError, MatchPhase, MatchState, MoveAction, MoveResolution};
use crate::ttpos::{TTPos, TTPosError};
use crate::types::{CellIdx, Owner};

/// Total number of lessons in the Balamb Garden interactive tutorial course.
pub const TUTORIAL_LESSON_COUNT: usize = 5;

/// Single guided step inside a [`TutorialLesson`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TutorialStep {
    /// Highlighted hand slot + target board cell expected from the player.
    pub expected_move: MoveAction,
    /// Deterministic scripted opponent reply executed immediately after the player's move.
    pub scripted_opp_reply: Option<MoveAction>,
    /// Instructor prompt shown before the player moves.
    pub prompt: LocalizedText,
    /// Gentle coaching message when the player chooses a different hand card.
    pub wrong_slot_hint: LocalizedText,
    /// Gentle coaching message when the player chooses the right card but wrong board cell.
    pub wrong_cell_hint: LocalizedText,
    /// Positive reinforcement shown immediately after executing the guided move.
    pub success_note: LocalizedText,
}

/// Static definition of one Balamb Garden tutorial micro-lesson.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TutorialLesson {
    pub index: u8,
    pub id: &'static str,
    pub title: LocalizedText,
    pub subtitle: LocalizedText,
    pub summary: LocalizedText,
    pub initial_ttpos: &'static str,
    pub steps: &'static [TutorialStep],
}

/// Gentle coaching returned when the player deviates from a guided tutorial step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoachingFeedback {
    WrongHandSlot {
        expected_slot: u8,
        expected_cell: CellIdx,
        message: LocalizedText,
    },
    WrongCell {
        expected_slot: u8,
        expected_cell: CellIdx,
        message: LocalizedText,
    },
}

impl CoachingFeedback {
    #[inline]
    pub const fn expected_slot(self) -> u8 {
        match self {
            Self::WrongHandSlot { expected_slot, .. } | Self::WrongCell { expected_slot, .. } => {
                expected_slot
            }
        }
    }

    #[inline]
    pub const fn expected_cell(self) -> CellIdx {
        match self {
            Self::WrongHandSlot { expected_cell, .. } | Self::WrongCell { expected_cell, .. } => {
                expected_cell
            }
        }
    }

    #[inline]
    pub const fn message(self) -> LocalizedText {
        match self {
            Self::WrongHandSlot { message, .. } | Self::WrongCell { message, .. } => message,
        }
    }
}

/// Result of submitting a move to a [`TutorialSession`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TutorialStepResult {
    Accepted {
        player_resolution: MoveResolution,
        opp_reply: Option<(MoveAction, MoveResolution)>,
        success_note: LocalizedText,
        lesson_completed: bool,
        trade_settlement: Option<TradeSettlement>,
    },
    GuidedRetry(CoachingFeedback),
}

/// Errors produced by tutorial initialization or execution.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum TutorialError {
    #[error("tutorial lesson index {0} out of range (0..{TUTORIAL_LESSON_COUNT})")]
    InvalidLessonIndex(usize),
    #[error("failed to parse tutorial TTPos: {0}")]
    TTPos(#[from] TTPosError),
    #[error("match engine error during tutorial: {0}")]
    Match(#[from] MatchError),
    #[error("tutorial lesson is already completed")]
    AlreadyCompleted,
}

/// Interactive state machine for a single Balamb Garden tutorial lesson.
#[derive(Debug, Clone)]
pub struct TutorialSession {
    lesson: &'static TutorialLesson,
    state: MatchState,
    step_index: usize,
    completed: bool,
    trade_settlement: Option<TradeSettlement>,
}

impl TutorialSession {
    /// Start a deterministic session for `lesson_index` (`0..5`).
    pub fn new(lesson_index: usize) -> Result<Self, TutorialError> {
        let lesson = TutorialCatalog::canonical()
            .get(lesson_index)
            .ok_or(TutorialError::InvalidLessonIndex(lesson_index))?;
        let pos = TTPos::parse(lesson.initial_ttpos)?;
        let state = pos.into_match_state((lesson_index as u32 + 1) * 997)?;
        Ok(Self {
            lesson,
            state,
            step_index: 0,
            completed: false,
            trade_settlement: None,
        })
    }

    #[inline]
    pub fn lesson(&self) -> &'static TutorialLesson {
        self.lesson
    }

    #[inline]
    pub fn state(&self) -> &MatchState {
        &self.state
    }

    #[inline]
    pub const fn current_step_index(&self) -> usize {
        self.step_index
    }

    #[inline]
    pub fn current_step(&self) -> Option<&'static TutorialStep> {
        if self.completed {
            None
        } else {
            self.lesson.steps.get(self.step_index)
        }
    }

    /// Highlighted `(hand_slot, cell)` target for the TUI renderer, or `None` once finished.
    #[inline]
    pub fn expected_move(&self) -> Option<MoveAction> {
        self.current_step().map(|s| s.expected_move)
    }

    #[inline]
    pub const fn is_completed(&self) -> bool {
        self.completed
    }

    #[inline]
    pub fn trade_settlement(&self) -> Option<&TradeSettlement> {
        self.trade_settlement.as_ref()
    }

    /// Whether a guided step is still available to play (`false` once completed).
    #[inline]
    pub fn is_step_ready(&self) -> bool {
        self.current_step().is_some()
    }

    /// Total number of steps in the current lesson (always `>= 1` for canonical lessons).
    #[inline]
    pub const fn step_count(&self) -> usize {
        self.lesson.steps.len()
    }

    /// Zero-based progress of the current lesson in `0.0..=1.0`, safe before/after completion.
    #[inline]
    pub fn progress_ratio(&self) -> f32 {
        let total = self.lesson.steps.len();
        if total == 0 {
            return 1.0;
        }
        let done = self.step_index.min(total);
        done as f32 / total as f32
    }

    /// The hand slot the player is expected to use next, or `None` once completed.
    #[inline]
    pub fn expected_hand_slot(&self) -> Option<u8> {
        self.current_step().map(|s| s.expected_move.hand_slot)
    }

    /// The board cell the player is expected to target next, or `None` once completed.
    #[inline]
    pub fn expected_cell(&self) -> Option<CellIdx> {
        self.current_step().map(|s| s.expected_move.cell)
    }

    /// Execute the current guided move automatically (`true` if a step advanced).
    ///
    /// Purely a convenience for automated walkthroughs and tests; it can never
    /// panic and simply reports `false` when the lesson is already completed or
    /// when the canonical script cannot be applied to the current state.
    pub fn play_current_step(&mut self, catalog: &CardCatalog) -> bool {
        let Some(action) = self.expected_move() else {
            return false;
        };
        matches!(
            self.apply_move(action, catalog),
            Ok(TutorialStepResult::Accepted { .. })
        )
    }

    /// Run the entire lesson from step 0 to completion; returns `true` on full success.
    ///
    /// Bounded by `step_count() + 1` iterations so a pathological script can never
    /// loop forever, and it re-derives the action from the *current* step each
    /// iteration (never from a cached index).
    pub fn play_lesson_to_end(&mut self, catalog: &CardCatalog) -> bool {
        let budget = self.lesson.steps.len().saturating_add(1);
        for _ in 0..budget {
            if self.completed {
                return true;
            }
            if !self.play_current_step(catalog) {
                return false;
            }
        }
        self.completed
    }

    /// Reset this lesson back to step 0.
    pub fn reset(&mut self) -> Result<(), TutorialError> {
        *self = Self::new(usize::from(self.lesson.index))?;
        Ok(())
    }

    /// Submit a player move. If the player deviates from the guided move, the board
    /// remains untouched and gentle [`CoachingFeedback`] is returned.
    ///
    /// Hardening (Wave 5 audit): the guided player move and its scripted opponent
    /// reply are rehearsed on a staged clone first. If either is rejected, the
    /// session (board, hands, turn, `step_index`, completion flag) is left
    /// completely untouched, so a rejected move can never desynchronise the
    /// tutorial state from the lesson script or wedge the player on a stale step.
    pub fn apply_move(
        &mut self,
        action: MoveAction,
        catalog: &CardCatalog,
    ) -> Result<TutorialStepResult, TutorialError> {
        let step = self.current_step().ok_or(TutorialError::AlreadyCompleted)?;

        if action.hand_slot != step.expected_move.hand_slot {
            return Ok(TutorialStepResult::GuidedRetry(
                CoachingFeedback::WrongHandSlot {
                    expected_slot: step.expected_move.hand_slot,
                    expected_cell: step.expected_move.cell,
                    message: step.wrong_slot_hint,
                },
            ));
        }
        if action.cell != step.expected_move.cell {
            return Ok(TutorialStepResult::GuidedRetry(
                CoachingFeedback::WrongCell {
                    expected_slot: step.expected_move.hand_slot,
                    expected_cell: step.expected_move.cell,
                    message: step.wrong_cell_hint,
                },
            ));
        }

        // Stage every mutation on a clone so errors never leave partial state behind.
        let mut staged = self.state.clone();
        let player_resolution = staged.apply_move(action, catalog)?;

        let mut opp_reply = None;
        if let Some(reply_mv) = step.scripted_opp_reply
            && staged.phase() == MatchPhase::InProgress
            && staged.turn() == Owner::Opponent
        {
            let res = staged.apply_move(reply_mv, catalog)?;
            opp_reply = Some((reply_mv, res));
        }

        let next_step_index = self.step_index.saturating_add(1);
        let lesson_completed = next_step_index >= self.lesson.steps.len();
        let trade_settlement =
            if lesson_completed && matches!(staged.phase(), MatchPhase::Finished(_)) {
                resolve_trade(&staged, None, catalog).ok()
            } else {
                None
            };

        self.state = staged;
        self.step_index = next_step_index;
        self.completed = lesson_completed;
        self.trade_settlement = trade_settlement;

        Ok(TutorialStepResult::Accepted {
            player_resolution,
            opp_reply,
            success_note: step.success_note,
            lesson_completed: self.completed,
            trade_settlement: self.trade_settlement.clone(),
        })
    }
}

/// Serializable tutorial completion progress (pure data for `storage.rs`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct TutorialProgress {
    pub completed_lessons: [bool; TUTORIAL_LESSON_COUNT],
}

impl TutorialProgress {
    pub fn mark_completed(&mut self, lesson_index: usize) {
        if lesson_index < TUTORIAL_LESSON_COUNT {
            self.completed_lessons[lesson_index] = true;
        }
    }

    pub fn is_lesson_completed(&self, lesson_index: usize) -> bool {
        self.completed_lessons
            .get(lesson_index)
            .copied()
            .unwrap_or(false)
    }

    pub fn completed_count(&self) -> usize {
        self.completed_lessons.iter().filter(|&&b| b).count()
    }

    pub fn is_all_completed(&self) -> bool {
        self.completed_lessons.iter().all(|&b| b)
    }

    pub fn next_incomplete_lesson(&self) -> Option<usize> {
        self.completed_lessons.iter().position(|&b| !b)
    }
}

/// Static catalog of all 5 Balamb Garden tutorial lessons.
#[derive(Debug)]
pub struct TutorialCatalog {
    lessons: &'static [TutorialLesson; TUTORIAL_LESSON_COUNT],
}

static CANONICAL_TUTORIAL: OnceLock<TutorialCatalog> = OnceLock::new();

impl TutorialCatalog {
    pub fn canonical() -> &'static Self {
        CANONICAL_TUTORIAL.get_or_init(|| Self {
            lessons: &BALAMB_LESSONS,
        })
    }

    #[inline]
    pub fn lessons(&self) -> &'static [TutorialLesson] {
        self.lessons
    }

    #[inline]
    pub fn get(&self, index: usize) -> Option<&'static TutorialLesson> {
        self.lessons.get(index)
    }

    pub fn by_id(&self, id: &str) -> Option<&'static TutorialLesson> {
        self.lessons.iter().find(|l| l.id == id)
    }
}

const fn mv(hand_slot: u8, cell: u8) -> MoveAction {
    MoveAction { hand_slot, cell }
}

const fn ltext(
    zh_hans: &'static str,
    zh_hant: &'static str,
    en: &'static str,
    ja: &'static str,
) -> LocalizedText {
    LocalizedText::new(zh_hans, zh_hant, en, ja)
}

// ============================================================================
// Balamb Garden 5-Lesson Interactive Course
// ============================================================================

static LESSON_1_STEPS: [TutorialStep; 2] = [
    TutorialStep {
        expected_move: mv(0, 5),
        scripted_opp_reply: Some(mv(0, 2)),
        prompt: ltext(
            "【第 1 课 · 1/2】欢迎来到巴拉姆学园！选中手牌槽 0「斯考尔」（上 A=10，左 9），落到高亮的右侧格（5）翻走中格敌卡！",
            "【第 1 課 · 1/2】歡迎來到巴蘭姆學園！選中手牌槽 0「史克爾」（上 A=10，左 9），落到高亮的右側格（5）翻走中格敵卡！",
            "[Lesson 1 · 1/2] Welcome to Balamb Garden! Select Squall (slot 0, Up=A, Left=9) and place him on highlighted E (5) to flip center!",
            "【第1課・1/2】バラムガーデンへようこそ！手札0番「スコール」(上A・左9)を右(5)に置いて中央の敵を返そう！",
        ),
        wrong_slot_hint: ltext(
            "请先选择高亮的 0 号手牌「斯考尔」（左 9 压制中格，上 A 封死上方）！",
            "請先選擇高亮的 0 號手牌「史克爾」（左 9 壓制中格，上 A 封死上方）！",
            "Select the highlighted slot 0 card (Squall) first—his Left=9 flips center and Up=A guards north!",
            "まずはハイライトされた0番「スコール」を選ぼう！左9で中央を返し、上Aで北を守れるぞ。",
        ),
        wrong_cell_hint: ltext(
            "请将「斯考尔」落到高亮的右侧格（5），让左 9 贴合中格的红方「魔菇」！",
            "請將「史克爾」落到高亮的右側格（5），讓左 9 貼合中格的紅方「魔菇」！",
            "Place Squall on the highlighted E (5) square so his Left=9 captures Funguar on center!",
            "スコールはハイライトされた右(5)に配置して、左9で中央のフンゴオンゴを返そう！",
        ),
        success_note: ltext(
            "漂亮！左 9 > 右 1 翻转为蓝卡，比分变成 6-4（总分恒为 10：盘面+手牌）。对手「基扎德」落右上被斯考尔上 A 挡住！",
            "漂亮！左 9 > 右 1 翻轉為藍卡，比分變成 6-4（總分恆為 10：盤面+手牌）。對手「基札德」落右上被史克爾上 A 擋住！",
            "Nice! Left 9 > 1 flips center to Blue (6-4, always summing to 10!). Opponent's Geezard on NE bounces off Squall's Up=A!",
            "お見事！左9>右1で青に反転し6-4（合計は常に10点！）。相手の反撃も上Aで完璧に防いだ！",
        ),
    },
    TutorialStep {
        expected_move: mv(0, 8),
        scripted_opp_reply: None,
        prompt: ltext(
            "【第 1 课 · 2/2】最后一手！将「伊弗利特」（槽 0，左 8）落到右下角（8）翻走下格敌卡，以 7-3 拿下首胜！",
            "【第 1 課 · 2/2】最後一手！將「伊弗利特」（槽 0，左 8）落到右下角（8）翻走下格敵卡，以 7-3 拿下首勝！",
            "[Lesson 1 · 2/2] Final move! Place Ifrit (slot 0, Left=8) in SE (8) to flip S (7) and seal a 7-3 victory!",
            "【第1課・2/2】最終手！手札0番「イフリート」(左8)を右下(8)に置いて下(7)を返し、7-3で初勝利を決めよう！",
        ),
        wrong_slot_hint: ltext(
            "请选择你剩余的 0 号手牌「伊弗利特」。",
            "請選擇你剩餘的 0 號手牌「伊弗利特」。",
            "Select your remaining card in slot 0 (Ifrit).",
            "残る0番の手札「イフリート」を選ぼう。",
        ),
        wrong_cell_hint: ltext(
            "请落于唯一高亮的右下角空位（8）。",
            "請落於唯一高亮的右下角空位（8）。",
            "Place Ifrit on the highlighted SE corner (8).",
            "ハイライトされた右下(8)の空きマスに置こう。",
        ),
        success_note: ltext(
            "7-3 获胜！注意后手总有 1 张未打出的手牌计入其 1 分，因此九宫幻卡单局比分总和恒为 10！",
            "7-3 獲勝！注意後手總有 1 張未打出的手牌計入其 1 分，因此九宮幻卡單局比分總和恆為 10！",
            "7-3 Victory! The second player's unplayed 10th card counts as 1 point, so total score is always 10.",
            "7-3で勝利！後手の手札に1枚残るため、盤面9枚＋手札1枚で合計スコアは常に10点になるぞ！",
        ),
    },
];

static LESSON_2_STEPS: [TutorialStep; 2] = [
    TutorialStep {
        expected_move: mv(0, 5),
        scripted_opp_reply: Some(mv(0, 8)),
        prompt: ltext(
            "【第 2 课 · 1/2】Elemental 元素格！同属性 +1、异属性/无属性 -1，且不钳位（0..=11）！将火属性「凤凰」（槽 0，左 A）落到右侧火格（5），以 11 击穿中格莉诺雅（右 A）！",
            "【第 2 課 · 1/2】Elemental 元素格！同屬性 +1、異屬性/無屬性 -1，且不鉗位（0..=11）！將火屬性「鳳凰」（槽 0，左 A）落到右側火格（5），以 11 擊穿中格莉諾雅（右 A）！",
            "[Lesson 2 · 1/2] Elemental tiles give +1 to matching cards and -1 to all others (unclamped 0..=11)! Play Fire Phoenix (slot 0, Left=A) on Fire tile E (5) so 11 beats Rinoa's A!",
            "【第2課・1/2】属性マスは一致+1・不一致/無属性-1（上限11・下限0）！炎のフェニックス(0番・左A)を右の炎マス(5)へ置き、11でリノアのAを破ろう！",
        ),
        wrong_slot_hint: ltext(
            "请先选火属性 0 号手牌「凤凰」，只有火卡踩火格才得 +1！",
            "請先選火屬性 0 號手牌「鳳凰」，只有火卡踩火格才得 +1！",
            "Pick Fire-element Phoenix (slot 0) first to get the +1 boost on the Fire tile!",
            "炎マスで+1を得るため、まず炎属性の0番「フェニックス」を選ぼう！",
        ),
        wrong_cell_hint: ltext(
            "请落于带火焰标记的高亮格（5），这样凤凰左 A+1=11 才能翻掉莉诺雅！",
            "請落於帶火焰標記的高亮格（5），這樣鳳凰左 A+1=11 才能翻掉莉諾雅！",
            "Place Phoenix on the highlighted Fire tile E (5) so Left becomes A+1 = 11!",
            "炎マークの付いた右(5)へ置こう！左A+1=11でリノアを返せるぞ。",
        ),
        success_note: ltext(
            "震撼！A(+1)=11 直接击穿 A(0)=10！这就是 PS1 原版不钳位元素机制的威力。",
            "震撼！A(+1)=11 直接擊穿 A(0)=10！這就是 PS1 原版不鉗位元素機制的威力。",
            "Boom! A(+1) = 11 beats A(0) = 10—faithful to PS1's unclamped 0..=11 Elemental math!",
            "お見事！A(+1)=11がA(0)=10を突破！これがPS1原作の0..=11属性補正だ。",
        ),
    },
    TutorialStep {
        expected_move: mv(0, 3),
        scripted_opp_reply: None,
        prompt: ltext(
            "【第 2 课 · 2/2】再看下限 0：左上角无属性「基扎德」踩在冰格上受 -1，下 1 降为有效值 0！把「盖斯帕」（槽 0，上 1）落到左侧无属性格（3），体验 1 翻 0！",
            "【第 2 課 · 2/2】再看下限 0：左上角無屬性「基札德」踩在冰格上受 -1，下 1 降為有效值 0！把「蓋斯帕」（槽 0，上 1）落到左側無屬性格（3），體驗 1 翻 0！",
            "[Lesson 2 · 2/2] Now see the 0 floor: neutral Geezard on Ice (0) drops from Down=1 to 0! Play Gesper (slot 0, Up=1) on W (3) to flip 0 with 1!",
            "【第2課・2/2】次は下限0の体験！左上氷マス上のハウリザードは下1→0に低下！ゲスパー(0番・上1)を左(3)に置いて1で0を返そう！",
        ),
        wrong_slot_hint: ltext(
            "请选择剩余的 0 号手牌「盖斯帕」。",
            "請選擇剩餘的 0 號手牌「蓋斯帕」。",
            "Select your remaining card in slot 0 (Gesper).",
            "残る0番の手札「ゲスパー」を選ぼう。",
        ),
        wrong_cell_hint: ltext(
            "请落于高亮的左侧无属性格（3），用上 1 翻走左上冰格上的 0！",
            "請落於高亮的左側無屬性格（3），用上 1 翻走左上冰格上的 0！",
            "Place Gesper on highlighted W (3) so Up=1 flips the penalized 0 in NW (0)!",
            "ハイライトされた左(3)へ置いて、上1で左上(0)の0を返そう！",
        ),
        success_note: ltext(
            "1 > 0 捕获成功！切记：无属性卡踩到任意元素格都会吃 -1，且 Same / Plus 严格忽略元素修正。",
            "1 > 0 捕獲成功！切記：無屬性卡踩到任意元素格都會吃 -1，且 Same / Plus 嚴格忽略元素修正。",
            "1 > 0 captured! Remember: neutral cards take -1 on any element, and Same/Plus ignore Elemental!",
            "1>0で奪取成功！無属性カードも属性マスでは-1され、セイム/プラスは属性補正を無視するぞ。",
        ),
    },
];

static LESSON_3_STEPS: [TutorialStep; 2] = [
    TutorialStep {
        expected_move: mv(0, 4),
        scripted_opp_reply: Some(mv(0, 0)),
        prompt: ltext(
            "【第 3 课 · 1/2】相同（Same）！至少两面贴合数值相等即可发动——而且友方卡也算数！将「盖拉」（槽 0，上 2 左 4）落中格（4），借左侧友方卡邦库尔（右 4）与上方巴哈姆特（下 2）凑双同！",
            "【第 3 課 · 1/2】相同（Same）！至少兩面貼合數值相等即可發動——而且友方卡也算數！將「蓋拉」（槽 0，上 2 左 4）落中格（4），借左側友方卡邦庫爾（右 4）與上方巴哈姆特（下 2）湊雙同！",
            "[Lesson 3 · 1/2] Same triggers when 2+ adjacent sides match—INCLUDING allies! Play Gayla (slot 0, Up=2, Left=4) on center (4) to match ally Carbuncle (Right=4) + foe Bahamut (Down=2)!",
            "【第3課・1/2】セイムは2辺一致で発動し味方カードも対象！ゲイラ(0番・上2左4)を中央(4)に置き、左の味方(右4)と上のバハムート(下2)でセイム発動だ！",
        ),
        wrong_slot_hint: ltext(
            "请先选择 0 号手牌「盖拉」（上 2 左 4）来凑中格的双同！",
            "請先選擇 0 號手牌「蓋拉」（上 2 左 4）來湊中格的雙同！",
            "Choose Gayla (slot 0, Up=2, Left=4) first to trigger ally-assisted Same at center!",
            "まず0番「ゲイラ」(上2・左4)を選んで中央でセイムを狙おう！",
        ),
        wrong_cell_hint: ltext(
            "请把「盖拉」落于高亮的中心格（4）！",
            "請把「蓋拉」落於高亮的中心格（4）！",
            "Place Gayla on the highlighted center square (4)!",
            "ゲイラはハイライトの中央マス(4)へ配置しよう！",
        ),
        success_note: ltext(
            "SAME！区区 Lv1 盖拉借友军之力瞬间反翻 Lv9 巴哈姆特！",
            "SAME！區區 Lv1 蓋拉借友軍之力瞬間反翻 Lv9 巴哈姆特！",
            "SAME! A Lv1 Gayla just flipped Lv9 Bahamut using an allied card as the second match!",
            "セイム発動！味方を利用してLv1ゲイラがLv9バハムートを奪取した！",
        ),
    },
    TutorialStep {
        expected_move: mv(0, 8),
        scripted_opp_reply: None,
        prompt: ltext(
            "【第 3 课 · 2/2】同壁（Same Wall）！当 Same 与 Same Wall 同时开启时，棋盘外墙视为 A（10）！将「赛法」（槽 0，上 6 下 A）落右下角（8），下 A 撞墙 + 上 6 匹配塞壬下 6！",
            "【第 3 課 · 2/2】同壁（Same Wall）！當 Same 與 Same Wall 同時開啟時，棋盤外牆視為 A（10）！將「賽法」（槽 0，上 6 下 A）落右下角（8），下 A 撞牆 + 上 6 匹配賽蓮下 6！",
            "[Lesson 3 · 2/2] Same Wall treats board borders as A (10) whenever Same is active! Place Seifer (slot 0, Up=6, Down=A) in SE (8): Down=A matches the South wall + Up=6 matches Siren!",
            "【第3課・2/2】セイムウォールでは外周の壁がA扱い！サイファー(0番・上6下A)を右下(8)へ置き、下壁A＋上6一致でセイレーンを返そう！",
        ),
        wrong_slot_hint: ltext(
            "请选择剩余的 0 号手牌「赛法」。",
            "請選擇剩餘的 0 號手牌「賽法」。",
            "Select your remaining card in slot 0 (Seifer).",
            "残る0番の手札「サイファー」を選ぼう。",
        ),
        wrong_cell_hint: ltext(
            "请将「赛法」落于高亮的右下角（8），让下 A 贴合下墙！",
            "請將「賽法」落於高亮的右下角（8），讓下 A 貼合下牆！",
            "Place Seifer in highlighted SE (8) so his Down=A touches the bottom wall!",
            "サイファーを右下(8)に置き、下Aを下の壁に当てよう！",
        ),
        success_note: ltext(
            "SAME WALL 发动成功！切记：若地区像埃斯塔那样只开 Same Wall 未开 Same，同壁将处于休眠不生效。",
            "SAME WALL 發動成功！切記：若地區像埃斯塔那樣只開 Same Wall 未開 Same，同壁將處於休眠不生效。",
            "SAME WALL triggered! Tip: if a region like Esthar has Same Wall without Same, it stays dormant.",
            "セイムウォール成功！エスタのようにセイム無しで同壁だけの場合は休眠状態になるぞ。",
        ),
    },
];

static LESSON_4_STEPS: [TutorialStep; 2] = [
    TutorialStep {
        expected_move: mv(0, 4),
        scripted_opp_reply: Some(mv(0, 2)),
        prompt: ltext(
            "【第 4 课 · 1/2】加算（Plus）与同步波次 Combo！将「赤蝠」（槽 0，上 6 左 2）落中格（4）：上 6+6=12、左 2+10=12 双和相等，看它如何一举引爆两波连锁翻盘！",
            "【第 4 課 · 1/2】加算（Plus）與同步波次 Combo！將「赤蝠」（槽 0，上 6 左 2）落中格（4）：上 6+6=12、左 2+10=12 雙和相等，看它如何一舉引爆兩波連鎖翻盤！",
            "[Lesson 4 · 1/2] Plus & BFS Combo! Play Red Bat (slot 0, Up=6, Left=2) on center (4): Up 6+6=12 and Left 2+10=12 trigger PLUS and ignite a 2-wave Combo avalanche!",
            "【第4課・1/2】プラス＆コンボ！レッドマウス(0番・上6左2)を中央(4)へ：上6+6=12・左2+10=12でプラス発動、2波連続コンボで一網打尽だ！",
        ),
        wrong_slot_hint: ltext(
            "请先选 0 号手牌「赤蝠」（上 6 左 2），它正好在中格凑出两个 12！",
            "請先選 0 號手牌「赤蝠」（上 6 左 2），它正好在中格湊出兩個 12！",
            "Pick Red Bat (slot 0, Up=6, Left=2) first—it hits sum=12 on both Up and Left!",
            "まず0番「レッドマウス」(上6・左2)を選ぼう。中央で和12が2つ揃うぞ！",
        ),
        wrong_cell_hint: ltext(
            "请将「赤蝠」落于高亮的中心格（4）以同时触碰塞壬与迪亚波罗斯！",
            "請將「赤蝠」落於高亮的中心格（4）以同時觸碰賽蓮與迪亞波羅斯！",
            "Place Red Bat on highlighted center (4) between Siren and Diablos!",
            "レッドマウスを中央(4)に置いてセイレーンとディアボロスを同時に捉えよう！",
        ),
        success_note: ltext(
            "PLUS → COMBO Wave 1 → Wave 2！一张 Lv1 小蝙蝠一口气连翻 5 张敌卡，瞬间扭转乾坤！",
            "PLUS → COMBO Wave 1 → Wave 2！一張 Lv1 小蝙蝠一口氣連翻 5 張敵卡，瞬間扭轉乾坤！",
            "PLUS -> COMBO Wave 1 -> Wave 2! One Lv1 Red Bat just flipped 5 enemy cards across two BFS waves!",
            "プラス→コンボ第1波→第2波！Lv1の1枚で一気に5枚返し、形勢を完全にひっくり返した！",
        ),
    },
    TutorialStep {
        expected_move: mv(0, 8),
        scripted_opp_reply: None,
        prompt: ltext(
            "【第 4 课 · 2/2】胜局已定！将「斯考尔」（槽 0）落于右下角（8），以 8-2 完美收官！",
            "【第 4 課 · 2/2】勝局已定！將「史克爾」（槽 0）落於右下角（8），以 8-2 完美收官！",
            "[Lesson 4 · 2/2] Victory is yours! Place Squall (slot 0) in SE (8) to close out an 8-2 win!",
            "【第4課・2/2】勝利目前！スコール(0番)を右下(8)に配置して8-2で締めくくろう！",
        ),
        wrong_slot_hint: ltext(
            "请选择剩余的 0 号手牌「斯考尔」。",
            "請選擇剩餘的 0 號手牌「史克爾」。",
            "Select your remaining card in slot 0 (Squall).",
            "残る0番の手札「スコール」を選ぼう。",
        ),
        wrong_cell_hint: ltext(
            "请落于高亮的右下角（8）。",
            "請落於高亮的右下角（8）。",
            "Place Squall in highlighted SE (8).",
            "ハイライトされた右下(8)へ置こう。",
        ),
        success_note: ltext(
            "8-2 完胜！Combo 按同步波次以普通比大小（含元素修正）传播，绝不再二次触发 Same/Plus。",
            "8-2 完勝！Combo 按同步波次以普通比大小（含元素修正）傳播，絕不再二次觸發 Same/Plus。",
            "8-2 Triumph! Combo chains propagate wave-by-wave using Basic captures (with Elemental), never re-triggering Same/Plus.",
            "8-2で圧勝！コンボは同期ウェーブごとに通常比較（属性あり）で連鎖し、再セイム/プラスは起こらないぞ。",
        ),
    },
];

static LESSON_5_STEPS: [TutorialStep; 2] = [
    TutorialStep {
        expected_move: mv(0, 0),
        scripted_opp_reply: Some(mv(0, 5)),
        prompt: ltext(
            "【第 5 课 · 1/2】四大交易规则与 Direct 陷阱！本局开启 Direct（直夺）。将「伊迪雅」（槽 0，右 A）落左上角（0）翻走敌方「基扎德」，留意对手伊弗利特的反扑！",
            "【第 5 課 · 1/2】四大交易規則與 Direct 陷阱！本局開啟 Direct（直奪）。將「伊迪雅」（槽 0，右 A）落左上角（0）翻走敵方「基札德」，留意對手伊弗利特的反撲！",
            "[Lesson 5 · 1/2] Trade rules & the Direct trap! Play Edea (slot 0, Right=A) in NW (0) to flip enemy Geezard, and watch Ifrit's reply!",
            "【第5課・1/2】トレードルールとダイレクトの罠！イデア(0番・右A)を左上(0)に置いて敵ハウリザードを奪おう！",
        ),
        wrong_slot_hint: ltext(
            "请先选择 0 号手牌「伊迪雅」。",
            "請先選擇 0 號手牌「伊迪雅」。",
            "Select Edea (slot 0) first.",
            "まずは0番「イデア」を選ぼう。",
        ),
        wrong_cell_hint: ltext(
            "请将「伊迪雅」落于高亮的左上角（0）翻走上格基扎德！",
            "請將「伊迪雅」落於高亮的左上角（0）翻走上格基札德！",
            "Place Edea in highlighted NW (0) to capture Geezard on N (1)!",
            "イデアを左上(0)に置いて上(1)のハウリザードを返そう！",
        ),
        success_note: ltext(
            "双方各翻走了对方 1 张卡，比分回到 5-5！接下来落完最后一手，亲自验证 Direct 平局结算！",
            "雙方各翻走了對方 1 張卡，比分回到 5-5！接下來落完最後一手，親自驗證 Direct 平局結算！",
            "Both sides flipped 1 card each—it's 5-5! Play the final move to witness PS1's Direct trade on a Draw!",
            "お互いに1枚ずつ奪い合い5-5に！最後の一手を置いてダイレクト引き分け精算を確かめよう！",
        ),
    },
    TutorialStep {
        expected_move: mv(0, 8),
        scripted_opp_reply: None,
        prompt: ltext(
            "【第 5 课 · 2/2】将「基扎德」（槽 0）落右下角（8）以 5-5 平局终盘——在原版 Direct 下，平局依然按终局归属交换易主卡牌！",
            "【第 5 課 · 2/2】將「基札德」（槽 0）落右下角（8）以 5-5 平局終盤——在原版 Direct 下，平局依然按終局歸屬交換易主卡牌！",
            "[Lesson 5 · 2/2] Place Geezard (slot 0) in SE (8) to finish 5-5: under canonical Direct, flipped cards STILL change hands on a Draw!",
            "【第5課・2/2】ハウリザード(0番)を右下(8)へ置き5-5引き分けで終局！原作ダイレクトでは引き分けでも奪い合ったカードが移動するぞ！",
        ),
        wrong_slot_hint: ltext(
            "请选择剩余的 0 号手牌「基扎德」。",
            "請選擇剩餘的 0 號手牌「基札德」。",
            "Select your remaining card in slot 0 (Geezard).",
            "残る0番の手札「ハウリザード」を選ぼう。",
        ),
        wrong_cell_hint: ltext(
            "请落于高亮的右下角（8）。",
            "請落於高亮的右下角（8）。",
            "Place Geezard in highlighted SE (8).",
            "ハイライトされた右下(8)へ置こう。",
        ),
        success_note: ltext(
            "毕业达成！你已亲历 Direct 5-5 平局互换（获得基扎德、失去毛毛虫怪）。若开启 Sudden Death，5-5 会按当前 10 卡归属重赛并强制轮换先手；Random 则按已拥有卡种均匀抽牌！",
            "畢業達成！你已親歷 Direct 5-5 平局互換（獲得基札德、失去毛毛蟲怪）。若開啟 Sudden Death，5-5 會按當前 10 卡歸屬重賽並強制輪換先手；Random 則按已擁有卡種均勻抽牌！",
            "Graduated! Under Direct, you gained Geezard and lost Caterchipillar despite the 5-5 Draw. With Sudden Death on, 5-5 carries all 10 cards' owners into a rematch with inverted first turn; Random draws uniformly by card species!",
            "卒業おめでとう！ダイレクトでは5-5引分けでもカード交換が発生！サドンデス有効時は10枚の現所有のまま先手交替で再戦、ランダムハンドは所持種類ごとに均等抽選されるぞ！",
        ),
    },
];

static BALAMB_LESSONS: [TutorialLesson; TUTORIAL_LESSON_COUNT] = [
    TutorialLesson {
        index: 0,
        id: "lesson_01_basics",
        title: ltext(
            "第 1 课：九宫棋盘与 10 分守恒",
            "第 1 課：九宮棋盤與 10 分守恆",
            "Lesson 1: The 3x3 Grid & 10-Point Scoring",
            "第1課：3×3盤面と10点スコア",
        ),
        subtitle: ltext(
            "四向数值、A=10 与先后手基础",
            "四向數值、A=10 與先後手基礎",
            "Four-directional ranks (A=10) & basic captures",
            "4方向数値・A=10・基本ルール",
        ),
        summary: ltext(
            "每张卡有上右下左 4 个数值（1..=A），落子贴合敌卡更大即可翻面；盘面 9 张加后手余牌 1 张，总分恒为 10。",
            "每張卡有上右下左 4 個數值（1..=A），落子貼合敵卡更大即可翻面；盤面 9 張加後手餘牌 1 張，總分恆為 10。",
            "Compare touching ranks (1..=A) to flip enemy cards. Nine board cards plus the second player's unplayed card always sum to 10.",
            "隣接する数値(1..=A)が上回れば反転。盤面9枚＋後手残り1枚で合計は常に10点。",
        ),
        initial_ttpos: "B000,R003,.,B006,R001,.,B008,R007,./......... B 01:ps1:one 0 109,84 0,2",
        steps: &LESSON_1_STEPS,
    },
    TutorialLesson {
        index: 1,
        id: "lesson_02_elemental",
        title: ltext(
            "第 2 课：元素格与 0..=11 不钳位",
            "第 2 課：元素格與 0..=11 不鉗位",
            "Lesson 2: Elemental (+1/-1) & Unclamped 0..=11",
            "第2課：属性マスと0..=11補正",
        ),
        subtitle: ltext(
            "11 压 A、1 翻 0 与无属性惩罚",
            "11 壓 A、1 翻 0 與無屬性懲罰",
            "11 beats A, 1 beats 0, and neutral penalties",
            "11でAを破り、1で0を返す",
        ),
        summary: ltext(
            "Elemental 棋盘 9 格各自独立 30% 生成属性；同属性 +1、异属性/无属性 -1，基础与 Combo 比较值域为 0..=11，Same/Plus 严格忽略元素。",
            "Elemental 棋盤 9 格各自獨立 30% 生成屬性；同屬性 +1、異屬性/無屬性 -1，基礎與 Combo 比較值域為 0..=11，Same/Plus 嚴格忽略元素。",
            "Each cell rolls Elemental independently (30%). Matching gives +1, mismatch/neutral gives -1 (unclamped 0..=11 in Basic & Combo; ignored by Same/Plus).",
            "属性マスは各マス独立30%生成。一致+1・不一致/無属性-1（0..=11）。セイム/プラスは補正無視。",
        ),
        initial_ttpos: "R000,B096,R108,.,R106,.,B099,B094,./I....F... B 81:ps1:one 0 95,6 1,2",
        steps: &LESSON_2_STEPS,
    },
    TutorialLesson {
        index: 2,
        id: "lesson_03_same_wall",
        title: ltext(
            "第 3 课：相同（Same）与同壁（Same Wall）",
            "第 3 課：相同（Same）與同壁（Same Wall）",
            "Lesson 3: Same, Ally Assist & Same Wall",
            "第3課：セイムとセイムウォール",
        ),
        subtitle: ltext(
            "借友军凑双同、外墙 A（10）实战",
            "借友軍湊雙同、外牆 A（10）實戰",
            "Matching allies and treating borders as A (10)",
            "味方参加＆外周の壁A判定",
        ),
        summary: ltext(
            "Same 要求至少 2 边原始值相等（友方卡与 Same Wall 的 A 墙均计入），命中后可强翻高阶敌卡并引爆 Combo；Same Wall 仅在与 Same 同开时生效。",
            "Same 要求至少 2 邊原始值相等（友方卡與 Same Wall 的 A 牆均計入），命中後可強翻高階敵卡並引爆 Combo；Same Wall 僅在與 Same 同開時生效。",
            "Same needs 2+ raw equal edges (allies and Same Wall borders count!) and launches Combo. Same Wall only activates alongside Same.",
            "セイムは生数値2辺一致（味方・壁A含む）で発動しコンボへ移行。同壁はセイム同時発動時のみ有効。",
        ),
        initial_ttpos: ".,R096,B099,B088,.,R085,B094,R105,./......... B 43:ps1:one 0 5,108 0,1",
        steps: &LESSON_3_STEPS,
    },
    TutorialLesson {
        index: 3,
        id: "lesson_04_plus_combo",
        title: ltext(
            "第 4 课：加算（Plus）与同步波次 Combo",
            "第 4 課：加算（Plus）與同步波次 Combo",
            "Lesson 4: Plus Arithmetic & BFS Combo Waves",
            "第4課：プラスと同期ウェーブコンボ",
        ),
        subtitle: ltext(
            "以弱胜强、一卡连翻两波清盘",
            "以弱勝強、一卡連翻兩波清盤",
            "Equal edge sums sparking multi-wave chain flips",
            "同和プラスからの多段コンボ連鎖",
        ),
        summary: ltext(
            "Plus 比较至少两对贴合边的原始数值之和（含友方卡）；成功翻牌后进入同步 BFS 波次 Combo，每波全部按普通比大小同时翻面。",
            "Plus 比較至少兩對貼合邊的原始數值之和（含友方卡）；成功翻牌後進入同步 BFS 波次 Combo，每波全部按普通比大小同時翻面。",
            "Plus triggers when 2+ touching edge sums match (including allies), then chains via synchronous BFS Basic-capture Combo waves.",
            "プラスは隣接2組以上の生数値の和が一致で発動。奪ったカードが同期BFS波ごとに通常比較で連鎖する。",
        ),
        initial_ttpos: "R003,R085,.,R089,.,B099,R022,R001,./......... B 05:ps1:one 0 3,109 0,1",
        steps: &LESSON_4_STEPS,
    },
    TutorialLesson {
        index: 4,
        id: "lesson_05_sd_random_trade",
        title: ltext(
            "第 5 课：突然死亡、随机与四大交易规则",
            "第 5 課：突然死亡、隨機與四大交易規則",
            "Lesson 5: Sudden Death, Random & Trade Rules",
            "第5課：サドンデス・ランダム・トレード",
        ),
        subtitle: ltext(
            "Direct 5-5 平局易手、SD 换先手与 Random 机制",
            "Direct 5-5 平局易手、SD 換先手與 Random 機制",
            "Direct trades on 5-5 Draw, SD carryover & Random",
            "ダイレクト引分け交換・SD・ランダム",
        ),
        summary: ltext(
            "One 夺 1 张、Diff 夺 min(5, 2*胜分-10) 张、All 全夺 5 张、Direct 谁控谁带走（5-5 平局照常交换！）；Sudden Death 保留 10 卡归属并强制轮换先手与重掷元素；Random 按拥有卡种 ID 均匀抽牌。",
            "One 奪 1 張、Diff 奪 min(5, 2*勝分-10) 張、All 全奪 5 張、Direct 誰控誰帶走（5-5 平局照常交換！）；Sudden Death 保留 10 卡歸屬並強制輪換先手與重擲元素；Random 按擁有卡種 ID 均勻抽牌。",
            "One claims 1, Diff claims min(5, 2*win-10), All claims 5, Direct swaps every flipped card (even on 5-5 Draw!). Sudden Death carries all 10 cards' owners with inverted first turn & fresh elements; Random draws uniformly by species.",
            "ワン1枚・ディフ差分獲得・オール全5枚・ダイレクトは引分けでも反転分を交換！サドンデスは現所有のまま先手交替・属性再抽選、ランダムは種類均等抽選。",
        ),
        initial_ttpos: ".,R000,B105,B000,B009,.,R091,R089,./......... B 01:ps1:dir 0 107,0 84,1",
        steps: &LESSON_5_STEPS,
    },
];
