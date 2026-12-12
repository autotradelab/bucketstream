//! Domain types shared by collection, storage and reporting.
mod event;
mod identifiers;
mod site;
#[cfg(test)]
mod tests;

pub use event::{Event, EventName, IncomingEvent};
pub use identifiers::{EventId, Hostname, Sequence, SiteId, UnixSecond};
pub use site::{Site, Sites};
