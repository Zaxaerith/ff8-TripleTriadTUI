// SPDX-License-Identifier: GPL-3.0-only
//! Standalone zero-TUI Triple Triad engine binary (`ttt-engine`).
//!
//! Modes:
//! - No arguments or `tti`: TTI v1 line protocol over stdio (100% backward compatible).
//! - `solve` / `analyze` / `legal` / `coach` / `arena` / `meta-stats`: direct CLI research & endgame
//!   workbench commands with optional `--json` machine-readable output.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::{self, BufRead, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;

use serde::Serialize;
use ttt_ai::arena::{ArenaConfig, ArenaParticipant, run_arena};
use ttt_ai::meta_stats::{MetaRulePreset, MetaStatsConfig, run_meta_stats};
use ttt_ai::tti::{TtiAction, TtiSession, format_move};
use ttt_ai::{
    AiDifficulty, CoachConfig, ENGINE_NAME, ENGINE_VERSION, GoalMode, SearchConfig,
    analyze_multipv, analyze_replay, canonical_catalog,
};
use ttt_core::{
    BotView, CardCatalog, CardId, MoveAction, Owner, ReplayRecord, RuleFlags, RuleProfile, TTPos,
    TradeRule,
};

const SCHEMA_VERSION: u32 = 1;
const EXIT_INVALID: u8 = 2;
const EXIT_BUDGET_EXHAUSTED: u8 = 4;

fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        return run_tti_stdio();
    }
    match args[0].as_str() {
        "tti" => run_tti_stdio(),
        "-h" | "--help" | "help" => {
            print_help();
            std::process::ExitCode::SUCCESS
        }
        "-V" | "--version" | "version" => {
            println!("{ENGINE_NAME} {ENGINE_VERSION}");
            std::process::ExitCode::SUCCESS
        }
        "solve" => finish(run_solve(&args[1..])),
        "analyze" => finish(run_analyze(&args[1..])),
        "legal" => finish(run_legal(&args[1..])),
        "coach" => finish(run_coach(&args[1..])),
        "arena" => finish(run_arena_cli(&args[1..])),
        "meta-stats" | "meta_stats" | "metastats" => finish(run_meta_stats_cli(&args[1..])),
        other => {
            eprintln!("error: unknown subcommand '{other}'");
            eprintln!();
            eprint!("{}", help_text());
            std::process::ExitCode::from(EXIT_INVALID)
        }
    }
}

fn finish(result: Result<std::process::ExitCode, String>) -> std::process::ExitCode {
    match result {
        Ok(code) => code,
        Err(message) => {
            eprintln!("error: {message}");
            std::process::ExitCode::from(EXIT_INVALID)
        }
    }
}

/// Default TTI v1 stdio protocol mode (backward compatible with v1.0.0).
fn run_tti_stdio() -> std::process::ExitCode {
    let stop_flag = Arc::new(AtomicBool::new(false));
    let reader_stop = stop_flag.clone();
    let (tx, rx) = mpsc::channel::<String>();

    // Dedicated stdin reader thread so `stop` can interrupt an in-flight search immediately,
    // while piped sequences (`tti` -> `position` -> `go` -> `quit`) execute in strict FIFO order.
    let _reader = thread::spawn(move || {
        let stdin = io::stdin();
        for line in stdin.lock().lines() {
            match line {
                Ok(text) => {
                    let trimmed = text.trim();
                    let is_quit = trimmed == "quit";
                    if trimmed == "stop" {
                        reader_stop.store(true, Ordering::Relaxed);
                    }
                    if tx.send(text).is_err() {
                        break;
                    }
                    if is_quit {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    });

    let catalog = canonical_catalog().clone();
    let mut session = TtiSession::new(catalog, stop_flag);
    let stdout = io::stdout();
    let mut out = io::BufWriter::new(stdout.lock());

    while let Ok(line) = rx.recv() {
        let (responses, action) = session.handle_line(&line);
        for resp in responses {
            if writeln!(out, "{resp}").is_err() {
                return std::process::ExitCode::SUCCESS;
            }
        }
        if out.flush().is_err() {
            return std::process::ExitCode::SUCCESS;
        }
        if action == TtiAction::Quit {
            break;
        }
    }
    std::process::ExitCode::SUCCESS
}

// ---------------------------------------------------------------------------
// Argument parsing helpers
// ---------------------------------------------------------------------------

struct ParsedArgs {
    positionals: Vec<String>,
    values: BTreeMap<String, String>,
    flags: BTreeSet<String>,
}

fn parse_args(
    args: &[String],
    value_opts: &[&str],
    flag_opts: &[&str],
) -> Result<ParsedArgs, String> {
    let mut parsed = ParsedArgs {
        positionals: Vec::new(),
        values: BTreeMap::new(),
        flags: BTreeSet::new(),
    };
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        if arg == "--" {
            parsed.positionals.extend(args[index + 1..].iter().cloned());
            break;
        }
        if arg == "-h" {
            parsed.flags.insert("help".to_string());
        } else if let Some(rest) = arg.strip_prefix("--") {
            let (name, inline_value) = match rest.split_once('=') {
                Some((name, value)) => (name, Some(value.to_string())),
                None => (rest, None),
            };
            if name == "help" || flag_opts.contains(&name) {
                if inline_value.is_some() {
                    return Err(format!("option --{name} does not take a value"));
                }
                parsed.flags.insert(name.to_string());
            } else if value_opts.contains(&name) {
                let value = match inline_value {
                    Some(value) => value,
                    None => {
                        index += 1;
                        if index >= args.len() {
                            return Err(format!("option --{name} requires a value"));
                        }
                        args[index].clone()
                    }
                };
                parsed.values.insert(name.to_string(), value);
            } else {
                return Err(format!("unknown option --{name}"));
            }
        } else if arg.starts_with('-') && arg.len() > 1 {
            return Err(format!("unknown option {arg}"));
        } else {
            parsed.positionals.push(arg.clone());
        }
        index += 1;
    }
    Ok(parsed)
}

fn value_u64(parsed: &ParsedArgs, name: &str) -> Result<Option<u64>, String> {
    match parsed.values.get(name) {
        None => Ok(None),
        Some(raw) => raw
            .trim()
            .parse::<u64>()
            .map(Some)
            .map_err(|_| format!("option --{name} expects a non-negative integer, got '{raw}'")),
    }
}

fn value_u32(parsed: &ParsedArgs, name: &str) -> Result<Option<u32>, String> {
    match parsed.values.get(name) {
        None => Ok(None),
        Some(raw) => raw.trim().parse::<u32>().map(Some).map_err(|_| {
            format!("option --{name} expects an unsigned 32-bit integer, got '{raw}'")
        }),
    }
}

fn value_usize(parsed: &ParsedArgs, name: &str) -> Result<Option<usize>, String> {
    match parsed.values.get(name) {
        None => Ok(None),
        Some(raw) => raw
            .trim()
            .parse::<usize>()
            .map(Some)
            .map_err(|_| format!("option --{name} expects a non-negative integer, got '{raw}'")),
    }
}

fn parse_ttpos_arg(raw: &str) -> Result<TTPos, String> {
    TTPos::parse(raw.trim()).map_err(|err| format!("invalid TTPos: {err}"))
}

fn parse_difficulty(raw: &str) -> Result<AiDifficulty, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "novice" | "beginner" => Ok(AiDifficulty::Novice),
        "tactician" => Ok(AiDifficulty::Tactician),
        "seed" | "see_d" | "seedn" => Ok(AiDifficulty::SeeD),
        "cc_master" | "cc-master" | "ccmaster" | "cc" => Ok(AiDifficulty::CcMaster),
        "grandmaster" | "grand_master" | "grand-master" | "gm" => Ok(AiDifficulty::Grandmaster),
        _ => Err(format!(
            "unknown difficulty '{raw}' (expected novice|tactician|seed|cc_master|grandmaster)"
        )),
    }
}

fn parse_goal(raw: &str) -> Result<GoalMode, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "win" | "win_only" | "winonly" => Ok(GoalMode::WinOnly),
        "diff" | "max_diff" | "maxdiff" => Ok(GoalMode::MaxDiff),
        "direct" | "direct_safe" | "directsafe" => Ok(GoalMode::DirectSafe),
        _ => Err(format!(
            "unknown goal '{raw}' (expected win|diff|direct_safe)"
        )),
    }
}

