// SPDX-License-Identifier: GPL-3.0-only
//! Pure-stdlib stdio TTI v1 external engine client (`TtiClient`) + non-blocking
//! background AI / Multi-PV thread workers (`AiMoveJob`, `MultiPvJob`).
//!
//! Security & fairness invariants (Contract 3 & `docs/07-ai-engine-and-tti.md`):
//! - External engines receive strictly information-isolated `position ttpos <ttpos>` generated
//!   from `&BotView` (`?` for every hidden opponent card when `Open` is disabled).
//! - Every `bestmove <slot>@<cell>` is validated against `view.legal_moves()`.
//! - Stdout reads run on a dedicated thread with `recv_timeout` so a stalled external binary
//!   never hangs the TUI; failures gracefully fall back to built-in `ttt_ai::choose_move`.

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};
use ttt_ai::{SearchConfig, SearchResult, analyze_multipv, choose_move};
use ttt_core::{BotView, CardCatalog, MoveAction};

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(3);
const MOVE_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_LINES_PER_STEP: usize = 512;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TtiClientError {
    InvalidCommand(String),
    SpawnFailed(String),
    IoError(String),
    Timeout(&'static str),
    ProtocolError(String),
    IllegalMove(String),
}

impl std::fmt::Display for TtiClientError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidCommand(m) => write!(f, "invalid engine command: {m}"),
            Self::SpawnFailed(m) => write!(f, "spawn failed: {m}"),
            Self::IoError(m) => write!(f, "stdio error: {m}"),
            Self::Timeout(stage) => write!(f, "timed out waiting for {stage}"),
            Self::ProtocolError(m) => write!(f, "TTI protocol error: {m}"),
            Self::IllegalMove(m) => write!(f, "illegal move from engine: {m}"),
        }
    }
}

/// Split a shell-like `--engine-p2` command string into `(program, args)`.
/// Preserves Windows backslashes inside paths while supporting `'...'` and `"..."` quotes.
pub fn parse_command_line(raw: &str) -> Result<(String, Vec<String>), TtiClientError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(TtiClientError::InvalidCommand(
            "empty --engine-p2 command".into(),
        ));
    }

    let mut tokens: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut in_token = false;
    let mut quote: Option<char> = None;
    let mut chars = trimmed.chars().peekable();

    while let Some(ch) = chars.next() {
        match quote {
            Some(q) => {
                if ch == q {
                    quote = None;
                } else if ch == '\\' && q == '"' && matches!(chars.peek(), Some('"') | Some('\\')) {
                    if let Some(escaped) = chars.next() {
                        cur.push(escaped);
                    }
                } else {
                    cur.push(ch);
                }
            }
            None => match ch {
                '\'' | '"' => {
                    quote = Some(ch);
                    in_token = true;
                }
                c if c.is_whitespace() => {
                    if in_token {
                        tokens.push(std::mem::take(&mut cur));
                        in_token = false;
                    }
                }
                c => {
                    cur.push(c);
                    in_token = true;
                }
            },
        }
    }

    if quote.is_some() {
        return Err(TtiClientError::InvalidCommand(
            "unterminated quote in --engine-p2 command".into(),
        ));
    }
    if in_token {
        tokens.push(cur);
    }
    if tokens.is_empty() {
        return Err(TtiClientError::InvalidCommand(
            "empty --engine-p2 command".into(),
        ));
    }

    let program = tokens.remove(0);
    Ok((program, tokens))
}

/// Format a strictly sanitized TTI v1 `position ttpos <ttpos>` command from `&BotView`.
pub fn format_position_ttpos_line(view: &BotView) -> String {
    format!("position ttpos {}", view.to_ttpos())
}

/// Format a TTI v1 `go movetime <ms> [multipv <k>]` search command.
pub fn format_go_line(movetime_ms: u64, multipv: usize) -> String {
    if multipv > 1 {
        format!("go movetime {movetime_ms} multipv {multipv}")
    } else {
        format!("go movetime {movetime_ms}")
    }
}

