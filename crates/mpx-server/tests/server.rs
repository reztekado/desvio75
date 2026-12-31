//! Tests the web server and the measurement thread with the simulated station.

use mpx_dsp::{Kernels, SimdLevel};
use mpx_server::Remote;
use mpx_server::{Server, Settings, SourceKind, Storage};
use mpx_sim::{FmConfig, FmGenerator, Preset};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, ServerName};
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use tokio::sync::oneshot;
use tungstenite::client::IntoClientRequest;
use tungstenite::{Message, WebSocket};

const LIMIT: Duration = Duration::from_secs(20);
const START: &str = r#"{"command": "start"}"#;

/// A server that stops when this value is dropped.
struct TestServer {
    url: String,
    /// Port with encrypted connections.
    remote_port: Option<u16>,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

fn settings_file(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}.json"))
}

impl TestServer {
    /// Each test has its own settings file.
    fn start(name: &str) -> Self {
        Self::start_with(name, |_| {})
    }

    fn start_with(name: &str, change: impl FnOnce(&mut Storage)) -> Self {
        let path = settings_file(name);
        let _ = std::fs::remove_file(&path);
        let mut storage = Storage::open(path).unwrap();
        storage.contents.settings = Settings {
            source: SourceKind::Simulator,
            frequency_mhz: 104.5,
            ..Default::default()
        };
        change(&mut storage);
        let server = Server::bind(0, &storage.contents.remote).unwrap();
        let url = server.url();
        let remote_port = server.remote().map(|(port, _)| port);
        let kernels = Kernels::for_level(SimdLevel::highest()).unwrap();
        let (stop, stopped) = oneshot::channel();
        let thread = thread::spawn(move || {
            let stopped = async { drop(stopped.await) };
            server.run(kernels, storage, stopped).unwrap();
        });
        Self {
            url,
            remote_port,
            stop: Some(stop),
            thread: Some(thread),
        }
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        drop(self.stop.take());
        // The server must also stop if a display is connected.
        let result = self.thread.take().map(JoinHandle::join);
        if !thread::panicking() {
            result.unwrap().unwrap();
        }
    }
}

/// Connects a display and starts the measurements. `None` if the server does not accept it.
fn connect(url: &str, origin: &str) -> Option<WebSocket<TcpStream>> {
    let mut socket = open(url, origin)?;
    socket.send(Message::text(START)).unwrap();
    Some(socket)
}

fn open(url: &str, origin: &str) -> Option<WebSocket<TcpStream>> {
    let address = url.trim_start_matches("http://").trim_end_matches('/');
    let mut request = format!("ws://{address}/ws").into_client_request().unwrap();
    let headers = request.headers_mut();
    headers.insert("Origin", origin.parse().unwrap());
    let stream = TcpStream::connect(address).unwrap();
    stream.set_read_timeout(Some(LIMIT)).unwrap();
    let (socket, _) = tungstenite::client(request, stream).ok()?;
    Some(socket)
}

/// Reads messages until `accept` gives a result.
fn wait<T, S: Read + Write>(
    socket: &mut WebSocket<S>,
    mut accept: impl FnMut(&Message) -> Option<T>,
) -> T {
    let start = Instant::now();
    while start.elapsed() < LIMIT {
        if let Some(result) = accept(&socket.read().unwrap()) {
            return result;
        }
    }
    panic!("the message did not come");
}

fn json(message: &Message, kind: &str) -> Option<serde_json::Value> {
    let Message::Text(text) = message else {
        return None;
    };
    let value: serde_json::Value = serde_json::from_str(text).unwrap();
    (value["type"] == kind).then_some(value)
}

