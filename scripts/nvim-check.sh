#!/usr/bin/env bash
set -euo pipefail

# The shipped Neovim plugin has logic now, and this runs it.
#
# `|)` closes every list a declaration left open (`D-151`), and Vim's built-in
# Lisp indenter counts `(` and `)` in Vim's own C source: it cannot be taught
# another closer, so a file holding one indents as if that declaration never
# ended. `editors/nvim/indent/slopium.lua` replaces it, and this checks that it
# does — in Neovim, over the bundled library, rather than by reading the Lua.
#
# `SLOPIUM_STRICT=1` turns a skip into a failure. A machine that quietly lacks a
# tool otherwise reports a green check that verified nothing.
skip() {
  echo "nvim-check: $1" >&2
  if [ -n "${SLOPIUM_STRICT:-}" ]; then
    echo "nvim-check: SLOPIUM_STRICT is set; a skipped check is a failed one" >&2
    exit 1
  fi
  exit 0
}

fail() {
  echo "nvim-check: $1" >&2
  exit 1
}

workspace_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
check_dir="$(mktemp -d)"
trap 'rm -rf "$check_dir"' EXIT

command -v nvim >/dev/null 2>&1 || skip "no nvim; skipping the editor plugin checks"

cat >"$check_dir/init.lua" <<LUA
vim.opt.packpath = { vim.env.VIMRUNTIME }
vim.opt.runtimepath = { "$workspace_dir/editors/nvim", vim.env.VIMRUNTIME }
vim.opt.swapfile = false
vim.cmd("filetype plugin indent on")
LUA

# Reindent the whole buffer and write it back beside the original.
cat >"$check_dir/reindent.lua" <<'LUA'
if vim.bo.filetype ~= "slopium" then
  io.stderr:write("filetype is `" .. vim.bo.filetype .. "` rather than `slopium`\n")
  vim.cmd("cq!")
end
if vim.bo.indentexpr == "" then
  io.stderr:write("no indentexpr: the built-in Lisp indenter is still in charge\n")
  vim.cmd("cq!")
end
vim.cmd("normal! gg=G")
vim.cmd("write! " .. vim.fn.expand("%:p") .. ".indented")
vim.cmd("qa!")
LUA

reindent() {
  nvim --headless -u "$check_dir/init.lua" -S "$check_dir/reindent.lua" "$1" \
    >/dev/null 2>"$check_dir/nvim.stderr" ||
    {
      cat "$check_dir/nvim.stderr" >&2
      fail "nvim exited non-zero on \`$1\`"
    }
}

# A declaration starts at the margin, and that is the property `|)` threatens:
# an indenter that does not know the closer leaves the depth open and pushes
# every following declaration to the right, one level per closer it missed.
sources=0
while IFS= read -r -d '' source; do
  name="$(basename "$source")"
  cp "$source" "$check_dir/$name"
  reindent "$check_dir/$name"
  # Only the margin is asserted over the whole library: an editor indents a
  # continuation line without measuring what a whole form would cost, so it may
  # differ from `fmt` there, and does on two lines of the tree.
  moved="$(
    awk 'NR == FNR { before[FNR] = $0; next }
         before[FNR] ~ /^[^ \t]/ && $0 ~ /^[ \t]/ { print FNR ": " before[FNR] }' \
      "$source" "$check_dir/$name.indented"
  )"
  if [ -n "$moved" ]; then
    echo "nvim-check: reindenting \`$source\` moved a declaration off the margin" >&2
    printf '%s\n' "$moved" >&2
    exit 1
  fi
  # Whatever it decided, it has to decide the same thing twice. The copy keeps
  # the name it had, because the filetype is read off the extension.
  mkdir -p "$check_dir/again"
  cp "$check_dir/$name.indented" "$check_dir/again/$name"
  reindent "$check_dir/again/$name"
  cmp --silent "$check_dir/$name.indented" "$check_dir/again/$name.indented" ||
    fail "indentation of \`$source\` is not idempotent"
  sources=$((sources + 1))
done < <(find "$workspace_dir/std" -name '*.slp' -print0 | sort -z)

