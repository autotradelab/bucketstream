//! Offline user-agent parsing. Device detection belongs to the Matomo parser;
//! browser and OS names pass through unchanged; only device types are grouped.
use std::{
    collections::HashMap,
    path::Path,
    sync::{Mutex, OnceLock},
};

use anyhow::{Context, Result};
use device_detector_rs::{DeviceDetector, DeviceType};

use crate::config::{MAX_USER_AGENT_BYTES, USER_AGENT_CACHE_CAPACITY, device_rules_dir};

pub type Client = (Option<String>, Option<String>, Option<&'static str>);

pub struct Parser {
    detector: DeviceDetector,
    cache: Mutex<HashMap<String, Client>>,
}

pub fn shared_parser() -> Result<&'static Parser> {
    static PARSER: OnceLock<Result<Parser, String>> = OnceLock::new();
    PARSER
        .get_or_init(|| Parser::load(&device_rules_dir()).map_err(|error| format!("{error:#}")))
        .as_ref()
        .map_err(|error| anyhow::anyhow!("{error}"))
}

impl Parser {
    fn load(directory: &Path) -> Result<Self> {
        let detector = DeviceDetector::from_dir(directory).with_context(|| {
            format!(
                "load Matomo device rules from BUCKETSTREAM_DEVICE_RULES_DIR at {}",
                directory.display()
            )
        })?;
        Ok(Self {
            detector,
            cache: Mutex::new(HashMap::new()),
        })
    }

    pub fn parse(&self, agent: Option<&str>) -> Client {
        let Some(agent) =
            agent.filter(|agent| !agent.is_empty() && agent.len() <= MAX_USER_AGENT_BYTES)
        else {
            return (None, None, None);
        };
        if let Ok(cache) = self.cache.lock()
            && let Some(cached) = cache.get(agent)
        {
            return cached.clone();
        }
        let parsed = self.detect(agent);
        let Ok(mut cache) = self.cache.lock() else {
            return parsed;
        };
        if cache.len() >= USER_AGENT_CACHE_CAPACITY {
            // A bounded working set; never retain an unbounded stream of UA strings.
            if let Some(key) = cache.keys().next().cloned() {
                cache.remove(&key);
            }
        }
        cache.insert(agent.to_owned(), parsed.clone());
        parsed
    }

    fn detect(&self, agent: &str) -> Client {
        let detected = self.detector.parse(agent);
        // Classification only: bot events are not dropped by this adapter.
        if detected.is_bot() {
            return (None, None, None);
        }
        let browser = detected.client.map(|client| client.name.into_owned());
        let os = detected.os.map(|os| os.name.into_owned());
        let device = detected
            .device
            .and_then(|device| report_device(device.kind));
        (browser, os, device)
    }
}

fn report_device(kind: Option<DeviceType>) -> Option<&'static str> {
    // Group upstream categories into existing reports; detection stays upstream.
    match kind? {
        DeviceType::Desktop | DeviceType::Notebook | DeviceType::Tv | DeviceType::Console => {
            Some("Desktop")
        }
        DeviceType::Tablet | DeviceType::CarBrowser => Some("Tablet"),
        DeviceType::Smartphone
        | DeviceType::FeaturePhone
        | DeviceType::Phablet
        | DeviceType::PortableMediaPlayer
        | DeviceType::Wearable
        | DeviceType::Camera => Some("Mobile"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn poisoned_cache_still_returns_detected_client() {
        // A separate parser avoids poisoning the process-wide parser used by other tests.
        let parser = Parser::load(&device_rules_dir()).unwrap();
        let agent = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0.0.0 Safari/537.36";
        let expected = parser.parse(Some(agent));
        assert!(expected.0.is_some());
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = parser.cache.lock().unwrap();
            panic!("simulate a panic during cache update");
        }));
        assert_eq!(parser.parse(Some(agent)), expected);
    }

    #[test]
    fn maps_parser_categories_without_guessing_unknown_devices() {
        for kind in [
            DeviceType::Smartphone,
            DeviceType::Phablet,
            DeviceType::FeaturePhone,
        ] {
            assert_eq!(report_device(Some(kind)), Some("Mobile"));
        }
        assert_eq!(report_device(Some(DeviceType::Tablet)), Some("Tablet"));
        assert_eq!(report_device(Some(DeviceType::Desktop)), Some("Desktop"));
        assert_eq!(report_device(Some(DeviceType::Tv)), Some("Desktop"));
        assert_eq!(report_device(None), None);
        assert_eq!(report_device(Some(DeviceType::Peripheral)), None);
    }

    #[test]
    fn cache_is_bounded_and_preserves_detected_values() {
        let parser = shared_parser().unwrap();
        let expected = parser.parse(Some("UnknownClient"));
        assert_eq!(expected, (None, None, None));
        assert_eq!(parser.parse(Some("UnknownClient")), expected);
        // Seed cheap cached entries rather than reparsing thousands of artificial UAs.
        {
            let mut cache = parser.cache.lock().unwrap();
            cache.clear();
            for index in 0..USER_AGENT_CACHE_CAPACITY {
                cache.insert(format!("cached-{index}"), expected.clone());
            }
        }
        parser.parse(Some("UnknownClient-extra"));
        assert!(parser.cache.lock().unwrap().len() <= USER_AGENT_CACHE_CAPACITY);
    }
}
