# The Slopium benchmark suite

The same seven kernels written five times — in Slopium, C, Rust, Python and
Java — built by this repository's `bench/run.py`, checked to agree on output,
and measured. The suite answers the question a comparison between languages
is always asked to answer honestly: same algorithm, same input, same output,
measured the same way, with every difference that remains a property of the
language and its toolchain.

Nothing here is a gate: `scripts/verify.sh` does not run it, because wall
time is not reproducible across machines. The tables below are a snapshot of
one machine; rerun the suite to see what your own hardware says.

## Running it

```sh
nix develop .#bench -c python3 bench/run.py
```

The bench shell carries every toolchain from one nixpkgs revision — GCC,
Rust, CPython, OpenJDK headless — which is what makes two runs on one machine
comparable. The harness finds the toolchain it benchmarks in this order: an
explicit `--slopic`, this repository's own `target/release/slopic`, `$SLOPIC`,
then `PATH`. A machine with the toolchain installed as a system package
should still see the local build win; `--quick` shortens a run to three
iterations while a kernel is being changed, and `--runs`, `--languages`,
`--kernels`, `--pin` and `--no-pin` narrow everything else.

Useful invocations:

```sh
python3 bench/run.py --languages slopium,c          # the compiler against cc
python3 bench/run.py --kernels fib,mandelbrot       # two kernels only
python3 bench/run.py --quick                        # while editing kernels
```

For builder-specific attribution, [the phase probes](builder-phases/README.md)
measure append, owned finalization and checksum separately, with a document-size
and piece-size matrix and matching C/Rust controls. They preserve this suite's
original kernels and store their own raw samples and compiler identity.

The landed builder work is summarized in the
[2026-12-14 final comparison](2026-12-14-builder-final.md), which reconciles
the original builder, the intermediate steps and the final packed
representation with the full snapshot below.

## What is measured

For every (kernel, language) pair, one warm-up run and then ten measured
runs. Each run is a fresh process, pinned to one core, timed end to end by a
small C wrapper (`rssrun.c`) that forks, execs, waits, and reports the
child's wall time and its peak RSS from the kernel's own accounting. The
wrapper is the floor under the RSS numbers, and it is deliberately tiny: a
Python harness cannot make this measurement, because every spawn primitive
it has leaves the child inheriting the interpreter's resident pages before
`exec`, and `ru_maxrss` keeps that peak.

- **Runtime** — the median of the measured runs, in milliseconds.
- **Peak RSS** — the median of `ru_maxrss` per run.
- **Artifact size** — the linked binary; for Python, the source it ships.
- **Compile time** — cold, artifact cache cleared first. C and Slopium
  compile one file per kernel; Rust and Java build all seven kernels in one
  invocation, whose total is reported under the table.
- **`slopium build`** — the project path through the manager, cold and warm,
  over `bench/slopium-project/fib`.

Every number, plus the environment metadata (CPU, kernel, tool versions),
lands in `results/<timestamp>.json` and a Markdown table beside it.
`results/` is build output and gitignored.

## The kernels

| kernel | what it exercises | size |
| --- | --- | --- |
| `hello` | process startup and exit: the cost of the runtime itself | — |
| `fib` | naive recursive Fibonacci, `n = 32`: call overhead | ~4.3M calls |
| `mandelbrot` | escape-time iteration, 200×200, 50 iterations: `f64` arithmetic | 40k pixels |
| `matmul` | naive i-j-k matrix multiply: `f64` plus memory access patterns | 160³ multiply-adds |
| `binary-trees` | build, walk and drop trees of depth 13, 14, 15: the allocator and the drop path | ~114k nodes |
| `hash-map` | 10,000 inserts then 10,000 lookups of xorshift-generated keys | 10k keys |
| `string-builder` | 50,000 records of `item <n>` appended to one growing buffer | ~540 KB |

