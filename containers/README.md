# Toolchain images

The image is an **application builder**, currently for `linux/amd64`, not a
minimal application runtime. Separate preview and release channels are described
below. The full SDK is a separate build target; native ARM64-host validation
remains separate.

## Build and use

Run from the repository root:

```sh
docker build --platform linux/amd64 -f containers/Dockerfile.slim \
  -t slopium:local-slim .
docker run --rm slopium:local-slim slopium --version
```

To build a project without root-owned output, give the container a writable
home and package store. Here both live in a disposable `/tmp`; project artifacts
are the only writes to the mounted checkout:

```sh
docker run --rm --user "$(id -u):$(id -g)" \
  --env HOME=/tmp/home --env SLOPIUM_HOME=/tmp/store \
  --mount "type=bind,src=$PWD,dst=/work" --workdir /work \
  slopium:local-slim sh -eu -c 'mkdir -p "$HOME"; slopium build'
```

A fresh store needs dependencies before a frozen build. A persistent store can
be mounted separately; supply credentials at run time, never in the Dockerfile
or a build argument. Do not mount the Docker socket or the host's whole home.

## Inventory and compatibility

The final stage contains:

- `slopic` and `slopium`, with their C runtime and bundled standard library;
- GCC (`cc`), binutils and glibc development headers/startup objects;
- Git, curl and CA certificates for dependency transports;
- Debian runtime libraries, shell and basic utilities required by those tools;
- the project's MIT license under `/usr/share/doc/slopium/`.

It contains no Rust/Cargo, LSP, debugger, QEMU, cross compiler or compiler source
checkout. There is no entrypoint wrapper; the default command is
`slopium --help`, and an explicit command runs normally. Build and final stages
share Debian trixie's glibc baseline: host/Nix binaries are not valid substitutes
for the builder stage (`D-169` in `docs/decisions.md`).

Both official image indexes are pinned by digest in `Dockerfile.slim`. To
update them, inspect the upstream manifest and repeat the image/application
checks; do not infer native ARM64 support from a manifest entry. APT package
indexes remain live, not snapshot-pinned. A repeated build may include security
updates and differ in bytes and size; no byte-reproducible image claim is made.

Measure the actual local image rather than a guessed target size:

```sh
docker image inspect slopium:local-slim --format '{{.Id}} {{.Architecture}} {{.Size}}'
```

The size is Docker's reported local `Size`, not registry transfer size.

The initial 2026-12-16 amd64 build reports 590,734,530 bytes (about 563.4 MiB)
with Docker 29.9.3, glibc 2.41 and GCC 14.2.0. This is a measurement of that
local build, not a maximum or a size guarantee for future APT updates.


## Container checks

```sh
scripts/container-check.sh                       # build locally, then check
scripts/container-check.sh --image slopium:local-slim  # check an existing image
```

This explicit gate requires Docker with Buildx and a local native amd64 daemon;
a missing tool is a failure, never a successful skip. It loads a local image,
never logs into a registry or pushes. The default build tag is unique to the
check process and is printed at completion; the image/build cache remains local.
The daemon must be able to bind-mount the checkout's smoke script and staged
fixture directory, so an unrelated remote Docker context is not supported.

The check asserts the default command, compiler/manager version, host C tools,
HTTPS transport helpers and CA bundle. It rejects Rust/Cargo/LSP and leftover
builder paths, then builds/runs/tests a fresh project in dev and release and
uses `slopic` directly. All application checks run as UID 10001, with a read-only
root filesystem, no network, dropped capabilities, a bounded writable tmpfs,
and memory/process limits. No host project or package store is mounted writable.

Only tracked files from `tests/consumer` and `tests/registry` are staged; the
committed public trust configuration is preserved, not a developer's ignored
credentials or cache. Vendoring bootstraps the local signed registry fixture;
`slopium verify --frozen` checks the archive while that store is present. The
bootstrap store is then moved out of the build path. Frozen dev/release
consumer builds use a new store and must preserve the committed lock bytes and
print exactly `100`. This proves the offline/vendored path, not Internet
registry availability. Archive verification against the new empty store must
still report `SL1011`: unlike a build, `verify` needs the stored archive rather
than the vendor tree. Fixtures in the checkout are never regenerated here.

