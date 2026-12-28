use slopic_core::{compile, CompileOptions, CompileRequest, EmitKind, STD_PACKAGE};
use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[test]
fn safe_descriptor_io_runs_in_both_profiles_and_encodes_both_targets() {
    let directory = root().join("target/descriptor-io-api");
    fs::create_dir_all(&directory).unwrap();
    for target in ["x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu"] {
        for optimize in [false, true] {
            let native = target == CompileOptions::default().target;
            let output = directory.join(format!("{target}-{optimize}"));
            compile(&CompileRequest {
                input: root().join("tests/projects/pass/descriptor-io/src/main.slp"),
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
                let result = Command::new(&output).output().unwrap();
                assert_eq!(result.status.code(), Some(0), "{result:?}");
                assert_eq!(result.stdout, b"descriptor io ok\n");
                assert!(result.stderr.is_empty(), "{result:?}");
            }
        }
    }
}

#[path = "support/owned_fd_cases.rs"]
mod cases;

const REFUSALS: &[&str] = &[
    "owned-fd-sdk-io-borrow-close.slp",
    "owned-fd-sdk-io-generic-close.slp",
    "owned-fd-sdk-io-pipe-signature.slp",
    "owned-fd-sdk-io-export-read-raw.slp",
];

#[test]
fn new_resource_exceptions_do_not_admit_other_sdk_shapes() {
    for name in REFUSALS {
        let source = fs::read_to_string(
            root()
                .join("crates/slopic-core/tests/compile_fail")
                .join(name),
        )
        .unwrap();
        let diagnostics = cases::diagnostics(name, &source);
        assert!(
            diagnostics.iter().any(|d| d.code == "SL0453"),
            "{name}: {diagnostics:?}"
        );
        assert!(
            diagnostics.iter().all(|d| d.span.end > d.span.start),
            "{name}"
        );
    }
}

#[test]
fn record_only_new_io_refusals_when_explicitly_requested() {
    if std::env::var_os("SLOPIUM_RECORD_NEW_DESCRIPTOR_IO").is_none() {
        return;
    }
    #[derive(serde::Serialize)]
    struct Snapshot {
        code: String,
        start: usize,
        end: usize,
        line: usize,
        column: usize,
    }
    for name in REFUSALS {
        let path = root()
            .join("crates/slopic-core/tests/compile_fail")
            .join(name);
        let source = fs::read_to_string(&path).unwrap();
        let diagnostics = cases::diagnostics(name, &source);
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

#[test]
fn descriptor_io_sources_are_canonical() {
    for name in [
        "std/std/io.slp",
        "tests/projects/pass/descriptor-io/src/main.slp",
        "crates/slopic-core/tests/support/descriptor_io_public.slp",
    ] {
        let source = fs::read_to_string(root().join(name)).unwrap();
        let formatted = slopic_core::syntax::format_source(
            name,
            &source,
            &slopic_core::syntax::FormatOptions::default(),
        )
        .unwrap();
        if std::env::var_os("SLOPIUM_FORMAT_NEW_DESCRIPTOR_IO").is_some() {
            fs::write(root().join(name), formatted).unwrap();
        } else {
            assert_eq!(source, formatted, "{name}");
        }
    }
}

#[test]
fn readme_descriptor_example_runs_in_both_profiles() {
    let readme = fs::read_to_string(root().join("README.md")).unwrap();
    let section = readme
        .split("## Однократный I/O дескрипторов")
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
        "README.md descriptor example",
        source,
        &slopic_core::syntax::FormatOptions::default(),
    )
    .unwrap();
    if std::env::var_os("SLOPIUM_FORMAT_NEW_DESCRIPTOR_IO").is_some() {
        let start =
            readme.len() - section.len() + section.find("```lisp\n").unwrap() + "```lisp\n".len();
        let mut updated = readme.clone();
        updated.replace_range(start..start + source.len(), &formatted);
        fs::write(root().join("README.md"), updated).unwrap();
    } else {
        assert_eq!(source, formatted);
    }
    let directory = root().join("target/descriptor-io-readme");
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
        let result = Command::new(output).output().unwrap();
        assert_eq!(result.status.code(), Some(0), "{result:?}");
        assert_eq!(result.stdout, b"abc\n");
        assert!(result.stderr.is_empty(), "{result:?}");
    }
}
