-- A failed headless chunk must leave the editor as surely as a successful one.
local original_start, original_stop = vim.fn.jobstart, vim.fn.jobstop
local lsp = require("slopium.lsp")
local original_ready = lsp.ready
local function run()
  local project = assert(vim.env.SLOPIUM_COMPLETION_PROJECT)
  local directory = vim.fs.dirname(project)
  local fake = directory .. "/compiler-fallback"
  vim.fn.writefile({
    "#!/bin/sh",
    [[printf '%s\n' '{"severity":"error","message":"compiler fallback sentinel","span":{"start":0,"end":1,"line":1,"column":1}}' >&2]],
    "exit 1",
  }, fake)
  assert(vim.uv.fs_chmod(fake, 493))
  vim.g.slopium_lsp = assert(vim.env.SLOPIUM_LSP_SERVER)
  vim.g.slopium_compiler = fake
  -- Project checks route through the manager; the sentinel backend still
  -- controls process completion independently of the real language server.
  vim.g.slopium_manager = fake
  vim.cmd("syntax on")
  vim.cmd("edit " .. vim.fn.fnameescape(project .. "/src/main.slp"))
  local first = vim.api.nvim_get_current_buf()
  local diagnostics = require("slopium.diagnostics")
  local namespace = vim.api.nvim_create_namespace("slopium")
  local function ready(buf)
    return vim.wait(15000, function()
      local clients = vim.lsp.get_clients({ bufnr = buf, name = "slopium-lsp" })
      return #clients == 1 and clients[1].initialized
    end, 20)
  end
  local function fallback(buf)
    return vim.diagnostic.get(buf, { namespace = namespace })
  end
  local function has_fallback(buf)
    return vim.wait(5000, function()
      local found = fallback(buf)
      return #found == 1 and found[1].message == "compiler fallback sentinel"
    end, 20)
  end
  local function semantic(buf)
    local current = vim.lsp.get_clients({ bufnr = buf, name = "slopium-lsp" })[1]
    local reply = current:request_sync("textDocument/semanticTokens/full", {
      textDocument = { uri = vim.uri_from_bufnr(buf) },
    }, 10000, buf)
    assert(reply and not reply.err and reply.result and #reply.result.data > 0,
      "semantic tokens did not survive diagnostic handoff")
  end
  assert(ready(first), "the initial server did not become ready")
  semantic(first)
  assert(vim.fn.synIDattr(vim.fn.synID(2, 2, 1), "name") == "slopiumFunctionKeyword",
    "regexp syntax did not highlight the function declaration")
  assert(vim.api.nvim_buf_get_commands(first, {}).SlopiumCheck,
    "SlopiumCheck is missing when the buffer initially has an LSP")
  assert(vim.wait(1000, function() return #fallback(first) == 0 end, 20),
    "compiler diagnostics survived the server attaching")

  local client = vim.lsp.get_clients({ bufnr = first, name = "slopium-lsp" })[1]
  client:stop(true)
  assert(vim.wait(5000, function() return not lsp.attached(first) end, 20),
    "the server did not detach")
  assert(has_fallback(first), "compiler diagnostics did not resume after LSP detach")
  local found_twice = false
  for _, item in ipairs(require("slopium.completion").omnifunc(0, "tw")) do
    if item.word == "twice" then found_twice = true end
  end
  assert(found_twice, "scanner completion did not resume after LSP detach")

  assert(lsp.attach(first) and ready(first), "the server did not restart")
  semantic(first)
  local saved_lines = vim.api.nvim_buf_get_lines(first, 0, -1, false)
  vim.api.nvim_buf_set_lines(first, -1, -1, false, { "(fn editor-invalid () -> i64 true)" })
  assert(vim.wait(5000, function()
    for _, item in ipairs(vim.diagnostic.get(first)) do
      if item.code == "SL0200" then return true end
    end
    return false
  end, 20), "the restarted LSP did not diagnose unsaved edits")
  assert(#fallback(first) == 0, "compiler fallback competed with unsaved LSP diagnostics")
  vim.api.nvim_buf_set_lines(first, 0, -1, false, saved_lines)
  vim.bo[first].modified = false
  assert(vim.wait(1000, function() return #fallback(first) == 0 end, 20),
    "stale compiler diagnostics survived LSP restart")
  vim.cmd("SlopiumCheck")
  vim.wait(100, function() return false end, 20)
  assert(#fallback(first) == 0, "manual checking competed with the ready server")

  local other = project .. "/src/other.slp"
  vim.fn.writefile({ "(fn other-value () -> i64 1)" }, other)
  vim.cmd("edit " .. vim.fn.fnameescape(other))
  local second = vim.api.nvim_get_current_buf()
  assert(ready(second), "the second buffer did not attach")
  assert(vim.api.nvim_buf_get_commands(second, {}).SlopiumCheck,
    "the second buffer has no check command")
  local shared = vim.lsp.get_clients({ bufnr = second, name = "slopium-lsp" })[1]
  shared:stop(true)
  assert(has_fallback(first) and has_fallback(second),
    "a shared client's exit did not restore both buffers")
  assert(lsp.attach(second) and ready(second), "the second buffer did not restart")
  assert(vim.wait(1000, function() return #fallback(second) == 0 end, 20))
  assert(#fallback(first) == 1, "reattaching one buffer cleared another buffer's fallback")
  for _, current in ipairs(vim.lsp.get_clients()) do current:stop(true) end
  assert(vim.wait(5000, function() return #vim.lsp.get_clients() == 0 end, 20))
  assert(has_fallback(second))
  local executable = lsp.executable
  lsp.executable = function() return "/bin/false" end
  local failed_path = project .. "/src/failed-start.slp"
  vim.fn.writefile({ "(fn failed-start () -> i64 1)" }, failed_path)
  vim.cmd("edit " .. vim.fn.fnameescape(failed_path))
  local failed = vim.api.nvim_get_current_buf()
  assert(has_fallback(failed), "failed LSP startup suppressed compiler diagnostics")
  lsp.executable = executable
  assert(lsp.attach(failed) and ready(failed), "a failed startup prevented a later restart")
  assert(vim.wait(1000, function() return #fallback(failed) == 0 end, 20))
  for _, current in ipairs(vim.lsp.get_clients()) do current:stop(true) end
  assert(vim.wait(5000, function() return #vim.lsp.get_clients() == 0 end, 20))
  assert(has_fallback(first) and has_fallback(second) and has_fallback(failed))
  vim.api.nvim_buf_delete(failed, { force = true })
  io.write("nvim-check: real server detach/restart and failed startup coordinate compiler fallback ... ok\n")

  -- Controlled job callbacks exercise the interval between process exit and
  -- scheduled publication without turning a race into a timing-dependent test.
  local calls, stopped, next_id = {}, {}, 100000
  local active = {}
  lsp.ready = function(buf) return active[buf] == true end
  vim.fn.jobstart = function(_, opts)
    next_id = next_id + 1
    calls[next_id] = opts
    return next_id
  end
  vim.fn.jobstop = function(id) stopped[id] = true; return 1 end
  local function start(buf)
    local before = next_id
    diagnostics.check(buf, false)
    assert(next_id == before + 1, "the mock compiler did not start")
    return next_id
  end
  local function finish(id, message)
    calls[id].on_stderr(id, {
      vim.json.encode({ severity = "error", message = message,
        span = { start = 0, ["end"] = 1, line = 1, column = 1 } }), "",
    })
    calls[id].on_exit(id, 1)
  end
  local function drain()
    local drained = false
    vim.schedule(function() drained = true end)
    assert(vim.wait(1000, function() return drained end, 10))
  end
  local mock_start = vim.fn.jobstart
  vim.fn.jobstart = function() return -1 end
  diagnostics.check(first, false)
  vim.fn.jobstart = mock_start
  assert(#fallback(first) == 0, "a failed compiler launch kept stale diagnostics")

  -- A delayed TextChanged for the same saved snapshot must not cancel a check
  -- just started by BufWritePost for that very snapshot.
  local saved = start(first)
  vim.api.nvim_exec_autocmds("TextChanged", { buffer = first })
  finish(saved, "saved snapshot")
  drain()
  assert(#fallback(first) == 1 and fallback(first)[1].message == "saved snapshot",
    "an old change notification cancelled a check for the current snapshot")

  local old = start(first)
  finish(old, "old result")
  local newer = start(first)
  finish(newer, "new result")
  drain()
  assert(#fallback(first) == 1 and fallback(first)[1].message == "new result",
    "an old scheduled result replaced the newer compiler result")

  local pending = start(first)
  finish(pending, "before attach")
  active[first] = true
  diagnostics.check(first, false)
  drain()
  assert(#fallback(first) == 0, "a scheduled compiler result survived a ready LSP")
  active[first] = false

  local edited = start(first)
  finish(edited, "before edit")
  vim.api.nvim_buf_set_lines(first, 0, 0, false, { "; changed after checking" })
  drain()
  assert(#fallback(first) == 0, "diagnostics for an older changedtick were published")
  vim.bo[first].modified = false
  local changed = start(first)
  vim.api.nvim_buf_set_lines(first, 0, 0, false, { "; another edit" })
  vim.api.nvim_exec_autocmds("TextChanged", { buffer = first })
  finish(changed, "cancelled by editing")
  drain()
  assert(stopped[changed] and #fallback(first) == 0, "editing did not cancel compiler work")
  vim.bo[first].modified = false

  local one, two = start(first), start(second)
  active[first] = true
  diagnostics.check(first, false)
  finish(one, "wrong buffer")
  finish(two, "second buffer")
  drain()
  assert(#fallback(first) == 0 and #fallback(second) == 1
      and fallback(second)[1].message == "second buffer",
    "the two buffers did not keep separate compiler generations")
  active[first] = false

  local gone = start(second)
  vim.api.nvim_buf_delete(second, { force = true })
  finish(gone, "after wipe")
  drain()
  assert(stopped[gone], "wiping a buffer did not invalidate its pending compiler result")

  local renamed = start(first)
  finish(renamed, "old path")
  vim.api.nvim_buf_set_name(first, project .. "/src/renamed.slp")
  drain()
  assert(#fallback(first) == 0, "diagnostics for the old filename were published")
  vim.api.nvim_buf_set_name(first, project .. "/src/main.slp")
  local wrong_type = start(first)
  finish(wrong_type, "old filetype")
  vim.bo[first].filetype = "text"
  drain()
  assert(#fallback(first) == 0, "diagnostics survived a filetype change")
  io.write("nvim-check: stale exits, edits, renames, filetypes and buffer cleanup cannot publish ... ok\n")
end
local ok, err = pcall(run)
vim.fn.jobstart, vim.fn.jobstop = original_start, original_stop
require("slopium.lsp").ready = original_ready
for _, client in ipairs(vim.lsp.get_clients()) do client:stop(true) end
vim.wait(1000, function() return #vim.lsp.get_clients() == 0 end, 20)
if not ok then
  io.stderr:write(tostring(err) .. "\n")
  vim.cmd("cquit 1")
end
vim.cmd("qa!")
