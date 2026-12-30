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
fn stdio_module_definitions_follow_dependency_and_target_source_identity() {
    let root = std::env::temp_dir().join(format!(
        "slopium-module-stdio-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&root).unwrap();
    let fixture = Fixture(root);
    let project = fixture.0.join("project");
    let dependency = fixture.0.join("httplop");
    std::fs::create_dir_all(project.join("src/arch")).unwrap();
    std::fs::create_dir_all(dependency.join("src")).unwrap();
    std::fs::write(project.join("Slopium.toml"), "[package]\nname = \"navigation\"\nversion = \"0.1.0\"\nsource = \"src\"\nentry = \"src/main.slp\"\n[dependencies]\nhttplop = { path = \"../httplop\" }\n[build]\ntarget = \"x86_64-unknown-linux-gnu\"\n[target.x86_64-unknown-linux-gnu]\nmodules = { arch = \"src/arch/x86.slp\" }\n[target.aarch64-unknown-linux-gnu]\nmodules = { arch = \"src/arch/arm.slp\" }\n").unwrap();
    std::fs::write(dependency.join("Slopium.toml"), "[package]\nname = \"httplop\"\nversion = \"0.1.0\"\nsource = \"src\"\nentry = \"src/lib.slp\"\n").unwrap();
    std::fs::write(
        dependency.join("src/lib.slp"),
        "(export value)\n(fn value () -> i64 1)\n",
    )
    .unwrap();
    for name in ["x86", "arm"] {
        std::fs::write(
            project.join(format!("src/arch/{name}.slp")),
            "(export target)\n(fn target () -> i64 1)\n",
        )
        .unwrap();
    }
    let initial = "(take httplop:lib value)\n(take arch target)\n(fn main () -> i32 0)\n";
    std::fs::write(project.join("src/main.slp"), initial).unwrap();
    let uri = |path: PathBuf| format!("file://{}", path.display());
    let main_uri = uri(project.join("src/main.slp"));
    let dependency_uri = uri(dependency.join("src/lib.slp"));
    let target_uri = uri(project.join("src/arch/x86.slp"));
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
    // Drain concurrently: diagnostics must not fill a pipe while the parent
    // waits for shutdown, including when a negative case produces errors.
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        output.read_to_end(&mut bytes).unwrap();
        bytes
    });
    let mut messages = vec![
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"processId":null,"rootUri":null,"capabilities":{}}}),
        json!({"jsonrpc":"2.0","method":"initialized","params":{}}),
        json!({"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":main_uri,"languageId":"slopium","version":1,"text":initial}}}),
    ];
    for (id, line, character) in [(2, 0, 6), (3, 0, 13), (4, 0, 16), (5, 1, 6), (6, 0, 18)] {
        messages.push(json!({"jsonrpc":"2.0","id":id,"method":"textDocument/definition","params":{"textDocument":{"uri":main_uri},"position":{"line":line,"character":character}}}));
    }
    for (version, text, id) in [
        (2, "(take arch:arm target)\n(fn main () -> i32 0)", 7),
        (3, "(take httplop:lib ", 8),
    ] {
        messages.push(json!({"jsonrpc":"2.0","method":"textDocument/didChange","params":{"textDocument":{"uri":main_uri,"version":version},"contentChanges":[{"text":text}]}}));
        messages.push(json!({"jsonrpc":"2.0","id":id,"method":"textDocument/definition","params":{"textDocument":{"uri":main_uri},"position":{"line":0,"character":6}}}));
    }
    messages.push(json!({"jsonrpc":"2.0","id":9,"method":"shutdown","params":null}));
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
        assert!(Instant::now() < deadline, "module protocol test timed out");
        std::thread::sleep(Duration::from_millis(10));
    }
    let bytes = reader.join().unwrap();
    let mut rest = bytes.as_slice();
    let mut replies = std::collections::HashMap::<u64, Value>::new();
    let mut saw_clean_initial = false;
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
            assert!(message.get("error").is_none(), "request {id} failed");
            replies.insert(id, message);
        } else if message["method"] == "textDocument/publishDiagnostics"
            && message["params"]["uri"] == main_uri
            && message["params"]["version"] == 1
        {
            assert_eq!(message["params"]["diagnostics"], json!([]));
            saw_clean_initial = true;
        }
        rest = &rest[end + 4 + size..];
    }
    assert!(
        saw_clean_initial,
        "dependency fixture must start without errors"
    );
    for id in [2, 3, 4, 8] {
        assert_eq!(replies[&id]["result"]["uri"], dependency_uri);
        assert_eq!(
            replies[&id]["result"]["range"],
            json!({"start":{"line":0,"character":0},"end":{"line":0,"character":0}})
        );
    }
    assert_eq!(replies[&5]["result"]["uri"], target_uri);
    assert_eq!(replies[&6]["result"]["uri"], dependency_uri);
    assert_eq!(replies[&6]["result"]["range"]["start"]["line"], 1);
    assert_eq!(replies[&7]["result"], Value::Null);
    assert!(
        !project.join("Slopium.lock").exists(),
        "navigation must not write a lock"
    );
}
