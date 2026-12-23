use std::path::PathBuf;

use clap::Parser;

#[derive(Debug, Clone, Parser)]
#[command(
    name = "tree_editor_tui",
    version,
    about = "Real-time directory tree editor TUI with Vim mode and vimrc support"
)]
pub struct Cli {
    /// 終了時に生成されたツリー図を標準出力（stdout）へ出力する（パイプ・リダイレクト連携用）
    #[arg(short, long)]
    pub print: bool,

    /// Vim モードを有効にして起動する
    #[arg(long, conflicts_with = "no_vim")]
    pub vim: bool,

    /// Vim モードを無効（標準エディタ操作）にして起動する
    #[arg(long)]
    pub no_vim: bool,

    /// 読み込むカスタム vimrc ファイルのパスを指定する
    #[arg(long, value_name = "PATH")]
    pub vimrc: Option<PathBuf>,

    /// 左ペインで Neovim を起動して編集する（自分の Neovim 設定をそのまま使用）
    #[arg(long, conflicts_with_all = ["vim", "no_vim", "vimrc"])]
    pub nvim: bool,
}
