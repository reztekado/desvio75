//! The user guide and the other documents. They are a part of the program, thus the page shows
//! them without the internet.

use pulldown_cmark::{Options, Parser, html};
use std::fmt::Write;

/// File name, name in the list and text of each document.
macro_rules! documents {
    ($($name:literal: $title:literal),* $(,)?) => {
        [$(($name, $title, include_str!(concat!("../../../docs/", $name)))),*]
    };
}

const DOCUMENTS: [(&str, &str, &str); 12] = documents![
    "guide.md": "User guide",
    "display.md": "Web page",
    "calibration.md": "Calibration",
    "measurements.md": "Measurements",
    "accuracy.md": "Accuracy",
    "report.md": "Report",
    "scan.md": "Scan and harmonics",
    "monitoring.md": "Logger and alarms",
    "recording.md": "Recordings and condition",
    "adjustment.md": "Adjustment",
    "uecp.md": "RDS encoders (UECP)",
    "remote.md": "Remote access and update",
];

/// The web page of a document. `None` if it does not exist.
pub fn page(name: &str) -> Option<String> {
    let (_, title, text) = DOCUMENTS.iter().find(|document| document.0 == name)?;
    let mut page = format!(
        "<!DOCTYPE html>\n<html lang=\"en\" data-theme=\"dark\">\n<head>\n<meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
         <title>{title} – Desvio75</title>\n<link rel=\"icon\" href=\"/icon.svg\">\n\
         <link rel=\"stylesheet\" href=\"/style.css\">\n</head>\n<body id=\"guide\">\n<nav>\n"
    );
    for (other, title, _) in DOCUMENTS {
        let mark = if other == name {
            " aria-current=\"page\""
        } else {
            ""
        };
        let _ = writeln!(page, "<a href=\"/guide/{other}\"{mark}>{title}</a>");
    }
    page += "</nav>\n<article>\n";
    html::push_html(&mut page, Parser::new_ext(text, Options::ENABLE_TABLES));
    page += "</article>\n</body>\n</html>\n";
    Some(page)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_links_between_the_documents_are_correct() {
        for (name, _, _) in DOCUMENTS {
            let page = page(name).unwrap();
            assert!(page.contains("<h1>"), "{name}");
            for link in page.split("href=\"").skip(1) {
                let link = link.split('"').next().unwrap();
                let link = link.strip_prefix("/guide/").unwrap_or(link);
                let is_known = ["https://", "http://127.0.0.1", "/style.css", "/icon.svg"]
                    .iter()
                    .any(|start| link.starts_with(start))
                    || DOCUMENTS.iter().any(|document| document.0 == link);
                assert!(is_known, "{name}: {link}");
            }
        }
        assert!(page("../README.md").is_none());
    }
}
