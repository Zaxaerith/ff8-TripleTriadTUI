// SPDX-License-Identifier: GPL-3.0-only
//! Triple Triad TUI (`ttt`) binary entry point:
//! - Crossterm Raw Mode + Alternate Screen + Mouse Capture + DECSET 1004 Focus Change isolation
//! - Panic Hook restoring terminal state cleanly on unexpected unwinds
//! - CLI option parsing (`--lang`, `--theme`, `--assets-dir`, `--data-dir`, `--engine-p2`,
//!   `--preview`, `-V/--version`, `-h/--help`)
//! - Non-blocking 30fps frame-driven main loop (zero `thread::sleep`) running full `App`
//!   (or Wave 1 `PreviewStageApp` when launched with `--preview`).

mod app;
mod data;
mod input;
mod presenter;
mod preview_stage;
mod renderer;
mod storage;
mod theme;
mod tti_client;
mod widgets;

use app::App;
use crossterm::{
    event::{
        self, DisableFocusChange, DisableMouseCapture, EnableFocusChange, EnableMouseCapture,
        Event, KeyEventKind,
    },
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use input::gamepad::GamepadManager;
use preview_stage::PreviewStageApp;
use ratatui::{Terminal, backend::CrosstermBackend};
use std::{
    env,
    io::{self, Stdout, Write},
    path::PathBuf,
    time::{Duration, Instant},
};
use theme::ThemeId;
use ttt_core::Locale;

fn print_version() {
    println!(
        "Triple Triad TUI (ttt) {}\n\
         Copyright (C) 2026 Zaxaerith\n\
         License GPLv3: GNU GPL version 3 only <https://gnu.org/licenses/gpl-3.0.html>.\n\
         This is free software: you are free to change and redistribute it.\n\
         There is NO WARRANTY, to the extent permitted by law.",
        env!("CARGO_PKG_VERSION")
    );
}

fn print_help() {
    println!(
        "Triple Triad TUI (ttt) - Native Rust terminal FFVIII Triple Triad game\n\n\
         USAGE:\n\
         \tttt [OPTIONS]\n\n\
         OPTIONS:\n\
         \t--lang <CODE>       Override startup language (zh-CN | zh-TW | en | ja)\n\
         \t--theme <NAME>      Override theme ({})\n\
         \t--engine-p2 <CMD>   Mount external TTI v1 stdio engine as Red Opponent (e.g. \"ttt-engine\")\n\
         \t--assets-dir <DIR>  Load/hot-reload .px v3 sprites from external directory\n\
         \t--data-dir <DIR>    Override local save/profile data directory\n\
         \t--original-art-only Use only original fallback pixel art\n\
        \t--preview           Launch the standalone 110-card Pixel Gallery (.px v3)\n\
         \t-V, --version       Show version and GNU GPLv3 license notice\n\
         \t-h, --help          Show this help message",
        ThemeId::cli_help_list()
    );
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct CliOptions {
    pub lang: Option<Locale>,
    pub theme: Option<ThemeId>,
    pub engine_p2: Option<String>,
    pub assets_dir: Option<PathBuf>,
    pub data_dir: Option<PathBuf>,
    pub start_preview: bool,
    pub original_art_only: bool,
    pub show_version: bool,
    pub show_help: bool,
}

pub(crate) fn parse_cli_args<I, S>(args: I) -> Result<CliOptions, String>
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    let mut opts = CliOptions::default();
    let mut iter = args.into_iter().map(Into::into);
    while let Some(arg) = iter.next() {
        if let Some(val) = arg.strip_prefix("--lang=") {
            let Some(loc) = Locale::from_cli(val) else {
                return Err(format!(
                    "Unsupported --lang value '{val}' (expected: zh-CN | zh-TW | en | ja)\nRun `ttt --help` for usage."
                ));
            };
            opts.lang = Some(loc);
            continue;
        }
        if let Some(val) = arg.strip_prefix("--theme=") {
            let Some(th) = ThemeId::from_code(val) else {
                return Err(format!(
                    "Unsupported --theme value '{val}' (expected: {})\nRun `ttt --help` for usage.",
                    ThemeId::cli_help_list()
                ));
            };
            opts.theme = Some(th);
            continue;
        }
        if let Some(val) = arg.strip_prefix("--engine-p2=") {
            let trimmed = val.trim();
            if trimmed.is_empty() {
                return Err("Missing command for --engine-p2\nRun `ttt --help` for usage.".into());
            }
            opts.engine_p2 = Some(trimmed.to_string());
            continue;
        }
        if let Some(val) = arg.strip_prefix("--assets-dir=") {
            if val.trim().is_empty() {
                return Err("Missing value for --assets-dir\nRun `ttt --help` for usage.".into());
            }
            opts.assets_dir = Some(PathBuf::from(val));
            continue;
        }
        if let Some(val) = arg.strip_prefix("--data-dir=") {
            if val.trim().is_empty() {
                return Err("Missing value for --data-dir\nRun `ttt --help` for usage.".into());
            }
            opts.data_dir = Some(PathBuf::from(val));
            continue;
        }

        match arg.as_str() {
            "--preview" => opts.start_preview = true,
            "--original-art-only" => opts.original_art_only = true,
            "--lang" => {
                let Some(val) = iter.next() else {
                    return Err(
                        "Missing value for --lang (expected: zh-CN | zh-TW | en | ja)\nRun `ttt --help` for usage."
                            .into(),
                    );
                };
                let Some(loc) = Locale::from_cli(&val) else {
                    return Err(format!(
                        "Unsupported --lang value '{val}' (expected: zh-CN | zh-TW | en | ja)\nRun `ttt --help` for usage."
                    ));
                };
                opts.lang = Some(loc);
            }
            "--theme" => {
                let Some(val) = iter.next() else {
                    return Err(format!(
                        "Missing value for --theme (expected: {})\nRun `ttt --help` for usage.",
                        ThemeId::cli_help_list()
                    ));
                };
                let Some(th) = ThemeId::from_code(&val) else {
                    return Err(format!(
                        "Unsupported --theme value '{val}' (expected: {})\nRun `ttt --help` for usage.",
                        ThemeId::cli_help_list()
                    ));
                };
                opts.theme = Some(th);
            }
            "--engine-p2" => {
                let Some(val) = iter.next() else {
                    return Err(
                        "Missing command for --engine-p2\nRun `ttt --help` for usage.".into(),
                    );
                };
                let trimmed = val.trim();
                if trimmed.is_empty() {
                    return Err(
                        "Missing command for --engine-p2\nRun `ttt --help` for usage.".into(),
                    );
                }
                opts.engine_p2 = Some(trimmed.to_string());
            }
            "--assets-dir" => {
                let Some(val) = iter.next() else {
                    return Err(
                        "Missing value for --assets-dir\nRun `ttt --help` for usage.".into(),
                    );
                };
                opts.assets_dir = Some(PathBuf::from(val));
            }
            "--data-dir" => {
                let Some(val) = iter.next() else {
                    return Err("Missing value for --data-dir\nRun `ttt --help` for usage.".into());
                };
                opts.data_dir = Some(PathBuf::from(val));
            }
            "-V" | "--version" => opts.show_version = true,
            "-h" | "--help" => opts.show_help = true,
            other => {
                return Err(format!(
                    "Unknown option: {other}\nRun `ttt --help` for usage."
                ));
            }
        }
    }
    Ok(opts)
}

fn setup_terminal() -> io::Result<Terminal<CrosstermBackend<Stdout>>> {
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(
        stdout,
        EnterAlternateScreen,
        EnableMouseCapture,
        EnableFocusChange
    )?;
    let backend = CrosstermBackend::new(stdout);
    Terminal::new(backend)
}

fn restore_terminal() {
    let _ = disable_raw_mode();
    let _ = execute!(
        io::stdout(),
        LeaveAlternateScreen,
        DisableMouseCapture,
        DisableFocusChange
    );
}

fn install_panic_hook() {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore_terminal();
        prev(info);
    }));
}

