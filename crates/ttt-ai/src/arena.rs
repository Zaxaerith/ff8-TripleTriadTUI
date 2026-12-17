// SPDX-License-Identifier: GPL-3.0-only
//! Engine arena: deterministic builtin-vs-builtin, builtin-vs-external and
//! external-vs-external TTI v1 match batches.
//!
//! The arena is intentionally headless and TUI-free. Every decision is taken from a
//! [`BotView`], so external engines receive a masked TTPos (`?` for hidden cards) whenever
//! Open rules are disabled. This module never observes hidden cards directly.

use std::fmt;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use ttt_core::{
    BotView, CardCatalog, CardId, MatchConfig, MatchOutcome, MatchPhase, MatchState, Mulberry32,
    Owner, RuleFlags, RuleProfile, TradeRule,
};

use crate::tti::parse_move;
use crate::{AiDifficulty, SearchConfig, choose_move};

/// Schema version for JSON arena reports.
pub const ARENA_SCHEMA_VERSION: u32 = 1;

/// Slack added to the requested `movetime` before an external engine is declared timed out.
pub const EXTERNAL_TIMEOUT_GRACE_MS: u64 = 2_000;
/// Slack for the initial `tti`/`isready` handshake.
pub const EXTERNAL_HANDSHAKE_GRACE_MS: u64 = 5_000;

const ELO_SCALE: f64 = 400.0;
const MIN_SCORE_RATE: f64 = 0.0005;

/// One side of an arena match.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArenaParticipant {
    /// A built-in AI difficulty.
    Builtin(AiDifficulty),
    /// An external TTI v1 engine process. `command` is a command line, optionally quoted.
    ExternalTti {
        /// Executable plus arguments, e.g. `python tools/sample_tti_bot.py`.
        command: String,
        /// Per-move time budget passed to the engine via `go movetime`.
        movetime_ms: u64,
    },
}

impl fmt::Display for ArenaParticipant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Builtin(difficulty) => f.write_str(difficulty.code()),
            Self::ExternalTti {
                command,
                movetime_ms,
            } => write!(f, "external({command} @ {movetime_ms}ms)"),
        }
    }
}

/// Arena batch configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArenaConfig {
    /// Total number of games to play (must be >= 1).
    pub games: u32,
    /// Base random seed; every deck, element layout and coin toss is derived from it.
    pub seed: u32,
    /// Rule bits applied to every match.
    pub rules: RuleFlags,
    /// Rule profile applied to every match.
    pub profile: RuleProfile,
    /// Trade rule applied to every match.
    pub trade_rule: TradeRule,
    /// Mirror every pair of games: swap participant sides, decks and first mover.
    pub mirror_sides: bool,
    /// Inclusive card-level range used to build both decks (`1..=10`).
    pub level_range: (u8, u8),
}

impl Default for ArenaConfig {
    fn default() -> Self {
        Self {
            games: 10,
            seed: 1,
            rules: RuleFlags::from_bits(RuleFlags::OPEN),
            profile: RuleProfile::Ps1Canonical,
            trade_rule: TradeRule::One,
            mirror_sides: true,
            level_range: (1, 10),
        }
    }
}

/// JSON-serializable arena result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ArenaReport {
    pub schema_version: u32,
    pub participant_a: ArenaParticipant,
    pub participant_b: ArenaParticipant,
    pub games: u32,
    pub completed_games: u32,
    pub seed: u32,
    pub rules_hex: u8,
    pub profile: RuleProfile,
    pub trade_rule: TradeRule,
    pub mirror_sides: bool,
    pub level_range: (u8, u8),
    pub wins_a: u32,
    pub draws: u32,
    pub wins_b: u32,
    pub forfeits_a: u32,
    pub forfeits_b: u32,
    pub timeouts_a: u32,
    pub timeouts_b: u32,
    pub illegal_moves_a: u32,
    pub illegal_moves_b: u32,
    /// `(wins + 0.5 * draws) / games` from participant A's perspective.
    pub score_rate_a: f32,
    /// Mean final net card difference from participant A's perspective.
    pub avg_net_score_diff: f32,
    /// Mean wall-clock latency of A's move requests, in milliseconds.
    pub avg_move_ms_a: f32,
    /// Mean wall-clock latency of B's move requests, in milliseconds.
    pub avg_move_ms_b: f32,
    /// Mean wall-clock game duration, in milliseconds.
    pub avg_game_ms: f32,
    /// Estimated Elo difference (A minus B) from the score rate.
    pub elo_diff: f32,
    /// 95% Wilson confidence interval for `elo_diff` (low, high).
    pub elo_ci95: [f32; 2],
}

