use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use url::Host;
use uuid::Uuid;

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Clone, Debug, Deserialize, Serialize, Eq, Hash, PartialEq)]
#[serde(try_from = "String")]
pub struct SiteId(String);

impl TryFrom<String> for SiteId {
    type Error = anyhow::Error;

    fn try_from(value: String) -> Result<Self> {
        if value.contains('.')
            && Hostname::try_from(value.clone()).is_ok_and(|host| host.as_str() == value)
        {
            return Ok(Self(value));
        }
        ensure!(
            !value.is_empty()
                && value.len() <= 63
                && value
                    .as_bytes()
                    .first()
                    .is_some_and(u8::is_ascii_alphanumeric)
                && value
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'),
            "invalid site ID"
        );
        Ok(Self(value))
    }
}

impl SiteId {
    pub(super) fn from_hostname(host: &Hostname) -> Self {
        Self(host.0.clone())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Clone, Debug, Deserialize, Serialize, Eq, Hash, PartialEq)]
#[serde(try_from = "String")]
pub struct Hostname(String);

impl TryFrom<String> for Hostname {
    type Error = anyhow::Error;

    fn try_from(value: String) -> Result<Self> {
        let Host::Domain(domain) = Host::parse(value.trim_end_matches('.'))? else {
            anyhow::bail!("expected a DNS hostname");
        };
        ensure!(
            domain.len() <= 253
                && domain.split('.').all(|label| {
                    !label.is_empty()
                        && label.len() <= 63
                        && !label.starts_with('-')
                        && !label.ends_with('-')
                        && label
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                }),
            "invalid DNS hostname"
        );
        Ok(Self(domain.to_ascii_lowercase()))
    }
}

impl Hostname {
    pub(super) fn canonical(&self) -> Self {
        Self(self.0.trim_start_matches("www.").to_owned())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Copy, Deserialize, Serialize, Debug, PartialEq, Eq)]
#[serde(transparent)]
pub struct EventId(pub Uuid);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Sequence(pub i64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct UnixSecond(pub i64);

impl UnixSecond {
    pub fn now() -> Self {
        Self(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("system time precedes Unix epoch")
                .as_secs() as i64,
        )
    }
}
