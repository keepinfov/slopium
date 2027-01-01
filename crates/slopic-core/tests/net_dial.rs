use slopic_core::package::{analyze_package, PackageInput, PackageSource};
use slopic_core::CompileOptions;
use std::fs;
use std::path::PathBuf;

#[path = "support/owned_fd_cases.rs"]
mod cases;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn analyze(source: &str) -> slopic_core::package::PackageAnalysis {
    let mut files = slopic_core::std_package_sources(slopic_core::STD_PACKAGE);
    files
        .iter_mut()
        .find(|file| file.namespace.as_deref() == Some("std") && file.module == "net:wait")
        .unwrap()
        .source = source.into();
    files.push(PackageSource {
        path: "root/main.slp".into(),
        namespace: None,
        module: "main".into(),
        source: "(fn main () -> i64 0)".into(),
    });
    analyze_package(
        &PackageInput {
            name: "dial-sdk".into(),
            entry_module: "main".into(),
            files,
        },
        &CompileOptions::default(),
    )
}

#[test]
fn hostname_dial_keeps_the_canonical_resource_boundary() {
    let source = include_str!("../../../std/std/net/wait.slp");
    let checked = analyze(source);
    assert!(checked.program.is_some(), "{:?}", checked.diagnostics);
    for suffix in [
        "(export adopt-fd)",
        "(export (borrow-fd :as number))",
        "(fn leak () -> (Fn (i64) OwnedFd) adopt-fd) (export leak)",
    ] {
        let refused = analyze(&format!("{source}\n{suffix}"));
        assert!(refused.program.is_none());
        assert!(refused
            .diagnostics
            .iter()
            .any(|d| d.code == "SL0453" && d.span.end > d.span.start));
    }
}

#[test]
fn new_dial_sources_are_canonical() {
    for name in [
        "std/std/net.slp",
        "std/std/net/wait.slp",
        "crates/slopic-core/tests/support/net_dial_public.slp",
        "tests/projects/pass/net-dial/src/main.slp",
    ] {
        let source = fs::read_to_string(root().join(name)).unwrap();
        let formatted =
            slopic_core::syntax::format_source(name, &source, &Default::default()).unwrap();
        if std::env::var_os("SLOPIUM_FORMAT_NEW_DIAL").is_some() {
            fs::write(root().join(name), formatted).unwrap();
        } else {
            assert_eq!(source, formatted, "{name}");
        }
    }
}

#[test]
fn dial_signature_refusals_have_stable_spanned_diagnostics() {
    #[derive(serde::Serialize)]
    struct Snapshot {
        code: String,
        start: usize,
        end: usize,
        line: usize,
        column: usize,
    }
    for name in [
        "owned-fd-sdk-dial-consume",
        "owned-fd-sdk-dial-generic",
        "owned-fd-sdk-dial-error",
    ] {
        let path = root()
            .join("crates/slopic-core/tests/compile_fail")
            .join(format!("{name}.slp"));
        let source = fs::read_to_string(&path).unwrap();
        let diagnostics = cases::diagnostics(&format!("{name}.slp"), &source);
        assert!(
            diagnostics
                .iter()
                .any(|d| d.code == "SL0453" && d.span.end > d.span.start),
            "{name}: {diagnostics:?}"
        );
        if std::env::var_os("SLOPIUM_RECORD_NEW_DIAL").is_some() {
            let json = path.with_extension("expect.json");
            let stderr = path.with_extension("stderr");
            assert!(
                !json.exists() && !stderr.exists(),
                "never replace expectations"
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

#[test]
fn public_dial_oracles_compile_for_profiles_targets_and_mutations() {
    use slopic_core::codegen::Environment;
    use slopic_core::compile_package_to_object;
    let directory = root().join("target/net-dial-check");
    fs::create_dir_all(&directory).unwrap();
    for target in ["x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu"] {
        for optimize in [false, true] {
            let profile = if optimize { "release" } else { "dev" };
            for variant in ["normal", "reset-budget", "mixed-domain"] {
                if target.starts_with("aarch64") && variant != "normal" {
                    continue;
                }
                let mut files = slopic_core::std_package_sources(slopic_core::STD_PACKAGE);
                let module = files
                    .iter_mut()
                    .find(|f| f.namespace.as_deref() == Some("std") && f.module == "net:wait")
                    .unwrap();
                let source = &mut module.source;
                match variant {
                    "reset-budget" => {
                        let anchor = "(connect endpoint cancellation deadline)";
                        assert_eq!(source.matches(anchor).count(), 1);
                        *source = source.replacen(
                            anchor,
                            "(connect endpoint cancellation &(Option:Some 1002000000000))",
                            1,
                        );
                    }
                    "mixed-domain" => {
                        let anchor = "(DialError:Resolve error)";
                        assert_eq!(source.matches(anchor).count(), 1);
                        *source = source.replacen(anchor, "(DialError:Connect (io-failure (Operation:Connect) (ErrorKind:Other)))", 1);
                    }
                    _ => {}
                }
                files.push(PackageSource {
                    path: "root/main.slp".into(),
                    namespace: None,
                    module: "main".into(),
                    source: include_str!("support/net_dial_public.slp").into(),
                });
                let input = PackageInput {
                    name: "dial-oracle".into(),
                    entry_module: "main".into(),
                    files,
                };
                let mut options = cases::options(optimize, target);
                options.validate_entry_point = false;
                options.environment = Some(Environment::Freestanding);
                let object = compile_package_to_object(&input, &options).unwrap();
                assert_eq!(&object[..6], b"\x7fELF\x02\x01");
                fs::write(
                    directory.join(format!("{target}-{profile}-{variant}.o")),
                    object,
                )
                .unwrap();
            }
        }
    }
}

#[test]
fn managed_dial_runs_both_profiles_and_encodes_both_targets() {
    use slopic_core::{compile, CompileRequest, EmitKind};
    use std::process::Command;
    let directory = root().join("target/net-dial-api");
    fs::create_dir_all(&directory).unwrap();
    for target in ["x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu"] {
        for optimize in [false, true] {
            let native = target == CompileOptions::default().target;
            let output = directory.join(format!("{target}-{optimize}"));
            compile(&CompileRequest {
                input: root().join("tests/projects/pass/net-dial/src/main.slp"),
                source_root: None,
                excluded_modules: Vec::new(),
                named_modules: Vec::new(),
                dependencies: Vec::new(),
                toolchain_dependencies: vec![slopic_core::STD_PACKAGE.into()],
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
                if target.starts_with("x86_64") {
                    62
                } else {
                    183
                }
            );
            if native {
                let result = Command::new("timeout")
                    .arg("30")
                    .arg(&output)
                    .output()
                    .unwrap();
                assert_eq!(result.status.code(), Some(0), "{result:?}");
                assert_eq!(result.stdout, b"net dial ok\n");
                assert!(result.stderr.is_empty(), "{result:?}");
            }
        }
    }
}
