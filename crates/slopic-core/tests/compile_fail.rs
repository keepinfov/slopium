use serde::{Deserialize, Serialize};
use slopic_core::codegen::X86_64_LINUX_GNU;
use slopic_core::{compile_to_hir, CompileOptions, LanguageItems};
use std::fs;
use std::path::{Path, PathBuf};

#[path = "support/clone_cases.rs"]
mod clone_cases;
#[path = "support/owned_fd_cases.rs"]
mod owned_fd_cases;

#[derive(Debug, Deserialize, Eq, PartialEq, Serialize)]
struct ExpectedDiagnostic {
    code: String,
    start: usize,
    end: usize,
    line: usize,
    column: usize,
}

fn fixture_paths() -> Vec<PathBuf> {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/compile_fail");
    let mut paths = fs::read_dir(directory)
        .expect("compile-fail fixture directory exists")
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "slp"))
        .collect::<Vec<_>>();
    paths.sort();
    paths
}

#[test]
fn compile_fail_fixtures_match_codes_spans_and_rendering() {
    let update = std::env::var_os("SLOPIUM_UPDATE_SNAPSHOTS").is_some();
    for source_path in fixture_paths() {
        let source = fs::read_to_string(&source_path).expect("fixture source is readable");
        let name = source_path
            .file_name()
            .expect("fixture has a name")
            .to_string_lossy();
        // Snapshots are recorded against x86-64 so a fixture about a
        // declaration for another target keeps its meaning on every host.
        let options = CompileOptions {
            target: X86_64_LINUX_GNU.triple.into(),
            language_items: if name.starts_with("generic-try-")
                && !name.starts_with("generic-try-missing-items.")
            {
                LanguageItems {
                    result: Some("Result".into()),
                    result_ok: Some("Result:Ok".into()),
                    result_err: Some("Result:Err".into()),
                    ..LanguageItems::default()
                }
            } else {
                LanguageItems::default()
            },
            ..CompileOptions::default()
        };
        let diagnostics = if name.starts_with("owned-fd-") {
            owned_fd_cases::diagnostics(&name, &source)
        } else if clone_cases::CASES.contains(&name.as_ref()) {
            clone_cases::diagnostics(&name, &source)
        } else if name.starts_with("literal-format-library-") {
            let mut files = slopic_core::std_package_sources(slopic_core::CORE_PACKAGE);
            files.push(slopic_core::package::PackageSource {
                path: name.to_string(),
                namespace: None,
                module: "main".into(),
                source: source.clone(),
            });
            let mut options = options.clone();
            options.language_items = LanguageItems {
                option: Some("core:option:Option".into()),
                result: Some("core:result:Result".into()),
                result_ok: Some("core:result:Ok".into()),
                result_err: Some("core:result:Err".into()),
            };
            let analysis = slopic_core::package::analyze_package(
                &slopic_core::package::PackageInput {
                    name: "format-refusal".into(),
                    entry_module: "main".into(),
                    files,
                },
                &options,
            );
            assert!(analysis.program.is_none(), "compile-fail fixture must fail");
            analysis.diagnostics
        } else {
            compile_to_hir(&name, &source, &options).expect_err("compile-fail fixture must fail")
        };
        let expected = diagnostics
            .iter()
            .map(|diagnostic| ExpectedDiagnostic {
                code: diagnostic.code.clone(),
                start: diagnostic.span.start,
                end: diagnostic.span.end,
                line: diagnostic.span.line,
                column: diagnostic.span.column,
            })
            .collect::<Vec<_>>();
        let json = format!(
            "{}\n",
            serde_json::to_string_pretty(&expected).expect("snapshot serializes")
        );
        let stderr = format!(
            "{}\n",
            diagnostics
                .iter()
                .map(|diagnostic| diagnostic.render(&source))
                .collect::<Vec<_>>()
                .join("\n\n")
        );
        let json_path = source_path.with_extension("expect.json");
        let stderr_path = source_path.with_extension("stderr");
        if update {
            fs::write(&json_path, &json).expect("JSON snapshot can be updated");
            fs::write(&stderr_path, &stderr).expect("stderr snapshot can be updated");
        } else {
            assert_eq!(
                fs::read_to_string(&json_path).expect("JSON snapshot exists"),
                json,
                "codes/spans changed for {}",
                source_path.display()
            );
            assert_eq!(
                fs::read_to_string(&stderr_path).expect("stderr snapshot exists"),
                stderr,
                "rendering changed for {}",
                source_path.display()
            );
        }
    }
}