/// Errors that prevent an arena batch from starting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArenaError {
    InvalidConfig(String),
    InvalidCommand(String),
    SpawnFailed(String),
    HandshakeFailed(String),
}

impl fmt::Display for ArenaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidConfig(msg) => write!(f, "invalid arena config: {msg}"),
            Self::InvalidCommand(msg) => write!(f, "invalid external command: {msg}"),
            Self::SpawnFailed(msg) => write!(f, "failed to spawn external engine: {msg}"),
            Self::HandshakeFailed(msg) => write!(f, "external engine handshake failed: {msg}"),
        }
    }
}

impl std::error::Error for ArenaError {}

/// Split a command line into program and arguments, honoring single and double quotes.
pub fn split_command_line(input: &str) -> Result<Vec<String>, ArenaError> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut has_token = false;

    for ch in input.chars() {
        match quote {
            Some(q) if ch == q => quote = None,
            Some(_) => {
                current.push(ch);
                has_token = true;
            }
            None if ch == '"' || ch == '\'' => {
                quote = Some(ch);
                has_token = true;
            }
            None if ch.is_whitespace() => {
                if has_token {
                    parts.push(std::mem::take(&mut current));
                    has_token = false;
                }
            }
            None => {
                current.push(ch);
                has_token = true;
            }
        }
    }

    if quote.is_some() {
        return Err(ArenaError::InvalidCommand(
            "unterminated quoted argument".to_string(),
        ));
    }
    if has_token {
        parts.push(current);
    }
    if parts.is_empty() {
        return Err(ArenaError::InvalidCommand("empty command".to_string()));
    }
    Ok(parts)
}

/// Convert a score rate into an Elo difference (`A - B`).
///
/// `p` is clamped to `0.0005..=0.9995` so an undefeated/double-undefeated batch still yields a
/// finite estimate.
pub fn estimate_elo_diff(score_rate: f64) -> f64 {
    let p = score_rate.clamp(MIN_SCORE_RATE, 1.0 - MIN_SCORE_RATE);
    ELO_SCALE * (p / (1.0 - p)).log10()
}

/// 95% Wilson confidence interval for the Elo difference implied by a W/D/L record.
pub fn elo_confidence_interval(wins: u32, draws: u32, losses: u32) -> (f64, f64) {
    let n = f64::from(wins) + f64::from(draws) + f64::from(losses);
    if n <= 0.0 {
        return (0.0, 0.0);
    }
    let p = (f64::from(wins) + 0.5 * f64::from(draws)) / n;
    let z = 1.959_963_984_540_054_f64;
    let den = 1.0 + (z * z) / n;
    let center = (p + (z * z) / (2.0 * n)) / den;
    let half = z * ((p * (1.0 - p)) / n + (z * z) / (4.0 * n * n)).sqrt() / den;
    let low = (center - half).clamp(MIN_SCORE_RATE, 1.0 - MIN_SCORE_RATE);
    let high = (center + half).clamp(MIN_SCORE_RATE, 1.0 - MIN_SCORE_RATE);
    (estimate_elo_diff(low), estimate_elo_diff(high))
}

