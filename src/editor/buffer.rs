use unicode_width::UnicodeWidthChar;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct Pos {
    pub row: usize,
    /// 文字インデックス（バイト位置ではなく char 単位）
    pub col: usize,
}

#[derive(Debug, Clone)]
pub struct EditorBuffer {
    lines: Vec<String>,
    cursor: Pos,
    desired_vcol: usize,
    pub scroll_row: usize,
    pub scroll_vcol: usize,
    pub tab_stop: usize,
    pub expand_tab: bool,
}

impl Default for EditorBuffer {
    fn default() -> Self {
        Self::new()
    }
}

pub fn char_len(s: &str) -> usize {
    s.chars().count()
}

pub fn char_to_byte(s: &str, char_idx: usize) -> usize {
    if char_idx == 0 {
        return 0;
    }
    s.char_indices().nth(char_idx).map_or(s.len(), |(b, _)| b)
}

pub fn char_at(s: &str, char_idx: usize) -> Option<char> {
    s.chars().nth(char_idx)
}

pub fn display_width_of_char(ch: char, current_vcol: usize, tab_stop: usize) -> usize {
    let ts = tab_stop.max(1);
    if ch == '\t' {
        ts - (current_vcol % ts)
    } else {
        UnicodeWidthChar::width(ch).unwrap_or(0)
    }
}

pub fn visual_col_for_char_idx(line: &str, char_idx: usize, tab_stop: usize) -> usize {
    let mut vcol = 0;
    for (i, ch) in line.chars().enumerate() {
        if i >= char_idx {
            break;
        }
        vcol += display_width_of_char(ch, vcol, tab_stop);
    }
    vcol
}

pub fn char_idx_for_visual_col(line: &str, target_vcol: usize, tab_stop: usize) -> usize {
    let mut vcol = 0;
    let mut idx = 0;
    for ch in line.chars() {
        let w = display_width_of_char(ch, vcol, tab_stop);
        if vcol + w > target_vcol {
            break;
        }
        vcol += w;
        idx += 1;
    }
    idx
}

impl EditorBuffer {
    pub fn new() -> Self {
        Self {
            lines: vec![String::new()],
            cursor: Pos { row: 0, col: 0 },
            desired_vcol: 0,
            scroll_row: 0,
            scroll_vcol: 0,
            tab_stop: 4,
            expand_tab: false,
        }
    }

    pub fn from_text(text: &str) -> Self {
        let mut buf = Self::new();
        buf.set_text(text);
        buf
    }

    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    pub fn line(&self, row: usize) -> &str {
        self.lines.get(row).map_or("", String::as_str)
    }

    pub fn line_count(&self) -> usize {
        self.lines.len()
    }

    /// Web版と同じく、全くの空文字列なら 0 行、文字があれば行数を返す
    pub fn display_line_count(&self) -> usize {
        if self.is_empty() { 0 } else { self.lines.len() }
    }

    pub fn is_empty(&self) -> bool {
        self.lines.len() == 1 && self.lines[0].is_empty()
    }

    pub fn text(&self) -> String {
        self.lines.join("\n")
    }

    pub fn set_text(&mut self, text: &str) {
        if text.is_empty() {
            self.lines = vec![String::new()];
        } else {
            self.lines = text
                .split('\n')
                .map(|l| l.strip_suffix('\r').unwrap_or(l).to_string())
                .collect();
            if self.lines.is_empty() {
                self.lines.push(String::new());
            }
        }
        self.cursor = Pos { row: 0, col: 0 };
        self.desired_vcol = 0;
        self.scroll_row = 0;
        self.scroll_vcol = 0;
    }

    pub fn restore_snapshot(&mut self, lines: Vec<String>, cursor: Pos) {
        self.lines = if lines.is_empty() {
            vec![String::new()]
        } else {
            lines
        };
        self.set_cursor(cursor);
    }

    pub fn cursor(&self) -> Pos {
        self.cursor
    }

    pub fn cursor_visual_col(&self) -> usize {
        visual_col_for_char_idx(self.line(self.cursor.row), self.cursor.col, self.tab_stop)
    }

    pub fn set_cursor(&mut self, pos: Pos) {
        let row = pos.row.min(self.lines.len().saturating_sub(1));
        let max_col = char_len(&self.lines[row]);
        let col = pos.col.min(max_col);
        self.cursor = Pos { row, col };
        self.desired_vcol = self.cursor_visual_col();
    }

