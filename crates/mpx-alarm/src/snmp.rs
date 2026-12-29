//! SNMP traps of version 2c (RFC 3416). A small part of the BER encoding is sufficient for them.

use crate::rules::Event;

/// The program has no registered number. This is the part of the Net-SNMP tree for private use
/// (`netSnmpPlaypen`), with the number 75 for this program.
const BASE: [u32; 10] = [1, 3, 6, 1, 4, 1, 8072, 9999, 9999, 75];
const SYSTEM_UP_TIME: [u32; 9] = [1, 3, 6, 1, 2, 1, 1, 3, 0];
const TRAP_OID: [u32; 11] = [1, 3, 6, 1, 6, 3, 1, 1, 4, 1, 0];

const INTEGER: u8 = 0x02;
const OCTET_STRING: u8 = 0x04;
const OBJECT_IDENTIFIER: u8 = 0x06;
const SEQUENCE: u8 = 0x30;
const TIME_TICKS: u8 = 0x43;
const TRAP: u8 = 0xA7;

fn element(tag: u8, content: &[u8]) -> Vec<u8> {
    let mut result = vec![tag];
    match content.len() {
        len @ 0..=127 => result.push(len as u8),
        len => {
            let bytes = len.to_be_bytes();
            let used = &bytes[len.leading_zeros() as usize / 8..];
            result.push(0x80 | used.len() as u8);
            result.extend_from_slice(used);
        }
    }
    result.extend_from_slice(content);
    result
}

fn sequence(tag: u8, parts: &[Vec<u8>]) -> Vec<u8> {
    element(tag, &parts.concat())
}

/// A number that is not negative.
fn integer(tag: u8, value: u32) -> Vec<u8> {
    let bytes = value.to_be_bytes();
    let used = &bytes[(value.leading_zeros() as usize / 8).min(3)..];
    let mut content = Vec::new();
    // The first bit is the sign.
    if used[0] >= 0x80 {
        content.push(0);
    }
    content.extend_from_slice(used);
    element(tag, &content)
}

fn object_identifier(numbers: &[u32]) -> Vec<u8> {
    let mut content = vec![(numbers[0] * 40 + numbers[1]) as u8];
    for &number in &numbers[2..] {
        // Groups of 7 bits. The first bit of a byte tells that there are more groups.
        let count = (32 - number.leading_zeros()).div_ceil(7).max(1);
        for group in (0..count).rev() {
            let more = if group > 0 { 0x80 } else { 0 };
            content.push((number >> (7 * group) & 0x7F) as u8 | more);
        }
    }
    element(OBJECT_IDENTIFIER, &content)
}

/// The full message. `up_time` is in hundredths of a second.
pub fn trap(community: &str, id: u32, up_time: u32, event: &Event) -> Vec<u8> {
    let own = |numbers: &[u32]| [&BASE, numbers].concat();
    let variable =
        |name: &[u32], value: Vec<u8>| sequence(SEQUENCE, &[object_identifier(name), value]);
    let text = |text: &str| element(OCTET_STRING, text.as_bytes());
    let kind = if event.is_start { 1 } else { 2 };
    let kilohertz = (event.station.frequency_mhz * 1e3).round() as u32;
    let variables = [
        variable(&SYSTEM_UP_TIME, integer(TIME_TICKS, up_time)),
        variable(&TRAP_OID, object_identifier(&own(&[0, kind]))),
        variable(&own(&[1, 1, 0]), integer(INTEGER, event.kind.number())),
        variable(&own(&[1, 2, 0]), integer(INTEGER, kilohertz)),
        variable(&own(&[1, 3, 0]), text(&event.station.name)),
        variable(&own(&[1, 4, 0]), text(&event.text)),
    ];
    let trap = sequence(
        TRAP,
        &[
            integer(INTEGER, id & 0x7FFF_FFFF),
            integer(INTEGER, 0),
            integer(INTEGER, 0),
            sequence(SEQUENCE, &variables),
        ],
    );
    const VERSION_2C: u32 = 1;
    sequence(
        SEQUENCE,
        &[integer(INTEGER, VERSION_2C), text(community), trap],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_have_the_correct_encoding() {
        assert_eq!(integer(INTEGER, 0), [2, 1, 0]);
        assert_eq!(integer(INTEGER, 127), [2, 1, 127]);
        assert_eq!(integer(INTEGER, 128), [2, 2, 0, 128]);
        assert_eq!(integer(INTEGER, 104_500), [2, 3, 0x01, 0x98, 0x34]);
        assert_eq!(
            integer(TIME_TICKS, u32::MAX),
            [0x43, 5, 0, 255, 255, 255, 255]
        );
        assert_eq!(
            object_identifier(&[1, 3, 6, 1, 4, 1, 8072, 0]),
            [6, 8, 0x2B, 6, 1, 4, 1, 0xBF, 0x08, 0]
        );
    }

    #[test]
    fn long_contents_have_a_long_length() {
        assert_eq!(element(OCTET_STRING, &[0; 127])[..2], [4, 127]);
        assert_eq!(element(OCTET_STRING, &[0; 200])[..3], [4, 0x81, 200]);
        assert_eq!(element(OCTET_STRING, &[0; 300])[..4], [4, 0x82, 1, 44]);
    }
}
