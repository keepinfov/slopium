use serde_json::{json, Value};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

struct Fixture(PathBuf);
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
struct Server(Child);
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn stdio_unsaved_alias_preserves_client_uri_imports_and_navigation() {
    let root = std::env::temp_dir().join(format!(
        "slopium-alias-stdio-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&root).unwrap();
    let fixture = Fixture(root.canonicalize().unwrap());
    let project = fixture.0.join("project");
    std::fs::create_dir_all(project.join("src")).unwrap();
    std::fs::write(project.join("Slopium.toml"), "[package]\nname='alias-protocol'\nversion='0.1.0'\nsource='src'\nentry='src/main.slp'\n[dependencies]\nstd={toolchain=true}\n").unwrap();
    let main = "(fn main () -> i32 0)";
    std::fs::write(project.join("src/main.slp"), main).unwrap();
    let alias = fixture.0.join("alias path %λ");
    std::os::unix::fs::symlink(&project, &alias).unwrap();
    // Deliberately retain lower-case escapes chosen by the client.
    let prefix = fixture
        .0
        .display()
        .to_string()
        .replace('%', "%25")
        .replace(' ', "%20");
    let uri = format!("file://{prefix}/alias%20path%20%25%ce%bb/src/new/helper.slp");
    let valid = "(take std:io println)\n(fn show () -> unit (let value 42) (println &(format \"{}\" value)))";
    let invalid = "(take std:io println)\n(fn show () -> unit (println &\"ok\") (missing))";
    let mut server = Server(
        Command::new(env!("CARGO_BIN_EXE_slopium-lsp"))
            .env("SLOPIUM_HOME", fixture.0.join("store"))
            .env_remove("SLOPIUM_TARGET")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let mut output = server.0.stdout.take().unwrap();
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        output.read_to_end(&mut bytes).unwrap();
        bytes
    });
    let mut messages = vec![
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"processId":null,"rootUri":null,"capabilities":{}}}),
        json!({"jsonrpc":"2.0","method":"initialized","params":{}}),
        json!({"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":uri,"languageId":"slopium","version":1,"text":valid}}}),
    ];
    for (id, line, character) in [
        (2, 1, valid.lines().nth(1).unwrap().rfind("value").unwrap()),
        (
            3,
            1,
            valid.lines().nth(1).unwrap().rfind("println").unwrap(),
        ),
        (4, 0, 7),
    ] {
        messages.push(json!({"jsonrpc":"2.0","id":id,"method":"textDocument/definition","params":{"textDocument":{"uri":uri},"position":{"line":line,"character":character}}}));
    }
    for (version, text) in [(2, invalid), (3, valid)] {
        messages.push(json!({"jsonrpc":"2.0","method":"textDocument/didChange","params":{"textDocument":{"uri":uri,"version":version},"contentChanges":[{"text":text}]}}));
    }
    messages.push(json!({"jsonrpc":"2.0","id":5,"method":"shutdown","params":null}));
    messages.push(json!({"jsonrpc":"2.0","method":"exit","params":null}));
    let mut input = server.0.stdin.take().unwrap();
    for message in messages {
        let body = serde_json::to_vec(&message).unwrap();
        write!(input, "Content-Length: {}\r\n\r\n", body.len()).unwrap();
        input.write_all(&body).unwrap();
    }
    drop(input);
    let deadline = Instant::now() + Duration::from_secs(90);
    loop {
        if let Some(status) = server.0.try_wait().unwrap() {
            assert!(status.success(), "LSP did not exit successfully");
            break;
        }
        assert!(Instant::now() < deadline, "alias protocol test timed out");
        std::thread::sleep(Duration::from_millis(10));
    }
    let bytes = reader.join().unwrap();
    let mut rest = bytes.as_slice();
    let mut replies = std::collections::HashMap::<u64, Value>::new();
    let mut diagnostics = std::collections::HashMap::<i64, Value>::new();
    while !rest.is_empty() {
        let end = rest
            .windows(4)
            .position(|part| part == b"\r\n\r\n")
            .unwrap();
        let header = std::str::from_utf8(&rest[..end]).unwrap();
        let size: usize = header
            .strip_prefix("Content-Length: ")
            .unwrap()
            .parse()
            .unwrap();
        let message: Value = serde_json::from_slice(&rest[end + 4..end + 4 + size]).unwrap();
        if let Some(id) = message["id"].as_u64() {
            assert!(
                message.get("error").is_none(),
                "request {id} failed: {message}"
            );
            replies.insert(id, message);
        } else if message["method"] == "textDocument/publishDiagnostics" {
            assert_eq!(message["params"]["uri"], uri);
            let version = message["params"]["version"].as_i64().unwrap();
            diagnostics.insert(version, message["params"]["diagnostics"].clone());
        }
        rest = &rest[end + 4 + size..];
    }
    assert_eq!(diagnostics[&1], json!([]));
    assert_eq!(diagnostics[&3], json!([]));
    let invalid_diagnostics = diagnostics[&2].as_array().unwrap();
    assert_eq!(invalid_diagnostics.len(), 1, "{invalid_diagnostics:?}");
    assert_eq!(invalid_diagnostics[0]["code"], "SL0200");
    assert!(invalid_diagnostics[0]["message"]
        .as_str()
        .unwrap()
        .contains("`missing`"));
    assert_eq!(replies[&2]["result"]["uri"], uri);
    assert!(replies[&3]["result"]["uri"]
        .as_str()
        .unwrap()
        .ends_with("/src/io.slp"));
    assert_eq!(
        replies[&4]["result"]["range"]["start"],
        json!({"line":0,"character":0})
    );
    assert!(replies[&4]["result"]["uri"]
        .as_str()
        .unwrap()
        .ends_with("/src/io.slp"));
    assert!(!project.join("src/new").exists());
    assert!(!project.join("Slopium.lock").exists());
    assert_eq!(
        std::fs::read_to_string(project.join("src/main.slp")).unwrap(),
        main
    );
}