    /// Normal モード用クランプ（非空行では末尾文字の上、空行では 0）
    pub fn clamp_cursor_normal(&mut self) {
        let row = self.cursor.row.min(self.lines.len().saturating_sub(1));
        let len = char_len(&self.lines[row]);
        let max_col = len.saturating_sub(1);
        self.cursor = Pos {
            row,
            col: self.cursor.col.min(max_col),
        };
        self.desired_vcol = self.cursor_visual_col();
    }

    pub fn ensure_cursor_visible(&mut self, viewport_height: usize, viewport_width: usize) {
        if viewport_height > 0 {
            if self.cursor.row < self.scroll_row {
                self.scroll_row = self.cursor.row;
            } else if self.cursor.row >= self.scroll_row + viewport_height {
                self.scroll_row = self.cursor.row + 1 - viewport_height;
            }
        }
        if viewport_width > 0 {
            let vcol = self.cursor_visual_col();
            if vcol < self.scroll_vcol {
                self.scroll_vcol = vcol;
            } else if vcol >= self.scroll_vcol + viewport_width {
                self.scroll_vcol = vcol + 1 - viewport_width;
            }
        }
    }

    pub fn move_left(&mut self, count: usize) {
        self.cursor.col = self.cursor.col.saturating_sub(count);
        self.desired_vcol = self.cursor_visual_col();
    }

    pub fn move_right(&mut self, count: usize, normal_clamp: bool) {
        let len = char_len(&self.lines[self.cursor.row]);
        let max_col = if normal_clamp {
            len.saturating_sub(1)
        } else {
            len
        };
        self.cursor.col = (self.cursor.col + count).min(max_col);
        self.desired_vcol = self.cursor_visual_col();
    }

    pub fn move_up(&mut self, count: usize, normal_clamp: bool) {
        let saved_vcol = self.desired_vcol;
        self.cursor.row = self.cursor.row.saturating_sub(count);
        self.apply_desired_vcol(saved_vcol, normal_clamp);
    }

    pub fn move_down(&mut self, count: usize, normal_clamp: bool) {
        let saved_vcol = self.desired_vcol;
        let max_row = self.lines.len().saturating_sub(1);
        self.cursor.row = (self.cursor.row + count).min(max_row);
        self.apply_desired_vcol(saved_vcol, normal_clamp);
    }

    fn apply_desired_vcol(&mut self, vcol: usize, normal_clamp: bool) {
        let line = &self.lines[self.cursor.row];
        let mut col = char_idx_for_visual_col(line, vcol, self.tab_stop);
        let len = char_len(line);
        let max_col = if normal_clamp {
            len.saturating_sub(1)
        } else {
            len
        };
        col = col.min(max_col);
        self.cursor.col = col;
        self.desired_vcol = vcol;
    }

    pub fn first_non_blank_col(&self, row: usize) -> usize {
        self.line(row)
            .chars()
            .position(|c| !c.is_whitespace())
            .unwrap_or(0)
    }

    pub fn insert_char(&mut self, ch: char) {
        if ch == '\n' {
            self.insert_newline_raw();
            return;
        }
        let line = &mut self.lines[self.cursor.row];
        let b = char_to_byte(line, self.cursor.col);
        line.insert(b, ch);
        self.cursor.col += 1;
        self.desired_vcol = self.cursor_visual_col();
    }

    /// ペースト用：自動インデントを行わず文字列をそのまま挿入する
    pub fn insert_str_raw(&mut self, text: &str) {
        let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
        let parts: Vec<&str> = normalized.split('\n').collect();
        if parts.is_empty() {
            return;
        }
        if parts.len() == 1 {
            let line = &mut self.lines[self.cursor.row];
            let b = char_to_byte(line, self.cursor.col);
            line.insert_str(b, parts[0]);
            self.cursor.col += char_len(parts[0]);
            self.desired_vcol = self.cursor_visual_col();
            return;
        }

        let current = &self.lines[self.cursor.row];
        let split_b = char_to_byte(current, self.cursor.col);
        let before = &current[..split_b];
        let after = current[split_b..].to_string();

        let first_line = format!("{before}{}", parts[0]);
        self.lines[self.cursor.row] = first_line;

        for (i, &mid) in parts[1..parts.len() - 1].iter().enumerate() {
            self.lines.insert(self.cursor.row + 1 + i, mid.to_string());
        }

        let last_part = parts[parts.len() - 1];
        let last_row = self.cursor.row + parts.len() - 1;
        let last_col = char_len(last_part);
        self.lines.insert(last_row, format!("{last_part}{after}"));

        self.cursor = Pos {
            row: last_row,
            col: last_col,
        };
        self.desired_vcol = self.cursor_visual_col();
    }

