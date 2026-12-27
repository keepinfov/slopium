# Byte-storage and I/O-error study

Issue #235 requires measured byte storage before a public byte/error API or
networking. `D-167` selected only Builder-local packing; `D-165` still defers
general narrow collections. These experiments change neither decision, nor
production sources, library exports, runtime symbols, `Result`, or list ABI.

The storage prototype is real Slopium with normal struct/list ownership. An
initialized `List u64` supplies contiguous backing words; logical byte length
is separate and checked before reads. Numeric low-byte-first access does not
assume a native-endian byte view. Retained capacity survives logical reset,
while old bytes cannot be read through the checked logical interface. The
private C fill function borrows already initialized, sized words, retains no
pointer and neither allocates nor resizes that owner.

Five strategies compare fresh Strings, the real `core:builder` plus `build`,
retained words, retained words with String snapshots, and fresh words. Input
creation is outside each interval; retained setup has its own cost interval.
Thirteen sizes span 0 through 64 KiB, with eight fills per size. Each decoded
byte must equal its source pattern; an independent native weighted checksum
also checks output. Tests cover NUL/high bytes, every tail offset, reset,
short overwrite after long content, clone, invalid metadata, rejected oversized
append with unchanged content, empty operations and overflow-safe ranges.

The separate core-only data prototype measures fieldless tags, a four-field
operation/category/raw-code/completed-count error, and `Result` wrappers.
The seven shapes are checked with three raw-code/progress pairs, including
local code zero and the signed progress limit. These are private candidate names,
not an accepted API or POSIX mapping. EOF and no-op are distinct. No syscall, retry loop or deadline is implemented.

## Reproduce

Build `slopic` from the production sources under investigation; its bundled
library must match this checkout. Run one study at a time. On a systemd user
session, the bounded local command used for this study is:

```sh
systemd-run --user --scope -p CPUQuota=50% -p MemoryHigh=1G \
  -p MemoryMax=2G -p MemorySwapMax=0 \
  nice -n 15 ionice -c 3 \
  python3 bench/byte-storage/run.py --compiler target/debug/slopic
```

Python uses only its standard library. The native C compiler needs ASan/UBSan;
missing sanitizer support is a failure, not a passing skip. `--cc` selects the
compiler, and `--outdir` must name a nonexistent directory. By default a fresh
results directory is retained under `target/`. Core dumps are disabled. Raw
child diagnostics go into separate files, not the terminal.

Both Slopium profiles execute natively and with ASan/UBSan. ELF objects for
both supported targets have their machine headers checked. **Foreign objects
are not foreign execution or Valgrind coverage.** Three generated-only mutants
must fail for their named assertion/panic: reading capacity instead of
initialized logical length, corrupting a fill byte, and adding a warmed-path
allocation. Production files and the
original experiment sources remain untouched.

## Interpreting costs

Allocator calls and requested live bytes are measured by the ordinary runtime
hooks, with an independent allocation ledger checked after every native case.
They are not RSS, allocator usable sizes, or timing results. `warm_peak_extra`
is above the retained baseline; cold retained storage must be considered too.
`warm_copy_bytes` counts the real core copy helper and word-to-String decoding;
pack/fill bytes count logical writes separately. Growth and element
initialization copies remain included. Counts describe semantic operations,
not measured processor memory traffic.

Only a generated runtime copy adds a copy-counter call. C support is built
without LTO and with assertions enabled. Native/sanitizer and dev/release CSVs
must match exactly; the manifest records source/compiler/core hashes. The
counter oracle deliberately fixes this study's baseline rather than asserting
that production representations can never change.

A zero warmed **buffer** allocation count is not zero whole-operation cost:
setup, filling bytes, immutable snapshots, `Slice`, `Result` and errors remain.
In particular, the existing FFI admits `&mut List`, not shared `&List`; snapshots
use the existing allocated `Slice` row rather than silently extending it.
[The initial observations](2026-12-27.md) retain these trade-offs and limits.
