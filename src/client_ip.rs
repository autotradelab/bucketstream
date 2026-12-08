use std::net::IpAddr;

use actix_web::{HttpRequest, http::header::HeaderName};
use anyhow::{Context, Result};
use ip_network::IpNetwork;

pub(crate) fn parse_networks(value: &str) -> Result<Vec<IpNetwork>> {
    if value.trim().is_empty() {
        return Ok(Vec::new());
    }
    value
        .split(',')
        .map(|entry| {
            let entry = entry.trim();
            if let Ok(ip) = entry.parse::<IpAddr>() {
                return Ok(IpNetwork::from(ip.to_canonical()));
            }
            entry
                .parse::<IpNetwork>()
                .with_context(|| format!("invalid IP address or CIDR {entry:?}"))
        })
        .collect()
}

pub(crate) fn matches_network(networks: &[IpNetwork], ip: IpAddr) -> bool {
    let ip = ip.to_canonical();
    networks.iter().any(|network| network.contains(ip))
}

pub(crate) struct ProxyConfig {
    pub(crate) trusted: Vec<IpNetwork>,
    pub(crate) header: HeaderName,
    pub(crate) legacy_trust_any: bool,
    pub(crate) legacy_first_hop: bool,
}

impl Default for ProxyConfig {
    fn default() -> Self {
        Self {
            trusted: Vec::new(),
            header: HeaderName::from_static("x-real-ip"),
            legacy_trust_any: false,
            legacy_first_hop: false,
        }
    }
}

impl ProxyConfig {
    pub(crate) fn trusts_peer(&self, request: &HttpRequest) -> bool {
        self.legacy_trust_any
            || request
                .peer_addr()
                .is_some_and(|peer| matches_network(&self.trusted, peer.ip()))
    }

    pub(crate) fn client_ip(&self, request: &HttpRequest) -> Option<IpAddr> {
        if !self.trusts_peer(request) {
            return request.peer_addr().map(|peer| peer.ip().to_canonical());
        }
        let mut values = request.headers().get_all(&self.header);
        if self.header.as_str() != "x-forwarded-for" {
            let ip = parse_ip(values.next()?.to_str().ok()?)?;
            return values.next().is_none().then_some(ip);
        }
        if self.legacy_first_hop {
            return parse_ip(values.next()?.to_str().ok()?.split(',').next()?);
        }
        // Start at the socket peer and only follow hops vouched for by a trusted proxy.
        for value in values.rev() {
            for hop in value.to_str().ok()?.rsplit(',') {
                let ip = parse_ip(hop)?;
                if !matches_network(&self.trusted, ip) {
                    return Some(ip);
                }
            }
        }
        None
    }
}

fn parse_ip(value: &str) -> Option<IpAddr> {
    Some(value.trim().parse::<IpAddr>().ok()?.to_canonical())
}

#[cfg(test)]
mod tests {
    use super::*;
    use actix_web::test::TestRequest;

    #[test]
    fn stops_at_the_first_untrusted_hop_across_forwarded_header_lines() {
        let config = ProxyConfig {
            trusted: parse_networks("192.0.2.10, 10.0.0.0/8, 2001:db8:1::/48").unwrap(),
            header: HeaderName::from_static("x-forwarded-for"),
            ..ProxyConfig::default()
        };
        let request = TestRequest::default()
            .peer_addr("192.0.2.10:1234".parse().unwrap())
            .append_header(("x-forwarded-for", "198.51.100.99, 198.51.100.5"))
            .append_header(("x-forwarded-for", "10.0.0.25, 2001:db8:1::3"))
            .to_http_request();
        assert_eq!(
            config.client_ip(&request),
            Some("198.51.100.5".parse().unwrap())
        );
    }

    #[test]
    fn ignores_headers_from_untrusted_peers_and_rejects_bad_trusted_chains() {
        let config = ProxyConfig {
            trusted: parse_networks("10.0.0.0/8").unwrap(),
            header: HeaderName::from_static("x-forwarded-for"),
            ..ProxyConfig::default()
        };
        let request = |peer: &str, header| {
            TestRequest::default()
                .peer_addr(peer.parse().unwrap())
                .insert_header(("x-forwarded-for", header))
                .to_http_request()
        };
        assert_eq!(
            config.client_ip(&request("192.0.2.1:1234", "198.51.100.5")),
            Some("192.0.2.1".parse().unwrap())
        );
        assert_eq!(
            config.client_ip(&request("10.0.0.1:1234", "198.51.100.5, invalid")),
            None
        );
        assert_eq!(
            config.client_ip(&request("10.0.0.1:1234", "10.0.0.2")),
            None
        );
    }

    #[test]
    fn network_list_matches_canonical_ips_and_rejects_malformed_entries() {
        let networks = parse_networks("192.0.2.0/24, 2001:db8::1").unwrap();
        assert!(matches_network(
            &networks,
            "::ffff:192.0.2.12".parse().unwrap()
        ));
        assert!(matches_network(&networks, "2001:db8::1".parse().unwrap()));
        assert!(!matches_network(&networks, "2001:db8::2".parse().unwrap()));
        assert!(parse_networks("192.0.2.1, invalid").is_err());
    }
}
