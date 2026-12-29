//! Contents of the RDS groups (IEC 62106).

use super::sync::Group;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

const APPLICATION_RADIO_TEXT_PLUS: u16 = 0x4BD7;
const APPLICATIONS_TMC: [u16; 2] = [0xCD46, 0xCD47];

/// Data of a different station of the same network (EON).
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct OtherNetwork {
    pub name: String,
    #[serde(skip)]
    characters: [u8; 8],
}

/// One item of RadioText Plus.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RadioTextPlus {
    /// Type of the contents. For example, 1 is the title and 4 is the artist.
    pub content_type: u8,
    pub text: String,
}

/// Text that is received in parts.
#[derive(Clone, Debug, Default)]
struct Text {
    /// 0 is a character that was not received.
    bytes: Vec<u8>,
}

impl Text {
    fn set(&mut self, start: usize, bytes: &[u8]) {
        let end = start + bytes.len();
        if self.bytes.len() < end {
            self.bytes.resize(end, 0);
        }
        self.bytes[start..end].copy_from_slice(bytes);
    }

    /// The bytes before the end mark. `None` if a part is missing.
    fn complete(&self, max_len: usize) -> Option<&[u8]> {
        let end = self.bytes.iter().position(|&b| b == b'\r');
        let text = &self.bytes[..end.unwrap_or(self.bytes.len())];
        let is_complete = (end.is_some() || self.bytes.len() == max_len) && !text.contains(&0);
        is_complete.then_some(text)
    }
}

/// All data since the start of the reception.
#[derive(Clone, Debug, Default, Serialize)]
pub struct RdsData {
    /// Program identification.
    pub pi: Option<u16>,
    /// Program service name.
    pub ps: Option<String>,
    /// Long program service name.
    pub long_ps: Option<String>,
    /// Program type, from 0 to 31.
    pub pty: Option<u8>,
    /// Program type name.
    pub ptyn: Option<String>,
    pub traffic_program: Option<bool>,
    pub traffic_announcement: Option<bool>,
    /// True for music and false for speech.
    pub music: Option<bool>,
    /// Decoder identification: bit 0 is stereo, bit 1 artificial head, bit 2 compressed, and
    /// bit 3 dynamic program type.
    pub decoder_identification: Option<u8>,
    pub radio_text: Option<String>,
    /// The last different texts, with the newest one first.
    pub radio_text_history: Vec<String>,
    pub radio_text_plus: Vec<RadioTextPlus>,
    /// Alternative frequencies in units of 0.1 MHz.
    pub alternative_frequencies: BTreeSet<u16>,
    /// Extended country code.
    pub ecc: Option<u8>,
    /// Local date and time, with the difference to UTC.
    pub clock_time: Option<String>,
    /// Other networks by their program identification.
    pub other_networks: BTreeMap<u16, OtherNetwork>,
    /// Applications of open data channels, by the group type.
    pub applications: BTreeMap<String, u16>,
    pub traffic_message_channel: bool,
    /// Number of received groups of each type.
    pub group_counts: BTreeMap<String, u64>,
    /// The last groups as hexadecimal numbers, with the newest one last.
    pub raw_groups: Vec<String>,
    /// The same groups as numbers, and the number of all groups since the start of the station.
    #[serde(skip)]
    pub last_groups: VecDeque<Group>,
    #[serde(skip)]
    pub total_groups: u64,

    #[serde(skip)]
    pi_candidate: Option<u16>,
    #[serde(skip)]
    ps_text: Text,
    /// Segments of the program service name that agree with the last reception.
    #[serde(skip)]
    ps_segments: u8,
    #[serde(skip)]
    di_bits: [Option<bool>; 4],
    #[serde(skip)]
    rt_text: Text,
    #[serde(skip)]
    rt_flag: Option<bool>,
    #[serde(skip)]
    long_ps_text: Text,
    #[serde(skip)]
    ptyn_text: Text,
    #[serde(skip)]
    ptyn_flag: Option<bool>,
}

