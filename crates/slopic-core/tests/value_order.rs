use slopic_core::{compile, CompileOptions, CompileRequest, EmitKind, STD_PACKAGE};
use std::fs;
use std::path::PathBuf;
use std::process::Command;

#[test]
fn operands_keep_their_values_across_later_assignments() {
    let fixture =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/projects/pass/value-order");
    let source = fs::read_to_string(fixture.join("src/main.slp")).unwrap();
    assert_eq!(
        source,
        slopic_core::syntax::format_source(
            "value-order.slp",
            &source,
            &slopic_core::syntax::FormatOptions::default(),
        )
        .unwrap()
    );
    let directory = std::env::temp_dir().join(format!("slopic-value-order-{}", std::process::id()));
    fs::create_dir(&directory).unwrap();
    let expected = fs::read(fixture.join("expected.stdout")).unwrap();
    for optimize in [false, true] {
        let output = directory.join(format!("program-{optimize}"));
        let mut request = CompileRequest {
            input: fixture.join("src/main.slp"),
            source_root: Some(fixture.join("src")),
            excluded_modules: Vec::new(),
            named_modules: Vec::new(),
            dependencies: Vec::new(),
            toolchain_dependencies: vec![STD_PACKAGE.to_owned()],
            output: Some(output.clone()),
            emit: EmitKind::Executable,
            options: CompileOptions {
                optimize,
                ..CompileOptions::default()
            },
            runtimes: Vec::new(),
            cc: "cc".into(),
        };
        compile(&request).unwrap();
        let result = Command::new(output).output().unwrap();
        assert_eq!(result.status.code(), Some(0), "{result:?}");
        assert_eq!(result.stdout, expected, "optimize={optimize}");
        assert!(result.stderr.is_empty(), "{result:?}");
        for target in ["x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu"] {
            request.options.target = target.into();
            for emit in [EmitKind::Object, EmitKind::Assembly] {
                request.emit = emit;
                request.output = Some(directory.join(format!("{target}-{optimize}-{emit:?}")));
                compile(&request).unwrap();
            }
        }
    }
    fs::remove_dir_all(directory).unwrap();
}
