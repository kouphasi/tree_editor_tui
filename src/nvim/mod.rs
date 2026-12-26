//! `nvim --embed` を子プロセスとして起動し、msgpack-RPC で左ペインに組み込む。

pub mod grid;
pub mod keys;

use std::{
    io::{BufReader, BufWriter, Write},
    path::Path,
    process::{Child, Command, Stdio},
    sync::mpsc as std_mpsc,
    thread,
    time::Duration,
};

use anyhow::{Context, Result};
use crossterm::event::KeyEvent;
use rmpv::Value;
use tokio::sync::mpsc;

use grid::Grid;

const SETUP_LUA: &str = include_str!("setup.lua");
/// このエディタ専用の設定ファイルのパスを `setup.lua` へ渡す環境変数
const CONFIG_ENV: &str = "TREE_EDITOR_TUI_NVIM_LUA";

const REQUEST: u64 = 0;
const RESPONSE: u64 = 1;
const NOTIFICATION: u64 = 2;

/// アプリ側での対応が必要な Neovim からの通知
#[derive(Debug, PartialEq, Eq)]
pub enum NvimEvent {
    TextChanged,
    CursorMoved,
    /// `:w [path]`。処理後に `reply` で成否を返す必要がある
    Write {
        request_id: u64,
        path: Option<String>,
    },
    Copy,
    OpenHelp,
    Error(String),
    Exited,
}

pub struct NvimSession {
    child: Child,
    outgoing: Option<std_mpsc::Sender<Value>>,
    incoming: mpsc::UnboundedReceiver<Value>,
    /// 受信途中の画面。`flush` を受け取った時点で `screen` に反映する
    pending: Grid,
    pub screen: Grid,
    pub lines: Vec<String>,
    pub cursor_row: usize,
    pub ready: bool,
    size: Option<(u16, u16)>,
    next_request_id: u64,
}

impl NvimSession {
    /// `config` は、普段の Neovim 設定とツリー編集用バッファの準備が済んだあとに実行する Lua ファイル
    pub fn spawn(extra_args: &[&str], config: Option<&Path>) -> Result<Self> {
        let mut command = Command::new("nvim");
        match config {
            Some(path) => command.env(CONFIG_ENV, path),
            None => command.env_remove(CONFIG_ENV),
        };
        let mut child = command
            .arg("--embed")
            .args(extra_args)
            .arg("-c")
            .arg(format!("lua {SETUP_LUA}"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .context("nvim を起動できませんでした。Neovim が PATH にあるか確認してください")?;

        let stdin = child
            .stdin
            .take()
            .context("nvim の stdin を取得できません")?;
        let stdout = child
            .stdout
            .take()
            .context("nvim の stdout を取得できません")?;

        // Neovim が応答しない間も UI を止めないよう、読み書きは専用スレッドで行う
        let (outgoing, outgoing_rx) = std_mpsc::channel::<Value>();
        thread::spawn(move || {
            let mut writer = BufWriter::new(stdin);
            for message in outgoing_rx {
                if rmpv::encode::write_value(&mut writer, &message).is_err()
                    || writer.flush().is_err()
                {
                    break;
                }
            }
        });

        let (incoming_tx, incoming) = mpsc::unbounded_channel();
        thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            while let Ok(message) = rmpv::decode::read_value(&mut reader) {
                if incoming_tx.send(message).is_err() {
                    break;
                }
            }
        });

        Ok(Self {
            child,
            outgoing: Some(outgoing),
            incoming,
            pending: Grid::default(),
            screen: Grid::default(),
            lines: vec![String::new()],
            cursor_row: 0,
            ready: false,
            size: None,
            next_request_id: 0,
        })
    }

    fn send(&self, message: Vec<Value>) {
        if let Some(tx) = &self.outgoing {
            // 送信失敗は nvim の終了を意味し、受信側で Exited として検知する
            let _ = tx.send(Value::Array(message));
        }
    }

    fn notify(&self, method: &str, params: Vec<Value>) {
        self.send(vec![
            NOTIFICATION.into(),
            method.into(),
            Value::Array(params),
        ]);
    }

    fn request(&mut self, method: &str, params: Vec<Value>) {
        self.next_request_id += 1;
        self.send(vec![
            REQUEST.into(),
            self.next_request_id.into(),
            method.into(),
            Value::Array(params),
        ]);
    }

    pub fn reply(&self, request_id: u64, result: impl Into<Value>) {
        self.send(vec![
            RESPONSE.into(),
            request_id.into(),
            Value::Nil,
            result.into(),
        ]);
    }