impl RdsData {
    const HISTORY: usize = 20;
    const RAW_GROUPS: usize = 40;

    pub fn add_group(&mut self, group: Group) {
        let hex = group.map(|b| b.map_or("----".to_owned(), |b| format!("{b:04X}")));
        self.raw_groups.push(hex.join(" "));
        if self.raw_groups.len() > Self::RAW_GROUPS {
            self.raw_groups.remove(0);
            self.last_groups.pop_front();
        }
        self.last_groups.push_back(group);
        self.total_groups += 1;

        if let Some(pi) = group[0] {
            self.set_pi(pi);
        }
        // The group type is in block B. Without it, the other blocks have no meaning.
        let Some(b) = group[1] else { return };
        let is_version_b = (b >> 11) & 1 == 1;
        let name = group_name((b >> 11) as u8);
        *self.group_counts.entry(name.clone()).or_default() += 1;
        self.traffic_program = Some((b >> 10) & 1 == 1);
        self.pty = Some((b >> 5) as u8 & 31);

        let (c, d) = (group[2], group[3]);
        let four = c.zip(d).map(|(c, d)| {
            let ([c1, c2], [d1, d2]) = (c.to_be_bytes(), d.to_be_bytes());
            [c1, c2, d1, d2]
        });
        match (b >> 12, is_version_b) {
            (0, _) => self.basic_tuning(b, c.filter(|_| !is_version_b), d),
            (1, false) => {
                if let Some(c) = c.filter(|c| (c >> 12) & 7 == 0) {
                    self.ecc = Some(c as u8);
                }
            }
            (2, false) => {
                if let Some(bytes) = four {
                    self.radio_text_part(b, 4, &bytes);
                }
            }
            (2, true) => {
                if let Some(d) = d {
                    self.radio_text_part(b, 2, &d.to_be_bytes());
                }
            }
            (3, false) => {
                if let Some(application) = d {
                    self.applications
                        .insert(group_name(b as u8 & 31), application);
                    self.traffic_message_channel |= APPLICATIONS_TMC.contains(&application);
                }
            }
            (4, false) => {
                if let Some((c, d)) = c.zip(d) {
                    self.clock_time = clock_time(b, c, d).or(self.clock_time.take());
                }
            }
            (10, false) => {
                if let Some(bytes) = four {
                    let flag = (b >> 4) & 1 == 1;
                    if self.ptyn_flag.replace(flag) != Some(flag) {
                        self.ptyn_text = Text::default();
                    }
                    self.ptyn_text.set(usize::from(b & 1) * 4, &bytes);
                    if let Some(text) = self.ptyn_text.complete(8) {
                        self.ptyn = Some(decode_text(text));
                    }
                }
            }
            (14, false) => {
                if let Some(pi) = d {
                    self.other_network(b, c, pi);
                }
            }
            (15, false) => {
                if let Some(bytes) = four {
                    self.long_ps_text.set(usize::from(b & 7) * 4, &bytes);
                    if let Some(text) = self.long_ps_text.complete(32) {
                        let text = String::from_utf8_lossy(text);
                        self.long_ps = Some(text.trim_end().to_owned());
                    }
                }
            }
            _ => {}
        }
        if self.applications.get(&name) == Some(&APPLICATION_RADIO_TEXT_PLUS)
            && let Some((c, d)) = c.zip(d)
        {
            self.radio_text_plus_tags(b, c, d);
        }
    }

    /// Accepts a program identification when it is received two times in series. A different
    /// value shows a different station, thus the old data is removed.
    fn set_pi(&mut self, pi: u16) {
        if self.pi_candidate.replace(pi) != Some(pi) || self.pi == Some(pi) {
            return;
        }
        if self.pi.is_some() {
            *self = Self {
                pi_candidate: Some(pi),
                ..Self::default()
            };
        }
        self.pi = Some(pi);
    }

