//! Sends the events by email, SNMP and syslog.
//!
//! A thread does this, because a slow server must not stop the measurements.

use crate::rules::Event;
use crate::{snmp, syslog};
use lettre::message::Mailbox;
use lettre::message::header::ContentType;
use lettre::transport::smtp::authentication::Credentials;
use lettre::transport::smtp::client::{Tls, TlsParameters};
use lettre::{Message, SmtpTransport, Transport};
use mpx_input::Error;
use serde::{Deserialize, Serialize};
use std::net::{ToSocketAddrs, UdpSocket};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread;
use std::time::{Duration, Instant};

/// Time between two emails, thus many alarms do not make many emails.
const EMAIL_INTERVAL: Duration = Duration::from_secs(60);
/// Alarms at almost the same time are in one email.
const COLLECT_TIME: Duration = Duration::from_secs(5);
const TIMEOUT: Duration = Duration::from_secs(20);
/// Events that wait for the next email. If the server does not operate, the oldest ones are lost.
const MAX_WAITING: usize = 500;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EmailSecurity {
    /// The connection is encrypted from the start, usually with port 465.
    #[default]
    Tls,
    /// The encryption starts after the connection, usually with port 587.
    StartTls,
    /// Without encryption, for a server in the same network. A password is not possible.
    None,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Email {
    pub is_on: bool,
    pub server: String,
    pub port: u16,
    pub security: EmailSecurity,
    pub user: String,
    /// Address of the sender.
    pub from: String,
    /// Addresses with commas between them.
    pub to: String,
}

impl Default for Email {
    fn default() -> Self {
        Self {
            is_on: false,
            server: String::new(),
            port: 465,
            security: EmailSecurity::default(),
            user: String::new(),
            from: String::new(),
            to: String::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NotifySettings {
    pub email: Email,
    /// Address and port of the servers. Empty for no messages.
    pub syslog: String,
    pub snmp: String,
    pub snmp_community: String,
}

impl Default for NotifySettings {
    fn default() -> Self {
        Self {
            email: Email::default(),
            syslog: String::new(),
            snmp: String::new(),
            snmp_community: "public".to_owned(),
        }
    }
}

/// Adds the usual port if there is none.
fn with_port(address: &str, port: u16) -> String {
    let has_port = match address.rsplit_once(':') {
        // An IPv6 address without brackets has no port.
        Some((host, port)) => {
            port.parse::<u16>().is_ok() && (!host.contains(':') || host.ends_with(']'))
        }
        None => false,
    };
    if has_port {
        address.to_owned()
    } else if address.contains(':') && !address.starts_with('[') {
        format!("[{address}]:{port}")
    } else {
        format!("{address}:{port}")
    }
}

impl NotifySettings {
    pub fn check(&self) -> Result<(), Error> {
        const MAX_TEXT: usize = 300;
        let email = &self.email;
        let texts = [
            &email.server,
            &email.user,
            &email.from,
            &email.to,
            &self.syslog,
            &self.snmp,
            &self.snmp_community,
        ];
        if texts.iter().any(|text| text.chars().count() > MAX_TEXT) {
            return Err(format!("a text can have {MAX_TEXT} characters or less").into());
        }
        if email.is_on {
            if email.server.is_empty() {
                return Err("the email needs a server".into());
            }
            if email.security == EmailSecurity::None && !email.user.is_empty() {
                return Err("a password needs an encrypted connection to the email server".into());
            }
            self.compose("", "")?;
        }
        Ok(())
    }

    fn compose(&self, subject: &str, body: &str) -> Result<Message, Error> {
        let address = |text: &str| -> Result<Mailbox, Error> {
            let text = text.trim();
            let error = |error| format!("the email address '{text}' is not correct: {error}");
            Ok(text.parse().map_err(error)?)
        };
        let mut message = Message::builder()
            .from(address(&self.email.from)?)
            .subject(subject)
            .date_now();
        for to in self.email.to.split(',') {
            message = message.to(address(to)?);
        }
        Ok(message
            .header(ContentType::TEXT_PLAIN)
            .body(body.to_owned())?)
    }

    fn send_email(&self, password: &str, events: &[Event]) -> Result<(), Error> {
        let Some(last) = events.last() else {
            return Ok(());
        };
        let subject = if let [event] = events {
            let kind = if event.is_start { "Alarm" } else { "End" };
            format!("{kind}: {}", event.text)
        } else {
            format!("{} alarm messages, last: {}", events.len(), last.text)
        };
        let lines: Vec<String> = events
            .iter()
            .map(|event| {
                let time = event.time.strftime("%Y-%m-%d %H:%M:%S %:z");
                let kind = if event.is_start { "ALARM" } else { "END" };
                format!("{time}  {kind}  {}", event.text)
            })
            .collect();
        let message = self.compose(&subject, &lines.join("\r\n"))?;
        let email = &self.email;
        let parameters = || TlsParameters::new_rustls(email.server.clone());
        let tls = match email.security {
            EmailSecurity::Tls => Tls::Wrapper(parameters()?),
            EmailSecurity::StartTls => Tls::Required(parameters()?),
            EmailSecurity::None => Tls::None,
        };
        let mut transport = SmtpTransport::builder_dangerous(&email.server)
            .port(email.port)
            .tls(tls)
            .timeout(Some(TIMEOUT));
        if !email.user.is_empty() {
            let user = email.user.clone();
            transport = transport.credentials(Credentials::new(user, password.to_owned()));
        }
        transport.build().send(&message)?;
        Ok(())
    }
}

fn send_udp(address: &str, port: u16, data: &[u8]) -> Result<(), Error> {
    let address = with_port(address, port)
        .to_socket_addrs()?
        .next()
        .ok_or("the address was not found")?;
    let local = if address.is_ipv4() {
        "0.0.0.0:0"
    } else {
        "[::]:0"
    };
    UdpSocket::bind(local)?.send_to(data, address)?;
    Ok(())
}

/// Result of the last message of each type. The text is the error.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct NotifyResult {
    pub email: Option<Result<(), String>>,
    pub syslog: Option<Result<(), String>>,
    pub snmp: Option<Result<(), String>>,
}

enum Request {
    Settings(Box<NotifySettings>, String),
    Event(Box<Event>),
}

/// Sends the events in a separate thread. The thread ends some time after this value.
pub struct Notifier {
    requests: Sender<Request>,
    results: Receiver<NotifyResult>,
}

impl Notifier {
    pub fn new(settings: NotifySettings, password: String) -> Result<Self, Error> {
        let (requests, receiver) = channel();
        let (sender, results) = channel();
        let worker = Worker {
            settings,
            password,
            host: host_name(),
            start: Instant::now(),
            count: 0,
            waiting: Vec::new(),
            next_email: Instant::now(),
            result: NotifyResult::default(),
            sender,
        };
        thread::Builder::new()
            .name("alarms".to_owned())
            .spawn(move || worker.run(&receiver))?;
        Ok(Self { requests, results })
    }

    pub fn change(&self, settings: NotifySettings, password: String) {
        let _ = self
            .requests
            .send(Request::Settings(Box::new(settings), password));
    }

    pub fn send(&self, event: Event) {
        let _ = self.requests.send(Request::Event(Box::new(event)));
    }

    /// `None` if there is no new result.
    pub fn result(&self) -> Option<NotifyResult> {
        self.results.try_iter().last()
    }
}

/// Name of this computer for syslog, which permits no spaces.
fn host_name() -> String {
    let name = lettre::transport::smtp::extension::ClientId::default().to_string();
    let is_correct = !name.is_empty() && name.chars().all(|c| c.is_ascii_graphic());
    if is_correct { name } else { "-".to_owned() }
}

struct Worker {
    settings: NotifySettings,
    password: String,
    host: String,
    start: Instant,
    /// Number of SNMP messages.
    count: u32,
    /// Events for the next email.
    waiting: Vec<Event>,
    next_email: Instant,
    result: NotifyResult,
    sender: Sender<NotifyResult>,
}

impl Worker {
    fn run(mut self, requests: &Receiver<Request>) {
        const LONG: Duration = Duration::from_secs(3600);
        loop {
            let wait = if self.waiting.is_empty() {
                LONG
            } else {
                self.next_email.saturating_duration_since(Instant::now())
            };
            match requests.recv_timeout(wait) {
                Ok(Request::Settings(settings, password)) => {
                    (self.settings, self.password) = (*settings, password);
                }
                Ok(Request::Event(event)) => self.send(*event),
                Err(RecvTimeoutError::Timeout) => self.send_waiting(),
                Err(RecvTimeoutError::Disconnected) => {
                    self.send_waiting();
                    return;
                }
            }
        }
    }

    fn send(&mut self, event: Event) {
        let settings = &self.settings;
        let text = |result: Result<(), Error>| Some(result.map_err(|error| error.to_string()));
        if !settings.syslog.is_empty() {
            let message = syslog::message(&self.host, &event);
            self.result.syslog = text(send_udp(&settings.syslog, 514, message.as_bytes()));
        }
        if !settings.snmp.is_empty() {
            self.count += 1;
            let up_time = (self.start.elapsed().as_millis() / 10) as u32;
            let message = snmp::trap(&settings.snmp_community, self.count, up_time, &event);
            self.result.snmp = text(send_udp(&settings.snmp, 162, &message));
        }
        if settings.email.is_on {
            if self.waiting.is_empty() {
                self.next_email = self.next_email.max(Instant::now() + COLLECT_TIME);
            }
            if self.waiting.len() == MAX_WAITING {
                self.waiting.remove(0);
            }
            self.waiting.push(event);
        }
        let _ = self.sender.send(self.result.clone());
    }

    /// After an error, the events wait for the next attempt.
    fn send_waiting(&mut self) {
        if !self.settings.email.is_on {
            self.waiting.clear();
        }
        if self.waiting.is_empty() {
            return;
        }
        let result = self.settings.send_email(&self.password, &self.waiting);
        self.next_email = Instant::now() + EMAIL_INTERVAL;
        if result.is_ok() {
            self.waiting.clear();
        }
        self.result.email = Some(result.map_err(|error| error.to_string()));
        let _ = self.sender.send(self.result.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::{AlarmKind, Station};
    use jiff::ZonedDateTime;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::thread::JoinHandle;

    fn event(text: &str) -> Event {
        Event {
            time: ZonedDateTime::now(),
            is_start: true,
            kind: AlarmKind::Peak,
            station: Station {
                frequency_mhz: 104.5,
                name: "TEST".to_owned(),
            },
            text: text.to_owned(),
        }
    }

    fn settings(port: u16, security: EmailSecurity) -> NotifySettings {
        NotifySettings {
            email: Email {
                is_on: true,
                server: "127.0.0.1".to_owned(),
                port,
                security,
                from: "a@mail.example".to_owned(),
                to: "b@mail.example, c@mail.example".to_owned(),
                ..Default::default()
            },
            ..Default::default()
        }
    }

    /// A small SMTP server for one email. Gives all lines of the client.
    fn server() -> (u16, JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let thread = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let lines = BufReader::new(stream.try_clone().unwrap()).lines();
            stream.write_all(b"220 test\r\n").unwrap();
            let mut received = Vec::new();
            let mut is_data = false;
            for line in lines.map_while(Result::ok) {
                let answer = match line.as_str() {
                    "." => "250 accepted",
                    "DATA" => "354 send the data",
                    "QUIT" => "221 end",
                    _ => "250 OK",
                };
                is_data = (is_data || line == "DATA") && line != ".";
                if !is_data || line == "DATA" {
                    stream
                        .write_all(format!("{answer}\r\n").as_bytes())
                        .unwrap();
                }
                received.push(line);
            }
            received
        });
        (port, thread)
    }

    #[test]
    fn email_contains_all_events() {
        let (port, server) = server();
        let events = [event("first\r\nBcc: x@mail.example"), event("second")];
        settings(port, EmailSecurity::None)
            .send_email("", &events)
            .unwrap();
        let lines = server.join().unwrap();
        let has = |text: &str| lines.iter().any(|line| line.contains(text));
        assert!(has("RCPT TO:<b@mail.example>") && has("RCPT TO:<c@mail.example>"));
        assert!(has("Subject: 2 alarm messages, last: second"));
        assert!(has("ALARM  second"));
        assert!(!has("RCPT TO:<x@mail.example>"));
        // One event is also the subject. It must not make a new line in the header.
        let (port, server) = self::server();
        settings(port, EmailSecurity::None)
            .send_email("", &events[..1])
            .unwrap();
        let lines = server.join().unwrap();
        let body = lines.iter().position(String::is_empty).unwrap();
        assert!(!lines[..body].iter().any(|line| line.starts_with("Bcc")));
    }

    /// A server without encryption must not get the password.
    #[test]
    fn email_needs_the_selected_encryption() {
        let (port, server) = server();
        let mut settings = settings(port, EmailSecurity::StartTls);
        settings.email.user = "user".to_owned();
        assert!(settings.check().is_ok());
        assert!(settings.send_email("secret", &[event("x")]).is_err());
        let lines = server.join().unwrap();
        assert!(!lines.iter().any(|line| line.contains("AUTH")));
        settings.email.security = EmailSecurity::None;
        assert!(settings.check().is_err());
    }

    #[test]
    fn addresses_get_the_usual_port() {
        for (address, expected) in [
            ("192.168.1.5", "192.168.1.5:514"),
            ("log.example:1514", "log.example:1514"),
            ("fe80::1", "[fe80::1]:514"),
            ("[fe80::1]", "[fe80::1]:514"),
            ("[fe80::1]:99", "[fe80::1]:99"),
        ] {
            assert_eq!(with_port(address, 514), expected);
        }
    }
}
