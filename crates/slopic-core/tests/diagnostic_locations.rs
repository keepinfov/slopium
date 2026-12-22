use slopic_core::package::{analyze_package, PackageInput, PackageSource};
use slopic_core::{compile_to_hir, CompileOptions};

#[test]
fn a_cross_module_constant_error_keeps_each_labels_source_and_local_offset() {
    let helper = "(export fail)\n(fn (comptime) fail ((number i64)) -> i64 (/ number 0))\n";
    let main = "(take math fail)\n(const answer (fail 1))\n(fn main () -> i64 answer)\n";
    let input = PackageInput {
        name: "example".into(),
        entry_module: "main".into(),
        files: vec![
            PackageSource {
                path: "math.slp".into(),
                namespace: None,
                module: "math".into(),
                source: helper.into(),
            },
            PackageSource {
                path: "main.slp".into(),
                namespace: None,
                module: "main".into(),
                source: main.into(),
            },
        ],
    };
    let analysis = analyze_package(&input, &CompileOptions::default());
    let error = analysis
        .diagnostics
        .iter()
        .find(|d| d.code == "SL0201")
        .expect("required evaluation must fail");
    assert_eq!(error.file, "math.slp");
    let label = error
        .labels
        .iter()
        .find(|l| l.message.contains("constant `main:answer` requires"))
        .expect("initializer must be identified");
    let json = serde_json::to_value(label).unwrap();
    assert_eq!(json.get("file").and_then(|v| v.as_str()), Some("main.slp"));
    assert_eq!(label.span.start, main.find("(const answer").unwrap());
    assert_eq!(
        &main[label.span.start..label.span.end],
        "(const answer (fail 1))"
    );
    assert!(error.render(helper).contains("label main.slp:2:1:"));
}

#[test]
fn same_file_labels_keep_the_existing_json_and_text_shape() {
    let source = "(const answer (/ 1 0))\n(fn main () -> i64 answer)";
    let errors = compile_to_hir("same.slp", source, &CompileOptions::default()).unwrap_err();
    let error = errors.iter().find(|d| d.code == "SL0201").unwrap();
    assert!(!error.labels.is_empty());
    for label in &error.labels {
        assert!(serde_json::to_value(label).unwrap().get("file").is_none());
    }
    assert!(error.render(source).contains("label 1:1:"));
}