    fn basic_tuning(&mut self, b: u16, c: Option<u16>, d: Option<u16>) {
        self.traffic_announcement = Some((b >> 4) & 1 == 1);
        self.music = Some((b >> 3) & 1 == 1);
        let segment = usize::from(b & 3);
        // Segment 0 has bit 3 of the decoder identification.
        self.di_bits[3 - segment] = Some((b >> 2) & 1 == 1);
        if let [Some(d0), Some(d1), Some(d2), Some(d3)] = self.di_bits {
            let bits = [d0, d1, d2, d3];
            self.decoder_identification = Some((0..4).map(|n| u8::from(bits[n]) << n).sum());
        }
        if let Some(c) = c {
            self.alternative_frequencies
                .extend(c.to_be_bytes().into_iter().filter_map(frequency));
        }
        if let Some(d) = d {
            let bytes = d.to_be_bytes();
            let start = segment * 2;
            // A name is complete when no segment changed since all were received.
            if self.ps_text.bytes.get(start..start + 2) == Some(&bytes) {
                self.ps_segments |= 1 << segment;
            } else {
                self.ps_text.set(start, &bytes);
                self.ps_segments = 1 << segment;
            }
            if self.ps_segments == 0b1111 {
                self.ps = Some(decode_text(&self.ps_text.bytes));
            }
        }
    }

    fn radio_text_part(&mut self, b: u16, len: usize, bytes: &[u8]) {
        let flag = (b >> 4) & 1 == 1;
        if self.rt_flag.replace(flag) != Some(flag) {
            self.rt_text = Text::default();
        }
        self.rt_text.set(usize::from(b & 15) * len, bytes);
        let Some(text) = self.rt_text.complete(16 * len).map(decode_text) else {
            return;
        };
        if self.radio_text.as_ref() != Some(&text) {
            self.radio_text_history.retain(|old| *old != text);
            self.radio_text_history.insert(0, text.clone());
            self.radio_text_history.truncate(Self::HISTORY);
            self.radio_text = Some(text);
        }
    }

    fn radio_text_plus_tags(&mut self, b: u16, c: u16, d: u16) {
        let Some(text) = &self.radio_text else { return };
        let characters: Vec<char> = text.chars().collect();
        let tags = [
            ((b & 7) << 3 | c >> 13, (c >> 7) & 63, (c >> 1) & 63),
            ((c & 1) << 5 | d >> 11, (d >> 5) & 63, d & 31),
        ];
        let items: Vec<RadioTextPlus> = tags
            .into_iter()
            .filter(|&(content_type, ..)| content_type != 0)
            .filter_map(|(content_type, start, len)| {
                let range = usize::from(start)..=usize::from(start + len);
                let text: String = characters.get(range)?.iter().collect();
                Some(RadioTextPlus {
                    content_type: content_type as u8,
                    text: text.trim().to_owned(),
                })
            })
            .collect();
        if !items.is_empty() {
            self.radio_text_plus = items;
        }
    }

    fn other_network(&mut self, b: u16, c: Option<u16>, pi: u16) {
        let network = self.other_networks.entry(pi).or_default();
        let variant = usize::from(b & 15);
        if let Some(c) = c.filter(|_| variant < 4) {
            network.characters[2 * variant..][..2].copy_from_slice(&c.to_be_bytes());
            if !network.characters.contains(&0) {
                network.name = decode_text(&network.characters);
            }
        }
    }
}

/// Name of a group type, for example 2A. The lowest bit is the version.
fn group_name(code: u8) -> String {
    let version = if code & 1 == 0 { 'A' } else { 'B' };
    format!("{}{version}", code >> 1)
}

/// Frequency of an AF code in units of 0.1 MHz.
fn frequency(code: u8) -> Option<u16> {
    (1..=204).contains(&code).then(|| 875 + u16::from(code))
}

