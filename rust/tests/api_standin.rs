//! `api-standin` of the Rust build, started as a program with an empty environment and no node on the path: it serves
//! the examples of the contract on a socket, answers a bad `limit` with the error example, and ends with 0 on SIGTERM
//! after it removed its socket.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn get(sock: &std::path::Path, method: &str, target: &str) -> (u16, String) {
    let mut c = UnixStream::connect(sock).unwrap();
    c.write_all(format!("{method} {target} HTTP/1.1\r\nhost: x\r\n\r\n").as_bytes())
        .unwrap();
    let mut text = String::new();
    c.read_to_string(&mut text).unwrap();
    let status = text[9..12].parse().unwrap();
    (status, text.split("\r\n\r\n").nth(1).unwrap().to_string())
}

#[test]
fn the_standin_serves_the_contract_with_no_node_and_stops_on_a_signal() {
    let dir = std::env::temp_dir().join(format!("sj-standin-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let sock = dir.join("api.sock");
    let mut child = Command::new(env!("CARGO_BIN_EXE_swarmjanitor-rs"))
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", &dir)
        .arg("api-standin")
        .arg(&sock)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut first = [0u8; 12];
    child
        .stdout
        .as_mut()
        .unwrap()
        .read_exact(&mut first)
        .unwrap();
    assert_eq!(&first, b"serving the ");

    let spec = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../docs/api/openapi.json"
    ))
    .unwrap();
    let spec = swarmjanitor::json::parse(&spec).unwrap();
    let ex = |path: &str, status: &str, op: &str| {
        spec.get("paths")
            .and_then(|p| p.get(path))
            .and_then(|p| p.get(op))
            .and_then(|g| g.get("responses"))
            .and_then(|r| r.get(status))
            .and_then(|r| r.get("content"))
            .and_then(|c| c.get("application/json"))
            .and_then(|j| j.get("example"))
            .unwrap()
            .render()
    };
    let (status, body) = get(&sock, "GET", "/v1/state");
    assert_eq!((status, body), (200, ex("/v1/state", "200", "get")));
    let (status, body) = get(&sock, "GET", "/v1/state?limit=500");
    assert_eq!((status, body), (400, ex("/v1/state", "400", "get")));
    assert_eq!(get(&sock, "GET", "/v1/nothing").0, 404);
    assert_eq!(get(&sock, "POST", "/v1/state").0, 405);
    assert_eq!(get(&sock, "POST", "/v1/run").0, 202);
    assert_eq!(get(&sock, "GET", "/v1/run").0, 405);

    Command::new("kill")
        .args(["-TERM", &child.id().to_string()])
        .status()
        .unwrap();
    let start = Instant::now();
    let code = loop {
        if let Some(s) = child.try_wait().unwrap() {
            break s.code();
        }
        assert!(start.elapsed() < Duration::from_secs(10), "it did not stop");
        std::thread::sleep(Duration::from_millis(50));
    };
    assert_eq!(code, Some(0));
    assert!(!sock.exists());
    let _ = std::fs::remove_dir_all(&dir);
}
