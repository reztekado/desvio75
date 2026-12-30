//! Sends the received RDS data to RDS encoders and other programs.
//!
//! The format is UECP, the Universal Encoder Communication Protocol (EBU SPB 490). An encoder at a
//! different transmitter can thus send the same RDS data.

use jiff::{SignedDuration, Timestamp, tz::Offset};
use mpx_input::Error;
use mpx_meter::rds::{Group, RdsData, encode_text};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream, ToSocketAddrs, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const START: u8 = 0xFE;
const STOP: u8 = 0xFF;
const ESCAPE: u8 = 0xFD;
/// Longest message field of a frame.
const MAX_MESSAGE: usize = 255;

/// Codes of the message elements.
mod code {
    pub const PI: u8 = 0x01;
    pub const PS: u8 = 0x02;
    pub const TA_TP: u8 = 0x03;
    pub const DI: u8 = 0x04;
    pub const MS: u8 = 0x05;
    pub const PTY: u8 = 0x07;
    pub const RADIO_TEXT: u8 = 0x0A;
    pub const CLOCK: u8 = 0x0D;
    pub const AF: u8 = 0x13;
    pub const FREE_FORMAT_GROUP: u8 = 0x24;
    pub const PTYN: u8 = 0x3E;
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Connection {
    /// The program connects to an encoder.
    #[default]
    TcpClient,
    /// Other programs connect to this one.
    TcpServer,
    Udp,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UecpSettings {
    pub is_on: bool,
    pub connection: Connection,
    /// Address and port of the receiver, for a TCP client and for UDP.
    pub address: String,
    /// Port for the TCP server.
    pub port: u16,
    /// Site address from 0 to 1023, and encoder address from 0 to 63. 0 is for all of them.
    pub site: u16,
    pub encoder: u8,
    /// Data set and program service of the encoder. 0 is the present data set and the main service.
    pub data_set: u8,
    pub service: u8,
    /// The program sends all data again after this time in seconds.
    pub repeat: f64,
    /// Also sends the groups that have no own message, for example RadioText Plus and traffic data.
    pub other_groups: bool,
    /// Also sends the alternative frequencies. For a relay transmitter, they are usually wrong.
    pub frequencies: bool,
}

impl Default for UecpSettings {
    fn default() -> Self {
        Self {
            is_on: false,
            connection: Connection::default(),
            address: String::new(),
            port: 4001,
            site: 0,
            encoder: 0,
            data_set: 0,
            service: 0,
            repeat: 10.0,
            other_groups: false,
            frequencies: false,
        }
    }
}

impl UecpSettings {
    pub fn check(&self) -> Result<(), Error> {
        if self.site > 1023 || self.encoder > 63 {
            return Err("the site address ends at 1023, and the encoder address at 63".into());
        }
        if !(1.0..=600.0).contains(&self.repeat) {
            return Err("the repetition time must be from 1 to 600 s".into());
        }
        if self.is_on && self.connection == Connection::TcpServer && self.port == 0 {
            return Err("the port must be from 1 to 65535".into());
        }
        let has_port = self
            .address
            .rsplit_once(':')
            .is_some_and(|(host, port)| !host.is_empty() && port.parse::<u16>().is_ok());
        if self.is_on && self.connection != Connection::TcpServer && !has_port {
            return Err("type the address and the port, for example 192.168.1.20:4001".into());
        }
        Ok(())
    }

    /// One frame with a message field of 255 bytes or less.
    fn frame(&self, sequence: u8, message: &[u8]) -> Vec<u8> {
        let [high, low] = (self.site << 6 | u16::from(self.encoder)).to_be_bytes();
        let mut content = vec![high, low, sequence, message.len() as u8];
        content.extend(message);
        content.extend(checksum(&content).to_be_bytes());
        let mut frame = vec![START];
        for byte in content {
            match byte {
                // The start and the stop byte must not be in the content.
                ESCAPE..=STOP => frame.extend([ESCAPE, byte - ESCAPE]),
                _ => frame.push(byte),
            }
        }
        frame.push(STOP);
        frame
    }

    fn element(&self, code: u8, data: &[u8]) -> Vec<u8> {
        [&[code, self.data_set, self.service], data].concat()
    }

    /// An element with a variable length.
    fn long_element(&self, code: u8, data: &[u8]) -> Vec<u8> {
        let length = data.len() as u8;
        [&[code, self.data_set, self.service, length], data].concat()
    }
}

/// CRC of the CCITT with an inverted result (SPB 490, 2.2.7).
fn checksum(content: &[u8]) -> u16 {
    let mut crc = 0xFFFFu16;
    for byte in content {
        crc ^= u16::from(*byte) << 8;
        for _ in 0..8 {
            let is_set = crc & 0x8000 != 0;
            crc <<= 1;
            if is_set {
                crc ^= 0x1021;
            }
        }
    }
    !crc
}

/// Text with a fixed length. The rest is filled with spaces.
fn fixed_text(text: &str) -> Vec<u8> {
    let mut bytes = encode_text(text);
    bytes.resize(8, b' ');
    bytes
}

/// Date and time in UTC, and the difference of the local time in half hours.
fn clock(time: &str) -> Option<Vec<u8>> {
    let instant: Timestamp = time.parse().ok()?;
    // The text ends with the difference, for example "-03:00".
    let (sign, difference) = time
        .split_at_checked(time.len().checked_sub(6)?)?
        .1
        .split_at(1);
    let (hours, minutes) = difference.split_once(':')?;
    let half_hours = 2 * hours.parse::<u8>().ok()? + minutes.parse::<u8>().ok()? / 30;
    let utc = Offset::UTC.to_datetime(instant.checked_add(SignedDuration::ZERO).ok()?);
    let numbers = [
        utc.year() % 100,
        i16::from(utc.month()),
        i16::from(utc.day()),
        i16::from(utc.hour()),
        i16::from(utc.minute()),
        i16::from(utc.second()),
        0,
    ];
    let mut data = vec![code::CLOCK];
    data.extend(numbers.map(|x| x as u8));
    data.push((half_hours & 31) | if sign == "-" { 32 } else { 0 });
    Some(data)
}

/// Finds the changes of the RDS data, and makes the frames.
#[derive(Default)]
struct Encoder {
    sequence: u8,
    /// Last elements by their code.
    sent: Vec<(u8, Vec<u8>)>,
    last_clock: Option<String>,
    /// Number of the groups until the last call.
    groups: u64,
    /// Time since the last full transmission in seconds.
    since_all: f64,
}

impl Encoder {
    /// All data that have a message, with the text for a changed RadioText.
    fn elements(settings: &UecpSettings, data: &RdsData) -> Vec<(u8, Vec<u8>)> {
        let mut elements = Vec::new();
        let mut add = |code: u8, data: Option<Vec<u8>>| {
            elements.extend(data.map(|data| (code, settings.element(code, &data))));
        };
        add(code::PI, data.pi.map(|pi| pi.to_be_bytes().to_vec()));
        add(code::PS, data.ps.as_deref().map(fixed_text));
        let traffic = data.traffic_program.map(|tp| {
            let ta = data.traffic_announcement.unwrap_or(false);
            vec![u8::from(ta) | u8::from(tp) << 1]
        });
        add(code::TA_TP, traffic);
        add(code::DI, data.decoder_identification.map(|di| vec![di]));
        add(code::MS, data.music.map(|music| vec![u8::from(music)]));
        add(code::PTY, data.pty.map(|pty| vec![pty]));
        add(code::PTYN, data.ptyn.as_deref().map(fixed_text));
        if let Some(text) = &data.radio_text {
            // The first byte: replace the text in the encoder, and send it without an end.
            let text = [vec![0], encode_text(text)].concat();
            elements.push((
                code::RADIO_TEXT,
                settings.long_element(code::RADIO_TEXT, &text),
            ));
        }
        // More frequencies are only possible as separate lists, which the receiver does not keep.
        const MAX_FREQUENCIES: usize = 25;
        let frequencies = &data.alternative_frequencies;
        if settings.frequencies && (1..=MAX_FREQUENCIES).contains(&frequencies.len()) {
            const FILLER: u8 = 205;
            // The start location, and the number of frequencies.
            let mut list = vec![0, 0, 224 + frequencies.len() as u8];
            list.extend(frequencies.iter().map(|&f| (f - 875) as u8));
            // The codes are pairs.
            if frequencies.len().is_multiple_of(2) {
                list.push(FILLER);
            }
            list.push(0);
            elements.push((code::AF, settings.long_element(code::AF, &list)));
        }
        elements
    }

    /// Group without an own message. The encoder sends it one time.
    fn free_group(group: Group) -> Option<Vec<u8>> {
        /// Tuning data, RadioText, clock and the name of the program type.
        const OWN_MESSAGE: [u16; 6] = [0, 1, 4, 5, 8, 20];
        let [_, Some(b), Some(c), Some(d)] = group else {
            return None;
        };
        let kind = b >> 11;
        if OWN_MESSAGE.contains(&kind) {
            return None;
        }
        let ([c1, c2], [d1, d2]) = (c.to_be_bytes(), d.to_be_bytes());
        Some(vec![
            code::FREE_FORMAT_GROUP,
            kind as u8,
            b as u8 & 31,
            c1,
            c2,
            d1,
            d2,
        ])
    }

    /// Frames for new data. `seconds` is the time since the last call. With `all`, the frames have
    /// all data.
    fn update(
        &mut self,
        settings: &UecpSettings,
        data: &RdsData,
        seconds: f64,
        all: bool,
    ) -> Vec<Vec<u8>> {
        self.since_all += seconds;
        let is_full = all || self.since_all >= settings.repeat;
        if is_full {
            self.since_all = 0.0;
        }
        let elements = Self::elements(settings, data);
        let mut messages = Vec::new();
        for (code, element) in &elements {
            let before = self.sent.iter().find(|(c, _)| c == code);
            let is_changed = before.is_none_or(|(_, sent)| sent != element);
            if is_changed && *code == code::RADIO_TEXT && before.is_some() {
                // Receivers remove the old text if the A/B flag changes.
                let mut element = element.clone();
                element[4] |= 1;
                messages.push(element);
            } else if is_changed || is_full {
                messages.push(element.clone());
            }
        }
        self.sent = elements;

        if data.clock_time != self.last_clock {
            self.last_clock.clone_from(&data.clock_time);
            messages.extend(data.clock_time.as_deref().and_then(clock));
        }
        // The number starts again with a new station.
        let new = data.total_groups.saturating_sub(self.groups) as usize;
        self.groups = data.total_groups;
        if settings.other_groups {
            let first = data.last_groups.len().saturating_sub(new);
            let groups = data.last_groups.iter().skip(first);
            messages.extend(groups.filter_map(|&group| Self::free_group(group)));
        }
        self.frames(settings, &messages)
    }

    /// Puts as many messages as possible into each frame.
    fn frames(&mut self, settings: &UecpSettings, messages: &[Vec<u8>]) -> Vec<Vec<u8>> {
        let mut fields: Vec<Vec<u8>> = Vec::new();
        for message in messages {
            match fields.last_mut() {
                Some(field) if field.len() + message.len() <= MAX_MESSAGE => field.extend(message),
                _ => fields.push(message.clone()),
            }
        }
        let number = |field: Vec<u8>| {
            // 0 is for frames without a number.
            self.sequence = self.sequence % 255 + 1;
            settings.frame(self.sequence, &field)
        };
        fields.into_iter().map(number).collect()
    }
}

/// Condition of the connection for the display.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct UecpStatus {
    /// Number of connected programs. `None` for UDP, which has no connections.
    connections: Option<usize>,
    frames: u64,
    error: Option<String>,
}

/// Shared with the thread of the connection.
#[derive(Default)]
struct Shared {
    status: Mutex<UecpStatus>,
    /// A new connection needs all data.
    is_new: AtomicBool,
}

impl Shared {
    fn change(&self, change: impl FnOnce(&mut UecpStatus)) {
        change(&mut self.status.lock().unwrap_or_else(|e| e.into_inner()));
    }
}

/// Active transmission. Its thread ends some time after this value.
struct Link {
    frames: SyncSender<Vec<u8>>,
    shared: Arc<Shared>,
}

impl Link {
    fn start(settings: &UecpSettings) -> Result<Self, Error> {
        /// Frames that can wait. The program removes new ones if there are more.
        const QUEUE: usize = 200;
        let (frames, receiver) = sync_channel(QUEUE);
        let shared = Arc::new(Shared::default());
        let worker = Worker {
            frames: receiver,
            shared: Arc::clone(&shared),
        };
        let address = settings.address.clone();
        let builder = thread::Builder::new().name("uecp".to_owned());
        match settings.connection {
            Connection::TcpClient => builder.spawn(move || worker.connect(&address))?,
            Connection::Udp => builder.spawn(move || worker.send_udp(&address))?,
            Connection::TcpServer => {
                let port = settings.port;
                builder.spawn(move || worker.serve(port))?
            }
        };
        Ok(Self { frames, shared })
    }
}

struct Worker {
    frames: Receiver<Vec<u8>>,
    shared: Arc<Shared>,
}

const TIMEOUT: Duration = Duration::from_secs(3);

/// Prepares a connection. The program ignores all answers.
fn prepare(stream: &TcpStream) -> std::io::Result<()> {
    stream.set_nodelay(true)?;
    stream.set_write_timeout(Some(TIMEOUT))?;
    stream.set_read_timeout(Some(Duration::from_millis(1)))
}

/// Sends a frame. Gives an error if the other side closed the connection.
fn send(stream: &mut TcpStream, frame: &[u8]) -> std::io::Result<()> {
    use std::io::ErrorKind::{TimedOut, WouldBlock};
    match stream.read(&mut [0; 1024]) {
        Ok(0) => return Err(std::io::ErrorKind::ConnectionAborted.into()),
        Err(error) if !matches!(error.kind(), TimedOut | WouldBlock) => return Err(error),
        _ => {}
    }
    stream.write_all(frame)
}

impl Worker {
    /// Next frame, or `None` at the end of the transmission. The inner value is `None` if there is no
    /// frame now.
    fn next(&self) -> Option<Option<Vec<u8>>> {
        match self.frames.recv_timeout(Duration::from_millis(200)) {
            Ok(frame) => Some(Some(frame)),
            Err(RecvTimeoutError::Timeout) => Some(None),
            Err(RecvTimeoutError::Disconnected) => None,
        }
    }

