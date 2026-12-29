//! Messages for a syslog server (RFC 5424).

use crate::rules::Event;

/// The first of the facilities for local use: `local0`.
const FACILITY: u8 = 16;
const WARNING: u8 = 4;
const NOTICE: u8 = 5;

pub fn message(host: &str, event: &Event) -> String {
    let severity = if event.is_start { WARNING } else { NOTICE };
    let priority = FACILITY * 8 + severity;
    let time = event.time.strftime("%Y-%m-%dT%H:%M:%S%:z");
    let kind = if event.is_start { "ALARM" } else { "END" };
    // The byte order mark tells that the text is UTF-8.
    format!(
        "<{priority}>1 {time} {host} desvio75 - {kind} - \u{feff}{}",
        event.text
    )
}