The map keys come from a three-shift xorshift64 over a fixed seed, so every
language walks an identical key sequence. `binary-trees` leaves carry their
path tag, so the checksum is a function of the shape and not a node count.
Matrices are filled from formulas over the loop counters, because Slopium
has no integer-to-float conversion; the counters themselves are `f64` stepped
by `1.0` in every language, which keeps every value exact and every product
bit-identical.

## The fairness rules

- **One algorithm, one spelling.** The three loops of `matmul` run in the
  same order everywhere; the association of every floating-point expression
  is the same everywhere, because a last-ulp difference is a real
  difference. All five implementations of a kernel were checked to agree
  byte-for-byte before anything is measured — `mandelbrot` included, which
  means the float arithmetic agrees to the bit across five compilers. The
  one exception is `matmul`'s checksum, which each language prints with its
  own formatter and the harness compares with a 1e-9 relative tolerance.
- **Compiler flags are what the language normally ships.** `cc -O2`;
  `cargo build --release`; `slopic --emit exe --optimize --strip`, which is
  the release profile the manager drives; `javac` and `java` with default
  flags; CPython as it runs.
- **Every cost is kept.** Java's numbers include JVM startup; Slopium's
  arithmetic traps on overflow and its bounds checks never fold away; the
  `std:map` and `std:builder` entries measure the library written in
  Slopium, not a C library behind a façade. Where a language has an idiomatic
  fast path that is not the same data structure — CPython joins a list of
  parts rather than growing one buffer — it takes that path, and this file
  says so.

## Snapshot

One run, ten measured iterations per cell, on:

```text
2026-12-14, host "carbon" — Intel Core Ultra 7 265H (16 cores),
Linux 7.3.4, runs pinned to one core
slopic/slopium 0.17.0 (baabc36), gcc 16.2.0, rustc 1.102.0-nightly,
CPython 3.14.10, OpenJDK 21.0.13
```

Runtime (median, ms):

| kernel | slopium | c | rust | python | java |
| --- | ---: | ---: | ---: | ---: | ---: |
| hello | 2.4 | 2.0 | 2.4 | 12.7 | 43.8 |
| fib | 12.3 | 3.5 | 5.5 | 142.9 | 48.8 |
| mandelbrot | 12.6 | 3.2 | 3.3 | 227.7 | 60.1 |
| matmul | 16.6 | 2.8 | 6.1 | 538.9 | 60.0 |
| binary-trees | 3.9 | 3.8 | 4.2 | 26.6 | 41.6 |
| hash-map | 7.3 | 8.8 | 2.5 | 17.9 | 64.0 |
| string-builder | 8.3 | 3.3 | 3.3 | 26.5 | 74.7 |

Peak RSS (median, MB):

| kernel | slopium | c | rust | python | java |
| --- | ---: | ---: | ---: | ---: | ---: |
| hello | 1.9 | 1.9 | 2.2 | 12.5 | 54.7 |
| fib | 1.9 | 1.9 | 2.2 | 12.5 | 55.6 |
| mandelbrot | 1.9 | 1.9 | 2.1 | 12.5 | 56.6 |
| matmul | 2.2 | 2.3 | 2.5 | 15.5 | 58.0 |
| binary-trees | 3.5 | 3.3 | 4.1 | 15.0 | 58.9 |
| hash-map | 3.3 | 17.6 | 2.6 | 13.1 | 57.5 |
| string-builder | 2.4 | 2.2 | 2.7 | 16.6 | 58.5 |

Artifact size (KB) and cold compile time (s):

