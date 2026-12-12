//! Enrich tracker inputs with acquisition, location and client details.
mod attribution;
#[cfg(test)]
mod tests;
mod types;

use std::{net::IpAddr, path::Path};
use types::Location;
pub use types::{Acquisition, Details, Input};

use actix_web::{HttpRequest, http::header};
use url::Url;

use crate::{
    client_ip::ProxyConfig,
    config::MAX_TELEMETRY_LABEL_BYTES,
    ga4_sources::SourceCategories,
    geography::Countries,
    model::{SiteId, Sites},
    referrers::Referrers,
    user_agents::{Client, Parser, shared_parser},
};

pub struct Collector {
    proxy: ProxyConfig,
    skip_location_headers: bool,
    user_agents: &'static Parser,
    referrers: Referrers,
    ga4_sources: SourceCategories,
    countries: Countries,
}

impl Collector {
    pub fn source_icon_host(&self, label: &str) -> Option<String> {
        self.referrers.icon_host(label)
    }

    pub fn load(
        proxy: ProxyConfig,
        skip_location_headers: bool,
        geo_database: Option<&Path>,
        ga4_source_categories: Option<&Path>,
    ) -> anyhow::Result<Self> {
        Ok(Self {
            proxy,
            skip_location_headers,
            user_agents: shared_parser()?,
            referrers: Referrers::load()?,
            ga4_sources: SourceCategories::load(ga4_source_categories)?,
            countries: Countries::load(geo_database)?,
        })
    }

    pub fn collect(
        &self,
        input: Input,
        url: &Url,
        request: &HttpRequest,
        sites: &Sites,
        site: &SiteId,
    ) -> Details {
        let acquisition =
            self.attribution(input.campaign, input.referrer.as_deref(), url, sites, site);
        let (browser, operating_system, device) = client(
            self.user_agents,
            header_value(request, header::USER_AGENT.as_str()),
        );
        let (country, region, city) = self.location(request, &input.location);

        Details {
            session_id: input.session_id,
            visitor_id: input.visitor_id,
            acquisition,
            country,
            region,
            city,
            browser,
            operating_system,
            device,
        }
    }

    fn location(
        &self,
        request: &HttpRequest,
        location: &Location,
    ) -> (Option<String>, Option<String>, Option<String>) {
        let (country, region, city) = if self.skip_location_headers {
            (None, None, None)
        } else if self.proxy.trusts_peer(request) {
            (
                header_value(request, "x-bucketstream-country"),
                header_value(request, "x-bucketstream-region"),
                header_value(request, "x-bucketstream-city"),
            )
        } else {
            (
                location.country.as_deref(),
                location.region.as_deref(),
                location.city.as_deref(),
            )
        };
        if let Some(country) = country.and_then(country_code) {
            return (Some(country), region.and_then(label), city.and_then(label));
        }
        let country = self
            .client_ip(request)
            .and_then(|ip| self.countries.lookup(ip))
            .and_then(country_code);
        (country, None, None)
    }

    pub fn client_ip(&self, request: &HttpRequest) -> Option<IpAddr> {
        self.proxy.client_ip(request)
    }
}

fn country_code(value: &str) -> Option<String> {
    let code = value.trim();
    (code.len() == 2 && code.bytes().all(|b| b.is_ascii_alphabetic()))
        .then(|| code.to_ascii_uppercase())
        .filter(|code| code != "XX" && code != "ZZ")
}

fn label(value: &str) -> Option<String> {
    let value = value.trim();
    (!value.is_empty()
        && value.len() <= MAX_TELEMETRY_LABEL_BYTES
        && !value.chars().any(char::is_control))
    .then(|| value.to_owned())
}

fn header_value<'a>(request: &'a HttpRequest, name: &str) -> Option<&'a str> {
    request.headers().get(name)?.to_str().ok()
}

fn client(parser: &Parser, agent: Option<&str>) -> Client {
    parser.parse(agent)
}