fn clock_time(b: u16, c: u16, d: u16) -> Option<String> {
    let day = i64::from(b & 3) << 15 | i64::from(c >> 1);
    let (hour, minute) = (i64::from((c & 1) << 4 | d >> 12), i64::from((d >> 6) & 63));
    if hour > 23 || minute > 59 {
        return None;
    }
    let half_hours = i64::from(d & 31);
    let offset = if (d >> 5) & 1 == 1 {
        -30 * half_hours
    } else {
        30 * half_hours
    };
    let minutes = day * 1440 + hour * 60 + minute + offset;
    let (year, month, day) = date(minutes.div_euclid(1440));
    let time = minutes.rem_euclid(1440);
    let sign = if offset < 0 { '-' } else { '+' };
    Some(format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}{sign}{:02}:{:02}",
        time / 60,
        time % 60,
        offset.abs() / 60,
        offset.abs() % 60
    ))
}

/// Year, month and day of a modified Julian date. The calculation uses years that start on
/// 1 March, thus a leap day is the last day of the year.
fn date(modified_julian_day: i64) -> (i64, i64, i64) {
    // Days since 1 March of the year 0.
    let days = modified_julian_day + 678_881;
    let era = days.div_euclid(146_097);
    let day_of_era = days.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month + 2) / 5 + 1;
    let (month, next_year) = if month < 10 {
        (month + 3, 0)
    } else {
        (month - 9, 1)
    };
    (era * 400 + year_of_era + next_year, month, day)
}

/// Characters 0x80 to 0xFF.
const HIGH: &str = "áàéèíìóòúùÑÇŞß¡Ĳâäêëîïôöûüñçşğıĳªα©‰Ğěňőπ€£$←↑→↓º¹²³±İńűµ¿÷°¼½¾§\
                    ÁÀÉÈÍÌÓÒÚÙŘČŠŽÐĿÂÄÊËÎÏÔÖÛÜřčšžđŀÃÅÆŒŷÝÕØÞŊŔĆŚŹŦðãåæœŵýõøþŋŕćśźŧ\u{FF}";

/// Changes a text to the RDS character set. Unknown characters become spaces.
pub fn encode_text(text: &str) -> Vec<u8> {
    let encode = |c| match c {
        '¤' => 0x24,
        '―' => 0x5E,
        '‖' => 0x60,
        '¯' => 0x7E,
        ' '..='}' if !"$^`".contains(c) => c as u8,
        _ => HIGH
            .chars()
            .position(|high| high == c)
            .map_or(b' ', |n| 0x80 + n as u8),
    };
    text.chars().map(encode).collect()
}

