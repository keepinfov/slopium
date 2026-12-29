use super::*;

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "slopium-editor-context-{}-{id}",
            std::process::id()
        ));
        fs::create_dir_all(&root).unwrap();
        Self(root)
    }
    fn put(&self, path: &str, text: &str) -> PathBuf {
        let path = self.0.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        path.canonicalize().unwrap()
    }
    fn project(&self, extra: &str) {
        self.put("Slopium.toml", &format!("[package]\nname='editor-context'\nversion='0.1.0'\nsource='src'\nentry='src/main.slp'\n[dependencies]\nstd={{toolchain=true}}\n{extra}"));
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}
static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
fn published(server: &Server, uri: &str) -> Vec<Value> {
    let (sender, receiver) = crossbeam_channel::unbounded();
    server.publish(&sender, uri).unwrap();
    let Message::Notification(message) = receiver.recv().unwrap() else {
        panic!("expected diagnostics");
    };
    message.params["diagnostics"].as_array().unwrap().clone()
}

#[test]
fn standalone_module_does_not_require_an_executable_entry() {
    let fixture = Fixture::new();
    let text = "(fn answer () -> i64 42)";
    let path = fixture.put("module.slp", text);
    let uri = path_file_uri(&path);
    let mut server = Server::default();
    server.update(uri.clone(), 1, text.into());
    assert!(!document_requires_entry_point(&uri));
    assert!(published(&server, &uri).is_empty());
}

#[test]
fn standalone_file_gets_bundled_std_and_local_navigation() {
    let fixture = Fixture::new();
    let text="(take std:io println)\n(fn show () -> unit (let value 42) (println &(format \"{}\" value)))";
    let path = fixture.put("show.slp", text);
    let uri = path_file_uri(&path);
    let mut server = Server::default();
    server.update(uri.clone(), 1, text.into());
    assert!(published(&server, &uri).is_empty());
    let definition=server.definition(&json!({"textDocument":{"uri":uri},"position":offset_position(text,text.rfind("value").unwrap())})).unwrap();
    assert_eq!(definition["uri"], uri);
}

#[test]
fn bundled_definition_is_readable_and_has_real_ranges() {
    let fixture = Fixture::new();
    fixture.project("");
    let text = "(take std:io println)\n(fn main () -> i32 (println &\"ok\") 0)";
    let path = fixture.put("src/main.slp", text);
    let uri = path_file_uri(&path);
    let mut server = Server::default();
    server.update(uri.clone(), 1, text.into());
    assert!(published(&server, &uri).is_empty());
    let definition=server.definition(&json!({"textDocument":{"uri":uri},"position":offset_position(text,text.rfind("println").unwrap())})).unwrap();
    let target = file_uri_path(definition["uri"].as_str().unwrap()).unwrap();
    let source =
        fs::read_to_string(&target).expect("std definition must be an actual readable file");
    assert!(source.contains("fn println"));
    assert!(definition["range"]["start"]["line"].as_u64().unwrap() > 0);
    assert_ne!(definition["range"]["start"], definition["range"]["end"]);
}

#[test]
fn nested_bundled_definition_uses_a_readable_source_directory() {
    let fixture = Fixture::new();
    fixture.project("");
    let text = "(take std:io:wait readable)\n(fn main () -> i32 0)";
    let path = fixture.put("src/main.slp", text);
    let uri = path_file_uri(&path);
    let mut server = Server::default();
    server.update(uri.clone(), 1, text.into());
    assert!(published(&server, &uri).is_empty());
    let definition = server
        .definition(&json!({
            "textDocument": {"uri": uri},
            "position": offset_position(text, text.find("readable").unwrap()),
        }))
        .unwrap();
    let target = file_uri_path(definition["uri"].as_str().unwrap()).unwrap();
    assert!(target.ends_with("src/io/wait.slp"));
    assert_eq!(
        fs::read_to_string(&target).unwrap(),
        include_str!("../../../std/std/io/wait.slp")
    );
    assert!(definition["range"]["start"]["line"].as_u64().unwrap() > 0);
    assert_ne!(definition["range"]["start"], definition["range"]["end"]);
}

#[test]
fn dependency_context_failure_is_reported_instead_of_unknown_std() {
    let fixture = Fixture::new();
    fixture.project("missing={path='does-not-exist'}\n");
    let text = "(take std:io println)\n(fn main () -> i32 (println &\"ok\") 0)";
    let path = fixture.put("src/main.slp", text);
    let uri = path_file_uri(&path);
    let mut server = Server::default();
    server.update(uri.clone(), 1, text.into());
    let diagnostics = published(&server, &uri);
    assert!(!diagnostics.is_empty());
    assert!(diagnostics
        .iter()
        .all(|d| !d["message"].as_str().unwrap().contains("unknown function")));
    assert!(diagnostics
        .iter()
        .any(|d| d["message"].as_str().unwrap().contains("does-not-exist")));
}