    fn count(&self) {
        self.shared.change(|status| status.frames += 1);
    }

    fn connect(&self, address: &str) {
        const RETRY: Duration = Duration::from_secs(5);
        let mut stream: Option<TcpStream> = None;
        let mut next_attempt = Instant::now();
        while let Some(frame) = self.next() {
            if stream.is_none() && Instant::now() >= next_attempt {
                next_attempt = Instant::now() + RETRY;
                let result = connect_to(address);
                let is_connected = result.is_ok();
                let error = result.as_ref().err().map(ToString::to_string);
                self.shared.change(|status| {
                    status.connections = Some(usize::from(is_connected));
                    status.error = error;
                });
                stream = result.ok();
                if is_connected {
                    // The next frames have all data.
                    self.shared.is_new.store(true, Ordering::Relaxed);
                    continue;
                }
            }
            if let (Some(connection), Some(frame)) = (&mut stream, frame) {
                match send(connection, &frame) {
                    Ok(()) => self.count(),
                    Err(error) => {
                        stream = None;
                        self.shared.change(|status| {
                            status.connections = Some(0);
                            status.error = Some(error.to_string());
                        });
                    }
                }
            }
        }
    }

    /// Opens the port. After a change of the settings, the thread before this one can still use it, thus
    /// more attempts are necessary. `None` at the end of the transmission.
    fn listen(&self, port: u16) -> Option<TcpListener> {
        loop {
            let listener = TcpListener::bind((Ipv4Addr::UNSPECIFIED, port))
                .and_then(|listener| listener.set_nonblocking(true).map(|()| listener));
            match listener {
                Ok(listener) => return Some(listener),
                Err(error) => self.shared.change(|status| {
                    status.error = Some(format!("port {port}: {error}"));
                }),
            }
            // A frame that comes now has no receiver.
            self.next()?;
        }
    }

