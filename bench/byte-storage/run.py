#!/usr/bin/env python3
"""Measure private byte-storage candidates; change no production source or ABI."""

import argparse
import csv
import hashlib
import json
import os
from pathlib import Path
import platform
import resource
import shutil
import struct
import subprocess
import tempfile


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def run(command, directory, label, stdout=None, expected_rejection=None, env=None):
    log = directory / (label + ".stderr")
    with log.open("wb") as errors:
        if stdout is None:
            with (directory / (label + ".stdout")).open("wb") as output:
                result = subprocess.run(command, stdout=output, stderr=errors, env=env)
        else:
            with stdout.open("wb") as output:
                result = subprocess.run(command, stdout=output, stderr=errors, env=env)
    if expected_rejection is not None:
        if (result.returncode not in (-6, 101)
                or expected_rejection not in log.read_text(errors="replace")):
            raise SystemExit(f"{label}: expected the named assertion/panic; see {log}")
    elif result.returncode:
        raise SystemExit(f"{label}: failed; see {log}")


def check_object(path, machine):
    data = path.read_bytes()
    if data[:6] != b"\x7fELF\x02\x01" or struct.unpack_from("<H", data, 18)[0] != machine:
        raise SystemExit(f"unexpected target object: {path}")


def validate_tables(work, study):
    base = (work / f"{study}-dev.csv").read_bytes()
    for suffix in ("dev-asan", "release", "release-asan"):
        if (work / f"{study}-{suffix}.csv").read_bytes() != base:
            raise SystemExit(f"{study}: profile/sanitizer counters differ")
    rows = list(csv.DictReader(base.decode().splitlines()))
    if study == "storage":
        lengths = [0, 1, 7, 8, 9, 63, 64, 65, 255, 256, 257, 4096, 65536]
        if [(int(r["width"]), int(r["mode"])) for r in rows] != [
            (width, mode) for width in lengths for mode in range(5)
        ]:
            raise SystemExit("storage: incomplete comparison matrix")
        for row in rows:
            mode, count, rounds = (int(row[k]) for k in ("mode", "warm_allocs", "rounds"))
            if rounds != 8 or (mode in (0, 2, 3) and count != {0: 2, 2: 0, 3: 3}[mode] * rounds):
                raise SystemExit("storage: allocation oracle differs")
    elif [int(r["allocs"]) for r in rows] != [0, 1, 1, 2, 1, 2, 2]:
        raise SystemExit("errors: allocation oracle differs")
    return digest(work / f"{study}-dev.csv")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--compiler", type=Path)
    parser.add_argument("--cc", default="cc")
    parser.add_argument("--outdir", type=Path)
    args = parser.parse_args()
    root = Path(__file__).resolve().parents[2]
    sources = root / "bench/byte-storage"
    compiler = (args.compiler or root / "target/debug/slopic").resolve()
    if not compiler.is_file():
        raise SystemExit("build slopic first, or pass --compiler")
    if args.outdir:
        work = args.outdir.resolve()
        work.mkdir(parents=True, exist_ok=False)
    else:
        (root / "target").mkdir(exist_ok=True)
        work = Path(tempfile.mkdtemp(prefix="byte-storage-", dir=root / "target"))
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    native = {"x86_64": "x86_64-unknown-linux-gnu", "aarch64": "aarch64-unknown-linux-gnu"}.get(platform.machine())
    if native is None:
        raise SystemExit("the native probe requires an x86-64 or AArch64 Linux host")
    print(f"Results and logs: {work}", flush=True)
    core = root / "runtime/slop_rt_core.c"
    original = core.read_text()
    anchor = "static void sl_mem_copy(void *destination, const void *source, uint64_t count) {"
    if original.count(anchor) != 1:
        raise SystemExit("core copy helper changed; review counter instrumentation")
    counted = work / "core-counted.c"
    counted.write_text(original.replace(anchor, "extern void r3_note_copy(uint64_t count);\n" + anchor + "\n    r3_note_copy(count);", 1))
    flags = ["-std=c11", "-Wall", "-Wextra", "-Werror", "-UNDEBUG", "-ffreestanding", "-fno-builtin"]
    wrappers = ["-Wl,--wrap=sl_rt_builder_pack_words", "-Wl,--wrap=sl_rt_string_from_words"]
    objects = {}
    for study, filename in (("storage", "storage.slp"), ("errors", "error.slp")):
        package = work / study
        package.mkdir()
        source = package / "main.slp"
        shutil.copyfile(sources / filename, source)
        support = sources / ("storage-probe.c" if study == "storage" else "error-probe.c")
        runtime = counted if study == "storage" else core
        wrap = wrappers if study == "storage" else []
        for profile in ("dev", "release"):
            opt = [] if profile == "dev" else ["--optimize"]
            base = [str(compiler), "--source-root", str(package), "--toolchain-dependency", "core", str(source), "--freestanding", "--library", "--emit", "obj", *opt]
            for target, machine in (("x86_64-unknown-linux-gnu", 62), ("aarch64-unknown-linux-gnu", 183)):
                obj = work / f"{study}-{profile}-{target}.o"
                run([*base, "--target", target, "-o", str(obj)], work, obj.stem)
                check_object(obj, machine)
                objects[study, profile, target] = obj
            obj = objects[study, profile, native]
            for sanitized in (False, True):
                label = f"{study}-{profile}" + ("-asan" if sanitized else "")
                executable = work / label
                extra = ["-O1", "-g", "-fsanitize=address,undefined", "-fno-omit-frame-pointer"] if sanitized else ["-O2"]
                run([args.cc, *flags, *extra, str(obj), str(support), str(runtime), *wrap, "-o", str(executable)], work, label + "-link")
                env = dict(os.environ, ASAN_OPTIONS="detect_leaks=1") if sanitized else None
                run([str(executable)], work, label, stdout=work / (label + ".csv"), env=env)
            print(f"{study}/{profile}: native, ASan/UBSan and both target objects ... ok", flush=True)
        validate_tables(work, study)
    # Reject reading spare capacity, corrupted fill and an extra allocation in
    # the warmed path. These mutations touch generated probe copies only.
    storage = (sources / "storage.slp").read_text()
    support = (sources / "storage-probe.c").read_text()
    range_anchor = "(range-ok (clone used) index 1)"
    fill_anchor = "uint64_t byte = (unsigned char)text[i];"
    alloc_anchor = "    fills += (uint64_t)length;"
    for text, anchor in ((storage, range_anchor), (support, fill_anchor), (support, alloc_anchor)):
        if text.count(anchor) != 1:
            raise SystemExit("probe changed; review negative controls")
    for mutant in ("capacity-read", "corrupt-fill", "extra-allocation"):
        obj = objects["storage", "release", native]
        c_source = work / (mutant + ".c")
        c_source.write_text(support)
        if mutant == "capacity-read":
            package = work / mutant
            package.mkdir()
            source = package / "main.slp"
            source.write_text(storage.replace(range_anchor, "(range-ok (* (len words) 8) index 1)", 1))
            obj = work / (mutant + ".o")
            run([str(compiler), "--source-root", str(package), "--toolchain-dependency", "core", str(source), "--freestanding", "--library", "--emit", "obj", "--optimize", "--target", native, "-o", str(obj)], work, mutant + "-compile")
        elif mutant == "corrupt-fill":
            c_source.write_text(support.replace(fill_anchor, "uint64_t byte = 0;", 1))
        else:
            c_source.write_text(support.replace(alloc_anchor, "    void *extra = sl_rt_alloc(1); sl_rt_free(extra);\n" + alloc_anchor, 1))
        executable = work / (mutant + "-native")
        run([args.cc, *flags, "-O2", str(obj), str(c_source), str(counted), *wrappers, "-o", str(executable)], work, mutant + "-link")
        expected = {
            "capacity-read": "self_check() == 42",
            "corrupt-fill": "byte study: slab differs from source pattern",
            "extra-allocation": "warm.allocs == 0",
        }
        run([str(executable)], work, mutant, expected_rejection=expected[mutant])
        print(f"negative control {mutant}: rejected ... ok", flush=True)
    manifest = {
        "compiler_sha256": digest(compiler), "core_sha256": digest(core),
        "native_target": native, "studies": {name: validate_tables(work, name) for name in ("storage", "errors")},
        "sources": {p.name: digest(p) for p in sorted(sources.iterdir()) if p.is_file()},
        "foreign_objects_only": True, "valgrind_ran": False, "negative_controls": 3,
    }
    (work / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n")
    print("Byte-storage study: 65 storage rows, 7 error cases, 3 rejected controls ... ok", flush=True)


if __name__ == "__main__":
    main()