/// Changes the RDS character set to Unicode and removes the spaces at the end.
fn decode_text(bytes: &[u8]) -> String {
    let decode = |&byte: &u8| match byte {
        0x24 => '¤',
        0x5E => '―',
        0x60 => '‖',
        0x7E => '¯',
        0x20..=0x7D => char::from(byte),
        0x80.. => HIGH.chars().nth(usize::from(byte - 0x80)).unwrap_or(' '),
        _ => ' ',
    };
    let text: String = bytes.iter().map(decode).collect();
    text.trim_end().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    const PI: u16 = 0x8201;

    fn data(groups: &[[u16; 4]]) -> RdsData {
        let mut data = RdsData::default();
        for group in groups {
            data.add_group(group.map(Some));
        }
        data
    }

    fn pair(text: &str, start: usize) -> u16 {
        let bytes = text.as_bytes();
        u16::from_be_bytes([bytes[start], bytes[start + 1]])
    }

    fn radio_text(text: &str) -> Vec<[u16; 4]> {
        (0..text.len() / 4)
            .map(|n| {
                [
                    PI,
                    0x2000 | n as u16,
                    pair(text, 4 * n),
                    pair(text, 4 * n + 2),
                ]
            })
            .collect()
    }

    #[test]
    fn text_has_the_same_bytes_after_the_conversion() {
        // The ends of a text are not spaces here, because the program removes them.
        let bytes: Vec<u8> = (0x21..=0xFF).filter(|&byte| byte != 0x7F).collect();
        assert_eq!(encode_text(&decode_text(&bytes)), bytes);
        assert_eq!(encode_text("São Paulo Ж$"), b"S\xF0o Paulo  \xAB");
    }

    #[test]
    fn character_table_is_complete() {
        let all: Vec<u8> = (0x80..=0xFF).collect();
        assert_eq!(decode_text(&all).chars().count(), 128);
        assert_eq!(decode_text(&[0x4D, 0x82, 0x97, 0xE1, 0xFE]), "MéöÅŧ");
    }

    #[test]
    fn name_is_accepted_after_two_receptions() {
        let name = "RADIO 1 ";
        let groups: Vec<[u16; 4]> = (0..4)
            .map(|n| [PI, 0x0548 | n as u16, 0xE1_0B, pair(name, 2 * n)])
            .collect();
        assert_eq!(data(&groups).ps, None);
        let data = data(&groups.repeat(2));
        assert_eq!(data.pi, Some(PI));
        assert_eq!(data.ps.as_deref(), Some("RADIO 1"));
        assert_eq!(data.pty, Some(10));
        assert_eq!(data.traffic_program, Some(true));
        assert_eq!(data.traffic_announcement, Some(false));
        assert_eq!(data.music, Some(true));
        // 0xE1 is the number of frequencies (1), and 0x0B is 88.6 MHz.
        assert_eq!(data.alternative_frequencies, BTreeSet::from([886]));
        assert_eq!(data.group_counts["0A"], 8);
    }

    #[test]
    fn radio_text_plus_shows_artist_and_title() {
        let mut groups = radio_text("Now: Miles Davis - So What\r ");
        // Group 11A carries RadioText Plus.
        groups.push([PI, 0x3000 | 22, 0, APPLICATION_RADIO_TEXT_PLUS]);
        // Artist (4): start 5, length 11. Title (1): start 19, length 7.
        let (c, d) = ((4 & 7) << 13 | 5 << 7 | 10 << 1, 1 << 11 | 19 << 5 | 6);
        groups.push([PI, 0xB000, c, d]);
        let data = data(&groups);
        assert_eq!(
            data.radio_text.as_deref(),
            Some("Now: Miles Davis - So What")
        );
        let items: Vec<(u8, &str)> = data
            .radio_text_plus
            .iter()
            .map(|item| (item.content_type, item.text.as_str()))
            .collect();
        assert_eq!(items, [(4, "Miles Davis"), (1, "So What")]);
    }

    #[test]
    fn clock_time_uses_the_local_offset() {
        // 2026-12-28 23:45 UTC is the modified Julian day 61402.
        let mjd = 61_402u32;
        let b = 0x4000 | (mjd >> 15) as u16;
        let c = ((mjd & 0x7FFF) << 1) as u16 | 23 >> 4;
        let d = (23 & 15) << 12 | 45 << 6 | 2;
        let data = data(&[[PI, b, c, d]]);
        assert_eq!(data.clock_time.as_deref(), Some("2026-12-29T00:45+01:00"));
        assert_eq!(date(51_544), (2000, 1, 1));
        assert_eq!(date(60_369), (2024, 2, 29));
    }

    #[test]
    fn other_networks_have_names() {
        let groups: Vec<[u16; 4]> = (0..4)
            .map(|n| [PI, 0xE000 | n as u16, pair("RADIO 2 ", 2 * n), 0x8202])
            .collect();
        assert_eq!(data(&groups).other_networks[&0x8202].name, "RADIO 2");
    }

    #[test]
    fn new_station_removes_old_data() {
        let mut groups = radio_text("Old text\r   ");
        groups.extend([[0x1234, 0x0000, 0xE0CD, 0x2020]; 2]);
        let data = data(&groups);
        assert_eq!(data.pi, Some(0x1234));
        assert_eq!(data.radio_text, None);
    }

    #[test]
    fn groups_with_errors_are_accepted() {
        let mut data = RdsData::default();
        data.add_group([None, None, Some(1), Some(2)]);
        data.add_group([Some(PI), Some(0x2000), None, Some(2)]);
        data.add_group([Some(PI), Some(0x4000), Some(0xFFFF), Some(0xFFFF)]);
        assert_eq!(data.pi, Some(PI));
        assert_eq!(data.clock_time, None);
        assert_eq!(data.raw_groups[0], "---- ---- 0001 0002");
    }
}
