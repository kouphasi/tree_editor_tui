use super::types::{Tree, TreeNode};

/// タブ1つを何カラム分のインデントとして扱うか
pub const TAB_WIDTH: usize = 4;

fn is_indent_char(ch: char) -> bool {
    matches!(
        ch,
        ' ' | '\t' | '\u{00A0}' | '\u{3000}' | '│' | '├' | '└' | '─'
    )
}

/// 行頭のインデント幅と本文を取り出す。
/// tree コマンドの罫線（│ ├ └ ─）もインデントとして扱うため、出力をそのまま貼り付けても読み込める。
pub fn split_indent(line: &str) -> (usize, &str) {
    let mut indent = 0;
    let mut byte_idx = 0;
    for (idx, ch) in line.char_indices() {
        if is_indent_char(ch) {
            if ch == '\t' {
                indent += TAB_WIDTH - (indent % TAB_WIDTH);
            } else {
                indent += 1;
            }
            byte_idx = idx + ch.len_utf8();
        } else {
            break;
        }
    }
    (indent, line[byte_idx..].trim())
}

struct Draft {
    name: String,
    explicit_dir: bool,
    source_line: usize,
    children: Vec<usize>,
}

/// インデントされたテキストを Tree に変換する。
/// - 空行は無視する
/// - 子を持つ行、または末尾が "/" の行はディレクトリになる（"/" は名前から除去）
/// - インデント幅は任意（2スペース・4スペース・タブなど）。直前の行より深ければ子、浅ければ同じ深さの祖先の兄弟になる
pub fn parse_tree(text: &str) -> Tree {
    parse_tree_with_source_lines(text).0
}

/// Tree とともに、プレオーダー順の各ノードが対応する元テキストの行番号（0始まり）を返す。
pub fn parse_tree_with_source_lines(text: &str) -> (Tree, Vec<usize>) {
    let mut arena: Vec<Draft> = Vec::new();
    let mut roots: Vec<usize> = Vec::new();
    let mut stack: Vec<(usize, usize)> = Vec::new();

    for (line_idx, raw_line) in text.split('\n').enumerate() {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        let (indent, body) = split_indent(line);
        if body.is_empty() {
            continue;
        }
        let explicit_dir = body.ends_with('/');
        let name = body.trim_end_matches('/').trim();
        if name.is_empty() {
            continue;
        }

        let node_idx = arena.len();
        arena.push(Draft {
            name: name.to_string(),
            explicit_dir,
            source_line: line_idx,
            children: Vec::new(),
        });

        while let Some(&(top_indent, _)) = stack.last() {
            if top_indent >= indent {
                stack.pop();
            } else {
                break;
            }
        }

        if let Some(&(_, parent_idx)) = stack.last() {
            arena[parent_idx].children.push(node_idx);
        } else {
            roots.push(node_idx);
        }
        stack.push((indent, node_idx));
    }

    let mut seq = 0usize;
    let mut source_lines = Vec::with_capacity(arena.len());

    fn to_node(
        idx: usize,
        arena: &[Draft],
        seq: &mut usize,
        source_lines: &mut Vec<usize>,
    ) -> TreeNode {
        let d = &arena[idx];
        let id = format!("n{}", *seq);
        *seq += 1;
        source_lines.push(d.source_line);

        if d.explicit_dir || !d.children.is_empty() {
            let children = d
                .children
                .iter()
                .map(|&child_idx| to_node(child_idx, arena, seq, source_lines))
                .collect();
            TreeNode::Directory {
                id,
                name: d.name.clone(),
                children,
            }
        } else {
            TreeNode::File {
                id,
                name: d.name.clone(),
            }
        }
    }

    let tree = roots
        .into_iter()
        .map(|idx| to_node(idx, &arena, &mut seq, &mut source_lines))
        .collect();
    (tree, source_lines)
}