/// Parse a TTI v1 move token `<hand_slot>@<cell>` (e.g. `3@4`).
pub fn parse_move_token(token: &str) -> Result<MoveAction, TtiClientError> {
    let clean = token.trim();
    let Some((slot_str, cell_str)) = clean.split_once('@') else {
        return Err(TtiClientError::ProtocolError(format!(
            "invalid move token '{token}' (expected '<slot>@<cell>')"
        )));
    };
    let hand_slot = slot_str.parse::<u8>().map_err(|_| {
        TtiClientError::ProtocolError(format!("invalid hand slot '{slot_str}' in '{token}'"))
    })?;
    let cell = cell_str.parse::<u8>().map_err(|_| {
        TtiClientError::ProtocolError(format!("invalid cell index '{cell_str}' in '{token}'"))
    })?;
    if cell >= 9 {
        return Err(TtiClientError::IllegalMove(format!(
            "cell {cell} out of 0..=8 bounds"
        )));
    }
    Ok(MoveAction { hand_slot, cell })
}

/// Parse a TTI v1 `bestmove <slot>@<cell>` line.
pub fn parse_bestmove_line(line: &str) -> Result<MoveAction, TtiClientError> {
    let mut parts = line.split_whitespace();
    let Some(head) = parts.next() else {
        return Err(TtiClientError::ProtocolError("empty bestmove line".into()));
    };
    if !head.eq_ignore_ascii_case("bestmove") {
        return Err(TtiClientError::ProtocolError(format!(
            "expected 'bestmove ...', got '{line}'"
        )));
    }
    let Some(tok) = parts.next() else {
        return Err(TtiClientError::ProtocolError(
            "missing move token after 'bestmove'".into(),
        ));
    };
    parse_move_token(tok)
}

/// Validate a decoded `MoveAction` against the observable legal move list in `&BotView`.
pub fn validate_move_for_view(
    mv: MoveAction,
    view: &BotView,
) -> Result<MoveAction, TtiClientError> {
    if view.legal_moves().contains(&mv) {
        Ok(mv)
    } else {
        Err(TtiClientError::IllegalMove(format!(
            "move {}@{} is not legal in current position",
            mv.hand_slot, mv.cell
        )))
    }
}

/// Active child-process TTI v1 engine client.
pub struct TtiClient {
    child: Child,
    stdin: ChildStdin,
    rx: Receiver<Option<String>>,
    pub engine_name: String,
}

