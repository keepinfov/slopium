# Slopium

Slopium (`Sl`) — небольшой статически типизированный язык с
S-expression-синтаксисом, ownership и нативной ahead-of-time компиляцией.
LLVM, виртуальная машина и интерпретатор не нужны.

Проект состоит из трёх программ:

- `slopic` — AOT-компилятор файла или полного source tree, аналог `rustc`;
- `slopium` — менеджер проектов, профилей, кэша и тестов, аналог Cargo.
- `slopium-lsp` — лёгкий language server поверх API компилятора.

Поддерживаемые платформы: `x86_64-unknown-linux-gnu`,
`aarch64-unknown-linux-gnu` и `x86_64-unknown-none` — bare metal, без libc:
программа сама себя стартует и сама поставляет четыре хука рантайма.
Компилятор сам генерирует assembly для выбранной архитектуры, после чего
вызывает `cc` только как assembler и linker.

## Где что лежит

- [CHANGELOG.md](CHANGELOG.md) — что изменилось в каждом релизе;
- [CONTRIBUTING.md](CONTRIBUTING.md) — путь от клона до pull request;
- [AGENTS.md](AGENTS.md) — контракт репозитория: ветки, коммиты, релизы и то,
  что обязано меняться вместе;
- [docs/](docs) — архитектура компилятора, язык, диагностика, упаковка и модель
  безопасности;
- [docs/decisions.md](docs/decisions.md) — журнал решений: почему всё устроено
  именно так, запись за записью.

## Самый быстрый запуск на NixOS/Nix

Ничего устанавливать глобально не требуется.

```sh
nix shell .
slopium --version
slopic --version
```

`nix shell .` собирает toolchain и открывает shell, в котором доступны
`slopium`, `slopic` и подходящий Nix `cc`.

Создание и запуск проекта:

```sh
nix shell .
slopium new hello
cd hello
slopium run
slopium test
```

Другие flake-интерфейсы:

```sh
nix run .#slopium -- --help
nix run .#slopic -- --info
nix develop
nix flake check
```

`nix develop` предназначен для разработки самого компилятора и включает
Rust/Cargo, rustfmt, Clippy, GCC, binutils, GDB, aarch64 cross-toolchain и
`qemu-aarch64`. Два последних нужны, чтобы собирать и запускать код второго
backend на x86-64-хосте.

## Локальный slim-контейнер

Для сборки приложений без установленного Rust есть Dockerfile для
`linux/amd64`. Он собирает `slopic` и `slopium` внутри Debian trixie и оставляет
в итоговом образе GCC, binutils, glibc development files, Git, curl и CA
certificates. Rust/Cargo, LSP и отладочные инструменты в slim не входят.

```sh
docker build --platform linux/amd64 -f containers/Dockerfile.slim \
  -t slopium:local-slim .
docker run --rm slopium:local-slim slopium --version
docker run --rm -v "$PWD:/work" -w /work slopium:local-slim slopium build
```

Последняя команда пишет в смонтированный проект с правами пользователя
контейнера, по умолчанию root. Для сборки от своего UID/GID нужны доступный для
записи `HOME` и каталог `SLOPIUM_HOME`; пример приведён в
[`containers/README.md`](containers/README.md). Этот образ — сборщик приложений,
а не минимальный runtime для готового сервиса. Проверенный `main` можно вручную
опубликовать через Actions как `ghcr.io/keepinfov/slopium:edge-slim-trixie`
(короткий alias — `edge-slim`) и отдельный тег с полным SHA, вариантом,
дистрибутивом и архитектурой. `main-slim` остаётся устаревающим совместимым alias.
Это preview, не релиз: теги с версией, `latest` и стабильный `slim` для него не
создаются. Если package не публичный, для pull нужен доступ к GHCR. ARM64 требует
отдельной проверки на нативном ARM64-хосте.
Сборку образа и проверки приложений без сети, от непривилегированного UID,
запускает `scripts/container-check.sh`; готовый локальный образ можно передать
через `--image slopium:local-slim`. Этот gate дополняет `scripts/verify.sh`,
а не заменяет его.

Полный SDK собирается отдельно и не увеличивает slim:

```sh
docker build --platform linux/amd64 --target full \
  -f containers/Dockerfile.slim -t slopium:local-full .
```

Он добавляет `slopium-lsp`, GDB, Valgrind, QEMU user-mode и GNU cross-toolchain
с sysroot для AArch64. Rust/Cargo и исходники компилятора в итоговый SDK не
попадают. Это среда разработки приложений, не нативный ARM64-образ; будущие
теги `edge-trixie` и `edge` требуют отдельной проверенной публикации.
LSP завершает процесс после штатной последовательности `shutdown`/`exit`,
не оставляя I/O-потоки ждать открытого канала.
Gate `scripts/container-check.sh --variant full` дополнительно проверяет
настоящий LSP-протокол, GDB, Valgrind и AArch64 dev/release через QEMU.
Он требует Python 3 на машине проверки; без `--variant` по-прежнему проверяется
slim. Отсутствие инструмента или запрет отладки — ошибка, не успешный skip.
В CI для SDK есть отдельный read-only job `full`; ручной publisher с параметром
`variant: full` требует его зелёного результата и полного image gate до login.

Релизные GNU/amd64-образы публикуются отдельно от preview: `<версия>-slim-trixie`
и `<версия>-slim` для builder, `<версия>-trixie` и `<версия>` для полного SDK.
Стабильные aliases — `slim-trixie`/`slim` и `trixie`/`latest` соответственно.
Продвижение требует реальных тестов и проверки OCI-provenance точного релизного
тега; это не обещание воспроизводимых байтов или поддержки Alpine/ARM64.
Publisher принимает числовой ID черновика и проверяет его тег; перед новым
неизменяемым тегом режим `check-draft` проверяет реальный доступ без публикации.
Для чтения draft GitHub требует `contents: write`; это право есть только у
ручных jobs, а PR-проверки остаются read-only. Docker и attestation используют
один приватный временный `HOME/.docker`: исходная авторизация runner не меняется,
секреты не выводятся. Перед тегом `check-registry-auth` отдельно проверяет
Docker/Node-доступ к credentials и чтение registry без загрузки образов.
Порядок — в `containers/README.md`.


## Установка в конфигурацию NixOS

Flake отдаёт overlay и два модуля, поэтому toolchain ставится системно, а не
через `nix shell` в каждой сессии.

```nix
{
  inputs.slopium = {
    url = "github:keepinfov/slopium";
    inputs.nixpkgs.follows = "nixpkgs";
  };

  # в списке модулей хоста:
  #   inputs.slopium.nixosModules.default
}
```

```nix
# NixOS: slopic, slopium, slopium-lsp и completions для bash/zsh/fish
programs.slopium.enable = true;

# home-manager: плагин Neovim без симлинков вручную
programs.slopium.neovim.enable = true;
programs.slopium.neovim.lazySpec = true;  # если plugin manager сбрасывает rtp
```

- `nixosModules.default` — `programs.slopium.{enable,package,overlay}`; кладёт
  toolchain в `environment.systemPackages` и по умолчанию подключает overlay;
- `homeModules.default` — `programs.slopium.{enable,package,neovim}`; ставит
  плагин как native package в `~/.local/share/nvim/site/pack`;
- `overlays.default` — `pkgs.slopium` и `pkgs.vimPlugins.slopium-nvim`.

`lazySpec` нужен конфигурациям вроде lazy.nvim, которые по умолчанию сбрасывают
`runtimepath` и не видят native packages; он пишет
`~/.config/nvim/lua/plugins/slopium.lua`, указывающий на копию плагина в store.

Completions можно получить и без модуля:

```sh
slopium completions fish > ~/.config/fish/completions/slopium.fish
slopic --completions fish > ~/.config/fish/completions/slopic.fish
```

## Сборка без Nix

Требования:

- актуальный Rust toolchain с Cargo;
- GNU-compatible `cc` с libc development files;
- Linux x86-64 или aarch64 с glibc.

```sh
cargo build --workspace
```

Бинарники появятся здесь:

```text
target/debug/slopic
target/debug/slopium
```

Полная проверка репозитория:

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
scripts/project-tests.sh
scripts/debug-check.sh
scripts/cross-check.sh
scripts/object-check.sh
```

`project-tests.sh` прогоняет самостоятельные mini-project fixtures через
настоящий `slopium`: форматирование, проверку, dev/release-сборку, запуск,
языковые тесты, ожидаемые compile errors и runtime failures. Матрица покрытия:
[`tests/projects/README.md`](tests/projects/README.md).

`debug-check.sh` проверяет DWARF line tables: сборку с `--debug`, отсутствие
debug-секций без него и реальную сессию GDB с breakpoint, шагом и backtrace.
Сессия пропускается, если GDB недоступен; в `nix develop` он есть.

`cross-check.sh` проверяет согласованность двух backend: собирает весь корпус
под обе архитектуры, запускает aarch64-сборки под `qemu-aarch64` и требует
ожидаемого завершения каждой программы, затем совпадения stdout и кода выхода.
Для положительных fixtures ожидается ноль или значение из `expected.status`;
для проверок арифметических ошибок — код 101 и соответствующее сообщение в stderr.
Одинаковые сигналы, таймауты и ошибки запуска считаются провалом проверки.
Таймаут каждого запуска — 30 секунд, меняется через `SLOPIUM_CROSS_TIMEOUT`.
`scripts/cross-check.sh --self-check` проверяет сам скрипт управляемыми сбоями
без компилятора и qemu; эта проверка входит и в обычный запуск. Отдельно
проверяется ABI: функции Slopium линкуются с C-вызывающим кодом, собранным
настоящим toolchain, с числом аргументов больше, чем помещается в регистры.
Пропускается без cross-toolchain или qemu; в `nix develop` они есть.

`object-check.sh` проверяет собственный object writer компилятора против
системного ассемблера: тот же корпус собирается обоими путями под обе
архитектуры. На AArch64 сравнение побайтовое, на x86-64 — по инструкциям
(компилятор всегда берёт 32-битное смещение перехода, ассемблер укорачивает
те, что помещаются). На обеих сравниваются релокации и таблицы символов, и обе
версии линкуются и запускаются.

Для локальной установки оба бинарника должны попасть в один `bin`-каталог:

```sh
cargo install --path crates/slopic --root "$HOME/.local" --locked
cargo install --path crates/slopium --root "$HOME/.local" --locked
cargo install --path crates/slopium-lsp --root "$HOME/.local" --locked
```

Убедитесь, что `$HOME/.local/bin` находится в `PATH`. Runtime source встроен в
toolchain и отдельно устанавливать его не нужно.

## Прямое использование `slopic`

Общая форма:

```text
slopic <INPUT> [--emit check|hir|mir|asm|obj|exe] [OPTIONS]
```

Если toolchain собран через Cargo, замените `slopic` на
`target/debug/slopic`.

Только проверить типы и ownership:

```sh
slopic examples/ownership.slp --emit check
```

Посмотреть промежуточные представления:

```sh
slopic examples/structs.slp --emit hir -o /tmp/structs.hir.json
slopic examples/structs.slp --emit mir -o /tmp/structs.mir.json
slopic examples/structs.slp --emit mir-text
```

`--emit mir-text` печатает MIR в читаемом виде: локальные переменные с типами,
базовые блоки, терминаторы и позиция в исходнике для каждой инструкции. HIR и
MIR — отладочный вывод без гарантий совместимости; их формат может меняться
между версиями.

Получить assembly или object-файл:

```sh
slopic examples/fibonacci.slp --emit asm -o /tmp/fibonacci.s
slopic examples/fibonacci.slp --emit obj -o /tmp/fibonacci.o
```

Собрать и запустить самостоятельный ELF:

```sh
slopic examples/fibonacci.slp --emit exe -o /tmp/fibonacci
/tmp/fibonacci
```

`slopic` автоматически материализует встроенный C runtime рядом с временным
assembly и удаляет временные файлы после линковки. Runtime состоит из двух
единиц трансляции — `slop_rt_core.c` и `slop_rt_hosted.c` (`D-066`), — поэтому
`--runtime` повторяемый:

```sh
slopic program.slp --emit exe \
  --runtime /path/to/slop_rt_core.c \
  --runtime /path/to/slop_rt_hosted.c \
  -o program
```

Собрать без C-библиотеки под программой: только core-половина runtime, без
обёртки `main`, а библиотека по умолчанию — `core` вместо `std`. Четыре
символа — `sl_rt_alloc`, `sl_rt_free`, `sl_rt_abort`, `sl_rt_panic` —
предоставляет сама программа (`D-080`):

```sh
slopic program.slp --emit obj --freestanding --library -o program.o
```

Запустить объявления `(test ...)` вместо обычного `main`:

```sh
slopic examples/match.slp --emit exe --test -o /tmp/match-tests
/tmp/match-tests
```

Полезные параметры:

```text
--profile dev|release       release включает constant folding
--debug                     DWARF line tables для отладки
--target <triple>           x86_64-unknown-linux-gnu, aarch64-unknown-linux-gnu,
                            x86_64-unknown-none
--cc <command>              assembler/linker driver (cc на своей архитектуре, иначе <triple>-cc)
--diagnostic-format json    JSON diagnostics для IDE/CI
--source-root <directory>   собрать все .slp модули дерева
--dependency NAME=ROOT      добавить namespaced path dependency
--toolchain-dependency std  использовать встроенную std
--info                      protocol version и targets
```

`slopic` не читает `Slopium.toml`, не ищет проект и не управляет кэшем.

Для внутренних вызовов manager передаёт `slopic` список исключённых модулей
и `--disabled-feature MODULE=FEATURE` для подсказок к ошибкам импорта. Этот
флаг сам ничего не включает: выбор features принадлежит manifest/resolver,
а не компилятору. Протокол взаимодействия manager/compiler — 10.

## Использование `slopium`

### Новый проект

```sh
slopium new hello
cd hello
```

Или создать проект в явно заданном месте:

```sh
slopium new hello --path /tmp/hello
```

Библиотека создаётся с `--lib`: точка входа — `src/lib.slp`, `main` не нужен.

```sh
slopium new geometry --lib
```

Если каталог оказался внутри workspace, который новый пакет не перечисляет,
`new` сам дописывает его в `[workspace] members` корневого манифеста и говорит
об этом. Без этого пакет был бы несобираем с первой секунды: пакет, лежащий
внутри workspace и не перечисленный в нём, отвергается при загрузке. Если
`members` уже достаёт до него шаблоном (`members = ["crates/*"]`), манифест не
трогается.

Структура:

```text
hello/
├── Slopium.toml
├── .gitignore
└── src/
    └── main.slp