#[test]
fn display_receives_measurements_and_curves() {
    let server = TestServer::start("display");
    let mut socket = connect(&server.url, server.url.trim_end_matches('/')).unwrap();
    let state = wait(&mut socket, |m| {
        json(m, "state").filter(|s| s["running"] == true)
    });
    assert_eq!(state["settings"]["frequency_mhz"], 104.5);

    let request = r#"{"subscribe": {"streams": ["rf", "spectrum", "scope", "vector", "mask"]}}"#;
    socket.send(Message::text(request)).unwrap();
    let mut missing: Vec<u8> = (1..=5).collect();
    wait(&mut socket, |message| {
        if let Message::Binary(bytes) = message {
            let first = f32::from_le_bytes(bytes[..4].try_into().unwrap());
            assert_eq!(bytes.len() % 4, 0);
            missing.retain(|&stream| f32::from(stream) != first);
        }
        missing.is_empty().then_some(())
    });

    let report = wait(&mut socket, |m| {
        json(m, "report").filter(|r| r["rds"]["data"]["ps"] == "DESVIO75")
    });
    let pilot = report["pilot"]["deviation"].as_f64().unwrap();
    assert!((pilot - 6750.0).abs() < 20.0, "{pilot}");

    // A wrong value gives an error, and the measurement continues.
    let mut settings = state["settings"].clone();
    settings["frequency_mhz"] = 5.0.into();
    let request = serde_json::json!({"command": "settings", "settings": settings});
    socket.send(Message::text(request.to_string())).unwrap();
    wait(&mut socket, |m| json(m, "error"));
    wait(&mut socket, |m| json(m, "report"));

    socket
        .send(Message::text(r#"{"command": "stop"}"#))
        .unwrap();
    wait(&mut socket, |m| {
        json(m, "state").filter(|s| s["running"] == false)
    });
}

/// The program waits for the user, also with a permanent function.
#[test]
fn measurements_start_with_a_command() {
    let server = TestServer::start_with("stopped", |storage| {
        storage.contents.recorder.audio = true;
    });
    let mut socket = open(&server.url, server.url.trim_end_matches('/')).unwrap();
    let state = wait(&mut socket, |m| json(m, "state"));
    assert_eq!(state["running"], false);
    // The answer comes after a short time, in which a source would start.
    thread::sleep(Duration::from_secs(1));
    let refresh = r#"{"command": "refresh"}"#;
    socket.send(Message::text(refresh)).unwrap();
    for _ in 0..2 {
        // The connection and the command give one state each.
        wait(&mut socket, |m| {
            assert!(json(m, "report").is_none());
            json(m, "history")
        });
    }
    socket.send(Message::text(START)).unwrap();
    wait(&mut socket, |m| json(m, "report"));
}

#[test]
fn page_shows_the_cpu_usage() {
    let server = TestServer::start("cpu");
    let mut socket = connect(&server.url, server.url.trim_end_matches('/')).unwrap();
    let mut percent = || {
        wait(&mut socket, |m| json(m, "cpu"))["percent"]
            .as_f64()
            .unwrap()
    };
    let start = Instant::now();
    assert!(percent() >= 0.0);
    assert!(percent() >= 0.0);
    assert!(start.elapsed() > Duration::from_secs(3));
}

#[test]
fn pages_from_the_internet_have_no_access() {
    let server = TestServer::start("access");
    assert!(connect(&server.url, "http://example.com").is_none());
}

/// The simulated receiver also simulates the generator, thus the full calibration is possible.
#[test]
fn calibration_is_possible_on_the_web_page() {
    let server = TestServer::start("calibration");
    let mut socket = connect(&server.url, server.url.trim_end_matches('/')).unwrap();
    let send = |socket: &mut WebSocket<TcpStream>, request: serde_json::Value| {
        socket.send(Message::text(request.to_string())).unwrap();
    };
    send(
        &mut socket,
        serde_json::json!({"command": "clock_error", "ppm": -2.5}),
    );
    wait(&mut socket, |m| {
        json(m, "state").filter(|s| s["profile"]["ppm"] == -2.5)
    });
    // The simulated clock has no error. The program must find this with the wrong correction.
    let estimate = wait(&mut socket, |m| json(m, "report")?["clock_error"].as_f64());
    assert!(estimate.abs() < 0.02, "{estimate}");

    // Without a tinySA, the measurements continue.
    let request =
        serde_json::json!({"command": "calibrate_level", "plan": {}, "with_tinysa": true});
    send(&mut socket, request);
    let error = wait(&mut socket, |m| json(m, "error"));
    assert!(error["message"].as_str().unwrap().contains("tinySA"));
    wait(&mut socket, |m| json(m, "report"));

    let plan = serde_json::json!({"points_mhz": [98.0, 104.5]});
    send(
        &mut socket,
        serde_json::json!({"command": "calibrate_level", "plan": plan}),
    );
    let mut state = wait(&mut socket, |m| {
        json(m, "state").filter(|s| s["calibration"].is_object())
    });
    while state["running"] == false {
        if state["calibration"]["is_measuring"] == false {
            let level = &state["calibration"]["level_dbm"];
            let request = serde_json::json!({"command": "generator_ready", "level_dbm": level});
            send(&mut socket, request);
        }
        state = wait(&mut socket, |m| json(m, "state"));
    }
    let report = wait(&mut socket, |m| {
        json(m, "report").filter(|r| r["input"]["level"]["dbuv"].is_number())
    });
    let level = &report["input"]["level"];
    assert_eq!(level["status"], "calibrated");
    let dbuv = level["dbuv"].as_f64().unwrap();
    assert!((dbuv - 65.0).abs() < 0.3, "{dbuv}");

    drop(socket);
    drop(server);
    let stored = Storage::open(settings_file("calibration")).unwrap();
    let profile = &stored.contents.receivers["simulator"];
    assert_eq!(profile.ppm, Some(-2.5));
    assert!(profile.level.is_some());
}

/// The tests interrupt the measurements, which then continue.
#[test]
fn receiver_can_be_tested_on_the_web_page() {
    let server = TestServer::start("receiver");
    let mut socket = connect(&server.url, server.url.trim_end_matches('/')).unwrap();
    socket
        .send(Message::text(r#"{"subscribe": {"streams": ["receiver"]}}"#))
        .unwrap();
    let report = wait(&mut socket, |m| {
        json(m, "report").filter(|r| r["receiver"].is_object())
    });
    let receiver = &report["receiver"];
    assert!(receiver["iq"]["image_rejection_db"].as_f64().unwrap() > 40.0);
    assert!(receiver["link"].is_null(), "the simulator has no USB");
    wait(&mut socket, |m| match m {
        Message::Binary(bytes) => (bytes.len() > 4 * 1000).then_some(()),
        _ => None,
    });

    for (test, value) in [("connection", "errors"), ("gains", "best")] {
        let request = serde_json::json!({"command": "test_receiver", "test": test});
        socket.send(Message::text(request.to_string())).unwrap();
        wait(&mut socket, |m| {
            json(m, "state").filter(|s| s["test_progress"].is_number())
        });
        let state = wait(&mut socket, |m| {
            json(m, "state").filter(|s| s["running"] == true)
        });
        assert!(state["test_progress"].is_null());
        assert!(state["tests"][test][value].is_number(), "{state}");
    }
    wait(&mut socket, |m| json(m, "report"));
}

/// The scan finds the simulated stations, and the reference shows no changes after that.
#[test]
fn band_can_be_scanned_on_the_web_page() {
    let server = TestServer::start("scan");
    let mut socket = connect(&server.url, server.url.trim_end_matches('/')).unwrap();
    let send = |socket: &mut WebSocket<TcpStream>, request: serde_json::Value| {
        socket.send(Message::text(request.to_string())).unwrap();
    };
    wait(&mut socket, |m| {
        json(m, "state").filter(|s| s["running"] == true)
    });
    let plan = serde_json::json!({"start_mhz": 91.0, "stop_mhz": 91.6, "seconds": 2.0});
    let request = serde_json::json!({"command": "test_receiver", "test": {"scan": plan}});
    send(&mut socket, request);
    let state = wait(&mut socket, |m| {
        json(m, "state")
            .filter(|s| s["running"] == true && s["tests"]["scan"]["is_complete"] == true)
    });
    let stations = state["tests"]["scan"]["stations"].as_array().unwrap();
    assert_eq!(stations.len(), 1);
    assert_eq!(stations[0]["frequency_mhz"], 91.3);
    assert_eq!(stations[0]["pi"], 0xB103);
    send(
        &mut socket,
        serde_json::json!({"command": "store_reference"}),
    );
    let state = wait(&mut socket, |m| {
        json(m, "state").filter(|s| s["reference_date"].is_string())
    });
    assert_eq!(state["changes"], serde_json::json!([]));
    // A wrong plan does not stop the measurements.
    let request = serde_json::json!({"command": "test_receiver", "test": {"scan": {"seconds": 0}}});
    send(&mut socket, request);
    wait(&mut socket, |m| json(m, "error"));
    wait(&mut socket, |m| json(m, "report"));
}

/// Connects to the port with encrypted connections. The client accepts only the correct certificate.
fn connect_tls(port: u16, remote: &Remote) -> StreamOwned<ClientConnection, TcpStream> {
    let stored = serde_json::to_value(remote).unwrap();
    let pem = stored["identity"]["certificate"].as_str().unwrap();
    let mut roots = RootCertStore::empty();
    let certificate = CertificateDer::from_pem_slice(pem.as_bytes()).unwrap();
    roots.add(certificate).unwrap();
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    let name = ServerName::try_from("localhost").unwrap();
    let client = ClientConnection::new(Arc::new(config), name).unwrap();
    let stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream.set_read_timeout(Some(LIMIT)).unwrap();
    StreamOwned::new(client, stream)
}

/// Sends one request to the port for other computers, and gives the answer.
fn request(port: u16, remote: &Remote, line: &str, headers: &str, body: &str) -> String {
    let mut stream = connect_tls(port, remote);
    let length = body.len();
    write!(
        stream,
        "{line} HTTP/1.1\r\nHost: localhost:{port}\r\n{headers}Content-Length: {length}\r\n\
         Connection: close\r\n\r\n{body}"
    )
    .unwrap();
    let mut answer = String::new();
    // Some servers close the connection without the last message of the encryption.
    let _ = stream.read_to_string(&mut answer);
    answer
}

fn assert_status(answer: &str, status: u16) {
    assert!(
        answer.starts_with(&format!("HTTP/1.1 {status} ")),
        "{answer}"
    );
}

/// Connects the page of a session with the program.
fn open_remote(
    port: u16,
    remote: &Remote,
    cookie: &str,
) -> WebSocket<StreamOwned<ClientConnection, TcpStream>> {
    let mut upgrade = format!("wss://localhost:{port}/ws")
        .into_client_request()
        .unwrap();
    let origin = format!("https://localhost:{port}");
    let headers = upgrade.headers_mut();
    headers.insert("Origin", origin.parse().unwrap());
    headers.insert("Cookie", cookie.parse().unwrap());
    tungstenite::client(upgrade, connect_tls(port, remote))
        .ok()
        .unwrap()
        .0
}

/// The password protects the access from other computers, and the audio has the time of the readings.
#[test]
fn other_computers_need_the_password() {
    const PASSWORD: &str = "correct password";
    let mut remote = Remote::default();
    remote.set_password(PASSWORD).unwrap();
    remote.settings.enabled = true;
    remote.settings.port = 0;
    let server = TestServer::start_with("remote", |storage| {
        storage.contents.remote = remote.clone();
    });
    let port = server.remote_port.unwrap();
    let origin = format!("https://localhost:{port}");
    let request =
        |line: &str, headers: &str, body: &str| request(port, &remote, line, headers, body);
    let has_status = assert_status;

    assert!(request("GET /", "", "").contains("/login.js"));
    for path in ["/app.js", "/instance", "/ws"] {
        has_status(&request(&format!("GET {path}"), "", ""), 401);
    }
    for path in ["/restart", "/update/permit"] {
        has_status(&request(&format!("POST {path}"), "", "{}"), 401);
    }
    let login = |password: &str, headers: &str| {
        let body = serde_json::json!({ "password": password }).to_string();
        request("POST /login", headers, &body)
    };
    has_status(&login(PASSWORD, "Origin: https://example.com\r\n"), 403);
    let answer = login(PASSWORD, &format!("Origin: {origin}\r\n"));
    has_status(&answer, 200);
    let (_, cookie) = answer.split_once("set-cookie: ").unwrap();
    assert!(cookie.contains("HttpOnly; Secure; SameSite=Strict"));
    let cookie = cookie.split(';').next().unwrap();
    let headers = format!("Cookie: {cookie}\r\n");
    assert!(request("GET /", &headers, "").contains("/app.js"));

    let mut socket = open_remote(port, &remote, cookie);
    let state = wait(&mut socket, |m| json(m, "state"));
    assert_eq!(state["remote"]["has_password"], true);
    assert!(!state.to_string().contains("PRIVATE"));
    socket.send(Message::text(START)).unwrap();
    socket
        .send(Message::text(r#"{"subscribe": {"audio": "flac"}}"#))
        .unwrap();
    let time = wait(&mut socket, |message| {
        let Message::Binary(bytes) = message else {
            return None;
        };
        // A FLAC frame starts with these bits.
        assert_eq!(bytes[16..18], [0xFF, 0xF8]);
        Some(f64::from_le_bytes(bytes[8..16].try_into().unwrap()))
    });
    let report = wait(&mut socket, |m| json(m, "report"));
    let clock = report["clock"].as_f64().unwrap();
    assert!((clock - time).abs() < 0.3, "{clock} {time}");

    has_status(&request("GET /reports/no.pdf", &headers, ""), 404);
    has_status(&request("GET /reports/no.pdf", "", ""), 401);
    has_status(&request("POST /logout", &headers, ""), 200);
    has_status(&request("GET /instance", &headers, ""), 401);

    // After a wrong password, also the correct one must wait.
    let answer = login("wrong password", "");
    has_status(&answer, 401);
    assert!(answer.contains("retry-after: 30\r\n"), "{answer}");
    has_status(&login(PASSWORD, ""), 429);
}

/// The second password permits only to look. The server refuses all changes.
#[test]
fn view_password_permits_no_changes() {
    let mut remote = Remote::default();
    remote.set_password("all functions").unwrap();
    remote.set_view_password(Some("only look")).unwrap();
    remote.settings.enabled = true;
    remote.settings.port = 0;
    let server = TestServer::start_with("view", |storage| {
        storage.contents.remote = remote.clone();
        let notify = &mut storage.contents.monitoring.settings.notify;
        notify.email.to = "private@example.com".to_owned();
    });
    let port = server.remote_port.unwrap();
    let log_in = |password: &str| {
        let body = serde_json::json!({ "password": password }).to_string();
        let answer = request(port, &remote, "POST /login", "", &body);
        let (_, cookie) = answer.split_once("set-cookie: ").unwrap();
        cookie.split(';').next().unwrap().to_owned()
    };
    let (full, view) = (log_in("all functions"), log_in("only look"));
    let headers = format!("Cookie: {view}\r\n");
    for (line, status) in [
        ("GET /", 200),
        ("GET /reports/no.pdf", 404),
        ("POST /restart", 403),
        ("POST /update/permit", 403),
        ("PUT /update", 403),
    ] {
        assert_status(&request(port, &remote, line, &headers, "{}"), status);
    }

    let mut viewer = open_remote(port, &remote, &view);
    let access = wait(&mut viewer, |m| json(m, "access"));
    assert_eq!(access["can_change"], false);
    let state = wait(&mut viewer, |m| json(m, "state"));
    assert_eq!(state["running"], false);
    assert!(!state.to_string().contains("private@example.com"));
    assert!(state["remote"].is_null() && state["settings_file"].is_null());

    let mut user = open_remote(port, &remote, &full);
    let access = wait(&mut user, |m| json(m, "access"));
    assert_eq!(access["can_change"], true);
    let state = wait(&mut user, |m| json(m, "state"));
    assert!(state.to_string().contains("private@example.com"));

    // The command of the viewer has no effect, and that of the user has one. The viewer sees it.
    viewer.send(Message::text(START)).unwrap();
    thread::sleep(Duration::from_millis(500));
    user.send(Message::text(r#"{"command": "refresh"}"#))
        .unwrap();
    let state = wait(&mut user, |m| json(m, "state"));
    assert_eq!(state["running"], false);
    user.send(Message::text(START)).unwrap();
    wait(&mut viewer, |m| json(m, "report"));

    // Both persons can get the graphs. After a logout, an open page of the session has no rights.
    let answer = request(port, &remote, "GET /history", &headers, "");
    assert_status(&answer, 200);
    assert!(answer.contains("application/json"), "{answer}");
    let headers = format!("Cookie: {full}\r\n");
    let answer = request(port, &remote, "POST /logout", &headers, "");
    assert_status(&answer, 200);
    // The server can close the connection before this command.
    let _ = user.send(Message::text(r#"{"command": "stop"}"#));
    let start = Instant::now();
    while user.read().is_ok() {
        assert!(start.elapsed() < LIMIT, "the page is still open");
    }
    // The command had no effect, and the other session is still open.
    wait(&mut viewer, |m| json(m, "report"));
}

/// A file comes to its end, and the last results stay.
#[test]
fn files_are_measured() {
    let path = settings_file("samples").with_extension("cu8");
    let mut generator = FmGenerator::new(&FmConfig {
        sample_rate: 2.4e6,
        carrier_offset: 300e3,
        level_dbfs: -3.0,
        noise: None,
        echo: None,
        am: None,
        mpx: Preset::find("station").unwrap().config(),
    });
    let mut bytes = vec![0; 3 * 4_800_000];
    generator.fill_u8(&mut bytes);
    std::fs::write(&path, bytes).unwrap();

    let server = TestServer::start("file");
    let mut socket = connect(&server.url, server.url.trim_end_matches('/')).unwrap();
    let state = wait(&mut socket, |m| json(m, "state"));
    let mut settings = state["settings"].clone();
    settings["source"] = "file".into();
    settings["file"] = path.to_str().unwrap().into();
    let request = serde_json::json!({"command": "settings", "settings": settings});
    socket.send(Message::text(request.to_string())).unwrap();
    let mut pilot = 0.0;
    wait(&mut socket, |m| {
        if let Some(report) = json(m, "report") {
            pilot = report["pilot"]["deviation"].as_f64().unwrap();
        }
        json(m, "state").filter(|s| s["is_finished"] == true)
    });
    assert!((pilot - 6750.0).abs() < 20.0, "{pilot}");
    std::fs::remove_file(path).unwrap();
}

/// Two stations with a log and an alarm for a wrong PI. A UDP server receives the messages.
#[test]
fn stations_are_monitored() {
    let udp = || {
        let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        socket.set_read_timeout(Some(LIMIT)).unwrap();
        let address = socket.local_addr().unwrap().to_string();
        (socket, address)
    };
    let ((syslog, syslog_address), (snmp, snmp_address)) = (udp(), udp());
    let server = TestServer::start("monitoring");
    let logs = settings_file("monitoring").with_file_name("desvio75-logs");
    let _ = std::fs::remove_dir_all(&logs);
    let mut socket = connect(&server.url, server.url.trim_end_matches('/')).unwrap();
    let state = wait(&mut socket, |m| {
        json(m, "state").filter(|s| s["running"] == true)
    });
    let mut settings = state["monitoring"]["settings"].clone();
    settings["logs"] = true.into();
    settings["rotates"] = true.into();
    settings["has_alarms"] = true.into();
    settings["seconds"] = 5.into();
    settings["channels"] = serde_json::json!([
        {"frequency_mhz": 91.3, "name": "First", "pi": 0xB103},
        {"frequency_mhz": 97.3, "name": "Second", "pi": 0x1234},
    ]);
    settings["notify"]["syslog"] = syslog_address.into();
    settings["notify"]["snmp"] = snmp_address.into();
    let request = serde_json::json!({
        "command": "monitoring", "settings": settings, "email_password": "secret text",
    });
    socket.send(Message::text(request.to_string())).unwrap();
    let mut lines = Vec::new();
    let state = wait(&mut socket, |m| {
        if let Some(log) = json(m, "log") {
            lines.push(log["line"].as_str().unwrap().to_owned());
        }
        json(m, "state").filter(|s| s["monitoring"]["active"][0].is_object())
    });
    assert!(!state.to_string().contains("secret text"));
    assert_eq!(state["monitoring"]["has_email_password"], true);
    let alarm = &state["monitoring"]["active"][0];
    assert_eq!(alarm["kind"], "wrong_station");
    let text = "97.3 MHz (Second): Wrong station: PI B105, expected 1234";
    assert_eq!(alarm["text"], text);
    assert_eq!(lines.len(), 1);
    assert!(
        lines[0].contains(",91.3,\"First\",B103,\"RADIO C\","),
        "{}",
        lines[0]
    );

    let mut buffer = [0; 1500];
    let len = syslog.recv(&mut buffer).unwrap();
    let message = std::str::from_utf8(&buffer[..len]).unwrap();
    assert!(
        message.starts_with("<132>1 20") && message.ends_with(text),
        "{message}"
    );
    let len = snmp.recv(&mut buffer).unwrap();
    // The first element has the length of the message.
    assert_eq!(buffer[..2], [0x30, 0x81]);
    assert_eq!(usize::from(buffer[2]), len - 3);
    let has = |part: &[u8]| buffer[..len].windows(part.len()).any(|w| w == part);
    assert!(has(b"public") && has(text.as_bytes()));

    // The end of the change between the stations brings the first one back.
    settings["rotates"] = false.into();
    settings["logs"] = false.into();
    settings["has_alarms"] = false.into();
    let request = serde_json::json!({"command": "monitoring", "settings": settings});
    socket.send(Message::text(request.to_string())).unwrap();
    wait(&mut socket, |m| {
        json(m, "state").filter(|s| s["settings"]["frequency_mhz"] == 104.5 && s["running"] == true)
    });
    drop(socket);
    drop(server);
    let files = std::fs::read_dir(&logs).unwrap().count();
    assert_eq!(files, 2, "one file with values and one with alarms");
}

/// The receiver goes back to the station of the user one time, also after a stop. The settings file always
/// has this station.
#[test]
fn station_of_the_user_comes_back() {
    let server = TestServer::start("home");
    let mut socket = connect(&server.url, server.url.trim_end_matches('/')).unwrap();
    let state = wait(&mut socket, |m| {
        json(m, "state").filter(|s| s["running"] == true)
    });
    let mut settings = state["monitoring"]["settings"].clone();
    settings["rotates"] = true.into();
    settings["channels"] = serde_json::json!([{"frequency_mhz": 91.3}, {"frequency_mhz": 97.3}]);
    let mut change = |socket: &mut WebSocket<TcpStream>, logs: bool, keep_days: u32| {
        settings["logs"] = logs.into();
        settings["keep_days"] = keep_days.into();
        let request = serde_json::json!({"command": "monitoring", "settings": settings});
        socket.send(Message::text(request.to_string())).unwrap();
        wait(socket, |m| {
            let is_new = |s: &serde_json::Value| {
                let new = &s["monitoring"]["settings"];
                new["keep_days"] == keep_days && (s["settings"]["frequency_mhz"] == 104.5) != logs
            };
            json(m, "state").filter(is_new)
        })
    };
    change(&mut socket, true, 1);
    socket
        .send(Message::text(
            r#"{"command": "prefer", "key": "screen", "value": "Monitor"}"#,
        ))
        .unwrap();
    // The program writes the file a short time after the last change.
    thread::sleep(Duration::from_secs(1));
    let text = std::fs::read_to_string(settings_file("home")).unwrap();
    let stored: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(stored["settings"]["frequency_mhz"], 104.5);
    // The rotation is still selected, but it has no function without the log.
    change(&mut socket, false, 2);
    change(&mut socket, false, 3);
    // Now the receiver is stopped before the end of the changes.
    change(&mut socket, true, 4);
    socket
        .send(Message::text(r#"{"command": "stop"}"#))
        .unwrap();
    wait(&mut socket, |m| {
        json(m, "state").filter(|s| s["running"] == false)
    });
    change(&mut socket, false, 5);
}

/// The page gets an error and the active settings, thus its next change does not contain the wrong value.
#[test]
fn unknown_requests_give_an_error() {
    let server = TestServer::start("unknown");
    let mut socket = connect(&server.url, server.url.trim_end_matches('/')).unwrap();
    let state = wait(&mut socket, |m| {
        json(m, "state").filter(|s| s["running"] == true)
    });
    let mut settings = state["settings"].clone();
    settings["loss_db"] = serde_json::Value::Null;
    let request = serde_json::json!({"command": "settings", "settings": settings});
    socket.send(Message::text(request.to_string())).unwrap();
    let state = wait(&mut socket, |m| json(m, "state"));
    assert_eq!(state["settings"]["loss_db"], 0.0);
    wait(&mut socket, |m| json(m, "error"));
    // A new start removes the problems of the last station from the page.
    socket.send(Message::text(START)).unwrap();
    let condition = wait(&mut socket, |m| json(m, "condition"));
    assert_eq!(condition["findings"], serde_json::json!([]));
}

/// The simulated station has no speech, thus only the condition of the meter is known.
#[test]
fn speech_meter_starts() {
    let server =
        TestServer::start_with("speech", |storage| storage.contents.settings.speech = true);
    let mut socket = connect(&server.url, server.url.trim_end_matches('/')).unwrap();
    let state = wait(&mut socket, |m| {
        json(m, "state").filter(|s| s["running"] == true)
    });
    assert_eq!(state["settings"]["speech"], true);
    assert_eq!(state["speech_error"], serde_json::Value::Null);
    let report = wait(&mut socket, |m| json(m, "report"));
    assert_eq!(report["speech"], serde_json::Value::Null);
}

/// An MPX recording becomes the signal source, and the values can be stored for a comparison.
#[test]
fn recordings_can_be_measured() {
    let directory = settings_file("recorder").with_file_name("desvio75-recordings");
    let _ = std::fs::remove_dir_all(&directory);
    let server = TestServer::start("recorder");
    let mut socket = connect(&server.url, server.url.trim_end_matches('/')).unwrap();
    let send = |socket: &mut WebSocket<TcpStream>, request: serde_json::Value| {
        socket.send(Message::text(request.to_string())).unwrap();
    };
    wait(&mut socket, |m| {
        json(m, "report").filter(|r| r["time"].as_f64() > Some(2.0))
    });
    send(
        &mut socket,
        serde_json::json!({"command": "start_recording", "signal": "mpx", "seconds": 3}),
    );
    wait(&mut socket, |m| {
        json(m, "report").filter(|r| r["recordings"][0].is_object())
    });
    let state = wait(&mut socket, |m| {
        let is_complete = |s: &serde_json::Value| s["recorder"]["files"][0]["size"] == 1_800_044;
        json(m, "state").filter(is_complete)
    });
    let name = state["recorder"]["files"][0]["name"].as_str().unwrap();

    let reading = wait(&mut socket, |m| json(m, "reading"));
    let pilot = &reading["reading"]["report"]["pilot"]["mean"];
    assert!((pilot.as_f64().unwrap() - 6750.0).abs() < 20.0);
    send(
        &mut socket,
        serde_json::json!({"command": "store_reading", "name": "First"}),
    );
    let state = wait(&mut socket, |m| {
        json(m, "state").filter(|s| s["readings"][0]["name"] == "First")
    });
    assert_eq!(&state["readings"][0]["report"]["pilot"]["mean"], pilot);

    let mut settings = state["settings"].clone();
    settings["source"] = "file".into();
    settings["file"] = directory.join(name).to_str().unwrap().into();
    settings["mpx_full_scale_khz"] = 150.into();
    let request = serde_json::json!({"command": "settings", "settings": settings});
    send(&mut socket, request);
    let mut pilot = 0.0;
    wait(&mut socket, |m| {
        if let Some(report) = json(m, "report") {
            pilot = report["pilot"]["deviation"].as_f64().unwrap();
        }
        json(m, "state").filter(|s| s["is_finished"] == true)
    });
    assert!((pilot - 6750.0).abs() < 20.0, "{pilot}");
    send(
        &mut socket,
        serde_json::json!({"command": "delete_recording", "name": name}),
    );
    wait(&mut socket, |m| {
        json(m, "state").filter(|s| s["recorder"]["files"].as_array().unwrap().is_empty())
    });
}

/// A program connects to the UECP port and gets the RDS data of the simulated station.
#[test]
fn rds_data_go_to_other_programs() {
    let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = free.local_addr().unwrap().port();
    drop(free);
    let server = TestServer::start("uecp");
    let mut socket = connect(&server.url, server.url.trim_end_matches('/')).unwrap();
    wait(&mut socket, |m| {
        // The name needs two receptions, thus it can come after the RadioText.
        let is_complete =
            |data: &serde_json::Value| data["radio_text"].is_string() && data["ps"].is_string();
        json(m, "report").filter(|r| is_complete(&r["rds"]["data"]))
    });
    let settings = serde_json::json!({
        "is_on": true, "connection": "tcp_server", "port": port, "other_groups": true,
    });
    let request = serde_json::json!({"command": "uecp", "settings": settings});
    socket.send(Message::text(request.to_string())).unwrap();
    wait(&mut socket, |m| {
        json(m, "report").filter(|r| r["uecp"]["connections"] == 0)
    });
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream.set_read_timeout(Some(LIMIT)).unwrap();
    let mut received = Vec::new();
    while received.last() != Some(&0xFF) {
        let mut byte = [0];
        stream.read_exact(&mut byte).unwrap();
        received.push(byte[0]);
    }
    let has = |part: &[u8]| received.windows(part.len()).any(|w| w == part);
    assert!(has(&[0x01, 0, 0, 0x8F, 0xFD, 0x02]), "PI 8FFF");
    assert!(has(b"\x02\0\0DESVIO75"));
    assert!(has(b"\x0A\0\0\x15\0Desvio75 test signal"));
    let report = wait(&mut socket, |m| {
        json(m, "report").filter(|r| r["uecp"]["frames"].as_u64() > Some(0))
    });
    assert_eq!(report["uecp"]["connections"], 1);
}
