use super::*;
use crate::model::Hostname;
use crate::model::Sites;

fn sites() -> Sites {
    Sites::parse(br#"[{"id":"one","host":"example.com"}]"#).unwrap()
}

#[test]
fn breakdown_requests_can_skip_only_the_funnel_work() {
    let dates = "from=2026-01-01&to=2026-01-02&host=example.com&interval=day&refresh=true";
    let read = |params: &str| {
        web::Query::<BreakdownsQuery>::from_query(&format!("{dates}{params}"))
            .unwrap()
            .into_inner()
    };
    assert!(read("").selection.funnels);
    assert!(!read("&section=events").selection.funnels);
    assert!(
        read("&section=pages&include_funnels=true")
            .selection
            .funnels
    );
    let settings = read("&section=events&measure=count&include_funnels=false");
    assert!(!settings.selection.funnels);
    assert_eq!(
        settings.selection.measure,
        crate::breakdowns::Measure::Count
    );
    assert_eq!(settings.site.host.unwrap().as_str(), "example.com");
    assert!(settings.site.refresh);
    assert!(settings.site.range.is_ok());
}

#[test]
fn reports_reject_unknown_sites_and_hosts() {
    let sites = sites();
    let one = SiteId::try_from("one".to_owned()).unwrap();
    let missing = SiteId::try_from("missing".to_owned()).unwrap();
    let other = Hostname::try_from("other.example.com".to_owned()).unwrap();
    assert_eq!(
        reporting::SiteScope::select(&sites, &missing, None).err(),
        Some("site is not configured")
    );
    assert_eq!(
        reporting::SiteScope::select(&sites, &one, Some(&other)).err(),
        Some("host is outside the site")
    );
}

#[test]
fn report_host_selection_respects_www_grouping() {
    let one = SiteId::try_from("one".to_owned()).unwrap();
    let www = Hostname::try_from("www.example.com".to_owned()).unwrap();
    let selected = reporting::SiteScope::select(&sites(), &one, Some(&www)).unwrap();
    assert_eq!(
        selected
            .hosts
            .iter()
            .map(Hostname::as_str)
            .collect::<Vec<_>>(),
        ["example.com", "www.example.com"]
    );
}

#[test]
fn cache_identity_uses_validated_scope_and_manifest() {
    let registry = Arc::new(sites());
    let resolve = |registry: &Arc<Sites>, suffix: &str, report| {
        let query =
            web::Query::<SiteQuery>::from_query(&format!("from=2026-01-01&to=2026-01-02{suffix}"))
                .unwrap();
        resolve_site(
            registry,
            SiteId::try_from("one".to_owned()).unwrap(),
            query.into_inner(),
            report,
        )
        .map(|(key, _)| key)
    };
    let default = resolve(&registry, "", SiteReport::Stats).unwrap();
    for suffix in [
        "&host=example.com",
        "&host=www.example.com",
        "&refresh=true&include_funnels=false&section=pages",
    ] {
        assert!(default == resolve(&registry, suffix, SiteReport::Stats).unwrap());
    }
    assert!(matches!(
        resolve(&registry, "&host=other.test", SiteReport::Stats),
        Err((Code::UnknownSite, _))
    ));
    assert!(default != resolve(&Arc::new(sites()), "", SiteReport::Stats).unwrap());
    let dashboard = |suffix: &str| {
        let query =
            web::Query::<SiteQuery>::from_query(&format!("from=2026-01-01&to=2026-01-02{suffix}"))
                .unwrap();
        resolve(&registry, suffix, SiteReport::Dashboard(query.measure)).unwrap()
    };
    assert!(default != dashboard(""));
    assert!(dashboard("") == dashboard("&measure=visitors"));
    assert!(dashboard("") != dashboard("&measure=count"));
    assert!(default != resolve(&registry, "&interval=hour", SiteReport::Stats).unwrap());
}

#[test]
fn overview_keeps_v1_query_validation() {
    let dates = "from=2026-01-01&to=2026-01-02";
    let parse = |suffix: &str| web::Query::<OverviewQuery>::from_query(&format!("{dates}{suffix}"));
    assert!(parse("&extra=true").is_err());
    assert!(
        parse("&section=visible&measure=count")
            .unwrap()
            .range
            .is_ok()
    );
    assert!(matches!(
        parse("&host=example.com").unwrap().range,
        Err((Code::InvalidQuery, _))
    ));
}

#[actix_web::test]
async fn capacity_errors_include_stable_code_and_retry_delay() {
    let registry = Arc::new(sites());
    let range = web::Query::<OverviewQuery>::from_query("from=2026-01-01&to=2026-01-02")
        .unwrap()
        .range
        .unwrap();
    let key = Key {
        manifest: Arc::downgrade(&registry),
        range,
        target: Target::Overview,
    };
    let response = ReportCache::default()
        .serve(key, false, |_| async { Err(BUSY) })
        .await
        .unwrap();
    assert_eq!(response.status(), 503);
    assert_eq!(
        response.headers().get("Retry-After").unwrap(),
        crate::config::RETRY_AFTER_SECONDS
    );
    let body = actix_web::body::to_bytes(response.into_body())
        .await
        .unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&body).unwrap(),
        serde_json::json!({"code":"REPORT_CAPACITY_REACHED","error":"historical query capacity reached"})
    );
}
