# slopium.nvim

Локальная Neovim-поддержка языка:

- filetype `slopium` для `*.slp`;
- раздельная подсветка форм, функций, типов, параметров, bindings, полей и
  enum constructors;
- собственный `indentexpr` вместо встроенного Lisp-отступа: тот считает `(` и
  `)` в сишных исходниках самого Vim и научить его закрывающему `|)` нельзя
  (`D-151`), поэтому отступ считает `lua/slopium/indent.lua` — по тем же
  `lispwords`, которые задаёт `ftplugin`;
- snippets, builtins, функции, параметры и bindings текущего buffer для
  `nvim-cmp`; при подключённом `slopium-lsp` собственный источник отдаёт
  только snippets — остальное приходит от сервера;
- `omnifunc` fallback без `nvim-cmp`;
- semantic tokens, контекстное completion (форма, namespace, префикс и локальная
  область), hover, definition, references и rename
  через `slopium-lsp`;
- асинхронные project-aware diagnostics после сохранения, если LSP недоступен;
- buffer-команда `:SlopiumCheck` доступна независимо от наличия LSP. При
  готовом сервере используются его diagnostics; без него проверяется
  сохранённый файл в контексте проекта либо как standalone-модуль.

Установка из корня репозитория:

```sh
./scripts/install-nvim.sh
```

Для обычного Neovim скрипт создаёт симлинку в
`$XDG_DATA_HOME/nvim/site/pack/slopium/start/slopium.nvim` (либо в
`~/.local/share/...`). Если найден lazy.nvim, он также создаёт маленькую
spec-симлинку `lua/plugins/slopium.lua`: это нужно конфигурациям, которые
отключают native packages. Существующие Lua-файлы и lockfile не меняются.

Плагин ищет `slopium-lsp` рядом с `slopic`, в `PATH`, затем в локальных
`target/debug` и `target/release`. Если сервер не найден, остаются regexp
подсветка, CMP/omnifunc и project-aware проверка сохранённых файлов. Явные
пути:

```lua
vim.g.slopium_compiler = "/path/to/slopic"
vim.g.slopium_lsp = "/path/to/slopium-lsp"
```

Удаление:

```sh
./scripts/uninstall-nvim.sh
```

При отключении или неудачном запуске LSP проверка сохранённых файлов
возобновляется автоматически. При повторном подключении готового сервера
проверки `slopic` останавливаются, а их diagnostics очищаются: два источника
не спорят за один buffer. Изменённый, переименованный или закрытый buffer
не получает запоздавший результат проверки старой версии. Fallback не
проверяет несохранённые изменения — для этого нужен LSP.

Static `trait` and `impl` forms use declaration highlighting and body
indentation. Snippets include both forms. LSP completes qualified methods,
including trait aliases, and tracks separate qualifier/member ranges for
navigation and rename. The fallback scanner does not replace semantic
resolution of implementations across modules.

`std:fmt`/`core:fmt` names (`Display`, `write`, `render`) are library exports,
not new keywords. Import them with `take`; the LSP resolves their bundled
module definitions and the existing trait syntax handles implementations.
Generic `std:io:print`/`println` function values need a concrete expected `Fn`
type when the surrounding expression cannot infer one. The fallback keyword
scanner does not invent a separate formatting syntax or implicit borrow.

`format` is an implemented literal-template form, offered as a syntax snippet
and highlighted as control syntax. It remains forbidden as a user declaration
name. Ordinary function calls still borrow explicitly. LSP package-context
indexing keeps local navigation inside format arguments and hides generated
helpers; no editor configuration change is needed for the protocol itself.

`OwnedFd` is likewise a `std:io` library type, not a keyword or a snippet.
Importing it with `take` gives the LSP a real bundled definition and completion;
its private descriptor hooks are not offered as public imports. Constructors,
record patterns, cloning and invalid C boundaries receive compiler diagnostics
on their source ranges. Public acquisition and I/O operations remain separate.

## Project diagnostics and line text

Saved project diagnostics use `slopium check --read-only --diagnostic-format json`:
no network fetch or lockfile rewrite is allowed. Set `vim.g.slopium_manager` or
`setup({ manager = "/path/to/slopium" })` to select the matching manager. A file
outside a manifest is checked as an editor module with bundled std, not as a
new executable. The actual executable entry of a package is still validated.
Resolution errors are reported as context errors rather than unknown imports.

Package features use the same offline workspace activation as the manager.
LSP analysis and saved `check --read-only` diagnostics reuse root feature requests
recorded by the latest build/check/test/tree selection in `Slopium.lock`.
Inactive module subtrees are excluded before their files are read or indexed;
they do not appear in completions or navigation. Opening an excluded source does
not fall back to standalone semantic diagnostics or reactivate that component.
Changing root selection means
running the manager with the intended feature flags and saving/reopening the
source; the editor does not fetch dependencies or rewrite the lock.

Virtual diagnostic text, signs and underlining are configured only for Slopium
namespaces. `setup({ diagnostics = { virtual_text = false } })` opts out and
updates existing Slopium clients too. Other languages and global preferences are
not changed. This is diagnostic presentation, not semantic inlay hints.

Bundled definitions open real checksum-keyed read-only source files from the
package store, with ranges computed from their text. No private editor config
is rewritten. Fallback remains saved-file-only and keeps the existing cancellation
and ready-server handoff behavior.


Module paths inside `take` support definition navigation too: `std:io:wait` or
`httplop:lib` opens the actual module source at its beginning, while an imported
symbol opens its declaration. Namespace separators belong to the same module
reference. This works in unfinished forms through the existing offline package
context, without generated ctags files, dependency downloads or lock writes.
Unknown modules and unavailable context do not guess a file named `lib.slp`.
The server supplies locations; existing Neovim definition/tag navigation and
keyboard/mouse mappings remain unchanged.