```

### Основные команды

```sh
slopium check                 # parser, types, ownership; без линковки
slopium check --read-only --diagnostic-format json  # offline, без записи lockfile
slopium build                 # dev ELF
slopium build --release       # release ELF
slopium run                   # собрать и запустить
slopium run -- --arg value    # аргументы программе
slopium test                  # собрать и выполнить (test ...)
slopium fmt                   # отформатировать все source-файлы
slopium fmt --check           # проверить форматирование без записи
slopium fix                   # переписать устаревшее написание в текущее
slopium fix --check           # показать, что переписал бы fix, без записи
slopium clean                 # удалить target/
slopium package               # архив пакета + его digest
slopium vendor                # копии зависимостей в vendor/
slopium targets               # доступные targets
slopium compiler              # handshake с найденным slopic
```

В workspace каждая из этих команд принимает `-p <имя>` (один пакет) или
`--workspace` (все). Без флагов берётся пакет, в каталоге которого выполнена
команда.

`slopium fix` переписывает программу, которую принимал старый toolchain, в
текущее написание. Первое правило — перенос v0.5.1: `print`, `println` и их
соседи перестали быть встроенными и стали именами библиотеки, и `fix`
вставляет недостающие `(take std:io …)` / `(take std:process …)` там, где имя
используется голым и ничем не определено. Файл переписывается целиком или не
трогается вовсе — с сообщением, что и почему исправить нельзя; комментарии и
расположение сохраняются, `fmt` после `fix` ничего не меняет, и повторный
запуск ничего не пишет (`D-160`).

Команды ищут `Slopium.toml` в текущем каталоге и его родителях. Можно указать
manifest явно:

```sh
slopium --manifest-path /path/to/project/Slopium.toml build --release
```

Артефакты находятся в:

```text
target/<target>/<dev|release>/<package-name>
target/<target>/<dev|release>/<package-name>-tests
target/<target>/<dev|release>/objects/<package-name>/
```

`target/` лежит в корне workspace; для одиночного пакета это его собственный
каталог.

У библиотеки (`entry` — `lib.slp`) нечего линковать, поэтому `build` для неё
означает `check`, а `run` — ошибка. `test` работает: harness сам приносит точку
входа.

Каждый модуль компилируется в отдельный object. Изменение только тела
пересобирает его object; изменение публичного интерфейса инвалидирует
потребителей. Итоговая линковка и cache key также учитывают manifests,
dependencies, target, profile, версию `slopic`, runtime и `cc`.

### `Slopium.toml`

```toml
[package]
name = "hello"
version = "0.1.0"
edition = "2026"
source = "src"
entry = "src/main.slp"
# exclude = ["benchmarks", "**/*.png"]   # что не попадёт в архив
# include = ["src/**/*.slp"]             # или наоборот: только это
# c-sources = ["c/hal.c", "boot/start.s"] # C и assembly, что линкуются рядом

[dependencies]
std = { toolchain = true }
# geometry = "^1.2"                       # registry `default`
# geometry = { version = "^1.2", registry = "internal" }
# geometry = { path = "../geometry" }
# geometry = { path = "../geometry", version = "^1.2" }
# geometry = { git = "https://example.com/geometry.git" }
# geometry = { git = "https://example.com/geometry.git", tag = "v1.4.0" }

[build]
target = "x86_64-unknown-linux-gnu"
# linker-script = "link/kernel.ld"        # раскладка образа, только у корня

# Чем является модуль под конкретный таргет; необязательно.
# [target."aarch64-unknown-linux-gnu"]
# modules = { arch = "src/arch/aarch64.slp" }

[profile.dev]
opt-level = 0
debug = true

[profile.release]
opt-level = 1
debug = false
```

`source` задаёт корень path-derived модулей. `entry` — модуль, с которого
начинается сборка. Отсутствие ключа — это и есть способ сказать, что пакет
библиотечный: он входится через `<source>/lib.slp`, то есть ровно то же самое,
что `entry = "src/lib.slp"`, только не написанное. Если такого файла нет,
сборка говорит, какой файл искала, — а не про поле, которое не заполнено.

`edition` называет редакцию языка, в которой написан пакет. Сейчас редакция
ровно одна — `2026` — и ничего от неё пока не зависит: ключ существует ради
того, чтобы следующая редакция могла изменить смысл формы, не ломая программу,
написанную сегодня. Отсутствие ключа означает первую редакцию, поэтому
манифест, написанный до появления ключа, значит ровно то, что значил;
`slopium new` записывает новейшую. Редакция, которой этот тулчейн не знает, —
отказ `SL1055`, называющий те, что он знает: незнакомый ключ — сообщение из
более позднего тулчейна, и он игнорируется (`SL1200`), а незнакомая редакция —
программа, смысл которой этому тулчейну неизвестен, и собирать её наугад хуже,
чем отказать (`D-158`).

**Ключ в `[dependencies]` — это имя пакета.** Он же становится namespace, под
которым видны модули зависимости: `geometry = { path = "../geometry" }` даёт
`geometry:lib`. Если пакет по указанному пути называется иначе, это ошибка.
Одна и та же зависимость, до которой можно добраться двумя путями, попадает в
граф ровно один раз — namespace определяется именем пакета, а не путём, которым
до него дошли. Транзитивные зависимости видны под своими собственными именами.

`version` необязателен для path- и git-зависимостей и проверяется, а не
выбирается: источник предлагает ровно одну версию. Поддерживаются `^`, `~`, `=`, `>=`, `>`,
`<=`, `<` и перечисление через запятую; голая версия означает `^`. Две
несовместимые версии одного имени в одном графе — ошибка.

Стандартную библиотеку заменяет любая прямая зависимость с секцией
`[language-items]` — важна секция, а не имя пакета. Двух таких в одном графе
быть не может.

`[target."<триплет>"] modules` говорит, **чем является** модуль под этот таргет
(`D-135`):

```toml
[target."x86_64-unknown-linux-gnu"]
modules = { arch = "src/arch/x86-64.slp" }

[target."aarch64-unknown-linux-gnu"]
modules = { arch = "src/arch/aarch64.slp" }
```

```lisp
(take arch name pointer-bits) ; одна и та же строка под любой таргет
```

Работает здесь именно имя. Если просто отбирать файлы, они останутся названными
по своим путям — `arch:x86-64` и `arch:aarch64`, — и программе всё равно
пришлось бы называть нужный, а это ровно та проблема, которую ключ убирает.
Файл, названный под любой таргет, не входит в сборку, если выбран не он; а тот,
который выбран, — обычный модуль: он проверяется и экспортируется как всякий
другой. Пути — относительно корня пакета, как `entry` и `c-sources`; путь,
выводящий за пакет или не указывающий ни на какой файл, — отказ `SL1102`.

Триплету, под который этот тулчейн собирать не умеет, отдельного правила не
нужно: его файл просто никогда не выбран. Таблица читается у каждого пакета, а
не только у корневого, — в отличие от `[build] target` и `linker-script` рядом,
которые описывают один собираемый образ (`D-117`). Библиотека с файлом на чип —
это как раз тот случай, ради которого ключ и существует, а библиотека корнем
не бывает. В архив попадают файлы всех таргетов: что именно останется за бортом,
решается в момент сборки, а не в момент упаковки.

Ключ, которого этот тулчейн не знает, — не ошибка: он печатается как
`warning[SL1200]` и игнорируется, потому что манифест едет вместе с пакетом и
его читает каждая версия тулчейна, которая до него доберётся. Иначе любое поле,
добавленное после 1.0, ломало бы все предыдущие. Ключ при этом называется
полным путём (`profile.dev.lto`), потому что второе, чем он может быть, — это
опечатка, а настройка, которую молча выбросили, хуже отвергнутой. В архив ключ
попадает как написан. Предупреждение поднимается для манифестов той рабочей
области, над которой идёт команда: манифест зависимости — дело зависимости.
Исключение — `.slopium/config.toml`: он принадлежит этому клону, никуда не
едет, поэтому незнакомый ключ там по-прежнему отвергается (`D-128`).

Поля profiles участвуют в cache key; release также включает оптимизирующий MIR
pass. `debug` управляет DWARF line tables; если поле не указано, оно включено
для `dev` и выключено для `release`.

В `release` функция, выбранная в ветках `if` и возвращённая вызывающему,
сохраняет свой объект замыкания: её можно вызвать и освободить так же, как
в `dev`.

### Опциональные компоненты пакета

Features включают целые поддеревья модулей и явно optional-зависимости, а не
отдельные функции. Базовые модули доступны всегда; например, codec может
оставить чистый разбор HTTP в базе, а клиент подключать отдельно:

```toml
# Manifest самого codec:
[features]
default = []

[features.client]
modules = ["client"]

# В manifest потребителя, в таблице [dependencies]:
# codec = { version = "^1", features = ["client"] }
```

`client` включает и `client:tests`, но не `client2`. Выключенные модули не
парсятся, не компилируются и не предлагаются LSP. При импорте такого модуля
`SL0450` подсказывает включающую feature. `default-features = false` в записи
зависимости отказывается от defaults только этого ребра: запросы всех активных
потребителей объединяются. `requires` в feature добавляет другие features,
`dependencies` включает перечисленные зависимости с `optional = true`.
Неактивные optional-зависимости не загружаются и не опрашивают registry.
Входной модуль нельзя спрятать за feature, в том числе через его target-алиас.

Workspace использует общий набор активных features и один lockfile; каждый
member получает только достижимые ему пакеты. Архив и подпись всегда описывают
пакет целиком. Формат lockfile — 3: он хранит effective features; формат 2
читается для сохранения pins и обновляется обычной командой, но
`--locked`/`--frozen` такую миграцию и устаревшую активацию отклоняют.

Для корневого пакета `build`, `check`, `run`, `test` и `tree` принимают
`--features client,wire` (можно повторять), `--all-features` и
`--no-default-features`. `--all-features` нельзя сочетать с `--features`.
В workspace флаги относятся только к выбранному `-p NAME` пакету или каждому
member при `--workspace`; каждое указанное имя должно существовать у каждого
выбранного member. Остальные members сохраняют свои defaults. Например:

```sh
slopium test -p codec --features client
slopium check -p codec --no-default-features
slopium test -p codec --all-features --no-default-features
```

Обычный вызов без флагов возвращается к defaults; CLI-выбор не «прилипает».
Lockfile отдельно хранит корневые запросы и итоговую активацию; при повторном
`--frozen` нужны те же флаги. LSP и `check --read-only` без явных feature-флагов
используют записанные корневые запросы, чтобы диагностика при сохранении видела
тот же граф, что последняя сборка. Проверка только читает этот выбор, не меняя
lockfile и не скачивая зависимости. Команды работы с архивами и источниками
(`package`, `publish`, `vendor`, `verify`, `update`, `add`, `remove`) сохраняют
записанный выбор; `fmt`, `fix` и `clean` feature-флагов не принимают.

### `Slopium.lock`

`check`, `build`, `run` и `test` записывают рядом с manifest файл
`Slopium.lock` — разрешённый граф: имя, версия, источник, контрольная сумма и
рёбра каждого пакета, отсортированные по имени. Пути записываются относительно
самого lock, поэтому копия проекта в другом каталоге даёт тот же файл.

`checksum` есть у пакета, чьи байты не могут измениться под lock: библиотека,
входящая в компилятор, пакет из git и опубликованная версия из registry. У
path-зависимости его нет — это рабочий каталог, и хеширование переписывало бы
lock на каждое нажатие клавиши.
Lock, который этот toolchain не может прочитать, перезаписывается с сообщением:
он целиком выводится из manifests. Под `--locked` это ошибка.

```sh
slopium tree                  # разрешённый граф; повтор помечается (*)
slopium tree --depth 1        # только прямые зависимости; срез помечается (...)
slopium tree --duplicates     # что используется больше чем одним пакетом
slopium build --locked        # упасть, если lock пришлось бы изменить
slopium build --offline       # lock, store, vendor и кеш индекса: без сети
slopium build --frozen        # --locked и --offline вместе
slopium update -p geometry    # единственная команда, двигающая lock
```

Приложению lock стоит коммитить, библиотеке — нет.

Общее хранилище пакетов поддерживает параллельные обращения менеджера и LSP:
временные файлы и каталоги разных операций не совпадают даже при одинаковом
показании часов. Это не меняет байты архивов и проверки checksum/подписи.

### Workspace

Несколько пакетов могут делить один `Slopium.lock`, один `target/` и одно
разрешение графа. Корневой manifest перечисляет участников; `[package]` в нём
необязателен — manifest без него описывает только workspace.

```toml
[workspace]
members = ["crates/*"]
exclude = ["crates/scratch"]

# То, что участник берёт через `version.workspace = true`.
[workspace.package]
version = "0.3.0"

# То, что участник берёт через `<имя> = { workspace = true }`.
[workspace.dependencies]
geometry = { path = "vendor/geometry" }
```

```toml
# crates/app/Slopium.toml
[package]
name = "app"
version.workspace = true
entry = "src/main.slp"

