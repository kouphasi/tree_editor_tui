use std::collections::HashMap;

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use super::vimrc::normalize_key_notation;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MapContext {
    Normal,
    Visual,
    Insert,
    OperatorPending,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserMapping {
    pub lhs: Vec<String>,
    pub rhs: Vec<String>,
    pub noremap: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueuedKey {
    pub token: String,
    pub remap: bool,
    pub depth: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolveOutcome {
    /// マッチ確定または非マッチ確定により即座に実行すべきキー列
    Ready(Vec<QueuedKey>),
    /// 複数キーマップのプレフィックス入力中（timeoutlen タイマーを起動して次のキーを待つ）
    Pending,
}

/// `crossterm::event::KeyEvent` を正規化済みキー表記トークンへ変換する
pub fn key_event_to_token(event: KeyEvent) -> Option<String> {
    if event.kind == KeyEventKind::Release {
        return None;
    }

    let ctrl = event.modifiers.contains(KeyModifiers::CONTROL);
    let alt = event.modifiers.contains(KeyModifiers::ALT);
    let meta = event
        .modifiers
        .intersects(KeyModifiers::SUPER | KeyModifiers::META);
    let mut shift = event.modifiers.contains(KeyModifiers::SHIFT);

    let base_name: String = match event.code {
        KeyCode::Char(c) => {
            if c == ' ' {
                if !ctrl && !alt && !meta && !shift {
                    return Some("<Space>".to_string());
                }
                "Space".to_string()
            } else if !ctrl && !alt && !meta {
                // 通常文字・Shift大文字（'a', 'A', '1', '?' 等）はそのまま返す
                return Some(c.to_string());
            } else if shift {
                c.to_uppercase().to_string()
            } else {
                c.to_lowercase().to_string()
            }
        }
        KeyCode::Esc => "Esc".to_string(),
        KeyCode::Enter => "CR".to_string(),
        KeyCode::Backspace => "BS".to_string(),
        KeyCode::Delete => "Del".to_string(),
        KeyCode::Insert => "Ins".to_string(),
        KeyCode::Tab => "Tab".to_string(),
        KeyCode::BackTab => {
            shift = true;
            "Tab".to_string()
        }
        KeyCode::Left => "Left".to_string(),
        KeyCode::Right => "Right".to_string(),
        KeyCode::Up => "Up".to_string(),
        KeyCode::Down => "Down".to_string(),
        KeyCode::Home => "Home".to_string(),
        KeyCode::End => "End".to_string(),
        KeyCode::PageUp => "PageUp".to_string(),
        KeyCode::PageDown => "PageDown".to_string(),
        KeyCode::F(n) => format!("F{n}"),
        _ => return None,
    };

    let mut out = String::from("<");
    if ctrl {
        out.push_str("C-");
    }
    if alt {
        out.push_str("A-");
    }
    if meta {
        out.push_str("M-");
    }
    if shift {
        out.push_str("S-");
    }
    out.push_str(&base_name);
    out.push('>');
    Some(out)
}

/// 正規化済みキー表記文字列（例: `"<Space>w"`, `":w<CR>"`, `"jk"`）を1キーずつのトークン配列に分割する
pub fn tokenize_keys(seq: &str) -> Vec<String> {
    let normalized = normalize_key_notation(seq);
    let mut tokens = Vec::new();
    let bytes = normalized.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i] == b'<' {
            let mut j = i + 1;
            let mut close = None;
            while j < bytes.len() {
                if bytes[j] == b'>' {
                    close = Some(j);
                    break;
                }
                if bytes[j] == b'<' || bytes[j].is_ascii_whitespace() {
                    break;
                }
                j += 1;
            }
            if let Some(close_idx) = close {
                let inner = &normalized[i + 1..close_idx];
                if inner.eq_ignore_ascii_case("lt") {
                    tokens.push("<".to_string());
                    i = close_idx + 1;
                    continue;
                }
                if !inner.is_empty() && (inner.chars().count() > 1 || inner.contains('-')) {
                    tokens.push(normalized[i..=close_idx].to_string());
                    i = close_idx + 1;
                    continue;
                }
            }
        }
        let ch = normalized[i..].chars().next().unwrap();
        if ch == ' ' {
            tokens.push("<Space>".to_string());
        } else {
            tokens.push(ch.to_string());
        }
        i += ch.len_utf8();
    }
    tokens
}

/// トークンから通常の印字文字を取り出す（Insert / Command モード用）
pub fn token_to_inserted_char(token: &str) -> Option<char> {
    if token == "<Space>" {
        return Some(' ');
    }
    if token.starts_with('<') && token.ends_with('>') && token.len() > 2 {
        return None;
    }
    let mut chars = token.chars();
    let first = chars.next()?;
    if chars.next().is_none() {
        Some(first)
    } else {
        None
    }
}

#[derive(Debug, Default, Clone)]
pub struct KeymapTable {
    maps: HashMap<MapContext, Vec<UserMapping>>,
    pub leader_key: Option<String>,
    pending: Vec<QueuedKey>,
    pending_ctx: Option<MapContext>,
}

impl KeymapTable {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear_all(&mut self) {
        self.maps.clear();
        self.leader_key = None;
        self.pending.clear();
        self.pending_ctx = None;
    }

    pub fn clear_context(&mut self, ctx: MapContext) {
        self.maps.remove(&ctx);
    }

    pub fn has_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    pub fn pending_display(&self) -> String {
        self.pending
            .iter()
            .map(|k| k.token.as_str())
            .collect::<String>()
    }

    pub fn set_mapping(&mut self, ctx: MapContext, lhs_str: &str, rhs_str: &str, noremap: bool) {
        let lhs = tokenize_keys(lhs_str);
        if lhs.is_empty() {
            return;
        }
        let rhs = tokenize_keys(rhs_str);
        let list = self.maps.entry(ctx).or_default();
        if let Some(existing) = list.iter_mut().find(|m| m.lhs == lhs) {
            existing.rhs = rhs;
            existing.noremap = noremap;
        } else {
            list.push(UserMapping { lhs, rhs, noremap });
        }
    }

    pub fn unmap(&mut self, ctx: MapContext, lhs_str: &str) {
        let lhs = tokenize_keys(lhs_str);
        if let Some(list) = self.maps.get_mut(&ctx) {
            list.retain(|m| m.lhs != lhs);
        }
    }

    /// 指定コンテキストで、与えられたトークンから始まるユーザー定義マップが存在するか
    /// （`1`〜`9` の数字キーマップ判定にも使用）
    pub fn has_prefix_in_context(&self, ctx: MapContext, first_token: &str) -> bool {
        self.maps.get(&ctx).is_some_and(|list| {
            list.iter()
                .any(|m| m.lhs.first().is_some_and(|t| t == first_token))
        })
    }

    /// キーを1つ投入してマップ解決を試みる
    pub fn feed(&mut self, ctx: MapContext, item: QueuedKey) -> ResolveOutcome {
        if !item.remap {
            let mut out = self.drain_pending_as_literal();
            out.push(item);
            return ResolveOutcome::Ready(out);
        }

        let mut prefix_flushed = Vec::new();
        if self.pending_ctx.is_some_and(|prev| prev != ctx) {
            prefix_flushed = self.drain_pending_as_literal();
        }
        self.pending_ctx = Some(ctx);
        self.pending.push(item);

        let mut out = prefix_flushed;
        loop {
            if self.pending.is_empty() {
                return ResolveOutcome::Ready(out);
            }
            let seq: Vec<&str> = self.pending.iter().map(|k| k.token.as_str()).collect();
            let base_depth = self.pending[0].depth;
            let list = self.maps.get(&ctx);

            let exact = list.and_then(|l| {
                l.iter().find(|m| {
                    m.lhs.len() == seq.len() && m.lhs.iter().zip(&seq).all(|(a, b)| a == b)
                })
            });
            let has_longer = list.is_some_and(|l| {
                l.iter().any(|m| {
                    m.lhs.len() > seq.len()
                        && m.lhs[..seq.len()].iter().zip(&seq).all(|(a, b)| a == b)
                })
            });

            if has_longer {
                if out.is_empty() {
                    return ResolveOutcome::Pending;
                } else {
                    // 先行フラッシュ分があればまず返し、残りは pending に保持
                    return ResolveOutcome::Ready(out);
                }
            }

            if let Some(m) = exact {
                let expanded: Vec<QueuedKey> = m
                    .rhs
                    .iter()
                    .map(|t| QueuedKey {
                        token: t.clone(),
                        remap: !m.noremap,
                        depth: base_depth + 1,
                    })
                    .collect();
                self.pending.clear();
                self.pending_ctx = None;
                out.extend(expanded);
                return ResolveOutcome::Ready(out);
            }

            // マッチしない場合：先頭1キーを通常キーとして確定させ、残りのキーで再試行する
            let first = self.pending.remove(0);
            if self.pending.is_empty() {
                self.pending_ctx = None;
            }
            if !self.is_shadowed_leader(ctx, &first.token) {
                out.push(QueuedKey {
                    token: first.token,
                    remap: false,
                    depth: first.depth,
                });
            }
        }
    }

    /// `timeoutlen` 経過時に待機中バッファを確定させる
    pub fn flush_timeout(&mut self) -> Vec<QueuedKey> {
        if self.pending.is_empty() {
            return Vec::new();
        }
        let Some(ctx) = self.pending_ctx else {
            return self.drain_pending_as_literal();
        };

        let mut out = Vec::new();
        while !self.pending.is_empty() {
            // 先頭と一致する最長の完全一致マップを探す
            let best = self.maps.get(&ctx).and_then(|list| {
                list.iter()
                    .filter(|m| {
                        m.lhs.len() <= self.pending.len()
                            && m.lhs.iter().zip(&self.pending).all(|(a, b)| a == &b.token)
                    })
                    .max_by_key(|m| m.lhs.len())
                    .cloned()
            });

            if let Some(m) = best {
                let base_depth = self.pending[0].depth;
                self.pending.drain(..m.lhs.len());
                for t in m.rhs {
                    out.push(QueuedKey {
                        token: t,
                        remap: !m.noremap,
                        depth: base_depth + 1,
                    });
                }
            } else {
                let first = self.pending.remove(0);
                if !self.is_shadowed_leader(ctx, &first.token) {
                    out.push(QueuedKey {
                        token: first.token,
                        remap: false,
                        depth: first.depth,
                    });
                }
            }
        }
        self.pending_ctx = None;
        out
    }

    fn drain_pending_as_literal(&mut self) -> Vec<QueuedKey> {
        let ctx = self.pending_ctx.take();
        let pending = std::mem::take(&mut self.pending);
        pending
            .into_iter()
            .filter(|k| !ctx.is_some_and(|c| self.is_shadowed_leader(c, &k.token)))
            .map(|k| QueuedKey {
                token: k.token,
                remap: false,
                depth: k.depth,
            })
            .collect()
    }

    /// Web版 `apply.ts` と同じ仕様：`<leader>` が使われているとき、leader キー単体の既定割り当ては無効化する
    fn is_shadowed_leader(&self, ctx: MapContext, token: &str) -> bool {
        matches!(ctx, MapContext::Normal | MapContext::Visual)
            && self.leader_key.as_deref() == Some(token)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokenizes_special_and_plain_keys() {
        assert_eq!(
            tokenize_keys("<Space>w"),
            vec!["<Space>".to_string(), "w".to_string()]
        );
        assert_eq!(
            tokenize_keys(":w<CR>"),
            vec![":".to_string(), "w".to_string(), "<CR>".to_string()]
        );
        assert_eq!(tokenize_keys("jk"), vec!["j".to_string(), "k".to_string()]);
    }

    #[test]
    fn resolves_multikey_inoremap_and_timeout_flush() {
        let mut table = KeymapTable::new();
        table.set_mapping(MapContext::Insert, "jk", "<Esc>", true);

        // 'j' 単体時点では Pending
        let r1 = table.feed(
            MapContext::Insert,
            QueuedKey {
                token: "j".into(),
                remap: true,
                depth: 0,
            },
        );
        assert_eq!(r1, ResolveOutcome::Pending);

        // 'k' が来たら <Esc> に確定
        let r2 = table.feed(
            MapContext::Insert,
            QueuedKey {
                token: "k".into(),
                remap: true,
                depth: 0,
            },
        );
        assert_eq!(
            r2,
            ResolveOutcome::Ready(vec![QueuedKey {
                token: "<Esc>".into(),
                remap: false,
                depth: 1
            }])
        );

        // 'j' の後に 'a' が来たら即座に 'j', 'a' として確定
        assert_eq!(
            table.feed(
                MapContext::Insert,
                QueuedKey {
                    token: "j".into(),
                    remap: true,
                    depth: 0,
                }
            ),
            ResolveOutcome::Pending
        );
        assert_eq!(
            table.feed(
                MapContext::Insert,
                QueuedKey {
                    token: "a".into(),
                    remap: true,
                    depth: 0,
                }
            ),
            ResolveOutcome::Ready(vec![
                QueuedKey {
                    token: "j".into(),
                    remap: false,
                    depth: 0
                },
                QueuedKey {
                    token: "a".into(),
                    remap: false,
                    depth: 0
                }
            ])
        );
    }

    #[test]
    fn resolves_digit_mapping_directly() {
        let mut table = KeymapTable::new();
        table.set_mapping(MapContext::Normal, "1", "0", true);

        assert!(table.has_prefix_in_context(MapContext::Normal, "1"));
        let r = table.feed(
            MapContext::Normal,
            QueuedKey {
                token: "1".into(),
                remap: true,
                depth: 0,
            },
        );
        assert_eq!(
            r,
            ResolveOutcome::Ready(vec![QueuedKey {
                token: "0".into(),
                remap: false,
                depth: 1
            }])
        );
    }
}
