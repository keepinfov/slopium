use slopic_core::package::{analyze_package, PackageInput, PackageSource};
use slopic_core::{compile_to_hir, compile_to_mir, compile_to_object, CompileOptions};

const SCALAR: &str = r#"
(trait Value (fn value ((receiver &Self)) -> i64))
(impl Value i64 (fn value ((receiver &Self)) -> i64 (clone receiver)))
(fn read ((T : Value)) ((receiver &T)) -> i64 (Value:value receiver))
(fn forward ((T : Value)) ((receiver &T)) -> i64 (read receiver))
(fn main () -> i64
  (let value 42)
  (let reader Value:value : (Fn ((& i64)) i64))
  (+ (forward &value) (reader &value)))
"#;

#[test]
fn static_methods_and_function_values_lower_to_existing_mir_on_both_targets() {
    for target in ["x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu"] {
        for optimize in [false, true] {
            let options = CompileOptions {
                target: target.into(),
                optimize,
                ..CompileOptions::default()
            };
            let hir = compile_to_hir("traits.slp", SCALAR, &options).unwrap();
            assert!(hir.functions.iter().any(|f| f.name == "@impl0_value"));
            assert!(!hir
                .functions
                .iter()
                .any(|f| f.name.starts_with("Value:value$")));
            let mir = compile_to_mir("traits.slp", SCALAR, &options).unwrap();
            assert!(slopic_core::verify::verify_module("traits.slp", &mir).is_empty());
            assert!(!compile_to_object("traits.slp", SCALAR, &options)
                .unwrap()
                .is_empty());
        }
    }
}

#[test]
fn an_unused_generic_body_still_needs_its_declared_capability() {
    for body in ["(Value:value receiver)", "(read receiver)"] {
        let source = format!("{SCALAR} (fn unused (T) ((receiver &T)) -> i64 {body})");
        let diagnostics =
            compile_to_hir("unbounded.slp", &source, &CompileOptions::default()).unwrap_err();
        assert!(diagnostics.iter().any(|d| d.code == "SL0452" && d.message.contains("does not satisfy trait `Value`")), "{diagnostics:?}");
    }
}

#[test]
fn only_the_required_concrete_implementation_satisfies_a_bound() {
    let source = SCALAR
        .replace("(let value 42)", "(let value true)")
        .replace("(Fn ((& i64)) i64)", "(Fn ((& bool)) i64)");
    let diagnostics =
        compile_to_hir("missing.slp", &source, &CompileOptions::default()).unwrap_err();
    assert!(
        diagnostics
            .iter()
            .any(|d| d.code == "SL0452" && d.message.contains("`bool`")),
        "{diagnostics:?}"
    );
}

#[test]
fn ground_generic_receivers_keep_their_canonical_identity() {
    let source = r#"
      (struct Box (T) ((item T)))
      (trait Value (fn value ((receiver &Self)) -> i64))
      (impl Value (Box i64)
        (fn value ((receiver &Self)) -> i64
          (match receiver ((Box :item item) (clone item)))))
      (fn read ((T : Value)) ((receiver &T)) -> i64 (Value:value receiver))
      (fn via-box (T) ((receiver &(Box T))) -> i64 0)
      (fn main () -> i64 (let box (Box :item 42)) (read &box))
    "#;
    compile_to_object("ground.slp", source, &CompileOptions::default()).unwrap();
}

#[test]
fn mutable_receiver_methods_use_existing_exclusive_borrow_rules() {
    let source = r#"
      (struct Counter ((count i64)))
      (trait Bump (fn bump ((receiver &mut Self)) -> unit))
      (impl Bump Counter
        (fn bump ((receiver &mut Self)) -> unit
          (match receiver ((Counter :count count) (set count (+ (clone count) 1))))))
      (fn tick ((T : Bump)) ((receiver &mut T)) -> unit (Bump:bump receiver))
      (fn main () -> i64
        (let mut counter (Counter :count 41))
        (tick &mut counter)
        (match counter ((Counter :count count) count)))
    "#;
    compile_to_object("mutable.slp", source, &CompileOptions::default()).unwrap();
}

fn file(namespace: Option<&str>, module: &str, source: &str) -> PackageSource {
    PackageSource {
        path: format!("{}/{module}.slp", namespace.unwrap_or("root")),
        namespace: namespace.map(str::to_owned),
        module: module.into(),
        source: source.into(),
    }
}