[dependencies]
geometry = { workspace = true }
```

В `members` понимается только завершающая `*` — она означает «каждый
подкаталог с manifest». Унаследованный `path` записан относительно корня
workspace, а не участника. Наследуется запись целиком: `{ workspace = true }`
рядом с собственным `path` или `version` — ошибка.

```sh
slopium check --workspace     # все участники
slopium build -p app          # один
slopium run                   # тот, в чьём каталоге вы находитесь
```

`Slopium.lock` и `target/` — только в корне workspace, поэтому участники делят
собранные зависимости, а общая зависимость попадает в lock один раз. Участник,
на который ссылается `path`-зависимость другого участника, разрешается как этот
участник, а не читается заново.

`slopium test` запускает тесты только того пакета, который собирается: тесты
зависимости принадлежат ей самой.

### Архив пакета и vendoring

```sh
slopium package               # target/package/<имя>-<версия>.sl.tar + digest
slopium vendor                # копии зависимостей в vendor/ + перенаправление
slopium vendor -p full        # только то, что нужно одному участнику workspace
slopium build --offline       # не тянуть ничего, чего ещё нет локально
```

Архив — обычный ustar tar, из которого убрано всё, что различается между
машинами: записи отсортированы, `mtime` и владельцы нулевые, права — `0644` и
`0755`, симлинков и устройств не бывает, всё лежит под одним каталогом
`<имя>-<версия>/`. Сжатия в формате нет: digest считается по tar, поэтому два
архива сравниваются через `cmp`, а сумма — через `sha256sum`. Две сборки в
разных каталогах и в разное время дают побайтово одинаковый файл.

В архив не попадают `target/`, `.git/`, `.slopium/`, каталог vendoring, а у
библиотеки — ещё и `Slopium.lock`. `exclude` добавляет к этому списку, `include`
задаёт содержимое целиком; вместе они — ошибка. В шаблонах `*` не переходит
через `/`, а `**` переходит.

`slopium vendor` копирует в `vendor/` каждую зависимость, которая не является
каталогом на этой машине, и пишет перенаправление в `.slopium/config.toml`.
С `-p` копируется только то, что нужно одному участнику workspace; перенаправление
при этом всё равно действует на весь workspace, поэтому команда называет тех
участников, которые после такой частичной копии перестанут собираться
`--offline`. Повторный `vendor` поверх перенаправления, написанного им же,
дописывает недостающие источники, а не отказывается: отказ остаётся для
`[source]`, написанных рукой.
Копии берутся из содержимо-адресуемого хранилища в `$SLOPIUM_HOME` (по умолчанию
`${XDG_CACHE_HOME:-~/.cache}/slopium`), где архив проверяется по digest **до**
распаковки. Перенаправление не меняет разрешение графа: пакет сохраняет имя,
версию, источник и запись в lock — меняется только то, откуда читаются байты,
поэтому `slopium check --locked` после vendoring проходит. Изменённая копия
ловится при каждой сборке (`SL1012`), и вернуть её на место может только
`slopium vendor`.

### Зависимости из git

```toml
[dependencies]
geometry = { git = "https://example.com/geometry.git" }               # ветка по умолчанию
geometry = { git = "https://example.com/geometry.git", branch = "main" }
geometry = { git = "https://example.com/geometry.git", tag = "v1.4.0" }
geometry = { git = "https://example.com/geometry.git", rev = "0f2c1a9" }
```

Скачиванием занимается сам `git`, запущенный как внешняя программа: он уже умеет
транспорты, ключи и credential helpers. Голый репозиторий лежит в
`$SLOPIUM_HOME/git/db/`, рабочей копии там нет, а конфигурация машины к нему не
подмешивается — правило `url.*.insteadOf` увело бы скачивание туда, чего lock не
называет. Пакетом становится `git archive` указанного коммита, приведённый к
тому же формату архива, что и опубликованный.

**Разрешение всегда фиксирует полный коммит**, и ветка записывается рядом с ним:
`source = "git+URL?branch=main#<40 hex>"`. Зафиксированная зависимость больше не
разрешается: ветка может двигаться сколько угодно, сборка останется на том
коммите, который записан в lock. `checksum` рядом позволяет проверить пакет, не
доверяя хешам самого git.

Submodules в v0.4 не скачиваются — дерево с `.gitmodules` отвергается при
разрешении (`SL1021`). Пакет из git не может объявлять `path`-зависимости: он
распаковывается в store, и записать такой путь в переносимый lock нечем.

После `slopium vendor` проект собирается с `--offline --locked` вообще без git и
без store — копии в `vendor/` проверяются по контрольным суммам из lock.

Разрешать новую зависимость offline тоже можно: индексные файлы, которые машина
уже скачивала, лежат в `$SLOPIUM_HOME/index/<digest адреса индекса>/`, и
`--offline` читает их. Кеш — только запасной путь: онлайновый запуск всегда
скачивает заново и всегда перезаписывает, а пакет, исчезнувший из индекса, из
кеша удаляется, чтобы offline никогда не противоречил последнему онлайновому
запуску. Registry-каталог (`file://` или относительный путь) читается напрямую и
в кеше не нуждается.

Подробности формата — в `docs/packaging.md`.

### Зависимости из registry

```toml
[dependencies]
geometry = "^1.2"                                     # registry `default`
physics = { version = "^2", registry = "internal" }
```

Registry — это каталог, который кто-то отдаёт по сети: `index/` с одной строкой
JSON на каждую опубликованную версию и `packages/` с архивами. Никакого сервера
для этого не нужно, и в этом репозитории его нет.

**Встроенного адреса registry в toolchain нет.** Адреса задаются на машине:

```toml
# .slopium/config.toml
[registry.default]
index = "https://packages.example.com"
```

Незаданный registry — ошибка (`SL1030`), а не скачивание непонятно откуда. В lock
записывается адрес индекса, а не его локальное имя, поэтому два разработчика,
называющие один индекс по-разному, получают один и тот же lock.

Registry — первый источник, у которого версий больше одной, поэтому выбор здесь
наконец что-то значит: берётся наибольшая подходящая версия, а если из-за неё
перестаёт разрешаться что-то другое — разрешение откатывается и берёт версию
постарше. Требования кандидатов читаются из индекса, но скачанный пакет
сверяется и с записью индекса (`SL1033`), и с опубликованным digest (`SL1034`):
индексу доверяют скорость, и больше ничего.

```sh
slopium add geometry@^1.2
slopium remove geometry
slopium update -p geometry --precise 1.3.0
slopium tree
```

`add` и `remove` правят `Slopium.toml` как текст и не переписывают то, чего не
трогали. `update` — единственная команда, двигающая lock; `-p` двигает ровно
один пакет, и это видно по diff'у самого lock.

### Подписи и публикация

```sh
slopium key new ~/.slopium/signing-key   # печатает публичную половину
slopium publish --key ~/.slopium/signing-key
slopium verify
```

`publish` — это `package` плюс подпись плюс три файла в каталоге: архив,
`.sig` рядом с ним и одна дописанная строка индекса. Публиковать можно только в
каталог: протокола загрузки нет, потому что нет сервера. Уже опубликованная
версия не переписывается (`SL1043`) — на неё может ссылаться чей-то lock.

Подписывается не digest, а утверждение «пакет с таким именем и такой версией
имеет такой digest», иначе подпись переносилась бы на другой пакет с теми же
байтами. Кому доверять — решает потребитель:

```toml
# .slopium/config.toml
[registry.default]
index = "https://packages.example.com"
trusted-keys = ["ed25519:1a2b…"]
```

Ключи заданы — пакет принимается только подписанный одним из них (`SL1040`,
`SL1041`, `SL1042`). Ключей нет — подписи не проверяются. Третьего состояния,
вроде «запомнить того, кто ответил первым», нет: это сделало бы первую загрузку
решением о доверии.

Сборка из lock под Nix — `lib.buildSlopiumPackage`: он читает `Slopium.lock`,
превращает каждую запись registry в fixed-output derivation с тем же checksum и
собирает `--offline --locked`. Разрешение при этом не выполняется вовсе, поэтому
Cargo и Nix собирают буквально один и тот же граф.
Features зависимостей берутся из manifest без дополнительных настроек bridge.
Если lock создан с корневыми CLI-флагами, их нужно повторить в существующем
`buildPhase` override, сохранив `--offline --locked` и выбранный профиль;
стандартный build phase выбирает defaults и откажется от чужого root intent.

Подробности — в `docs/packaging.md` и `docs/security.md`.

### Отладка в GDB

`slopium build` уже собирает отлаживаемый бинарник:

```sh
slopium build
gdb target/x86_64-unknown-linux-gnu/dev/hello
```

```text
(gdb) break src/main.slp:3
(gdb) run
(gdb) next
(gdb) backtrace
```

Breakpoint по `файл:строка`, пошаговое выполнение и backtrace с указанием файла
и строки для каждого кадра работают, в том числе через границы модулей.
Расположения переменных не эмитируются, поэтому `print` по имени недоступен, а
имена функций в кадрах отображаются как ELF-символы.

Для отдельного файла тот же результат даёт `slopic`:

```sh
slopic examples/fibonacci.slp --emit exe --debug -o /tmp/fibonacci
```

### Кросс-компиляция под AArch64

```sh
nix develop
slopium build --target aarch64-unknown-linux-gnu
qemu-aarch64 target/aarch64-unknown-linux-gnu/dev/hello
```

`nix develop` уже экспортирует `SLOPIUM_CC_AARCH64_UNKNOWN_LINUX_GNU`, поэтому
менеджер находит cross-`cc` сам. Вне dev shell его нужно задать явно:

```sh
export SLOPIUM_CC_AARCH64_UNKNOWN_LINUX_GNU=aarch64-linux-gnu-gcc
```

То же самое для отдельного файла:

```sh
slopic examples/fibonacci.slp --emit exe \
  --target aarch64-unknown-linux-gnu \
  --cc aarch64-linux-gnu-gcc -o /tmp/fibonacci
```

Оба backend порождают одинаковое поведение: это проверяется
`scripts/cross-check.sh` на всём корпусе, а не декларируется.

### Bare metal: `x86_64-unknown-none`

Цель без libc под ней. От хостовой она отличается только окружением, а не
архитектурой: тот же backend, тот же ELF, но линковка идёт с
`-nostdlib -nostartfiles -static -no-pie`, из рантайма берётся только половина
`core`, и обёртки `main(argc, argv)` нет.

Поэтому программа обязана поставить два своих куска. Первый — четыре хука,
которых `slop_rt_core.c` не определяет: `sl_rt_alloc`, `sl_rt_free`,
`sl_rt_abort`, `sl_rt_panic`. Второй — точку входа `_start`, потому что звать её
теперь некому. И то и другое попадает в сборку через `[package] c-sources`,
который отдаёт `cc` и `.c`, и `.s`:

```toml
[package]
name = "bare"
entry = "src/main.slp"
c-sources = ["boot/start.s", "boot/hooks.c"]

[dependencies]
core = { toolchain = true }

[build]
target = "x86_64-unknown-none"
linker-script = "link/bare.ld"
```

`_start` вызывает вход программы по тому имени, под которым он линкуется. `main`
— единственная функция, сохраняющая имя без имени модуля, поэтому это всегда
`sl_fn_6d61696e`:

```asm
	.globl _start
_start:
	call	sl_fn_6d61696e
	movq	%rax, %rdi
	movl	$60, %eax
	syscall
```

`linker-script` необязателен: без него берётся стандартная раскладка. Путь
обязан лежать внутри пакета (`SL1101`), читается только у корневого пакета — и
попадает в кэш сборки по содержимому, так что правка скрипта вызывает
перелинковку.

Тестов у такой цели нет: harness — это сгенерированный `main`, который зовёт
`sl_rt_args_init` и `sl_rt_test_result`, а они есть только в hosted-половине
рантайма. `slopium test --target x86_64-unknown-none` поэтому отказывается, а не
собирает бинарник, который ничего не запускает.

Рабочий пример целиком — `tests/projects/freestanding/bare`.

### Ядро

`tests/projects/freestanding/kernel` — то же самое, доведённое до машины без
операционной системы. Загрузчик отдаёт управление в 32-битном защищённом
режиме, поэтому стартовый кусок обнуляет `.bss`, размечает первые 8 МиБ
страницами по 2 МиБ, включает long mode и только тогда зовёт `sl_fn_6d61696e`.
Всё, что выше этой границы, написано на Slopium.

Текстовый экран — это память, поэтому он берётся сырым указателем: адрес
становится `(Ptr u16)`, а ячейка пишется `volatile-write`. Байты сообщения потом
читаются обратно тем же указателем — тест сверяет то, что реально лежит в
видеопамяти, а не то, что туда собирались положить:

```lisp
(fn vga-write ((index u64) (byte u8)) -> unit
  (unsafe
    (let cells (as (Ptr u16) (vga-base)))
    (volatile-write (ptr-offset cells index) (vga-cell byte))))
```

Последовательный порт — не память: у него отдельное адресное пространство, и ни
один указатель его не называет. Поэтому `in` и `out` переходят границу C
обычными функциями, а драйвер UART над ними — инициализация, ожидание готовности
передатчика, побайтная выдача — пишется на Slopium:

```lisp
(extern "slop_outb" (outb (port u16) (value u8)) -> unit)
(extern "slop_inb" (inb (port u16)) -> u8)
```

Проверяет всё это `scripts/kernel-check.sh`: собирает ядро, перепаковывает образ
в 32-битный ELF (multiboot-загрузчик QEMU 64-битный не принимает), поднимает его
в `qemu-system-x86_64` и сверяет пришедшее по COM1 с `expected.serial`.

### Объектные файлы

`slopic` сам кодирует инструкции и пишет relocatable ELF: ассемблер для этого
больше не нужен. Линковка по-прежнему системная — она знает, где лежит C-runtime
и как платформа запускает процесс.

Ассемблер остаётся в двух случаях. С `--debug` line tables строятся из
директив `.file`/`.loc`, а object writer не пишет DWARF. И по требованию:

```sh
export SLOPIUM_OBJECT_WRITER=external
```

Это запасной путь на случай ошибки в кодировщике: он не требует другого
компилятора.

### Размер бинаря

Линкер оставляет только то, что программа использует. Runtime компилируется с
секцией на функцию и линкуется с `--gc-sections`, поэтому программа без списков
не тащит `sl_rt_list_*` — это убирает только недостижимый код, поэтому включено
всегда. Strip символов — уже выбор (он убирает имена, нужные отладчику), и это
флаг `slopic --strip`, а не решение компилятора. Тесты (`test`) в сборку без
`--test` теперь вообще не эмитятся, поэтому `sl_rt_test_result` в релизе нет. И
trap-строки (`"division by zero"`, `"integer overflow"`) кладутся только если до
них реально может дойти проверка: в программе без деления их нет. `slopic` и
`slopium` линкуют одним списком флагов, так что standalone- и package-бинарь
ужимаются одинаково: небольшая программа — с ~22 КБ до ~14 КБ.

`slopic` — это механизм, а не политика: у него есть `--optimize`, `--debug`,
`--strip`, `--panic-abort`, и никакого понятия «release». Политику держит
менеджер. Профиль в `Slopium.toml` задаёт `opt-level`, `debug`, `strip` и
`panic`, а `slopium` разворачивает их в флаги. `strip` по умолчанию —
противоположность `debug` (отлаживаемая сборка и та, что отдают наружу, — разные
намерения); всё это переопределяемо:

```toml
[profile.release]
opt-level = 1
debug = false
strip = true          # по умолчанию, можно выключить
panic = "message"     # "abort" — падать молча, без строк ошибок

[profile.dev]
opt-level = 0
debug = true
strip = false
panic = "message"
```

`panic = "abort"` убирает *сообщения*, но не проверки: трап по-прежнему
срабатывает (bounds, overflow, деление на ноль проверяются), просто вместо
`fprintf` — тихий `exit`, и в бинаре не остаётся ни строк ошибок, ни `fprintf`.
Проверки не убираются никогда — это разменяло бы пару байт на undefined
behaviour.

### Бенчмарки

