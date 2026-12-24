use slopic_core::{compile_to_hir, CompileOptions};

const TEXT: &str = r#"
(fn observe ((text &String) (ignored i64)) -> i64 (len text))
(fn erase ((text String)) -> i64 0)
"#;
const COUNTER: &str = r#"
(struct Counter ((value i64)))
(fn observe ((counter &Counter) (ignored i64)) -> i64
  (match counter ((Counter :value number) (clone number))))
(fn mutate ((counter &mut Counter)) -> i64
  (match counter ((Counter :value number) (set number 42)))
  42)
"#;

#[test]
fn receiving_calls_keep_reference_arguments_live_across_later_arguments() {
    let cases = [
        (
            "named alias",
            format!(
                r#"{TEXT} (fn main () -> i32 (let text "old") (let view &text) (observe view (do (let other 0) (erase text))) 0)"#
            ),
        ),
        (
            "returned alias",
            format!(
                r#"{TEXT} (fn main () -> i32 (let text "old") (observe (do (let view &text) view) (erase text)) 0)"#
            ),
        ),
        (
            "exclusive parameter",
            format!(
                r#"{COUNTER} (fn render ((counter &mut Counter)) -> i64 (observe counter (mutate counter))) (fn main () -> i32 0)"#
            ),
        ),
    ];
    let mut accepted = Vec::new();
    for (name, source) in cases {
        let result = compile_to_hir("call-loans.slp", &source, &CompileOptions::default());
        if !matches!(&result,Err(diagnostics) if diagnostics.iter().any(|d|d.code=="SL0300")) {
            accepted.push((name, result.err()));
        }
    }
    assert!(
        accepted.is_empty(),
        "conflicting ordinary-call arguments accepted: {accepted:?}"
    );
}

