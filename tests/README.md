# Test trees

- `projects/` — end-to-end feature fixtures run by `scripts/project-tests.sh`.
  See its own README.
- `registry/` and `consumer/` — a whole published registry and a project that
  depends on it, both **generated** by `scripts/publish-check.sh`.
- `frozen/` — a registry holding one archive published by an older toolchain,
  **never regenerated**; `scripts/publish-check.sh` proves it still unpacks,
  verifies and builds.

## Concurrent package-store gate

`scripts/package-check.sh` runs the store unit tests before exercising package
commands. The fixed-clock regression issues 512 staging-name requests across
eight synchronized threads and requires every name to differ. Removing the
atomic sequence reproduces the clock-only collision deterministically, without
a sleep or dependence on clock resolution. A second test synchronizes archive
insertions and checkouts for the same digest, requires exact bytes and complete
verified trees for every reader, and checks for leftover staging entries.
LSP regressions retain their parallel execution and unchanged expectations.

## Descriptor cleanup gate

`scripts/runtime-check.sh` runs `scripts/fd-close-check.sh` against the real
hosted runtime, with only its test object's `close` symbol redirected to
`scripts/fd-close-check.c`. The probe releases a real pipe descriptor and reuses
its number before reporting `EINTR` or `EIO`; a retry must not close that new
descriptor. Other cases check close success, `EBADF`, integer-width guards and
preservation of the runtime error slot and `errno` through fallback cleanup.
`EBADF` is injected before a syscall on the already closed number: an actual
second close would be an intentional error to descriptor-tracking tools, rather
than an error in the runtime. Closure is still verified with `fcntl`, and the
`EINTR`/`EIO` cases still release and reuse real descriptor numbers. These are
raw ABI checks, not proof of an owned Slopium resource type.

The same probe runs unoptimized and optimized, under ASan/UBSan and Valgrind,
and through the GNU AArch64 compiler/QEMU when available. Strict mode refuses
missing memory/cross tools. Each probe is time-bounded so an accidental retry
loop fails rather than hanging the check. Existing process/defer tests remain.

## Sealed descriptor owner gate

`crates/slopic-core/tests/owned_descriptors.rs` supplies a canonical test SDK
with the three private descriptor hooks, rather than exposing acquisition to
ordinary applications before the public I/O error contract. Its shared C
oracle interposes close and runtime allocation, checks FD zero, moves,
overwrite, explicit close on success and error with number reuse, aggregate
and container cleanup, early/loop/try exits, direct/indirect calls, conditional
borrowed temporaries and defers. It checks zero runtime allocations for the
owner-only paths and final allocator balance for container paths. Both dev
and release code run natively and under AArch64/QEMU; strict mode refuses
missing cross tools. Every child execution is bounded to 30 seconds.

`scripts/runtime-check.sh` also runs `scripts/owned-fd-check.sh` with that
oracle under host ASan/UBSan and Valgrind. The cross gate reruns the same
both-profile resource matrix. Missing Valgrind is explicitly reported and
fails strict mode. Compile-fail snapshots exercise private SDK exports,
provenance, construction/patterns, Clone/captures, C boundaries and active
loans. Separate malformed-MIR controls reject resource clone, construction
and heap free without relying on the source checker.

## Byte-buffer foundation gate

`tests/projects/pass/byte-buffer` exercises binary round-trips, every append tail
alignment, growth/reuse, capacity/limit separation, independent clone/snapshots,
recoverable errors without mutation and canonical core/std error identities.
The compiler API regression runs both profiles and checks both target objects;
malformed constructible metadata and logical bounds are deliberate runtime
failures. The project fixture is required by the cross gate and runs under the
runtime memory checks. `scripts/bytes-buffer-check.sh` checks both main and all
eight harness cases in dev/release, under host ASan/UBSan and Valgrind and through
AArch64/QEMU; missing tools fail strict mode. The core gate links byte storage
and error data without libc or a fifth freestanding hook.

`scripts/bytes-pack-check.sh` independently checks the borrowed runtime helper
against nonzero prefix/spare bytes and guards, all byte values, empty operations,
word boundaries and nine invalid ABI shapes. It executes host O0/O2, ASan/UBSan,
Valgrind and AArch64/QEMU rows; strict mode refuses missing tools. These are
correctness/memory checks, not throughput or zero-copy claims.

