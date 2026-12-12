use std::{
    cmp::Reverse,
    collections::{HashMap, HashSet},
};

use crate::model::Hostname;
use anyhow::Context;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::path::Path;

// Preferred favicon domains when provider rules contain regional, app, or service hosts.
const ICON_HOST_OVERRIDES: &[(&str, &str)] = &[
    ("Google", "google.com"),
    ("Yahoo!", "yahoo.com"),
    ("Bing", "bing.com"),
    ("Yandex", "yandex.com"),
    ("LinkedIn", "linkedin.com"),
    ("Snapchat", "snapchat.com"),
    ("Mailchimp", "mailchimp.com"),
    ("earthlink", "earthlink.net"),
    ("Google Gemini", "gemini.google.com"),
    ("ChatGPT", "chatgpt.com"),
    ("Claude", "claude.ai"),
    ("Perplexity", "perplexity.ai"),
    ("Microsoft Copilot", "copilot.microsoft.com"),
];

#[derive(Clone, Copy, Deserialize, Eq, Hash, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Medium {
    Unknown,
    Email,
    Social,
    Search,
    Paid,
    Chatbot,
}

#[derive(Deserialize)]
struct Provider {
    domains: Vec<String>,
    #[serde(default)]
    utm_sources: Vec<String>,
}

pub struct Attribution {
    medium: Medium,
    pub source: String,
}

impl Attribution {
    pub fn channel(&self) -> &'static str {
        match self.medium {
            Medium::Unknown => "Referral",
            Medium::Email => "Email",
            Medium::Social => "Organic social",
            Medium::Search => "Organic search",
            Medium::Paid => "Paid media",
            Medium::Chatbot => "AI assistants",
        }
    }
}

#[derive(Default)]
pub struct Referrers {
    domains: HashMap<String, Vec<(String, Attribution)>>,
    chatbot_sources: HashMap<String, Attribution>,
    icon_hosts: HashMap<String, String>,
    icon_domains: HashSet<String>,
}

impl Referrers {
    pub fn load() -> anyhow::Result<Self> {
        let configured = std::env::var_os("BUCKETSTREAM_REFERRER_RULES");
        let path = configured
            .as_deref()
            .map(Path::new)
            .unwrap_or(Path::new("vendor/snowplow-referer-parser/referers.yml"));
        if path == Path::new("off") {
            return Ok(Self::default());
        }
        let data = match std::fs::read_to_string(path) {
            Ok(data) => data,
            Err(error) if configured.is_none() && error.kind() == std::io::ErrorKind::NotFound => {
                eprintln!(
                    "warning: default referrer rules {} not found ({error}). Provider matching disabled. Set BUCKETSTREAM_REFERRER_RULES to a YAML path or off.",
                    path.display()
                );
                return Ok(Self::default());
            }
            Err(error) => {
                return Err(error).with_context(|| {
                    format!("read BUCKETSTREAM_REFERRER_RULES at {}", path.display())
                });
            }
        };
        Self::from_text(&data)
            .with_context(|| format!("parse BUCKETSTREAM_REFERRER_RULES at {}", path.display()))
    }

    fn from_text(data: &str) -> anyhow::Result<Self> {
        let providers: HashMap<Medium, HashMap<String, Provider>> = serde_yaml_ng::from_str(data)?;
        // A replacement file may contain private hostnames. Only the reviewed
        // snapshot can authorize additional requests to the favicon service.
        const PUBLIC_RULES_SHA256: [u8; 32] = [
            0x3d, 0xdb, 0x71, 0xdd, 0x36, 0x47, 0xd5, 0xe6, 0x47, 0x4d, 0xdf, 0x73, 0x7a, 0x39,
            0x5b, 0x96, 0xff, 0xd3, 0xac, 0x46, 0xd1, 0xfa, 0xad, 0xdb, 0x3c, 0xab, 0x77, 0x52,
            0x81, 0xfb, 0x34, 0x7d,
        ];
        let public_icons = Sha256::digest(data.as_bytes()).as_slice() == PUBLIC_RULES_SHA256;
        let mut rules = Self::default();
        for (medium, providers) in providers {
            for (source, provider) in providers {
                for rule in provider.domains {
                    let (host, path) = rule.split_at(rule.find('/').unwrap_or(rule.len()));
                    if public_icons && let Some(domain) = icon_domain(host) {
                        rules.icon_domains.insert(domain.clone());
                        let chosen = rules
                            .icon_hosts
                            .entry(source.to_ascii_lowercase())
                            .or_insert_with(|| domain.clone());
                        // Prefer the shortest, least nested host regardless of rule order.
                        if (domain.matches('.').count(), domain.len(), &domain)
                            < (chosen.matches('.').count(), chosen.len(), &*chosen)
                        {
                            *chosen = domain;
                        }
                    }
                    rules
                        .domains
                        .entry(host.to_ascii_lowercase())
                        .or_default()
                        .push((
                            path.trim_end_matches('/').to_owned(),
                            Attribution {
                                medium,
                                source: source.clone(),
                            },
                        ));
                }
                if medium == Medium::Chatbot {
                    for alias in provider.utm_sources {
                        rules.chatbot_sources.insert(
                            alias.to_ascii_lowercase(),
                            Attribution {
                                medium,
                                source: source.clone(),
                            },
                        );
                    }
                }
            }
        }
        for paths in rules.domains.values_mut() {
            paths.sort_unstable_by_key(|(path, _)| Reverse(path.len()));
        }
        for &(source, host) in ICON_HOST_OVERRIDES {
            rules
                .icon_hosts
                .insert(source.to_ascii_lowercase(), host.to_owned());
        }
        Ok(rules)
    }