fn parse_profile(raw: &str) -> Result<RuleProfile, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "ps1" | "ps1_canonical" | "ps1-canonical" | "canonical" => Ok(RuleProfile::Ps1Canonical),
        "mod" | "modern" | "modern_strict" | "modern-strict" => Ok(RuleProfile::ModernStrict),
        _ => Err(format!("unknown rule profile '{raw}' (expected ps1|mod)")),
    }
}

fn parse_trade(raw: &str) -> Result<TradeRule, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "none" | "off" => Ok(TradeRule::None),
        "one" => Ok(TradeRule::One),
        "diff" | "difference" => Ok(TradeRule::Diff),
        "dir" | "direct" => Ok(TradeRule::Direct),
        "all" => Ok(TradeRule::All),
        _ => Err(format!(
            "unknown trade rule '{raw}' (expected none|one|diff|dir|all)"
        )),
    }
}

fn parse_rules(raw: &str) -> Result<RuleFlags, String> {
    let trimmed = raw.trim();
    let parsed = if let Some(hex) = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
    {
        u8::from_str_radix(hex, 16)
    } else {
        trimmed.parse::<u8>()
    };
    parsed
        .map(RuleFlags::from_bits)
        .map_err(|_| format!("invalid --rules value '{raw}' (expected 0x01 hex or 0..255 decimal)"))
}

fn parse_level_range(raw: &str) -> Result<(u8, u8), String> {
    let trimmed = raw.trim();
    let (min, max) = match trimmed.split_once('-') {
        Some((min, max)) => (
            min.trim()
                .parse::<u8>()
                .map_err(|_| format!("invalid --level range '{raw}'"))?,
            max.trim()
                .parse::<u8>()
                .map_err(|_| format!("invalid --level range '{raw}'"))?,
        ),
        None => {
            let level = trimmed
                .parse::<u8>()
                .map_err(|_| format!("invalid --level range '{raw}' (expected MIN-MAX)"))?;
            (level, level)
        }
    };
    if !(1..=10).contains(&min) || !(1..=10).contains(&max) || min > max {
        return Err(format!(
            "invalid --level range '{raw}' (levels must satisfy 1 <= MIN <= MAX <= 10)"
        ));
    }
    Ok((min, max))
}

fn parse_participant(spec: &str, movetime_ms: u64) -> Result<ArenaParticipant, String> {
    let trimmed = spec.trim();
    if let Some(command) = trimmed
        .strip_prefix("cmd:")
        .or_else(|| trimmed.strip_prefix("external:"))
    {
        let command = command.trim();
        if command.is_empty() {
            return Err("external engine command must not be empty".to_string());
        }
        return Ok(ArenaParticipant::ExternalTti {
            command: command.to_string(),
            movetime_ms,
        });
    }
    parse_difficulty(trimmed).map(ArenaParticipant::Builtin)
}

fn owner_label(owner: Owner) -> &'static str {
    match owner {
        Owner::Player => "player",
        Owner::Opponent => "opponent",
    }
}

