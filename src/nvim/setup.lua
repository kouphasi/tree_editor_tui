-- 埋め込み Neovim の設定読み込み後（`-c`）に実行され、ツリー編集用バッファを用意する。
local chan = vim.api.nvim_list_uis()[1].chan
local buf = vim.api.nvim_create_buf(true, false)

-- 実在しないパス名なので、名前を付ける前にスワップファイルを無効にしておく
vim.bo[buf].swapfile = false
vim.api.nvim_buf_set_name(buf, "tree-editor://tree")
vim.bo[buf].buftype = "acwrite"
vim.api.nvim_set_current_buf(buf)

local group = vim.api.nvim_create_augroup("TreeEditorTui", { clear = true })

vim.api.nvim_create_autocmd({ "CursorMoved", "CursorMovedI", "BufEnter" }, {
  group = group,
  buffer = buf,
  callback = function()
    vim.rpcnotify(chan, "tree_cursor", vim.api.nvim_win_get_cursor(0)[1] - 1)
  end,
})

-- `:w` はツリー図のコピー、`:w path` はツリー図の書き出し。
-- rpcrequest で完了を待つので、`:wq` でも終了前に必ず書き込みが終わる。
vim.api.nvim_create_autocmd("BufWriteCmd", {
  group = group,
  buffer = buf,
  callback = function(ev)
    local path = ev.match ~= vim.api.nvim_buf_get_name(buf) and ev.match or nil
    if vim.rpcrequest(chan, "tree_write", path or vim.NIL) then
      vim.bo[buf].modified = false
    end
  end,
})

-- `:y` でツリー図をコピー、`:h` でアプリのヘルプを開く。
-- 引数付きの `:h topic` などはそのまま Neovim に渡す。
vim.api.nvim_create_autocmd("CmdlineLeave", {
  group = group,
  pattern = ":",
  callback = function()
    if vim.v.event.abort then
      return
    end
    local cmd = vim.trim(vim.fn.getcmdline())
    if cmd == "y" or cmd == "copy" then
      vim.fn.setcmdline("")
      vim.rpcnotify(chan, "tree_copy")
    elseif cmd == "h" or cmd == "help" then
      vim.fn.setcmdline("")
      vim.rpcnotify(chan, "tree_help")
    end
  end,
})

-- 終了直前の変更通知がアプリ側で処理されるのを待つ。
vim.api.nvim_create_autocmd("VimLeavePre", {
  group = group,
  callback = function()
    pcall(vim.rpcrequest, chan, "tree_leave")
  end,
})

vim.rpcnotify(chan, "tree_ready", buf)

-- このエディタ専用の設定。エラーになっても編集は続けられるよう、準備がすべて済んだ最後に実行する。
local config = vim.env.TREE_EDITOR_TUI_NVIM_LUA
if config then
  vim.env.TREE_EDITOR_TUI_NVIM_LUA = nil
  dofile(config)
end
