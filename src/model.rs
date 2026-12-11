use std::collections::{HashMap, HashSet};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use url::{Host, Url};
use uuid::Uuid;

use crate::config::MAX_EVENT_NAME_BYTES;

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
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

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
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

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

#[derive(Clone, Copy, Deserialize, Serialize, Debug, PartialEq, Eq)]
#[serde(transparent)]
pub struct EventId(pub Uuid);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Sequence(pub i64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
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

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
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

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Site {
    pub id: SiteId,
    pub host: Hostname,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub goals: Vec<EventName>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub funnels: Vec<crate::funnels::Funnel>,
}

impl Site {
    pub fn new(host: Hostname) -> Self {
        let host = canonical_hostname(&host);
        Self {
            id: SiteId(host.0.clone()),
            host,
            goals: vec![],
            funnels: vec![],
        }
    }

    pub fn report_hosts(&self) -> Vec<Hostname> {
        let mut hosts = vec![self.host.clone()];
        if let Ok(www) = Hostname::try_from(format!("www.{}", self.host.as_str())) {
            hosts.push(www);
        }
        hosts
    }
}

pub struct Sites {
    ordered: Vec<Site>,
    by_id: HashMap<SiteId, usize>,
    by_host: HashMap<Hostname, SiteId>,
}

impl Sites {
    pub fn from_bootstrap(json: &[u8]) -> Result<Self> {
        let hosts: Vec<Hostname> =
            serde_json::from_slice(json).context("expected a JSON array of DNS hostnames")?;
        Self::from_ordered(hosts.into_iter().map(Site::new).collect())
    }

    pub fn parse(json: &[u8]) -> Result<Self> {
        let mut ordered: Vec<Site> =
            serde_json::from_slice(json).context("invalid site manifest")?;
        for site in &mut ordered {
            site.host = canonical_hostname(&site.host);
        }
        Self::from_ordered(ordered)
    }

    pub fn from_ordered(ordered: Vec<Site>) -> Result<Self> {
        for site in &ordered {
            let mut names = HashSet::new();
            for funnel in &site.funnels {
                funnel.validate().map_err(anyhow::Error::msg)?;
                ensure!(names.insert(funnel.name.as_str()), "duplicate funnel name");
            }
            ensure!(
                site.goals
                    .iter()
                    .all(|goal| goal.as_str() != EventName::PAGEVIEW)
                    && site
                        .goals
                        .iter()
                        .map(EventName::as_str)
                        .collect::<HashSet<_>>()
                        .len()
                        == site.goals.len(),
                "goals must be distinct custom event names"
            );
        }
        let mut by_id = HashMap::new();
        let mut by_host = HashMap::new();
        for (index, site) in ordered.iter().enumerate() {
            ensure!(
                by_id.insert(site.id.clone(), index).is_none(),
                "duplicate site {}",
                site.id.as_str()
            );
            ensure!(
                by_host.insert(site.host.clone(), site.id.clone()).is_none(),
                "host {} is configured more than once",
                site.host.as_str()
            );
        }
        Ok(Self {
            ordered,
            by_id,
            by_host,
        })
    }

    pub fn ordered(&self) -> &[Site] {
        &self.ordered
    }

    pub fn get(&self, id: &SiteId) -> Option<&Site> {
        self.by_id.get(id).map(|&index| &self.ordered[index])
    }

    pub fn host_site(&self, host: &Hostname) -> Option<&SiteId> {
        self.by_host.get(&self.canonical_host(host))
    }

    pub fn canonical_host(&self, host: &Hostname) -> Hostname {
        canonical_hostname(host)
    }
}

fn canonical_hostname(host: &Hostname) -> Hostname {
    let bare = host.0.trim_start_matches("www.");
    Hostname(bare.to_owned())
}

#[cfg(test)]
mod www_grouping_tests {
    use super::*;

    #[test]
    fn an_empty_registry_can_be_bootstrapped_and_loaded() {
        for sites in [Sites::from_bootstrap(b"[]"), Sites::parse(b"[]")] {
            let sites = sites.unwrap();
            assert!(sites.ordered().is_empty());
        }
    }

    fn site(id: &str, host: &str) -> Site {
        let mut site = Site::new(Hostname::try_from(host.to_owned()).unwrap());
        site.id = SiteId::try_from(id.to_owned()).unwrap();
        site
    }

    #[test]
    fn bootstrap_assigns_canonical_host_ids_and_manifest_preserves_stored_ids() {
        let sites = Sites::from_bootstrap(br#"["WWW.Example.com.", "app.example.com"]"#).unwrap();
        assert!(
            sites.ordered()
                == [
                    site("example.com", "example.com"),
                    site("app.example.com", "app.example.com"),
                ]
        );
        assert!(Sites::from_bootstrap(br#"["example.com","www.example.com"]"#).is_err());
        let stored = br#"[{"id":"custom-id","host":"example.com"}]"#;
        assert!(Sites::from_bootstrap(stored).is_err());
        assert_eq!(
            Sites::parse(stored).unwrap().ordered()[0].id.as_str(),
            "custom-id"
        );
    }

    #[test]
    fn aliases_resolve_to_one_canonical_host() {
        let sites = Sites::parse(br#"[{"id":"one","host":"www.example.com"}]"#).unwrap();
        let www = Hostname::try_from("www.example.com".to_owned()).unwrap();
        let bare = Hostname::try_from("example.com".to_owned()).unwrap();
        assert!(Sites::parse(br#"[{"id":"one","hosts":["example.com"]}]"#).is_err());
        assert_eq!(
            serde_json::to_value(sites.ordered()).unwrap(),
            serde_json::json!([{"id":"one","host":"example.com"}])
        );
        assert_eq!(sites.canonical_host(&www), bare);
        assert_eq!(sites.host_site(&www), sites.host_site(&bare));
        assert_eq!(sites.ordered()[0].host, bare);
        let reports = sites.ordered()[0].report_hosts();
        assert!(reports.contains(&www));
    }

    #[test]
    fn aliases_cannot_be_owned_by_different_sites() {
        assert!(
            Sites::from_ordered(vec![
                site("one", "example.com"),
                site("two", "www.example.com")
            ])
            .is_err()
        );
    }

    #[test]
    fn subdomains_have_independent_sites() {
        let sites = Sites::from_ordered(vec![
            site("one", "example.com"),
            site("two", "app.example.com"),
        ])
        .unwrap();
        let host = Hostname::try_from("www.app.example.com".to_owned()).unwrap();
        assert_eq!(sites.host_site(&host).unwrap().as_str(), "two");
    }
}
