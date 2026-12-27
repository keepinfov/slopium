use slopic_core::package::{analyze_package, PackageInput, PackageSource};
use slopic_core::{
    compile_package_to_mir, compile_package_to_object, compile_to_hir, CompileOptions,
};

fn file(namespace: Option<&str>, module: &str, source: &str) -> PackageSource {
    PackageSource {
        path: format!("{}/{module}.slp", namespace.unwrap_or("root")),
        namespace: namespace.map(str::to_owned),
        module: module.into(),
        source: source.into(),
    }
}

fn input(source: &str) -> PackageInput {
    PackageInput {
        name: "clone-evidence".into(),
        entry_module: "main".into(),
        files: vec![
            file(
                Some("core"),
                "clone",
                include_str!("../../../std/core/clone.slp"),
            ),
            file(None, "main", source),
        ],
    }
}

#[test]
fn a_bound_authorizes_builtin_clone_method_calls_and_method_values_on_both_targets() {
    let source = r#"
(take core:clone Clone)
(fn copied ((T : Clone)) ((value &T)) -> T (clone value))
(fn method ((T : Clone)) ((value &T)) -> T (Clone:clone value))
(fn main () -> i64
  (let value "owned")
  (let first (copied &value))
  (let second (method &first))
  (let copier Clone:clone : (Fn ((& String)) String))
  (let third (copier &second))
  (+ (len &value) (+ (len &first) (+ (len &second) (len &third)))))
"#;
    for target in ["x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu"] {
        for optimize in [false, true] {
            let options = CompileOptions {
                target: target.into(),
                optimize,
                ..CompileOptions::default()
            };
            let package = input(source);
            let analysis = analyze_package(&package, &options);
            assert!(analysis.program.is_some(), "{:?}", analysis.diagnostics);
            let program = analysis.program.unwrap();
            assert!(program
                .functions
                .iter()
                .any(|function| function.name.starts_with("core:clone:copy-value$")));
            let mir = compile_package_to_mir(&package, &options).unwrap();
            assert!(slopic_core::verify::verify_module("clone-evidence", &mir).is_empty());
            assert!(!compile_package_to_object(&package, &options)
                .unwrap()
                .is_empty());
        }
    }
}

#[test]
fn cloned_aggregate_fields_need_only_their_actual_parameter_evidence() {
    let source = r#"
(take core:clone Clone)
(struct Box (T) ((value T)))
(struct Phantom (T) ((value i64)))
(enum Maybe (T) Empty (Present ((value T))))
(fn boxed ((T : Clone)) ((value &(Box (List T)))) -> (Box (List T)) (clone value))
(fn optional ((T : Clone)) ((value &(Maybe (Array T 2)))) -> (Maybe (Array T 2)) (Clone:clone value))
(fn phantom (T) ((value &(Phantom T))) -> (Phantom T) (clone value))
(fn move-only (T) ((value T)) -> T value)
(fn main () -> i64
  (let box (Box :value (list "a" "b")))
  (let copied (boxed &box))
  (let item (Maybe:Present (array "a" "b")))
  (let other (optional &item))
  (let tag (Phantom :value 42) : (Phantom String))
  (let same (phantom &tag))
  (let moved (move-only copied))
  0)
"#;
    let analysis = analyze_package(&input(source), &CompileOptions::default());
    assert!(analysis.program.is_some(), "{:?}", analysis.diagnostics);
}

