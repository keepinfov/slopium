local original_start = vim.fn.jobstart
local ok, err = pcall(function()
  local root = assert(vim.env.SLOPIUM_EDITOR_FIXTURE)
  local compiler = assert(vim.env.SLOPIUM_EDITOR_COMPILER)
  local manager = assert(vim.env.SLOPIUM_EDITOR_MANAGER)
  local server = assert(vim.env.SLOPIUM_EDITOR_SERVER)
  local function write(path, lines)
    vim.fn.mkdir(vim.fs.dirname(path), "p")
    vim.fn.writefile(lines, path)
  end
  vim.diagnostic.config({ virtual_text = false })
  local foreign = vim.api.nvim_create_namespace("editor-context-other-language")
  vim.diagnostic.config({ virtual_text = false }, foreign)
  require("slopium").setup({ compiler = compiler, manager = manager, lsp = server })
  local lsp = require("slopium.lsp")
  local executable = lsp.executable
  lsp.executable = function() return nil end
  local diagnostics = require("slopium.diagnostics")
  local namespace = vim.api.nvim_create_namespace("slopium")
  local last, exited, commands = nil, {}, {}
  vim.fn.jobstart = function(command, opts)
    local on_exit = opts.on_exit
    local id
    opts.on_exit = function(...)
      if on_exit then on_exit(...) end
      vim.schedule(function() exited[id] = true end)
    end
    id = original_start(command, opts)
    last, commands[id] = id, command
    return id
  end
  local function check(path)
    vim.cmd("edit " .. vim.fn.fnameescape(path))
    vim.bo.filetype = "slopium"
    vim.wait(100, function() return false end, 10)
    diagnostics.check(0, true)
    local id = last
    assert(id and id > 0)
    assert(vim.wait(10000, function() return exited[id] end, 20), "saved-file check timed out")
    return vim.diagnostic.get(0, { namespace = namespace }), commands[id]
  end
  local project = root .. "/project"
  local manifest = {
    "[package]", 'name="editor-context"', 'version="0.1.0"', 'source="src"',
    'entry="src/main.slp"', "[dependencies]", "std={toolchain=true}",
  }
  write(project .. "/Slopium.toml", manifest)
  write(project .. "/src/main.slp", { "(fn main () -> i32 0)" })
  local helper = project .. "/src/helper.slp"
  write(helper, { "(fn answer () -> i64 42)" })
  local found, command = check(helper)
  assert(#found == 0, "project helper acquired an entry-point error")
  assert(command[1] == manager and vim.tbl_contains(command, "--read-only"))
  assert(vim.fn.filereadable(project .. "/Slopium.lock") == 0, "editor check wrote a lockfile")

  write(helper, { '(fn answer () -> i64 (do "é" true))' })
  vim.cmd("edit!")
  found = check(helper)
  assert(#found > 0, "project-aware fallback hid a real type error")
  assert(found[1].source == "slopic")
  assert(vim.diagnostic.config(nil, namespace).virtual_text == true)
  local marks = vim.api.nvim_buf_get_extmarks(0, namespace, 0, -1, { details = true })
  -- Diagnostic decorations may live in a separate display namespace.
  if #marks == 0 then marks = vim.api.nvim_buf_get_extmarks(0, -1, 0, -1, { details = true }) end
  assert(vim.iter(marks):any(function(mark) return mark[4].virt_text ~= nil end), "fallback diagnostics have no line text")

  local loose = root .. "/loose/show.slp"
  write(loose, { "(take std:io println)", '(fn show () -> unit (println &"ok"))' })
  found, command = check(loose)
  assert(#found == 0, "standalone std module acquired false errors")
  assert(command[1] == compiler and vim.tbl_contains(command, "--library"))

  write(helper, { "(fn answer () -> i64 42)" })
  write(project .. "/src/main.slp", { "(fn main () -> i32 true)" })
  found = check(helper)
  assert(#found == 0, "a different source file's diagnostics were assigned to this buffer")
  write(project .. "/src/main.slp", { "(fn main () -> i32 0)" })
  local notifications = {}
  local notify = vim.notify
  vim.notify = function(message) notifications[#notifications + 1] = message end
  local broken_manifest = vim.deepcopy(manifest)
  broken_manifest[#broken_manifest + 1] = 'missing={path="does-not-exist"}'
  write(project .. "/Slopium.toml", broken_manifest)
  found = check(helper)
  vim.notify = notify
  assert(#found == 0)
  assert(vim.iter(notifications):any(function(message) return message:find("does-not-exist", 1, true) end), "workspace failure was hidden")
  assert(vim.fn.filereadable(project .. "/Slopium.lock") == 0)

  lsp.executable = executable
  vim.cmd("edit " .. vim.fn.fnameescape(loose))
  assert(lsp.attach(0))
  assert(vim.wait(15000, function() return lsp.ready(0) end, 20))
  local client = vim.lsp.get_clients({ bufnr = 0, name = "slopium-lsp" })[1]
  local ns = vim.lsp.diagnostic.get_namespace(client.id, false)
  assert(vim.diagnostic.config(nil, ns).virtual_text == true)
  local reply = client:request_sync("textDocument/definition", {
    textDocument = { uri = vim.uri_from_bufnr(0) }, position = { line = 1, character = 25 },
  }, 10000, 0)
  assert(reply and not reply.err and reply.result and reply.result.uri, "std navigation is absent")
  assert(vim.fn.filereadable(vim.uri_to_fname(reply.result.uri)) == 1, "std navigation target is not readable")
  assert(reply.result.range.start.line > 0)
  require("slopium").setup({ compiler = compiler, manager = manager, lsp = server,
    diagnostics = { virtual_text = false } })
  assert(vim.diagnostic.config(nil, ns).virtual_text == false, "Slopium UI opt-out was ignored")
  assert(vim.diagnostic.config().virtual_text == false, "global diagnostic policy changed")
  assert(vim.diagnostic.config(nil, foreign).virtual_text == false, "another language's UI changed")
  for _, current in ipairs(vim.lsp.get_clients()) do current:stop(true) end
  io.stdout:write("nvim-check: project/standalone/offline fallback, readable std and isolated diagnostic text ... ok\n")
end)
vim.fn.jobstart = original_start
if not ok then
  io.stderr:write(tostring(err) .. "\n")
  vim.cmd("cquit 1")
end
vim.cmd("qa!")
