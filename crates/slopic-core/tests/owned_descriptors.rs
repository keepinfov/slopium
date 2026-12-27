use slopic_core::package::analyze_package;
use slopic_core::{compile_package_to_assembly, compile_package_to_mir, compile_package_to_object};
use std::fs;
use std::path::PathBuf;
use std::process::Command;
#[path = "support/owned_fd_cases.rs"]
mod cases;

#[test]
fn a_foreign_canonical_spelling_is_not_sdk_provenance() {
    // A standalone spelling cannot manufacture the namespace provenance either.
    let source = cases::PROTOCOL.replace("OwnedFd", "std:io:OwnedFd");
    let diagnostics = slopic_core::compile_to_hir(
        "forged.slp",
        &format!("{source}\n(fn main () -> i64 0)"),
        &Default::default(),
    )
    .unwrap_err();
    assert!(diagnostics
        .iter()
        .any(|diagnostic| diagnostic.code == "SL0453"));
}

#[test]
fn cloning_a_phantom_and_moving_an_owner_require_different_evidence() {
    let source = include_str!("../../../tests/projects/pass/owned-fd-contract/src/main.slp");
    for target in ["x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu"] {
        for optimize in [false, true] {
            let package = cases::input(source, cases::PROTOCOL);
            let options = cases::options(optimize, target);
            let mir = compile_package_to_mir(&package, &options).unwrap();
            assert!(slopic_core::verify::verify_module("owners", &mir).is_empty());
            let asm = compile_package_to_assembly(&package, &options).unwrap();
            let forbidden = slopic_core::lowering::struct_clone_symbol("std:io:OwnedFd");
            assert!(!asm.contains(&forbidden));
            assert!(!compile_package_to_object(&package, &options)
                .unwrap()
                .is_empty());
        }
    }
}

#[test]
fn malformed_sdk_signatures_and_reexported_function_values_are_rejected() {
    for (from, to) in [
        ("sl_rt_fd_adopt", "other_c_symbol"),
        ("descriptor &OwnedFd", "descriptor &mutOwnedFd"),
        ("(struct OwnedFd ())", "(struct OwnedFd ((raw i64)))"),
    ] {
        let sdk = cases::PROTOCOL.replace(from, to);
        let analysis = analyze_package(
            &cases::input("(fn main () -> i64 0)", &sdk),
            &cases::options(false, "x86_64-unknown-linux-gnu"),
        );
        assert!(analysis.program.is_none(), "{from}");
        assert!(
            analysis
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "SL0453"),
            "{:?}",
            analysis.diagnostics
        );
    }
    let sdk = format!(
        "{}\n(fn factory () -> (Fn (i64) OwnedFd) adopt-fd)\n(export factory)",
        cases::PROTOCOL
    );
    let analysis = analyze_package(
        &cases::input("(fn main () -> i64 0)", &sdk),
        &cases::options(false, "x86_64-unknown-linux-gnu"),
    );
    assert!(analysis
        .diagnostics
        .iter()
        .any(|diagnostic| diagnostic.code == "SL0453"));
}

#[test]
fn verifier_rejects_resource_clones_record_construction_and_heap_free() {
    use slopic_core::ast::Type;
    use slopic_core::mir::{Instruction, Statement};
    let package = cases::input(
        "(take std:io OwnedFd) (fn consume ((value OwnedFd)) -> unit (do)) (fn main () -> i64 0)",
        cases::PROTOCOL,
    );
    let base = compile_package_to_mir(&package, &cases::options(false, "x86_64-unknown-linux-gnu"))
        .unwrap();
    let fd = Type::Named("std:io:OwnedFd".into());
    for kind in ["clone", "record", "free"] {
        let mut module = base.clone();
        let function = module
            .functions
            .iter_mut()
            .find(|function| function.name == "consume" || function.name.ends_with(":consume"))
            .unwrap();
        let owner = function.params[0];
        let instruction = match kind {
            "clone" => Instruction::Call {
                dst: owner,
                callee: "clone".into(),
                args: vec![owner],
                arg_types: vec![fd.clone()],
                result: fd.clone(),
            },
            "record" => Instruction::StructNew {
                dst: owner,
                name: "std:io:OwnedFd".into(),
                fields: Vec::new(),
            },
            _ => Instruction::Free { local: owner },
        };
        function.blocks[function.entry].statements.insert(
            0,
            Statement {
                instruction,
                span: function.span,
            },
        );
        let diagnostics = slopic_core::verify::verify_module("malformed-resource.slp", &module);
        assert!(
            diagnostics
                .iter()
                .any(|diagnostic| diagnostic.message.contains(match kind {
                    "clone" => "non-clonable resource",
                    "record" => "sealed descriptor as a heap record",
                    _ => "sealed descriptor word as a heap record",
                })),
            "{kind}: {diagnostics:?}"
        );
    }
}

