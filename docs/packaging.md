# Packaging

How a Slopium package becomes bytes, what those bytes are addressed by, and
where they are kept. This document is the specification: an implementation that
disagrees with it is wrong, and two implementations that agree with it produce
identical archives.

Every `D-nnn` cited below is an entry in [`decisions.md`](decisions.md), the
project's decision log.

## The freeze

What this document describes is version 1 of the package format, and version 1
is frozen: the archive's shape (`D-039`, `D-045`), the index layout (`D-052`)
and the signature statement
`slopium-package-v1` (`D-056`) do not change under it. A package published
today unpacks, verifies and builds under every later toolchain. The committed
archive under `tests/frozen` is that promise as bytes — an archive an older
toolchain published, which `scripts/publish-check.sh` consumes on every run
and never regenerates.

A later toolchain adds to the format rather than changing it, and the room to
add is already in it:

- a manifest key this toolchain does not know is reported and skipped
  (`D-128`, `SL1200`). That rule is itself part of the promise rather than a
  leniency: it leaves room for future manifest keys without changing the
  archive container. Package features are now known keys (`D-204`);
- an unknown field in an index entry is ignored (`D-052`), so an index can
  come to say more without an older client refusing to read it.

What the additive rule cannot carry takes a new number — a second signature
statement prefix, a higher lockfile `version` — and version 1 stays readable
beside it: what an older toolchain meets is a number it can name, never bytes
that changed meaning under it.

The command-line protocol between `slopium` and `slopic` is not part of the
format and stays internal at 1.0: `slopium` is the interface, and the pair
move their protocol freely (`D-002`, `D-159`).

## The archive

A package archive is a **ustar** tar file with every source of variation removed
(`D-039`, `D-045`). It is written by `slopium package` to
`target/package/<name>-<version>.sl.tar`.

Everything that could differ between two machines is pinned:

| field | value |
| --- | --- |
| entry order | sorted by path, byte order |
| `mtime` | `0` |
| `uid`, `gid` | `0`, with empty `uname` and `gname` |
| mode | `0644` for files, `0755` for directories |
| entry types | regular files and directories only |
| prefix | one top-level directory, `<name>-<version>/` |
| trailer | two zero blocks, padded to 10240 bytes |

There is no compression in the format. The digest is over the tar, so it can be
checked with `sha256sum` and two archives can be compared with `cmp`. A
transport is free to compress; that is a property of the transport, not of the
package.

Every directory on the way to a file is an entry of its own, so unpacking never
has to invent one and two archives of the same tree cannot differ over whether
a walk happened to report a directory. Empty directories carry nothing and are
not archived.

Paths longer than 100 bytes use ustar's 155-byte prefix field, split at the last
`/` that makes both halves fit. A path that cannot be split that way is an error
rather than a GNU extension header.

### What goes in

The manifest and the source tree. Left out, always:

- `target/` — build output;
- `.git/` — version control;
- `.slopium/` — this machine's configuration, including any vendoring;
- whatever `[source.*] directory` in `.slopium/config.toml` points at, because
  a vendored copy travels with the configuration that names it, and that stays
  behind;
- `Slopium.lock`, for a library. A library is built inside somebody else's
  graph and its own lock says nothing about how it will resolve there
  (`D-044`). An executable keeps its lock.

Everything else travels, which includes the C a package's `extern` declarations
need. `[package] c-sources` names those files, they are relative to the package
root and may not leave it (`SL1100`), and the default walk therefore always
carries them. An `include` that leaves one out is refused rather than published:
a package missing its C fails at every consumer's link, not at its author's.

`[build] linker-script` is carried the same way and refused the same way
(`SL1101`), and it sits in `[build]` rather than beside `c-sources` because the
two are not the same kind of thing (`D-117`). A package's C is additive: every
dependency's is compiled and linked, and a longer list is a correct answer. A
linker script describes one whole image, so a list of them would be a conflict —
and `[build]` is already the table read from the root package alone, which is
what makes a dependency's script ignored by construction rather than by a rule.
A missing script is worse than a missing C file, because the link succeeds with
the default layout instead of failing.

`[package] exclude` adds to that list; `[package] include` replaces the whole
question with an explicit answer. Giving both is an error — `include` already
says what the package is. `Slopium.toml` is always packaged; an archive without
a manifest is not a package, so `include` does not have to remember it.

Patterns match the path relative to the package root. `*` matches within one
path component and `**` matches across them, so `src/*.slp` is one directory's
modules and `**/*.slp` is all of them. Naming a directory takes everything under
it, which is what makes `exclude = ["notes"]` mean what it reads as.

```toml
[package]
name = "geometry"
version = "1.4.0"
source = "src"
exclude = ["benchmarks", "**/*.png"]
```

### What is refused

A symbolic link, hard link, device node or fifo, in the tree being packaged or
in an archive being read (`SL1002`). An entry whose path is absolute, contains
`..`, or is a file at the archive's top level (`SL1001`). An archive holding two
top-level directories (`SL1003`). A header that fails its own checksum, a
truncated archive, a size that runs past the end (`SL1004`).