enum ActiveRuntime {
    Full(Box<App>),
    Preview(Box<PreviewStageApp>),
}

impl ActiveRuntime {
    fn sync_gamepad_status(&mut self, style: input::GamepadPromptStyle, name: Option<String>) {
        match self {
            Self::Full(app) => app.sync_gamepad_status(style, name),
            Self::Preview(stage) => stage.sync_gamepad_status(style, name),
        }
    }

    fn on_gamepad_button(&mut self, btn: input::GamepadButtonToken) {
        match self {
            Self::Full(app) => app.on_gamepad_button(btn),
            Self::Preview(stage) => stage.on_gamepad_button(btn),
        }
    }

    fn set_terminal_focused(&mut self, focused: bool) {
        match self {
            Self::Full(app) => app.set_terminal_focused(focused),
            Self::Preview(stage) => stage.set_terminal_focused(focused),
        }
    }

    fn tick(&mut self, dt: Duration) {
        match self {
            Self::Full(app) => app.tick(dt),
            Self::Preview(stage) => stage.tick(dt),
        }
    }

    fn render(&mut self, frame: &mut ratatui::Frame) {
        match self {
            Self::Full(app) => app.render(frame),
            Self::Preview(stage) => stage.render(frame),
        }
    }

    fn on_key(&mut self, key: crossterm::event::KeyEvent) {
        match self {
            Self::Full(app) => app.on_key(key),
            Self::Preview(stage) => stage.on_key(key),
        }
    }

