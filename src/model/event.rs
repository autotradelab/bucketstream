use super::{EventId, Hostname, SiteId, UnixSecond};
use crate::config::MAX_EVENT_NAME_BYTES;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use url::Url;

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(try_from = "String")]
pub struct EventName(String);

impl TryFrom<String> for EventName {
    type Error = anyhow::Error;

    fn try_from(value: String) -> Result<Self> {
        ensure!(
            !value.trim().is_empty()
                && value.len() <= MAX_EVENT_NAME_BYTES
                && !value.chars().any(char::is_control),
            "invalid event name"
        );
        Ok(Self(value))
    }
}

impl EventName {
    pub(crate) const PAGEVIEW: &str = "pageview";

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug)]
pub struct Event {
    pub id: EventId,
    pub site: SiteId,
    pub host: Hostname,
    pub name: EventName,
    pub path: String,
    pub received: UnixSecond,
    pub details: Option<String>,
}

#[derive(Deserialize)]
pub struct IncomingEvent {
    pub event_id: Option<EventId>,
    pub domain: Hostname,
    pub name: EventName,
    pub url: Url,
    #[serde(flatten)]
    pub telemetry: crate::telemetry::Input,
}
