use slopic_core::{compile, CompileOptions, CompileRequest, EmitKind, STD_PACKAGE};
use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[test]
fn safe_descriptor_wait_runs_in_both_profiles_and_encodes_both_targets() {
    let directory = root().join("target/descriptor-wait-api");
    fs::create_dir_all(&directory).unwrap();
    for target in ["x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu"] {
        for optimize in [false, true] {
            let native = target == CompileOptions::default().target;
            let output = directory.join(format!("{target}-{optimize}"));
            compile(&CompileRequest {
                input: root().join("tests/projects/pass/descriptor-wait/src/main.slp"),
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
                if target == "x86_64-unknown-linux-gnu" {
                    62
                } else {
                    183
                }
            );
            if native {
                let result = Command::new("timeout")
                    .arg("20")
                    .arg(&output)
                    .output()
                    .unwrap();
                assert_eq!(result.status.code(), Some(0), "{result:?}");
                assert_eq!(result.stdout, b"descriptor wait ok\n");
                assert!(result.stderr.is_empty(), "{result:?}");
            }
        }
    }
}

#[test]
fn new_wait_sources_are_canonical() {
    for name in [
        "std/std/io/wait.slp",
        "crates/slopic-core/tests/support/descriptor_wait_public.slp",
        "tests/projects/pass/descriptor-wait/src/main.slp",
    ] {
        let source = fs::read_to_string(root().join(name)).unwrap();
        let formatted = slopic_core::syntax::format_source(
            name,
            &source,
            &slopic_core::syntax::FormatOptions::default(),
        )
        .unwrap();
        if std::env::var_os("SLOPIUM_FORMAT_NEW_DESCRIPTOR_WAIT").is_some() {
            fs::write(root().join(name), formatted).unwrap();
        } else {
            assert_eq!(source, formatted, "{name}");
        }
    }
}

#[path = "support/owned_fd_cases.rs"]
mod cases;

const REFUSALS: &[&str] = &[
    "owned-fd-sdk-wait-consume.slp",
    "owned-fd-sdk-wait-generic.slp",
    "owned-fd-sdk-wait-extern.slp",
    "owned-fd-sdk-wait-raw-export.slp",
];

#[test]
fn wait_signatures_and_private_bridge_remain_guarded() {
    for name in REFUSALS {
        let path = root()
            .join("crates/slopic-core/tests/compile_fail")
            .join(name);
        let source = fs::read_to_string(&path).unwrap();
        let diagnostics = cases::diagnostics(name, &source);
        assert!(
            diagnostics.iter().any(|d| d.code == "SL0453"),
            "{name}: {diagnostics:?}"
        );
        assert!(
            diagnostics.iter().all(|d| d.span.end > d.span.start),
            "{name}"
        );
        if std::env::var_os("SLOPIUM_RECORD_NEW_DESCRIPTOR_WAIT").is_some() {
            #[derive(serde::Serialize)]
            struct Snapshot {
                code: String,
                start: usize,
                end: usize,
                line: usize,
                column: usize,
            }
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
            let json = path.with_extension("expect.json");
            let stderr = path.with_extension("stderr");
            assert!(
                !json.exists() && !stderr.exists(),
                "must never replace an expectation"
            );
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
fn readme_wait_example_runs_in_both_profiles() {
    let readme = fs::read_to_string(root().join("README.md")).unwrap();
    let section = readme
        .split("## Ожидание I/O, отмена и абсолютный deadline")
        .nth(1)
        .unwrap();
    let source = section
        .split("```lisp\n")
        .nth(1)
        .unwrap()
        .split("```")
        .next()
        .unwrap();
    let formatted = slopic_core::syntax::format_source(
        "README.md wait example",
        source,
        &slopic_core::syntax::FormatOptions::default(),
    )
    .unwrap();
    if std::env::var_os("SLOPIUM_FORMAT_NEW_DESCRIPTOR_WAIT").is_some() {
        let start =
            readme.len() - section.len() + section.find("```lisp\n").unwrap() + "```lisp\n".len();
        let mut updated = readme.clone();
        updated.replace_range(start..start + source.len(), &formatted);
        fs::write(root().join("README.md"), updated).unwrap();
    } else {
        assert_eq!(source, formatted);
    }
    let directory = root().join("target/descriptor-wait-readme");
    fs::create_dir_all(&directory).unwrap();
    let input = directory.join("main.slp");
    fs::write(&input, formatted).unwrap();
    for optimize in [false, true] {
        let output = directory.join(format!("readme-{optimize}"));
        compile(&CompileRequest {
            input: input.clone(),
            source_root: None,
            excluded_modules: Vec::new(),
            named_modules: Vec::new(),
            dependencies: Vec::new(),
            toolchain_dependencies: vec![STD_PACKAGE.into()],
            output: Some(output.clone()),
            emit: EmitKind::Executable,
            options: CompileOptions {
                optimize,
                ..Default::default()
            },
            runtimes: Vec::new(),
            cc: "cc".into(),
        })
        .unwrap();
        let result = Command::new("timeout")
            .arg("20")
            .arg(output)
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(0), "{result:?}");
        assert_eq!(result.stdout, b"sent\n");
        assert!(result.stderr.is_empty(), "{result:?}");
    }
}
