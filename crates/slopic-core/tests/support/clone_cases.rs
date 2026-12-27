use slopic_core::codegen::X86_64_LINUX_GNU;
use slopic_core::package::{analyze_package, PackageInput, PackageSource};
use slopic_core::{compile_to_hir, diagnostic::Diagnostic, CompileOptions, LanguageItems};

pub const CASES: &[&str] = &[
    "clone-unbounded-parameter.slp",
    "clone-unbounded-nested.slp",
    "clone-unbounded-capture.slp",
    "clone-foreign-capability.slp",
    "clone-library-user-impl.slp",
    "clone-library-reference-bound.slp",
    "clone-protocol-missing-helper.slp",
];

pub fn diagnostics(name: &str, source: &str) -> Vec<Diagnostic> {
    assert!(CASES.contains(&name));
    let mut options = CompileOptions {
        target: X86_64_LINUX_GNU.triple.into(),
        ..CompileOptions::default()
    };
    if !name.starts_with("clone-library-") && !name.starts_with("clone-protocol-") {
        return compile_to_hir(name, source, &options).expect_err("new clone refusal must fail");
    }
    let files = if name.starts_with("clone-protocol-") {
        vec![
            PackageSource {
                path: name.into(),
                namespace: Some("core".into()),
                module: "clone".into(),
                source: source.into(),
            },
            PackageSource {
                path: "main.slp".into(),
                namespace: None,
                module: "main".into(),
                source: "(fn main () -> i64 0)".into(),
            },
        ]
    } else {
        options.language_items = LanguageItems {
            option: Some("core:option:Option".into()),
            result: Some("core:result:Result".into()),
            result_ok: Some("core:result:Ok".into()),
            result_err: Some("core:result:Err".into()),
        };
        let mut files = slopic_core::std_package_sources(slopic_core::CORE_PACKAGE);
        files.push(PackageSource {
            path: name.into(),
            namespace: None,
            module: "main".into(),
            source: source.into(),
        });
        files
    };
    let analysis = analyze_package(
        &PackageInput {
            name: "clone-refusal".into(),
            entry_module: "main".into(),
            files,
        },
        &options,
    );
    assert!(analysis.program.is_none(), "new clone refusal must fail");
    analysis.diagnostics
}
