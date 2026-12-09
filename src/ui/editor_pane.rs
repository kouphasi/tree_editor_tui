use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Position, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Paragraph},
};

use crate::{
    editor::{
        EditorBuffer, Pos,
        buffer::{char_len, display_width_of_char},
    },
    vim::{VimEngine, VimMode, find_line_matches},
};

use super::theme::Palette;

const PLACEHOLDER_LINES: &[&str] = &[
    "例:",
    "src/",
    "  components/",
    "    Button.tsx",
    "    Modal.tsx",
    "  lib/",
    "    tree.ts",
    "  App.tsx",
    "README.md",
];

pub struct EditorRenderContext<'a> {
    pub buffer: &'a mut EditorBuffer,
    pub vim: &'a VimEngine,
    pub palette: Palette,
    pub focused: bool,
    pub modal_open: bool,
    pub status_message: Option<&'a str>,
}

pub fn render_editor_pane(frame: &mut Frame, area: Rect, ctx: EditorRenderContext<'_>) {
    let p = ctx.palette;
    let border_color = if ctx.focused {
        p.border_active
    } else {
        p.border_inactive
    };

    let mut left_title_spans = vec![Span::styled(
        " 入力 ",
        Style::default().fg(p.ink).add_modifier(Modifier::BOLD),
    )];

    if ctx.vim.enabled {
        let mode_bg = match ctx.vim.mode {
            VimMode::Normal => p.mode_normal_bg,
            VimMode::Insert => p.mode_insert_bg,
            VimMode::Visual { .. } | VimMode::VisualLine { .. } => p.mode_visual_bg,
            VimMode::Command { .. } => p.mode_command_bg,
        };
        left_title_spans.push(Span::styled(
            format!(" -- {} -- ", ctx.vim.mode.label()),
            Style::default()
                .bg(mode_bg)
                .fg(p.on_accent)
                .add_modifier(Modifier::BOLD),
        ));
    }

    let line_count_label = format!(" {} 行 ", ctx.buffer.display_line_count());
    let right_title = Line::from(Span::styled(
        line_count_label,
        Style::default().fg(p.ink_muted),
    ))
    .right_aligned();

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(border_color))
        .style(Style::default().bg(p.surface))
        .title(Line::from(left_title_spans))
        .title(right_title);

    let inner = block.inner(area);
    frame.render_widget(block, area);

    if inner.width == 0 || inner.height == 0 {
        return;
    }

    let pending_status = ctx.vim.pending_status();
    let show_bottom_bar = matches!(ctx.vim.mode, VimMode::Command { .. })
        || !pending_status.is_empty()
        || ctx.status_message.is_some();

    let (editor_area, bottom_bar_area) = if show_bottom_bar && inner.height >= 2 {
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Min(1), Constraint::Length(1)])
            .split(inner);
        (chunks[0], Some(chunks[1]))
    } else {
        (inner, None)
    };

    // 行番号ガター幅
    let show_gutter = ctx.vim.enabled && (ctx.vim.options.number || ctx.vim.options.relativenumber);
    let gutter_width = if show_gutter {
        let digits = ctx.buffer.line_count().max(1).to_string().len().max(2);
        (digits + 2) as u16
    } else {
        1 // 左余白1カラム
    };

    let text_width = editor_area.width.saturating_sub(gutter_width) as usize;
    let text_height = editor_area.height as usize;

    ctx.buffer
        .ensure_cursor_visible(text_height, text_width.max(1));

    let cursor = ctx.buffer.cursor();
    let scroll_row = ctx.buffer.scroll_row;
    let scroll_vcol = ctx.buffer.scroll_vcol;
    let tab_stop = ctx.buffer.tab_stop.max(1);

    let show_block_cursor = ctx.focused
        && !ctx.modal_open
        && ctx.vim.enabled
        && matches!(
            ctx.vim.mode,
            VimMode::Normal | VimMode::Visual { .. } | VimMode::VisualLine { .. }
        );

    // 空バッファ時はプレースホルダーを表示
    if ctx.buffer.is_empty() {
        let mut lines = Vec::with_capacity(text_height);
        for i in 0..text_height {
            let mut spans = Vec::new();
            if show_gutter {
                if i == 0 {
                    let num_w = (gutter_width as usize).saturating_sub(1);
                    spans.push(Span::styled(
                        format!("{:>width$} ", 1, width = num_w),
                        Style::default().fg(p.accent),
                    ));
                } else {
                    spans.push(Span::raw(" ".repeat(gutter_width as usize)));
                }
            } else {
                spans.push(Span::raw(" "));
            }

            if i == 0 && show_block_cursor {
                let placeholder_first = PLACEHOLDER_LINES[0];
                let mut chars = placeholder_first.chars();
                let first_ch = chars.next().unwrap_or(' ');
                let rest: String = chars.collect();
                spans.push(Span::styled(
                    first_ch.to_string(),
                    Style::default().bg(p.cursor_block_bg).fg(p.cursor_block_fg),
                ));
                spans.push(Span::styled(rest, Style::default().fg(p.placeholder)));
            } else if let Some(&ph) = PLACEHOLDER_LINES.get(i) {
                spans.push(Span::styled(ph, Style::default().fg(p.placeholder)));
            }
            lines.push(Line::from(spans));
        }

        frame.render_widget(Paragraph::new(lines), editor_area);
    } else {
        let visual_sel = ctx.vim.visual_selection_range(ctx.buffer);
        let active_search = if ctx.vim.search_highlight_active {
            ctx.vim
                .last_search
                .as_ref()
                .map(|(pat, _)| (pat.as_str(), ctx.vim.is_case_insensitive_search(pat)))
        } else {
            None
        };

        let mut rendered_lines = Vec::with_capacity(text_height);
        for view_idx in 0..text_height {
            let row = scroll_row + view_idx;
            if row >= ctx.buffer.line_count() {
                rendered_lines.push(Line::from(Span::styled(
                    "~",
                    Style::default().fg(p.placeholder),
                )));
                continue;
            }

            let mut spans = Vec::new();
            if show_gutter {
                let num_w = (gutter_width as usize).saturating_sub(1);
                let num_val = if ctx.vim.options.relativenumber && row != cursor.row {
                    row.abs_diff(cursor.row)
                } else {
                    row + 1
                };
                let style = if row == cursor.row {
                    Style::default().fg(p.accent).add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(p.ink_muted)
                };
                spans.push(Span::styled(
                    format!("{:>width$} ", num_val, width = num_w),
                    style,
                ));
            } else {
                spans.push(Span::raw(" "));
            }

            let line_str = ctx.buffer.line(row);
            let search_ranges = active_search
                .map(|(pat, ci)| find_line_matches(line_str, pat, ci))
                .unwrap_or_default();

            let mut vcol = 0usize;
            let line_char_count = char_len(line_str);

            for (char_idx, ch) in line_str.chars().enumerate() {
                let w = display_width_of_char(ch, vcol, tab_stop);
                let cell_text = if ch == '\t' {
                    " ".repeat(w)
                } else {
                    ch.to_string()
                };

                if vcol + w > scroll_vcol && vcol < scroll_vcol + text_width {
                    let is_cursor =
                        show_block_cursor && row == cursor.row && char_idx == cursor.col;
                    let is_selected = is_pos_in_visual(Pos { row, col: char_idx }, visual_sel);
                    let is_search_hit = search_ranges
                        .iter()
                        .any(|&(s, e)| char_idx >= s && char_idx < e);

                    let style = if is_cursor {
                        Style::default().bg(p.cursor_block_bg).fg(p.cursor_block_fg)
                    } else if is_selected {
                        Style::default().bg(p.selection_bg).fg(p.ink)
                    } else if is_search_hit {
                        Style::default().bg(p.search_bg).fg(p.search_fg)
                    } else {
                        Style::default().fg(p.ink)
                    };

                    spans.push(Span::styled(cell_text, style));
                }
                vcol += w;
            }

            // 空行や行末でのブロックカーソル・Visual Line 選択余白の描画
            let is_visual_line_row =
                visual_sel.is_some_and(|(s, e, lw)| lw && row >= s.row && row <= e.row);
            if show_block_cursor && row == cursor.row && cursor.col >= line_char_count {
                spans.push(Span::styled(
                    " ",
                    Style::default().bg(p.cursor_block_bg).fg(p.cursor_block_fg),
                ));
            } else if is_visual_line_row && line_char_count == 0 {
                spans.push(Span::styled(" ", Style::default().bg(p.selection_bg)));
            }

            rendered_lines.push(Line::from(spans));
        }

        frame.render_widget(Paragraph::new(rendered_lines), editor_area);
    }

    // 下部 Ex コマンド / 検索 / ステータスバー描画
    if let Some(bar_rect) = bottom_bar_area {
        if let VimMode::Command { kind, input } = &ctx.vim.mode {
            let cmd_text = format!(" {}{}", kind.prefix_char(), input);
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    cmd_text.clone(),
                    Style::default().fg(p.ink).add_modifier(Modifier::BOLD),
                ))),
                bar_rect,
            );
            if ctx.focused && !ctx.modal_open {
                let cx =
                    bar_rect.x + (char_len(&cmd_text) as u16).min(bar_rect.width.saturating_sub(1));
                frame.set_cursor_position(Position::new(cx, bar_rect.y));
            }
            return;
        } else if !pending_status.is_empty() {
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    format!(" {pending_status}"),
                    Style::default().fg(p.accent),
                )))
                .right_aligned(),
                bar_rect,
            );
        } else if let Some(msg) = ctx.status_message {
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    format!(" {msg}"),
                    Style::default().fg(p.ink_secondary),
                ))),
                bar_rect,
            );
        }
    }

    // ネイティブターミナルカーソル位置の更新（Insert モードまたは Vim OFF 時）
    if ctx.focused && !ctx.modal_open && !show_block_cursor {
        let cursor_vcol = ctx.buffer.cursor_visual_col();
        let rel_y = cursor.row.saturating_sub(scroll_row) as u16;
        let rel_x = gutter_width + cursor_vcol.saturating_sub(scroll_vcol) as u16;
        if rel_y < editor_area.height && rel_x < editor_area.width {
            frame.set_cursor_position(Position::new(editor_area.x + rel_x, editor_area.y + rel_y));
        }
    }
}

fn is_pos_in_visual(pos: Pos, sel: Option<(Pos, Pos, bool)>) -> bool {
    let Some((start, end, linewise)) = sel else {
        return false;
    };
    if linewise {
        pos.row >= start.row && pos.row <= end.row
    } else {
        pos >= start && pos <= end
    }
}
