use slopic_core::diagnostic::codes;
use slopic_core::package::{analyze_package, PackageInput, PackageSource};
use slopic_core::CompileOptions;

fn analyze(
    module: &str,
    namespace: Option<&str>,
    disabled: &str,
) -> slopic_core::package::PackageAnalysis {
    let source = format!("(take {module} value)\n(fn main () -> i32 0)\n");
    let entry = namespace.map_or_else(|| "main".into(), |namespace| format!("{namespace}:main"));
    let input = PackageInput {
        name: "feature-imports".into(),
        entry_module: entry,
        files: vec![PackageSource {
            path: "main.slp".into(),
            namespace: namespace.map(str::to_owned),
            module: "main".into(),
            source,
        }],
    };
    analyze_package(
        &input,
        &CompileOptions {
            disabled_features: [(disabled.into(), "client".into())].into_iter().collect(),
            ..CompileOptions::default()
        },
    )
}

#[test]
fn disabled_imports_keep_the_code_and_source_span_with_an_enabling_note() {
    for (module, namespace, disabled) in [
        ("codec:client", None, "codec:client"),
        ("client:nested", Some("codec"), "codec:client"),
        ("client", None, "client"),
    ] {
        let analysis = analyze(module, namespace, disabled);
        let diagnostic = analysis
            .diagnostics
            .iter()
            .find(|diagnostic| diagnostic.code == codes::MODULE)
            .unwrap();
        assert_eq!(diagnostic.file, "main.slp");
        assert_eq!(diagnostic.span.start, 0);
        assert_eq!(diagnostic.span.end, format!("(take {module} value)").len());
        assert!(diagnostic
            .notes
            .iter()
            .any(|note| note.contains("enable package feature `client`")));
    }
}

#[test]
fn a_similarly_named_module_is_not_claimed_by_a_disabled_subtree() {
    let analysis = analyze("codec:client2", None, "codec:client");
    let diagnostic = analysis
        .diagnostics
        .iter()
        .find(|diagnostic| diagnostic.code == codes::MODULE)
        .unwrap();
    assert!(diagnostic.notes.is_empty());
}
