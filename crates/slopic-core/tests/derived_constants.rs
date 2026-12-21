use slopic_core::{
    compile, compile_to_hir, compile_to_object, CompileOptions, CompileRequest, EmitKind,
    STD_PACKAGE,
};
use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/projects/pass/derived-constants")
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
fn derived_constants_run_with_imports_in_both_profiles() {
    let root = fixture();
    let directory = std::env::temp_dir().join(format!("slopic-derived-{}", std::process::id()));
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
fn derived_constants_encode_for_both_targets() {
    let source = "(const n (* base 4) : u64) (const base 4096 : u64) (const mask (bit-not 0) : u8) (fn main () -> i32 (if (and (= n 16384) (= mask 255)) 0 1))";
    for target in ["x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu"] {
        for optimize in [false, true] {
            let object = compile_to_object(
                "constants.slp",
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
fn constant_dependencies_do_not_recurse_on_the_host_stack() {
    let mut source = String::new();
    for index in 0..2000 {
        source.push_str(&format!("(const n{index} n{})\n", index + 1));
    }
    source.push_str("(const n2000 42)\n(fn main () -> i64 n0)\n");
    compile_to_hir("long-chain.slp", &source, &CompileOptions::default()).unwrap();
}

#[test]
fn constant_arithmetic_matches_runtime_at_every_integer_width() {
    let directory =
        std::env::temp_dir().join(format!("slopic-derived-widths-{}", std::process::id()));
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
                let constant = expression.replace(" x", &format!(" base{index}"));
                let result = if (11..=16).contains(&operation) {
                    "bool"
                } else {
                    ty
                };
                source.push_str(&format!("(const k{suffix} {constant})\n(fn f{suffix} ((x {ty})) -> {result} {expression})\n"));
                checks.push(format!("(= k{suffix} (f{suffix} 3))"));
            }
            if ty.starts_with('i') {
                source.push_str(&format!("(const negative{index} (- base{index}))\n(fn neg{index} ((x {ty})) -> {ty} (- x))\n"));
                checks.push(format!("(= negative{index} (neg{index} 3))"));
            }
            for (target_index, target) in types.iter().enumerate() {
                let suffix = format!("{index}_{target_index}");
                source.push_str(&format!("(const c{suffix} (as {target} full{index}))\n(fn cast{suffix} ((x {ty})) -> {target} (as {target} x))\n"));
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
fn new_constant_diagnostics_have_stable_snapshots() {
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
        "const-branch-type",
        "const-cycle",
        "const-dead-cycle",
        "const-division-zero",
        "const-expression-limit",
        "const-float-computation",
        "const-invalid-dependency",
        "const-invalid-shift",
        "const-mutation",
        "const-negative-shift",
        "const-nonconstant",
        "const-not-a-literal",
        "const-overflow-u8",
        "const-pointer",
        "const-remainder-overflow",
    ]
    .map(|name| directory.join(format!("{name}.slp")));
    let update = std::env::var_os("SLOPIUM_UPDATE_DERIVED_FIXTURES").is_some();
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
fn derived_sources_are_canonical() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    for path in [
        root.join("../../examples/derived-constants.slp"),
        fixture().join("src/main.slp"),
        fixture().join("src/limits.slp"),
    ] {
        let source = fs::read_to_string(&path).unwrap();
        let formatted = slopic_core::syntax::format_source(
            "constants.slp",
            &source,
            &slopic_core::syntax::FormatOptions::default(),
        )
        .unwrap();
        if std::env::var_os("SLOPIUM_FORMAT_DERIVED_FIXTURES").is_some() {
            fs::write(&path, &formatted).unwrap();
        } else {
            assert_eq!(source, formatted, "{}", path.display());
        }
    }
}

#[test]
fn a_constant_initializer_cannot_capture_an_unimported_root_name() {
    let directory =
        std::env::temp_dir().join(format!("slopic-derived-scope-{}", std::process::id()));
    fs::create_dir(&directory).unwrap();
    let main = directory.join("main.slp");
    fs::write(&main, "(const hidden 21) (fn main () -> i32 0)").unwrap();
    fs::write(directory.join("helper.slp"), "(const bad hidden)").unwrap();
    let mut input = request(main, directory.join("out"), false);
    input.source_root = Some(directory.clone());
    let errors = match compile(&input) {
        Ok(_) => panic!("root constants require an import in other modules"),
        Err(errors) => errors,
    };
    assert!(errors.iter().any(|d| d.code == "SL0201"), "{errors:?}");
    fs::remove_dir_all(directory).unwrap();
}
