pub mod editor_pane;
pub mod modals;
pub mod nvim_pane;
pub mod preview_pane;
pub mod theme;
pub mod toast;

use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Paragraph},
};

use crate::app::{ActiveModal, App, CopyToast, PaneFocus};
use editor_pane::{EditorRenderContext, render_editor_pane};
use modals::{render_help_modal, render_vim_settings_modal};
use nvim_pane::{NvimRenderContext, render_nvim_pane};
use preview_pane::{PreviewRenderContext, render_preview_pane};
use theme::Palette;
use toast::render_copy_toast;

pub fn render_app(frame: &mut Frame, app: &mut App) {
    let p = Palette::DARK;
    let area = frame.area();

    // 全体背景
    frame.render_widget(Block::default().style(Style::default().bg(p.bg)), area);

    let root_chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Min(3)])
        .split(area);

    render_toolbar(frame, root_chunks[0], app, p);

    let panes = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
        .split(root_chunks[1]);

    let modal_open = !matches!(app.modal, ActiveModal::None);
    let editor_cursor_row = app.buffer.cursor().row;

    let nvim_mode = app.nvim.is_some();
    if let Some(nvim) = &mut app.nvim {
        render_nvim_pane(
            frame,
            panes[0],
            NvimRenderContext {
                nvim,
                line_count: app.buffer.display_line_count(),
                palette: p,
                focused: app.focus == PaneFocus::Editor,
                modal_open,
                status_message: app.status_message.as_deref(),
            },
        );
    } else {
        render_editor_pane(
            frame,
            panes[0],
            EditorRenderContext {
                buffer: &mut app.buffer,
                vim: &app.vim,
                palette: p,
                focused: app.focus == PaneFocus::Editor,
                modal_open,
                status_message: app.status_message.as_deref(),
            },
        );
    }

    render_preview_pane(
        frame,
        panes[1],
        PreviewRenderContext {
            lines: &app.tree_lines,
            source_lines: &app.tree_source_lines,
            editor_cursor_row,
            scroll_row: &mut app.preview_scroll_row,
            auto_follow: app.focus == PaneFocus::Editor,
            palette: p,
            focused: app.focus == PaneFocus::Preview,
        },
    );
    if let Some(toast) = app.copy_toast {
        render_copy_toast(frame, panes[1], toast, p);
    }

    match &mut app.modal {
        ActiveModal::None => {}
        ActiveModal::Help => render_help_modal(frame, area, nvim_mode, p),
        ActiveModal::VimSettings(state) => render_vim_settings_modal(frame, area, state, p),
    }
}

fn render_toolbar(frame: &mut Frame, area: ratatui::layout::Rect, app: &App, p: Palette) {
    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Min(24), Constraint::Min(40)])
        .split(area);

    let title = Line::from(vec![
        Span::styled(
            " └── ",
            Style::default().fg(p.accent).add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            "Directory Tree Editor",
            Style::default().fg(p.ink).add_modifier(Modifier::BOLD),
        ),
    ]);
    frame.render_widget(Paragraph::new(title), cols[0]);

    let vim_badge = if app.nvim.is_some() {
        Span::styled(
            " Neovim ",
            Style::default()
                .bg(p.accent)
                .fg(p.on_accent)
                .add_modifier(Modifier::BOLD),
        )
    } else if app.vim.enabled {
        Span::styled(
            " [F3] Vim ON ",
            Style::default()
                .bg(p.accent)
                .fg(p.on_accent)
                .add_modifier(Modifier::BOLD),
        )
    } else {
        Span::styled(" [F3] Vim OFF ", Style::default().fg(p.ink_secondary))
    };

    let has_ex_commands = app.nvim.is_some() || app.vim.enabled;

    let copy_badge = if matches!(app.copy_toast, Some(CopyToast::Copied { .. })) {
        Span::styled(
            " ✓ Copied! ",
            Style::default()
                .bg(p.toast_bg)
                .fg(p.toast_fg)
                .add_modifier(Modifier::BOLD),
        )
    } else {
        Span::styled(
            if has_ex_commands {
                " [:c] Copy "
            } else {
                " [Ctrl+y] Copy "
            },
            Style::default().fg(p.accent).add_modifier(Modifier::BOLD),
        )
    };

    let help_label = if has_ex_commands {
        " [:h] ヘルプ "
    } else {
        " [F1] ヘルプ "
    };

    let actions = Line::from(vec![
        Span::styled(help_label, Style::default().fg(p.ink_secondary)),
        vim_badge,
        Span::raw(" "),
        copy_badge,
        Span::styled(" [Ctrl+q] 終了 ", Style::default().fg(p.ink_muted)),
    ])
    .right_aligned();

    frame.render_widget(Paragraph::new(actions), cols[1]);
}