`scripts/bytes-cost-check.sh` measures ten paths through the real public API,
including Result wrappers, clone of retained storage, snapshots, empty
construction and recoverable errors. Its independent allocator ledger checks
balance; native dev/release, memory tools and AArch64 must agree on counters. A
controlled extra allocation must fail the cost assertion. Setup is reported
separately, and a warmed backing buffer does not erase wrapper allocations.
The measured per-call costs (allocation count/requested bytes) are append1/16,
clear0/0, snapshot3/4145, limit-error2/48, reserve-noop1/16, truncate1/16,
clone10/8232, new-empty3/88 and invalid-new2/48 for the 4096-byte retained owner.
Cold setup costs 13 allocations; requested bytes are summed requests, not RSS.
The separate `bench/byte-storage` study retains its baseline and interpretation.

## Container consumer gate

`scripts/container-check.sh` stages only tracked `registry/` and `consumer/`
files into a temporary directory, including the consumer's committed public
trust configuration. The final slim image builds the consumer with networking
disabled, as a non-root user, after vendoring and moving its bootstrap store
out of the build path. Frozen dev/release builds must preserve the lock and
produce `100`. This checks the packaged toolchain without Rust or the compiler
checkout, not a new registry fixture or an image publication.

The fast `scripts/container-ci-check.sh` and `scripts/container-publish-check.sh`
exercise config cleanup and publisher refusal/order with offline command doubles.
They do not replace the real image smoke gate or validate registry availability.

The `--variant full` gate preserves the same application/consumer assertions,
but requires the full tools instead of applying slim's tool exclusions. It runs
a real source GDB session, leak/error-fatal Valgrind application and both AArch64
profiles through QEMU with its guest sysroot. A separate bounded stdio exchange
checks the packaged LSP's initialization, document symbols and clean process exit.
`container-lsp-check-test.py` exercises protocol-client refusal/timeout paths,
not the actual image. No fixture regeneration, privileged mode or successful
missing-tool skip is introduced. The Rust `slopium-lsp` stdio regression separately
bounds process shutdown so an open writer channel cannot hang workspace tests.

CI runs slim and full in separate read-only jobs. The full image is also passed
to the default slim gate as a negative control; only the expected LSP exclusion
counts as that control succeeding. Offline publication controls cover both
variants and reject a missing or red full source job before any registry write.

## Why the registry is committed

`nix flake check` builds `checks.lock-build`: the consumer, built by
`lib.buildSlopiumPackage` from its own `Slopium.lock`. Every registry entry
becomes a fixed-output derivation, and a fixed-output derivation needs a store
path to fetch from — so the registry has to be part of the source tree rather
than something a script makes at test time, the way `registry-check.sh` and
`git-check.sh` make theirs.

Committing it buys a second thing. `publish-check.sh` regenerates both trees on
every run and requires `diff -r` to be empty, which turns two claims into
assertions: that a package archive reproduces itself byte for byte (`D-039`) and
that Ed25519 signs deterministically. A difference here is a regression, not a
timestamp.

## Regenerating

```sh
SLOPIUM_UPDATE_FIXTURES=1 scripts/publish-check.sh
```

The signing key is a constant written into that script rather than a file kept
here, so nobody has to weigh up whether a key checked into git is a secret. It
is a visible pattern, it signs these two files, and it is public by
construction. Never publish anything real under it.

`consumer/.slopium/config.toml` is committed even though `.slopium/` is
otherwise ignored: it holds the index path and the trusted key the check
resolves against, so a clone without it cannot run the check.

## Why the frozen registry is never regenerated

`frozen/` holds one package archive, its detached signature and its index
line, published by the v0.15.2 toolchain and signed by the same fixture key.
It is the package format's compatibility promise as bytes: version 1 is
frozen (`docs/packaging.md`), so every later toolchain must still verify and
build this exact archive. `publish-check.sh` consumes it on every run and
never rewrites it — `SLOPIUM_UPDATE_FIXTURES=1` regenerates `registry/` and
`consumer/` and leaves `frozen/` alone. If the check fails here, the
toolchain has stopped reading format 1, and the fixture is never the thing
to fix.