    pub fn icon_host(&self, source: &str) -> Option<String> {
        let source = source.trim().to_ascii_lowercase();
        self.icon_hosts.get(&source).cloned().or_else(|| {
            // Only use hostnames from the shipped provider registry. A
            // public DNS suffix does not make an observed hostname public.
            let host = icon_domain(&source)?;
            self.icon_domains.contains(&host).then_some(host)
        })
    }

    pub fn by_url(&self, mut host: &str, path: &str) -> Option<&Attribution> {
        loop {
            if let Some(paths) = self.domains.get(host)
                && let Some((_, attribution)) = paths.iter().find(|(prefix, _)| {
                    path == prefix
                        || path
                            .strip_prefix(prefix)
                            .is_some_and(|tail| tail.starts_with('/'))
                })
            {
                return Some(attribution);
            }
            host = host.split_once('.')?.1;
        }
    }

    pub fn by_campaign_source(&self, source: &str) -> Option<&Attribution> {
        self.chatbot_sources
            .get(source.to_ascii_lowercase().as_str())
    }
}

// Only DNS names, never URLs, paths, credentials, ports or bare campaign labels.
pub fn icon_domain(value: &str) -> Option<String> {
    let host = Hostname::try_from(value.to_owned()).ok()?;
    let name = host.as_str().strip_prefix("www.").unwrap_or(host.as_str());
    (name.contains('.') && !name.ends_with(".localhost") && !name.ends_with(".local"))
        .then(|| name.to_owned())
}

#[cfg(test)]
mod tests {
    use super::{Referrers, icon_domain};

    #[test]
    fn registry_covers_providers_without_changing_attribution() {
        let rules = Referrers::load().unwrap();
        assert!(rules.icon_hosts.len() > 300);
        for (source, host) in [
            (" Google ", "google.com"),
            ("GOOGLE GEMINI", "gemini.google.com"),
            ("ChatGPT", "chatgpt.com"),
            ("LinkedIn", "linkedin.com"),
            ("Hacker News", "news.ycombinator.com"),
        ] {
            assert_eq!(rules.icon_host(source).as_deref(), Some(host));
        }
        for source in [
            "Direct",
            "newsletter",
            "campaign name",
            "https://user:password@example.com",
            "example.com/path",
            "127.0.0.1",
            "example.com:80",
            "user@example.com",
            "localhost",
            "host.local",
            "internal.example.com",
            "https://internal.example.com/path",
            "internal.google.com",
        ] {
            assert_eq!(rules.icon_host(source), None, "{source}");
        }
        assert_eq!(
            icon_domain("WWW.Example.com.").as_deref(),
            Some("example.com")
        );
    }

    #[test]
    fn custom_attribution_does_not_authorize_remote_icons() -> anyhow::Result<()> {
        let rules = Referrers::from_text(
            "unknown:\n  Internal Portal:\n    domains: [portal.example.com]",
        )?;
        assert!(rules.by_url("portal.example.com", "/").is_some());
        assert!(rules.icon_host("Internal Portal").is_none());
        assert!(rules.icon_host("portal.example.com").is_none());
        assert_eq!(rules.icon_host("Google").as_deref(), Some("google.com"));
        Ok(())
    }

    #[test]
    fn snowplow_rules_match_specific_hosts_paths_and_chatbot_aliases() {
        let rules = Referrers::load().unwrap();
        for (host, path, expected) in [
            (
                "www.google.co.uk",
                "/search",
                Some(("Organic search", "Google")),
            ),
            ("mail.google.com", "/", Some(("Email", "Gmail"))),
            ("support.google.com", "/", Some(("Referral", "Google"))),
            (
                "gemini.google.com",
                "/",
                Some(("AI assistants", "Google Gemini")),
            ),
            (
                "ad.doubleclick.net",
                "/",
                Some(("Paid media", "Doubleclick")),
            ),
            ("www.reddit.com", "/", Some(("Organic social", "Reddit"))),
            (
                "orange.fr",
                "/webmail/inbox",
                Some(("Email", "Orange Webmail")),
            ),
            ("orange.fr", "/webmail-example", None),
            ("notgoogle.com", "/", None),
            ("google.com.test", "/", None),
        ] {
            let actual = rules
                .by_url(host, path)
                .map(|entry| (entry.channel(), entry.source.as_str()));
            assert_eq!(actual, expected, "{host}{path}");
        }
        let alias = rules.by_campaign_source("OPENAI.COM").unwrap();
        assert_eq!(
            (alias.channel(), alias.source.as_str()),
            ("AI assistants", "ChatGPT")
        );
    }
}
