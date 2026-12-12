use super::{EventName, Hostname, SiteId};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

#[cfg_attr(test, derive(schemars::JsonSchema))]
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
        let host = host.canonical();
        Self {
            id: SiteId::from_hostname(&host),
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
            site.host = site.host.canonical();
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
        host.canonical()
    }
}