fn profile_label(profile: RuleProfile) -> &'static str {
    match profile {
        RuleProfile::Ps1Canonical => "ps1_canonical",
        RuleProfile::ModernStrict => "modern_strict",
    }
}

fn trade_label(trade: TradeRule) -> &'static str {
    match trade {
        TradeRule::None => "none",
        TradeRule::One => "one",
        TradeRule::Diff => "diff",
        TradeRule::Direct => "dir",
        TradeRule::All => "all",
    }
}

fn goal_label(goal: GoalMode) -> &'static str {
    match goal {
        GoalMode::WinOnly => "win",
        GoalMode::MaxDiff => "diff",
        GoalMode::DirectSafe => "direct_safe",
    }
}

fn card_label(catalog: &CardCatalog, card_id: CardId) -> String {
    format!("{} (#{})", catalog.card(card_id).name_en, card_id)
}

fn pad_name(name: &str, width: usize) -> String {
    let mut out: String = name.chars().take(width).collect();
    let len = out.chars().count();
    out.extend(std::iter::repeat_n(' ', width.saturating_sub(len)));
    out
}

// ---------------------------------------------------------------------------
// JSON DTOs
// ---------------------------------------------------------------------------

#[derive(Serialize)]
struct MoveJson {
    hand_slot: u8,
    cell: u8,
    notation: String,
    card_id: u8,
    card_name: String,
    row: u8,
    col: u8,
}

fn move_json(view: &BotView, catalog: &CardCatalog, action: MoveAction) -> Option<MoveJson> {
    let card_id = *view.my_hand.get(usize::from(action.hand_slot))?;
    Some(MoveJson {
        hand_slot: action.hand_slot,
        cell: action.cell,
        notation: format_move(action),
        card_id,
        card_name: catalog.card(card_id).name_en.clone(),
        row: action.cell / 3,
        col: action.cell % 3,
    })
}

#[derive(Serialize)]
struct SolveOutput {
    schema_version: u32,
    status: &'static str,
    exact: bool,
    remaining_cells: u8,
    legal_moves: usize,
    best_move: Option<String>,
    best_move_detail: Option<MoveJson>,
    score_diff: Option<f32>,
    wdl_permille: Option<[u16; 3]>,
    depth: u8,
    nodes: u64,
    elapsed_ms: u64,
    pv: Vec<String>,
    movetime_ms: Option<u64>,
    max_nodes: Option<u64>,
}

#[derive(Serialize)]
struct AnalyzeLineJson {
    rank: usize,
    best_move: String,
    hand_slot: u8,
    cell: u8,
    card_id: Option<u8>,
    card_name: Option<String>,
    score_diff: f32,
    wdl_permille: [u16; 3],
    depth: u8,
    exact: bool,
    pv: Vec<String>,
}

#[derive(Serialize)]
struct AnalyzeOutput {
    schema_version: u32,
    ttpos: String,
    side: &'static str,
    turn: &'static str,
    ply: u8,
    perfect_information: bool,
    open_rule: bool,
    difficulty: &'static str,
    goal: &'static str,
    seed: u32,
    multipv_requested: usize,
    nodes: u64,
    elapsed_ms: u64,
    closed_worlds_sampled: usize,
    lines: Vec<AnalyzeLineJson>,
}

#[derive(Serialize)]
struct LegalOutput {
    schema_version: u32,
    ttpos: String,
    side: &'static str,
    turn: &'static str,
    ply: u8,
    perfect_information: bool,
    count: usize,
    moves: Vec<MoveJson>,
}

// ---------------------------------------------------------------------------
// `solve`
// ---------------------------------------------------------------------------

