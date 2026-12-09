use super::types::TreeNode;

/// tree 図の1行。prefix は罫線部分、label はノード名（ディレクトリは末尾に "/"）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeLine {
    pub prefix: String,
    pub label: String,
    pub directory: bool,
}

fn to_line(node: &TreeNode, prefix: String) -> TreeLine {
    let directory = node.is_directory();
    let label = if directory {
        format!("{}/", node.name())
    } else {
        node.name().to_string()
    };
    TreeLine {
        prefix,
        label,
        directory,
    }
}

fn format_children(nodes: &[TreeNode], prefix: &str, out: &mut Vec<TreeLine>) {
    let len = nodes.len();
    for (i, node) in nodes.iter().enumerate() {
        let last = i + 1 == len;
        let line_prefix = format!("{prefix}{}", if last { "└── " } else { "├── " });
        out.push(to_line(node, line_prefix));
        if let TreeNode::Directory { children, .. } = node {
            let child_prefix = format!("{prefix}{}", if last { "    " } else { "│   " });
            format_children(children, &child_prefix, out);
        }
    }
}

/// Tree を tree コマンド風の行へ変換する。ルート直下のノードは罫線なしで出力する。
pub fn format_tree_lines(nodes: &[TreeNode]) -> Vec<TreeLine> {
    let mut out = Vec::new();
    for node in nodes {
        out.push(to_line(node, String::new()));
        if let TreeNode::Directory { children, .. } = node {
            format_children(children, "", &mut out);
        }
    }
    out
}

/// 行をテキストへ結合する
pub fn lines_to_text(lines: &[TreeLine]) -> String {
    lines
        .iter()
        .map(|l| format!("{}{}", l.prefix, l.label))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Tree を tree コマンド風テキストへ変換する。
pub fn generate_tree(nodes: &[TreeNode]) -> String {
    lines_to_text(&format_tree_lines(nodes))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_tree() -> Vec<TreeNode> {
        vec![
            TreeNode::Directory {
                id: "1".into(),
                name: "a".into(),
                children: vec![TreeNode::File {
                    id: "2".into(),
                    name: "x".into(),
                }],
            },
            TreeNode::File {
                id: "3".into(),
                name: "b".into(),
            },
        ]
    }

    #[test]
    fn root_nodes_have_no_prefix_and_dirs_have_trailing_slash() {
        assert_eq!(
            format_tree_lines(&sample_tree()),
            vec![
                TreeLine {
                    prefix: "".into(),
                    label: "a/".into(),
                    directory: true
                },
                TreeLine {
                    prefix: "└── ".into(),
                    label: "x".into(),
                    directory: false
                },
                TreeLine {
                    prefix: "".into(),
                    label: "b".into(),
                    directory: false
                },
            ]
        );
    }

    #[test]
    fn empty_tree_returns_empty_lines_and_string() {
        assert!(format_tree_lines(&[]).is_empty());
        assert_eq!(generate_tree(&[]), "");
    }

    #[test]
    fn empty_directory_renders_single_slash_line() {
        let t = vec![TreeNode::Directory {
            id: "1".into(),
            name: "d".into(),
            children: vec![],
        }];
        assert_eq!(generate_tree(&t), "d/");
    }

    #[test]
    fn inherits_vertical_bar_under_non_last_sibling_ancestors() {
        let t = vec![TreeNode::Directory {
            id: "1".into(),
            name: "r".into(),
            children: vec![
                TreeNode::Directory {
                    id: "2".into(),
                    name: "a".into(),
                    children: vec![TreeNode::File {
                        id: "3".into(),
                        name: "x".into(),
                    }],
                },
                TreeNode::Directory {
                    id: "4".into(),
                    name: "b".into(),
                    children: vec![TreeNode::File {
                        id: "5".into(),
                        name: "y".into(),
                    }],
                },
            ],
        }];
        assert_eq!(
            generate_tree(&t),
            ["r/", "├── a/", "│   └── x", "└── b/", "    └── y"].join("\n")
        );
    }

    #[test]
    fn lines_to_text_joins_prefix_and_label() {
        let lines = vec![
            TreeLine {
                prefix: "├── ".into(),
                label: "a".into(),
                directory: false,
            },
            TreeLine {
                prefix: "".into(),
                label: "b/".into(),
                directory: true,
            },
        ];
        assert_eq!(lines_to_text(&lines), "├── a\nb/");
    }
}