A package is source text. Nothing in it should be able to write outside the
directory it is unpacked into, and the reader is written on the assumption that
somebody is trying.

## The store

Fetched packages live in `$SLOPIUM_HOME`, which defaults to
`${XDG_CACHE_HOME:-~/.cache}/slopium`. It is a cache in the strict sense —
deleting it costs a re-fetch and nothing else.

```
$SLOPIUM_HOME/
  archives/<digest>.sl.tar     the package: the exact bytes that were hashed
  store/<digest>/              its unpacked form, a convenience
  git/db/<name>-<hash>/        a bare repository, never checked out
```

The archive is the authority and the tree is derived from it. So:

- an archive is **verified before it is unpacked**, never after — bytes that
  fail their digest never get to write a file (`SL1010`);
- the archive is verified again every time the tree is used, because the tree
  is what a build reads;
- unpacking goes to a temporary directory and is renamed into place, so a build
  arriving halfway through another one's extraction sees the finished tree or
  nothing at all;
- files in the tree are left read-only, so nobody edits a package by accident.
  Directories stay writable: the point is not to make a stale checkout
  impossible to delete.

Archive, signature and checkout staging names include a process id, complete
wall-clock timestamp and a process-wide atomic sequence (`D-201`). Concurrent
writers in one process do not share staging paths even if the clock does not
advance or moves backwards. The sequence is not archive content, a signature
or a lockfile field; it does not affect reproducible package bytes. Publication
still renames the completed file/tree into place, with verification unchanged.
These names are not a security boundary against a writer to the same cache.

An archive already in the store is left exactly as it is. Its digest names its
bytes, so rewriting could only be a no-op — or a way to quietly repair a store
somebody has edited, which is the one thing verification exists to notice.

## Git dependencies

```toml
[dependencies]
geometry = { git = "https://example.com/geometry.git" }              # default branch
geometry = { git = "https://example.com/geometry.git", branch = "main" }
geometry = { git = "https://example.com/geometry.git", tag = "v1.4.0" }
geometry = { git = "https://example.com/geometry.git", rev = "0f2c1a9" }
```

Fetching runs `git` (`D-037`). A bare repository is kept per URL under
`$SLOPIUM_HOME/git/db/`, fetched with an explicit refspec so nothing depends on
how a particular git is configured, and never checked out. `GIT_CONFIG_GLOBAL`
and `GIT_CONFIG_SYSTEM` are held away from it: a `url.*.insteadOf` rule would
send a fetch somewhere the lock does not name.

The package itself is `git archive` of the resolved commit, read for its paths
and contents and for nothing else, then written back out through the ordinary
archive writer above (`D-050`). So a git package is the same kind of object as a
published one, addressed the same way, and its digest can be re-derived from the
repository by anyone.

**Resolution always pins a full commit.** A branch is how a commit is found
once, never what is recorded:

```toml
[[package]]
name = "geometry"
version = "1.4.0"
source = "git+https://example.com/geometry.git?branch=main#7c1e0a2f…"
checksum = "9b3f…"
dependencies = []
```

The reference the manifest asked for stays in the query and the commit is the
fragment (`D-049`). Keeping the reference is what lets a manifest that moves
from `branch = "main"` to `branch = "next"` disagree with its own lock; the
commit alone could not. A dependency naming the default branch records no query
at all.

A pinned dependency is **not resolved again**. Once the lock names a commit, the
branch is not consulted and `git` is not run — moving a branch does not move a
build, whether or not `--locked` was given. `--locked` says *do not write a new
lock*; the lock itself says *do not go looking again*.

Some consequences, each of them deliberate:

- a `version` requirement alongside `git` is **checked** against the fetched
  manifest, never used to select — there is one candidate, and it is the commit;
- two dependents naming one package from the same repository by different
  references is an error, the way two registries for one name is (`D-038`);
- submodules are not fetched in v0.4, and a fetched tree holding `.gitmodules`
  says so at resolve time (`SL1021`) rather than building something incomplete;
- a git package may not declare a `path` dependency (`D-051`). It is unpacked
  into the store, so a relative path from it would either escape the package or
  name a directory whose absolute path no lock could portably record.

## Registries

A registry is a directory that some file server serves. There is no protocol
beyond "fetch this path", which is why any file server — or a directory, or
`file://` — is one, and why no registry server lives in this repository.

```
index/<prefix>/<name>.json          one JSON object per line, one line per version
packages/<name>/<name>-<version>.sl.tar
```

`<prefix>` fans the index out by name length: `1/` for one-character names,
`2/`, `3/<first>/`, and `<first two>/<next two>/` beyond that. The index file is
JSON *per line* rather than one document, so publishing appends. A line that
cannot be read is an error naming the file (`SL1036`); an unknown field is
ignored, so a later format can add one without older clients refusing the index.