    pub fn insert_newline_raw(&mut self) {
        let current = &self.lines[self.cursor.row];
        let b = char_to_byte(current, self.cursor.col);
        let rest = current[b..].to_string();
        self.lines[self.cursor.row].truncate(b);
        self.cursor.row += 1;
        self.lines.insert(self.cursor.row, rest);
        self.cursor.col = 0;
        self.desired_vcol = 0;
    }

    fn leading_indent_columns(text: &str, tab_stop: usize) -> usize {
        let ts = tab_stop.max(1);
        let mut cols = 0;
        for ch in text.chars() {
            match ch {
                ' ' => cols += 1,
                '\t' => cols += ts - (cols % ts),
                _ => break,
            }
        }
        cols
    }

    fn make_indent_string(&self, columns: usize) -> String {
        let ts = self.tab_stop.max(1);
        if self.expand_tab {
            " ".repeat(columns)
        } else {
            let tabs = columns / ts;
            let spaces = columns % ts;
            format!("{}{}", "\t".repeat(tabs), " ".repeat(spaces))
        }
    }

    /// Web版 `treeIndent` と同等：
    /// 改行時にカーソル前の先頭インデントを引き継ぎ、カーソルより前が "/" で終わる行はディレクトリとみなして1段深くする
    pub fn insert_newline_smart(&mut self) {
        let ts = self.tab_stop.max(1);
        let current = &self.lines[self.cursor.row];
        let split_b = char_to_byte(current, self.cursor.col);
        let before = &current[..split_b];
        let after = current[split_b..].to_string();

        let base_cols = Self::leading_indent_columns(before, ts);
        let extra = if before.trim_end().ends_with('/') {
            ts
        } else {
            0
        };
        let indent = self.make_indent_string(base_cols + extra);
        let indent_chars = char_len(&indent);

        self.lines[self.cursor.row].truncate(split_b);
        self.cursor.row += 1;
        self.lines
            .insert(self.cursor.row, format!("{indent}{after}"));
        self.cursor.col = indent_chars;
        self.desired_vcol = self.cursor_visual_col();
    }

    /// Vim の `o` 用：現在行の下にスマートインデント付きで新しい行を開く
    pub fn open_line_below_smart(&mut self) {
        let ts = self.tab_stop.max(1);
        let line = &self.lines[self.cursor.row];
        let base_cols = Self::leading_indent_columns(line, ts);
        let extra = if line.trim_end().ends_with('/') {
            ts
        } else {
            0
        };
        let indent = self.make_indent_string(base_cols + extra);
        let indent_chars = char_len(&indent);
        self.cursor.row += 1;
        self.lines.insert(self.cursor.row, indent);
        self.cursor.col = indent_chars;
        self.desired_vcol = self.cursor_visual_col();
    }

    /// Vim の `O` 用：現在行の上に同じインデント幅で新しい行を開く
    pub fn open_line_above_smart(&mut self) {
        let ts = self.tab_stop.max(1);
        let line = &self.lines[self.cursor.row];
        let base_cols = Self::leading_indent_columns(line, ts);
        let indent = self.make_indent_string(base_cols);
        let indent_chars = char_len(&indent);
        self.lines.insert(self.cursor.row, indent);
        self.cursor.col = indent_chars;
        self.desired_vcol = self.cursor_visual_col();
    }

    pub fn backspace(&mut self) {
        if self.cursor.col > 0 {
            let line = &mut self.lines[self.cursor.row];
            let start_b = char_to_byte(line, self.cursor.col - 1);
            let end_b = char_to_byte(line, self.cursor.col);
            line.replace_range(start_b..end_b, "");
            self.cursor.col -= 1;
            self.desired_vcol = self.cursor_visual_col();
        } else if self.cursor.row > 0 {
            let current_line = self.lines.remove(self.cursor.row);
            self.cursor.row -= 1;
            let prev_len = char_len(&self.lines[self.cursor.row]);
            self.lines[self.cursor.row].push_str(&current_line);
            self.cursor.col = prev_len;
            self.desired_vcol = self.cursor_visual_col();
        }
    }

    pub fn delete_char_forward(&mut self) {
        let len = char_len(&self.lines[self.cursor.row]);
        if self.cursor.col < len {
            let line = &mut self.lines[self.cursor.row];
            let start_b = char_to_byte(line, self.cursor.col);
            let end_b = char_to_byte(line, self.cursor.col + 1);
            line.replace_range(start_b..end_b, "");
            self.desired_vcol = self.cursor_visual_col();
        } else if self.cursor.row + 1 < self.lines.len() {
            let next = self.lines.remove(self.cursor.row + 1);
            self.lines[self.cursor.row].push_str(&next);
        }
    }

