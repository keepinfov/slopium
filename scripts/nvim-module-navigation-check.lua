local function finish(ok, err)
  for _, client in ipairs(vim.lsp.get_clients()) do
    client:stop(true)
  end
  if not ok then
    io.stderr:write(tostring(err) .. "\n")
    vim.cmd("cquit 1")
  end
  vim.cmd("qa!")
end

local ok, err = pcall(function()
  -- Keep user packages out, but allow Neovim's own optional netrw package:
  -- its file-URI handler participates in the built-in tag navigation route.
  vim.opt.packpath = { vim.env.VIMRUNTIME }
  local project = assert(vim.env.SLOPIUM_NAVIGATION_PROJECT)
  local target = project .. "/src/httplop/lib.slp"
  vim.g.slopium_lsp = assert(vim.env.SLOPIUM_LSP_SERVER)
  vim.cmd.edit(project .. "/src/main.slp")
  local main = vim.api.nvim_get_current_buf()
  local lsp = require("slopium.lsp")
  assert(lsp.attach(main), "the language server did not start")
  assert(vim.wait(30000, function() return lsp.ready(main) end), "LSP initialization timed out")
  local client = assert(vim.lsp.get_clients({ bufnr = main, name = "slopium-lsp" })[1])
  local line = vim.api.nvim_buf_get_lines(main, 0, 1, false)[1]
  local start = assert(line:find("httplop:lib", 1, true)) - 1
  for offset = start, start + #"httplop:lib" - 1 do
    local response = client:request_sync("textDocument/definition", {
      textDocument = { uri = vim.uri_from_bufnr(main) },
      position = { line = 0, character = offset },
    }, 30000)
    assert(response and not response.err and response.result, "module definition request failed")
    assert(vim.uri_to_fname(response.result.uri) == target, "module resolved to a different source")
    assert(response.result.range.start.line == 0 and response.result.range.start.character == 0,
      "a module must open at the beginning of its source")
  end

  -- Keep the original buffer and client alive across both jumps. Reloading it
  -- would test a detached buffer rather than the navigation route in use.
  vim.api.nvim_win_set_cursor(0, { 1, start + #"httplop:" })
  local control = vim.api.nvim_replace_termcodes("<C-]>", true, false, true)
  vim.cmd("normal! " .. control)
  assert(vim.api.nvim_buf_get_name(0) == target, "Ctrl-] did not open the module")
  assert(vim.api.nvim_win_get_cursor(0)[1] == 1, "Ctrl-] opened an arbitrary export")

  vim.api.nvim_set_current_buf(main)
  assert(lsp.ready(main), "the original client detached during navigation")
  local barrier = client:request_sync("textDocument/definition", {
    textDocument = { uri = vim.uri_from_bufnr(main) },
    position = { line = 0, character = start },
  }, 30000)
  assert(barrier and not barrier.err and barrier.result, "restored buffer was not ready")
  vim.opt.mouse = "a"
  vim.wo.number = false
  vim.wo.relativenumber = false
  vim.wo.signcolumn = "no"
  vim.api.nvim_win_set_cursor(0, { 1, start + #"httplop:" })
  vim.cmd("normal! zt")
  vim.cmd("redraw")
  local position = vim.fn.screenpos(0, 1, start + #"httplop:" + 1)
  assert(position.row > 0 and position.col > 0, "module was not on screen")
  -- Mouse input is queued, not a synchronous command. Return to Neovim's
  -- normal input loop before judging the resulting buffer; a Lua wait here
  -- would test a blocked input queue instead of an actual Ctrl-click.
  vim.schedule(function()
    local accepted, failure = pcall(vim.api.nvim_input_mouse,
      "left", "press", "C", 0, position.row - 1, position.col - 1)
    if not accepted then
      finish(false, failure)
      return
    end
    vim.defer_fn(function()
      local jumped, problem = pcall(function()
        assert(vim.api.nvim_buf_get_name(0) == target, "Ctrl-left-click did not open the module")
        assert(vim.api.nvim_win_get_cursor(0)[1] == 1, "mouse navigation opened an arbitrary export")
        assert(vim.v.errmsg == "", "navigation reported an editor error: " .. vim.v.errmsg)
        io.write("nvim-check: module definitions, Ctrl-] and Ctrl-left-click open real source ... ok\n")
      end)
      finish(jumped, problem)
    end, 10000)
  end)
end)
if not ok then
  finish(false, err)
end
