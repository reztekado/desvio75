//! Access from other computers: password, certificate and encrypted connections.

use aws_lc_rs::rand::{SecureRandom, SystemRandom};
use aws_lc_rs::{digest, pbkdf2};
use axum::extract::connect_info::{ConnectInfo, Connected};
use axum::serve::IncomingStream;
use axum::{Extension, Router};
use hyper::server::conn::http1;
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::service::TowerToHyperService;
use mpx_input::Error;
use rustls::ServerConfig;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use serde::{Deserialize, Serialize};
use socket2::{Domain, Socket, Type};
use std::collections::HashMap;
use std::convert::Infallible;
use std::fmt::Write;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc};
use tokio_rustls::TlsAcceptor;
use tokio_rustls::server::TlsStream;

const DEFAULT_PORT: u16 = 8074;

/// Settings on the web page.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RemoteSettings {
    pub enabled: bool,
    pub port: u16,
    /// Files in the PEM format. `None` for the certificate that the program made.
    pub certificate_file: Option<PathBuf>,
    pub key_file: Option<PathBuf>,
}

impl Default for RemoteSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            port: DEFAULT_PORT,
            certificate_file: None,
            key_file: None,
        }
    }
}

/// Stored data of the remote access. The web page gets only [`Remote::status`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Remote {
    pub settings: RemoteSettings,
    password: Option<PasswordHash>,
    /// Password for persons who can only look.
    view_password: Option<PasswordHash>,
    /// Certificate that the program made.
    identity: Option<Identity>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Identity {
    certificate: String,
    key: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PasswordHash {
    iterations: NonZeroU32,
    /// Hexadecimal numbers.
    salt: String,
    hash: String,
}

/// Data for the web page.
#[derive(Serialize)]
pub struct RemoteStatus<'a> {
    settings: &'a RemoteSettings,
    has_password: bool,
    has_view_password: bool,
}

/// The certificate, ready to use.
pub struct Certificate {
    pub config: Arc<ServerConfig>,
    /// SHA-256 of the certificate, as browsers show it.
    pub fingerprint: String,
}

impl PasswordHash {
    /// Recommendation of OWASP for PBKDF2 with SHA-256.
    const ITERATIONS: NonZeroU32 = NonZeroU32::new(600_000).unwrap();
    const ALGORITHM: pbkdf2::Algorithm = pbkdf2::PBKDF2_HMAC_SHA256;

    fn new(password: &str) -> Result<Self, Error> {
        let salt = random::<16>()?;
        let mut hash = [0; digest::SHA256_OUTPUT_LEN];
        let iterations = Self::ITERATIONS;
        pbkdf2::derive(
            Self::ALGORITHM,
            iterations,
            &salt,
            password.as_bytes(),
            &mut hash,
        );
        Ok(Self {
            iterations,
            salt: hex(&salt),
            hash: hex(&hash),
        })
    }

    /// This is slow, to make attacks difficult.
    fn matches(&self, password: &str) -> bool {
        let (Some(salt), Some(hash)) = (from_hex(&self.salt), from_hex(&self.hash)) else {
            return false;
        };
        let password = password.as_bytes();
        pbkdf2::verify(Self::ALGORITHM, self.iterations, &salt, password, &hash).is_ok()
    }
}

fn random<const N: usize>() -> Result<[u8; N], Error> {
    let mut bytes = [0; N];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| "the system supplies no random numbers")?;
    Ok(bytes)
}

/// A text that nobody can guess.
pub fn random_text() -> Result<String, Error> {
    Ok(hex(&random::<32>()?))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}

fn from_hex(text: &str) -> Option<Vec<u8>> {
    let digits: Option<Vec<u8>> = text.chars().map(|c| Some(c.to_digit(16)? as u8)).collect();
    let digits = digits?;
    let (pairs, []) = digits.as_chunks::<2>() else {
        return None;
    };
    Some(pairs.iter().map(|[high, low]| high << 4 | low).collect())
}

