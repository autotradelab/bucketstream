use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Default, Deserialize)]
pub struct Input {
    pub(super) referrer: Option<String>,
    pub(super) session_id: Option<u64>,
    pub(super) visitor_id: Option<Uuid>,
    #[serde(default)]
    pub(super) campaign: Campaign,
    #[serde(default)]
    pub(super) location: Location,
}

#[derive(Default, Deserialize)]
pub(super) struct Campaign {
    pub(super) source: Option<String>,
    pub(super) medium: Option<String>,
    pub(super) name: Option<String>,
    pub(super) content: Option<String>,
    pub(super) term: Option<String>,
}

#[derive(Default, Deserialize)]
pub(super) struct Location {
    pub(super) country: Option<String>,
    pub(super) region: Option<String>,
    pub(super) city: Option<String>,
}

#[derive(Serialize)]
pub struct Details {
    pub session_id: Option<u64>,
    pub visitor_id: Option<Uuid>,
    #[serde(flatten)]
    pub acquisition: Acquisition,
    pub(super) country: Option<String>,
    pub(super) region: Option<String>,
    pub(super) city: Option<String>,
    pub(super) browser: Option<String>,
    pub(super) operating_system: Option<String>,
    pub(super) device: Option<&'static str>,
}

#[derive(Serialize, Deserialize)]
pub struct Acquisition {
    pub(super) channel: Option<String>,
    pub(super) source: Option<String>,
    pub(super) referrer_host: Option<String>,
    #[serde(default)]
    pub(super) referrer_host_recorded: bool,
    pub(super) campaign: Option<String>,
    pub(super) campaign_source: Option<String>,
    pub(super) campaign_medium: Option<String>,
    pub(super) campaign_content: Option<String>,
    pub(super) campaign_term: Option<String>,
}

impl Acquisition {
    pub fn starts_new_campaign(&self, landing: &Self) -> bool {
        [
            (&self.campaign, &landing.campaign),
            (&self.campaign_source, &landing.campaign_source),
            (&self.campaign_medium, &landing.campaign_medium),
            (&self.campaign_content, &landing.campaign_content),
            (&self.campaign_term, &landing.campaign_term),
        ]
        .into_iter()
        .any(|(incoming, previous)| incoming.is_some() && incoming != previous)
    }
}
