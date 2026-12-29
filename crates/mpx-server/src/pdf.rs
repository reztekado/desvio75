//! Makes a PDF document from a report.
//!
//! It uses the standard font Helvetica, which each PDF program has. Thus the file is small.

use crate::inspection::Document;
use mpx_meter::{Check, EMISSION_LIMITS, FULL_DEVIATION, Standard, Status, Verdict};
use pdf_writer::{Content, Name, Pdf, Rect, Ref, Str, TextStr};

/// A4 in points.
const PAGE: (f32, f32) = (595.0, 842.0);
const MARGIN: f32 = 42.0;
const WIDTH: f32 = PAGE.0 - 2.0 * MARGIN;
const BOTTOM: f32 = 50.0;
const LINE: f32 = 1.3;
const CHART_HEIGHT: f32 = 128.0;
/// Height of a chart with its texts.
const CHART_SPACE: f32 = CHART_HEIGHT + 62.0;

type Color = [f32; 3];
const BLACK: Color = [0.1, 0.1, 0.1];
const GRAY: Color = [0.42, 0.42, 0.42];
const LIGHT: Color = [0.85, 0.85, 0.85];
const GREEN: Color = [0.03, 0.48, 0.14];
const YELLOW: Color = [0.62, 0.4, 0.0];
const RED: Color = [0.75, 0.13, 0.14];
const BLUE: Color = [0.14, 0.45, 0.82];
const ORANGE: Color = [0.88, 0.4, 0.12];

#[derive(Clone, Copy, PartialEq)]
enum Font {
    Normal,
    Bold,
}

impl Font {
    fn name(self) -> Name<'static> {
        match self {
            Self::Normal => Name(b"F1"),
            Self::Bold => Name(b"F2"),
        }
    }

    /// Width of a character in thousandths of the text size.
    fn width(self, code: u8) -> u16 {
        /// Values for the codes 32 to 126.
        const NORMAL: [u16; 95] = [
            278, 278, 355, 556, 556, 889, 667, 191, 333, 333, 389, 584, 278, 333, 278, 278, 556,
            556, 556, 556, 556, 556, 556, 556, 556, 556, 278, 278, 584, 584, 584, 556, 1015, 667,
            667, 722, 722, 667, 611, 778, 722, 278, 500, 667, 556, 833, 722, 778, 667, 778, 722,
            667, 611, 722, 667, 944, 667, 667, 611, 278, 278, 278, 469, 556, 333, 556, 556, 500,
            556, 556, 278, 556, 556, 222, 222, 500, 222, 833, 556, 556, 556, 556, 333, 500, 278,
            556, 500, 722, 500, 500, 500, 334, 260, 334, 584,
        ];
        const BOLD: [u16; 95] = [
            278, 333, 474, 556, 556, 889, 722, 238, 333, 333, 389, 584, 278, 333, 278, 278, 556,
            556, 556, 556, 556, 556, 556, 556, 556, 556, 333, 333, 584, 584, 584, 611, 975, 722,
            722, 722, 722, 667, 611, 778, 722, 278, 556, 722, 611, 833, 722, 778, 667, 778, 722,
            667, 611, 722, 667, 944, 667, 667, 611, 333, 278, 333, 584, 556, 333, 556, 611, 556,
            611, 556, 333, 611, 611, 278, 278, 556, 278, 889, 611, 611, 611, 611, 389, 556, 333,
            611, 556, 778, 556, 556, 500, 389, 280, 389, 584,
        ];
        let table = match self {
            Self::Normal => &NORMAL,
            Self::Bold => &BOLD,
        };
        let index = usize::from(code).checked_sub(32);
        // The other characters are mostly letters with accents.
        index.and_then(|n| table.get(n)).copied().unwrap_or(600)
    }

    fn text_width(self, text: &str, size: f32) -> f32 {
        let sum: f32 = encode(text).iter().map(|&c| f32::from(self.width(c))).sum();
        sum * size / 1000.0
    }
}

