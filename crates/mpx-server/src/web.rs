//! Web server for the display.
//!
//! One port accepts only connections from this computer. A second port is for other computers, with
//! encrypted connections and a password.

use crate::display::{Frame, Stream};
use crate::engine::{Command, Engine, Message, Needs, Subscriptions};
use crate::guide;
use crate::inspection::ReportFiles;
use crate::log::LogDirectory;
use crate::monitoring::Monitoring;
use crate::recorder::{Recorder, RecordingDirectory};
use crate::remote::{Access, Certificate, Peer, Refusal, Remote, Role, TlsListener, bind};
use crate::storage::Storage;
use crate::update::Program;
use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::ws::{self, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, Extension, Path as UrlPath, Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use futures_util::StreamExt;
use mpx_dsp::Kernels;
use mpx_input::Error;
use serde::Deserialize;
use std::collections::HashMap;
use std::fs::File;
use std::io::Write;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::thread;
use std::time::{Duration, Instant};
use tokio::io::AsyncReadExt;
use tokio::net::TcpListener;
use tokio::sync::broadcast::{self, error::RecvError};
use tokio::sync::{Mutex, Notify};

pub const DEFAULT_PORT: u16 = 8073;

/// Messages that can wait for a slow display. After that, it loses the oldest ones.
const MESSAGE_QUEUE: usize = 2048;
/// With more waiting messages, the connection is too slow for the curves. The display then gets only
/// the audio and the measured values.
const MAX_WAITING: usize = 60;

const COOKIE: &str = "mpx_session";
const LOGIN_PAGE: &str = include_str!("../assets/login.html");
/// Files for a browser without a session.
const PUBLIC_FILES: [&str; 4] = ["/style.css", "/login.js", "/icon.svg", "/login"];

/// Time between two checks of the session of an open page.
const SESSION_CHECK: Duration = Duration::from_secs(5);

/// Longest time for a request without a session. It includes the check of the password.
const PUBLIC_TIME: Duration = Duration::from_secs(30);

/// Files of the display. They are a part of the program.
const FILES: [(&str, &str, &str); 8] = [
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
        "/player.js",
        "text/javascript",
        include_str!("../assets/player.js"),
    ),
    (
        "/worklet.js",
        "text/javascript",
        include_str!("../assets/worklet.js"),
    ),
    (
        "/login.js",
        "text/javascript",
        include_str!("../assets/login.js"),
    ),
    (
        "/icon.svg",
        "image/svg+xml",
        include_str!("../assets/icon.svg"),
    ),
];

/// A server that is ready to operate.
pub struct Server {
    listener: std::net::TcpListener,
    address: SocketAddr,
    remote: Option<RemoteServer>,
    access: Access,
}

/// Port for other computers.
struct RemoteServer {
    listeners: Vec<std::net::TcpListener>,
    address: SocketAddr,
    certificate: Certificate,
}

/// Reason for the end of [`Server::run`].
pub enum Exit {
    Stop,
    /// The program must start again. After an update, `previous` is the old version.
    Restart {
        previous: Option<PathBuf>,
    },
}

struct Shared {
    commands: Sender<Command>,
    messages: broadcast::Sender<Message>,
    subscriptions: Subscriptions,
    next_client: AtomicU64,
    access: Access,
    /// A display that finds a different number loads its files again.
    instance: String,
    fingerprint: Option<String>,
    program: Program,
    settings: PathBuf,
    reports: ReportFiles,
    logs: LogDirectory,
    recordings: RecordingDirectory,
    /// Location of the old version after an update.
    previous: Mutex<Option<PathBuf>>,
    restart: Notify,
}

/// One of the two ports.
#[derive(Clone)]
struct Site {
    shared: Arc<Shared>,
    /// Permitted values of the header `Host`. `None` for the port for other computers.
    hosts: Option<Arc<[String]>>,
}

/// Request that the web server processes itself.
#[derive(Deserialize)]
struct Subscribe {
    subscribe: Needs,
    /// Highest number of curves of each type in one second.
    curves_per_second: Option<f64>,
}

#[derive(Deserialize)]
struct Login {
    password: String,
}

