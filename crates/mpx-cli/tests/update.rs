//! Replaces a copy of the real program through its web page.

use mpx_server::{SourceKind, Storage};
use std::fs;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const PASSWORD: &str = "correct password";
const LIMIT: Duration = Duration::from_secs(60);

/// A program that stops when this value is dropped, also if it started a new version.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        if cfg!(windows) {
            let _ = Command::new("taskkill")
                .args(["/T", "/F", "/PID", &self.0.id().to_string()])
                .output();
        }
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Makes a directory with a copy of the program and its settings.
fn install(name: &str) -> PathBuf {
    let directory = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = fs::remove_dir_all(&directory);
    fs::create_dir_all(&directory).unwrap();
    let program = directory.join(format!("desvio75{}", std::env::consts::EXE_SUFFIX));
    fs::copy(env!("CARGO_BIN_EXE_desvio75"), &program).unwrap();
    let mut storage = Storage::open(directory.join("desvio75-settings.json")).unwrap();
    storage.contents.settings.source = SourceKind::Simulator;
    storage.contents.remote.set_password(PASSWORD).unwrap();
    storage.save().unwrap();
    storage.close().unwrap();
    program
}

/// Status and text of the answer. `None` without a connection.
fn request(port: u16, line: &str, headers: &str, body: &[u8]) -> Option<(u16, String)> {
    let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).ok()?;
    stream.set_read_timeout(Some(LIMIT)).unwrap();
    let length = body.len();
    let head = format!(
        "{line} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{headers}Content-Length: {length}\r\n\
         Connection: close\r\n\r\n"
    );
    stream.write_all(head.as_bytes()).ok()?;
    stream.write_all(body).ok()?;
    let mut answer = String::new();
    stream.read_to_string(&mut answer).ok()?;
    let (head, text) = answer.split_once("\r\n\r\n")?;
    let status = head.split(' ').nth(1)?.parse().ok()?;
    Some((status, text.to_owned()))
}

/// Waits for a program with a different number.
fn wait_for_instance(port: u16, old: &str) -> String {
    let start = Instant::now();
    while start.elapsed() < LIMIT {
        if let Some((200, instance)) = request(port, "GET /instance", "", b"")
            && instance != old
        {
            return instance;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("the program did not start");
}

fn permit(port: u16, password: &str) -> (u16, String) {
    let body = serde_json::json!({ "password": password }).to_string();
    request(port, "POST /update/permit", "", body.as_bytes()).unwrap()
}

fn upload(port: u16, token: &str, file: &[u8]) -> (u16, String) {
    let headers = format!("Authorization: Bearer {token}\r\n");
    request(port, "PUT /update", &headers, file).unwrap()
}

#[test]
fn web_page_replaces_the_program() {
    let program = install("update");
    let old = program.with_file_name(format!("desvio75-old{}", std::env::consts::EXE_SUFFIX));
    // The port is free after this statement.
    let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .and_then(|listener| listener.local_addr())
        .unwrap()
        .port();
    let child = Command::new(&program)
        .args(["--port", &port.to_string()])
        .stdin(Stdio::null())
        .spawn()
        .unwrap();
    let _running = Running(child);
    let first = wait_for_instance(port, "");

    // The program is different, thus the test sees the replacement.
    let mut new = fs::read(&program).unwrap();
    new.push(0);
    let (status, _) = request(port, "PUT /update", "", b"").unwrap();
    assert_eq!(status, 401, "an update needs the password");

    let (status, token) = permit(port, PASSWORD);
    assert_eq!(status, 200);
    let (status, reason) = upload(port, &token, &[b'#'; 1000]);
    assert_eq!(status, 422);
    assert!(reason.contains("not a program file"), "{reason}");
    assert!(!old.exists());
    assert_eq!(wait_for_instance(port, ""), first);

    let (_, token) = permit(port, PASSWORD);
    let (status, version) = upload(port, &token, &new);
    assert_eq!(
        (status, version.as_str()),
        (200, mpx_server::version().as_str())
    );
    wait_for_instance(port, &first);
    assert_eq!(permit(port, "wrong password").0, 401);
    assert!(fs::read(&program).unwrap() == new);
    assert_eq!(fs::read(&old).unwrap().len(), new.len() - 1);
}

#[test]
fn old_version_comes_back_if_the_new_one_does_not_start() {
    let program = install("rollback");
    let old = program.with_file_name(format!("desvio75-old{}", std::env::consts::EXE_SUFFIX));
    let mut bytes = fs::read(&program).unwrap();
    bytes.push(0);
    fs::write(&old, &bytes).unwrap();
    fs::set_permissions(&old, fs::metadata(&program).unwrap().permissions()).unwrap();
    // The port is not free, thus the two versions cannot start.
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port().to_string();
    let output = Command::new(&program)
        .args(["--port", &port])
        .env("MPX_PREVIOUS", &old)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let errors = String::from_utf8(output.stderr).unwrap();
    assert_eq!(errors.matches("The old version starts again").count(), 1);
    assert_eq!(errors.matches(&format!("Error: port {port}")).count(), 1);
    assert!(!output.status.success());
    assert!(fs::read(&program).unwrap() == bytes);
}