/// Run one arena batch.
pub fn run_arena(
    catalog: &CardCatalog,
    config: &ArenaConfig,
    participant_a: &ArenaParticipant,
    participant_b: &ArenaParticipant,
) -> Result<ArenaReport, ArenaError> {
    validate_config(catalog, config)?;

    let mut engine_a = PlayerEngine::from_participant(participant_a)?;
    let mut engine_b = PlayerEngine::from_participant(participant_b)?;

    let pool: Vec<CardId> = catalog
        .cards
        .iter()
        .filter(|card| card.level >= config.level_range.0 && card.level <= config.level_range.1)
        .map(|card| card.id)
        .collect();

    let mut wins_a = 0u32;
    let mut draws = 0u32;
    let mut wins_b = 0u32;
    let mut forfeits_a = 0u32;
    let mut forfeits_b = 0u32;
    let mut timeouts_a = 0u32;
    let mut timeouts_b = 0u32;
    let mut illegal_moves_a = 0u32;
    let mut illegal_moves_b = 0u32;
    let mut completed_games = 0u32;
    let mut sum_score_diff = 0i64;
    let mut total_us_a = 0u64;
    let mut total_us_b = 0u64;
    let mut move_requests_a = 0u64;
    let mut move_requests_b = 0u64;
    let mut total_game_us = 0u64;

    for game_index in 0..config.games {
        let pair_index = game_index / 2;
        let (deck_0, deck_1) = deal_pair(&pool, config.seed, pair_index);

        let a_is_player = !(config.mirror_sides && !game_index.is_multiple_of(2));
        let (a_deck, b_deck) = if a_is_player {
            (deck_0, deck_1)
        } else {
            (deck_1, deck_0)
        };
        let (player_hand, opponent_hand) = if a_is_player {
            (a_deck, b_deck)
        } else {
            (b_deck, a_deck)
        };

        let first_turn = if config.mirror_sides {
            Some(if pair_index.is_multiple_of(2) {
                Owner::Player
            } else {
                Owner::Opponent
            })
        } else {
            None
        };

        let game_seed = config
            .seed
            .wrapping_add(game_index.wrapping_mul(0x9E37_79B9))
            .wrapping_add(0x51ED_270B);

        let match_config = MatchConfig {
            seed: game_seed,
            rules: config.rules,
            profile: config.profile,
            trade_rule: config.trade_rule,
            first_turn,
            max_sudden_death_rounds: Some(8),
            ..MatchConfig::default()
        };

        let mut state = MatchState::new(match_config, player_hand, opponent_hand)
            .expect("arena dealt two distinct five-card hands");

        let game_start = Instant::now();
        let mut forfeit_by: Option<Owner> = None;

        while matches!(state.phase(), MatchPhase::InProgress) {
            let side = state.turn();
            let view = state.to_bot_view(side);
            let legal = view.legal_moves();
            if legal.is_empty() {
                // Defensive: an in-progress state must always offer a move.
                forfeit_by = Some(side);
                break;
            }

            let a_turn = (side == Owner::Player) == a_is_player;
            let move_seed = game_seed
                ^ (u32::from(state.ply()).wrapping_mul(0x85EB_CA6B))
                ^ if side == Owner::Player {
                    0x1111_1111
                } else {
                    0x2222_2222
                };

            let (request, elapsed_us) = if a_turn {
                move_requests_a += 1;
                engine_a.request(&view, catalog, move_seed)
            } else {
                move_requests_b += 1;
                engine_b.request(&view, catalog, move_seed)
            };
            if a_turn {
                total_us_a += elapsed_us;
            } else {
                total_us_b += elapsed_us;
            }

            match request {
                Ok(action) => {
                    if !legal.contains(&action) {
                        if a_turn {
                            illegal_moves_a += 1;
                        } else {
                            illegal_moves_b += 1;
                        }
                        forfeit_by = Some(side);
                        break;
                    }
                    if state.apply_move(action, catalog).is_err() {
                        if a_turn {
                            illegal_moves_a += 1;
                        } else {
                            illegal_moves_b += 1;
                        }
                        forfeit_by = Some(side);
                        break;
                    }
                }
                Err(EngineRequestError::Timeout) => {
                    if a_turn {
                        timeouts_a += 1;
                    } else {
                        timeouts_b += 1;
                    }
                    forfeit_by = Some(side);
                    break;
                }
                Err(EngineRequestError::Illegal) => {
                    if a_turn {
                        illegal_moves_a += 1;
                    } else {
                        illegal_moves_b += 1;
                    }
                    forfeit_by = Some(side);
                    break;
                }
            }

            if matches!(state.phase(), MatchPhase::SuddenDeathPending { .. })
                && state.advance_sudden_death().is_err()
            {
                forfeit_by = Some(state.turn());
                break;
            }
        }

        total_game_us += game_start.elapsed().as_micros() as u64;

        let score_a = if a_is_player {
            state.score(Owner::Player)
        } else {
            state.score(Owner::Opponent)
        };
        let score_b = if a_is_player {
            state.score(Owner::Opponent)
        } else {
            state.score(Owner::Player)
        };
        sum_score_diff += i64::from(score_a) - i64::from(score_b);

        if let Some(side) = forfeit_by {
            let a_forfeited = (side == Owner::Player) == a_is_player;
            if a_forfeited {
                forfeits_a += 1;
                wins_b += 1;
            } else {
                forfeits_b += 1;
                wins_a += 1;
            }
        } else {
            completed_games += 1;
            match state.match_outcome() {
                Some(MatchOutcome::Draw) | None => draws += 1,
                Some(MatchOutcome::Win(owner)) => {
                    if (owner == Owner::Player) == a_is_player {
                        wins_a += 1;
                    } else {
                        wins_b += 1;
                    }
                }
            }
        }
    }

    let games = config.games;
    let games_f = f64::from(games);
    let score_rate = (f64::from(wins_a) + 0.5 * f64::from(draws)) / games_f;
    let (elo_low, elo_high) = elo_confidence_interval(wins_a, draws, wins_b);

    Ok(ArenaReport {
        schema_version: ARENA_SCHEMA_VERSION,
        participant_a: participant_a.clone(),
        participant_b: participant_b.clone(),
        games,
        completed_games,
        seed: config.seed,
        rules_hex: config.rules.0,
        profile: config.profile,
        trade_rule: config.trade_rule,
        mirror_sides: config.mirror_sides,
        level_range: config.level_range,
        wins_a,
        draws,
        wins_b,
        forfeits_a,
        forfeits_b,
        timeouts_a,
        timeouts_b,
        illegal_moves_a,
        illegal_moves_b,
        score_rate_a: round3(score_rate as f32),
        avg_net_score_diff: round3((sum_score_diff as f64 / games_f) as f32),
        avg_move_ms_a: avg_ms(total_us_a, move_requests_a),
        avg_move_ms_b: avg_ms(total_us_b, move_requests_b),
        avg_game_ms: avg_ms(total_game_us, u64::from(games)),
        elo_diff: round3(estimate_elo_diff(score_rate) as f32),
        elo_ci95: [round3(elo_low as f32), round3(elo_high as f32)],
    })
}