```json
{"name":"geometry","version":"1.4.0","dependencies":[{"name":"units","requirement":"^2"},{"name":"std","requirement":"^0.4","source":"toolchain"}],"checksum":"9b3f…","yanked":false,"signature":"ed25519:1a2b…:0b4c…"}
```

A dependency naming no `source` means **the registry the entry came from**
(`D-054`), never the consumer's default — that is what stops a package published
to an internal index from being made to reach a public one by how a consumer is
configured. `"source": "toolchain"` is the bundled library. Nothing else is
accepted yet.

### Naming one

```toml
[dependencies]
geometry = "^1.2"                                    # the `default` registry
physics = { version = "^2", registry = "internal" }
```

Registries are configured per checkout, and **this toolchain ships no registry
URL** (`D-053`):

```toml
# .slopium/config.toml
[registry.default]
index = "https://packages.example.com"

[registry.internal]
index = "file:///srv/registry"
```

An unconfigured registry — including `default` — is an error (`SL1030`), not a
download from somewhere nobody chose. `https://` goes through `curl` with a
fixed argument list no configuration can extend; a value with no scheme is a
path relative to the workspace root, because a local registry is a directory;
and `http://` is accepted only for a loopback host, since whoever answers a
plaintext index chooses what a first resolution pins.

The **index URL is the identity**, so the lock records it and never the local
name. Two developers who call one index by two names still produce one lockfile:

```toml
[[package]]
name = "geometry"
version = "1.4.0"
source = "registry+https://packages.example.com"
checksum = "9b3f…"
```

### Selecting a version

The registry is the first source that offers more than one version of a package,
so it is the first that makes selection mean anything. Selection is maximal with
backtracking (`D-036`): the newest version satisfying a requirement, and when
that leaves some other requirement unsatisfiable, an older one. A diamond whose
newest dependent needs a major nobody else accepts resolves to the older
dependent rather than failing.

Requirements come out of the index during the search, because downloading every
candidate to find out what it needs is the cost an index exists to avoid. What
gets built is checked against the archive: a package whose manifest disagrees
with the entry that selected it is refused (`SL1033`), and so is one whose bytes
do not hash to what was published (`SL1034`). The index is trusted to make
resolution fast and for nothing else (`D-055`).

A pinned dependency is not resolved again, exactly as for git — and a fully
pinned graph never reads an index at all, which is what lets `--offline` work
against a populated store.

A yanked version is not selected, but is still built when the lock already names
it: yanking is a statement about new resolutions, and a lockfile that stops
working when somebody edits an index is not a lockfile. A requirement whose only
candidates are yanked says so (`SL1035`).

### Deliberate limits in v0.4

- a published package depends only on its own registry and the toolchain
  (`D-054`). A registry name in a manifest is a local nickname and means nothing
  on the machine that fetched it, and a directory or repository is `D-051`'s
  problem again. All three are `SL1032`.
- two dependents naming one package from two sources is an error (`SL1031`),
  whether the disagreement is registry against registry, registry against git,
  or registry against path.
- a workspace resolves each member separately, so two members whose requirements
  select different versions of one package is an error rather than a joint
  solve. Requirements that overlap select the same version and are unaffected.

### Editing the manifest

```sh
slopium add geometry@^1.2               # from the default registry
slopium add geometry --git https://example.com/geometry.git --tag v1.4.0
slopium add helper --path ../helper
slopium remove geometry
slopium update                          # move every pin its source allows
slopium update -p geometry              # move exactly one
slopium update -p geometry --precise 1.3.0
```

`add` and `remove` edit `Slopium.toml` as text rather than reprinting it from
its parse: a manifest is something a person wrote, and a tool that reformats it
on every touch is one people stop using. The one form they will not touch is a
dependency written as `[dependencies.<name>]`, which they refuse rather than
half-edit.

`update` is what moves a lock, so `--locked` refuses it. `-p` throws away
exactly one pin and leaves the rest, which is what makes the lock's own diff the
proof of what moved.

`slopium package --index-entry` prints the index line for the archive it wrote,
which is what putting a package into a static tree takes. It is also where
`D-054` is enforced from the writing side: a manifest that depends on a
directory or a repository cannot become an index entry.

### A module that is a different file per target

There is no conditional compilation in the language, and the library's answer —
the `core`/`std` split — works because that split is a *dependency* rather than
a condition. It does not scale to a hardware abstraction layer with a file per
chip, so the manifest says what a module **is** for each target (`D-135`):

```toml
[target."x86_64-unknown-linux-gnu"]
modules = { arch = "src/arch/x86-64.slp" }

[target."aarch64-unknown-linux-gnu"]
modules = { arch = "src/arch/aarch64.slp" }

[target."riscv32-unknown-none"]
modules = { arch = "src/arch/riscv32.slp" }
```

```lisp
(take arch name pointer-bits)   ; the same line whatever is being built
```

The name is what makes it work. Selecting files alone would leave them named
after their paths — `arch:x86-64` and `arch:aarch64` — and a program would still
have to name the one it wanted, which is the problem this removes. Every file
any target names is out of the build unless the target naming it is the one
selected, and the file that *is* selected is compiled as an ordinary module,
checked and exported exactly like every other. The paths are relative to the
package root, as `entry` and `c-sources` are, and one that leaves the package or
names no file is refused as `SL1102` — a selection that quietly does nothing is
worse than one that is refused.