fn run_solve(args: &[String]) -> Result<std::process::ExitCode, String> {
    let parsed = parse_args(args, &["movetime", "nodes"], &["json"])?;
    if parsed.flags.contains("help") {
        print_solve_help();
        return Ok(std::process::ExitCode::SUCCESS);
    }
    if parsed.positionals.len() != 1 {
        return Err(
            "solve expects exactly one quoted TTPos argument\n       usage: ttt-engine solve \"<TTPos>\" [--movetime MS] [--nodes N] [--json]"
                .to_string(),
        );
    }
    let json = parsed.flags.contains("json");
    let movetime = value_u64(&parsed, "movetime")?;
    if movetime == Some(0) {
        return Err("--movetime must be at least 1 ms".to_string());
    }
    let max_nodes = value_u64(&parsed, "nodes")?;
    if max_nodes == Some(0) {
        return Err("--nodes must be at least 1".to_string());
    }

    let ttpos = parse_ttpos_arg(&parsed.positionals[0])?;
    let catalog = canonical_catalog();
    let view = ttpos
        .to_bot_view(ttpos.turn)
        .map_err(|err| format!("invalid TTPos: {err}"))?;
    if !view.is_perfect_information() {
        return Err(
            "solve requires complete information (Open rule, or every hidden opponent card revealed); use `ttt-engine analyze` for Closed positions"
                .to_string(),
        );
    }
    let legal_count = view.legal_moves().len();
    if legal_count == 0 {
        return Err(
            "position has no legal moves (board full or match already finished)".to_string(),
        );
    }

    let mut config = SearchConfig::for_difficulty(AiDifficulty::Grandmaster, 1);
    config.goal = GoalMode::MaxDiff;
    config.exact_solve = true;
    config.movetime_ms = movetime;
    config.max_nodes = max_nodes;
    config.max_depth = None;
    config.multipv = 1;

    let result = analyze_multipv(&view, catalog, &config);
    let first = result.lines.first();
    let exact = first.is_some_and(|line| line.exact);
    let status = if exact { "solved" } else { "budget_exhausted" };
    let best_action = first.map(|line| line.best_move);
    let best_detail = best_action.and_then(|action| move_json(&view, catalog, action));
    let pv = first
        .map(|line| line.pv.iter().copied().map(format_move).collect::<Vec<_>>())
        .unwrap_or_default();

    let output = SolveOutput {
        schema_version: SCHEMA_VERSION,
        status,
        exact,
        remaining_cells: 9u8.saturating_sub(view.ply),
        legal_moves: legal_count,
        best_move: best_action.map(format_move),
        best_move_detail: best_detail,
        score_diff: first.map(|line| line.score_diff),
        wdl_permille: first.map(|line| line.wdl_permille),
        depth: first.map_or(0, |line| line.depth),
        nodes: result.nodes,
        elapsed_ms: result.elapsed_ms,
        pv,
        movetime_ms: movetime,
        max_nodes,
    };

    if json {
        println!("{}", to_json_pretty(&output)?);
    } else {
        println!("status          : {}", output.status);
        match (&output.best_move_detail, &output.best_move) {
            (Some(detail), _) => println!(
                "best move       : {}  ({} -> cell {} [r{}c{}])",
                detail.notation,
                card_label(catalog, detail.card_id),
                detail.cell,
                detail.row,
                detail.col
            ),
            (None, Some(notation)) => println!("best move       : {notation}"),
            (None, None) => println!("best move       : (none)"),
        }
        if let (Some(score), Some(wdl)) = (output.score_diff, output.wdl_permille) {
            println!(
                "score diff      : {:+.2}  (wdl {}/{}/{} permille)",
                score, wdl[0], wdl[1], wdl[2]
            );
        }
        println!("exact           : {}", output.exact);
        println!("remaining cells : {}", output.remaining_cells);
        println!(
            "search          : depth {} | {} nodes | {} ms",
            output.depth, output.nodes, output.elapsed_ms
        );
        if !output.pv.is_empty() {
            println!("principal var   : {}", output.pv.join(" "));
        }
        if !output.exact {
            println!(
                "hint            : budget exhausted before proving optimality; raise --movetime / --nodes"
            );
        }
    }

    if exact {
        Ok(std::process::ExitCode::SUCCESS)
    } else {
        Ok(std::process::ExitCode::from(EXIT_BUDGET_EXHAUSTED))
    }
}

// ---------------------------------------------------------------------------
// `analyze`
// ---------------------------------------------------------------------------

fn run_analyze(args: &[String]) -> Result<std::process::ExitCode, String> {
    let parsed = parse_args(
        args,
        &["multipv", "movetime", "difficulty", "seed", "goal"],
        &["json"],
    )?;
    if parsed.flags.contains("help") {
        print_analyze_help();
        return Ok(std::process::ExitCode::SUCCESS);
    }
    if parsed.positionals.len() != 1 {
        return Err(
            "analyze expects exactly one quoted TTPos argument\n       usage: ttt-engine analyze \"<TTPos>\" [--multipv K] [--movetime MS] [--difficulty D] [--seed S] [--goal G] [--json]"
                .to_string(),
        );
    }
    let json = parsed.flags.contains("json");
    let multipv = value_usize(&parsed, "multipv")?.unwrap_or(1);
    if !(1..=10).contains(&multipv) {
        return Err("--multipv must be between 1 and 10".to_string());
    }
    let movetime = value_u64(&parsed, "movetime")?;
    if movetime == Some(0) {
        return Err("--movetime must be at least 1 ms".to_string());
    }
    let difficulty = match parsed.values.get("difficulty") {
        Some(raw) => parse_difficulty(raw)?,
        None => AiDifficulty::Grandmaster,
    };
    let seed = value_u32(&parsed, "seed")?.unwrap_or(1);
    let goal = match parsed.values.get("goal") {
        Some(raw) => parse_goal(raw)?,
        None => GoalMode::MaxDiff,
    };

    let ttpos = parse_ttpos_arg(&parsed.positionals[0])?;
    let catalog = canonical_catalog();
    let view = ttpos
        .to_bot_view(ttpos.turn)
        .map_err(|err| format!("invalid TTPos: {err}"))?;
    if view.legal_moves().is_empty() {
        return Err(
            "position has no legal moves (board full or match already finished)".to_string(),
        );
    }

    let mut config = SearchConfig::for_difficulty(difficulty, seed);
    config.goal = goal;
    config.exact_solve = false;
    config.multipv = multipv;
    if let Some(ms) = movetime {
        config.movetime_ms = Some(ms);
    }

    let result = analyze_multipv(&view, catalog, &config);
    if result.lines.is_empty() {
        return Err("engine produced no analysis lines for this position".to_string());
    }

    let lines: Vec<AnalyzeLineJson> = result
        .lines
        .iter()
        .map(|line| {
            let detail = move_json(&view, catalog, line.best_move);
            AnalyzeLineJson {
                rank: line.rank,
                best_move: format_move(line.best_move),
                hand_slot: line.best_move.hand_slot,
                cell: line.best_move.cell,
                card_id: detail.as_ref().map(|d| d.card_id),
                card_name: detail.as_ref().map(|d| d.card_name.clone()),
                score_diff: line.score_diff,
                wdl_permille: line.wdl_permille,
                depth: line.depth,
                exact: line.exact,
                pv: line.pv.iter().copied().map(format_move).collect(),
            }
        })
        .collect();

    let output = AnalyzeOutput {
        schema_version: SCHEMA_VERSION,
        ttpos: view.to_ttpos().to_string(),
        side: owner_label(view.side),
        turn: owner_label(view.turn),
        ply: view.ply,
        perfect_information: view.is_perfect_information(),
        open_rule: view.is_open(),
        difficulty: difficulty.code(),
        goal: goal_label(goal),
        seed,
        multipv_requested: multipv,
        nodes: result.nodes,
        elapsed_ms: result.elapsed_ms,
        closed_worlds_sampled: result.closed_worlds_sampled,
        lines,
    };

    if json {
        println!("{}", to_json_pretty(&output)?);
    } else {
        let info = if output.perfect_information {
            "perfect-info"
        } else {
            "closed (fair BotView)"
        };
        println!(
            "Analysis: {} to move | ply {} | {} | difficulty {} | {} nodes in {} ms | worlds {}",
            output.side,
            output.ply,
            info,
            output.difficulty,
            output.nodes,
            output.elapsed_ms,
            output.closed_worlds_sampled
        );
        println!(
            "{:>4}  {:<5} {:<28} {:>8}  {:<12} {:>5} {:<5} pv",
            "rank", "move", "card", "score", "wdl", "depth", "exact"
        );
        for line in &output.lines {
            let card = match (&line.card_name, line.card_id) {
                (Some(name), Some(id)) => format!("{} (#{})", name, id),
                _ => "-".to_string(),
            };
            println!(
                "{:>4}  {:<5} {:<28} {:>+8.2}  {:<12} {:>5} {:<5} {}",
                line.rank,
                line.best_move,
                pad_name(&card, 28),
                line.score_diff,
                format!(
                    "{}/{}/{}",
                    line.wdl_permille[0], line.wdl_permille[1], line.wdl_permille[2]
                ),
                line.depth,
                if line.exact { "yes" } else { "no" },
                line.pv.join(" ")
            );
        }
    }
    Ok(std::process::ExitCode::SUCCESS)
}