/// Text in the encoding of the standard fonts.
fn encode(text: &str) -> Vec<u8> {
    let code = |c| match c {
        ' '..='~' | '\u{a0}'..='\u{ff}' => c as u8,
        '\u{2212}' => b'-',
        '\u{2013}' => 0x96,
        '\u{2014}' => 0x97,
        '\u{2018}' => 0x91,
        '\u{2019}' => 0x92,
        '\u{201c}' => 0x93,
        '\u{201d}' => 0x94,
        '\u{2022}' => 0x95,
        '\u{20ac}' => 0x80,
        c if c.is_whitespace() => b' ',
        _ => b'?',
    };
    text.chars().map(code).collect()
}

/// Divides a text into lines.
fn wrap(text: &str, font: Font, size: f32, width: f32) -> Vec<String> {
    let mut lines = vec![String::new()];
    for word in text.split_whitespace() {
        let mut word = word.to_owned();
        loop {
            let line = lines.last_mut().expect("there is always one line");
            let space = if line.is_empty() { "" } else { " " };
            let longer = format!("{line}{space}{word}");
            if font.text_width(&longer, size) <= width {
                *line = longer;
                break;
            }
            if line.is_empty() {
                // One word that is longer than the line.
                let mut rest = word.split_off(word.char_indices().nth(1).map_or(1, |(n, _)| n));
                while let Some(c) = rest.chars().next()
                    && font.text_width(&format!("{word}{c}"), size) <= width
                {
                    word.push(rest.remove(0));
                }
                *line = word;
                if rest.is_empty() {
                    break;
                }
                word = rest;
            }
            lines.push(String::new());
        }
    }
    lines
}

fn status_text(status: Status) -> (&'static str, Color) {
    match status {
        Status::Pass => ("PASS", GREEN),
        Status::Fail => ("FAIL", RED),
        Status::NotSure => ("NOT SURE", YELLOW),
        Status::NotMeasured => ("NO SIGNAL", GRAY),
        Status::Information => ("INFORMATION", GRAY),
    }
}

fn verdict_text(verdict: Verdict) -> (&'static str, &'static str, Color) {
    match verdict {
        Verdict::Pass => ("PASS", "All measured values are in the limits.", GREEN),
        Verdict::Fail => ("FAIL", "One or more values are not in the limits.", RED),
        Verdict::NotSure => (
            "NOT SURE",
            "No value is certainly out of the limits, but some of them need a more accurate \
             measurement.",
            YELLOW,
        ),
        Verdict::NotValid => (
            "NOT VALID",
            "The reception was not sufficient for a decision. Correct the cause and measure again.",
            RED,
        ),
    }
}

/// Writes from the top to the bottom, and starts new pages.
struct Writer {
    pages: Vec<Content>,
    /// Distance from the bottom of the page.
    y: f32,
}

/// One column of a table row.
struct Cell<'a> {
    width: f32,
    text: &'a str,
    font: Font,
    color: Color,
}

impl Writer {
    fn new() -> Self {
        Self {
            pages: vec![Content::new()],
            y: PAGE.1 - MARGIN,
        }
    }

    fn page(&mut self) -> &mut Content {
        self.pages.last_mut().expect("there is always one page")
    }

    fn new_page(&mut self) {
        self.pages.push(Content::new());
        self.y = PAGE.1 - MARGIN;
    }

    /// Starts a new page if the space is not sufficient.
    fn need(&mut self, height: f32) {
        if self.y - height < BOTTOM {
            self.new_page();
        }
    }

    fn text(&mut self, (x, y): (f32, f32), text: &str, font: Font, size: f32, color: Color) {
        let [r, g, b] = color;
        let page = self.page();
        page.begin_text().set_fill_rgb(r, g, b);
        page.set_font(font.name(), size).next_line(x, y);
        page.show(Str(&encode(text))).end_text();
    }

    fn line(&mut self, points: &[(f32, f32)], color: Color, width: f32) {
        let Some((&(x, y), rest)) = points.split_first() else {
            return;
        };
        let [r, g, b] = color;
        let page = self.page();
        page.set_stroke_rgb(r, g, b).set_line_width(width);
        page.move_to(x, y);
        for &(x, y) in rest {
            page.line_to(x, y);
        }
        page.stroke();
    }

    fn heading(&mut self, text: &str) {
        self.need(70.0);
        self.y -= 22.0;
        self.text((MARGIN, self.y), text, Font::Bold, 11.5, BLACK);
        self.y -= 6.0;
    }

