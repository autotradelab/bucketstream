use super::archive::parse_s3_url_style;

#[test]
fn validates_s3_addressing_modes() {
    assert_eq!(parse_s3_url_style("path").unwrap(), "path");
    assert_eq!(parse_s3_url_style("vhost").unwrap(), "vhost");
    assert!(parse_s3_url_style("virtual").is_err());
    assert!(parse_s3_url_style("").is_err());
}