impl Remote {
    pub fn status(&self) -> RemoteStatus<'_> {
        RemoteStatus {
            settings: &self.settings,
            has_password: self.password.is_some(),
            has_view_password: self.has_view_password(),
        }
    }

    pub fn has_view_password(&self) -> bool {
        self.view_password.is_some()
    }

    pub fn access(&self) -> Access {
        Access::new(self.password.clone(), self.view_password.clone())
    }

    /// Makes the stored value of a new password. `other` is the password for the other role.
    fn new_password(
        password: &str,
        other: Option<&PasswordHash>,
    ) -> Result<Option<PasswordHash>, Error> {
        if password.is_empty() {
            return Err("the password is empty".into());
        }
        if other.is_some_and(|other| other.matches(password)) {
            return Err("the two passwords for the access must be different".into());
        }
        PasswordHash::new(password).map(Some)
    }

    /// Stores the password for persons who can only look. `None` removes it.
    pub fn set_view_password(&mut self, password: Option<&str>) -> Result<(), Error> {
        self.view_password = match password {
            Some(password) => Self::new_password(password, self.password.as_ref())?,
            None => None,
        };
        Ok(())
    }

    /// Stores the password, and makes a certificate if there is none.
    pub fn set_password(&mut self, password: &str) -> Result<(), Error> {
        self.password = Self::new_password(password, self.view_password.as_ref())?;
        if self.identity.is_none() {
            let names = ["localhost".to_owned()];
            let made = rcgen::generate_simple_self_signed(names)?;
            self.identity = Some(Identity {
                certificate: made.cert.pem(),
                key: made.signing_key.serialize_pem(),
            });
        }
        Ok(())
    }

    /// Uses new settings only if the next start is possible with them.
    pub fn change(&mut self, settings: RemoteSettings) -> Result<(), Error> {
        let new = Self {
            settings,
            ..self.clone()
        };
        new.check()?;
        *self = new;
        Ok(())
    }

    pub fn check(&self) -> Result<(), Error> {
        if !self.settings.enabled {
            return Ok(());
        }
        if self.password.is_none() {
            return Err(
                "the remote access needs a password. Stop the program and use this command in \
                 the terminal: desvio75 remote"
                    .into(),
            );
        }
        self.certificate().map(|_| ())
    }

    pub fn certificate(&self) -> Result<Certificate, Error> {
        let read = |path: &Path| {
            std::fs::read(path).map_err(|error| format!("{}: {error}", path.display()))
        };
        let (certificate, key) = match (
            &self.settings.certificate_file,
            &self.settings.key_file,
            &self.identity,
        ) {
            (Some(certificate), Some(key), _) => (read(certificate)?, read(key)?),
            (None, None, Some(identity)) => (
                identity.certificate.clone().into_bytes(),
                identity.key.clone().into_bytes(),
            ),
            (None, None, None) => return Err("there is no certificate".into()),
            _ => return Err("a certificate needs two files: the certificate and its key".into()),
        };
        let chain = CertificateDer::pem_slice_iter(&certificate)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| format!("certificate: {error}"))?;
        let first = chain.first().ok_or("the certificate file is empty")?;
        let print = digest::digest(&digest::SHA256, first);
        let print: Vec<String> = print.as_ref().iter().map(|b| format!("{b:02X}")).collect();
        let key = PrivateKeyDer::from_pem_slice(&key)
            .map_err(|error| format!("key of the certificate: {error}"))?;
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let mut config = ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13])?
            .with_no_client_auth()
            .with_single_cert(chain, key)?;
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        Ok(Certificate {
            config: Arc::new(config),
            fingerprint: print.join(":"),
        })
    }
}

/// Secret numbers that the server gave to browsers. It keeps only their hash values.
struct Tokens {
    lifetime: Duration,
    ends: Mutex<HashMap<[u8; 32], Instant>>,
}

