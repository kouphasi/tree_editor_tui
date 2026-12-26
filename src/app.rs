use std::{fs, io, time::Duration};

use anyhow::{Result, bail};
use crossterm::{
    cursor::SetCursorStyle,
    event::{Event, EventStream, KeyCode, KeyEvent, KeyEventKind, KeyModifiers},
    execute,
};
use futures::StreamExt;
use ratatui::{Terminal, backend::Backend};
use rmpv::Value;
use tokio::time::Instant;

use crate::{
    cli::Cli,
    config::{AppConfig, ConfigStore},
    domain::{Tree, TreeLine, format_tree_lines, lines_to_text, parse_tree_with_source_lines},
    editor::{EditorBuffer, History, Pos, buffer::char_len},
    nvim::{NvimEvent, NvimSession, grid::CursorShape},
    ui::{
        modals::{VimModalFocus, VimSettingsModalState},
        render_app,
    },
    vim::{VimEffect, VimEngine},
};

const CHORD_TIMEOUT: Duration = Duration::from_millis(500);
const TOAST_DURATION: Duration = Duration::from_millis(2000);
const STATUS_DURATION: Duration = Duration::from_millis(2800);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaneFocus {
    Editor,
    Preview,
}

/// コピー操作の結果。プレビュー中央に一定時間表示する
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyToast {
    Copied { lines: usize },
    Empty,
    Failed,
}

#[derive(Debug, Clone)]
pub enum ActiveModal {
    None,
    Help,
    VimSettings(VimSettingsModalState),
}

pub struct App {
    pub buffer: EditorBuffer,
    pub history: History,
    pub vim: VimEngine,
    pub vimrc_source: String,
    /// `--nvim` 指定時のみ。`buffer` には Neovim 側の本文の写しが入る
    pub nvim: Option<NvimSession>,
    pub focus: PaneFocus,
    pub modal: ActiveModal,
    pub tree: Tree,
    pub tree_lines: Vec<TreeLine>,
    pub tree_source_lines: Vec<usize>,
    pub preview_scroll_row: usize,
    pub copy_toast: Option<CopyToast>,
    pub status_message: Option<String>,
    pub should_quit: bool,
    config_store: ConfigStore,
    last_synced_text: String,
    pub chord_deadline: Option<Instant>,
    pub toast_deadline: Option<Instant>,
    pub status_deadline: Option<Instant>,
}

impl App {
    pub fn new(cli: &Cli, config_store: ConfigStore) -> Self {
        let saved_cfg = config_store.load_config();
        let vim_enabled = if cli.vim {
            true
        } else if cli.no_vim {
            false
        } else {
            saved_cfg.vim_enabled
        };
        let vimrc_source = config_store.load_vimrc();

        let mut buffer = EditorBuffer::new();
        let mut vim = VimEngine::new();
        vim.apply_vimrc(&vimrc_source, &mut buffer);
        vim.set_enabled(vim_enabled, &mut buffer);

        Self {
            buffer,
            history: History::new(),
            vim,
            vimrc_source,
            nvim: None,
            focus: PaneFocus::Editor,
            modal: ActiveModal::None,
            tree: Vec::new(),
            tree_lines: Vec::new(),
            tree_source_lines: Vec::new(),
            preview_scroll_row: 0,
            copy_toast: None,
            status_message: None,
            should_quit: false,
            config_store,
            last_synced_text: String::new(),
            chord_deadline: None,
            toast_deadline: None,
            status_deadline: None,
        }
    }

    pub fn new_for_test() -> Self {
        let cli = Cli {
            print: false,
            vim: true,
            no_vim: false,
            vimrc: None,
            nvim: false,
        };
        let mut app = Self::new(&cli, ConfigStore::in_memory());
        app.vim = app
            .vim
            .with_clipboard_provider(Box::new(crate::vim::clipboard::MemoryClipboard::new()));
        app
    }

    pub fn sync_tree_if_needed(&mut self) {
        let current = self.buffer.text();
        if current != self.last_synced_text {
            let (tree, source_lines) = parse_tree_with_source_lines(&current);
            self.tree_lines = format_tree_lines(&tree);
            self.tree_source_lines = source_lines;
            self.tree = tree;
            self.last_synced_text = current;
        }
    }

    pub fn formatted_tree_text(&self) -> String {
        lines_to_text(&self.tree_lines)
    }

