use slopic_core::{
    compile, compile_to_object, CompileOptions, CompileRequest, EmitKind, STD_PACKAGE,
};
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT_TEST: AtomicUsize = AtomicUsize::new(0);

fn directory() -> PathBuf {
    let id = NEXT_TEST.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!("slopic-updates-{}-{id}", std::process::id()));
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

#[test]
fn numeric_updates_preserve_values_places_and_rhs_order() {
    let fixture =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/projects/pass/numeric-updates");
    let expected = fs::read(fixture.join("expected.stdout")).unwrap();
    let directory = directory();
    for optimize in [false, true] {
        let output = directory.join(format!("program-{optimize}"));
        let mut request = request(fixture.join("src/main.slp"), output.clone(), optimize);
        request.source_root = Some(fixture.join("src"));
        compile(&request).unwrap();
        let result = Command::new(output).output().unwrap();
        assert_eq!(result.status.code(), Some(0), "{result:?}");
        assert_eq!(result.stdout, expected, "optimize={optimize}");
        assert!(result.stderr.is_empty(), "{result:?}");
    }
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn numeric_updates_keep_integer_traps_in_both_profiles() {
    let cases = [
        ("9223372036854775807 : i64", "(+= n 1)", "integer overflow"),
        ("255 : u8", "(++ n)", "integer overflow"),
        ("0 : u8", "(-- n)", "integer overflow"),
        ("-128 : i8", "(-- n)", "integer overflow"),
        ("0 : u16", "(-= n 1)", "integer overflow"),
        ("40000 : u16", "(*= n 2)", "integer overflow"),
        ("1 : i64", "(/= n 0)", "division by zero"),
        ("1 : u8", "(%= n 0)", "division by zero"),
        (
            "-9223372036854775808 : i64",
            "(/= n -1)",
            "integer overflow",
        ),
        (
            "-9223372036854775808 : i64",
            "(%= n -1)",
            "integer overflow",
        ),
    ];
    let directory = directory();
    for optimize in [false, true] {
        for (index, (value, update, message)) in cases.iter().enumerate() {
            let input = directory.join(format!("trap-{index}-{optimize}.slp"));
            fs::write(
                &input,
                format!("(fn main () -> i32 (let mut n {value}) {update} 0)\n"),
            )
            .unwrap();
            let output = input.with_extension("out");
            compile(&request(input, output.clone(), optimize)).unwrap();
            let result = Command::new(output).output().unwrap();
            assert_eq!(
                result.status.code(),
                Some(101),
                "case {index}, optimize={optimize}: {result:?}"
            );
            assert_eq!(
                String::from_utf8_lossy(&result.stderr),
                format!("slopium runtime error: {message}\n")
            );
        }
    }
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn numeric_updates_encode_for_both_backends() {
    let source = "(struct Count ((value u8)))
        (fn change ((count &mut Count)) -> unit
          (match count ((Count :value value)
            (do (+= value 3) (*= value 2) (-= value 1) (/= value 2) (%= value 7)
                (++ value) (-- value)))))
        (fn main () -> i32
          (let mut count (Count :value 2)) (change &mut count) 0)";
    for target in ["x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu"] {
        for optimize in [false, true] {
            let options = CompileOptions {
                target: target.into(),
                optimize,
                ..CompileOptions::default()
            };
            compile_to_object("updates.slp", source, &options).unwrap();
        }
    }
}

#[test]
fn numeric_update_targets_have_precise_analysis_occurrences() {
    let source = "(fn main () -> i32 (let mut n 0) (+= n 2) (++ n) 0)";
    let analysis =
        slopic_core::analysis::analyze_source("updates.slp", source, &CompileOptions::default());
    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    for prefix in ["(+= ", "(++ "] {
        let offset = source.find(prefix).unwrap() + prefix.len();
        let symbol = analysis.symbol_at(offset).expect("update target resolves");
        assert_eq!(symbol.name, "n");
        assert_eq!(
            analysis
                .occurrences
                .iter()
                .filter(|occurrence| occurrence.span.start == offset
                    && occurrence.span.end == offset + 1)
                .count(),
            1
        );
    }
}

#[test]
fn numeric_update_formatting_is_idempotent() {
    let source = "(fn main () -> i32 (let mut n 0) (+= n (do (set n 100) 5)) (++ n) (-- n) 0)";
    let options = slopic_core::syntax::FormatOptions::default();
    let formatted = slopic_core::syntax::format_source("updates.slp", source, &options).unwrap();
    assert_eq!(
        formatted,
        slopic_core::syntax::format_source("updates.slp", &formatted, &options).unwrap()
    );
}

#[test]
fn numeric_update_fixtures_use_canonical_format() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let options = slopic_core::syntax::FormatOptions::default();
    for path in [
        "tests/projects/pass/numeric-updates/src/main.slp",
        "tests/projects/pass/numeric-updates/src/updates.slp",
        "examples/numeric-updates.slp",
        "tests/projects/runtime-fail/update-add/src/main.slp",
        "tests/projects/runtime-fail/update-dec-byte/src/main.slp",
        "tests/projects/runtime-fail/update-div-zero/src/main.slp",
        "tests/projects/runtime-fail/update-inc-byte/src/main.slp",
        "tests/projects/runtime-fail/update-rem-zero/src/main.slp",
    ] {
        let source = fs::read_to_string(root.join(path)).unwrap();
        assert_eq!(
            source,
            slopic_core::syntax::format_source(path, &source, &options).unwrap(),
            "noncanonical fixture: {path}"
        );
    }
}

#[test]
fn numeric_update_synthetic_calls_do_not_mask_rhs_names() {
    let source = "(fn main () -> i32 (let mut n 0) (let step 2) (+= n step) 0)";
    let analysis =
        slopic_core::analysis::analyze_source("updates.slp", source, &CompileOptions::default());
    assert!(analysis.diagnostics.is_empty());
    let offset = source.find("n step").unwrap() + 2;
    assert_eq!(analysis.symbol_at(offset).unwrap().name, "step");
    assert!(analysis.symbol_at(source.find("+=").unwrap()).is_none());
}
