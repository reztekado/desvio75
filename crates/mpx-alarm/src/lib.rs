//! Alarms for FM stations.
//!
//! [`Watcher`] compares the measurements with the limits of the user and gives an [`Event`] when an
//! alarm starts or ends. [`Notifier`] sends the events by email, SNMP and syslog.

mod notify;
mod rules;
mod snmp;
mod syslog;

pub use notify::{Email, EmailSecurity, Notifier, NotifyResult, NotifySettings};
pub use rules::{AlarmKind, Condition, Event, Rule, RuleSet, Station, Watcher};