    pub fn handle_terminal_event(&mut self, event: Event) {
        match event {
            Event::Key(key) if key.kind != KeyEventKind::Release => {
                self.handle_key(key);
                self.sync_tree_if_needed();
            }
            Event::Paste(data) => {
                self.handle_paste(&data);
                self.sync_tree_if_needed();
            }
            Event::Resize(_, _) => {}
            _ => {}
        }
    }

    pub fn on_chord_timeout(&mut self) {
        self.chord_deadline = None;
        let effect = self
            .vim
            .flush_pending_keymap(&mut self.buffer, &mut self.history);
        self.apply_vim_effect(effect);
        self.sync_tree_if_needed();
    }

    pub fn on_toast_timeout(&mut self) {
        self.toast_deadline = None;
        self.copy_toast = None;
    }

    pub fn on_status_timeout(&mut self) {
        self.status_deadline = None;
        self.status_message = None;
    }

    fn set_status(&mut self, msg: impl Into<String>) {
        self.status_message = Some(msg.into());
        self.status_deadline = Some(Instant::now() + STATUS_DURATION);
    }

    /// コピーに失敗したときだけ false を返す（空のツリーは失敗とみなさない）
    pub fn copy_tree_to_clipboard(&mut self) -> bool {
        let tree_text = self.formatted_tree_text();
        let toast = if tree_text.is_empty() {
            CopyToast::Empty
        } else if self.vim.clipboard.write_direct(&tree_text) {
            CopyToast::Copied {
                lines: self.tree_lines.len(),
            }
        } else {
            CopyToast::Failed
        };
        self.copy_toast = Some(toast);
        self.toast_deadline = Some(Instant::now() + TOAST_DURATION);
        toast != CopyToast::Failed
    }

    /// コピーまたは書き出しに失敗したときだけ false を返す
    fn write_tree_or_copy(&mut self, path: Option<String>) -> bool {
        match path {
            None => self.copy_tree_to_clipboard(),
            Some(p) => {
                let mut content = self.formatted_tree_text();
                if !content.is_empty() && !content.ends_with('\n') {
                    content.push('\n');
                }
                match fs::write(&p, content) {
                    Ok(()) => {
                        self.set_status(format!("\"{p}\" にツリー図を保存しました"));
                        true
                    }
                    Err(e) => {
                        self.set_status(format!("保存エラー ({p}): {e}"));
                        false
                    }
                }
            }
        }
    }

    fn persist_settings(&self) {
        self.config_store.save_config(&AppConfig {
            vim_enabled: self.vim.enabled,
        });
    }

    fn open_vim_settings(&mut self) {
        if self.nvim.is_some() {
            self.set_status("--nvim の設定は Neovim の設定ファイルか nvim.lua に書いてください");
            return;
        }
        self.modal = ActiveModal::VimSettings(VimSettingsModalState::new(
            self.vim.enabled,
            &self.vimrc_source,
        ));
    }

    fn save_vim_settings(&mut self) {
        let ActiveModal::VimSettings(state) = &self.modal else {
            return;
        };
        let new_enabled = state.enabled;
        let new_vimrc = state.buffer.text();
        self.modal = ActiveModal::None;

        self.vimrc_source = new_vimrc.clone();
        let (_, failed) = self.vim.apply_vimrc(&self.vimrc_source, &mut self.buffer);
        self.vim.set_enabled(new_enabled, &mut self.buffer);
        self.persist_settings();
        self.config_store.save_vimrc(&self.vimrc_source);

        if failed.is_empty() {
            self.set_status("Vim 設定を保存・適用しました");
        } else {
            self.set_status(format!("一部コマンドの適用に失敗: {}", failed[0]));
        }
    }

    fn handle_paste(&mut self, data: &str) {
        match &mut self.modal {
            ActiveModal::VimSettings(state) => {
                state.buffer.insert_str_raw(data);
                state.refresh_parsed();
            }
            ActiveModal::Help => {}
            ActiveModal::None => {
                if self.focus != PaneFocus::Editor {
                    return;
                }
                if let Some(nvim) = &self.nvim {
                    nvim.paste(data);
                } else {
                    self.vim
                        .handle_paste(data, &mut self.buffer, &mut self.history);
                }
            }
        }
    }

