// SPDX-License-Identifier: GPL-3.0-only
//! Curated 32-puzzle FFVIII Triple Triad endgame catalog, interactive session
//! state machine, progress tracking, and deterministic solvability verifier.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::cards::CardCatalog;
use crate::i18n::{Locale, pick4};
use crate::state::{MatchError, MatchPhase, MatchState, MoveAction, MoveResolution};
use crate::ttpos::{TTPos, TTPosError};
use crate::types::{CardId, Owner};

/// Static four-language text bundle (`zh-Hans`, `zh-Hant`, `en`, `ja`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalizedText {
    pub zh_hans: &'static str,
    pub zh_hant: &'static str,
    pub en: &'static str,
    pub ja: &'static str,
}

impl LocalizedText {
    #[inline]
    pub const fn new(
        zh_hans: &'static str,
        zh_hant: &'static str,
        en: &'static str,
        ja: &'static str,
    ) -> Self {
        Self {
            zh_hans,
            zh_hant,
            en,
            ja,
        }
    }

    #[inline]
    pub const fn get(self, locale: Locale) -> &'static str {
        pick4(locale, self.zh_hans, self.zh_hant, self.en, self.ja)
    }

    #[inline]
    pub fn all_non_empty(self) -> bool {
        !self.zh_hans.trim().is_empty()
            && !self.zh_hant.trim().is_empty()
            && !self.en.trim().is_empty()
            && !self.ja.trim().is_empty()
    }
}

/// Puzzle difficulty tier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PuzzleDifficulty {
    Intro,
    Tactical,
    Expert,
    Master,
}

impl PuzzleDifficulty {
    pub const ALL: [Self; 4] = [Self::Intro, Self::Tactical, Self::Expert, Self::Master];
}

/// Victory condition for an endgame puzzle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum PuzzleGoal {
    /// Finish the round with strictly more cards than Opponent (`>= 6-4`).
    Win,
    /// Finish the round ahead by at least `margin` points (e.g., `4` => `7-3`, `6` => `8-2`).
    WinByAtLeast(u8),
    /// Finish the round at `5-5` (including triggering Sudden Death) or better.
    DrawOrWin,
    /// Keep `card_id` under Player's final control AND do not lose the round (`>= 5-5`).
    PreserveCard(CardId),
}

impl PuzzleGoal {
    /// Evaluate whether `state` (at round end) satisfies this puzzle goal.
    pub fn is_satisfied(self, state: &MatchState) -> bool {
        let sp = state.score(Owner::Player);
        let so = state.score(Owner::Opponent);
        match self {
            Self::Win => sp > so,
            Self::WinByAtLeast(margin) => sp >= so.saturating_add(margin),
            Self::DrawOrWin => sp >= so,
            Self::PreserveCard(card_id) => {
                if sp < so {
                    return false;
                }
                let on_board_blue = state
                    .board()
                    .iter()
                    .flatten()
                    .any(|c| c.card_id == card_id && c.owner == Owner::Player);
                let in_hand_blue = state
                    .hand(Owner::Player)
                    .iter()
                    .any(|e| e.card_id == card_id);
                on_board_blue || in_hand_blue
            }
        }
    }
}

/// Static definition of a curated FFVIII endgame puzzle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PuzzleDef {
    pub id: &'static str,
    pub number: u16,
    pub difficulty: PuzzleDifficulty,
    pub theme_tag: &'static str,
    pub ttpos: &'static str,
    pub goal: PuzzleGoal,
    pub max_player_moves: u8,
    pub reference_solution: &'static [MoveAction],
    pub scripted_opp_replies: &'static [MoveAction],
    pub title: LocalizedText,
    pub briefing: LocalizedText,
    pub hints: &'static [LocalizedText],
}

/// Live completion status of a [`PuzzleSession`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PuzzleStatus {
    InProgress,
    Solved,
    Failed,
}

/// Result of submitting one player move to a [`PuzzleSession`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PuzzleStepOutcome {
    pub player_resolution: MoveResolution,
    pub opp_reply: Option<(MoveAction, MoveResolution)>,
    pub status: PuzzleStatus,
}

/// Errors produced by puzzle parsing, execution, or verification.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum PuzzleError {
    #[error("failed to parse puzzle TTPos: {0}")]
    TTPos(#[from] TTPosError),
    #[error("match engine error during puzzle: {0}")]
    Match(#[from] MatchError),
    #[error("puzzle is already finished with status {0:?}")]
    AlreadyFinished(PuzzleStatus),
    #[error("puzzle '{id}' reference solution failed to achieve goal (status={status:?})")]
    UnsolvedByReference {
        id: &'static str,
        status: PuzzleStatus,
    },
    #[error("puzzle '{0}' contains empty localization text")]
    EmptyLocalization(&'static str),
}

/// Interactive single-puzzle play session.
#[derive(Debug, Clone)]
pub struct PuzzleSession {
    puzzle: &'static PuzzleDef,
    state: MatchState,
    status: PuzzleStatus,
    player_moves_used: u8,
    opp_replies_used: usize,
    hints_revealed: usize,
}

impl PuzzleSession {
    /// Start a fresh deterministic session for `puzzle`.
    pub fn new(puzzle: &'static PuzzleDef) -> Result<Self, PuzzleError> {
        let pos = TTPos::parse(puzzle.ttpos)?;
        let state = pos.into_match_state(u32::from(puzzle.number).wrapping_mul(7919) + 1)?;
        Ok(Self {
            puzzle,
            state,
            status: PuzzleStatus::InProgress,
            player_moves_used: 0,
            opp_replies_used: 0,
            hints_revealed: 0,
        })
    }

    #[inline]
    pub fn puzzle(&self) -> &'static PuzzleDef {
        self.puzzle
    }

    #[inline]
    pub fn state(&self) -> &MatchState {
        &self.state
    }

    #[inline]
    pub const fn status(&self) -> PuzzleStatus {
        self.status
    }

    #[inline]
    pub const fn player_moves_used(&self) -> u8 {
        self.player_moves_used
    }

    #[inline]
    pub const fn hints_revealed(&self) -> usize {
        self.hints_revealed
    }

    /// Reveal the next tiered hint in `locale`, or `None` if all hints were shown.
    pub fn reveal_next_hint(&mut self, locale: Locale) -> Option<&'static str> {
        let hint = self.puzzle.hints.get(self.hints_revealed)?;
        self.hints_revealed += 1;
        Some(hint.get(locale))
    }

    /// Peek at all hints revealed so far in `locale`.
    pub fn revealed_hints(&self, locale: Locale) -> Vec<&'static str> {
        self.puzzle
            .hints
            .iter()
            .take(self.hints_revealed)
            .map(|h| h.get(locale))
            .collect()
    }

    /// Reset the puzzle back to its initial `TTPos` while keeping `hints_revealed` cleared.
    pub fn reset(&mut self) -> Result<(), PuzzleError> {
        let fresh = Self::new(self.puzzle)?;
        *self = fresh;
        Ok(())
    }

    /// Apply a Player move, execute the deterministic Opponent reply (if the round continues),
    /// and evaluate [`PuzzleStatus`].
    pub fn apply_player_move(
        &mut self,
        action: MoveAction,
        catalog: &CardCatalog,
    ) -> Result<PuzzleStepOutcome, PuzzleError> {
        if self.status != PuzzleStatus::InProgress {
            return Err(PuzzleError::AlreadyFinished(self.status));
        }

        let player_resolution = self.state.apply_move(action, catalog)?;
        self.player_moves_used = self.player_moves_used.saturating_add(1);

        let mut opp_reply = None;
        if self.state.phase() == MatchPhase::InProgress
            && self.state.turn() == Owner::Opponent
            && let Some(reply_action) = self.choose_opponent_reply(catalog)
        {
            let reply_res = self.state.apply_move(reply_action, catalog)?;
            self.opp_replies_used += 1;
            opp_reply = Some((reply_action, reply_res));
        }

        if self.state.phase() != MatchPhase::InProgress {
            self.status = if self.puzzle.goal.is_satisfied(&self.state) {
                PuzzleStatus::Solved
            } else {
                PuzzleStatus::Failed
            };
        } else if self.player_moves_used >= self.puzzle.max_player_moves {
            self.status = PuzzleStatus::Failed;
        }

        Ok(PuzzleStepOutcome {
            player_resolution,
            opp_reply,
            status: self.status,
        })
    }

    fn choose_opponent_reply(&self, catalog: &CardCatalog) -> Option<MoveAction> {
        let legal = self.state.legal_moves();
        if legal.is_empty() {
            return None;
        }
        if legal.len() == 1 {
            return Some(legal[0]);
        }
        if let Some(&scripted) = self.puzzle.scripted_opp_replies.get(self.opp_replies_used)
            && legal.contains(&scripted)
        {
            return Some(scripted);
        }
        // Deterministic strongest greedy fallback if player deviated from the reference line.
        let mut best = legal[0];
        let mut best_opp_score = 0u8;
        for mv in legal {
            let mut sim = self.state.clone();
            if sim.apply_move(mv, catalog).is_ok() {
                let s = sim.score(Owner::Opponent);
                if s > best_opp_score {
                    best_opp_score = s;
                    best = mv;
                }
            }
        }
        Some(best)
    }
}

/// Persistent player puzzle completion progress (pure data for `storage.rs`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PuzzleProgress {
    pub solved_ids: BTreeSet<String>,
    pub best_hints_used: BTreeMap<String, u8>,
}

impl PuzzleProgress {
    pub fn record_solve(&mut self, puzzle_id: &str, hints_used: u8) {
        self.solved_ids.insert(puzzle_id.to_owned());
        self.best_hints_used
            .entry(puzzle_id.to_owned())
            .and_modify(|best| {
                if hints_used < *best {
                    *best = hints_used;
                }
            })
            .or_insert(hints_used);
    }

