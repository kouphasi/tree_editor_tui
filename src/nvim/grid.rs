//! Neovim の `redraw` イベント（ext_linegrid）を画面の状態へ反映する。

use std::collections::HashMap;

use ratatui::style::{Color, Modifier, Style};
use rmpv::Value;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cell {
    /// 全角文字の右半分は空文字列になる
    pub text: String,
    pub hl: u64,
}

impl Default for Cell {
    fn default() -> Self {
        Self {
            text: " ".to_string(),
            hl: 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CursorShape {
    #[default]
    Block,
    Vertical,
    Horizontal,
}

#[derive(Debug, Clone, Default)]
pub struct Grid {
    pub width: usize,
    pub height: usize,
    cells: Vec<Cell>,
    /// (行, 桁)
    pub cursor: (usize, usize),
    pub cursor_shape: CursorShape,
    pub busy: bool,
    default_fg: Option<Color>,
    default_bg: Option<Color>,
    highlights: HashMap<u64, Style>,
    mode_shapes: Vec<CursorShape>,
}

impl Grid {
    pub fn cell(&self, row: usize, col: usize) -> &Cell {
        &self.cells[row * self.width + col]
    }

    pub fn default_style(&self) -> Style {
        Style {
            fg: self.default_fg,
            bg: self.default_bg,
            ..Style::default()
        }
    }

    pub fn style(&self, hl: u64) -> Style {
        let style = self.default_style();
        match self.highlights.get(&hl) {
            Some(h) => style.patch(*h),
            None => style,
        }
    }

    /// `redraw` 通知の引数を適用する。`flush` を含んでいれば true を返す。
    pub fn apply_redraw(&mut self, events: &[Value]) -> bool {
        let mut flushed = false;
        for event in events {
            let Some((name, calls)) = event.as_array().and_then(|e| e.split_first()) else {
                continue;
            };
            let name = name.as_str().unwrap_or_default();
            flushed |= name == "flush";
            for args in calls.iter().filter_map(Value::as_array) {
                self.apply_event(name, args);
            }
        }
        flushed
    }

    fn apply_event(&mut self, name: &str, args: &[Value]) {
        match name {
            "grid_resize" => self.resize(uint(args, 1), uint(args, 2)),
            "grid_clear" => self.cells.fill(Cell::default()),
            "grid_cursor_goto" => self.cursor = (uint(args, 1), uint(args, 2)),
            "grid_line" => self.put_line(args),
            "grid_scroll" => self.scroll(args),
            "default_colors_set" => {
                self.default_fg = args.first().and_then(color);
                self.default_bg = args.get(1).and_then(color);
            }
            "hl_attr_define" => {
                if let (Some(id), Some(attrs)) = (
                    args.first().and_then(Value::as_u64),
                    args.get(1).and_then(Value::as_map),
                ) {
                    self.highlights.insert(id, highlight(attrs));
                }
            }
            "mode_info_set" => {
                let infos = args.get(1).and_then(Value::as_array);
                self.mode_shapes = infos.into_iter().flatten().map(mode_shape).collect();
            }
            "mode_change" => {
                self.cursor_shape = self
                    .mode_shapes
                    .get(uint(args, 1))
                    .copied()
                    .unwrap_or_default();
            }
            "busy_start" => self.busy = true,
            "busy_stop" => self.busy = false,
            _ => {}
        }
    }

    fn resize(&mut self, width: usize, height: usize) {
        let mut cells = vec![Cell::default(); width * height];
        for row in 0..height.min(self.height) {
            for col in 0..width.min(self.width) {
                cells[row * width + col] = self.cell(row, col).clone();
            }
        }
        self.cells = cells;
        self.width = width;
        self.height = height;
    }

    fn put_line(&mut self, args: &[Value]) {
        let row = uint(args, 1);
        let mut col = uint(args, 2);
        if row >= self.height {
            return;
        }
        let mut hl = 0;
        let cells = args.get(3).and_then(Value::as_array);
        for cell in cells.into_iter().flatten().filter_map(Value::as_array) {
            let text = cell.first().and_then(Value::as_str).unwrap_or(" ");
            // hl の省略は「同じ行の直前のセルと同じ」を表す
            if let Some(id) = cell.get(1).and_then(Value::as_u64) {
                hl = id;
            }
            let repeat = cell.get(2).and_then(Value::as_u64).unwrap_or(1);
            for _ in 0..repeat {
                if col >= self.width {
                    return;
                }
                self.cells[row * self.width + col] = Cell {
                    text: text.to_string(),
                    hl,
                };
                col += 1;
            }
        }
    }

    fn scroll(&mut self, args: &[Value]) {
        let top = uint(args, 1);
        let bot = uint(args, 2).min(self.height);
        let left = uint(args, 3);
        let right = uint(args, 4).min(self.width);
        let rows = args.get(5).and_then(Value::as_i64).unwrap_or(0);
        let dist = rows.unsigned_abs() as usize;
        if left >= right || dist == 0 || top + dist >= bot {
            return;
        }
        let mut copy_row = |dst: usize, src: usize| {
            for col in left..right {
                self.cells[dst * self.width + col] = self.cells[src * self.width + col].clone();
            }
        };
        if rows > 0 {
            (top..bot - dist).for_each(|dst| copy_row(dst, dst + dist));
        } else {
            (top + dist..bot)
                .rev()
                .for_each(|dst| copy_row(dst, dst - dist));
        }
    }
}

fn uint(args: &[Value], idx: usize) -> usize {
    args.get(idx).and_then(Value::as_u64).unwrap_or(0) as usize
}

fn color(value: &Value) -> Option<Color> {
    // 未設定の色は -1 で届く
    let rgb = value.as_u64()?;
    Some(Color::Rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8))
}

fn highlight(attrs: &[(Value, Value)]) -> Style {
    let mut style = Style::default();
    for (key, value) in attrs {
        let modifier = match key.as_str().unwrap_or_default() {
            "foreground" => {
                style.fg = color(value);
                continue;
            }
            "background" => {
                style.bg = color(value);
                continue;
            }
            "reverse" => Modifier::REVERSED,
            "bold" => Modifier::BOLD,
            "italic" => Modifier::ITALIC,
            "strikethrough" => Modifier::CROSSED_OUT,
            "underline" | "undercurl" | "underdouble" | "underdotted" | "underdashed" => {
                Modifier::UNDERLINED
            }
            _ => continue,
        };
        if value.as_bool() == Some(true) {
            style = style.add_modifier(modifier);
        }
    }
    style
}

fn mode_shape(info: &Value) -> CursorShape {
    let shape = info
        .as_map()
        .into_iter()
        .flatten()
        .find(|(k, _)| k.as_str() == Some("cursor_shape"))
        .and_then(|(_, v)| v.as_str());
    match shape {
        Some("vertical") => CursorShape::Vertical,
        Some("horizontal") => CursorShape::Horizontal,
        _ => CursorShape::Block,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arr(items: Vec<Value>) -> Value {
        Value::Array(items)
    }

    fn event(name: &str, args: Vec<Value>) -> Value {
        arr(vec![name.into(), arr(args)])
    }

    fn line(row: u64, cells: Vec<Value>) -> Value {
        event(
            "grid_line",
            vec![1.into(), row.into(), 0.into(), arr(cells), false.into()],
        )
    }

    fn row_text(grid: &Grid, row: usize) -> String {
        (0..grid.width)
            .map(|c| grid.cell(row, c).text.as_str())
            .collect()
    }

    #[test]
    fn applies_lines_with_repeat_wide_chars_and_inherited_highlight() {
        let mut grid = Grid::default();
        let flushed = grid.apply_redraw(&[
            event("grid_resize", vec![1.into(), 6.into(), 1.into()]),
            line(
                0,
                vec![
                    arr(vec!["あ".into(), 7.into()]),
                    arr(vec!["".into()]),
                    arr(vec!["-".into(), 0.into(), 3.into()]),
                ],
            ),
            event("flush", vec![]),
        ]);
        assert!(flushed);
        assert_eq!(row_text(&grid, 0), "あ--- ");
        assert_eq!(grid.cell(0, 1).hl, 7);
        assert_eq!(grid.cell(0, 2).hl, 0);
    }

    #[test]
    fn scrolls_region_in_both_directions() {
        let mut grid = Grid::default();
        grid.apply_redraw(&[event("grid_resize", vec![1.into(), 1.into(), 4.into()])]);
        for (i, ch) in ["a", "b", "c", "d"].into_iter().enumerate() {
            grid.apply_redraw(&[line(i as u64, vec![arr(vec![ch.into(), 0.into()])])]);
        }
        let scroll = |rows: i64| {
            let args = [1, 0, 4, 0, 1, rows, 0].map(Value::from).to_vec();
            event("grid_scroll", args)
        };
        let column = |g: &Grid| (0..4).map(|r| row_text(g, r)).collect::<String>();

        let mut up = grid.clone();
        up.apply_redraw(&[scroll(1)]);
        assert_eq!(column(&up), "bcdd");

        grid.apply_redraw(&[scroll(-1)]);
        assert_eq!(column(&grid), "aabc");
    }
}
