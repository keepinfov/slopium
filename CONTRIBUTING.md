# Contributing to Slopium

Thanks for looking. This page is the short path from a clone to a reviewable
pull request. The rules a change is held to live in [AGENTS.md](AGENTS.md);
this is how to walk through them.

## Get it building

Everything is reproducible through the Nix dev shell, and the check suite is
only whole inside it: it carries valgrind, gdb, qemu, Neovim and an
`aarch64-unknown-linux-gnu-*` cross toolchain. Affected checks otherwise skip
when those tools are absent; `SLOPIUM_STRICT=1` makes every skip a failure.

```sh
git clone https://github.com/keepinfov/slopium
cd slopium
nix develop
scripts/install-hooks.sh     # once per clone: the commit-msg hook
```

Then:

```sh
cargo test --workspace                       # the Rust side
scripts/project-tests.sh                     # the language fixtures
SLOPIUM_STRICT=1 scripts/verify.sh           # everything, and no silent skips
```

A plain `cargo build` works without Nix, and so does most of the suite; say
which parts you could not run rather than leaving the question open.

## Check the container distribution

Changes to the slim distribution also run `scripts/container-check.sh` with
Docker/Buildx and a local native amd64 daemon. It builds and loads an image,
checks non-root dev/release applications and a signed frozen consumer with
networking disabled, and reports image size. Missing Docker is a failure, not
a skip. This explicit gate is separate from `scripts/verify.sh`; see
[`containers/README.md`](containers/README.md) for its inventory and limits.
The container CI workflow runs the same build-only gate on pull requests and
`main`, without registry credentials, a push step or publication permissions.
It isolates Docker client state through `scripts/container-ci.sh`; the fast
`scripts/container-ci-check.sh` checks cleanup and exit-status propagation without
Docker. The wrapper does not change a developer's saved login or context.

GHCR preview publication is a separate manual trusted-main workflow. Only its
publisher job receives package-write permission, and it refuses unverified or
moved source; the image gate still precedes login and push. See the preview
contract in `containers/README.md` before dispatching it.

The full development SDK is a separate `--target full` build. Its functional
`--variant full` container gate and protocol-client controls run in the read-only
`full` CI job alongside `slim`; the full image must also fail slim's inventory
check for the expected reason. Full publication remains manual and requires the
additional green source `full` job plus actual full smoke before registry login.
The SDK carries no Rust workspace build environment; use the development shell
for compiler contributions. See `containers/README.md` for the exact tool list.

## Release images are separate from previews

After the release PR, annotated tag and successful archive workflow have created
a draft, an authorized maintainer may dispatch `container-release` at that tag
for each amd64 variant, passing that draft's numeric release ID. Before freezing
another tag, use its separate `check-draft` operation on an existing stable draft
to verify actual API access without a publisher job. Draft visibility requires
`contents: write` even for GET-only probing; PR jobs retain read-only tokens.
Also run `check-registry-auth` before the next tag: the actual Docker/Node
credential-path and registry read must pass without publishing. Registry clients
must share the private job home, never the runner credentials.
Source gates, smoke, digest checks and OCI provenance
must pass before stable aliases move; do not dispatch from main, rewrite an
exact version or publish the GitHub draft as a recovery step. See
`containers/README.md`. Ordinary contributions still never bump the version.

## Find something to do

- Bugs and proposals live in the
  [issue tracker](https://github.com/keepinfov/slopium/issues). Open one before
  writing a large feature, so the design is settled before the code exists.
- Both kinds go through a form. The questions are not ceremony: the toolchain
  version decides which language you are describing, the target decides which
  backend emitted the code, and a minimal `.slp` is what turns a report into a
  fixture.
- New to the codebase? `docs/architecture.md` is the compiler end to end,
  `docs/language.md` is the language, and `tests/README.md` says how the
  fixtures work. `docs/decisions.md` is why any of it is the way it is — read
  the entry before reopening a question it already answers.

## Make the change

```sh
git switch -c fix/short-description main
```

Three things a reviewer looks for immediately:

1. **A test.** A fix comes with a fixture that fails without it; a feature comes
   with fixtures for what it now does. A refusal comes with a stable `SL` code
   and a `compile_fail` case.
2. **The companions.** AGENTS.md §8 is a table of what has to move with what —
   syntax touches both backends, the docs, the editor word lists and a fixture,
   and forgetting one is the most common way a change is incomplete.
3. **A changelog entry**, if a user of the language or the toolchain would
   notice — one file under `changelog.d/`, named for the issue the change
   closes, holding the bullet exactly as it will be published.
   `changelog.d/README.md` is the whole rule. `CHANGELOG.md` itself is written
   only by a release, so two changes in flight never meet there.

Commit subjects describe the state after the change rather than the act of
changing it — `feat(slopium): read what a borrow points at, and match without
taking it apart`, not `add borrow reads`. The full contract, including the body,
is AGENTS.md §6, and `scripts/commit-check.sh` decides the half of it a machine
can.

## Open the pull request

Draft while it settles, ready when the suite is green. The title is the subject
of the merge commit, so it obeys the commit contract; the description says what
changed, why, how it was verified, and what could not be verified here.

**Your title is published.** The release page for whichever version your change
lands in is generated from the merge commits it added, one line each, and
nobody edits it afterwards — a vague title stays vague in front of everyone who
downloads the toolchain. Write it for that reader (`D-131`).

CI runs formatting, clippy, the Rust tests, the language fixtures, the commit
contract, and the whole of `scripts/verify.sh` inside the dev shell with
`SLOPIUM_STRICT=1`.

A pull request merges as a merge commit — not a squash — so keep the branch to
one commit, or a few that each stand on their own.

## House rules worth repeating

- Do not weaken, delete or rewrite a test, a fixture or an expectation file to
  make a check pass. If an expectation is wrong, say why before changing it.
- Do not reformat or refactor code your change does not touch. `cargo fmt --all`
  rewrites the whole workspace; format only your files.
- No secrets anywhere — not in source, not in a log excerpt, not in an issue.
  The Ed25519 key in `scripts/publish-check.sh` is a deliberate public fixture
  and signs nothing real.
- **Point only at what a clone contains.** A private notes directory, a planning
  file, a chat log: whoever reads your commit or pull request cannot open any of
  them, so write the substance out.
- The version in `Cargo.toml` belongs to the release, not to your change. Never
  bump it in an ordinary pull request; AGENTS.md §7 is how a release is cut.

## Licence

Slopium is [MIT](LICENSE). By contributing you agree your work is released under
it.
