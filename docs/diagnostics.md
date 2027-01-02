# Diagnostic contract

Compiler diagnostics are emitted as human-readable text by default and as one
JSON object per stderr line with `--diagnostic-format json`.

Every `D-nnn` cited below is an entry in [`decisions.md`](decisions.md), the
project's decision log.

Every diagnostic contains the compatibility fields `severity`, `message`,
`file`, `span`, and `help`, plus a stable `code`. Optional `labels`, `notes`,
and `suggestions` enrich newer consumers without breaking clients that ignore
unknown fields. Suggestions carry a byte span, replacement text, explanation,
and applicability.

A related label carries its own local byte span and message. Its optional
`file` names another source; when absent, the primary diagnostic's `file`
applies. Package analysis resolves each label against its own source before
removing virtual concatenation offsets. Text diagnostics include a foreign
label's path before its line and column; same-file labels retain their old
shape. No diagnostic code changes with this additional location metadata.

The language server publishes each related location under that file's URI and
converts its byte offsets using that source's text, preferring an open document
over the workspace snapshot. Without foreign source text it omits that related
location rather than inventing a range in the primary document. The compiler
message and primary diagnostic remain available.

Every code below is **frozen**: a code never changes its meaning, a new check
gets a new code, and a retired check's code is not reused, so what a reader
once learned a code meant stays true. The freeze binds codes rather than
ranges — the families are how the codes read, and a family that runs out of
numbers continues in a fresh range written down here, because a stable code
that moves is not stable (`D-071`). This document is the registry. Each half
is also a table in code — `codes::ALL` in `crates/slopic-core/src/diagnostic.rs`
for the compiler, `codes::ALL` in `crates/slopium-manifest/src/codes.rs` for
the manager — and a test holds each table and the codes listed here to exactly
the same set, so a code raised and never documented fails it the same way a
code documented and never raised does.

Code families are stable:

- `SL00xx`: lexer and S-expression parser, and the reader's abbreviation table
  between them — `SL0006` for a sigil that is reserved rather than built, whose
  note says what the character is kept for, and `SL0007` for an abbreviation
  with nothing to expand (`D-149`). `SL0003` covers `|)` written where nothing
  is open, and `SL0004`'s help names it beside `)` (`D-151`);
- `SL01xx`: declaration and expression shape, and `SL0101` for a word that is
  reserved rather than defined, whose note says what the word is kept for
  (`D-107`, `D-108`, `D-109`, `D-110`, `D-125`). It is raised wherever a
  program would introduce the word — a declaration, a binding, a parameter, a
  field, a variant, a generic parameter, an import alias — and where `usize`,
  `isize` or `f32` is written as a type, so a reserved type name answers with
  the reservation rather than as an unknown type;
- `SL02xx`: name resolution, types and required constant evaluation;
- `SL03xx`: ownership and borrowing, and `SL0301` for a raw-pointer operation
  written outside an `unsafe` block;
- `SL04xx`: pattern matching and entry/test rules;
- `SL05xx`: target and ABI backend, and `SL0502` for a function whose code
  is longer than a conditional branch on the target can reach (`D-155`);
- `SL06xx`: compiler I/O and external toolchain;
- `SL07xx`: internal compiler errors;
- `SL08xx`: **warnings** — a program that compiles, about which the compiler
  has something to say. `SL0800` is a use of a declaration somebody annotated
  `deprecated` (`D-122`), and its help points at the deprecation policy in
  `docs/language.md` (`D-157`): the name lives until the next major version,
  and its removal turns a use into an ordinary `SL0200`.

Every family but the last is a refusal. A warning carries `severity` of
`warning` rather than `error`, renders as `warning[SL08xx]`, and leaves the
compilation successful: `slopic` prints it and exits `0`. Which compilation
reports a given warning is decided by what it was asked to build — a warning
about a dependency's own source belongs to the dependency, and when `slopium`
builds one object per module, only the module being compiled reports its own.
So a build prints each warning once, and a module whose object was already
fresh prints nothing.

The compiler's codes, complete:

- `SL0001`: an unknown string escape;
- `SL0002`: an unterminated string literal;
- `SL0003`: a closing parenthesis — `)` or `|)` — with nothing open;
- `SL0004`: an unclosed list;
- `SL0005`: expression nesting deeper than the parser descends;
- `SL0006`: a reserved sigil;
- `SL0007`: an abbreviation with nothing to expand;
- `SL0100`: invalid declaration or expression syntax, including malformed literal
  `format` templates and argument counts;
- `SL0101`: a reserved declaration name, including the implemented `format` form;
- `SL0200`: a name resolution or type error;
- `SL0201`: a required initializer or `comptime` function has an unsupported
  expression/signature, a constant/function dependency cycle, exceeds evaluation
  bounds, or an evaluated integer operation would trap (`D-178`, `D-179`);
  required-call failures label the originating constant and bounded call sites;
- `SL0300`: an ownership or borrowing error, including a borrowed temporary
  that would leave a loop with no receiving call (`D-126`, `D-185`), an access
  conflicting with an earlier call argument, or a reference to local storage
  that ends before its receiving call (`D-187`);