В `bench/` лежит набор из семи одинаковых кернелов на пяти языках — Slopium,
C, Rust, Python и Java, — с раннером, который собирает их, проверяет, что
вывод всех пяти совпадает, и меряет время, память, размер артефакта и время
компиляции. Запуск на NixOS:

```sh
nix develop .#bench -c python3 bench/run.py
```

По снапшоту прогона: ~2 мс старта и ~2 МБ памяти на процесс с 18-КБ
бинарем, аллокации вровень с C и Rust, арифметика в 2–4× от `cc -O2` и
впереди Python и JVM почти на всех кернелах — исключение `hash-map`, где
rehash `std:map` растёт квадратично. Методология, правила честности и
снапшот результатов одного прогона — в
[`bench/README.md`](bench/README.md). Для builder есть отдельные
[диагностические пробы](bench/builder-phases/README.md): запись, финализация
и checksum измеряются раздельно, с C/Rust-контролями и сырыми выборками.
Исходный кернел сохраняется как сквозной контроль. Ничего из этого не входит
в проверочный набор: время на стене — не то, что репозиторий может обещать.

### Выбор compiler и `cc`

`slopium` ищет `slopic` рядом со своим executable и проверяет protocol version.
Другой компилятор задаётся переменной:

```sh
export SLOPIC=/path/to/slopic
```

Target выбирается в порядке:

1. `--target`;
2. `SLOPIUM_TARGET`;
3. `[build].target`;
4. встроенный host target.

`cc` выбирается в порядке:

1. `--cc`;
2. `SLOPIUM_CC_<TARGET>`, например `SLOPIUM_CC_AARCH64_UNKNOWN_LINUX_GNU`;
3. target config;
4. общий toolchain config;
5. `cc` по умолчанию для target: `cc`, если архитектура target совпадает с
   архитектурой хоста (включая `x86_64-unknown-none` на x86-64), и
   `<triple>-cc` для target другой архитектуры.

Для target другой архитектуры значение по умолчанию — cross-driver с именем
target (`aarch64-unknown-linux-gnu-cc` на x86-64 хосте,
`x86_64-unknown-linux-gnu-cc` на aarch64 хосте, а для freestanding —
`x86_64-unknown-none-cc` на aarch64), а не голый `cc`: host-компилятор молча
собрал бы объекты не той архитектуры. На совпадающей архитектуре это `cc`:
сам компилятор по умолчанию выбирает hosted target своей архитектуры.

`.slopium/config.toml`:

```toml
[toolchain]
cc = "cc"

[target.x86_64-unknown-linux-gnu]
cc = "x86_64-unknown-linux-gnu-gcc"
```

## Минимальный пример языка

```lisp
(take std:io println println-i64)

(fn fib ((n i64)) -> i64
  (if (< n 2) n (+ (fib (- n 1)) (fib (- n 2)))))

(fn main () -> i32
  (let message "fib(10)")
  (println &message)
  (println-i64 (fib 10))
  0)

(test "fibonacci"
  (= (fib 10) 55))
```

Скалярные типы: `unit`, `bool`, `f64` и восемь целых — `i8`, `i16`, `i32`,
`i64`, `u8`, `u16`, `u32`, `u64`. Неявных преобразований нет: `(as T value)`
переводит любое целое в любое другое, расширяя по знаку источника и обрезая по
ширине цели, а всё, что касается `f64` и `bool`, отвергается по имени. Каждый
тип переполняется на своей границе и ловушка срабатывает вместо wraparound:
`u8` — выше `255`, `i8` — выше `127`. Шестнадцатеричный литерал — это набор
битов, а десятичный — число, поэтому `0xFF` есть и `u8` (`255`), и `i8` (`-1`),
а десятичное `255` — только `u8`.

Статические трейты описывают требуемые методы, а `impl` задаёт реализацию
для конкретного типа. Ограничение у generic-параметра объявляется явно:

```lisp
(trait Value
  (fn value ((receiver &Self)) -> i64))

(impl Value i64
  (fn value ((receiver &Self)) -> i64
    (clone receiver)))

(fn read ((T : Value)) ((receiver &T)) -> i64
  (Value:value receiver))

; Внутри main:
; (let number 42)
; (let answer (read &number))
; (let reader Value:value : (Fn ((& i64)) i64))
```

`(T : Value Other)` требует оба трейта. Тело проверяется даже без вызовов:
необъявленную возможность не может «додать» удачный конкретный вызывающий.
Методы вызываются через `Value:value`, без перегрузки голых имён. Импорт
`(take protocol (Value :as Read))` сохраняет тот же метод как `Read:value`.
Владелец трейта или номинального типа может объявить `impl`; для встроенного
типа — только владелец трейта. Две реализации одной пары в выбранном графе —
ошибка, даже в приватных модулях и под разными alias.

Специализация выбирает обычную функцию до MIR: нет vtable, `dyn`, скрытого
клонирования или новой runtime ABI. Заимствования пишутся явно. `Self` имеет
особый смысл только внутри `trait` и `impl`. Пока нет generic-реализаций,
generic-методов, defaults, наследования и associated types; `inline` у метода
допустим, а target-выбор делается модулем. Сам механизм не меняет библиотечные
сигнатуры (`D-184`): обобщённая печать через `Display` описана ниже отдельно
(`D-186`). Литеральная форма `format` использует этот протокол (`D-188`).

Структурное клонирование generic-значения требует явного `Clone` (`D-191`):

```lisp
(take std:clone Clone)

(fn duplicate ((T : Clone)) ((value &T)) -> T
  (clone value))
```

`core:clone` даёт тот же протокол без libc. Можно вызвать `Clone:clone value`
или взять метод как значение с типом `(Fn ((& String)) String)`. Заимствование
остаётся явным; результат — копия referent, а не самого borrow. Обычный `clone`
конкретной строки, структуры или заимствованного числа не требует нового импорта.
Тело с необъявленным ограничением отвергается как `SL0452`, даже если функцию
никто не вызывает. Собственный `impl Clone` не разрешён: это проверяемая
компилятором структурная возможность, а не способ неявно дублировать ресурс.

Структура требует `Clone` только от реально хранимых полей: phantom-параметр
сам по себе не создаёт ограничения. Списки и массивы требуют его от типа элемента.
`std:map:map-lookup` теперь требует `Clone` от типа значения, поскольку возвращает
его копию; потребляющие операции не получают лишних bounds. Каждый `Fn` сохраняет
клонируемое окружение, поэтому захват generic-владельца тоже требует `T : Clone`.
Типы аргументов и результата `Fn` не являются его захватами и такого ограничения
не добавляют. Правила запрета захвата и утечки borrow не меняются.

При специализации generic-функции в `unit` её аргумент не пропадает из
списка параметров, а внутренние промежуточные значения сохраняют свои слоты.
Вызовы с таким результатом исполняются ровно один раз; это также позволяет
комбинаторам списков обрабатывать `List unit` без внутренней ошибки компилятора.
Обычный исходный `(let value ())` по-прежнему не разрешён.

Имя литерала объявляется на уровне модуля и подставляется в месте
использования; тип пишется после значения через `:`, если литерал сам его не
выбирает. Так же пишется и тип у `let` — аннотация относится к значению, а не к
имени, и нужна там, где выводить не из чего: у пустого контейнера тип элемента
не встречается ни в одном аргументе. Имя можно связать `let` дважды в одной
области: второй `let` — это новое имя, а не присваивание, и первое значение
роняется в конце области, как и всякое другое. `loop` — выражение: значение
уходит через `(break value)`, а `while` так не может, потому что заканчивается
по условию, где отдавать нечего. Ветка `match` может нести условие `when` между
образцом и телом; оно проверяется после того, как образец совпал, и до того,
как ветка взята, поэтому ветка с условием ничего не доказывает про полноту, а
вынести значение из имени внутри условия нельзя — следующая ветка сопоставляет
то же самое (`D-121`).

 Тело берёт столько выражений, сколько нужно: ветка `match` и ветка `else` у
 `if` читают их подряд и отвечают последним, а `then` остаётся одним выражением
 — у `if`, где `else` обязателен, второй границы искать негде, и это ровно та
 форма, которой пишется функция, отвечающая рано: короткий ответ сверху, работа
 снизу. Односторонний условный оператор — это `when`: тело выполняется, когда
 условие верно, значение — `unit` в любом случае, и `()`, стоявшее на месте
 ветки, которой нет, больше не пишется. Слово то же, что и у условия ветки
 `match`, и это решено намеренно, а не совпало (`D-127`).

Выйти из функции досрочно — `(return expression)`: выражение типизируется по
результату функции, а сама форма согласуется с тем, чего ждёт место вокруг
неё, потому что выхода не бывает «в позиции значения» — выход и есть
результат. Поэтому `return` может стоять в теле цикла, ожидающем `unit`, и в
одной ветке `if`, когда значение несёт другая. Значение можно вынести через
`return` из ветки-условия: на пути, который ответил, имя ещё владеет своим
значением, и код после ветки им пользуется. Внутри `lambda` `return` выходит
из самой `lambda`, а не из функции, в которой она написана, — как `break`
выходит из ближайшего цикла. Одна форма, без короткого написания: функция,
отвечающая `unit`, пишет `(return ())` (`D-163`).

Комментарий, начинающийся с `;;` и написанный на строках прямо над объявлением,
— это документация к нему: языковой сервер показывает её при наведении, над
типом. Одна `;` — обычный комментарий и ни для одного инструмента ничего не
значит. Блок — это подряд идущие строки `;;` непосредственно над объявлением:
пустая строка его заканчивает, потому что комментарий через пустую строку
относится к файлу, а не к тому, что за ним; так же его заканчивает комментарий,
стоящий на одной строке с кодом. Форматтер оставляет блок ровно таким, каким его
написали (`D-134`).

Верхнеуровневые функции и тесты форматтер разделяет пустой строкой: `fn` или
`test` после предыдущего объявления — функции, теста, `take`, `extern` или типа
— начинается через строку. Комментарии, написанные вплотную над объявлением,
остаются с ним: пустая строка встаёт перед их блоком, а не между комментарием и
объявлением (`D-192`).

```lisp
;; Расстояние между двумя точками, в тех единицах, в которых их дали.
(fn distance ((a &Point) (b &Point)) -> f64
  (sqrt (+ (square (- (. b x) (. a x))) (square (- (. b y) (. a y))))))
```

`(defer body ...)` выполняет своё тело, когда заканчивается область, — чем бы
она ни закончилась: концом тела функции, `break`, `continue`, `return` или
ошибочной веткой `try`.
Отложенные выражения идут в обратном порядке записи и все до того, как область
освобождает то, чем владеет, — поэтому отложенное выражение ещё застаёт значения
области живыми. Дескриптор, сокет или замок живут за `i64`, который ничем не
владеет, и деструктора у него нет (`D-084`), так что `defer` — это место, где
закрытие пишется рядом с открытием, а не там, где область случайно кончилась.

В месте записи ничего не вычисляется и ничего не захватывается: всё выражение
выполняется в конце, поэтому отложенный вызов читает то, что лежит в его
операндах тогда. Внутри `defer` нельзя вынести значение из имени, которое он
застал в области, и имя, которое он читает, нельзя вынести ниже по тексту:
область всё равно уронит это значение после того, как отложенное выражение
отработает. Из области, которая уже заканчивается, тело не может выйти: `try`,
`break` и `continue`, ведущие наружу, запрещены — цикл, открытый внутри самого
тела, к ним не относится. `defer` принадлежит самой внутренней открытой области
— телу `when`, ветки или цикла, внутри которого он написан, а не функции
(`D-133`).

```lisp
(fn read-through ((path &String)) -> i64
  (let handle (open path))
  (defer (close handle))
  (size handle))
```

Заимствование пишется знаком перед той формой, к которой оно относится: `&x` —
разделяемое, `&mut x` — исключительное. Это сокращение, а не форма: читатель
раскрывает его в `(& x)` ещё до того, как кто-нибудь увидит дерево, поэтому ни
`sema`, ни MIR, ни один из бэкендов не знает, каким написанием оно пришло, а
объектный файл выходит побайтово тем же (`D-149`). Пробел значения не имеет —
`& x` то же самое, и `slopium fmt` его закрывает; `&mut` пишется словом и
пробел после себя держит, иначе `&mutx` было бы разделяемым заимствованием
имени `mutx`. Знак работает везде, где работает форма, в том числе в позиции
типа: `&String`, `&T`, `&(Slice T)` и `&"литерал"`.

В аргументе вызова можно заимствовать временное значение, в том числе выбранное
через `if` или `match`: `(println (if ready &"готово" &"ожидание"))`.
Создаётся только выбранное значение; оно живёт до конца принимающего вызова и
освобождается один раз после него. Вложенный вызов освобождает свои временные
значения отдельно. Если `try` или выход из цикла пропускает принимающий вызов,
созданные для него временные значения не теряются и не освобождаются повторно.
Если `break` выносит заимствованное временное значение из цикла, у которого
нет внешнего вызова-получателя, компилятор отклоняет это (`SL0300`), а не
продлевает время жизни до конца функции.
Это не разрешает `return` внутри аргументов и не добавляет раскрутку при trap.

Reference- или slice-аргумент держит память заимствованной до конца принимающего
вызова, даже если исходный alias больше не упоминается в блоке следующего
аргумента. Поздний аргумент не может передать эту память во владение, изменить
её или взять исключительное заимствование поверх раннего разделяемого.
Передача `&mut T` параметру `&T` этого не обходит. Разделяемые чтения и
независимые поля остаются совместимыми; после вызова заимствование заканчивается,
если память не держит другое живое заимствование. Блок или цикл не может вернуть
ссылку на именованного владельца, который заканчивается внутри него: это `SL0300`,
а не скрытое продление жизни или клонирование (`D-187`).
Запрет возвращать ссылку или slice из функции действует и после подстановки
типов: generic-функция с результатом `T` не обходит его, если `T` стал ссылкой.

Длинная запись остаётся законной: `(& x)` — это по-прежнему заимствование,
потому что знак, открывающий список, операнд которого этот список и
заканчивает, — голова списка. Отсюда единственное место, где короткое
написание значит другое: список, в котором лежит ровно один заимствованный тип,
скобки сохраняет — `(Fn ((& String)) i64)` против `(Fn (&String &String) bool)`.

