//! vimrc の解析。Web版 `src/lib/vim/vimrc.ts` と完全互換の仕様で、
//! 「キーマップ」「set オプション」「mapleader」を抽出し、未対応行は行番号・理由付きで skipped に記録する。

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkippedLine {
    /// 1 始まりの行番号
    pub line: usize,
    pub text: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedVimrc {
    /// 正規化済みの Ex コマンド（先頭の ":" なし）
    pub commands: Vec<String>,
    pub skipped: Vec<SkippedLine>,
    /// `<leader>` を含むマップで実際に使われた leader のキー表記（なければ None）
    pub leader_key: Option<String>,
}

fn is_supported(cmd: &str) -> bool {
    matches!(
        cmd,
        "map"
            | "nmap"
            | "vmap"
            | "imap"
            | "omap"
            | "noremap"
            | "nnoremap"
            | "vnoremap"
            | "inoremap"
            | "onoremap"
            | "unmap"
            | "mapclear"
            | "nmapclear"
            | "vmapclear"
            | "imapclear"
            | "omapclear"
            | "set"
            | "setlocal"
            | "setglobal"
    )
}

fn expand_short_name(cmd: &str) -> &str {
    match cmd {
        "im" => "imap",
        "nm" => "nmap",
        "vm" => "vmap",
        "om" => "omap",
        "no" => "noremap",
        "nn" => "nnoremap",
        "vn" => "vnoremap",
        "ino" => "inoremap",
        "ono" => "onoremap",
        "mapc" => "mapclear",
        "nmapc" => "nmapclear",
        "vmapc" => "vmapclear",
        "imapc" => "imapclear",
        "omapc" => "omapclear",
        "se" => "set",
        "setl" => "setlocal",
        "setg" => "setglobal",
        "xm" => "xmap",
        "xn" => "xnoremap",
        other => other,
    }
}

/// Some("") は明示的に未対応モード（cmap / cnoremap）を表す
fn resolve_alias(cmd: &str) -> Option<&str> {
    match cmd {
        "xmap" | "smap" => Some("vmap"),
        "xnoremap" | "snoremap" => Some("vnoremap"),
        "cmap" | "cnoremap" => Some(""),
        _ => None,
    }
}

fn canonical_key_name(lower: &str) -> Option<String> {
    let mapped = match lower {
        "esc" | "escape" => "Esc",
        "cr" | "return" | "enter" => "CR",
        "bs" | "backspace" => "BS",
        "del" | "delete" => "Del",
        "ins" | "insert" => "Ins",
        "tab" => "Tab",
        "space" => "Space",
        "lt" => "lt",
        "left" => "Left",
        "right" => "Right",
        "up" => "Up",
        "down" => "Down",
        "home" => "Home",
        "end" => "End",
        "pageup" => "PageUp",
        "pagedown" => "PageDown",
        _ => {
            if let Some(digits) = lower.strip_prefix('f')
                && (1..=2).contains(&digits.len())
                && digits.chars().all(|c| c.is_ascii_digit())
            {
                return Some(lower.to_ascii_uppercase());
            }
            return None;
        }
    };
    Some(mapped.to_string())
}

fn normalize_single_bracket_token(inner: &str) -> Option<String> {
    if inner.is_empty()
        || inner
            .chars()
            .any(|c| c.is_whitespace() || c == '<' || c == '>')
    {
        return None;
    }

    // 先頭から `X-` 形式の修飾子を分解する
    let mut mods: Vec<char> = Vec::new();
    let mut rest = inner;
    while rest.len() >= 2 {
        let bytes = rest.as_bytes();
        if bytes[0].is_ascii_alphabetic() && bytes[1] == b'-' {
            let m = (bytes[0] as char).to_ascii_uppercase();
            if !"CSAM".contains(m) {
                return None;
            }
            if !mods.contains(&m) {
                mods.push(m);
            }
            rest = &rest[2..];
        } else {
            break;
        }
    }

    if rest.is_empty() {
        return None;
    }

    let char_count = rest.chars().count();
    let key = if char_count == 1 {
        if mods.is_empty() {
            return None;
        }
        if mods.contains(&'S') {
            rest.to_string()
        } else {
            rest.to_lowercase()
        }
    } else {
        canonical_key_name(&rest.to_ascii_lowercase())?
    };

    let mut out = String::from("<");
    for ordered in ['C', 'A', 'M', 'S'] {
        if mods.contains(&ordered) {
            out.push(ordered);
            out.push('-');
        }
    }
    out.push_str(&key);
    out.push('>');
    Some(out)
}

/// `<c-x>` `<ESC>` `<s-tab>` などを `<C-x>` `<Esc>` `<S-Tab>` の正規表記にする。未知の表記はそのまま残す。
pub fn normalize_key_notation(keys: &str) -> String {
    let mut out = String::with_capacity(keys.len());
    let mut i = 0;
    let bytes = keys.as_bytes();

    while i < bytes.len() {
        if bytes[i] == b'<' {
            // 次の `<` または `>` または空白を探す
            let mut j = i + 1;
            let mut found_close = None;
            while j < bytes.len() {
                if bytes[j] == b'>' {
                    found_close = Some(j);
                    break;
                }
                if bytes[j] == b'<' || bytes[j].is_ascii_whitespace() {
                    break;
                }
                j += 1;
            }
            if let Some(close_idx) = found_close {
                let inner = &keys[i + 1..close_idx];
                if let Some(normalized) = normalize_single_bracket_token(inner) {
                    out.push_str(&normalized);
                } else {
                    out.push_str(&keys[i..=close_idx]);
                }
                i = close_idx + 1;
                continue;
            }
        }
        let ch = keys[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn parse_leader_value(raw: &str) -> Option<String> {
    let v = raw.trim();
    if v.len() < 2 {
        return None;
    }
    let first = v.chars().next()?;
    if (first != '"' && first != '\'') || !v.ends_with(first) {
        return None;
    }
    let body = &v[1..v.len() - 1];
    if first == '"' {
        if let Some(key_notation) = body.strip_prefix('\\')
            && key_notation.starts_with('<')
            && key_notation.ends_with('>')
            && !key_notation[1..key_notation.len() - 1].contains(['<', '>'])
        {
            let k = normalize_key_notation(key_notation);
            return Some(if k == "<Space>" { " ".to_string() } else { k });
        }
        return Some(body.replace("\\\\", "\\"));
    }
    Some(body.to_string())
}

fn leader_key_name(leader: &str) -> String {
    if leader == " " {
        "<Space>".to_string()
    } else {
        leader.to_string()
    }
}

struct JoinedLine {
    text: String,
    line: usize,
}

/// 行頭が `\` の継続行を前の行に連結する。元の行番号は先頭行のものを使う。
fn join_continuations(source: &str) -> Vec<JoinedLine> {
    let mut out: Vec<JoinedLine> = Vec::new();
    for (i, raw_line) in source.split('\n').enumerate() {
        let raw = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        let trimmed_start = raw.trim_start();
        if let Some(cont) = trimmed_start.strip_prefix('\\')
            && let Some(prev) = out.last_mut()
        {
            prev.text.push_str(cont);
            continue;
        }
        out.push(JoinedLine {
            text: raw.to_string(),
            line: i + 1,
        });
    }
    out
}

fn is_map_definition_cmd(name: &str) -> bool {
    matches!(
        name,
        "map"
            | "nmap"
            | "vmap"
            | "imap"
            | "omap"
            | "noremap"
            | "nnoremap"
            | "vnoremap"
            | "inoremap"
            | "onoremap"
    )
}

fn strip_map_modifiers(mut args: &str) -> &str {
    const MODS: &[&str] = &[
        "<buffer>", "<silent>", "<nowait>", "<expr>", "<unique>", "<script>",
    ];
    loop {
        let mut matched = false;
        for m in MODS {
            if args.len() > m.len() && args[..m.len()].eq_ignore_ascii_case(m) {
                let after = &args[m.len()..];
                if after.starts_with(char::is_whitespace) {
                    args = after.trim_start();
                    matched = true;
                    break;
                }
            }
        }
        if !matched {
            break;
        }
    }
    args
}

fn replace_leader_case_insensitive(args: &str, replacement: &str) -> (String, bool) {
    const NEEDLE: &str = "<leader>";
    let mut out = String::with_capacity(args.len());
    let mut i = 0;
    let mut used = false;
    while i < args.len() {
        if i + NEEDLE.len() <= args.len()
            && args.is_char_boundary(i + NEEDLE.len())
            && args[i..i + NEEDLE.len()].eq_ignore_ascii_case(NEEDLE)
        {
            out.push_str(replacement);
            used = true;
            i += NEEDLE.len();
        } else {
            let ch = args[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    (out, used)
}

fn parse_let_leader(trimmed: &str) -> Option<(&str, &str)> {
    let rest = trimmed.strip_prefix("let")?;
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let rest = rest.trim_start();
    let rest = rest.strip_prefix("g:").unwrap_or(rest);
    let (var_name, after_var) = if let Some(r) = rest.strip_prefix("maplocalleader") {
        ("maplocalleader", r)
    } else {
        let r = rest.strip_prefix("mapleader")?;
        ("mapleader", r)
    };
    let after_var = after_var.trim_start();
    let rhs = after_var.strip_prefix('=')?.trim_start();
    if rhs.is_empty() {
        return None;
    }
    Some((var_name, rhs))
}

fn split_command_head(trimmed: &str) -> Option<(&str, &str)> {
    let cmd_end = trimmed
        .find(|c: char| !c.is_ascii_alphabetic())
        .unwrap_or(trimmed.len());
    if cmd_end == 0 {
        return None;
    }
    let cmd = &trimmed[..cmd_end];
    let mut rest = &trimmed[cmd_end..];
    if let Some(after_bang) = rest.strip_prefix('!') {
        rest = after_bang;
    }
    if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
        return None;
    }
    Some((cmd, rest.trim()))
}

pub fn parse_vimrc(source: &str) -> ParsedVimrc {
    let mut commands = Vec::new();
    let mut skipped = Vec::new();
    let mut leader = String::from("\\");
    let mut leader_used = false;

    for JoinedLine { text, line } in join_continuations(source) {
        let trimmed_raw = text.trim();
        let trimmed = trimmed_raw.trim_start_matches(':').trim_start();
        if trimmed.is_empty() || trimmed.starts_with('"') {
            continue;
        }

        let mut push_skip = |reason: &str| {
            skipped.push(SkippedLine {
                line,
                text: trimmed_raw.to_string(),
                reason: reason.to_string(),
            });
        };

        if let Some((var_name, rhs)) = parse_let_leader(trimmed) {
            match parse_leader_value(rhs) {
                None => push_skip("mapleader の値を解釈できません"),
                Some(val) => {
                    if var_name == "mapleader" {
                        leader = val;
                    }
                }
            }
            continue;
        }

        let Some((raw_cmd, raw_args)) = split_command_head(trimmed) else {
            push_skip("未対応のコマンドです");
            continue;
        };

        let mut name = expand_short_name(raw_cmd);
        if let Some(alias) = resolve_alias(name) {
            if alias.is_empty() {
                push_skip("このモードのマップは未対応です");
                continue;
            }
            name = alias;
        }

        if !is_supported(name) {
            push_skip("未対応のコマンドです");
            continue;
        }

        let mut args = raw_args.to_string();
        if is_map_definition_cmd(name) {
            let stripped = strip_map_modifiers(&args);
            if !stripped.contains(' ') {
                push_skip("{lhs} {rhs} の形式ではありません");
                continue;
            }
            let (replaced, used) =
                replace_leader_case_insensitive(stripped, &leader_key_name(&leader));
            if used {
                leader_used = true;
            }
            args = replaced;
        }

        if name.ends_with("map") {
            args = normalize_key_notation(&args);
        }

        let full = if args.is_empty() {
            name.to_string()
        } else {
            format!("{name} {args}")
        };
        commands.push(full);
    }

    ParsedVimrc {
        commands,
        skipped,
        leader_key: if leader_used {
            Some(leader_key_name(&leader))
        } else {
            None
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ignores_comments_and_blank_lines_and_extracts_maps_and_sets() {
        let r = parse_vimrc("\" comment\n\ninoremap jk <Esc>\nnnoremap H ^\nset ignorecase\n");
        assert_eq!(
            r.commands,
            vec!["inoremap jk <Esc>", "nnoremap H ^", "set ignorecase"]
        );
        assert!(r.skipped.is_empty());
    }

    #[test]
    fn expands_mapleader_to_leader_placeholder() {
        let r = parse_vimrc("let mapleader = \" \"\nnnoremap <leader>w :w<CR>");
        assert_eq!(r.commands, vec!["nnoremap <Space>w :w<CR>"]);
        assert_eq!(r.leader_key.as_deref(), Some("<Space>"));
    }

    #[test]
    fn defaults_mapleader_to_backslash() {
        let r = parse_vimrc("nmap <Leader>x dd");
        assert_eq!(r.commands, vec!["nmap \\x dd"]);
        assert_eq!(r.leader_key.as_deref(), Some("\\"));
    }

    #[test]
    fn parses_escaped_space_and_single_quoted_comma_leader() {
        assert_eq!(
            parse_vimrc("let mapleader = \"\\<Space>\"\nnmap <leader>a x").commands,
            vec!["nmap <Space>a x"]
        );
        assert_eq!(
            parse_vimrc("let g:mapleader = ','\nnmap <leader>a x").commands,
            vec!["nmap ,a x"]
        );
    }

    #[test]
    fn normalizes_short_names_xmap_and_silent() {
        let r = parse_vimrc("nn <silent> j gj\nxnoremap < <gv\nse nu");
        assert_eq!(
            r.commands,
            vec!["nnoremap j gj", "vnoremap < <gv", "set nu"]
        );
    }

    #[test]
    fn joins_continuation_lines_preserving_first_line_number() {
        assert_eq!(
            parse_vimrc("set ignorecase\n  \\ smartcase").commands,
            vec!["set ignorecase smartcase"]
        );
        let r = parse_vimrc("nmap a b\nsyntax\n  \\ on");
        assert_eq!(
            r.skipped.iter().map(|s| s.line).collect::<Vec<_>>(),
            vec![2]
        );
    }

    #[test]
    fn records_unsupported_lines_with_line_numbers() {
        let r = parse_vimrc("syntax on\nPlug \"a/b\"\ncnoremap a b\nnmap onlylhs\nnmap a b");
        assert_eq!(r.commands, vec!["nmap a b"]);
        assert_eq!(
            r.skipped.iter().map(|s| s.line).collect::<Vec<_>>(),
            vec![1, 2, 3, 4]
        );
    }

    #[test]
    fn passes_unmap_and_mapclear_through() {
        assert_eq!(
            parse_vimrc("unmap x\nmapclear").commands,
            vec!["unmap x", "mapclear"]
        );
    }

    #[test]
    fn leader_key_is_none_when_leader_not_used() {
        assert_eq!(
            parse_vimrc("let mapleader = \" \"\nnmap a x").leader_key,
            None
        );
    }

    #[test]
    fn additional_edge_cases() {
        assert_eq!(
            parse_vimrc(""),
            ParsedVimrc {
                commands: vec![],
                skipped: vec![],
                leader_key: None
            }
        );
        assert_eq!(
            parse_vimrc(":set nu\n: nnoremap a b").commands,
            vec!["set nu", "nnoremap a b"]
        );
        assert_eq!(
            parse_vimrc("set nu\r\nnmap a b\r\n").commands,
            vec!["set nu", "nmap a b"]
        );

        let bad_leader = parse_vimrc("let mapleader = foo");
        assert!(bad_leader.commands.is_empty());
        assert_eq!(bad_leader.skipped.len(), 1);

        assert_eq!(
            parse_vimrc("let maplocalleader = \",\"\nnmap <leader>a x").commands,
            vec!["nmap \\a x"]
        );
        assert_eq!(
            parse_vimrc("let mapleader = \",\"\nnmap <LEADER>a <leader>b").commands,
            vec!["nmap ,a ,b"]
        );
        assert_eq!(
            parse_vimrc("xmap a b\nsnoremap c d").commands,
            vec!["vmap a b", "vnoremap c d"]
        );
    }

    #[test]
    fn normalizes_key_notations() {
        assert_eq!(parse_vimrc("imap jj <esc>").commands, vec!["imap jj <Esc>"]);
        assert_eq!(
            parse_vimrc("inoremap jk <ESC>").commands,
            vec!["inoremap jk <Esc>"]
        );
        assert_eq!(
            parse_vimrc("nnoremap <leader>w :w<cr>").commands,
            vec!["nnoremap \\w :w<CR>"]
        );

        assert_eq!(normalize_key_notation("<c-j>"), "<C-j>");
        assert_eq!(normalize_key_notation("<C-J>"), "<C-j>");
        assert_eq!(normalize_key_notation("<s-tab>"), "<S-Tab>");
        assert_eq!(normalize_key_notation("<s-c-x>"), "<C-S-x>");
        assert_eq!(normalize_key_notation("<f5>"), "<F5>");

        assert_eq!(normalize_key_notation("<Plug>Foo"), "<Plug>Foo");
        assert_eq!(normalize_key_notation("<gv"), "<gv");
        assert_eq!(normalize_key_notation("<a>"), "<a>");

        assert_eq!(
            parse_vimrc("let mapleader = \"\\<SPACE>\"\nnmap <leader>w :w<cr>").leader_key,
            Some("<Space>".to_string())
        );
        assert_eq!(
            parse_vimrc("let mapleader = \"\\<tab>\"\nnmap <leader>w :w<cr>").commands,
            vec!["nmap <Tab>w :w<CR>"]
        );
        assert_eq!(parse_vimrc("set foo=<esc>").commands, vec!["set foo=<esc>"]);
    }
}
