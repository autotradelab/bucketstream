//! Resolve UTM values and external referrers into acquisition channels.
use super::{Acquisition, Collector, label, types::Campaign};
use crate::model::{Hostname, SiteId, Sites};
use url::Url;

impl Collector {
    pub(super) fn attribution(
        &self,
        mut campaign: Campaign,
        referrer_input: Option<&str>,
        url: &Url,
        sites: &Sites,
        site: &SiteId,
    ) -> Acquisition {
        for (key, value) in url.query_pairs() {
            let field = match key.as_ref() {
                "utm_source" => &mut campaign.source,
                "utm_medium" => &mut campaign.medium,
                "utm_campaign" => &mut campaign.name,
                "utm_content" => &mut campaign.content,
                "utm_term" => &mut campaign.term,
                _ => continue,
            };
            if field.is_none() {
                *field = label(&value);
            }
        }
        let source = campaign.source.as_deref().and_then(label);
        let medium = campaign.medium.as_deref().and_then(label);
        let content = campaign.content.as_deref().and_then(label);
        let term = campaign.term.as_deref().and_then(label);
        let campaign = campaign.name.as_deref().and_then(label);
        let referrer = referrer_input.and_then(|value| {
            let url = Url::parse(value).ok()?;
            if !matches!(url.scheme(), "http" | "https") {
                return None;
            }
            let host = Hostname::try_from(url.host_str()?.to_owned()).ok()?;
            (sites.host_site(&host) != Some(site)).then_some((host, url))
        });
        let matched = source
            .as_deref()
            .and_then(|source| self.referrers.by_campaign_source(source))
            .or_else(|| {
                referrer
                    .as_ref()
                    .and_then(|(host, url)| self.referrers.by_url(host.as_str(), url.path()))
            });
        let campaign_known =
            source.is_some() || campaign.is_some() || content.is_some() || term.is_some();
        let acquisition_known = referrer_input.is_some() || medium.is_some() || campaign_known;
        let source_channel = matched.map(|value| value.channel()).or_else(|| {
            source
                .as_deref()
                .and_then(|source| self.ga4_sources.by_source(source))
                .or_else(|| {
                    referrer
                        .as_ref()
                        .and_then(|(host, _)| self.ga4_sources.by_host(host.as_str()))
                })
        });
        let channel = acquisition_known.then(|| {
            channel(
                medium.as_deref(),
                source_channel,
                referrer.is_some(),
                campaign_known,
            )
        });
        let report_source = source
            .clone()
            .or_else(|| matched.map(|attribution| attribution.source.clone()))
            .or_else(|| referrer.as_ref().map(|(host, _)| host.as_str().to_owned()))
            .or_else(|| (channel == Some("Direct")).then(|| "Direct".to_owned()));
        Acquisition {
            channel: channel.map(str::to_owned),
            source: report_source,
            referrer_host: referrer.map(|(host, _)| host.as_str().to_owned()),
            referrer_host_recorded: true,
            campaign,
            campaign_source: source,
            campaign_medium: medium,
            campaign_content: content,
            campaign_term: term,
        }
    }
}

fn channel(
    medium: Option<&str>,
    source_channel: Option<&'static str>,
    has_referrer: bool,
    campaign_known: bool,
) -> &'static str {
    match medium.unwrap_or_default().to_ascii_lowercase().as_str() {
        "cpc" | "ppc" | "paidsearch" | "paid_search" => return "Paid search",
        "paid-social" | "paid_social" | "paidsocial" => return "Paid social",
        "social" | "organic_social" => return "Organic social",
        "email" | "newsletter" => return "Email",
        "display" | "cpm" => return "Display",
        "organic" => return "Organic search",
        _ => {}
    }
    if let Some(channel) = source_channel {
        channel
    } else if medium.is_some() || campaign_known {
        "Other campaigns"
    } else if has_referrer {
        "Referral"
    } else {
        "Direct"
    }
}
