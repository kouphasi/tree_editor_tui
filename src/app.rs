use std::{fs, io, time::Duration};

use anyhow::Result;
use crossterm::event::{Event, EventStream, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use futures::StreamExt;
use ratatui::{Terminal, backend::Backend};
use tokio::time::Instant;

use crate::{
    cli::Cli,
    config::{AppConfig, ConfigStore},
    domain::{Tree, TreeLine, format_tree_lines, lines_to_text, parse_tree_with_source_lines},
    editor::{EditorBuffer, History, Pos, buffer::char_len},
    ui::{
        modals::{VimModalFocus, VimSettingsModalState},
        render_app,
        theme::ThemeMode,
    },
    vim::{VimEffect, VimEngine},
};

const CHORD_TIMEOUT: Duration = Duration::from_millis(500);
const TOAST_DURATION: Duration = Duration::from_millis(1500);
const STATUS_DURATION: Duration = Duration::from_millis(2800);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaneFocus {
    Editor,
    Preview,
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
    pub theme_mode: ThemeMode,
    pub focus: PaneFocus,
    pub modal: ActiveModal,
    pub tree: Tree,
    pub tree_lines: Vec<TreeLine>,
    pub tree_source_lines: Vec<usize>,
    pub preview_scroll_row: usize,
    pub copied_toast_active: bool,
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
            theme_mode: saved_cfg.theme,
            focus: PaneFocus::Editor,
            modal: ActiveModal::None,
            tree: Vec::new(),
            tree_lines: Vec::new(),
            tree_source_lines: Vec::new(),
            preview_scroll_row: 0,
            copied_toast_active: false,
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
        self.copied_toast_active = false;
    }

    pub fn on_status_timeout(&mut self) {
        self.status_deadline = None;
        self.status_message = None;
    }

    fn set_status(&mut self, msg: impl Into<String>) {
        self.status_message = Some(msg.into());
        self.status_deadline = Some(Instant::now() + STATUS_DURATION);
    }

    pub fn copy_tree_to_clipboard(&mut self) {
        let tree_text = self.formatted_tree_text();
        if tree_text.is_empty() {
            self.set_status("コピーするツリーが空です");
            return;
        }
        if self.vim.clipboard.write_direct(&tree_text) {
            self.copied_toast_active = true;
            self.toast_deadline = Some(Instant::now() + TOAST_DURATION);
        } else {
            self.set_status("クリップボードへのアクセスに失敗しました");
        }
    }

    fn write_tree_or_copy(&mut self, path: Option<String>) {
        match path {
            None => self.copy_tree_to_clipboard(),
            Some(p) => {
                let mut content = self.formatted_tree_text();
                if !content.is_empty() && !content.ends_with('\n') {
                    content.push('\n');
                }
                match fs::write(&p, content) {
                    Ok(()) => self.set_status(format!("\"{p}\" にツリー図を保存しました")),
                    Err(e) => self.set_status(format!("保存エラー ({p}): {e}")),
                }
            }
        }
    }

    fn persist_settings(&self) {
        self.config_store.save_config(&AppConfig {
            vim_enabled: self.vim.enabled,
            theme: self.theme_mode,
        });
    }

    fn open_vim_settings(&mut self) {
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
                if self.focus == PaneFocus::Editor {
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

        // 3. モーダル非表示時の共通ショートカット
        match key.code {
            KeyCode::F(1) => {
                self.modal = ActiveModal::Help;
                return;
            }
            KeyCode::F(2) => {
                self.theme_mode = self.theme_mode.toggle();
                self.persist_settings();
                return;
            }
            KeyCode::F(3) => {
                self.open_vim_settings();
                return;
            }
            KeyCode::Char('t') if alt => {
                self.theme_mode = self.theme_mode.toggle();
                self.persist_settings();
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
            KeyCode::Char('c') if alt => {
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

pub async fn run_event_loop<B: Backend>(terminal: &mut Terminal<B>, app: &mut App) -> Result<()> {
    let mut events = EventStream::new();

    loop {
        terminal.draw(|frame| render_app(frame, app))?;

        if app.should_quit {
            break;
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
}
