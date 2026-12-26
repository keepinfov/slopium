local M = {}
local options = {}
local managed = {}

function M.setup(opts)
  options = vim.deepcopy(opts.diagnostics or {})
  for namespace in pairs(managed) do M.configure(namespace) end
end

function M.configure(namespace)
  managed[namespace] = true
  -- Never change global presentation or another language's namespace.
  vim.diagnostic.config(vim.tbl_deep_extend("force", {
    virtual_text = true,
    underline = true,
    signs = true,
    severity_sort = true,
  }, options), namespace)
end

return M
