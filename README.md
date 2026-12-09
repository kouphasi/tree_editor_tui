# Directory Tree Editor TUI (`tree_editor_tui`)

[`kouphasi/tree_editor`](https://github.com/kouphasi/tree_editor) の体験を **Rust + `ratatui` + `tokio`** で実現したターミナルUI（TUI）版ディレクトリツリーエディタです。

左ペインでインデントされたテキスト（または既存の `tree` コマンド出力）を編集すると、右ペインにリアルタイムで `├── ` / `└── ` / `│   ` 形式のディレクトリツリー図が表示されます。

```text
 └── Directory Tree Editor          [F1] ヘルプ  [F2] Dark  [F3] Vim ON  [Ctrl+y] Copy  [Ctrl+q] 終了
╭ 入力  -- NORMAL -- ──────────── 7 行 ╮╭ プレビュー ─────────── 3 フォルダ · 4 ファイル ╮
│ src/                                 ││ src/                                           │
│   components/                        ││ ├── components/                                │
│     Button.tsx                       ││ │   ├── Button.tsx                             │
│     Modal.tsx                        ││ │   └── Modal.tsx                              │
│   lib/                               ││ ├── lib/                                       │
│     tree.ts                          ││ │   └── tree.ts                                │
│   App.tsx                            ││ └── App.tsx                                    │
╰──────────────────────────────────────╯╰────────────────────────────────────────────────╯
```

## 技術スタック

- **Rust (Edition 2024)**
- **[ratatui](https://ratatui.rs/) + [crossterm](https://docs.rs/crossterm/)** — 左右分割 TUI・Dark/Light テーマ・モーダル描画
- **[tokio](https://tokio.rs/)** — `EventStream` と `tokio::select!` による非同期イベントループ・マルチキー待機（`timeoutlen`）・通知トースト管理
- **[arboard](https://docs.rs/arboard/)** — システムクリップボード連携（コピー・Vim `unnamedplus` 連動）
- **[clap](https://docs.rs/clap/)** — CLI 引数パース（`--print`・`--vim` / `--no-vim`・`--vimrc`）

## 主な機能

- **リアルタイムツリープレビュー**
  - スペース（任意幅）・タブ（幅4）・全角スペース・既存の `tree` コマンド罫線（`│`, `├`, `└`, `─`）の貼り付けに対応
  - 子要素を持つ行、または末尾が `/` の行をディレクトリとして扱い、フォルダ数・ファイル数をリアルタイム集計
- **ツリー編集特化のスマートインデント**
  - `Tab` / `Shift+Tab`（または Vim の `>>` / `<<`）で字下げを増減
  - `Enter` / Vim の `o` で自動インデント（末尾が `/` の行では自動で1段深くインデント）
- **Vim モード & `vimrc` 対応**
  - `Normal` / `Insert` / `Visual` / `Visual Line` / `Command`（`:`・`/`・`?`）モード
  - `F3`（または `:vim`）から Vim ON/OFF の切り替えおよび `vimrc` の編集・即時適用が可能（未対応の行は行番号・理由付きで一覧表示）
  - 既定で `set clipboard=unnamedplus` 相当のシステムクリップボード双方向連動
- **Unix パイプライン連携 (`--print` / `-p`)**
  - TUI 描画は `stderr` に行われるため、`tree_editor_tui -p | pbcopy` や `tree_editor_tui -p > tree.txt` のように整形済みツリー図だけを安全に `stdout` へ出力可能

## インストール & 起動方法

### ソースからビルド・インストール

```bash
git clone https://github.com/kouphasi/tree_editor_tui.git
cd tree_editor_tui

# そのまま実行
cargo run

# ローカルにバイナリをインストール
cargo install --path .
```

### CLI オプション

```bash
# 通常起動
tree_editor_tui

# 終了時に生成されたツリー図を標準出力 (stdout) へ出力（パイプ・リダイレクト連携用）
tree_editor_tui --print
tree_editor_tui -p > tree.txt

# カスタム vimrc ファイルを指定して起動
tree_editor_tui --vimrc ~/.vimrc

# Vim モードを明示的に有効 / 無効にして起動
tree_editor_tui --vim
tree_editor_tui --no-vim
```

## キー操作

| キー / コマンド | 動作 |
| --- | --- |
| `Tab` / `Shift+Tab` | 現在行（または Visual 選択行）の字下げ / 字下げ戻し |
| `Enter` / `o` | 改行して自動インデント（末尾 `/` の行では1段深くする） |
| `/`（行末） | 子要素がなくてもディレクトリとして扱う |
| `Ctrl+y` / `Alt+c` / `:copy` | 生成されたツリー図をクリップボードへコピー |
| `:w [path]` | ツリー図をコピー（`path` 指定時はファイルへ書き出し） |
| `F1` / `:help` | キー操作ヘルプを表示（右プレビュー上では `?` でも表示） |
| `F2` / `Alt+t` | テーマ切り替え（Dark / Light） |
| `F3` / `Alt+v` / `:vim` | Vim ON/OFF・`vimrc` 設定モーダルを開く |
| `Alt+←` / `Alt+→` | 左エディタと右プレビューのフォーカス切り替え |
| `Ctrl+q` / `:q` | 終了 |

## Vim モードと対応する `vimrc` 記述

`F3` / `:vim` で開く設定モーダル、または `~/.config/tree_editor_tui/vimrc` に記述できます。

```vim
" 設定例
let mapleader = " "
inoremap jk <Esc>
nnoremap <leader>w :w<CR>
nnoremap 1 0
nnoremap H ^
nnoremap L $
set ignorecase smartcase
set number
```

対応している記述：

- **キーマップ**: `map` / `nmap` / `vmap` / `imap` / `omap` と各 `noremap`、`unmap`、`mapclear`（`xmap` / `smap` は `vmap` として解釈、省略形・`<silent>` 等の修飾子・`1`〜`9` の数字キーマップに対応）
- **リーダーキー**: `let mapleader = " "`（`"\<Space>"`, `','` 等）と `<leader>` 展開
- **オプション (`set` / `setlocal` / `setglobal`)**: `clipboard` (`unnamedplus` / `unnamed` / 空で無効化), `ignorecase` (`ic`), `smartcase` (`scs`), `hlsearch` (`hls`), `number` (`nu`), `relativenumber` (`rnu`), `tabstop` (`ts`), `expandtab` (`et`)
- **構文**: コメント行（`"` 始まり）・継続行（`\` 始まり）

### クリップボード連動

既定で `set clipboard=unnamedplus` が有効です：

- レジスタ未指定のヤンク（`yy` / `yw` / Visual の `y` など）はシステムクリップボードにもコピーされます
- レジスタ未指定の `p` / `P` は、外部アプリでコピーされたテキストがあればそれを貼り付けます（直前のエディタ内 `dd` → `p` 等は行単位情報を保った無名レジスタを使用します）
- `"+y` / `"+p` で明示的にシステムクリップボードを使用することもできます
- 無効にするには `vimrc` に `set clipboard=` と記述します

## 設定ファイルの保存先

TUI 内で変更したテーマ・Vim ON/OFF・`vimrc` は以下に自動保存されます（`$XDG_CONFIG_HOME` が設定されている場合はその配下）：

- `~/.config/tree_editor_tui/config.toml`
- `~/.config/tree_editor_tui/vimrc`

## 開発・テスト

```bash
# 全ユニットテスト・統合テストを実行
cargo test

# Lint チェック
cargo clippy --all-targets -- -D warnings

# フォーマットチェック
cargo fmt --check
```