A triple this toolchain cannot build for needs no special case: its file is
simply never the selected one. That is what makes the table forward-compatible
with no version to check, and `D-128` covers the other direction — a toolchain
older than this key warns `SL1200` and carries on, building for the targets it
does know.

Each package's own table is read, not only the root's — unlike `[build] target`
and `[build] linker-script` beside it, which describe the one image being built
(`D-117`). A library with a module per chip is the case this exists for, and a
library is never the root.

The archive carries every target's file, because a package is one thing wherever
it is built. What a build leaves out is decided when it runs, not when it is
packaged.

### Optional package components

Package features select complete logical module subtrees and explicitly optional
dependency edges (`D-204`); they are not expression predicates or conditional
reexports. Modules not owned by a feature are always enabled. For example:

```toml
[dependencies]
transport = { version = "^1", optional = true }

[features]
default = []

[features.client]
modules = ["client"]
dependencies = ["transport"]
requires = ["wire"]

[features.wire]
modules = ["wire"]
```

A consumer requests `codec = { version = "^1", features = ["client"] }`.
`default-features = false` declines that dependency edge's default request.
Requests union across active incoming edges: one edge cannot turn off another
edge's request. Prerequisites only add features, must exist and must be acyclic.
Optional edges have no implicit feature names. Module ownership must not overlap,
and a feature cannot hide the entry module, including a logical target alias
of an explicit or implicit entry file. `client` includes `client:tests` but
not `client2`. Enabled modules cannot unconditionally import a disabled one.

Workspace members share activation and one lock; each compiles only its reachable
graph. An inherited dependency takes its source from `[workspace.dependencies]`
and adds member feature requests. Optionality belongs on the member's entry.
Decline inherited defaults on the workspace entry itself; a member cannot turn
them off. An absent member override preserves the workspace setting.

Disabled optional edges cause no source fetch or registry query. The archive,
store tree, digest and signature still cover the whole package, not a feature
variant. Index entries carry feature definitions plus dependency optionality and
requests, omitting ordinary defaults for backwards-compatible plain index bytes.
Before compilation, the selected manifest must agree with all that metadata,
including inactive edges, sources and requests.

Lock format 3 records sorted effective `features` for every active package. A
selection change can change the active graph and is a lock change. Format 2
remains readable for source/version pins but is not current: ordinary resolution
migrates it, and locked/frozen operations refuse migration. Locked resolution
rejects feature growth before following newly enabled optional edges, then
checks exact final activation so feature removal cannot be silently ignored.

Root selection flags on `build`, `check`, `run`, `test` and `tree` apply to the
members selected by `-p` or `--workspace`. `--features client,wire` is repeatable;
`--all-features` selects every named feature and conflicts with `--features`.
`--no-default-features` declines only the selected roots' defaults, never another
active incoming edge's request. Each named feature must exist in every selected
member. Unselected members retain defaults. An ordinary invocation without root
feature flags selects defaults again rather than replaying the previous CLI.

Non-default root intent is recorded separately from effective package features:

```toml
[root-features.codec]
features = ["client"]
default-features = false
```

These sorted tables distinguish explicit root intent from incoming edge unions;
absence means default requests. Frozen commands reject changes to either intent
or effective activation, even when two requests produce the same closure. LSP
and `check --read-only` reuse recorded root intent unless explicit feature flags
are supplied to the read-only check, and never write selection back. Archive and
source maintenance (`package`, `publish`, `vendor`, `verify`, `update`, `add`,
`remove`) preserve recorded root intent, without exposing root selection flags.
Formatting, fixing and cleaning do not resolve features or accept their flags.

### The edition a package is written in

```toml
[package]
name = "geometry"
version = "1.4.0"
edition = "2026"
```

`edition` names the edition of the language the package is written in
(`D-158`). Exactly one exists, `2026`, and nothing branches on it yet: the key
is there so that a later edition can change what a form means while a program
written today keeps compiling as what it was, which is the only thing that
makes a language change possible after 1.0 at all. A manifest naming no
`edition` is read as the first one, so a manifest written before the key
existed keeps meaning what it meant — and `slopium new` writes the newest,
because a new program starts from what the language is now.

An edition this toolchain does not have is refused (`SL1055`), the message
naming the ones it does and pointing at the value. That is the opposite of
what the next section does with a key nobody knows, and the asymmetry is
deliberate: an unknown key is a message from a later toolchain that this one
can safely skip, while an unknown edition says the program means something
this toolchain does not carry, and building it anyway would be a guess.

### A key the toolchain does not know

A manifest is read by every toolchain that ever sees the package, and not only
by the one that wrote it. So a key this toolchain does not know is **reported
and ignored**, not refused (`D-128`):

```text
slopium: warning[SL1200]: `/w/Slopium.toml` sets `license`, which this toolchain does not know; it is ignored
```