This is additional to `scripts/verify.sh`, which does not assume a Docker
daemon. Neither manifest availability nor this amd64 gate validates a native
ARM64 toolchain or an application server's network behavior.

The hosted CI gate invokes `scripts/container-ci.sh`, which uses a disposable,
mode-0700 Docker client configuration and cleans it up on success or failure.
Public base pulls do not inherit runner logins or credential helpers; the
runner's original configuration is never edited. This wrapper assumes CI's
default local daemon and system-installed Buildx, not a developer's custom
Docker contexts or per-user plugins. Local `container-check.sh` keeps its normal
configuration. `scripts/container-ci-check.sh` tests isolation, exit status and
cleanup without Docker or registry access.

## Verified GHCR previews

`container-publish` is a manual-only Actions workflow, dispatched from `main`
after the seven base source checks pass, including the `codecs` aggregate.
Select `variant: slim` (default) or
`variant: full`; full additionally requires the separate `full` source CI gate.
It builds that exact commit and explicit Docker target inside Debian,
runs the same non-root/offline smoke gate, then logs into GHCR with its
short-lived workflow token. Only that publisher job has `packages: write`; PR
checks remain read-only. Registry auth lives in the disposable Docker config.

Slim publishes `ghcr.io/keepinfov/slopium:sha-<full-commit>-slim-trixie-amd64`
and promotes `edge-slim-trixie` and its short alias `edge-slim` to the verified
digest (`D-171`). `main-slim` is a deprecated compatibility alias promoted last;
existing revision tags and digests remain valid and are never deleted here.
Revision tags with different image bytes are refused, not overwritten.
Full instead publishes `sha-<full-commit>-full-trixie-amd64` and promotes
`edge-trixie` and `edge`; it never updates slim's aliases. Merely adding the
workflow option does not publish these names. Both variants run their actual
image gate before login and remain manual, trusted-main-only previews.

Each alias is promoted and read back separately, with fresh source CI/main checks
before each write. Registry updates are not atomic: if main moves or a write/read
fails, some aliases may already point at the new verified digest while later
ones still point at an older image. The job fails without a success summary;
inspect actual tags before recovery rather than assuming rollback. The successful
summary records all aliases only after their digests match the checked image.

```sh
docker pull ghcr.io/keepinfov/slopium:edge-slim-trixie
docker run --rm ghcr.io/keepinfov/slopium:edge-slim-trixie slopium --version
```

A preview is not a versioned release, signature or provenance attestation. Its
compiler version still names the last release; the image revision label identifies
the actual source. Package visibility is not changed by the workflow: pulls need
registry access unless the owner has made the package public. Native ARM64 and
preview provenance attestations are not provided by that workflow.

### Image family

The naming contract reserves the following families; a reserved name does not
mean that its image or release has been built or published:

| Variant | Main preview | Actual release |
| --- | --- | --- |
| Debian slim builder | `edge-slim-trixie`, `edge-slim` | `<version>-slim-trixie`, `<version>-slim` |
| Full SDK | `edge-trixie`, `edge` | `<version>-trixie`, `<version>` |
| Future musl/Alpine | `edge-alpine<base-version>`, `edge-alpine` | `<version>-alpine<base-version>`, `<version>-alpine` |

Only actual approved releases may update `latest`, `trixie`, `slim-trixie` or
`slim`. The compiler's embedded last-release version cannot identify unreleased
main. `edge` promises no daily schedule; no `nightly` tag is implied. Architecture
suffixes belong to immutable build tags, not an unvalidated multi-platform claim.
The full SDK has its own inventory and checks below. Musl/Alpine support still
requires its own implementation and validation.