echo "nvim-check: $sources bundled modules keep every declaration at the margin ... ok"

# The cases the indenter is written for, spelled out. Each line says what column
# it belongs in, so a wrong answer names itself.
cat >"$check_dir/cases.slp" <<'SLOPIUM'
(fn first ((value i64)) -> i64
  (match value
    (0 "none")
    (_ (if (> value 10)
         "many"
         "some"|)

(fn second ((text &String)) -> i64
  (let width (len text))
  (println-i64 $ + width 1)
  width)

(fn third () -> i64
  (fold entries
        start
        step))
SLOPIUM
cp "$check_dir/cases.slp" "$check_dir/cases.expected"
reindent "$check_dir/cases.slp"
diff -u "$check_dir/cases.expected" "$check_dir/cases.slp.indented" >/dev/null ||
  fail "the indenter disagrees with the layout on a case it is written for"
echo "nvim-check: the closer, a body and an aligned call indent as written ... ok"

# Trait declarations and concrete implementations are body forms too; treating
# them as calls aligns every required method under the trait's name instead.
cat >"$check_dir/traits.slp" <<'SLOPIUM'
(trait Value
  (fn value ((receiver &Self)) -> i64))

(impl Value i64
  (fn value ((receiver &Self)) -> i64
    (clone receiver)))

(fn read ((T : Value)) ((receiver &T)) -> i64
  (Value:value receiver))
SLOPIUM
cp "$check_dir/traits.slp" "$check_dir/traits.expected"
reindent "$check_dir/traits.slp"
diff -u "$check_dir/traits.expected" "$check_dir/traits.slp.indented" >/dev/null ||
  fail "trait/impl methods do not retain their body indentation"
cat >"$check_dir/trait-syntax.lua" <<'LUA'
local ok, err = pcall(function()
  vim.cmd("syntax on")
  for _, line in ipairs({ 1, 4 }) do
    local group = vim.fn.synIDattr(vim.fn.synID(line, 2, 1), "name")
    assert(group == "slopiumTypeKeyword", "trait/impl lost its syntax group: " .. group)
  end
end)
if not ok then
  io.stderr:write(tostring(err) .. "\n")
  vim.cmd("cquit 1")
end
vim.cmd("qa!")
LUA
timeout 30 nvim --headless -u "$check_dir/init.lua" -S "$check_dir/trait-syntax.lua" \
  "$check_dir/traits.slp" >"$check_dir/trait-syntax.stdout" 2>"$check_dir/trait-syntax.stderr" ||
  { cat "$check_dir/trait-syntax.stderr" >&2; fail "trait/impl syntax checks failed"; }
echo "nvim-check: trait/impl syntax and bounded-function indentation ... ok"

# `format` is syntax now, not a user binding or a callable function value.
printf '(format "{{{}}}" 42)\n' >"$check_dir/literal-format.slp"
cat >"$check_dir/literal-format.lua" <<'LUA'
local ok, err = pcall(function()
  vim.cmd("syntax on")
  local group = vim.fn.synIDattr(vim.fn.synID(1, 2, 1), "name")
  assert(group == "slopiumControl", "format lost its form group: " .. group)
  local found = false
  for _, item in ipairs(require("slopium.completion").items(0)) do
    if item.label == "format" then
      assert(item.kind == 15 and item.detail:find("Display", 1, true))
      found = true
    end
  end
  assert(found, "fallback completion lost the format snippet")
end)
if not ok then
  io.stderr:write(tostring(err) .. "\n")
  vim.cmd("cquit 1")
end
vim.cmd("qa!")
LUA
timeout 30 nvim --headless -u "$check_dir/init.lua" -S "$check_dir/literal-format.lua" \
  "$check_dir/literal-format.slp" >"$check_dir/literal-format.stdout" 2>"$check_dir/literal-format.stderr" ||
  { cat "$check_dir/literal-format.stderr" >&2; fail "literal format tooling checks failed"; }
echo "nvim-check: literal format syntax and fallback snippet ... ok"

# Completing a documented function has to reach the popup with what hover
# already shows: the full signature and the `;;` block above the declaration.
# Both roads there are held against one fixture — the reply a language server
# sends, and what the plugin's scanner answers when no server exists.
version="$(grep -m1 '^version = ' "$workspace_dir/Cargo.toml" | cut -d\" -f2)"
[ -n "$version" ] || fail "cannot read the workspace version for the fixture"

mkdir -p "$check_dir/completion/src"
cat >"$check_dir/completion/Slopium.toml" <<TOML
[package]
name = "popup"
version = "$version"
entry = "src/main.slp"
source = "src"
TOML
cat >"$check_dir/completion/src/main.slp" <<'SLOPIUM'
;; Doubles a value by adding it to itself.
(fn twice ((value i64)) -> i64 (+ value value))

(fn main () -> i32 0)
SLOPIUM

server="${SLOPIUM_LSP:-$workspace_dir/target/debug/slopium-lsp}"
if [ ! -x "$server" ]; then
  echo "nvim-check: building slopium-lsp for the completion checks"
  cargo build -q -p slopium-lsp --manifest-path "$workspace_dir/Cargo.toml"
fi

# Through a real client over stdio: the reply to `textDocument/completion`
# carries the typed parameters and, as markdown, the sentence written above
# the declaration.
cat >"$check_dir/server-completion.lua" <<'LUA'
-- A lua chunk that dies under `nvim -S` never leaves the editor: headless
-- Neovim reports the error and stays in its event loop, so the harness would
-- wait on a process that is no longer doing anything. Every run therefore
-- leaves through `qa!` or `cquit` on every path, and the invocation itself is
-- bounded by `timeout` in the shell.
local body = function()
  local project = vim.env.SLOPIUM_COMPLETION_PROJECT
  vim.g.slopium_lsp = vim.env.SLOPIUM_LSP_SERVER
  vim.cmd("edit " .. project .. "/src/main.slp")
  assert(vim.bo.filetype == "slopium", "filetype did not become `slopium`")
  local bufnr = vim.api.nvim_get_current_buf()

  local client_id = vim.lsp.start({
    name = "slopium-lsp",
    cmd = { vim.env.SLOPIUM_LSP_SERVER },
    root_dir = project,
  }, { bufnr = bufnr })
  assert(client_id, "the language server did not start")
  -- Readiness is the initialize handshake, not a notification: diagnostics
  -- say something about the document, and a server is ready to answer before
  -- it has anything to publish.
  if not vim.wait(30000, function()
    local client = vim.lsp.get_client_by_id(client_id)
    return client ~= nil and client.initialized
  end) then
    error("the language server never finished initializing")
  end

  local client = assert(vim.lsp.get_client_by_id(client_id))
  local response = client:request_sync("textDocument/completion", {
    textDocument = { uri = vim.uri_from_bufnr(bufnr) },
    position = { line = 2, character = 0 },
  }, 30000)
  assert(response ~= nil, "the completion request timed out")
  assert(response.err == nil, "completion failed: " .. tostring(response.err))

  local twice
  for _, item in ipairs(response.result.items) do
    if item.label == "twice" then
      twice = item
      break
    end
  end
  assert(twice, "the server did not offer `twice`")
  assert(
    twice.detail == "fn twice(i64) -> i64",
    "the server's detail was `" .. tostring(twice.detail) .. "`"
  )
  assert(
    type(twice.documentation) == "table" and twice.documentation.kind == "markdown",
    "the server sent no markdown documentation window"
  )
  for _, part in ipairs({ "Doubles a value by adding it to itself.", "fn twice(i64) -> i64" }) do
    assert(
      twice.documentation.value:find(part, 1, true),
      "the documentation window lost `" .. part .. "`:\n" .. twice.documentation.value
    )
  end
  io.write("nvim-check: the server's reply carries the block and the signature\n")
end

local ok, err = pcall(body)
if not ok then
  io.stderr:write(tostring(err) .. "\n")
  vim.cmd("cquit 1")
end
vim.cmd("qa!")
LUA

# No client anywhere: `Source:complete` falls back to the buffer scan, whose
# items say the same thing about the same declaration, and keep quiet about
# whatever the header they were read from did not spell out.
cat >"$check_dir/scanner-completion.lua" <<'LUA'
-- The same leaving rule as the server run: a failing chunk must still exit
-- the editor, or the harness waits on a process that has stopped working.
local body = function()
  local project = vim.env.SLOPIUM_COMPLETION_PROJECT
  vim.cmd("edit " .. project .. "/src/main.slp")
  local bufnr = vim.api.nvim_get_current_buf()
  assert(
    #vim.lsp.get_clients({ bufnr = bufnr }) == 0,
    "a language server is attached; the fallback cannot be checked like this"
  )

  local items = require("slopium.completion").items(bufnr)
  local found = {}
  for _, item in ipairs(items) do
    found[item.label] = item
  end
  local twice = assert(found.twice, "the scan did not offer `twice`")
  assert(
    twice.detail == "fn twice(i64) -> i64",
    "the scan read the signature as `" .. tostring(twice.detail) .. "`"
  )
  assert(
    type(twice.documentation) == "table" and twice.documentation.kind == "markdown",
    "the scan sent no markdown documentation window"
  )
  for _, part in ipairs({ "Doubles a value by adding it to itself.", "fn twice(i64) -> i64" }) do
    assert(
      twice.documentation.value:find(part, 1, true),
      "the fallback lost `" .. part .. "`:\n" .. twice.documentation.value
    )
  end
  assert(found.main, "the scan did not offer `main`")
  assert(found.main.detail == "fn main() -> i32", "zero parameters still read as a signature")
  assert(
    found.main.documentation == nil,
    "the scan wrote prose above a declaration that had none"
  )

  -- A header left hanging open says nothing rather than guessing: the name is
  -- still offered, wearing the phrase it always wore.
  local unfinished = vim.api.nvim_create_buf(false, true)
  vim.api.nvim_buf_set_lines(unfinished, 0, -1, false, {
    ";; Left open, so no type can be said for it.",
    "(fn hang ((x i64",
  })
  local hang
  for _, item in ipairs(require("slopium.completion").items(unfinished)) do
    if item.label == "hang" then
      hang = item
      break
    end
  end
  assert(hang, "the scan dropped a declaration it could not finish reading")
  assert(
    hang.detail == "function in this buffer",
    "an unreadable header was described as `" .. tostring(hang.detail) .. "`"
  )
  assert(
    hang.documentation == nil,
    "the scan documented something it could not read"
  )
  io.write("nvim-check: the scanner alone carries the block and the signature\n")
end

local ok, err = pcall(body)
if not ok then
  io.stderr:write(tostring(err) .. "\n")
  vim.cmd("cquit 1")
end
vim.cmd("qa!")
LUA

# Both runs are bounded: `timeout` turns any run that forgot to leave — or
# left something behind that keeps the editor alive — into a fast failure
# instead of a hung check.
SLOPIUM_LSP_SERVER="$server" SLOPIUM_COMPLETION_PROJECT="$check_dir/completion" \
  timeout 180 nvim --headless -u "$check_dir/init.lua" -S "$check_dir/server-completion.lua" \
  >/dev/null 2>"$check_dir/nvim.server.stderr" ||
  {
    cat "$check_dir/nvim.server.stderr" >&2
    fail "the language-server completion check failed"
  }
echo "nvim-check: the server's popup completes with the block and the signature ... ok"

# The popup has to respect the form it is opened inside. In a `take` form the
# module is already written, so the menu offers that module's exports without
# qualification and replaces only the typed word. This is the shape a real
# client receives, including the text edit that keeps the labels short.
mkdir -p "$check_dir/context/src"
cat > "$check_dir/context/Slopium.toml" <<TOML
[package]
name = "context"
version = "$version"
entry = "src/main.slp"
source = "src"

[dependencies]
std = { toolchain = true }
TOML
cat > "$check_dir/context/src/main.slp" <<'SLOPIUM'
(take std:io prin)

(fn main () -> i32 0)
SLOPIUM

cat > "$check_dir/context-completion.lua" <<'LUA'
local body = function()
  local project = vim.env.SLOPIUM_COMPLETION_PROJECT
  vim.g.slopium_lsp = vim.env.SLOPIUM_LSP_SERVER
  vim.cmd("edit " .. project .. "/src/main.slp")
  local bufnr = vim.api.nvim_get_current_buf()
  if not vim.wait(30000, function()
    local clients = vim.lsp.get_clients({ bufnr = bufnr, name = "slopium-lsp" })
    return #clients > 0 and clients[1].initialized
  end) then
    error("the language server never finished initializing")
  end
  local client = vim.lsp.get_clients({ bufnr = bufnr, name = "slopium-lsp" })[1]
  local response = client:request_sync("textDocument/completion", {
    textDocument = { uri = vim.uri_from_bufnr(bufnr) },
    position = { line = 0, character = 17 },
  }, 30000)
  assert(response ~= nil, "the completion request timed out")
  assert(response.err == nil, "completion failed: " .. tostring(response.err))
  local found = false
  for _, item in ipairs(response.result.items) do
    assert(not item.label:find(":", 1, true),
      "take completion kept a namespace qualifier: " .. item.label)
    assert(item.label ~= "fn" and item.label ~= "let",
      "take completion offered a keyword: " .. item.label)
    if item.label == "println" then
      found = true
      assert(item.textEdit and item.textEdit.newText == "println",
        "the text edit did not insert the unqualified name")
      assert(item.textEdit.range.start.character == 13
        and item.textEdit.range["end"].character == 17,
        "the text edit did not replace only the typed word")
    end
  end
  assert(found, "the server did not offer `println` from `std:io`")
  io.write("nvim-check: take completion offers only the named module's exports\n")
end

local ok, err = pcall(body)
if not ok then
  io.stderr:write(tostring(err) .. "\n")
  vim.cmd("cquit 1")
end
vim.cmd("qa!")
LUA

SLOPIUM_LSP_SERVER="$server" SLOPIUM_COMPLETION_PROJECT="$check_dir/context" \
  timeout 180 nvim --headless -u "$check_dir/init.lua" -S "$check_dir/context-completion.lua" \
  >"$check_dir/nvim.context.stdout" 2>"$check_dir/nvim.context.stderr" || {
    cat "$check_dir/nvim.context.stdout" "$check_dir/nvim.context.stderr" >&2
    fail "the language server take-context completion check failed"
  }
cat "$check_dir/nvim.context.stdout"

SLOPIUM_COMPLETION_PROJECT="$check_dir/completion" \
  timeout 180 nvim --headless -u "$check_dir/init.lua" -S "$check_dir/scanner-completion.lua" \
  >/dev/null 2>"$check_dir/nvim.scanner.stderr" || {
    cat "$check_dir/nvim.scanner.stderr" >&2
    fail "the scanner-only completion check failed"
  }

# Symbolic update forms must highlight as assignments, not generic calls.
cat >"$check_dir/numeric-updates.lua" <<'LUA'
local ok, err = pcall(function()
  vim.cmd("syntax on")
  vim.cmd("new updates.slp")
  vim.bo.filetype = "slopium"
  local forms = { "+=", "-=", "*=", "/=", "%=", "++", "--" }
  local lines = {}
  for _, form in ipairs(forms) do
    table.insert(lines, "(" .. form .. " count" .. (form:sub(-1) == "=" and " 1)" or ")"))
  end
  vim.api.nvim_buf_set_lines(0, 0, -1, false, lines)
  local items = require("slopium.completion").items(0)
  local labels = {}
  for _, item in ipairs(items) do labels[item.label] = true end
  for row, form in ipairs(forms) do
    local name = vim.fn.synIDattr(vim.fn.synID(row, 2, 1), "name")
    assert(name == "slopiumAssignmentKeyword", form .. " highlighted as " .. name)
    assert(labels[form], "missing completion for " .. form)
  end
  vim.api.nvim_buf_set_lines(0, 0, -1, false, {
    "(fn main () -> i32", "(let mut n 0)", "(+= n", "(+ 1 2))", "(++ n)", "0)",
  })
  vim.cmd("normal! gg=G")
  local expected = {
    "(fn main () -> i32", "  (let mut n 0)", "  (+= n", "    (+ 1 2))", "  (++ n)", "  0)",
  }
  assert(vim.deep_equal(vim.api.nvim_buf_get_lines(0, 0, -1, false), expected),
    "numeric update indentation differs from assignment indentation: " ..
    vim.inspect(vim.api.nvim_buf_get_lines(0, 0, -1, false)))
end)
if not ok then
  io.stderr:write(tostring(err) .. "\n")
  vim.cmd("cquit 1")
end
vim.cmd("qa!")
LUA
timeout 30 nvim --headless -u "$check_dir/init.lua" -S "$check_dir/numeric-updates.lua" \
  > /dev/null 2>"$check_dir/numeric-updates.stderr" || {
    cat "$check_dir/numeric-updates.stderr" >&2
    fail "numeric update syntax/completion failed"
  }
echo "nvim-check: numeric update forms highlight and complete ... ok"

# The compiler fallback must follow a server that disappears or returns. Real
# clients cover lifecycle events; controlled exits cover stale-result races.
SLOPIUM_LSP_SERVER="$server" SLOPIUM_COMPLETION_PROJECT="$check_dir/completion" \
  timeout 90 nvim --headless -u "$check_dir/init.lua" \
  -S "$workspace_dir/scripts/nvim-diagnostics-check.lua" \
  >"$check_dir/diagnostics.stdout" 2>"$check_dir/diagnostics.stderr" || {
    cat "$check_dir/diagnostics.stdout" "$check_dir/diagnostics.stderr" >&2
    fail "the diagnostic fallback lifecycle check failed"
  }
cat "$check_dir/diagnostics.stdout"

cargo build -q -p slopic -p slopium --manifest-path "$workspace_dir/Cargo.toml"
SLOPIUM_EDITOR_FIXTURE="$check_dir/editor-context" \
SLOPIUM_EDITOR_COMPILER="$workspace_dir/target/debug/slopic" \
SLOPIUM_EDITOR_MANAGER="$workspace_dir/target/debug/slopium" \
SLOPIUM_EDITOR_SERVER="$server" \
  timeout 120 nvim --headless -i NONE -n -u "$check_dir/init.lua" \
  -S "$workspace_dir/scripts/nvim-editor-context-check.lua" \
  >"$check_dir/editor-context.stdout" 2>"$check_dir/editor-context.stderr" || {
    cat "$check_dir/editor-context.stdout" "$check_dir/editor-context.stderr" >&2
    fail "the editor project-context check failed"
  }
cat "$check_dir/editor-context.stdout"

mkdir -p "$check_dir/navigation/src/httplop"
cat >"$check_dir/navigation/Slopium.toml" <<'TOML'
[package]
name = "module-navigation"
version = "0.1.0"
source = "src"
entry = "src/main.slp"
TOML
cat >"$check_dir/navigation/src/main.slp" <<'SLOPIUM'
(take httplop:lib (value :as amount))
(fn main () -> i32 0)
SLOPIUM
cat >"$check_dir/navigation/src/httplop/lib.slp" <<'SLOPIUM'
(export value)
(fn value () -> i64 1)
SLOPIUM
SLOPIUM_NAVIGATION_PROJECT="$check_dir/navigation" SLOPIUM_LSP_SERVER="$server" \
  timeout 180 nvim --headless -i NONE -n -u "$check_dir/init.lua" \
  -S "$workspace_dir/scripts/nvim-module-navigation-check.lua" \
  >"$check_dir/navigation.stdout" 2>"$check_dir/navigation.stderr" || {
    cat "$check_dir/navigation.stdout" "$check_dir/navigation.stderr" >&2
    fail "the module navigation keyboard/mouse check failed"
  }
cat "$check_dir/navigation.stdout"

echo "nvim-check: all editor plugin checks passed"