#[test]
fn a_new_unsaved_project_module_keeps_package_imports() {
    let fixture = Fixture::new();
    fixture.project("");
    fixture.put("src/main.slp", "(fn main () -> i32 0)");
    let uri = path_file_uri(&fixture.0.join("src/unsaved.slp"));
    let text = "(take std:io println) (fn show () -> unit (println &\"ok\"))";
    let mut server = Server::default();
    server.update(uri.clone(), 1, text.into());
    assert!(published(&server, &uri).is_empty());
    assert!(!fixture.0.join("src/unsaved.slp").exists());
}

#[test]
fn a_real_project_entry_still_reports_missing_main() {
    let fixture = Fixture::new();
    fixture.project("");
    let text = "(fn answer () -> i64 42)";
    let path = fixture.put("src/main.slp", text);
    let uri = path_file_uri(&path);
    let mut server = Server::default();
    server.update(uri.clone(), 1, text.into());
    assert!(published(&server, &uri)
        .iter()
        .any(|d| d["code"] == "SL0401"));
}

#[test]
fn unreadable_source_bytes_do_not_become_an_empty_module() {
    let fixture = Fixture::new();
    fixture.project("");
    let text = "(fn main () -> i32 0)";
    let path = fixture.put("src/main.slp", text);
    let uri = path_file_uri(&path);
    fs::write(fixture.0.join("src/invalid.slp"), [0xff]).unwrap();
    let mut server = Server::default();
    server.update(uri.clone(), 1, text.into());
    let diagnostics = published(&server, &uri);
    assert!(diagnostics.iter().any(
        |d| d["source"] == "slopium" && d["message"].as_str().unwrap().contains("cannot read")
    ));
}

#[test]
fn target_selected_modules_use_their_manifest_names() {
    let fixture = Fixture::new();
    fixture.project("");
    let manifest = fixture.0.join("Slopium.toml");
    let text=fs::read_to_string(&manifest).unwrap()+"\n[build]\ntarget='x86_64-unknown-linux-gnu'\n[target.x86_64-unknown-linux-gnu.modules]\nplatform='src/linux.slp'\n[target.aarch64-unknown-linux-gnu.modules]\nplatform='src/arm.slp'\n";
    fs::write(manifest, text).unwrap();
    fixture.put("src/linux.slp", "(export answer) (fn answer () -> i64 42)");
    fixture.put("src/arm.slp", "(export answer) (fn answer () -> bool true)");
    let text = "(take platform answer) (fn main () -> i32 (as i32 (answer)))";
    let path = fixture.put("src/main.slp", text);
    let uri = path_file_uri(&path);
    let mut server = Server::default();
    server.update(uri.clone(), 1, text.into());
    assert!(published(&server, &uri).is_empty());
    let definition=server.definition(&json!({"textDocument":{"uri":uri},"position":offset_position(text,text.rfind("answer").unwrap())})).unwrap();
    assert!(definition["uri"].as_str().unwrap().ends_with("linux.slp"));
}

#[test]
fn two_standalone_files_retain_their_own_std_contexts() {
    let fixture = Fixture::new();
    let text = "(take std:io println) (fn show () -> unit (println &\"ok\"))";
    let first = path_file_uri(&fixture.put("first.slp", text));
    let second = path_file_uri(&fixture.put("second.slp", text));
    let mut server = Server::default();
    server.update(first.clone(), 1, text.into());
    server.update(second.clone(), 1, text.into());
    for uri in [&first, &second] {
        assert!(published(&server, uri).is_empty());
        let definition=server.definition(&json!({"textDocument":{"uri":uri},"position":offset_position(text,text.rfind("println").unwrap())})).unwrap();
        assert!(definition["uri"].as_str().is_some());
    }
}

#[test]
fn one_broken_project_does_not_replace_another_files_context() {
    let healthy = Fixture::new();
    let bad = Fixture::new();
    bad.project("missing={path='does-not-exist'}");
    let good_text = "(take std:io println) (fn show () -> unit (println &\"ok\"))";
    let good_uri = path_file_uri(&healthy.put("show.slp", good_text));
    let bad_text = "(fn main () -> i32 0)";
    let bad_uri = path_file_uri(&bad.put("src/main.slp", bad_text));
    let mut server = Server::default();
    server.update(good_uri.clone(), 1, good_text.into());
    server.update(bad_uri.clone(), 1, bad_text.into());
    assert!(published(&server, &good_uri).is_empty());
    assert!(published(&server, &bad_uri)
        .iter()
        .any(|d| d["source"] == "slopium"));
}