    fn handle_key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);

        // 1. 最優先グローバルショートカット
        if ctrl && matches!(key.code, KeyCode::Char('q') | KeyCode::Char('Q')) {
            self.should_quit = true;
            return;
        }

        // 2. モーダルが開いている場合はモーダル内でキーを処理
        match &self.modal {
            ActiveModal::Help => {
                self.handle_help_modal_key(key);
                return;
            }
            ActiveModal::VimSettings(_) => {
                self.handle_vim_modal_key(key);
                return;
            }
            ActiveModal::None => {}
        }

        if self.nvim.is_some() && self.focus == PaneFocus::Editor && !is_reserved_in_nvim(&key) {
            if let Some(nvim) = &self.nvim {
                nvim.send_key(key);
            }
            return;
        }

        // 3. モーダル非表示時の共通ショートカット
        if is_alt_copy_key(&key) {
            self.copy_tree_to_clipboard();
            return;
        }
        match key.code {
            KeyCode::F(1) => {
                self.modal = ActiveModal::Help;
                return;
            }
            KeyCode::F(3) => {
                self.open_vim_settings();
                return;
            }
            KeyCode::Char('v') if alt => {
                self.open_vim_settings();
                return;
            }
            KeyCode::Char('y') if ctrl => {
                self.copy_tree_to_clipboard();
                return;
            }
            KeyCode::Right if alt => {
                self.focus = PaneFocus::Preview;
                return;
            }
            KeyCode::Left if alt => {
                self.focus = PaneFocus::Editor;
                return;
            }
            _ => {}
        }

        // 4. フォーカスペイン別の処理
        match self.focus {
            PaneFocus::Preview => self.handle_preview_key(key),
            PaneFocus::Editor => {
                self.chord_deadline = None;
                let effect = self
                    .vim
                    .handle_key_event(key, &mut self.buffer, &mut self.history);
                self.apply_vim_effect(effect);
            }
        }
    }

    pub fn handle_nvim_message(&mut self, message: Option<Value>) -> Result<()> {
        let mut next = Some(message);
        // 届いている分をまとめて処理し、再描画の回数を抑える
        while let Some(message) = next {
            let Some(nvim) = &mut self.nvim else {
                return Ok(());
            };
            let event = nvim.process(message);
            next = nvim.try_recv().map(Some);
            if let Some(event) = event {
                self.apply_nvim_event(event)?;
            }
        }
        self.sync_tree_if_needed();
        Ok(())
    }

    fn apply_nvim_event(&mut self, event: NvimEvent) -> Result<()> {
        let Some(nvim) = &self.nvim else {
            return Ok(());
        };
        match event {
            NvimEvent::TextChanged | NvimEvent::CursorMoved => {
                if event == NvimEvent::TextChanged {
                    self.buffer.set_text(&nvim.lines.join("\n"));
                }
                self.buffer.set_cursor(Pos {
                    row: nvim.cursor_row,
                    col: 0,
                });
            }
            NvimEvent::Write { request_id, path } => {
                self.sync_tree_if_needed();
                let ok = self.write_tree_or_copy(path);
                if let Some(nvim) = &self.nvim {
                    nvim.reply(request_id, ok);
                }
            }
            NvimEvent::Copy => {
                self.sync_tree_if_needed();
                self.copy_tree_to_clipboard();
            }
            NvimEvent::OpenHelp => {
                self.modal = ActiveModal::Help;
            }
            NvimEvent::Error(msg) => self.set_status(format!("Neovim: {msg}")),
            NvimEvent::Exited => {
                if !nvim.ready {
                    bail!(
                        "Neovim が起動途中で終了しました。`nvim` 単体で起動できるか確認してください"
                    );
                }
                self.should_quit = true;
            }
        }
        Ok(())
    }

    fn apply_vim_effect(&mut self, effect: VimEffect) {
        match effect {
            VimEffect::None => {}
            VimEffect::PendingChord => {
                self.chord_deadline = Some(Instant::now() + CHORD_TIMEOUT);
            }
            VimEffect::Quit => {
                self.should_quit = true;
            }
            VimEffect::SaveAndQuit(path) => {
                self.write_tree_or_copy(path);
                self.should_quit = true;
            }
            VimEffect::Write(path) => {
                self.write_tree_or_copy(path);
            }
            VimEffect::CopyTree => {
                self.copy_tree_to_clipboard();
            }
            VimEffect::OpenVimSettings => {
                self.open_vim_settings();
            }
            VimEffect::OpenHelp => {
                self.modal = ActiveModal::Help;
            }
            VimEffect::StatusMessage(msg) => {
                self.set_status(msg);
            }
        }
    }

    fn handle_preview_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc
            | KeyCode::Tab
            | KeyCode::Left
            | KeyCode::Char('h')
            | KeyCode::Char('i') => {
                self.focus = PaneFocus::Editor;
            }
            KeyCode::Char('?') => {
                self.modal = ActiveModal::Help;
            }
            KeyCode::Char('y') | KeyCode::Enter => {
                self.copy_tree_to_clipboard();
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.preview_scroll_row = self.preview_scroll_row.saturating_add(1);
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.preview_scroll_row = self.preview_scroll_row.saturating_sub(1);
            }
            KeyCode::PageDown | KeyCode::Char('d')
                if key.modifiers.contains(KeyModifiers::CONTROL)
                    || key.code == KeyCode::PageDown =>
            {
                self.preview_scroll_row = self.preview_scroll_row.saturating_add(15);
            }
            KeyCode::PageUp | KeyCode::Char('u')
                if key.modifiers.contains(KeyModifiers::CONTROL) || key.code == KeyCode::PageUp =>
            {
                self.preview_scroll_row = self.preview_scroll_row.saturating_sub(15);
            }
            KeyCode::Home | KeyCode::Char('g') => {
                self.preview_scroll_row = 0;
            }
            KeyCode::End | KeyCode::Char('G') => {
                self.preview_scroll_row = self.tree_lines.len();
            }
            KeyCode::Char('q') => {
                self.should_quit = true;
            }
            _ => {}
        }
    }

    fn handle_help_modal_key(&mut self, key: KeyEvent) {
        if matches!(
            key.code,
            KeyCode::Esc
                | KeyCode::Enter
                | KeyCode::Char('q')
                | KeyCode::Char('?')
                | KeyCode::Char(' ')
                | KeyCode::F(1)
        ) {
            self.modal = ActiveModal::None;
        }
    }

    fn handle_vim_modal_key(&mut self, key: KeyEvent) {
        if key.code == KeyCode::Esc {
            self.modal = ActiveModal::None;
            return;
        }
        if key.modifiers.contains(KeyModifiers::CONTROL)
            && matches!(key.code, KeyCode::Char('s') | KeyCode::Char('S'))
        {
            self.save_vim_settings();
            return;
        }

        enum ModalAction {
            None,
            Save,
            Cancel,
        }
        let mut action = ModalAction::None;

        if let ActiveModal::VimSettings(state) = &mut self.modal {
            match key.code {
                KeyCode::Tab => {
                    state.focus = state.focus.next();
                }
                KeyCode::BackTab => {
                    state.focus = state.focus.prev();
                }
                _ => match state.focus {
                    VimModalFocus::Toggle => {
                        if matches!(key.code, KeyCode::Char(' ') | KeyCode::Enter) {
                            state.enabled = !state.enabled;
                        }
                    }
                    VimModalFocus::SaveButton => {
                        if matches!(key.code, KeyCode::Char(' ') | KeyCode::Enter) {
                            action = ModalAction::Save;
                        } else if key.code == KeyCode::Left {
                            state.focus = VimModalFocus::CancelButton;
                        }
                    }
                    VimModalFocus::CancelButton => {
                        if matches!(key.code, KeyCode::Char(' ') | KeyCode::Enter) {
                            action = ModalAction::Cancel;
                        } else if key.code == KeyCode::Right {
                            state.focus = VimModalFocus::SaveButton;
                        }
                    }
                    VimModalFocus::VimrcEditor => {
                        let mut changed = false;
                        match key.code {
                            KeyCode::Left => state.buffer.move_left(1),
                            KeyCode::Right => state.buffer.move_right(1, false),
                            KeyCode::Up => state.buffer.move_up(1, false),
                            KeyCode::Down => state.buffer.move_down(1, false),
                            KeyCode::Home => state.buffer.set_cursor(Pos {
                                row: state.buffer.cursor().row,
                                col: 0,
                            }),
                            KeyCode::End => {
                                let r = state.buffer.cursor().row;
                                state.buffer.set_cursor(Pos {
                                    row: r,
                                    col: char_len(state.buffer.line(r)),
                                });
                            }
                            KeyCode::Enter => {
                                state.buffer.insert_newline_raw();
                                changed = true;
                            }
                            KeyCode::Backspace => {
                                state.buffer.backspace();
                                changed = true;
                            }
                            KeyCode::Delete => {
                                state.buffer.delete_char_forward();
                                changed = true;
                            }
                            KeyCode::Char(c)
                                if !key
                                    .modifiers
                                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                            {
                                state.buffer.insert_char(c);
                                changed = true;
                            }
                            _ => {}
                        }
                        if changed {
                            state.refresh_parsed();
                        }
                    }
                },
            }
        }

        match action {
            ModalAction::Save => self.save_vim_settings(),
            ModalAction::Cancel => self.modal = ActiveModal::None,
            ModalAction::None => {}
        }
    }
}