#[test]
fn aliases_and_reexports_preserve_trait_member_identity() {
    let input = PackageInput { name: "consumer".into(), entry_module: "main".into(), files: vec![
        file(Some("library"), "protocol", "(export Value) (trait Value (fn value ((receiver &Self)) -> i64)) (impl Value i64 (fn value ((receiver &Self)) -> i64 (clone receiver)))"),
        file(None, "shim", "(take library:protocol (Value :as Readable)) (export (library:protocol:Value :as Readable))"),
        file(None, "main", "(take shim (Readable :as Read)) (fn read ((T : Read)) ((receiver &T)) -> i64 (Read:value receiver)) (fn main () -> i64 (let n 42) (read &n))"),
    ]};
    let analysis = analyze_package(&input, &CompileOptions::default());
    assert!(analysis.program.is_some(), "{:?}", analysis.diagnostics);
}

#[test]
fn foreign_trait_and_foreign_receiver_cannot_be_implemented_by_an_alias() {
    let input = PackageInput { name: "consumer".into(), entry_module: "main".into(), files: vec![
        file(Some("library"), "protocol", "(export Value Item) (struct Item ((number i64))) (trait Value (fn value ((receiver &Self)) -> i64))"),
        file(None, "main", "(take library:protocol (Value :as LocalTrait) (Item :as LocalType)) (impl LocalTrait LocalType (fn value ((receiver &Self)) -> i64 42)) (fn main () -> i64 0)"),
    ]};
    let analysis = analyze_package(&input, &CompileOptions::default());
    assert!(
        analysis
            .diagnostics
            .iter()
            .any(|d| d.code == "SL0450" && d.message.contains("must own")),
        "{:?}",
        analysis.diagnostics
    );
}

#[test]
fn duplicate_implementations_in_private_modules_are_not_hidden_by_import_order() {
    let input = PackageInput {
        name: "consumer".into(),
        entry_module: "main".into(),
        files: vec![
            file(
                None,
                "protocol",
                "(export Value) (trait Value (fn value ((receiver &Self)) -> i64))",
            ),
            file(
                None,
                "first",
                "(take protocol Value) (impl Value i64 (fn value ((receiver &Self)) -> i64 1))",
            ),
            file(
                None,
                "second",
                "(take protocol Value) (impl Value i64 (fn value ((receiver &Self)) -> i64 2))",
            ),
            file(None, "main", "(fn main () -> i64 0)"),
        ],
    };
    let analysis = analyze_package(&input, &CompileOptions::default());
    assert!(
        analysis.diagnostics.iter().any(|d| d.code == "SL0452"
            && d.message.contains("more than once")
            && d.file.ends_with("second.slp")
            && !d.labels.is_empty()),
        "{:?}",
        analysis.diagnostics
    );
}

#[test]
fn trait_refusal_snapshots_are_exact() {
    #[derive(serde::Serialize)]
    struct Expected<'a> {
        code: &'a str,
        start: usize,
        end: usize,
        line: usize,
        column: usize,
    }
    let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/compile_fail");
    let update = std::env::var_os("SLOPIUM_UPDATE_TRAIT_FIXTURES").is_some();
    for path in std::fs::read_dir(directory)
        .unwrap()
        .map(Result::unwrap)
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension().is_some_and(|ext| ext == "slp")
                && path
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("static-trait-")
        })
    {
        let source = std::fs::read_to_string(&path).unwrap();
        let name = path.file_name().unwrap().to_string_lossy();
        let diagnostics = compile_to_hir(&name, &source, &CompileOptions::default()).unwrap_err();
        let expected = diagnostics
            .iter()
            .map(|d| Expected {
                code: &d.code,
                start: d.span.start,
                end: d.span.end,
                line: d.span.line,
                column: d.span.column,
            })
            .collect::<Vec<_>>();
        let json = format!("{}\n", serde_json::to_string_pretty(&expected).unwrap());
        let text = format!(
            "{}\n",
            diagnostics
                .iter()
                .map(|d| d.render(&source))
                .collect::<Vec<_>>()
                .join("\n\n")
        );
        if update {
            std::fs::write(path.with_extension("expect.json"), &json).unwrap();
            std::fs::write(path.with_extension("stderr"), &text).unwrap();
        }
        assert_eq!(
            std::fs::read_to_string(path.with_extension("expect.json")).unwrap(),
            json,
            "{name}"
        );
        assert_eq!(
            std::fs::read_to_string(path.with_extension("stderr")).unwrap(),
            text,
            "{name}"
        );
    }
}