    /// ペインの大きさを伝える。Neovim は最初の呼び出しで描画と設定の読み込みを始める。
    pub fn set_size(&mut self, width: u16, height: u16) {
        if width == 0 || height == 0 || self.size == Some((width, height)) {
            return;
        }
        let first = self.size.replace((width, height)).is_none();
        let mut params = vec![width.into(), height.into()];
        if first {
            params.push(Value::Map(vec![
                ("rgb".into(), true.into()),
                ("ext_linegrid".into(), true.into()),
            ]));
            self.request("nvim_ui_attach", params);
        } else {
            self.notify("nvim_ui_try_resize", params);
        }
    }

    pub fn send_key(&self, key: KeyEvent) {
        if let Some(keys) = keys::to_nvim_keys(key) {
            self.notify("nvim_input", vec![keys.into()]);
        }
    }

    pub fn paste(&self, text: &str) {
        self.notify("nvim_paste", vec![text.into(), true.into(), (-1).into()]);
    }

    /// 次のメッセージを待つ。`None` は nvim の終了を表す。
    pub async fn recv(&mut self) -> Option<Value> {
        self.incoming.recv().await
    }

    pub fn try_recv(&mut self) -> Option<Value> {
        self.incoming.try_recv().ok()
    }

    pub fn process(&mut self, message: Option<Value>) -> Option<NvimEvent> {
        let Some(message) = message else {
            return Some(NvimEvent::Exited);
        };
        let parts = message.as_array()?;
        match (parts.first()?.as_u64()?, parts.as_slice()) {
            (REQUEST, [_, id, method, params]) => {
                let request_id = id.as_u64()?;
                if method.as_str() == Some("tree_write") {
                    let path = params.as_array()?.first().and_then(Value::as_str);
                    return Some(NvimEvent::Write {
                        request_id,
                        path: path.map(str::to_string),
                    });
                }
                self.reply(request_id, Value::Nil);
                None
            }
            (RESPONSE, [_, _, error, _]) if !error.is_nil() => {
                Some(NvimEvent::Error(error_text(error)))
            }
            (NOTIFICATION, [_, method, params]) => {
                self.process_notification(method.as_str()?, params.as_array()?)
            }
            _ => None,
        }
    }

    fn process_notification(&mut self, method: &str, params: &[Value]) -> Option<NvimEvent> {
        match method {
            "redraw" => {
                if self.pending.apply_redraw(params) {
                    self.screen = self.pending.clone();
                }
                None
            }
            "nvim_buf_lines_event" => {
                let len = self.lines.len();
                let first = (params.get(2)?.as_u64()? as usize).min(len);
                // 全文を送る初回だけ last が -1 になる
                let last = params.get(3)?.as_u64().map_or(len, |n| n as usize);
                let new_lines = params.get(4)?.as_array()?.iter().map(line_text);
                self.lines.splice(first..last.clamp(first, len), new_lines);
                Some(NvimEvent::TextChanged)
            }
            "tree_cursor" => {
                self.cursor_row = params.first()?.as_u64()? as usize;
                Some(NvimEvent::CursorMoved)
            }
            "tree_copy" => Some(NvimEvent::Copy),
            "tree_help" => Some(NvimEvent::OpenHelp),
            "tree_ready" => {
                self.ready = true;
                self.attach_buffer(params.first()?.clone());
                None
            }
            // `:e!` などでバッファが読み直されると購読が外れる
            "nvim_buf_detach_event" => {
                self.attach_buffer(params.first()?.clone());
                None
            }
            "nvim_error_event" => Some(NvimEvent::Error(error_text(params.get(1)?))),
            _ => None,
        }
    }

    fn attach_buffer(&mut self, buf: Value) {
        let params = vec![buf, true.into(), Value::Map(vec![])];
        self.request("nvim_buf_attach", params);
    }
}

impl Drop for NvimSession {
    fn drop(&mut self) {
        // stdin を閉じると nvim は自分で終了する。応答しなければ強制終了する
        self.outgoing = None;
        for _ in 0..25 {
            if !matches!(self.child.try_wait(), Ok(None)) {
                return;
            }
            thread::sleep(Duration::from_millis(20));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn line_text(value: &Value) -> String {
    match value {
        Value::String(s) => String::from_utf8_lossy(s.as_bytes()).into_owned(),
        _ => String::new(),
    }
}

/// エラーは `[種別, メッセージ]` または文字列で届く
fn error_text(value: &Value) -> String {
    let message = value.as_array().and_then(|a| a.get(1)).unwrap_or(value);
    message
        .as_str()
        .map_or_else(|| message.to_string(), str::to_string)
}
