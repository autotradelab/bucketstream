//! Short-lived, process-wide historical report responses.
use super::{ApiResult, json_error};
use crate::{
    config,
    model::{Hostname, SiteId, Sites},
    reporting::Range,
};
use actix_web::{HttpResponse, http::StatusCode, web::Bytes};
use std::{
    collections::VecDeque,
    future::Future,
    sync::{Arc, Mutex, Weak},
    time::{Duration, Instant},
};
use tokio::sync::watch;

const TTL: Duration = Duration::from_secs(30);
// Allow one more TTL for a background refresh, even during repeated outages.
const MAX_AGE: Duration = TTL.saturating_mul(2);
const BACKGROUND_RETRY: Duration = Duration::from_secs(5);
const MAX_ENTRIES: usize = 64;
const MAX_BODY_BYTES: usize = 1024 * 1024;
const MAX_SUBSCRIBERS: usize = 128;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Stats,
    Dashboard,
    Overview,
    Breakdowns {
        funnels: bool,
        section: crate::breakdowns::Section,
        measure: crate::breakdowns::Measure,
    },
}

#[derive(Clone)]
pub(super) struct Key {
    pub manifest: Weak<Sites>,
    pub site: Option<SiteId>,
    pub host: Option<Hostname>,
    pub range: Range,
    pub kind: Kind,
}

impl PartialEq for Key {
    fn eq(&self, other: &Self) -> bool {
        self.manifest.ptr_eq(&other.manifest)
            && self.site == other.site
            && self.host == other.host
            && self.range == other.range
            && self.kind == other.kind
    }
}

#[derive(Clone)]
pub(super) struct Payload {
    pub body: Bytes,
    pub archive: Option<&'static str>,
}