    fn paragraph(&mut self, text: &str, size: f32, color: Color) {
        for line in wrap(text, Font::Normal, size, WIDTH) {
            self.need(size * LINE);
            self.y -= size * LINE;
            self.text((MARGIN, self.y), &line, Font::Normal, size, color);
        }
    }

    /// One row, and a note below it in small characters.
    fn row(&mut self, cells: &[Cell], note: &str) {
        const SIZE: f32 = 8.5;
        const NOTE_SIZE: f32 = 7.0;
        const GAP: f32 = 8.0;
        let columns: Vec<Vec<String>> = cells
            .iter()
            .map(|cell| wrap(cell.text, cell.font, SIZE, cell.width - GAP))
            .collect();
        let notes = if note.is_empty() {
            Vec::new()
        } else {
            wrap(note, Font::Normal, NOTE_SIZE, WIDTH)
        };
        let count = columns.iter().map(Vec::len).max().unwrap_or(0);
        let height =
            count as f32 * SIZE * LINE + notes.len() as f32 * NOTE_SIZE * LINE + GAP * 0.75;
        self.need(height);
        let mut x = MARGIN;
        for (cell, lines) in cells.iter().zip(&columns) {
            for (n, line) in lines.iter().enumerate() {
                let y = self.y - (n + 1) as f32 * SIZE * LINE;
                self.text((x, y), line, cell.font, SIZE, cell.color);
            }
            x += cell.width;
        }
        let top = self.y - count as f32 * SIZE * LINE;
        for (n, line) in notes.iter().enumerate() {
            let y = top - (n + 1) as f32 * NOTE_SIZE * LINE;
            self.text((MARGIN, y), line, Font::Normal, NOTE_SIZE, GRAY);
        }
        self.y -= height;
        self.line(&[(MARGIN, self.y), (MARGIN + WIDTH, self.y)], LIGHT, 0.5);
    }

