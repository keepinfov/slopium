local M = {}

local namespace = vim.api.nvim_create_namespace("slopium")
local checks = {}
local group = vim.api.nvim_create_augroup("slopium_diagnostics", { clear = false })
local options = {}

local function plugin_repo()
  local source = debug.getinfo(1, "S").source:sub(2)
  local directory = vim.fs.dirname(source)
  for _ = 1, 4 do
    directory = vim.fs.dirname(directory)
  end
  return directory
end

local function compiler()
  if options.compiler and options.compiler ~= "" then
    return vim.fn.expand(options.compiler)
  end
  if vim.g.slopium_compiler and vim.g.slopium_compiler ~= "" then
    return vim.fn.expand(vim.g.slopium_compiler)
  end
  local executable = vim.fn.exepath("slopic")
  if executable ~= "" then
    return executable
  end
  for _, profile in ipairs({ "debug", "release" }) do
    local candidate = plugin_repo() .. "/target/" .. profile .. "/slopic"
    if vim.fn.executable(candidate) == 1 then
      return candidate
    end
  end
  return nil
end

local function manager(executable)
  for _, candidate in ipairs({ options.manager or "", vim.g.slopium_manager or "",
      vim.fs.dirname(executable) .. "/slopium", vim.fn.exepath("slopium"),
      plugin_repo() .. "/target/debug/slopium", plugin_repo() .. "/target/release/slopium" }) do
    candidate = vim.fn.expand(candidate)
    if candidate ~= "" and vim.fn.executable(candidate) == 1 then return candidate end
  end
end

local function same_file(left, right)
  return (vim.uv.fs_realpath(left) or vim.fs.normalize(left))
    == (vim.uv.fs_realpath(right) or vim.fs.normalize(right))
end

