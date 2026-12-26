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
- semantic tokens, scoped completion, hover, definition, references и rename
  через `slopium-lsp`;
- асинхронные diagnostics через `slopic` после сохранения, если LSP недоступен;
- buffer-команда `:SlopiumCheck` доступна независимо от наличия LSP. При
  готовом сервере используются его diagnostics; без него проверяется
  сохранённый файл через `slopic`.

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
подсветка, CMP/omnifunc и проверка сохранённого файла через `slopic`. Явные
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