impl TtiClient {
    /// Spawn `command_line` and perform `tti -> ttiok` and `isready -> readyok` handshakes.
    pub fn spawn(command_line: &str) -> Result<Self, TtiClientError> {
        let (program, args) = parse_command_line(command_line)?;
        let mut child = Command::new(&program)
            .args(&args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| TtiClientError::SpawnFailed(format!("{program}: {e}")))?;

        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| TtiClientError::IoError("child stdin unavailable".into()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| TtiClientError::IoError("child stdout unavailable".into()))?;

        let (tx, rx) = mpsc::channel::<Option<String>>();
        thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            let mut line = String::new();
            loop {
                line.clear();
                match reader.read_line(&mut line) {
                    Ok(0) => {
                        let _ = tx.send(None);
                        break;
                    }
                    Ok(_) => {
                        let trimmed = line.trim_end_matches(['\r', '\n']).to_string();
                        if tx.send(Some(trimmed)).is_err() {
                            break;
                        }
                    }
                    Err(_) => {
                        let _ = tx.send(None);
                        break;
                    }
                }
            }
        });

        let mut client = Self {
            child,
            stdin,
            rx,
            engine_name: program,
        };
        client.handshake()?;
        Ok(client)
    }

    fn send_line(&mut self, line: &str) -> Result<(), TtiClientError> {
        writeln!(self.stdin, "{line}")
            .and_then(|_| self.stdin.flush())
            .map_err(|e| TtiClientError::IoError(e.to_string()))
    }

    fn recv_line_until(
        &self,
        deadline: Instant,
        stage: &'static str,
    ) -> Result<String, TtiClientError> {
        let now = Instant::now();
        let rem = deadline
            .checked_duration_since(now)
            .ok_or(TtiClientError::Timeout(stage))?;
        match self.rx.recv_timeout(rem) {
            Ok(Some(line)) => Ok(line),
            Ok(None) => Err(TtiClientError::IoError(format!(
                "engine closed stdout during {stage}"
            ))),
            Err(RecvTimeoutError::Timeout) => Err(TtiClientError::Timeout(stage)),
            Err(RecvTimeoutError::Disconnected) => Err(TtiClientError::IoError(format!(
                "engine reader disconnected during {stage}"
            ))),
        }
    }

    fn handshake(&mut self) -> Result<(), TtiClientError> {
        self.send_line("tti")?;
        let deadline = Instant::now() + HANDSHAKE_TIMEOUT;
        let mut saw_ttiok = false;
        for _ in 0..MAX_LINES_PER_STEP {
            let line = self.recv_line_until(deadline, "tti handshake")?;
            let trimmed = line.trim();
            if let Some(name) = trimmed.strip_prefix("id name ") {
                let n = name.trim();
                if !n.is_empty() {
                    self.engine_name = n.to_string();
                }
            } else if trimmed.eq_ignore_ascii_case("ttiok") {
                saw_ttiok = true;
                break;
            }
        }
        if !saw_ttiok {
            return Err(TtiClientError::ProtocolError("missing 'ttiok'".into()));
        }

        self.send_line("isready")?;
        let ready_deadline = Instant::now() + HANDSHAKE_TIMEOUT;
        for _ in 0..MAX_LINES_PER_STEP {
            let line = self.recv_line_until(ready_deadline, "isready")?;
            if line.trim().eq_ignore_ascii_case("readyok") {
                return Ok(());
            }
        }
        Err(TtiClientError::ProtocolError("missing 'readyok'".into()))
    }

    /// Query a single legal move from the external TTI engine strictly from `&BotView`.
    pub fn choose_move(
        &mut self,
        view: &BotView,
        movetime_ms: u64,
    ) -> Result<MoveAction, TtiClientError> {
        self.send_line("isready")?;
        let ready_deadline = Instant::now() + HANDSHAKE_TIMEOUT;
        loop {
            let line = self.recv_line_until(ready_deadline, "isready")?;
            if line.trim().eq_ignore_ascii_case("readyok") {
                break;
            }
        }

        self.send_line(&format_position_ttpos_line(view))?;
        self.send_line(&format_go_line(movetime_ms, 1))?;

        let timeout = MOVE_TIMEOUT.max(Duration::from_millis(movetime_ms.saturating_add(2500)));
        let deadline = Instant::now() + timeout;
        for _ in 0..MAX_LINES_PER_STEP {
            let line = self.recv_line_until(deadline, "bestmove")?;
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with("info ") {
                continue;
            }
            if trimmed.to_ascii_lowercase().starts_with("bestmove") {
                let mv = parse_bestmove_line(trimmed)?;
                return validate_move_for_view(mv, view);
            }
        }
        Err(TtiClientError::ProtocolError(
            "exceeded max protocol lines waiting for bestmove".into(),
        ))
    }
}