#[test]
fn aliases_and_the_std_facade_preserve_intrinsic_identity() {
    let mut package = input(
        r#"
(take std:clone (Clone :as Duplicable))
(fn copied ((T : Duplicable)) ((value &T)) -> T (Duplicable:clone value))
(fn main () -> i64 (let text "abc") (let other (copied &text)) (len &other))
"#,
    );
    package.files.insert(
        1,
        file(
            Some("std"),
            "clone",
            include_str!("../../../std/std/clone.slp"),
        ),
    );
    assert!(
        !compile_package_to_object(&package, &CompileOptions::default())
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_fn_signature_does_not_require_clone_for_its_parameter_or_result() {
    let source = r#"
(fn stored (T) ((step (Fn (T) T))) -> (Fn () i64)
  (lambda (step) () -> i64 42))
(fn main () -> i64 0)
"#;
    compile_to_hir("signature.slp", source, &CompileOptions::default()).unwrap();
}

#[test]
fn a_bounded_capture_keeps_the_existing_clonable_fn_contract() {
    let source = r#"
(take core:clone Clone)
(fn stored ((T : Clone)) ((value T)) -> (Fn () i64)
  (lambda (value) () -> i64 42))
(fn main () -> i64
  (let first (stored "owned"))
  (let second (clone first))
  (+ (first) (second)))
"#;
    compile_package_to_object(&input(source), &CompileOptions::default()).unwrap();
}

#[test]
fn unrelated_clone_traits_cannot_authorize_builtin_cloning() {
    let source = r#"
(trait Clone (fn copy ((value &Self)) -> Self))
(fn unused ((T : Clone)) ((value &T)) -> T (clone value))
(fn main () -> i64 0)
"#;
    let diagnostics =
        compile_to_hir("unrelated.slp", source, &CompileOptions::default()).unwrap_err();
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "SL0452"
                && diagnostic.message.contains("structural `Clone`")),
        "{diagnostics:?}"
    );
}

#[test]
fn user_impls_cannot_replace_structural_clone() {
    let source = r#"
(take core:clone Clone)
(impl Clone String (fn clone ((value &Self)) -> Self (clone value)))
(fn main () -> i64 0)
"#;
    let analysis = analyze_package(&input(source), &CompileOptions::default());
    assert!(analysis.program.is_none());
    assert!(
        analysis
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "SL0452"
                && diagnostic.message.contains("supplied by the compiler")),
        "{:?}",
        analysis.diagnostics
    );
}

#[test]
fn an_incompatible_canonical_protocol_is_not_structural_evidence() {
    let mut package = input("(fn main () -> i64 0)");
    package.files[0].source =
        "(export Clone) (trait Clone (fn clone ((value &Self)) -> Self))".into();
    let analysis = analyze_package(&package, &CompileOptions::default());
    assert!(analysis.program.is_none());
    assert!(
        analysis
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "SL0453"),
        "{:?}",
        analysis.diagnostics
    );
}

#[test]
fn incompatible_canonical_method_and_helper_signatures_point_at_the_core_contract() {
    for source in [
        "(export Clone) (trait Clone (fn clone ((value &Self)) -> i64)) (fn copy-value ((T : Clone)) ((value &T)) -> T (clone value))",
        "(export Clone) (trait Clone (fn clone ((value &Self)) -> Self)) (fn copy-value ((T : Clone)) ((value &T)) -> i64 0)",
    ] {
        let mut package = input("(fn main () -> i64 0)");
        package.files[0].source = source.into();
        let analysis = analyze_package(&package, &CompileOptions::default());
        assert!(analysis.program.is_none());
        assert!(analysis.diagnostics.iter().any(|diagnostic| {
            diagnostic.code == "SL0453"
                && diagnostic.file == "core/clone.slp"
                && diagnostic.span.end > diagnostic.span.start
        }), "{:?}", analysis.diagnostics);
    }
}

#[test]
fn existing_form_head_refusals_are_not_relaxed_by_clone() {
    let source = "(fn return () -> i64 0) (fn main () -> i64 0)";
    let diagnostics =
        compile_to_hir("reserved.slp", source, &CompileOptions::default()).unwrap_err();
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message.contains("head of a form")),
        "{diagnostics:?}"
    );
}

#[test]
fn generic_reference_arguments_do_not_gain_an_owned_clone_proof() {
    let source = r#"
(take core:clone Clone)
(fn copied ((T : Clone)) ((value T)) -> T (clone value))
(fn main () -> i64 (let text "owned") (let invalid (copied &text)) 0)
"#;
    let analysis = analyze_package(&input(source), &CompileOptions::default());
    assert!(analysis.program.is_none());
    assert!(
        analysis
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "SL0452"),
        "{:?}",
        analysis.diagnostics
    );
}