    fn on_mouse(&mut self, mouse: crossterm::event::MouseEvent) {
        match self {
            Self::Full(app) => app.on_mouse(mouse),
            Self::Preview(stage) => stage.on_mouse(mouse),
        }
    }

    fn should_quit(&self) -> bool {
        match self {
            Self::Full(app) => app.should_quit,
            Self::Preview(stage) => stage.should_quit,
        }
    }

    fn take_pending_osc52(&mut self) -> Option<String> {
        match self {
            Self::Full(app) => app.pending_osc52.take(),
            Self::Preview(_) => None,
        }
    }
}

fn main() -> io::Result<()> {
    let opts = match parse_cli_args(env::args().skip(1)) {
        Ok(o) => o,
        Err(msg) => {
            eprintln!("{msg}");
            std::process::exit(2);
        }
    };
    if opts.show_version {
        print_version();
        return Ok(());
    }
    if opts.show_help {
        print_help();
        return Ok(());
    }

    install_panic_hook();
    let mut terminal = setup_terminal()?;
    let mut runtime = if opts.start_preview {
        let storage = crate::storage::Storage::open(opts.data_dir.clone());
        let profile = storage
            .load_career(ttt_core::WorldCatalog::canonical())
            .value;
        let settings = storage.load_settings().value;
        let mut stage = PreviewStageApp::new(
            opts.assets_dir,
            opts.data_dir,
            Some(opts.lang.unwrap_or(settings.locale)),
            Some(opts.theme.unwrap_or(settings.theme)),
        );
        stage.graphics_mode = settings.graphics_mode;
        stage.set_card_back(&profile.exchange.equipped_card_back);
        stage.set_original_art_only(opts.original_art_only || settings.original_art_only);
        stage.set_standalone(true);
        ActiveRuntime::Preview(Box::new(stage))
    } else {
        let mut app = App::new(
            opts.assets_dir,
            opts.data_dir,
            opts.lang,
            opts.theme,
            opts.engine_p2,
        );
        if opts.original_art_only {
            app.set_original_art_only(true);
        }
        ActiveRuntime::Full(Box::new(app))
    };

    let run_result = run_loop(&mut terminal, &mut runtime);
    restore_terminal();
    terminal.show_cursor()?;
    run_result
}

