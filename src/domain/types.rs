#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TreeNode {
    File {
        id: String,
        name: String,
    },
    Directory {
        id: String,
        name: String,
        children: Vec<TreeNode>,
    },
}

impl TreeNode {
    pub fn id(&self) -> &str {
        match self {
            Self::File { id, .. } | Self::Directory { id, .. } => id,
        }
    }

    pub fn name(&self) -> &str {
        match self {
            Self::File { name, .. } | Self::Directory { name, .. } => name,
        }
    }

    pub fn is_directory(&self) -> bool {
        matches!(self, Self::Directory { .. })
    }
}

pub type Tree = Vec<TreeNode>;
