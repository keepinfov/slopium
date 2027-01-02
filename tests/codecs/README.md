# Pinned public codec consumer

`Slopium.toml` pins the reviewed JSON/HTTP fixes by full public Git commit IDs.
`sources.json` additionally records their normalized package archive digests and
expected package test counts. These revisions are review candidates, not tagged
package releases. No path dependency or moving branch is an equivalent pin.

`scripts/codec-check.py --target <GNU target> --profile dev|release` resolves in
a fresh temporary store, compares the graph/archives with those pins, verifies
the store, then runs the actual 88 JSON, 113 HTTP and 19 consumer tests. Sources
copied from the store are tested in owner-writable temporary directories, never
in the store. Only those disposable copies may update their library locks to the
compiler/runtime/std version under test; store bytes and modes remain unchanged.
Cross runs require the GNU driver and explicit QEMU execution of an AArch64 ELF.
Missing tools and unexpected test counts fail rather than report a passing skip.

The initial source fetch requires network access. Subsequent checks/tests use
`--offline`/`--frozen`; frozen locks must stay unchanged. A lock is generated for
the compiler/runtime/std under test, not committed with one old bundled-library
version. The tracked fixture is never rewritten by the gate. The source digests
remain fixed across toolchain releases, unless a deliberate source-pin update
is reviewed. Current digests also match independent local Git resolution of the
same public commit trees.

Build the checked-out `slopium` and `slopic` debug binaries first, or explicitly
set `SLOPIUM` and `SLOPIC` to the intended pair. Python 3.11+ is required. The
ordinary offline controls in `scripts/codec-check-test.py` check identity,
architecture and refusal paths without network; they are not execution evidence
for the codecs. Source pins/digests do not authenticate a source author or sign
a binary artifact. No compiler networking or package/lock format is introduced.

CI builds the checked-out compiler in each matrix leg and executes all four
GNU target/profile combinations. The aggregate `codecs` check must succeed
before either container variant can publish. Offline controls are also part
of `verify.sh`; network integration is deliberately a separate required job.

The typed JSON candidate additionally covers strict required/optional fields,
null rejection, ordered nested validation errors and storing an optional decoded
value in a concrete generic struct field. Its full Git pin and archive digest
identify the tested source; no new package release tag is implied.

The incremental HTTP pin exports `httplop:read` separately from the finite codec
surface in `httplop:lib`. Seven additional consumer tests exercise fragmented
binary requests, one-byte chunk/trailer input, pipeline cursors over unchanged
caller storage, HEAD response context, close-delimited EOF, latched truncation,
recoverable invalid ranges and exact/one-past body limits. The original twelve
consumer tests and the upstream finite codec tests remain unchanged.

The normalized HTTP archive was independently resolved from the public Git
source and a local Git checkout of the same full commit; both archive bytes and
SHA256 match. Its reader sources, example and measurement support are carried
in the package. The package's own four-cell CI runs the public cost oracle,
compiled negative controls and native Valgrind; this consumer gate checks the
real package tests and external API, not a second copy of that cost harness.
The final report uses the reviewed source test counts and the explicit consumer
count; an offline regression prevents stale hard-coded summaries.
