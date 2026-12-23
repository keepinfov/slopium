use slopic_core::{
    compile, compile_to_assembly, CompileOptions, CompileRequest, EmitKind, STD_PACKAGE,
};
use std::fs;
use std::path::PathBuf;
use std::process::Command;

#[test]
fn conditional_borrowed_owners_run_in_both_profiles_and_encode_for_both_targets() {
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/projects/pass/conditional-temporaries");
    let directory = std::env::temp_dir().join(format!(
        "slopic-conditional-temporaries-{}",
        std::process::id()
    ));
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
        assert_eq!(
            result.status.code(),
            Some(0),
            "optimize={optimize}: {result:?}"
        );
        assert_eq!(result.stdout, expected, "optimize={optimize}");
        assert!(result.stderr.is_empty(), "{result:?}");
        // Link the assembly path separately with allocator accounting. Native
        // success alone would not reveal a missed drop on an abandoned call.
        let assembly = directory.join(format!("tracked-{optimize}.s"));
        request.emit = EmitKind::Assembly;
        request.output = Some(assembly.clone());
        compile(&request).unwrap();
        let tracker = directory.join("tracker.c");
        fs::write(&tracker, TRACKER).unwrap();
        let checked = directory.join(format!("tracked-{optimize}"));
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let linked = Command::new("cc")
            .args(["-Wl,--wrap=sl_rt_alloc", "-Wl,--wrap=sl_rt_free"])
            .arg(assembly)
            .arg(tracker)
            .arg(root.join("runtime/slop_rt_core.c"))
            .arg(root.join("runtime/slop_rt_hosted.c"))
            .arg("-o")
            .arg(&checked)
            .output()
            .unwrap();
        assert!(linked.status.success(), "{linked:?}");
        let result = Command::new(checked).output().unwrap();
        assert_eq!(
            result.status.code(),
            Some(0),
            "optimize={optimize}: {result:?}"
        );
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

// No imports or Display: the bug belongs to existing call/borrow lowering.
const DROP_ORDER: &str = r#"
(extern "sl_test_flag" (flag (marker i64) (value bool)) -> bool)
(extern "sl_test_pair" (pair (left &String) (right &String)) -> unit)
(fn choose ((first bool) (second bool)) -> unit
  (pair (if (flag 1 first) &"A" &"B") (if (flag 2 second) &"C" &"D")))
(fn main () -> i32
  (choose true true)
  (choose true false)
  (choose false true)
  (choose false false)
  0)
"#;

// The runtime hooks count every allocation, including nested aggregate owners.
// A real receiving call also reads the selected strings before cleanup; the
// drop wrapper makes reverse argument order observable without custom Drop.
const TRACKER: &str = r#"
#include <assert.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

typedef struct { uint64_t len, cap; char *ptr; } SlString;
static void *owners[4096];
static size_t live;
void *__real_sl_rt_alloc(uint64_t size);
void __real_sl_rt_free(void *memory);
#ifdef TRACE_DROPS
void __real_sl_rt_string_drop(SlString *string);
#endif

static void verify_empty(void) { assert(live == 0); }
void *__wrap_sl_rt_alloc(uint64_t size) {
    static bool registered;
    if (!registered) { assert(atexit(verify_empty) == 0); registered = true; }
    void *memory = __real_sl_rt_alloc(size);
    assert(memory != NULL);
    for (size_t i = 0; i < 4096; ++i) {
        if (owners[i] == NULL) { owners[i] = memory; ++live; return memory; }
    }
    abort();
}
void __wrap_sl_rt_free(void *memory) {
    if (memory == NULL) return;
    for (size_t i = 0; i < 4096; ++i) {
        if (owners[i] == memory) {
            owners[i] = NULL; --live; __real_sl_rt_free(memory); return;
        }
    }
    abort();
}
#ifdef TRACE_DROPS
void __wrap_sl_rt_string_drop(SlString *string) {
    assert(string != NULL && string->len == 1);
    putchar(string->ptr[0] + ('a' - 'A'));
    __real_sl_rt_string_drop(string);
}
bool sl_test_flag(int64_t marker, bool value) { putchar('0' + marker); return value; }
void sl_test_pair(const char *left, const char *right) {
    assert(left[0] != 0 && left[1] == 0 && right[0] != 0 && right[1] == 0);
    putchar(left[0]); putchar(right[0]);
}
void sl_test_sink(const char *text) {
    assert(text[0] != 0 && text[1] == 0);
}
#endif
"#;

// A break value can be borrowed inside a call the break abandons. That owner
// belongs to the call around the loop, not to the abandoned call.
const ESCAPE_ORDER: &str = r#"
(extern "sl_test_pair" (pair (left &String) (right &String)) -> unit)
(extern "sl_test_sink" (sink (text &String)) -> unit)
(fn choose_escape () -> unit
  (pair
    (if true &"A" &"B")
    (loop
      (sink
        (do
          (break (if true &"C" &"D"))
          &"unused"))))
  (pair
    (if true &"E" &"F")
    (loop
      (sink
        (do
          (sink
            (do
              (break (if true &"G" &"H"))
              &"unused"))
          &"unused2")))))
(fn main () -> i32
  (choose_escape)
  0)
"#;

// A reference alias carries the owners of the borrow expression that made it.
// Only those owners follow the break value to the surviving outer call; an
// unrelated argument of the abandoned call is still dropped on the exit.
const ALIAS_ESCAPE: &str = r#"
(extern "sl_test_pair" (pair (left &String) (right &String)) -> unit)
(extern "sl_test_sink" (sink (text &String)) -> unit)
(fn choose_alias ((flag bool)) -> unit
  (pair
    (if flag &"O" &"P")
    (loop
      (sink
        (do
          (let unrelated (if flag &"U" &"V"))
          (let alias (if flag &"A" &"B"))
          (break alias)
          &"unused")))))
(struct Packet ((text String)))
(fn choose_field ((flag bool)) -> unit
  (pair &"L"
    (loop
      (sink
        (do
          (let packet (if flag &(Packet :text "X") &(Packet :text "Y")))
          (match packet
            ((Packet :text text) (break text)))
          &"unused")))))
(fn main () -> i32
  (choose_alias true)
  (choose_alias false)
  (choose_field true)
  (choose_field false)
  0)
"#;

#[test]
fn selected_owners_drop_once_in_reverse_order_after_the_receiving_call() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let directory =
        std::env::temp_dir().join(format!("slopic-temporary-drops-{}", std::process::id()));
    fs::create_dir(&directory).unwrap();
    let tracker = directory.join("tracker.c");
    fs::write(&tracker, TRACKER).unwrap();
    for optimize in [false, true] {
        let assembly = compile_to_assembly(
            "drops.slp",
            DROP_ORDER,
            &CompileOptions {
                optimize,
                ..CompileOptions::default()
            },
        )
        .unwrap();
        let source = directory.join(format!("program-{optimize}.s"));
        let output = directory.join(format!("program-{optimize}"));
        fs::write(&source, assembly).unwrap();
        let linked = Command::new("cc")
            .args([
                "-DTRACE_DROPS",
                "-Wl,--wrap=sl_rt_alloc",
                "-Wl,--wrap=sl_rt_free",
                "-Wl,--wrap=sl_rt_string_drop",
            ])
            .arg(&source)
            .arg(&tracker)
            .arg(root.join("runtime/slop_rt_core.c"))
            .arg(root.join("runtime/slop_rt_hosted.c"))
            .arg("-o")
            .arg(&output)
            .output()
            .unwrap();
        assert!(linked.status.success(), "{linked:?}");
        let result = Command::new(output).output().unwrap();
        assert_eq!(
            result.status.code(),
            Some(0),
            "optimize={optimize}: {result:?}"
        );
        assert_eq!(
            result.stdout, b"12ACca12ADda12BCcb12BDdb",
            "optimize={optimize}"
        );
        assert!(result.stderr.is_empty(), "{result:?}");
    }
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn escaping_break_value_drops_once_after_the_surviving_call() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let directory =
        std::env::temp_dir().join(format!("slopic-escape-drops-{}", std::process::id()));
    fs::create_dir(&directory).unwrap();
    let tracker = directory.join("tracker.c");
    fs::write(&tracker, TRACKER).unwrap();
    for optimize in [false, true] {
        let assembly = compile_to_assembly(
            "escape.slp",
            ESCAPE_ORDER,
            &CompileOptions {
                optimize,
                ..CompileOptions::default()
            },
        )
        .unwrap();
        let source = directory.join(format!("escape-{optimize}.s"));
        let output = directory.join(format!("escape-{optimize}"));
        fs::write(&source, assembly).unwrap();
        let linked = Command::new("cc")
            .args([
                "-DTRACE_DROPS",
                "-Wl,--wrap=sl_rt_alloc",
                "-Wl,--wrap=sl_rt_free",
                "-Wl,--wrap=sl_rt_string_drop",
            ])
            .arg(&source)
            .arg(&tracker)
            .arg(root.join("runtime/slop_rt_core.c"))
            .arg(root.join("runtime/slop_rt_hosted.c"))
            .arg("-o")
            .arg(&output)
            .output()
            .unwrap();
        assert!(linked.status.success(), "{linked:?}");
        let result = Command::new(output).output().unwrap();
        assert_eq!(
            result.status.code(),
            Some(0),
            "optimize={optimize}: {result:?}"
        );
        assert_eq!(result.stdout, b"ACcaEGge", "optimize={optimize}");
        assert!(result.stderr.is_empty(), "{result:?}");
    }
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn reference_alias_break_promotes_only_its_owners() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let directory = std::env::temp_dir().join(format!("slopic-alias-drops-{}", std::process::id()));
    fs::create_dir(&directory).unwrap();
    let tracker = directory.join("tracker.c");
    fs::write(&tracker, TRACKER).unwrap();
    for optimize in [false, true] {
        let assembly = compile_to_assembly(
            "alias.slp",
            ALIAS_ESCAPE,
            &CompileOptions {
                optimize,
                ..CompileOptions::default()
            },
        )
        .unwrap();
        let source = directory.join(format!("alias-{optimize}.s"));
        let output = directory.join(format!("alias-{optimize}"));
        fs::write(&source, assembly).unwrap();
        let linked = Command::new("cc")
            .args([
                "-DTRACE_DROPS",
                "-Wl,--wrap=sl_rt_alloc",
                "-Wl,--wrap=sl_rt_free",
                "-Wl,--wrap=sl_rt_string_drop",
            ])
            .arg(&source)
            .arg(&tracker)
            .arg(root.join("runtime/slop_rt_core.c"))
            .arg(root.join("runtime/slop_rt_hosted.c"))
            .arg("-o")
            .arg(&output)
            .output()
            .unwrap();
        assert!(linked.status.success(), "{linked:?}");
        let result = Command::new(output).output().unwrap();
        assert_eq!(
            result.status.code(),
            Some(0),
            "optimize={optimize}: {result:?}"
        );
        assert_eq!(result.stdout, b"uOAaovPBbpLXxlLYyl", "optimize={optimize}");
        assert!(result.stderr.is_empty(), "{result:?}");
    }
    fs::remove_dir_all(directory).unwrap();
}