fn run_loop(
    terminal: &mut Terminal<CrosstermBackend<Stdout>>,
    runtime: &mut ActiveRuntime,
) -> io::Result<()> {
    let mut gamepad = GamepadManager::new();
    let mut last_frame = Instant::now();
    let frame_step = Duration::from_millis(33);
    // Default true so legacy terminals that do not emit DECSET 1004 focus events keep working.
    let mut terminal_focused = true;

    loop {
        let now = Instant::now();
        let dt = now.saturating_duration_since(last_frame);
        last_frame = now;

        // Poll native multi-protocol gamepads only when terminal has focus;
        // while unfocused, drain hardware queues without dispatching actions.
        if terminal_focused {
            let pad_buttons = gamepad.poll_buttons(dt);
            runtime.sync_gamepad_status(gamepad.detected_style, gamepad.connected_name.clone());
            for btn in pad_buttons {
                runtime.on_gamepad_button(btn);
            }
        } else {
            gamepad.drain_while_unfocused();
            runtime.sync_gamepad_status(gamepad.detected_style, gamepad.connected_name.clone());
        }

        runtime.set_terminal_focused(terminal_focused);
        runtime.tick(dt);

        terminal.draw(|frame| runtime.render(frame))?;
        if let Some(osc52) = runtime.take_pending_osc52() {
            let mut stdout = io::stdout();
            let _ = stdout.write_all(osc52.as_bytes());
            let _ = stdout.flush();
        }
        if runtime.should_quit() {
            break;
        }

        if event::poll(frame_step)? {
            let mut handle_event = |ev: Event| -> bool {
                match ev {
                    Event::FocusLost => {
                        terminal_focused = false;
                        gamepad.on_focus_lost();
                    }
                    Event::FocusGained => {
                        terminal_focused = true;
                    }
                    Event::Key(key) if key.kind == KeyEventKind::Press => {
                        terminal_focused = true;
                        runtime.on_key(key);
                    }
                    Event::Mouse(mouse) => {
                        terminal_focused = true;
                        runtime.on_mouse(mouse);
                    }
                    Event::Resize(_, _) => {}
                    _ => {}
                }
                runtime.should_quit()
            };
            if handle_event(event::read()?) {
                break;
            }
            while event::poll(Duration::ZERO)? {
                if handle_event(event::read()?) {
                    break;
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_parser_supports_all_flags_including_engine_p2_and_preview() {
        let opts = parse_cli_args([
            "--lang",
            "ja",
            "--theme=esthar-crystal",
            "--engine-p2",
            "ttt-engine --hash 32",
            "--assets-dir",
            "custom/assets",
            "--data-dir=custom/data",
            "--preview",
            "--original-art-only",
        ])
        .expect("valid CLI flags should parse");

        assert_eq!(opts.lang, Some(Locale::Ja));
        assert_eq!(opts.theme, Some(ThemeId::EstharCrystal));
        assert_eq!(opts.engine_p2.as_deref(), Some("ttt-engine --hash 32"));
        assert_eq!(opts.assets_dir, Some(PathBuf::from("custom/assets")));
        assert_eq!(opts.data_dir, Some(PathBuf::from("custom/data")));
        assert!(opts.start_preview);
        assert!(opts.original_art_only);
        assert!(parse_cli_args(["--audio"]).is_err());
        assert!(parse_cli_args(["--no-audio"]).is_err());

        let eq_engine = parse_cli_args(["--engine-p2=python bot.py"]).unwrap();
        assert_eq!(eq_engine.engine_p2.as_deref(), Some("python bot.py"));

        assert!(parse_cli_args(["--engine-p2", "   "]).is_err());
        assert!(parse_cli_args(["--engine-p2="]).is_err());
        assert!(parse_cli_args(["--theme", "unknown-theme"]).is_err());
        assert!(parse_cli_args(["--lang", "fr"]).is_err());
        assert!(parse_cli_args(["--unknown-flag"]).is_err());
    }
}