#[test]
fn record_only_new_resource_snapshots_when_explicitly_requested() {
    if std::env::var_os("SLOPIUM_RECORD_NEW_FD").is_none() {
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
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/compile_fail");
    for entry in fs::read_dir(root).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy();
        if !name.starts_with("owned-fd-")
            || !path.extension().is_some_and(|extension| extension == "slp")
        {
            continue;
        }
        let source = fs::read_to_string(&path).unwrap();
        let diagnostics = cases::diagnostics(&name, &source);
        let json = diagnostics
            .iter()
            .map(|diagnostic| Snapshot {
                code: diagnostic.code.clone(),
                start: diagnostic.span.start,
                end: diagnostic.span.end,
                line: diagnostic.span.line,
                column: diagnostic.span.column,
            })
            .collect::<Vec<_>>();
        let stderr = format!(
            "{}\n",
            diagnostics
                .iter()
                .map(|diagnostic| diagnostic.render(&source))
                .collect::<Vec<_>>()
                .join("\n\n")
        );
        let json_path = path.with_extension("expect.json");
        let stderr_path = path.with_extension("stderr");
        assert!(
            !json_path.exists() && !stderr_path.exists(),
            "recording must never replace existing expectations"
        );
        fs::write(
            json_path,
            format!("{}\n", serde_json::to_string_pretty(&json).unwrap()),
        )
        .unwrap();
        fs::write(stderr_path, stderr).unwrap();
    }
}

#[test]
fn abrupt_unit_arguments_do_not_emit_short_direct_or_indirect_calls() {
    let source = r#"
(fn sink ((first &String) (last unit)) -> unit (do))
(struct UnitTail ((first String) (last unit)))
(enum UnitChoice (Wrap ((first String) (last unit))))
(fn main () -> i64
  (loop (UnitTail :first "record" :last (do (break) (do))) (do))
  (loop (UnitChoice:Wrap "variant" (do (break) (do))) (do))
  (loop (sink &"direct" (do (break) (do))))
  (let callback sink : (Fn ((& String) unit) unit))
  (loop (callback &"indirect" (do (break) (do))))
  (let mut count 0)
  (while (< count 2)
    (++ count)
    (callback &"continue" (do (continue) (do))))
  0)
"#;
    for target in ["x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu"] {
        for optimize in [false, true] {
            let options = slopic_core::CompileOptions {
                optimize,
                target: target.into(),
                ..Default::default()
            };
            let mir = slopic_core::compile_to_mir("abrupt-unit.slp", source, &options).unwrap();
            assert!(slopic_core::verify::verify_module("abrupt-unit.slp", &mir).is_empty());
            assert!(
                !slopic_core::compile_to_object("abrupt-unit.slp", source, &options)
                    .unwrap()
                    .is_empty()
            );
        }
    }
}

#[test]
fn descriptor_paths_close_once_without_an_owner_box() {
    let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/owned-fd-native");
    fs::create_dir_all(&directory).unwrap();
    let sdk = format!(
        "{}\n{}",
        cases::PROTOCOL,
        include_str!("support/owned_fd_native.slp")
    );
    let package = cases::input("(take std:io probe) (fn main () -> i64 (probe) 0)", &sdk);
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    for (target, cc, runner) in [
        ("x86_64-unknown-linux-gnu", "cc", None),
        (
            "aarch64-unknown-linux-gnu",
            "aarch64-unknown-linux-gnu-cc",
            Some("qemu-aarch64"),
        ),
    ] {
        if Command::new(cc).arg("--version").output().is_err()
            || runner.is_some_and(|runner| Command::new(runner).arg("--version").output().is_err())
        {
            assert!(
                std::env::var_os("SLOPIUM_STRICT").is_none(),
                "missing mandatory {cc}/QEMU"
            );
            eprintln!("owned-fd: {target} native execution not run: tools missing");
            continue;
        }
        for optimize in [false, true] {
            let options = cases::options(optimize, target);
            let object = directory.join(format!("{target}-{optimize}.o"));
            let executable = directory.join(format!("{target}-{optimize}"));
            fs::write(
                &object,
                compile_package_to_object(&package, &options).unwrap(),
            )
            .unwrap();
            let linked = Command::new(cc)
                .args([
                    "-std=c11",
                    "-D_POSIX_C_SOURCE=200809L",
                    "-Wall",
                    "-Wextra",
                    "-Werror",
                    "-UNDEBUG",
                    "-Wl,--wrap=close",
                    "-Wl,--wrap=sl_rt_alloc",
                    "-Wl,--wrap=sl_rt_free",
                ])
                .arg(&object)
                .arg(root.join("crates/slopic-core/tests/support/owned_fd_native.c"))
                .arg(root.join("runtime/slop_rt_core.c"))
                .arg(root.join("runtime/slop_rt_hosted.c"))
                .arg("-o")
                .arg(&executable)
                .output()
                .unwrap();
            assert!(
                linked.status.success(),
                "link {target}/{optimize}: {:?}",
                linked.status
            );
            let mut command = Command::new("timeout");
            command.arg("30s");
            if let Some(runner) = runner {
                command.arg(runner);
            }
            command.arg(&executable);
            let output = command.output().unwrap();
            if !output.status.success() {
                // Keep child diagnostics available without putting raw native
                // failure reports into the test runner's normal output.
                fs::write(executable.with_extension("stderr"), &output.stderr).unwrap();
            }
            assert!(
                output.status.success(),
                "owned-fd {target}/{optimize}: status={:?}",
                output.status
            );
            assert_eq!(
                output.stdout,
                b"owned-fd: paths, fd0, error reuse, and allocation counts ... ok\n"
            );
            assert!(output.stderr.is_empty());
        }
    }
}