`|)` — третья строка: он закрывает все списки, которые ещё открыты, до самого
верхнего уровня, и пишется там, где стояла бы стопка закрывающих скобок.
Только до верхнего уровня — и это осознанно: закрыватель, применимый внутри
тела, молча оборвал бы `match`, написанный строкой раньше, а так всё, что за
ним, оказывается на верхнем уровне, где ждут объявление и отвергают на месте.
По той же причине он диагностику не ослабляет, а усиливает: потерянная `)`
раньше проглатывала все объявления ниже и всплывала одним `SL0004` в конце
файла, а `|)` сводит глубину к нулю, так что потеря не выходит за объявление, в
котором написана. `|` завершает токен везде, где встречается, поэтому `(c d|)` —
это имя и закрыватель. `slopium fmt` ставит `|)` там, где хвост объявления
длиннее трёх скобок.

`$` — вторая строка той же таблицы: он открывает список, который закрывается
там же, где закрывается форма, внутри которой он написан, и правоассоциативен —
`(a $ b c)` это `(a (b c))`, а `(a $ b $ c d)` это `(a (b (c d)))`. Цепочка
однооперандных обёрток пишется в том порядке, в каком вызовы происходят, а не в
том, в каком закрываются скобки. Знак перед `$` относится ко всему, что за ним:
`(note $ & $ disagreement left right)` это `(note (& (disagreement left right)))`.
`$` нужна форма вокруг и что-нибудь после, и первым элементом формы он быть не
может — там стоит голова; каждый из трёх случаев отвергается с `SL0007`.
`slopium fmt` `$` не ставит и не убирает: какую группировку человек имел в виду,
из дерева не восстановить (`D-150`).

Три знака — `'`, `` ` `` и `,` — заняты, но не раскрываются ничем: они
отложены под макросы, и попытка написать любой из них отвергается с `SL0006`,
а сообщение говорит, для чего знак держат.

`<<` и `>>` составляют функции и берут столько, сколько им дали:
`((<< f g h) x)` — это `(f (g (h x)))`, справа налево, в том порядке, в каком
читается вложенный вызов; `((>> f g h) x)` — та же цепочка в порядке, в каком
всё происходит. Применённая на месте композиция раскрывается ещё в парсере, то
есть стоит ровно столько же, сколько вложенный вызов: два прямых вызова и ни
одной аллокации. Оставленная значением — становится замыканием, и захватываются
только те операнды, которые локальные: функцию верхнего уровня замыкать не надо
(`D-139`).

```lisp
(fn leftward ((n i64)) -> i64
  ((<< double increment) n))

(let composed (<< double increment))
```

Операнды — имена. То, чем становится неприменённая композиция, замыкается по
ним, а замыкание захватывает имена (`D-102`), так что композиция чего-то
безымянного — это одно `let` до того, чтобы её можно было написать. Композиция
одной функции — это она сама; композиция ни одной — отказ; и каждый операнд
берёт ровно один аргумент, потому что композиция передаёт по цепочке одно
значение.
Перечисление, ни один вариант которого ничего не несёт, представляется своим
тегом: одно машинное слово, которое копируется, а не передаётся во владение, —
ничего не выделяется, не освобождается и не клонируется (`D-140`). Именно это
позволяет сравнивать такие значения через `=` и `!=`, и именно поэтому сравнение
их не съедает:

```lisp
(enum Status
  Pending
  Done
  Failed)

(let status (Status:Done))
(if (= status (Status:Done)) (report status) (retry status))
```

Заимствование такого перечисления указывает на слот с тегом, а не на блок в
куче. `match` и `clone` через `&Status`, `&mut Status`, поле заимствованной
структуры или результат `get-ref` читают тег из этого слота; связывание поля
через `&mut` позволяет заменить его через `set`, как и любое скалярное поле.

Правило — на перечисление целиком, а не на вариант. У `Option` вариант `None`
ничего не несёт, а `Some` несёт, поэтому `Option` сохраняет то представление,
которое было у всех перечислений: какой вариант лежит в значении — это вопрос
времени выполнения, на который отвечает `match`. Перечисление, которое что-то
несёт, сравнивать через `=` по-прежнему нельзя, и отказ теперь указывает на
`match`.

`match` работает не только по агрегатам: целое, байт из строки, `bool` — всё,
что может назвать литеральный образец, сопоставляется так же, а лестница из
`if`, сравнивающих одно значение с набором констант, — это `match`, записанный
длинным способом. Последняя ветка связывает имя: у целого слишком много
значений, чтобы перечислить их все, поэтому одна ветка обязана отвечать за
остальные.

```lisp
(fn escaped ((byte i64)) -> String
  (match byte
    (34 "\\\"")
    (92 "\\\\")
    (10 "\\n")
    (13 "\\r")
    (9 "\\t")
    (other (if (< other 32) (unicode-escape other) ""))))

(const com1-data 0x3F8 : u16)

(fn describe ((reading &Reading)) -> i64
  (match reading
    ((Reading:Retry attempt) when (> (clone attempt) 3) 0)
    ((Reading:Retry attempt) (clone attempt))
    ((Reading:Silent) (- 0 1))))

(fn doubled-at ((stop i64)) -> i64
  (let mut n 0)
  (loop
    (set n (+ n 1))
    (when (= n stop)
      (break (* n 2)))))

(fn scores () -> (Map String i64)
  (let mut table (map-new hash equals) : (Map String i64))
  table)
```

Константы могут вычисляться из других констант: целочисленная арифметика,
битовые операции, сравнения, `if`, `and`/`or` и целочисленный `as` выполняются
при компиляции. Ссылки вперёд и импортированные константы допустимы; циклы
зависимостей запрещены даже в невыбранной ветке. Все ветки проверяются по типам,
но арифметика выполняется только в выбранных: деление на ноль в невыбранной
ветке не мешает сборке. Переполнение или недопустимый сдвиг при вычислении
обязательного значения дают `SL0201`, без переноса вычисления в runtime.

```lisp
(const page-size 4096 : u64)
(const capacity (* page-size 4) : u64)
(const selected (if (> capacity page-size) capacity (/ 1 0)))
```

Литеральные строки, `f64` и `unit` по-прежнему допустимы. Одна функция с
аннотацией `comptime` может вычисляться и при компиляции, и в обычном runtime:

```lisp
(fn (comptime) bytes-for ((count u64) (width u64)) -> u64
  (let size (* count width))
  size)

(const fixed-size (bytes-for 16 4))
; (bytes-for runtime-count 4) в обычном коде остаётся обычным вызовом.
```

В `const` результат обязателен при компиляции: ошибки не превращаются в
runtime-вызов. Функцию можно передавать как обычное функциональное значение.
Первый поднабор: негенерические целочисленные, `bool` и `unit` параметры и
результаты, неизменяемые `let`, блоки, условия и прямые вызовы других
`comptime`-функций. Проверяется всё тело, даже невыбранные ветки; циклы между
константами и функциями запрещены. Это не гарантия отсутствия переполнений
при любых входных данных: арифметика проверяется при фактическом вычислении.

Вычисления со строками и `f64`, мутация, циклы, рекурсия, косвенные вызовы,
аллокации, заимствования и внешний I/O пока не входят в этот поднабор.
Сканирование и вычисление имеют отдельные бюджеты по миллиону шагов;
вычислитель ограничен 128 вложенными выражениями и 64 активными вызовами,
включая тела функций. Превышение любого предела даёт `SL0201` со стеком мест
вызова, а не зависание сборки. Изменение тела функции учитывается в кеше
зависимых модулей. Это стартовый поднабор, не окончательный предел `comptime`.

Если ошибка вычисления и её инициатор находятся в разных модулях, связанные
сообщения сохраняют собственный файл и позицию. Текстовая диагностика показывает
путь другого файла, а LSP ведёт к нему, не подставляя позицию из текущего буфера.


Аргументы и операнды вычисляются слева направо: прочитанное значение
сохраняется, даже если следующий аргумент меняет ту же переменную. Например,
после `(let mut n 10)` выражение `(+ n (do (set n 100) 5))` даёт `15`, а не
`105`. Передача владеющего значения по-прежнему перемещает его, а не клонирует;
сохранение значения ссылки не создаёт копию того, на что она указывает.

Объявление можно снабдить аннотацией: это список между словом объявления и его
именем, и таких списков может быть несколько. Слот заканчивается на имени —
атоме у `fn`, `struct`, `enum` и `const` и строке у `extern` и `test` — поэтому
ничего из того, что объявление умело писать раньше, не стало двусмысленным
(`D-122`). У `export` и `take` слота нет: они не вводят имени. Аннотаций четыре:
`comptime` — возможность чистого скалярного вычисления при компиляции,
`inline` — подсказка оптимизатору, что тело стоит копировать в вызывающих,
`deprecated` — предупреждение в каждом месте использования, с необязательным
сообщением, и `target` — объявление собирается только под один таргет. Ни одно
из этих слов нигде больше не занято: смысл у них есть только в слоте, так что
переменную можно назвать `inline`. Аннотация не на том объявлении, неизвестное
имя, лишний аргумент и повтор — отказ по имени.

`target` — это вся условная компиляция, какая есть в языке (`D-136`).
Объявление, помеченное триплетом, входит в сборку только тогда, когда выбран
этот триплет, и убирается до того, как его кто-либо типизирует: ни один проход,
ни один бэкенд и ни одна диагностика не видят кода, который никто не
компилирует. Слот есть у всех шести форм, поэтому так помечается не только `fn`,
но и `const`, `struct`, `enum`, `extern` и `test`.

Слово именно `target`, а не `cfg`: оно проверяет ровно одно — триплет, записанный
так же, как его печатает `slopium targets` и как его принимают `[build] target`
и `--target`. Никаких `any`, `all`, `not` и пространства фич нет и не обещано;
расширить аргумент позже можно, аннотации это позволяют.

Плата за это одна и она известна: невыбранное объявление никогда не
типизируется и может тихо сгнить. Зато имя, объявленное только под другой
таргет, — это не просто «неизвестное имя»: компилятор помнит, что он убрал, и
говорит, под какой таргет оно объявлено.

```lisp
(fn (inline) blend ((a i64) (b i64)) -> i64
  (* (+ a b) 2))

(fn (deprecated "вызывайте `parse-line`") parse ((s &String)) -> i64 0)

(fn (target "x86_64-unknown-linux-gnu") architecture () -> String "x86-64")

(fn (target "aarch64-unknown-linux-gnu") architecture () -> String "aarch64")

(const (deprecated) retry-limit 3)
```

Слот несёт и поле структуры — аннотация пишется перед именем, там же, где её
несёт всякое объявление с ключевым словом:

```lisp
(struct Reading
  (((deprecated "читайте `celsius`") degrees i64) (celsius i64)))
```

Предупреждение `SL0800` выдаётся на каждом чтении, конструировании и образце,
где поле названо, — а запись идёт через образец, так что четвёртого места нет.
Это та миграция, которая случается на практике: запись в порядке, а уходит одно
её поле; пометить весь тип значило бы предупреждать на каждом упоминании
здорового типа, и предупреждение перестали бы читать. У параметра слота нет, у
варианта перечисления его негде разместить, а `inline` для поля бессмыслен — все
три отвергаются по имени (`D-152`).

Использование `deprecated` — это предупреждение, а не ошибка: программа
собирается, а `slopic` печатает `warning[SL0800]` и выходит с нулём. У
устаревшего имени есть срок жизни: оно живёт до следующей мажорной версии — до
1.0 её роль играет минорная, — а политика целиком записана в
`docs/language.md`, и предупреждение на неё указывает. Слот несут
все шесть форм объявления, в том числе те, к которым сегодня не подходит ни
одна аннотация: механизм и есть смысл этой версии — `repr` для чужой записи и
форма обработчика прерывания придут вместе с целью, которой они нужны
(`D-110`), а после заморозки новую форму добавить нельзя, новую аннотацию —
можно.

Изменить значение внутри структуры можно через исключительное заимствование:
`match` по `&mut ...` связывает каждое поле как `&mut ...` этого поля, а
такое имя — это место, которому `set` присваивает, роняя то, что там лежало
(`D-120`). Поэтому `map-insert` и `set-add` пишут в контейнер, а не пересобирают
его:

```lisp
(struct Counter ((count i64) (label String)))

(fn bump ((counter &mut Counter)) -> unit
  (match counter
    ((Counter :count count :label label)
      (set count (+ (clone count) 1))
      (set label "bumped"))))
```

После `(set label "bumped")` тот же binding `label` указывает на новое значение:
его можно сразу читать, клонировать или передавать дальше как borrow. Это также
верно для полей `List`, `Option` и вложенных структур; старый владелец освобождается
ровно один раз. Скалярные поля по-прежнему заимствуются через адрес своего слота.

`set` пишет только в поле, которое разобрал сам `match`: ни имя из
разделяемого заимствования, ни параметр типа `&mut T` местом не являются.
Прочитать поле — это `clone`, как и через `&...`; вынести значение из него
нельзя, потому что это заимствование, а не владение.

Числовые обновления можно записывать короче (`D-177`):

```lisp
(let mut count 10)
(+= count 3)
(-= count 1)
(*= count 2)
(/= count 4)
(%= count 5)
(++ count)
(-- count)
```

Все формы возвращают `unit`; `++` и `--` увеличивают или уменьшают целое на
единицу, без разных префиксных и постфиксных результатов. Первые четыре формы
принимают также `f64`, а `%=` работает только с целыми. Типы не преобразуются
неявно, переполнение целых и деление на ноль проверяются как раньше.

Менять можно те же имена, что и через `set`: изменяемую локальную переменную
или поле, связанное через `&mut`-разбор. Для поля чтение старого числа выполняется
автоматически. Правая часть вычисляется один раз после чтения старого значения:
при начальном `count = 10` форма `(+= count (do (set count 100) 5))` оставит
`15`. Эти формы не атомарны и не разрешают запись через обычный `&mut T`
параметр или индекс коллекции.

Заимствовать заимствование нельзя — ни как значение, ни как тип. `(& (& x))`
не говорит ничего сверх `(& x)`, а `&&T` — это тип, которого нет ни у одного
значения, поэтому отказ приходит там, где это написано, а не на каждом вызове
объявления, куда оно попало. Обобщение, добравшееся до той же формы, отвергается
там, где выбран экземпляр: параметр `&T`, у которого `T` стал `&String` из-за
более раннего аргумента, просит `&&String`, и это `SL0200` на аргументе.

Регистр устройства — это байт, половина слова или слово по фиксированному
адресу, и добраться до него — единственное в языке, что компилятор не может
доказать безопасным. Поэтому это пишется словом: `(Ptr T)` — сырой указатель,
а `volatile-read`, `volatile-write`, `ptr-offset` и преобразование `as` в
указатель и обратно живут внутри `(unsafe ...)`:

```lisp
(fn set-bits ((port (Ptr u8)) (mask u8)) -> unit
  (unsafe (volatile-write port (bit-or (volatile-read port) mask))))