## Full development SDK

The `full` target extends the same Debian/glibc slim stage (`D-172`) with:

- the `slopium-lsp` language server, built with locked Cargo dependencies in a
  separate builder stage;
- GDB and Valgrind for native application debugging and memory checks;
- QEMU user-mode emulators, including `qemu-aarch64`;
- Debian's `gcc-aarch64-linux-gnu`, `binutils-aarch64-linux-gnu` and
  `libc6-dev-arm64-cross`, including `/usr/aarch64-linux-gnu` as the guest sysroot;
- `aarch64-unknown-linux-gnu-cc`, an alias for Debian's cross GCC matching
  Slopium's default cross-driver name, not a second compiler.

```sh
docker build --platform linux/amd64 --target full \
  -f containers/Dockerfile.slim -t slopium:local-full .
docker run --rm slopium:local-full slopium --version
```

The full SDK still has no Rust/Cargo, compiler source checkout, Nix store or
application dependencies baked into it. It is an application development SDK,
not the environment for rebuilding Slopium's Rust workspace. Extra tools bring
their ordinary Debian dependencies, including debug/Python libraries; the slim
target does not depend on the full stages or those packages. A build without
`--target` remains slim for compatibility. Both variants keep the same default
manager-help command and support arbitrary non-root UID/GID with a writable home
and package store as shown above.

The reserved full preview tags are `edge-trixie` and `edge`; defining this target
does not publish them. QEMU guest execution is not native ARM64 compiler-host
validation. No container requires a Docker socket, host home or blanket
`--privileged` mode. Measure each built variant's disk usage and compressed
registry layers separately; a full SDK is intentionally larger than slim, and
no size or reproducible-APT-byte guarantee is made.


### Full SDK checks

```sh
scripts/container-check.sh --variant full
scripts/container-check.sh --variant full --image slopium:local-full
```

Both variants run the same actual native new/build/run/test and signed frozen
consumer checks, non-root with no network, a read-only root and bounded writable
`/tmp`. Slim still refuses LSP/debug/cross tools; full requires its own inventory
and additionally resolves a Slopium source breakpoint, backtrace and source step
under GDB, executes an application under Valgrind with errors/leaks fatal, and
builds/runs AArch64 dev/release programs with the explicit guest loader/sysroot.
No host ptrace capability or blanket privileged mode is requested; the debugger
starts its own child without changing ASLR settings.

Python 3 on the checker host drives a separate bounded non-root LSP container:
actual initialize, open document, document-symbol response, shutdown and process
exit must succeed. It is not a Python runtime requirement in the SDK. The checker
retains the created container ID and removes only that container on failure.
`scripts/container-lsp-check-test.py` tests the client with offline doubles for
incorrect symbols/framing, response timeout and failure to exit. These controls
are not substitutes for the actual packaged server/tool checks. Missing tools
or a blocked GDB session fail rather than print a successful skip.

Hosted PR/main CI has separate read-only `slim` and `full` jobs. The full job
also runs protocol-client controls and proves the full image is rejected by the
slim inventory gate, with the expected LSP exclusion rather than an arbitrary
failure. Neither job logs in or publishes. These jobs are distinct from the
manual publisher; full publishing cannot use only slim's source CI or smoke.


## Verified release images

`container-release` is a separate manual workflow. Dispatch it **at the annotated
`vX.Y.Z` tag**, not main: Actions provenance must describe the released commit
and tag, not a different dispatch source. The release PR and final main must
already have passed all twelve exact-source checks, and the archive release
workflow must have created its stable **draft** release. The image job never
publishes that GitHub draft or changes package visibility.