// ---------------------------------------------------------------------------
// `legal`
// ---------------------------------------------------------------------------

fn run_legal(args: &[String]) -> Result<std::process::ExitCode, String> {
    let parsed = parse_args(args, &[], &["json"])?;
    if parsed.flags.contains("help") {
        print_legal_help();
        return Ok(std::process::ExitCode::SUCCESS);
    }
    if parsed.positionals.len() != 1 {
        return Err(
            "legal expects exactly one quoted TTPos argument\n       usage: ttt-engine legal \"<TTPos>\" [--json]"
                .to_string(),
        );
    }
    let json = parsed.flags.contains("json");
    let ttpos = parse_ttpos_arg(&parsed.positionals[0])?;
    let catalog = canonical_catalog();
    let view = ttpos
        .to_bot_view(ttpos.turn)
        .map_err(|err| format!("invalid TTPos: {err}"))?;
    let moves: Vec<MoveJson> = view
        .legal_moves()
        .into_iter()
        .filter_map(|action| move_json(&view, catalog, action))
        .collect();

    let output = LegalOutput {
        schema_version: SCHEMA_VERSION,
        ttpos: view.to_ttpos().to_string(),
        side: owner_label(view.side),
        turn: owner_label(view.turn),
        ply: view.ply,
        perfect_information: view.is_perfect_information(),
        count: moves.len(),
        moves,
    };

    if json {
        println!("{}", to_json_pretty(&output)?);
    } else {
        println!(
            "Legal moves for {} (ply {}): {} moves",
            output.side, output.ply, output.count
        );
        for mv in &output.moves {
            println!(
                "  {:<5} {} -> cell {} (r{}c{})",
                mv.notation,
                card_label(catalog, mv.card_id),
                mv.cell,
                mv.row,
                mv.col
            );
        }
    }
    Ok(std::process::ExitCode::SUCCESS)
}

// ---------------------------------------------------------------------------
// `coach`
// ---------------------------------------------------------------------------

fn run_coach(args: &[String]) -> Result<std::process::ExitCode, String> {
    let parsed = parse_args(args, &["movetime"], &["json"])?;
    if parsed.flags.contains("help") {
        println!("USAGE: ttt-engine coach <replay.json> [--movetime MS] [--json]");
        return Ok(std::process::ExitCode::SUCCESS);
    }
    if parsed.positionals.len() != 1 {
        return Err("coach expects exactly one replay.json path".into());
    }
    let mut config = CoachConfig::default();
    if let Some(ms) = value_u64(&parsed, "movetime")? {
        if ms == 0 {
            return Err("--movetime must be at least 1 ms".into());
        }
        config.movetime_ms = ms;
    }
    let json = std::fs::read_to_string(&parsed.positionals[0])
        .map_err(|err| format!("cannot read replay: {err}"))?;
    let replay =
        ReplayRecord::from_json_str(&json).map_err(|err| format!("invalid replay: {err}"))?;
    let report = analyze_replay(&replay, canonical_catalog(), &config);
    if parsed.flags.contains("json") {
        println!("{}", to_json_pretty(&report)?);
    } else {
        println!(
            "Replay Coach | {} evaluated, {} skipped",
            report.plies.len(),
            report.skipped_plies.len()
        );
        for ply in &report.plies {
            let pv = ply
                .best_pv
                .iter()
                .copied()
                .map(format_move)
                .collect::<Vec<_>>()
                .join(" ");
            println!(
                "  {:>2}. round {} {} {} {} ({:+.2}) | best {} ({:+.2}) | loss {:.2} | PV {}",
                ply.ply_index + 1,
                ply.round_index + 1,
                owner_label(ply.side),
                format_move(ply.played_move),
                ply.grade.symbol(),
                ply.played_diff,
                format_move(ply.best_move),
                ply.best_diff,
                ply.loss,
                pv
            );
        }
        for (side, summary) in [("Player", &report.player), ("Opponent", &report.opponent)] {
            println!("  {side} accuracy: {:.1}%", summary.accuracy_pct);
            for grade in ttt_ai::MoveGrade::ALL {
                println!(
                    "    {:<12} {}",
                    grade.code(),
                    summary.grade_counts[grade as usize]
                );
            }
        }
        if let Some(index) = report.turning_point_ply {
            println!("  Turning point: ply {}", index + 1);
        }
        for warning in &report.warnings {
            println!("  Warning: {warning}");
        }
        for skipped in &report.skipped_plies {
            println!(
                "  Skipped ply {}: {}",
                skipped.ply_index + 1,
                skipped.reason
            );
        }
    }
    Ok(std::process::ExitCode::SUCCESS)
}