    fn pairs<'a>(&mut self, rows: impl Iterator<Item = (&'a str, &'a str)>) {
        for (name, value) in rows.filter(|(_, value)| !value.is_empty()) {
            let cells = [(130.0, name, GRAY), (WIDTH - 130.0, value, BLACK)];
            let cells = cells.map(|(width, text, color)| Cell {
                width,
                text,
                font: Font::Normal,
                color,
            });
            self.row(&cells, "");
        }
    }

    fn checks(&mut self, checks: &[Check]) {
        const WIDTHS: [f32; 5] = [118.0, 118.0, 112.0, 72.0, WIDTH - 420.0];
        let titles = ["Check", "Measured", "Limit", "Result", "Source"];
        let cells = |texts: [&'static str; 5]| {
            let mut n = 0;
            texts.map(|text| {
                n += 1;
                Cell {
                    width: WIDTHS[n - 1],
                    text,
                    font: Font::Bold,
                    color: GRAY,
                }
            })
        };
        self.row(&cells(titles), "");
        for check in checks {
            let (status, color) = status_text(check.status);
            let columns: [(&str, Font, Color); 5] = [
                (&check.name, Font::Bold, BLACK),
                (&check.value, Font::Normal, BLACK),
                (&check.limit, Font::Normal, BLACK),
                (status, Font::Bold, color),
                (&check.source, Font::Normal, GRAY),
            ];
            let mut widths = WIDTHS.into_iter();
            let cells = columns.map(|(text, font, color)| Cell {
                width: widths.next().unwrap_or(0.0),
                text,
                font,
                color,
            });
            self.row(&cells, &check.note);
        }
    }

    fn chart(&mut self, chart: &Chart) {
        const LEFT: f32 = 34.0;
        self.need(CHART_SPACE);
        self.y -= 20.0;
        self.text((MARGIN, self.y), chart.title, Font::Bold, 9.5, BLACK);
        let mut x = PAGE.0 - MARGIN;
        for curve in chart.curves.iter().rev().filter(|c| !c.name.is_empty()) {
            x -= Font::Normal.text_width(curve.name, 7.5);
            self.text((x, self.y), curve.name, Font::Normal, 7.5, GRAY);
            x -= 16.0;
            let y = self.y + 2.5;
            self.line(&[(x, y), (x + 12.0, y)], curve.color, 1.5);
            x -= 12.0;
        }
        let (top, bottom) = (self.y - 8.0, self.y - 8.0 - CHART_HEIGHT);
        let (left, right) = (MARGIN + LEFT, PAGE.0 - MARGIN);
        let position = |value: f64, (min, max): (f64, f64)| ((value - min) / (max - min)) as f32;
        let x_of = |x| left + position(x, chart.x) * (right - left);
        let y_of =
            |y: f64| bottom + position(y.clamp(chart.y.0, chart.y.1), chart.y) * (top - bottom);
        for tick in ticks(chart.y) {
            let y = y_of(tick);
            self.line(&[(left, y), (right, y)], LIGHT, 0.5);
            let text = (chart.y_text)(tick);
            let width = Font::Normal.text_width(&text, 7.0);
            self.text(
                (left - 4.0 - width, y - 2.5),
                &text,
                Font::Normal,
                7.0,
                GRAY,
            );
        }
        for tick in ticks(chart.x) {
            let x = x_of(tick);
            self.line(&[(x, bottom), (x, bottom - 3.0)], GRAY, 0.5);
            let text = number(tick);
            let width = Font::Normal.text_width(&text, 7.0);
            let place = (x - width / 2.0, bottom - 11.0);
            self.text(place, &text, Font::Normal, 7.0, GRAY);
        }
        let width = Font::Normal.text_width(chart.x_label, 7.5);
        let place = (right - width, bottom - 21.0);
        self.text(place, chart.x_label, Font::Normal, 7.5, GRAY);
        for curve in &chart.curves {
            // A point without a value interrupts the line.
            for part in curve.points.split(|(_, y)| y.is_none()) {
                let points: Vec<(f32, f32)> = part
                    .iter()
                    .filter_map(|&(x, y)| Some((x_of(x), y_of(y?))))
                    .collect();
                self.line(&points, curve.color, 0.9);
            }
        }
        self.y = bottom - 24.0;
    }

    fn finish(mut self, title: &str) -> Vec<u8> {
        let count = self.pages.len();
        let mut pdf = Pdf::new();
        let [catalog, tree, normal, bold, information] = [1, 2, 3, 4, 5].map(Ref::new);
        let id = |n: usize| Ref::new(10 + n as i32);
        pdf.catalog(catalog).pages(tree);
        pdf.pages(tree)
            .kids((0..count).map(|n| id(2 * n)))
            .count(count as i32);
        for (reference, name) in [(normal, "Helvetica"), (bold, "Helvetica-Bold")] {
            pdf.type1_font(reference)
                .base_font(Name(name.as_bytes()))
                .encoding_predefined(Name(b"WinAnsiEncoding"));
        }
        pdf.document_info(information)
            .title(TextStr(title))
            .producer(TextStr("Desvio75"));
        for (n, page) in std::mem::take(&mut self.pages).into_iter().enumerate() {
            self.pages.push(page);
            let text = format!("Page {} of {count}", n + 1);
            let x = PAGE.0 - MARGIN - Font::Normal.text_width(&text, 7.5);
            self.text((x, 28.0), &text, Font::Normal, 7.5, GRAY);
            self.text((MARGIN, 28.0), title, Font::Normal, 7.5, GRAY);
            let content = self.pages.pop().unwrap_or_else(Content::new);
            let mut page = pdf.page(id(2 * n));
            page.media_box(Rect::new(0.0, 0.0, PAGE.0, PAGE.1));
            page.parent(tree).contents(id(2 * n + 1));
            page.resources()
                .fonts()
                .pair(Font::Normal.name(), normal)
                .pair(Font::Bold.name(), bold);
            drop(page);
            pdf.stream(id(2 * n + 1), &content.finish());
        }
        pdf.finish()
    }
}

struct Curve {
    /// A curve without a name is not in the legend.
    name: &'static str,
    color: Color,
    points: Vec<(f64, Option<f64>)>,
}

impl Curve {
    fn new(
        name: &'static str,
        color: Color,
        points: impl IntoIterator<Item = (f64, Option<f64>)>,
    ) -> Self {
        Self {
            name,
            color,
            points: points.into_iter().collect(),
        }
    }

