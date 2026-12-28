//! Web server for the display. It accepts only connections from this computer.

use crate::display::Stream;
use crate::engine::{Command, Engine, Message, Subscriptions};
use crate::settings::Settings;
use axum::Router;
use axum::extract::ws::{self, WebSocket, WebSocketUpgrade};
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use mpx_dsp::Kernels;
use mpx_input::Error;
use serde::Deserialize;
use std::collections::HashSet;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::thread;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::broadcast::{self, error::RecvError};
use tokio::sync::watch;

/// Messages that can wait for a slow display. After that, it loses the oldest ones.
const MESSAGE_QUEUE: usize = 256;

/// Files of the display. They are a part of the program.
const FILES: [(&str, &str, &str); 6] = [
    ("/", "text/html", include_str!("../assets/index.html")),
    (
        "/style.css",
        "text/css",
        include_str!("../assets/style.css"),
    ),
    (
        "/app.js",
        "text/javascript",
        include_str!("../assets/app.js"),
    ),
    (
        "/charts.js",
        "text/javascript",
        include_str!("../assets/charts.js"),
    ),
    (
        "/audio.js",
        "text/javascript",
        include_str!("../assets/audio.js"),
    ),
    (
        "/icon.svg",
        "image/svg+xml",
        include_str!("../assets/icon.svg"),
    ),
];

#[derive(Clone, Copy, Debug)]
pub struct ServerOptions {
    /// Port on this computer. 0 selects a free port.
    pub port: u16,
    /// Stops the program this time after the last display was closed.
    pub stop_without_display: Option<Duration>,
}

/// A server that is ready to operate.
pub struct Server {
    listener: std::net::TcpListener,
    address: SocketAddr,
    options: ServerOptions,
}

#[derive(Clone)]
struct Shared {
    commands: Sender<Command>,
    messages: broadcast::Sender<Message>,
    subscriptions: Subscriptions,
    next_client: Arc<AtomicU64>,
    /// Number of open displays, and the number of all displays since the start.
    clients: Arc<watch::Sender<(usize, u64)>>,
    /// Permitted values of the header `Host`.
    hosts: Arc<[String; 2]>,
}

/// Request that the web server processes itself.
#[derive(Deserialize)]
struct Subscribe {
    subscribe: HashSet<Stream>,
}

impl Server {
    pub fn bind(options: ServerOptions) -> Result<Self, Error> {
        let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, options.port))
            .map_err(|error| format!("port {}: {error}", options.port))?;
        listener.set_nonblocking(true)?;
        Ok(Self {
            address: listener.local_addr()?,
            listener,
            options,
        })
    }

    /// Address for the browser.
    pub fn url(&self) -> String {
        format!("http://{}/", self.address)
    }

    /// Operates until the last display is closed, or without an end.
    pub fn run(self, kernels: Kernels, settings: Settings) -> Result<(), Error> {
        let (commands, command_receiver) = std::sync::mpsc::channel();
        let (messages, _) = broadcast::channel(MESSAGE_QUEUE);
        let subscriptions = Subscriptions::default();
        let port = self.address.port();
        let shared = Shared {
            commands,
            messages: messages.clone(),
            subscriptions: Arc::clone(&subscriptions),
            next_client: Arc::default(),
            clients: Arc::new(watch::channel((0, 0)).0),
            hosts: Arc::new([format!("127.0.0.1:{port}"), format!("localhost:{port}")]),
        };
        let engine = thread::Builder::new()
            .name("engine".to_owned())
            .spawn(move || {
                Engine::new(kernels, settings, command_receiver, messages, subscriptions).run();
            })?;

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        runtime.block_on(self.serve(shared))?;
        // All connections and with them all command senders end here, thus the engine stops and
        // closes the dongle.
        drop(runtime);
        engine
            .join()
            .map_err(|_| "the measurement stopped with an error")?;
        Ok(())
    }

    async fn serve(self, shared: Shared) -> Result<(), Error> {
        let clients = shared.clients.subscribe();
        let mut router = Router::new().route("/ws", get(connect));
        for (path, content_type, content) in FILES {
            let headers = [
                (header::CONTENT_TYPE, HeaderValue::from_static(content_type)),
                (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
                (
                    header::CONTENT_SECURITY_POLICY,
                    HeaderValue::from_static("default-src 'self'; frame-ancestors 'none'"),
                ),
            ];
            router = router.route(path, get(move || async move { (headers, content) }));
        }
        let router = router
            .layer(middleware::from_fn_with_state(shared.clone(), check_host))
            .with_state(shared);
        let listener = TcpListener::from_std(self.listener)?;
        tokio::select! {
            result = axum::serve(listener, router) => result?,
            () = wait_for_end(clients, self.options.stop_without_display) => {}
        }
        Ok(())
    }
}