    pub fn is_solved(&self, puzzle_id: &str) -> bool {
        self.solved_ids.contains(puzzle_id)
    }

    pub fn solved_count(&self) -> usize {
        self.solved_ids.len()
    }
}

/// Verify that `puzzle` has valid `TTPos`, non-empty four-language text, and is 100% solved
/// by its `reference_solution` against `catalog`.
pub fn verify_puzzle_solvable(
    puzzle: &'static PuzzleDef,
    catalog: &CardCatalog,
) -> Result<MatchState, PuzzleError> {
    if !puzzle.title.all_non_empty()
        || !puzzle.briefing.all_non_empty()
        || puzzle.hints.is_empty()
        || puzzle.hints.iter().any(|h| !h.all_non_empty())
    {
        return Err(PuzzleError::EmptyLocalization(puzzle.id));
    }

    let mut session = PuzzleSession::new(puzzle)?;
    for &mv in puzzle.reference_solution {
        session.apply_player_move(mv, catalog)?;
    }

    if session.status() != PuzzleStatus::Solved {
        return Err(PuzzleError::UnsolvedByReference {
            id: puzzle.id,
            status: session.status(),
        });
    }
    Ok(session.state)
}

/// Static catalog of all 32 curated FFVIII Triple Triad puzzles.
#[derive(Debug)]
pub struct PuzzleCatalog {
    puzzles: &'static [PuzzleDef],
}

static CANONICAL_PUZZLES: OnceLock<PuzzleCatalog> = OnceLock::new();

impl PuzzleCatalog {
    /// Return the embedded canonical 32-puzzle catalog (zero file I/O).
    pub fn canonical() -> &'static Self {
        CANONICAL_PUZZLES.get_or_init(|| Self {
            puzzles: &CURATED_PUZZLES,
        })
    }

    #[inline]
    pub fn all(&self) -> &'static [PuzzleDef] {
        self.puzzles
    }

    pub fn by_id(&self, id: &str) -> Option<&'static PuzzleDef> {
        self.puzzles.iter().find(|p| p.id == id)
    }

    pub fn by_number(&self, number: u16) -> Option<&'static PuzzleDef> {
        self.puzzles.iter().find(|p| p.number == number)
    }

    pub fn by_difficulty(&self, difficulty: PuzzleDifficulty) -> Vec<&'static PuzzleDef> {
        self.puzzles
            .iter()
            .filter(|p| p.difficulty == difficulty)
            .collect()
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
// 32 Curated FFVIII Triple Triad Endgame Puzzles
// ============================================================================

