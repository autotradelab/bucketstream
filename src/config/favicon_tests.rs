use super::dashboard::{DEFAULT_FAVICON_URL, favicon_url};

#[test]
fn favicon_configuration_supports_default_custom_and_off() {
    assert_eq!(
        favicon_url("").unwrap().as_deref(),
        Some(DEFAULT_FAVICON_URL)
    );
    assert!(favicon_url("off").unwrap().is_none());
    let query = "https://icons.example.com/favicon?domain={{domain}}";
    assert_eq!(favicon_url(query).unwrap().as_deref(), Some(query));
    for invalid in [
        "http://icons.example.com/{{domain}}",
        "https://{{domain}}.example.com/icon",
        "https://icons.example.com/static",
        "https://icons.example.com/{{domain}}?domain={{domain}}",
        "https://name:password@icons.example.com/{{domain}}",
    ] {
        assert!(favicon_url(invalid).is_err(), "{invalid}");
    }
}