```

Указывать можно только на скаляр, `ptr-offset` считает элементы, а не байты.
`unsafe` не отключает ни проверки границ, ни проверки переполнения (`D-031`) и
не наследуется телом `lambda`: он говорит ровно одно — компилятор перестал
доказывать, что адрес куда-то указывает. Подробнее — в
[`docs/security.md`](docs/security.md).

Заимствовать можно и безымянное значение, если это аргумент вызова:
`(println &"hello")` и `(println &(concat &"task #" &(from-i64 id)))`
пишутся как написаны. Временное живёт до возврата из того вызова, которому его
передали, и там же освобождается; поэтому позиция аргумента — единственная, где
это разрешено: `(let text &"x")` отвергается, потому что освобождать было бы
негде, и диагностика предлагает дать значению имя.

Граница C закрыта списком, и он такой (`D-065`, `D-124`). Внутрь: любой целый
тип, `f64`, `bool`, `(Ptr T)`, `&String` как NUL-терминированный `const
char *` и `&(Slice T)` как указатель и длина. Внутрь с правом записи:
`&mut (List T)` и `&mut (Array T N)` — указатель на элементы и их число,
которые C заполняет, но не переразмечает. Наружу: `&mut i64`, `&mut u64`,
`&mut f64` и `&mut (Ptr T)` — out-параметр, слот которого целое машинное
слово, поэтому узкие целые и `bool` отвергаются поимённо. И `(Fn (…) …)` над
скалярами — указатель на функцию, в позиции аргумента обязан быть именем
верхнеуровневой `fn`: `lambda` не переходит, потому что это блок с окружением,
а указателю на функцию окружение носить негде. Возвращается `unit`, скаляр,
`(Ptr T)` или `String`, которой владеет вызывающая сторона. Агрегат по значению
не переходит ни в одну сторону.

```lisp
(extern "hal_fill" (hal-fill (into &mut (List i64))) -> unit)
(extern "hal_divmod" (hal-divmod (value i64) (by i64) (rest &mut i64)) -> i64)
(extern "hal_apply" (hal-apply (step (Fn (i64) i64)) (value i64)) -> i64)
```

Ввод и вывод — это библиотека, а не язык: `std:io`, `std:string`, `std:process`
и `std:fs` написаны на Slopium поверх `extern` (`D-063`). Библиотека — два
пакета: `core` — то, что доступно программе без libc (`Option`, `Result`,
`string`, `builder`), а `std` — это `core` плюс то, чему нужна операционная
система: `io`, `process`, `fs`, `time` и `random`.

### Форматирование заимствованных значений

`std:fmt` экспортирует `Display`, `write` и `render`; без libc тот же протокол
доступен через `core:fmt`. Он использует обычные статические реализации и не
заставляет компилятор угадывать, как показать поля пользовательского типа:

```lisp
(take std:builder Builder)
(take std:fmt Display write render)
(take std:io println)

(struct Ticket ((number i64) (title String)))

(impl Display Ticket
  (fn fmt ((value &Self) (out &mut Builder)) -> unit
    (match value
      ((Ticket :number number :title title)
        (write out &"ticket ")
        (write out number)
        (write out &": ")
        (write out title)))))

(fn main () -> i32
  (let ticket (Ticket :number 42 :title "готово"))
  (let text (render &ticket))
  (println &ticket)
  (println &text)
  0)
```

`write` принимает сначала `&mut Builder`, затем `&T` и дописывает в буфер;
`render` принимает `&T` и возвращает собственную `String`. Поля borrowed
`match` уже являются ссылками — повторный `&` им не нужен. Обычные аргументы
по-прежнему заимствуются явно; автоматического клонирования, печати полей или
нового синтаксиса у обычных вызовов здесь нет. Литеральный `format` описан ниже.

Готовые реализации есть для `String`, `bool`, всех восьми целых типов и `f64`.
Строки сохраняют байты, включая NUL; `u8` форматируется десятичными цифрами,
а не как сырой байт. Для `unit` и пользовательского типа реализации по
умолчанию нет. `Display` для `bool` пишет `true`/`false`, но прежние
`print-bool`/`println-bool` сохраняют `1`/`0`.

Для stderr есть такие же обобщённые `std:io:eprint` и `eprintln`.
`flush()` сбрасывает stdout, `eflush()` — stderr: обе возвращают
`Result unit core:io:Error` с `Operation:Flush`. Ошибка сохраняет код ОС;
прерывание не скрывается повтором, а сброс может блокировать. Нулевой
`completed` при ошибке flush не гарантирует, что ничего не было отправлено.
`std:process:spawn` и `capture` сбрасывают оба потока перед созданием ребёнка;
ошибка сброса отменяет запуск.

Для логов в Docker pipe есть отдельный `std:io:log`: `out(&String)` и
`err(&String)` возвращают `Result unit Error`, добавляют LF и делают ровно одну
запись. Сообщение — до 4095 байт без CR/LF; нарушение лимита или встроенный перевод
строки отвергаются до вывода. NUL и старшие байты сохраняются. Успешные записи
не перемешиваются между процессами в Linux pipe/FIFO, но для файла или сокета
такой гарантии нет. Короткая запись возвращает фактический `completed` без повтора.
Это не очередь логов и не вывод с deadline: блокирующий дескриптор может ждать.
Не смешивай буферизованный `print` и такие записи без предварительного `flush`.

`std:io:print` и `println` теперь обобщённые функции с ограничением `Display`.
Обычные вызовы со строками остаются законными, но значение функции без
контекста типа нужно уточнить:

```lisp
(let printer println : (Fn ((& String)) unit))
```

Ввод и поведение ошибок вывода не меняются. Обобщённая печать сначала собирает
`String`, даже если ей уже передали строку: это дополнительная работа, а не
обещание вывода без аллокаций. `write` переиспользует готовый builder;
форматирование `f64` всё ещё создаёт промежуточную строку. Float-реализация
остаётся в `core:float`: целочисленная программа не должна притягивать её код.
Форматирование текста не является сериализацией и не меняет правила владения
или структурного `clone`.

### Литеральный `format`

```lisp
(let text (format "ticket={}, ready={}" ticket true))
(let braces (format "{{{}}}" 42)) ; "{42}"
```

Это форма языка, а не импортируемая функция и не значение типа `Fn`. Шаблон
обязан быть литералом: `{}` берёт один аргумент, `{{` и `}}` дают скобки.
Escape-последовательности строки декодируются раньше правил шаблона. Непарные
скобки, непустые placeholders и несовпадение числа аргументов — `SL0100` с
исходными позициями, включая UTF-8 и `\xNN`. Динамических шаблонов, debug-режима,
precision/alignment и автоматической печати полей нет (`D-188`).

Только `format` адаптирует заимствование: именованное значение берётся как `&T`,
готовое `&T` используется как есть, а `&mut T` ослабляется до разделяемого доступа.
Владеющее выражение живёт как временное до конца операции. Неявного клонирования,
переноса именованного аргумента и `&&T` нет; обычный `println` всё ещё требует `&`.
В generic-функции нужен явно объявленный bound `Display`, даже если её не вызвали.

Все аргументы вычисляются по одному разу слева направо **до первого callback**,
затем placeholders дописываются слева направо. Поздний аргумент не может изменить
или переместить память, уже заимствованную ранним (`SL0300`): скрытого snapshot нет.
`try` может прервать операцию до callbacks; уже созданные владельцы освобождаются
один раз. `return` в аргументах по-прежнему запрещён. Локальный владелец, чей scope
закончился внутри аргумента, не получает скрытого продления жизни.

Результат — собственная runtime-строка через обычный builder. Это не макросы,
не сериализация и не обещание отсутствия аллокаций. Float-форматирование сохраняет
свои промежуточные строки; целочисленная программа не должна притягивать float-код.
Обычная зависимость от `std` даёт нужный `core:fmt`; при отсутствии или несовместимости
переданного библиотечного контракта компилятор выдаёт `SL0453`, а не ищет manifest.

`std:string` пишет число и в шестнадцатеричном виде: `hex-from-u64` — голые
цифры, `hex-prefixed-from-u64` — они же под `0x`. Ширина — это пол, а не
потолок: не хватает цифр — дополняются нулями, а значению, которому нужно
больше, ничего не обрезается; ноль означает естественную ширину. Буквы
заглавные — так этот язык пишет шестнадцатеричный литерал, поэтому
напечатанное можно вставить обратно в программу. Знаковое значение печатается
своим набором битов: `(hex-from-u64 (as u64 value) 16)` (`D-112`, `D-129`).

`std:process` умеет запускать ребёнка (`D-148`): `spawn` оставляет его вывод
там же, где вывод этой программы, — так нужно сборочному инструменту; `capture`
даёт ребёнку трубу и отдаёт назад её читающий конец. `wait` возвращает код
выхода — или `128` плюс сигнал для ребёнка, которого убили, и `127` для
программы, которую не удалось запустить: и то и другое печатает shell. `Child`
ничем не владеет — структура вокруг `i64` не имеет drop glue, — поэтому
дескриптор закрывает `defer`, написанный рядом с вызовом, который его открыл.
У ребёнка, унаследовавшего вывод, там `-1`, и закрыть его — ничего не делать,
так что строка пишется одна и та же.

В hosted C ABI добавлены `sl_rt_fd_close` и `sl_rt_fd_drop`: однократное
закрытие дескриптора с результатом и fallback cleanup, сохраняющий `errno` и
runtime error slot. После ошибки, включая `EINTR`, номер повторно не закрывается:
Linux уже мог отдать его другому ресурсу. `std:io:OwnedFd` (`D-194`) теперь задаёт
закрытый тип владельца: одно слово без отдельной heap-обёртки, без `Copy` и
`Clone`, с однократным закрытием при обычном выходе из области после `defer`.
Ноль — допустимый дескриптор, а не признак отсутствующего владельца. Перемещения
и контейнеры сохраняют владение; клонирование вложенного владельца и захват его
в `Fn` запрещены. Если следующий аргумент, поле или элемент прерывает вычисление,
уже вычисленные владельцы освобождаются, а принимающая операция не выполняется.
Целое число, конструктор структуры или cast не создают ресурс.
Приобретение, доступ к номеру и явное закрытие пока остаются приватными hooks SDK:
публичные операции появятся вместе с устойчивым контрактом ошибок I/O. Это ещё
не `std:net`; `Child` по-прежнему требует явного `defer`, стандартные потоки не
становятся собственностью программы, а panic/exit не запускают unwinding.
Подробности — в [runtime ABI](docs/runtime-abi.md#descriptor-close-primitives).

Аргументы переходят границу одним буфером из кусков, разделённых NUL, с длиной
рядом: списка строк в словаре `extern` нет, а склеить их — три строки поверх
`core:builder`. `argv[0]` добавляет runtime, поэтому вызывающий передаёт
аргументы, а не соглашение.

Аргумент — это то, что программе дали: `args-len` не считает имя, под которым
её запустили, `arg` его не нумерует и `args` его не содержит, поэтому
`(arg 0)` — первый аргумент, а не программа. Это на единицу меньше, чем `argc`
в C, где `argv[0]` — как раз программа: «дали ли мне аргумент» здесь
`(> (args-len) 0)`, а там `(> argc 1)`. Оба варианта компилируются, поэтому
разница написана.

`std:time:monotonic` и `std:time:realtime` возвращают `(Result i64 Error)` и
обе в наносекундах. Первая отсчитывает от точки, которая не двигается: две
таких отметки можно вычесть, а одна сама по себе ничего не значит. Вторая — от
1970 года, это метка времени, и она может уйти назад, когда часы поправят.
Наносекунды в `i64`, а не секунды в `f64`: `f64` перестаёт хранить подряд идущие
целые задолго до того, как до него дойдёт показание настенных часов (`D-147`).

`std:time:sleep` принимает длительность в наносекундах (`i64`) и возвращает
`(Result unit std:time:Error)`. Например, `(sleep 10000000)` ждёт 10 мс по
монотонным часам. Ноль — успешный no-op без syscall; отрицательное значение —
ошибка `EINVAL`. `EINTR` возвращается сразу: скрытых повторов и установки
обработчика сигнала нет. При успехе длительность уже прошла, но планировщик
может задержать возврат. Для повторов с общим бюджетом нужно заново вычислять
остаток от исходного абсолютного deadline; `sleep` не заменяет ожидание I/O
с cancellation через `std:io:wait` (`D-203`).

`std:random` — это `bytes`, которая возвращает `(Result (List u8) Error)` ровно
той длины, о которой попросили, и `number` — `(Result u64 Error)`. Ни зерна, ни
генератора здесь нет: программа получает то, что даёт ядро, а воспроизводимая
последовательность — это другая вещь, и она принадлежит тому, кому нужна.

```lisp
(take std:time monotonic)
(take std:random number)
(take std:result Result unwrap-or)

(let started (unwrap-or (monotonic) 0))
(let die (+ 1 (% (unwrap-or (number) 0) 6)))
```

`std:list` — это `map`, `filter`, `fold`, `find`, `sort-by` и четыре функции,
которые пишут в список: `insert`, `swap`, `clear` и `truncate`. Все четыре
берут `&mut (List T)` и возвращают `unit` — меняется тот список, который им
дали. `insert` принимает индекс от `0` до длины включительно (там он
дописывает), `swap` — два индекса внутри списка; индекс вне этого диапазона
завершает программу так же, как `get` за границей: плохой индекс — это ошибка
вызывающего, а не ответ, который ему можно дать. `clear` и `truncate` снимают
элементы через `pop`, поэтому каждый удалённый освобождается, а не забывается.

`sort-by` устойчива и сделана сортировкой слиянием по индексам, а полученная
перестановка применяется через `swap` (`D-146`): `O(n log n)` сравнений и не
больше одного обмена на элемент. Раньше это была сортировка выбором, которая
на каждой позиции сравнивала все оставшиеся пары и вынимала элементы через
`remove`; десять тысяч перемешанных чисел сортировались 3262 мс, а теперь — 21.

`map` и `fold` теперь обходят список за `O(n)` перемещений, не считая работы
переданной функции: сначала разворачивают исходный буфер на месте, затем снимают
элементы с конца. Функция по-прежнему получает элементы слева направо, по одному
разу и во владение; `fold` остаётся левой свёрткой. Неявного клонирования и
второго буфера исходных элементов нет; `map` выделяет только свой результат.
Пустой список не вызывает функцию, а возвращённый ею `Err` — обычное значение,
не команда прервать
обход. Это не меняет `filter`: удаление отвергнутых элементов там всё ещё может
стоить квадратичного числа перемещений (`D-181`).

### Байтовые буферы и ошибки I/O

`std:bytes` (`core:bytes` без ОС) даёт ограниченный переиспользуемый `Buffer`
(`D-195`). Это байты, а не UTF-8: нули и значения `128..255` сохраняются буквально.

```lisp
(take std:bytes new reserve append-string append-byte to-string)
(take std:io Error)
(take std:result Result)

