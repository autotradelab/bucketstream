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
