use super::*;
use actix_web::test::TestRequest;

#[test]
fn sessions_require_unsigned_integer_ids() {
    let input: Input = serde_json::from_str(r#"{"session_id":18446744073709551615}"#).unwrap();
    assert_eq!(input.session_id, Some(u64::MAX));
    for invalid in [
        r#"{"session_id":-1}"#,
        r#"{"session_id":"00112233-4455-6677-8899-aabbccddeeff"}"#,
    ] {
        assert!(serde_json::from_str::<Input>(invalid).is_err());
    }
}

#[test]
fn retains_referrer_host_independently_of_source_and_utm() {
    let collector = Collector::load(ProxyConfig::default(), false, None, None).unwrap();
    let sites = Sites::from_ordered(
        serde_json::from_value(serde_json::json!([
            {"id":"one", "host":"example.com"}
        ]))
        .unwrap(),
    )
    .unwrap();
    let site = SiteId::try_from("one".to_owned()).unwrap();
    let request = TestRequest::default().to_http_request();
    for (referrer, query, expected_source, expected_host) in [
        (
            Some("https://www.google.de/search?secret=yes"),
            "",
            Some("Google"),
            Some("www.google.de"),
        ),
        (
            Some("https://blog.example.net/post"),
            "?utm_source=newsletter",
            Some("newsletter"),
            Some("blog.example.net"),
        ),
        (
            Some("https://www.example.com/account"),
            "",
            Some("Direct"),
            None,
        ),
        (Some("javascript:bad"), "", Some("Direct"), None),
        (Some(""), "", Some("Direct"), None),
        (None, "?utm_source=launch", Some("launch"), None),
    ] {
        let details = collector.collect(
            Input {
                referrer: referrer.map(str::to_owned),
                ..Input::default()
            },
            &Url::parse(&format!("https://example.com/{query}")).unwrap(),
            &request,
            &sites,
            &site,
        );
        assert_eq!(details.acquisition.source.as_deref(), expected_source);
        assert_eq!(details.acquisition.referrer_host.as_deref(), expected_host);
        assert!(details.acquisition.referrer_host_recorded);
    }
    let legacy: Acquisition =
        serde_json::from_value(serde_json::json!({"source":"Google"})).unwrap();
    assert!(!legacy.referrer_host_recorded);
    assert!(legacy.referrer_host.is_none());
    let incoming: Acquisition = serde_json::from_value(serde_json::json!({
        "source":"payment.example", "referrer_host":"payment.example", "referrer_host_recorded":true
    }))
    .unwrap();
    assert!(!incoming.starts_new_campaign(&legacy));
}

#[test]
fn proxy_trust_defaults_off_and_uses_only_the_selected_header() {
    let collector = Collector::load(ProxyConfig::default(), false, None, None).unwrap();
    let request = TestRequest::default()
        .peer_addr("10.0.0.9:1234".parse().unwrap())
        .insert_header(("cf-connecting-ip", "8.8.8.8"))
        .insert_header(("x-real-ip", "1.1.1.1"))
        .to_http_request();
    assert_eq!(
        collector.client_ip(&request),
        Some("10.0.0.9".parse().unwrap())
    );
    let collector = Collector::load(
        ProxyConfig {
            legacy_trust_any: true,
            header: header::HeaderName::from_static("cf-connecting-ip"),
            ..ProxyConfig::default()
        },
        false,
        None,
        None,
    )
    .unwrap();
    assert_eq!(
        collector.client_ip(&request),
        Some("8.8.8.8".parse().unwrap())
    );
    let malformed = TestRequest::default()
        .insert_header(("cf-connecting-ip", "not-an-ip"))
        .insert_header(("x-real-ip", "1.1.1.1"))
        .to_http_request();
    assert_eq!(collector.client_ip(&malformed), None);
    assert_eq!(
        collector.client_ip(&TestRequest::default().to_http_request()),
        None
    );
}

#[test]
fn configurable_forwarded_for_uses_first_address_and_keeps_exact_proxy_trust() {
    let collector = Collector::load(
        ProxyConfig {
            trusted: crate::client_ip::parse_networks("10.0.0.9").unwrap(),
            header: header::HeaderName::from_static("x-forwarded-for"),
            legacy_first_hop: true,
            ..ProxyConfig::default()
        },
        false,
        None,
        None,
    )
    .unwrap();
    let request = |peer: &str| {
        TestRequest::default()
            .peer_addr(peer.parse().unwrap())
            .insert_header(("x-forwarded-for", " 2001:4860:4860::8888, 10.0.0.1"))
            .to_http_request()
    };
    assert_eq!(
        collector.client_ip(&request("10.0.0.9:1234")),
        Some("2001:4860:4860::8888".parse().unwrap())
    );
    assert_eq!(
        collector.client_ip(&request("10.0.0.8:1234")),
        Some("10.0.0.8".parse().unwrap())
    );
}

#[test]
fn looks_up_country_and_only_trusts_headers_from_the_configured_proxy() {
    let collector = Collector::load(
        ProxyConfig {
            trusted: crate::client_ip::parse_networks("127.0.0.2").unwrap(),
            ..ProxyConfig::default()
        },
        false,
        None,
        None,
    )
    .unwrap();
    let request = |peer: &str| TestRequest::default().peer_addr(peer.parse().unwrap());
    let empty = Location::default();
    let us = (Some("US".to_owned()), None, None);
    let direct = request("8.8.8.8:12345")
        .insert_header(("x-real-ip", "10.1.2.3"))
        .insert_header(("x-forwarded-for", "10.1.2.3"))
        .insert_header(("x-bucketstream-country", "DE"))
        .to_http_request();
    assert_eq!(collector.location(&direct, &empty), us);
    let explicit = Location {
        country: Some("DE".to_owned()),
        region: Some("Berlin".to_owned()),
        city: None,
    };
    assert_eq!(
        collector.location(&direct, &explicit),
        (Some("DE".to_owned()), Some("Berlin".to_owned()), None)
    );
    let local = request("127.0.0.1:12345")
        .insert_header(("x-real-ip", "8.8.8.8"))
        .to_http_request();
    assert_eq!(collector.location(&local, &empty), (None, None, None));
    let trusted = request("127.0.0.2:12345")
        .insert_header(("x-real-ip", "2001:4860:4860::8888"))
        .to_http_request();
    assert_eq!(
        collector.location(&trusted, &empty),
        (Some("CA".to_owned()), None, None)
    );
    let trusted_geo = request("127.0.0.2:12345")
        .insert_header(("x-real-ip", "8.8.8.8"))
        .insert_header(("x-bucketstream-country", "DE"))
        .insert_header(("x-bucketstream-city", "Berlin"))
        .to_http_request();
    assert_eq!(
        collector.location(&trusted_geo, &empty),
        (Some("DE".to_owned()), None, Some("Berlin".to_owned()))
    );
    for peer in [
        "100.64.0.1:12345",
        "[::ffff:10.0.0.1]:12345",
        "[2001:db8::1]:12345",
    ] {
        assert_eq!(
            collector.location(&request(peer).to_http_request(), &empty),
            (None, None, None)
        );
    }
}

#[test]
fn user_agent_rules_preserve_parser_names_and_group_device_categories() {
    let parser = shared_parser().unwrap();
    let cases = [
        (
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/138.0.0.0 Safari/537.36",
            ("Chrome", "Windows", "Desktop"),
        ),
        (
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/138.0.0.0 Safari/537.36 Vivaldi/7.5.0.0",
            ("Vivaldi", "Windows", "Desktop"),
        ),
        (
            "Mozilla/5.0 (iPad; CPU OS 17_5 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.5 Mobile/15E148 Safari/604.1",
            ("Mobile Safari", "iPadOS", "Tablet"),
        ),
        (
            "Mozilla/5.0 (Linux; Android 10; K) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/138.0.0.0 Mobile Safari/537.36",
            ("Chrome Mobile", "Android", "Mobile"),
        ),
        (
            "Mozilla/5.0 (Linux; Android 13; SM-X700) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/138.0.0.0 Safari/537.36",
            ("Chrome", "Android", "Tablet"),
        ),
        (
            "Mozilla/5.0 (iPhone; CPU iPhone OS 17_5 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.5 Mobile/15E148 Safari/604.1",
            ("Mobile Safari", "iOS", "Mobile"),
        ),
        (
            "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.5 Safari/605.1.15",
            ("Safari", "Mac", "Desktop"),
        ),
        (
            "Mozilla/5.0 (X11; CrOS x86_64 14541.0.0) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/138.0.0.0 Safari/537.36",
            ("Chrome", "Chrome OS", "Desktop"),
        ),
        (
            "Mozilla/5.0 (X11; Linux x86_64; rv:140.0) Gecko/20100101 Firefox/140.0",
            ("Firefox", "GNU/Linux", "Desktop"),
        ),
    ];
    for (header, (browser, os, device)) in cases {
        let detected = client(parser, Some(header));
        assert_eq!(
            (detected.0.as_deref(), detected.1.as_deref(), detected.2),
            (Some(browser), Some(os), Some(device)),
            "{header}",
        );
    }
    assert_eq!(client(parser, None), (None, None, None));
    assert_eq!(client(parser, Some("UnknownClient")), (None, None, None));
    assert_eq!(client(parser, Some(&"x".repeat(1025))), (None, None, None));
}