// ---------------------------------------------------------------------------
// `arena`
// ---------------------------------------------------------------------------

fn run_arena_cli(args: &[String]) -> Result<std::process::ExitCode, String> {
    let parsed = parse_args(
        args,
        &[
            "a",
            "b",
            "a-movetime",
            "b-movetime",
            "games",
            "seed",
            "rules",
            "profile",
            "trade",
            "level",
        ],
        &["json", "no-mirror"],
    )?;
    if parsed.flags.contains("help") {
        print_arena_help();
        return Ok(std::process::ExitCode::SUCCESS);
    }
    if !parsed.positionals.is_empty() {
        return Err("arena does not accept positional arguments (use --a / --b)".to_string());
    }
    let json = parsed.flags.contains("json");
    let a_spec = parsed.values.get("a").ok_or_else(|| {
        "arena requires --a <SPEC> (difficulty name or cmd:<external command>)".to_string()
    })?;
    let b_spec = parsed.values.get("b").ok_or_else(|| {
        "arena requires --b <SPEC> (difficulty name or cmd:<external command>)".to_string()
    })?;
    let games = value_u32(&parsed, "games")?.unwrap_or(10);
    if games == 0 {
        return Err("--games must be at least 1".to_string());
    }
    let seed = value_u32(&parsed, "seed")?.unwrap_or(1);
    let rules = match parsed.values.get("rules") {
        Some(raw) => parse_rules(raw)?,
        None => RuleFlags::from_bits(0x01),
    };
    let profile = match parsed.values.get("profile") {
        Some(raw) => parse_profile(raw)?,
        None => RuleProfile::Ps1Canonical,
    };
    let trade_rule = match parsed.values.get("trade") {
        Some(raw) => parse_trade(raw)?,
        None => TradeRule::One,
    };
    let level_range = match parsed.values.get("level") {
        Some(raw) => parse_level_range(raw)?,
        None => (1, 10),
    };
    let a_movetime = value_u64(&parsed, "a-movetime")?.unwrap_or(100);
    let b_movetime = value_u64(&parsed, "b-movetime")?.unwrap_or(100);
    if a_movetime == 0 || b_movetime == 0 {
        return Err("--a-movetime / --b-movetime must be at least 1 ms".to_string());
    }
    let mirror_sides = !parsed.flags.contains("no-mirror");

    let participant_a = parse_participant(a_spec, a_movetime)?;
    let participant_b = parse_participant(b_spec, b_movetime)?;
    let config = ArenaConfig {
        games,
        seed,
        rules,
        profile,
        trade_rule,
        mirror_sides,
        level_range,
    };
    let catalog = canonical_catalog();
    let report = run_arena(catalog, &config, &participant_a, &participant_b)
        .map_err(|err| format!("arena failed: {err}"))?;

    if json {
        println!("{}", to_json_pretty(&report)?);
    } else {
        println!("Arena report");
        println!("  participant A : {}", report.participant_a);
        println!("  participant B : {}", report.participant_b);
        println!(
            "  games         : {} played, {} completed, {} forfeits (A: {} timeouts / {} illegal, B: {} timeouts / {} illegal)",
            report.games,
            report.completed_games,
            report.forfeits_a + report.forfeits_b,
            report.timeouts_a,
            report.illegal_moves_a,
            report.timeouts_b,
            report.illegal_moves_b
        );
        println!(
            "  result (A)    : {}W {}D {}L | score rate {:.1}%",
            report.wins_a,
            report.draws,
            report.wins_b,
            report.score_rate_a * 100.0
        );
        println!(
            "  avg net diff  : {:+.2} cards (A perspective)",
            report.avg_net_score_diff
        );
        println!(
            "  avg move time : A {:.3} ms | B {:.3} ms",
            report.avg_move_ms_a, report.avg_move_ms_b
        );
        println!("  avg game time : {:.1} ms", report.avg_game_ms);
        println!(
            "  elo diff A-B  : {:+.1} (95% CI {:+.1} .. {:+.1})",
            report.elo_diff, report.elo_ci95[0], report.elo_ci95[1]
        );
        println!(
            "  settings      : rules 0x{:02X} | profile {} | trade {} | mirror {} | levels {}..={} | seed {}",
            report.rules_hex,
            profile_label(report.profile),
            trade_label(report.trade_rule),
            report.mirror_sides,
            report.level_range.0,
            report.level_range.1,
            report.seed
        );
    }
    Ok(std::process::ExitCode::SUCCESS)
}

// ---------------------------------------------------------------------------
// `meta-stats`
// ---------------------------------------------------------------------------