fn validate_config(catalog: &CardCatalog, config: &ArenaConfig) -> Result<(), ArenaError> {
    if config.games == 0 {
        return Err(ArenaError::InvalidConfig(
            "games must be at least 1".to_string(),
        ));
    }
    let (min_level, max_level) = config.level_range;
    if !(1..=10).contains(&min_level) || !(1..=10).contains(&max_level) {
        return Err(ArenaError::InvalidConfig(format!(
            "level_range {min_level}..={max_level} must lie within 1..=10"
        )));
    }
    if min_level > max_level {
        return Err(ArenaError::InvalidConfig(format!(
            "level_range minimum {min_level} exceeds maximum {max_level}"
        )));
    }
    let pool_size = catalog
        .cards
        .iter()
        .filter(|card| card.level >= min_level && card.level <= max_level)
        .count();
    if pool_size < 10 {
        return Err(ArenaError::InvalidConfig(format!(
            "level_range {min_level}..={max_level} yields only {pool_size} cards; at least 10 are required to deal both hands"
        )));
    }
    Ok(())
}

fn deal_pair(pool: &[CardId], seed: u32, pair_index: u32) -> ([CardId; 5], [CardId; 5]) {
    let mut deck = pool.to_vec();
    let mut rng = Mulberry32::new(seed ^ pair_index.wrapping_mul(0x9E37_79B9));
    rng.shuffle(&mut deck);

    let mut first = [0u8; 5];
    let mut second = [0u8; 5];
    first.copy_from_slice(&deck[0..5]);
    second.copy_from_slice(&deck[5..10]);
    (first, second)
}

fn avg_ms(total_us: u64, count: u64) -> f32 {
    if count == 0 {
        0.0
    } else {
        round3((total_us as f64 / count as f64 / 1000.0) as f32)
    }
}

fn round3(value: f32) -> f32 {
    (value * 1000.0).round() / 1000.0
}

enum EngineRequestError {
    Timeout,
    Illegal,
}

enum PlayerEngine {
    Builtin(AiDifficulty),
    External(ExternalEngine),
}

impl PlayerEngine {
    fn from_participant(participant: &ArenaParticipant) -> Result<Self, ArenaError> {
        match participant {
            ArenaParticipant::Builtin(difficulty) => Ok(Self::Builtin(*difficulty)),
            ArenaParticipant::ExternalTti {
                command,
                movetime_ms,
            } => ExternalEngine::new(command, *movetime_ms).map(Self::External),
        }
    }