// Both candidate owners are live before selection. Only the chosen one may
// cross the abandoned call; a different path still ends at its original call.
const PATH_ESCAPE: &str = r#"
(extern "sl_test_pair" (pair (left &String) (right &String)) -> unit)
(extern "sl_test_sink" (sink (text &String)) -> unit)
(extern "sl_test_flag" (flag (marker i64) (value bool)) -> bool)
(fn choose ((condition bool)) -> unit
  (pair &"L"
    (loop
      (sink
        (do
          (let first &"A")
          (let second &"B")
          (break (if condition first second))
          &"unused")))))
(fn repeat () -> unit
  (let mut count 0)
  (pair &"M"
    (loop
      (do
        (sink
          (do
            (let alias &"C")
            (++ count)
            (when (= count 2) (break alias))
            alias))
        (when (flag 1 true) ())))))
(fn repeat_promotion () -> unit
  (let mut count 0)
  (pair &"Z"
    (loop
      (do
        (let alias
          (loop
            (sink
              (do
                (break &"D")
                &"unused"))))
        (++ count)
        (when (< count 3) (continue))
        (break alias)))))
(fn main () -> i32
  (choose true)
  (choose false)
  (repeat)
  (repeat_promotion)
  0)
"#;

#[test]
fn break_promotion_follows_runtime_selection_and_not_normal_call_paths() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let directory = std::env::temp_dir().join(format!("slopic-path-drops-{}", std::process::id()));
    fs::create_dir(&directory).unwrap();
    let tracker = directory.join("tracker.c");
    fs::write(&tracker, TRACKER).unwrap();
    for optimize in [false, true] {
        let options = CompileOptions {
            optimize,
            ..CompileOptions::default()
        };
        let source = directory.join(format!("path-{optimize}.s"));
        let output = directory.join(format!("path-{optimize}"));
        fs::write(
            &source,
            compile_to_assembly("paths.slp", PATH_ESCAPE, &options).unwrap(),
        )
        .unwrap();
        let linked = Command::new("cc")
            .args([
                "-DTRACE_DROPS",
                "-Wl,--wrap=sl_rt_alloc",
                "-Wl,--wrap=sl_rt_free",
                "-Wl,--wrap=sl_rt_string_drop",
            ])
            .arg(&source)
            .arg(&tracker)
            .arg(root.join("runtime/slop_rt_core.c"))
            .arg(root.join("runtime/slop_rt_hosted.c"))
            .arg("-o")
            .arg(&output)
            .output()
            .unwrap();
        assert!(linked.status.success(), "{linked:?}");
        let result = Command::new(output).output().unwrap();
        assert_eq!(
            result.status.code(),
            Some(0),
            "optimize={optimize}: {result:?}"
        );
        assert_eq!(
            result.stdout, b"bLAalaLBblc1MCcmddZDdz",
            "optimize={optimize}"
        );
        assert!(result.stderr.is_empty(), "{result:?}");
        for target in ["x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu"] {
            let options = CompileOptions {
                target: target.into(),
                optimize,
                ..CompileOptions::default()
            };
            assert!(
                !slopic_core::compile_to_object("paths.slp", PATH_ESCAPE, &options)
                    .unwrap()
                    .is_empty()
            );
        }
    }
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn conditional_temporary_fixture_is_canonical() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/projects/pass/conditional-temporaries/src/main.slp");
    let source = fs::read_to_string(&path).unwrap();
    let formatted = slopic_core::syntax::format_source(
        "conditional-temporaries.slp",
        &source,
        &slopic_core::syntax::FormatOptions::default(),
    )
    .unwrap();
    if std::env::var_os("SLOPIUM_FORMAT_CONDITIONAL_TEMPORARIES").is_some() {
        fs::write(path, formatted).unwrap();
    } else {
        assert_eq!(source, formatted);
    }
}
