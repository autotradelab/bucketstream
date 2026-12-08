use governor::{DefaultKeyedRateLimiter, Quota, RateLimiter, clock::Clock};
use std::{net::IpAddr, num::NonZeroU32};

pub(crate) struct IngestRateLimit(Option<DefaultKeyedRateLimiter<Option<IpAddr>>>);

impl IngestRateLimit {
    pub(crate) fn new(requests_per_second: u32, burst: NonZeroU32) -> Self {
        Self(
            NonZeroU32::new(requests_per_second)
                .map(|rate| RateLimiter::keyed(Quota::per_second(rate).allow_burst(burst))),
        )
    }

    pub(super) fn is_enabled(&self) -> bool {
        self.0.is_some()
    }

    /// Returns the number of seconds until the client can send another request.
    pub(super) fn check(&self, ip: Option<IpAddr>) -> Option<u64> {
        let limiter = self.0.as_ref()?;
        let denied = limiter.check_key(&ip.map(|ip| ip.to_canonical())).err()?;
        let wait = denied.wait_time_from(limiter.clock().now());
        Some((wait.as_secs() + u64::from(wait.subsec_nanos() > 0)).max(1))
    }

    pub(crate) fn retain_recent(&self) {
        if let Some(limiter) = &self.0 {
            limiter.retain_recent();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quota_is_per_ip_and_ipv4_mapped_ipv6_shares_the_bucket() {
        let first = Some("192.0.2.1".parse().unwrap());
        let mapped = Some("::ffff:192.0.2.1".parse().unwrap());
        let second = Some("192.0.2.2".parse().unwrap());
        let limiter = IngestRateLimit::new(1, NonZeroU32::MIN);

        assert_eq!(limiter.check(first), None);
        assert!(limiter.check(mapped).is_some());
        assert_eq!(limiter.check(second), None);
    }

    #[test]
    fn zero_rate_disables_limiting() {
        let unlimited = IngestRateLimit::new(0, NonZeroU32::MIN);
        for _ in 0..2 {
            assert_eq!(unlimited.check(None), None);
        }
    }
}
