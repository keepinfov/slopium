use slopic_core::mir::Instruction;
use slopic_core::{compile, compile_to_mir, CompileOptions, CompileRequest, EmitKind, STD_PACKAGE};
use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[test]
fn replacing_pointer_fields_refreshes_the_reference_binding_in_mir() {
    let source = r#"
(enum Maybe None (Some ((number i64))))
(struct Holder ((value Maybe)))
(fn observed ((value &Maybe)) -> i64
  (match value ((Maybe:None) -1) ((Maybe:Some number) (clone number)) (_ -2)))
(fn touch ((holder &mut Holder)) -> i64
  (match holder ((Holder :value value) (set value (Maybe:Some 42)) (observed value))))
(fn main () -> i64 (let mut holder (Holder :value (Maybe:None))) (touch &mut holder))
"#;
    let module = compile_to_mir("field-reborrow.slp", source, &CompileOptions::default()).unwrap();
    let function = module
        .functions
        .iter()
        .find(|f| f.name == "touch" || f.name.ends_with(":touch"))
        .unwrap();
    let binding = function
        .locals
        .iter()
        .position(|l| l.name.as_deref() == Some("value"))
        .unwrap();
    let instructions = function
        .blocks
        .iter()
        .flat_map(|b| b.instructions())
        .collect::<Vec<_>>();
    let (store, base, index) = instructions
        .iter()
        .enumerate()
        .find_map(|(offset, instruction)| match instruction {
            Instruction::FieldStore { base, index, .. } => Some((offset, *base, *index)),
            _ => None,
        })
        .unwrap();
    let call = instructions
        .iter()
        .position(|instruction| match instruction {
            Instruction::Call { callee, args, .. } => {
                (callee == "observed" || callee.ends_with(":observed"))
                    && args.first() == Some(&binding)
            }
            _ => false,
        })
        .unwrap();
    assert!(
        instructions[store + 1..call].iter().any(
            |i| matches!(i, Instruction::FieldLoad { dst, base: loaded_base, index: loaded_index }
                if *dst == binding && *loaded_base == base && *loaded_index == index)
        ),
        "replacement left the reference binding at its pre-store pointer"
    );
}

#[test]
fn field_reborrows_run_in_both_profiles_and_encode_both_targets() {
    let directory = root().join("target/field-reborrow-api");
    fs::create_dir_all(&directory).unwrap();
    for target in ["x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu"] {
        for optimize in [false, true] {
            let native = target == CompileOptions::default().target;
            let output = directory.join(format!("{target}-{optimize}"));
            compile(&CompileRequest {
                input: root().join("tests/projects/pass/field-reborrow/src/main.slp"),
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
                assert_eq!(result.stdout, b"field reborrow ok\n");
                assert!(result.stderr.is_empty(), "{result:?}");
            }
        }
    }
}