    pub fn indent_unit(&self) -> String {
        if self.expand_tab {
            " ".repeat(self.tab_stop.max(1))
        } else {
            "\t".to_string()
        }
    }

    /// 指定行範囲（両端含む）を1段インデントする
    pub fn indent_lines(&mut self, start_row: usize, end_row: usize) {
        let unit = self.indent_unit();
        let unit_chars = char_len(&unit);
        let max_row = self.lines.len().saturating_sub(1);
        let s = start_row.min(max_row);
        let e = end_row.min(max_row);
        for row in s..=e {
            // 単一行指定時は空行でもインデントを入れる（Tab キーの期待動作）
            if s == e || !self.lines[row].is_empty() {
                self.lines[row].insert_str(0, &unit);
                if row == self.cursor.row {
                    self.cursor.col += unit_chars;
                }
            }
        }
        self.desired_vcol = self.cursor_visual_col();
    }

    /// 指定行範囲（両端含む）のインデントを1段戻す
    pub fn dedent_lines(&mut self, start_row: usize, end_row: usize) {
        let ts = self.tab_stop.max(1);
        let max_row = self.lines.len().saturating_sub(1);
        let s = start_row.min(max_row);
        let e = end_row.min(max_row);
        for row in s..=e {
            let line = &self.lines[row];
            let mut removed_chars = 0;
            if line.starts_with('\t') {
                removed_chars = 1;
            } else {
                for ch in line.chars().take(ts) {
                    if ch == ' ' {
                        removed_chars += 1;
                    } else {
                        break;
                    }
                }
            }
            if removed_chars > 0 {
                let b = char_to_byte(&self.lines[row], removed_chars);
                self.lines[row].replace_range(0..b, "");
                if row == self.cursor.row {
                    self.cursor.col = self.cursor.col.saturating_sub(removed_chars);
                }
            }
        }
        self.desired_vcol = self.cursor_visual_col();
    }

    /// 文字範囲 `[start, end)`（`start <= end`、排他的終端）のテキストを取得する
    pub fn slice_range(&self, start: Pos, end: Pos) -> String {
        if start >= end {
            return String::new();
        }
        if start.row == end.row {
            let line = self.line(start.row);
            let sb = char_to_byte(line, start.col);
            let eb = char_to_byte(line, end.col);
            return line[sb..eb].to_string();
        }
        let mut out = String::new();
        let first = self.line(start.row);
        out.push_str(&first[char_to_byte(first, start.col)..]);
        for row in (start.row + 1)..end.row {
            out.push('\n');
            out.push_str(self.line(row));
        }
        out.push('\n');
        let last = self.line(end.row);
        out.push_str(&last[..char_to_byte(last, end.col)]);
        out
    }

    /// 文字範囲 `[start, end)` を削除して、その文字列を返す
    pub fn delete_range(&mut self, start: Pos, end: Pos) -> String {
        if start >= end {
            return String::new();
        }
        let extracted = self.slice_range(start, end);
        if start.row == end.row {
            let line = &mut self.lines[start.row];
            let sb = char_to_byte(line, start.col);
            let eb = char_to_byte(line, end.col);
            line.replace_range(sb..eb, "");
        } else {
            let first = &self.lines[start.row];
            let prefix = first[..char_to_byte(first, start.col)].to_string();
            let last = &self.lines[end.row];
            let suffix = last[char_to_byte(last, end.col)..].to_string();
            self.lines[start.row] = format!("{prefix}{suffix}");
            self.lines.drain((start.row + 1)..=end.row);
        }
        self.set_cursor(start);
        extracted
    }

    /// 行範囲 `[start_row..=end_row]` のテキスト（末尾 `\n` 付き）を返す
    pub fn slice_lines(&self, start_row: usize, end_row: usize) -> String {
        let max_row = self.lines.len().saturating_sub(1);
        let s = start_row.min(max_row);
        let e = end_row.min(max_row);
        if s > e {
            return String::new();
        }
        let mut text = self.lines[s..=e].join("\n");
        text.push('\n');
        text
    }

