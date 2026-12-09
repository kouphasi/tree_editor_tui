//! Vim のヤンク/ペーストをシステムクリップボードと連動させる（Web版 `src/lib/vim/clipboard.ts` と互換）。

pub const CLIPBOARD_DEFAULT: &str = "unnamedplus";

/// `clipboard` オプションの値（カンマ区切り）が無名レジスタの連動を意味するか
pub fn is_clipboard_sync_enabled(value: &str) -> bool {
    value
        .split(',')
        .any(|v| matches!(v.trim(), "unnamed" | "unnamedplus"))
}

/// レジスタ未指定とみなす名前
pub fn is_unnamed(register_name: Option<char>) -> bool {
    matches!(register_name, None | Some('"'))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalClipboardData {
    pub text: String,
    pub linewise: bool,
}

/// 貼り付け時に使う外部クリップボードのテキストを決める。
/// クリップボードの内容が自分の最後に書き込んだもの（または前回取り込んだもの）と違えば外部コピーとみなして採用し、
/// そうでなければ None（＝無名レジスタを使う）。
/// 外部テキストは Vim と同様に末尾改行があれば行単位として扱う。
pub fn pick_external_clipboard(
    clipboard_text: Option<&str>,
    last_synced: Option<&str>,
) -> Option<ExternalClipboardData> {
    let text = clipboard_text?;
    if text.is_empty() || Some(text) == last_synced {
        return None;
    }
    let linewise = text.ends_with('\n');
    Some(ExternalClipboardData {
        text: text.to_string(),
        linewise,
    })
}

pub trait ClipboardProvider: Send {
    fn read_text(&mut self) -> Option<String>;
    fn write_text(&mut self, text: &str) -> bool;
}

pub struct SystemClipboard {
    inner: Option<arboard::Clipboard>,
}

impl Default for SystemClipboard {
    fn default() -> Self {
        Self::new()
    }
}

impl SystemClipboard {
    pub fn new() -> Self {
        Self {
            inner: arboard::Clipboard::new().ok(),
        }
    }

    fn ensure_init(&mut self) -> Option<&mut arboard::Clipboard> {
        if self.inner.is_none() {
            self.inner = arboard::Clipboard::new().ok();
        }
        self.inner.as_mut()
    }
}

impl ClipboardProvider for SystemClipboard {
    fn read_text(&mut self) -> Option<String> {
        self.ensure_init()?.get_text().ok()
    }

    fn write_text(&mut self, text: &str) -> bool {
        if let Some(cb) = self.ensure_init()
            && cb.set_text(text.to_string()).is_ok()
        {
            return true;
        }
        false
    }
}

#[derive(Debug, Default, Clone)]
pub struct MemoryClipboard {
    pub content: Option<String>,
}

impl MemoryClipboard {
    pub fn new() -> Self {
        Self::default()
    }
}

impl ClipboardProvider for MemoryClipboard {
    fn read_text(&mut self) -> Option<String> {
        self.content.clone()
    }

    fn write_text(&mut self, text: &str) -> bool {
        self.content = Some(text.to_string());
        true
    }
}

pub struct ClipboardSync {
    provider: Box<dyn ClipboardProvider>,
    last_synced: Option<String>,
}

impl Default for ClipboardSync {
    fn default() -> Self {
        Self::new(Box::new(SystemClipboard::new()))
    }
}

impl ClipboardSync {
    pub fn new(provider: Box<dyn ClipboardProvider>) -> Self {
        Self {
            provider,
            last_synced: None,
        }
    }

    /// 明示的なクリップボード書き込み（ツールバーの Copy Tree や `"+y` 用）
    pub fn write_direct(&mut self, text: &str) -> bool {
        self.last_synced = Some(text.to_string());
        self.provider.write_text(text)
    }

    /// 明示的なクリップボード読み取り（`"+p` 用）
    pub fn read_direct(&mut self) -> Option<String> {
        self.provider.read_text()
    }

    /// 無名ヤンク時のクリップボード同期書き込み
    pub fn on_unnamed_yank(&mut self, text: &str, clipboard_option: &str) {
        if is_clipboard_sync_enabled(clipboard_option) {
            self.last_synced = Some(text.to_string());
            let _ = self.provider.write_text(text);
        }
    }

    /// 無名ペースト時に外部クリップボードの更新があれば取得して `last_synced` を更新する
    pub fn poll_external_for_paste(
        &mut self,
        clipboard_option: &str,
    ) -> Option<ExternalClipboardData> {
        if !is_clipboard_sync_enabled(clipboard_option) {
            return None;
        }
        let current = self.provider.read_text();
        let picked = pick_external_clipboard(current.as_deref(), self.last_synced.as_deref())?;
        self.last_synced = Some(picked.text.clone());
        Some(picked)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_clipboard_sync_enabled_checks_unnamed_and_unnamedplus() {
        assert!(is_clipboard_sync_enabled("unnamedplus"));
        assert!(is_clipboard_sync_enabled("unnamed"));
        assert!(is_clipboard_sync_enabled("autoselect, unnamed"));
        assert!(!is_clipboard_sync_enabled(""));
        assert!(!is_clipboard_sync_enabled("autoselect"));
    }

    #[test]
    fn is_unnamed_checks_none_and_double_quote() {
        assert!(is_unnamed(None));
        assert!(is_unnamed(Some('"')));
        assert!(!is_unnamed(Some('a')));
    }

    #[test]
    fn pick_external_clipboard_behaves_like_web_version() {
        assert_eq!(
            pick_external_clipboard(Some("src/\n"), Some("src/\n")),
            None
        );
        assert_eq!(pick_external_clipboard(Some(""), None), None);
        assert_eq!(pick_external_clipboard(None, None), None);

        assert_eq!(
            pick_external_clipboard(Some("foo"), Some("bar")),
            Some(ExternalClipboardData {
                text: "foo".into(),
                linewise: false
            })
        );
        assert_eq!(
            pick_external_clipboard(Some("a\nb\n"), None),
            Some(ExternalClipboardData {
                text: "a\nb\n".into(),
                linewise: true
            })
        );
    }
}