    /// A horizontal line.
    fn limit(name: &'static str, (start, end): (f64, f64), level: f64) -> Self {
        Self::new(name, RED, [(start, Some(level)), (end, Some(level))])
    }
}

struct Chart {
    title: &'static str,
    x_label: &'static str,
    x: (f64, f64),
    y: (f64, f64),
    y_text: fn(f64) -> String,
    curves: Vec<Curve>,
}

fn number(value: f64) -> String {
    // The tick -0 has no sign.
    format!("{}", (value * 1e3).round() / 1e3 + 0.0)
}

/// Round values for an axis.
fn ticks((min, max): (f64, f64)) -> impl Iterator<Item = f64> {
    let raw = (max - min) / 6.0;
    let power = 10f64.powf(raw.log10().floor());
    let steps = [1.0, 2.0, 5.0, 10.0].map(|factor| factor * power);
    let step = steps.into_iter().find(|&s| s >= raw).unwrap_or(raw);
    let first = (min / step - 1e-9).ceil() as i64;
    let last = (max / step + 1e-9).floor() as i64;
    (first..=last).map(move |n| n as f64 * step)
}

fn charts(document: &Document) -> Vec<Chart> {
    let results = &document.results;
    let minutes = (0.0, (results.points.len() as f64 / 60.0).max(1.0 / 60.0));
    let over_time = |value: &dyn Fn(&mpx_meter::Point) -> Option<f64>| -> Vec<_> {
        let points = results.points.iter().enumerate();
        points
            .map(|(n, point)| ((n + 1) as f64 / 60.0, value(point)))
            .collect()
    };
    let highest = (results.highest_peak / 1e3).max(80.0) / 0.95;
    let mut charts = vec![Chart {
        title: "Peak deviation of each second (kHz)",
        x_label: "Time (minutes)",
        x: minutes,
        y: (-highest, highest),
        y_text: number,
        curves: vec![
            Curve::new(
                "Positive",
                BLUE,
                over_time(&|point| Some(point.positive / 1e3)),
            ),
            Curve::new(
                "Negative",
                ORANGE,
                over_time(&|point| Some(-point.negative / 1e3)),
            ),
            Curve::limit("75 kHz", minutes, FULL_DEVIATION / 1e3),
            Curve::limit("", minutes, -FULL_DEVIATION / 1e3),
        ],
    }];

    let power = over_time(&|point| point.power);
    let powers_count = power.iter().filter(|(_, power)| power.is_some()).count();
    let powers = power.iter().filter_map(|&(_, power)| power);
    let (low, high) = powers.fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), power| {
        (low.min(power), high.max(power))
    });
    // One point makes no curve.
    if powers_count > 1 {
        let limit = document.conditions.power_limit_db;
        let is_limit = document.conditions.standard == Standard::Itu;
        charts.push(Chart {
            title: "MPX power of the last 60 s (dBr)",
            x_label: "Time (minutes)",
            x: minutes,
            y: (low.min(limit) - 1.0, high.max(limit) + 1.0),
            y_text: number,
            curves: vec![
                Curve::new("MPX power", BLUE, power),
                Curve {
                    color: if is_limit { RED } else { GRAY },
                    ..Curve::limit(
                        if is_limit { "Limit" } else { "Your reference" },
                        minutes,
                        limit,
                    )
                },
            ],
        });
    }

    // The scale has one line for each factor of 10.
    let part = |(n, part): (usize, &f64)| {
        let level = (*part > 0.0).then(|| (100.0 * part).log10());
        (n as f64 * 0.5, level)
    };
    charts.push(Chart {
        title: "Part of the samples above each deviation (% of the time)",
        x_label: "Deviation (kHz)",
        x: (0.0, 120.0),
        y: (-5.0, 2.0),
        y_text: |tick| format!("{:.*}", (-tick).max(0.0) as usize, 10f64.powf(tick)),
        curves: vec![
            Curve::new(
                "Measured",
                BLUE,
                results.exceedance.iter().enumerate().map(part).take(241),
            ),
            Curve::new(
                "75 kHz",
                RED,
                [-5.0, 2.0].map(|y| (FULL_DEVIATION / 1e3, Some(y))),
            ),
        ],
    });

    if let Some(emission) = &results.emission {
        let level = |(n, level): (usize, &Option<f32>)| {
            let offset = emission.start + n as f64 * emission.step;
            (offset / 1e3, level.map(f64::from))
        };
        let mut curves = vec![Curve::new(
            "Highest level",
            BLUE,
            emission.levels.iter().enumerate().map(level),
        )];
        for (low, high, limit) in EMISSION_LIMITS {
            for side in [-1.0, 1.0] {
                let name = if curves.len() == 1 { "Limit" } else { "" };
                let range = (side * low / 1e3, side * high / 1e3);
                curves.push(Curve::limit(name, range, limit));
            }
        }
        charts.push(Chart {
            title: "RF spectrum (dB relative to the carrier without modulation, 1 kHz)",
            x_label: "Distance from the carrier (kHz)",
            x: (emission.start / 1e3, -emission.start / 1e3),
            y: (-80.0, 0.0),
            y_text: number,
            curves,
        });
    }
    charts
}