impl Server {
    /// Port 0 selects a free port.
    pub fn bind(port: u16, remote: &Remote) -> Result<Self, Error> {
        let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port))
            .map_err(|error| format!("port {port}: {error}. Select a different one with --port"))?;
        listener.set_nonblocking(true)?;
        remote.check()?;
        let remote_server = if remote.settings.enabled {
            let listeners = bind(remote.settings.port)?;
            Some(RemoteServer {
                address: listeners[0].local_addr()?,
                listeners,
                certificate: remote.certificate()?,
            })
        } else {
            None
        };
        Ok(Self {
            address: listener.local_addr()?,
            listener,
            remote: remote_server,
            access: remote.access(),
        })
    }

    /// Address for the browser.
    pub fn url(&self) -> String {
        format!("http://{}/", self.address)
    }

    /// Port for other computers and the SHA-256 value of its certificate.
    pub fn remote(&self) -> Option<(u16, &str)> {
        let remote = self.remote.as_ref()?;
        Some((remote.address.port(), &remote.certificate.fingerprint))
    }

    /// Operates until `stop` ends or the display requests a restart.
    pub fn run(
        self,
        kernels: Kernels,
        storage: Storage,
        stop: impl Future<Output = ()>,
    ) -> Result<Exit, Error> {
        let (commands, command_receiver) = std::sync::mpsc::channel();
        let (messages, _) = broadcast::channel(MESSAGE_QUEUE);
        let subscriptions = Subscriptions::default();
        let shared = Arc::new(Shared {
            commands,
            messages: messages.clone(),
            subscriptions: Arc::clone(&subscriptions),
            next_client: AtomicU64::default(),
            access: self.access,
            instance: crate::remote::random_text()?,
            fingerprint: self
                .remote
                .as_ref()
                .map(|r| r.certificate.fingerprint.clone()),
            program: Program::current()?,
            settings: std::path::absolute(storage.path())?,
            reports: ReportFiles::new(storage.path()),
            logs: LogDirectory::new(storage.path()),
            recordings: RecordingDirectory::new(storage.path()),
            previous: Mutex::default(),
            restart: Notify::new(),
        });
        let logs = LogDirectory::new(storage.path());
        let monitoring = Monitoring::new(logs, &storage.contents.monitoring)?;
        let recorder = Recorder::new(kernels, shared.recordings.clone());
        let engine = thread::Builder::new()
            .name("engine".to_owned())
            .spawn(move || {
                Engine::new(
                    kernels,
                    storage,
                    command_receiver,
                    messages,
                    subscriptions,
                    monitoring,
                    recorder,
                )
                .run();
            })?;

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let exit = runtime.block_on(async {
            tokio::select! {
                result = serve(self.listener, self.address, self.remote, &shared) => {
                    result.map(|()| Exit::Stop)
                }
                () = stop => Ok(Exit::Stop),
                never = crate::cpu::send_usage(&shared.messages) => match never {},
                () = shared.restart.notified() => {
                    let previous = shared.previous.lock().await.take();
                    Ok(Exit::Restart { previous })
                }
            }
        });
        // All connections and with them all command senders end here, thus the engine stops and
        // closes the dongle.
        drop(runtime);
        drop(shared);
        engine
            .join()
            .map_err(|_| "the measurement stopped with an error")?;
        exit
    }
}

async fn serve(
    listener: std::net::TcpListener,
    address: SocketAddr,
    remote: Option<RemoteServer>,
    shared: &Arc<Shared>,
) -> Result<(), Error> {
    let port = address.port();
    let hosts = [format!("127.0.0.1:{port}"), format!("localhost:{port}")];
    let local = Site {
        shared: Arc::clone(shared),
        hosts: Some(hosts.into()),
    };
    let listener = TcpListener::from_std(listener)?;
    let local = axum::serve(
        listener,
        router(local).into_make_service_with_connect_info::<Peer>(),
    );
    let Some(remote) = remote else {
        return Ok(local.await?);
    };
    let listener = TlsListener::new(remote.listeners, remote.certificate.config)?;
    let site = Site {
        shared: Arc::clone(shared),
        hosts: None,
    };
    tokio::select! {
        result = local => Ok(result?),
        never = listener.serve(router(site)) => match never {},
    }
}

fn router(site: Site) -> Router {
    let mut router = Router::new()
        .route("/ws", get(connect))
        .route("/instance", get(instance))
        .route("/login", post(log_in))
        .route("/logout", post(log_out))
        .route("/restart", post(restart))
        .route("/reports/{name}", get(report))
        .route("/guide/{name}", get(guide_page))
        .route("/logs/{name}", get(log))
        .route("/history", get(history))
        .route("/recordings/{name}", get(recording))
        .route("/update/permit", post(permit_update))
        .route("/update", put(update));
    for (path, content_type, content) in FILES {
        router = router.route(
            path,
            get(move || async move { file(content_type, content) }),
        );
    }
    router
        .layer(middleware::from_fn_with_state(site.clone(), check_access))
        .with_state(site)
}

