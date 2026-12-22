use slopic_core::{
    compile, CompileOptions, CompileRequest, EmitKind, RUNTIME_CORE, RUNTIME_HOSTED, STD_PACKAGE,
};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT_TEST: AtomicUsize = AtomicUsize::new(0);

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn directory() -> PathBuf {
    let id = NEXT_TEST.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!("slopic-linear-list-{}-{id}", std::process::id()));
    fs::create_dir(&path).unwrap();
    path
}

fn request(input: PathBuf, output: PathBuf, optimize: bool) -> CompileRequest {
    CompileRequest {
        input,
        source_root: None,
        excluded_modules: Vec::new(),
        named_modules: Vec::new(),
        dependencies: Vec::new(),
        toolchain_dependencies: vec![STD_PACKAGE.to_owned()],
        output: Some(output),
        emit: EmitKind::Executable,
        options: CompileOptions {
            optimize,
            ..CompileOptions::default()
        },
        runtimes: Vec::new(),
        cc: "cc".into(),
    }
}

fn run(output: &Path) -> std::process::Output {
    Command::new(output).output().unwrap()
}

#[test]
fn consuming_lists_keep_order_and_owners_in_both_profiles() {
    let fixture = root().join("tests/projects/pass/linear-list");
    let directory = directory();
    for optimize in [false, true] {
        let output = directory.join(format!("main-{optimize}"));
        compile(&request(
            fixture.join("src/main.slp"),
            output.clone(),
            optimize,
        ))
        .unwrap();
        let result = run(&output);
        assert_eq!(result.status.code(), Some(0), "{result:?}");
        assert_eq!(
            result.stdout,
            fs::read(fixture.join("expected.stdout")).unwrap()
        );
        assert!(result.stderr.is_empty(), "{result:?}");
    }
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn callbacks_still_trap_in_both_profiles() {
    let fixture = root().join("tests/projects/runtime-fail/linear-list-callback");
    let directory = directory();
    for optimize in [false, true] {
        for (index, operation) in ["map (list 2 0 5) checked", "fold (list 2 0 5) 10 divide"]
            .into_iter()
            .enumerate()
        {
            let input = directory.join(format!("trap-{index}.slp"));
            fs::write(&input, format!("(take std:list map fold)\n(fn checked ((n i64)) -> i64 (/ 10 n))\n(fn divide ((a i64) (n i64)) -> i64 (/ a n))\n(fn main () -> i32 (let output ({operation})) 0)\n")).unwrap();
            let output = directory.join(format!("trap-{index}-{optimize}"));
            compile(&request(input, output.clone(), optimize)).unwrap();
            let result = run(&output);
            assert_eq!(result.status.code(), Some(101), "{result:?}");
            assert_eq!(
                result.stderr,
                fs::read(fixture.join("expected.stderr")).unwrap()
            );
        }
    }
    fs::remove_dir_all(directory).unwrap();
}

// Count the actual runtime's suffix moves, not a source spelling or wall-clock
// ratio. A deliberate old front drain proves the counter can see quadratic work.
const MOVEMENT: &str = r#"
(take core:list map fold)
(extern "sl_test_list_reset" (reset) -> unit)
(extern "sl_test_list_shifts" (shifts) -> i64)
(extern "sl_test_list_removals" (removals) -> i64)
(fn numbers ((size i64)) -> (List i64)
  (if (= size 0)
    (list)
    (do
      (let mut input (list 0))
      (let mut index 1)
      (while (< index size)
        (push &mut input index)
        (set index (+ index 1)))
      input)))
(fn same ((value i64)) -> i64 value)
(fn plus ((total i64) (value i64)) -> i64 (+ total value))
(fn valid ((size i64)) -> bool
  (and (= (shifts) 0) (<= (removals) (* size 2))))
(fn check ((size i64)) -> bool
  (let input (numbers size))
  (reset)
  (let output (map input same))
  (let mapped (and (valid size) (= (len &output) size)))
  (let more (numbers size))
  (reset)
  (let sum (fold more 0 plus))
  (and mapped (valid size) (= sum (/ (* size (- size 1)) 2))))
(fn negative-control () -> bool
  (let mut input (numbers 64))
  (reset)
  (while (> (len &input) 0) (let discarded (remove &mut input 0)))
  (and (= (shifts) 2016) (= (removals) 64)))
(fn main () -> i32
  (if (and (negative-control) (check 0) (check 1) (check 2) (check 3)
      (check 64) (check 257) (check 1024)) 0 1))
"#;

#[test]
fn consuming_lists_shift_no_suffix_and_do_linear_removals() {
    let directory = directory();
    let input = directory.join("main.slp");
    fs::write(&input, MOVEMENT).unwrap();
    let source = std::str::from_utf8(RUNTIME_CORE.1).unwrap();
    let signature = "uint64_t sl_rt_list_remove(SlList *list, uint64_t index) {";
    assert_eq!(source.matches(signature).count(), 1);
    let instrumented = source.replacen(
        signature,
        &format!(
            r#"
static uint64_t test_list_shifts;
static uint64_t test_list_removals;
void sl_test_list_reset(void) {{ test_list_shifts = 0; test_list_removals = 0; }}
int64_t sl_test_list_shifts(void) {{ return (int64_t)test_list_shifts; }}
int64_t sl_test_list_removals(void) {{ return (int64_t)test_list_removals; }}
{signature}
    test_list_removals += 1;
    if (index < list->len) {{ test_list_shifts += list->len - index - 1; }}
"#
        ),
        1,
    );
    let core = directory.join("core.c");
    let hosted = directory.join("hosted.c");
    fs::write(&core, instrumented).unwrap();
    fs::write(&hosted, RUNTIME_HOSTED.1).unwrap();
    for optimize in [false, true] {
        let output = directory.join(format!("main-{optimize}"));
        let mut settings = request(input.clone(), output.clone(), optimize);
        settings.toolchain_dependencies = vec!["core".into()];
        settings.runtimes = vec![core.clone(), hosted.clone()];
        compile(&settings).unwrap();
        let result = run(&output);
        assert_eq!(
            result.status.code(),
            Some(0),
            "optimize={optimize}: {result:?}"
        );
        assert!(
            result.stdout.is_empty() && result.stderr.is_empty(),
            "{result:?}"
        );
    }
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn consuming_list_fixtures_encode_for_both_targets() {
    let directory = directory();
    for target in ["x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu"] {
        for optimize in [false, true] {
            let output = directory.join(format!("{target}-{optimize}.o"));
            let mut settings = request(
                root().join("tests/projects/pass/linear-list/src/main.slp"),
                output.clone(),
                optimize,
            );
            settings.emit = EmitKind::Object;
            settings.options.target = target.into();
            compile(&settings).unwrap();
            assert!(fs::metadata(output).unwrap().len() > 0);
        }
    }
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn consuming_list_sources_are_canonical() {
    for path in [
        "std/core/list.slp",
        "tests/projects/pass/linear-list/src/main.slp",
        "tests/projects/runtime-fail/linear-list-callback/src/main.slp",
    ] {
        let path = root().join(path);
        let source = fs::read_to_string(&path).unwrap();
        let formatted = slopic_core::syntax::format_source(
            "list.slp",
            &source,
            &slopic_core::syntax::FormatOptions::default(),
        )
        .unwrap();
        if std::env::var_os("SLOPIUM_FORMAT_LINEAR_LIST_FIXTURES").is_some() {
            fs::write(&path, formatted).unwrap();
        } else {
            assert_eq!(source, formatted, "{}", path.display());
        }
    }
}
