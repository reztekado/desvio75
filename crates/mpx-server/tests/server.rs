//! Tests the web server and the measurement thread with the simulated station.

use mpx_dsp::{Kernels, SimdLevel};
use mpx_server::{Server, Settings, SourceKind, Storage};
use mpx_sim::{FmConfig, FmGenerator, Preset};
use std::net::TcpStream;
use std::path::PathBuf;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use tokio::sync::oneshot;
use tungstenite::client::IntoClientRequest;
use tungstenite::{Message, WebSocket};

const LIMIT: Duration = Duration::from_secs(20);

/// A server that stops when this value is dropped.
struct TestServer {
    url: String,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

fn settings_file(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}.json"))
}

impl TestServer {
    /// Each test has its own settings file.
    fn start(name: &str) -> Self {
        let server = Server::bind(0).unwrap();
        let url = server.url();
        let path = settings_file(name);
        let _ = std::fs::remove_file(&path);
        let mut storage = Storage::open(path).unwrap();
        storage.contents.settings = Settings {
            source: SourceKind::Simulator,
            frequency_mhz: 104.5,
            ..Default::default()
        };
        let kernels = Kernels::for_level(SimdLevel::highest()).unwrap();
        let (stop, stopped) = oneshot::channel();
        let thread = thread::spawn(move || {
            let stopped = async { drop(stopped.await) };
            server.run(kernels, storage, stopped).unwrap();
        });
        Self {
            url,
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

/// Connects a display. `None` if the server does not accept it.
fn connect(url: &str, origin: &str) -> Option<WebSocket<TcpStream>> {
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
fn wait<T>(socket: &mut WebSocket<TcpStream>, mut accept: impl FnMut(&Message) -> Option<T>) -> T {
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

    let request = r#"{"subscribe": ["rf", "spectrum", "scope", "vector", "mask"]}"#;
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
        json(m, "report").filter(|r| r["rds"]["data"]["ps"] == "MPX SIM")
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
        .send(Message::text(r#"{"subscribe": ["receiver"]}"#))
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