fn file(content_type: &'static str, content: impl IntoResponse) -> Response {
    let headers = [
        (header::CONTENT_TYPE, content_type),
        (header::CACHE_CONTROL, "no-store"),
        (
            header::CONTENT_SECURITY_POLICY,
            "default-src 'self'; frame-ancestors 'none'",
        ),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
    ];
    (headers, content).into_response()
}

/// A web page from the internet must not control the receiver. The browser sends the names of the
/// page and of the server. On the port for this computer, the names must be those of this computer.
/// On the other port, the two names must agree, and the browser needs a session.
/// A session can permit only to look.
async fn check_access(State(site): State<Site>, mut request: Request, next: Next) -> Response {
    let headers = request.headers();
    let path = request.uri().path();
    let is_permitted = match &site.hosts {
        Some(hosts) => is_local(headers, hosts),
        None => is_same_site(headers),
    };
    if !is_permitted {
        return StatusCode::FORBIDDEN.into_response();
    }
    let role = if site.hosts.is_some() {
        Some(Role::Full)
    } else {
        session(headers).and_then(|token| site.shared.access.role(token))
    };
    let is_public = PUBLIC_FILES.contains(&path);
    let changes = request.method() != Method::GET && path != "/logout";
    match role {
        Some(Role::View) if changes && !is_public => StatusCode::FORBIDDEN.into_response(),
        Some(role) => {
            request.extensions_mut().insert(role);
            next.run(request).await
        }
        // A connection without a login must not stay open with a request that is not complete.
        None if is_public => match tokio::time::timeout(PUBLIC_TIME, next.run(request)).await {
            Ok(response) => response,
            Err(_) => StatusCode::REQUEST_TIMEOUT.into_response(),
        },
        None if path == "/" => file("text/html", LOGIN_PAGE),
        None => StatusCode::UNAUTHORIZED.into_response(),
    }
}

/// Secret number of the session.
fn session(headers: &HeaderMap) -> Option<&str> {
    let cookies = headers.get(header::COOKIE)?.to_str().ok()?;
    cookies
        .split(';')
        .find_map(|cookie| cookie.trim().strip_prefix(COOKIE)?.strip_prefix('='))
}

