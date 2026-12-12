use super::ArchiveTuning;

#[test]
fn archive_limits_are_validated_before_startup() {
    let with = |key, value: &str| ArchiveTuning::load(|name| (name == key).then(|| value.into()));
    assert_eq!(
        with("BUCKETSTREAM_ARCHIVE_BATCH_SIZE", "1234")
            .unwrap()
            .batch_size,
        1234
    );
    for (key, value) in [
        ("BUCKETSTREAM_ARCHIVE_BATCH_SIZE", "100001"),
        ("BUCKETSTREAM_DUCKDB_THREADS", "0"),
        ("BUCKETSTREAM_DUCKDB_MEMORY_MIB", "768MiB"),
        ("BUCKETSTREAM_COMPACT_TARGET_MIB", "0"),
        ("BUCKETSTREAM_COMPACT_MAX_FILES", "1"),
    ] {
        assert!(with(key, value).is_err(), "{key}");
    }
}
