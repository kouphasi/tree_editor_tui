use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Position, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, Paragraph, Wrap},
};

use crate::{
    editor::{EditorBuffer, buffer::display_width_of_char},
    vim::vimrc::{ParsedVimrc, parse_vimrc},
};

use super::theme::Palette;

const VIMRC_SAMPLE: &[&str] = &[
    "\" 例",
    "let mapleader = \" \"",
    "inoremap jk <Esc>",
    "nnoremap <leader>w :w<CR>",
    "nnoremap H ^",
    "nnoremap L $",
    "set ignorecase smartcase",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VimModalFocus {
    Toggle,
    VimrcEditor,
    SaveButton,
    CancelButton,
}

impl VimModalFocus {
    pub fn next(self) -> Self {
        match self {
            Self::Toggle => Self::VimrcEditor,
            Self::VimrcEditor => Self::SaveButton,
            Self::SaveButton => Self::CancelButton,
            Self::CancelButton => Self::Toggle,
        }
    }

    pub fn prev(self) -> Self {
        match self {
            Self::Toggle => Self::CancelButton,
            Self::VimrcEditor => Self::Toggle,
            Self::SaveButton => Self::VimrcEditor,
            Self::CancelButton => Self::SaveButton,
        }
    }
}

#[derive(Debug, Clone)]
pub struct VimSettingsModalState {
    pub enabled: bool,
    pub buffer: EditorBuffer,
    pub parsed: ParsedVimrc,
    pub focus: VimModalFocus,
}

impl VimSettingsModalState {
    pub fn new(enabled: bool, vimrc_text: &str) -> Self {
        let mut buffer = EditorBuffer::from_text(vimrc_text);
        buffer.expand_tab = true;
        buffer.tab_stop = 2;
        let parsed = parse_vimrc(vimrc_text);
        Self {
            enabled,
            buffer,
            parsed,
            focus: VimModalFocus::VimrcEditor,
        }
    }

    pub fn refresh_parsed(&mut self) {
        self.parsed = parse_vimrc(&self.buffer.text());
    }
}

fn centered_rect(percent_x: u16, percent_y: u16, area: Rect) -> Rect {
    let vert = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - percent_y) / 2),
            Constraint::Percentage(percent_y),
            Constraint::Percentage((100 - percent_y) / 2),
        ])
        .split(area);

    Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .split(vert[1])[1]
}

const NVIM_HINTS: &[(&str, &str)] = &[
    ("Alt+c / :w", "生成されたツリー図をクリップボードへコピー"),
    (":w path", "ツリー図をファイルへ書き出し"),
    (
        "F2",
        "テーマ切り替え（Dark / Light、Neovim の配色は対象外）",
    ),
    (
        "Alt+← / Alt+→",
        "左エディタと右プレビューのフォーカス切り替え",
    ),
    ("F1", "このヘルプを表示（プレビュー上では ? でも表示）"),
    (
        "Ctrl+q / :q!",
        "終了（--print 指定時はツリー図を標準出力へ出す）",
    ),
    (":wq", "ツリー図をコピーして終了"),
    ("その他のキー", "すべて Neovim に渡す"),
    ("Esc", "モーダルを閉じる"),
];