fn is_same_site(headers: &HeaderMap) -> bool {
    let Some(host) = headers.get(header::HOST) else {
        return false;
    };
    headers
        .get(header::ORIGIN)
        .is_none_or(|origin| origin.as_bytes().strip_prefix(b"https://") == Some(host.as_bytes()))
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

async fn instance(State(site): State<Site>) -> String {
    site.shared.instance.clone()
}

/// A document of the user guide.
async fn guide_page(UrlPath(name): UrlPath<String>) -> Response {
    match guide::page(&name) {
        Some(page) => file("text/html", page),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

/// The PDF or JSON file of a report.
async fn report(State(site): State<Site>, UrlPath(name): UrlPath<String>) -> Response {
    match site.shared.reports.file(&name) {
        Some((content_type, data)) => attachment(&name, content_type, data),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

/// The minutes of the last 24 hours. Only a page that shows them requests them.
async fn history(State(site): State<Site>) -> Response {
    const LONGEST_TIME: Duration = Duration::from_secs(10);
    let (answer, mut text) = tokio::sync::mpsc::channel(1);
    if site
        .shared
        .commands
        .send(Command::LongHistory { answer })
        .is_err()
    {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    match tokio::time::timeout(LONGEST_TIME, text.recv()).await {
        Ok(Some(text)) => file("application/json", text),
        _ => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
}

async fn log(State(site): State<Site>, UrlPath(name): UrlPath<String>) -> Response {
    match site.shared.logs.read(&name) {
        Some(data) => attachment(&name, "text/csv; charset=utf-8", data),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

/// The file can be larger than the memory, thus it goes to the browser in small parts.
async fn recording(State(site): State<Site>, UrlPath(name): UrlPath<String>) -> Response {
    let Some(path) = site.shared.recordings.path(&name) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Ok(file) = tokio::fs::File::open(path).await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let content_type = match name.rsplit_once('.') {
        Some((_, "opus")) => "audio/ogg",
        Some((_, "flac")) => "audio/flac",
        Some((_, "wav")) => "audio/wav",
        _ => "application/octet-stream",
    };
    let parts = futures_util::stream::try_unfold(file, |mut file| async move {
        let mut part = vec![0; 1 << 18];
        let count = file.read(&mut part).await?;
        part.truncate(count);
        Ok::<_, std::io::Error>((count > 0).then_some((part, file)))
    });
    attachment(&name, content_type, Body::from_stream(parts))
}

/// A file that the browser stores. The name must have only simple characters.
fn attachment(name: &str, content_type: &'static str, data: impl IntoResponse) -> Response {
    let headers = [
        (header::CONTENT_TYPE, content_type.to_owned()),
        (header::CACHE_CONTROL, "no-store".to_owned()),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_owned()),
        (
            header::CONTENT_DISPOSITION,
            format!("attachment; filename=\"{name}\""),
        ),
    ];
    (headers, data).into_response()
}

/// Time for a person, for example "30 s" or "4 minutes".
fn wait_text(wait: Duration) -> String {
    let seconds = wait.as_secs_f64().ceil() as u64;
    if seconds <= 90 {
        format!("{seconds} s")
    } else {
        format!("{} minutes", seconds.div_ceil(60))
    }
}

fn refuse(refusal: Refusal) -> Response {
    // The page counts the seconds until the next attempt.
    let delayed = |status: StatusCode, wait: Duration, text: String| {
        let seconds = wait.as_secs_f64().ceil().to_string();
        (status, [(header::RETRY_AFTER, seconds)], text).into_response()
    };
    match refusal {
        Refusal::NoPassword => (
            StatusCode::CONFLICT,
            "There is no password. Stop the program and use this command in the terminal: \
             desvio75 remote",
        )
            .into_response(),
        Refusal::WrongPassword(wait) => {
            let text = wait_text(wait);
            let text = format!("The password is not correct. Wait for {text}, then try again.");
            delayed(StatusCode::UNAUTHORIZED, wait, text)
        }
        Refusal::Wait(wait) => {
            let text = wait_text(wait);
            let text = format!("After a wrong password, you must wait. Try again in {text}.");
            delayed(StatusCode::TOO_MANY_REQUESTS, wait, text)
        }
        Refusal::OnlyView => {
            (StatusCode::FORBIDDEN, "This password permits only to look.").into_response()
        }
        Refusal::NoToken => (
            StatusCode::INTERNAL_SERVER_ERROR,
            "The system supplies no random numbers.",
        )
            .into_response(),
    }
}

fn failure(error: impl ToString) -> Response {
    (StatusCode::UNPROCESSABLE_ENTITY, error.to_string()).into_response()
}

async fn log_in(
    State(site): State<Site>,
    ConnectInfo(Peer(address)): ConnectInfo<Peer>,
    body: Bytes,
) -> Response {
    let Ok(Login { password }) = serde_json::from_slice(&body) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    match site.shared.access.log_in(address, password).await {
        Ok(token) => {
            let seconds = Access::SESSION.as_secs();
            let cookie = format!(
                "{COOKIE}={token}; Path=/; Max-Age={seconds}; HttpOnly; Secure; SameSite=Strict"
            );
            [(header::SET_COOKIE, cookie)].into_response()
        }
        Err(refusal) => refuse(refusal),
    }
}

async fn log_out(State(site): State<Site>, headers: HeaderMap) {
    if let Some(token) = session(&headers) {
        site.shared.access.log_out(token);
    }
}

/// The answer must go to the browser before the restart.
fn restart_soon(shared: Arc<Shared>) {
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(300)).await;
        shared.restart.notify_one();
    });
}

async fn restart(State(site): State<Site>) {
    restart_soon(site.shared);
}

/// An update needs the password again, also on this computer.
async fn permit_update(
    State(site): State<Site>,
    ConnectInfo(Peer(address)): ConnectInfo<Peer>,
    body: Bytes,
) -> Response {
    let Ok(Login { password }) = serde_json::from_slice(&body) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    match site.shared.access.permit_update(address, password).await {
        Ok(token) => token.into_response(),
        Err(refusal) => refuse(refusal),
    }
}

/// Receives, checks and starts a new version. The answer is its version number.
async fn update(State(site): State<Site>, headers: HeaderMap, body: Body) -> Response {
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok()?.strip_prefix("Bearer "));
    let shared = site.shared;
    if !token.is_some_and(|token| shared.access.take_update_permit(token)) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    // Only one update at a time.
    let Ok(mut previous) = shared.previous.try_lock() else {
        return failure("There is a different update now.");
    };
    if previous.is_some() {
        return failure("The program starts again now.");
    }
    let candidate = shared.program.candidate();
    let result = async {
        receive_file(body, &candidate).await?;
        let version = shared.program.check(&candidate, &shared.settings).await?;
        *previous = Some(shared.program.replace(&candidate)?);
        Ok::<_, Error>(version)
    };
    match result.await {
        Ok(version) => {
            restart_soon(Arc::clone(&shared));
            version.into_response()
        }
        Err(error) => {
            let _ = std::fs::remove_file(&candidate);
            failure(error)
        }
    }
}

async fn receive_file(body: Body, path: &Path) -> Result<(), Error> {
    const MAX_SIZE: usize = 256 << 20;
    // A link in this place must not have an effect on a different file.
    let _ = std::fs::remove_file(path);
    let mut file = File::create_new(path).map_err(|error| {
        format!(
            "The program cannot write into its directory: {}: {error}",
            path.display()
        )
    })?;
    let mut parts = body.into_data_stream();
    let mut size = 0;
    while let Some(part) = parts.next().await {
        let part = part?;
        size += part.len();
        if size > MAX_SIZE {
            return Err("The file is too large.".into());
        }
        file.write_all(&part)?;
    }
    file.sync_all()?;
    Ok(())
}

/// Parts of the condition that a person who can only look does not get: addresses, the names of the
/// receivers of messages, and the directories of the computer. The errors can also contain them.
const PRIVATE_PARTS: [&str; 12] = [
    "/settings_file",
    "/settings_error",
    "/settings/file",
    "/reports_directory",
    "/monitoring/directory",
    "/monitoring/error",
    "/monitoring/results",
    "/monitoring/settings/notify",
    "/recorder/directory",
    "/recorder/error",
    "/remote",
    "/uecp",
];

/// Text for each error, for a person who can only look.
const PUBLIC_ERROR: &str =
    "The program has a problem. The person who operates it can see the reason.";

/// The text for a person who can only look.
fn public_text(text: &str) -> String {
    let Ok(mut value) = serde_json::from_str::<serde_json::Value>(text) else {
        return String::new();
    };
    let error = match value["type"].as_str() {
        Some("state") => {
            for part in PRIVATE_PARTS {
                if let Some(part) = value.pointer_mut(part) {
                    part.take();
                }
            }
            "error"
        }
        Some("error") => "message",
        _ => return value.to_string(),
    };
    if value[error].is_string() {
        value[error] = PUBLIC_ERROR.into();
    }
    value.to_string()
}

async fn connect(
    State(site): State<Site>,
    Extension(role): Extension<Role>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Response {
    const MAX_REQUEST: usize = 65_536;
    // The page on this computer has no session.
    let token = session(&headers).filter(|_| site.hosts.is_none());
    let token = token.map(str::to_owned);
    upgrade
        .max_message_size(MAX_REQUEST)
        .on_upgrade(move |socket| serve_display(socket, site.shared, role, token))
}

/// Removes the display from the lists when the connection ends.
struct Client {
    id: u64,
    shared: Arc<Shared>,
}

impl Client {
    fn new(shared: Arc<Shared>) -> Self {
        Self {
            id: shared.next_client.fetch_add(1, Ordering::Relaxed),
            shared,
        }
    }

    fn subscribe(&self, needs: Needs) {
        let mut list = self
            .shared
            .subscriptions
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if needs == Needs::default() {
            list.remove(&self.id);
        } else {
            list.insert(self.id, needs);
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.subscribe(Needs::default());
    }
}

/// Selects the curves that a display gets.
#[derive(Default)]
struct FrameFilter {
    /// Shortest time between two curves of the same type.
    interval: Duration,
    last: HashMap<Stream, Instant>,
}

impl FrameFilter {
    fn new(per_second: Option<f64>) -> Self {
        /// The curves do not come at regular times.
        const TOLERANCE: f64 = 0.03;
        let interval = per_second.map_or(0.0, |rate| 1.0 / rate - TOLERANCE);
        Self {
            interval: Duration::try_from_secs_f64(interval).unwrap_or_default(),
            last: HashMap::new(),
        }
    }

    fn accepts(&mut self, frame: &Frame) -> bool {
        let last = self.last.get(&frame.stream);
        let is_time = last.is_none_or(|last| last.elapsed() >= self.interval);
        if is_time {
            self.last.insert(frame.stream, Instant::now());
        }
        is_time
    }
}

/// Operates until the page closes, or until the end of its session. `token` is the session, or `None` for
/// the page on this computer.
async fn serve_display(
    mut socket: WebSocket,
    shared: Arc<Shared>,
    role: Role,
    token: Option<String>,
) {
    let mut session_check = tokio::time::interval(SESSION_CHECK);
    let mut messages = shared.messages.subscribe();
    let client = Client::new(shared);
    let mut needs = Needs::default();
    let mut filter = FrameFilter::default();
    if client.shared.commands.send(Command::Refresh).is_err() {
        return;
    }
    if let Some(fingerprint) = &client.shared.fingerprint {
        let text = serde_json::json!({"type": "certificate", "fingerprint": fingerprint});
        let _ = socket
            .send(ws::Message::Text(text.to_string().into()))
            .await;
    }
    let text = serde_json::json!({"type": "access", "can_change": role == Role::Full});
    let _ = socket
        .send(ws::Message::Text(text.to_string().into()))
        .await;
    let has_session = |client: &Client| {
        let access = &client.shared.access;
        let token = token.as_deref();
        token.is_none_or(|token| access.role(token) == Some(role))
    };
    loop {
        tokio::select! {
            _ = session_check.tick() => {
                if !has_session(&client) {
                    return;
                }
            }
            message = messages.recv() => {
                let message = match message {
                    Ok(Message::Text(text)) if role == Role::View => {
                        ws::Message::Text(public_text(&text).into())
                    }
                    Ok(Message::Text(text)) => ws::Message::Text((&*text).into()),
                    Ok(Message::Frame(frame))
                        if needs.streams.contains(&frame.stream)
                            && messages.len() < MAX_WAITING
                            && filter.accepts(&frame) =>
                    {
                        ws::Message::Binary(frame.bytes.clone().into())
                    }
                    Ok(Message::Audio(packet)) if needs.audio == Some(packet.format) => {
                        ws::Message::Binary(packet.bytes.clone().into())
                    }
                    Ok(Message::Frame(_) | Message::Audio(_)) | Err(RecvError::Lagged(_)) => continue,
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
                if !has_session(&client) {
                    return;
                }
                if let Ok(request) = serde_json::from_str::<Subscribe>(&text) {
                    needs.clone_from(&request.subscribe);
                    filter = FrameFilter::new(request.curves_per_second);
                    client.subscribe(request.subscribe);
                } else if role == Role::View {
                    // The page does not send commands with this role.
                } else {
                    let command = serde_json::from_str(&text).unwrap_or_else(|error| Command::Unknown {
                        reason: format!("The program cannot use this request: {error}"),
                    });
                    if client.shared.commands.send(command).is_err() {
                        return;
                    }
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

    #[test]
    fn other_web_sites_have_no_access() {
        let check = |host: &'static str, origin: Option<&'static str>| {
            let mut headers =
                HeaderMap::from_iter([(header::HOST, HeaderValue::from_static(host))]);
            if let Some(origin) = origin {
                headers.insert(header::ORIGIN, HeaderValue::from_static(origin));
            }
            is_same_site(&headers)
        };
        assert!(check("fm.example.com:8074", None));
        assert!(check(
            "fm.example.com:8074",
            Some("https://fm.example.com:8074")
        ));
        assert!(!check(
            "fm.example.com:8074",
            Some("http://fm.example.com:8074")
        ));
        assert!(!check("fm.example.com:8074", Some("https://example.com")));
        assert!(!is_same_site(&HeaderMap::new()));
    }

    #[test]
    fn viewers_get_no_directories_in_errors() {
        let state = serde_json::json!({
            "type": "state", "error": "/private/a", "running": false,
            "monitoring": {"error": "/private/b", "active": [], "results": {"email": {"Err": "x@private"}}},
            "recorder": {"error": "/private/c"},
        });
        let text = public_text(&state.to_string());
        assert!(
            !text.contains("private") && text.contains(PUBLIC_ERROR),
            "{text}"
        );
        let text = public_text(r#"{"type": "error", "message": "/private/d"}"#);
        assert!(
            !text.contains("private") && text.contains(PUBLIC_ERROR),
            "{text}"
        );
        let text = public_text(r#"{"type": "state", "error": null}"#);
        assert!(!text.contains(PUBLIC_ERROR));
    }

    #[test]
    fn session_is_found_in_the_cookies() {
        let headers =
            |text| HeaderMap::from_iter([(header::COOKIE, HeaderValue::from_static(text))]);
        assert_eq!(session(&headers("a=1; mpx_session=23; b=4")), Some("23"));
        assert_eq!(session(&headers("other_mpx_session=23")), None);
        assert_eq!(session(&HeaderMap::new()), None);
    }
}
