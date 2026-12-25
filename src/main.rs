pub mod app;
pub mod cli;
pub mod config;
pub mod domain;
pub mod editor;
pub mod nvim;
pub mod ui;
pub mod vim;

use std::io::{self, Write};

use anyhow::Result;
use clap::Parser;
use crossterm::{
    cursor,
    event::{DisableBracketedPaste, EnableBracketedPaste},
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use ratatui::{Terminal, backend::CrosstermBackend};

use app::{App, run_event_loop};
use cli::Cli;
use config::ConfigStore;
use nvim::NvimSession;

struct TerminalCleanupGuard;

impl Drop for TerminalCleanupGuard {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let _ = execute!(
            io::stderr(),
            DisableBracketedPaste,
            LeaveAlternateScreen,
            cursor::SetCursorStyle::DefaultUserShape,
            cursor::Show
        );
    }
}

fn install_panic_hook() {
    let original_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic_info| {
        let _ = disable_raw_mode();
        let _ = execute!(
            io::stderr(),
            DisableBracketedPaste,
            LeaveAlternateScreen,
            cursor::SetCursorStyle::DefaultUserShape,
            cursor::Show
        );
        original_hook(panic_info);
    }));
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let config_store = ConfigStore::resolve(cli.vimrc.clone());
    // 起動エラーを通常の画面に表示できるよう、代替画面へ切り替える前に起動する
    let nvim = cli
        .nvim
        .then(|| NvimSession::spawn(&[], config_store.nvim_lua()))
        .transpose()?;
    let mut app = App::new(&cli, config_store);
    app.nvim = nvim;

    install_panic_hook();

    enable_raw_mode()?;
    let mut stderr = io::stderr();
    execute!(stderr, EnterAlternateScreen, EnableBracketedPaste)?;
    let _guard = TerminalCleanupGuard;

    let backend = CrosstermBackend::new(stderr);
    let mut terminal = Terminal::new(backend)?;

    let run_result = run_event_loop(&mut terminal, &mut app).await;

    // --print 指定時の stdout 出力前にターミナル画面を確実に復元する
    drop(terminal);
    drop(_guard);

    run_result?;

    if cli.print {
        let output = app.formatted_tree_text();
        if !output.is_empty() {
            let mut stdout = io::stdout().lock();
            writeln!(stdout, "{output}")?;
        }
    }

    Ok(())
}
