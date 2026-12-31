//! The Rust engine answers the API contract (`docs/api/openapi.json`) on its own socket, the same contract tests the Node
//! engine passes (`test/_lib/openapi.mjs`, run through `test/_lib/contract-cli.mjs`), and the same numbers as the Node engine
//! for the same files. The engine runs on a planted settings folder: no walk root, no facts file, so it ends no process and
//! removes no folder. Needs `node` on the path; the test says so and passes nothing when there is none.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn node() -> Option<String> {
    let ok = Command::new("node")
        .arg("--version")
        .stdout(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    ok.then(|| "node".to_string())
}

fn cli() -> PathBuf {
    repo().join("test/_lib/contract-cli.mjs")
}

fn start(dir: &Path, settings: &str) -> Child {
    std::fs::write(dir.join("settings.json"), settings).unwrap();
    Command::new(env!("CARGO_BIN_EXE_swarmjanitor-rs"))
        .args(["--dir", dir.to_str().unwrap(), "--turns", "40"])
        .stdout(Stdio::null())
        .spawn()
        .unwrap()
}

fn wait_for(path: &Path, shown: bool) -> bool {
    let until = Instant::now() + Duration::from_secs(20);
    while Instant::now() < until {
        if path.exists() == shown {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sj-contract-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn the_rust_engine_passes_the_contract_tests_and_gives_the_numbers_node_gives() {
    let Some(node) = node() else {
        eprintln!("no node on the path: the contract tests are not run");
        return;
    };
    let dir = folder("a");
    let plant = Command::new(&node)
        .args([cli().to_str().unwrap(), "plant", dir.to_str().unwrap()])
        .status()
        .unwrap();
    assert!(plant.success());
    let mut engine = start(&dir, "{\"engine\":\"rust\"}");
    let socket = dir.join("api.sock");
    assert!(
        wait_for(&socket, true),
        "the engine opened no socket in 20 seconds"
    );
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(
        std::fs::metadata(&socket).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let out = Command::new(&node)
        .args([
            cli().to_str().unwrap(),
            "check",
            socket.to_str().unwrap(),
            dir.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    let _ = engine.kill();
    let _ = engine.wait();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "contract faults or differences: {text} {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_socket_follows_the_engine_setting() {
    let dir = folder("b");
    let socket = dir.join("api.sock");
    let mut engine = start(&dir, "{\"engine\":\"node\"}");
    // While the setting names node the Rust engine opens no socket: the Node engine owns it.
    std::thread::sleep(Duration::from_millis(2500));
    assert!(!socket.exists(), "the socket opened under engine node");
    std::fs::write(dir.join("settings.json"), "{\"engine\":\"rust\"}").unwrap();
    assert!(
        wait_for(&socket, true),
        "the socket did not open after the switch to rust"
    );
    std::fs::write(dir.join("settings.json"), "{\"engine\":\"node\"}").unwrap();
    assert!(
        wait_for(&socket, false),
        "the socket stayed after the switch to node"
    );
    let _ = engine.kill();
    let _ = engine.wait();
    let _ = std::fs::remove_dir_all(&dir);
}
