//! Tests the web server and the measurement thread with the simulated station.

use mpx_dsp::{Kernels, SimdLevel};
use mpx_server::{Server, Settings, SourceKind};
use std::net::TcpStream;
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

impl TestServer {
    fn start() -> Self {
        let server = Server::bind(0).unwrap();
        let url = server.url();
        let settings = Settings {
            source: SourceKind::Simulator,
            frequency_mhz: 104.5,
            ..Default::default()
        };
        let kernels = Kernels::for_level(SimdLevel::highest()).unwrap();
        let (stop, stopped) = oneshot::channel();
        let thread = thread::spawn(move || {
            let stopped = async { drop(stopped.await) };
            server.run(kernels, settings, stopped).unwrap();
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
    let server = TestServer::start();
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
    let server = TestServer::start();
    assert!(connect(&server.url, "http://example.com").is_none());
}
