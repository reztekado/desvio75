//! Control of a tinySA Basic as a signal generator, with its console over USB.
//!
//! Commands: <https://tinysa.org/wiki/pmwiki.php?n=Main.USBInterface>. The console sends each command
//! back, then its answer, and at the end the prompt.

use crate::Error;
use crate::level_calibration::Generator;
use serialport::{SerialPort, SerialPortType};
use std::io::{ErrorKind, Read, Write};
use std::thread;
use std::time::{Duration, Instant};

const USB_ID: (u16, u16) = (0x0483, 0x5740);
const READ_TIMEOUT: Duration = Duration::from_millis(100);
const PROMPT: &str = "ch> ";
/// The output needs a short time to become stable, and the receiver has old samples.
const SETTLE: Duration = Duration::from_secs(1);
/// The device can need some seconds to stop its sweep.
const TIMEOUT: Duration = Duration::from_secs(8);

/// Low output of a tinySA Basic. The output is off after the end of this value.
pub struct TinySa<P: Read + Write = Box<dyn SerialPort>> {
    port: P,
    settle: Duration,
}

impl TinySa {
    /// Finds the device, and prepares its low output. The output stays off.
    pub fn open() -> Result<Self, Error> {
        // Other devices use the same USB numbers, for example a NanoVNA.
        let ports = serialport::available_ports()?.into_iter().filter(
            |port| matches!(&port.port_type, SerialPortType::UsbPort(usb) if (usb.vid, usb.pid) == USB_ID),
        );
        let mut problem: Option<Error> = None;
        for port in ports {
            let name = port.port_name;
            let result = serialport::new(&name, 115_200)
                .timeout(READ_TIMEOUT)
                .dtr_on_open(true)
                .open()
                .map_err(Error::from)
                .and_then(|port| Self::prepare(port, SETTLE));
            match result {
                Ok(device) => return Ok(device),
                Err(error) => problem = Some(format!("{name}: {error}").into()),
            }
        }
        Err(problem.map_or_else(
            || "There is no tinySA Basic. Connect its USB cable, and switch it on.".into(),
            |error| format!("The program cannot use the tinySA. {error}").into(),
        ))
    }
}

impl<P: Read + Write> TinySa<P> {
    fn prepare(port: P, settle: Duration) -> Result<Self, Error> {
        let mut device = Self { port, settle };
        // The end of a command that a different program did not complete, and its answer.
        device.port.write_all(b"\r")?;
        let start = Instant::now();
        while start.elapsed() < TIMEOUT && matches!(device.port.read(&mut [0; 256]), Ok(1..)) {}
        let version = device.ask("version")?;
        if !version.starts_with("tinySA_") {
            return Err(format!("this device is not a tinySA Basic ({version})").into());
        }
        // A change of the mode sets the default values, and switches the output off.
        for command in [
            "mode low input",
            "mode low output",
            "modulation off",
            "ext_gain 0",
        ] {
            device.set(command)?;
        }
        Ok(device)
    }

    /// Sends a command that has no answer.
    fn set(&mut self, command: &str) -> Result<(), Error> {
        let answer = self.ask(command)?;
        if answer.is_empty() {
            Ok(())
        } else {
            Err(format!("the tinySA did not accept \"{command}\": {answer}").into())
        }
    }

    /// Sends a command, and gives the answer.
    fn ask(&mut self, command: &str) -> Result<String, Error> {
        self.port.write_all(format!("{command}\r").as_bytes())?;
        self.port.flush()?;
        let echo = format!("{command}\r\n");
        let start = Instant::now();
        let mut data = Vec::new();
        let mut block = [0; 256];
        while start.elapsed() < TIMEOUT {
            match self.port.read(&mut block) {
                Ok(count) => data.extend_from_slice(&block[..count]),
                Err(error)
                    if matches!(error.kind(), ErrorKind::TimedOut | ErrorKind::Interrupted) => {}
                Err(error) => return Err(error.into()),
            }
            let text = String::from_utf8_lossy(&data);
            if let Some((_, answer)) = text.split_once(&echo)
                && let Some(answer) = answer.strip_suffix(PROMPT)
            {
                return Ok(answer.trim().to_owned());
            }
        }
        Err("the tinySA does not answer".into())
    }
}

impl<P: Read + Write + Send> Generator for TinySa<P> {
    fn set(&mut self, frequency_mhz: f64, level_dbm: f64) -> Result<(), Error> {
        let hertz = (frequency_mhz * 1e6).round() as u64;
        self.set(&format!("sweep cw {hertz}"))?;
        self.set(&format!("level {level_dbm}"))?;
        self.set("output on")?;
        let sweep = self.ask("sweep")?;
        if !sweep.starts_with(&format!("{hertz} {hertz} ")) {
            return Err(format!("the tinySA has a wrong frequency: {sweep}").into());
        }
        thread::sleep(self.settle);
        Ok(())
    }
}

