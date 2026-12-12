//! Machine-readable API errors. Keep the original text for older clients.
use actix_web::{
    HttpResponse,
    http::{StatusCode, header},
};
use serde::Serialize;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub(super) enum Code {
    InvalidQuery,
    InvalidRange,
    UnknownSite,
    ReportCapacityReached,
    RefreshLimited,
    ReportWorkerUnavailable,
    StatsUnavailable,
    BreakdownsUnavailable,
    DashboardUnavailable,
    OverviewUnavailable,
    RealtimeUnavailable,
    InvalidEvent,
    DuplicateEventConflict,
    OriginForbidden,
    IngestRateLimited,
    CollectorUnavailable,
    CollectorAtCapacity,
    VisitorKeyUnavailable,
    ReadinessBusy,
    InvalidSettings,
    AdminHeaderRequired,
    AdminBusy,
    AdminTimeout,
    AdminUnavailable,
    SettingsConflict,
    ShuttingDown,
}

#[derive(Serialize)]
struct ErrorBody<'a> {
    code: Code,
    error: &'a str,
}

impl Code {
    pub(super) fn response(self, message: &str) -> HttpResponse {
        use Code::*;
        let status = match self {
            InvalidQuery | InvalidRange | InvalidEvent | InvalidSettings => StatusCode::BAD_REQUEST,
            UnknownSite => StatusCode::NOT_FOUND,
            OriginForbidden | AdminHeaderRequired => StatusCode::FORBIDDEN,
            RefreshLimited | IngestRateLimited => StatusCode::TOO_MANY_REQUESTS,
            ReportWorkerUnavailable => StatusCode::INTERNAL_SERVER_ERROR,
            DuplicateEventConflict | SettingsConflict => StatusCode::CONFLICT,
            AdminTimeout => StatusCode::REQUEST_TIMEOUT,
            ReportCapacityReached
            | StatsUnavailable
            | BreakdownsUnavailable
            | DashboardUnavailable
            | OverviewUnavailable
            | RealtimeUnavailable
            | CollectorUnavailable
            | CollectorAtCapacity
            | VisitorKeyUnavailable
            | ReadinessBusy
            | AdminBusy
            | AdminUnavailable
            | ShuttingDown => StatusCode::SERVICE_UNAVAILABLE,
        };
        self.with_status(status, message)
    }

    // Actix extractors distinguish invalid bodies from oversized ones.
    pub(super) fn with_status(self, status: StatusCode, message: &str) -> HttpResponse {
        let mut response = HttpResponse::build(status);
        if status == StatusCode::SERVICE_UNAVAILABLE {
            response.insert_header((header::RETRY_AFTER, crate::config::RETRY_AFTER_SECONDS));
        }
        if status == StatusCode::TOO_MANY_REQUESTS {
            response.insert_header((header::RETRY_AFTER, "30"));
        }
        response.json(ErrorBody {
            code: self,
            error: message,
        })
    }
}
