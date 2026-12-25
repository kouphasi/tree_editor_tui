//! crossterm のキーイベントを Neovim のキー表記（`<C-w>` など）へ変換する。

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

pub fn to_nvim_keys(key: KeyEvent) -> Option<String> {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    let mut shift = key.modifiers.contains(KeyModifiers::SHIFT);

    let name = match key.code {
        KeyCode::Char(c) => {
            // 従来の端末では Ctrl+\ ] ^ _ が Ctrl+4〜7 として届く
            let c = match c {
                '4' if ctrl => '\\',
                '5' if ctrl => ']',
                '6' if ctrl => '^',
                '7' if ctrl => '_',
                c => c,
            };
            // Shift は文字自体に反映済み。Ctrl との同時押しのときだけ区別が要る
            shift = shift && ctrl && c.is_ascii_alphabetic();
            match c {
                '<' => "lt".to_string(),
                ' ' if ctrl || alt => "Space".to_string(),
                '\\' if ctrl || alt => "Bslash".to_string(),
                '|' if ctrl || alt => "Bar".to_string(),
                c if !ctrl && !alt => return Some(c.to_string()),
                c => c.to_string(),
            }
        }
        KeyCode::BackTab => {
            shift = true;
            "Tab".to_string()
        }
        KeyCode::Enter => "CR".to_string(),
        KeyCode::Esc => "Esc".to_string(),
        KeyCode::Tab => "Tab".to_string(),
        KeyCode::Backspace => "BS".to_string(),
        KeyCode::Delete => "Del".to_string(),
        KeyCode::Insert => "Insert".to_string(),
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
    for (on, prefix) in [(ctrl, "C-"), (alt, "M-"), (shift, "S-")] {
        if on {
            out.push_str(prefix);
        }
    }
    out.push_str(&name);
    out.push('>');
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conv(code: KeyCode, mods: KeyModifiers) -> String {
        to_nvim_keys(KeyEvent::new(code, mods)).unwrap()
    }

    #[test]
    fn converts_keys_to_nvim_notation() {
        let none = KeyModifiers::NONE;
        let ctrl = KeyModifiers::CONTROL;
        assert_eq!(conv(KeyCode::Char('a'), none), "a");
        assert_eq!(conv(KeyCode::Char('A'), KeyModifiers::SHIFT), "A");
        assert_eq!(conv(KeyCode::Char('あ'), none), "あ");
        assert_eq!(conv(KeyCode::Char(' '), none), " ");
        assert_eq!(conv(KeyCode::Char('<'), none), "<lt>");
        assert_eq!(conv(KeyCode::Char('w'), ctrl), "<C-w>");
        assert_eq!(conv(KeyCode::Char(' '), ctrl), "<C-Space>");
        assert_eq!(conv(KeyCode::Char('5'), ctrl), "<C-]>");
        assert_eq!(conv(KeyCode::Char('x'), KeyModifiers::ALT), "<M-x>");
        assert_eq!(conv(KeyCode::BackTab, KeyModifiers::SHIFT), "<S-Tab>");
        assert_eq!(conv(KeyCode::Esc, none), "<Esc>");
        assert_eq!(conv(KeyCode::Left, ctrl), "<C-Left>");
    }
}