## Public codec consumer

`codecs/` pins JSON/HTTP source commits and archive digests, without adding the
libraries to std. `scripts/codec-check.py` runs their real suites and the public
consumer in a fresh store (88 JSON, 113 HTTP, 19 consumer tests). The external
reader regressions cover fragmented binary input, pipeline cursors, method
context, limits and EOF/failure states; see `codecs/README.md` for network, lock
and cross execution rules. `scripts/codec-check-test.py` supplies fast offline identity/
ELF/test-count refusal controls, not evidence that the actual packages ran.

Hosted `codec-matrix` runs the real external suites and consumer in all four
GNU target/profile combinations. Its always-run `codecs` aggregate fails for
failed, cancelled or skipped matrix work and is required by both image variants
before publication. `verify.sh` runs only the offline harness controls, keeping
its ordinary/Nix checks independent of public repository network availability.


`python3 scripts/container-release-test.py` uses only offline command doubles
and policy fixtures. It rejects missing/ambiguous/red/skipped/wrong-source or
wrong-app source gates, invalid annotations and release context, changed bytes,
failed smoke/provenance/readback and stable downgrades. It checks actual shell
ordering, not merely a parallel description of it. Ordinary strict verification
and container CI run these controls; only the separately authorized tagged
workflow can provide real OCI attestation/publication evidence.


Release-image controls also model the published-only by-tag API refusal and
validate numeric draft ID/tag/state through the same helper as production.
The manual GET-only `check-draft` operation checks real Actions token visibility
against an existing draft before freezing the next tag; offline doubles alone
are not that proof. See `containers/README.md` and `D-175`.


`python3 scripts/container-release-auth-test.py` executes the real private-home
helper without a registry or real credentials. It covers shared paths, absent
credentials, malformed data, permissive modes, symlinks, invalid cleanup paths
and preservation of the original home. Strict verification and container CI run
these controls; the action's actual credential access still needs rehearsal.


Manual `check-registry-auth` rehearses actual draft access, isolated Docker login,
Node's home credential read and a registry read before another immutable tag.
Only packages-read is granted, the publisher is skipped and no image or
attestation is written. A passing rehearsal is not a successful publication.


`descriptor_io.rs` exercises the safe public pipe/close/read/write fixture in
both profiles, native execution and both target object headers. Four additional
`owned-fd-sdk-io-*` compile-fail cases retain exact `SL0453` spans/rendering for
borrowed/generic close, wrong pipe result and a private read-hook alias.
`scripts/descriptor-io-check.sh`, called by runtime-check, independently injects
read/write/pipe/signal failures and checks binary bytes, initialized spare guards,
one syscall, short progress/backpressure, no-op/EOF, fd0, SIGPIPE pending/mask
state and fail-closed control errors. Public owner code and the oracle run under
ASan/UBSan and Valgrind when available; strict mode refuses tool skips. The ARM
matrix executes both profiles through QEMU. The existing descriptor leak controls
remain independent. Expected panic children release only their raw fixture FDs
at exit; this is not a production cleanup-unwinding guarantee.

`descriptor-io-public-check.c` and `support/descriptor_io_public.slp` additionally
exercise 23 public API fault/cost paths in both profiles/targets, with allocation
and descriptor ledgers and a second pass that requires fd0 acquisition. They
clobber errno and the runtime slot during allocation to test captured errors,
include cold-reserve error state, and reject an extra-allocation negative control.
The script compares the exact cost tables across targets/profiles and runs native
ASan/UBSan and Valgrind when available. Tool skips are failures in strict mode.
C bridges use at least `-O1` so Nix hardening keeps `_FORTIFY_SOURCE` enabled;
the Slopium objects still independently exercise dev and release profiles.
The Valgrind-only stdio finalizer closes exactly the known inherited standard
streams after the fixture's owner/allocator assertions, never arbitrary FDs.
Independent controls require a clean stdio baseline and exactly two rejected
leaks (ordinary and fd0) in each profile, with the same finalizer and checker.
Sanitizer executables retain their reporting streams through teardown.
The raw fd0 child explicitly releases baseline stdin before acquisition; its
finalizer then leaves slot zero alone, so a leaked owner there remains visible.