pub fn render(document: &Document) -> Vec<u8> {
    let mut writer = Writer::new();
    let title = format!(
        "FM measurement report: {} MHz, {}",
        document.conditions.frequency_mhz, document.started
    );
    writer.y -= 14.0;
    let y = writer.y;
    writer.text(
        (MARGIN, y),
        "FM measurement report",
        Font::Bold,
        18.0,
        BLACK,
    );
    writer.y -= 8.0;

    let plan = &document.plan;
    let frequency = format!("{} MHz", document.conditions.frequency_mhz);
    writer.pairs(
        [
            ("Frequency", frequency.as_str()),
            ("Station", document.station()),
            ("Measurement location", &plan.place),
            ("Operator", &plan.operator),
            ("Start", &document.started),
            ("Limits", document.conditions.standard.title()),
            ("Notes", &plan.notes),
        ]
        .into_iter(),
    );

    let (verdict, explanation, color) = verdict_text(document.assessment.verdict);
    writer.y -= 26.0;
    let y = writer.y;
    writer.text((MARGIN, y), verdict, Font::Bold, 16.0, color);
    writer.paragraph(explanation, 9.0, BLACK);

    writer.heading("Quality of the reception");
    writer.checks(&document.assessment.reception);
    writer.heading("Station");
    writer.checks(&document.assessment.station);
    // The title must be on the same page as the first chart.
    writer.need(CHART_SPACE + 28.0);
    writer.heading("Graphs");
    for chart in charts(document) {
        writer.chart(&chart);
    }
    for (title, rows) in [
        ("RDS data", &document.rds),
        ("Settings of the measurement", &document.settings),
    ] {
        if !rows.is_empty() {
            writer.heading(title);
            let rows = rows.iter();
            writer.pairs(rows.map(|(name, value)| (name.as_str(), value.as_str())));
        }
    }
    writer.y -= 10.0;
    writer.paragraph(
        &format!(
            "Made by {}. The program measures the received signal during the normal program of the \
             station. The audio response, the distortion, the FM noise, the stereo separation and \
             the crosstalk need test signals, thus they are not in this report. This report is not \
             an official document of an authority.",
            document.program
        ),
        7.5,
        GRAY,
    );
    writer.finish(&title)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_texts_have_more_lines() {
        let width = 60.0;
        let text = "One two three abcdefghijklmnopqrstuvwxyz\u{e7}\u{e3}o four";
        let lines = wrap(text, Font::Normal, 8.0, width);
        assert!(lines.len() > 3);
        for line in &lines {
            assert!(Font::Normal.text_width(line, 8.0) <= width, "{line}");
        }
        let without_spaces = |text: &str| text.replace(' ', "");
        assert_eq!(without_spaces(&lines.concat()), without_spaces(text));
    }

    #[test]
    fn unknown_characters_are_replaced() {
        assert_eq!(encode("R\u{e1}dio \u{2212}1 \u{416}"), b"R\xe1dio -1 ?");
    }

    #[test]
    fn axis_has_round_values() {
        let values: Vec<f64> = ticks((-600.0, 600.0)).collect();
        assert_eq!(values.first(), Some(&-600.0));
        assert_eq!(values.len(), 7);
    }
}