pub fn render_help_modal(frame: &mut Frame, area: Rect, nvim_mode: bool, p: Palette) {
    let modal_area = centered_rect(64, 72, area);
    frame.render_widget(Clear, modal_area);

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(p.border_active))
        .style(Style::default().bg(p.surface))
        .title(Line::from(Span::styled(
            " キー操作ヘルプ ",
            Style::default().fg(p.ink).add_modifier(Modifier::BOLD),
        )));

    let inner = block.inner(modal_area);
    frame.render_widget(block, modal_area);

    let hints: &[(&str, &str)] = &[
        (
            "Tab / Shift+Tab",
            "現在行（またはVisual選択行）の字下げ / 字下げ戻し",
        ),
        (
            "Enter / o",
            "改行して自動インデント（末尾 / なら1段深くする）",
        ),
        ("/", "行末に付けると空でもフォルダとして扱う"),
        (
            "Ctrl+y / :copy",
            "生成されたツリー図をクリップボードへコピー",
        ),
        (
            ":w [path]",
            "ツリー図をコピー（path指定時はファイルへ書き出し）",
        ),
        ("F2", "テーマ切り替え（Dark / Light）"),
        ("F3 / :vim", "Vim ON/OFF および vimrc 設定モーダルを開く"),
        (
            "Alt+← / Alt+→",
            "左エディタと右プレビューのフォーカス切り替え",
        ),
        (
            "F1 / :help",
            "このヘルプを表示（プレビュー上では ? でも表示）",
        ),
        (
            "Ctrl+q / :q",
            "終了（--print 指定時はツリー図を標準出力へ出す）",
        ),
        ("Esc", "モーダルを閉じる"),
    ];

    let hints = if nvim_mode { NVIM_HINTS } else { hints };

    let mut lines = Vec::new();
    lines.push(Line::raw(""));
    for &(key, desc) in hints {
        lines.push(Line::from(vec![
            Span::raw("  "),
            Span::styled(
                format!("{key:<17}"),
                Style::default().fg(p.accent).add_modifier(Modifier::BOLD),
            ),
            Span::raw(" "),
            Span::styled(desc, Style::default().fg(p.ink)),
        ]));
    }
    lines.push(Line::raw(""));
    lines.push(
        Line::from(Span::styled(
            "[Esc / Enter] 閉じる ",
            Style::default().fg(p.ink_muted),
        ))
        .right_aligned(),
    );

    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
}