impl Tokens {
    fn new(lifetime: Duration) -> Self {
        Self {
            lifetime,
            ends: Mutex::default(),
        }
    }

    fn key(token: &str) -> [u8; 32] {
        let hash = digest::digest(&digest::SHA256, token.as_bytes());
        hash.as_ref().try_into().unwrap_or_default()
    }

    fn create(&self) -> Result<String, Error> {
        let token = random_text()?;
        let mut ends = self.ends.lock().unwrap_or_else(|e| e.into_inner());
        ends.retain(|_, end| *end > Instant::now());
        ends.insert(Self::key(&token), Instant::now() + self.lifetime);
        Ok(token)
    }

    fn is_valid(&self, token: &str) -> bool {
        let ends = self.ends.lock().unwrap_or_else(|e| e.into_inner());
        ends.get(&Self::key(token))
            .is_some_and(|end| *end > Instant::now())
    }

    /// Removes a token. True if it was valid.
    fn take(&self, token: &str) -> bool {
        let mut ends = self.ends.lock().unwrap_or_else(|e| e.into_inner());
        ends.remove(&Self::key(token))
            .is_some_and(|end| end > Instant::now())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    NoPassword,
    /// The next attempt is possible after this time.
    WrongPassword(Duration),
    /// The address must still wait for this time.
    Wait(Duration),
    /// The password permits only to look.
    OnlyView,
    /// The system cannot make a secret number.
    NoToken,
}

/// Wrong passwords of the addresses. After each one, the address must wait for a longer time.
#[derive(Default)]
struct Attempts(HashMap<IpAddr, Attempt>);

struct Attempt {
    count: u32,
    /// Time of the next permitted attempt.
    next: Instant,
}

impl Attempts {
    /// Waiting time after the first wrong password. Each other one doubles it.
    const FIRST_WAIT: Duration = Duration::from_secs(30);
    /// The program forgets an address that makes no attempt for this time after its waiting time.
    const MEMORY: Duration = Duration::from_secs(86_400);
    /// Highest number of addresses in the list.
    const MAX_ADDRESSES: usize = 10_000;

    /// Counts the attempt before the check, as if the password were wrong. Thus parallel attempts must
    /// also wait. Gives the new waiting time, or the remaining time as an error.
    fn register(&mut self, address: IpAddr, now: Instant) -> Result<Duration, Duration> {
        let address = network(address);
        self.0
            .retain(|_, attempt| now.saturating_duration_since(attempt.next) < Self::MEMORY);
        if self.0.len() >= Self::MAX_ADDRESSES && !self.0.contains_key(&address) {
            let first = self.0.iter().min_by_key(|(_, attempt)| attempt.next);
            if let Some(first) = first.map(|(&address, _)| address) {
                self.0.remove(&first);
            }
        }
        let attempt = self.0.entry(address).or_insert(Attempt {
            count: 0,
            next: now,
        });
        if attempt.next > now {
            return Err(attempt.next - now);
        }
        // More than one year has no additional use.
        let wait = Self::FIRST_WAIT * 2u32.pow(attempt.count.min(20));
        attempt.count += 1;
        attempt.next = now + wait;
        Ok(wait)
    }

    /// The full password was correct.
    fn forget(&mut self, address: IpAddr) {
        self.0.remove(&network(address));
    }

    /// The attempt was the password for looking only. The wrong passwords before it still count, because
    /// a person with this password must not get more attempts for the full password.
    fn withdraw(&mut self, address: IpAddr, now: Instant) {
        if let Some(attempt) = self.0.get_mut(&network(address)) {
            attempt.count = attempt.count.saturating_sub(1);
            attempt.next = now;
        }
    }
}

/// Rights of a page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// Can use all functions.
    Full,
    /// Can only look.
    View,
}

