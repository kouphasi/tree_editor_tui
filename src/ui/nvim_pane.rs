use ratatui::{
    Frame,
    layout::{Position, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders},
};

use crate::nvim::NvimSession;

use super::theme::Palette;

pub struct NvimRenderContext<'a> {
    pub nvim: &'a mut NvimSession,
    pub line_count: usize,
    pub palette: Palette,
    pub focused: bool,
    pub modal_open: bool,
    pub status_message: Option<&'a str>,
}

pub fn render_nvim_pane(frame: &mut Frame, area: Rect, ctx: NvimRenderContext<'_>) {
    let p = ctx.palette;
    let border_color = if ctx.focused {
        p.border_active
    } else {
        p.border_inactive
    };

    let mut block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(border_color))
        .style(Style::default().bg(p.surface))
        .title(Span::styled(
            " 入力 (Neovim) ",
            Style::default().fg(p.ink).add_modifier(Modifier::BOLD),
        ))
        .title(
            Line::from(Span::styled(
                format!(" {} 行 ", ctx.line_count),
                Style::default().fg(p.ink_muted),
            ))
            .right_aligned(),
        );
    // Neovim の表示領域を変えずに済むよう、アプリの通知は下枠に出す
    if let Some(msg) = ctx.status_message {
        block = block.title_bottom(Span::styled(
            format!(" {msg} "),
            Style::default().fg(p.ink_secondary),
        ));
    }

    let inner = block.inner(area);
    frame.render_widget(block, area);
    ctx.nvim.set_size(inner.width, inner.height);

    let grid = &ctx.nvim.screen;
    if grid.width == 0 {
        return;
    }

    let buf = frame.buffer_mut();
    buf.set_style(inner, grid.default_style());
    for row in 0..grid.height.min(inner.height as usize) {
        for col in 0..grid.width.min(inner.width as usize) {
            let cell = grid.cell(row, col);
            let target = &mut buf[(inner.x + col as u16, inner.y + row as u16)];
            target.set_style(grid.style(cell.hl));
            if !cell.text.is_empty() {
                target.set_symbol(&cell.text);
            }
        }
    }

    let (row, col) = (grid.cursor.0 as u16, grid.cursor.1 as u16);
    if ctx.focused && !ctx.modal_open && !grid.busy && row < inner.height && col < inner.width {
        frame.set_cursor_position(Position::new(inner.x + col, inner.y + row));
    }
}
