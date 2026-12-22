use slopic_core::{
    compile, compile_to_hir, compile_to_mir, compile_to_object, CompileOptions, CompileRequest,
    EmitKind, LanguageItems, STD_PACKAGE,
};
use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/projects/pass/generic-try")
}

fn options(prefix: &str) -> CompileOptions {
    CompileOptions {
        language_items: LanguageItems {
            result: Some(format!("{prefix}Outcome")),
            result_ok: Some(format!("{prefix}Outcome:Present")),
            result_err: Some(format!("{prefix}Outcome:Failed")),
            ..LanguageItems::default()
        },
        ..CompileOptions::default()
    }
}

const ALTERNATE: &str = r#"
(export Outcome Outcome:Failed Outcome:Present)
(enum Outcome (T E)
  (Failed ((reason E)))
  (Present ((value T))))
(fn forward (T U E) ((value (Outcome T E)) (replacement U)) -> (Outcome U E)
  (try value)
  (Outcome:Present replacement))
(fn origin ((ok bool)) -> (Outcome unit String)
  (if ok (Outcome:Present ()) (Outcome:Failed "failed")))
(fn verify ((ok bool)) -> bool
  (match (forward (origin ok) (list "replacement"))
    ((Outcome:Failed reason) (not ok))
    ((Outcome:Present values) (and ok (= (len &values) 1)))))
(fn main () -> i32
  (if (and (verify false) (verify true)) 0 1))
"#;

