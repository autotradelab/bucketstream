use serde::{Deserialize, Serialize};

// Keep wire names, result decoding and the allowed SQL columns in sync.
// Declaration order also determines the serialized order of report sections.
macro_rules! dimensions {
    ($($variant:ident => ($name:literal, $column:literal)),+ $(,)?) => {
        #[cfg_attr(test, derive(schemars::JsonSchema))]
        #[derive(Clone, Copy, Debug, Ord, PartialOrd, PartialEq, Eq, Deserialize, Serialize)]
        pub enum Dimension {
            $(#[serde(rename = $name)] $variant),+
        }

        impl Dimension {
            pub(super) const ALL: &[Self] = &[$(Self::$variant),+];
            pub(super) fn column(self) -> (&'static str, &'static str) {
                match self { $(Self::$variant => ($name, $column)),+ }
            }
        }

        impl TryFrom<String> for Dimension {
            type Error = anyhow::Error;
            fn try_from(value: String) -> anyhow::Result<Self> {
                match value.as_str() {
                    $($name => Ok(Self::$variant),)+
                    _ => anyhow::bail!("unknown breakdown dimension"),
                }
            }
        }
    };
}

dimensions! {
    Channels => ("channels", "channel"),
    Sources => ("sources", "source"),
    Referrers => ("referrers", "referrer_host"),
    Campaigns => ("campaigns", "campaign"),
    CampaignSources => ("campaign_sources", "campaign_source"),
    CampaignMedia => ("campaign_media", "campaign_medium"),
    CampaignContent => ("campaign_content", "campaign_content"),
    CampaignTerms => ("campaign_terms", "campaign_term"),
    Pages => ("pages", "path"),
    EntryPages => ("entry_pages", "entry"),
    ExitPages => ("exit_pages", "exit"),
    Countries => ("countries", "country_name"),
    Regions => ("regions", "region"),
    Cities => ("cities", "city"),
    Browsers => ("browsers", "browser"),
    OperatingSystems => ("operating_systems", "operating_system"),
    Devices => ("devices", "device"),
    Events => ("events", "name"),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Section {
    #[default]
    All,
    Visible,
    #[serde(untagged)]
    Single(Dimension),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Measure {
    #[default]
    Visitors,
    Count,
}
pub(super) const VISIBLE: &[Dimension] = &[
    Dimension::Channels,
    Dimension::Countries,
    Dimension::Browsers,
    Dimension::Campaigns,
    Dimension::Events,
];
