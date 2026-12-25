use ratatui::{
    Frame,
    layout::{Alignment, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Clear, Padding, Paragraph},
};

use crate::app::CopyToast;

use super::theme::Palette;

/// コピーの結果をプレビュー中央に表示し、プレビューの枠も同じ色にする
pub fn render_copy_toast(frame: &mut Frame, preview: Rect, toast: CopyToast, p: Palette) {
    let (message, bg, fg) = match toast {
        CopyToast::Copied { lines } => (
            format!("✓ コピーしました（{lines} 行）"),
            p.toast_bg,
            p.toast_fg,
        ),
        CopyToast::Empty => (
            "コピーする内容がありません".to_string(),
            p.warn_fg,
            p.surface,
        ),
        CopyToast::Failed => ("✗ コピーできませんでした".to_string(), p.warn_fg, p.surface),
    };

    // 枠の文字は残し、色だけを変える
    let buf = frame.buffer_mut();
    for pos in preview.positions() {
        let on_border = pos.x == preview.left()
            || pos.x + 1 == preview.right()
            || pos.y == preview.top()
            || pos.y + 1 == preview.bottom();
        if on_border {
            buf[pos].set_fg(bg);
        }
    }

    let line = Line::from(Span::styled(
        message,
        Style::default().add_modifier(Modifier::BOLD),
    ));
    let width = (line.width() as u16 + 6).min(preview.width);
    let height = 3.min(preview.height);
    let area = Rect {
        x: preview.x + (preview.width - width) / 2,
        y: preview.y + (preview.height - height) / 2,
        width,
        height,
    };
    let style = Style::default().bg(bg).fg(fg);
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .padding(Padding::horizontal(1))
        .style(style);
    frame.render_widget(Clear, area);
    frame.render_widget(
        Paragraph::new(line)
            .alignment(Alignment::Center)
            .block(block),
        area,
    );
}