/// Decides who has access.
pub struct Access {
    password: Option<PasswordHash>,
    view_password: Option<PasswordHash>,
    sessions: Tokens,
    view_sessions: Tokens,
    /// Each one permits one update.
    updates: Tokens,
    attempts: Mutex<Attempts>,
    /// Only one check at a time, because each one needs much processor time.
    checking: Semaphore,
}

impl Access {
    pub const SESSION: Duration = Duration::from_secs(7 * 86_400);
    const UPDATE: Duration = Duration::from_secs(300);

    fn new(password: Option<PasswordHash>, view_password: Option<PasswordHash>) -> Self {
        Self {
            password,
            view_password,
            sessions: Tokens::new(Self::SESSION),
            view_sessions: Tokens::new(Self::SESSION),
            updates: Tokens::new(Self::UPDATE),
            attempts: Mutex::default(),
            checking: Semaphore::new(1),
        }
    }

    fn attempts(&self) -> MutexGuard<'_, Attempts> {
        self.attempts.lock().unwrap_or_else(|e| e.into_inner())
    }

    async fn check(&self, address: IpAddr, password: String) -> Result<Role, Refusal> {
        let full = self.password.clone().ok_or(Refusal::NoPassword)?;
        let view = self.view_password.clone();
        let wait = self
            .attempts()
            .register(address, Instant::now())
            .map_err(Refusal::Wait)?;
        let _permit = self.checking.acquire().await;
        let role = tokio::task::spawn_blocking(move || {
            if full.matches(&password) {
                Some(Role::Full)
            } else {
                let is_correct = view.is_some_and(|view| view.matches(&password));
                is_correct.then_some(Role::View)
            }
        });
        let role = role.await.ok().flatten();
        let role = role.ok_or(Refusal::WrongPassword(wait))?;
        match role {
            Role::Full => self.attempts().forget(address),
            Role::View => self.attempts().withdraw(address, Instant::now()),
        }
        Ok(role)
    }

    /// Gives the secret number of a new session.
    pub async fn log_in(&self, address: IpAddr, password: String) -> Result<String, Refusal> {
        let sessions = match self.check(address, password).await? {
            Role::Full => &self.sessions,
            Role::View => &self.view_sessions,
        };
        sessions.create().map_err(|_| Refusal::NoToken)
    }

    /// Rights of a session. `None` if it is not valid.
    pub fn role(&self, token: &str) -> Option<Role> {
        if self.sessions.is_valid(token) {
            Some(Role::Full)
        } else {
            self.view_sessions.is_valid(token).then_some(Role::View)
        }
    }

    pub fn log_out(&self, token: &str) {
        self.sessions.take(token);
        self.view_sessions.take(token);
    }

    /// Gives a secret number that permits one update.
    pub async fn permit_update(
        &self,
        address: IpAddr,
        password: String,
    ) -> Result<String, Refusal> {
        match self.check(address, password).await? {
            Role::Full => self.updates.create().map_err(|_| Refusal::NoToken),
            Role::View => Err(Refusal::OnlyView),
        }
    }

    pub fn take_update_permit(&self, token: &str) -> bool {
        self.updates.take(token)
    }
}

/// One user can have all IPv6 addresses with the same first 64 bits.
fn network(address: IpAddr) -> IpAddr {
    match address.to_canonical() {
        IpAddr::V6(v6) => Ipv6Addr::from_bits(v6.to_bits() & !u128::from(u64::MAX)).into(),
        v4 => v4,
    }
}

/// Address of the browser.
#[derive(Clone, Copy)]
pub struct Peer(pub IpAddr);

impl Connected<IncomingStream<'_, TcpListener>> for Peer {
    fn connect_info(stream: IncomingStream<'_, TcpListener>) -> Self {
        Self(stream.remote_addr().ip())
    }
}

/// Number of the open connections of each address.
#[derive(Clone, Default)]
struct Connections(Arc<Mutex<HashMap<IpAddr, usize>>>);

