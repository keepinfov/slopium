use slopic_core::{compile, CompileOptions, CompileRequest, EmitKind, STD_PACKAGE};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn directory(label: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("slopic-bytes-{label}-{}", std::process::id()));
    fs::create_dir(&path).unwrap();
    path
}

fn request(input: &Path, output: &Path, optimize: bool) -> CompileRequest {
    CompileRequest {
        input: input.into(),
        source_root: None,
        excluded_modules: Vec::new(),
        named_modules: Vec::new(),
        dependencies: Vec::new(),
        toolchain_dependencies: vec![STD_PACKAGE.into()],
        output: Some(output.into()),
        emit: EmitKind::Executable,
        options: CompileOptions {
            optimize,
            ..CompileOptions::default()
        },
        runtimes: Vec::new(),
        cc: "cc".into(),
    }
}

#[test]
fn byte_buffers_and_canonical_error_reexports_run_in_both_profiles() {
    let fixture = root().join("tests/projects/pass/byte-buffer");
    let directory = directory("native");
    for optimize in [false, true] {
        let output = directory.join(format!("main-{optimize}"));
        compile(&request(&fixture.join("src/main.slp"), &output, optimize)).unwrap();
        let result = Command::new(output).output().unwrap();
        assert_eq!(result.status.code(), Some(0), "{result:?}");
        assert_eq!(
            result.stdout,
            fs::read(fixture.join("expected.stdout")).unwrap()
        );
        assert!(result.stderr.is_empty(), "{result:?}");
    }
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn byte_buffers_encode_for_both_targets_and_profiles() {
    let directory = directory("objects");
    for (target, machine) in [
        ("x86_64-unknown-linux-gnu", 62),
        ("aarch64-unknown-linux-gnu", 183),
    ] {
        for optimize in [false, true] {
            let output = directory.join(format!("{target}-{optimize}.o"));
            let mut settings = request(
                &root().join("tests/projects/pass/byte-buffer/src/main.slp"),
                &output,
                optimize,
            );
            settings.emit = EmitKind::Object;
            settings.options.target = target.into();
            compile(&settings).unwrap();
            let bytes = fs::read(output).unwrap();
            assert_eq!(&bytes[..6], b"\x7fELF\x02\x01");
            assert_eq!(u16::from_le_bytes([bytes[18], bytes[19]]), machine);
        }
    }
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn malformed_buffer_metadata_and_spare_capacity_trap_before_access() {
    let directory = directory("traps");
    let cases = [
        (
            "(Buffer :words (list) :used -1 :limit 8)",
            "size &buffer",
            "invalid state",
        ),
        (
            "(Buffer :words (list) :used 1 :limit 8)",
            "clear &mut buffer",
            "invalid state",
        ),
        (
            "(Buffer :words (list) :used 0 :limit -1)",
            "capacity &buffer",
            "invalid state",
        ),
        (
            "(Buffer :words (list) :used 0 :limit 9223372036854775807)",
            "limit &buffer",
            "invalid state",
        ),
        (
            "(Buffer :words (list (as u64 0)) :used 0 :limit 0)",
            "to-string &buffer",
            "invalid state",
        ),
        (
            "(Buffer :words (list (as u64 0)) :used 2 :limit 1)",
            "append-byte &mut buffer 0",
            "invalid state",
        ),
        (
            "(Buffer :words (list) :used 8 :limit 8)",
            "append-string &mut buffer &\"\"",
            "invalid state",
        ),
        (
            "(Buffer :words (list) :used 8 :limit 8)",
            "reserve &mut buffer 0",
            "invalid state",
        ),
        (
            "(Buffer :words (list) :used 8 :limit 8)",
            "truncate &mut buffer 0",
            "invalid state",
        ),
        (
            "(Buffer :words (list (as u64 255)) :used 0 :limit 8)",
            "byte-at &buffer 0",
            "index out of bounds",
        ),
        (
            "(Buffer :words (list (as u64 255)) :used 1 :limit 8)",
            "byte-at &buffer -1",
            "index out of bounds",
        ),
        (
            "(Buffer :words (list (as u64 255)) :used 1 :limit 8)",
            "byte-at &buffer 9223372036854775807",
            "index out of bounds",
        ),
    ];
    for (index, (owner, operation, message)) in cases.into_iter().enumerate() {
        let input = directory.join(format!("trap-{index}.slp"));
        fs::write(&input, format!("(take std:bytes Buffer size capacity limit clear truncate reserve append-byte append-string byte-at to-string)\n(fn main () -> i32 (let mut buffer {owner}) ({operation}) 0)\n")).unwrap();
        for optimize in [false, true] {
            let output = directory.join(format!("trap-{index}-{optimize}"));
            compile(&request(&input, &output, optimize)).unwrap();
            let result = Command::new(output).output().unwrap();
            assert_eq!(result.status.code(), Some(101), "{result:?}");
            assert!(result.stdout.is_empty(), "{result:?}");
            assert_eq!(
                result.stderr,
                format!("slopium runtime error: byte buffer: {message}\n").as_bytes()
            );
        }
    }
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn private_word_planning_reaches_the_signed_bound_in_both_profiles() {
    let directory = directory("planning");
    let input = directory.join("main.slp");
    fs::copy(root().join("std/core/bytes.slp"), &input).unwrap();
    for optimize in [false, true] {
        let output = directory.join(format!("planning-{optimize}"));
        let mut settings = request(&input, &output, optimize);
        settings.toolchain_dependencies = vec!["core".into()];
        settings.options.test_harness = true;
        compile(&settings).unwrap();
        let result = Command::new(output).output().unwrap();
        assert_eq!(result.status.code(), Some(0), "{result:?}");
        assert!(result.stderr.is_empty(), "{result:?}");
        assert!(String::from_utf8(result.stdout)
            .unwrap()
            .contains("byte count planning does not round through signed overflow ... ok"));
    }
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn byte_buffer_sources_are_canonical() {
    for name in [
        "crates/slopic-core/tests/support/byte_buffer_cost.slp",
        "std/core/bytes.slp",
        "std/core/io.slp",
        "std/std/bytes.slp",
        "std/std/io.slp",
        "tests/projects/pass/byte-buffer/src/main.slp",
        "tests/projects/runtime-fail/byte-buffer-bounds/src/main.slp",
        "tests/projects/runtime-fail/byte-buffer-metadata/src/main.slp",
    ] {
        let path = root().join(name);
        let source = fs::read_to_string(&path).unwrap();
        let formatted = slopic_core::syntax::format_source(
            name,
            &source,
            &slopic_core::syntax::FormatOptions::default(),
        )
        .unwrap();
        if std::env::var_os("SLOPIUM_FORMAT_BYTE_BUFFER").is_some() {
            fs::write(path, formatted).unwrap();
        } else {
            assert_eq!(source, formatted, "{name}");
        }
    }
}