    fn request(
        &mut self,
        view: &BotView,
        catalog: &CardCatalog,
        seed: u32,
    ) -> (Result<ttt_core::MoveAction, EngineRequestError>, u64) {
        match self {
            Self::Builtin(difficulty) => {
                let config = SearchConfig::for_difficulty(*difficulty, seed);
                let started = Instant::now();
                let result = choose_move(view, catalog, &config);
                let elapsed_us = started.elapsed().as_micros() as u64;
                match result.best_move {
                    Some(action) => (Ok(action), elapsed_us),
                    None => (Err(EngineRequestError::Illegal), elapsed_us),
                }
            }
            Self::External(engine) => engine.request_move(&view.to_ttpos().to_string()),
        }
    }
}

/// A live external TTI v1 engine process, with a dedicated stdout reader thread.
struct ExternalEngine {
    command: String,
    movetime_ms: u64,
    alive: bool,
    child: Option<Child>,
    stdin: Option<ChildStdin>,
    rx: Option<Receiver<String>>,
}

impl ExternalEngine {
    fn new(command: &str, movetime_ms: u64) -> Result<Self, ArenaError> {
        let mut engine = Self {
            command: command.to_string(),
            movetime_ms,
            alive: false,
            child: None,
            stdin: None,
            rx: None,
        };
        engine.launch()?;
        Ok(engine)
    }

    fn launch(&mut self) -> Result<(), ArenaError> {
        self.shutdown();

        let parts = split_command_line(&self.command)?;
        let program = &parts[0];
        let mut command = Command::new(program);
        command
            .args(&parts[1..])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());

        let mut child = command
            .spawn()
            .map_err(|err| ArenaError::SpawnFailed(format!("{program}: {err}")))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| ArenaError::SpawnFailed("child stdin was not piped".to_string()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| ArenaError::SpawnFailed("child stdout was not piped".to_string()))?;

        let (tx, rx) = mpsc::channel::<String>();
        thread::spawn(move || {
            let reader = BufReader::new(stdout);
            for line in reader.lines() {
                match line {
                    Ok(line) => {
                        if tx.send(line).is_err() {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
        });

        self.child = Some(child);
        self.stdin = Some(stdin);
        self.rx = Some(rx);
        self.alive = true;

        let hs_timeout =
            Duration::from_millis(self.movetime_ms.saturating_add(EXTERNAL_HANDSHAKE_GRACE_MS));
        let handshake = (|| -> Result<(), String> {
            self.send_line("tti")?;
            self.wait_line(hs_timeout, |line| line.trim() == "ttiok")?;
            self.send_line("isready")?;
            self.wait_line(hs_timeout, |line| line.trim() == "readyok")?;
            Ok(())
        })();
        if let Err(message) = handshake {
            self.shutdown();
            return Err(ArenaError::HandshakeFailed(format!(
                "{}: {message}",
                self.command
            )));
        }
        Ok(())
    }

    fn request_move(
        &mut self,
        ttpos: &str,
    ) -> (Result<ttt_core::MoveAction, EngineRequestError>, u64) {
        if !self.alive && self.launch().is_err() {
            return (Err(EngineRequestError::Illegal), 0);
        }

        let started = Instant::now();
        if self.send_line(&format!("position ttpos {ttpos}")).is_err() {
            self.shutdown();
            return (
                Err(EngineRequestError::Illegal),
                started.elapsed().as_micros() as u64,
            );
        }
        if self
            .send_line(&format!("go movetime {}", self.movetime_ms))
            .is_err()
        {
            self.shutdown();
            return (
                Err(EngineRequestError::Illegal),
                started.elapsed().as_micros() as u64,
            );
        }

        let wait_timeout =
            Duration::from_millis(self.movetime_ms.saturating_add(EXTERNAL_TIMEOUT_GRACE_MS));
        let outcome = {
            let Some(rx) = self.rx.as_ref() else {
                return (
                    Err(EngineRequestError::Illegal),
                    started.elapsed().as_micros() as u64,
                );
            };
            let deadline = Instant::now() + wait_timeout;
            loop {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    break WaitOutcome::Timeout;
                }
                match rx.recv_timeout(remaining) {
                    Ok(line) => {
                        if let Some(parsed) = parse_bestmove_line(&line) {
                            break WaitOutcome::BestMove(parsed);
                        }
                    }
                    Err(RecvTimeoutError::Timeout) => break WaitOutcome::Timeout,
                    Err(RecvTimeoutError::Disconnected) => break WaitOutcome::Disconnected,
                }
            }
        };

        let elapsed_us = started.elapsed().as_micros() as u64;
        match outcome {
            WaitOutcome::BestMove(Ok(action)) => (Ok(action), elapsed_us),
            WaitOutcome::BestMove(Err(_)) => (Err(EngineRequestError::Illegal), elapsed_us),
            WaitOutcome::Timeout => {
                self.shutdown();
                (Err(EngineRequestError::Timeout), elapsed_us)
            }
            WaitOutcome::Disconnected => {
                self.shutdown();
                (Err(EngineRequestError::Illegal), elapsed_us)
            }
        }
    }

    fn send_line(&mut self, line: &str) -> Result<(), String> {
        let Some(stdin) = self.stdin.as_mut() else {
            return Err("external engine stdin is closed".to_string());
        };
        writeln!(stdin, "{line}").map_err(|err| format!("write failed: {err}"))?;
        stdin.flush().map_err(|err| format!("flush failed: {err}"))
    }

    fn wait_line(
        &self,
        timeout: Duration,
        predicate: impl Fn(&str) -> bool,
    ) -> Result<String, String> {
        let Some(rx) = self.rx.as_ref() else {
            return Err("external engine stdout channel is gone".to_string());
        };
        let deadline = Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(format!("timed out after {}ms", timeout.as_millis()));
            }
            match rx.recv_timeout(remaining) {
                Ok(line) => {
                    if predicate(&line) {
                        return Ok(line);
                    }
                }
                Err(RecvTimeoutError::Timeout) => {
                    return Err(format!("timed out after {}ms", timeout.as_millis()));
                }
                Err(RecvTimeoutError::Disconnected) => {
                    return Err("engine closed stdout".to_string());
                }
            }
        }
    }

