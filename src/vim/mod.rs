pub mod clipboard;
pub mod keymap;
pub mod vimrc;

use std::collections::{HashMap, VecDeque};

use crossterm::event::KeyEvent;

use crate::editor::{
    EditorBuffer, History, Pos,
    buffer::{char_at, char_len},
};
use clipboard::{CLIPBOARD_DEFAULT, ClipboardProvider, ClipboardSync, is_unnamed};
use keymap::{
    KeymapTable, MapContext, QueuedKey, ResolveOutcome, key_event_to_token, token_to_inserted_char,
};
use vimrc::{ParsedVimrc, parse_vimrc};

const MAX_REMAP_DEPTH: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandKind {
    Ex,
    SearchForward,
    SearchBackward,
}

impl CommandKind {
    pub fn prefix_char(self) -> char {
        match self {
            Self::Ex => ':',
            Self::SearchForward => '/',
            Self::SearchBackward => '?',
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VimMode {
    Normal,
    Insert,
    Visual { anchor: Pos },
    VisualLine { anchor_row: usize },
    Command { kind: CommandKind, input: String },
}

impl VimMode {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Normal => "NORMAL",
            Self::Insert => "INSERT",
            Self::Visual { .. } => "VISUAL",
            Self::VisualLine { .. } => "VISUAL LINE",
            Self::Command { .. } => "COMMAND",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operator {
    Delete,
    Change,
    Yank,
    Indent,
    Dedent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FindCharDir {
    ForwardOn,
    BackwardOn,
    ForwardTill,
    BackwardTill,
}

#[derive(Debug, Clone, Default)]
pub struct RegisterValue {
    pub text: String,
    pub linewise: bool,
}

#[derive(Debug, Clone)]
pub struct VimOptions {
    pub clipboard: String,
    pub ignorecase: bool,
    pub smartcase: bool,
    pub hlsearch: bool,
    pub number: bool,
    pub relativenumber: bool,
    pub tabstop: usize,
    pub expandtab: bool,
}

impl Default for VimOptions {
    fn default() -> Self {
        Self {
            clipboard: CLIPBOARD_DEFAULT.to_string(),
            ignorecase: false,
            smartcase: false,
            hlsearch: true,
            number: false,
            relativenumber: false,
            tabstop: 4,
            expandtab: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VimEffect {
    None,
    /// マルチキーマップのプレフィックス待機を開始した（timeoutlen タイマーを起動する）
    PendingChord,
    Quit,
    SaveAndQuit(Option<String>),
    Write(Option<String>),
    CopyTree,
    OpenVimSettings,
    OpenHelp,
    StatusMessage(String),
}

pub struct VimEngine {
    pub enabled: bool,
    pub mode: VimMode,
    pub options: VimOptions,
    pub keymaps: KeymapTable,
    pub clipboard: ClipboardSync,
    unnamed_reg: RegisterValue,
    yank_reg: RegisterValue,
    named_regs: HashMap<char, RegisterValue>,
    count_digits: String,
    op_count: Option<usize>,
    pending_op: Option<Operator>,
    pending_prefix: Option<String>,
    pending_find: Option<FindCharDir>,
    last_find: Option<(FindCharDir, char)>,
    selected_register: Option<char>,
    awaiting_register: bool,
    awaiting_replace_char: bool,
    pub last_search: Option<(String, bool)>, // (pattern, forward)
    pub search_highlight_active: bool,
    last_edit_tokens: Vec<String>,
    recording_edit_tokens: Vec<String>,
    is_recording_edit: bool,
    is_replaying_dot: bool,
    insert_snapshot_recorded: bool,
}

impl Default for VimEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl VimEngine {
    pub fn new() -> Self {
        Self {
            enabled: true,
            mode: VimMode::Normal,
            options: VimOptions::default(),
            keymaps: KeymapTable::new(),
            clipboard: ClipboardSync::default(),
            unnamed_reg: RegisterValue::default(),
            yank_reg: RegisterValue::default(),
            named_regs: HashMap::new(),
            count_digits: String::new(),
            op_count: None,
            pending_op: None,
            pending_prefix: None,
            pending_find: None,
            last_find: None,
            selected_register: None,
            awaiting_register: false,
            awaiting_replace_char: false,
            last_search: None,
            search_highlight_active: false,
            last_edit_tokens: Vec::new(),
            recording_edit_tokens: Vec::new(),
            is_recording_edit: false,
            is_replaying_dot: false,
            insert_snapshot_recorded: false,
        }
    }

    pub fn with_clipboard_provider(mut self, provider: Box<dyn ClipboardProvider>) -> Self {
        self.clipboard = ClipboardSync::new(provider);
        self
    }

    pub fn set_enabled(&mut self, enabled: bool, buf: &mut EditorBuffer) {
        self.enabled = enabled;
        self.reset_transient_state();
        if enabled {
            self.mode = VimMode::Normal;
            buf.clamp_cursor_normal();
        } else {
            self.mode = VimMode::Insert;
        }
    }

    fn reset_transient_state(&mut self) {
        self.count_digits.clear();
        self.op_count = None;
        self.pending_op = None;
        self.pending_prefix = None;
        self.pending_find = None;
        self.selected_register = None;
        self.awaiting_register = false;
        self.awaiting_replace_char = false;
    }

    /// vimrc 文字列を解析・再適用し、適用結果（未対応行リストおよび失敗コマンド）を返す
    pub fn apply_vimrc(
        &mut self,
        source: &str,
        buf: &mut EditorBuffer,
    ) -> (ParsedVimrc, Vec<String>) {
        self.keymaps.clear_all();
        self.options = VimOptions::default();

        let parsed = parse_vimrc(source);
        self.keymaps.leader_key = parsed.leader_key.clone();

        let mut failed = Vec::new();
        for cmd in &parsed.commands {
            if let Err(err) = self.apply_ex_config_command(cmd, buf) {
                failed.push(format!("{cmd}: {err}"));
            }
        }
        buf.tab_stop = self.options.tabstop;
        buf.expand_tab = self.options.expandtab;
        (parsed, failed)
    }

    fn apply_ex_config_command(&mut self, cmd: &str, buf: &mut EditorBuffer) -> Result<(), String> {
        let mut parts = cmd.splitn(2, char::is_whitespace);
        let head = parts.next().unwrap_or("");
        let rest = parts.next().unwrap_or("").trim();

        match head {
            "map" | "noremap" => {
                let noremap = head == "noremap";
                let (lhs, rhs) = split_lhs_rhs(rest)?;
                for ctx in [
                    MapContext::Normal,
                    MapContext::Visual,
                    MapContext::OperatorPending,
                ] {
                    self.keymaps.set_mapping(ctx, lhs, rhs, noremap);
                }
            }
            "nmap" | "nnoremap" => {
                let (lhs, rhs) = split_lhs_rhs(rest)?;
                self.keymaps
                    .set_mapping(MapContext::Normal, lhs, rhs, head == "nnoremap");
            }
            "vmap" | "vnoremap" => {
                let (lhs, rhs) = split_lhs_rhs(rest)?;
                self.keymaps
                    .set_mapping(MapContext::Visual, lhs, rhs, head == "vnoremap");
            }
            "imap" | "inoremap" => {
                let (lhs, rhs) = split_lhs_rhs(rest)?;
                self.keymaps
                    .set_mapping(MapContext::Insert, lhs, rhs, head == "inoremap");
            }
            "omap" | "onoremap" => {
                let (lhs, rhs) = split_lhs_rhs(rest)?;
                self.keymaps
                    .set_mapping(MapContext::OperatorPending, lhs, rhs, head == "onoremap");
            }
            "unmap" => {
                if rest.is_empty() {
                    return Err("unmap の引数がありません".into());
                }
                for ctx in [
                    MapContext::Normal,
                    MapContext::Visual,
                    MapContext::OperatorPending,
                ] {
                    self.keymaps.unmap(ctx, rest);
                }
            }
            "mapclear" => self.keymaps.clear_all(),
            "nmapclear" => self.keymaps.clear_context(MapContext::Normal),
            "vmapclear" => self.keymaps.clear_context(MapContext::Visual),
            "imapclear" => self.keymaps.clear_context(MapContext::Insert),
            "omapclear" => self.keymaps.clear_context(MapContext::OperatorPending),
            "set" | "setlocal" | "setglobal" => {
                self.apply_set_options(rest, buf)?;
            }
            other => return Err(format!("未対応のコマンド: {other}")),
        }
        Ok(())
    }

    fn apply_set_options(&mut self, args: &str, buf: &mut EditorBuffer) -> Result<(), String> {
        for token in args.split_whitespace() {
            if let Some((k, v)) = token.split_once('=') {
                match k {
                    "clipboard" | "cb" => self.options.clipboard = v.to_string(),
                    "tabstop" | "ts" => {
                        let n: usize = v.parse().map_err(|_| format!("無効な tabstop 値: {v}"))?;
                        self.options.tabstop = n.clamp(1, 16);
                        buf.tab_stop = self.options.tabstop;
                    }
                    _ => return Err(format!("未対応のオプション: {k}")),
                }
            } else {
                match token {
                    "ignorecase" | "ic" => self.options.ignorecase = true,
                    "noignorecase" | "noic" => self.options.ignorecase = false,
                    "smartcase" | "scs" => self.options.smartcase = true,
                    "nosmartcase" | "noscs" => self.options.smartcase = false,
                    "hlsearch" | "hls" => self.options.hlsearch = true,
                    "nohlsearch" | "nohls" => {
                        self.options.hlsearch = false;
                        self.search_highlight_active = false;
                    }
                    "number" | "nu" => self.options.number = true,
                    "nonumber" | "nonu" => self.options.number = false,
                    "relativenumber" | "rnu" => self.options.relativenumber = true,
                    "norelativenumber" | "nornu" => self.options.relativenumber = false,
                    "expandtab" | "et" => {
                        self.options.expandtab = true;
                        buf.expand_tab = true;
                    }
                    "noexpandtab" | "noet" => {
                        self.options.expandtab = false;
                        buf.expand_tab = false;
                    }
                    "clipboard" | "cb" => {
                        self.options.clipboard = CLIPBOARD_DEFAULT.to_string();
                    }
                    _ => return Err(format!("未対応のオプション: {token}")),
                }
            }
        }
        Ok(())
    }

    /// ステータス表示用（ペンディング中の演算子・カウント・キー列）
    pub fn pending_status(&self) -> String {
        if let VimMode::Command { kind, input } = &self.mode {
            return format!("{}{}", kind.prefix_char(), input);
        }
        let mut s = String::new();
        if let Some(reg) = self.selected_register {
            s.push('"');
            s.push(reg);
        } else if self.awaiting_register {
            s.push('"');
        }
        if let Some(c) = self.op_count {
            s.push_str(&c.to_string());
        }
        if let Some(op) = self.pending_op {
            s.push_str(match op {
                Operator::Delete => "d",
                Operator::Change => "c",
                Operator::Yank => "y",
                Operator::Indent => ">",
                Operator::Dedent => "<",
            });
        }
        s.push_str(&self.count_digits);
        if let Some(p) = &self.pending_prefix {
            s.push_str(p);
        }
        if self.keymaps.has_pending() {
            s.push_str(&self.keymaps.pending_display());
        }
        s
    }

    pub fn visual_selection_range(&self, buf: &EditorBuffer) -> Option<(Pos, Pos, bool)> {
        match self.mode {
            VimMode::Visual { anchor } => {
                let cur = buf.cursor();
                let (start, end) = if anchor <= cur {
                    (anchor, cur)
                } else {
                    (cur, anchor)
                };
                Some((start, end, false))
            }
            VimMode::VisualLine { anchor_row } => {
                let cur_row = buf.cursor().row;
                let (sr, er) = if anchor_row <= cur_row {
                    (anchor_row, cur_row)
                } else {
                    (cur_row, anchor_row)
                };
                let end_col = char_len(buf.line(er));
                Some((
                    Pos { row: sr, col: 0 },
                    Pos {
                        row: er,
                        col: end_col,
                    },
                    true,
                ))
            }
            _ => None,
        }
    }

    fn current_map_context(&self) -> Option<MapContext> {
        match self.mode {
            VimMode::Normal => {
                if self.pending_op.is_some() {
                    Some(MapContext::OperatorPending)
                } else {
                    Some(MapContext::Normal)
                }
            }
            VimMode::Insert => Some(MapContext::Insert),
            VimMode::Visual { .. } | VimMode::VisualLine { .. } => Some(MapContext::Visual),
            VimMode::Command { .. } => None,
        }
    }

    /// キーイベントを受け取り、エディタバッファおよび履歴を更新する
    pub fn handle_key_event(
        &mut self,
        event: KeyEvent,
        buf: &mut EditorBuffer,
        history: &mut History,
    ) -> VimEffect {
        let Some(token) = key_event_to_token(event) else {
            return VimEffect::None;
        };

        if !self.enabled {
            return self.handle_standard_mode_token(&token, buf, history);
        }

        self.process_initial_token(token, buf, history)
    }

    /// ペーストイベント（Bracketed Paste）の処理
    pub fn handle_paste(&mut self, pasted: &str, buf: &mut EditorBuffer, history: &mut History) {
        if pasted.is_empty() {
            return;
        }
        history.record(buf);
        if self.enabled && matches!(self.mode, VimMode::Normal) {
            // Normal モードでの直接ターミナルペーストでも自然にカーソル位置以降へ挿入する
            let len = char_len(buf.line(buf.cursor().row));
            if len > 0 {
                buf.move_right(1, false);
            }
            buf.insert_str_raw(pasted);
            buf.clamp_cursor_normal();
        } else {
            buf.insert_str_raw(pasted);
        }
    }

    /// `timeoutlen` タイマー満了時に保留中のキーマップを確定実行する
    pub fn flush_pending_keymap(
        &mut self,
        buf: &mut EditorBuffer,
        history: &mut History,
    ) -> VimEffect {
        let ready = self.keymaps.flush_timeout();
        if ready.is_empty() {
            return VimEffect::None;
        }
        let mut queue: VecDeque<QueuedKey> = ready.into();
        self.drain_key_queue(&mut queue, buf, history)
    }

    /// Vim OFF 時の標準テキストエディタ操作
    fn handle_standard_mode_token(
        &mut self,
        token: &str,
        buf: &mut EditorBuffer,
        history: &mut History,
    ) -> VimEffect {
        match token {
            "<Left>" => buf.move_left(1),
            "<Right>" => buf.move_right(1, false),
            "<Up>" => buf.move_up(1, false),
            "<Down>" => buf.move_down(1, false),
            "<Home>" | "<C-a>" => buf.set_cursor(Pos {
                row: buf.cursor().row,
                col: 0,
            }),
            "<End>" | "<C-e>" => {
                let row = buf.cursor().row;
                buf.set_cursor(Pos {
                    row,
                    col: char_len(buf.line(row)),
                });
            }
            "<PageUp>" => buf.move_up(15, false),
            "<PageDown>" => buf.move_down(15, false),
            "<Tab>" => {
                history.record(buf);
                let r = buf.cursor().row;
                buf.indent_lines(r, r);
            }
            "<S-Tab>" => {
                history.record(buf);
                let r = buf.cursor().row;
                buf.dedent_lines(r, r);
            }
            "<CR>" => {
                history.record(buf);
                buf.insert_newline_smart();
            }
            "<BS>" => {
                history.record(buf);
                buf.backspace();
            }
            "<Del>" => {
                history.record(buf);
                buf.delete_char_forward();
            }
            "<C-z>" => {
                history.undo(buf);
            }
            "<C-r>" => {
                history.redo(buf);
            }
            _ => {
                if let Some(ch) = token_to_inserted_char(token) {
                    history.record(buf);
                    buf.insert_char(ch);
                }
            }
        }
        VimEffect::None
    }

    pub fn process_initial_token(
        &mut self,
        token: String,
        buf: &mut EditorBuffer,
        history: &mut History,
    ) -> VimEffect {
        let mut queue = VecDeque::new();
        queue.push_back(QueuedKey {
            token,
            remap: true,
            depth: 0,
        });
        self.drain_key_queue(&mut queue, buf, history)
    }

    fn drain_key_queue(
        &mut self,
        queue: &mut VecDeque<QueuedKey>,
        buf: &mut EditorBuffer,
        history: &mut History,
    ) -> VimEffect {
        let mut last_effect = VimEffect::None;

        while let Some(item) = queue.pop_front() {
            if item.depth > MAX_REMAP_DEPTH {
                self.keymaps.clear_all();
                return VimEffect::StatusMessage(
                    "再帰キーマップの上限に達したため中断しました".into(),
                );
            }

            // f/t 文字待ち・r 置換文字待ち・レジスタ名指定中はキーマップ解決せずリテラルとして消費する
            let bypass_map = self.pending_find.is_some()
                || self.awaiting_replace_char
                || self.awaiting_register
                || !item.remap;

            if !bypass_map && let Some(ctx) = self.current_map_context() {
                match self.keymaps.feed(ctx, item) {
                    ResolveOutcome::Pending => {
                        return VimEffect::PendingChord;
                    }
                    ResolveOutcome::Ready(resolved) => {
                        for r in resolved.into_iter().rev() {
                            queue.push_front(r);
                        }
                        continue;
                    }
                }
            }

            let eff = self.execute_literal_token(&item.token, buf, history);
            if matches!(
                eff,
                VimEffect::Quit
                    | VimEffect::SaveAndQuit(_)
                    | VimEffect::OpenVimSettings
                    | VimEffect::OpenHelp
            ) {
                return eff;
            }
            if eff != VimEffect::None {
                last_effect = eff;
            }
        }

        if self.keymaps.has_pending() && last_effect == VimEffect::None {
            VimEffect::PendingChord
        } else {
            last_effect
        }
    }

    fn execute_literal_token(
        &mut self,
        token: &str,
        buf: &mut EditorBuffer,
        history: &mut History,
    ) -> VimEffect {
        if self.is_recording_edit && !self.is_replaying_dot {
            self.recording_edit_tokens.push(token.to_string());
        }

        match &self.mode {
            VimMode::Insert => self.exec_insert(token, buf, history),
            VimMode::Command { .. } => self.exec_command(token, buf),
            VimMode::Visual { .. } | VimMode::VisualLine { .. } => {
                self.exec_visual(token, buf, history)
            }
            VimMode::Normal => self.exec_normal(token, buf, history),
        }
    }

    fn enter_insert_mode(&mut self, buf: &EditorBuffer, history: &mut History) {
        if !self.insert_snapshot_recorded {
            history.record(buf);
            self.insert_snapshot_recorded = true;
        }
        self.mode = VimMode::Insert;
    }

    fn finish_edit_recording(&mut self) {
        if self.is_recording_edit {
            if !self.is_replaying_dot && !self.recording_edit_tokens.is_empty() {
                self.last_edit_tokens = std::mem::take(&mut self.recording_edit_tokens);
            }
            self.is_recording_edit = false;
        }
    }

    fn start_edit_recording(&mut self, initial_token: &str) {
        if !self.is_replaying_dot {
            self.is_recording_edit = true;
            self.recording_edit_tokens.clear();
            self.recording_edit_tokens.push(initial_token.to_string());
        }
    }

    fn exec_insert(
        &mut self,
        token: &str,
        buf: &mut EditorBuffer,
        history: &mut History,
    ) -> VimEffect {
        match token {
            "<Esc>" | "<C-[>" | "<C-c>" => {
                self.mode = VimMode::Normal;
                self.insert_snapshot_recorded = false;
                buf.move_left(1);
                buf.clamp_cursor_normal();
                self.finish_edit_recording();
            }
            "<CR>" => buf.insert_newline_smart(),
            "<BS>" | "<C-h>" => buf.backspace(),
            "<Del>" => buf.delete_char_forward(),
            "<Tab>" => {
                // 行頭インデント域またはテキストが空なら字下げ、文字の後ろならタブ/スペース挿入または字下げ
                let r = buf.cursor().row;
                buf.indent_lines(r, r);
            }
            "<S-Tab>" | "<C-d>" => {
                let r = buf.cursor().row;
                buf.dedent_lines(r, r);
            }
            "<C-t>" => {
                let r = buf.cursor().row;
                buf.indent_lines(r, r);
            }
            "<C-w>" => {
                // 直前の単語削除
                while buf.cursor().col > 0 {
                    let prev = char_at(buf.line(buf.cursor().row), buf.cursor().col - 1);
                    if prev.is_some_and(char::is_whitespace) {
                        buf.backspace();
                    } else {
                        break;
                    }
                }
                while buf.cursor().col > 0 {
                    let prev = char_at(buf.line(buf.cursor().row), buf.cursor().col - 1);
                    if prev.is_some_and(|c| !c.is_whitespace()) {
                        buf.backspace();
                    } else {
                        break;
                    }
                }
            }
            "<Left>" => buf.move_left(1),
            "<Right>" => buf.move_right(1, false),
            "<Up>" => buf.move_up(1, false),
            "<Down>" => buf.move_down(1, false),
            _ => {
                if let Some(ch) = token_to_inserted_char(token) {
                    if !self.insert_snapshot_recorded {
                        history.record(buf);
                        self.insert_snapshot_recorded = true;
                    }
                    buf.insert_char(ch);
                }
            }
        }
        VimEffect::None
    }

    fn exec_command(&mut self, token: &str, buf: &mut EditorBuffer) -> VimEffect {
        let VimMode::Command { kind, mut input } = self.mode.clone() else {
            return VimEffect::None;
        };

        match token {
            "<Esc>" | "<C-[>" | "<C-c>" => {
                self.mode = VimMode::Normal;
                buf.clamp_cursor_normal();
                VimEffect::None
            }
            "<BS>" | "<C-h>" => {
                if input.is_empty() {
                    self.mode = VimMode::Normal;
                    buf.clamp_cursor_normal();
                } else {
                    input.pop();
                    self.mode = VimMode::Command { kind, input };
                }
                VimEffect::None
            }
            "<CR>" => {
                self.mode = VimMode::Normal;
                buf.clamp_cursor_normal();
                match kind {
                    CommandKind::Ex => self.run_ex_command(&input, buf),
                    CommandKind::SearchForward => self.execute_search(&input, true, buf),
                    CommandKind::SearchBackward => self.execute_search(&input, false, buf),
                }
            }
            _ => {
                if let Some(ch) = token_to_inserted_char(token) {
                    input.push(ch);
                    self.mode = VimMode::Command { kind, input };
                }
                VimEffect::None
            }
        }
    }

    fn run_ex_command(&mut self, raw: &str, buf: &mut EditorBuffer) -> VimEffect {
        let trimmed = raw.trim().trim_start_matches(':').trim();
        if trimmed.is_empty() {
            return VimEffect::None;
        }
        // 行番号ジャンプ（例: `:10`）
        if let Ok(line_num) = trimmed.parse::<usize>() {
            let target_row = line_num
                .saturating_sub(1)
                .min(buf.line_count().saturating_sub(1));
            let col = buf.first_non_blank_col(target_row);
            buf.set_cursor(Pos {
                row: target_row,
                col,
            });
            buf.clamp_cursor_normal();
            return VimEffect::None;
        }

        let mut parts = trimmed.splitn(2, char::is_whitespace);
        let cmd = parts.next().unwrap_or("");
        let arg = parts.next().map(str::trim).filter(|s| !s.is_empty());

        match cmd {
            "q" | "q!" | "quit" | "quit!" => VimEffect::Quit,
            "wq" | "wq!" | "x" | "xit" => VimEffect::SaveAndQuit(arg.map(str::to_string)),
            "w" | "write" => VimEffect::Write(arg.map(str::to_string)),
            "c" | "y" | "yanktree" | "copy" | "copytree" => VimEffect::CopyTree,
            "vim" | "vimrc" => VimEffect::OpenVimSettings,
            "h" | "help" => VimEffect::OpenHelp,
            "noh" | "nohlsearch" => {
                self.search_highlight_active = false;
                VimEffect::None
            }
            _ => match self.apply_ex_config_command(trimmed, buf) {
                Ok(()) => VimEffect::StatusMessage(format!(":{trimmed}")),
                Err(e) => VimEffect::StatusMessage(e),
            },
        }
    }

    fn effective_count(&mut self) -> usize {
        let c1 = self.op_count.take().unwrap_or(1);
        let c2 = if self.count_digits.is_empty() {
            1
        } else {
            let parsed = self.count_digits.parse::<usize>().unwrap_or(1).max(1);
            self.count_digits.clear();
            parsed
        };
        c1.saturating_mul(c2).max(1)
    }

    fn store_register(&mut self, operator: Operator, text: String, linewise: bool) {
        let reg = self.selected_register.take();
        if reg == Some('_') {
            return;
        }

        if matches!(reg, Some('+') | Some('*')) {
            self.clipboard.write_direct(&text);
            self.unnamed_reg = RegisterValue { text, linewise };
            return;
        }

        if let Some(ch) = reg
            && ch.is_ascii_alphabetic()
        {
            let lower = ch.to_ascii_lowercase();
            if ch.is_ascii_uppercase() {
                let entry = self.named_regs.entry(lower).or_default();
                entry.text.push_str(&text);
                entry.linewise |= linewise;
            } else {
                self.named_regs.insert(
                    lower,
                    RegisterValue {
                        text: text.clone(),
                        linewise,
                    },
                );
            }
            self.unnamed_reg = RegisterValue { text, linewise };
            return;
        }

        if operator == Operator::Yank {
            self.yank_reg = RegisterValue {
                text: text.clone(),
                linewise,
            };
            if is_unnamed(reg) {
                self.clipboard
                    .on_unnamed_yank(&text, &self.options.clipboard);
            }
        }
        self.unnamed_reg = RegisterValue { text, linewise };
    }

    fn read_register_for_paste(&mut self) -> RegisterValue {
        let reg = self.selected_register.take();
        match reg {
            Some('_') => RegisterValue::default(),
            Some('+') | Some('*') => {
                let text = self.clipboard.read_direct().unwrap_or_default();
                let linewise = text.ends_with('\n');
                RegisterValue { text, linewise }
            }
            Some('0') => self.yank_reg.clone(),
            Some(c) if c.is_ascii_alphabetic() => self
                .named_regs
                .get(&c.to_ascii_lowercase())
                .cloned()
                .unwrap_or_default(),
            _ => {
                if is_unnamed(reg)
                    && !self.is_replaying_dot
                    && let Some(ext) = self
                        .clipboard
                        .poll_external_for_paste(&self.options.clipboard)
                {
                    self.unnamed_reg = RegisterValue {
                        text: ext.text,
                        linewise: ext.linewise,
                    };
                }
                self.unnamed_reg.clone()
            }
        }
    }

    fn exec_normal(
        &mut self,
        token: &str,
        buf: &mut EditorBuffer,
        history: &mut History,
    ) -> VimEffect {
        // 1. レジスタ名待機中 (`"{reg}`)
        if self.awaiting_register {
            self.awaiting_register = false;
            if let Some(ch) = token_to_inserted_char(token) {
                self.selected_register = Some(ch);
            } else {
                self.reset_transient_state();
            }
            return VimEffect::None;
        }

        // 2. `r{char}` 1文字置換待機中
        if self.awaiting_replace_char {
            self.awaiting_replace_char = false;
            if token == "<Esc>" {
                self.reset_transient_state();
                self.finish_edit_recording();
                return VimEffect::None;
            }
            if let Some(ch) = token_to_inserted_char(token) {
                let count = self.effective_count();
                let cur = buf.cursor();
                let line_len = char_len(buf.line(cur.row));
                if cur.col + count <= line_len && line_len > 0 {
                    history.record(buf);
                    buf.delete_range(
                        cur,
                        Pos {
                            row: cur.row,
                            col: cur.col + count,
                        },
                    );
                    let replacement: String = std::iter::repeat_n(ch, count).collect();
                    buf.insert_str_raw(&replacement);
                    buf.move_left(1);
                    buf.clamp_cursor_normal();
                }
            }
            self.finish_edit_recording();
            return VimEffect::None;
        }

        // 3. `f` / `F` / `t` / `T` の検索対象文字待機中
        if let Some(dir) = self.pending_find.take() {
            if token == "<Esc>" {
                self.reset_transient_state();
                return VimEffect::None;
            }
            if let Some(target) = token_to_inserted_char(token) {
                self.last_find = Some((dir, target));
                let count = self.effective_count();
                self.apply_find_motion(dir, target, count, buf, history);
            }
            return VimEffect::None;
        }

        // 4. `g` / `Z` などの2キープレフィックス待機中
        if let Some(prefix) = self.pending_prefix.take() {
            match (prefix.as_str(), token) {
                ("g", "g") => {
                    let has_explicit = !self.count_digits.is_empty() || self.op_count.is_some();
                    let count = self.effective_count();
                    let target_row = if has_explicit {
                        count.saturating_sub(1).min(buf.line_count() - 1)
                    } else {
                        0
                    };
                    self.apply_linewise_jump(target_row, buf, history);
                }
                ("g", "j") => {
                    let count = self.effective_count();
                    self.apply_vertical_motion(count, true, buf, history);
                }
                ("g", "k") => {
                    let count = self.effective_count();
                    self.apply_vertical_motion(count, false, buf, history);
                }
                ("Z", "Z") => return VimEffect::SaveAndQuit(None),
                ("Z", "Q") => return VimEffect::Quit,
                _ => self.reset_transient_state(),
            }
            return VimEffect::None;
        }

        // 5. カウント数字（`1`〜`9` またはカウント継続中の `0`）
        if token.len() == 1 {
            let b = token.as_bytes()[0];
            if (b'1'..=b'9').contains(&b) || (b == b'0' && !self.count_digits.is_empty()) {
                self.count_digits.push(b as char);
                return VimEffect::None;
            }
        }

        // 6. `Esc` で保留状態をリセット
        if matches!(token, "<Esc>" | "<C-[>") {
            self.reset_transient_state();
            return VimEffect::None;
        }

        // 7. レジスタ指定 `"`
        if token == "\"" && self.pending_op.is_none() {
            self.awaiting_register = true;
            return VimEffect::None;
        }

        // 8. オペレータ待機中の同一キー2連打（`dd`, `cc`, `yy`, `>>`, `<<`）
        if let Some(op) = self.pending_op {
            let doubled = matches!(
                (op, token),
                (Operator::Delete, "d")
                    | (Operator::Change, "c")
                    | (Operator::Yank, "y")
                    | (Operator::Indent, ">")
                    | (Operator::Dedent, "<")
            );
            if doubled {
                self.pending_op = None;
                let count = self.effective_count();
                let start_row = buf.cursor().row;
                let end_row = (start_row + count - 1).min(buf.line_count() - 1);
                self.execute_linewise_operator(op, start_row, end_row, buf, history);
                return VimEffect::None;
            }
        }

        // 9. モーション・オペレータ・単発コマンド
        match token {
            "h" | "<Left>" | "<BS>" => {
                let count = self.effective_count();
                let before = buf.cursor();
                let after = Pos {
                    row: before.row,
                    col: before.col.saturating_sub(count),
                };
                self.apply_char_motion(before, after, false, buf, history);
            }
            "l" | "<Right>" | "<Space>" => {
                let count = self.effective_count();
                let before = buf.cursor();
                let line_len = char_len(buf.line(before.row));
                let after = if self.pending_op.is_some() {
                    Pos {
                        row: before.row,
                        col: (before.col + count).min(line_len),
                    }
                } else {
                    Pos {
                        row: before.row,
                        col: (before.col + count).min(line_len.saturating_sub(1)),
                    }
                };
                self.apply_char_motion(before, after, false, buf, history);
            }
            "j" | "<Down>" => {
                let count = self.effective_count();
                self.apply_vertical_motion(count, true, buf, history);
            }
            "k" | "<Up>" => {
                let count = self.effective_count();
                self.apply_vertical_motion(count, false, buf, history);
            }
            "<C-d>" => {
                let count = if self.count_digits.is_empty() {
                    12
                } else {
                    self.effective_count()
                };
                buf.move_down(count, true);
            }
            "<C-u>" => {
                let count = if self.count_digits.is_empty() {
                    12
                } else {
                    self.effective_count()
                };
                buf.move_up(count, true);
            }
            "<PageDown>" | "<C-f>" => buf.move_down(24, true),
            "<PageUp>" | "<C-b>" => buf.move_up(24, true),
            "0" | "<Home>" => {
                let before = buf.cursor();
                let after = Pos {
                    row: before.row,
                    col: 0,
                };
                self.apply_char_motion(before, after, false, buf, history);
            }
            "^" => {
                let before = buf.cursor();
                let after = Pos {
                    row: before.row,
                    col: buf.first_non_blank_col(before.row),
                };
                self.apply_char_motion(before, after, false, buf, history);
            }
            "$" | "<End>" => {
                let count = self.effective_count();
                let before = buf.cursor();
                let target_row = (before.row + count - 1).min(buf.line_count() - 1);
                let len = char_len(buf.line(target_row));
                let after = if self.pending_op.is_some() {
                    Pos {
                        row: target_row,
                        col: len,
                    }
                } else {
                    Pos {
                        row: target_row,
                        col: len.saturating_sub(1),
                    }
                };
                self.apply_char_motion(before, after, false, buf, history);
            }
            "w" | "W" => {
                let big = token == "W";
                let count = self.effective_count();
                let before = buf.cursor();
                // `cw` は Vim 仕様どおり単語末尾までを対象にする
                let as_change = self.pending_op == Some(Operator::Change);
                let after = if as_change {
                    let mut p = before;
                    for _ in 0..count {
                        p = motion_word_end(buf, p, big);
                    }
                    Pos {
                        row: p.row,
                        col: (p.col + 1).min(char_len(buf.line(p.row))),
                    }
                } else {
                    let mut p = before;
                    for _ in 0..count {
                        p = motion_word_forward(buf, p, big, self.pending_op.is_some());
                    }
                    p
                };
                self.apply_char_motion(before, after, false, buf, history);
            }
            "b" | "B" => {
                let big = token == "B";
                let count = self.effective_count();
                let before = buf.cursor();
                let mut after = before;
                for _ in 0..count {
                    after = motion_word_backward(buf, after, big);
                }
                self.apply_char_motion(before, after, false, buf, history);
            }
            "e" | "E" => {
                let big = token == "E";
                let count = self.effective_count();
                let before = buf.cursor();
                let mut after = before;
                for _ in 0..count {
                    after = motion_word_end(buf, after, big);
                }
                self.apply_char_motion(before, after, true, buf, history);
            }
            "G" => {
                let has_explicit = !self.count_digits.is_empty() || self.op_count.is_some();
                let count = self.effective_count();
                let target_row = if has_explicit {
                    count.saturating_sub(1).min(buf.line_count() - 1)
                } else {
                    buf.line_count() - 1
                };
                self.apply_linewise_jump(target_row, buf, history);
            }
            "g" => self.pending_prefix = Some("g".into()),
            "Z" => self.pending_prefix = Some("Z".into()),
            "f" => self.pending_find = Some(FindCharDir::ForwardOn),
            "F" => self.pending_find = Some(FindCharDir::BackwardOn),
            "t" => self.pending_find = Some(FindCharDir::ForwardTill),
            "T" => self.pending_find = Some(FindCharDir::BackwardTill),
            ";" => {
                if let Some((dir, ch)) = self.last_find {
                    let count = self.effective_count();
                    self.apply_find_motion(dir, ch, count, buf, history);
                }
            }
            "," => {
                if let Some((dir, ch)) = self.last_find {
                    let rev = match dir {
                        FindCharDir::ForwardOn => FindCharDir::BackwardOn,
                        FindCharDir::BackwardOn => FindCharDir::ForwardOn,
                        FindCharDir::ForwardTill => FindCharDir::BackwardTill,
                        FindCharDir::BackwardTill => FindCharDir::ForwardTill,
                    };
                    let count = self.effective_count();
                    self.apply_find_motion(rev, ch, count, buf, history);
                }
            }
            "d" | "c" | "y" | ">" | "<" if self.pending_op.is_none() => {
                let op = match token {
                    "d" => Operator::Delete,
                    "c" => Operator::Change,
                    "y" => Operator::Yank,
                    ">" => Operator::Indent,
                    _ => Operator::Dedent,
                };
                if op != Operator::Yank {
                    self.start_edit_recording(token);
                }
                if !self.count_digits.is_empty() {
                    self.op_count = self.count_digits.parse().ok();
                    self.count_digits.clear();
                }
                self.pending_op = Some(op);
            }
            "D" => {
                self.start_edit_recording("D");
                let cur = buf.cursor();
                let end = Pos {
                    row: cur.row,
                    col: char_len(buf.line(cur.row)),
                };
                history.record(buf);
                let deleted = buf.delete_range(cur, end);
                self.store_register(Operator::Delete, deleted, false);
                buf.clamp_cursor_normal();
                self.finish_edit_recording();
            }
            "C" => {
                self.start_edit_recording("C");
                let cur = buf.cursor();
                let end = Pos {
                    row: cur.row,
                    col: char_len(buf.line(cur.row)),
                };
                history.record(buf);
                self.insert_snapshot_recorded = true;
                let deleted = buf.delete_range(cur, end);
                self.store_register(Operator::Change, deleted, false);
                self.enter_insert_mode(buf, history);
            }
            "Y" => {
                let count = self.effective_count();
                let sr = buf.cursor().row;
                let er = (sr + count - 1).min(buf.line_count() - 1);
                let yanked = buf.slice_lines(sr, er);
                self.store_register(Operator::Yank, yanked, true);
            }
            "x" | "<Del>" => {
                self.start_edit_recording("x");
                let count = self.effective_count();
                let cur = buf.cursor();
                let end = Pos {
                    row: cur.row,
                    col: (cur.col + count).min(char_len(buf.line(cur.row))),
                };
                if cur < end {
                    history.record(buf);
                    let deleted = buf.delete_range(cur, end);
                    self.store_register(Operator::Delete, deleted, false);
                    buf.clamp_cursor_normal();
                }
                self.finish_edit_recording();
            }
            "X" => {
                self.start_edit_recording("X");
                let count = self.effective_count();
                let cur = buf.cursor();
                let start = Pos {
                    row: cur.row,
                    col: cur.col.saturating_sub(count),
                };
                if start < cur {
                    history.record(buf);
                    let deleted = buf.delete_range(start, cur);
                    self.store_register(Operator::Delete, deleted, false);
                    buf.clamp_cursor_normal();
                }
                self.finish_edit_recording();
            }
            "s" => {
                self.start_edit_recording("s");
                let count = self.effective_count();
                let cur = buf.cursor();
                let end = Pos {
                    row: cur.row,
                    col: (cur.col + count).min(char_len(buf.line(cur.row))),
                };
                history.record(buf);
                self.insert_snapshot_recorded = true;
                let deleted = buf.delete_range(cur, end);
                self.store_register(Operator::Change, deleted, false);
                self.enter_insert_mode(buf, history);
            }
            "S" => {
                self.start_edit_recording("S");
                let count = self.effective_count();
                let sr = buf.cursor().row;
                let er = (sr + count - 1).min(buf.line_count() - 1);
                self.execute_linewise_operator(Operator::Change, sr, er, buf, history);
            }
            "r" => {
                self.start_edit_recording("r");
                self.awaiting_replace_char = true;
            }
            "J" => {
                self.start_edit_recording("J");
                let count = self.effective_count().max(2) - 1;
                history.record(buf);
                for _ in 0..count {
                    buf.join_line_below();
                }
                buf.clamp_cursor_normal();
                self.finish_edit_recording();
            }
            "i" => {
                self.reset_transient_state();
                self.start_edit_recording("i");
                self.enter_insert_mode(buf, history);
            }
            "I" => {
                self.reset_transient_state();
                self.start_edit_recording("I");
                let row = buf.cursor().row;
                let col = buf.first_non_blank_col(row);
                buf.set_cursor(Pos { row, col });
                self.enter_insert_mode(buf, history);
            }
            "a" => {
                self.reset_transient_state();
                self.start_edit_recording("a");
                if char_len(buf.line(buf.cursor().row)) > 0 {
                    buf.move_right(1, false);
                }
                self.enter_insert_mode(buf, history);
            }
            "A" => {
                self.reset_transient_state();
                self.start_edit_recording("A");
                let row = buf.cursor().row;
                buf.set_cursor(Pos {
                    row,
                    col: char_len(buf.line(row)),
                });
                self.enter_insert_mode(buf, history);
            }
            "o" => {
                self.reset_transient_state();
                self.start_edit_recording("o");
                history.record(buf);
                self.insert_snapshot_recorded = true;
                buf.open_line_below_smart();
                self.enter_insert_mode(buf, history);
            }
            "O" => {
                self.reset_transient_state();
                self.start_edit_recording("O");
                history.record(buf);
                self.insert_snapshot_recorded = true;
                buf.open_line_above_smart();
                self.enter_insert_mode(buf, history);
            }
            "p" | "P" => {
                let after = token == "p";
                self.start_edit_recording(token);
                let count = self.effective_count();
                let reg_val = self.read_register_for_paste();
                if !reg_val.text.is_empty() {
                    history.record(buf);
                    for _ in 0..count {
                        if reg_val.linewise {
                            buf.paste_linewise(&reg_val.text, after);
                        } else {
                            if after && char_len(buf.line(buf.cursor().row)) > 0 {
                                buf.move_right(1, false);
                            }
                            buf.insert_str_raw(&reg_val.text);
                            buf.move_left(1);
                        }
                    }
                    buf.clamp_cursor_normal();
                }
                self.finish_edit_recording();
            }
            "u" => {
                self.reset_transient_state();
                history.undo(buf);
                buf.clamp_cursor_normal();
            }
            "<C-r>" => {
                self.reset_transient_state();
                history.redo(buf);
                buf.clamp_cursor_normal();
            }
            "." => {
                self.reset_transient_state();
                if !self.last_edit_tokens.is_empty() && !self.is_replaying_dot {
                    let tokens = self.last_edit_tokens.clone();
                    self.is_replaying_dot = true;
                    for t in tokens {
                        let _ = self.execute_literal_token(&t, buf, history);
                    }
                    self.is_replaying_dot = false;
                }
            }
            "v" => {
                self.reset_transient_state();
                self.mode = VimMode::Visual {
                    anchor: buf.cursor(),
                };
            }
            "V" => {
                self.reset_transient_state();
                self.mode = VimMode::VisualLine {
                    anchor_row: buf.cursor().row,
                };
            }
            "<Tab>" => {
                self.reset_transient_state();
                history.record(buf);
                let r = buf.cursor().row;
                buf.indent_lines(r, r);
                buf.clamp_cursor_normal();
            }
            "<S-Tab>" => {
                self.reset_transient_state();
                history.record(buf);
                let r = buf.cursor().row;
                buf.dedent_lines(r, r);
                buf.clamp_cursor_normal();
            }
            ":" => {
                self.reset_transient_state();
                self.mode = VimMode::Command {
                    kind: CommandKind::Ex,
                    input: String::new(),
                };
            }
            "/" => {
                self.reset_transient_state();
                self.mode = VimMode::Command {
                    kind: CommandKind::SearchForward,
                    input: String::new(),
                };
            }
            "?" => {
                self.reset_transient_state();
                self.mode = VimMode::Command {
                    kind: CommandKind::SearchBackward,
                    input: String::new(),
                };
            }
            "n" | "N" => {
                if let Some((pat, forward)) = self.last_search.clone() {
                    let dir = if token == "n" { forward } else { !forward };
                    return self.execute_search(&pat, dir, buf);
                }
            }
            "*" | "#" => {
                if let Some(word) = word_under_cursor(buf) {
                    let forward = token == "*";
                    return self.execute_search(&word, forward, buf);
                }
            }
            _ => {
                self.reset_transient_state();
            }
        }
        VimEffect::None
    }

    fn exec_visual(
        &mut self,
        token: &str,
        buf: &mut EditorBuffer,
        history: &mut History,
    ) -> VimEffect {
        if self.awaiting_register {
            self.awaiting_register = false;
            if let Some(ch) = token_to_inserted_char(token) {
                self.selected_register = Some(ch);
            }
            return VimEffect::None;
        }

        if let Some(dir) = self.pending_find.take() {
            if let Some(target) = token_to_inserted_char(token) {
                self.last_find = Some((dir, target));
                let count = self.effective_count();
                if let Some(pos) = find_char_on_line(buf, dir, target, count) {
                    buf.set_cursor(pos);
                }
            }
            return VimEffect::None;
        }

        if let Some(prefix) = self.pending_prefix.take() {
            if prefix == "g" && token == "g" {
                buf.set_cursor(Pos { row: 0, col: 0 });
            }
            return VimEffect::None;
        }

        if token.len() == 1 {
            let b = token.as_bytes()[0];
            if (b'1'..=b'9').contains(&b) || (b == b'0' && !self.count_digits.is_empty()) {
                self.count_digits.push(b as char);
                return VimEffect::None;
            }
        }

        match token {
            "<Esc>" | "<C-[>" => {
                self.mode = VimMode::Normal;
                self.reset_transient_state();
                buf.clamp_cursor_normal();
            }
            "v" => {
                if matches!(self.mode, VimMode::Visual { .. }) {
                    self.mode = VimMode::Normal;
                    buf.clamp_cursor_normal();
                } else if let VimMode::VisualLine { anchor_row } = self.mode {
                    self.mode = VimMode::Visual {
                        anchor: Pos {
                            row: anchor_row,
                            col: 0,
                        },
                    };
                }
            }
            "V" => {
                if matches!(self.mode, VimMode::VisualLine { .. }) {
                    self.mode = VimMode::Normal;
                    buf.clamp_cursor_normal();
                } else if let VimMode::Visual { anchor } = self.mode {
                    self.mode = VimMode::VisualLine {
                        anchor_row: anchor.row,
                    };
                }
            }
            "\"" => self.awaiting_register = true,
            "h" | "<Left>" => {
                let c = self.effective_count();
                buf.move_left(c);
            }
            "l" | "<Right>" => {
                let c = self.effective_count();
                buf.move_right(c, true);
            }
            "j" | "<Down>" => {
                let c = self.effective_count();
                buf.move_down(c, true);
            }
            "k" | "<Up>" => {
                let c = self.effective_count();
                buf.move_up(c, true);
            }
            "0" => buf.set_cursor(Pos {
                row: buf.cursor().row,
                col: 0,
            }),
            "^" => {
                let r = buf.cursor().row;
                buf.set_cursor(Pos {
                    row: r,
                    col: buf.first_non_blank_col(r),
                });
            }
            "$" => {
                let r = buf.cursor().row;
                let len = char_len(buf.line(r));
                buf.set_cursor(Pos {
                    row: r,
                    col: len.saturating_sub(1),
                });
            }
            "w" | "W" => {
                let big = token == "W";
                let c = self.effective_count();
                let mut p = buf.cursor();
                for _ in 0..c {
                    p = motion_word_forward(buf, p, big, false);
                }
                buf.set_cursor(p);
            }
            "b" | "B" => {
                let big = token == "B";
                let c = self.effective_count();
                let mut p = buf.cursor();
                for _ in 0..c {
                    p = motion_word_backward(buf, p, big);
                }
                buf.set_cursor(p);
            }
            "e" | "E" => {
                let big = token == "E";
                let c = self.effective_count();
                let mut p = buf.cursor();
                for _ in 0..c {
                    p = motion_word_end(buf, p, big);
                }
                buf.set_cursor(p);
            }
            "G" => {
                let has_explicit = !self.count_digits.is_empty();
                let c = self.effective_count();
                let target_row = if has_explicit {
                    c.saturating_sub(1).min(buf.line_count() - 1)
                } else {
                    buf.line_count() - 1
                };
                buf.set_cursor(Pos {
                    row: target_row,
                    col: buf.first_non_blank_col(target_row),
                });
            }
            "g" => self.pending_prefix = Some("g".into()),
            "f" => self.pending_find = Some(FindCharDir::ForwardOn),
            "F" => self.pending_find = Some(FindCharDir::BackwardOn),
            "t" => self.pending_find = Some(FindCharDir::ForwardTill),
            "T" => self.pending_find = Some(FindCharDir::BackwardTill),
            "o" => {
                let cur = buf.cursor();
                match &mut self.mode {
                    VimMode::Visual { anchor } => {
                        let prev = *anchor;
                        *anchor = cur;
                        buf.set_cursor(prev);
                    }
                    VimMode::VisualLine { anchor_row } => {
                        let prev_row = *anchor_row;
                        *anchor_row = cur.row;
                        buf.set_cursor(Pos {
                            row: prev_row,
                            col: buf.first_non_blank_col(prev_row),
                        });
                    }
                    _ => {}
                }
            }
            "y" | "d" | "x" | "c" | "s" | ">" | "<" | "<Tab>" | "<S-Tab>" | "p" | "P" => {
                let Some((start, end, linewise)) = self.visual_selection_range(buf) else {
                    return VimEffect::None;
                };
                match token {
                    "y" => {
                        let yanked = if linewise {
                            buf.slice_lines(start.row, end.row)
                        } else {
                            let excl_end = inclusive_to_exclusive_end(buf, end);
                            buf.slice_range(start, excl_end)
                        };
                        self.store_register(Operator::Yank, yanked, linewise);
                        self.mode = VimMode::Normal;
                        buf.set_cursor(start);
                        buf.clamp_cursor_normal();
                    }
                    "d" | "x" => {
                        history.record(buf);
                        let deleted = if linewise {
                            buf.delete_lines(start.row, end.row)
                        } else {
                            let excl_end = inclusive_to_exclusive_end(buf, end);
                            buf.delete_range(start, excl_end)
                        };
                        self.store_register(Operator::Delete, deleted, linewise);
                        self.mode = VimMode::Normal;
                        buf.clamp_cursor_normal();
                    }
                    "c" | "s" => {
                        history.record(buf);
                        self.insert_snapshot_recorded = true;
                        if linewise {
                            let base_indent = {
                                let line = buf.line(start.row);
                                let nb = buf.first_non_blank_col(start.row);
                                line.chars().take(nb).collect::<String>()
                            };
                            let deleted = buf.delete_lines(start.row, end.row);
                            self.store_register(Operator::Change, deleted, true);
                            let insert_row = start.row.min(buf.line_count());
                            if buf.is_empty() {
                                buf.insert_str_raw(&base_indent);
                            } else {
                                buf.paste_linewise(&base_indent, false);
                                let col = char_len(&base_indent);
                                buf.set_cursor(Pos {
                                    row: insert_row.min(buf.line_count() - 1),
                                    col,
                                });
                            }
                        } else {
                            let excl_end = inclusive_to_exclusive_end(buf, end);
                            let deleted = buf.delete_range(start, excl_end);
                            self.store_register(Operator::Change, deleted, false);
                        }
                        self.enter_insert_mode(buf, history);
                    }
                    ">" | "<Tab>" => {
                        history.record(buf);
                        let count = self.effective_count();
                        for _ in 0..count {
                            buf.indent_lines(start.row, end.row);
                        }
                        self.mode = VimMode::Normal;
                        buf.set_cursor(Pos {
                            row: start.row,
                            col: buf.first_non_blank_col(start.row),
                        });
                        buf.clamp_cursor_normal();
                    }
                    "<" | "<S-Tab>" => {
                        history.record(buf);
                        let count = self.effective_count();
                        for _ in 0..count {
                            buf.dedent_lines(start.row, end.row);
                        }
                        self.mode = VimMode::Normal;
                        buf.set_cursor(Pos {
                            row: start.row,
                            col: buf.first_non_blank_col(start.row),
                        });
                        buf.clamp_cursor_normal();
                    }
                    "p" | "P" => {
                        let reg_val = self.read_register_for_paste();
                        history.record(buf);
                        let replaced = if linewise {
                            buf.delete_lines(start.row, end.row)
                        } else {
                            let excl_end = inclusive_to_exclusive_end(buf, end);
                            buf.delete_range(start, excl_end)
                        };
                        if reg_val.linewise {
                            buf.paste_linewise(&reg_val.text, false);
                        } else {
                            buf.insert_str_raw(&reg_val.text);
                        }
                        self.unnamed_reg = RegisterValue {
                            text: replaced,
                            linewise,
                        };
                        self.mode = VimMode::Normal;
                        buf.clamp_cursor_normal();
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        VimEffect::None
    }

    fn apply_char_motion(
        &mut self,
        from: Pos,
        to: Pos,
        inclusive: bool,
        buf: &mut EditorBuffer,
        history: &mut History,
    ) {
        if let Some(op) = self.pending_op.take() {
            let (start, mut end) = if from <= to { (from, to) } else { (to, from) };
            if inclusive {
                end = inclusive_to_exclusive_end(buf, end);
            }
            match op {
                Operator::Yank => {
                    let yanked = buf.slice_range(start, end);
                    self.store_register(Operator::Yank, yanked, false);
                    buf.set_cursor(start);
                    buf.clamp_cursor_normal();
                }
                Operator::Delete => {
                    history.record(buf);
                    let deleted = buf.delete_range(start, end);
                    self.store_register(Operator::Delete, deleted, false);
                    buf.clamp_cursor_normal();
                    self.finish_edit_recording();
                }
                Operator::Change => {
                    history.record(buf);
                    self.insert_snapshot_recorded = true;
                    let deleted = buf.delete_range(start, end);
                    self.store_register(Operator::Change, deleted, false);
                    self.enter_insert_mode(buf, history);
                }
                Operator::Indent => {
                    history.record(buf);
                    buf.indent_lines(start.row, end.row);
                    buf.clamp_cursor_normal();
                    self.finish_edit_recording();
                }
                Operator::Dedent => {
                    history.record(buf);
                    buf.dedent_lines(start.row, end.row);
                    buf.clamp_cursor_normal();
                    self.finish_edit_recording();
                }
            }
        } else {
            buf.set_cursor(to);
            buf.clamp_cursor_normal();
        }
    }

    fn apply_vertical_motion(
        &mut self,
        count: usize,
        down: bool,
        buf: &mut EditorBuffer,
        history: &mut History,
    ) {
        if let Some(op) = self.pending_op.take() {
            let cur_row = buf.cursor().row;
            let other_row = if down {
                (cur_row + count).min(buf.line_count() - 1)
            } else {
                cur_row.saturating_sub(count)
            };
            let (sr, er) = if cur_row <= other_row {
                (cur_row, other_row)
            } else {
                (other_row, cur_row)
            };
            self.execute_linewise_operator(op, sr, er, buf, history);
        } else if down {
            buf.move_down(count, true);
        } else {
            buf.move_up(count, true);
        }
    }

    fn apply_linewise_jump(
        &mut self,
        target_row: usize,
        buf: &mut EditorBuffer,
        history: &mut History,
    ) {
        if let Some(op) = self.pending_op.take() {
            let cur_row = buf.cursor().row;
            let (sr, er) = if cur_row <= target_row {
                (cur_row, target_row)
            } else {
                (target_row, cur_row)
            };
            self.execute_linewise_operator(op, sr, er, buf, history);
        } else {
            let col = buf.first_non_blank_col(target_row);
            buf.set_cursor(Pos {
                row: target_row,
                col,
            });
            buf.clamp_cursor_normal();
        }
    }

    fn apply_find_motion(
        &mut self,
        dir: FindCharDir,
        target: char,
        count: usize,
        buf: &mut EditorBuffer,
        history: &mut History,
    ) {
        if let Some(dest) = find_char_on_line(buf, dir, target, count) {
            let before = buf.cursor();
            let inclusive = matches!(dir, FindCharDir::ForwardOn | FindCharDir::ForwardTill);
            self.apply_char_motion(before, dest, inclusive, buf, history);
        } else {
            self.pending_op = None;
            self.finish_edit_recording();
        }
    }

    fn execute_linewise_operator(
        &mut self,
        op: Operator,
        start_row: usize,
        end_row: usize,
        buf: &mut EditorBuffer,
        history: &mut History,
    ) {
        match op {
            Operator::Yank => {
                let yanked = buf.slice_lines(start_row, end_row);
                self.store_register(Operator::Yank, yanked, true);
            }
            Operator::Delete => {
                history.record(buf);
                let deleted = buf.delete_lines(start_row, end_row);
                self.store_register(Operator::Delete, deleted, true);
                buf.clamp_cursor_normal();
                self.finish_edit_recording();
            }
            Operator::Change => {
                history.record(buf);
                self.insert_snapshot_recorded = true;
                let base_indent: String = {
                    let line = buf.line(start_row);
                    let nb = buf.first_non_blank_col(start_row);
                    line.chars().take(nb).collect()
                };
                let deleted = buf.delete_lines(start_row, end_row);
                self.store_register(Operator::Change, deleted, true);
                if buf.is_empty() {
                    buf.insert_str_raw(&base_indent);
                } else {
                    let target = start_row.min(buf.line_count() - 1);
                    buf.set_cursor(Pos {
                        row: target,
                        col: 0,
                    });
                    buf.paste_linewise(&base_indent, false);
                    buf.set_cursor(Pos {
                        row: target,
                        col: char_len(&base_indent),
                    });
                }
                self.enter_insert_mode(buf, history);
            }
            Operator::Indent => {
                history.record(buf);
                buf.indent_lines(start_row, end_row);
                buf.set_cursor(Pos {
                    row: start_row,
                    col: buf.first_non_blank_col(start_row),
                });
                buf.clamp_cursor_normal();
                self.finish_edit_recording();
            }
            Operator::Dedent => {
                history.record(buf);
                buf.dedent_lines(start_row, end_row);
                buf.set_cursor(Pos {
                    row: start_row,
                    col: buf.first_non_blank_col(start_row),
                });
                buf.clamp_cursor_normal();
                self.finish_edit_recording();
            }
        }
    }

    pub fn is_case_insensitive_search(&self, pattern: &str) -> bool {
        if !self.options.ignorecase {
            return false;
        }
        if self.options.smartcase && pattern.chars().any(char::is_uppercase) {
            return false;
        }
        true
    }

    fn execute_search(
        &mut self,
        pattern: &str,
        forward: bool,
        buf: &mut EditorBuffer,
    ) -> VimEffect {
        let pat = if pattern.is_empty() {
            if let Some((prev, _)) = &self.last_search {
                prev.clone()
            } else {
                return VimEffect::None;
            }
        } else {
            self.last_search = Some((pattern.to_string(), forward));
            pattern.to_string()
        };

        let ci = self.is_case_insensitive_search(&pat);
        if let Some(found) = find_pattern(buf, &pat, forward, ci) {
            buf.set_cursor(found);
            buf.clamp_cursor_normal();
            self.search_highlight_active = self.options.hlsearch;
            VimEffect::None
        } else {
            VimEffect::StatusMessage(format!("パターンが見つかりません: {pat}"))
        }
    }
}

fn split_lhs_rhs(args: &str) -> Result<(&str, &str), String> {
    let trimmed = args.trim();
    let Some(idx) = trimmed.find(char::is_whitespace) else {
        return Err("{lhs} {rhs} の形式ではありません".into());
    };
    let lhs = &trimmed[..idx];
    let rhs = trimmed[idx..].trim_start();
    if lhs.is_empty() || rhs.is_empty() {
        return Err("{lhs} {rhs} の形式ではありません".into());
    }
    Ok((lhs, rhs))
}

fn inclusive_to_exclusive_end(buf: &EditorBuffer, pos: Pos) -> Pos {
    let len = char_len(buf.line(pos.row));
    Pos {
        row: pos.row,
        col: (pos.col + 1).min(len),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CharClass {
    Space,
    Word,
    Punct,
}

fn classify_char(c: char, big_word: bool) -> CharClass {
    if c.is_whitespace() {
        CharClass::Space
    } else if big_word || c.is_alphanumeric() || c == '_' {
        CharClass::Word
    } else {
        CharClass::Punct
    }
}

fn motion_word_forward(buf: &EditorBuffer, from: Pos, big: bool, for_operator: bool) -> Pos {
    let total_rows = buf.line_count();
    let mut row = from.row;
    let mut chars: Vec<char> = buf.line(row).chars().collect();
    let mut col = from.col;

    if col < chars.len() {
        let start_cls = classify_char(chars[col], big);
        if start_cls != CharClass::Space {
            while col < chars.len() && classify_char(chars[col], big) == start_cls {
                col += 1;
            }
        }
        while col < chars.len() && classify_char(chars[col], big) == CharClass::Space {
            col += 1;
        }
        if col < chars.len() {
            return Pos { row, col };
        }
    }

    if for_operator {
        return Pos {
            row,
            col: chars.len(),
        };
    }

    while row + 1 < total_rows {
        row += 1;
        chars = buf.line(row).chars().collect();
        if chars.is_empty() {
            return Pos { row, col: 0 };
        }
        let first_non_space = chars.iter().position(|&c| !c.is_whitespace()).unwrap_or(0);
        if first_non_space < chars.len() && !chars[first_non_space].is_whitespace() {
            return Pos {
                row,
                col: first_non_space,
            };
        }
    }

    Pos {
        row,
        col: chars.len().saturating_sub(1),
    }
}

fn motion_word_backward(buf: &EditorBuffer, from: Pos, big: bool) -> Pos {
    let mut row = from.row;
    let mut col = from.col;

    loop {
        let chars: Vec<char> = buf.line(row).chars().collect();
        if col > 0 && !chars.is_empty() {
            let mut i = col.min(chars.len()) - 1;
            while i > 0 && classify_char(chars[i], big) == CharClass::Space {
                i -= 1;
            }
            if classify_char(chars[i], big) != CharClass::Space {
                let cls = classify_char(chars[i], big);
                while i > 0 && classify_char(chars[i - 1], big) == cls {
                    i -= 1;
                }
                return Pos { row, col: i };
            }
        }
        if row == 0 {
            return Pos { row: 0, col: 0 };
        }
        row -= 1;
        col = char_len(buf.line(row));
        if col == 0 {
            return Pos { row, col: 0 };
        }
    }
}

fn motion_word_end(buf: &EditorBuffer, from: Pos, big: bool) -> Pos {
    let total_rows = buf.line_count();
    let mut row = from.row;
    let mut col = from.col + 1;

    loop {
        let chars: Vec<char> = buf.line(row).chars().collect();
        while col < chars.len() && classify_char(chars[col], big) == CharClass::Space {
            col += 1;
        }
        if col < chars.len() {
            let cls = classify_char(chars[col], big);
            while col + 1 < chars.len() && classify_char(chars[col + 1], big) == cls {
                col += 1;
            }
            return Pos { row, col };
        }
        if row + 1 >= total_rows {
            return Pos {
                row,
                col: chars.len().saturating_sub(1),
            };
        }
        row += 1;
        col = 0;
    }
}

fn find_char_on_line(
    buf: &EditorBuffer,
    dir: FindCharDir,
    target: char,
    count: usize,
) -> Option<Pos> {
    let row = buf.cursor().row;
    let chars: Vec<char> = buf.line(row).chars().collect();
    let mut col = buf.cursor().col;

    for _ in 0..count {
        match dir {
            FindCharDir::ForwardOn | FindCharDir::ForwardTill => {
                let start = col + 1;
                if start >= chars.len() {
                    return None;
                }
                let found = chars[start..]
                    .iter()
                    .position(|&c| c == target)
                    .map(|off| start + off)?;
                col = found;
            }
            FindCharDir::BackwardOn | FindCharDir::BackwardTill => {
                if col == 0 || chars.is_empty() {
                    return None;
                }
                let end = col.min(chars.len());
                let found = chars[..end].iter().rposition(|&c| c == target)?;
                col = found;
            }
        }
    }

    let final_col = match dir {
        FindCharDir::ForwardOn | FindCharDir::BackwardOn => col,
        FindCharDir::ForwardTill => col.saturating_sub(1),
        FindCharDir::BackwardTill => (col + 1).min(chars.len().saturating_sub(1)),
    };
    Some(Pos {
        row,
        col: final_col,
    })
}

fn word_under_cursor(buf: &EditorBuffer) -> Option<String> {
    let cur = buf.cursor();
    let chars: Vec<char> = buf.line(cur.row).chars().collect();
    if cur.col >= chars.len() {
        return None;
    }
    if chars[cur.col].is_whitespace() {
        return None;
    }
    let cls = classify_char(chars[cur.col], false);
    let mut s = cur.col;
    while s > 0 && classify_char(chars[s - 1], false) == cls {
        s -= 1;
    }
    let mut e = cur.col;
    while e + 1 < chars.len() && classify_char(chars[e + 1], false) == cls {
        e += 1;
    }
    Some(chars[s..=e].iter().collect())
}

pub fn find_line_matches(line: &str, pattern: &str, case_insensitive: bool) -> Vec<(usize, usize)> {
    if pattern.is_empty() {
        return Vec::new();
    }
    let line_chars: Vec<char> = line.chars().collect();
    let pat_chars: Vec<char> = pattern.chars().collect();
    if pat_chars.len() > line_chars.len() {
        return Vec::new();
    }

    let mut matches = Vec::new();
    let mut i = 0;
    while i + pat_chars.len() <= line_chars.len() {
        let matched = line_chars[i..i + pat_chars.len()]
            .iter()
            .zip(&pat_chars)
            .all(|(&a, &b)| {
                if case_insensitive {
                    a.to_lowercase().eq(b.to_lowercase())
                } else {
                    a == b
                }
            });
        if matched {
            matches.push((i, i + pat_chars.len()));
            i += pat_chars.len().max(1);
        } else {
            i += 1;
        }
    }
    matches
}

fn find_pattern(
    buf: &EditorBuffer,
    pattern: &str,
    forward: bool,
    case_insensitive: bool,
) -> Option<Pos> {
    let cur = buf.cursor();
    let total = buf.line_count();

    if forward {
        for offset in 0..=total {
            let row = (cur.row + offset) % total;
            for (start_col, _) in find_line_matches(buf.line(row), pattern, case_insensitive) {
                if offset == 0 && start_col <= cur.col {
                    continue;
                }
                if offset == total && start_col > cur.col {
                    continue;
                }
                return Some(Pos {
                    row,
                    col: start_col,
                });
            }
        }
    } else {
        for offset in 0..=total {
            let row = (cur.row + total - (offset % total)) % total;
            let matches = find_line_matches(buf.line(row), pattern, case_insensitive);
            for (start_col, _) in matches.into_iter().rev() {
                if offset == 0 && start_col >= cur.col {
                    continue;
                }
                if offset == total && start_col < cur.col {
                    continue;
                }
                return Some(Pos {
                    row,
                    col: start_col,
                });
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vim::clipboard::MemoryClipboard;
    use std::sync::{Arc, Mutex};

    #[derive(Clone, Default)]
    struct SharedClipboard(Arc<Mutex<Option<String>>>);

    impl ClipboardProvider for SharedClipboard {
        fn read_text(&mut self) -> Option<String> {
            self.0.lock().unwrap().clone()
        }
        fn write_text(&mut self, text: &str) -> bool {
            *self.0.lock().unwrap() = Some(text.to_string());
            true
        }
    }

    fn feed_tokens(
        vim: &mut VimEngine,
        tokens: &[&str],
        buf: &mut EditorBuffer,
        hist: &mut History,
    ) -> VimEffect {
        let mut last = VimEffect::None;
        for &t in tokens {
            last = vim.process_initial_token(t.to_string(), buf, hist);
        }
        last
    }

    #[test]
    fn vim_smart_open_line_and_insert_editing() {
        let mut buf = EditorBuffer::from_text("src/");
        let mut hist = History::new();
        let mut vim = VimEngine::new().with_clipboard_provider(Box::new(MemoryClipboard::new()));

        feed_tokens(
            &mut vim,
            &["o", "m", "a", "i", "n", ".", "r", "s", "<Esc>"],
            &mut buf,
            &mut hist,
        );
        assert_eq!(buf.text(), "src/\n\tmain.rs");
        assert_eq!(vim.mode, VimMode::Normal);

        // Undo 1回で Insert セッション全体が戻る
        feed_tokens(&mut vim, &["u"], &mut buf, &mut hist);
        assert_eq!(buf.text(), "src/");
    }

    #[test]
    fn vimrc_leader_and_digit_mapping_and_clipboard_sync() {
        let shared = SharedClipboard::default();
        let mut buf = EditorBuffer::from_text("src/\n\tApp.tsx\nREADME.md");
        let mut hist = History::new();
        let mut vim = VimEngine::new().with_clipboard_provider(Box::new(shared.clone()));

        let vimrc = r#"
            let mapleader = " "
            inoremap jk <Esc>
            nnoremap <leader>w :w<CR>
            nnoremap 1 0
        "#;
        let (parsed, failed) = vim.apply_vimrc(vimrc, &mut buf);
        assert!(parsed.skipped.is_empty());
        assert!(failed.is_empty());

        // カーソルを行末へ移動し、`1` マップで行頭 (`0`) に戻ることを検証
        feed_tokens(&mut vim, &["$"], &mut buf, &mut hist);
        assert_eq!(buf.cursor().col, 3);
        feed_tokens(&mut vim, &["1"], &mut buf, &mut hist);
        assert_eq!(buf.cursor().col, 0);

        // `<Space>w` で `:w<CR>` が発火する
        let eff = feed_tokens(&mut vim, &["<Space>", "w"], &mut buf, &mut hist);
        assert_eq!(eff, VimEffect::Write(None));

        // `yy` でクリップボードにもコピーされる (unnamedplus)
        feed_tokens(&mut vim, &["y", "y"], &mut buf, &mut hist);
        assert_eq!(shared.0.lock().unwrap().as_deref(), Some("src/\n"));

        // `dd` はクリップボードを上書きせず、直後の `p` では削除した行を貼り付ける
        feed_tokens(&mut vim, &["j", "d", "d", "p"], &mut buf, &mut hist);
        assert_eq!(buf.text(), "src/\nREADME.md\n\tApp.tsx");

        // 外部アプリでコピーされたテキストがあれば `p` でそれを貼り付ける
        *shared.0.lock().unwrap() = Some("Cargo.toml\n".to_string());
        feed_tokens(&mut vim, &["p"], &mut buf, &mut hist);
        assert_eq!(buf.text(), "src/\nREADME.md\n\tApp.tsx\nCargo.toml");
    }
}