#[test]
fn generic_try_runs_owned_payloads_and_defers_in_both_profiles() {
    let root = fixture();
    let directory = std::env::temp_dir().join(format!("slopic-generic-try-{}", std::process::id()));
    fs::create_dir(&directory).unwrap();
    for optimize in [false, true] {
        let output = directory.join(format!("main-{optimize}"));
        compile(&CompileRequest {
            input: root.join("src/main.slp"),
            source_root: Some(root.join("src")),
            excluded_modules: Vec::new(),
            named_modules: Vec::new(),
            dependencies: Vec::new(),
            toolchain_dependencies: vec![STD_PACKAGE.to_owned()],
            output: Some(output.clone()),
            emit: EmitKind::Executable,
            options: CompileOptions {
                optimize,
                ..CompileOptions::default()
            },
            runtimes: Vec::new(),
            cc: "cc".into(),
        })
        .unwrap();
        let result = Command::new(output).output().unwrap();
        assert_eq!(result.status.code(), Some(0), "{result:?}");
        assert_eq!(
            result.stdout,
            fs::read(root.join("expected.stdout")).unwrap()
        );
        assert!(result.stderr.is_empty(), "{result:?}");
    }
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn alternate_result_identity_and_reversed_tags_run_in_both_profiles() {
    let directory =
        std::env::temp_dir().join(format!("slopic-alternate-try-{}", std::process::id()));
    fs::create_dir(&directory).unwrap();
    let input = directory.join("main.slp");
    fs::write(&input, ALTERNATE).unwrap();
    for optimize in [false, true] {
        let output = directory.join(format!("main-{optimize}"));
        let mut settings = options("main:");
        settings.optimize = optimize;
        compile(&CompileRequest {
            input: input.clone(),
            source_root: None,
            excluded_modules: Vec::new(),
            named_modules: Vec::new(),
            dependencies: Vec::new(),
            toolchain_dependencies: Vec::new(),
            output: Some(output.clone()),
            emit: EmitKind::Executable,
            options: settings,
            runtimes: Vec::new(),
            cc: "cc".into(),
        })
        .unwrap();
        assert_eq!(Command::new(output).status().unwrap().code(), Some(0));
    }
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn specialized_return_instances_verify_and_encode_for_both_targets() {
    let root = fixture();
    let directory =
        std::env::temp_dir().join(format!("slopic-generic-try-objects-{}", std::process::id()));
    fs::create_dir(&directory).unwrap();
    for target in ["x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu"] {
        for optimize in [false, true] {
            let mut settings = options("");
            settings.target = target.into();
            settings.optimize = optimize;
            let mir = compile_to_mir("alternate.slp", ALTERNATE, &settings).unwrap();
            assert!(slopic_core::verify::verify_module("alternate.slp", &mir).is_empty());
            assert!(!compile_to_object("alternate.slp", ALTERNATE, &settings)
                .unwrap()
                .is_empty());
            let output = directory.join(format!("{target}-{optimize}.o"));
            compile(&CompileRequest {
                input: root.join("src/main.slp"),
                source_root: Some(root.join("src")),
                excluded_modules: Vec::new(),
                named_modules: Vec::new(),
                dependencies: Vec::new(),
                toolchain_dependencies: vec![STD_PACKAGE.to_owned()],
                output: Some(output.clone()),
                emit: EmitKind::Object,
                options: CompileOptions {
                    target: target.into(),
                    optimize,
                    ..CompileOptions::default()
                },
                runtimes: Vec::new(),
                cc: "cc".into(),
            })
            .unwrap();
            assert!(fs::metadata(output).unwrap().len() > 0);
        }
    }
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn generic_try_sources_are_canonical() {
    for path in [
        fixture().join("src/main.slp"),
        fixture().join("../../compile-fail/generic-try/src/main.slp"),
    ] {
        let source = fs::read_to_string(&path).unwrap();
        let formatted = slopic_core::syntax::format_source(
            "generic-try.slp",
            &source,
            &slopic_core::syntax::FormatOptions::default(),
        )
        .unwrap();
        if std::env::var_os("SLOPIUM_FORMAT_GENERIC_TRY_FIXTURES").is_some() {
            fs::write(&path, formatted).unwrap();
        } else {
            assert_eq!(source, formatted, "{}", path.display());
        }
    }
}

#[test]
fn generic_try_failures_have_precise_stable_diagnostics() {
    #[derive(serde::Serialize)]
    struct ExpectedDiagnostic {
        code: String,
        start: usize,
        end: usize,
        line: usize,
        column: usize,
    }
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/compile_fail");
    for (name, message) in [
        ("generic-try-error-type", "incompatible"),
        ("generic-try-return-type", "function returning Result"),
        ("generic-try-operand", "expects"),
        ("generic-try-borrow", "expects"),
        ("generic-try-moved", "moved"),
        ("generic-try-defer", "inside a `defer`"),
        (
            "generic-try-missing-items",
            "requires a `result` language item",
        ),
    ] {
        let path = root.join(format!("{name}.slp"));
        let source = fs::read_to_string(&path).unwrap();
        let mut settings = options("");
        settings.language_items = if name == "generic-try-missing-items" {
            LanguageItems::default()
        } else {
            LanguageItems {
                result: Some("Result".into()),
                result_ok: Some("Result:Ok".into()),
                result_err: Some("Result:Err".into()),
                ..LanguageItems::default()
            }
        };
        settings.target = "x86_64-unknown-linux-gnu".into();
        let filename = format!("{name}.slp");
        let diagnostics = compile_to_hir(&filename, &source, &settings).unwrap_err();
        assert!(
            diagnostics.iter().any(|d| d.message.contains(message)),
            "{name}: {diagnostics:?}"
        );
        let expected_code = match name {
            "generic-try-missing-items" => "SL0453",
            "generic-try-moved" => "SL0300",
            _ => "SL0200",
        };
        assert!(
            diagnostics
                .iter()
                .any(|d| d.code == expected_code && d.message.contains(message)),
            "{name}: {diagnostics:?}"
        );
        assert!(
            diagnostics
                .iter()
                .all(|d| matches!(d.code.as_str(), "SL0200" | "SL0453" | "SL0300")),
            "{name}: {diagnostics:?}"
        );
        let expected = diagnostics
            .iter()
            .map(|d| ExpectedDiagnostic {
                code: d.code.clone(),
                start: d.span.start,
                end: d.span.end,
                line: d.span.line,
                column: d.span.column,
            })
            .collect::<Vec<_>>();
        let json = format!("{}\n", serde_json::to_string_pretty(&expected).unwrap());
        let stderr = format!(
            "{}\n",
            diagnostics
                .iter()
                .map(|d| d.render(&source))
                .collect::<Vec<_>>()
                .join("\n\n")
        );
        if std::env::var_os("SLOPIUM_UPDATE_GENERIC_TRY_FIXTURES").is_some() {
            fs::write(path.with_extension("expect.json"), json).unwrap();
            fs::write(path.with_extension("stderr"), stderr).unwrap();
        } else {
            assert_eq!(
                fs::read_to_string(path.with_extension("expect.json")).unwrap(),
                json,
                "{name}"
            );
            assert_eq!(
                fs::read_to_string(path.with_extension("stderr")).unwrap(),
                stderr,
                "{name}"
            );
        }
    }
}
