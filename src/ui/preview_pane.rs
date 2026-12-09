use ratatui::{
    Frame,
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Paragraph},
};

use crate::domain::TreeLine;

use super::theme::Palette;

pub struct PreviewRenderContext<'a> {
    pub lines: &'a [TreeLine],
    pub source_lines: &'a [usize],
    pub editor_cursor_row: usize,
    pub scroll_row: &'a mut usize,
    pub auto_follow: bool,
    pub palette: Palette,
    pub focused: bool,
}

pub fn render_preview_pane(frame: &mut Frame, area: Rect, ctx: PreviewRenderContext<'_>) {
    let p = ctx.palette;
    let border_color = if ctx.focused {
        p.border_active
    } else {
        p.border_inactive
    };

    let dirs = ctx.lines.iter().filter(|l| l.directory).count();
    let files = ctx.lines.len().saturating_sub(dirs);

    let left_title = Line::from(Span::styled(
        " プレビュー ",
        Style::default().fg(p.ink).add_modifier(Modifier::BOLD),
    ));
    let right_title = Line::from(Span::styled(
        format!(" {dirs} フォルダ · {files} ファイル "),
        Style::default().fg(p.ink_muted),
    ))
    .right_aligned();

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(border_color))
        .style(Style::default().bg(p.surface))
        .title(left_title)
        .title(right_title);

    let inner = block.inner(area);
    frame.render_widget(block, area);

    if inner.width == 0 || inner.height == 0 {
        return;
    }

    if ctx.lines.is_empty() {
        let empty_msg = Paragraph::new(Line::from(Span::styled(
            " 左に入力するとここにツリー図が表示されます",
            Style::default().fg(p.placeholder),
        )));
        frame.render_widget(empty_msg, inner);
        return;
    }

    // エディタカーソル行に対応するプレビューノードを探す（同じ行または直前の有効行）
    let active_preview_idx = ctx
        .source_lines
        .iter()
        .enumerate()
        .rfind(|&(_, &src_row)| src_row <= ctx.editor_cursor_row)
        .map(|(idx, _)| idx);

    let viewport_h = inner.height as usize;
    if ctx.auto_follow
        && let Some(active_idx) = active_preview_idx
    {
        if active_idx < *ctx.scroll_row {
            *ctx.scroll_row = active_idx;
        } else if active_idx >= *ctx.scroll_row + viewport_h {
            *ctx.scroll_row = active_idx + 1 - viewport_h;
        }
    }

    let max_scroll = ctx.lines.len().saturating_sub(viewport_h);
    if *ctx.scroll_row > max_scroll {
        *ctx.scroll_row = max_scroll;
    }

    let mut rendered = Vec::with_capacity(viewport_h);
    for (idx, line) in ctx
        .lines
        .iter()
        .enumerate()
        .skip(*ctx.scroll_row)
        .take(viewport_h)
    {
        let is_active = active_preview_idx == Some(idx);
        let row_bg = if is_active {
            p.active_tree_row_bg
        } else {
            p.surface
        };

        let prefix_style = Style::default().fg(p.rule).bg(row_bg);
        let label_style = if line.directory {
            Style::default()
                .fg(p.accent)
                .bg(row_bg)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(p.ink).bg(row_bg)
        };

        rendered.push(Line::from(vec![
            Span::styled(" ", Style::default().bg(row_bg)),
            Span::styled(&line.prefix, prefix_style),
            Span::styled(&line.label, label_style),
        ]));
    }

    frame.render_widget(Paragraph::new(rendered), inner);
}
