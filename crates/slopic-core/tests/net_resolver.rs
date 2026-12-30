use slopic_core::package::{analyze_package, PackageInput, PackageSource};
use slopic_core::{compile, CompileOptions, CompileRequest, EmitKind, STD_PACKAGE};
use std::fs;
use std::path::PathBuf;
use std::process::Command;

#[path = "support/owned_fd_cases.rs"]
mod cases;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[test]
fn bounded_resolution_runs_in_both_profiles_and_encodes_both_targets() {
    let directory = root().join("target/net-resolver-api");
    fs::create_dir_all(&directory).unwrap();
    for target in ["x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu"] {
        for optimize in [false, true] {
            let native = target == CompileOptions::default().target;
            let output = directory.join(format!("{target}-{optimize}"));
            compile(&CompileRequest {
                input: root().join("tests/projects/pass/net-resolver/src/main.slp"),
                source_root: None,
                excluded_modules: Vec::new(),
                named_modules: Vec::new(),
                dependencies: Vec::new(),
                toolchain_dependencies: vec![STD_PACKAGE.into()],
                output: Some(output.clone()),
                emit: if native {
                    EmitKind::Executable
                } else {
                    EmitKind::Object
                },
                options: CompileOptions {
                    optimize,
                    target: target.into(),
                    ..Default::default()
                },
                runtimes: Vec::new(),
                cc: "cc".into(),
            })
            .unwrap();
            let bytes = fs::read(&output).unwrap();
            assert_eq!(&bytes[..6], b"\x7fELF\x02\x01");
            assert_eq!(
                u16::from_le_bytes([bytes[18], bytes[19]]),
                if native { 62 } else { 183 }
            );
            if native {
                let result = Command::new("timeout")
                    .arg("20")
                    .arg(&output)
                    .output()
                    .unwrap();
                assert_eq!(result.status.code(), Some(0), "{result:?}");
                assert_eq!(result.stdout, b"net resolver ok\n");
                assert!(result.stderr.is_empty(), "{result:?}");
            }
        }
    }
}

#[test]
fn resolver_sdk_exceptions_keep_hooks_private_and_signatures_exact() {
    let base = include_str!("../../../std/std/net/wait.slp");
    let changes = [
        (format!("{base}\n(export borrow-fd)"), "SL0453"),
        (
            base.replace(
                "(cancellation &(Option OwnedFd))",
                "(cancellation (Option OwnedFd))",
            ),
            "SL0453",
        ),
        (
            base.replace("sl_rt_fd_number", "unreviewed_fd_number"),
            "SL0200",
        ),
    ];
    for source in
        std::iter::once(base.to_owned()).chain(changes.iter().map(|(text, _)| text.clone()))
    {
        let mut files = slopic_core::std_package_sources(STD_PACKAGE);
        let file = files
            .iter_mut()
            .find(|file| file.namespace.as_deref() == Some("std") && file.module == "net:wait")
            .unwrap();
        file.source = source.clone();
        files.push(PackageSource {
            path: "root/main.slp".into(),
            namespace: None,
            module: "main".into(),
            source: "(fn main () -> i64 0)".into(),
        });
        let package = PackageInput {
            name: "resolver-sdk".into(),
            entry_module: "main".into(),
            files,
        };
        let analysis = analyze_package(&package, &CompileOptions::default());
        if source == base {
            assert!(analysis.program.is_some(), "{:?}", analysis.diagnostics);
        } else {
            let expected = changes.iter().find(|(text, _)| text == &source).unwrap().1;
            assert!(analysis.program.is_none());
            assert!(
                analysis.diagnostics.iter().any(|d| d.code == expected
                    && d.file == "<toolchain:std>/net:wait.slp"
                    && d.span.end > d.span.start),
                "{:?}",
                analysis.diagnostics
            );
        }
    }
}

#[test]
fn new_resolver_sources_are_canonical() {
    for name in [
        "std/std/net.slp",
        "std/std/net/wait.slp",
        "tests/projects/pass/net-resolver/src/main.slp",
    ] {
        let source = fs::read_to_string(root().join(name)).unwrap();
        let formatted =
            slopic_core::syntax::format_source(name, &source, &Default::default()).unwrap();
        if std::env::var_os("SLOPIUM_FORMAT_NEW_NET_RESOLVER").is_some() {
            fs::write(root().join(name), formatted).unwrap();
        } else {
            assert_eq!(source, formatted, "{name}");
        }
    }
}

#[test]
fn new_resolver_refusals_have_stable_spanned_diagnostics() {
    #[derive(serde::Serialize)]
    struct Snapshot {
        code: String,
        start: usize,
        end: usize,
        line: usize,
        column: usize,
    }
    for (name, code) in [
        ("owned-fd-sdk-net-raw-export.slp", "SL0453"),
        ("owned-fd-sdk-net-consume.slp", "SL0453"),
        ("owned-fd-sdk-net-symbol.slp", "SL0200"),
    ] {
        let path = root()
            .join("crates/slopic-core/tests/compile_fail")
            .join(name);
        let source = fs::read_to_string(&path).unwrap();
        let diagnostics = cases::diagnostics(name, &source);
        assert!(
            diagnostics
                .iter()
                .any(|d| d.code == code && d.file == name && d.span.end > d.span.start),
            "{name}: {diagnostics:?}"
        );
        if std::env::var_os("SLOPIUM_RECORD_NEW_NET_RESOLVER").is_some() {
            let json = path.with_extension("expect.json");
            let stderr = path.with_extension("stderr");
            assert!(
                !json.exists() && !stderr.exists(),
                "never replace an expectation"
            );
            let entries = diagnostics
                .iter()
                .map(|d| Snapshot {
                    code: d.code.clone(),
                    start: d.span.start,
                    end: d.span.end,
                    line: d.span.line,
                    column: d.span.column,
                })
                .collect::<Vec<_>>();
            fs::write(
                json,
                format!("{}\n", serde_json::to_string_pretty(&entries).unwrap()),
            )
            .unwrap();
            fs::write(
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