- `SL0301`: a raw-pointer operation outside an `unsafe` block;
- `SL0400`: a pattern matching error;
- `SL0401`: an invalid program entry point;
- `SL0450`: a module resolution or visibility error;
- `SL0451`: a dependency graph or manifest dependency error;
- `SL0452`: a generic declaration or instantiation error;
- `SL0453`: a standard-library language-item contract error;
- `SL0500`: an unsupported compilation target;
- `SL0501`: an unsupported target ABI operation;
- `SL0502`: a function too large for the target;
- `SL0600`: a compiler input error;
- `SL0601`: a compiler output error;
- `SL0602`: an external toolchain error;
- `SL0700`: an internal compiler error;
- `SL0800`: a use of a deprecated declaration.

Static traits use the existing code meanings (`D-184`). Malformed declaration,
prototype, bound or unsupported method annotation shapes are `SL0100`.
Required receiver, method-set and exact signature mismatches are `SL0200`;
existing borrow escape/conflict rules remain `SL0300`. Canonical ownership,
privacy and exposing private required types use `SL0450`. Unknown bounds,
unsatisfied declared capabilities, ambiguous method function values and
duplicate concrete implementations use `SL0452`. Duplicate/signature failures
label the previous implementation or required method, and obligation failures
label the bound; source spans survive specialization and package remapping.

Structural `Clone` (`D-191`) uses `SL0452` for missing evidence in a generic
clone or owned lambda capture, unsatisfied canonical bounds and attempted user
implementations. Definition-time failures point at the cloned argument or the
capture, even in an unused generic body. An incompatible canonical core trait
or copy-helper contract uses `SL0453`. Existing scalar no-op and borrowed-capture
refusals retain their previous codes and spans.

`SL10xx` belongs to the project manager rather than the compiler, and is plain
text rather than JSON — `slopium` reports one error and exits. `SL12xx` is the
manager's **warning** family, which renders as `warning[SL12xx]` on standard
error and leaves the command running:

- `SL1200`: a manifest sets a key this toolchain does not know, and the key is
  ignored (`D-128`). It is raised for the manifests of the workspace being
  acted on and for no others, because a dependency's manifest is the
  dependency's business — the same rule `SL08xx` follows about a dependency's
  source.

A code marks **a refusal about something somebody wrote** — a manifest field, a
dependency entry, a selection, a graph that cannot exist — which is a thing to
look up. It does not mark a failure to *do* something: `cannot read
'/x/Slopium.toml': No such file or directory` is the operating system's own
explanation, and a number in front of it would add nothing. Uncoded manager
messages are that kind, deliberately (`D-071`).

- `SL1001`: an archive entry names a path outside the package;
- `SL1002`: an archive entry is not a file or a directory;
- `SL1003`: an archive holds more than one package;
- `SL1004`: an archive is malformed;
- `SL1010`: a stored archive does not match the digest it is filed under;
- `SL1011`: a package or a registry index is not held locally and cannot be
  fetched — `--offline` forbids it, or no source this toolchain has can;
- `SL1012`: a vendored copy does not match its checksum;
- `SL1020`: a `git` command could not be run, or failed;
- `SL1021`: a fetched package uses submodules, which this toolchain does not
  fetch;
- `SL1022`: a pinned commit no longer archives to the digest the lock records;
- `SL1023`: a git reference names no commit in the repository;
- `SL1030`: a registry a manifest or a lock names is not configured, or its
  index is not one this toolchain can reach;
- `SL1031`: one package name is required from two different sources (`D-038`);
- `SL1032`: a published package depends on something it may not — a directory,
  a repository, or a registry it names by a local nickname (`D-054`);
- `SL1033`: a fetched package's manifest disagrees with the index entry that
  selected it (`D-055`), including feature definitions and inactive optional
  edge sources, requests and optionality (`D-204`);
- `SL1034`: a downloaded archive does not hash to what the index published;
- `SL1035`: every version that would satisfy a requirement is yanked;
- `SL1036`: an index file is malformed;
- `SL1037`: an index or a package could not be fetched;
- `SL1040`: a registry has `trusted-keys`, and a package from it is unsigned;
- `SL1041`: a signature by a trusted key does not verify the package it is
  filed with (`D-056`);
- `SL1042`: a package is signed by a key that is not in `trusted-keys` — which
  is also what a publisher's key rotation looks like, so the message names the
  key to add;
- `SL1043`: a version is already in the index, and an index line is append-only
  (`D-059`);
- `SL1044`: the Nix bridge cannot fetch a locked source. It is thrown during
  evaluation rather than printed by `slopium`, because that is where the
  refusal happens (`D-061`).

The manifest, the workspace, the graph, the lock, the build, and the fixer:

- `SL1050`: a dependency entry names no source, or names several;
- `SL1051`: a git dependency's reference is wrong — two of `branch`/`tag`/`rev`,
  or a reference with no repository to take it from;