    fn shutdown(&mut self) {
        if let Some(stdin) = self.stdin.as_mut() {
            let _ = writeln!(stdin, "quit");
            let _ = stdin.flush();
        }
        self.stdin = None;
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Some(rx) = self.rx.take() {
            while rx.try_recv().is_ok() {}
        }
        self.alive = false;
    }
}

impl Drop for ExternalEngine {
    fn drop(&mut self) {
        self.shutdown();
    }
}

enum WaitOutcome {
    BestMove(Result<ttt_core::MoveAction, String>),
    Timeout,
    Disconnected,
}

fn parse_bestmove_line(line: &str) -> Option<Result<ttt_core::MoveAction, String>> {
    let trimmed = line.trim();
    let rest = trimmed.strip_prefix("bestmove")?;
    if !rest.is_empty() && !rest.chars().next().is_some_and(char::is_whitespace) {
        return None;
    }
    let token = rest.split_whitespace().next().unwrap_or("");
    if token.is_empty() {
        return Some(Err("bestmove line has no move token".to_string()));
    }
    if token == "none" {
        return Some(Err("bestmove none while a legal move exists".to_string()));
    }
    Some(parse_move(token).map_err(|err| format!("invalid bestmove {token:?}: {err}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_command_line_handles_quotes_and_spaces() {
        assert_eq!(
            split_command_line("python tools/sample_tti_bot.py").unwrap(),
            vec!["python".to_string(), "tools/sample_tti_bot.py".to_string()]
        );
        assert_eq!(
            split_command_line("\"C:\\Program Files\\ttt-engine.exe\" --flag").unwrap(),
            vec![
                "C:\\Program Files\\ttt-engine.exe".to_string(),
                "--flag".to_string()
            ]
        );
        assert!(split_command_line("\"unterminated").is_err());
        assert!(split_command_line("   ").is_err());
    }

    #[test]
    fn elo_estimate_and_interval_are_finite() {
        assert!((estimate_elo_diff(0.5) - 0.0).abs() < 1e-9);
        assert!(estimate_elo_diff(0.75) > 0.0);
        assert!(estimate_elo_diff(0.25) < 0.0);

        let (low, high) = elo_confidence_interval(10, 0, 0);
        assert!(low.is_finite() && high.is_finite());
        assert!(low <= high);
        let (equal_low, equal_high) = elo_confidence_interval(5, 0, 5);
        assert!(equal_low < 0.0 && equal_high > 0.0);
    }

    #[test]
    fn bestmove_line_is_parsed_and_malformed_is_rejected() {
        let action = parse_bestmove_line("bestmove 3@4")
            .expect("bestmove present")
            .expect("valid move");
        assert_eq!(action.hand_slot, 3);
        assert_eq!(action.cell, 4);
        assert!(parse_bestmove_line("info depth 2").is_none());
        assert!(parse_bestmove_line("bestmove none").is_some());
        assert!(
            parse_bestmove_line("bestmove banana")
                .expect("bestmove present")
                .is_err()
        );
    }
}