impl Connections {
    /// One address must not use all connections. A page needs up to 7.
    const MAX: usize = 50;

    /// `None` if the address has too many connections.
    fn open(&self, address: IpAddr) -> Option<Place> {
        let address = network(address);
        let mut counts = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let count = counts.entry(address).or_default();
        (*count < Self::MAX).then(|| {
            *count += 1;
            Place {
                connections: self.clone(),
                address,
            }
        })
    }
}

/// Counts a connection until its end.
struct Place {
    connections: Connections,
    address: IpAddr,
}

impl Drop for Place {
    fn drop(&mut self) {
        let mut counts = self.connections.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(count) = counts.get_mut(&self.address) {
            *count -= 1;
            if *count == 0 {
                counts.remove(&self.address);
            }
        }
    }
}

/// An encrypted connection. The two last values limit the number of connections.
struct Connection {
    stream: TlsStream<TcpStream>,
    _permit: OwnedSemaphorePermit,
    _place: Place,
}

impl AsyncRead for Connection {
    fn poll_read(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_read(context, buffer)
    }
}

impl AsyncWrite for Connection {
    fn poll_write(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        data: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.stream).poll_write(context, data)
    }

    fn poll_flush(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(context)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(context)
    }
}

/// Opens the port for IPv4 and, if the computer has it, for IPv6.
pub fn bind(port: u16) -> Result<Vec<std::net::TcpListener>, Error> {
    let open = |address: SocketAddr| -> io::Result<std::net::TcpListener> {
        let socket = Socket::new(Domain::for_address(address), Type::STREAM, None)?;
        if address.is_ipv6() {
            socket.set_only_v6(true)?;
        }
        // The port is free immediately after a restart. On Windows, this is always so, and the
        // option has a different function.
        #[cfg(unix)]
        socket.set_reuse_address(true)?;
        socket.set_nonblocking(true)?;
        socket.bind(&address.into())?;
        socket.listen(128)?;
        Ok(socket.into())
    };
    let first = open((Ipv4Addr::UNSPECIFIED, port).into())
        .map_err(|error| format!("port {port} for the remote access: {error}"))?;
    let port = first.local_addr()?.port();
    let second = open((Ipv6Addr::UNSPECIFIED, port).into());
    Ok(std::iter::once(first).chain(second).collect())
}

/// Accepts encrypted connections. A slow browser does not stop the others.
pub struct TlsListener {
    connections: mpsc::Receiver<(Connection, SocketAddr)>,
}

impl TlsListener {
    pub fn new(
        listeners: Vec<std::net::TcpListener>,
        config: Arc<ServerConfig>,
    ) -> io::Result<Self> {
        const MAX_CONNECTIONS: usize = 200;
        let permits = Arc::new(Semaphore::new(MAX_CONNECTIONS));
        let places = Connections::default();
        let (sender, connections) = mpsc::channel(1);
        for listener in listeners {
            let listener = TcpListener::from_std(listener)?;
            let acceptor = TlsAcceptor::from(Arc::clone(&config));
            tokio::spawn(accept_all(
                listener,
                acceptor,
                Arc::clone(&permits),
                places.clone(),
                sender.clone(),
            ));
        }
        Ok(Self { connections })
    }

    /// Answers the requests of all connections. A connection ends if it sends no complete request header
    /// for some time. This has no effect on a WebSocket.
    pub async fn serve(mut self, router: Router) -> Infallible {
        const IDLE: Duration = Duration::from_secs(30);
        while let Some((connection, address)) = self.connections.recv().await {
            let router = router
                .clone()
                .layer(Extension(ConnectInfo(Peer(address.ip()))));
            tokio::spawn(
                http1::Builder::new()
                    .timer(TokioTimer::new())
                    .header_read_timeout(IDLE)
                    .serve_connection(TokioIo::new(connection), TowerToHyperService::new(router))
                    .with_upgrades(),
            );
        }
        std::future::pending().await
    }
}