Supply the existing draft's numeric `release_id` and select `operation: publish`
and `slim` or `full`. The ID is read through the draft-capable by-ID API and its
ID/tag/stable/draft fields must match; the published-only by-tag endpoint is not
used. Before freezing a new release tag, run the same workflow from the reviewed
branch or main with `operation: check-draft`, `release_id` and `check_tag` naming
an existing stable draft. That GET-only operation skips the publisher entirely
and never writes registry or release state. GitHub denies draft access with
`contents: read` (HTTP 403 in the actual rehearsal), so both manual jobs need
`contents: write` for draft visibility. The probe has that capability but makes
no write calls; it has no package/attestation/id-token permissions. PR jobs stay
read-only, and no personal token is used (`D-175`).

```sh
# Read-only API rehearsal, before creating the next tag:
gh workflow run container-release.yml --ref <reviewed-ref> \
  -f operation=check-draft -f release_id=<draft-id> -f check_tag=vX.Y.Z
# Rehearse shared Docker/Node credentials and a registry read, without pushing:
gh workflow run container-release.yml --ref <reviewed-ref> \
  -f operation=check-registry-auth -f release_id=<draft-id> -f check_tag=vX.Y.Z
# After the new tag's archive workflow has created its draft:
gh workflow run container-release.yml --ref vX.Y.Z \
  -f operation=publish -f release_id=<new-draft-id> -f variant=slim
```

Before another immutable tag, also run `check-registry-auth` on the reviewed
source. It uses the same home helper, real Docker login, Node's home credential
lookup and a registry read. Its packages-read token cannot push images or
attestations, and the publisher is skipped. The token still needs draft-visible
contents-write capability; operations are read-only, not the token itself.

Docker, the attestation action and `gh` share a private temporary `HOME` and its
mode-700 `.docker` directory. The action's credential reader ignores
`DOCKER_CONFIG`; a pre-attestation check requires both clients' paths to agree
and the credential file to be private. Cleanup removes only the marked job home,
not the runner's original configuration (`D-176`). Credentials are never printed.

Each publication job builds inside the pinned Debian/Rust bases,
runs the real variant smoke gate before login, pushes a disambiguated immutable
`sha-<commit>-release-<variant>-trixie-amd64` candidate, pulls it by digest and
checks its platform, source/version labels and binary version. The existing
`actions/attest-build-provenance@v2` then records OCI build provenance using the
short-lived Actions identity, not a personal key. Promotion first runs:

```sh
gh attestation verify oci://ghcr.io/keepinfov/slopium@sha256:<digest> \
  --repo keepinfov/slopium --bundle-from-oci \
  --signer-workflow keepinfov/slopium/.github/workflows/container-release.yml \
  --signer-digest <commit> --source-digest <commit> \
  --source-ref refs/tags/vX.Y.Z --deny-self-hosted-runners
```

Only then are these aliases promoted and read back:

| Variant | Immutable version aliases | Moving stable aliases |
| --- | --- | --- |
| slim | `X.Y.Z-slim-trixie-amd64`, `X.Y.Z-slim-trixie`, `X.Y.Z-slim` | `slim-trixie`, `slim` |
| full | `X.Y.Z-trixie-amd64`, `X.Y.Z-trixie`, `X.Y.Z` | `trixie`, `latest` |

Different bytes at a revision or exact-version alias are refused. Moving aliases
cannot replace a newer recorded version. Fresh source/tag/draft-release checks
precede each alias write; writes are sequential, not atomic. A failed attestation
can leave an unpromoted revision candidate. A later alias failure can leave a
partial promotion; inspect registry state before recovery, never assume rollback
or overwrite a fixed version to make a retry pass. APT remains mutable: a repeat
build is not promised to produce identical bytes. Pin a digest for deployment.

The job alone has package/attestation/id-token write permissions. Its private
Docker config spans only the smoke/login/attestation/promotion job, and an always
step removes only that job's recorded temporary config, never runner credentials.
PR jobs remain read-only and exercise refusal controls without publishing. The
separate preview workflow retains edge aliases and does not gain a provenance
claim. Stable tags above are exclusively amd64 GNU/glibc: no multiarch index,
native ARM64, musl, Alpine, dependency-author signature or source equivalence
proof is implied by provenance (`D-174`).