- `SL1052`: `workspace = true` cannot be satisfied — there is no workspace, no
  entry to inherit, or a source is named alongside it;
- `SL1053`: a manifest field is missing or has the wrong shape, including a
  package with no `entry` where a module to start from is needed, or invalid
  feature definitions/requests (unknown names, cycles, overlapping module owners
  or entry-module gating);
- `SL1054`: a `[source.*]` table in `.slopium/config.toml` is incomplete or
  points at nothing;
- `SL1055`: a manifest names an edition this toolchain does not have; the
  message names the ones it does, and points at the value (`D-158`);
- `SL1060`: the selection is ambiguous or contradictory — `--workspace` with
  `--package`, or several members and neither;
- `SL1061`: a named package is not a member of this workspace;
- `SL1062`: a package sits inside a workspace without being listed in
  `[workspace] members`;
- `SL1063`: `members` is malformed, names a directory that is not there, or two
  members share a name;
- `SL1070`: a dependency cycle;
- `SL1071`: the key in `[dependencies]` is not the name of the package found
  there (`D-040`);
- `SL1072`: one name is required at two versions;
- `SL1073`: no published version satisfies a requirement;
- `SL1074`: two packages define `[language-items]` (`D-041`);
- `SL1075`: a replaced or vendored package is missing, or is a different
  package;
- `SL1076`: a git package declares a `path` dependency (`D-051`);
- `SL1077`: the toolchain source is named for something other than a bundled
  package — they are `core` and `std` (`D-082`);
- `SL1078`: a lock entry needs a checksum and has none;
- `SL1080`: `Slopium.lock` is malformed;
- `SL1081`: `Slopium.lock` is a format version this toolchain does not write;
- `SL1082`: `--locked` was given and the lock would have to change;
- `SL1090`: the compiler and the manager disagree about the protocol version;
- `SL1100`: a `c-sources` entry is absolute or leaves the package;
- `SL1101`: `[build] linker-script` is absolute or leaves the package;
- `SL1102`: a `[target."<triple>"] modules` entry names no file, leaves the
  package, or is absolute;
- `SL1110`: a file `slopium fix` cannot mend whole — a moved name has no
  current spelling that keeps the program's meaning, or the package does not
  depend on the `std` the fix would take the name from. The file is left
  exactly as it was (`D-160`).

Resolution is spread over two families: `SL103x` keeps the registry errors that
happen during resolution, because a stable code that moves is not stable
(`D-071`).

`SL0700` reports a failed internal consistency check, such as MIR verification
or an optimizer analysis that did not settle within its bound. It is never
caused by the source being wrong, only by a compiler bug, and should be
reported as one. MIR verification runs in debug builds and whenever
`SLOPIUM_VERIFY_MIR=1` is set, so a release compiler can be checked without
paying for the analysis by default — with one exception: the check that every
terminator names a block that exists runs in every profile, because the release
optimizer indexes blocks by those targets and a bad one is a panic rather than
a diagnostic (`D-132`).

Compile-fail fixtures store expected codes and primary byte/line spans
separately from rendered stderr. Intentional snapshot updates require:

```sh
SLOPIUM_UPDATE_SNAPSHOTS=1 cargo test -p slopic-core --test compile_fail
```

Literal `format` (`D-188`) reports template syntax/count errors as `SL0100`,
missing referent implementations or generic bounds as `SL0452`, and a missing
or incompatible supplied formatting library as `SL0453`. Borrow conflicts and
escaping owners remain `SL0300`; statement-only `return` keeps its existing
refusal. Literal diagnostics map decoded braces to their original source ranges,
including byte escapes and non-ASCII text. The form does not add a code family.

Editor diagnostics use the open file's package context (`D-189`). `SL0401` still
applies to a real executable entry, not every helper or standalone editor module.
Manifest/dependency/lock/I/O failures are published as context failures instead
of a dependency-free cascade. Existing stable codes are retained where supplied;
an OS context failure does not receive an invented refusal code. Bundled related
locations and definitions name readable store sources with source-text ranges.


### Sealed descriptors

`D-194` uses the existing code families: `SL0300` refuses construction and record
patterns for the sealed canonical `std:io:OwnedFd`, with the attempted expression
or pattern span. `SL0452` refuses direct or transitive cloning and owned `Fn`
captures; unbounded generic evidence stays separate from ordinary consuming
functions. `SL0453` reports a malformed or foreign SDK declaration, incompatible
private descriptor hooks, or an FD-bearing SDK export, at its declaration span.
`SL0200` continues to reject unsupported C parameter and result types; naming a
private runtime symbol grants no ownership permission. No diagnostic code is
renumbered or reused.


`SL0453` also rejects malformed `D-196` public descriptor SDK signatures,
generic replacements, extern substitutions and exports of private byte-I/O
hooks. `D-197` applies the same checks to the five canonical `std:io:wait`
functions and the private wait bridge. Wrong ownership, generic replacements,
extern substitutions and exported private wait aliases remain `SL0453` at their
declaration spans; a familiar function name alone grants no permission.