#[test]
fn static_trait_fixture_runs_in_both_profiles() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/projects/pass/static-traits");
    let directory = std::env::temp_dir().join(format!(
        "slopic-static-traits-native-{}",
        std::process::id()
    ));
    std::fs::create_dir(&directory).unwrap();
    for optimize in [false, true] {
        let output = directory.join(format!("main-{optimize}"));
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
                ..CompileOptions::default()
            },
            runtimes: Vec::new(),
            cc: "cc".into(),
        })
        .unwrap();
        let result = std::process::Command::new(output).output().unwrap();
        assert_eq!(result.status.code(), Some(0), "{result:?}");
        assert_eq!(result.stdout, b"84\n");
        assert!(result.stderr.is_empty(), "{result:?}");
    }
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn a_public_trait_does_not_expose_a_private_required_type() {
    let input = PackageInput { name: "consumer".into(), entry_module: "main".into(), files: vec![
        file(None, "protocol", "(export Value) (struct Hidden ((number i64))) (trait Value (fn value ((receiver &Self) (extra &Hidden)) -> i64))"),
        file(None, "main", "(fn main () -> i64 0)"),
    ]};
    let analysis = analyze_package(&input, &CompileOptions::default());
    assert!(
        analysis
            .diagnostics
            .iter()
            .any(|d| d.code == "SL0450" && d.message.contains("exposes private type")),
        "{:?}",
        analysis.diagnostics
    );
    let mut public = input;
    public.files[0].source = public.files[0]
        .source
        .replace("(export Value)", "(export Value Hidden)");
    assert!(analyze_package(&public, &CompileOptions::default())
        .program
        .is_some());
}

#[test]
fn self_remains_an_ordinary_type_name_outside_trait_contexts() {
    let source = "(struct Self ((number i64))) (trait Value (fn value ((receiver &Self)) -> i64)) (impl Value Self (fn value ((receiver &Self)) -> i64 (match receiver ((Self :number n) (clone n))))) (fn main () -> i64 (let local (Self :number 42)) (Value:value &local))";
    compile_to_object("context.slp", source, &CompileOptions::default()).unwrap();
    let input = PackageInput {
        name: "context".into(),
        entry_module: "main".into(),
        files: vec![file(None, "main", source)],
    };
    let analysis = analyze_package(&input, &CompileOptions::default());
    assert!(analysis.program.is_some(), "{:?}", analysis.diagnostics);
}

#[test]
fn either_canonical_package_owner_can_supply_the_implementation() {
    let input = PackageInput { name: "consumer".into(), entry_module: "main".into(), files: vec![
        file(Some("library"), "protocol", "(export Value) (trait Value (fn value ((receiver &Self)) -> i64))"),
        file(Some("library"), "model", "(export Foreign) (struct Foreign ((number i64)))"),
        file(None, "main", "(take library:protocol Value) (take library:model Foreign) (struct Local ((number i64))) (trait Own (fn read ((receiver &Self)) -> i64)) (impl Value Local (fn value ((receiver &Self)) -> i64 40)) (impl Own Foreign (fn read ((receiver &Self)) -> i64 2)) (fn main () -> i64 (let local (Local :number 0)) (let foreign (Foreign :number 0)) (+ (Value:value &local) (Own:read &foreign)))"),
    ]};
    let analysis = analyze_package(&input, &CompileOptions::default());
    assert!(analysis.program.is_some(), "{:?}", analysis.diagnostics);
    let mut invalid = input;
    invalid.files[2].source = "(take library:protocol Value) (impl Value i64 (fn value ((receiver &Self)) -> i64 0)) (fn main () -> i64 0)".into();
    let analysis = analyze_package(&invalid, &CompileOptions::default());
    assert!(
        analysis
            .diagnostics
            .iter()
            .any(|d| d.code == "SL0450" && d.message.contains("must own")),
        "{:?}",
        analysis.diagnostics
    );
}

#[test]
fn static_trait_calls_encode_without_a_hosted_runtime() {
    for target in ["x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu"] {
        for optimize in [false, true] {
            let options = CompileOptions {
                target: target.into(),
                optimize,
                environment: Some(slopic_core::codegen::Environment::Freestanding),
                ..CompileOptions::default()
            };
            assert!(!compile_to_object("freestanding.slp", SCALAR, &options)
                .unwrap()
                .is_empty());
        }
    }
}
