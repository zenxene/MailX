//! End-to-end process test for `mailx-engine`: real binary, real data dir,
//! real Unix socket, discovery file permissions and one-instance-per-dir rules.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn spawn_engine(data_dir: &Path) -> Child {
    Command::new(env!("CARGO_BIN_EXE_mailx-engine"))
        .arg("--data-dir")
        .arg(data_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn mailx-engine")
}

fn wait_for_discovery(data_dir: &Path, child: &mut Child) -> mailx_engine::discovery::Discovery {
    let path = mailx_engine::discovery::discovery_path(data_dir);
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if path.exists()
            && let Ok(discovery) = mailx_engine::discovery::read(&path)
        {
            return discovery;
        }
        if let Some(status) = child.try_wait().expect("poll engine") {
            panic!("engine exited early with {status}");
        }
        assert!(Instant::now() < deadline, "timed out waiting for {path:?}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn connect(endpoint: &str) -> BufReader<UnixStream> {
    let stream = UnixStream::connect(endpoint).expect("connect engine socket");
    stream
        .set_read_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    BufReader::new(stream)
}

fn read_line(reader: &mut BufReader<UnixStream>) -> String {
    let mut line = String::new();
    let n = reader.read_line(&mut line).expect("read response line");
    assert!(n > 0, "engine closed the connection");
    line
}

fn send(reader: &mut BufReader<UnixStream>, line: &str) {
    let stream = reader.get_mut();
    stream.write_all(line.as_bytes()).unwrap();
    stream.write_all(b"\n").unwrap();
    stream.flush().unwrap();
}

fn auth(endpoint: &str, token: &str) -> BufReader<UnixStream> {
    let mut reader = connect(endpoint);
    send(
        &mut reader,
        &format!(r#"{{"type":"auth","token":"{token}"}}"#),
    );
    let reply = read_line(&mut reader);
    let value: serde_json::Value = serde_json::from_str(&reply).unwrap();
    assert_eq!(value["type"], "auth_ok", "{reply}");
    reader
}

fn stop_engine(child: &mut Child, discovery: &mailx_engine::discovery::Discovery) {
    let mut reader = auth(&discovery.endpoint, &discovery.token);
    send(&mut reader, r#"{"id":99,"command":"engine_shutdown"}"#);
    let reply: serde_json::Value = serde_json::from_str(&read_line(&mut reader)).unwrap();
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["result"]["stopping"], true);
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            assert!(status.success(), "engine exit status: {status}");
            return;
        }
        assert!(
            Instant::now() < deadline,
            "engine did not stop after engine_shutdown"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn engine_serves_authenticated_rpc_and_owns_its_data_dir() {
    let dir = tempfile::tempdir().unwrap();
    let mut child = spawn_engine(dir.path());
    let discovery = wait_for_discovery(dir.path(), &mut child);
    assert_eq!(discovery.version, 1);
    assert_eq!(discovery.pid, child.id());

    let discovery_path = mailx_engine::discovery::discovery_path(dir.path());
    assert_eq!(
        fs::metadata(&discovery_path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(
        fs::metadata(&discovery.endpoint)
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );

    // Wrong token is rejected and the connection is closed.
    let mut bad = connect(&discovery.endpoint);
    send(&mut bad, r#"{"type":"auth","token":"not-the-token"}"#);
    let rejected: serde_json::Value = serde_json::from_str(&read_line(&mut bad)).unwrap();
    assert_eq!(rejected["type"], "auth_error");

    // Real shared domain RPC: accounts_list on an empty data dir returns [].
    let mut reader = auth(&discovery.endpoint, &discovery.token);
    send(
        &mut reader,
        r#"{"id":1,"command":"accounts_list","params":{}}"#,
    );
    let listed: serde_json::Value = serde_json::from_str(&read_line(&mut reader)).unwrap();
    assert_eq!(listed["id"], 1);
    assert_eq!(listed["ok"], true, "{listed}");
    assert_eq!(listed["result"], serde_json::json!([]));

    send(&mut reader, r#"{"id":2,"command":"engine_ping"}"#);
    let pong: serde_json::Value = serde_json::from_str(&read_line(&mut reader)).unwrap();
    assert_eq!(pong["result"]["engine"], "mailx-engine");

    // A second authenticated connection is counted as a live subscriber.
    let mut status_reader = auth(&discovery.endpoint, &discovery.token);
    send(&mut status_reader, r#"{"id":21,"command":"engine_status"}"#);
    let status: serde_json::Value = serde_json::from_str(&read_line(&mut status_reader)).unwrap();
    assert_eq!(status["result"]["engine"], "mailx-engine");
    assert!(status["result"]["subscribers"].as_u64().unwrap() >= 2, "{status}");

    send(
        &mut reader,
        r#"{"id":3,"command":"definitely_not_a_command"}"#,
    );
    let unknown: serde_json::Value = serde_json::from_str(&read_line(&mut reader)).unwrap();
    assert_eq!(unknown["ok"], false);
    assert_eq!(unknown["error"]["code"], "unsupported");

    // A second engine on the same data directory fails with an explicit error.
    let second = Command::new(env!("CARGO_BIN_EXE_mailx-engine"))
        .arg("--data-dir")
        .arg(dir.path())
        .stdin(Stdio::null())
        .output()
        .expect("run second engine");
    assert_eq!(second.status.code(), Some(3));
    let stderr = String::from_utf8_lossy(&second.stderr);
    assert!(stderr.contains("already in use"), "{stderr}");

    // Graceful stop removes both the socket and the discovery file.
    stop_engine(&mut child, &discovery);
    assert!(!Path::new(&discovery.endpoint).exists());
    assert!(!discovery_path.exists());

    // A fresh start on the same data directory works again.
    let mut child = spawn_engine(dir.path());
    let discovery = wait_for_discovery(dir.path(), &mut child);
    let mut reader = auth(&discovery.endpoint, &discovery.token);
    send(
        &mut reader,
        r#"{"id":4,"command":"accounts_list","params":{}}"#,
    );
    let listed: serde_json::Value = serde_json::from_str(&read_line(&mut reader)).unwrap();
    assert_eq!(listed["ok"], true);
    stop_engine(&mut child, &discovery);
}