The archive carries the key verbatim — nothing is rewritten on the way through
— and the ignored key changes nothing about what was resolved or built. What
this costs is the typo check that refusing gave for free, which is why the key
is named rather than dropped in silence: a setting that quietly does nothing is
worse than one that is refused.

Since [the freeze](#the-freeze), this rule is a promise rather than a
behaviour: every manifest key added after 1.0 arrives through it.

The warning belongs to the manifests of the workspace being acted on. A
dependency's manifest is the dependency's business, and a consumer that cannot
edit it has nothing to do with the message.

`.slopium/config.toml` is the exception and still refuses. It is this
checkout's own file, written by whoever runs the build and shipped nowhere, so
a key nobody knows there is a mistake rather than a message from a later
version.

## Signing and publishing

```sh
slopium key new ~/.slopium/signing-key   # prints the public half to paste
slopium key public ~/.slopium/signing-key
slopium publish --key ~/.slopium/signing-key
slopium publish --key ~/.slopium/signing-key --registry internal --dry-run
```

`publish` is `package`, plus a signature, plus three files written into a
directory: the archive, a detached `<name>-<version>.sl.tar.sig` beside it, and
one appended index line. Only a directory can be published to. There is no
upload protocol because there is no server (`D-059`) — an `https://` index is
published to by whatever puts files where it serves them.

Before it signs, `publish` unpacks the archive and packs it again and requires
identical bytes. That is what the format was specified for (`D-039`), and the
moment before a signature asserts that these bytes *are* the package is the
moment to find out.

A version already in the index is refused (`SL1043`). An index line is
append-only: somebody's lock may already name that version and that digest, and
a republished version is the one change no lockfile can notice. Yanking is what
exists for taking a version back.

### What a signature says

Ed25519 over a statement, not over the digest alone:

```
slopium-package-v1\n<name>\n<version>\n<digest>\n
```

Signing a bare hash makes a signature transplantable — an attacker chooses the
contents of the package they publish, so two archives can be made identical, and
a signature lifted onto another name or another version would still verify.
Naming the package inside the signed message costs a newline and stops that
(`D-056`).

Keys and signatures are written `<what>:<hex>`: `ed25519:<key>` is a public key,
`ed25519-private:<seed>` is the whole of a key file, and
`ed25519:<key>:<signature>` is a signature. A signature carries the key that
claims to have made it, because 64 opaque bytes cannot say who produced them and
"somebody you have not listed signed this" is a different thing to be told from
"this does not verify". That key is a claim: it is checked against the trusted
list *before* it verifies anything, so a signature can never introduce the key
that makes it acceptable.

A key file is mode 0600 and `publish` refuses one that is not (`D-060`). Key
material is never an argument — `/proc/<pid>/cmdline` is world-readable — and
never an environment variable, which every subprocess a build runs would
inherit.

### Trusting a key

```toml
# .slopium/config.toml
[registry.default]
index = "https://packages.example.com"
trusted-keys = ["ed25519:1a2b…", "ed25519:3c4d…"]
```

A registry with `trusted-keys` admits only archives signed by one of them: no
signature is `SL1040`, a signature that does not verify is `SL1041`, and a
signature by an unlisted key is `SL1042`. A registry with no `trusted-keys` does
not check signatures at all.

There is no third state, and in particular **no trust on first use** (`D-057`).
Remembering whichever key signed the first download would make the first fetch
the trust decision, and the first fetch is exactly the one an attacker who can
answer for an index gets to choose. Rotating a key is adding the new one to the
list, which is why it is a list.

The check runs at every checkout, not only at the download that filled the
store: one `$SLOPIUM_HOME` is shared by every project on a machine, so checking
only on arrival would let a project that trusts nobody leave bytes behind that a
project which does trust somebody then builds unverified (`D-058`). It costs
nothing measurable, works with `--offline`, and means adding a key takes effect
on the next build rather than on the next cache eviction.

```sh
slopium verify          # re-check every locked package: digest, then signature
```

`verify` goes through the same checkout a build does, so what it checks is what
a build would use — and on a machine whose store is empty it fills it, which
makes it the command to run first in a fresh checkout.

## Building from a lock with Nix

`lib.buildSlopiumPackage` reads `Slopium.lock` and builds `--offline --locked`.
Nix does no version selection at all (`D-061`): every registry entry becomes a
fixed-output derivation whose hash is the checksum the lock already records,
those fill a package store, and the build reads it.

```nix
slopium.lib.${system}.buildSlopiumPackage {
  pname = "consumer";
  version = "0.1.0";
  src = ./.;
  # A lock records the index string a manifest was configured with, which may be
  # a relative path; this says where that is.
  registries."../registry" = ./registry;
}
```

That is what makes "Cargo and Nix resolve identical locked graphs" true by
construction rather than by comparison: there is one resolver, it ran once, and
both builds read what it wrote.

Dependency feature requests need no extra bridge configuration: the manifest
selects them and the lock pins their effective graph. Non-default root CLI
requests still require the same flags as an ordinary frozen build (`D-204`).
The bridge's default build phase selects defaults, not recorded CLI intent.
For such a root variant, use the existing `buildPhase` override, retaining
`--offline --locked` and the selected profile, for example:

```nix
buildPhase = ''
  runHook preBuild
  slopium build --offline --locked --release --features client
  runHook postBuild
'';
```

A different root request fails as a stale lock; the bridge does not silently
change the graph or infer command-line intent from effective package features.

Two limits. A git entry is refused by name (`SL1044`) — its checksum is the
digest of an archive the toolchain normalizes out of an exported tree, which Nix
cannot reproduce without running the toolchain, so no fixed-output derivation
can be written for it; `slopium vendor` turns such a graph into one the bridge
builds. And a signature has no hash in the lock, so it is copied out of a
registry directory rather than fetched: a registry reachable only over `https://`
arrives unsigned under Nix, and a build that requires signatures needs a local
copy of it.

## Checksums in the lock

`Slopium.lock` is format 3 (`D-204`) and records a `checksum` for every package whose
bytes cannot change under it — the bundled library, a git commit, and a
published version:

```toml
[[package]]
name = "std"
version = "0.6.1"
source = "toolchain"
checksum = "6dbbb0a51db54af6b2e0382db44b087098353f301709a3ee1c9179b365552072"
features = []
dependencies = [
    "core",
]
```

The toolchain ships two packages, so a project that depends on `std` locks
`core` beside it: `std` carries `io`, `process` and `fs` and depends on `core`,
which carries `Option`, `Result`, `string` and the language items (`D-082`,
`D-083`). A freestanding project depends on `core` alone. Each has its own
checksum, which is what lets a lock say which of the two changed.

`core:fmt` and the `std:fmt` re-export are ordinary bundled modules (`D-186`),
not extra packages or language items. A hosted consumer continues declaring
only the `std` toolchain dependency. The compiler and language server obtain
the module sources from the same `slopium-std` registry; their source bytes
participate in the existing package checksum and cache identities. Adding the
protocol changes bundled checksums, not the manifest/lock format or the release
version. Header visibility discovers static implementations; it does not force
every implementation module into an application's link. Integer-only and float
module linking are checked separately rather than inferred from the lock.

`core:clone` and its `std:clone` facade likewise belong to these existing
packages (`D-191`). Their canonical trait identity and generic bounds survive
re-exports; a hosted consumer still declares only `std`. The new module and map
lookup's explicit value bound change bundled source digests and their cached
objects, not archive format, dependency versions or language-item metadata.

A path dependency has none. It is a working tree, and hashing one would rewrite
the lock on every keystroke. The bundled library has one because it ships inside
the compiler as fixed bytes — which also means a lock notices a toolchain whose
library changed without its version doing so. A git package has one because a
commit names a tree, and the digest of what that tree archives to is what makes
the pin verifiable without trusting git's own hashing: a repository rewritten
under a pinned commit is caught (`SL1022`) rather than believed.

A lock this toolchain cannot read is regenerated, with a line saying so. It is
derived entirely from the manifests, so there is nothing to lose. Under
`--locked` it is an error instead, because `--locked` asked for exactly that.

## Vendoring

```sh
slopium vendor              # into ./vendor
slopium vendor --dir third-party
slopium vendor -p full      # only what one workspace member needs
```

`vendor` copies every dependency that is not already a directory on this machine
into the vendor directory, one subdirectory per package, and writes the
redirection into `.slopium/config.toml`:

```toml
[source.git]
replace-with = "vendored"

[source.toolchain]
replace-with = "vendored"

[source.vendored]
directory = "vendor"
```

Only packages with a checksum are vendored — a path dependency is already a
directory here, and copying it would make a second one that can drift from the
first. The copies come out of the store, so what lands in the vendor directory
has been verified against its digest and unpacked by a reader that refuses to
write outside itself.

**Replacement is invisible to resolution** (`D-047`). A replaced package keeps
its name, its version, its source and its lock entry; only the bytes handed to
the compiler come from somewhere else. Vendoring cannot change what a project
resolves to, and `slopium check --locked` passes across it.

A vendored copy is checked on every build by re-archiving it and comparing
digests (`SL1012`). The format has no room for anything but names and contents,
so the tree that produced a digest is the only tree that reproduces it — which
is what a vendored copy is worth: bytes anyone can re-derive, rather than a
checksum taken on trust. Edit one and the build stops until `slopium vendor`
puts it back.

`vendor` itself resolves as though nothing were vendored. It is what produces
the copies, so requiring them to be intact first would leave an edited copy
unrepairable by the only command that can repair it.

### Vendoring one member

`-p` copies one workspace member's share of the graph instead of all of it. The
lock is unchanged either way — `-p` narrows what is copied, never what was
resolved.

The redirection is workspace-wide, because it names sources rather than
packages, so a member left out of a partial copy stops building `--offline`.
`vendor -p` prints which members those are rather than leaving it to be found
later.

Running `vendor` again over a redirection `vendor` itself wrote appends the
sources the earlier run did not cover, which is what going from `-p` to the
whole workspace needs. A `[source]` table that redirects somewhere else, or does
something this command does not understand, is still refused rather than
rewritten: guessing which half of a hand-written configuration to keep is not
something to do to somebody's checkout.

## `--offline`

`--offline` forbids reaching for bytes that are not already local, and
`--frozen` is `--offline` and `--locked` together. What stays available is the
lock, the package store, any vendored copies, and the index cache below; what is
forbidden is running `git` and downloading anything. When something is missing
it says which package and what digest it wanted (`SL1011`).

So a project that has resolved once builds offline from the store, and a project
that has been vendored builds offline with no store, no `git` and no `curl`
installed at all — the copies in `vendor/` are the whole answer, checked against
the lock's checksums on the way in.

### Resolving offline

An index file this machine has already fetched is kept in
`$SLOPIUM_HOME/index/<digest of the index url>/`, laid out the way the registry
lays out its own `index/` tree, with a `url` file at the top saying which
registry the directory belongs to. A `--offline` run reads that cache, so
`slopium add` and a new requirement in `Slopium.toml` can select a version
without a network — as long as some earlier run fetched that package's index
file.

Three rules keep the cache from being a way to build against something stale:

- an online run always fetches and always overwrites. The cache is a fallback,
  never a shortcut, because a version that has just been published is the whole
  reason to read an index at all;
- an online run that finds a package gone from the index deletes the cached
  copy, so `--offline` never contradicts the last online run;
- a registry that is a directory — `file://` or a relative path — is read
  directly, offline or not. It is already local, and reading it was never a
  network operation.

What is still impossible offline is a package no run has ever fetched the index
of (`SL1011`, naming the path it looked in), and any git dependency the lock
does not already pin: which commit a branch names today is a question only the
repository can answer.

## Toolchain container distribution

`containers/Dockerfile.slim` packages the compiler/manager pair rather than a
Slopium package archive (`D-169`). It builds both programs against Debian
trixie's glibc baseline and keeps the native C build tools and dependency
transport tools in the final image. Bundled libraries and the C runtime travel
inside the programs; application builds need neither Rust nor a compiler
checkout. No package format, checksum, lockfile or trust-key rule changes.

The image is a `linux/amd64` application builder, not a versioned release
artifact or a minimal application runtime. Its base image
indexes are pinned by digest; installed APT packages are not snapshot-pinned,
so rebuilds can change package versions and image bytes. Repeat validation when
updating either. `containers/README.md` documents the inventory and local use;
manual GHCR preview publication follows `D-170`, while native ARM64-host
support and release provenance remain separate gates.

The manual publisher accepts trusted `main` only after all seven base source
checks pass, tests the actual image before push and verifies its registry digest,
architecture and source identity. Revision tags include the full source SHA,
the variant, Debian suite and architecture. `edge-slim-trixie` and `edge-slim`
are mutable preview aliases, with `main-slim` retained as a deprecated
compatibility alias (`D-171`). Existing revision tags cannot be replaced with
different bytes. Aliases are promoted/read back sequentially, not atomically;
a failed promotion has no success summary and may leave earlier aliases updated.
Release-version and stable aliases are reserved for actual approved releases.
No Git tag, package archive, lockfile, version or signing rule changes. Registry
visibility is not changed; private packages require authorized pulls.

The `full` target (`D-172`) reuses the same packaged compiler/manager and adds
LSP, native GDB/Valgrind and QEMU/AArch64 GNU development tools. It has a separate
final inventory and must not enlarge the slim dependency graph. Cross GCC is
exposed under Slopium's expected `aarch64-unknown-linux-gnu-cc` name, with the
Debian guest sysroot kept distinct from native libraries. No package archive,
lockfile, runtime ABI or dependency resolution rule changes with this SDK.

The manual workflow selects `slim` or `full` explicitly. Slim requires the seven
base source gates; full requires those plus the `full` job and runs the full
actual image gate before registry login. Its revision tag includes `full-trixie-amd64`
and its preview aliases are `edge-trixie` and `edge`, never slim's aliases.
PR/main build jobs remain read-only; publication is never triggered by a PR.


## Pinned codec integration sources

`tests/codecs/` is a source-consumer regression fixture (`D-173`), not another
registry or a package-format extension. Full Git revisions in its manifest and
normalized archive digests in `sources.json` must both match the fresh resolved
graph. Its lock is generated in temporary space for the compiler/std under
test; external source pins remain fixed while toolchain versions can change.
The explicit `scripts/codec-check.py` gate fetches once and then runs frozen
checks from a private store/copies. It never regenerates `tests/registry`,
`tests/consumer` or `tests/frozen`, and does not change ordinary Git resolution.
The incremental HTTP source pin retains both full-buffer and streaming APIs;
its normalized archive digest is cross-checked against independent local Git
resolution of the same commit. External consumer regressions use public
`httplop:read` imports from the store, not copied reader implementation files.
Updating this source-consumer pin does not regenerate the unrelated registry,
consumer or frozen fixtures, or publish a package version.


The public source consumer in `tests/codecs/` also checks explicit feature
activation against the same pinned package bytes. Its parent graph uses only
HTTP's default codec/reader; the separate `tests/codecs/client/` graph requests
`features = ["client"]`. They are intentionally not workspace members, because
workspace activation would union the request and erase this isolation test.
Each disposable graph resolves its own format-3 lock before frozen tests, and
the gate requires an empty HTTP feature list in one and exactly `["client"]` in
the other. Both retain identical reviewed Git revisions and normalized archive
digests. No feature-specific archive, store mutation or package release is
implied by the client's additional integration tests.


Release toolchain images follow `D-174` and `containers/README.md`: annotated tag
context, all source gates, a verified archive draft, real variant smoke and
pull-by-digest precede OCI provenance verification and version alias promotion.
These container attestations are build-producer statements, not replacements
for Ed25519 source-package signatures or lockfile checksums. No package format
or resolution policy changes. Exact-version tags refuse different bytes; digest
references remain the deployment identity because moving aliases are mutable.


Release images identify the existing stable draft by numeric release ID, not
by the published-only release-by-tag endpoint. The exact ID/tag/draft response
is revalidated before promotion. The separate GET-only `check-draft` operation
rehearses actual API/token access before another immutable tag. GitHub draft
visibility requires `contents: write`, as the real read-token HTTP 403 showed;
the probe has that capability but no registry or release write operation.
PR jobs remain read-only (`D-175`).


Release registry clients share one private temporary home and its `.docker`
directory, because the attestation client does not honor `DOCKER_CONFIG`.
Credentials are checked without printing them and removed only from this job's
marked home; the runner's original registry configuration is untouched (`D-176`).
A successful candidate push remains distinct from verified stable promotion.


Before the next tag, `check-registry-auth` additionally rehearses actual
Docker/Node credential access and a registry read with packages-read permissions.
It skips publication and does not create an image or attestation (`D-176`).

## Read-only editor checks

`slopium check --read-only --diagnostic-format json` forces offline resolution
and does not create or rewrite a manifest or lockfile (`D-189`). Existing pins,
vendored copies, registry configuration and cached bytes still participate.
`--locked`/`--frozen` retain their stricter lock consistency requirement. The
store may materialize already bundled archives locally; this is not a network
fetch. Compiler diagnostics use the existing JSON format on stderr; context/I/O
failures remain explicit command failures. Ordinary `check` defaults are unchanged.


### Descriptor language-item contract

A supplied SDK defining `std:io:OwnedFd` must provide its empty nongeneric
canonical declaration and the three private hooks of `D-194`, with their exact
Slopium/C signatures and std namespace provenance. Replacing the spelling or
C symbol alone is not an ownership declaration. `D-196` admits four exact
nongeneric public SDK function definitions, `std:io:pipe`, `close`, `read` and
`write`, plus exact private borrowed read/write extern rows. Other FD-bearing
SDK wrappers and all private hook aliases remain refused with `SL0453`. A caller's
normal functions may still move or borrow the exported type. This is a trusted
SDK contract, not package discovery inside the compiler or validation of
arbitrary native C. Compiler protocol `9` invalidates pre-contract build caches;
manifest and release versions do not change for this implementation step.


### Byte storage and error data modules

The bundled `core` package includes `bytes` and data-only `io` (`D-195`). `std`
adds `bytes` as canonical re-exports and exports `core:io`'s `Error`, `Operation`
and `ErrorKind` through `std:io`; importing both spellings does not create duplicate
types. Core byte storage needs the allocator hooks, not an operating system.
Its additive sized-payload packing helper is part of the runtime ABI, not a new
compiler language item or manifest field. The normal bundled archive checksums
and module inputs invalidate changed library bytes; no compiler protocol or
release version is changed. SDKs exposing byte storage must ship the matching
core source and runtime helper. `D-196`'s immediate descriptor I/O additionally
requires its matching hosted helper symbols; portable errors alone do not admit
arbitrary resource exports. Private integer adoption/number/close hooks remain
closed. Normal SDK source hashes invalidate changed library contents; no manifest
format, compiler representation protocol or release version changes here.


### Waiting module in bundled SDKs

`D-197` adds canonical `std:io:wait` with five exact ordinary nongeneric public
signatures and one private borrowed descriptor wait ABI row. It does not expose
raw adoption, extraction, owning close or arbitrary FD-bearing SDK wrappers.
Malformed/generic/extern substitutes and private aliases still fail `SL0453`.
The logical embedded module name `io:wait` is stored as `src/io/wait.slp` in the
ordinary bundled archive and as `std/std/io/wait.slp` in this repository. Flat
module paths are unchanged. Vendored and toolchain dependencies therefore share
the usual nested-module layout; no manifest/archive format, compiler protocol or
release version changes. Changed source bytes update the normal std checksum.
SDK source and the matching additive hosted wait symbol must travel together.