fn run_meta_stats_cli(args: &[String]) -> Result<std::process::ExitCode, String> {
    let parsed = parse_args(
        args,
        &["preset", "games", "seed", "top", "profile", "trade"],
        &["json", "static-only"],
    )?;
    if parsed.flags.contains("help") {
        print_meta_stats_help();
        return Ok(std::process::ExitCode::SUCCESS);
    }
    if !parsed.positionals.is_empty() {
        return Err("meta-stats does not accept positional arguments".to_string());
    }
    let json = parsed.flags.contains("json");
    let preset = match parsed.values.get("preset") {
        Some(raw) => MetaRulePreset::from_code(raw).ok_or_else(|| {
            format!(
                "unknown preset '{raw}' (expected open-basic|open-same-plus|open-elemental|open-same-plus-elemental)"
            )
        })?,
        None => MetaRulePreset::OpenBasic,
    };
    let mut config = MetaStatsConfig::for_preset(preset);
    if let Some(games) = value_u32(&parsed, "games")? {
        config.games = games;
    }
    if let Some(seed) = value_u32(&parsed, "seed")? {
        config.seed = seed;
    }
    if let Some(top) = value_usize(&parsed, "top")? {
        if top == 0 {
            return Err("--top must be at least 1".to_string());
        }
        config.top_per_level = top;
    }
    if let Some(raw) = parsed.values.get("profile") {
        config.profile = parse_profile(raw)?;
    }
    if let Some(raw) = parsed.values.get("trade") {
        config.trade_rule = parse_trade(raw)?;
    }
    if parsed.flags.contains("static-only") {
        config.games = 0;
    }

    let catalog = canonical_catalog();
    let report = run_meta_stats(catalog, &config);

    if json {
        println!("{}", to_json_pretty(&report)?);
    } else {
        print_meta_stats_human(&report);
    }
    Ok(std::process::ExitCode::SUCCESS)
}

fn print_meta_stats_human(report: &ttt_ai::MetaStatsReport) {
    println!(
        "Meta stats — {} (rules 0x{:02X}) | games {} | seed 0x{:08X} | profile {} | trade {} | cards {}",
        report.preset.label(),
        report.rules_hex,
        report.games,
        report.seed,
        profile_label(report.profile),
        trade_label(report.trade_rule),
        report.card_count
    );

    let sim_by_id: HashMap<CardId, &ttt_ai::CardSimStat> = report
        .sim_stats
        .iter()
        .map(|stat| (stat.card_id, stat))
        .collect();

    let mut static_sorted: Vec<&ttt_ai::CardStaticProfile> =
        report.static_profiles.iter().collect();
    static_sorted.sort_by(|a, b| {
        b.static_score
            .total_cmp(&a.static_score)
            .then_with(|| a.card_id.cmp(&b.card_id))
    });
    println!(
        "\nStatic evaluation top 10 (four-way sum, best corner/edge, center, A edges, element):"
    );
    println!(
        "{:>3}  {:<28} {:>2} {:<8} {:>4} {:>6} {:>5} {:>5} {:>2} {:>5} {:>7} {:>6}",
        "#", "card", "Lv", "element", "sum", "corner", "edge", "ctr", "A", "elem", "static", "eff"
    );
    for (index, profile) in static_sorted.iter().take(10).enumerate() {
        println!(
            "{:>3}  {:<28} {:>2} {:<8} {:>4} {:>6} {:>5} {:>5} {:>2} {:>5} {:>7.2} {:>6.2}",
            index + 1,
            pad_name(&profile.name_en, 28),
            profile.level,
            format!("{:?}", profile.element),
            profile.rank_sum,
            profile.corner_best,
            profile.edge_best,
            profile.center_anti_flip,
            profile.a_count,
            profile.elemental_bonus,
            profile.static_score,
            profile.level_efficiency
        );
    }

    if report.games > 0 {
        println!(
            "\nSimulated strength top 10 ({} deterministic games, balanced 110-card deck cycling):",
            report.games
        );
        println!(
            "{:>3}  {:<28} {:>2} {:>4}  {:>11}  {:>7} {:>7} {:>7} {:>7} {:>8}",
            "#", "card", "Lv", "apps", "W-D-L", "win%", "net", "flips", "static", "composite"
        );
        for (index, card_id) in report.top_overall.iter().enumerate() {
            if let Some(stat) = sim_by_id.get(card_id) {
                println!(
                    "{:>3}  {:<28} {:>2} {:>4}  {:>4}-{:>2}-{:>3}  {:>6.1}% {:>+7.2} {:>7.2} {:>7.2} {:>8.2}",
                    index + 1,
                    pad_name(&stat.name_en, 28),
                    stat.level,
                    stat.appearances,
                    stat.wins,
                    stat.draws,
                    stat.losses,
                    stat.win_rate * 100.0,
                    stat.avg_net_card_diff,
                    stat.avg_flips_caused,
                    stat.static_score,
                    stat.composite_score
                );
            }
        }
    } else {
        println!("\nSimulation skipped (--static-only / games 0).");
    }

    println!(
        "\nLevel leaderboards (top {} per level, by composite):",
        report
            .level_rankings
            .first()
            .map_or(0, |ranking| ranking.top_cards.len())
    );
    for ranking in &report.level_rankings {
        let entries: Vec<String> = ranking
            .top_cards
            .iter()
            .map(|card| {
                format!(
                    "#{} {} (win {:.1}%, net {:+.2}, comp {:.1})",
                    card.rank,
                    card.name_en,
                    card.win_rate * 100.0,
                    card.avg_net_card_diff,
                    card.composite_score
                )
            })
            .collect();
        println!("  Lv {:>2}: {}", ranking.level, entries.join(" | "));
    }

    let deck = &report.recommended_deck;
    println!("\nRecommended 5-card deck:");
    for (index, (card_id, name)) in deck.card_ids.iter().zip(deck.names.iter()).enumerate() {
        let detail = match sim_by_id.get(card_id) {
            Some(stat) => format!(
                "Lv{} {:?} | win {:.1}% | net {:+.2} | static {:.2} | composite {:.2}",
                stat.level,
                stat.element,
                stat.win_rate * 100.0,
                stat.avg_net_card_diff,
                stat.static_score,
                stat.composite_score
            ),
            None => "-".to_string(),
        };
        println!("  {}. {} (#{}) — {}", index + 1, name, card_id, detail);
    }
    println!(
        "  avg composite {:.2} | total static {:.2} | validation {} games: {}W {}D {}L ({:.1}%)",
        deck.avg_composite_score,
        deck.total_static_score,
        deck.validation_games,
        deck.validation_wins,
        deck.validation_draws,
        deck.validation_losses,
        deck.validation_win_rate * 100.0
    );
}