    /// 行範囲 `[start_row..=end_row]` を削除し、削除した行テキスト（末尾 `\n` 付き）を返す
    pub fn delete_lines(&mut self, start_row: usize, end_row: usize) -> String {
        let max_row = self.lines.len().saturating_sub(1);
        let s = start_row.min(max_row);
        let e = end_row.min(max_row);
        let deleted = self.slice_lines(s, e);
        if s == 0 && e == max_row {
            self.lines = vec![String::new()];
            self.cursor = Pos { row: 0, col: 0 };
        } else {
            self.lines.drain(s..=e);
            let next_row = s.min(self.lines.len() - 1);
            let col = self.first_non_blank_col(next_row);
            self.cursor = Pos { row: next_row, col };
        }
        self.desired_vcol = self.cursor_visual_col();
        deleted
    }

    /// 行単位テキストを `after = true`（現在行の下 `p`）または `after = false`（現在行の上 `P`）に貼り付ける
    pub fn paste_linewise(&mut self, text: &str, after: bool) {
        let clean = text.strip_suffix('\n').unwrap_or(text);
        let new_lines: Vec<String> = clean
            .split('\n')
            .map(|l| l.strip_suffix('\r').unwrap_or(l).to_string())
            .collect();
        if new_lines.is_empty() {
            return;
        }
        let insert_row = if after {
            (self.cursor.row + 1).min(self.lines.len())
        } else {
            self.cursor.row
        };
        for (i, line) in new_lines.into_iter().enumerate() {
            self.lines.insert(insert_row + i, line);
        }
        let col = self.first_non_blank_col(insert_row);
        self.cursor = Pos {
            row: insert_row,
            col,
        };
        self.desired_vcol = self.cursor_visual_col();
    }

    /// 現在行と次の行を結合する（Vim `J`）
    pub fn join_line_below(&mut self) {
        if self.cursor.row + 1 >= self.lines.len() {
            return;
        }
        let next = self.lines.remove(self.cursor.row + 1);
        let trimmed = next.trim_start();
        let join_col = char_len(&self.lines[self.cursor.row]);
        if !self.lines[self.cursor.row].is_empty()
            && !trimmed.is_empty()
            && !self.lines[self.cursor.row].ends_with(char::is_whitespace)
        {
            self.lines[self.cursor.row].push(' ');
        }
        self.lines[self.cursor.row].push_str(trimmed);
        self.cursor.col = join_col;
        self.desired_vcol = self.cursor_visual_col();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::History;

    #[test]
    fn smart_newline_indents_deeper_after_slash() {
        let mut buf = EditorBuffer::new();
        buf.insert_str_raw("src/");
        buf.insert_newline_smart();
        assert_eq!(buf.lines(), &["src/", "\t"]);
        assert_eq!(buf.cursor(), Pos { row: 1, col: 1 });

        buf.insert_str_raw("App.tsx");
        buf.insert_newline_smart();
        assert_eq!(buf.lines(), &["src/", "\tApp.tsx", "\t"]);
        assert_eq!(buf.cursor(), Pos { row: 2, col: 1 });
    }

    #[test]
    fn indent_and_dedent_lines() {
        let mut buf = EditorBuffer::from_text("a/\n\tb\n    c");
        buf.set_cursor(Pos { row: 1, col: 1 });
        buf.indent_lines(1, 2);
        assert_eq!(buf.lines(), &["a/", "\t\tb", "\t    c"]);
        buf.dedent_lines(1, 2);
        assert_eq!(buf.lines(), &["a/", "\tb", "    c"]);
        buf.dedent_lines(1, 2);
        assert_eq!(buf.lines(), &["a/", "b", "c"]);
    }

    #[test]
    fn handles_cjk_characters_without_utf8_boundary_errors() {
        let mut buf = EditorBuffer::from_text("フォルダ/\n\tファイル.txt");
        buf.set_cursor(Pos { row: 0, col: 2 });
        buf.insert_char('新');
        assert_eq!(buf.line(0), "フォ新ルダ/");
        buf.backspace();
        assert_eq!(buf.line(0), "フォルダ/");
    }

    #[test]
    fn undo_and_redo_restore_buffer_and_cursor() {
        let mut buf = EditorBuffer::from_text("src/");
        let mut hist = History::new();
        hist.record(&buf);
        buf.set_cursor(Pos { row: 0, col: 4 });
        buf.insert_newline_smart();
        buf.insert_str_raw("main.rs");
        assert_eq!(buf.text(), "src/\n\tmain.rs");

        assert!(hist.undo(&mut buf));
        assert_eq!(buf.text(), "src/");
        assert!(hist.redo(&mut buf));
        assert_eq!(buf.text(), "src/\n\tmain.rs");
    }
}