#[test]
fn opening_a_cached_core_source_does_not_require_main() {
    let fixture = Fixture::new();
    fixture.project("");
    let text = "(take std:fmt render) (fn main () -> i32 (render &42) 0)";
    let path = fixture.put("src/main.slp", text);
    let uri = path_file_uri(&path);
    let mut server = Server::default();
    server.update(uri.clone(), 1, text.into());
    let definition=server.definition(&json!({"textDocument":{"uri":uri},"position":offset_position(text,text.rfind("render").unwrap())})).unwrap();
    let target = file_uri_path(definition["uri"].as_str().unwrap()).unwrap();
    let source = fs::read_to_string(&target).unwrap();
    let target_uri = path_file_uri(&target);
    let mut library = Server::default();
    library.update(target_uri.clone(), 1, source);
    let diagnostics = published(&library, &target_uri);
    assert!(
        diagnostics.is_empty(),
        "cached library diagnostics: {:?}",
        diagnostics
            .iter()
            .map(|diagnostic| (
                diagnostic.get("code"),
                diagnostic["message"].as_str().unwrap().lines().next()
            ))
            .collect::<Vec<_>>()
    );
}

#[test]
fn closing_one_standalone_file_retires_only_its_context() {
    let fixture = Fixture::new();
    let text = "(take std:io println) (fn show () -> unit (println &\"ok\"))";
    let first = path_file_uri(&fixture.put("first.slp", text));
    let second = path_file_uri(&fixture.put("second.slp", text));
    let mut server = Server::default();
    server.update(first.clone(), 1, text.into());
    server.update(second.clone(), 1, text.into());
    let (sender, _receiver) = crossbeam_channel::unbounded();
    server
        .handle_notification(
            &sender,
            Notification::new(
                "textDocument/didClose".into(),
                json!({"textDocument":{"uri":first}}),
            ),
        )
        .unwrap();
    assert!(published(&server, &second).is_empty());
    assert!(!server.document_contexts.contains_key(&first));
    assert_eq!(server.contexts.len(), 1);
}

#[test]
fn clone_alias_methods_keep_canonical_readable_definitions() {
    let fixture = Fixture::new();
    fixture.project("");
    let text = r#"
(take std:clone (Clone :as Duplicable))
(fn copied ((T : Duplicable)) ((value &T)) -> T
  (Duplicable:clone value))
(fn main () -> i32
  (let value "ready")
  (let other (copied &value))
  (let method Duplicable:clone : (Fn ((& String)) String))
  (let third (method &other))
  0)
"#;
    let path = fixture.put("src/main.slp", text);
    let uri = path_file_uri(&path);
    let mut server = Server::default();
    assert!(server.update(uri.clone(), 1, text.into()));
    assert!(published(&server, &uri).is_empty());
    for offset in [
        text.find("Duplicable:clone").unwrap(),
        text.rfind("Duplicable:clone").unwrap(),
    ] {
        let definition = server
            .definition(&json!({"textDocument":{"uri":uri},
            "position":offset_position(text,offset+"Duplicable:".len())}))
            .unwrap();
        let target = file_uri_path(definition["uri"].as_str().unwrap()).unwrap();
        assert_eq!(target.file_name().unwrap(), "clone.slp");
        let source = fs::read_to_string(&target).expect("canonical Clone source is readable");
        assert!(source.contains("(trait Clone"));
        let range = &definition["range"];
        let line = range["start"]["line"].as_u64().unwrap() as usize;
        let start = range["start"]["character"].as_u64().unwrap() as usize;
        let end = range["end"]["character"].as_u64().unwrap() as usize;
        assert_eq!(range["start"]["line"], range["end"]["line"]);
        assert_eq!(
            source
                .lines()
                .nth(line)
                .unwrap()
                .chars()
                .skip(start)
                .take(end - start)
                .collect::<String>(),
            "clone"
        );
    }
    let completion = server
        .completion(&json!({"textDocument":{"uri":uri},
        "position":offset_position(text,text.rfind("0)").unwrap())}))
        .unwrap();
    let items = completion["items"].as_array().unwrap();
    assert!(items.iter().any(|item| item["label"] == "Duplicable"));
    assert!(!items.iter().any(|item| item["label"] == "copy-value"));
    assert!(!KEYWORDS.contains(&"Clone"));
}