#[test]
fn aliases_control_flow_views_and_fields_cannot_bypass_a_pending_loan() {
    let cases=[
        format!(r#"{TEXT} (fn main () -> i32 (let text "old") (observe (if true &text &text) (erase text)) 0)"#),
        format!(r#"{TEXT} (fn main () -> i32 (let text "old") (observe (loop (let view &text) (break view)) (erase text)) 0)"#),
        format!(r#"{TEXT} (fn main () -> i32 (let text "old") (let view &text) (let alias view) (let f observe) (f alias (do (let other 0) (erase text))) 0)"#),
        r#"(fn observe (T) ((value &T) (ignored i64)) -> i64 0) (fn erase ((text String)) -> i64 0) (fn main () -> i32 (let text "old") (observe (do (let view &text) view) (erase text)) 0)"#.into(),
        r#"(fn bad ((items &mut (List i64))) -> i64 (clone (get-ref items (do (push items 2) 0)))) (fn main () -> i32 0)"#.into(),
        r#"(struct Counter ((value i64))) (fn observe ((number &i64) (ignored i64)) -> i64 (clone number)) (fn bad ((counter &mut Counter)) -> i64 (match counter ((Counter :value number) (observe number (do (set number 42) 0))))) (fn main () -> i32 0)"#.into(),
        r#"(struct Counter ((value i64))) (fn observe ((counter &mut Counter) (ignored i64)) -> i64 0) (fn main () -> i32 (let mut counter (Counter :value 1)) (observe &mut counter (. counter value)) 0)"#.into(),
    ];
    for (index, source) in cases.into_iter().enumerate() {
        let diagnostics = compile_to_hir("call-loans.slp", &source, &CompileOptions::default())
            .expect_err(&format!("case {index} accepted"));
        assert!(
            diagnostics.iter().any(|d| d.code == "SL0300"),
            "case {index}: {diagnostics:?}"
        );
    }
}

#[test]
fn an_owned_local_cannot_escape_through_a_reference_result() {
    for body in [
        r#"(observe (do (let text "old") &text) 0)"#,
        r#"(observe (loop (let text "old") (break &text)) 0)"#,
    ] {
        let source = format!(r#"{TEXT} (fn main () -> i32 {body} 0)"#);
        let diagnostics = compile_to_hir("escape.slp", &source, &CompileOptions::default())
            .expect_err("dangling local reference accepted");
        assert!(
            diagnostics
                .iter()
                .any(|d| d.code == "SL0300" && d.message.contains("scope")),
            "{diagnostics:?}"
        );
    }
}

#[test]
fn shared_reads_disjoint_fields_and_post_call_release_remain_valid() {
    let cases=[
        format!(r#"{TEXT} (fn twice ((a &String) (b &String)) -> i64 (+ (len a) (len b))) (fn main () -> i32 (let text "old") (let view &text) (twice view view) (erase text) 0)"#),
        format!(r#"{COUNTER} (fn twice ((a &Counter) (b &Counter)) -> i64 0) (fn render ((counter &mut Counter)) -> i64 (twice counter counter) (mutate counter)) (fn main () -> i32 0)"#),
        r#"(struct Pair ((first i64) (second i64))) (fn observe ((number &i64) (ignored i64)) -> i64 (clone number)) (fn render ((pair &mut Pair)) -> i64 (match pair ((Pair :first first :second second) (observe first (do (set second 42) 0))))) (fn main () -> i32 0)"#.into(),
        r#"(fn observe ((items &(List i64)) (ignored i64)) -> i64 (len items)) (fn render ((items &mut (List i64))) -> i64 (observe items (len items))) (fn main () -> i32 0)"#.into(),
        r#"(fn f ((length i64) (ignored i64)) -> i64 length) (fn erase ((text String)) -> i64 0) (fn main () -> i32 (let text "old") (f (len &text) (erase text)) 0)"#.into(),
    ];
    for (index, source) in cases.into_iter().enumerate() {
        compile_to_hir("allowed.slp", &source, &CompileOptions::default())
            .unwrap_or_else(|diagnostics| panic!("allowed case {index}: {diagnostics:?}"));
    }
}

#[test]
fn new_refusals_have_accurate_source_spans() {
    let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/compile_fail");
    let record = std::env::var_os("SLOPIUM_RECORD_CALL_LOANS_230").is_some();
    for name in [
        "named-alias",
        "block-alias",
        "exclusive-parameter",
        "exclusive-field",
        "element-view",
        "local-escape",
        "generic-return",
    ] {
        let name = format!("call-argument-{name}.slp");
        let path = directory.join(&name);
        let source = std::fs::read_to_string(&path).unwrap();
        let diagnostics = compile_to_hir(&name, &source, &CompileOptions::default()).unwrap_err();
        assert_eq!(diagnostics.len(), 1, "{name}: {diagnostics:?}");
        let diagnostic = &diagnostics[0];
        assert_eq!(diagnostic.code, "SL0300");
        assert!(diagnostic.span.start < diagnostic.span.end && diagnostic.span.end <= source.len());
        assert_eq!(
            diagnostic.span.line,
            source[..diagnostic.span.start]
                .bytes()
                .filter(|byte| *byte == b'\n')
                .count()
                + 1
        );
        if record && !path.with_extension("expect.json").exists() {
            let json = path.with_extension("expect.json");
            let stderr = path.with_extension("stderr");
            assert!(
                !json.exists() && !stderr.exists(),
                "never overwrite an existing expectation"
            );
            #[derive(serde::Serialize)]
            struct RecordedSpan {
                code: String,
                start: usize,
                end: usize,
                line: usize,
                column: usize,
            }
            let spans = diagnostics
                .iter()
                .map(|d| RecordedSpan {
                    code: d.code.clone(),
                    start: d.span.start,
                    end: d.span.end,
                    line: d.span.line,
                    column: d.span.column,
                })
                .collect::<Vec<_>>();
            std::fs::write(
                json,
                format!("{}\n", serde_json::to_string_pretty(&spans).unwrap()),
            )
            .unwrap();
            std::fs::write(
                stderr,
                format!(
                    "{}\n",
                    diagnostics
                        .iter()
                        .map(|d| d.render(&source))
                        .collect::<Vec<_>>()
                        .join("\n\n")
                ),
            )
            .unwrap();
        }
    }
}

#[test]
fn borrowing_a_slice_descriptor_also_keeps_that_descriptor_alive() {
    let source = r#"
(fn observe ((view &(Slice i64)) (ignored i64)) -> i64 (len view))
(fn consume ((view (Slice i64))) -> i64 0)
(fn main () -> i32
  (let items (list 1))
  (let view (slice &items 0 1))
  (observe (do (let alias &view) alias) (consume view))
  0)
"#;
    let diagnostics = compile_to_hir("slice-descriptor.slp", source, &CompileOptions::default())
        .expect_err("pending slice descriptor was consumed");
    assert!(
        diagnostics.iter().any(|d| d.code == "SL0300"),
        "{diagnostics:?}"
    );
}

fn fixture() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/projects/pass/call-argument-loans")
}
fn request(
    output: &std::path::Path,
    target: &str,
    optimize: bool,
    test_harness: bool,
    emit: slopic_core::EmitKind,
) -> slopic_core::CompileRequest {
    slopic_core::CompileRequest {
        input: fixture().join("src/main.slp"),
        source_root: Some(fixture().join("src")),
        excluded_modules: Vec::new(),
        named_modules: Vec::new(),
        dependencies: Vec::new(),
        toolchain_dependencies: vec![slopic_core::STD_PACKAGE.into()],
        output: Some(output.into()),
        emit,
        options: CompileOptions {
            target: target.into(),
            optimize,
            test_harness,
            ..CompileOptions::default()
        },
        runtimes: Vec::new(),
        cc: "cc".into(),
    }
}
#[test]
fn valid_call_loans_run_in_both_native_profiles() {
    let directory =
        std::env::temp_dir().join(format!("slopic-call-loans-native-{}", std::process::id()));
    std::fs::create_dir(&directory).unwrap();
    for optimize in [false, true] {
        for test_harness in [false, true] {
            let output = directory.join(format!("{optimize}-{test_harness}"));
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
                    5,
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
fn call_loans_keep_both_backend_objects_valid() {
    let directory =
        std::env::temp_dir().join(format!("slopic-call-loans-objects-{}", std::process::id()));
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
#[test]
fn call_loan_fixture_is_canonically_formatted() {
    let path = fixture().join("src/main.slp");
    let source = std::fs::read_to_string(&path).unwrap();
    let formatted = slopic_core::syntax::format_source(
        "main.slp",
        &source,
        &slopic_core::syntax::FormatOptions::default(),
    )
    .unwrap();
    if std::env::var_os("SLOPIUM_FORMAT_CALL_LOANS_230").is_some() {
        std::fs::write(path, formatted).unwrap();
    } else {
        assert_eq!(source, formatted);
    }
}

#[test]
fn a_generic_instantiation_cannot_hide_a_borrowed_return() {
    for source in [
        r#"(fn identity (T) ((value T)) -> T value) (fn observe ((text &String)) -> i64 (len text)) (fn main () -> i32 (observe (identity &"temporary")) 0)"#,
        r#"(fn identity (T) ((value T)) -> T value) (fn discard (T) ((value T)) -> i64 (let same (identity value)) 0) (fn main () -> i32 (discard &"temporary") 0)"#,
    ] {
        let diagnostics = compile_to_hir("generic-return.slp", source, &CompileOptions::default())
            .expect_err("generic borrowed return bypassed the function boundary");
        assert!(
            diagnostics
                .iter()
                .any(|d| d.code == "SL0300" && d.message.contains("returned")),
            "{diagnostics:?}"
        );
    }
}