pub(super) type Outcome = Result<Payload, (StatusCode, &'static str)>;
pub(super) const BUSY: (StatusCode, &str) = (
    StatusCode::SERVICE_UNAVAILABLE,
    "historical query capacity reached",
);
type Completion = watch::Sender<Option<Outcome>>;

struct Entry {
    key: Key,
    value: Option<(Instant, Payload)>,
    pending: Option<Completion>,
    last_background_attempt: Option<Instant>,
}

#[derive(Default)]
struct CacheState {
    entries: VecDeque<Entry>,
    refreshes: VecDeque<(Key, Instant)>,
}

#[derive(Clone, Default)]
pub(crate) struct ReportCache(Arc<Mutex<CacheState>>);

fn response(result: Outcome, source: &'static str) -> ApiResult {
    match result {
        Ok(payload) => {
            let mut http = HttpResponse::Ok();
            http.insert_header(("X-Bucketstream-Report-Cache", source));
            if let Some(archive) = payload.archive {
                http.insert_header(("X-Bucketstream-Archive-Cache", archive));
            }
            Ok(http.content_type("application/json").body(payload.body))
        }
        Err((status, message)) => Ok(json_error(status, message)),
    }
}

impl ReportCache {
    pub(super) async fn serve<F>(
        &self,
        key: Key,
        refresh: bool,
        load: impl FnOnce(bool) -> F + Send + 'static,
    ) -> ApiResult
    where
        F: Future<Output = Outcome> + Send + 'static,
    {
        let (mut receiver, source) = {
            let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
            let CacheState { entries, refreshes } = &mut *state;
            let index = entries.iter().position(|e| e.key == key);
            if let Some(i) = index
                && entries[i]
                    .value
                    .as_ref()
                    .is_some_and(|(at, _)| at.elapsed() >= MAX_AGE)
            {
                // Keep a running refresh so readers can still share its result.
                entries[i].value = None;
            }
            let entry = index.map(|i| &entries[i]);
            let stale = entry
                .and_then(|e| e.value.as_ref())
                .filter(|(at, _)| !refresh && at.elapsed() >= TTL)
                .map(|(_, value)| value.clone());
            if let Some(sender) = entry.and_then(|e| e.pending.as_ref()) {
                if let Some(value) = stale {
                    return response(Ok(value), "STALE");
                }
                if !refresh && let Some((_, value)) = entry.and_then(|e| e.value.as_ref()) {
                    return response(Ok(value.clone()), "HIT");
                }
                if sender.receiver_count() >= MAX_SUBSCRIBERS {
                    return response(Err(BUSY), "");
                }
                (sender.subscribe(), "SHARED")
            } else {
                if let Some(value) = &stale
                    && entry
                        .and_then(|e| e.last_background_attempt)
                        .is_some_and(|at| at.elapsed() < BACKGROUND_RETRY)
                {
                    return response(Ok(value.clone()), "STALE");
                }
                while refreshes.front().is_some_and(|(_, at)| at.elapsed() >= TTL) {
                    refreshes.pop_front();
                }
                let cooling = refresh && refreshes.iter().any(|(k, _)| k == &key);
                if let Some((at, value)) = index.and_then(|i| entries[i].value.as_ref())
                    && at.elapsed() < TTL
                    && (!refresh || cooling)
                {
                    return response(Ok(value.clone()), "HIT");
                }
                if refresh && (cooling || refreshes.len() >= MAX_ENTRIES) {
                    return response(
                        Err((
                            StatusCode::TOO_MANY_REQUESTS,
                            "report refresh limit reached",
                        )),
                        "",
                    );
                }
                if entries.iter().filter(|e| e.pending.is_some()).count()
                    >= config::REPORT_QUEUE_CAPACITY + config::REPORT_QUERY_SLOTS
                {
                    if let Some(value) = stale {
                        return response(Ok(value), "STALE");
                    }
                    if let Some(metrics) = crate::metrics::get() {
                        metrics.report_rejections.inc();
                    }
                    return response(Err(BUSY), "");
                }
                if index.is_none() && entries.len() == MAX_ENTRIES {
                    // Evict only completed jobs. Refresh limits survive result eviction.
                    let Some(victim) = entries.iter().position(|e| e.pending.is_none()) else {
                        return response(Err(BUSY), "");
                    };
                    entries.remove(victim);
                    if let Some(metrics) = crate::metrics::get() {
                        metrics.report_evictions.inc();
                    }
                }
                let mut entry = index
                    .and_then(|i| entries.remove(i))
                    .unwrap_or_else(|| Entry {
                        key: key.clone(),
                        value: None,
                        pending: None,
                        last_background_attempt: None,
                    });
                let (sender, receiver) = watch::channel(None);
                entry.pending = Some(sender.clone());
                let background = stale.is_some();
                if background {
                    entry.last_background_attempt = Some(Instant::now());
                }
                if refresh {
                    refreshes.push_back((key.clone(), Instant::now()));
                }
                entries.push_back(entry);
                let cache = self.clone();
                tokio::spawn(async move {
                    let result = tokio::spawn(load(background)).await.unwrap_or(Err((
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "report worker unavailable",
                    )));
                    let mut entries = cache.0.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(entry) = entries.entries.iter_mut().find(|e| e.key == key) {
                        entry.pending = None;
                        match &result {
                            Ok(value) => {
                                entry.value = (value.body.len() <= MAX_BODY_BYTES)
                                    .then(|| (Instant::now(), value.clone()));
                            }
                            // A rollup can permanently invalidate a cached range.
                            Err((StatusCode::BAD_REQUEST, _)) => entry.value = None,
                            Err(_) => {}
                        }
                    }
                    sender.send_replace(Some(result));
                });
                if let Some(value) = stale {
                    return response(Ok(value), "STALE");
                }
                (receiver, "MISS")
            }
        };
        let result = receiver
            .wait_for(|v| v.is_some())
            .await
            .ok()
            .and_then(|v| v.clone())
            .unwrap_or(Err(BUSY));
        response(result, source)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use actix_web::web::Query;
    use tokio::sync::oneshot;

    fn key() -> Key {
        let range =
            Query::<crate::reporting::ReportQuery>::from_query("from=2026-01-01&to=2026-01-02")
                .unwrap()
                .range()
                .unwrap();
        Key {
            manifest: Weak::new(),
            site: Some(SiteId::try_from("analytics".to_owned()).unwrap()),
            range,
            host: None,
            kind: Kind::Stats,
        }
    }

    async fn compute() -> Outcome {
        Ok(Payload {
            body: Bytes::from_static(b"{}"),
            archive: None,
        })
    }

    #[actix_web::test]
    async fn another_reader_receives_the_result_after_the_first_disconnects() {
        let cache = ReportCache::default();
        let first = cache.clone();
        let (started, ready) = oneshot::channel();
        let (finish, wait) = oneshot::channel();
        let caller = actix_web::rt::spawn(async move {
            first
                .serve(key(), false, |_| async move {
                    started.send(()).unwrap();
                    wait.await.unwrap();
                    compute().await
                })
                .await
        });
        ready.await.unwrap();
        caller.abort();
        let (result, _) = tokio::join!(
            cache.serve(key(), false, |_| async { panic!("duplicate query") }),
            async { finish.send(()).unwrap() }
        );
        assert_eq!(
            result
                .unwrap()
                .headers()
                .get("X-Bucketstream-Report-Cache")
                .unwrap(),
            "SHARED"
        );
        assert_eq!(
            cache
                .serve(key(), false, |_| async { panic!("unexpected miss") })
                .await
                .unwrap()
                .status(),
            StatusCode::OK
        );
    }

    #[actix_web::test]
    async fn stale_reads_return_immediately_and_share_one_background_refresh() {
        let cache = ReportCache::default();
        cache.serve(key(), false, |_| compute()).await.unwrap();
        {
            let mut state = cache.0.lock().unwrap();
            state.entries[0].value.as_mut().unwrap().0 = Instant::now() - TTL;
        }
        let (ready, started) = oneshot::channel();
        let (finish, wait) = oneshot::channel();
        let stale = cache
            .serve(key(), false, |background| async move {
                assert!(background);
                ready.send(()).unwrap();
                wait.await.unwrap();
                compute().await
            })
            .await
            .unwrap();
        assert_eq!(
            stale.headers().get("X-Bucketstream-Report-Cache").unwrap(),
            "STALE"
        );
        started.await.unwrap();
        let stale = cache
            .serve(key(), false, |_| async { panic!("duplicate refresh") })
            .await
            .unwrap();
        assert_eq!(
            stale.headers().get("X-Bucketstream-Report-Cache").unwrap(),
            "STALE"
        );
        let (fresh, _) = tokio::join!(
            cache.serve(key(), true, |_| async { panic!("missed shared refresh") }),
            async { finish.send(()).unwrap() }
        );
        assert_eq!(
            fresh
                .unwrap()
                .headers()
                .get("X-Bucketstream-Report-Cache")
                .unwrap(),
            "SHARED"
        );
        let hit = cache
            .serve(key(), false, |_| async {
                panic!("refresh did not cache its result")
            })
            .await
            .unwrap();
        assert_eq!(
            hit.headers().get("X-Bucketstream-Report-Cache").unwrap(),
            "HIT"
        );
    }

    #[actix_web::test]
    async fn an_unavailable_background_slot_keeps_the_stale_report() {
        let cache = ReportCache::default();
        cache.serve(key(), false, |_| compute()).await.unwrap();
        {
            let mut state = cache.0.lock().unwrap();
            state.entries[0].value.as_mut().unwrap().0 = Instant::now() - TTL;
        }
        let (ready, started) = oneshot::channel();
        let (finish, wait) = oneshot::channel();
        cache
            .serve(key(), false, |background| async move {
                assert!(background);
                ready.send(()).unwrap();
                wait.await.unwrap();
                Err(BUSY)
            })
            .await
            .unwrap();
        started.await.unwrap();
        let (failed, _) = tokio::join!(
            cache.serve(key(), true, |_| async { panic!("missed shared refresh") }),
            async { finish.send(()).unwrap() }
        );
        assert_eq!(failed.unwrap().status(), StatusCode::SERVICE_UNAVAILABLE);
        let stale = cache
            .serve(key(), false, |_| async {
                panic!("retried without backoff")
            })
            .await
            .unwrap();
        assert_eq!(
            stale.headers().get("X-Bucketstream-Report-Cache").unwrap(),
            "STALE"
        );
    }

    #[actix_web::test]
    async fn a_rollup_error_invalidates_the_cached_success() {
        let cache = ReportCache::default();
        cache.serve(key(), false, |_| compute()).await.unwrap();
        cache.0.lock().unwrap().entries[0].value.as_mut().unwrap().0 = Instant::now() - TTL;
        let invalid = (StatusCode::BAD_REQUEST, "rolled-up history");
        let response = cache
            .serve(key(), false, move |background| async move {
                assert!(background);
                Err(invalid)
            })
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        // Join the refresh if still pending, otherwise recompute the invalid range.
        cache
            .serve(key(), true, move |_| async move { Err(invalid) })
            .await
            .unwrap();
        let response = cache
            .serve(key(), false, move |background| async move {
                assert!(!background);
                Err(invalid)
            })
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }

    #[actix_web::test]
    async fn expired_reports_wait_for_a_running_refresh() {
        let cache = ReportCache::default();
        cache.serve(key(), false, |_| compute()).await.unwrap();
        cache.0.lock().unwrap().entries[0].value.as_mut().unwrap().0 = Instant::now() - TTL;
        let (finish, wait) = oneshot::channel();
        cache
            .serve(key(), false, |background| async move {
                assert!(background);
                wait.await.unwrap();
                Err(BUSY)
            })
            .await
            .unwrap();
        cache.0.lock().unwrap().entries[0].value.as_mut().unwrap().0 = Instant::now() - MAX_AGE;
        let (failed, _) = tokio::join!(
            cache.serve(key(), false, |_| async { panic!("duplicate refresh") }),
            async { finish.send(()).unwrap() }
        );
        assert_eq!(failed.unwrap().status(), StatusCode::SERVICE_UNAVAILABLE);
        let response = cache
            .serve(key(), false, |background| async move {
                assert!(!background);
                compute().await
            })
            .await
            .unwrap();
        assert_eq!(
            response
                .headers()
                .get("X-Bucketstream-Report-Cache")
                .unwrap(),
            "MISS"
        );
    }

    #[actix_web::test]
    async fn evicting_a_report_preserves_its_forced_refresh_limit() {
        let cache = ReportCache::default();
        cache.serve(key(), true, |_| compute()).await.unwrap();
        for n in 0..MAX_ENTRIES {
            let mut other = key();
            other.site = Some(SiteId::try_from(format!("site-{n}")).unwrap());
            cache.serve(other, false, |_| compute()).await.unwrap();
        }
        let response = cache
            .serve(key(), true, |_| async { panic!("refresh within cooldown") })
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
        assert!(response.headers().contains_key("Retry-After"));
    }
}
