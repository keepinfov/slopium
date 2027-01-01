use slopic_core::package::{analyze_package, PackageInput, PackageSource};
use slopic_core::{compile, CompileOptions, CompileRequest, EmitKind, STD_PACKAGE};
use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn analyze(module: &str, source: &str) -> slopic_core::package::PackageAnalysis {
    let mut files = slopic_core::std_package_sources(STD_PACKAGE);
    let file = files
        .iter_mut()
        .find(|file| file.namespace.as_deref() == Some("std") && file.module == module)
        .unwrap();
    file.source = source.into();
    files.push(PackageSource {
        path: "root/main.slp".into(),
        namespace: None,
        module: "main".into(),
        source: "(fn main () -> i64 0)".into(),
    });
    analyze_package(
        &PackageInput {
            name: "tcp-sdk".into(),
            entry_module: "main".into(),
            files,
        },
        &CompileOptions::default(),
    )
}

#[test]
fn new_tcp_sources_are_canonical() {
    for name in [
        "std/core/io.slp",
        "std/std/net.slp",
        "std/std/net/wait.slp",
        "tests/projects/pass/net-tcp/src/main.slp",
        "crates/slopic-core/tests/support/net_tcp_public.slp",
    ] {
        let source = fs::read_to_string(root().join(name)).unwrap();
        let formatted =
            slopic_core::syntax::format_source(name, &source, &Default::default()).unwrap();
        if std::env::var_os("SLOPIUM_FORMAT_NEW_TCP").is_some()
            || (name.ends_with("net_tcp_public.slp")
                && std::env::var_os("SLOPIUM_FORMAT_NEW_TCP_PUBLIC").is_some())
        {
            fs::write(root().join(name), formatted).unwrap();
        } else {
            assert_eq!(source, formatted, "{name}");
        }
    }
}

#[test]
fn checked_tcp_sdk_is_valid_without_relaxing_the_descriptor_boundary() {
    for (module, source) in [
        ("net", include_str!("../../../std/std/net.slp")),
        ("net:wait", include_str!("../../../std/std/net/wait.slp")),
    ] {
        let analysis = analyze(module, source);
        assert!(
            analysis.program.is_some(),
            "{module}: {:?}",
            analysis.diagnostics
        );
    }
}

#[test]
fn tcp_private_adoption_and_native_hooks_cannot_be_exported() {
    for (module, source, hooks) in [
        (
            "net",
            include_str!("../../../std/std/net.slp"),
            &["adopt-fd", "accept-raw", "address-raw", "shutdown-raw"][..],
        ),
        (
            "net:wait",
            include_str!("../../../std/std/net/wait.slp"),
            &["adopt-fd", "borrow-fd"][..],
        ),
    ] {
        for hook in hooks {
            let analysis = analyze(module, &format!("{source}\n(export {hook})"));
            assert!(analysis.program.is_none(), "{module}:{hook}");
            assert!(
                analysis
                    .diagnostics
                    .iter()
                    .any(|d| d.code == "SL0453" && d.span.end > d.span.start),
                "{module}:{hook}: {:?}",
                analysis.diagnostics
            );
        }
    }
}

#[test]
fn tcp_hooks_cannot_escape_through_aliases_function_values_or_aggregates() {
    let source = include_str!("../../../std/std/net.slp");
    for suffix in [
        "(export (adopt-fd :as factory))",
        "(fn factory () -> (Fn (i64) OwnedFd) adopt-fd) (export factory)",
        "(struct Factory ((make (Fn (i64) OwnedFd)))) (fn factory () -> Factory (Factory :make adopt-fd)) (export factory)",
    ] {
        let analysis = analyze("net", &format!("{source}\n{suffix}"));
        assert!(analysis.program.is_none());
        assert!(analysis.diagnostics.iter().any(|d| d.code == "SL0453" && d.span.end > d.span.start), "{:?}", analysis.diagnostics);
    }
}

#[test]
fn tcp_native_owner_signatures_match_symbols_exactly() {
    let source = include_str!("../../../std/std/net.slp");
    for symbol in [
        "sl_rt_fd_adopt",
        "sl_rt_net_accept",
        "sl_rt_net_address",
        "sl_rt_net_shutdown",
    ] {
        assert_eq!(source.matches(symbol).count(), 1);
        let invalid = source.replacen(symbol, "unreviewed_tcp_symbol", 1);
        let analysis = analyze("net", &invalid);
        assert!(analysis.program.is_none());
        assert!(
            analysis
                .diagnostics
                .iter()
                .any(|d| d.code == "SL0200" && d.span.end > d.span.start),
            "{symbol}: {:?}",
            analysis.diagnostics
        );
    }
}

#[test]
fn public_tcp_runs_in_both_profiles_and_encodes_both_targets() {
    let directory = root().join("target/net-tcp-api");
    fs::create_dir_all(&directory).unwrap();
    for target in ["x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu"] {
        for optimize in [false, true] {
            let native = target == CompileOptions::default().target;
            let output = directory.join(format!("{target}-{optimize}"));
            compile(&CompileRequest {
                input: root().join("tests/projects/pass/net-tcp/src/main.slp"),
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
                assert_eq!(result.stdout, b"tcp ok\n");
                assert!(result.stderr.is_empty(), "{result:?}");
            }
        }
    }
}

#[path = "support/owned_fd_cases.rs"]
mod cases;

#[test]
fn new_tcp_refusals_have_stable_spanned_diagnostics() {
    #[derive(serde::Serialize)]
    struct Snapshot {
        code: String,
        start: usize,
        end: usize,
        line: usize,
        column: usize,
    }
    for (name, code) in [
        ("owned-fd-sdk-tcp-adopt-export.slp", "SL0453"),
        ("owned-fd-sdk-tcp-consume.slp", "SL0453"),
        ("owned-fd-sdk-tcp-symbol.slp", "SL0200"),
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
        if std::env::var_os("SLOPIUM_RECORD_NEW_TCP").is_some() {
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
