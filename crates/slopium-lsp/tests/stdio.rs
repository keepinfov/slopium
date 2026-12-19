use serde_json::{json, Value};
use std::io::{Read, Write};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn stdio_shutdown_closes_io_threads() {
    let mut server = Server(
        Command::new(env!("CARGO_BIN_EXE_slopium-lsp"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let mut input = server.0.stdin.take().unwrap();
    // Pipeline the tiny exchange so even a broken writer cannot block the test
    // in a response read; the bounded process wait owns failure cleanup.
    for message in [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize",
            "params":{"processId":null,"rootUri":null,"capabilities":{}}}),
        json!({"jsonrpc":"2.0","method":"initialized","params":{}}),
        json!({"jsonrpc":"2.0","id":2,"method":"shutdown","params":null}),
        json!({"jsonrpc":"2.0","method":"exit","params":null}),
    ] {
        let body = serde_json::to_vec(&message).unwrap();
        write!(input, "Content-Length: {}\r\n\r\n", body.len()).unwrap();
        input.write_all(&body).unwrap();
    }
    drop(input);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(status) = server.0.try_wait().unwrap() {
            assert!(status.success(), "LSP exited with {status}");
            break;
        }
        assert!(
            Instant::now() < deadline,
            "LSP did not exit after shutdown/exit"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    let mut output = String::new();
    server
        .0
        .stdout
        .take()
        .unwrap()
        .read_to_string(&mut output)
        .unwrap();
    let mut rest = output.as_str();
    let mut replies = Vec::<Value>::new();
    while !rest.is_empty() {
        let (header, body) = rest.split_once("\r\n\r\n").unwrap();
        let size: usize = header
            .strip_prefix("Content-Length: ")
            .unwrap()
            .parse()
            .unwrap();
        let (message, remaining) = body.split_at(size);
        replies.push(serde_json::from_str(message).unwrap());
        rest = remaining;
    }
    assert_eq!(replies.len(), 2);
    assert_eq!(replies[0]["id"], 1);
    assert_eq!(replies[0]["result"]["serverInfo"]["name"], "slopium-lsp");
    assert_eq!(replies[1], json!({"jsonrpc":"2.0","id":2,"result":null}));
}