(fn example () -> (Result String Error)
  (let mut buffer (try (new 4096)))
  (try (reserve &mut buffer 1024))
  (try (append-string &mut buffer &"hello\0"))
  (try (append-byte &mut buffer 255))
  (Result:Ok (to-string &buffer)))
```

`new` принимает явный лимит от нуля до `max-size()` (`9223372036854775800`)
и пока не выделяет backing words. `size` — длина данных, `capacity` — уже
инициализированная доступная ёмкость, `limit` — максимальная разрешённая длина.
`reserve` принимает желаемую полную ёмкость, а не добавку; округление до слова
может дать больше запрошенного, но публичная ёмкость не превышает лимит.
Скрытый запас аллокатора не считается доступными байтами.

`clear` обнуляет длину, `truncate` сокращает её; оба сохраняют хранилище, но
**не стирают данные безопасным образом**. `byte-at` возвращает `i64` от 0 до 255
и вызывает panic вне логической длины, даже если в запасе ещё есть старые байты.
`Clone` независимо копирует и сохранённое хранилище; `to-string` создаёт отдельную
неизменяемую копию, не представление памяти буфера.

`new`, `reserve`, `truncate`, `append-byte` и `append-string` возвращают `Result`.
Некорректный аргумент даёт `InvalidInput`, превышение лимита — `ResourceLimit`;
ошибка не меняет содержимое или ёмкость. Неверные вручную созданные поля `Buffer`
и нехватка памяти runtime остаются panic, а не восстанавливаемой ошибкой.

`std:io` реэкспортирует из `core:io` данные `Error`, `Operation`, `ErrorKind`.
Ошибка хранит операцию, категорию, исходный код ОС `raw-code` и число уже
обработанных байтов `completed`, без готовой строки. Ноль в `raw-code` означает
локальную ошибку; положительное значение сохраняет причину ОС. Локальные ошибки
буфера имеют операцию `Buffer` и `completed = 0`. EOF не является ошибкой.
Обычные `Result` и структуры по-прежнему аллоцируются: отсутствие роста прогретого
буфера не означает отсутствия аллокаций у всей операции.
В текущем замере `append-byte`/`append-string` в готовое хранилище стоят одну
аллокацию `Result`, `clear` — ноль, снимок 4 КиБ — три аллокации. Обычный Clone
сохранённого хранилища 4 КиБ делает десять аллокаций с ростом списка; это не
дешёвое разделяемое представление. Воспроизводимая проверка —
`scripts/bytes-cost-check.sh`, подробности — `bench/byte-storage/2026-12-27.md`.

Это основа будущего I/O, а не уже открытый сетевой API. Чтение/запись дескрипторов,
классификация `errno`, отмена и deadlines сюда не добавлены; приватные hooks
`OwnedFd` и прежние ошибки `fs`/`process` не изменены.

`std:builder` (в `core` — `core:builder`) собирает строку из многих кусков.
`concat` выделяет новую строку и копирует обе стороны, поэтому накопление через
`(set out (concat &out &piece))` копирует всё написанное раньше на каждом
куске, и документ из десяти тысяч записей стоит суммы собственных префиксов.
Билдер пишет куски в растущий буфер; готовый `String` создаётся один раз в
`build`, с одним копированием накопленных байтов (`D-145`, `D-167`):

```lisp
(take std:builder new write-str write-i64 write-byte build)

(fn lines ((count i64)) -> String
  (let mut out (new))
  (let mut index 0)
  (while (< index count)
    (write-str &mut out &"item ")
    (write-i64 &mut out index)
    (write-byte &mut out 10)
    (set index (+ index 1)))
  (build out))
```

Это `new`, `write-str`, `write-byte`, `write-i64`, `write-u64`, `size` и
`build`. Всё, что пишет, берёт `&mut Builder` и возвращает `unit`; `build`
забирает билдер целиком: возвращённая строка владеет новой памятью, а буфер
билдера освобождается после копирования. Число
`write-i64` и `write-u64` кладут цифрами прямо в буфер, без промежуточной
строки или списка цифр. Старшие цифры выводятся первыми через рекурсию глубиной
не более 20 вызовов, включая полный диапазон `u64` и минимум `i64` (`D-166`).
Память для цифр отдельно не выделяется; сам буфер по мере роста всё ещё может
перевыделяться. Дробное идёт через `write-f64` из `std:float` — там, где уже
живёт десятичный форматтер (`D-097`), который создаёт промежуточную строку.

Буфер хранит восемь байтов в одном слове `(List u64)` и от нуля до семи
оставшихся байтов в скалярном хвосте (`D-167`). `write-byte` добавляет слово
в список только после восьмого байта, а `write-str` делает один вызов упаковки
на каждый непустой кусок и один `push` на каждое завершённое слово. Ёмкость
списка по-прежнему растёт геометрически. `size` считает логические байты;
завершающий NUL строки в него не входит. Пустые куски, NUL, UTF-8 и байты
вне ASCII сохраняются без изменений. Обычные `(List u8)` остаются списками
машинных слов — это изменение только builder.

Поля `Builder` изменились несовместимо: вместо `bytes: (List u8)` теперь
`words: (List u64)`, `tail: u64` и `used: i64`. Имя типа и все функции выше,
включая `std:float:write-f64`, сохранены. Прямую сборку старого значения:

```lisp
(Builder :bytes (list (as u8 65) (as u8 0)))
```

нужно заменить созданием через функции:

```lisp
(let mut out (new))
(write-str &mut out &"A\0")
```

| Старое обращение к полям | Замена |
| --- | --- |
| Длина `bytes` | `(size &out)` |
| Забрать байты через pattern `Builder :bytes` | `(build out)`, затем `byte-at` из `std:string` |
| Читать байты через общий borrow поля | `(build (clone out))`, затем `byte-at`; это глубокий clone и копирование |
| Произвольно менять `bytes` через `replace` | Собрать новый builder через функции записи |

Нового заимствованного байтового списка без копирования нет. При необходимости
обычный `(List u8)` можно заполнить из готовой строки; он снова занимает слово
на байт. Поля остаются доступными, но ручная сборка обязана сохранять
`used >= 0`, `len(words) = floor(used / 8)` и нулевые неиспользованные биты
`tail`. Первый байт слова находится в его младших восьми битах. Функции builder
проверяют эти условия и переполнение до изменения буфера; некорректное
состояние завершает программу со статусом 101. Обычный `clone` независимо
копирует список слов и скаляры; `drop` освобождает принадлежащие структуре
поля. После обновления инструментария проекты нужно пересобрать: изменились
интерфейс модуля и контрольная сумма bundled `core`.

Упасть намеренно — это `std:panic` (в `core` он называется `core:panic`):
`(panic сообщение)`, `(assert условие сообщение)` и `(unreachable)`. Все три
завершают программу статусом 101 — тем же, которым её завершает переполнение
или выход за границу, — и печатают сообщение в stderr. Поймать это нельзя:
`Result` несёт отказ, на который вызывающая сторона может ответить (`D-087`), а
это другой случай. Каждая возвращает `unit`, потому что типа «никогда» в языке
нет, поэтому panic пишется там, где стоит оператор, а не там, где ждут значение
(`D-130`).

`std:test` — это то, что говорит падающий тест. `test` отвечает `bool`, и
harness печатает имя и вердикт, поэтому два разошедшихся значения иначе
теряются; `equal-i64`, `equal-u64` и `equal-text` сравнивают ровно как `=` и при
расхождении оставляют записку:

```text
test main:сумма ... FAILED: expected 42, got 41
```

Это не assert, и именно поэтому они разные функции: упавший assert завершает
программу, а набор тестов, останавливающийся на первом отказе, сообщает об
одной проблеме за прогон.

Ничто в ней не завершает программу за вас: конец ввода, нечисловая строка,
отсутствующий аргумент или переменная — это `None`, а отказ файловой операции —
`Err` с `errno` (`D-087`). Единственное, что завершает, — `std:panic`, который
для этого и написан и которого надо попросить.

Пакет объявляет `std = { toolchain = true }` в манифесте; одиночный файл получает библиотеку сам, `--no-std` её отключает,
а `--freestanding` даёт вместо неё `core`.

Дополнительные программы находятся в [`examples/`](examples/):

- `fibonacci.slp` — функции и рекурсия;
- `ownership.slp` — move, borrow и clone;
- `lists.slp` — homogeneous lists;
- `structs.slp` — структуры;
- `enums.slp` — enum payload и exhaustive match;
- `match.slp` — boolean/integer match;
- `modules-demo/` — multi-file modules, generics, bundled `std` и owned list;
- `ctf-license-check/` — готовая reverse CTF-задача с TCP/Docker deployment.

Нормативное описание языка: [`docs/language.md`](docs/language.md).
Архитектура компилятора: [`docs/architecture.md`](docs/architecture.md).
Контракт diagnostics: [`docs/diagnostics.md`](docs/diagnostics.md).
Формат пакета и хранилище: [`docs/packaging.md`](docs/packaging.md).
Модель безопасности: [`docs/security.md`](docs/security.md).
ABI рантайма (версия 1): [`docs/runtime-abi.md`](docs/runtime-abi.md).
Компактный builder использует `sl_rt_builder_pack_words` для записи в заранее
подготовленные слова и `sl_rt_string_from_words` для новой owned строки.
Оба входных буфера заимствованы; готовая строка владеет собственной памятью.

## Neovim

Редактор проверяет модуль в контексте проекта, а не требует `main` в каждом
открытом файле. Без manifest доступен bundled `std`; такая проверка не заменяет
сборку executable. Ошибка загрузки проекта, lockfile или зависимости показывается
как ошибка контекста, а не как каскад неизвестных функций. LSP не скачивает пакеты.
Переход в std открывает реальный read-only исходник из checksum-keyed store.
Открытие проекта через симлинк не лишает новый несохранённый модуль импортов:
LSP сопоставляет файлы по физическому пути, но возвращает диагностику и переходы
на URI открытого буфера, включая пути с пробелами и Unicode. Для такой проверки
не нужно создавать сам файл, его подкаталог или lockfile.
Переход по пути модуля в `take`, например `std:io:wait` или `httplop:lib`,
открывает начало исходного файла; переход по импортированному имени — его
объявление. Это работает и в незавершённом `take`, если модуль уже известен
проекту. Генерировать ctags или скачивать зависимости при клике не нужно.

Текст diagnostics у строк включён только для Slopium; глобальные настройки других
языков не меняются. Отключение в настройке shipped-плагина:

```lua
require("slopium").setup({ diagnostics = { virtual_text = false } })
```

Без готового LSP проект проверяется через `slopium check --read-only` с JSON
диагностикой: сеть и запись `Slopium.lock` запрещены. Локальный store/cache может
пополняться bundled-байтами. Для явного пути есть `vim.g.slopium_manager` или
`setup({ manager = "/path/to/slopium" })`; для отдельного файла остаётся `slopic`.
Несохранённые изменения проверяет LSP, fallback — только сохранённый файл.

В репозитории есть локальный плагин с раздельной подсветкой форм, функций,
типов, параметров, bindings, полей и enum constructors, Lisp-aware отступами,
semantic completion/navigation через `slopium-lsp`, дополнением через
`nvim-cmp`, fallback `omnifunc` и project-aware diagnostics после сохранения,
если LSP недоступен.

Дополнение учитывает контекст курсора: внутри `(take std:io …)` предлагаются
только экспорты `std:io` без префикса модуля, после квалифицированного пути —
только члены этого пространства имён, в позиции типа — типы, у поля — поля
структуры, а в выражении — локальные и импортированные имена по набранному
префиксу. Локальные переменные, параметры и привязки шаблонов соблюдают
область видимости и затемнение; подсказки остаются доступны, даже пока форма
не закрыта или файл ещё не прошёл семантическую проверку (`D-193`).

```sh
./scripts/install-nvim.sh
nvim examples/fibonacci.slp
```

Плагин устанавливается локальными симлинками в стандартный Neovim `site/pack`
и, если обнаружен lazy.nvim, в его каталог specs. Править существующий
`init.lua` или загружать сетевую зависимость не требуется.
Плагин автоматически запускает `slopium-lsp`, найденный рядом с toolchain или
в `PATH`. Для полной поддержки достаточно запустить Neovim из `nix shell .`,
установить toolchain или один раз выполнить `cargo build --workspace`.

```vim
:SlopiumCheck
```

Команда доступна и с LSP, и без него. Готовый сервер отвечает за diagnostics;
после его отключения или неудачного запуска автоматически возвращается
project-aware проверка сохранённых файлов; вне проекта используется `slopic`.
При повторном подключении сервера
fallback останавливается; запоздавший результат не попадает в изменённый,
переименованный или закрытый buffer.

Удаление: `./scripts/uninstall-nvim.sh`. Подробности:
[`editors/nvim/README.md`](editors/nvim/README.md).

Декларативная альтернатива этому скрипту — `programs.slopium.neovim.enable` из
`homeModules.default`; тогда плагин берётся из store, а не из рабочего дерева.
Одновременно держать оба способа не нужно: сначала
`./scripts/uninstall-nvim.sh`, потом rebuild.

## Ограничения

- только Linux glibc: x86-64 и AArch64;
- release-бинарь стрипается и лишён символов; для отладки нужна dev-сборка,
  которая символы и line tables сохраняет;
- вырезаются только недостижимые функции runtime; неиспользуемые функции самой
  программы линкер пока не выкидывает — для этого нужна секция на функцию и в
  своём объекте (следующий шаг);
- debug info ограничен line tables: breakpoint по `файл:строка`, пошаговое
  выполнение и backtrace работают, но описания расположения переменных нет,
  поэтому `print x` в GDB недоступен;
- имена функций в backtrace показываются в mangled-виде (`sl_fn_<hex>`),
  так как DWARF генерирует ассемблер по ELF-символам;
- register allocator не разрезает live interval, поэтому значение держит
  регистр и на тех участках, где ни разу не упоминается;
- ссылки и borrowed slices нельзя возвращать или хранить в aggregates и
  коллекциях;
- целое любой ширины занимает машинное слово, поэтому `(List u8)` — это восемь
  байт на элемент; упаковка — отдельная задача с измерением перед ней;
- нет `dyn`, generic `impl`, associated types и stable FFI;
- девять слов зарезервированы и не могут быть именами: `async`, `await`,
  `for`, `format`, `macro`, `define-syntax`, а `usize`, `isize` и `f32` — ещё
  и как имена типов. Попытка ввести такое имя — ошибка `SL0101`, которая
  говорит, для чего слово придержано. `format` уже работает как форма, но
  именем объявления всё равно не является;
- dependency graph поддерживает path, bundled-toolchain, git и registry;
  подписи пакетов и `slopium publish` — v0.4.5;
- опубликованный пакет может зависеть только от своего registry и toolchain:
  ни `path`, ни `git`, ни чужой индекс (`SL1032`);
- workspace разрешает участников по отдельности, поэтому два участника с
  требованиями, выбирающими разные версии одного пакета, — ошибка, а не общий
  подбор;
- два backend — прямой codegen для System V AMD64 и для AAPCS64; сборка под
  aarch64 требует cross-`cc`, а запуск на x86-64-хосте — `qemu-aarch64`;
- object writer не пишет DWARF, поэтому сборка с `--debug` идёт через
  системный ассемблер;
- переходы на x86-64 всегда кодируются 32-битным смещением, без relaxation:
  `.text` выходит примерно на 6% больше, чем у ассемблера, при том же коде;
- на AArch64 проверка переполнения ветвится на trampoline в конце `.text`, и
  условная ветка достаёт ±1 МиБ: `.text` больше этого не соберётся. Это ошибка
  ассемблера во время сборки, а не неверный код.

Это намеренно небольшой, но сквозной AOT compiler. Новые возможности
добавляются после стабилизации соответствующих compiler/runtime interfaces.


## Проверка внешних JSON/HTTP-пакетов

`jsonlop` и `httplop` остаются отдельными библиотеками, не частью `std`.
Фикстура `tests/codecs/` закрепляет полные Git-коммиты и digest архивов.
После сборки `slopic` и `slopium` явная интеграционная проверка запускается так:

```sh
python3 scripts/codec-check.py --target x86_64-unknown-linux-gnu --profile dev
```

Первая загрузка требует сети; дальнейшие тесты используют временный store и
frozen-lock. Для AArch64 нужны GNU cross-toolchain и QEMU. Обычная офлайн-проверка
`python3 scripts/codec-check-test.py` проверяет только защитные условия harness,
а не заменяет выполнение пакетов. Подробности — `tests/codecs/README.md`.

CI запускает этот гейт для обеих GNU-архитектур в dev/release; итоговая проверка
`codecs` блокирует публикацию контейнеров при сбое или пропуске части матрицы.
Обычный `scripts/verify.sh` запускает только офлайн-проверки самого harness.

Конкретные generic-типы в полях обычных структур и enum (например,
`Option<bool>` или `Result<String, i64>`) используют те же типы, что параметры
функций: создание, чтение и вложенные сопоставления не требуют обходных типов.

`try` работает и внутри обобщённых функций: `(Result T E)` больше не требует
ручного `match` только из-за параметров типа. Тип ошибки должен точно совпадать
с типом ошибки возвращаемого `Result`; успешные типы могут различаться.
Неявного преобразования ошибки или клонирования нет, `defer` и освобождение
владельцев сохраняют прежний порядок.

Отдельный пакет `jsonlop` предоставляет строгие типизированные обязательные и
необязательные поля, JSON Pointer-пути и накопление ошибок валидации. Это API
библиотеки, не новые формы языка; закреплённый пример — `tests/codecs`.

Внешний пакет `httplop:read` предоставляет инкрементальный HTTP-reader:
`request` / `response` создают состояние, `feed` принимает проверяемый диапазон
`[start, end)` строки и возвращает число использованных байтов и событие
`Need` / `Message` / `Closed`, `eof` сообщает конец входа. Суффикс следующего
сообщения остаётся в исходной строке вызывающего кода: достаточно передвинуть
`start`, не копируя pipeline. Бинарные тела, chunked/trailers, контекст HEAD,
лимиты и ошибки EOF проверяются через отдельный consumer; гейт запускает
88 JSON-, 113 HTTP- и 19 consumer-тестов в каждом target/profile. Reader —
чистый разбор входа, не сокетный HTTP-клиент и не управление deadline.


## Однократный I/O дескрипторов

`std:io` теперь даёт `pipe`, `close`, `read`, `write` (`D-196`). У `Pipe` два
независимых владельца `reader` и `writer`; оба конца создаются с `NONBLOCK` и
`CLOEXEC`. `close` потребляет владельца даже при ошибке и не повторяет syscall.
Обычный выход из области закроет оставшиеся владельцы автоматически.

`read` дописывает в `std:bytes:Buffer` и возвращает `Result ReadOutcome Error`:
`NoOp` для нулевого запроса, `Eof` после положительного запроса без данных или
`Data` с фактическим ненулевым числом байтов. `write` принимает borrowed String,
смещение и длину и возвращает фактическое число записанных байтов. Оба вызова
делают одну попытку: частичный результат, `WouldBlock` и `Interrupted` не прячут
retry. Нулевой write — успешный no-op; нулевой прогресс непустой записи — ошибка
`WriteZero`. Нули и старшие байты сохраняются без UTF-8-преобразований.

```lisp
(take std:io Pipe ReadOutcome pipe close read write println)
(take std:bytes new to-string)
(take std:result Result)