    fn serve(&self, port: u16) {
        const MAX_CONNECTIONS: usize = 10;
        let mut streams: Vec<TcpStream> = Vec::new();
        let Some(listener) = self.listen(port) else {
            return;
        };
        self.shared.change(|status| {
            status.connections = Some(0);
            status.error = None;
        });
        while let Some(frame) = self.next() {
            while let Ok((stream, _)) = listener.accept() {
                // On Windows, the connection has the mode of the listener.
                let is_ready = stream
                    .set_nonblocking(false)
                    .and_then(|()| prepare(&stream));
                if streams.len() < MAX_CONNECTIONS && is_ready.is_ok() {
                    streams.push(stream);
                    self.shared.is_new.store(true, Ordering::Relaxed);
                }
            }
            if let Some(frame) = frame {
                streams.retain_mut(|stream| send(stream, &frame).is_ok());
                if !streams.is_empty() {
                    self.count();
                }
            }
            let count = streams.len();
            self.shared
                .change(|status| status.connections = Some(count));
        }
    }

    fn send_udp(&self, address: &str) {
        while let Some(frame) = self.next() {
            let Some(frame) = frame else { continue };
            match send_datagram(address, &frame) {
                Ok(()) => {
                    self.count();
                    self.shared.change(|status| status.error = None);
                }
                Err(error) => self
                    .shared
                    .change(|status| status.error = Some(error.to_string())),
            }
        }
    }
}

fn connect_to(address: &str) -> Result<TcpStream, Error> {
    let mut last = "the address was not found".into();
    for address in address.to_socket_addrs()? {
        match TcpStream::connect_timeout(&address, TIMEOUT) {
            Ok(stream) => {
                prepare(&stream)?;
                return Ok(stream);
            }
            Err(error) => last = Error::from(error),
        }
    }
    Err(last)
}

fn send_datagram(address: &str, data: &[u8]) -> Result<(), Error> {
    let address = address.to_socket_addrs()?.next();
    let address = address.ok_or("the address was not found")?;
    let local = if address.is_ipv4() {
        "0.0.0.0:0"
    } else {
        "[::]:0"
    };
    UdpSocket::bind(local)?.send_to(data, address)?;
    Ok(())
}

/// Sends the RDS data of the active station.
#[derive(Default)]
pub struct Uecp {
    link: Option<Link>,
    encoder: Encoder,
    /// Error of the start.
    error: Option<String>,
}

impl Uecp {
    /// Uses new settings.
    pub fn start(&mut self, settings: &UecpSettings) {
        self.link = None;
        self.encoder = Encoder::default();
        self.error = None;
        if settings.is_on {
            match Link::start(settings) {
                Ok(link) => self.link = Some(link),
                Err(error) => self.error = Some(error.to_string()),
            }
        }
    }