/// Ends when the last display is closed for the specified time.
async fn wait_for_end(mut clients: watch::Receiver<(usize, u64)>, limit: Option<Duration>) {
    let Some(limit) = limit else {
        return std::future::pending().await;
    };
    loop {
        // There was a display, and now there is none.
        if clients
            .wait_for(|&(open, all)| open == 0 && all > 0)
            .await
            .is_err()
        {
            return;
        }
        let new_display = clients.wait_for(|&(open, _)| open > 0);
        if tokio::time::timeout(limit, new_display).await.is_err() {
            return;
        }
    }
}

/// A web page from the internet must not control the receiver. The browser sends the names of the
/// page and of the server, and this function accepts only the names of this computer.
async fn check_host(State(shared): State<Shared>, request: Request, next: Next) -> Response {
    if is_local(request.headers(), shared.hosts.as_ref()) {
        next.run(request).await
    } else {
        StatusCode::FORBIDDEN.into_response()
    }
}

fn is_local(headers: &HeaderMap, hosts: &[String]) -> bool {
    let value = |name| {
        headers
            .get(name)
            .and_then(|v: &HeaderValue| v.to_str().ok())
    };
    let is_known = |name: &str| hosts.iter().any(|host| host == name);
    let host_is_local = value(header::HOST).is_some_and(is_known);
    let origin_is_local = match headers.get(header::ORIGIN) {
        None => true,
        Some(origin) => origin
            .to_str()
            .ok()
            .and_then(|origin| origin.strip_prefix("http://"))
            .is_some_and(is_known),
    };
    host_is_local && origin_is_local
}

async fn connect(State(shared): State<Shared>, upgrade: WebSocketUpgrade) -> Response {
    const MAX_REQUEST: usize = 65_536;
    upgrade
        .max_message_size(MAX_REQUEST)
        .on_upgrade(|socket| serve_display(socket, shared))
}

/// Removes the display from the lists when the connection ends.
struct Client {
    id: u64,
    shared: Shared,
}

impl Client {
    fn new(shared: Shared) -> Self {
        shared.clients.send_modify(|(open, all)| {
            *open += 1;
            *all += 1;
        });
        Self {
            id: shared.next_client.fetch_add(1, Ordering::Relaxed),
            shared,
        }
    }

    fn subscribe(&self, streams: HashSet<Stream>) {
        let mut list = self
            .shared
            .subscriptions
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        list.retain(|(id, _)| *id != self.id);
        if !streams.is_empty() {
            list.push((self.id, streams));
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.subscribe(HashSet::new());
        self.shared.clients.send_modify(|(open, _)| *open -= 1);
    }
}

async fn serve_display(mut socket: WebSocket, shared: Shared) {
    let mut messages = shared.messages.subscribe();
    let client = Client::new(shared);
    let mut streams = HashSet::new();
    if client.shared.commands.send(Command::Refresh).is_err() {
        return;
    }
    loop {
        tokio::select! {
            message = messages.recv() => {
                let message = match message {
                    Ok(Message::Text(text)) => ws::Message::Text((&*text).into()),
                    Ok(Message::Frame(frame)) if streams.contains(&frame.stream) => {
                        ws::Message::Binary(frame.bytes.clone().into())
                    }
                    Ok(Message::Frame(_)) | Err(RecvError::Lagged(_)) => continue,
                    Err(RecvError::Closed) => return,
                };
                if socket.send(message).await.is_err() {
                    return;
                }
            }
            request = socket.recv() => {
                let text = match request {
                    Some(Ok(ws::Message::Text(text))) => text,
                    Some(Ok(ws::Message::Close(_)) | Err(_)) | None => return,
                    Some(Ok(_)) => continue,
                };
                if let Ok(request) = serde_json::from_str::<Subscribe>(&text) {
                    streams.clone_from(&request.subscribe);
                    client.subscribe(request.subscribe);
                } else if let Ok(command) = serde_json::from_str::<Command>(&text) {
                    if client.shared.commands.send(command).is_err() {
                        return;
                    }
                } else {
                    eprintln!("The display sent a request that is not known: {text}");
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_local_pages_have_access() {
        let hosts = ["127.0.0.1:8073".to_owned(), "localhost:8073".to_owned()];
        let check = |host: Option<&'static str>, origin: Option<&'static str>| {
            let mut headers = HeaderMap::new();
            for (name, value) in [(header::HOST, host), (header::ORIGIN, origin)] {
                if let Some(value) = value {
                    headers.insert(name, HeaderValue::from_static(value));
                }
            }
            is_local(&headers, &hosts)
        };
        assert!(check(Some("127.0.0.1:8073"), None));
        assert!(check(Some("localhost:8073"), Some("http://localhost:8073")));
        assert!(!check(None, None));
        assert!(!check(Some("example.com:8073"), None));
        assert!(!check(Some("127.0.0.1:8073"), Some("http://example.com")));
        assert!(!check(Some("127.0.0.1:8073"), Some("null")));
        assert!(!check(
            Some("127.0.0.1:8073"),
            Some("https://127.0.0.1:8073")
        ));
    }
}