#[test]
fn unused_unbounded_clone_and_capture_bodies_have_source_diagnostics() {
    for (name, source) in [
        ("clone", "(fn unused (T) ((value &T)) -> T (clone value)) (fn main () -> i64 0)"),
        ("capture", "(fn unused (T) ((value T)) -> (Fn () i64) (lambda (value) () -> i64 0)) (fn main () -> i64 0)"),
        ("nested", "(struct Box (T) ((value T))) (fn unused (T) ((value &(Box (List T)))) -> (Box (List T)) (clone value)) (fn main () -> i64 0)"),
    ] {
        let diagnostics = compile_to_hir(name, source, &CompileOptions::default()).unwrap_err();
        assert!(diagnostics.iter().any(|diagnostic| diagnostic.code == "SL0452" && diagnostic.span.end > diagnostic.span.start && diagnostic.message.contains("structural `Clone`")), "{diagnostics:?}");
    }
}

#[path = "support/clone_cases.rs"]
mod clone_cases;

#[test]
fn new_clone_refusals_keep_codes_spans_and_rendering() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/compile_fail");
    let update = std::env::var_os("SLOPIUM_UPDATE_CLONE_SNAPSHOTS").is_some();
    for name in clone_cases::CASES {
        let path = root.join(name);
        let source = std::fs::read_to_string(&path).unwrap();
        let diagnostics = clone_cases::diagnostics(name, &source);
        // Serialize fields in the same declared order as the shared fixture gate.
        #[derive(serde::Serialize)]
        struct Row<'a> {
            code: &'a str,
            start: usize,
            end: usize,
            line: usize,
            column: usize,
        }
        let rows = diagnostics
            .iter()
            .map(|diagnostic| Row {
                code: &diagnostic.code,
                start: diagnostic.span.start,
                end: diagnostic.span.end,
                line: diagnostic.span.line,
                column: diagnostic.span.column,
            })
            .collect::<Vec<_>>();
        assert!(
            diagnostics
                .iter()
                .all(|diagnostic| matches!(diagnostic.code.as_str(), "SL0452" | "SL0453")),
            "{diagnostics:?}"
        );
        let json = format!("{}\n", serde_json::to_string_pretty(&rows).unwrap());
        let stderr = format!(
            "{}\n",
            diagnostics
                .iter()
                .map(|diagnostic| diagnostic.render(&source))
                .collect::<Vec<_>>()
                .join("\n\n")
        );
        if update {
            std::fs::write(path.with_extension("expect.json"), &json).unwrap();
            std::fs::write(path.with_extension("stderr"), &stderr).unwrap();
        }
        assert_eq!(
            std::fs::read_to_string(path.with_extension("expect.json")).unwrap(),
            json,
            "{name}"
        );
        assert_eq!(
            std::fs::read_to_string(path.with_extension("stderr")).unwrap(),
            stderr,
            "{name}"
        );
    }
}

#[test]
fn clone_fixture_and_its_harness_run_in_both_profiles() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/projects/pass/clone-capability");
    let directory =
        std::env::temp_dir().join(format!("slopic-clone-native-{}", std::process::id()));
    std::fs::create_dir(&directory).unwrap();
    for optimize in [false, true] {
        for test_harness in [false, true] {
            let output = directory.join(format!("main-{optimize}-{test_harness}"));
            slopic_core::compile(&slopic_core::CompileRequest {
                input: root.join("src/main.slp"),
                source_root: Some(root.join("src")),
                excluded_modules: Vec::new(),
                named_modules: Vec::new(),
                dependencies: Vec::new(),
                toolchain_dependencies: vec![slopic_core::STD_PACKAGE.into()],
                output: Some(output.clone()),
                emit: slopic_core::EmitKind::Executable,
                options: CompileOptions {
                    optimize,
                    test_harness,
                    ..CompileOptions::default()
                },
                runtimes: Vec::new(),
                cc: "cc".into(),
            })
            .unwrap();
            let result = std::process::Command::new(output).output().unwrap();
            assert_eq!(result.status.code(), Some(0), "{result:?}");
            assert!(result.stderr.is_empty(), "{result:?}");
            if test_harness {
                let text = String::from_utf8(result.stdout).unwrap();
                assert_eq!(
                    text.lines()
                        .filter(|line| line.starts_with("test ") && line.ends_with(" ... ok"))
                        .count(),
                    7,
                    "{text}"
                );
            } else {
                assert_eq!(result.stdout, b"42\n");
            }
        }
    }
    std::fs::remove_dir_all(directory).unwrap();
}