impl<P: Read + Write> Drop for TinySa<P> {
    fn drop(&mut self) {
        // Without a connection, there is nothing more that the program can do.
        let _ = self.set("output off");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    /// Console with the answers of the firmware.
    #[derive(Default)]
    struct State {
        version: &'static str,
        commands: Vec<String>,
        line: String,
        output: Vec<u8>,
        frequency: String,
    }

    #[derive(Clone)]
    struct Console(Arc<Mutex<State>>);

    impl Console {
        fn new(version: &'static str) -> Self {
            Self(Arc::new(Mutex::new(State {
                version,
                ..State::default()
            })))
        }
    }

    impl Write for Console {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            let mut state = self.0.lock().unwrap();
            for &byte in bytes {
                if byte != b'\r' {
                    state.line.push(char::from(byte));
                    state.output.push(byte);
                    continue;
                }
                let line = std::mem::take(&mut state.line);
                let answer = match line.split(' ').collect::<Vec<_>>()[..] {
                    ["version"] => format!("{}\r\n", state.version),
                    ["sweep", "cw", hertz] => {
                        state.frequency = hertz.to_owned();
                        String::new()
                    }
                    ["sweep"] => format!("{0} {0} 290\r\n", state.frequency),
                    ["level", "-99"] => "keypad active\r\n".to_owned(),
                    [""] | ["mode" | "modulation" | "ext_gain" | "level" | "output", ..] => {
                        String::new()
                    }
                    _ => format!("{line}?\r\n"),
                };
                state.output.extend(format!("\r\n{answer}ch> ").bytes());
                state.commands.push(line);
            }
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl Read for Console {
        /// The answers come in small parts.
        fn read(&mut self, block: &mut [u8]) -> std::io::Result<usize> {
            let output = &mut self.0.lock().unwrap().output;
            let count = output.len().min(3).min(block.len());
            block[..count].copy_from_slice(&output[..count]);
            output.drain(..count);
            Ok(count)
        }
    }

    #[test]
    fn generator_gets_the_values_and_stops_at_the_end() {
        let console = Console::new("tinySA_v1.4-418-g1234567");
        let mut device = TinySa::prepare(console.clone(), Duration::ZERO).unwrap();
        assert!(
            !console
                .0
                .lock()
                .unwrap()
                .commands
                .contains(&"output on".to_owned())
        );
        Generator::set(&mut device, 98.1, -50.0).unwrap();
        drop(device);
        let commands = &console.0.lock().unwrap().commands;
        let expected = "|version|mode low input|mode low output|modulation off|ext_gain 0|\
                        sweep cw 98100000|level -50|output on|sweep|output off";
        assert_eq!(commands.join("|"), expected);
    }

    /// With the limits of the time of a real port.
    #[cfg(unix)]
    #[test]
    fn serial_port_is_possible() {
        let (mut far, mut near) = serialport::TTYPort::pair().unwrap();
        near.set_timeout(READ_TIMEOUT).unwrap();
        far.set_timeout(Duration::from_secs(2)).unwrap();
        let mut console = Console::new("tinySA_v1.4-418-g1234567");
        let state = console.clone();
        let device = thread::spawn(move || {
            let mut block = [0; 64];
            while let Ok(count @ 1..) = far.read(&mut block) {
                console.write_all(&block[..count]).unwrap();
                let output = std::mem::take(&mut console.0.lock().unwrap().output);
                far.write_all(&output).unwrap();
            }
        });
        let mut tinysa = TinySa::prepare(near, Duration::ZERO).unwrap();
        Generator::set(&mut tinysa, 88.0, -20.0).unwrap();
        drop(tinysa);
        device.join().unwrap();
        let commands = &state.0.lock().unwrap().commands;
        assert_eq!(commands.last().unwrap(), "output off");
    }

    #[test]
    fn problems_of_the_device_are_shown() {
        for version in ["tinySA4_v1.4-418-g1234567", "1.2.35"] {
            let result = TinySa::prepare(Console::new(version), Duration::ZERO);
            assert!(result.err().unwrap().to_string().contains(version));
        }
        let mut device = TinySa::prepare(Console::new("tinySA_v1.4"), Duration::ZERO).unwrap();
        let error = Generator::set(&mut device, 98.0, -99.0).unwrap_err();
        assert!(error.to_string().contains("keypad active"));
    }
}