(fn main () -> i32
  (let ends
    (match (pipe)
      ((Result:Ok value) value)
      ((Result:Err _) (return 1))))
  (match ends
    ((Pipe :reader reader :writer writer)
      (when (not
              (match (write &writer &"abc" 0 3)
                ((Result:Ok count) (= count 3))
                ((Result:Err _) false)))
        (return 1))
      (when (not
              (match (close writer)
                ((Result:Ok _) true)
                ((Result:Err _) false)))
        (return 1))
      (let mut bytes
        (match (new 64)
          ((Result:Ok value) value)
          ((Result:Err _) (return 1))))
      (match (read &reader &mut bytes 64)
        ((Result:Ok state)
          (match state
            ((ReadOutcome:Data _) (println &(to-string &bytes)))
            (_ (return 1))))
        ((Result:Err _) (return 1)))))
  0)
```

Ошибка содержит операцию, категорию, исходный положительный OS-код и `completed`.
Локальные ошибки диапазона имеют код `0`. Перед syscall весь запрос проверяется;
такой отказ не меняет содержимое или ёмкость. Ошибка syscall чтения не публикует
байты, но уже увеличенная инициализированная ёмкость может сохраниться. Аллокации
`Result`, ошибок и reserve остаются обычными; OOM по-прежнему panic.

Запись в закрытый pipe возвращает `Closed`, не устанавливая глобальный SIGPIPE
handler. Временная маска касается только вызывающего Linux-потока; подробности
pending-сигнала и fail-closed поведения описаны в `docs/runtime-abi.md`.
Ожидание выбирается импортом `std:io:wait`, описанным ниже; однократные операции
`std:io` не получают скрытых retry. Старые ошибки `fs` и `process` не мигрируют.


## Ожидание I/O, отмена и абсолютный deadline

`std:io:wait` экспортирует `read`, `write`, `write-all`, `readable`, `writable`
(`D-197`). Read и write ждут/повторяют interrupted/would-block попытки, но могут
вернуть частичный положительный результат. Только `write-all` завершает весь
диапазон или возвращает ошибку с суммарным `completed`, не повторяя уже отправленный
префикс. `readable`/`writable` ждут готовности, не читая и не записывая данные;
HUP на read-конце не теряет последние байты перед EOF.

Два последних аргумента — borrowed `Option OwnedFd` и `Option i64`: отмена и
абсолютный `CLOCK_MONOTONIC` deadline в наносекундах. `None` отключает политику.
Для отмены передайте read-only конец отдельного pipe; его уникальный writer
закройте или отпустите там, где инициируется отмена. HUP остаётся sticky, bytes
сами по себе не отменяют ожидание и не вызывают busy loop. Неподходящий endpoint
возвращает ошибку. Внешние dup/inheritance могут удерживать дополнительные writers
и задерживать HUP до их закрытия.

Для непустой операции наблюдаемая отмена важнее expiry, а expiry — новой I/O
попытки. Дедлайн не сбрасывается после EINTR или короткой записи; ошибки часов
возвращаются явно. Это обычные OS timeouts, не hard-real-time гарантия. Валидный
нулевой запрос не ждёт и не проверяет cancellation/deadline. Ошибка waiting
read/write указывает внешнюю операцию; локальные Cancelled/TimedOut имеют raw0.

```lisp
(take std:io OwnedFd Pipe Error pipe println)
(take std:io:wait write-all)
(take std:option Option)
(take std:result Result)

(fn no-cancel () -> (Option OwnedFd)
  (Option:None))

(fn no-deadline () -> (Option i64)
  (Option:None))

(fn send () -> (Result unit Error)
  (let cancel (no-cancel))
  (let deadline (no-deadline))
  (match (try (pipe))
    ((Pipe :reader reader :writer writer)
      (write-all &writer &"hello" 0 5 &cancel &deadline|)

(fn main () -> i32
  (match (send)
    ((Result:Ok _)
      (println &"sent")
      0)
    ((Result:Err _) 1)))
```

В примере оба конца закрываются при выходе из области. Для конечного ожидания
передайте `Some` с проверенным абсолютным значением на основе `std:time:monotonic`,
а не относительной длительностью. Модуль зависит от `std:io`, но не реэкспортируется
из него: имена короткие, направление зависимости остаётся односторонним.


### DNS с deadline и отменой

`std:net:wait:resolve` получает IPv4/IPv6 endpoints через управляемый
resolver-процесс (`D-199`), не блокируя worker внутри `getaddrinfo` без контроля.
Аргументы — borrowed hostname, числовой порт, borrowed `Option OwnedFd` для
отмены и borrowed `Option i64` с абсолютным monotonic deadline, как у
`std:io:wait`. Один бюджет учитывает ожидание помощника, запуск, lookup и ответ.
Отмена предшествует истечению времени; `None` явно отключает соответствующую
политику. Отрицательный deadline, hostname с NUL, длина вне 1..255 и порт вне
0..65535 отклоняются. Ошибка возвращается как `ResolveError`, не как `errno`.

Успех — `Result (List Endpoint) ResolveError`: `Endpoint` содержит `Ip` и порт.
Порядок системного resolver сохраняется, точные дубликаты удаляются; больше 64
адресов — ошибка, а не усечение. `ResolveError` разделяет категорию, signed
`EAI_*` и системную причину для `EAI_SYSTEM`; timeout/cancel имеют оба кода 0.
На процесс допускается один помощник, включая ожидающего reap. Родитель не
меняет disposition сигналов; автоматический SIGCHLD-reap не поддерживается.

Для последнего pending helper есть `std:net:wait:reap(cancellation, deadline)`:
его вызывает код quiescence/shutdown с оставшимся бюджетом, без нового lookup.
Успех подтверждает cleanup; отмена или timeout сохраняют учёт помощника.

Resolver сам по себе не обещает таймаут всего HTTP-запроса. Числовой TCP описан
ниже; для общего прохода DNS → адреса есть `std:net:wait:dial` с тем же deadline.
Публичный raw FD-конструктор, потоки и изменение владения `OwnedFd` не добавлены.


### Числовой TCP

`std:net` предоставляет `listen`, однократный `accept`, `local`, `peer` и
`shutdown`; `std:net:wait` — ожидающие `accept` и `connect`. Listener и stream —
тот же неклонируемый `std:io:OwnedFd`. Для байтов используются уже существующие
`std:io`/`std:io:wait`, для явного закрытия — потребляющий `std:io:close`.

`Endpoint` содержит `Ip` и порт. У `listen` порт 0 выбирает свободный порт,
который затем возвращает `local`; у `connect` допустимы только 1..65535.
`ListenOptions` явно задаёт `backlog` (1..2147483647), `reuse-address` и
`reuse-port`. IPv4 и IPv6 раздельны, IPv6 всегда V6ONLY; IPv4-mapped IPv6
отклоняется, DNS внутри числового `connect` не вызывается.

Все операции возвращают `Result` с обычным `core:io:Error`: операция, категория,
raw-код и прогресс. Параметры ожидания — borrowed cancellation endpoint и
borrowed абсолютный deadline, как у `std:io:wait`. Ошибки локальной проверки,
отмена и timeout имеют raw 0; системная причина сохраняется до cleanup.
`connect` выдаёт владельца только после подтверждения установленного соединения,
а не просто после writable readiness. Новые FD сразу NONBLOCK и CLOEXEC.

`shutdown(&fd, Shutdown:Write)` завершает отправку, не закрывая владельца;
партнёр дочитывает отправленные байты и затем получает EOF. Это не flush,
не drain и не обещание идемпотентности. Завершение области по-прежнему только
закрывает FD. Пример с IPv4/IPv6, бинарными байтами, half-close, отменой и
проверкой адресов: `tests/projects/pass/net-tcp/src/main.slp`.


### Соединение по hostname

`std:net:wait:dial(host, port, cancellation, deadline)` возвращает
`Result OwnedFd std:net:DialError` (`D-202`). Числовой `connect` остаётся
отдельным: имена короткие, DNS не спрятан в операции над `Endpoint`.

```lisp
(take std:net:wait dial)
(take std:net DialError)
; host — &String, cancellation — &(Option OwnedFd),
; deadline — &(Option i64) с абсолютным monotonic-значением.
(let connected (dial host 8080 cancellation deadline))
```

Один deadline учитывает управляемый DNS и **все** последовательные попытки
TCP: он не пересоздаётся для каждого адреса. Первый успешный адрес возвращает
владельца, неудачный сокет закрывается перед следующей попыткой. Отмена,
timeout, InvalidInput, ResourceLimit и Interrupted прекращают перебор сразу;
если адреса закончились, сохраняется последняя I/O-причина. Это последовательный
fallback, не Happy Eyeballs: медленный первый адрес может потратить весь бюджет.

`DialError:Resolve` хранит `ResolveError` с отдельными `EAI_*`/system-кодами,
`DialError:Connect` — обычный `core:io:Error`. Порт вне 1..65535 отклоняется до
DNS как Connect/InvalidInput с нулевыми raw-кодом и прогрессом. Для байтов
используйте `std:io:wait`, передавая тот же deadline дальше: успешное соединение
ещё не означает завершённый HTTP-запрос. После отмены/timeout idle-cleanup
помощника остаётся явным через `reap`, без скрытого неограниченного ожидания.
Рабочий пример IPv4/IPv6: `tests/projects/pass/net-dial/src/main.slp`.