`descriptor_wait.rs` covers the five `std:io:wait` exports in both profiles,
native execution, both target object headers and canonical new sources. Four
`owned-fd-sdk-wait-*` fixtures assert exact `SL0453` codes, spans and rendering
for consuming/generic/extern replacements and a private bridge alias. LSP
completion exposes only the five public exports. Nested source/archive tests
keep `io:wait` mapped to `io/wait.slp`, without changing existing flat paths.

`scripts/descriptor-wait-check.sh` is called by runtime-check. Its 36-cell strict
matrix covers both target/profile native/public/fault-cost links, native memory
checks, extra-allocation negatives, three native mutation negatives and stdio
baselines/leak controls. The native oracle exercises real close-triggered wakeup,
ignored cancellation bytes, HUP draining, checked metadata, fd0, clock failures,
overflow, timeout rounding/clamping, EINTR and cancellation/expiry/data ordering.
Fortified `__poll_chk` retains span validation before the same fault oracle.
The compiled public oracle covers 23 paths and both ordinary/fd0 acquisition,
checks every written suffix, one unchanged deadline and cumulative errors,
clobbers errno/the slot during allocation, and requires empty allocation/owner
ledgers. Exact cost tables must match across profiles/targets; an extra allocation
must fail. Valgrind-only stdio cleanup never sweeps arbitrary FDs; independent
controls require zero baseline errors and exactly ordinary/fd0 leak failures.
Artifacts, including failure logs, remain under ignored `target/descriptor-wait.*`.
A started or skipped matrix is not a passing acceptance result.


## Editor module navigation

The LSP unit tests cover current lossless module operands, UTF-16 positions,
namespace precedence, incomplete forms and honest missing context. The
`module_definition` integration test sends real stdio requests through a path
dependency and target-selected module, retaining imported-symbol ranges and
checking that navigation creates no lockfile. `scripts/nvim-check.sh` exercises
module definition, Ctrl-] and Ctrl-left-click with a live client and persistent
buffer, without personal editor configuration or generated ctags files.


`net_resolver.rs` checks bounded resolution through real bundled sources in both
profiles and both object targets, plus exact SDK signatures/private cancellation
hooks. `scripts/net-resolver-check.sh` uses deterministic resolver interposition,
not an external DNS server. It covers helper admission/reap, inherited-FD closure
including procfs fallback, cancellation/expiry/EINTR, strict frame+EOF, native/EAI
cause preservation, fd0, result limits and application fork provenance in both
profiles, ASan/UBSan, Valgrind and AArch64/QEMU. Three compiled mutation controls
must reject inherited FDs, overwritten causes and forgotten pending children.
Missing optional tools are reported and rejected by SLOPIUM_STRICT; raw memory
reports stay under target/net-resolver-check rather than terminal output.
The poll oracle covers both plain `poll` and fortified `__poll_chk`, retaining
its span check. A separate sanitized build forces the checked entry so header
selection cannot silently bypass interrupted-poll injection on another host.
The genuine `-O0` builds undefine `_FORTIFY_SOURCE`, which requires optimization;
release and forced checked-entry builds retain the toolchain's hardening.
Oracle processes start with `close_fds=True`, excluding unrelated CI-runner
FDs from their ledger. Fixture-created application FDs still exercise helper
closure, and the inherited-FD negative control remains mandatory.

The idle-helper oracle now uses `sl_rt_net_resolver_reap`, then independently
requires ECHILD; it never manually reaps a runtime helper to make cleanup pass.
A forced pending-reap case proves drain expiry retains its slot and starts no
new child. The Slopium fixture calls the same public reap path before exit.

CI retains resolver failure logs as separate short-lived cargo/verify artifacts.
The script reports only the failing stage, status and log path, and overwrites
its result marker at startup so an earlier pass cannot hide a later failure.
The strict CI job also runs the native resolver matrix before the longer full
suite, so toolchain/process-boundary failures surface early; the full verify
gate remains unchanged and repeats its runtime checks.


## Editor source aliases

`editor_tests.rs` keeps the original unsaved-module expectation and includes its
diagnostics on failure. Deterministic regressions cover saved/unsaved aliases,
missing parent directories, encoded client URIs, exact diagnostic ranges, entry
validation, library anchors and dependency/target-selected overlays. The
`source_alias` integration test sends real stdio requests for an unsaved module
through an escaped symlink path, checks versioned diagnostics and local/std
navigation, and requires unchanged source files and no generated lockfile.

