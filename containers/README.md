# Local slim toolchain image

The image is an **application builder**, currently for `linux/amd64`. It is not
a published release or a minimal runtime for an application. Native ARM64-host
validation, a full development image and registry publication are separate work.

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
