use slopic_core::{compile, CompileOptions, CompileRequest, EmitKind, STD_PACKAGE};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/projects/pass/display")
}

fn request(output: &Path, target: &str, optimize: bool, emit: EmitKind) -> CompileRequest {
    let root = fixture();
    CompileRequest {
        input: root.join("src/main.slp"),
        source_root: Some(root.join("src")),
        excluded_modules: Vec::new(),
        named_modules: Vec::new(),
        dependencies: Vec::new(),
        toolchain_dependencies: vec![STD_PACKAGE.into()],
        output: Some(output.into()),
        emit,
        options: CompileOptions {
            target: target.into(),
            optimize,
            ..CompileOptions::default()
        },
        runtimes: Vec::new(),
        cc: "cc".into(),
    }
}

#[test]
fn borrowed_display_and_legacy_printers_run_in_both_profiles() {
    let directory =
        std::env::temp_dir().join(format!("slopic-display-native-{}", std::process::id()));
    fs::create_dir(&directory).unwrap();
    for optimize in [false, true] {
        let output = directory.join(format!("main-{optimize}"));
        compile(&request(
            &output,
            slopic_core::codegen::DEFAULT_TARGET,
            optimize,
            EmitKind::Executable,
        ))
        .unwrap();
        let result = Command::new(output).output().unwrap();
        assert_eq!(result.status.code(), Some(0), "{result:?}");
        assert_eq!(
            result.stdout,
            fs::read(fixture().join("expected.stdout")).unwrap()
        );
        assert!(result.stderr.is_empty(), "{result:?}");
    }
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn display_encodes_objects_for_both_targets_and_profiles() {
    let directory =
        std::env::temp_dir().join(format!("slopic-display-objects-{}", std::process::id()));
    fs::create_dir(&directory).unwrap();
    for (target, machine) in [
        ("x86_64-unknown-linux-gnu", 62),
        ("aarch64-unknown-linux-gnu", 183),
    ] {
        for optimize in [false, true] {
            let output = directory.join(format!("{target}-{optimize}.o"));
            compile(&request(&output, target, optimize, EmitKind::Object)).unwrap();
            let bytes = fs::read(output).unwrap();
            assert_eq!(&bytes[..6], b"\x7fELF\x02\x01");
            assert_eq!(u16::from_le_bytes([bytes[18], bytes[19]]), machine);
        }
    }
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn display_sources_are_canonically_formatted() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    for name in [
        "std/core/fmt.slp",
        "std/core/float.slp",
        "std/core/result.slp",
        "std/std/fmt.slp",
        "std/std/io.slp",
        "tests/projects/pass/display/src/main.slp",
    ] {
        let path = root.join(name);
        let source = fs::read_to_string(&path).unwrap();
        let formatted = slopic_core::syntax::format_source(
            name,
            &source,
            &slopic_core::syntax::FormatOptions::default(),
        )
        .unwrap();
        if std::env::var_os("SLOPIUM_FORMAT_DISPLAY_224").is_some() {
            fs::write(&path, formatted).unwrap();
        } else {
            assert_eq!(source, formatted, "{name}");
        }
    }
}