static CURATED_PUZZLES: [PuzzleDef; 32] = [
    // ------------------------------------------------------------------------
    // INTRO (01 - 08): Basic, Corner Defense, First Elemental, Same, Plus
    // ------------------------------------------------------------------------
    PuzzleDef {
        id: "p01_basic_double_flip",
        number: 1,
        difficulty: PuzzleDifficulty::Intro,
        theme_tag: "basic",
        ttpos: "B000,R006,R003,R001,.,B009,B008,R000,./......... B 01:ps1:one 0 22,0 11",
        goal: PuzzleGoal::Win,
        max_player_moves: 1,
        reference_solution: &[mv(0, 4)],
        scripted_opp_replies: &[],
        title: ltext(
            "中心三向破阵",
            "中心三向破陣",
            "Center Triple Sweep",
            "中央三方向制圧",
        ),
        briefing: ltext(
            "中格同时贴合三张红卡，用正确手牌一举翻盘并抵挡对手末手。",
            "中格同時貼合三張紅卡，用正確手牌一舉翻盤並抵擋對手末手。",
            "The center touches three red cards. Pick the right card to sweep and survive the last reply.",
            "中央マスは3枚の赤カードに隣接。正しい手札で一斉奪取し最終手を耐えよう。",
        ),
        hints: &[
            ltext(
                "比较中格三张红卡朝向中心的数值。",
                "比較中格三張紅卡朝向中心的數值。",
                "Compare the enemy sides facing the center.",
                "中央に面する赤カードの数値を確認しよう。",
            ),
            ltext(
                "将 0 号手牌「被禁者」落于中心格（4）。",
                "將 0 號手牌「被禁者」落於中心格（4）。",
                "Place Forbidden (slot 0) on the center cell (4).",
                "手札0番「フォービドゥン」を中央(4)へ。",
            ),
        ],
    },
    PuzzleDef {
        id: "p02_basic_corner_shield",
        number: 2,
        difficulty: PuzzleDifficulty::Intro,
        theme_tag: "basic",
        ttpos: ".,R009,B096,B085,R084,R085,.,R044,B099/......... B 01:ps1:one 0 107,0 11",
        goal: PuzzleGoal::Win,
        max_player_moves: 1,
        reference_solution: &[mv(0, 6)],
        scripted_opp_replies: &[],
        title: ltext(
            "角落藏弱边",
            "角落藏弱邊",
            "Corner Shield",
            "角に弱辺を隠せ",
        ),
        briefing: ltext(
            "伊迪雅拥有双 A 与双 3。选对角落，封死对手「食人草」的反翻路线。",
            "伊迪雅擁有雙 A 與雙 3。選對角落，封死對手「食人草」的反翻路線。",
            "Edea has two As and two 3s. Pick the corner that stops Grat's counter-flip.",
            "イデアはAを2つ持つ。相手の「グラット」に返されない角を選ぼう。",
        ),
        hints: &[
            ltext(
                "对手末手「食人草」上方为 7、下方为 3。",
                "對手末手「食人草」上方為 7、下方為 3。",
                "Opponent's Grat has Up=7 and Down=3.",
                "相手のグラットは上7・下3だ。",
            ),
            ltext(
                "将伊迪雅落于左下角（6），保护塞壬下方 6 点。",
                "將伊迪雅落於左下角（6），保護賽蓮下方 6 點。",
                "Play Edea (slot 0) in SW corner (6) to protect Siren's Down=6.",
                "イデアを左下(6)に置きセイレーンの下6を守ろう。",
            ),
        ],
    },
    PuzzleDef {
        id: "p03_basic_high_margin",
        number: 3,
        difficulty: PuzzleDifficulty::Intro,
        theme_tag: "basic",
        ttpos: "R089,.,R006,R001,.,R008,B096,B109,B099/......... B 01:ps1:diff 0 44,0 8",
        goal: PuzzleGoal::WinByAtLeast(4),
        max_player_moves: 1,
        reference_solution: &[mv(0, 4)],
        scripted_opp_replies: &[],
        title: ltext(
            "差额规则抢 7-3",
            "差額規則搶 7-3",
            "Diff Rule: Claim 7-3",
            "ディフ狙いの7-3",
        ),
        briefing: ltext(
            "在 Diff 交易下，7-3 可夺 4 张卡。请找到能净胜至少 4 分的落点！",
            "在 Diff 交易下，7-3 可奪 4 張卡。請找到能淨勝至少 4 分的落點！",
            "Under Diff trade, 7-3 wins 4 cards. Find the placement that wins by at least 4.",
            "ディフでは7-3で4枚獲得。4点差以上で勝てる一手を見つけよう。",
        ),
        hints: &[
            ltext(
                "对手末手「血魂」下方高达 6，小心被反翻！",
                "對手末手「血魂」下方高達 6，小心被反翻！",
                "Opponent's Blood Soul has Down=6; avoid letting it counter-flip.",
                "相手のブラットソウルは下6。反撃に注意。",
            ),
            ltext(
                "将铁巨人（槽 0）落于中格（4），上边 6 恰好抵住血魂。",
                "將鐵巨人（槽 0）落於中格（4），上邊 6 恰好抵住血魂。",
                "Place Iron Giant (slot 0) on center (4) so Up=6 holds off Blood Soul.",
                "鉄巨人(0番)を中央(4)へ。上6で下6を防げる。",
            ),
        ],
    },
    PuzzleDef {
        id: "p04_basic_ace_defense",
        number: 4,
        difficulty: PuzzleDifficulty::Intro,
        theme_tag: "basic",
        ttpos: "B085,.,R006,B096,B099,R003,R022,.,R000/......... B 01:ps1:one 0 108,0 109",
        goal: PuzzleGoal::Win,
        max_player_moves: 1,
        reference_solution: &[mv(0, 7)],
        scripted_opp_replies: &[],
        title: ltext(
            "封锁斯考尔之刃",
            "封鎖史克爾之刃",
            "Blocking Squall's Ace",
            "スコールのAを封じろ",
        ),
        briefing: ltext(
            "对手手握「斯考尔」（上 A）。别贪图上格弱敌，守住沃德的软肋！",
            "對手手握「史克爾」（上 A）。別貪圖上格弱敵，守住沃德的軟肋！",
            "Opponent holds Squall (Up=A). Don't get baited north—guard Ward's weak bottom!",
            "相手はスコール(上A)を握る。ウォードの下2を突かれないよう封鎖せよ。",
        ),
        hints: &[
            ltext(
                "若放任下格（7）空着，斯考尔上 A 必翻中格沃德。",
                "若放任下格（7）空著，史克爾上 A 必翻中格沃德。",
                "Leaving S (7) open lets Squall's Up=A flip Ward on center.",
                "下(7)を空けるとスコールの上Aで中央が返る。",
            ),
            ltext(
                "将赛法（槽 0）落于下格（7），右 9 顺手翻走基扎德。",
                "將賽法（槽 0）落於下格（7），右 9 順手翻走基札德。",
                "Play Seifer (slot 0) on S (7) to block Squall and flip Geezard.",
                "サイファー(0番)を下(7)に置き右9で奪おう。",
            ),
        ],
    },
    PuzzleDef {
        id: "p05_elemental_eleven_beats_ace",
        number: 5,
        difficulty: PuzzleDifficulty::Intro,
        theme_tag: "elemental",
        ttpos: "B000,B001,R108,B002,R106,.,R006,R091,./.....F... B 81:ps1:one 0 95,93 0",
        goal: PuzzleGoal::Win,
        max_player_moves: 1,
        reference_solution: &[mv(0, 5)],
        scripted_opp_replies: &[],
        title: ltext(
            "火格 11 压 A",
            "火格 11 壓 A",
            "Elemental 11 Beats A",
            "属性補正11でAを砕く",
        ),
        briefing: ltext(
            "PS1 原版元素修正不钳位（0..=11）！利用火元素格把左 A 抬升至 11 击穿莉诺雅。",
            "PS1 原版元素修正不鉗位（0..=11）！利用火元素格把左 A 抬升至 11 擊穿莉諾雅。",
            "PS1 Elemental ranks are unclamped (0..=11)! Boost an A to 11 on the Fire tile to flip Rinoa.",
            "PS1版属性補正は上限11！炎マスで左Aを11にしてリノアを返そう。",
        ),
        hints: &[
            ltext(
                "只有火属性卡踩上火格才会获得 +1，无属性卡反而会 -1。",
                "只有火屬性卡踩上火格才會獲得 +1，無屬性卡反而會 -1。",
                "Only a Fire card gains +1 on Fire; non-elemental cards suffer -1.",
                "炎カードのみ+1。無属性は-1になる。",
            ),
            ltext(
                "将火属性的「凤凰」（槽 0）落于右侧火格（5）。",
                "將火屬性的「鳳凰」（槽 0）落於右側火格（5）。",
                "Place Fire-element Phoenix (slot 0) on the Fire tile at E (5).",
                "炎属性のフェニックス(0番)を右の炎マス(5)へ。",
            ),
        ],
    },
    PuzzleDef {
        id: "p06_elemental_trap_avoidance",
        number: 6,
        difficulty: PuzzleDifficulty::Intro,
        theme_tag: "elemental",
        ttpos: "B096,R105,B099,R091,.,R036,B094,R036,./....I.... B 81:ps1:one 0 84,14 25",
        goal: PuzzleGoal::Win,
        max_player_moves: 1,
        reference_solution: &[mv(0, 8)],
        scripted_opp_replies: &[],
        title: ltext(
            "避开冰格陷阱",
            "避開冰格陷阱",
            "Dodge the Ice Trap",
            "冷気マスの罠を回避",
        ),
        briefing: ltext(
            "中格为冰元素格。火属性的伊弗利特踩上去会被扣 1，找一个更致命的安全落点。",
            "中格為冰元素格。火屬性的伊弗利特踩上去會被扣 1，找一個更致命的安全落點。",
            "Center is an Ice tile that penalizes Ifrit. Find the neutral square that flips two Bombs.",
            "中央は冷気マスでイフリートは-1される。無属性マスから2枚奪おう。",
        ),
        hints: &[
            ltext(
                "观察右下角（8）相邻的上下两张爆弹（上需 >6，左需 >7）。",
                "觀察右下角（8）相鄰的上下兩張爆彈（上需 >6，左需 >7）。",
                "Check SE (8): it touches two Bombs needing Up > 6 and Left > 7.",
                "右下(8)は上>6・左>7でボム2枚を返せる。",
            ),
            ltext(
                "将伊弗利特（槽 0，上 9 左 8）落于无属性右下角（8）。",
                "將伊弗利特（槽 0，上 9 左 8）落於無屬性右下角（8）。",
                "Play Ifrit (slot 0) on SE (8) for a double capture.",
                "イフリート(0番)を右下(8)に配置しよう。",
            ),
        ],
    },
    PuzzleDef {
        id: "p07_same_classic_pair",
        number: 7,
        difficulty: PuzzleDifficulty::Intro,
        theme_tag: "same",
        ttpos: "B096,R096,B099,R088,.,B091,R089,R105,./......... B 03:ps1:one 0 5,0 0",
        goal: PuzzleGoal::Win,
        max_player_moves: 1,
        reference_solution: &[mv(0, 4)],
        scripted_opp_replies: &[],
        title: ltext(
            "初试「相同」规则",
            "初試「相同」規則",
            "Classic Same Trigger",
            "セイムの基本",
        ),
        briefing: ltext(
            "面对高星级召唤兽，普通比大小无法取胜——用「盖拉」同时匹配上方巴哈姆特（下 2）与左侧卡邦库尔（右 4）触发 Same！",
            "面對高星級召喚獸，普通比大小無法取勝——用「蓋拉」同時匹配上方巴哈姆特（下 2）與左側卡邦庫爾（右 4）觸發 Same！",
            "Raw power can't beat these GFs. Play Gayla (Up=2, Left=4) on center to match Bahamut & Carbuncle for Same!",
            "高レベル召喚獣には力押しが通じない。ゲイラ(上2・左4)を中央へ置きセイムを発動しよう。",
        ),
        hints: &[
            ltext(
                "看中格四周：上方巴哈姆特下=2，左侧卡邦库尔右=4。",
                "看中格四周：上方巴哈姆特下=2，左側卡邦庫爾右=4。",
                "At center (4): Bahamut above has Down=2; Carbuncle left has Right=4.",
                "上のバハムートは下2、左のカーバンクルは右4だ。",
            ),
            ltext(
                "将 0 号手牌「盖拉」（上 2 左 4）落于中格（4）同时翻走两张召唤兽！",
                "將 0 號手牌「蓋拉」（上 2 左 4）落於中格（4）同時翻走兩張召喚獸！",
                "Play Gayla (slot 0) on center (4) to trigger Same.",
                "手札0番「ゲイラ」を中央(4)へ配置しよう。",
            ),
        ],
    },
    PuzzleDef {
        id: "p08_plus_classic_pair",
        number: 8,
        difficulty: PuzzleDifficulty::Intro,
        theme_tag: "plus",
        ttpos: "B096,R085,B099,R089,.,B088,R091,R094,./......... B 05:ps1:one 0 3,0 0",
        goal: PuzzleGoal::Win,
        max_player_moves: 1,
        reference_solution: &[mv(0, 4)],
        scripted_opp_replies: &[],
        title: ltext(
            "初试「加算」规则",
            "初試「加算」規則",
            "Classic Plus Arithmetic",
            "プラスの基本",
        ),
        briefing: ltext(
            "用区区 Lv1 小卡撬动两张 Lv8–9 召唤兽！令两对贴合边的和均为 12 以发动 Plus。",
            "用區區 Lv1 小卡撬動兩張 Lv8–9 召喚獸！令兩對貼合邊的和均為 12 以發動 Plus。",
            "Topple Siren and Diablos with a humble Lv1 Red Bat by matching two edge sums of 12!",
            "Lv1レッドマウスで召喚獣2枚返し！上6+6=12・左2+10=12でプラスを発動せよ。",
        ),
        hints: &[
            ltext(
                "中格上方塞壬下=6，左方迪亚波罗斯右=10。",
                "中格上方賽蓮下=6，左方迪亞波羅斯右=10。",
                "At center: Up neighbor Down=6, Left neighbor Right=10.",
                "上は下6、左は右10。和が12になる手札を探そう。",
            ),
            ltext(
                "将「赤蝠」（槽 0，上 6 左 2）落于中格（4），6+6=2+10=12！",
                "將「赤蝠」（槽 0，上 6 左 2）落於中格（4），6+6=2+10=12！",
                "Place Red Bat (slot 0, Up=6, Left=2) on center (4) for Plus sum=12!",
                "手札0番「レッドマウス」を中央(4)に置こう。",
            ),
        ],
    },
    // ------------------------------------------------------------------------
    // TACTICAL (09 - 16): Elemental 1>0, Tile Denial, Ally Same/Plus, Same Wall, 2-Move Fork
    // ------------------------------------------------------------------------
    PuzzleDef {
        id: "p09_elemental_one_beats_zero",
        number: 9,
        difficulty: PuzzleDifficulty::Tactical,
        theme_tag: "elemental",
        ttpos: "B096,R000,B099,B088,.,R091,R089,R094,./.F....... B 81:ps1:one 0 0,8 6",
        goal: PuzzleGoal::Win,
        max_player_moves: 1,
        reference_solution: &[mv(0, 4)],
        scripted_opp_replies: &[],
        title: ltext(
            "1 翻 0：零点破防",
            "1 翻 0：零點破防",
            "One Beats Zero",
            "1で0を返す",
        ),
        briefing: ltext(
            "上方基扎德虽为下 1，但身处火格变为有效值 0！利用不钳位规则用己方上 1 翻掉它。",
            "上方基札德雖為下 1，但身處火格變為有效值 0！利用不鉗位規則用己方上 1 翻掉它。",
            "Geezard on the Fire tile drops to effective 0! Flip it with an unmodified 1.",
            "炎マス上のハウリザードは下1→実効0！無補正の上1で返せるぞ。",
        ),
        hints: &[
            ltext(
                "对手末手「盖斯帕」拥有左 1、上 1，不会反翻中格。",
                "對手末手「蓋斯帕」擁有左 1、上 1，不會反翻中格。",
                "Geezard on center beats Geezard on Fire (1 > 0) and holds off Gesper.",
                "中央から上1>0で奪いつつ右下からの反撃を防ごう。",
            ),
            ltext(
                "将基扎德（槽 0）落于中格（4）。",
                "將基札德（槽 0）落於中格（4）。",
                "Play Geezard (slot 0) on center (4).",
                "ハウリザード(0番)を中央(4)に置こう。",
            ),
        ],
    },
    PuzzleDef {
        id: "p10_elemental_steal_boost_tile",
        number: 10,
        difficulty: PuzzleDifficulty::Tactical,
        theme_tag: "elemental",
        ttpos: "B096,B085,R036,B088,B096,.,R089,R094,./.....F... B 81:ps1:one 0 51,0 84",
        goal: PuzzleGoal::Win,
        max_player_moves: 1,
        reference_solution: &[mv(0, 5)],
        scripted_opp_replies: &[],
        title: ltext(
            "抢占火格断反杀",
            "搶佔火格斷反殺",
            "Deny the Fire Tile",
            "炎マス先取り防衛",
        ),
        briefing: ltext(
            "对手末手是火属性「伊弗利特」。若放任其踏上火格（5），它会靠 +1 反杀中格巴哈姆特！",
            "對手末手是火屬性「伊弗利特」。若放任其踏上火格（5），它會靠 +1 反殺中格巴哈姆特！",
            "Opponent's last card is Fire-element Ifrit. Occupy Fire tile E (5) with Ruby Dragon to flip Bomb and deny Ifrit's +1!",
            "相手の最後の手は炎のイフリート。紅玉竜で炎マス(5)を先に奪って強化を封じよう。",
        ),
        hints: &[
            ltext(
                "火属性「红玉龙」上 7 踩火格变 8，可直接翻走右上爆弹（下 6）。",
                "火屬性「紅玉龍」上 7 踩火格變 8，可直接翻走右上爆彈（下 6）。",
                "Fire-element Ruby Dragon gains +1 on E (5) to flip Bomb above.",
                "炎のルビードラゴンが右(5)で+1を得れば右上ボムを返せる。",
            ),
            ltext(
                "将红玉龙（槽 0）落于右侧火格（5）。",
                "將紅玉龍（槽 0）落於右側火格（5）。",
                "Play Ruby Dragon (slot 0) on E (5).",
                "ルビードラゴン(0番)を右(5)へ置こう。",
            ),
        ],
    },
    PuzzleDef {
        id: "p11_same_ally_assist",
        number: 11,
        difficulty: PuzzleDifficulty::Tactical,
        theme_tag: "same",
        ttpos: "B099,R096,R091,B088,.,R085,B094,R105,./......... B 03:ps1:one 0 5,0 0",
        goal: PuzzleGoal::Win,
        max_player_moves: 1,
        reference_solution: &[mv(0, 4)],
        scripted_opp_replies: &[],
        title: ltext(
            "借友方凑齐「相同」",
            "借友方湊齊「相同」",
            "Ally-Assisted Same",
            "味方を利用したセイム",
        ),
        briefing: ltext(
            "友方卡同样计入 Same 匹配数！借助左侧己方卡邦库尔（右 4）凑齐双同，强翻上方巴哈姆特！",
            "友方卡同樣計入 Same 匹配數！借助左側己方卡邦庫爾（右 4）湊齊雙同，強翻上方巴哈姆特！",
            "Allied cards count toward Same! Pair ally Carbuncle (Right=4) with foe Bahamut (Down=2) to flip Bahamut.",
            "味方カードもセイムに使える！左の味方カーバンクル(右4)と上のバハムート(下2)でセイム発動！",
        ),
        hints: &[
            ltext(
                "左侧己方卡邦库尔右=4，上方敌方巴哈姆特下=2。",
                "左側己方卡邦庫爾右=4，上方敵方巴哈姆特下=2。",
                "Ally on left has Right=4; foe above has Down=2.",
                "左の味方は右4、上の敵は下2だ。",
            ),
            ltext(
                "将「盖拉」（槽 0，上 2 左 4）落于中格（4）发动 Same！",
                "將「蓋拉」（槽 0，上 2 左 4）落於中格（4）發動 Same！",
                "Play Gayla (slot 0, Up=2, Left=4) on center (4).",
                "ゲイラ(0番)を中央(4)に置いてセイムを決めよう。",
            ),
        ],
    },
    PuzzleDef {
        id: "p12_same_wall_edge_ace",
        number: 12,
        difficulty: PuzzleDifficulty::Tactical,
        theme_tag: "same_wall",
        ttpos: ".,R084,B099,B088,R091,R105,B094,R089,./......... B 43:ps1:one 0 102,0 0",
        goal: PuzzleGoal::Win,
        max_player_moves: 1,
        reference_solution: &[mv(0, 0)],
        scripted_opp_replies: &[],
        title: ltext(
            "同壁借墙破伊弗利特",
            "同壁借牆破伊弗利特",
            "Same Wall Edge Ace",
            "セイムウォール壁当て",
        ),
        briefing: ltext(
            "Same Wall 下棋盘外墙恒为 A（10）。把上边为 A 的塞尔菲落左上角，配合右侧伊弗利特左 8 触发同壁！",
            "Same Wall 下棋盤外牆恆為 A（10）。把上邊為 A 的塞爾菲落左上角，配合右側伊弗利特左 8 觸發同壁！",
            "Under Same Wall, borders count as A (10). Play Selphie (Up=A, Right=8) in NW (0) to match North wall + Ifrit!",
            "セイムウォールでは外周の壁がA扱い。セルフィ(上A・右8)を左上(0)へ置き壁A＋イフリート左8で発動！",
        ),
        hints: &[
            ltext(
                "左上角（0）上方是墙（10），右方伊弗利特左=8。",
                "左上角（0）上方是牆（10），右方伊弗利特左=8。",
                "NW (0) touches North wall (A) and Ifrit (Left=8).",
                "左上(0)は上壁A、右のイフリートは左8だ。",
            ),
            ltext(
                "将塞尔菲（槽 0）落于左上角（0）发动 Same Wall。",
                "將塞爾菲（槽 0）落於左上角（0）發動 Same Wall。",
                "Play Selphie (slot 0) in NW corner (0).",
                "セルフィ(0番)を左上(0)に置いてセイムウォール発動。",
            ),
        ],
    },
    PuzzleDef {
        id: "p13_same_wall_dormant_trap",
        number: 13,
        difficulty: PuzzleDifficulty::Tactical,
        theme_tag: "same_wall",
        ttpos: ".,R099,B096,B088,R091,R089,B094,R105,./........F B c1:ps1:one 0 84,109 0",
        goal: PuzzleGoal::Win,
        max_player_moves: 1,
        reference_solution: &[mv(0, 8)],
        scripted_opp_replies: &[],
        title: ltext(
            "埃斯塔休眠同壁陷阱",
            "埃斯塔休眠同壁陷阱",
            "Esthar's Dormant Wall",
            "エスタの休眠同壁の罠",
        ),
        briefing: ltext(
            "本局为埃斯塔初始规则（Elemental + Same Wall，无 Same！）。同壁处于休眠，别踩假同壁坑！",
            "本局為埃斯塔初始規則（Elemental + Same Wall，無 Same！）。同壁處於休眠，別踩假同壁坑！",
            "Esthar rules: Elemental + Same Wall WITHOUT Same! Same Wall is dormant—win with Fire Elemental instead.",
            "エスタ初期ルール(属性＋同壁のみ、セイム無し)。同壁は発動しない！炎属性で勝とう。",
        ),
        hints: &[
            ltext(
                "缺少 Same 时 Same Wall 完全不生效！看看右下角（8）的火元素格。",
                "缺少 Same 時 Same Wall 完全不生效！看看右下角（8）的火元素格。",
                "Without Same, Same Wall does nothing! Look at the Fire tile in SE (8).",
                "セイム無しでは同壁は無効！右下(8)の炎マスに注目。",
            ),
            ltext(
                "将伊弗利特（槽 0）落于右下火格（8），上 9+1=10 压过迪亚波罗斯下 8。",
                "將伊弗利特（槽 0）落於右下火格（8），上 9+1=10 壓過迪亞波羅斯下 8。",
                "Play Ifrit (slot 0) on the Fire tile at SE (8).",
                "イフリート(0番)を右下の炎マス(8)に置こう。",
            ),
        ],
    },
    PuzzleDef {
        id: "p14_plus_ally_assist",
        number: 14,
        difficulty: PuzzleDifficulty::Tactical,
        theme_tag: "plus",
        ttpos: "B096,B006,R091,R089,.,R094,B088,R105,./......... B 05:ps1:one 0 1,0 0",
        goal: PuzzleGoal::Win,
        max_player_moves: 1,
        reference_solution: &[mv(0, 4)],
        scripted_opp_replies: &[],
        title: ltext(
            "借友方凑齐「加算」",
            "借友方湊齊「加算」",
            "Ally-Assisted Plus",
            "味方と組むプラス",
        ),
        briefing: ltext(
            "友方卡的贴合边和同样参与 Plus！借助己方卡凑出相同加算和，逆袭高阶敌卡。",
            "友方卡的貼合邊和同樣參與 Plus！借助己方卡湊出相同加算和，逆襲高階敵卡。",
            "Allied neighbors also count in Plus! Match an ally edge sum with an enemy edge sum.",
            "味方との合計もプラスに使える！味方＋敵で同じ和を作り逆転しよう。",
        ),
        hints: &[
            ltext(
                "计算中格四个方向与 0 号手牌的边和，找出相等的那一对。",
                "計算中格四個方向與 0 號手牌的邊和，找出相等的那一對。",
                "Compute the four edge sums at center (4) with slot 0.",
                "中央(4)での4方向の合計値を計算してみよう。",
            ),
            ltext(
                "将 0 号手牌落于中格（4）借助友方卡发动 Plus。",
                "將 0 號手牌落於中格（4）借助友方卡發動 Plus。",
                "Play slot 0 on center (4) to trigger ally-assisted Plus.",
                "手札0番を中央(4)へ配置しよう。",
            ),
        ],
    },
    PuzzleDef {
        id: "p15_combo_wave_one",
        number: 15,
        difficulty: PuzzleDifficulty::Tactical,
        theme_tag: "combo",
        ttpos: ".,R085,R003,R006,B096,R105,B088,B094,./......... B 03:ps1:one 0 20,0 0",
        goal: PuzzleGoal::WinByAtLeast(4),
        max_player_moves: 1,
        reference_solution: &[mv(0, 0)],
        scripted_opp_replies: &[],
        title: ltext(
            "相同引爆一波连锁",
            "相同引爆一波連鎖",
            "Same Into Combo Wave 1",
            "セイムからの初回コンボ",
        ),
        briefing: ltext(
            "用 Same 翻回高攻敌卡「塞壬」，再让塞壬借由 Combo 顺势清扫右上格达成大胜！",
            "用 Same 翻回高攻敵卡「賽蓮」，再讓賽蓮藉由 Combo 順勢清掃右上格達成大勝！",
            "Flip Siren via Same so she immediately Combo-flips NE (2) for a decisive 8-2 win!",
            "セイムでセイレーンを奪い、そのままコンボで右上まで一気に返して圧勝しよう！",
        ),
        hints: &[
            ltext(
                "左上角（0）邻接塞壬（左=2）与盖斯帕（上=1）。",
                "左上角（0）鄰接賽蓮（左=2）與蓋斯帕（上=1）。",
                "NW (0) borders Siren (Left=2) and Gesper (Up=1).",
                "左上(0)はセイレーン(左2)とゲスパー(上1)に隣接。",
            ),
            ltext(
                "将「水母怪」（槽 0，右 2 下 1）落于左上角（0）发动 Same + Combo！",
                "將「水母怪」（槽 0，右 2 下 1）落於左上角（0）發動 Same + Combo！",
                "Place Jelleye (slot 0, Right=2, Down=1) in NW (0) for Same + Combo.",
                "ジェリーアイ(0番)を左上(0)へ置きセイム＋コンボ！",
            ),
        ],
    },
    PuzzleDef {
        id: "p16_two_move_fork",
        number: 16,
        difficulty: PuzzleDifficulty::Tactical,
        theme_tag: "basic",
        ttpos: "B096,.,R006,R003,B085,.,B001,R000,./......... B 01:ps1:one 0 109,107 1,8",
        goal: PuzzleGoal::WinByAtLeast(4),
        max_player_moves: 2,
        reference_solution: &[mv(0, 8), mv(0, 1)],
        scripted_opp_replies: &[mv(0, 5)],
        title: ltext(
            "两手连击分叉攻势",
            "兩手連擊分叉攻勢",
            "Two-Move Tactical Fork",
            "2手詰めの二段攻め",
        ),
        briefing: ltext(
            "还有 3 个空位！第一手先稳守右下角翻掉基扎德，第二手用伊迪雅在上方收尾拿 7-3+。",
            "還有 3 個空位！第一手先穩守右下角翻掉基札德，第二手用伊迪雅在上方收尾拿 7-3+。",
            "Three squares remain! Secure SE first, then finish north with Edea for a big margin.",
            "残り3マス！まず右下を確保し、2手目のイデアで上段を仕留めよう。",
        ),
        hints: &[
            ltext(
                "第一手用斯考尔（槽 0）占右下角（8），左 9 翻走基扎德且上 A 护住上方。",
                "第一手用史克爾（槽 0）佔右下角（8），左 9 翻走基札德且上 A 護住上方。",
                "Move 1: play Squall (slot 0) in SE (8).",
                "1手目：スコール(0番)を右下(8)へ。",
            ),
            ltext(
                "第二手将伊迪雅（剩余槽 0）落于上格（1）收官。",
                "第二手將伊迪雅（剩餘槽 0）落於上格（1）收官。",
                "Move 2: play Edea (slot 0) on N (1).",
                "2手目：イデア(0番)を上(1)へ。",
            ),
        ],
    },
    // ------------------------------------------------------------------------
    // EXPERT (17 - 24): PS1 Same/Plus Element Immunity, PS1 Same >= Sweep,
    //                   Corner Double-A, 2-Wave Combo, Same+Plus, SD, Direct Preserve
    // ------------------------------------------------------------------------
    PuzzleDef {
        id: "p17_same_ignores_element",
        number: 17,
        difficulty: PuzzleDifficulty::Expert,
        theme_tag: "same",
        ttpos: "B096,R036,B099,B002,.,R091,R089,R094,./.F..F.... B 83:ps1:one 0 14,0 0",
        goal: PuzzleGoal::Win,
        max_player_moves: 1,
        reference_solution: &[mv(0, 4)],
        scripted_opp_replies: &[],
        title: ltext(
            "无视元素：冰克火格发动 Same",
            "無視元素：冰克火格發動 Same",
            "Same Ignores Elemental",
            "属性無視のセイム",
        ),
        briefing: ltext(
            "火格上的爆弹（下 6）获得 +1 变 7，冰系「冰结之眼」（上 6）踩火格 -1 变 5——但 Same 只认原始 6==6！",
            "火格上的爆彈（下 6）獲得 +1 變 7，冰系「冰結之眼」（上 6）踩火格 -1 變 5——但 Same 只認原始 6==6！",
            "Bomb on Fire gets +1 (7) while Glacial Eye gets -1 (5)—yet Same compares RAW ranks (6==6 + ally 3==3)!",
            "炎マスで相手+1(7)・自分-1(5)でも、セイムは補正前の生数値6==6と味方3==3で発動する！",
        ),
        hints: &[
            ltext(
                "忽略 ±1！冰结之眼原始上 6 匹配爆弹下 6，原始左 3 匹配友方巨颚虫右 3！",
                "忽略 ±1！冰結之眼原始上 6 匹配爆彈下 6，原始左 3 匹配友方巨顎蟲右 3！",
                "Ignore ±1: Glacial Eye matches Bomb (6==6) and ally Bite Bug (3==3)!",
                "±1を無視して生数値の上6==6と左味方3==3を確認しよう。",
            ),
            ltext(
                "将冰属性「冰结之眼」（槽 0）落于中心火格（4）。",
                "將冰屬性「冰結之眼」（槽 0）落於中心火格（4）。",
                "Place Glacial Eye (slot 0) on center Fire tile (4).",
                "グヘイスアイ(0番)を中央の炎マス(4)へ。",
            ),
        ],
    },
    PuzzleDef {
        id: "p18_plus_ignores_element_combo_uses_it",
        number: 18,
        difficulty: PuzzleDifficulty::Expert,
        theme_tag: "combo",
        ttpos: "B096,R084,R040,B088,.,R091,B094,R105,./.F..F.... B 85:ps1:one 0 1,0 0",
        goal: PuzzleGoal::WinByAtLeast(4),
        max_player_moves: 1,
        reference_solution: &[mv(0, 4)],
        scripted_opp_replies: &[],
        title: ltext(
            "Plus 无视元素，Combo 吃元素",
            "Plus 無視元素，Combo 吃元素",
            "Raw Plus Into Boosted Combo",
            "生数値プラス→属性強化コンボ",
        ),
        briefing: ltext(
            "Plus 严格忽略元素修正，但随后触发的 Combo 连锁会享受火格 +1！借敌方火卡反噬东北角小恶魔。",
            "Plus 嚴格忽略元素修正，但隨後觸發的 Combo 連鎖會享受火格 +1！借敵方火卡反噬東北角小惡魔。",
            "Plus ignores Elemental, but Combo uses it! Flip Fire Ifrit via raw Plus so his +1 Right=7 flips Imp (Left=6)!",
            "プラスは属性無視、コンボは属性有効！炎マスのイフリートを奪い+1コンボで右上を返せ。",
        ),
        hints: &[
            ltext(
                "火格上的伊弗利特（右 6）被翻后有效值为 7，刚好压过东北角小恶魔（左 6）！",
                "火格上的伊弗利特（右 6）被翻後有效值為 7，剛好壓過東北角小惡魔（左 6）！",
                "Once flipped, Ifrit on Fire gets +1 in Combo (7 > 6) to flip Imp on NE (2).",
                "奪ったイフリートは炎+1コンボ(7>6)で右上(2)を返せる。",
            ),
            ltext(
                "将「魔菇」（槽 0，上 5 左 3）落于中心火格（4），上 5+2=左 3+4=7！",
                "將「魔菇」（槽 0，上 5 左 3）落於中心火格（4），上 5+2=左 3+4=7！",
                "Play Funguar (slot 0) on center (4) for raw Plus sum=7.",
                "フンゴオンゴ(0番)を中央(4)に置こう。",
            ),
        ],
    },
    PuzzleDef {
        id: "p19_ps1_same_ge_sweep_ally",
        number: 19,
        difficulty: PuzzleDifficulty::Expert,
        theme_tag: "same",
        ttpos: ".,B044,R091,B044,.,R055,B099,R105,R003/......... B 03:ps1:one 0 44,0 0",
        goal: PuzzleGoal::WinByAtLeast(4),
        max_player_moves: 1,
        reference_solution: &[mv(0, 4)],
        scripted_opp_replies: &[],
        title: ltext(
            "PS1 秘技：Same >= 清扫",
            "PS1 秘技：Same >= 清掃",
            "PS1 Quirk: Same >= Sweep",
            "PS1秘技：セイム以上掃討",
        ),
        briefing: ltext(
            "1999 PS1 铁证机制：与两张友方铁巨人凑齐 Same 后，右侧敌卡风神雷神（4 <= 5）会被 Same 吞并并引爆 Combo 翻右下！",
            "1999 PS1 鐵證機制：與兩張友方鐵巨人湊齊 Same 後，右側敵卡風神雷神（4 <= 5）會被 Same 吞併並引爆 Combo 翻右下！",
            "Authentic PS1 SLUS-008.92 quirk: matching 2 allies lets Same sweep Fujin/Raijin (5 >= 4) into Combo!",
            "PS1原作仕様：味方2枚でセイム条件を満たすと、5>=4の風神・雷神もセイム扱いとなりコンボ発動！",
        ),
        hints: &[
            ltext(
                "铁巨人落中格匹配上方与左侧两张友方铁巨人（matchCount=2），右 5 >= 左 4 触发 PS1 Same 清扫！",
                "鐵巨人落中格匹配上方與左側兩張友方鐵巨人（matchCount=2），右 5 >= 左 4 觸發 PS1 Same 清掃！",
                "Iron Giant on center matches both allied Iron Giants, sweeping E (5) into Combo!",
                "中央(4)で味方鉄巨人2枚と一致させ、右(5)をコンボへ巻き込もう。",
            ),
            ltext(
                "将铁巨人（槽 0）落于中格（4）。",
                "將鐵巨人（槽 0）落於中格（4）。",
                "Play Iron Giant (slot 0) on center (4).",
                "鉄巨人(0番)を中央(4)へ。",
            ),
        ],
    },
    PuzzleDef {
        id: "p20_ps1_same_wall_corner_double_a",
        number: 20,
        difficulty: PuzzleDifficulty::Expert,
        theme_tag: "same_wall",
        ttpos: "R003,R086,.,R089,B096,R091,B088,B094,./......... B 43:ps1:one 0 107,0 0",
        goal: PuzzleGoal::WinByAtLeast(4),
        max_player_moves: 1,
        reference_solution: &[mv(0, 2)],
        scripted_opp_replies: &[],
        title: ltext(
            "PS1 秘技：双 A 撞墙清盘",
            "PS1 秘技：雙 A 撞牆清盤",
            "Corner Double-A Wall Sweep",
            "角ダブルA壁セイム",
        ),
        briefing: ltext(
            "伊迪雅上 A、右 A 落入右上角直接双撞外墙（matchCount=2），在 PS1 原版中扫翻塞克雷特并连锁左上角！",
            "伊迪雅上 A、右 A 落入右上角直接雙撞外牆（matchCount=2），在 PS1 原版中掃翻塞克雷特並連鎖左上角！",
            "Edea (Up=A, Right=A) in NE corner matches BOTH walls (count=2), sweeping Sacred (3>=1) into Combo in PS1!",
            "右上角にイデア(上A・右A)を置くと2壁一致！PS1仕様でセクレトをセイム掃討＆左上へコンボ炸裂！",
        ),
        hints: &[
            ltext(
                "右上角（2）上边与右边皆是外墙（各计 10），单靠伊迪雅自己就凑齐 2 次匹配！",
                "右上角（2）上邊與右邊皆是外牆（各計 10），單靠伊迪雅自己就湊齊 2 次匹配！",
                "NE corner (2) has North & East walls (both A): Edea matches 2 walls alone!",
                "右上(2)は上壁・右壁ともにA！イデア単体で2一致達成。",
            ),
            ltext(
                "将伊迪雅（槽 0）落于右上角（2）。",
                "將伊迪雅（槽 0）落於右上角（2）。",
                "Place Edea (slot 0) in NE corner (2).",
                "イデア(0番)を右上(2)へ置こう。",
            ),
        ],
    },
    PuzzleDef {
        id: "p21_plus_combo_two_waves",
        number: 21,
        difficulty: PuzzleDifficulty::Expert,
        theme_tag: "combo",
        ttpos: ".,R085,R055,R089,B096,R006,R003,B094,./......... B 05:ps1:one 0 0,1 1",
        goal: PuzzleGoal::WinByAtLeast(4),
        max_player_moves: 1,
        reference_solution: &[mv(0, 0)],
        scripted_opp_replies: &[],
        title: ltext(
            "加算引爆双波连锁",
            "加算引爆雙波連鎖",
            "Plus Into Two-Wave Combo",
            "プラスから2波コンボ",
        ),
        briefing: ltext(
            "区区 Lv1 基扎德落左上角触发 Plus（和为 6），引爆两波同步 BFS 连锁一路横扫至右侧！",
            "區區 Lv1 基札德落左上角觸發 Plus（和為 6），引爆兩波同步 BFS 連鎖一路橫掃至右側！",
            "A humble Lv1 Geezard in NW (0) hits Plus sum=6, igniting two consecutive BFS Combo waves!",
            "Lv1ハウリザードが左上(0)で和6プラスを発動！2波連続のBFSコンボで大逆転せよ！",
        ),
        hints: &[
            ltext(
                "基扎德右 4 + 塞壬左 2 = 6，基扎德下 1 + 迪亚波罗斯上 5 = 6！",
                "基札德右 4 + 賽蓮左 2 = 6，基札德下 1 + 迪亞波羅斯上 5 = 6！",
                "Geezard Right(4)+Siren Left(2) = 6 and Down(1)+Diablos Up(5) = 6!",
                "右4+2=6、下1+5=6の同和プラスだ！",
            ),
            ltext(
                "将基扎德（槽 0）落于左上角（0）。",
                "將基札德（槽 0）落於左上角（0）。",
                "Play Geezard (slot 0) in NW (0).",
                "ハウリザード(0番)を左上(0)に配置しよう。",
            ),
        ],
    },
    PuzzleDef {
        id: "p22_same_plus_cotrigger",
        number: 22,
        difficulty: PuzzleDifficulty::Expert,
        theme_tag: "same_plus",
        ttpos: "B096,R044,B099,R004,.,R091,R089,B044,./......... B 07:ps1:one 0 34,0 0",
        goal: PuzzleGoal::WinByAtLeast(4),
        max_player_moves: 1,
        reference_solution: &[mv(0, 4)],
        scripted_opp_replies: &[],
        title: ltext(
            "Same 与 Plus 同回合共发",
            "Same 與 Plus 同回合共發",
            "Same + Plus Co-Trigger",
            "セイム＆プラス同時発動",
        ),
        briefing: ltext(
            "Same 与 Plus 在 PS1 原版中不会互相屏蔽！找出一手同时触发两者并席卷三卡的神来之笔。",
            "Same 與 Plus 在 PS1 原版中不會互相屏蔽！找出一手同時觸發兩者並席捲三卡的神來之筆。",
            "In PS1, Same and Plus can trigger together! Unleash both in one placement.",
            "PS1版ではセイムとプラスが同時発動する！一手で両方決めろ。",
        ),
        hints: &[
            ltext(
                "中格同时贴合上下铁巨人（双同）与左右敌卡（同和加算）。",
                "中格同時貼合上下鐵巨人（雙同）與左右敵卡（同和加算）。",
                "At center (4), check both Same matches and equal edge sums.",
                "中央(4)でセイム一致とプラス同和を同時に確認しよう。",
            ),
            ltext(
                "将槽 0 落于中格（4）。",
                "將槽 0 落於中格（4）。",
                "Play slot 0 on center (4).",
                "手札0番を中央(4)へ。",
            ),
        ],
    },
    PuzzleDef {
        id: "p23_sudden_death_carryover",
        number: 23,
        difficulty: PuzzleDifficulty::Expert,
        theme_tag: "sudden_death",
        ttpos: "R109,R108,R107,R105,.,B105,R089,B094,./......... B 11:ps1:one 0 106,0 99",
        goal: PuzzleGoal::DrawOrWin,
        max_player_moves: 1,
        reference_solution: &[mv(0, 4)],
        scripted_opp_replies: &[],
        title: ltext(
            "突然死亡绝境拖平",
            "突然死亡絕境拖平",
            "Sudden Death Lifeline",
            "サドンデス起死回生",
        ),
        briefing: ltext(
            "强敌环伺无法直胜！开启 Sudden Death 时，反翻敌方核心强卡泽尔将比分扳成 5-5 拖入加赛！",
            "強敵環伺無法直勝！開啟 Sudden Death 時，反翻敵方核心強卡澤爾將比分扳成 5-5 拖入加賽！",
            "You can't win outright—flip enemy Zell to force a 5-5 Sudden Death and carry him into Round 1!",
            "直勝ちは不可能。ゼルを奪って5-5のサドンデスへ持ち込もう！",
        ),
        hints: &[
            ltext(
                "莉诺雅左右皆为 A（10），可从中心反翻左侧泽尔（右 5）。",
                "莉諾雅左右皆為 A（10），可從中心反翻左側澤爾（右 5）。",
                "Rinoa has Left=A, Right=A and flips Zell from center (4).",
                "リノアは左A・右Aで中央からゼルを返せる。",
            ),
            ltext(
                "将莉诺雅（槽 0）落于中格（4）扳成 5-5 触发突然死亡。",
                "將莉諾雅（槽 0）落於中格（4）扳成 5-5 觸發突然死亡。",
                "Play Rinoa (slot 0) on center (4).",
                "リノア(0番)を中央(4)へ。",
            ),
        ],
    },
    PuzzleDef {
        id: "p24_direct_preserve_squall",
        number: 24,
        difficulty: PuzzleDifficulty::Expert,
        theme_tag: "direct",
        ttpos: "B109,.,R006,B085,R091,R003,R089,R094,./......... B 01:ps1:dir 0 107,0 108",
        goal: PuzzleGoal::PreserveCard(109),
        max_player_moves: 1,
        reference_solution: &[mv(0, 1)],
        scripted_opp_replies: &[],
        title: ltext(
            "直夺法则：誓守斯考尔",
            "直奪法則：誓守史克爾",
            "Direct Trade: Guard Squall",
            "ダイレクト防衛：スコール死守",
        ),
        briefing: ltext(
            "Direct 规则下连 5-5 平局也会易手卡牌！对手末手赛法左 4 威胁斯考尔右 4？保住你的斯考尔！",
            "Direct 規則下連 5-5 平局也會易手卡牌！封住上格保住左上角的斯考爾！",
            "Under Direct trade, even a 5-5 draw swaps flipped cards! Block N (1) to protect Squall (#109).",
            "ダイレクトでは5-5引分けでも奪われたカードを失う！上(1)を塞いでスコールを守れ。",
        ),
        hints: &[
            ltext(
                "斯考尔右=4，若让对手强卡落于上格（1），斯考尔将被翻走！",
                "史克爾右=4，若讓對手強卡落於上格（1），史克爾將被翻走！",
                "Squall's Right=4 is exposed to N (1).",
                "スコールの右4が上(1)に晒されている。",
            ),
            ltext(
                "将伊迪雅（槽 0）落于上格（1），护住斯考尔并翻走右上敌卡。",
                "將伊迪雅（槽 0）落於上格（1），護住史克爾並翻走右上敵卡。",
                "Play Edea (slot 0) on N (1) to shield Squall and flip NE.",
                "イデア(0番)を上(1)に置いてスコールを守ろう。",
            ),
        ],
    },
    // ------------------------------------------------------------------------
    // MASTER (25 - 32): PS1 Plus U/D/L/R Trap, PS1 Basic->Combo, 3-Wave Sweep,
    //                   Lunar All-7, Multi-Move Same/Plus Setups, Grandmaster Finale
    // ------------------------------------------------------------------------
    PuzzleDef {
        id: "p25_ps1_plus_udlr_order_trap",
        number: 25,
        difficulty: PuzzleDifficulty::Master,
        theme_tag: "plus",
        ttpos: "B096,B006,R099,R091,.,R098,R088,B053,./......... B 05:ps1:one 0 24,44 0",
        goal: PuzzleGoal::Win,
        max_player_moves: 1,
        reference_solution: &[mv(0, 4)],
        scripted_opp_replies: &[],
        title: ltext(
            "PS1 秘技：Plus 方向锁避坑",
            "PS1 秘技：Plus 方向鎖避坑",
            "PS1 Quirk: Plus U/D/L/R Lock",
            "PS1秘技：プラス方向ロック回避",
        ),
        briefing: ltext(
            "PS1 原版 Plus 按 上→下→左→右 锁定首个严格最大和！铁巨人会因上下友方同和 10 锁死左右敌方和 15 而哑火，改用三面怪！",
            "PS1 原版 Plus 按 上→下→左→右 鎖定首個嚴格最大和！鐵巨人會因上下友方同和 10 鎖死左右敵方和 15 而啞火，改用三面怪！",
            "PS1 Plus locks the first strict-max sum in U,D,L,R order! Iron Giant's friendly U+D=10 locks out L+R=15—play Tri-Face instead!",
            "PS1プラスは上→下→左→右で最初の最大和を固定！鉄巨人は味方上下和10で不発になる。トライフェイスを選べ！",
        ),
        hints: &[
            ltext(
                "铁巨人（上6下6左5右5）：上10、下10先达2次锁死，导致左15右15哑火！",
                "鐵巨人（上6下6左5右5）：上10、下10先達2次鎖死，導致左15右15啞火！",
                "Iron Giant hits U=10, D=10 (allies!) first, locking out L=15, R=15!",
                "鉄巨人は味方の上10・下10が先に2回に達して左右の和15が不発になる。",
            ),
            ltext(
                "将「三面怪」（槽 0，上3下5左5右5）落于中格（4），上7下9不冲突，左右15引爆 Plus！",
                "將「三面怪」（槽 0，上3下5左5右5）落於中格（4），上7下9不衝突，左右15引爆 Plus！",
                "Play Tri-Face (slot 0) on center (4): U=7, D=9, L=15, R=15 triggers Plus!",
                "トライフェイス(0番)を中央(4)へ。上下が被らず左右15でプラス炸裂！",
            ),
        ],
    },
    PuzzleDef {
        id: "p26_ps1_basic_joins_combo",
        number: 26,
        difficulty: PuzzleDifficulty::Master,
        theme_tag: "combo",
        ttpos: ".,R024,R091,B088,.,R075,B099,R105,R000/....FI... B 83:ps1:one 0 28,0 0",
        goal: PuzzleGoal::WinByAtLeast(4),
        max_player_moves: 1,
        reference_solution: &[mv(0, 4)],
        scripted_opp_replies: &[],
        title: ltext(
            "PS1 秘技：普通捕获入 Combo",
            "PS1 秘技：普通捕獲入 Combo",
            "PS1 Quirk: Basic Enters Combo",
            "PS1秘技：通常奪取のコンボ合流",
        ),
        briefing: ltext(
            "在 PS1 原版中，与 Same 同回合发生的普通捕获也会进入 Combo 第一波！火格 +1 普捕冰格卡托布莱帕斯并连锁右下角！",
            "在 PS1 原版中，與 Same 同回合發生的普通捕獲也會進入 Combo 第一波！火格 +1 普捕冰格卡托布萊帕斯並連鎖右下角！",
            "In PS1, Basic captures on a Same turn ALSO enter Combo Wave 1! SAM08G triggers Same (N+W) and Elemental Basic (E), chaining into SE!",
            "PS1版ではセイムと同ターンの通常奪取もコンボ第1波に合流！属性通常奪取から右下へ繋げ。",
        ),
        hints: &[
            ltext(
                "SAM08G（火，上5右6左4）踩中心火格 +1：上5==5、左4==4 发动 Same；右 6+1=7 > 7-1=6 普捕右侧并入 Combo！",
                "SAM08G（火，上5右6左4）踩中心火格 +1：上5==5、左4==4 發動 Same；右 6+1=7 > 7-1=6 普捕右側並入 Combo！",
                "SAM08G on Fire (+1) triggers Same (N+W) and Basic on Ice-penalized E (7>6), which joins Combo Wave 1!",
                "SAM08Gが中央炎マスでセイム＋右の氷マス敵を通常奪取し、そのまま右下へコンボ！",
            ),
            ltext(
                "将 SAM08G（槽 0）落于中格（4）。",
                "將 SAM08G（槽 0）落於中格（4）。",
                "Play SAM08G (slot 0) on center (4).",
                "SAM08G(0番)を中央(4)へ。",
            ),
        ],
    },
    PuzzleDef {
        id: "p27_combo_three_wave_sweep",
        number: 27,
        difficulty: PuzzleDifficulty::Master,
        theme_tag: "combo",
        ttpos: ".,R085,R055,R006,R038,R074,B099,B094,./......... B 03:ps1:one 0 20,0 0",
        goal: PuzzleGoal::WinByAtLeast(6),
        max_player_moves: 1,
        reference_solution: &[mv(0, 0)],
        scripted_opp_replies: &[],
        title: ltext(
            "三波 BFS 连锁大清盘",
            "三波 BFS 連鎖大清盤",
            "Three-Wave BFS Sweep",
            "3波BFSコンボ大逆転",
        ),
        briefing: ltext(
            "从左上角点燃火种：Same(1,3) → 波1(2) → 波2(5) → 波3(4)，横跨三波次轰出 9-1 史诗清盘！",
            "從左上角點燃火種：Same(1,3) → 波1(2) → 波2(5) → 波3(4)，橫跨三波次轟出 9-1 史詩清盤！",
            "Ignite a 3-wave BFS Combo from NW (0): Same(1,3) -> W1(2) -> W2(5) -> W3(4) for a 9-1 sweep!",
            "左上(0)からセイム→第1波(2)→第2波(5)→第3波(4)の3波コンボで9-1圧勝を決めろ！",
        ),
        hints: &[
            ltext(
                "左上角（0）落水母怪（右2下1）同时匹配塞壬与盖斯帕，顺时针连锁横扫中格！",
                "左上角（0）落水母怪（右2下1）同時匹配賽蓮與蓋斯帕，順時針連鎖橫掃中格！",
                "Jelleye in NW (0) matches Siren (2) and Gesper (1), sparking a 3-wave clockwise chain!",
                "ジェリーアイで左上から時計回りに3波コンボを起動しよう。",
            ),
            ltext(
                "将水母怪（槽 0）落于左上角（0）。",
                "將水母怪（槽 0）落於左上角（0）。",
                "Play Jelleye (slot 0) in NW (0).",
                "ジェリーアイ(0番)を左上(0)へ。",
            ),
        ],
    },
    PuzzleDef {
        id: "p28_lunar_all_seven_rules",
        number: 28,
        difficulty: PuzzleDifficulty::Master,
        theme_tag: "lunar",
        ttpos: "R003,R086,.,B088,B084,R091,B096,R105,./..F.F.... B df:ps1:one 0 107,0 0",
        goal: PuzzleGoal::WinByAtLeast(4),
        max_player_moves: 1,
        reference_solution: &[mv(0, 2)],
        scripted_opp_replies: &[],
        title: ltext(
            "月球基地：全七规则终试",
            "月球基地：全七規則終試",
            "Lunar Base: All 7 Rules",
            "ルナベース全7ルール試練",
        ),
        briefing: ltext(
            "全 7 项规则齐聚月球基地（0xDF）！哪怕右上是火格（-1），伊迪雅的双 A 同壁依然无视元素引爆连锁！",
            "全 7 項規則齊聚月球基地（0xDF）！哪怕右上是火格（-1），伊迪雅的雙 A 同壁依然無視元素引爆連鎖！",
            "All 7 Lunar rules active (0xDF)! Even on a Fire tile (-1), Edea's raw double-A Same Wall ignores Elemental and chains!",
            "全7ルール発動のルナベース！右上炎マス(-1)でもイデアの壁A同壁は属性無視でコンボ炸裂！",
        ),
        hints: &[
            ltext(
                "Same Wall 严格读取原始数值 A，不受火格 -1 影响！",
                "Same Wall 嚴格讀取原始數值 A，不受火格 -1 影響！",
                "Same Wall ignores the Fire tile's -1 penalty on Edea!",
                "セイムウォールは炎マスの-1補正を完全に無視する！",
            ),
            ltext(
                "将伊迪雅（槽 0）落于右上角（2）。",
                "將伊迪雅（槽 0）落於右上角（2）。",
                "Play Edea (slot 0) in NE (2).",
                "イデア(0番)を右上(2)へ。",
            ),
        ],
    },
    PuzzleDef {
        id: "p29_two_move_same_setup",
        number: 29,
        difficulty: PuzzleDifficulty::Master,
        theme_tag: "same",
        ttpos: "B096,.,B091,R088,.,R085,B099,R105,./......... B 03:ps1:one 0 7,5 0,1",
        goal: PuzzleGoal::Win,
        max_player_moves: 2,
        reference_solution: &[mv(0, 1), mv(0, 4)],
        scripted_opp_replies: &[mv(0, 8)],
        title: ltext(
            "两手布阵：先铺友方锚点",
            "兩手佈陣：先鋪友方錨點",
            "Two-Move Same Setup",
            "2手詰め：味方アンカー構築",
        ),
        briefing: ltext(
            "第一手先在上格（1）埋下下边为 2 的友方锚点，第二手再落「盖拉」于中格（4）发动友方 Same 逆转！",
            "第一手先在上格（1）埋下下邊為 2 的友方錨點，第二手再落「蓋拉」於中格（4）發動友方 Same 逆轉！",
            "Move 1 plants Fastitocalon-F (Down=2) on N (1); Move 2 drops Gayla on center (4) for ally-assisted Same!",
            "1手目で上(1)に下2の味方アンカーを置き、2手目ゲイラを中央(4)へ置いてセイム逆転！",
        ),
        hints: &[
            ltext(
                "第一手把 0 号手牌「伪福卡洛」（下 2）放到上格（1），别急着抢中格。",
                "第一手把 0 號手牌「偽福卡洛」（下 2）放到上格（1），別急著搶中格。",
                "Move 1: place Fastitocalon-F (slot 0) on N (1) as an anchor.",
                "1手目：フォカロルフェイク(0番)を上(1)に仕込もう。",
            ),
            ltext(
                "第二手将盖拉（剩余槽 0）落于中格（4）触发 Same。",
                "第二手將蓋拉（剩餘槽 0）落於中格（4）觸發 Same。",
                "Move 2: play Gayla (slot 0) on center (4).",
                "2手目：ゲイラ(0番)を中央(4)へ。",
            ),
        ],
    },
    PuzzleDef {
        id: "p30_two_move_plus_setup",
        number: 30,
        difficulty: PuzzleDifficulty::Master,
        theme_tag: "plus",
        ttpos: "B096,.,B091,R089,.,R098,R003,B094,./......... B 05:ps1:one 0 36,3 0,1",
        goal: PuzzleGoal::WinByAtLeast(4),
        max_player_moves: 2,
        reference_solution: &[mv(0, 1), mv(0, 4)],
        scripted_opp_replies: &[mv(0, 8)],
        title: ltext(
            "两手布阵：精确加算伏笔",
            "兩手佈陣：精確加算伏筆",
            "Two-Move Plus Setup",
            "2手詰め：プラス布石",
        ),
        briefing: ltext(
            "先手在上格（1）放爆弹（下 6）铺垫，终手落赤蝠（上 6 左 2）于中格（4）引爆 Plus + Combo 7-3 翻盘！",
            "先手在上格（1）放爆彈（下 6）鋪墊，終手落赤蝠（上 6 左 2）於中格（4）引爆 Plus + Combo 7-3 翻盤！",
            "Plant Bomb (Down=6) on N (1) first, then detonate center (4) with Red Bat for Plus (sum=12) + Combo!",
            "1手目で上(1)にボム(下6)を仕込み、2手目のレッドマウスで和12プラス＆コンボ逆転！",
        ),
        hints: &[
            ltext(
                "第一手将爆弹（槽 0）落上格（1）准备下 6 锚点。",
                "第一手將爆彈（槽 0）落上格（1）準備下 6 錨點。",
                "Move 1: place Bomb (slot 0) on N (1).",
                "1手目：ボム(0番)を上(1)へ置こう。",
            ),
            ltext(
                "第二手将赤蝠（剩余槽 0）落中格（4）引爆 Plus 与连锁。",
                "第二手將赤蝠（剩餘槽 0）落中格（4）引爆 Plus 與連鎖。",
                "Move 2: place Red Bat (slot 0) on center (4).",
                "2手目：レッドマウス(0番)を中央(4)へ。",
            ),
        ],
    },
    PuzzleDef {
        id: "p31_direct_steal_and_guard",
        number: 31,
        difficulty: PuzzleDifficulty::Master,
        theme_tag: "direct",
        ttpos: "R096,R096,B107,R088,.,.,B099,R094,R089/......... B 03:ps1:dir 0 15,0 11",
        goal: PuzzleGoal::PreserveCard(107),
        max_player_moves: 1,
        reference_solution: &[mv(0, 5)],
        scripted_opp_replies: &[],
        title: ltext(
            "直夺攻守：护伊迪雅偷迪亚波罗斯",
            "直奪攻守：護伊迪雅偷迪亞波羅斯",
            "Direct: Guard Edea & Steal",
            "ダイレクト攻防：イデア死守",
        ),
        briefing: ltext(
            "Direct 规则下，对手末手「食人草」（上 7）虎视眈眈右侧格（5）！抢占（5）护住伊迪雅（#107）并用 Same 偷走迪亚波罗斯！",
            "Direct 規則下，對手末手「食人草」（上 7）虎視眈眈右側格（5）！搶佔（5）護住伊迪雅（#107）並用 Same 偷走迪亞波羅斯！",
            "Under Direct trade, Grat (Up=7) threatens Edea (#107) from E (5)! Occupy E (5) to shield Edea and Same-steal Diablos!",
            "ダイレクト戦！相手のグラット(上7)から右(5)を塞いでイデア(#107)を守り、セイムでディアボロスを奪え！",
        ),
        hints: &[
            ltext(
                "右侧格（5）上方是友方伊迪雅（下 3），下方是敌方迪亚波罗斯（上 5）。",
                "右側格（5）上方是友方伊迪雅（下 3），下方是敵方迪亞波羅斯（上 5）。",
                "E (5) touches ally Edea (Down=3) and enemy Diablos (Up=5).",
                "右(5)は上の味方イデア(下3)と下の敵ディアボロス(上5)に隣接。",
            ),
            ltext(
                "将「假面妖」（槽 0，上 3 下 5）落于右侧格（5），护伊迪雅并发动 Same！",
                "將「假面妖」（槽 0，上 3 下 5）落於右側格（5），護伊迪雅並發動 Same！",
                "Play Belhelmel (slot 0, Up=3, Down=5) on E (5) to trigger Same and shield Edea!",
                "ベルヘルメルヘル(0番)を右(5)へ置いてセイム発動＆イデア死守！",
            ),
        ],
    },
    PuzzleDef {
        id: "p32_grandmaster_final_exam",
        number: 32,
        difficulty: PuzzleDifficulty::Master,
        theme_tag: "combo",
        ttpos: "R003,R086,.,R089,.,R085,B099,B094,./....F.... B c7:ps1:one 0 107,95 0,1",
        goal: PuzzleGoal::WinByAtLeast(6),
        max_player_moves: 2,
        reference_solution: &[mv(0, 2), mv(0, 4)],
        scripted_opp_replies: &[mv(0, 8)],
        title: ltext(
            "幻卡宗师毕业终考",
            "幻卡宗師畢業終考",
            "Grandmaster Final Exam",
            "グランドマスター卒業試験",
        ),
        briefing: ltext(
            "Open + Same + Plus + Same Wall + Elemental 全开的两手残局！先双 A 同壁破右上，再火格 11 压 A 轰出 8-2！",
            "Open + Same + Plus + Same Wall + Elemental 全開的兩手殘局！先雙 A 同壁破右上，再火格 11 壓 A 轟出 8-2！",
            "Open + Same + Plus + Same Wall + Elemental in a 2-move finale: double-A Same Wall in NE, then Fire-boosted 11>A at center for 8-2!",
            "全主要ルール発動の2手最終試験！右上でダブルA同壁コンボ、続いて中央炎マス11>Aで8-2圧勝せよ！",
        ),
        hints: &[
            ltext(
                "第一手将伊迪雅（槽 0）落于右上角（2）引爆双 A 同壁与连锁。",
                "第一手將伊迪雅（槽 0）落於右上角（2）引爆雙 A 同壁與連鎖。",
                "Move 1: play Edea (slot 0) in NE corner (2) for double-A Same Wall + Combo.",
                "1手目：イデア(0番)を右上(2)へ。",
            ),
            ltext(
                "第二手将火属性凤凰（剩余槽 0）落于中心火格（4），左 11>A 终结全盘！",
                "第二手將火屬性鳳凰（剩餘槽 0）落於中心火格（4），左 11>A 終結全盤！",
                "Move 2: play Fire Phoenix (slot 0) on center Fire tile (4) so 11 beats Diablos's A!",
                "2手目：フェニックス(0番)を中央の炎マス(4)へ！",
            ),
        ],
    },
];