fn to_json_pretty<T: Serialize>(value: &T) -> Result<String, String> {
    serde_json::to_string_pretty(value).map_err(|err| format!("failed to serialize JSON: {err}"))
}

// ---------------------------------------------------------------------------
// Help texts
// ---------------------------------------------------------------------------

fn help_text() -> String {
    format!(
        "{ENGINE_NAME} {ENGINE_VERSION} — Triple Triad AI, exact endgame solver & research workbench

USAGE:
  ttt-engine                       Start TTI v1 stdio protocol mode (default, backward compatible)
  ttt-engine tti                   Same as no arguments (TTI v1 line protocol over stdio)
  ttt-engine solve \"<TTPos>\" [--movetime MS] [--nodes N] [--json]
                                   Exact complete-information endgame solve
  ttt-engine analyze \"<TTPos>\" [--multipv K] [--movetime MS] [--difficulty D] [--seed S] [--goal G] [--json]
                                   Fair BotView Top-K Multi-PV analysis (Open and Closed positions)
  ttt-engine legal \"<TTPos>\" [--json]
                                   Enumerate every legal move for the side to move
  ttt-engine coach <replay.json> [--movetime MS] [--json]
                                   Replay Coach analysis for both sides of every recorded round
  ttt-engine arena --a <SPEC> --b <SPEC> [--games N] [--seed S] [--rules HEX] [--profile ps1|mod]
                   [--trade none|one|diff|dir|all] [--no-mirror] [--level MIN-MAX]
                   [--a-movetime MS] [--b-movetime MS] [--json]
                                   Automated engine arena (builtin vs builtin, builtin vs external TTI, external vs external)
  ttt-engine meta-stats [--preset PRESET] [--games N] [--seed S] [--top K] [--profile ps1|mod]
                        [--trade RULE] [--static-only] [--json]
                                   Static 110-card evaluation + deterministic self-play strength report
  ttt-engine --help | help [command]   Show this help
  ttt-engine --version | version       Show version

DIFFICULTIES (D / <SPEC>):
  novice | tactician | seed | cc_master | grandmaster

ARENA PARTICIPANT <SPEC>:
  <difficulty>                     Built-in AI (e.g. grandmaster)
  cmd:<external tti command>       External TTI v1 subprocess (e.g. cmd:python tools/sample_tti_bot.py)

META-STATS PRESETS:
  open-basic | open-same-plus | open-elemental | open-same-plus-elemental

TTPos format:
  <board9>/<elements9> <turn> <rules_hex>:<profile>:<trade> <sd_round> <p_hand> <o_hand>
  example: '.,.,.,.,.,.,.,.,./......... B 00:ps1:one 0 0,1,2,3,4 5,6,7,8,9'
  hidden opponent cards use '?', empty hands use '-', placed cells look like 'B004' or 'R007:b'

EXIT CODES:
  0  success / exact optimal solution proven
  2  invalid arguments, invalid TTPos, or invalid configuration
  4  solve budget exhausted (--movetime / --nodes) before proving optimality
"
    )
}

fn print_help() {
    print!("{}", help_text());
}

fn print_solve_help() {
    println!(
        "USAGE: ttt-engine solve \"<TTPos>\" [--movetime MS] [--nodes N] [--json]\n\n\
         Exact complete-information endgame solver (Open rule, or all opponent cards revealed).\n\
         Exit codes: 0 = optimal solution proven; 2 = invalid arguments/TTPos; 4 = budget exhausted.\n\
         With no --movetime/--nodes, searches to completion (up to 9 empty cells)."
    );
}

fn print_analyze_help() {
    println!(
        "USAGE: ttt-engine analyze \"<TTPos>\" [--multipv K] [--movetime MS] [--difficulty D] [--seed S] [--goal G] [--json]\n\n\
         Fair &BotView Top-K analysis for Open and Closed (hidden '?' cards) positions.\n\
         K in 1..=10, D in novice|tactician|seed|cc_master|grandmaster (default grandmaster),\n\
         G in win|diff|direct_safe (default diff)."
    );
}

fn print_legal_help() {
    println!(
        "USAGE: ttt-engine legal \"<TTPos>\" [--json]\n\n\
         Enumerate every legal move for the side to move as <hand_slot>@<cell>."
    );
}

fn print_arena_help() {
    println!(
        "USAGE: ttt-engine arena --a <SPEC> --b <SPEC> [--games N] [--seed S] [--rules HEX]\n\
         \x20      [--profile ps1|mod] [--trade none|one|diff|dir|all] [--no-mirror]\n\
         \x20      [--level MIN-MAX] [--a-movetime MS] [--b-movetime MS] [--json]\n\n\
         <SPEC> is a built-in difficulty (novice|tactician|seed|cc_master|grandmaster) or\n\
         cmd:<external TTI command>. Mirror mode alternates sides and decks every two games."
    );
}

fn print_meta_stats_help() {
    println!(
        "USAGE: ttt-engine meta-stats [--preset PRESET] [--games N] [--seed S] [--top K]\n\
         \x20      [--profile ps1|mod] [--trade RULE] [--static-only] [--json]\n\n\
         PRESET: open-basic (default) | open-same-plus | open-elemental | open-same-plus-elemental.\n\
         Pure deterministic analysis for all 110 cards (static profile + simulated strength)."
    );
}