## Native TCP foundation

`scripts/net-tcp-check.sh` builds `net_tcp_native.c` in development/release,
ordinary and ASan/UBSan configurations. It checks IPv4/IPv6 loopback, ephemeral
ports, flags, endpoint roundtrips, binary trailing bytes/EOF, borrowed shutdown,
explicit reuse policies (all flag combinations and V6ONLY), invalid metadata,
cancellation-before-expiry, fd0, unchanged failed-query output, close counts and
the final FD ledger. A fake
pending connect exercises writable/SO_ERROR-zero without an established peer;
rollback deliberately clobbers errno. Two compiled mutations must fail their
assertions when peer proof or rollback close is removed. Oracles exclude
unrelated inherited runner descriptors and disable core files. Logs remain in
`target/net-tcp-check`; only status and paths are printed on failure.

The native oracle also forces short writes and TCP backpressure with a small
send buffer, drains every queued binary byte before EOF, observes reset and
SIGPIPE-safe EPIPE, and reserves a non-listening port for real refusal checks.
`net_tcp_faults.c` injects socket/options/bind/listen/accept/query/shutdown and
connect/wait failures. It checks each rollback FD ledger and preserved errno,
all-or-nothing query output, truncated/unsupported/mapped replies, EINTR without
restarting connect, and cancellation/expiry after socket acquisition, connect
and peer proof. The fortified poll entry is forced in a separate ASan/UBSan
cell. Both native oracles run under Valgrind and AArch64/QEMU when available;
missing tools fail a strict run rather than count as passing those cells.
Valgrind binaries close only inherited test stdio after their owner ledgers,
using the existing stdio helper. Baseline and ordinary/fd0 leak controls prove
that all-FD tracking still rejects real leaks rather than suppressing them.

The host compiler is `cc` (or `SLOPIUM_HOST_CC`), never an ambient cross `CC`.
Dev-only fortify undefines reach cpp after compiler-wrapper definitions; release
hardening stays enabled. A focused host pass is not the full cross/memory gate.

`scripts/net-tcp-public-check.sh` links `net_tcp_public.slp` to a separate C
oracle and checks 27 whole public operations in both profiles. Fixed allocation
count/byte budgets include endpoint staging and ordinary Error/Result wrappers.
All allocations poison both errno and the runtime error slot; all fresh socket
owners must be adopted before wrapper allocation. Exact call/close counts,
ordinary/fd0 factory outputs and immediate descriptor-number reuse are checked
before and after scope cleanup. Waiting accept must retry injected EINTR/readiness
races, but must stop when the same deadline expires between attempts (a fake
monotonic clock advances at the failed accept, without sleeps). Extra-allocation
and leaked-descriptor controls must fail. Host ASan/UBSan, Valgrind and actual
AArch64/QEMU cells compare the same budgets; strict mode refuses missing tools.
No old expectation is regenerated to accommodate a budget change.

`net_tcp.rs` checks the canonical checked SDK, private native/adoption hooks,
indirect exports and exact symbols. Its public fixture executes IPv4/IPv6 TCP
in both host profiles and verifies ELF objects for both compiler targets,
including half-close/trailing binary bytes, address roundtrips, local/native
error domains and cancellation precedence. Three additional compile-fail cases
retain stable SL0453/SL0200 codes and source spans. AArch64 object generation is
not AArch64 execution, and these checks do not replace the remaining native
fault/cost, memory and cross-execution acceptance matrix.


## Hostname dial gate

`scripts/net-dial-check.sh` compiles the complete checked `dial` wrapper into
public oracles for dev/release on both targets. Thirty cases cover system
candidate ordering up to the 64-result bound, first success/fallback/exhaustion,
terminal errors, separate resolver/errno causes, local validation, missing or
finite deadlines and borrowed cancellation. Allocation/free callbacks poison
the runtime error slot and errno, require adoption before ordinary allocation,
and check fixed call/byte budgets and zero leaked allocations/FDs for both
ordinary and fd0 results, with immediate descriptor-number reuse.