/// `Alt+c` によるコピー操作かどうか。
/// macOS で Option を Meta として送らない端末では `Option+c` が `ç`（`Option+Shift+c` は `Ç`）として届く。
fn is_alt_copy_key(key: &KeyEvent) -> bool {
    if key.modifiers.contains(KeyModifiers::CONTROL) {
        return false;
    }
    match key.code {
        KeyCode::Char('c' | 'C') => key.modifiers.contains(KeyModifiers::ALT),
        KeyCode::Char('ç' | 'Ç') => true,
        _ => false,
    }
}

/// Neovim に渡さず、アプリのショートカットとして扱うキー
fn is_reserved_in_nvim(key: &KeyEvent) -> bool {
    if is_alt_copy_key(key) {
        return true;
    }
    match key.code {
        KeyCode::F(1) => true,
        KeyCode::Left | KeyCode::Right => key.modifiers.contains(KeyModifiers::ALT),
        _ => false,
    }
}

async fn recv_nvim(nvim: &mut Option<NvimSession>) -> Option<Value> {
    match nvim {
        Some(nvim) => nvim.recv().await,
        None => std::future::pending().await,
    }
}

pub async fn run_event_loop<B: Backend>(terminal: &mut Terminal<B>, app: &mut App) -> Result<()> {
    let mut events = EventStream::new();
    let mut cursor_shape = None;

    loop {
        terminal.draw(|frame| render_app(frame, app))?;

        if app.should_quit {
            break;
        }

        if let Some(nvim) = &app.nvim
            && cursor_shape != Some(nvim.screen.cursor_shape)
        {
            let shape = nvim.screen.cursor_shape;
            cursor_shape = Some(shape);
            let style = match shape {
                CursorShape::Block => SetCursorStyle::SteadyBlock,
                CursorShape::Vertical => SetCursorStyle::SteadyBar,
                CursorShape::Horizontal => SetCursorStyle::SteadyUnderScore,
            };
            execute!(io::stderr(), style)?;
        }

        let chord_deadline = app.chord_deadline;
        let toast_deadline = app.toast_deadline;
        let status_deadline = app.status_deadline;

        tokio::select! {
            maybe_ev = events.next() => {
                match maybe_ev {
                    Some(Ok(ev)) => app.handle_terminal_event(ev),
                    Some(Err(e)) => return Err(io::Error::other(e).into()),
                    None => break,
                }
            }
            message = recv_nvim(&mut app.nvim) => app.handle_nvim_message(message)?,
            () = async {
                if let Some(d) = chord_deadline {
                    tokio::time::sleep_until(d).await;
                }
            }, if chord_deadline.is_some() => {
                app.on_chord_timeout();
            }
            () = async {
                if let Some(d) = toast_deadline {
                    tokio::time::sleep_until(d).await;
                }
            }, if toast_deadline.is_some() => {
                app.on_toast_timeout();
            }
            () = async {
                if let Some(d) = status_deadline {
                    tokio::time::sleep_until(d).await;
                }
            }, if status_deadline.is_some() => {
                app.on_status_timeout();
            }
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use ratatui::backend::TestBackend;
    use unicode_width::UnicodeWidthStr;

    fn buffer_to_screen_text(buf: &ratatui::buffer::Buffer) -> String {
        let mut out = String::new();
        for y in 0..buf.area.height {
            let mut x = 0;
            while x < buf.area.width {
                let sym = buf[(x, y)].symbol();
                out.push_str(sym);
                let w = UnicodeWidthStr::width(sym).max(1) as u16;
                x += w;
            }
            out.push('\n');
        }
        out
    }

    #[test]
    fn renders_realtime_tree_preview_from_editor_input() {
        let mut app = App::new_for_test();
        app.handle_terminal_event(Event::Paste(
            "src/\n  components/\n    Button.tsx\n  App.tsx\nREADME.md".into(),
        ));

        assert_eq!(
            app.formatted_tree_text(),
            [
                "src/",
                "├── components/",
                "│   └── Button.tsx",
                "└── App.tsx",
                "README.md",
            ]
            .join("\n")
        );

        let backend = TestBackend::new(100, 24);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| render_app(frame, &mut app)).unwrap();

        let screen = buffer_to_screen_text(terminal.backend().buffer());

        assert!(screen.contains("Directory Tree Editor"));
        assert!(screen.contains("2 フォルダ · 3 ファイル"));
        assert!(screen.contains("├── components/"));
        assert!(screen.contains("│   └── Button.tsx"));
        assert!(screen.contains("5 行"));
    }

    #[test]
    fn vim_settings_modal_parses_and_applies_vimrc() {
        let mut app = App::new_for_test();
        app.handle_key(KeyEvent::new(KeyCode::F(3), KeyModifiers::NONE));
        assert!(matches!(app.modal, ActiveModal::VimSettings(_)));

        app.handle_paste("let mapleader = \" \"\nnnoremap H ^\nsyntax on");
        if let ActiveModal::VimSettings(state) = &app.modal {
            assert_eq!(state.parsed.commands, vec!["nnoremap H ^"]);
            assert_eq!(state.parsed.skipped.len(), 1);
            assert_eq!(state.parsed.skipped[0].line, 3);
        } else {
            panic!("expected VimSettings modal");
        }

        // Ctrl+s で保存・適用
        app.handle_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL));
        assert!(matches!(app.modal, ActiveModal::None));
        assert!(
            app.vim
                .keymaps
                .has_prefix_in_context(crate::vim::keymap::MapContext::Normal, "H")
        );
    }

    #[test]
    fn copy_shows_result_over_preview_even_on_narrow_screen() {
        let mut app = App::new_for_test();
        let mut terminal = Terminal::new(TestBackend::new(60, 12)).unwrap();
        let mut press_copy = |app: &mut App| {
            app.handle_terminal_event(Event::Key(KeyEvent::new(
                KeyCode::Char('c'),
                KeyModifiers::ALT,
            )));
            terminal.draw(|frame| render_app(frame, app)).unwrap();
            buffer_to_screen_text(terminal.backend().buffer())
        };

        assert!(press_copy(&mut app).contains("コピーする内容がありません"));

        type_keys(&mut app, "isrc/\na.rs");
        let screen = press_copy(&mut app);
        assert!(screen.contains("✓ コピーしました（2 行）"), "{screen}");

        app.on_toast_timeout();
        terminal.draw(|frame| render_app(frame, &mut app)).unwrap();
        let screen = buffer_to_screen_text(terminal.backend().buffer());
        assert!(!screen.contains("コピーしました"));
    }

    #[test]
    fn alt_copy_handles_macos_option_c_and_uppercase() {
        let mut app = App::new_for_test();
        let mut terminal = Terminal::new(TestBackend::new(60, 12)).unwrap();
        type_keys(&mut app, "isrc/\na.rs");

        for key in [
            KeyEvent::new(KeyCode::Char('ç'), KeyModifiers::NONE),
            KeyEvent::new(KeyCode::Char('ç'), KeyModifiers::ALT),
            KeyEvent::new(KeyCode::Char('Ç'), KeyModifiers::SHIFT),
            KeyEvent::new(KeyCode::Char('C'), KeyModifiers::ALT | KeyModifiers::SHIFT),
        ] {
            assert!(is_reserved_in_nvim(&key), "key={key:?}");
            app.on_toast_timeout();
            app.handle_terminal_event(Event::Key(key));
            terminal.draw(|frame| render_app(frame, &mut app)).unwrap();
            let screen = buffer_to_screen_text(terminal.backend().buffer());
            assert!(
                screen.contains("✓ コピーしました（2 行）"),
                "key={key:?}\n{screen}"
            );
            assert_eq!(app.buffer.text(), "src/\n\ta.rs");
        }

        // Ctrl 併用の Alt+c や通常の c はコピーショートカットにならない
        assert!(!is_alt_copy_key(&KeyEvent::new(
            KeyCode::Char('c'),
            KeyModifiers::NONE
        )));
        assert!(!is_alt_copy_key(&KeyEvent::new(
            KeyCode::Char('c'),
            KeyModifiers::CONTROL | KeyModifiers::ALT
        )));
    }

    #[tokio::test]
    async fn nvim_alt_copy_and_macos_option_c_show_toast() {
        let Some((mut app, mut terminal)) = nvim_app() else {
            return;
        };
        pump_until(&mut app, &mut terminal, |app, _| {
            app.nvim.as_ref().unwrap().ready
        })
        .await;

        type_keys(&mut app, "isrc/\n  a.rs");
        pump_until(&mut app, &mut terminal, |app, _| {
            app.formatted_tree_text() == "src/\n└── a.rs"
        })
        .await;

        // 挿入モードのまま Option+c (ç) や Alt+c を押しても Neovim に文字が入らずコピー通知が出る
        for key in [
            KeyEvent::new(KeyCode::Char('ç'), KeyModifiers::NONE),
            KeyEvent::new(KeyCode::Char('c'), KeyModifiers::ALT),
        ] {
            app.on_toast_timeout();
            app.handle_terminal_event(Event::Key(key));
            terminal.draw(|frame| render_app(frame, &mut app)).unwrap();
            let screen = buffer_to_screen_text(terminal.backend().buffer());
            assert!(
                screen.contains("✓ コピーしました（2 行）"),
                "key={key:?}\n{screen}"
            );
        }
        assert_eq!(app.buffer.text(), "src/\n  a.rs");
    }

    /// ユーザー設定を読まない Neovim をつないだ App。nvim がない環境では None を返す
    fn nvim_app() -> Option<(App, Terminal<TestBackend>)> {
        nvim_app_with_config(None)
    }

    fn nvim_app_with_config(config: Option<&Path>) -> Option<(App, Terminal<TestBackend>)> {
        let session = match NvimSession::spawn(&["--clean"], config) {
            Ok(session) => session,
            Err(e) => {
                eprintln!("skip: {e}");
                return None;
            }
        };
        let mut app = App::new_for_test();
        app.nvim = Some(session);
        Some((app, Terminal::new(TestBackend::new(100, 24)).unwrap()))
    }

    async fn pump_until(
        app: &mut App,
        terminal: &mut Terminal<TestBackend>,
        cond: impl Fn(&App, &str) -> bool,
    ) {
        let mut screen = String::new();
        let result = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                terminal.draw(|frame| render_app(frame, app)).unwrap();
                screen = buffer_to_screen_text(terminal.backend().buffer());
                if cond(app, &screen) {
                    break;
                }
                let message = recv_nvim(&mut app.nvim).await;
                app.handle_nvim_message(message).unwrap();
            }
        })
        .await;
        assert!(result.is_ok(), "timed out; screen:\n{screen}");
    }

    fn type_keys(app: &mut App, text: &str) {
        for c in text.chars() {
            let code = match c {
                '\n' => KeyCode::Enter,
                '\x1b' => KeyCode::Esc,
                '\t' => KeyCode::Tab,
                c => KeyCode::Char(c),
            };
            app.handle_terminal_event(Event::Key(KeyEvent::new(code, KeyModifiers::NONE)));
        }
    }

    #[tokio::test]
    async fn nvim_edits_update_preview_and_wq_writes_tree() {
        let Some((mut app, mut terminal)) = nvim_app() else {
            return;
        };
        pump_until(&mut app, &mut terminal, |app, _| {
            app.nvim.as_ref().unwrap().ready
        })
        .await;

        type_keys(&mut app, "isrc/\n  日本語.ts\nREADME.md\x1b");
        pump_until(&mut app, &mut terminal, |app, screen| {
            app.formatted_tree_text() == "src/\n├── 日本語.ts\n└── README.md"
                && screen.contains("  日本語.ts")
        })
        .await;

        // autoindent で入った字下げを戻し、貼り付けも反映されることを確認する
        type_keys(&mut app, "0D");
        app.handle_terminal_event(Event::Paste("LICENSE\ndocs/".into()));
        let expected = "src/\n└── 日本語.ts\nLICENSE\ndocs/";
        pump_until(&mut app, &mut terminal, |app, _| {
            app.formatted_tree_text() == expected && app.buffer.cursor().row == 3
        })
        .await;

        let path = std::env::temp_dir().join(format!("tree_editor_tui_{}.txt", std::process::id()));
        // 終了直前の変更も取りこぼさない
        type_keys(&mut app, &format!("ox\x1b:wq {}\n", path.display()));
        pump_until(&mut app, &mut terminal, |app, _| app.should_quit).await;
        let written = fs::read_to_string(&path).unwrap();
        fs::remove_file(&path).unwrap();
        assert_eq!(written, format!("{expected}\nx\n"));
    }

    #[tokio::test]
    async fn nvim_applies_editor_specific_lua() {
        let path = std::env::temp_dir().join(format!("tree_editor_tui_{}.lua", std::process::id()));
        // 途中でエラーになっても、それまでの設定は有効で編集を続けられる
        fs::write(
            &path,
            "vim.bo.shiftwidth = 2\nvim.bo.expandtab = true\nvim.bo.tabstop = 2\nerror('boom')\n",
        )
        .unwrap();
        let Some((mut app, mut terminal)) = nvim_app_with_config(Some(&path)) else {
            fs::remove_file(&path).unwrap();
            return;
        };
        pump_until(&mut app, &mut terminal, |_, screen| screen.contains("boom")).await;
        fs::remove_file(&path).unwrap();

        type_keys(&mut app, "\nisrc/\n\tmain.rs\x1b");
        pump_until(&mut app, &mut terminal, |app, _| {
            app.buffer.text() == "src/\n  main.rs"
                && app.formatted_tree_text() == "src/\n└── main.rs"
        })
        .await;
    }

    #[tokio::test]
    async fn nvim_keeps_running_when_write_fails() {
        let Some((mut app, mut terminal)) = nvim_app() else {
            return;
        };
        pump_until(&mut app, &mut terminal, |app, _| {
            app.nvim.as_ref().unwrap().ready
        })
        .await;
        type_keys(&mut app, "ia\x1b:wq /nonexistent-dir/tree.txt\n");
        pump_until(&mut app, &mut terminal, |app, screen| {
            app.status_message
                .as_deref()
                .is_some_and(|m| m.starts_with("保存エラー"))
                && screen.contains("E37")
        })
        .await;
        assert!(!app.should_quit);

        type_keys(&mut app, "\n:q!\n");
        pump_until(&mut app, &mut terminal, |app, _| app.should_quit).await;
    }

    #[test]
    fn vim_ex_commands_y_and_h_copy_and_open_help() {
        let mut app = App::new_for_test();
        let mut terminal = Terminal::new(TestBackend::new(80, 16)).unwrap();

        type_keys(&mut app, "isrc/\na.rs\x1b:y\n");
        terminal.draw(|frame| render_app(frame, &mut app)).unwrap();
        let screen = buffer_to_screen_text(terminal.backend().buffer());
        assert!(screen.contains("✓ コピーしました（2 行）"), "{screen}");
        assert_eq!(app.buffer.text(), "src/\n\ta.rs");

        type_keys(&mut app, ":h\n");
        assert!(matches!(app.modal, ActiveModal::Help));

        app.handle_terminal_event(Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)));
        assert!(matches!(app.modal, ActiveModal::None));
    }

    #[tokio::test]
    async fn nvim_ex_commands_y_and_h_copy_and_open_help() {
        let Some((mut app, mut terminal)) = nvim_app() else {
            return;
        };
        pump_until(&mut app, &mut terminal, |app, _| {
            app.nvim.as_ref().unwrap().ready
        })
        .await;

        type_keys(&mut app, "isrc/\n  a.rs\x1b");
        pump_until(&mut app, &mut terminal, |app, _| {
            app.formatted_tree_text() == "src/\n└── a.rs"
        })
        .await;

        // :y でコピー通知が出て、バッファや Neovim 状態は変わらない
        type_keys(&mut app, ":y\n");
        pump_until(&mut app, &mut terminal, |app, screen| {
            app.copy_toast == Some(CopyToast::Copied { lines: 2 })
                && screen.contains("✓ コピーしました（2 行）")
        })
        .await;
        assert_eq!(app.buffer.text(), "src/\n  a.rs");

        // :h でアプリのヘルプモーダルが開き、Esc で閉じたあとも通常通り編集できる
        type_keys(&mut app, ":h\n");
        pump_until(&mut app, &mut terminal, |app, screen| {
            matches!(app.modal, ActiveModal::Help) && screen.contains("キー操作ヘルプ")
        })
        .await;

        app.handle_terminal_event(Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)));
        assert!(matches!(app.modal, ActiveModal::None));

        // :y<Esc> や :h<Esc> のキャンセルでは発火しない
        app.on_toast_timeout();
        type_keys(&mut app, ":y\x1b:h\x1bob.rs\x1b");
        pump_until(&mut app, &mut terminal, |app, _| {
            app.formatted_tree_text() == "src/\n├── a.rs\n└── b.rs"
        })
        .await;
        assert_eq!(app.copy_toast, None);
        assert!(matches!(app.modal, ActiveModal::None));

        type_keys(&mut app, ":q!\n");
        pump_until(&mut app, &mut terminal, |app, _| app.should_quit).await;
    }
}