/// Tree をインデントテキストへ変換する（parse_tree の逆変換）。ディレクトリには末尾 "/" を付ける。
pub fn stringify_tree(tree: &[TreeNode], indent_unit: &str) -> String {
    fn collect_lines(nodes: &[TreeNode], depth: usize, indent_unit: &str, out: &mut Vec<String>) {
        let prefix = indent_unit.repeat(depth);
        for node in nodes {
            match node {
                TreeNode::File { name, .. } => {
                    out.push(format!("{prefix}{name}"));
                }
                TreeNode::Directory { name, children, .. } => {
                    out.push(format!("{prefix}{name}/"));
                    collect_lines(children, depth + 1, indent_unit, out);
                }
            }
        }
    }

    let mut out = Vec::new();
    collect_lines(tree, 0, indent_unit, &mut out);
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::formatter::generate_tree;
    use std::collections::HashSet;

    #[derive(Debug, PartialEq, Eq)]
    enum Shape {
        File(String),
        Dir(String, Vec<Shape>),
    }

    fn shape(tree: &[TreeNode]) -> Vec<Shape> {
        tree.iter()
            .map(|n| match n {
                TreeNode::File { name, .. } => Shape::File(name.clone()),
                TreeNode::Directory { name, children, .. } => {
                    Shape::Dir(name.clone(), shape(children))
                }
            })
            .collect()
    }

    #[test]
    fn handles_crlf_newlines() {
        assert_eq!(
            shape(&parse_tree("a\r\n  b\r\n")),
            vec![Shape::Dir("a".into(), vec![Shape::File("b".into())])]
        );
    }

    #[test]
    fn handles_full_width_space_as_indent() {
        assert_eq!(
            shape(&parse_tree("a\n\u{3000}b")),
            vec![Shape::Dir("a".into(), vec![Shape::File("b".into())])]
        );
    }

    #[test]
    fn ignores_slash_only_lines_and_strips_multiple_trailing_slashes() {
        assert_eq!(
            shape(&parse_tree("/\ndir//")),
            vec![Shape::Dir("dir".into(), vec![])]
        );
    }

    #[test]
    fn trims_whitespace_around_names() {
        assert_eq!(shape(&parse_tree("  a  \n")), vec![Shape::File("a".into())]);
    }

    #[test]
    fn assigns_unique_ids_to_all_nodes() {
        let mut ids = Vec::new();
        fn walk(nodes: &[TreeNode], ids: &mut Vec<String>) {
            for n in nodes {
                ids.push(n.id().to_string());
                if let TreeNode::Directory { children, .. } = n {
                    walk(children, ids);
                }
            }
        }
        walk(&parse_tree("a\n  b\n  c\nd"), &mut ids);
        let unique: HashSet<_> = ids.iter().collect();
        assert_eq!(unique.len(), ids.len());
        assert_eq!(ids.len(), 4);
    }

    #[test]
    fn treats_indented_first_line_as_root() {
        assert_eq!(
            shape(&parse_tree("    a\n  b")),
            vec![Shape::File("a".into()), Shape::File("b".into())]
        );
    }

    #[test]
    fn aligns_tabs_to_tab_stop_4() {
        assert_eq!(
            shape(&parse_tree("a\n\tb\n  \tc")),
            vec![Shape::Dir(
                "a".into(),
                vec![Shape::File("b".into()), Shape::File("c".into())]
            )]
        );
    }

    #[test]
    fn stringify_tree_supports_custom_indent_unit_and_empty() {
        let t = parse_tree("a\n  b");
        assert_eq!(stringify_tree(&t, "\t"), "a/\n\tb");
        assert_eq!(stringify_tree(&t, "    "), "a/\n    b");
        assert_eq!(stringify_tree(&[], "  "), "");
    }

    #[test]
    fn builds_tree_and_roundtrips_pasted_tree_output() {
        let sample_output = [
            "src/",
            "├── components/",
            "│   ├── Button.tsx",
            "│   └── Modal.tsx",
            "├── lib/",
            "│   └── tree.ts",
            "└── App.tsx",
        ]
        .join("\n");

        let indented = [
            "src",
            "  components",
            "    Button.tsx",
            "    Modal.tsx",
            "  lib",
            "    tree.ts",
            "  App.tsx",
        ]
        .join("\n");

        assert_eq!(generate_tree(&parse_tree(&indented)), sample_output);
        assert_eq!(generate_tree(&parse_tree(&sample_output)), sample_output);

        let parsed = parse_tree(&indented);
        assert_eq!(
            generate_tree(&parse_tree(&stringify_tree(&parsed, "  "))),
            sample_output
        );
    }

    #[test]
    fn dedents_to_nearest_shallower_ancestor() {
        let tree = parse_tree("a\n    b\n        x\n  c");
        assert_eq!(
            generate_tree(&tree),
            ["a/", "├── b/", "│   └── x", "└── c"].join("\n")
        );
    }

    #[test]
    fn returns_empty_tree_for_blank_input() {
        assert!(parse_tree("").is_empty());
        assert!(parse_tree("  \n\n").is_empty());
    }
}