local function source_position(bufnr, offset)
  local lines = vim.api.nvim_buf_get_lines(bufnr, 0, -1, false)
  local newline = vim.bo[bufnr].fileformat == "dos" and 2 or 1
  local start = 0
  for row, text in ipairs(lines) do
    if offset <= start + #text then return row - 1, math.max(offset - start, 0) end
    start = start + #text + newline
  end
  return math.max(#lines - 1, 0), #(lines[#lines] or "")
end

local function parse(lines, bufnr, path)
  local diagnostics = {}
  for _, line in ipairs(lines) do
    if line ~= "" then
      local ok, value = pcall(vim.json.decode, line)
      if ok and value and value.span
          and (not value.file or same_file(value.file, path)) then
        local message = value.message
        if type(value.code) == "string" then
          message = "[" .. value.code .. "] " .. message
        end
        if type(value.help) == "string" then
          message = message .. "\nhelp: " .. value.help
        end
        for _, label in ipairs(value.labels or {}) do
          if type(label.message) == "string" then
            message = message .. "\nlabel: " .. label.message
          end
        end
        for _, note in ipairs(value.notes or {}) do
          message = message .. "\nnote: " .. tostring(note)
        end
        for _, suggestion in ipairs(value.suggestions or {}) do
          if type(suggestion.message) == "string" and type(suggestion.replacement) == "string" then
            message = message
              .. "\nsuggestion: "
              .. suggestion.message
              .. ": `"
              .. suggestion.replacement
              .. "`"
          end
        end
        local row, column = source_position(bufnr, value.span.start or 0)
        local end_row, end_column = source_position(bufnr, value.span["end"] or (value.span.start or 0) + 1)
        table.insert(diagnostics, {
          lnum = row,
          col = column,
          end_lnum = end_row,
          end_col = end_column,
          severity = value.severity == "warning"
              and vim.diagnostic.severity.WARN
            or vim.diagnostic.severity.ERROR,
          source = "slopic",
          message = message,
        })
      end
    end
  end
  return diagnostics
end

local function buffer_number(bufnr)
  return bufnr and bufnr ~= 0 and bufnr or vim.api.nvim_get_current_buf()
end

function M.clear(bufnr)
  bufnr = buffer_number(bufnr)
  local previous = checks[bufnr]
  -- Invalidate before stopping: an exit callback may already be queued.
  checks[bufnr] = nil
  if previous and previous.job then
    vim.fn.jobstop(previous.job)
  end
  if vim.api.nvim_buf_is_valid(bufnr) then
    vim.diagnostic.reset(namespace, bufnr)
  end
end

function M.check(bufnr, notify_missing)
  bufnr = buffer_number(bufnr)
  if not vim.api.nvim_buf_is_valid(bufnr) or not vim.api.nvim_buf_is_loaded(bufnr)
      or vim.bo[bufnr].filetype ~= "slopium" then
    return
  end
  M.clear(bufnr)
  if require("slopium.lsp").ready(bufnr) then
    return
  end
  local path = vim.api.nvim_buf_get_name(bufnr)
  if path == "" or vim.bo[bufnr].modified or vim.fn.filereadable(path) ~= 1 then
    return
  end
  local executable = compiler()
  if not executable then
    if notify_missing then
      vim.notify(
        "slopic not found: enter `nix shell .`, build the repository, or set vim.g.slopium_compiler",
        vim.log.levels.WARN
      )
    end
    return
  end

  local manifest = vim.fs.find("Slopium.toml", { path = vim.fs.dirname(path), upward = true })[1]
  local command
  if manifest then
    local project_manager = manager(executable)
    if not project_manager then
      vim.notify("Slopium project diagnostics need slopium; set vim.g.slopium_manager", vim.log.levels.WARN)
      return
    end
    command = { project_manager, "--manifest-path", manifest, "check", "--read-only", "--diagnostic-format", "json" }
  else
    -- With no package entry to validate this is an editor module, not a build.
    command = { executable, path, "--library", "--emit", "check", "--diagnostic-format", "json" }
  end
  local current = { tick = vim.api.nvim_buf_get_changedtick(bufnr), path = path }
  checks[bufnr] = current
  local stderr = {}
  current.job = vim.fn.jobstart(command, {
    env = { SLOPIC = executable },
    stderr_buffered = true,
    on_stderr = function(_, data)
      vim.list_extend(stderr, data or {})
    end,
    on_exit = function(_, status)
      if checks[bufnr] ~= current then
        return
      end
      current.job = nil
      vim.schedule(function()
        if checks[bufnr] ~= current then
          return
        end
        if not vim.api.nvim_buf_is_valid(bufnr) or not vim.api.nvim_buf_is_loaded(bufnr)
            or vim.bo[bufnr].filetype ~= "slopium" or vim.bo[bufnr].modified
            or vim.api.nvim_buf_get_changedtick(bufnr) ~= current.tick
            or vim.api.nvim_buf_get_name(bufnr) ~= current.path
            or require("slopium.lsp").ready(bufnr) then
          M.clear(bufnr)
          return
        end
        local found = parse(stderr, bufnr, path)
        vim.diagnostic.set(namespace, bufnr, found, {})
        local has_diagnostic = false
        for _, line in ipairs(stderr) do
          local ok, value = pcall(vim.json.decode, line)
          if ok and type(value) == "table" and value.span then has_diagnostic = true end
        end
        if status ~= 0 and not has_diagnostic then
          local message = table.concat(stderr, "\n"):gsub("%s+$", "")
          if message ~= "" and vim.b[bufnr].slopium_context_error ~= message then
            vim.b[bufnr].slopium_context_error = message
            vim.notify("Slopium project check failed: " .. message, vim.log.levels.WARN)
          end
        else
          vim.b[bufnr].slopium_context_error = nil
        end
      end)
    end,
  })
  if current.job <= 0 then
    checks[bufnr] = nil
  end
end

function M.attach(bufnr)
  bufnr = buffer_number(bufnr)
  if not vim.b[bufnr].slopium_diagnostics_attached then
    vim.b[bufnr].slopium_diagnostics_attached = true
    vim.api.nvim_buf_create_user_command(bufnr, "SlopiumCheck", function()
      M.check(bufnr, true)
    end, { desc = "Refresh Slopium diagnostics, using slopic when no server is ready" })
    vim.api.nvim_create_autocmd("BufWritePost", {
      group = group,
      buffer = bufnr,
      callback = function()
        M.check(bufnr, false)
      end,
      desc = "Refresh Slopium diagnostics",
    })
    vim.api.nvim_create_autocmd({ "LspAttach", "LspDetach" }, {
      group = group,
      buffer = bufnr,
      callback = function()
        -- LspDetach fires before the departing client leaves the buffer list.
        vim.schedule(function()
          M.check(bufnr, false)
        end)
      end,
      desc = "Hand Slopium diagnostics between the server and compiler",
    })
    vim.api.nvim_create_autocmd({ "TextChanged", "TextChangedI" }, {
      group = group,
      buffer = bufnr,
      callback = function()
        local current = checks[bufnr]
        if current and vim.api.nvim_buf_get_changedtick(bufnr) ~= current.tick then
          M.clear(bufnr)
        end
      end,
      desc = "Discard Slopium diagnostics for an older saved buffer",
    })
    vim.api.nvim_create_autocmd({ "BufUnload", "BufWipeout", "BufFilePost" }, {
      group = group,
      buffer = bufnr,
      callback = function()
        M.clear(bufnr)
      end,
      desc = "Retire Slopium compiler work for a closed or renamed buffer",
    })
    vim.api.nvim_create_autocmd("FileType", {
      group = group,
      buffer = bufnr,
      callback = function()
        if vim.bo[bufnr].filetype ~= "slopium" then
          M.clear(bufnr)
        end
      end,
      desc = "Retire compiler diagnostics when a buffer stops being Slopium",
    })
  end
  vim.schedule(function()
    M.check(bufnr, false)
  end)
end

function M.setup(opts)
  options = opts or {}
  require("slopium.presentation").configure(namespace)
end

return M
