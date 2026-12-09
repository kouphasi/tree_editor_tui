use super::buffer::{EditorBuffer, Pos};

const MAX_HISTORY: usize = 500;

#[derive(Debug, Clone, PartialEq, Eq)]
struct Snapshot {
    lines: Vec<String>,
    cursor: Pos,
}

#[derive(Debug, Clone, Default)]
pub struct History {
    undo_stack: Vec<Snapshot>,
    redo_stack: Vec<Snapshot>,
}

impl History {
    pub fn new() -> Self {
        Self::default()
    }

    /// 変更直前の状態を記録する（直前のスナップショットと同一テキストなら重複追加しない）
    pub fn record(&mut self, buf: &EditorBuffer) {
        let snap = Snapshot {
            lines: buf.lines().to_vec(),
            cursor: buf.cursor(),
        };
        if self
            .undo_stack
            .last()
            .is_some_and(|last| last.lines == snap.lines)
        {
            return;
        }
        if self.undo_stack.len() >= MAX_HISTORY {
            self.undo_stack.remove(0);
        }
        self.undo_stack.push(snap);
        self.redo_stack.clear();
    }

    pub fn undo(&mut self, buf: &mut EditorBuffer) -> bool {
        let Some(prev) = self.undo_stack.pop() else {
            return false;
        };
        let current = Snapshot {
            lines: buf.lines().to_vec(),
            cursor: buf.cursor(),
        };
        self.redo_stack.push(current);
        buf.restore_snapshot(prev.lines, prev.cursor);
        true
    }

    pub fn redo(&mut self, buf: &mut EditorBuffer) -> bool {
        let Some(next) = self.redo_stack.pop() else {
            return false;
        };
        let current = Snapshot {
            lines: buf.lines().to_vec(),
            cursor: buf.cursor(),
        };
        self.undo_stack.push(current);
        buf.restore_snapshot(next.lines, next.cursor);
        true
    }
}
