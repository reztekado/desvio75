//! CPU usage of this program for the status bar.

use crate::engine::Message;
use cpu_time::ProcessTime;
use serde_json::json;
use std::convert::Infallible;
use std::time::Duration;
use tokio::sync::broadcast;
use tokio::time::{Instant, sleep};

const INTERVAL: Duration = Duration::from_secs(3);

/// Sends the mean usage of each interval to all pages. 100% is one CPU core.
pub async fn send_usage(messages: &broadcast::Sender<Message>) -> Infallible {
    let read = || (Instant::now(), ProcessTime::try_now().ok());
    let mut before = read();
    loop {
        sleep(INTERVAL).await;
        let now = read();
        if let (Some(start), Some(end)) = (before.1, now.1) {
            let used = end.duration_since(start).div_duration_f64(now.0 - before.0);
            let text = json!({ "type": "cpu", "percent": 100.0 * used }).to_string();
            // Without a page, there is no receiver.
            let _ = messages.send(Message::Text(text.into()));
        }
        before = now;
    }
}