pub fn render_vim_settings_modal(
    frame: &mut Frame,
    area: Rect,
    state: &mut VimSettingsModalState,
    p: Palette,
) {
    let modal_area = centered_rect(74, 80, area);
    frame.render_widget(Clear, modal_area);

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(p.border_active))
        .style(Style::default().bg(p.surface))
        .title(Line::from(Span::styled(
            " Vim 設定 (Ctrl+s で保存 / Tab で項目移動 / Esc でキャンセル) ",
            Style::default().fg(p.ink).add_modifier(Modifier::BOLD),
        )));

    let inner = block.inner(modal_area);
    frame.render_widget(block, modal_area);

    if inner.height < 8 || inner.width < 20 {
        return;
    }

    let skipped_height = if state.parsed.skipped.is_empty() {
        1
    } else {
        (state.parsed.skipped.len() + 1).min(4) as u16
    };

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(2),              // チェックボックス
            Constraint::Min(5),                 // vimrc 入力欄
            Constraint::Length(1),              // 対応説明ノート
            Constraint::Length(skipped_height), // 未対応行一覧
            Constraint::Length(2),              // ボタン行
        ])
        .split(inner);

    // 1. チェックボックス
    let check_mark = if state.enabled { "[x]" } else { "[ ]" };
    let toggle_style = if state.focus == VimModalFocus::Toggle {
        Style::default()
            .fg(p.accent)
            .add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
    } else {
        Style::default().fg(p.ink)
    };
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::raw(" "),
            Span::styled(
                format!("{check_mark} Vim モードを有効にする (Space で切替)"),
                toggle_style,
            ),
        ])),
        chunks[0],
    );

    // 2. vimrc テキストエリア
    let editor_border = if state.focus == VimModalFocus::VimrcEditor {
        p.border_active
    } else {
        p.border_inactive
    };
    let vimrc_block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(editor_border))
        .style(Style::default().bg(p.bg))
        .title(Span::styled(
            " vimrc ",
            Style::default().fg(p.ink_secondary),
        ));
    let vimrc_inner = vimrc_block.inner(chunks[1]);
    frame.render_widget(vimrc_block, chunks[1]);

    let vh = vimrc_inner.height as usize;
    let vw = vimrc_inner.width.saturating_sub(1) as usize;
    state.buffer.ensure_cursor_visible(vh, vw.max(1));

    if state.buffer.is_empty() {
        let ph_lines: Vec<Line> = VIMRC_SAMPLE
            .iter()
            .take(vh)
            .map(|&l| {
                Line::from(Span::styled(
                    format!(" {l}"),
                    Style::default().fg(p.placeholder),
                ))
            })
            .collect();
        frame.render_widget(Paragraph::new(ph_lines), vimrc_inner);
    } else {
        let mut lines = Vec::with_capacity(vh);
        for row in state.buffer.scroll_row..(state.buffer.scroll_row + vh) {
            if row >= state.buffer.line_count() {
                break;
            }
            let raw = state.buffer.line(row);
            let mut expanded = String::from(" ");
            let mut vcol = 0;
            for ch in raw.chars() {
                let w = display_width_of_char(ch, vcol, state.buffer.tab_stop);
                if ch == '\t' {
                    expanded.push_str(&" ".repeat(w));
                } else {
                    expanded.push(ch);
                }
                vcol += w;
            }
            let style = if raw.trim_start().starts_with('"') {
                Style::default().fg(p.ink_muted)
            } else {
                Style::default().fg(p.ink)
            };
            lines.push(Line::from(Span::styled(expanded, style)));
        }
        frame.render_widget(Paragraph::new(lines), vimrc_inner);
    }

    if state.focus == VimModalFocus::VimrcEditor && vimrc_inner.height > 0 && vimrc_inner.width > 1
    {
        let cur = state.buffer.cursor();
        let cy = vimrc_inner.y + cur.row.saturating_sub(state.buffer.scroll_row) as u16;
        let cx = vimrc_inner.x
            + 1
            + state
                .buffer
                .cursor_visual_col()
                .saturating_sub(state.buffer.scroll_vcol) as u16;
        if cy < vimrc_inner.y + vimrc_inner.height && cx < vimrc_inner.x + vimrc_inner.width {
            frame.set_cursor_position(Position::new(cx, cy));
        }
    }

    // 3. 説明ノート
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            " 対応: map / noremap 系・set (clipboard / ignorecase / smartcase / nu / rnu 等)・let mapleader",
            Style::default().fg(p.ink_muted),
        ))),
        chunks[2],
    );

    // 4. 未対応行（skipped）のリアルタイム表示
    if state.parsed.skipped.is_empty() {
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                " ✓ 未対応の行はありません",
                Style::default().fg(p.ink_muted),
            ))),
            chunks[3],
        );
    } else {
        let mut warn_lines = vec![Line::from(Span::styled(
            format!(
                " ⚠ 未対応のため無視される行: {} 件",
                state.parsed.skipped.len()
            ),
            Style::default().fg(p.warn_fg).add_modifier(Modifier::BOLD),
        ))];
        for s in state
            .parsed
            .skipped
            .iter()
            .take((skipped_height as usize).saturating_sub(1))
        {
            warn_lines.push(Line::from(Span::styled(
                format!("   {}: {} — {}", s.line, s.text, s.reason),
                Style::default().fg(p.warn_fg),
            )));
        }
        frame.render_widget(Paragraph::new(warn_lines), chunks[3]);
    }

    // 5. アクションボタン
    let cancel_style = if state.focus == VimModalFocus::CancelButton {
        Style::default()
            .bg(p.ink_secondary)
            .fg(p.on_accent)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(p.ink_muted)
    };
    let save_style = if state.focus == VimModalFocus::SaveButton {
        Style::default()
            .bg(p.accent)
            .fg(p.on_accent)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(p.accent).add_modifier(Modifier::BOLD)
    };

    let actions = Line::from(vec![
        Span::styled(" [ キャンセル (Esc) ] ", cancel_style),
        Span::raw("  "),
        Span::styled(" [ 保存 (Ctrl+s) ] ", save_style),
        Span::raw(" "),
    ])
    .right_aligned();

    frame.render_widget(Paragraph::new(actions), chunks[4]);
}
