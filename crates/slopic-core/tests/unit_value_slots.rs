use slopic_core::{compile, CompileOptions, CompileRequest, EmitKind, STD_PACKAGE};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT_TEST: AtomicUsize = AtomicUsize::new(0);

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn directory() -> PathBuf {
    let id = NEXT_TEST.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!(
        "slopic-unit-value-slots-{}-{id}",
        std::process::id()
    ));
    fs::create_dir(&path).unwrap();
    path
}

fn request(input: PathBuf, output: PathBuf, optimize: bool) -> CompileRequest {
    CompileRequest {
        input,
        source_root: None,
        excluded_modules: Vec::new(),
        named_modules: Vec::new(),
        dependencies: Vec::new(),
        toolchain_dependencies: vec![STD_PACKAGE.to_owned()],
        output: Some(output),
        emit: EmitKind::Executable,
        options: CompileOptions {
            optimize,
            ..CompileOptions::default()
        },
        runtimes: Vec::new(),
        cc: "cc".into(),
    }
}

fn run(output: &Path) -> std::process::Output {
    Command::new(output).output().unwrap()
}

#[test]
fn unit_value_slots_keep_effects_and_arity_in_both_profiles() {
    let fixture = root().join("tests/projects/pass/unit-value-slots");
    let directory = directory();
    for optimize in [false, true] {
        let output = directory.join(format!("main-{optimize}"));
        compile(&request(
            fixture.join("src/main.slp"),
            output.clone(),
            optimize,
        ))
        .unwrap();
        let result = run(&output);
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
fn unit_value_slots_encode_for_both_targets() {
    let directory = directory();
    for target in ["x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu"] {
        for optimize in [false, true] {
            let output = directory.join(format!("{target}-{optimize}.o"));
            let mut settings = request(
                root().join("tests/projects/pass/unit-value-slots/src/main.slp"),
                output.clone(),
                optimize,
            );
            settings.emit = EmitKind::Object;
            settings.options.target = target.into();
            compile(&settings).unwrap();
            assert!(fs::metadata(output).unwrap().len() > 0);
        }
    }
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn unit_slot_sources_are_canonical() {
    let path = root().join("tests/projects/pass/unit-value-slots/src/main.slp");
    let source = fs::read_to_string(&path).unwrap();
    let formatted = slopic_core::syntax::format_source(
        "unit-value-slots.slp",
        &source,
        &slopic_core::syntax::FormatOptions::default(),
    )
    .unwrap();
    if std::env::var_os("SLOPIUM_FORMAT_UNIT_SLOT_FIXTURES").is_some() {
        fs::write(&path, formatted).unwrap();
    } else {
        assert_eq!(source, formatted, "{}", path.display());
    }
}

#[test]
fn direct_source_unit_bindings_remain_typing_errors() {
    let source = "(fn main () -> i32 (let value ()) 0)";
    let errors =
        slopic_core::compile_to_hir("unit.slp", source, &CompileOptions::default()).unwrap_err();
    assert!(errors.iter().any(|d| d.code == "SL0200" && d.message.contains("cannot bind a value of type `unit`")), "{errors:?}");
}