impl Drop for TtiClient {
    fn drop(&mut self) {
        let _ = writeln!(self.stdin, "quit");
        let _ = self.stdin.flush();
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Output delivered asynchronously by a background AI / TTI worker thread.
#[derive(Debug, Clone)]
pub struct AiDecisionOutcome {
    pub action: MoveAction,
    pub source_label: String,
    pub fallback_notice: Option<String>,
    pub elapsed_ms: u64,
    pub nodes: u64,
}

/// Non-blocking handle for an in-flight background AI decision.
pub struct AiMoveJob {
    rx: Receiver<Option<AiDecisionOutcome>>,
    pub started_at: Instant,
}

impl AiMoveJob {
    pub fn spawn(
        view: BotView,
        catalog: CardCatalog,
        config: SearchConfig,
        external_cmd: Option<String>,
    ) -> Self {
        let (tx, rx) = mpsc::channel();
        let started_at = Instant::now();

        thread::spawn(move || {
            let t0 = Instant::now();
            if let Some(cmd) = external_cmd {
                let movetime = config.movetime_ms.unwrap_or(450);
                match query_external_tti_once(&cmd, &view, movetime) {
                    Ok((action, engine_name)) => {
                        let _ = tx.send(Some(AiDecisionOutcome {
                            action,
                            source_label: format!("TTI:{engine_name}"),
                            fallback_notice: None,
                            elapsed_ms: t0.elapsed().as_millis() as u64,
                            nodes: 0,
                        }));
                        return;
                    }
                    Err(err) => {
                        let res = choose_move(&view, &catalog, &config);
                        let fallback = res
                            .best_move
                            .or_else(|| view.legal_moves().into_iter().next());
                        let out = fallback.map(|action| AiDecisionOutcome {
                            action,
                            source_label: format!("AI:{}", config.difficulty.code()),
                            fallback_notice: Some(format!("TTI fallback ({err})")),
                            elapsed_ms: t0.elapsed().as_millis() as u64,
                            nodes: res.nodes,
                        });
                        let _ = tx.send(out);
                        return;
                    }
                }
            }

            let res = choose_move(&view, &catalog, &config);
            let chosen = res
                .best_move
                .or_else(|| view.legal_moves().into_iter().next());
            let out = chosen.map(|action| AiDecisionOutcome {
                action,
                source_label: format!("AI:{}", config.difficulty.code()),
                fallback_notice: None,
                elapsed_ms: t0.elapsed().as_millis() as u64,
                nodes: res.nodes,
            });
            let _ = tx.send(out);
        });

        Self { rx, started_at }
    }

    pub fn try_poll(&self) -> Option<Option<AiDecisionOutcome>> {
        match self.rx.try_recv() {
            Ok(outcome) => Some(outcome),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(None),
        }
    }
}

fn query_external_tti_once(
    cmd: &str,
    view: &BotView,
    movetime_ms: u64,
) -> Result<(MoveAction, String), TtiClientError> {
    let mut client = TtiClient::spawn(cmd)?;
    let name = client.engine_name.clone();
    let mv = client.choose_move(view, movetime_ms)?;
    Ok((mv, name))
}

/// Non-blocking handle for background fair Multi-PV analysis (`[X]` panel on Tabletop).
pub struct MultiPvJob {
    pub ply_key: (u8, u8),
    rx: Receiver<SearchResult>,
}

impl MultiPvJob {
    pub fn spawn(view: BotView, catalog: CardCatalog, mut config: SearchConfig) -> Self {
        let ply_key = (view.sudden_death_round, view.ply);
        config.multipv = config.multipv.max(3);
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let res = analyze_multipv(&view, &catalog, &config);
            let _ = tx.send(res);
        });
        Self { ply_key, rx }
    }

    pub fn try_poll(&self) -> Option<SearchResult> {
        self.rx.try_recv().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ttt_core::{MatchConfig, MatchState, Owner, RuleFlags};

    #[test]
    fn tti_command_line_and_protocol_parsers_handle_quotes_and_moves() {
        let (prog, args) =
            parse_command_line(r#""C:\Program Files\TTT\ttt-engine.exe" --hash 32"#).unwrap();
        assert_eq!(prog, r"C:\Program Files\TTT\ttt-engine.exe");
        assert_eq!(args, vec!["--hash", "32"]);

        assert!(parse_command_line("").is_err());
        assert!(parse_command_line("\"unterminated").is_err());

        let mv = parse_bestmove_line("bestmove 3@4").unwrap();
        assert_eq!(
            mv,
            MoveAction {
                hand_slot: 3,
                cell: 4
            }
        );
        assert!(parse_bestmove_line("bestmove 0@9").is_err());
        assert!(parse_bestmove_line("info depth 4").is_err());

        assert_eq!(format_go_line(500, 1), "go movetime 500");
        assert_eq!(format_go_line(500, 3), "go movetime 500 multipv 3");
    }

    #[test]
    fn position_ttpos_from_closed_bot_view_masks_opponent_cards() {
        let cfg = MatchConfig {
            rules: RuleFlags::empty(), // Open OFF
            first_turn: Some(Owner::Player),
            ..MatchConfig::default()
        };
        let state = MatchState::new(cfg, [0, 1, 2, 3, 4], [10, 11, 12, 13, 14]).unwrap();
        let view = state.to_bot_view(Owner::Player);
        let line = format_position_ttpos_line(&view);
        assert!(line.starts_with("position ttpos "));
        assert!(line.ends_with("0,1,2,3,4 ?,?,?,?,?"));

        let legal = MoveAction {
            hand_slot: 0,
            cell: 4,
        };
        assert_eq!(validate_move_for_view(legal, &view), Ok(legal));
        assert!(
            validate_move_for_view(
                MoveAction {
                    hand_slot: 7,
                    cell: 4
                },
                &view
            )
            .is_err()
        );
    }
}
