use slopic_core::{
    compile, compile_to_hir, compile_to_object, CompileOptions, CompileRequest, EmitKind,
    STD_PACKAGE,
};
use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/projects/pass/comptime-functions")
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
fn comptime_functions_run_with_imports_in_both_profiles() {
    let root = fixture();
    let directory = std::env::temp_dir().join(format!("slopic-comptime-{}", std::process::id()));
    fs::create_dir(&directory).unwrap();
    for optimize in [false, true] {
        let output = directory.join(format!("main-{optimize}"));
        let mut input = request(root.join("src/main.slp"), output.clone(), optimize);
        input.source_root = Some(root.join("src"));
        compile(&input).unwrap();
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
fn comptime_functions_encode_for_both_targets() {
    let source = include_str!("../../../examples/comptime-functions.slp");
    for target in ["x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu"] {
        for optimize in [false, true] {
            let object = compile_to_object(
                "functions.slp",
                source,
                &CompileOptions {
                    target: target.into(),
                    optimize,
                    ..CompileOptions::default()
                },
            )
            .unwrap();
            assert!(!object.is_empty());
        }
    }
}

#[test]
fn function_evaluation_matches_runtime_at_every_integer_width() {
    let directory =
        std::env::temp_dir().join(format!("slopic-comptime-widths-{}", std::process::id()));
    fs::create_dir(&directory).unwrap();
    let types = ["i8", "i16", "i32", "i64", "u8", "u16", "u32", "u64"];
    for optimize in [false, true] {
        let mut source = String::new();
        let mut checks = Vec::new();
        let operators = [
            "(+ x 2)",
            "(- x 2)",
            "(* x 2)",
            "(/ x 2)",
            "(% x 2)",
            "(bit-and x 7)",
            "(bit-or x 7)",
            "(bit-xor x 7)",
            "(bit-not x)",
            "(shl x 1)",
            "(shr x 1)",
            "(< x 2)",
            "(> x 2)",
            "(<= x 2)",
            "(>= x 2)",
            "(= x 2)",
            "(!= x 2)",
        ];
        for (index, ty) in types.iter().enumerate() {
            source.push_str(&format!(
                "(const base{index} 3 : {ty})\n(const full{index} (bit-not 0) : {ty})\n"
            ));
            for (operation, expression) in operators.iter().enumerate() {
                let suffix = format!("{index}_{operation}");
                let result = if (11..=16).contains(&operation) {
                    "bool"
                } else {
                    ty
                };
                source.push_str(&format!("(const k{suffix} (f{suffix} 3))\n(fn (comptime) f{suffix} ((x {ty})) -> {result} {expression})\n"));
                checks.push(format!("(= k{suffix} (f{suffix} 3))"));
            }
            if ty.starts_with('i') {
                source.push_str(&format!("(const negative{index} (neg{index} 3))\n(fn (comptime) neg{index} ((x {ty})) -> {ty} (- x))\n"));
                checks.push(format!("(= negative{index} (neg{index} 3))"));
            }
            for (target_index, target) in types.iter().enumerate() {
                let suffix = format!("{index}_{target_index}");
                source.push_str(&format!("(const c{suffix} (cast{suffix} full{index}))\n(fn (comptime) cast{suffix} ((x {ty})) -> {target} (as {target} x))\n"));
                checks.push(format!("(= c{suffix} (cast{suffix} full{index}))"));
            }
        }
        // A single n-ary `and` lowers to a deeply nested runtime tree. Keep
        // every comparison, but avoid making test-thread stack size its oracle.
        source.push_str("(fn main () -> i32\n");
        for check in checks {
            source.push_str(&format!("(if {check} () (return 1))\n"));
        }
        source.push_str("0)\n");
        let input = directory.join(format!("widths-{optimize}.slp"));
        fs::write(&input, source).unwrap();
        let output = input.with_extension("out");
        compile(&request(input, output.clone(), optimize)).unwrap();
        assert_eq!(Command::new(output).status().unwrap().code(), Some(0));
    }
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn comptime_diagnostics_have_stable_snapshots() {
    let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/compile_fail");
    #[derive(serde::Serialize)]
    struct ExpectedDiagnostic {
        code: String,
        start: usize,
        end: usize,
        line: usize,
        column: usize,
    }
    let paths = [
        "comptime-signature",
        "comptime-generic",
        "comptime-mutation",
        "comptime-loop",
        "comptime-unannotated",
        "comptime-dead-effect",
        "comptime-recursion",
        "comptime-mutual-cycle",
        "comptime-constant-cycle",
        "comptime-indirect",
        "comptime-allocation",
        "comptime-overflow",
        "comptime-trace",
        "comptime-dead-type",
        "comptime-unknown-local",
        "comptime-annotation-target",
        "comptime-annotation-args",
    ]
    .map(|name| directory.join(format!("{name}.slp")));
    let update = std::env::var_os("SLOPIUM_UPDATE_COMPTIME_FIXTURES").is_some();
    for path in paths {
        let source = fs::read_to_string(&path).unwrap();
        let name = path.file_name().unwrap().to_string_lossy();
        let diagnostics = compile_to_hir(
            &name,
            &source,
            &CompileOptions {
                target: "x86_64-unknown-linux-gnu".into(),
                ..CompileOptions::default()
            },
        )
        .expect_err("negative fixture must fail");
        let expected_code = if name.starts_with("comptime-annotation-") {
            "SL0100"
        } else if name.starts_with("comptime-dead-type") {
            "SL0200"
        } else {
            "SL0201"
        };
        assert!(
            diagnostics.iter().all(|d| d.code == expected_code),
            "wrong failure in {name}: {diagnostics:?}"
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
        // Only this issue's explicitly named fixtures may be recorded here.
        if update {
            fs::write(path.with_extension("expect.json"), &json).unwrap();
            fs::write(path.with_extension("stderr"), &stderr).unwrap();
        } else {
            let value: serde_json::Value = serde_json::from_str(
                &fs::read_to_string(path.with_extension("expect.json")).unwrap(),
            )
            .unwrap();
            assert_eq!(value, serde_json::to_value(expected).unwrap(), "{name}");
            assert_eq!(
                fs::read_to_string(path.with_extension("stderr")).unwrap(),
                stderr,
                "{name}"
            );
        }
    }
}

#[test]
fn comptime_sources_are_canonical() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    for path in [
        root.join("../../examples/comptime-functions.slp"),
        fixture().join("src/main.slp"),
        fixture().join("src/sizes.slp"),
        fixture().join("src/wrappers.slp"),
        root.join("../../tests/projects/runtime-fail/comptime-runtime-overflow/src/main.slp"),
    ] {
        let source = fs::read_to_string(&path).unwrap();
        let formatted = slopic_core::syntax::format_source(
            "functions.slp",
            &source,
            &slopic_core::syntax::FormatOptions::default(),
        )
        .unwrap();
        if std::env::var_os("SLOPIUM_FORMAT_COMPTIME_FIXTURES").is_some() {
            fs::write(&path, formatted).unwrap();
        } else {
            assert_eq!(source, formatted, "{}", path.display());
        }
    }
}

#[test]
fn evaluation_work_and_stack_are_bounded() {
    let mut source =
        "(fn main () -> i32 0) (const answer (f30 1)) (fn (comptime) f0 ((x i64)) -> i64 x)"
            .to_owned();
    for i in 1..=30 {
        source.push_str(&format!(
            "(fn (comptime) f{i} ((x i64)) -> i64 (+ (f{} x) (f{} x)))",
            i - 1,
            i - 1
        ));
    }
    let errors = compile_to_hir("fuel.slp", &source, &CompileOptions::default()).unwrap_err();
    assert!(
        errors
            .iter()
            .any(|d| d.code == "SL0201" && d.message.contains("evaluation limit")),
        "{errors:?}"
    );
    let mut source = "(fn main () -> i32 0) (const answer (g0))".to_owned();
    for i in 0..75 {
        source.push_str(&format!("(fn (comptime) g{i} () -> i64 (g{}))", i + 1));
    }
    source.push_str("(fn (comptime) g75 () -> i64 42)");
    let errors = compile_to_hir("depth.slp", &source, &CompileOptions::default()).unwrap_err();
    assert!(
        errors
            .iter()
            .any(|d| d.code == "SL0201" && d.message.contains("evaluation limit")),
        "{errors:?}"
    );
    assert!(
        errors.iter().all(|d| d.labels.len() <= 65),
        "bounded call trace"
    );
}

#[test]
fn ordinary_literal_calls_and_function_values_keep_runtime_traps() {
    let directory =
        std::env::temp_dir().join(format!("slopic-comptime-runtime-{}", std::process::id()));
    fs::create_dir(&directory).unwrap();
    for optimize in [false, true] {
        for (index, call) in ["(add-one 255)", "(callback 255)"].iter().enumerate() {
            let input = directory.join(format!("trap-{optimize}-{index}.slp"));
            fs::write(&input, format!("(fn (comptime) add-one ((x u8)) -> u8 (+ x 1)) (fn main () -> i32 (let callback add-one) (let value {call}) 0)")).unwrap();
            let output = input.with_extension("out");
            compile(&request(input, output.clone(), optimize)).unwrap();
            let result = Command::new(output).output().unwrap();
            assert_eq!(result.status.code(), Some(101), "{result:?}");
            assert_eq!(result.stderr, b"slopium runtime error: integer overflow\n");
        }
    }
    fs::remove_dir_all(directory).unwrap();
}
