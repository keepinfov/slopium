use slopic_core::ast::{self, ExprKind};
use slopic_core::{lexer, parser, reader};

fn parse(source: &str) -> slopic_core::diagnostic::CompileResult<ast::Program> {
    let tokens = lexer::lex("format.slp", source)?;
    let tokens = reader::expand("format.slp", &tokens)?;
    let forms = parser::parse("format.slp", &tokens)?;
    ast::build_program_with_source("format.slp", source, &forms)
}

#[test]
fn templates_split_decoded_bytes_without_changing_argument_order() {
    let program = parse(r#"(fn text () -> String (format "é{{\x00}}={}/{}" 1 true))"#).unwrap();
    let ExprKind::Format { parts, args } = &program.functions[0].body.kind else {
        panic!("expected literal format AST");
    };
    assert_eq!(parts, &["é{\0}=".as_bytes(), b"/", b""]);
    assert_eq!(args.len(), 2);
    assert!(matches!(args[0].kind, ExprKind::Int(_)));
    assert!(matches!(args[1].kind, ExprKind::Bool(true)));
}

#[test]
fn malformed_templates_point_to_raw_escaped_and_unicode_source() {
    for (template, offending) in [
        (r#""é\n\x7b""#, r"\x7b"),
        (r#""é\t}""#, "}"),
        (r#""é{:x}""#, "{:x}"),
        ("\"line\n{x}\"", "{x}"),
    ] {
        let source = format!("(fn text () -> String (format {template}))");
        let diagnostics = parse(&source).unwrap_err();
        assert_eq!(diagnostics.len(), 1);
        let diagnostic = &diagnostics[0];
        assert_eq!(diagnostic.code, "SL0100");
        let span = diagnostic.span;
        assert_eq!(&source[span.start..span.end], offending);
        assert_eq!(
            span.line,
            source[..span.start].bytes().filter(|b| *b == b'\n').count() + 1
        );
        assert_eq!(
            span.column,
            source[..span.start]
                .rsplit('\n')
                .next()
                .unwrap()
                .chars()
                .count()
                + 1
        );
    }
}

#[test]
fn arity_and_nonliteral_errors_name_the_original_operand() {
    for (expression, marked) in [
        (r#"(format "{}")"#, r#""{}""#),
        (r#"(format "" 42)"#, "42"),
        (r#"(format template 42)"#, "template"),
    ] {
        let source = format!("(fn text () -> String {expression})");
        let diagnostics = parse(&source).unwrap_err();
        assert_eq!(diagnostics.len(), 1);
        let span = diagnostics[0].span;
        assert_eq!(&source[span.start..span.end], marked);
        assert_eq!(diagnostics[0].code, "SL0100");
    }
}

#[test]
fn format_remains_reserved_for_user_declarations_and_bindings() {
    for source in [
        "(fn format () -> i64 0)",
        "(fn main () -> i32 (let format 0) 0)",
    ] {
        assert!(parse(source)
            .unwrap_err()
            .iter()
            .any(|d| d.code == "SL0101"));
    }
}

fn fixture() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/projects/pass/literal-format")
}

fn request(
    output: &std::path::Path,
    target: &str,
    optimize: bool,
    test_harness: bool,
    emit: slopic_core::EmitKind,
) -> slopic_core::CompileRequest {
    let root = fixture();
    slopic_core::CompileRequest {
        input: root.join("src/main.slp"),
        source_root: Some(root.join("src")),
        excluded_modules: Vec::new(),
        named_modules: Vec::new(),
        dependencies: Vec::new(),
        toolchain_dependencies: vec![slopic_core::STD_PACKAGE.into()],
        output: Some(output.into()),
        emit,
        options: slopic_core::CompileOptions {
            target: target.into(),
            optimize,
            test_harness,
            ..slopic_core::CompileOptions::default()
        },
        runtimes: Vec::new(),
        cc: "cc".into(),
    }
}

#[test]
fn literal_format_executes_arguments_before_callbacks_in_both_profiles() {
    let directory = std::env::temp_dir().join(format!(
        "slopic-literal-format-native-{}",
        std::process::id()
    ));
    std::fs::create_dir(&directory).unwrap();
    for optimize in [false, true] {
        for test_harness in [false, true] {
            let output = directory.join(format!("main-{optimize}-{test_harness}"));
            slopic_core::compile(&request(
                &output,
                slopic_core::codegen::DEFAULT_TARGET,
                optimize,
                test_harness,
                slopic_core::EmitKind::Executable,
            ))
            .unwrap();
            let result = std::process::Command::new(output).output().unwrap();
            assert_eq!(result.status.code(), Some(0), "{result:?}");
            assert!(result.stderr.is_empty(), "{result:?}");
            if test_harness {
                let output = String::from_utf8(result.stdout).unwrap();
                assert_eq!(
                    output
                        .lines()
                        .filter(|line| line.starts_with("test ") && line.ends_with(" ... ok"))
                        .count(),
                    std::fs::read_to_string(fixture().join("src/main.slp"))
                        .unwrap()
                        .lines()
                        .filter(|line| line.starts_with("(test "))
                        .count(),
                    "{output}"
                );
            } else {
                assert_eq!(
                    result.stdout,
                    std::fs::read(fixture().join("expected.stdout")).unwrap()
                );
            }
        }
    }
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn literal_format_encodes_both_targets_and_profiles() {
    let directory = std::env::temp_dir().join(format!(
        "slopic-literal-format-objects-{}",
        std::process::id()
    ));
    std::fs::create_dir(&directory).unwrap();
    for (target, machine) in [
        ("x86_64-unknown-linux-gnu", 62),
        ("aarch64-unknown-linux-gnu", 183),
    ] {
        for optimize in [false, true] {
            let output = directory.join(format!("{target}-{optimize}.o"));
            slopic_core::compile(&request(
                &output,
                target,
                optimize,
                false,
                slopic_core::EmitKind::Object,
            ))
            .unwrap();
            let bytes = std::fs::read(output).unwrap();
            assert_eq!(&bytes[..6], b"\x7fELF\x02\x01");
            assert_eq!(u16::from_le_bytes([bytes[18], bytes[19]]), machine);
        }
    }
    std::fs::remove_dir_all(directory).unwrap();
}

fn analyze(source: &str) -> slopic_core::package::PackageAnalysis {
    analyze_named("format.slp", source)
}
fn analyze_named(file: &str, source: &str) -> slopic_core::package::PackageAnalysis {
    let mut files = slopic_core::std_package_sources(slopic_core::CORE_PACKAGE);
    files.push(slopic_core::package::PackageSource {
        path: file.into(),
        namespace: None,
        module: "main".into(),
        source: source.into(),
    });
    let input = slopic_core::package::PackageInput {
        name: "format-test".into(),
        entry_module: "main".into(),
        files,
    };
    slopic_core::package::analyze_package(
        &input,
        &slopic_core::CompileOptions {
            language_items: slopic_core::LanguageItems {
                option: Some("core:option:Option".into()),
                result: Some("core:result:Result".into()),
                result_ok: Some("core:result:Ok".into()),
                result_err: Some("core:result:Err".into()),
            },
            ..slopic_core::CompileOptions::default()
        },
    )
}

#[test]
fn format_retains_all_argument_loans_until_the_operation_finishes() {
    let prelude = r#"
(take core:fmt Display write)
(take core:builder Builder)
(struct Counter ((value i64)))
(impl Display Counter
 (fn fmt ((value &Self) (out &mut Builder)) -> unit
  (match value ((Counter :value number) (write out number)))))
(fn mutate ((counter &mut Counter)) -> i64
 (match counter ((Counter :value number) (set number 42)))
 42)
(fn consume ((text String)) -> String text)
"#;
    let cases = [
        (
            "scalar place",
            r#"(fn main () -> i32 (let mut n 1) (format "{}{}" n (do (set n 2) n)) 0)"#,
        ),
        (
            "owned move",
            r#"(fn main () -> i32 (let text "old") (format "{}{}" text (consume text)) 0)"#,
        ),
        (
            "shared alias through later do",
            r#"(fn main () -> i32 (let mut text "old") (let view &text) (format "{}{}" view (do (let other 0) (set text "new") 42)) 0)"#,
        ),
        (
            "exclusive parameter",
            r#"(fn render ((counter &mut Counter)) -> String (format "{}{}" counter (mutate counter))) (fn main () -> i32 0)"#,
        ),
        (
            "exclusive field",
            r#"(fn render ((counter &mut Counter)) -> String (match counter ((Counter :value number) (format "{}{}" number (do (set number 42) 42))))) (fn main () -> i32 0)"#,
        ),
    ];
    let mut accepted = Vec::new();
    for (name, body) in cases {
        let result = analyze(&format!("{prelude}\n{body}"));
        if !result.diagnostics.iter().any(|d| d.code == "SL0300") {
            accepted.push((name, result.diagnostics));
        }
    }
    assert!(
        accepted.is_empty(),
        "conflicting format arguments were accepted: {accepted:?}"
    );
}

#[test]
fn format_requires_an_actual_implementation_and_declared_generic_bound() {
    for source in [
        r#"(fn unused (T) ((value &T)) -> String (format "{}" value)) (fn main () -> i32 0)"#,
        r#"(fn main () -> i32 (format "{}" (list 1)) 0)"#,
    ] {
        let result = analyze(source);
        assert!(result.program.is_none());
        assert!(
            result
                .diagnostics
                .iter()
                .any(|d| d.code == "SL0452" && d.message.contains("does not satisfy trait")),
            "{:?}",
            result.diagnostics
        );
    }
}

#[test]
fn literal_format_fixture_and_reader_forms_are_canonical() {
    let path = fixture().join("src/main.slp");
    let source = std::fs::read_to_string(&path).unwrap();
    let formatted = slopic_core::syntax::format_source(
        "main.slp",
        &source,
        &slopic_core::syntax::FormatOptions::default(),
    )
    .unwrap();
    assert_eq!(source, formatted);
    parse(&formatted).unwrap();
    let source = "(fn text () -> String (format \"{{{}}}\" $ + 20 22))";
    let once = slopic_core::syntax::format_source(
        "reader.slp",
        source,
        &slopic_core::syntax::FormatOptions::default(),
    )
    .unwrap();
    let twice = slopic_core::syntax::format_source(
        "reader.slp",
        &once,
        &slopic_core::syntax::FormatOptions::default(),
    )
    .unwrap();
    assert_eq!(once, twice);
    parse(&once).unwrap();
}

#[test]
fn new_literal_format_refusals_have_exact_source_spans() {
    let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/compile_fail");
    for suffix in [
        "nonliteral",
        "missing-argument",
        "extra-argument",
        "unsupported-hole",
        "escaped-brace",
        "missing-library",
        "library-missing-impl",
        "library-missing-bound",
        "library-loan",
        "library-return-argument",
    ] {
        let name = format!("literal-format-{suffix}.slp");
        let path = directory.join(&name);
        let source = std::fs::read_to_string(&path).unwrap();
        let diagnostics = if suffix.starts_with("library-") {
            let result = analyze_named(&name, &source);
            assert!(result.program.is_none(), "{name}");
            result.diagnostics
        } else {
            slopic_core::compile_to_hir(&name, &source, &slopic_core::CompileOptions::default())
                .unwrap_err()
        };
        assert_eq!(diagnostics.len(), 1, "{name}: {diagnostics:?}");
        let diagnostic = &diagnostics[0];
        assert_eq!(diagnostic.file, name);
        assert!(diagnostic.span.start < diagnostic.span.end && diagnostic.span.end <= source.len());
        assert_eq!(
            diagnostic.span.line,
            source[..diagnostic.span.start]
                .bytes()
                .filter(|byte| *byte == b'\n')
                .count()
                + 1
        );
        assert!(source.is_char_boundary(diagnostic.span.start));
        assert!(source.is_char_boundary(diagnostic.span.end));
        assert!(path.with_extension("expect.json").is_file());
        assert!(path.with_extension("stderr").is_file());
    }
}

#[test]
fn package_local_index_relocates_format_arguments_after_library_sources() {
    use slopic_core::analysis::{index_package_source, AnalysisSymbolKind};
    let source = "(fn main () -> i32 (let value 42) (format \"é{}\" value) 0)";
    let analyzed = analyze(source);
    assert!(
        analyzed.diagnostics.is_empty(),
        "{:?}",
        analyzed.diagnostics
    );
    let program = analyzed.program.unwrap();
    let tokens = slopic_core::lexer::lex("format.slp", source).unwrap();
    let forms = slopic_core::parser::parse("format.slp", &tokens).unwrap();
    let ast = slopic_core::ast::build_program_with_source("format.slp", source, &forms).unwrap();
    let mut files = slopic_core::std_package_sources(slopic_core::CORE_PACKAGE);
    files.push(slopic_core::package::PackageSource {
        path: "format.slp".into(),
        namespace: None,
        module: "main".into(),
        source: source.into(),
    });
    let base = *slopic_core::package::source_bases(&files).last().unwrap();
    assert!(base > source.len());
    let (symbols, occurrences) = index_package_source(source, &ast, &program, base);
    assert!(symbols
        .iter()
        .all(|symbol| !symbol.name.contains("$format$")));
    let value = symbols
        .iter()
        .find(|symbol| symbol.name == "value" && symbol.kind == AnalysisSymbolKind::Variable)
        .unwrap();
    assert_eq!(value.definition.start, source.find("value").unwrap());
    assert_eq!(value.definition.end, value.definition.start + "value".len());
    assert!(
        occurrences
            .iter()
            .any(|occurrence| occurrence.symbol == value.id
                && !occurrence.is_definition
                && occurrence.span.start == source.rfind("value").unwrap()),
        "source-local reference positions {:?}; expected {}",
        occurrences
            .iter()
            .filter(|occurrence| occurrence.symbol == value.id && !occurrence.is_definition)
            .map(|occurrence| occurrence.span.start)
            .collect::<Vec<_>>(),
        source.rfind("value").unwrap()
    );
    assert!(occurrences
        .iter()
        .all(|occurrence| occurrence.span.end <= source.len()));
}

#[test]
fn format_refuses_uninferrable_library_builder_operations() {
    use slopic_core::package::{analyze_package, PackageInput, PackageSource};
    let source = "(fn main () -> i32 (format \"literal\") 0)";
    for (build_generic, append_generic) in [("(Unused) ", ""), ("", "(Unused) ")] {
        let builder = format!(
            "(export Builder new build write-str)\n\
             (struct Builder ())\n\
             (fn new () -> Builder (Builder))\n\
             (fn build {build_generic}((value Builder)) -> String \"\")\n\
             (fn write-str {append_generic}((out &mut Builder) (value &String)) -> unit unit)"
        );
        let protocol = "(take core:builder Builder)\n\
            (export Display write)\n\
            (trait Display (fn fmt ((value &Self) (out &mut Builder)) -> unit))\n\
            (fn write ((T : Display)) ((out &mut Builder) (value &T)) -> unit (Display:fmt value out))";
        let analysis = analyze_package(
            &PackageInput {
                name: "bad-format-library".into(),
                entry_module: "main".into(),
                files: vec![
                    PackageSource {
                        path: "builder.slp".into(),
                        namespace: Some("core".into()),
                        module: "builder".into(),
                        source: builder,
                    },
                    PackageSource {
                        path: "fmt.slp".into(),
                        namespace: Some("core".into()),
                        module: "fmt".into(),
                        source: protocol.into(),
                    },
                    PackageSource {
                        path: "bad-format.slp".into(),
                        namespace: None,
                        module: "main".into(),
                        source: source.into(),
                    },
                ],
            },
            &slopic_core::CompileOptions::default(),
        );
        assert!(analysis.program.is_none());
        assert!(
            analysis
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "SL0453"
                    && diagnostic.file == "bad-format.slp"
                    && diagnostic.span.start == source.find("(format").unwrap()),
            "{:?}",
            analysis.diagnostics
        );
    }
}