Actual wrapper mutations reset each candidate's deadline or translate resolver
errors into I/O errors; both compiled controls must SIGABRT in the same oracle.
Native cells run under ASan/UBSan and all-FD Valgrind; ARM cells execute under
QEMU, not merely object inspection. Missing tools fail strict mode. Child runs
have finite timeouts, core dumps are disabled and logs are retained as CI
artifacts. The separate net-dial project uses the real managed helper and real
IPv4/IPv6 loopback sockets, validates cancellation-before-expiry and port checks,
drains binary trailing data through EOF and explicitly reaps the helper. It
also runs in the project/core-boundary/runtime/cross/object companion gates.

## Monotonic sleep

`monotonic-sleep` exercises the public `std:time:sleep` result, negative inputs,
zero after an error and a real monotonic elapsed-duration lower bound. It runs
in both profiles through the project/runtime/cross/object gates. No upper
latency assertion depends on runner scheduling. The existing clock/entropy
fixture remains unchanged. The freestanding core gate additionally refuses
hosted clock/sleep definitions.

`scripts/time-check.sh` links `tests/runtime/time_sleep.c` against the real
runtime, both normally and with a wrapped `clock_nanosleep`. The wrapped proof
checks the monotonic clock, relative flags, exact normalization including the
largest signed duration, no syscall for zero/negative inputs, direct positive
error returns rather than unrelated `errno`, immediate interruption without
retry and clearing a previous error on success. Native runs include ASan/UBSan,
leak checks and Valgrind; strict runs require them and actual AArch64 GNU/QEMU
execution. The real wait checks only its monotonic lower bound.

## Replacement field reborrows

`field_reborrow.rs` checks that MIR reloads a pointer-shaped mutable pattern
binding after its owner is replaced, before the next reference-valued use.
The project fixture checks exact scalar observations rather than accepting a
noncanonical truthy bool from a stale enum tag. It covers struct and enum
fields, repeated replacement, branches/loops, String clone/shared reads, List
mutation, nested aggregate reads and scalar/fieldless-enum slot addresses.
Both native profiles run, both target profiles emit objects, and runtime/cross/
object gates include the same fixture for memory tools and actual ARM execution.
The old compiler must fail the new current-owner assertion; existing assertions
and diagnostic expectations are not changed.

## Package feature activation

`scripts/features-check.sh` runs from the packaging gate with its own workspace,
store and numbered logs under `target/features-check`. Actual native dev/release
builds cover disabled malformed subtrees, shared workspace activation, exact
root-package test counts, optional source admission, frozen growth/removal,
cache freshness, root CLI/default selection, read-only editor selection and the
disabled-import diagnostic span/note. Dependency suites
are not run from the application: the test gate selects the codec member itself.
With the cross C toolchain and qemu, the same gate builds and executes the
base/client/base transitions as actual AArch64 ELF in dev and release. A missing
tool is an explicit skip, and `SLOPIUM_STRICT=1` refuses that skip.
`slopium-manifest` unit tests additionally cover registry metadata, backtracking,
unknown/cyclic definitions, default inheritance, target-alias entry protection
and lock-format migration. Core
`feature_imports` tests retain `SL0450` spans and check namespace/subtree hints.

## Checked standard streams and pipe records

`scripts/runtime-check.sh` runs `stdio-check.sh` for both profiles and both GNU
targets, including actual AArch64/QEMU when available (mandatory in strict mode).
The C oracle injects flush failure, interruption, zero/short writes and checks
exactly one record syscall, byte identity and no fork/pipe after flush failure.
Real non-TTY pipes prove explicit visibility, binary stderr, preserved pending
SIGPIPE and 128 full-size records from four simultaneous processes without
interleaving. The public Slopium oracle checks typed operation/kind/raw cause and
partial progress even when allocation clobbers the status slot. A separate
fixture keeps binary stdout expectations, rejects newline injection/overflow and
is also run by project/cross/object gates. Native ASan/UBSan and Valgrind all-FD
checks retain the existing explicit stdio baseline; raw test children close only
their known inherited standard streams, never sweep arbitrary descriptors.
The native oracle also rejects two deliberately broken runtime copies in both
profiles: skipping pre-spawn flush and omitting the record's final LF. Each must
fail the precise flush-order or exact-write assertion, not merely exit nonzero.