    pub fn status(&self) -> UecpStatus {
        let link = self.link.as_ref();
        let mut status = link.map_or_else(UecpStatus::default, |link| {
            let status = link.shared.status.lock();
            status.unwrap_or_else(|e| e.into_inner()).clone()
        });
        status.error = status.error.or(self.error.clone());
        status
    }

    /// Sends new data. `seconds` is the time since the last call.
    pub fn update(&mut self, settings: &UecpSettings, data: &RdsData, seconds: f64) {
        let Some(link) = &self.link else {
            return;
        };
        let all = link.shared.is_new.swap(false, Ordering::Relaxed);
        for frame in self.encoder.update(settings, data, seconds, all) {
            // With a slow connection, the next full transmission has the lost data.
            let _ = link.frames.try_send(frame);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SETTINGS: fn() -> UecpSettings = || UecpSettings {
        service: 2,
        frequencies: true,
        ..Default::default()
    };

    /// Reads a frame as a receiver does. Gives the address, the number and the message.
    fn decode(frame: &[u8]) -> (u16, u8, Vec<u8>) {
        assert_eq!((frame[0], frame[frame.len() - 1]), (0xFE, 0xFF));
        let mut content = Vec::new();
        let mut bytes = frame[1..frame.len() - 1].iter();
        while let Some(&byte) = bytes.next() {
            assert!(byte < 0xFE);
            content.push(match byte {
                0xFD => 0xFD + bytes.next().unwrap(),
                _ => byte,
            });
        }
        let (content, crc) = content.split_at(content.len() - 2);
        assert_eq!(crc, checksum(content).to_be_bytes());
        assert_eq!(usize::from(content[3]), content.len() - 4);
        let address = u16::from_be_bytes([content[0], content[1]]);
        (address, content[2], content[4..].to_vec())
    }

    #[test]
    fn frame_has_the_correct_structure() {
        // The check value of this CRC in the catalog of CRC algorithms (CRC-16/GENIBUS).
        assert_eq!(checksum(b"123456789"), 0xD64E);
        let settings = UecpSettings {
            site: 0x3FF,
            encoder: 0x3E,
            ..Default::default()
        };
        let message = [0x24, 0x06, 0x00, 0xFD, 0xFE, 0xFF, 0x12];
        let frame = settings.frame(7, &message);
        assert_eq!(frame[..7], [0xFE, 0xFD, 0x02, 0xFD, 0x01, 7, 7]);
        assert_eq!(decode(&frame), (0xFFFE, 7, message.to_vec()));
    }

    /// These are the examples in SPB 490, chapter 3.3.
    #[test]
    fn elements_agree_with_the_examples_of_the_standard() {
        let mut data = RdsData::default();
        data.pi = Some(0xC201);
        data.ps = Some("RADIO 1".to_owned());
        data.decoder_identification = Some(1);
        data.traffic_program = Some(true);
        data.music = Some(true);
        data.pty = Some(8);
        data.ptyn = Some("Football".to_owned());
        data.radio_text = Some("RDS".to_owned());
        data.alternative_frequencies = [896, 914].into();
        let elements = Encoder::elements(&SETTINGS(), &data);
        let elements: Vec<Vec<u8>> = elements.into_iter().map(|(_, element)| element).collect();
        let expected: [&[u8]; 9] = [
            &[0x01, 0, 2, 0xC2, 0x01],
            &[0x02, 0, 2, 0x52, 0x41, 0x44, 0x49, 0x4F, 0x20, 0x31, 0x20],
            &[0x03, 0, 2, 0x02],
            &[0x04, 0, 2, 0x01],
            &[0x05, 0, 2, 0x01],
            &[0x07, 0, 2, 0x08],
            &[0x3E, 0, 2, 0x46, 0x6F, 0x6F, 0x74, 0x62, 0x61, 0x6C, 0x6C],
            &[0x0A, 0, 2, 0x04, 0x00, 0x52, 0x44, 0x53],
            &[0x13, 0, 2, 0x07, 0, 0, 0xE2, 0x15, 0x27, 0xCD, 0x00],
        ];
        assert_eq!(elements, expected);
        // The example has a time with 33.15 s.
        let time = clock("1992-09-12T11:18:33+01:00").unwrap();
        assert_eq!(time, [0x0D, 0x5C, 9, 0x0C, 0x0A, 0x12, 0x21, 0, 2]);
        let time = clock("2026-12-31T22:00-03:00").unwrap();
        assert_eq!(time, [0x0D, 27, 1, 1, 1, 0, 0, 0, 32 | 6]);
        let group = [Some(0xC201), Some(0x380C), Some(0), Some(0xABDE)];
        let element = [0x24, 0x07, 0x0C, 0x00, 0x00, 0xAB, 0xDE];
        assert_eq!(Encoder::free_group(group).unwrap(), element);
        // The station name has its own message.
        let group = [Some(0xC201), Some(0x0408), Some(0), Some(0)];
        assert_eq!(Encoder::free_group(group), None);
    }

    #[test]
    fn only_changes_are_sent_between_two_repetitions() {
        let settings = UecpSettings {
            other_groups: true,
            ..Default::default()
        };
        let mut data = RdsData::default();
        data.pi = Some(1);
        data.radio_text = Some("One \u{e1}".to_owned());
        let mut encoder = Encoder::default();
        let mut messages = |data: &RdsData, seconds| -> Vec<Vec<u8>> {
            let frames = encoder.update(&settings, data, seconds, false);
            frames.iter().map(|frame| decode(frame).2).collect()
        };
        let pi = [1, 0, 0, 0, 1];
        let text = [&[0x0A, 0, 0, 6, 0][..], b"One \x80"].concat();
        assert_eq!(messages(&data, 0.1), [[&pi[..], &text].concat()]);
        assert!(messages(&data, 5.0).is_empty());
        // A new text changes the A/B flag, but its repetition does not.
        data.radio_text = Some("Two".to_owned());
        assert_eq!(messages(&data, 0.1), [b"\x0A\0\0\x04\x01Two"]);
        let all = [&pi[..], b"\x0A\0\0\x04\0Two"].concat();
        assert_eq!(messages(&data, 5.0), [all]);
        // Each group is sent one time.
        data.last_groups = vec![[Some(1), Some(0xB000), Some(2), Some(3)]; 5].into();
        data.total_groups = 2;
        let group = [0x24, 22, 0, 0, 2, 0, 3];
        assert_eq!(messages(&data, 0.1), [[group, group].concat()]);
        assert!(messages(&data, 0.1).is_empty());
    }

    #[test]
    fn wrong_settings_are_rejected() {
        let check = |change: fn(&mut UecpSettings)| {
            let mut settings = UecpSettings {
                is_on: true,
                address: "encoder.example:4001".to_owned(),
                ..Default::default()
            };
            change(&mut settings);
            settings.check().is_ok()
        };
        assert!(check(|_| {}) && check(|s| s.address = "[::1]:5000".to_owned()));
        assert!(!check(|s| s.address = "192.168.1.5".to_owned()));
        assert!(!check(|s| s.site = 1024) && !check(|s| s.encoder = 64));
        assert!(!check(|s| s.repeat = f64::NAN));
    }

    #[test]
    fn server_continues_after_a_change_of_the_settings() {
        let free = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = free.local_addr().unwrap().port();
        drop(free);
        let mut uecp = Uecp::default();
        for repeat in [10.0, 20.0, 30.0] {
            uecp.start(&UecpSettings {
                is_on: true,
                connection: Connection::TcpServer,
                port,
                repeat,
                ..Default::default()
            });
            let start = Instant::now();
            while uecp.status().connections != Some(0) {
                assert!(start.elapsed() < Duration::from_secs(10), "{repeat}");
                thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(uecp.status().error, None);
        }
    }

    #[test]
    fn a_new_connection_gets_all_data() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let settings = UecpSettings {
            is_on: true,
            address: listener.local_addr().unwrap().to_string(),
            repeat: 600.0,
            ..Default::default()
        };
        let mut data = RdsData::default();
        data.pi = Some(0xB045);
        let mut uecp = Uecp::default();
        uecp.start(&settings);
        // Two connections, one after the other.
        for _ in 0..2 {
            listener.set_nonblocking(true).unwrap();
            let start = Instant::now();
            let mut stream = loop {
                assert!(start.elapsed() < Duration::from_secs(15));
                uecp.encoder.sent.clear();
                uecp.update(&settings, &data, 0.1);
                if let Ok((stream, _)) = listener.accept() {
                    break stream;
                }
                thread::sleep(Duration::from_millis(20));
            };
            stream.set_nonblocking(false).unwrap();
            thread::sleep(Duration::from_millis(50));
            uecp.update(&settings, &data, 0.1);
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            // The length is not constant, because some values need two bytes.
            let mut received = Vec::new();
            while received.last() != Some(&STOP) {
                let mut byte = [0];
                stream.read_exact(&mut byte).unwrap();
                received.extend(byte);
            }
            assert_eq!(decode(&received).2, [1, 0, 0, 0xB0, 0x45]);
        }
    }
}