| kernel | slopium | c | rust | python | java |
| --- | ---: | ---: | ---: | ---: | ---: |
| hello | 18.1 / 0.26 | 15.6 / 0.11 | 436.3 / — | 0.1 / — | 0.4 / — |
| fib | 18.1 / 0.25 | 15.6 / 0.15 | 437.0 / — | 0.2 / — | 1.0 / — |
| mandelbrot | 22.1 / 0.24 | 15.7 / 0.11 | 437.8 / — | 0.9 / — | 1.0 / — |
| matmul | 26.1 / 0.21 | 15.7 / 0.11 | 463.8 / — | 1.1 / — | 1.4 / — |
| binary-trees | 18.1 / 0.21 | 15.8 / 0.16 | 438.6 / — | 0.9 / — | 1.0 / — |
| hash-map | 22.1 / 0.25 | 15.7 / 0.14 | 454.0 / — | 0.9 / — | 1.1 / — |
| string-builder | 22.1 / 0.21 | 15.8 / 0.13 | 439.0 / — | 0.4 / — | 1.1 / — |

Rust builds all seven kernels in one `cargo build --release` (0.79 s here),
Java in one `javac` (0.67 s). The project path through the manager,
`slopium build --release` over `bench/slopium-project/fib`, is 0.84 s cold
and 0.01 s warm.

## What the numbers say

Read them as one machine's word, not a verdict — but several findings are
structural rather than incidental:

- **Startup and footprint are the strong story.** A Slopium program is
  speaking in ~2.4 ms and ~1.9 MB, with an 18 KB binary next to Rust's 436 KB
  of static standard library and Java's ~55 MB RSS. A JVM pays for its
  runtime on every one of these kernels before its first line of user code
  runs.
- **The numeric kernels run 3–6× behind `cc -O2` and 2–4× behind Rust in this
  run.** `fib` and `mandelbrot` measure call overhead and scalar `f64`
  throughput; the gap is the price of the checked arithmetic the language
  promises, bounds checks that never fold away, and a pipeline with no
  vectorizer. The element read of a list still goes through a call, which is
  most of `matmul`'s distance from C; the unchanged kernel reads through
  `get-ref` and `clone`.
- **Allocation is competitive today.** `binary-trees` — build, walk and drop
  114,000 nodes — lands level with `malloc` and Box's drop glue: 3.9 ms
  against C's 3.8 and Rust's 4.2, which is the allocator doing its job rather
  than the optimizer's.
- **`hash-map` measures the library, and its rehash is linear now.** After
  the linear-rehash fix, 10,000 keys take 7.3 ms in this run, ahead of C
  (8.8), Python (17.9) and Java (64.0), but still about 3× behind Rust's
  tuned `HashMap` (2.5), and larger sizes remain a separate benchmark.
- **`string-builder` shows what compact storage fixed and what remains.**
  50,000 records now take 8.3 ms and 2.4 MB RSS, against C's 3.3 ms / 2.2 MB
  and Rust's 3.3 ms / 2.7 MB; the 2026-09-03 word-per-byte snapshot took
  15.3 ms and 9.5 MB, with 4.3 MB of live buffer elements. The remaining wall
  gap is mostly checked String byte reads (a runtime call per byte) and
  repeated `"item "` literal allocations, not buffer growth.

## Layout

```text
bench/
├── run.py              the harness: build, verify, measure, report
├── 2026-12-14-builder-final.md  final builder comparison and goal disposition
├── rssrun.c            the measuring wrapper (wall time, peak RSS)
├── slopium/            one .slp file per kernel, run through slopic
├── c/                  one .c per kernel, cc -O2
├── rust/               one bin per kernel, cargo build --release
├── python/             one script per kernel, CPython
├── java/               one class per kernel, javac + java
├── slopium-project/    a fib project for the manager's cold/warm numbers
└── results/            output of a run; gitignored
```

## Limits

Wall time on one laptop is evidence, not law: CPU frequency scaling,
thermal state, and whatever else the machine is doing all move these
numbers. The suite pins to one core and takes medians, but the honest
comparison is between rows of one table, on one machine, from one run —
never between this file and a number someone else measured tomorrow. The
kernel set is deliberately small and does not cover I/O, concurrency
(no language here has Slopium threads to compare against), or programs large
enough for whole-program optimization to matter.