async fn accept_all(
    listener: TcpListener,
    acceptor: TlsAcceptor,
    permits: Arc<Semaphore>,
    places: Connections,
    sender: mpsc::Sender<(Connection, SocketAddr)>,
) {
    const HANDSHAKE: Duration = Duration::from_secs(10);
    while let Ok(permit) = Arc::clone(&permits).acquire_owned().await {
        let (stream, address) = match listener.accept().await {
            Ok(accepted) => accepted,
            Err(_) => {
                // For example, there are too many open files.
                tokio::time::sleep(Duration::from_secs(1)).await;
                continue;
            }
        };
        let Some(place) = places.open(address.ip()) else {
            continue;
        };
        // Each audio packet must go immediately.
        let _ = stream.set_nodelay(true);
        let (acceptor, sender) = (acceptor.clone(), sender.clone());
        tokio::spawn(async move {
            let handshake = tokio::time::timeout(HANDSHAKE, acceptor.accept(stream));
            if let Ok(Ok(stream)) = handshake.await {
                let connection = Connection {
                    stream,
                    _permit: permit,
                    _place: place,
                };
                let _ = sender.send((connection, address)).await;
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PASSWORD: &str = "correct password";

    fn remote() -> Remote {
        let mut remote = Remote::default();
        remote.set_password(PASSWORD).unwrap();
        remote
    }

    #[test]
    fn remote_access_needs_a_password() {
        let enabled = RemoteSettings {
            enabled: true,
            ..Default::default()
        };
        let mut without = Remote::default();
        assert!(without.change(enabled.clone()).is_err());
        assert_eq!(without, Remote::default());
        assert!(without.set_password("").is_err());
        let mut remote = remote();
        remote.change(enabled.clone()).unwrap();
        assert!(remote.settings.enabled);
        // A certificate that the program cannot read must not stop the next start.
        let missing = RemoteSettings {
            certificate_file: Some("missing.pem".into()),
            key_file: Some("missing.pem".into()),
            ..enabled
        };
        assert!(remote.change(missing).is_err());
        assert_eq!(remote.settings.certificate_file, None);
    }

    #[test]
    fn web_page_gets_no_secrets() {
        let remote = remote();
        let text = serde_json::to_string(&remote.status()).unwrap();
        assert!(
            !text.contains("hash") && !text.contains("PRIVATE"),
            "{text}"
        );
    }

    #[tokio::test]
    async fn sessions_need_the_correct_password() {
        let access = remote().access();
        let [good, bad]: [IpAddr; 2] = ["192.0.2.1", "192.0.2.2"].map(|a| a.parse().unwrap());
        let token = access.log_in(good, PASSWORD.to_owned()).await.unwrap();
        assert_eq!(access.role(&token), Some(Role::Full));
        // A session is no permission for an update.
        assert!(!access.take_update_permit(&token));
        assert_eq!(access.role("0"), None);
        access.log_out(&token);
        assert_eq!(access.role(&token), None);

        let result = access.log_in(bad, "wrong".to_owned()).await;
        assert_eq!(result, Err(Refusal::WrongPassword(Attempts::FIRST_WAIT)));
        let result = access.log_in(bad, PASSWORD.to_owned()).await;
        assert!(matches!(result, Err(Refusal::Wait(_))), "{result:?}");
        // Other addresses still have access.
        let permit = access.permit_update(good, PASSWORD.to_owned()).await;
        let permit = permit.unwrap();
        assert!(access.take_update_permit(&permit));
        assert!(!access.take_update_permit(&permit), "it is valid one time");
    }

    #[tokio::test]
    async fn view_password_has_fewer_rights() {
        const VIEW: &str = "only look";
        let mut remote = remote();
        assert!(remote.set_view_password(Some(PASSWORD)).is_err());
        assert!(remote.set_view_password(Some("")).is_err());
        remote.set_view_password(Some(VIEW)).unwrap();
        assert!(remote.set_password(VIEW).is_err());
        let access = remote.access();
        let address: IpAddr = "192.0.2.1".parse().unwrap();
        let view = access.log_in(address, VIEW.to_owned()).await.unwrap();
        let full = access.log_in(address, PASSWORD.to_owned()).await.unwrap();
        assert_eq!(access.role(&view), Some(Role::View));
        assert_eq!(access.role(&full), Some(Role::Full));
        let permit = access.permit_update(address, VIEW.to_owned()).await;
        assert_eq!(permit, Err(Refusal::OnlyView));
        access.log_out(&view);
        assert_eq!(access.role(&view), None);
        remote.set_view_password(None).unwrap();
        let result = remote.access().log_in(address, VIEW.to_owned()).await;
        assert!(matches!(result, Err(Refusal::WrongPassword(_))));
    }

    #[test]
    fn each_wrong_password_increases_the_waiting_time() {
        let mut attempts = Attempts::default();
        let [a, b]: [IpAddr; 2] = ["192.0.2.1", "192.0.2.2"].map(|a| a.parse().unwrap());
        let second = Duration::from_secs(1);
        let mut now = Instant::now();
        for seconds in [30, 60, 120, 240, 480] {
            let wait = Duration::from_secs(seconds);
            assert_eq!(attempts.register(a, now), Ok(wait));
            // An attempt during this time does not change it.
            assert_eq!(attempts.register(a, now + wait - second), Err(second));
            now += wait;
        }
        // Other addresses do not wait, and a correct password removes the waiting time.
        assert_eq!(attempts.register(b, now), Ok(Attempts::FIRST_WAIT));
        attempts.forget(a);
        assert_eq!(attempts.register(a, now), Ok(Attempts::FIRST_WAIT));
        now += Attempts::FIRST_WAIT + Attempts::MEMORY;
        assert_eq!(attempts.register(a, now), Ok(Attempts::FIRST_WAIT));
        // Very many wrong passwords must not cause an overflow.
        now += Attempts::FIRST_WAIT;
        for _ in 0..40 {
            now += attempts.register(a, now).unwrap();
        }
    }

    #[test]
    fn view_password_does_not_remove_the_waiting_time() {
        let mut attempts = Attempts::default();
        let address: IpAddr = "192.0.2.1".parse().unwrap();
        let mut now = Instant::now();
        for seconds in [30, 60, 120] {
            let wait = Duration::from_secs(seconds);
            assert_eq!(attempts.register(address, now), Ok(wait));
            now += wait;
            // Each login with the view password is possible immediately, but the count stays.
            for _ in 0..2 {
                assert!(attempts.register(address, now).is_ok());
                attempts.withdraw(address, now);
            }
        }
    }

    #[test]
    fn one_address_cannot_use_all_connections() {
        let connections = Connections::default();
        let [a, b]: [IpAddr; 2] = ["192.0.2.1", "192.0.2.2"].map(|a| a.parse().unwrap());
        let mut places: Vec<Place> = (0..Connections::MAX)
            .map(|_| connections.open(a).unwrap())
            .collect();
        assert!(connections.open(a).is_none());
        assert!(connections.open(b).is_some());
        places.pop();
        assert!(connections.open(a).is_some());
        drop(places);
        assert!(connections.0.lock().unwrap().is_empty());
    }

    #[test]
    fn addresses_of_one_network_have_one_limit() {
        let [a, b, c]: [IpAddr; 3] = ["2001:db8::1", "2001:db8::2:3", "2001:db8:0:1::1"]
            .map(|address| network(address.parse().unwrap()));
        assert_eq!(a, b);
        assert_ne!(a, c);
        let mapped: IpAddr = "::ffff:192.0.2.1".parse().unwrap();
        assert_eq!(network(mapped), "192.0.2.1".parse::<IpAddr>().unwrap());
    }
}
